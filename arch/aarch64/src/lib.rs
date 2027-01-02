// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! ARM64 (AArch64) Hardware Abstraction Layer
//!
//! Provides platform-specific initialization and hardware access:
//! - DTB/FDT boot entry point
//! - UART console (PL011 on QEMU virt, NS16550A on Tegra X1)
//! - BSS clearing and stack setup
//!
//! Platform selection via Cargo features:
//! - `qemu-virt` (default): QEMU virt machine
//! - `tegra-x1`: NVIDIA Jetson Nano

#![no_std]

// Bare-metal entry. References linker-defined `__bss_start` / `__bss_end` /
// `__stack_top` symbols that come from `arch/aarch64/linker*.ld`, so it only
// makes sense for `target_os = "none"` builds. The UEFI bin (`smallaios-uefi`,
// target `aarch64-unknown-uefi`) enters via `boot_uefi::efi_main` instead.
#[cfg(target_os = "none")]
pub mod boot;
/// The SmallAIOS picture on an attached screen.
#[cfg(all(feature = "boot-screen", target_os = "uefi"))]
pub mod boot_screen;
pub mod console;
#[cfg(all(feature = "contained", target_os = "uefi"))]
pub mod contained;
/// The Orin's fan, and switching the board off when it cannot be cooled.
#[cfg(all(feature = "uefi", not(feature = "contained"), target_os = "uefi"))]
pub mod cooling;
/// Status, uptime, temperature and fan on that picture, after leaving UEFI.
#[cfg(all(feature = "boot-screen", target_os = "uefi"))]
pub mod live_panel;
#[cfg(all(feature = "contained", target_os = "uefi"))]
use contained as cooling;
#[cfg(all(feature = "contained", target_os = "uefi"))]
use contained as heat;
#[cfg(all(feature = "cooling-test", target_os = "uefi"))]
mod cooling_test;
pub mod el2;
/// Watching the Orin's temperature, and stopping work or the board in time.
#[cfg(all(feature = "uefi", not(feature = "contained"), target_os = "uefi"))]
pub mod heat;
#[cfg(all(
    any(
        feature = "cooling-test",
        feature = "heat-board-test",
        feature = "heat-silent-test",
        feature = "soak-board-test"
    ),
    target_os = "uefi"
))]
mod heat_test;
#[cfg(all(feature = "uefi", not(feature = "contained"), target_os = "uefi"))]
pub mod one_page;
// Exception vectors. In the UEFI builds they are installed only after the
// kernel has left UEFI.
#[cfg(all(feature = "orin-gpu", not(feature = "contained"), target_os = "uefi"))]
pub mod cache;
#[cfg(any(target_os = "none", target_os = "uefi"))]
pub mod exceptions;
#[cfg(feature = "tegra-x1")]
pub mod fb_console;
#[cfg(feature = "tegra-x1")]
pub mod gicv2;
#[cfg(any(feature = "qemu-virt", feature = "tegra234"))]
pub mod gicv3;
/// The Orin's GPU, one permitted step at a time.
#[cfg(all(feature = "orin-gpu", not(feature = "contained"), target_os = "uefi"))]
pub mod gpu;
#[cfg(all(
    feature = "orin-gpu",
    feature = "llm",
    not(feature = "contained"),
    target_os = "uefi"
))]
mod gpu_answer;
#[cfg(all(feature = "orin-gpu", not(feature = "contained"), target_os = "uefi"))]
mod gpu_kernels;
#[cfg(all(feature = "orin-gpu", not(feature = "contained"), target_os = "uefi"))]
mod gpu_prepare;
#[cfg(all(feature = "orin-gpu", feature = "cooling-test", target_os = "uefi"))]
mod gpu_test;
#[cfg(all(feature = "orin-gpu", feature = "cooling-test", target_os = "uefi"))]
mod gpu_test_context;
#[cfg(all(feature = "orin-gpu", feature = "cooling-test", target_os = "uefi"))]
mod gpu_test_copy;
#[cfg(all(feature = "orin-gpu", feature = "cooling-test", target_os = "uefi"))]
mod gpu_test_launch;
#[cfg(all(feature = "orin-gpu", feature = "cooling-test", target_os = "uefi"))]
mod gpu_test_pmu;
#[cfg(all(feature = "orin-gpu", not(feature = "contained"), target_os = "uefi"))]
mod gpu_window;
pub mod interrupts;
/// Boot-time checks of the exception entry code. Test builds only.
#[cfg(all(feature = "irq-selftest", any(target_os = "none", target_os = "uefi")))]
pub mod irq_selftest;
/// Where the time of an answer goes.
#[cfg(all(
    feature = "launch-times",
    not(feature = "contained"),
    target_os = "uefi"
))]
mod launch_times;
/// An answer from that model.
#[cfg(all(feature = "llm", target_os = "uefi"))]
pub mod llm;
/// A register read that may fail. Probe builds only.
#[cfg(all(feature = "pcie-probe", target_os = "uefi"))]
pub mod marked_read;
/// Whether anything still writes to UEFI's old memory. Probe builds only.
#[cfg(all(feature = "memory-watch", target_os = "uefi"))]
pub mod memory_watch;
#[cfg(all(not(feature = "contained"), target_os = "uefi"))]
pub(crate) mod mmio;
/// A model from the stick the kernel was started from.
#[cfg(all(feature = "model-files", target_os = "uefi"))]
pub mod model;
pub mod paging;
#[cfg(all(feature = "pcie-probe", target_os = "uefi"))]
mod pcie_firmware;
/// Make UEFI leave that port on. For a board test only.
#[cfg(all(feature = "pcie-keep", target_os = "uefi"))]
pub mod pcie_keep;
/// What is left of the network chip's PCIe port after leaving UEFI.
#[cfg(all(feature = "pcie-probe", target_os = "uefi"))]
pub mod pcie_probe;
#[cfg(all(feature = "pcie-probe-test", target_os = "uefi"))]
mod pcie_test;
pub mod platform;
/// The stages that read the Orin's rates and its power sensor.
#[cfg(all(feature = "orin-rates", not(feature = "contained"), target_os = "uefi"))]
pub mod rates;
#[cfg(all(feature = "rates-test", target_os = "uefi"))]
mod rates_test;
/// Speculative-execution silicon detection + profile selection
/// (OpenSpec `spec-exec-mitigations-v1`, Phase 3 — aarch64).
pub mod security;
pub mod syscall;
#[cfg(all(feature = "thermal-probe", target_os = "uefi"))]
pub mod thermal_probe;
/// Timer interrupt and idle-loop heartbeat (QEMU `virt` on bare metal, and
/// the UEFI builds).
#[cfg(any(all(feature = "qemu-virt", target_os = "none"), target_os = "uefi"))]
pub mod tick;
pub mod uart;
#[cfg(feature = "fs-block-virtio")]
pub mod virtio_blk;

