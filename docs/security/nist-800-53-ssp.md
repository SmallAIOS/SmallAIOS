# SmallAIOS System Security Plan (SSP)

## NIST SP 800-53 Rev 5 Control Mapping

**Document Version:** 1.1
**Date:** 2026-12-30 (first version: 2026-02-10)
**Classification:** Internal
**System Name:** SmallAIOS — Minimal Secure OS for AI Inference

> **Read this first.** Version 1.0 marked many controls as "Implemented"
> although the code exists only as a library that no program calls. Version 1.1
> states what runs on the `develop` branch. The most important gaps:
>
> - The container serves **plain HTTP without login** on all interfaces. There is
>   no TLS server and no mutual TLS. Put a proxy that ends TLS and checks clients
>   in front of it.
> - QUIC, DDS security and TLS in the `ipc` crate have **no cryptography** and
>   return an error. No program uses them.
> - ML-KEM-768 and ML-DSA-65 **do not follow FIPS 203 and FIPS 204 yet**: they
>   fail the NIST vectors and work only with themselves. The change
>   `pqc-fips-conformance-v1` repairs this. They are also below the CNSA 2.0
>   parameter sets (ML-KEM-1024, ML-DSA-87), which `pqc-cnsa2-migration-v1` plans.
> - The role check of the kernel syscalls is **off**. Only the three calls for the
>   role Root are refused, because no session can prove a role yet.
> - No bare-metal kernel starts networking, tasks or the security subsystem yet.

### Status Values

| Status | Meaning |
|--------|---------|
| Implemented | Runs today, or is a process or document that exists |
| Partial | A part runs today; the text says which part |
| Library only | Code and unit tests exist, but no program calls the code. It gives no protection today |
| Planned | Not implemented |
| Inherited | Provided by the organization, the facility or the host |

"Feature `audit-export`" below means a container built with that Cargo feature.
It is off by default.

---

## 1. System Boundary Description

SmallAIOS is a unikernel operating system purpose-built for AI inference workloads.
It operates in a single address space. Capability-based access control is
enforced in the kernel syscalls only; the container does not use it.

### Components

| Component | Crate | Purpose |
|-----------|-------|---------|
| Kernel | `smallaios-kernel` | Memory management, scheduler, syscall interface |
| Security | `smallaios-security` | Capability system, PQC crypto, audit, monitoring |
| ONNX Runtime | `smallaios-onnx-rt` | ONNX model parser and inference execution |
| IPC | `smallaios-ipc` | Zenoh-inspired pub/sub messaging |
| Network | `smallaios-net` | IPv4/IPv6, TCP/UDP native network stack (library; the container uses the sockets of the host) |
| POSIX | `smallaios-posix` | Minimal POSIX compatibility layer |
| Container | `smallaios-container` | Entry point, configuration, health, metrics |
| Arch/x86_64 | `smallaios-arch-x86_64` | x86-64 HAL: boot, GDT, IDT, APIC, paging |
| Arch/aarch64 | `smallaios-arch-aarch64` | ARM64 HAL: boot, GICv3, paging, SVE, PSCI |
| Arch/nvidia | `smallaios-arch-nvidia` | GPU HAL: PCIe, GPU init, compute, DMA |

### External Interfaces

- **Network, inbound (works):** plain HTTP/1.1 on `0.0.0.0:8080` for inference, chat,
  health and metrics. No TLS, no login (`container/src/main.rs`, `container/src/server.rs`)
- **Network, outbound (works, feature `audit-export`):** TLS 1.3 client to an immudb
  server, with a pinned trust anchor and a bearer token (`tls-client/`)
- **GPU (works, feature `cuda`):** through the CUDA driver of the host. SmallAIOS does
  not program an IOMMU
- **Zenoh-style IPC (library only):** pub/sub messaging (`smallaios/v1/*` key expressions)
- **Bus Protocols (library only, the container uses an in-process test controller):** CAN, ARINC 429, ARINC 664, MIL-STD-1553, SpaceWire, CCSDS

