## Purpose

Defines how NVIDIA's signed GPU firmware and our compiled GPU kernels reach the board: who supplies them, how they are checked, and what must never happen to them.

## ADDED Requirements

### Requirement: The owner supplies the firmware
The firmware SHALL come from the board owner's own NVIDIA L4T package. A script SHALL copy the needed files from an installed system or from a package file the owner names, and compare them with the recorded checksums. The script SHALL NOT download anything. No firmware file SHALL be in the repository, a kernel image, a container image or a release.

#### Scenario: Files from the board's own system
- **WHEN** the owner runs the script on the board under L4T with the stick mounted
- **THEN** the 11 files are on the stick, and the script names each with its checksum result

#### Scenario: Other firmware version
- **WHEN** a file differs from the recorded checksum
- **THEN** the script names the file, copies nothing and ends with an error

#### Scenario: Firmware file added to the repository
- **WHEN** a change contains one of these files, under its own or another name
- **THEN** CI fails

### Requirement: The kernel uses only the firmware it knows
The kernel SHALL hold the name, size and SHA-256 value of each firmware file, and SHALL compare them before it leaves UEFI. If a file that the permitted steps need is missing or differs, the kernel SHALL use none of them, free their memory, and SHALL NOT go beyond step 2.

#### Scenario: One changed byte
- **WHEN** one byte of one file differs
- **THEN** serial names the file, step 3 and later do not run, and the board boots on

#### Scenario: Steps that need no firmware
- **WHEN** the limit is 2 and there is no firmware on the stick
- **THEN** steps 1 and 2 run as usual

### Requirement: Firmware files are checked for their form as well
Before anything is built from the ten files of the signed loader, the kernel SHALL check the length of each and every field of its header that it relies on. It SHALL refuse a file that does not fit, and SHALL NOT repair one.

#### Scenario: Two signature files swapped
- **WHEN** the signature of one program lies under the name of another
- **THEN** the file is refused by the number of the program in it, and the loader is not started

### Requirement: Our GPU kernels are reproducible and stay with their builder
The source of every GPU kernel SHALL be our own and in the repository, in Rust unless a recorded reason names why one kernel cannot be. A script SHALL compile it with pinned versions of the Rust compiler and NVIDIA's assembler and write a manifest with checksums of source and image, tool versions and options. Compiled images SHALL NOT be committed or published while the right to pass them on is not settled.

#### Scenario: Barrier lost or doubled
- **WHEN** the compiled kernel holds another number of barriers than its source declares
- **THEN** the build fails and names the kernel

#### Scenario: Wrong tool version
- **WHEN** the installed compiler or assembler has another version
- **THEN** the script ends with an error that names both

### Requirement: Origin of every constant recorded
Every register address, message number and launch constant of the GPU driver SHALL have an entry that names its public source, place and licence. A check SHALL fail if a constant has no entry, or if value and entry differ. Text and code SHALL NOT be copied from sources under the GPL, and sources that exclude the project's tools SHALL NOT be consulted.

#### Scenario: Constant without a source
- **WHEN** a new register address is added to the driver without an entry
- **THEN** the check fails and names it

### Requirement: Terms of use are stated
The board guide SHALL say which licences apply to the firmware and the compiler, that both disclaim use in critical systems, and that the firmware may not be passed on.

#### Scenario: New user
- **WHEN** somebody follows the guide to set up the GPU
- **THEN** they read these terms before the step that copies the files