#[cfg(feature = "tegra-x1")]
pub mod image_header;
#[cfg(feature = "tegra-x1")]
pub mod onnx_demo;
#[cfg(feature = "tegra-x1")]
pub mod tegra_dc;
#[cfg(feature = "tegra-x1")]
pub mod tegra_edid;
#[cfg(feature = "tegra-x1")]
pub mod tegra_pcie;
#[cfg(feature = "tegra-x1")]
pub mod tegra_sor;

// UEFI boot path for Tegra234. The types module compiles for any target as
// long as `uefi` is on (lets host tests reach the GUID parsing code);
// `boot_uefi::efi_main` uses `extern "efiapi"` which is portable.
#[cfg(feature = "uefi")]
pub mod boot_uefi;
#[cfg(feature = "tegra234")]
pub mod tegra234_uart;
#[cfg(feature = "uefi")]
pub mod uefi;
/// The move from UEFI's EL2 to our EL1.
#[cfg(all(feature = "uefi", target_os = "uefi"))]
pub mod uefi_el1;
#[cfg(all(any(feature = "model-files", feature = "orin-gpu"), target_os = "uefi"))]
mod uefi_files;

/// Kept free at the start of the first memory region, for the kernel image,
/// stack and BSS on bare metal.
#[cfg(not(feature = "uefi"))]
const HEAP_OFFSET: usize = 16 * 1024 * 1024;