---

## 2. Control Family Mapping

### AC — Access Control

| Control | Title | Status | SmallAIOS Mechanism | Evidence |
|---------|-------|--------|---------------------|----------|
| AC-2 | Account Management | Partial | Feature `audit-export`: named users with roles for the management console. The HTTP API has no accounts. Task identity exists in the kernel, but no kernel starts tasks yet | `auth/`, `container/src/management_console/`, `security/src/capability.rs` |
| AC-3 | Access Enforcement | Partial | Capability checks run in the memory and system syscalls of the kernel library. The container does not call them, so HTTP requests are not checked | `kernel/src/state.rs` (`check_capability`), `kernel/src/syscall/`; `CapabilitySecurity.tla` has no `.cfg` and is not run in CI |
| AC-4 | Information Flow Enforcement | Library only | Resource access matrix and flow rules exist as tables. No program enforces them; the ONNX runtime is not separated from the network in the container | `security/src/boundary/data_flow_auth.rs`, Lean 4 `InformationFlow.lean` (not run in CI) |
| AC-5 | Separation of Duties | Library only | Task types (SYSTEM, IPC, INFERENCE) have different privilege sets in the rule table. No program enforces it | `security/src/boundary/` |
| AC-6 | Least Privilege | Library only | Capabilities carry minimal permissions and delegation cannot escalate. Unit tests only; no kernel starts tasks yet | `security/src/capability.rs` |
| AC-7 | Unsuccessful Logon Attempts | Partial | Feature `audit-export`: lockout after failed console logins. The capability denial rate tracker is library only | `container/src/management_console/mod.rs`, `security/src/monitoring/rate_tracker.rs` |
| AC-10 | Concurrent Session Control | Library only | Connection limits per trust boundary (Network: 256, K8s: 16) are constants that no server reads. The HTTP server handles one connection at a time | `security/src/boundary/trust_boundaries.rs`, `container/src/server.rs` |
| AC-12 | Session Termination | Partial | Feature `audit-export`: idle timeout of console sessions. HTTP read and write timeouts. The task watchdog is library only | `container/src/management_console/mod.rs`, `container/src/server.rs`, `kernel/src/sched/executor.rs` |
| AC-14 | Permitted Actions Without Identification | Planned | Today every HTTP request is served without identification. Which actions may stay anonymous (for example health probes) must be decided | `container/src/main.rs` |

### AT — Awareness and Training

| Control | Title | Status | Mechanism |
|---------|-------|--------|-----------|
| AT-1 | Policy and Procedures | Planned | Security governance documentation (see Section 2.1) |
| AT-2 | Literacy Training and Awareness | Inherited | Organizational responsibility |

### AU — Audit and Accountability

| Control | Title | Status | SmallAIOS Mechanism | Evidence |
|---------|-------|--------|---------------------|----------|
| AU-2 | Event Logging | Partial | Feature `audit-export`: container start and stop, HTTP requests, console sessions and commands. The wider event taxonomy is library only. The default build writes no audit log | `mgmt/src/audit/`, `container/src/audit_export_runtime/events.rs`, `security/src/audit/taxonomy.rs` |
| AU-3 | Content of Audit Records | Partial | The records of feature `audit-export` are written. The format with task and capability IDs is library only | `mgmt/src/audit/`, `security/src/audit/entry.rs` |
| AU-6 | Audit Record Review, Analysis, and Reporting | Partial | Feature `audit-export`: export to an immudb server. The Zenoh export and the security metrics are library only; `/metrics` returns fixed values | `container/src/audit_export_runtime/`, `container/src/handlers.rs` (`handle_metrics`), `security/src/audit/ipc_export.rs` |
| AU-8 | Time Stamps | Partial | Records of feature `audit-export` carry the time of the host clock. The nanosecond monotonic format is library only | `mgmt/src/audit/`, `security/src/audit/entry.rs` |
| AU-9 | Protection of Audit Information | Partial | Feature `audit-export`: SHA-3-256 hash chain, and verified writes to immudb. No record is signed | `mgmt/src/audit/chain.rs`, `audit-export/src/immudb/`, `security/src/audit/batch_signing.rs` |
| AU-10 | Non-repudiation | Planned | No signer exists. Signed checkpoints are off by default, and the setting that asks for them is refused. Audit batches cannot be marked as signed | `security/src/audit/batch_signing.rs`, `mgmt/src/audit/checkpoint.rs` (`NoopSigner`) |
| AU-12 | Audit Record Generation | Partial | Feature `audit-export`: ring and exporter thread. The batch accumulator (256 entries or 1 s) is library only | `mgmt/src/audit/ring.rs`, `security/src/audit/accumulator.rs` |

