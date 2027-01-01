SmallAIOS
=========

A minimal, secure, Rust-based OS kernel purpose-built for AI inference workloads.

.. image:: https://github.com/SmallAIOS/SmallAIOS/actions/workflows/ci.yml/badge.svg
   :target: https://github.com/SmallAIOS/SmallAIOS/actions/workflows/ci.yml

.. image:: https://codecov.io/gh/SmallAIOS/SmallAIOS/graph/badge.svg
   :target: https://codecov.io/gh/SmallAIOS/SmallAIOS

.. image:: https://img.shields.io/badge/license-Apache--2.0-blue.svg
   :target: https://github.com/SmallAIOS/SmallAIOS/blob/main/LICENSE

Key Features
------------

- **Unikernel design** — single address space and a small syscall table with
  |count-syscalls| numbers (library; no kernel runs tasks yet)
- **Clean-room ONNX runtime** — written in Rust, |count-onnx-operators| operators, runs on the
  CPU, and on NVIDIA GPUs through CUDA
- **Post-quantum cryptography** (library) — ML-KEM-768 and ML-DSA-65; they
  pass the official NIST vectors, are not FIPS validated and are below CNSA 2.0
- **Multi-architecture** — container for x86-64 and AArch64; kernels boot on
  AArch64 (QEMU, Jetson Orin NX) and RISC-V (QEMU); the x86-64 kernel only builds
- **Safety-critical** — DO-178C DAL A is the target, not reached; TLA+, SPIN and
  Kani models of some parts
- **Small** — container image below 1 MB; goal: start in less than 50 ms (not
  measured)

.. warning::

   SmallAIOS is a prototype. The container serves plain HTTP without TLS or
   login; put a proxy that ends TLS and checks clients in front of it. QUIC and
   HTTP/3 have no cryptography and refuse to connect.

.. |count-syscalls| replace:: 73
.. |count-onnx-operators| replace:: 136

Quick Links
-----------

- :doc:`getting-started` — build, deploy, and run your first inference
- :doc:`architecture` — 4+1 architectural view model
- :doc:`requirements` — DO-178C requirements and traceability
- `GitHub Repository <https://github.com/SmallAIOS/SmallAIOS>`_

.. toctree::
   :maxdepth: 2
   :caption: Overview
   :hidden:

   architecture

.. toctree::
   :maxdepth: 2
   :caption: User Guide
   :hidden:

   getting-started
   bare-metal-deployment
   local-testing
   boot-security-matrix

.. toctree::
   :maxdepth: 2
   :caption: Reference
   :hidden:

   api-reference
   rtl8168-driver
   tcp
   requirements
   traceability
   misra-rust-policy

.. toctree::
   :maxdepth: 2
   :caption: Compliance
   :hidden:

   nist/index

.. toctree::
   :maxdepth: 1
   :caption: Project
   :hidden:

   project-roadmap
   changelog
   releases/v0.3.0