/// Kernel entry point called from assembly boot code.
///
/// At this point we have:
/// - BSS zeroed
/// - Stack pointer set to __stack_top
/// - DTB pointer in `dtb_addr` (x0 from firmware/QEMU)
#[no_mangle]
pub extern "C" fn kernel_main(dtb_addr: u64) -> ! {
    // Initialize UART (no-op on Tegra where U-Boot pre-inits)
    uart::init();

    uart::puts("\n");
    uart::puts("========================================\n");
    uart::puts("  SmallAIOS ");
    uart::puts(smallaios_kernel::VERSION);
    uart::puts("\n");
    #[cfg(feature = "qemu-virt")]
    uart::puts("  Platform: AArch64 (QEMU virt)\n");
    #[cfg(feature = "tegra-x1")]
    uart::puts("  Platform: Tegra X1 (Jetson Nano)\n");
    #[cfg(feature = "tegra234")]
    uart::puts("  Platform: Tegra234 (Jetson Orin)\n");
    uart::puts("========================================\n");
    uart::puts("\n");

    // ── Stage 1: Early init ──────────────────────────────────────────
    uart::puts("[boot] Stage 1: Early initialization\n");

    #[cfg(feature = "qemu-virt")]
    uart::puts("[uart] PL011 @ 0x09000000 initialized\n");
    #[cfg(feature = "tegra-x1")]
    uart::puts("[uart] NS16550A @ 0x70006000 (pre-init by U-Boot)\n");

    uart::puts("[boot] BSS cleared, stack initialized\n");

    // Read and display current exception level
    let current_el: u64;
    unsafe {
        core::arch::asm!("mrs {}, CurrentEL", out(reg) current_el);
    }
    uart::puts("[boot] Running at EL");
    uart::put_dec((current_el >> 2) & 0x3);
    uart::puts("\n");

    // Say which EL the firmware handed over at, and install the exception
    // vectors before anything else can fault. From here on a fault prints
    // an `[exc] FATAL` line instead of hanging silently.
    #[cfg(any(target_os = "none", target_os = "uefi"))]
    #[cfg_attr(
        not(any(feature = "qemu-virt", target_os = "uefi")),
        allow(unused_variables)
    )]
    let vectors_installed = {
        uart::puts("[boot] Entered at EL");
        uart::put_dec(el2::BOOT_ENTRY_EL.load(core::sync::atomic::Ordering::Relaxed));
        uart::puts("\n");
        install_vectors()
    };

    uart::puts("[boot] DTB address: 0x");
    uart::put_hex(dtb_addr);
    uart::puts("\n");

    // Before anything that takes time or could go wrong: leaving UEFI
    // stopped the fan.
    #[cfg(all(feature = "uefi", target_os = "uefi"))]
    cooling::start(vectors_installed);

    // Speculative-execution silicon detection + profile selection.
    // OpenSpec `spec-exec-mitigations-v1` (Phase 3 — aarch64). Runs before
    // the syscall path is reachable so the dispatch barrier profile is
    // already published. Never panics — boot always continues.
    security::spec_exec::init();

    // ── Stage 2: Memory ──────────────────────────────────────────────
    uart::puts("\n[boot] Stage 2: Memory detection\n");

    let mut phys_map = smallaios_kernel::mem::phys::PhysMemoryMap::new();

    // Tegra234 with NVIDIA's UEFI doesn't expose `/memory@…` nodes in
    // the DTB (root holds only `/tegra-carveouts` and `/bus@0`). The
    // firmware-blessed source of truth for usable RAM is the EFI
    // memory map, harvested by `boot_uefi::harvest_efi_memory_map`
    // before `kernel_main` is called. Iterate the harvested regions
    // here and skip the FDT-based parser.
    //
    // For qemu-virt and tegra-x1 we still use the existing DTB parser
    // — those firmwares populate `/memory@…` normally.
    #[cfg(feature = "uefi")]
    {
        let count = boot_uefi::efi_memory_region_count();
        for i in 0..count {
            if let Some(r) = boot_uefi::efi_memory_region(i) {
                let _ = phys_map.add_region(
                    smallaios_kernel::mem::PhysAddr::new(r.base as usize),
                    r.size as usize,
                    smallaios_kernel::mem::phys::RegionKind::Usable,
                );
            }
        }
    }
    // QEMU passes no device tree pointer (x0 = 0) when it loads the kernel
    // as an ELF. Reading address 0 as a device tree is not valid, and in a
    // debug build the null-pointer check there panics.
    #[cfg(not(feature = "uefi"))]
    if dtb_addr != 0 {
        unsafe {
            smallaios_kernel::mem::phys::parse_dtb(dtb_addr as usize, &mut phys_map);
        }
    } else {
        uart::puts("[mem]  No device tree passed (DTB address is 0)\n");
    }
    let region_count = phys_map.count();
    let usable_mib = phys_map.total_usable() / 1024 / 1024;
    uart::puts("[mem]  DTB parsed: ");
    uart::put_dec(region_count as u64);
    uart::puts(" region(s), ");
    uart::put_dec(usable_mib as u64);
    uart::puts(" MiB usable RAM\n");

    // ── Stage 2.5: Heap allocator ──────────────────────────────────────
    uart::puts("\n[boot] Stage 2.5: Heap allocator\n");
    #[cfg(feature = "uefi")]
    let heap = boot_uefi::heap_region().map(|r| (r.base as usize, r.size as usize));
    // The kernel, its stack and its variables are at the start of the first
    // region.
    #[cfg(not(feature = "uefi"))]
    let heap = phys_map.usable_regions().next().and_then(|r| {
        let size = r.size.checked_sub(HEAP_OFFSET).filter(|&size| size > 0)?;
        Some((r.base.as_usize() + HEAP_OFFSET, size))
    });
    if let Some((base, size)) = heap {
        // SAFETY: free memory, and nothing has used the heap yet.
        let used = unsafe {
            smallaios_kernel::mem::global::global_allocator()
                .init(smallaios_kernel::mem::PhysAddr::new(base), size)
        };
        uart::puts("[heap] Initialized: ");
        uart::put_dec((used / 1024 / 1024) as u64);
        uart::puts(" MiB at 0x");
        uart::put_hex(base as u64);
        uart::puts("\n");
    } else {
        uart::puts("[heap] WARN: no memory region has room for the heap\n");
    }

    // ── Stage 3: Interrupt controller ────────────────────────────────
    uart::puts("\n[boot] Stage 3: Interrupt controller\n");
    #[cfg(feature = "qemu-virt")]
    uart::puts("[irq]  QEMU virt: expecting a GICv3\n");
    #[cfg(any(all(feature = "qemu-virt", target_os = "none"), target_os = "uefi"))]
    let tick_running = if vectors_installed {
        // SAFETY: boot CPU, once, with the exception vectors installed.
        unsafe { tick::start() }
    } else {
        uart::puts("[irq]  SKIP reason=no-vectors: nothing could handle an interrupt.\n");
        uart::puts("[irq]       Interrupts stay off.\n");
        false
    };
    #[cfg(all(feature = "uefi", target_os = "uefi"))]
    let tick_running = cooling::after_timer(tick_running);
    #[cfg(feature = "tegra-x1")]
    {
        uart::puts("[irq]  GICv2 GICD @ 0x");
        uart::put_hex(platform::GICD_BASE as u64);
        uart::puts(", GICC @ 0x");
        uart::put_hex(platform::GICC_BASE as u64);
        uart::puts("\n");
        uart::puts("[irq]  Interrupts stay off: no GICv2 interrupt path yet\n");
    }
    #[cfg(all(feature = "tegra234", target_os = "none"))]
    uart::puts("[irq]  Interrupts stay off: the tick is not wired up for Tegra234 yet\n");

    // ── Stage 4: PCIe bus (Tegra only) ───────────────────────────────
    #[cfg(feature = "tegra-x1")]
    {
        uart::puts("\n[boot] Stage 4: PCIe enumeration\n");
        uart::puts("[pcie] Tegra AFI controller @ 0x");
        uart::put_hex(platform::PCIE_AFI_BASE as u64);
        uart::puts("\n");
        uart::puts("[pcie] Enabling clocks and PHY...\n");

        let pcie_ok = unsafe { tegra_pcie::init() };
        if pcie_ok {
            uart::puts("[pcie] Link up, scanning bus 0...\n");
            let devices = unsafe { tegra_pcie::enumerate_bus(0) };
            let count = devices.count();
            uart::puts("[pcie] Found ");
            uart::put_dec(count as u64);
            uart::puts(" device(s):\n");

            for i in 0..count {
                if let Some(dev) = devices.get(i) {
                    uart::puts("[pcie]   ");
                    uart::put_dec(dev.bus as u64);
                    uart::puts(":");
                    uart::put_dec(dev.device as u64);
                    uart::puts(".");
                    uart::put_dec(dev.function as u64);
                    uart::puts("  vendor=0x");
                    uart::put_hex16(dev.vendor_id);
                    uart::puts(" device=0x");
                    uart::put_hex16(dev.device_id);
                    uart::puts(" class=0x");
                    uart::put_hex16(((dev.class_code as u16) << 8) | dev.subclass as u16);
                    // Identify known devices
                    if dev.vendor_id == 0x10EC
                        && (dev.device_id == 0x8168 || dev.device_id == 0x8169)
                    {
                        uart::puts("  <-- RTL8168/8169 GbE");
                    }
                    uart::puts("\n");

                    // Show active BARs
                    for bar_idx in 0..6 {
                        if dev.bar_sizes[bar_idx] > 0 {
                            uart::puts("[pcie]     BAR");
                            uart::put_dec(bar_idx as u64);
                            uart::puts(": 0x");
                            uart::put_hex(dev.bars[bar_idx]);
                            uart::puts("  size=");
                            let size = dev.bar_sizes[bar_idx];
                            if size >= 1024 * 1024 {
                                uart::put_dec(size / 1024 / 1024);
                                uart::puts(" MiB");
                            } else if size >= 1024 {
                                uart::put_dec(size / 1024);
                                uart::puts(" KiB");
                            } else {
                                uart::put_dec(size);
                                uart::puts(" B");
                            }
                            uart::puts("\n");
                        }
                    }
                }
            }
        } else {
            uart::puts("[pcie] Link training failed -- no PCIe devices\n");
        }
    }

    // ── Stage 5: Display init (Tegra only) ────────────────────────────
    #[cfg(feature = "tegra-x1")]
    {
        uart::puts("\n[boot] Stage 5: Display initialization\n");

        // Detect video mode from EDID (or fallback to 1080p)
        uart::puts("[hdmi] Reading EDID via DPAUX1/DDC...\n");
        unsafe { tegra_edid::dpaux_init() };
        let mode = unsafe { tegra_edid::detect_mode() };
        uart::puts("[hdmi] Mode: ");
        uart::put_dec(mode.width as u64);
        uart::puts("x");
        uart::put_dec(mode.height as u64);
        uart::puts(" @ ");
        uart::put_dec(mode.pixel_clock_khz as u64 / 1000);
        uart::puts(" MHz\n");

        // Initialize SOR0 (HDMI serializer)
        uart::puts("[hdmi] Initializing SOR0 (PLLD + TMDS PHY)...\n");
        let sor_ok = unsafe { tegra_sor::sor_init(&mode) };
        match sor_ok {
            Ok(()) => {
                uart::puts("[hdmi] SOR0 initialized, PLL locked\n");

                // Initialize DC0 (display controller)
                uart::puts("[hdmi] Initializing DC0 (framebuffer DMA)...\n");
                unsafe {
                    tegra_dc::dc_init(&mode, platform::FRAMEBUFFER_BASE);
                }
                uart::puts("[hdmi] DC0 enabled, framebuffer @ 0x");
                uart::put_hex(platform::FRAMEBUFFER_BASE as u64);
                uart::puts("\n");

                // Initialize framebuffer console
                let stride = tegra_dc::align_stride_64(
                    mode.width as usize * 4, // RGBA8888 = 4 bpp
                );
                unsafe {
                    console::init(
                        platform::FRAMEBUFFER_BASE,
                        mode.width as usize,
                        mode.height as usize,
                        stride,
                    );
                }
                uart::puts("[hdmi] Framebuffer console ready\n");
            }
            Err(_) => {
                uart::puts("[hdmi] WARN: SOR0 PLL lock failed, continuing without HDMI\n");
            }
        }
    }

    // ── Stage 6: ONNX inference demo (Tegra only) ──────────────────
    #[cfg(feature = "tegra-x1")]
    {
        uart::puts("\n[boot] Stage 6: ONNX inference demo\n");
        onnx_demo::run_cpu_inference_demo();
        onnx_demo::run_gpu_status_demo();
    }

    // ── Boot complete ────────────────────────────────────────────────
    console::puts("\n========================================\n");
    console::puts("  SmallAIOS ");
    console::puts(smallaios_kernel::VERSION);
    console::puts(" ready\n");
    #[cfg(feature = "tegra-x1")]
    console::puts("  Serial: ttyS0 @ 115200\n");
    console::puts("========================================\n");
    console::puts("\n");

    #[cfg(all(feature = "thermal-probe", target_os = "uefi"))]
    if vectors_installed && boot_uefi::boot_services_exited() {
        // SAFETY: `dtb_addr` is the device tree UEFI published.
        unsafe { thermal_probe::after_exit(dtb_addr as *const core::ffi::c_void) };
    }

    // A console that lost output looks like a kernel that skipped steps.
    #[cfg(feature = "tegra234")]
    if tegra234_uart::dropped() > 0 {
        uart::puts("[uart] Bytes lost so far: ");
        uart::put_dec(tegra234_uart::dropped() as u64);
        uart::puts("\n");
    }

    #[cfg(any(all(feature = "qemu-virt", target_os = "none"), target_os = "uefi"))]
    if tick_running {
        // With a running tick UEFI is gone and faults are caught. The fan
        // runs, too, if that is our job.
        #[cfg(all(feature = "boot-screen", target_os = "uefi"))]
        live_panel::start();
        // SAFETY: `dtb_addr` is the device tree UEFI published, UEFI is gone
        // and faults are caught.
        #[cfg(all(feature = "pcie-probe", target_os = "uefi"))]
        unsafe {
            pcie_probe::after_exit(dtb_addr as *const core::ffi::c_void)
        };
        // Only with a line in `\gpu\stage.txt`; without one this does and
        // says nothing.
        #[cfg(all(feature = "orin-rates", not(feature = "contained"), target_os = "uefi"))]
        rates::run();
        #[cfg(all(feature = "llm", target_os = "uefi"))]
        llm::run();
        #[cfg(all(feature = "orin-gpu", not(feature = "contained"), target_os = "uefi"))]
        gpu::run();
        // A stage that changed a rate and did not end with the GPU's steps.
        #[cfg(all(feature = "orin-rates", not(feature = "contained"), target_os = "uefi"))]
        rates::work_ended();
        #[cfg(feature = "irq-selftest")]
        irq_selftest::run();
        #[cfg(all(
            any(
                feature = "cooling-test",
                feature = "heat-board-test",
                feature = "heat-silent-test",
                feature = "soak-board-test"
            ),
            target_os = "uefi"
        ))]
        heat_test::run();
        #[cfg(not(feature = "irq-selftest"))]
        tick::idle_loop();
    }

    halt_loop();
}

