// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Model manager for SmallAIOS container runtime.
//!
//! Scans a directory for `.onnx` files and HuggingFace safetensors
//! model directories, validates them, and tracks metadata. Uses `std`
//! for filesystem access -- this module lives on the binary side, not
//! in the `#![no_std]` library crate.

use std::collections::BTreeMap;
use std::fs;

use smallaios_container::config::MemoryBudget;

use crate::json::JsonValue;

/// Discriminator identifying the on-disk format of a discovered model.
///
/// `Onnx` is a single `.onnx` protobuf file (the historical path);
/// `Safetensors` is a HuggingFace model directory containing a
/// `config.json` plus either `model.safetensors` or
/// `model.safetensors.index.json` (Section 11 of
/// `safetensors-model-loader-v1`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelKind {
    Onnx,
    Safetensors,
}

/// Metadata about a loaded (or failed-to-load) model.
pub struct ModelInfo {
    /// Model name derived from the file stem (for ONNX) or the
    /// directory name (for safetensors).
    pub name: String,
    /// Absolute path to the `.onnx` file (`ModelKind::Onnx`) or the
    /// safetensors model directory (`ModelKind::Safetensors`).
    pub file_path: String,
    /// Size in bytes of the ONNX file, or the sum of all safetensors
    /// shards' sizes for safetensors directories.
    pub file_size: u64,
    /// Whether the model was successfully discovered and validated.
    pub loaded: bool,
    /// Error message if loading/validation failed.
    pub error: Option<String>,
    /// On-disk format of the model.
    pub kind: ModelKind,
}

/// Manages ONNX model discovery and metadata tracking.
pub struct ModelManager {
    models: BTreeMap<String, ModelInfo>,
    model_dir: String,
    /// Memory budget and the available memory it applies to, in bytes.
    budget: Option<(MemoryBudget, u64)>,
    /// Advisory messages from the last scan (key/value cache estimates).
    warnings: Vec<String>,
}

impl ModelManager {
    /// Create a new `ModelManager` that will scan the given directory.
    pub fn new(model_dir: &str) -> Self {
        Self {
            models: BTreeMap::new(),
            model_dir: model_dir.to_string(),
            budget: None,
            warnings: Vec::new(),
        }
    }

    /// Enforce `budget` on every model discovered from now on, given
    /// `available_ram` bytes of memory (`0` when unknown).
    ///
    /// A model whose weights exceed the budget is recorded as failed,
    /// with the reason, before any of it is read into memory. A model
    /// whose weights fit but whose full key/value cache might not gets
    /// a warning (see [`ModelManager::warnings`]) and still loads.
    pub fn set_memory_budget(&mut self, budget: MemoryBudget, available_ram: u64) {
        self.budget = Some((budget, available_ram));
    }

    /// Advisory messages from the last [`ModelManager::load_directory`].
    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }

    /// Applies the memory budget to a discovered model.
    fn apply_budget(&mut self, info: &mut ModelInfo) {
        let Some((budget, available_ram)) = self.budget else {
            return;
        };
        if !info.loaded {
            return;
        }
        if let Err(e) = budget.check_model(info.file_size, available_ram) {
            eprintln!("  ERROR: not loading model '{}': {}", info.name, e);
            info.loaded = false;
            info.error = Some(e.to_string());
            return;
        }
        if info.kind != ModelKind::Safetensors {
            // An ONNX file does not declare its cache geometry.
            return;
        }
        let Some(kv_bytes) = kv_cache_estimate(std::path::Path::new(&info.file_path)) else {
            return;
        };
        if let Some(w) = budget.check_kv_cache(info.file_size, kv_bytes, available_ram) {
            let message = format!(
                "model '{}': a key/value cache for the full context window is about {} MiB; \
                 with {} MiB of weights that exceeds the {} MiB limit — long conversations \
                 may run out of memory",
                info.name,
                w.kv_cache_bytes.div_ceil(1 << 20),
                w.model_size.div_ceil(1 << 20),
                w.limit >> 20
            );
            eprintln!("  WARNING: {}", message);
            self.warnings.push(message);
        }
    }

    /// Scan `model_dir` for `.onnx` files, validate each, and return the
    /// number of models that loaded successfully.
    pub fn load_directory(&mut self) -> usize {
        let dir = match fs::read_dir(&self.model_dir) {
            Ok(d) => d,
            Err(e) => {
                eprintln!(
                    "WARNING: could not read model directory '{}': {}",
                    self.model_dir, e
                );
                return 0;
            }
        };

        self.warnings.clear();
        let mut count = 0;
        for entry in dir.flatten() {
            let found =
                build_onnx_model_info(&entry).or_else(|| build_safetensors_model_info(&entry));
            if let Some(mut info) = found {
                self.apply_budget(&mut info);
                if info.loaded {
                    count += 1;
                }
                self.models.insert(info.name.clone(), info);
            }
        }
        count
    }

    /// Look up a successfully-loaded model by name.
    pub fn get_model(&self, name: &str) -> Option<&ModelInfo> {
        self.models.get(name).filter(|m| m.loaded)
    }

    /// Return all successfully-loaded models.
    pub fn list_models(&self) -> Vec<&ModelInfo> {
        self.models.values().filter(|m| m.loaded).collect()
    }

    /// Count of successfully-loaded models.
    pub fn model_count(&self) -> usize {
        self.models.values().filter(|m| m.loaded).count()
    }
}

