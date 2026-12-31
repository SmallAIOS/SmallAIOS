Identification and Authentication (IA)
=======================================

.. nist_control:: IA-5
   :title: Authenticator Management
   :status: partial
   :implements: container/src/management_console/, security/src/crypto/key_manager.rs

   With the container feature ``audit-export``, the local management console
   stores password hashes (Argon2id). The key manager is library only.

.. nist_control:: IA-7
   :title: Cryptographic Module Authentication
   :status: library only
   :implements: security/src/crypto/key_manager.rs

   The crypto module is designed after FIPS 140-3 Level 1 and is not validated.
   The self-test covers SHA-3-256 only, and no program calls it at start-up. All
   implementations are clean-room ``#![no_std]`` Rust with no external C
   dependencies.

.. nist_control:: IA-9
   :title: Service Identification and Authentication
   :status: partial
   :implements: tls-client/

   The outbound TLS client authenticates the immudb server by certificate and
   pinned trust anchor. The container does not authenticate itself to its clients
   and does not authenticate them: it serves plain HTTP. There is no mutual TLS.

.. nist_control:: IA-11
   :title: Re-authentication
   :status: planned
   :implements: container/src/server.rs

   HTTP requests need no authentication, so there is no re-authentication. Only
   the local management console ends idle sessions and asks for a new login.