### CA — Security Assessment and Authorization

| Control | Title | Status | SmallAIOS Mechanism | Evidence |
|---------|-------|--------|---------------------|----------|
| CA-2 | Control Assessments | Partial | Unit tests block a merge. The TLA+ job runs TLC, but with `continue-on-error`, so a failure does not block. The Lean 4 proofs are not run in CI. No independent assessment | `.github/workflows/ci.yml`, `formal/` |
| CA-7 | Continuous Monitoring | Library only | Trackers for denial rate, memory failures and latency exist. No program feeds them | `security/src/monitoring/` |
| CA-8 | Penetration Testing | Planned | Security test categories defined: capability bypass, crypto validation, timing side-channel, resource exhaustion | `security/src/compliance/test_categories.rs` |

### CM — Configuration Management

| Control | Title | Status | SmallAIOS Mechanism | Evidence |
|---------|-------|--------|---------------------|----------|
| CM-2 | Baseline Configuration | Partial | Git-tagged releases and a configuration management plan. Releases carry no SBOM | `docs/security/change-control.md`, `.github/workflows/release.yml` |
| CM-3 | Configuration Change Control | Partial | Changes go through pull requests. The repository holds no CCB records | `docs/security/change-control.md` |
| CM-5 | Access Restrictions for Change | Partial | Branch protection with required checks on `develop`. A review is not required, and administrators can bypass the rules | Branch protection of the repository |
| CM-6 | Configuration Settings | Partial | The container reads its settings from environment variables. The alert thresholds are library only | `container/src/main.rs`, `security/src/monitoring/alerts.rs` |
| CM-7 | Least Functionality | Partial | The container opens one TCP port and has no shell in the slim image. It runs on the Linux kernel of the host and uses its syscalls. The small SmallAIOS syscall table applies to the bare-metal kernels only | `Dockerfile`, `kernel/src/syscall/mod.rs` |
| CM-8 | System Component Inventory | Library only | SBOM data types and a validator exist. No build or release job writes an SBOM. `Cargo.lock` lists the Rust dependencies | `security/src/supply_chain/sbom.rs` |
| CM-9 | Configuration Management Plan | Implemented | Documented in `docs/security/change-control.md` | — |

### CP — Contingency Planning

| Control | Title | Status | SmallAIOS Mechanism | Evidence |
|---------|-------|--------|---------------------|----------|
| CP-2 | Contingency Plan | Partial | The plan exists. Its bare-metal watchdog steps are planned: no kernel drives a hardware watchdog | `docs/security/contingency-plan.md` |
| CP-4 | Contingency Plan Testing | Planned | Quarterly recovery testing plan defined | `docs/security/contingency-plan.md` |
| CP-7 | Alternate Processing Site | Inherited | K8s pod rescheduling; container restart policies | — |
| CP-9 | System Backup | Planned | The software makes no backups. Configuration and models are files that the operator must back up | — |
| CP-10 | System Recovery and Reconstitution | Partial | Container restart by the container runtime. Watchdog reset on bare metal is planned | `docker-compose.yml` (`restart: unless-stopped`) |

### IA — Identification and Authentication