/// Validate an ONNX file's protobuf header bytes. Real ONNX files
/// start with field 1 (ir_version, wire-type 0) => tag byte 0x08, and
/// have at least 8 bytes total.
///
/// Only the first 8 bytes are read, so discovering a model costs no
/// memory however large the file is.
fn validate_onnx_header(path: &std::path::Path) -> (bool, Option<String>) {
    use std::io::Read;
    let mut header = [0u8; 8];
    let read = fs::File::open(path).and_then(|mut f| {
        let mut filled = 0;
        while filled < header.len() {
            match f.read(&mut header[filled..])? {
                0 => break,
                n => filled += n,
            }
        }
        Ok(filled)
    });
    match read {
        Ok(n) if n == header.len() && header[0] == 0x08 => (true, None),
        Ok(_) => (false, Some("invalid ONNX magic byte".to_string())),
        Err(e) => (false, Some(format!("read error: {}", e))),
    }
}

/// Estimates the full key/value cache of a safetensors decoder from its
/// `config.json`, in bytes. `None` when the file does not describe a
/// decoder in the usual HuggingFace terms.
fn kv_cache_estimate(model_dir: &std::path::Path) -> Option<u64> {
    let text = fs::read_to_string(model_dir.join("config.json")).ok()?;
    let config = JsonValue::parse(&text).ok()?;
    let count = |key: &str| {
        let n = config.get(key)?.as_f64()?;
        (n >= 1.0 && n.fract() == 0.0).then_some(n as u64)
    };
    let layers = count("num_hidden_layers")?;
    let heads = count("num_attention_heads")?;
    let kv_heads = count("num_key_value_heads").unwrap_or(heads);
    let head_dim = count("head_dim").or_else(|| Some(count("hidden_size")? / heads))?;
    let positions = count("max_position_embeddings")?;
    Some(MemoryBudget::kv_cache_estimate(
        layers, kv_heads, head_dim, positions,
    ))
}

/// Build a [`ModelInfo`] from a directory entry that is a `.onnx`
/// file. Returns `None` if the entry is not an ONNX file.
fn build_onnx_model_info(entry: &fs::DirEntry) -> Option<ModelInfo> {
    let path = entry.path();
    if !path.extension().map(|e| e == "onnx").unwrap_or(false) {
        return None;
    }
    let name = path
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .to_string();
    let file_size = entry.metadata().map(|m| m.len()).unwrap_or(0);
    let (loaded, error) = validate_onnx_header(&path);
    println!(
        "  Model '{}': {} bytes [onnx] {}",
        name,
        file_size,
        if loaded { "OK" } else { "FAILED" }
    );
    Some(ModelInfo {
        name,
        file_path: path.to_string_lossy().to_string(),
        file_size,
        loaded,
        error,
        kind: ModelKind::Onnx,
    })
}

/// Build a [`ModelInfo`] from a directory entry that is a safetensors
/// model directory. Returns `None` if the entry is not such a
/// directory.
fn build_safetensors_model_info(entry: &fs::DirEntry) -> Option<ModelInfo> {
    let path = entry.path();
    if !path.is_dir() || !is_safetensors_dir(&path) {
        return None;
    }
    let name = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_string();
    let (total_size, error) = safetensors_total_size(&path);
    let loaded = error.is_none();
    println!(
        "  Model '{}': {} bytes [safetensors] {}",
        name,
        total_size,
        if loaded { "OK" } else { "FAILED" }
    );
    Some(ModelInfo {
        name,
        file_path: path.to_string_lossy().to_string(),
        file_size: total_size,
        loaded,
        error,
        kind: ModelKind::Safetensors,
    })
}

