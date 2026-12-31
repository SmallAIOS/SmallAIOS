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
use std::sync::OnceLock;

use smallaios_container::config::MemoryBudget;
use smallaios_onnx_rt::model_verify::ModelVerifyResult;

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
    /// Whether the scan of the model directory accepted the file, so that a
    /// loader may try it. It does not mean that the model can be used; see
    /// [`ModelInfo::outcome`].
    pub loaded: bool,
    /// Why the scan did not accept the file.
    pub error: Option<String>,
    /// On-disk format of the model.
    pub kind: ModelKind,
    /// Result of the signature check, set once when the model is loaded.
    /// Read it with [`ModelInfo::verification`].
    checked: OnceLock<ModelVerifyResult>,
    /// Whether an endpoint can use the model, or why not. Set once by the
    /// loaders at start-up.
    outcome: OnceLock<Result<(), String>>,
}

impl ModelInfo {
    /// What is known about the model's signature. `NotChecked` until a
    /// loader says otherwise, so an unexamined model never looks verified.
    pub fn verification(&self) -> ModelVerifyResult {
        self.checked
            .get()
            .copied()
            .unwrap_or(ModelVerifyResult::NotChecked)
    }

    /// Record the result of the signature check. The first one stays.
    pub fn record_verification(&self, result: ModelVerifyResult) {
        let _ = self.checked.set(result);
    }

    /// `Ok` if an endpoint can use the model, else the reason. A model that no
    /// loader has reported on yet cannot be used.
    pub fn outcome(&self) -> Result<(), &str> {
        match self.outcome.get() {
            Some(Ok(())) => Ok(()),
            Some(Err(reason)) => Err(reason),
            None => Err(self.error.as_deref().unwrap_or("no loader took the model")),
        }
    }

    /// Record what [`ModelInfo::outcome`] returns. The first result stays.
    pub fn record_outcome(&self, result: Result<(), String>) {
        let _ = self.outcome.set(result);
    }
}

/// Manages ONNX model discovery and metadata tracking.
pub struct ModelManager {
    models: BTreeMap<String, ModelInfo>,
    model_dir: String,
    /// Memory budget and the available memory it applies to, in bytes.
    budget: Option<(MemoryBudget, u64)>,
    /// Total weight size of the models accepted by the last scan, in
    /// bytes: what the next model's budget check starts from.
    accepted_bytes: u64,
    /// Advisory messages from the last scan (key/value cache estimates,
    /// model name collisions).
    warnings: Vec<String>,
}

impl ModelManager {
    /// Create a new `ModelManager` that will scan the given directory.
    pub fn new(model_dir: &str) -> Self {
        Self {
            models: BTreeMap::new(),
            model_dir: model_dir.to_string(),
            budget: None,
            accepted_bytes: 0,
            warnings: Vec::new(),
        }
    }

    /// Enforce `budget` on every model discovered from now on, given
    /// `available_ram` bytes of memory (`0` when unknown).
    ///
    /// The budget covers all the models of one scan together, because
    /// every accepted model is loaded: a model is accepted only if it
    /// fits in what the models accepted before it left over. Models are
    /// considered in file-name order. One that does not fit is recorded
    /// as failed, with the reason, before any of it is read into
    /// memory. When the accepted weights fit but a model's full
    /// key/value cache might not, the model gets a warning (see
    /// [`ModelManager::warnings`]) and still loads.
    pub fn set_memory_budget(&mut self, budget: MemoryBudget, available_ram: u64) {
        self.budget = Some((budget, available_ram));
    }

