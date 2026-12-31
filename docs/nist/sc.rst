System and Communications Protection (SC)
==========================================

.. nist_control:: SC-8
   :title: Transmission Confidentiality and Integrity
   :status: partial
   :implements: tls-client/, container/src/server.rs

   The optional audit export (container feature ``audit-export``) uses TLS 1.3
   over TCP. All inbound traffic to the container is plain HTTP. The QUIC code in
   ``net/src/quic/`` has no cryptography and refuses every connection.

.. nist_control:: SC-12
   :title: Cryptographic Key Establishment and Management
   :status: partial
   :implements: tls-client/src/handshake/key_schedule.rs, security/src/crypto/key_manager.rs

   The TLS client agrees on keys with X25519, or with X25519 and ML-KEM-768 when
   ``require_pqc`` is set (only with our own test server today, see SC-13), and derives session keys with HKDF. The key manager
   (rotation, zeroization) is library only.

.. nist_control:: SC-13
   :title: Cryptographic Protection
   :status: partial
   :implements: security/src/crypto/

   Implemented primitives:

   - **Hash**: SHA-2, SHA-3 (FIPS 202)
   - **AEAD**: AES-256-GCM, ChaCha20-Poly1305
   - **KEM**: ML-KEM-768 (FIPS 203)
   - **Signatures**: ML-DSA-65 (FIPS 204), Ed25519, and a hybrid of both;
     ECDSA-P256 and RSA-PSS (verify only)
   - **Key exchange**: X25519
   - **CSPRNG**: SHAKE256-based, not a NIST design. Containers seed it from the
     operating system; no kernel seeds it

   ML-KEM-768 and ML-DSA-65 do not follow FIPS 203 and FIPS 204 yet: they fail the
   NIST vectors and work only with themselves. The change ``pqc-fips-conformance-v1``
   repairs this. Ed25519, SHAKE256 and RSA-PSS have no official vectors in the
   repository yet. ML-KEM-768 and ML-DSA-65 are also below CNSA 2.0; the change
   ``pqc-cnsa2-migration-v1`` plans larger parameter sets. Nothing is FIPS validated.

.. nist_control:: SC-23
   :title: Session Authenticity
   :status: partial
   :implements: tls-client/

   Only the outbound audit export has authenticated sessions (server certificate
   and pinned trust anchor). Inbound sessions are plain HTTP without login. The
   QUIC code refuses to connect.

.. nist_control:: SC-28
   :title: Protection of Information at Rest
   :status: planned
   :implements: security/src/crypto/aes_gcm.rs

   AES-256-GCM is available in the library. No program encrypts models,
   configuration or logs at rest.

.. nist_control:: SC-39
   :title: Process Isolation
   :status: partial
   :implements: kernel/src/mem/, arch/*/src/paging.rs

   In the container, isolation from other processes comes from the host. The
   kernels are single address space unikernels: they do not load their own page
   tables at boot, and there is no isolation inside the kernel.