| Control | Title | Status | SmallAIOS Mechanism | Evidence |
|---------|-------|--------|---------------------|----------|
| IA-2 | Identification and Authentication | Planned | The inference, health and metrics endpoints accept everyone over plain HTTP. There is no mutual TLS. Feature `audit-export` adds a password login (Argon2id) for the local management console only | `container/src/server.rs`, `container/src/management_console/` |
| IA-5 | Authenticator Management | Partial | Feature `audit-export`: password hashes with Argon2id. The key manager (rotation, zeroization) is library only | `container/src/management_console/`, `security/src/crypto/key_manager.rs` |
| IA-7 | Cryptographic Module Authentication | Library only | The module is designed after FIPS 140-3 Level 1 but is not validated. The self-test covers SHA-3-256 only and no program calls it at start-up | `security/src/crypto/key_manager.rs` (`run_self_test`) |

### IR — Incident Response

| Control | Title | Status | SmallAIOS Mechanism | Evidence |
|---------|-------|--------|---------------------|----------|
| IR-1 | Policy and Procedures | Implemented | Incident response plan per NIST SP 800-61 | `docs/security/incident-response-plan.md` |
| IR-4 | Incident Handling | Library only | The response plan exists for people. The automated containment functions are not connected to a running program | `security/src/incident/containment.rs` |
| IR-5 | Incident Monitoring | Library only | An event format for `smallaios/v1/incidents` exists. Nothing publishes it | `security/src/incident/event.rs` |
| IR-6 | Incident Reporting | Implemented | Communication procedures with notification matrix per severity | `security/src/incident/communication.rs` |
| IR-8 | Incident Response Plan | Implemented | Full plan with preparation, detection, containment, recovery, post-incident phases | `docs/security/incident-response-plan.md` |

### MA — Maintenance

| Control | Title | Status | Mechanism |
|---------|-------|--------|-----------|
| MA-2 | Controlled Maintenance | Inherited | Handled at organizational/facility level |
| MA-4 | Nonlocal Maintenance | N/A | No remote maintenance interface; updates via OCI image push |

### MP — Media Protection

| Control | Title | Status | Mechanism |
|---------|-------|--------|-----------|
| MP-2 | Media Access | Inherited | Physical media access controlled at facility level |
| MP-6 | Media Sanitization | Library only | The key manager zeroizes its slots with volatile writes, but no program uses it. Memory is not cleared at shutdown. `security/src/crypto/key_manager.rs` |

### PE — Physical and Environmental Protection

| Control | Title | Status | Mechanism |
|---------|-------|--------|-----------|
| PE-* | All PE controls | Inherited | Physical security is the responsibility of the hosting facility/organization |

### PL — Planning

| Control | Title | Status | Mechanism |
|---------|-------|--------|-----------|
| PL-1 | Policy and Procedures | Implemented | This SSP document and associated security documentation |
| PL-2 | System Security and Privacy Plans | Implemented | This document |

### PM — Program Management

| Control | Title | Status | Mechanism |
|---------|-------|--------|-----------|
| PM-1 | Information Security Program Plan | Implemented | Security governance documentation | `docs/security/security-governance.md` |
| PM-9 | Risk Management Strategy | Implemented | Risk strategy with tolerance thresholds per domain | `docs/security/security-governance.md` |

### PS — Personnel Security

| Control | Title | Status | Mechanism |
|---------|-------|--------|-----------|
| PS-* | All PS controls | Inherited | Personnel security is organizational responsibility |

### RA — Risk Assessment

| Control | Title | Status | SmallAIOS Mechanism | Evidence |
|---------|-------|--------|---------------------|----------|
| RA-3 | Risk Assessment | Implemented | Attack surface inventory per trust boundary | `security/src/boundary/attack_surface.rs` |
| RA-5 | Vulnerability Monitoring and Scanning | Partial | `cargo-deny` checks the advisory database, plus CodeQL and Dependabot. The `cargo-deny` job is not a required check. `cargo-audit` runs only in the local hook and in `just audit` | `.github/workflows/ci.yml`, `deny.toml` |

### SA — System and Services Acquisition

