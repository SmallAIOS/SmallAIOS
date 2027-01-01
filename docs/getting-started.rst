Getting Started
===============

Prerequisites
-------------

- Rust nightly (pinned in ``rust-toolchain.toml``, currently ``nightly-2026-02-01``)
- ``just`` (``cargo install just --locked``)
- QEMU (for VM testing): ``qemu-system-x86_64``, ``qemu-system-aarch64``, ``qemu-system-riscv64``
- Docker with Buildx (for container mode)

Building
--------

Container Mode (Library OS)
~~~~~~~~~~~~~~~~~~~~~~~~~~~

.. code-block:: bash

   just build-container-x86    # x86_64-unknown-linux-musl
   just build-container-arm    # aarch64-unknown-linux-musl

Kernel Mode (VM / Bare Metal)
~~~~~~~~~~~~~~~~~~~~~~~~~~~~~

.. code-block:: bash

   just build-kernel-x86       # x86_64-unknown-none
   just build-kernel-arm       # aarch64-unknown-none

Running
-------

QEMU
~~~~

.. code-block:: bash

   just run-arm    # Boot in QEMU ARM64

The x86-64 kernel builds, but there is no record of a boot. See
:doc:`local-testing`.

Docker
~~~~~~

.. code-block:: bash

   just docker-build           # Multi-arch container build
   docker run --rm smallaios:latest

The Docker image is built ``FROM scratch``, so it has no shell and no ``curl``. For a
liveness probe, run the binary with ``--health-check`` inside the running container
(the compose file does this). It asks the server on ``SMALLAIOS_PORT`` at ``/healthz``,
prints ``ok`` for a good answer, and ends with exit code 1 otherwise, also when no
server runs. ``/readyz`` is not asked: a server without models counts as alive.

.. warning::

   The check also fails while the server is busy. The server answers one request
   at a time, and the check waits 3 seconds. During a long chat answer, or while
   another client holds a connection open, every check fails although the server
   works. So "unhealthy" means "no answer in time", not "dead". The compose file
   allows 30 failed checks in a row, about 5 minutes, before it shows "unhealthy".
   Do not let a supervisor restart the container on a few failed checks: it would
   stop a working server in the middle of an answer. Answering ``/healthz`` beside
   a running request is planned and not built.

Testing
-------

.. code-block:: bash

   just test        # Run the default test group
   just clippy      # Lint with clippy
   just fmt-check   # Verify formatting

First Inference
---------------

In container mode, place an ONNX model in the directory ``SMALLAIOS_MODEL_DIR``
(default ``/models``) and the runtime will parse, optimize, and execute it using
the built-in CPU execution provider.

The operators are listed in ``docs/onnx-coverage-roadmap.md``. The bare-metal kernels do
not serve inference yet; see :doc:`architecture`.
