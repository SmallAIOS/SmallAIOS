System and Information Integrity (SI)
======================================

.. nist_control:: SI-2
   :title: Flaw Remediation
   :status: partial
   :implements: deny.toml, .github/workflows/ci.yml

   ``cargo-deny`` checks advisories, licenses and banned crates in CI; the job is
   not a required check. Dependabot monitors dependencies.

.. nist_control:: SI-3
   :title: Malicious Code Protection
   :status: library only
   :implements: security/src/crypto/verify.rs, kernel/src/boot_integrity.rs

   The kernel library can check an Ed25519 boot signature, but no kernel calls
   it. The container loads models without a signature check. With the
   ``verified-boot`` feature of ``onnx-rt``, a model that ends with the signature
   marker is accepted without checking the signature. No dynamic code loading or
   JIT is supported on the CPU path.

.. nist_control:: SI-6
   :title: Security and Privacy Function Verification
   :status: partial
   :implements: formal/tla/, formal/spin/, formal/promela/

   Protocol models are checked with TLC (TLA+) and SPIN in CI. Both jobs are
   advisory in effect: they use ``continue-on-error``. The models describe
   designs, they do not check the Rust code. The crypto self-test is not called at
   start-up.

.. nist_control:: SI-7
   :title: Software, Firmware, and Information Integrity
   :status: library only
   :implements: kernel/src/boot_integrity.rs

   Functions to measure and check kernel components (SHA-3, Ed25519) exist and are
   tested. No kernel calls them at boot.

.. nist_control:: SI-10
   :title: Information Input Validation
   :status: partial
   :implements: container/src/server.rs, onnx-rt/src/protobuf.rs, tls-client/src/

   These parsers check lengths and bounds:

   - HTTP requests, with a limit of 4 MiB for the body
   - ONNX protobuf
   - TLS records and certificates (outbound audit export)
   - Network packets and QUIC frames (library only)

   HTTP requests are not checked against capabilities.

.. nist_control:: SI-16
   :title: Memory Protection
   :status: partial
   :implements: kernel/src/mem/

   Rust memory safety, and in the container the memory protection of the host. The
   kernels do not load their own page tables at boot; guard pages, read-only
   kernel text and stack canaries are not set up.
