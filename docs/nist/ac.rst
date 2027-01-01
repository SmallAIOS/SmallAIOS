Access Control (AC)
===================

.. nist_control:: AC-1
   :title: Policy and Procedures
   :status: partial
   :implements: security/src/capability.rs

   The design controls access with capabilities. Today the memory and system
   syscalls of the kernel library check them. The container does not use them.

.. nist_control:: AC-3
   :title: Access Enforcement
   :status: partial
   :implements: security/src/capability.rs, kernel/src/state.rs

   The kernel library denies a memory or system syscall when the required
   capability is missing. No kernel starts tasks yet, and HTTP requests to the
   container are not checked.

.. nist_control:: AC-4
   :title: Information Flow Enforcement
   :status: library only
   :implements: security/src/gate.rs, ipc/src/gate_check.rs

   With the ``formal-gate`` feature, the security gate can check labels on IPC
   messages (Bell-LaPadula style no-read-up, no-write-down). No program routes its
   messages through the gate.

.. nist_control:: AC-6
   :title: Least Privilege
   :status: library only
   :implements: security/src/capability.rs

   Capabilities can be granted, revoked and passed on with fewer rights, not with
   more. This is tested in the library; no program uses it.

.. nist_control:: AC-17
   :title: Remote Access
   :status: planned
   :implements: container/src/server.rs

   Remote access to the container is plain HTTP without login. Use a proxy that
   ends TLS and checks clients. The QUIC code in ``net/src/quic/`` has no
   cryptography and refuses to connect.

.. nist_control:: AC-25
   :title: Reference Monitor
   :status: planned
   :implements: kernel/src/syscall/, security/src/capability.rs

   The syscall interface is meant to act as the reference monitor. Today not
   every syscall checks a capability, the kernel memory is not isolated, and the
   container does not go through this interface.
