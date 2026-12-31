Architecture
============

These diagrams show the ``develop`` branch. Green parts work today. Yellow parts
are library only: they are built and tested, but no program does its real work
with them yet. Work that is in progress and not merged is blue.

System Overview
---------------

An arrow means "depends on". The container and the bare-metal kernels are
separate programs: a kernel does not start the container.

.. uml:: architecture.puml

Crates and Dependencies
-----------------------

.. uml:: architecture/logical-view.puml

Container: from Start to Answer
-------------------------------

The container is a Linux process. It serves plain HTTP, without TLS and without
a login.

.. uml:: architecture/process-view.puml

Bare-Metal Kernels
------------------

.. uml:: architecture/process-view-bare-metal.puml

Granite on the Bare Jetson Orin (in Progress, not Merged)
---------------------------------------------------------

The blue steps exist only in open pull requests. They are not part of ``develop``.

.. uml:: architecture/orin-path.puml

Where It Runs
-------------

.. uml:: architecture/physical-view.puml

Branches and CI
---------------

.. uml:: architecture/development-view.puml
