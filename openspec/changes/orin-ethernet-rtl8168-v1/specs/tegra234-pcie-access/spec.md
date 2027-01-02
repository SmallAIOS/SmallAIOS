## Purpose

Defines how the kernel reaches a device behind a Tegra234 PCIe root port on a board it boots on without an operating system below it: what it confirms before any access, the little it may write, and what it does when the port is switched off or the device is not the one it expects.

## ADDED Requirements

### Requirement: Port state known before its registers are read
The kernel SHALL NOT read or write any register of a PCIe root port, or anything behind it, until a party that knows has said the port is running. Before leaving UEFI that party is the firmware: the port is read only if the firmware lists the device behind it. After leaving UEFI it is the power controller: the port is read only if it has answered that the port's power domain is on and its clock is running. A missing, late or negative answer SHALL be treated as "port off".

#### Scenario: Firmware did not start the port
- **WHEN** before leaving UEFI the firmware lists no device behind the port
- **THEN** no register of the port or of anything behind it is read before the handover, and the kernel prints that the firmware did not start the port

#### Scenario: Port switched off by the firmware
- **WHEN** after leaving UEFI the power controller reports the power domain off or the clock stopped
- **THEN** no port, configuration-space or device register is accessed, and the kernel prints that the port is off and which answer said so

#### Scenario: Power controller silent
- **WHEN** the power controller does not answer within its time limit
- **THEN** the port is treated as off and the rest of the boot goes on without networking

#### Scenario: Port alive
- **WHEN** the power controller reports power on and clock running
- **THEN** the kernel goes on to the mapping checks

### Requirement: A fault on a first read is reported, not fatal
The answers above cannot rule out a port held in reset. The first read of each block of a port SHALL therefore be made so that a fault taken on it, or an abort left pending by it, is detected, reported with the name of the block, and treated as "port off". The value of such a read SHALL NOT be used.

#### Scenario: Read faults
- **WHEN** the first read of a block raises a fault
- **THEN** the kernel prints which block did not answer, makes no further access to the port, and goes on without networking

#### Scenario: Abort left pending
- **WHEN** the CPU reports a pending abort after the first read of a block
- **THEN** the value read is discarded and the port is treated as off

#### Scenario: Read answers
- **WHEN** the first read of a block returns with no fault and nothing pending
- **THEN** the value is used and later reads of that block may be made normally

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
- **THEN** neither the device's configuration space nor its registers are accessed

#### Scenario: Device memory access switched off
- **WHEN** the device's command register shows memory access off
- **THEN** the device's own registers are not read until the kernel has switched memory access on

### Requirement: Minimal writes to configuration space
With a port that the firmware left configured, the kernel SHALL write nothing to configuration space except the device's command register: first to enable memory access and disable the legacy interrupt with bus mastering off, and to enable bus mastering only after the driver has reset the device and given it the driver's own memory. It SHALL NOT size or move memory regions, change power states, or access vital product data.

#### Scenario: Start of the driver
- **WHEN** the driver is started on a device that passed identification
- **THEN** the only configuration-space writes are to the device's command register

#### Scenario: Device left running by the firmware
- **WHEN** the firmware left the device with its receiver enabled and with ring addresses of its own
- **THEN** bus mastering is off from the kernel's first write until the driver's reset has completed and the driver's ring addresses are in place, so the device writes to none of the firmware's old memory

#### Scenario: Driver not started
- **WHEN** identification fails
- **THEN** no configuration-space write is made at all

#### Scenario: Driver stops
- **WHEN** the driver stops for any reason after it was started
- **THEN** the kernel switches bus mastering off again

#### Scenario: Bus mastering cannot be switched off
- **WHEN** the device's command register does not read back with bus mastering off
- **THEN** the kernel tries again a limited number of times, and if that fails prints once that the device may still use memory and that the board must be switched off, and shows it on every heartbeat

