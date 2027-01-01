Audit and Accountability (AU)
==============================

.. nist_control:: AU-2
   :title: Event Logging
   :status: partial
   :implements: mgmt/src/audit/, container/src/audit_export_runtime/

   With the container feature ``audit-export``, container start and stop, HTTP
   requests and management console sessions are logged. The default build writes no
   audit log. The wider event taxonomy in ``security/src/audit/`` is library only.

.. nist_control:: AU-3
   :title: Content of Audit Records
   :status: partial
   :implements: mgmt/src/audit/record.rs

   The records of the feature ``audit-export`` contain the action, the time, the
   outcome and the hash of the record before. The format with task and capability
   IDs is library only.

.. nist_control:: AU-9
   :title: Protection of Audit Information
   :status: partial
   :implements: mgmt/src/audit/chain.rs, audit-export/src/immudb/

   With the feature ``audit-export``, records form a SHA-3-256 hash chain and are
   copied to an immudb server with verified writes over TLS 1.3. No audit record is
   signed: signed checkpoints are off by default and refused when switched on.

.. nist_control:: AU-12
   :title: Audit Record Generation
   :status: partial
   :implements: mgmt/src/audit/ring.rs, container/src/audit_export_runtime/

   With the feature ``audit-export``, the HTTP server and the management console
   create records. Syscalls and capability checks do not.

.. nist_control:: AU-14
   :title: Session Audit
   :status: partial
   :implements: container/src/audit_export_runtime/

   Only sessions of the local management console are audited, with the feature
   ``audit-export``. The QUIC code is not used by any program.