| Control | Title | Status | SmallAIOS Mechanism | Evidence |
|---------|-------|--------|---------------------|----------|
| SA-4 | Acquisition Process | Partial | Clean-room policy, and C/C++ crypto libraries are banned by `deny.toml`. A few third-party crates remain (for example `libc`), and CUDA builds link NVIDIA libraries | `deny.toml`, `Cargo.lock` |
| SA-10 | Developer Configuration Management | Partial | Git, pull requests and required CI checks. No SBOM is produced | `.github/workflows/ci.yml` |
| SA-11 | Developer Testing and Evaluation | Partial | Unit and integration tests with enforced test counts, and TLA+ models. MC/DC is not measured: the pinned toolchain has no MC/DC instrumentation (`structural-coverage-v1`) | `ci/test-matrix.toml`, `formal/` |

### SC — System and Communications Protection

| Control | Title | Status | SmallAIOS Mechanism | Evidence |
|---------|-------|--------|---------------------|----------|
| SC-7 | Boundary Protection | Library only | Trust boundary definitions exist as a table. The container has no packet filter of its own; use the network rules of the host | `security/src/boundary/trust_boundaries.rs`, `net/src/firewall.rs` |
| SC-8 | Transmission Confidentiality and Integrity | Partial | Works: outbound audit export over TLS 1.3 (feature `audit-export`). **Not protected:** all inbound traffic, which is plain HTTP. The QUIC code has no cryptography and refuses to connect | `tls-client/`, `container/src/server.rs`, `net/src/quic/tls.rs` |
| SC-12 | Cryptographic Key Establishment and Management | Partial | TLS session keys of the audit export are derived with HKDF. The key manager for generation, rotation and zeroization is library only | `tls-client/src/handshake/key_schedule.rs`, `security/src/crypto/key_manager.rs` |
| SC-13 | Cryptographic Protection | Partial | SHA-2, SHA-3-256, AES-256-GCM, X25519, ECDSA-P256 and others replay official vectors. Ed25519, SHAKE256 and RSA-PSS do not yet. ML-KEM-768 and ML-DSA-65 fail the NIST vectors and work only with themselves (`pqc-fips-conformance-v1`), and are below CNSA 2.0. Containers seed the random generator from the operating system. Nothing is FIPS validated | `security/src/crypto/`, `docs/crypto-validation.md`, `docs/crypto-inventory.md` |
| SC-23 | Session Authenticity | Partial | Only the outbound audit export: the server is authenticated by certificate and pin, SmallAIOS by a bearer token. Inbound sessions are plain HTTP. No mutual TLS | `tls-client/`, `container/src/server.rs` |
| SC-28 | Protection of Information at Rest | Planned | Model weights and configuration encryption at rest | — |

### SI — System and Information Integrity

| Control | Title | Status | SmallAIOS Mechanism | Evidence |
|---------|-------|--------|---------------------|----------|
| SI-2 | Flaw Remediation | Partial | `cargo-deny` and Dependabot find known flaws. The disclosure times are constants in a library, not a published policy | `deny.toml`, `security/src/compliance/vulnerability_disclosure.rs` |
| SI-4 | System Monitoring | Library only | Monitoring code for denial rate, memory failures, latency and SYN floods exists. No program feeds or reads it | `security/src/monitoring/` |
| SI-5 | Security Alerts, Advisories, and Directives | Library only | Alert thresholds and export formats exist. No program raises alerts | `security/src/monitoring/alerts.rs` |
| SI-7 | Software, Firmware, and Information Integrity | Library only | No build can check a model signature. A model that carries one is refused; a model without one is loaded and reported as "not verified". No kernel calls the boot integrity functions. No build is attested | `onnx-rt/src/model_verify.rs`, `kernel/src/boot_integrity.rs`, `security/src/supply_chain/attestation.rs` |
| SI-10 | Information Input Validation | Partial | The HTTP, ONNX, TLS and certificate parsers check lengths, and an HTTP body is limited to 4 MiB. HTTP requests carry no capability tokens | `container/src/server.rs`, `onnx-rt/src/`, `tls-client/src/` |
| SI-16 | Memory Protection | Partial | Rust memory safety. In the container, the memory protection of the host. The kernels do not load their own page tables at boot, and SMEP, SMAP, PAN, PXN and guard pages are not set up | `arch/x86_64/src/paging.rs` (library only) |

