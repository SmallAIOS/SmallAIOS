## Purpose

Defines what SmallAIOS shows on an attached display on Tegra234 boards during and after UEFI, the checks made before it touches display memory, and how it behaves when no usable display exists.

## ADDED Requirements

### Requirement: SmallAIOS picture before leaving UEFI
When the firmware offers a graphics service, the kernel SHALL clear the whole screen and draw the SmallAIOS logo, name, version, machine name and status before it leaves UEFI. The kernel SHALL NOT draw text over the firmware vendor's logo: it SHALL clear the screen before it prints its first line through the firmware's console.

#### Scenario: Screen attached
- **WHEN** the board boots with a screen attached
- **THEN** the firmware's picture is fully replaced by the SmallAIOS picture, and later text does not overlap the logo

#### Scenario: Different resolution
- **WHEN** the firmware selected a different supported resolution
- **THEN** the picture is centred, keeps its proportions and stays inside the screen

#### Scenario: Status before exit
- **WHEN** the picture is drawn before the kernel has left UEFI
- **THEN** the status reads "starting" and not "ready"

### Requirement: Display failure never stops boot
A missing, unusable or failing display SHALL NOT stop boot, change what the kernel does otherwise, or remove any serial output. The picture SHALL be drawn at most once, SHALL NOT be started again after a failure, and SHALL finish before the final memory map is read.

#### Scenario: No graphics service
- **WHEN** the firmware offers no graphics service
- **THEN** the kernel prints one line on serial saying so and boots normally

#### Scenario: Graphics call fails
- **WHEN** a graphics call returns an error
- **THEN** the kernel stops drawing, reports the error on serial and boots normally

#### Scenario: Drawing is slow
- **WHEN** drawing takes longer than 2 seconds
- **THEN** the kernel makes no further graphics call, says so on serial and boots normally

#### Scenario: Leaving UEFI after drawing
- **WHEN** the picture has been drawn
- **THEN** leaving UEFI succeeds as it does without the picture

### Requirement: Framebuffer description checked before direct writes
After leaving UEFI the kernel SHALL write to display memory only if the device tree describes an enabled framebuffer whose width, height and line length agree with the graphics service, in a known 32-bit format, whose line length and height fit its stated size without overflow. If a check fails, the kernel SHALL make no write and SHALL name the failed check on serial.

#### Scenario: Line length larger than the visible width
- **WHEN** the framebuffer is 1280 pixels wide with 8192 bytes per line
- **THEN** drawing uses 8192 bytes per line and the picture is not skewed

#### Scenario: Size too small
- **WHEN** height times line length is larger than the stated framebuffer size, or overflows
- **THEN** no write is made and the reason is printed on serial

#### Scenario: Descriptions disagree
- **WHEN** the device tree and the graphics service give different dimensions, or the service gives a different address
- **THEN** no write is made and both descriptions are printed on serial

#### Scenario: Graphics service gives no address
- **WHEN** the graphics service reports "block copy only" and address 0, and the dimensions agree
- **THEN** the address from the device tree is used

### Requirement: Framebuffer memory checked before direct writes
The kernel SHALL write to display memory only if the range does not overlap memory the kernel uses, and every page is mapped to its own address, writable, as Device or Normal non-cacheable memory. Otherwise it SHALL make no write and SHALL name the reason on serial.

#### Scenario: One page not usable
- **WHEN** any page of the framebuffer is unmapped, read-only, mapped elsewhere or write-back cached
- **THEN** no write is made and the reason is printed on serial

#### Scenario: Overlap with kernel memory
- **WHEN** the described range overlaps the kernel image, its page tables or its heap
- **THEN** no write is made and the reason is printed on serial

### Requirement: Safe access to display memory
Direct writes SHALL be aligned 32-bit stores inside the checked range. The kernel SHALL NOT use bulk copy, bulk fill or reads on display memory, and SHALL NOT write to it from an interrupt handler.

#### Scenario: Drawing at the edge
- **WHEN** a shape or character extends beyond the screen
- **THEN** only the part inside the screen is written

#### Scenario: Timer interrupt during drawing
- **WHEN** a timer interrupt arrives while the panel is being redrawn
- **THEN** the interrupt is handled without writing to the display and the tick count stays correct

### Requirement: Live panel shows that the kernel is running
When direct writes are allowed, the panel SHALL show uptime that changes at least once a second while the kernel runs. When they are not allowed, the last picture SHALL say that the console continues on serial and SHALL NOT claim that the system is ready.

#### Scenario: Kernel running
- **WHEN** the kernel is idle after boot with a usable framebuffer
- **THEN** the uptime on screen advances every second and matches the serial heartbeat

#### Scenario: Kernel stops after a fault
- **WHEN** the kernel stops after an unrecoverable error
- **THEN** the error goes to serial and the fan is set to full speed first, and only then may the panel be changed to "stopped"

#### Scenario: Fault while drawing
- **WHEN** the fatal error happened during a display write
- **THEN** the kernel makes no further display write

#### Scenario: Framebuffer refused
- **WHEN** the checks refuse direct writes
- **THEN** the screen is left with a picture that names the serial console and its settings

### Requirement: Temperature and fan shown honestly
When temperature or fan readings exist, the panel SHALL show them with the same state as the serial heartbeat. A missing, failed or old reading SHALL be shown as "unknown", never as a number.

#### Scenario: Reading fails
- **WHEN** the latest temperature reading failed or is too old
- **THEN** the panel shows "unknown" for temperature

#### Scenario: Thermal support not built in
- **WHEN** the kernel was built without thermal support
- **THEN** the panel shows temperature and fan as "not monitored"

### Requirement: Boot screen can be left out
The boot screen SHALL be selectable at compile time. A build without it SHALL contain no graphics service call and no framebuffer access. With it, the kernel image SHALL grow by no more than 64 KiB.

#### Scenario: Built without the boot screen
- **WHEN** the Orin image is built with the boot screen off
- **THEN** it boots with the same serial output as before this change

#### Scenario: Size limit
- **WHEN** images with and without the boot screen are compared in CI
- **THEN** the difference is at most 64 KiB