/// Install the exception vectors and say so. Returns whether they are ours.
#[cfg(any(target_os = "none", target_os = "uefi"))]
fn install_vectors() -> bool {
    // While UEFI is running, its vectors serve its own timer interrupt.
    #[cfg(target_os = "uefi")]
    if !boot_uefi::boot_services_exited() {
        uart::puts("[boot] Exception vectors: left to UEFI, which is still running\n");
        return false;
    }
    // SAFETY: early boot, interrupts still masked.
    match unsafe { exceptions::install() } {
        Ok(table) => {
            uart::puts("[boot] Exception vectors at 0x");
            uart::put_hex(table);
            uart::puts("\n");
        }
        Err(e) => {
            uart::puts("[boot] WARN: exception vectors not installed: ");
            uart::puts(e.name());
            uart::puts("\n");
            return false;
        }
    }
    // Use them once while nothing depends on them yet.
    #[cfg(target_os = "uefi")]
    {
        uart::puts("[boot] Exception vectors: system call and back ... ");
        uart::flush();
        // SAFETY: installed just above.
        let answer = unsafe { exceptions::svc_round_trip() };
        if answer != smallaios_kernel::syscall::SyscallError::NoSys.as_i64() {
            uart::puts("WRONG ANSWER 0x");
            uart::put_hex(answer as u64);
            uart::puts("\n");
            return false;
        }
        uart::puts("ok\n");
    }
    true
}

/// Halt the CPU using WFI (Wait For Interrupt).
pub fn halt_loop() -> ! {
    loop {
        unsafe {
            core::arch::asm!("wfi");
        }
    }
}

#[cfg(not(test))]
#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    uart::puts("[SmallAIOS] PANIC: ");
    if let Some(location) = info.location() {
        uart::puts(location.file());
        uart::puts(":");
        uart::put_dec(location.line() as u64);
    }
    uart::puts("\n");
    // Where the kernel has a fan to look after, that comes first.
    #[cfg(all(feature = "uefi", target_os = "uefi"))]
    cooling::end_fatal();
    #[cfg(not(all(feature = "uefi", target_os = "uefi")))]
    halt_loop();
}