### SR — Supply Chain Risk Management

| Control | Title | Status | SmallAIOS Mechanism | Evidence |
|---------|-------|--------|---------------------|----------|
| SR-2 | Supply Chain Risk Management Plan | Partial | Clean-room policy and dependency checks run in CI. Vendor assessment is a checklist in a library | `deny.toml`, `supply-chain/`, `security/src/supply_chain/` |
| SR-3 | Supply Chain Controls and Processes | Partial | `cargo-deny` and `cargo-vet` run in CI, neither blocks a merge. SBOM and attestation are library only. Reproducible builds are not tested | `.github/workflows/ci.yml`, `security/src/supply_chain/` |
| SR-4 | Provenance | Library only | A record format for the origin of a build exists. It cannot be signed yet. No release is signed | `security/src/supply_chain/attestation.rs` |
| SR-11 | Component Authenticity | Library only | A vendor assessment checklist exists as data types | `security/src/supply_chain/vendor.rs` |

### PT — Personally Identifiable Information Processing and Transparency

| Control | Title | Status | Mechanism |
|---------|-------|--------|-----------|
| PT-* | All PT controls | N/A | SmallAIOS does not process PII; inference workloads are application-defined |

---

## 3. Inherited Controls per Deployment Mode

### Bare-Metal

| Control Area | Status | Justification |
|-------------|--------|---------------|
| PE (Physical) | Inherited from hosting facility | SmallAIOS runs directly on hardware; physical security is facility responsibility |
| PS (Personnel) | Inherited from organization | Personnel vetting is organizational responsibility |
| All other controls | SmallAIOS must provide them | No underlying OS to inherit from. Most are library only or planned today, see Section 2 |

### Container (Docker/Podman)

| Control Area | Status | Inherited From |
|-------------|--------|----------------|
| PE (Physical) | Inherited | Hosting facility |
| PS (Personnel) | Inherited | Organization |
| Network isolation | Inherited | Container runtime (Docker network, iptables) |
| Resource limits | Inherited | Container runtime (cgroups, ulimits) |
| Host audit logging | Inherited | Host OS auditd/journald |
| AC (host-level) | Inherited | Host OS user/group model |

### Kubernetes (K8s/K3s)

| Control Area | Status | Inherited From |
|-------------|--------|----------------|
| PE (Physical) | Inherited | Hosting facility / cloud provider |
| PS (Personnel) | Inherited | Organization |
| AC (cluster RBAC) | Inherited | Kubernetes RBAC, ServiceAccount tokens |
| Network isolation | Inherited | Kubernetes NetworkPolicy, CNI plugin |
| Pod security | Inherited | Kubernetes PodSecurityStandards (Restricted) |
| Audit logging (API) | Inherited | Kubernetes API server audit logging |
| Secrets management | Inherited | Kubernetes Secrets / external vault |
| Node security | Inherited | Node OS hardening (CIS benchmark) |

---

## 4. POA&M (Plan of Action and Milestones)

