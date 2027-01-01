# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.3.0] - 2027-01-02

Each line is the title of a commit, as it was written that day. What works, what is only a
library, and the full list of breaking changes are in the
[release notes](docs/releases/v0.3.0.md).

### Added

- **tools:** Add ONNX model coverage probe (#87)
- **onnx-rt:** Add Phase 1 transformer ops + operator inventory machinery (#77)
- **onnx-rt:** Add Phase 1 vision transformer ops (#76)
- **onnx-rt:** Implement generative-llm-v1 (Phase 2: sub-graph executor, generative ops, i8 GEMM) (#89)
- **onnx-rt:** Implement microsoft-fused-ops-v1 (Llama/Gemma/DeepSeek unblock) (#94)
- **onnx-rt:** Implement graph-attr-parser-v1 (on-disk If/Loop/Scan) (#95)
- **onnx-rt:** Add KV cache compression module (TurboQuant + low-rank K) (#97)
- **apple:** Implement Metal Tier 1 — dispatch plumbing + 11 GPU operators (#103)
- **apple:** Add Tier 2 MSL kernels for transformer ops (#104)
- **apple:** Wire Tier 2 MSL kernels through Metal dispatch (8 ops) (#105)
- **onnx-rt:** Arm64-gpu-container-v1 — full CUDA inference stack for DGX Spark (#106)
- **onnx-rt:** Safetensors-model-loader-v1 — Gemma 4 on DGX Spark (§1–§9) (#107)
- **onnx-rt:** Hybrid GPU vision pipeline (418× ResNet-50) + 4 DGX optimization proposals (#116)
- **onnx-rt:** Transformer GPU kernels for Gemma/Llama/Qwen end-to-end inference (#108)
- **onnx-rt:** Cuda-graphs-v1 — capture per-inference op sequence as one cudaGraphLaunch (#118)
- **onnx-rt:** Async-multistream-v1 — overlap H2D/compute/D2H via 3 CUDA streams (#120)
- **container:** Jetson-orin-container-v1 — Jetson Orin GPU + cuda fix (#124)
- **arch/aarch64:** Unikernel-orin-bringup-v1 phase 1 — KVM smoke on Orin (#132)
- **arch/aarch64:** Unikernel-orin-bringup-v1 phase 2b — linker + Tegra234 platform constants (#134)
- **arch/aarch64:** Unikernel-orin-bringup-v1 phase 2c — UEFI entry scaffolding (#135)
- **arch/aarch64:** Unikernel-orin-bringup-v1 phase 2d — first observable signal (#139)
- **arch/aarch64:** Unikernel-orin-bringup-v1 phase 2e — ExitBootServices + kernel_main handoff (#140)
- **arch/aarch64:** Unikernel-orin-bringup-v1 phase 2e-output — kernel runs end-to-end on Orin (interim mode) (#141)
- **fs:** BlockDevice trait + virtio-blk + sector emulation (embedded-filesystem-v1 phase 1) (#151)
- **security:** Blake2b + Argon2id (management-login-v1 phase 1) (#150)
- **auth:** Shadow parser + role enum + tier selection (management-login-v1 phase 2) (#152)
- **fs:** GPT partition table + protective MBR + v1 layout (embedded-filesystem-v1 phase 2) (#153)
- **fs:** FlashDevice + littlefs v2.x read path + mock device (embedded-flash-fs-v1 phase 1) (#154)
- **fs:** Squashfs 4.0 read + 4 decompressors + manifest verify (embedded-filesystem-v1 phase 3) (#155)
- **fs:** Littlefs write path + wear-leveling + atomic rename + fsync (embedded-flash-fs-v1 phase 2) (#156)
- **fs:** A/B boot pointer + bsdiff delta applier (embedded-filesystem-v1 phase 4) (#158)
- **fs:** /flash/ VFS mount + first-boot format-on-presence + fadvise (embedded-flash-fs-v1 phase 3) (#159)
- **kernel:** Auth syscalls 0x90-0x95 + session table + sweeper (management-login-v1 phase 3) (#157)
- **fs:** F2FS read-only + Linux 6.6 LTS feature set (embedded-filesystem-v1 phase 5) (#163)
- **fs:** Overlay merge logic + whiteout/opaque/reserved-suffix (embedded-overlay-v1 phase 1) (#164)
- **auth:** TTY console-login + recovery boot arg + ReadOptions (management-login-v1 phase 4) (#162)
- **mgmt:** Config + ConfigSurface trait + apply lifecycle (management-login-v1 phase 5) (#165)
- **fs:** Mount machinery + LRU cache + write-coalescing + integrity (embedded-filesystem-v1 phase 6) (#166)
- **fs:** F2FS write path + checkpoint commit + atomic rename + KernelAtomicWriter (embedded-filesystem-v1 phase 7) (#167)
- **fs:** Fsync polish + boot_success syscall + watchdog + interop CI (embedded-filesystem-v1 phases 8+10) (#170)
- **mgmt:** TOML loader + universal-exposure CI walker (management-login-v1 phase 6) (#169)
- **fs:** Overlay write path + F2fsUpperLayer + SHA-3 sidecar + conflict detection (embedded-overlay-v1 phase 2) (#171)
- **kernel:** Model_add (0x36) + model_remove (0x37) syscalls + advisory lock + RBAC (embedded-overlay-v1 phase 3) (#172)
- **mgmt:** Zenoh admin keyspace + bearer-token wrapper + per-identity caps (management-login-v1 phase 7) (#173)
- **fs:** F2FS GC sophistication — SSA live-block relocation + multi-victim + age heuristics (embedded-filesystem-v1 phase 9) (#174)
- **mgmt:** Zenoh telemetry keyspace + per-key cadence + adaptive thresholds (management-login-v1 phase 8) (#179)
- **security:** TOTP RFC 6238 second factor + auth_totp_setup syscall (management-login-v1 phase 9) (#180)
- **fs:** Wire GC v2 + overlay boot cleanup + conflict scan into mount path (embedded-filesystem-v1 integration) (#181)
- **mgmt:** Audit chain + signed checkpoints + denial audit (management-login-v1 phase 10 — FINAL) (#182)
- **mgmt:** Zenoh admin verbs for model_add/remove/list + streaming upload (embedded-overlay-v1 phase 4) (#183)
- **fs:** Full ML-DSA-65 signature integrity policy + load-time enforcement (embedded-overlay-v1 phase 5) (#185)
- **security:** Spec-exec-mitigations-v1 — Phase 1 audit + Phase 5/6 + CI (spine) (#208)
- **arch/riscv64:** Spec-exec-mitigations-v1 Phase 4 — fence.i scaffolding + Zicfilp planning (#209)
- **arch/aarch64:** Spec-exec-mitigations-v1 Phase 3 — CSV2/CSV3 detection + CSDB/DSB barriers (#210)
- **arch/x86_64:** Spec-exec-mitigations-v1 Phase 2 — Retpoline/SLH/IBRS/IBPB/LFENCE (#211)
- **audit-export:** Verifiable-audit-log-v1 (immudb bridge)
- **arch/aarch64:** Unikernel-orin-bringup-v1 phase 2 — GICv3 module extraction + feature-gate (2.13, 2.14)
- **tls-client:** TLS 1.3 handshake state machine + real RFC 8446 key schedule (#217)
- **tls-client:** X.509v3 parser, trust store + chain verifier (tls-tcp-client-v1 phase 5/6) (#223)
- **tls-client:** Std-IO adapter TcpTlsStream (tls-tcp-client-v1 phase 7) (#224)
- **security:** ECDSA-P256 signature verification (security-ecdsa-p256-v1) (#227)
- **security:** RSA-PSS signature verification + SHA-512 (security-rsa-pss-v1) (#230)
- [**breaking**] **onnx-rt:** Validate SessionConfig eagerly at Session::new (session-config-eager-validation-v1) (#229)
- **tls-client:** Verify ECDSA-P256 + RSA-PSS chains & CertificateVerify (tls-tcp-client-v1 task 5.5) (#231)
- **tls-client:** Cert-chain cross-vector corpus + live-validated real-endpoint e2e (tls-tcp-client-v1 tasks 5.8, 7.6) (#239)
- **container:** Wire tls-client into audit-export transport (tls-tcp-client-v1 Phase 8) (#249)
- **tls-client:** Test-harness mock server, full-handshake e2e, GOAWAY on server push, fuzz + docs (tls-tcp-client-v1 complete) (#253)
- **tls-client/net:** Native immudb TLS interop and HPACK Huffman decoding (#274)
- **mgmt:** Committed-record ring subscriber, shared host identity and immudb_state telemetry field (#275)
- **audit-export:** Verified immudb writer, consistency proofs, D16 handoff and 1,024-entry cap (#276)
- **container:** Production audit-export runtime and management console (#277)
- **container:** Ship HTTP service audit events through the exporter (#278)
- **container:** Rotate the audit log and bound start-up replay (#282)
- **arch-aarch64:** Exception vectors and a 1000 Hz timer tick under QEMU (#285)
- **onnx-rt:** LLM chat endpoints and Granite on CPU (M0) (#271)
- **arch-aarch64:** Run at EL1 with a timer tick on Tegra234 (#289)
- **security:** Replay official vectors for hashes, curves and RSA-PSS
- [**breaking**] **arch-aarch64:** Fan control, temperature limits and boot screen on the Orin (#295)
- **arch-aarch64:** Granite answers a prompt on the bare Orin NX, CPU only (#296)
- **arch-nvidia:** Granite with its matrix products on the Orin NX GPU, without Linux (#301)
- **scripts:** List the licences of the crates in the released binaries

### Changed

- **onnx-rt:** Reduce cognitive complexity below 15 on three hotspots (#186)
- **kernel:** Reduce cognitive complexity below 15 on three SonarCloud hotspots in auth + argon2id (#187)
- **onnx-rt:** Reduce cognitive complexity below 15 on executor.rs hotspots (#190)
- **onnx-rt:** Reduce cognitive complexity below 15 on gpu_executor hotspots (#191)
- **onnx-rt:** Reduce cognitive complexity below 15 on cuda dispatch + conv + kernels (#192)
- **container:** Reduce cognitive complexity below 15 on container hotspots (#193)
- **onnx-rt:** Reduce cognitive complexity below 15 in ops submodule (control_flow, generative, normalization, activations, transformer) (#195)
- **onnx-rt:** Reduce cognitive complexity below 15 on operators.rs hotspots (#196)
- **onnx-rt:** Reduce cognitive complexity below 15 in model_loader + metal_dispatch + dhcp (#194)
- **bus:** Reduce code duplication across {arinc664,ccsds,dds,spacewire,mil1553} adapters (#197)
- **kernel:** Reduce code duplication in mem + syscall::memory (#198)
- **onnx-rt:** Reduce code duplication in cuda descriptors + kv_cache + kv_compression (#199)
- **onnx-rt:** Reduce cognitive complexity below 15 in ops/shape_data + ops/reduction + ops/math + sub_executor (#205)
- **onnx-rt:** Reduce cognitive complexity below 15 in ops/vision + ops/data_select (#206)
- **onnx-rt:** Reduce cognitive complexity below 15 in ops/microsoft + ops/recurrent (#207)

### Documentation

- **openspec:** Add ONNX full coverage roadmap (#75)
- **openspec:** Draft generative-llm-v1 (Phase 2) (#80)
- **tools:** Empirically validate Phase 1/2 coverage against real ONNX models (#88)
- **openspec:** Draft graph-attr-parser-v1 (on-disk If/Loop/Scan) (#90)
- **openspec:** Draft microsoft-fused-ops-v1 (Llama/Gemma/DeepSeek unblock) (#91)
- **openspec:** Draft kv-cache-quantization-v1 (TurboQuant + low-rank K) (#93)
- **openspec:** Add llm-api-translation-v1 for OpenAI + Anthropic API compatibility (#102)
- **openspec:** Propose formal-proving-and-redteam-v1 (3-phase roadmap) (#122)
- **openspec:** Propose unikernel-orin-bringup-v1 (#130)
- **openspec:** Management foundation scaffolding (login + 6 follow-ons) (#145)
- **openspec:** Scaffold embedded-filesystem-v1 (squashfs A/B + F2FS RW) (#146)
- **openspec:** Scaffold embedded-overlay-v1 (writable layer on /models/) (#147)
- **openspec:** Scaffold embedded-flash-fs-v1 (littlefs for raw flash) (#148)
- **jetson:** Unikernel-orin-bringup-v1 phase 2g — Orin UEFI USB-boot quickstart (#143)
- Cross-cutting roadmap for advanced features (DO-178C DAL A + confidential AI edge) (#200)
- **openspec:** Propose boot Root-of-Trust + attestation roadmap (boot-rot, op-tee, remote-attestation, confidential-compute) (#204)
- **openspec:** Propose memory-safety + DMA-isolation roadmap (tegra-smmu, mte-pac, spec-exec, ecc, cheri) (#203)
- **openspec:** Propose deterministic scheduling + watchdog/lockstep safety roadmap (#201)
- **openspec:** Propose scale-out + datacenter roadmap (numa, persistent-memory, gpu-mig, tsn) (#202)
- Fix Documentation workflow verification path and refresh stale CLAUDE.md (#220)
- **security:** Implement crypto-validation-strategy-v1 policy (#228)
- **ci:** Correct gate/advisory classification, add gate-parity check (#248)
- **openspec:** Propose zenoh-telemetry-transport-v1, owner of audit-fingerprint publication (#273)
- **openspec:** Plan the move to CNSA 2.0 post-quantum algorithms
- **openspec:** Propose openspec-layout-cleanup-v1
- **openspec:** Move specs and the original design out of smallaios-kernel
- **openspec:** Convert the moved specs to the main spec format
- **openspec:** Merge the two docker-gpu-runtime specs
- Mark the original design as history and list its replacements
- **openspec:** Repair references to openspec/smallaios-kernel
- **openspec:** Record merge differences and unmet requirements
- **openspec:** Write purposes and split long requirements (first half)
- **openspec:** Write purposes and split long requirements (second half)
- **openspec:** Say in the purposes what is not in place yet
- **openspec:** Bring the layout cleanup record up to date
- **openspec:** Plan codeql-open-alerts-v1
- Record the owner's go for the dismissal of alerts 197 and 198
- **security:** Describe the protections that run today
- State what runs today and check the numbers in CI
- **architecture:** Redraw the diagrams for what runs today
- Correct the boot states, the crypto marks and stale numbers
- **openspec:** Split the PQC plan so that its first phases can finish alone
- **crypto:** Add the inventory of cryptographic uses
- **security:** Say what the cryptography does and does not do
- **openspec:** Tick the final check of security-honest-refusal-v1
- **openspec:** Move the PQC vectors and oracles out of the red-team plan
- **security:** State what ML-KEM-768 and ML-DSA-65 do after the repair
- **openspec:** Record the final checks of pqc-fips-conformance-v1
- Refresh the diagram link and comments after the review fixes
- **openspec:** Record the review of phases 0A and 0B
- **openspec:** Record the owner's answers of 2026-12-31 on crypto checks, TLS and old PQC data
- Follow develop with the model count and the crypto inventory
- **security:** List the checksums of the Orin GPU code in the crypto inventory
- **security:** Complete the crypto inventory and the CI notes
- The GPU on the bare Orin is on develop and answered on the board
- **openspec:** Plan a speed comparison with third-party LLM hosts on the Orin NX
- **openspec:** Plan the way to v0.3.0
- Bring the status texts up to date with develop after #295 and #296
- **openspec:** Record merge groups 1 to 3 and the preparation of group 5
- **jetson:** Keep an Orin NX on a J401 carrier away from MAXN SUPER
- **openspec:** Record package 2 and the state of task 5.2
- **container:** Say that the health check fails on a busy server
- **openspec:** Record the review of package 2 and add a spec delta
- **release:** Draft of the notes for v0.3.0
- **release:** Runbook for the order with a rehearsal and a draft
- **openspec:** Record package 4 of the release plan
- **release:** Correct the runbook and the notes after a review
- **openspec:** Record the review of package 4 and what the rehearsal needs
- **openspec:** Compare NVIDIA's licence texts with the release plan (task 5.5)
- **openspec:** Tick the plan tasks that are done, with their evidence
- **orin:** From download to first answer (task 5.3)
- **orin:** Try the board guide word for word, and correct it (task 5.4)
- **orin:** Correct the board guide after its review
- **openspec:** Untick task 5.4 and correct counts, a quote and the runbook
- **security:** Name the release scripts in the crypto inventory
- **release:** Finish the notes for v0.3.0
- **openspec:** State of each row of the v0.3.0 gap table
- **openspec:** Tick 1.4, 1.5 and 4.1 of the v0.3.0 plan with their evidence

### Fixed

- **onnx-rt:** Support tensor-valued AttributeProto for Constant ops (#79)
- **onnx-rt:** Treat initializer tensors as implicitly available in graph builder (#99)
- **onnx-rt:** Harden protobuf decoder for real-world ONNX exports (#98)
- **apple:** Metal-operator-kernels-v1 followups — Tier 2 GPU exec, benches, docs (#109)
- Clarify spec-exec/docs language and harden disasm audit script arg handling (#212)
- **ci:** Repair chronically-failing scheduled Miri and Docker GPU jobs (#218)
- **ci:** Cover auth/mgmt/fs/xtask in CI and fix mgmt toml oracle features (#219)
- **build:** Make arch-check able to fail and dsm-analyze write real metrics (#232)
- **security:** Ed25519 uses real SHA-512 per RFC 8032 (was SHAKE256 substitute) (#238)
- **openspec:** Restore ci-test-matrix requirement visibility (#245)
- **deps:** Clear cargo-deny advisories (ctutils 0.4.9, serde_json 1.0.157) (#272)
- **audit-export:** Keep exporting through lost connections and immudb restarts (#279)
- **security:** Keep secrets out of Debug output and use a CodeQL policy that works
- **security:** Redact admin responses, tokens and kernel command lines in Debug
- **security:** Refuse to seed the random generator without a source
- [**breaking**] **onnx-rt:** Refuse model signatures that nobody can check
- **ipc,bus:** Refuse TLS and DDS security that check nothing
- [**breaking**] **net:** Refuse QUIC connections, keys and packet protection
- [**breaking**] **mgmt:** Refuse signed audit checkpoints without a signer
- [**breaking**] **security:** Refuse policy blobs whose signature nobody checks
- [**breaking**] **security:** Refuse signatures for images, audit batches and build records
- [**breaking**] **kernel,auth:** Refuse Root calls and presence that nobody proved
- **security:** Correct conformance claims in code and specs
- [**breaking**] **security:** Make ML-KEM-768 follow FIPS 203
- [**breaking**] **security:** Make ML-DSA-65 follow FIPS 204
- **security:** Bound the inverse transform of ML-DSA-65 in 32 bits
- [**breaking**] **container:** Report refused models as not loaded and check the boot settings
- [**breaking**] **fs:** Refuse overlay models under require_signed
- **security:** Correct the last wrong claims and ban further C crypto crates
- **onnx-rt:** Build the cuda session with safetensors again (#302)
- **security:** Keep secrets out of Debug output, with true status documents, the OpenSpec layout cleanup and the plan for v0.3.0 (#303)
- **container:** Health check, /metrics and CAN log report what really happens, with four smaller honesty repairs (#306)
- **container:** Let --health-check ask the running server
- **container:** Report counted values at /metrics
- **container:** Say that the CAN routing file is not read
- **scripts:** Build with just in the two QEMU test scripts
- **arch-nvidia:** Remove the firmware licence text that had no source
- **container:** Describe inference_requests_total as it is counted
- **scripts:** Pass the QEMU tests on one exact line, not on words
- **scripts:** Close four gaps in the release check
- **release:** Refuse bytes appended to a text or outside the entries of the Orin archive
- **ci:** Release.yml had the key defaults twice, so GitHub did not start it
- **release:** Read cargo's crate list without colour codes

### Performance

- **security:** Cut the stack use of ML-DSA-65 and measure it

## [0.2.1] - 2026-04-11

### Changed

- **sched:** Extract scheduler types into shared sched-types crate

### Documentation

- **openspec:** Add sched-types-crate-v1 to resolve type duplication
- **openspec:** Add model-inference-e2e-test-v1

## [0.2.0] - 2026-04-11

### Fixed

- **release:** Use just instead of make in pre-release hook

