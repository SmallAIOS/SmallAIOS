## Purpose

Defines how the kernel reaches a device behind a Tegra234 PCIe root port on a board it boots on without an operating system below it: what it confirms before any access, the little it may write, and what it does when the port is switched off or the device is not the one it expects.

## ADDED Requirements

### Requirement: Port state known before its registers are read
After leaving UEFI, the kernel SHALL NOT read or write any register of a PCIe root port, or anything behind it, until the power controller has answered that the port's power domain is on and its clock is running. A missing, late or negative answer SHALL be treated as "port off".

#### Scenario: Port switched off by the firmware
- **WHEN** the power controller reports the power domain off or the clock stopped
- **THEN** no port, configuration-space or device register is accessed, and the kernel prints that the port is off and which answer said so

#### Scenario: Power controller silent
- **WHEN** the power controller does not answer within its time limit
- **THEN** the port is treated as off and the rest of the boot goes on without networking

#### Scenario: Port alive
- **WHEN** the power controller reports power on and clock running
- **THEN** the kernel goes on to the mapping checks

### Requirement: Addresses checked and announced before use
Before its first access to each block of a port (control, configuration space, device memory window), the kernel SHALL confirm that the block is mapped at its own address as device memory, and SHALL print a line naming the access before making it.

#### Scenario: Block not mapped as device memory
- **WHEN** a block is unmapped, mapped elsewhere or not device memory
- **THEN** the kernel does not access it, prints which block and why, and continues without networking

#### Scenario: Wrong machine
- **WHEN** the kernel boots on a machine that is not a Tegra234
- **THEN** none of these addresses is accessed

### Requirement: Configuration space access limited to the port and its one device
Configuration-space access SHALL be possible only for the root port itself and the single device directly behind it, and only within the 4 KiB of each. Any other bus, device, function or offset SHALL be refused without an access.

#### Scenario: Other device asked for
- **WHEN** code asks for a function other than the port or its one device
- **THEN** the request is refused and nothing is read or written

#### Scenario: Capability list that loops
- **WHEN** a device's capability list points back at an earlier entry or never ends
- **THEN** the walk stops after a fixed number of steps and reports the list as malformed

### Requirement: Device identified before it is used
The kernel SHALL use the device behind the port only if its vendor, device and class codes are those of a supported network chip, the link is reported active, and its memory regions lie inside the port's device memory window without overlapping each other.

#### Scenario: Different device
- **WHEN** the IDs or the class are not those of a supported network chip
- **THEN** the kernel prints them and does not start a driver

#### Scenario: Region outside the window
- **WHEN** a memory region of the device lies outside the window or overlaps another
- **THEN** the kernel refuses to use the device and prints the regions

#### Scenario: Link not active
- **WHEN** the port reports that its link is not active
- **THEN** no device register is accessed

### Requirement: Minimal writes to configuration space
With a port that the firmware left configured, the kernel SHALL write nothing to configuration space except the device's command register, to enable memory access and bus mastering and to disable the legacy interrupt. It SHALL NOT size or move memory regions, change power states, or access vital product data.

#### Scenario: Start of the driver
- **WHEN** the driver is started on a device that passed identification
- **THEN** the only configuration-space write is to the device's command register

#### Scenario: Driver not started
- **WHEN** identification fails
- **THEN** no configuration-space write is made at all

### Requirement: Only listed requests to the power controller
For a PCIe port the kernel SHALL send the power controller only requests on a fixed list. In builds that use a port as the firmware left it, the list SHALL hold read-only questions about that port's clock and power domain and nothing else.

#### Scenario: Request for another port
- **WHEN** kernel code asks about, or tries to change, a clock, reset or power domain of a port that is not on the list
- **THEN** the request is refused and nothing is sent

#### Scenario: Change request in a build that only reads
- **WHEN** kernel code tries to switch the listed port's clock, reset or power domain
- **THEN** the request is refused and nothing is sent

### Requirement: Read-only probe build
A probe build SHALL exist that prints, before and after leaving UEFI, the state of the port, the device behind it and the SMMU serving it, and that writes to none of them. The normal image SHALL NOT contain the probe.

#### Scenario: Probe run
- **WHEN** the probe image boots on the board
- **THEN** it prints whether an ACPI table is installed, the mapping of each block, the IDs, link state, memory regions and capabilities of port and device, the chip version, and the SMMU's mode, and then the power controller's answers after the handover

#### Scenario: Probe on a dead port
- **WHEN** the power controller reports the port off after the handover
- **THEN** the probe prints that and ends without reading the port

#### Scenario: Private values
- **WHEN** the probe reads the device's MAC address registers
- **THEN** it prints only whether an address is set, never the address

### Requirement: Nothing in this path outlives a power cycle
No step of reaching the device SHALL write to storage on the board: no firmware variable, no boot configuration, no fuse. Any arrangement made to keep a port alive across the handover SHALL exist in memory only.

#### Scenario: Power cycle after a run
- **WHEN** the board is switched off and booted into its own Linux
- **THEN** it behaves as before the run, with no setting changed