#### Scenario: The kernel ends by a panic or a fatal exception
- **WHEN** the kernel panics or takes a fatal exception after the driver was prepared
- **THEN** if the fan runs, it is told to run at full speed, and then bus mastering is switched off with one write that takes no lock, is not read back and is not repeated

#### Scenario: The kernel ends by a fatal error and the fan does not run
- **WHEN** the kernel panics or takes a fatal exception and the fan does not run
- **THEN** the board switches itself off without an access to the port before it, and only if that fails is bus mastering switched off by the one write

#### Scenario: Link may go to sleep by itself
- **WHEN** the energy saving of the PCIe link is switched on in the port or the device
- **THEN** the driver is not started, and the kernel says why

#### Scenario: It is not known whether the link may go to sleep
- **WHEN** the port or the device has no PCI Express capability, or its capability list is malformed
- **THEN** the driver is not started, nothing is written to the device, and the kernel says why

#### Scenario: Exception for the test machine
- **WHEN** an image for the board is built with the feature that holds the exceptions for QEMU's devices
- **THEN** the build fails

### Requirement: A device that nothing confines is watched
As long as no hardware limits which memory the device can reach, the kernel SHALL give it addresses of one block of memory only, SHALL keep a known pattern directly before and behind this block and check it whenever it is called and a second has passed since the last check, for as long as the device may use memory, and SHALL print at every start that only the driver keeps the device inside.

#### Scenario: Memory beside the block changes
- **WHEN** the pattern before or behind the block has changed
- **THEN** the driver stops, bus mastering is switched off, and the kernel prints that the board must be switched off

#### Scenario: Memory access refused
- **WHEN** the device or its configuration space reports that an access to memory was refused
- **THEN** the driver stops, bus mastering is switched off, and the kernel prints which of the two reported it

### Requirement: No reliance on the device seeing the CPU's caches
Unless it is proven for the state the firmware leaves, the kernel SHALL NOT rely on the device seeing the CPU's caches. Memory for the device SHALL be cleared and written to memory before the device gets an address of it. What is handed to the device SHALL be written to memory before, and what it hands back SHALL be read from memory. The CPU SHALL NOT change a line of its cache in which the device still owns something.

#### Scenario: Old content of the memory
- **WHEN** the memory for the rings held other data before, and the device does not see the CPU's caches
- **THEN** the device finds no entry that is its own until the driver has handed one over, and never an address the driver did not write

#### Scenario: Neighbours in one cache line
- **WHEN** the device still owns an entry that shares a cache line with one the driver wants to hand over
- **THEN** the driver waits until the whole line is its own

#### Scenario: Longer cache lines
- **WHEN** the CPU reports cache lines longer than the layout allows for, or does not report them
- **THEN** the driver is not started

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
- **THEN** it prints whether an ACPI table is installed, whether the firmware lists the device, the mapping of each block, the IDs, link state, memory regions and capabilities of port and device, the chip version, and the SMMU's mode, and then the power controller's answers after the handover and whether the device was left running

#### Scenario: Probe on a dead port
- **WHEN** the power controller reports the port off after the handover
- **THEN** the probe prints that and ends without reading the port

#### Scenario: Private values
- **WHEN** the probe reads the device's MAC address registers
- **THEN** it prints only whether an address is set, never the address

### Requirement: Nothing in this path outlives a power cycle
No step of reaching the device SHALL write to storage on the board: no firmware variable, no boot configuration, no fuse. Any arrangement made to keep a port alive across the handover SHALL exist in memory only, SHALL be built in only behind its own feature, and SHALL be announced in the boot log.

#### Scenario: Power cycle after a run
- **WHEN** the board is switched off and booted into its own Linux
- **THEN** it behaves as before the run, with no setting changed

#### Scenario: Keep-alive arrangement in use
- **WHEN** an image built with the keep-alive feature boots
- **THEN** the boot log says so before the handover, and an image built without the feature makes no such arrangement
