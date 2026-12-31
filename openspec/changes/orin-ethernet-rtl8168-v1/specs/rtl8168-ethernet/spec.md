## Purpose

Defines the driver for Realtek's RTL8168 family of gigabit Ethernet chips: how it starts the chip, reports the link, sends and receives frames, what it never writes, and how it treats everything the chip reports as untrusted. It runs without any vendor-supplied code or data.

## ADDED Requirements

### Requirement: Chip version read from the chip
The driver SHALL determine the chip version from the chip's own version bits and SHALL start only versions it has settings for.

#### Scenario: Known version
- **WHEN** the version bits match an entry in the driver's table
- **THEN** the driver reports the chip's name and continues

#### Scenario: Unknown version
- **WHEN** the version bits match no entry
- **THEN** the driver reports the number, changes nothing further on the chip, and returns an error

#### Scenario: Device gone
- **WHEN** a register reads as all ones
- **THEN** the driver stops, reports that the device does not answer, and does not interpret the value

### Requirement: Clean start regardless of earlier use
The driver SHALL bring the chip to a known state itself, by masking its interrupts, stopping traffic and resetting it, and SHALL NOT depend on anything firmware or an earlier run left in it.

#### Scenario: Chip used by firmware before
- **WHEN** firmware has sent and received through the chip before the kernel started
- **THEN** the driver stops and resets the chip before the chip is allowed to write to memory again, and after start-up the chip uses only the memory the driver gave it

#### Scenario: Reset does not complete
- **WHEN** the chip does not finish its reset within the time limit
- **THEN** the driver returns an error naming the reset, and leaves traffic disabled

### Requirement: Every wait bounded, and no long blocking call
Each wait on the chip SHALL end by a time limit. Start-up SHALL proceed in steps between which control returns to the caller, so that no single call into the driver lasts longer than 1 ms once the chip has been identified.

#### Scenario: PHY never ready
- **WHEN** the PHY access never reports completion
- **THEN** the access returns an error within its limit and the driver reports the PHY as unusable

#### Scenario: Negotiation takes seconds
- **WHEN** the link takes three seconds to negotiate
- **THEN** the tick count stays correct and the cooling loop keeps its schedule throughout

### Requirement: MAC address read, never written
The driver SHALL read the MAC address from the chip and SHALL NOT write it, neither the working copy nor any stored copy.

#### Scenario: Address read
- **WHEN** the driver starts
- **THEN** it holds the chip's own address and the chip's address registers are unchanged

#### Scenario: Unusable address
- **WHEN** the address read is all zero, all ones or a multicast address
- **THEN** the driver returns an error and does not invent an address

### Requirement: Nothing stored in the chip is changed
The driver SHALL have no operation that writes the chip's EEPROM, eFuse, flash or vital product data, or that puts the chip into a mode which drives the EEPROM's signals, or that programs a PHY page that keeps its contents without power.

#### Scenario: Audit of the register interface
- **WHEN** every write operation the driver's register interface offers is listed
- **THEN** none can reach an address register, a stored-address register, the eFuse or flash registers, and the lock register can take only the values "locked" and "configuration unlocked"

#### Scenario: Forbidden write attempted in a test
- **WHEN** a test build is made to issue such a write
- **THEN** the chip model rejects it and the test fails

### Requirement: No vendor firmware
The driver SHALL work without loading any firmware or patch into the chip or its PHY, SHALL contain no code to load one, and SHALL contain no patch in the form of tables taken from a vendor driver. It SHALL report whether the PHY already carries a patch that something else loaded.

#### Scenario: Start without a patch
- **WHEN** the driver starts on a supported chip
- **THEN** it brings the link up using only register settings that are in its source with their origin noted

#### Scenario: Patch left by Linux or the firmware
- **WHEN** the PHY reports a patch version at start-up
- **THEN** the driver prints that a patch is present and its version word, and works as it would without one

#### Scenario: Lower speed without a patch
- **WHEN** the link negotiates below 1000 Mb/s
- **THEN** the driver works at that speed and reports the speed it got

### Requirement: Link state reported truthfully
The driver SHALL report the link as down, or as up with its speed and duplex, as read from the chip, and SHALL notice a change within two seconds.

#### Scenario: Cable pulled
- **WHEN** the cable is removed while the driver runs
- **THEN** the link is reported down within two seconds, sending returns "link down", and nothing else fails

#### Scenario: Cable back
- **WHEN** the cable is connected again
- **THEN** the link is reported up with its speed, and traffic resumes without a restart

#### Scenario: No cable at boot
- **WHEN** the driver starts with no cable
- **THEN** start-up succeeds, the link is reported down, and the boot continues

### Requirement: Device memory fixed, aligned and owned by the driver
The driver SHALL give the chip only memory from one block set aside for it at start-up, with ring and buffer sizes and alignments as the chip requires, checked when the kernel is built. It SHALL use bus addresses supplied to it for that block and SHALL NOT derive them itself.

#### Scenario: Layout mismatch
- **WHEN** a ring entry's size or a ring's alignment differs from what the chip requires
- **THEN** the kernel does not build

#### Scenario: Addresses above 4 GiB
- **WHEN** the block lies above 4 GiB
- **THEN** the chip is given the full 64-bit addresses and traffic works

### Requirement: Values from the chip are checked before use
The driver SHALL check every length and status it reads from a descriptor or register before using it, SHALL keep its own ring positions, and SHALL drop and count frames that are too long, too short, marked in error, or spread over more than one buffer.

#### Scenario: Length larger than the buffer
- **WHEN** a receive descriptor reports a length larger than its buffer
- **THEN** the frame is dropped and counted, no memory beyond the buffer is read, and the entry is handed back to the chip

#### Scenario: Ownership never returned
- **WHEN** the chip never completes a transmit entry
- **THEN** sending reports "busy" once the ring is full, nothing blocks, and a counter shows the stall

#### Scenario: Frame in error
- **WHEN** a descriptor carries an error bit
- **THEN** the frame is not passed on and the matching counter rises

### Requirement: Received data copied out before it is interpreted
The driver SHALL copy each received frame out of memory the chip can write before any part of the kernel interprets it.

#### Scenario: Chip rewrites a buffer
- **WHEN** the chip overwrites a receive buffer after the frame was taken
- **THEN** the frame the kernel is working on is unchanged

### Requirement: Polled operation with bounded work
The driver SHALL work with the chip's interrupts masked, driven by a poll call that handles at most a fixed number of received and sent frames and never waits. It SHALL NOT disable interrupts.

#### Scenario: Flood of frames
- **WHEN** frames arrive faster than they are polled
- **THEN** each poll returns after its fixed number of frames, excess frames are dropped by the chip and counted, and the driver keeps working afterwards

#### Scenario: Long gap between polls
- **WHEN** no poll happens for ten seconds
- **THEN** the next poll recovers without a restart

### Requirement: Counters and state visible
The driver SHALL keep counts of frames sent and received, drops by cause, overruns and link changes, and make them and the chip version and link state available for the boot log and the live panel. It SHALL NOT print the MAC address in full unless asked to.

#### Scenario: Status line
- **WHEN** the network status is printed
- **THEN** it shows chip name, link state and counters, and the MAC address with its last three bytes hidden
