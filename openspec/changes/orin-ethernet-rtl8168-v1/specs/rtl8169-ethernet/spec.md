## REMOVED Requirements

### Requirement: RTL8169/8168 NIC driver

**Reason**: The driver was written for the Jetson Nano, never ran on hardware, and could not have worked: its ring entries are 256 bytes apart where the chip expects 16.

**Migration**: `rtl8168-ethernet`, "Chip version read from the chip" and "Link state reported truthfully". Only chip versions whose settings are in the driver are started; finding the device on the bus is in `tegra234-pcie-access`.

### Requirement: Frame transmission

**Reason**: Belongs to the removed driver.

**Migration**: `rtl8168-ethernet`, "Polled operation with bounded work" and "Values from the chip are checked before use".

### Requirement: Frame reception

**Reason**: Belongs to the removed driver.

**Migration**: `rtl8168-ethernet`, "Received data copied out before it is interpreted" and "Values from the chip are checked before use".

### Requirement: MAC address

**Reason**: Belongs to the removed driver.

**Migration**: `rtl8168-ethernet`, "MAC address read, never written".

### Requirement: DMA buffer management

**Reason**: Belongs to the removed driver, which passed virtual addresses to the chip.

**Migration**: `rtl8168-ethernet`, "Device memory fixed, aligned and owned by the driver".

### Requirement: Integration with net crate

**Reason**: Belongs to the removed driver. Nothing ever joined it to the protocol code.

**Migration**: `bare-metal-network-interface`, "Works with any device behind the device interface".