| ID | Control | Weakness | Remediation | Responsible | Target Date | Risk | Status |
|----|---------|----------|-------------|-------------|-------------|------|--------|
| 1 | SC-13 | ML-KEM-768 and ML-DSA-65 fail the NIST vectors and are below CNSA 2.0; Ed25519, SHAKE256 and RSA-PSS are not checked against official vectors in the repository | Repair the two and replay the NIST ACVP and RFC 8032 vectors (`pqc-fips-conformance-v1`); replay NIST CAVP for RSA-PSS; larger parameter sets (`pqc-cnsa2-migration-v1`) | Security Lead | Q3 2026 (missed) | High | In Progress |
| 2 | SC-28 | No encryption at rest for model weights | Implement AES-256-GCM encryption for stored model files | Security Lead | Q4 2026 | Medium | Not Started |
| 3 | CA-8 | No formal penetration testing completed | Execute pen test program per defined test categories | Security Lead | Q3 2026 | Medium | Not Started |
| 4 | CP-4 | Quarterly recovery testing not yet executed | Execute first quarterly test cycle | Ops Lead | Q2 2026 | Low | Not Started |
| 5 | SC-8, SC-23, IA-2, AC-14 | The container serves plain HTTP without login on all interfaces | Until a TLS server exists: a proxy that ends TLS and checks clients, and network rules. Then: TLS server and client authentication | Security Lead | To be set | High | Not Started |
| 6 | SC-8 | QUIC key derivation, packet encryption and key update in `net` do not exist; the code refuses to connect | Connect the security crate or remove the code | Security Lead | To be set | Low | Not Started |
| 7 | SI-7 | No build can check a model signature. `verify_model_data` refuses a model that carries one | Parse the signature block and verify it with trusted keys (`pqc-cnsa2-migration-v1`, phase 2) | Security Lead | To be set | High | Not Started |
| 8 | IA-7 | The crypto self-test covers SHA-3-256 only and is never called at start-up | Add known-answer tests for every approved algorithm and call them at start-up | Security Lead | To be set | Medium | Not Started |
| 9 | AC-3, AC-4, AC-6, SI-4, IR-4 | Access rules, monitoring and containment are libraries that no program calls | Connect them to the container and to the kernels | Security Lead | To be set | High | Not Started |
| 10 | CM-8, SR-3, SR-4 | Releases have no SBOM and no signed attestation | Generate and sign both in the release job | Security Lead | To be set | Medium | Not Started |
| 11 | AC-3, AC-6 | The role check of the kernel syscalls is off in every image. Only Root calls are refused | Install the session table in the kernel and switch the check on | Security Lead | To be set | High | Not Started |
| 12 | SC-23 | The start values of TCP connections and DHCP requests in `net` can be guessed (library only) | Take them from the seeded random generator | Security Lead | To be set | Medium | Not Started |

**Review cadence:** Quarterly (minimum), at each CCB meeting.

---

## 5. NIST 800-53 to DO-178C Cross-Reference

| NIST Control | DO-178C Objective | Shared Artifact | Gap |
|-------------|-------------------|-----------------|-----|
| CM-3 (Config Change Control) | A-2 (Configuration Management) | Git history, CCB records | NIST requires POA&M tracking; DO-178C requires Problem Reports |
| CA-2 (Control Assessments) | A-7 (Verification Process) | TLA+ models run in CI (not blocking), Lean 4 proofs (not run in CI), test results | NIST CA-2 is broader than DO-178C A-7 |
| CA-7 (Continuous Monitoring) | A-7 (Verification of Verification) | CI results (security metrics are library only) | DO-178C requires structural coverage; NIST requires ongoing assessment |
| SI-7 (Integrity) | A-5 (Verification of Outputs) | Unit tests written for MC/DC (coverage not measured); build attestation is library only | NIST SI-7 includes software integrity; DO-178C A-5 focuses on output correctness |
| AU-2 (Event Logging) | A-4 (Traceability) | Audit logs, requirements traceability matrix | NIST AU requires real-time logging; DO-178C A-4 requires req-to-test tracing |
| AU-12 (Audit Generation) | A-4 (Traceability) | Audit log batches | Same artifacts serve both; NIST adds non-repudiation (AU-10) |
| CM-7 (Least Functionality) | A-3 (Safety Requirements) | Syscall table in `kernel/src/syscall/mod.rs` | DO-178C requires safety analysis; NIST requires minimized attack surface |
| SA-11 (Developer Testing) | A-6 (Testing) | Unit tests; MC/DC is not measured | DO-178C requires MC/DC 100% on DAL A paths; NIST requires thoroughness |