/// Returns `true` if `path` looks like a HuggingFace safetensors model
/// directory: it must contain a `config.json` AND either a single
/// `model.safetensors` OR a `model.safetensors.index.json` manifest.
fn is_safetensors_dir(path: &std::path::Path) -> bool {
    if !path.is_dir() {
        return false;
    }
    let has_config = path.join("config.json").is_file();
    if !has_config {
        return false;
    }
    let has_single = path.join("model.safetensors").is_file();
    let has_index = path.join("model.safetensors.index.json").is_file();
    has_single || has_index
}

/// Sum the byte sizes of all weight files in a safetensors directory.
/// Returns `(total_bytes, error)`. On error, `total_bytes` is `0` and
/// `error` contains a human-readable reason.
fn safetensors_total_size(path: &std::path::Path) -> (u64, Option<String>) {
    let single = path.join("model.safetensors");
    let index = path.join("model.safetensors.index.json");
    if single.is_file() {
        match fs::metadata(&single) {
            Ok(m) => (m.len(), None),
            Err(e) => (0, Some(format!("stat model.safetensors: {}", e))),
        }
    } else if index.is_file() {
        // Sum every `*.safetensors` sibling file. We don't parse the
        // index JSON at discovery time — the loader will do that when
        // the session actually constructs.
        let mut total: u64 = 0;
        let rd = match fs::read_dir(path) {
            Ok(d) => d,
            Err(e) => return (0, Some(format!("read_dir shards: {}", e))),
        };
        for entry in rd.flatten() {
            let p = entry.path();
            if p.extension().map(|e| e == "safetensors").unwrap_or(false) {
                if let Ok(md) = entry.metadata() {
                    total = total.saturating_add(md.len());
                }
            }
        }
        (total, None)
    } else {
        (0, Some("no safetensors weights found".to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    /// Helper: create a temp directory with optional .onnx files.
    fn make_temp_dir(files: &[(&str, &[u8])]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("create temp dir");
        for (name, data) in files {
            let path = dir.path().join(name);
            let mut f = fs::File::create(&path).expect("create file");
            f.write_all(data).expect("write file");
        }
        dir
    }

    /// A minimal valid header: starts with 0x08 and has >= 8 bytes.
    fn valid_onnx_bytes() -> Vec<u8> {
        let mut v = vec![0x08, 0x07]; // ir_version = 7
        v.extend_from_slice(&[0x12, 0x04, b't', b'e', b's', b't']); // producer = "test"
        v
    }

    // --- Memory budget ---

    const MIB: u64 = 1 << 20;

    /// An ONNX-looking file of `len` bytes (sparse on most filesystems).
    fn write_onnx_of_len(dir: &std::path::Path, name: &str, len: u64) {
        let mut f = fs::File::create(dir.join(name)).expect("create file");
        f.write_all(&valid_onnx_bytes()).expect("write header");
        f.set_len(len).expect("set length");
    }

    #[test]
    fn budget_rejects_an_oversized_model_and_allows_one_within_it() {
        let dir = make_temp_dir(&[]);
        write_onnx_of_len(dir.path(), "small.onnx", 4 * MIB);
        write_onnx_of_len(dir.path(), "huge.onnx", 96 * MIB);

        let mut mgr = ModelManager::new(dir.path().to_str().unwrap());
        // 100 MiB available, 20% headroom: models up to 80 MiB.
        mgr.set_memory_budget(MemoryBudget::default(), 100 * MIB);
        assert_eq!(mgr.load_directory(), 1);
        assert!(mgr.get_model("small").is_some());
        assert!(mgr.get_model("huge").is_none());

        let huge = &mgr.models["huge"];
        assert!(!huge.loaded);
        let reason = huge.error.as_deref().unwrap();
        assert!(reason.contains("model too large"), "{}", reason);
        assert!(reason.contains("96 MiB"), "{}", reason);
        assert!(reason.contains("80 MiB memory budget"), "{}", reason);
        assert!(mgr.warnings().is_empty());
    }

    #[test]
    fn explicit_limit_and_missing_budget() {
        let dir = make_temp_dir(&[]);
        write_onnx_of_len(dir.path(), "model.onnx", 96 * MIB);

        // No budget configured: nothing is refused.
        let mut mgr = ModelManager::new(dir.path().to_str().unwrap());
        assert_eq!(mgr.load_directory(), 1);

        // An explicit limit applies whatever the available memory is.
        mgr.set_memory_budget(MemoryBudget::default().with_max_model_mb(64), 0);
        assert_eq!(mgr.load_directory(), 0);
        mgr.set_memory_budget(MemoryBudget::default().with_max_model_mb(128), 100 * MIB);
        assert_eq!(mgr.load_directory(), 1);

        // Unknown available memory and no explicit limit: nothing to check.
        mgr.set_memory_budget(MemoryBudget::default(), 0);
        assert_eq!(mgr.load_directory(), 1);
    }

    /// A safetensors directory whose weights are `len` bytes.
    fn write_decoder_dir(root: &std::path::Path, name: &str, len: u64, config: &str) {
        let dir = root.join(name);
        fs::create_dir(&dir).expect("mkdir");
        fs::write(dir.join("config.json"), config).expect("write config.json");
        fs::File::create(dir.join("model.safetensors"))
            .and_then(|f| f.set_len(len))
            .expect("write weights");
    }

    #[test]
    fn kv_cache_estimate_warns_without_rejecting() {
        // 4 layers × 2 × 2 heads × 64 dims × 65536 positions × 4 bytes = 256 MiB.
        const CONFIG: &str = r#"{"num_hidden_layers":4,"num_attention_heads":8,
            "num_key_value_heads":2,"hidden_size":512,"max_position_embeddings":65536}"#;
        let root = tempfile::tempdir().unwrap();
        write_decoder_dir(root.path(), "decoder", 16 * MIB, CONFIG);

        let mut mgr = ModelManager::new(root.path().to_str().unwrap());
        // Plenty of room: no warning.
        mgr.set_memory_budget(MemoryBudget::default(), 1024 * MIB);
        assert_eq!(mgr.load_directory(), 1);
        assert!(mgr.warnings().is_empty());

        // 16 MiB of weights fit in 80 MiB, but not with a 256 MiB cache.
        mgr.set_memory_budget(MemoryBudget::default(), 100 * MIB);
        assert_eq!(mgr.load_directory(), 1);
        assert!(mgr.get_model("decoder").is_some());
        let [warning] = mgr.warnings() else {
            panic!("expected one warning, got {:?}", mgr.warnings());
        };
        assert!(warning.contains("'decoder'"), "{}", warning);
        assert!(warning.contains("about 256 MiB"), "{}", warning);
        assert!(warning.contains("80 MiB limit"), "{}", warning);

        // A rescan does not repeat old warnings.
        mgr.set_memory_budget(MemoryBudget::default(), 1024 * MIB);
        mgr.load_directory();
        assert!(mgr.warnings().is_empty());

        // A separate cache limit warns on its own.
        let capped = MemoryBudget {
            max_kv_cache_bytes: (64 * MIB) as usize,
            ..MemoryBudget::default()
        };
        mgr.set_memory_budget(capped, 4096 * MIB);
        mgr.load_directory();
        assert_eq!(mgr.warnings().len(), 1);
    }

    #[test]
    fn kv_cache_estimate_reads_common_config_shapes() {
        let root = tempfile::tempdir().unwrap();
        let estimate = |name: &str, config: &str| {
            write_decoder_dir(root.path(), name, 1, config);
            kv_cache_estimate(&root.path().join(name))
        };
        // head_dim given explicitly; key/value heads default to all heads.
        assert_eq!(
            estimate(
                "explicit",
                r#"{"num_hidden_layers":2,"num_attention_heads":4,"head_dim":16,
                    "max_position_embeddings":128}"#
            ),
            Some(2 * 2 * 4 * 16 * 128 * 4)
        );
        // head_dim derived from the hidden size.
        assert_eq!(
            estimate(
                "derived",
                r#"{"num_hidden_layers":2,"num_attention_heads":4,"num_key_value_heads":1,
                    "hidden_size":64,"max_position_embeddings":128}"#
            ),
            Some(2 * 2 * 16 * 128 * 4)
        );
        // Not a decoder description, not JSON, or nonsense values.
        assert_eq!(estimate("empty", "{}"), None);
        assert_eq!(estimate("garbage", "not json"), None);
        assert_eq!(
            estimate(
                "fractional",
                r#"{"num_hidden_layers":2.5,"num_attention_heads":4,"head_dim":16,
                    "max_position_embeddings":128}"#
            ),
            None
        );
        assert_eq!(kv_cache_estimate(&root.path().join("absent")), None);
    }

    #[test]
    fn oversized_safetensors_directory_is_rejected() {
        let root = tempfile::tempdir().unwrap();
        write_decoder_dir(root.path(), "big", 96 * MIB, "{}");
        let mut mgr = ModelManager::new(root.path().to_str().unwrap());
        mgr.set_memory_budget(MemoryBudget::default(), 100 * MIB);
        assert_eq!(mgr.load_directory(), 0);
        assert!(mgr.models["big"]
            .error
            .as_deref()
            .unwrap()
            .contains("model too large"));
    }

    #[test]
    fn onnx_header_check_reads_only_the_header() {
        let dir = make_temp_dir(&[("short.onnx", &[0x08, 0x07][..])]);
        assert_eq!(
            validate_onnx_header(&dir.path().join("short.onnx")),
            (false, Some("invalid ONNX magic byte".to_string()))
        );
        let (ok, reason) = validate_onnx_header(&dir.path().join("absent.onnx"));
        assert!(!ok);
        assert!(reason.unwrap().starts_with("read error"));
        // A file far larger than memory would allow is still validated.
        write_onnx_of_len(dir.path(), "sparse.onnx", 1 << 40);
        assert_eq!(
            validate_onnx_header(&dir.path().join("sparse.onnx")),
            (true, None)
        );
    }

    #[test]
    fn load_empty_directory() {
        let dir = make_temp_dir(&[]);
        let mut mgr = ModelManager::new(dir.path().to_str().unwrap());
        assert_eq!(mgr.load_directory(), 0);
        assert_eq!(mgr.model_count(), 0);
        assert!(mgr.list_models().is_empty());
    }

    #[test]
    fn load_valid_model() {
        let data = valid_onnx_bytes();
        let dir = make_temp_dir(&[("resnet.onnx", &data)]);
        let mut mgr = ModelManager::new(dir.path().to_str().unwrap());
        assert_eq!(mgr.load_directory(), 1);
        assert_eq!(mgr.model_count(), 1);

        let m = mgr.get_model("resnet").expect("model should exist");
        assert_eq!(m.name, "resnet");
        assert!(m.loaded);
        assert!(m.error.is_none());
        assert_eq!(m.file_size, data.len() as u64);
    }

    #[test]
    fn load_invalid_model() {
        let dir = make_temp_dir(&[("bad.onnx", b"not-onnx")]);
        let mut mgr = ModelManager::new(dir.path().to_str().unwrap());
        assert_eq!(mgr.load_directory(), 0);
        assert_eq!(mgr.model_count(), 0);

        // get_model filters to loaded-only, so returns None
        assert!(mgr.get_model("bad").is_none());
    }

    #[test]
    fn load_too_small_model() {
        let dir = make_temp_dir(&[("tiny.onnx", &[0x08, 0x01, 0x00])]);
        let mut mgr = ModelManager::new(dir.path().to_str().unwrap());
        assert_eq!(mgr.load_directory(), 0);
    }

    #[test]
    fn load_mixed_files() {
        let good = valid_onnx_bytes();
        let dir = make_temp_dir(&[
            ("model_a.onnx", &good),
            ("model_b.onnx", b"bad"),
            ("readme.txt", b"ignore me"),
            ("model_c.onnx", &good),
        ]);
        let mut mgr = ModelManager::new(dir.path().to_str().unwrap());
        assert_eq!(mgr.load_directory(), 2);
        assert_eq!(mgr.model_count(), 2);
        assert_eq!(mgr.list_models().len(), 2);

        assert!(mgr.get_model("model_a").is_some());
        assert!(mgr.get_model("model_b").is_none());
        assert!(mgr.get_model("model_c").is_some());
    }

    #[test]
    fn nonexistent_directory() {
        let mut mgr = ModelManager::new("/tmp/nonexistent-smallaios-test-dir-xyz");
        assert_eq!(mgr.load_directory(), 0);
    }

    #[test]
    fn model_info_fields() {
        let data = valid_onnx_bytes();
        let dir = make_temp_dir(&[("test.onnx", &data)]);
        let mut mgr = ModelManager::new(dir.path().to_str().unwrap());
        mgr.load_directory();

        let m = mgr.get_model("test").unwrap();
        assert!(m.file_path.ends_with("test.onnx"));
        assert_eq!(m.file_size, data.len() as u64);
        assert_eq!(m.kind, ModelKind::Onnx);
    }

    // ── Section 11 — safetensors directory detection ─────────────────

    /// Build a minimal safetensors directory layout under `root` with a
    /// given name. Creates `config.json` and a zero-length
    /// `model.safetensors` (content is irrelevant at discovery time).
    fn make_safetensors_dir(root: &std::path::Path, name: &str, with_index: bool) {
        let dir = root.join(name);
        std::fs::create_dir_all(&dir).expect("mkdir safetensors");
        std::fs::write(dir.join("config.json"), b"{}").expect("write config.json");
        if with_index {
            std::fs::write(
                dir.join("model.safetensors.index.json"),
                b"{\"weight_map\":{}}",
            )
            .expect("write index");
            // Add at least one shard so total size > 0.
            std::fs::write(dir.join("model-00001-of-00001.safetensors"), b"shard")
                .expect("write shard");
        } else {
            std::fs::write(dir.join("model.safetensors"), b"hello").expect("write weights");
        }
    }

    #[test]
    fn detect_single_file_safetensors_dir() {
        let root = tempfile::tempdir().expect("tempdir");
        make_safetensors_dir(root.path(), "gemma-270m", false);
        let mut mgr = ModelManager::new(root.path().to_str().unwrap());
        assert_eq!(mgr.load_directory(), 1);

        let m = mgr.get_model("gemma-270m").expect("safetensors model");
        assert_eq!(m.kind, ModelKind::Safetensors);
        assert!(m.loaded);
        assert_eq!(m.file_size, 5); // "hello"
        assert!(m.file_path.ends_with("gemma-270m"));
    }

    #[test]
    fn detect_sharded_safetensors_dir() {
        let root = tempfile::tempdir().expect("tempdir");
        make_safetensors_dir(root.path(), "gemma-31b", true);
        let mut mgr = ModelManager::new(root.path().to_str().unwrap());
        assert_eq!(mgr.load_directory(), 1);

        let m = mgr.get_model("gemma-31b").expect("sharded model");
        assert_eq!(m.kind, ModelKind::Safetensors);
        assert!(m.loaded);
        assert!(m.file_size > 0, "shard sizes must be summed");
    }

    #[test]
    fn directory_without_config_is_not_safetensors() {
        let root = tempfile::tempdir().expect("tempdir");
        let dir = root.path().join("random-dir");
        std::fs::create_dir_all(&dir).expect("mkdir");
        std::fs::write(dir.join("model.safetensors"), b"x").expect("write");
        // Missing config.json -> should NOT be detected.
        let mut mgr = ModelManager::new(root.path().to_str().unwrap());
        assert_eq!(mgr.load_directory(), 0);
    }

    #[test]
    fn directory_with_config_but_no_weights_is_not_safetensors() {
        let root = tempfile::tempdir().expect("tempdir");
        let dir = root.path().join("configless");
        std::fs::create_dir_all(&dir).expect("mkdir");
        std::fs::write(dir.join("config.json"), b"{}").expect("write");
        let mut mgr = ModelManager::new(root.path().to_str().unwrap());
        assert_eq!(mgr.load_directory(), 0);
    }

    #[test]
    fn mixed_onnx_and_safetensors_coexist() {
        let root = tempfile::tempdir().expect("tempdir");
        // ONNX file
        let onnx = valid_onnx_bytes();
        std::fs::write(root.path().join("resnet.onnx"), &onnx).expect("onnx");
        // Safetensors dir
        make_safetensors_dir(root.path(), "gemma-4-270m", false);

        let mut mgr = ModelManager::new(root.path().to_str().unwrap());
        assert_eq!(mgr.load_directory(), 2);
        assert_eq!(mgr.model_count(), 2);

        let onnx_m = mgr.get_model("resnet").expect("onnx");
        assert_eq!(onnx_m.kind, ModelKind::Onnx);
        let st_m = mgr.get_model("gemma-4-270m").expect("safetensors");
        assert_eq!(st_m.kind, ModelKind::Safetensors);
    }
}