    /// Advisory messages from the last [`ModelManager::load_directory`].
    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }

    /// Records an advisory message and prints it.
    fn warn(&mut self, message: String) {
        eprintln!("  WARNING: {}", message);
        self.warnings.push(message);
    }

    /// Applies the memory budget to a discovered model, counting the
    /// models already accepted in this scan.
    fn apply_budget(&self, info: &mut ModelInfo) {
        let Some((budget, available_ram)) = self.budget else {
            return;
        };
        if !info.loaded {
            return;
        }
        if let Err(e) =
            budget.check_model_with_loaded(info.file_size, self.accepted_bytes, available_ram)
        {
            eprintln!("  ERROR: not loading model '{}': {}", info.name, e);
            info.loaded = false;
            info.error = Some(e.to_string());
        }
    }

    /// Warns about every accepted decoder whose full key/value cache
    /// might not fit beside the weights of all the accepted models.
    fn warn_about_kv_caches(&mut self) {
        let Some((budget, available_ram)) = self.budget else {
            return;
        };
        let mut messages = Vec::new();
        // An ONNX file does not declare its cache geometry.
        for info in self
            .models
            .values()
            .filter(|m| m.loaded && m.kind == ModelKind::Safetensors)
        {
            let Some(kv_bytes) = kv_cache_estimate(std::path::Path::new(&info.file_path)) else {
                continue;
            };
            if let Some(w) = budget.check_kv_cache(self.accepted_bytes, kv_bytes, available_ram) {
                messages.push(format!(
                    "model '{}': a key/value cache for the full context window is about {} MiB; \
                     with {} MiB of model weights loaded that exceeds the {} MiB limit — long \
                     conversations may run out of memory",
                    info.name,
                    w.kv_cache_bytes.div_ceil(1 << 20),
                    w.model_size.div_ceil(1 << 20),
                    w.limit >> 20
                ));
            }
        }
        for message in messages {
            self.warn(message);
        }
    }

    /// Scan `model_dir` for `.onnx` files and safetensors directories,
    /// validate each, and return the number of models that loaded
    /// successfully.
    ///
    /// Each scan starts afresh: models that are no longer in the
    /// directory are forgotten. Entries are taken in file-name order.
    /// When two entries give the same model name (`granite.onnx` and a
    /// `granite/` directory) the first usable one is kept and the other
    /// is ignored with a warning.
    pub fn load_directory(&mut self) -> usize {
        self.models.clear();
        self.warnings.clear();
        self.accepted_bytes = 0;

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

        // `read_dir` order is unspecified; the budget and name
        // collisions must not depend on it.
        let mut entries: Vec<fs::DirEntry> = dir.flatten().collect();
        entries.sort_by_key(|entry| entry.file_name());

        for entry in entries {
            let found =
                build_onnx_model_info(&entry).or_else(|| build_safetensors_model_info(&entry));
            let Some(mut info) = found else {
                continue;
            };
            let taken_by = self
                .models
                .get(&info.name)
                .map(|m| (m.loaded, m.file_path.clone()));
            if let Some((true, kept)) = &taken_by {
                self.warn(format!(
                    "ignoring '{}': the model name '{}' is already used by '{}'",
                    info.file_path, info.name, kept
                ));
                continue;
            }
            self.apply_budget(&mut info);
            if let Some((_, other)) = taken_by {
                if !info.loaded {
                    // Two failures: keep the first one's reason.
                    self.warn(format!(
                        "ignoring '{}': the model name '{}' is already used by '{}'",
                        info.file_path, info.name, other
                    ));
                    continue;
                }
                self.warn(format!(
                    "model name '{}': using '{}' instead of '{}', which failed to load",
                    info.name, info.file_path, other
                ));
            }
            if info.loaded {
                self.accepted_bytes = self.accepted_bytes.saturating_add(info.file_size);
            }
            self.models.insert(info.name.clone(), info);
        }
        self.warn_about_kv_caches();
        self.model_count()
    }

    /// Look up a model that the scan accepted.
    pub fn get_model(&self, name: &str) -> Option<&ModelInfo> {
        self.models.get(name).filter(|m| m.loaded)
    }

    /// Return all models that the scan accepted.
    pub fn list_models(&self) -> Vec<&ModelInfo> {
        self.models.values().filter(|m| m.loaded).collect()
    }

    /// Count of the models that the scan accepted.
    pub fn model_count(&self) -> usize {
        self.models.values().filter(|m| m.loaded).count()
    }

    /// Whether an endpoint can use at least one model.
    pub fn any_usable(&self) -> bool {
        self.models.values().any(|m| m.outcome().is_ok())
    }

    /// Every model found by the directory scan, rejected ones included.
    pub fn discovered(&self) -> impl Iterator<Item = &ModelInfo> {
        self.models.values()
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
    // `fs::metadata` follows symbolic links, as reading the model will;
    // `DirEntry::metadata` would give the size of the link itself.
    let (file_size, loaded, error) = match fs::metadata(&path) {
        Ok(md) => {
            let (loaded, error) = validate_onnx_header(&path);
            (md.len(), loaded, error)
        }
        // A size of zero would pass any budget: fail the model instead.
        Err(e) => (0, false, Some(format!("stat error: {}", e))),
    };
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
        checked: OnceLock::new(),
        outcome: OnceLock::new(),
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
        checked: OnceLock::new(),
        outcome: OnceLock::new(),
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
                // Follow symbolic links, as the loader will, and do not
                // count a shard that cannot be measured as empty.
                match fs::metadata(&p) {
                    Ok(md) => total = total.saturating_add(md.len()),
                    Err(e) => {
                        let shard = entry.file_name();
                        return (0, Some(format!("stat {}: {}", shard.to_string_lossy(), e)));
                    }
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

        // An explicit limit applies whatever the available memory is,
        // and unknown memory is not reported as none.
        mgr.set_memory_budget(MemoryBudget::default().with_max_model_mb(64), 0);
        assert_eq!(mgr.load_directory(), 0);
        let reason = mgr.models["model"].error.as_deref().unwrap();
        assert!(reason.contains("64 MiB memory budget"), "{}", reason);
        assert!(reason.contains("(available memory unknown)"), "{}", reason);
        assert!(!reason.contains("0 MiB available"), "{}", reason);
        mgr.set_memory_budget(MemoryBudget::default().with_max_model_mb(128), 100 * MIB);
        assert_eq!(mgr.load_directory(), 1);

        // Unknown available memory and no explicit limit: nothing to check.
        mgr.set_memory_budget(MemoryBudget::default(), 0);
        assert_eq!(mgr.load_directory(), 1);
    }

    #[test]
    fn budget_is_shared_by_the_models_of_one_scan() {
        let dir = make_temp_dir(&[]);
        write_onnx_of_len(dir.path(), "a.onnx", 70 * MIB);
        write_onnx_of_len(dir.path(), "b.onnx", 70 * MIB);
        write_onnx_of_len(dir.path(), "c.onnx", 8 * MIB);

        let mut mgr = ModelManager::new(dir.path().to_str().unwrap());
        // 80 MiB for all of them: `a` (70), not `b` (140), then `c` (78).
        mgr.set_memory_budget(MemoryBudget::default(), 100 * MIB);
        assert_eq!(mgr.load_directory(), 2);
        assert!(mgr.get_model("a").is_some());
        assert!(mgr.get_model("b").is_none());
        assert!(mgr.get_model("c").is_some());
        assert_eq!(mgr.accepted_bytes, 78 * MIB);

        let reason = mgr.models["b"].error.as_deref().unwrap();
        assert!(reason.contains("model too large: 70 MiB"), "{}", reason);
        assert!(
            reason.contains(
                "does not fit in the 80 MiB memory budget with 70 MiB of models already accepted"
            ),
            "{}",
            reason
        );

        // The total starts again with each scan.
        assert_eq!(mgr.load_directory(), 2);
        assert_eq!(mgr.accepted_bytes, 78 * MIB);
    }

    #[test]
    fn kv_cache_warning_counts_every_accepted_model() {
        // 256 MiB of cache, as in `kv_cache_estimate_warns_without_rejecting`.
        const CONFIG: &str = r#"{"num_hidden_layers":4,"num_attention_heads":8,
            "num_key_value_heads":2,"hidden_size":512,"max_position_embeddings":65536}"#;
        let root = tempfile::tempdir().unwrap();
        write_decoder_dir(root.path(), "decoder", 16 * MIB, CONFIG);

        let mut mgr = ModelManager::new(root.path().to_str().unwrap());
        // About 819 MiB of budget: 16 + 256 fit.
        mgr.set_memory_budget(MemoryBudget::default(), 1024 * MIB);
        assert_eq!(mgr.load_directory(), 1);
        assert!(mgr.warnings().is_empty());

        // With 600 MiB of another model beside it, 616 + 256 do not —
        // even though that model sorts after the decoder.
        write_onnx_of_len(root.path(), "other.onnx", 600 * MIB);
        assert_eq!(mgr.load_directory(), 2);
        let [warning] = mgr.warnings() else {
            panic!("expected one warning, got {:?}", mgr.warnings());
        };
        assert!(warning.contains("'decoder'"), "{}", warning);
        assert!(
            warning.contains("616 MiB of model weights loaded"),
            "{}",
            warning
        );
    }

    #[cfg(unix)]
    #[test]
    fn budget_measures_the_target_of_a_symlinked_model() {
        use std::os::unix::fs::symlink;
        let blobs = make_temp_dir(&[]);
        write_onnx_of_len(blobs.path(), "blob", 96 * MIB);
        let dir = make_temp_dir(&[]);
        symlink(blobs.path().join("blob"), dir.path().join("big.onnx")).unwrap();
        symlink(
            blobs.path().join("absent"),
            dir.path().join("dangling.onnx"),
        )
        .unwrap();

        let mut mgr = ModelManager::new(dir.path().to_str().unwrap());
        mgr.set_memory_budget(MemoryBudget::default(), 100 * MIB);
        assert_eq!(mgr.load_directory(), 0);

        let big = &mgr.models["big"];
        assert_eq!(big.file_size, 96 * MIB);
        assert!(big.error.as_deref().unwrap().contains("model too large"));
        // A model that cannot be measured fails; it is not "0 bytes".
        let dangling = &mgr.models["dangling"];
        assert!(!dangling.loaded);
        let reason = dangling.error.as_deref().unwrap();
        assert!(reason.starts_with("stat error"), "{}", reason);
    }

    #[cfg(unix)]
    #[test]
    fn budget_measures_the_targets_of_symlinked_shards() {
        use std::os::unix::fs::symlink;
        let blobs = make_temp_dir(&[]);
        write_onnx_of_len(blobs.path(), "blob", 96 * MIB);
        let root = tempfile::tempdir().unwrap();
        let sharded = |name: &str, target: &str| {
            let dir = root.path().join(name);
            fs::create_dir(&dir).unwrap();
            fs::write(dir.join("config.json"), "{}").unwrap();
            fs::write(dir.join("model.safetensors.index.json"), "{}").unwrap();
            symlink(
                blobs.path().join(target),
                dir.join("model-00001-of-00001.safetensors"),
            )
            .unwrap();
        };
        sharded("big", "blob");
        sharded("broken", "absent");

        let mut mgr = ModelManager::new(root.path().to_str().unwrap());
        mgr.set_memory_budget(MemoryBudget::default(), 100 * MIB);
        assert_eq!(mgr.load_directory(), 0);

        let big = &mgr.models["big"];
        assert_eq!(big.file_size, 96 * MIB);
        assert!(big.error.as_deref().unwrap().contains("model too large"));
        let broken = &mgr.models["broken"];
        assert!(!broken.loaded);
        let reason = broken.error.as_deref().unwrap();
        assert!(
            reason.starts_with("stat model-00001-of-00001.safetensors"),
            "{}",
            reason
        );
    }

    #[test]
    fn same_name_models_do_not_overwrite_each_other() {
        let root = tempfile::tempdir().unwrap();
        write_onnx_of_len(root.path(), "granite.onnx", 96 * MIB);
        write_decoder_dir(root.path(), "granite", 16 * MIB, "{}");

        let mut mgr = ModelManager::new(root.path().to_str().unwrap());
        mgr.set_memory_budget(MemoryBudget::default(), 100 * MIB);
        // The returned count is the number of models that can be used.
        assert_eq!(mgr.load_directory(), 1);
        assert_eq!(mgr.model_count(), 1);
        let kept = mgr.get_model("granite").expect("the model that fits");
        assert_eq!(kept.kind, ModelKind::Safetensors);
        assert_eq!(mgr.accepted_bytes, 16 * MIB);
        let [warning] = mgr.warnings() else {
            panic!("expected one warning, got {:?}", mgr.warnings());
        };
        assert!(warning.contains("granite.onnx"), "{}", warning);
        assert!(warning.contains("already used"), "{}", warning);

        // A usable model replaces a failed one of the same name.
        let root = tempfile::tempdir().unwrap();
        fs::create_dir(root.path().join("m")).unwrap();
        fs::write(root.path().join("m/config.json"), "{}").unwrap();
        fs::write(root.path().join("m/model.safetensors.index.json"), "{}").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(
            root.path().join("absent"),
            root.path().join("m/model-00001-of-00001.safetensors"),
        )
        .unwrap();
        fs::write(root.path().join("m.onnx"), valid_onnx_bytes()).unwrap();
        let mut mgr = ModelManager::new(root.path().to_str().unwrap());
        assert_eq!(mgr.load_directory(), 1);
        #[cfg(unix)]
        {
            assert_eq!(mgr.get_model("m").unwrap().kind, ModelKind::Onnx);
            assert_eq!(mgr.warnings().len(), 1);
        }
    }

    #[test]
    fn rescan_forgets_models_that_are_gone() {
        let dir = make_temp_dir(&[("gone.onnx", &valid_onnx_bytes()[..])]);
        let mut mgr = ModelManager::new(dir.path().to_str().unwrap());
        assert_eq!(mgr.load_directory(), 1);
        fs::remove_file(dir.path().join("gone.onnx")).unwrap();
        assert_eq!(mgr.load_directory(), 0);
        assert!(mgr.get_model("gone").is_none());
        assert!(mgr.models.is_empty());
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
        let found: Vec<_> = mgr
            .discovered()
            .map(|m| (m.name.as_str(), m.loaded))
            .collect();
        assert_eq!(found, [("bad", false)]);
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
