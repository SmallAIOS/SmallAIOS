// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! From UEFI's EL2 to our own EL1, with the MMU on.
//!
//! UEFI on a Jetson Orin starts us at EL2. The kernel belongs at EL1: that
//! is where the exception vectors, the timer code and QEMU testing are, and
//! it leaves EL2 free for something more trusted to contain this kernel
//! later.
//!
//! `crate::boot` makes the same move on bare metal, where the MMU is off.
//! Here it is on, the caches hold live data, and turning it off would mean
//! cleaning them first. So the MMU stays on and EL1 starts out on UEFI's
//! own page tables, which map everything at its physical address.
//!
//! # Making UEFI's tables fit EL1
//!
//! The same table entry means different things at the two levels:
//!
//! | Bit | At EL2 | At EL1 |
//! |-----|--------|--------|
//! | 54  | no execute | no execute *at EL0* |
//! | 53  | reserved, ignored | no execute at EL1 (`PXN`) |
//! | 6   | reserved | accessible from EL0, and then never executable at EL1 |
//!
//! Used unchanged, device registers would be executable at EL1 and the CPU
//! could fetch from them speculatively. So every entry that is not
//! executable at EL2, or that is device memory, gets bit 53, and every
//! entry loses bit 6. EL2 ignores both changes.
//!
//! # Order of work
//!
//! Everything that can be checked is checked first. Until the `eret` the
//! kernel can still give up, say why, and carry on at EL2 without a tick.
//!
//! 1. Read the EL2 state and refuse anything unexpected.
//! 2. Read the interrupt controller from EL2, so that if EL1 cannot reach it
//!    the two cases can be told apart.
//! 3. Walk the page tables, then patch them.
//! 4. Program EL2's controls and the whole EL1 translation regime.
//! 5. Ask the MMU, still from EL2, how EL1 will translate each address the
//!    kernel needs first.
//! 6. `eret`.
//!
//! Each step prints a line beginning `>>` before it does anything that could
//! hang, so the last line on the console names the culprit.
//!
//! # After the drop
//!
//! Nothing runs at EL2 any more, but a trap can still go there: an illegal
//! `eret`, a stray `hvc`, a trap control that should have been off. UEFI's
//! handlers are gone by then. A small vector table of our own catches those,
//! prints one `[el2] FATAL` line, and stops.

use core::arch::{asm, global_asm, naked_asm};
use core::sync::atomic::{AtomicBool, Ordering};

use crate::el2::*;
use crate::{exceptions, gicv3, interrupts, platform, uart};

// ─── Register values ─────────────────────────────────────────────────────────

/// `SCTLR_EL1` with the MMU and caches off: only the bits that are reserved
/// as one on ARMv8.0.
const SCTLR_EL1_MMU_OFF: u64 = 0x30D0_0800;
/// The same with `M`, `C`, `I` and `SA` (stack alignment check) on. `A` is
/// off because the compiler may emit unaligned accesses for this target.
const SCTLR_EL1_MMU_ON: u64 = SCTLR_EL1_MMU_OFF | (1 << 0) | (1 << 2) | (1 << 3) | (1 << 12);

/// `HCR_EL2`: EL1 is AArch64, and pointer-authentication instructions and
/// keys do not trap (`APK`, `API`). Everything else off, `TGE` and the
/// interrupt routing bits in particular.
const HCR_EL2_FOR_EL1: u64 = HCR_EL2_RW | (1 << 40) | (1 << 41);

const HCR_E2H: u64 = 1 << 34;

/// The interrupts the tick may use: the virtual and the physical timer.
const TIMER_PPIS: u32 = (1 << interrupts::VTIMER_IRQ) | (1 << interrupts::TIMER_IRQ);

/// Build `TCR_EL1` from UEFI's `TCR_EL2`.
///
/// Bits 15:0 (region size, walk cacheability, granule) sit in the same
/// place; the physical address size moves from bit 16 to bit 32. The upper
/// address range, which EL2 does not have, is switched off (`EPD1`) with
/// valid values in its size and granule fields.
const fn tcr_el1_from_el2(tcr_el2: u64) -> u64 {
    const T1SZ_16: u64 = 16 << 16;
    const EPD1: u64 = 1 << 23;
    const TG1_4K: u64 = 0b10 << 30;
    (tcr_el2 & 0xFF3F) | (((tcr_el2 >> 16) & 0b111) << 32) | T1SZ_16 | EPD1 | TG1_4K
}

// The bits Linux gives the same names (arch/arm64/tools/sysreg).
const _: () = assert!(SCTLR_EL1_MMU_ON == 0x30D0_180D);
const _: () = assert!(HCR_EL2_FOR_EL1 == 0x0000_0300_8000_0000);
const _: () = assert!(tcr_el1_from_el2(0x8085_3510) == 0x0005_8090_3510);

/// Why the kernel stayed at EL2.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Refusal(&'static str);

/// Refuse any EL2 configuration whose page tables or registers would not
/// mean what this module takes them to mean.
const fn check_el2_state(hcr: u64, sctlr: u64, tcr: u64) -> Result<(), Refusal> {
    // With E2H set the EL2 registers have the EL1 layout.
    if hcr & HCR_E2H != 0 {
        return Err(Refusal("hcr-e2h-set"));
    }
    const M_C_I: u64 = (1 << 0) | (1 << 2) | (1 << 12);
    if sctlr & M_C_I != M_C_I {
        return Err(Refusal("mmu-or-caches-off"));
    }
    // WXN (19) would change what is executable, EE (25) the byte order.
    if sctlr & ((1 << 19) | (1 << 25)) != 0 {
        return Err(Refusal("sctlr-wxn-or-big-endian"));
    }
    if (tcr >> 14) & 0b11 != 0 {
        return Err(Refusal("granule-not-4k"));
    }
    let t0sz = tcr & 0x3F;
    if t0sz < 16 || t0sz > 39 {
        return Err(Refusal("address-size-out-of-range"));
    }
    // TBI (20), HA (21), HD (22), HPD (24) and DS (32) each change how
    // addresses or entries are read. UEFI sets none of them.
    if tcr & ((1 << 20) | (1 << 21) | (1 << 22) | (1 << 24) | (1 << 32)) != 0 {
        return Err(Refusal("tcr-has-unexpected-feature"));
    }
    Ok(())
}

const _: () = {
    const SCTLR_OK: u64 = 0x1005;
    const TCR_OK: u64 = 0x8085_3510;
    assert!(check_el2_state(1 << 27, SCTLR_OK, TCR_OK).is_ok());
    assert!(check_el2_state(HCR_E2H, SCTLR_OK, TCR_OK).is_err());
    assert!(check_el2_state(0, SCTLR_OK & !1, TCR_OK).is_err());
    assert!(check_el2_state(0, SCTLR_OK | 1 << 19, TCR_OK).is_err());
    assert!(check_el2_state(0, SCTLR_OK, TCR_OK | 1 << 14).is_err());
    assert!(check_el2_state(0, SCTLR_OK, TCR_OK | 1 << 21).is_err());
    assert!(check_el2_state(0, SCTLR_OK, (TCR_OK & !0x3F) | 15).is_err());
};

// ─── Page-table entries ──────────────────────────────────────────────────────

pub(crate) const DESC_VALID: u64 = 1 << 0;
/// In a valid entry above the last level: points to another table.
/// At the last level it must be set.
pub(crate) const DESC_TABLE_OR_PAGE: u64 = 1 << 1;
/// `AP[1]`: accessible from EL0.
const LEAF_EL0: u64 = 1 << 6;
pub(crate) const LEAF_NOT_GLOBAL: u64 = 1 << 11;
pub(crate) const LEAF_CONTIGUOUS: u64 = 1 << 52;
pub(crate) const LEAF_PXN: u64 = 1 << 53;
/// `XN` at EL2, `UXN` at EL1.
pub(crate) const LEAF_XN: u64 = 1 << 54;
/// `NSTable`, `APTable`, `XNTable`, `PXNTable`: limits that a table entry
/// puts on everything below it.
pub(crate) const TABLE_LIMITS: u64 = 0b1_1111 << 59;
pub(crate) const DESC_ADDRESS: u64 = 0x0000_FFFF_FFFF_F000;

/// Whether entry `desc` selects device memory. `MAIR` holds one byte per
/// attribute index; device types have a zero upper half.
const fn is_device(desc: u64, mair: u64) -> bool {
    let index = (desc >> 2) & 0b111;
    (mair >> (index * 8)) & 0xF0 == 0
}

/// A leaf entry as EL1 needs it.
const fn leaf_for_el1(desc: u64, mair: u64) -> u64 {
    let desc = desc & !LEAF_EL0;
    if desc & LEAF_XN != 0 || is_device(desc, mair) {
        desc | LEAF_PXN
    } else {
        desc
    }
}

/// Whether EL1 may execute from a leaf.
const fn is_el1_code(desc: u64) -> bool {
    desc & (LEAF_XN | LEAF_PXN | LEAF_EL0) == 0
}

const _: () = {
    // Index 0 device, index 1 normal write-back.
    const MAIR: u64 = 0xFF00;
    const DEVICE: u64 = 0b01;
    const NORMAL: u64 = 0b01 | (1 << 2);
    assert!(leaf_for_el1(NORMAL, MAIR) == NORMAL);
    assert!(leaf_for_el1(NORMAL | LEAF_EL0, MAIR) == NORMAL);
    assert!(leaf_for_el1(NORMAL | LEAF_XN, MAIR) == NORMAL | LEAF_XN | LEAF_PXN);
    assert!(leaf_for_el1(DEVICE, MAIR) == DEVICE | LEAF_PXN);
    assert!(is_el1_code(NORMAL) && !is_el1_code(NORMAL | LEAF_XN));
};

/// Shape of a translation table tree with a 4 KiB granule.
#[derive(Clone, Copy)]
pub(crate) struct Tree {
    pub root: u64,
    /// Level of the root table: 0, 1 or 2.
    pub level: u32,
    pub entries: usize,
}

/// Address bits below those a table at `level` resolves.
pub(crate) const fn level_shift(level: u32) -> u32 {
    39 - 9 * level
}

impl Tree {
    /// `t0sz` must have passed [`check_el2_state`].
    pub(crate) const fn new(ttbr: u64, t0sz: u64) -> Self {
        let bits = 64 - t0sz as u32;
        let level = if bits > 39 {
            0
        } else if bits > 30 {
            1
        } else {
            2
        };
        Self {
            root: ttbr & 0x0000_FFFF_FFFF_FFFE,
            level,
            entries: 1 << (bits - level_shift(level)),
        }
    }
}

const _: () = {
    let t = Tree::new(0x1000, 16);
    assert!(t.level == 0 && t.entries == 512);
    let t = Tree::new(0x1000, 20);
    assert!(t.level == 0 && t.entries == 32);
    let t = Tree::new(0x1000, 25);
    assert!(t.level == 1 && t.entries == 512);
    let t = Tree::new(0x1000, 39);
    assert!(t.level == 2 && t.entries == 16);
};

/// What a walk saw.
#[derive(Default)]
struct Walk {
    tables: u64,
    leaves: u64,
    changed: u64,
}

/// Visit every entry below one table. With `patch` unset nothing is written,
/// and anything the patch could not handle is refused.
///
/// # Safety
/// `table` must be a live table at `level` of the current EL2 tree, mapped
/// at its physical address.
unsafe fn walk(
    table: u64,
    level: u32,
    entries: usize,
    mair: u64,
    patch: bool,
    seen: &mut Walk,
) -> Result<(), Refusal> {
    seen.tables += 1;
    if !patch && translate(Regime::El2Write, table) & (1 | DESC_ADDRESS) != table & DESC_ADDRESS {
        return Err(Refusal("page-table-not-writable"));
    }
    for i in 0..entries {
        let slot = (table as *mut u64).wrapping_add(i);
        let desc = unsafe { slot.read_volatile() };
        if desc & DESC_VALID == 0 {
            continue;
        }
        let points_on = desc & DESC_TABLE_OR_PAGE != 0;
        if level < 3 && points_on {
            if desc & TABLE_LIMITS != 0 {
                return Err(Refusal("table-entry-has-limits"));
            }
            unsafe { walk(desc & DESC_ADDRESS, level + 1, 512, mair, patch, seen)? };
            continue;
        }
        if level == 0 || (level == 3 && !points_on) {
            return Err(Refusal("invalid-entry-type"));
        }
        if desc & (LEAF_NOT_GLOBAL | LEAF_CONTIGUOUS) != 0 {
            return Err(Refusal("leaf-not-global-or-contiguous"));
        }
        seen.leaves += 1;
        let wanted = leaf_for_el1(desc, mair);
        if wanted != desc {
            seen.changed += 1;
            if patch {
                // Only permission bits change, and only ones this regime
                // ignores, so the entry need not be taken out of use first.
                unsafe { slot.write_volatile(wanted) };
            }
        }
    }
    Ok(())
}

/// The leaf entry that maps `va`, or 0.
///
/// # Safety
/// As for [`walk`].
pub(crate) unsafe fn leaf_of(tree: Tree, va: u64) -> u64 {
    let mut table = tree.root;
    let mut level = tree.level;
    let mut entries = tree.entries;
    loop {
        let index = (va >> level_shift(level)) as usize & (entries - 1);
        let desc = unsafe { (table as *const u64).wrapping_add(index).read_volatile() };
        if desc & DESC_VALID == 0 {
            return 0;
        }
        if level == 3 || desc & DESC_TABLE_OR_PAGE == 0 {
            return desc;
        }
        table = desc & DESC_ADDRESS;
        level += 1;
        entries = 512;
    }
}

// ─── Asking the MMU ──────────────────────────────────────────────────────────

#[derive(Clone, Copy, PartialEq, Eq)]
enum Regime {
    El2Write,
    El1Read,
    El1Write,
}

/// How the MMU would translate an access, as `PAR_EL1` reports it. Does not
/// make the access, so it cannot fault. Call at EL2 only.
fn translate(regime: Regime, va: u64) -> u64 {
    let par: u64;
    // SAFETY: address translation instructions only write PAR_EL1.
    unsafe {
        match regime {
            Regime::El2Write => asm!("at s1e2w, {}", in(reg) va, options(nostack, preserves_flags)),
            Regime::El1Read => asm!("at s1e1r, {}", in(reg) va, options(nostack, preserves_flags)),
            Regime::El1Write => asm!("at s1e1w, {}", in(reg) va, options(nostack, preserves_flags)),
        }
        asm!("isb", "mrs {}, par_el1", out(reg) par, options(nostack, preserves_flags));
    }
    par
}

/// Whether `par` says `va` is mapped at its own address as the right kind of
/// memory: device, or normal write-back.
const fn translation_ok(par: u64, va: u64, device: bool) -> bool {
    if par & 1 != 0 || par & DESC_ADDRESS != va & DESC_ADDRESS {
        return false;
    }
    if device {
        par >> 60 == 0
    } else {
        par >> 56 == 0xFF
    }
}

const _: () = {
    assert!(translation_ok(0x0F40_0000, 0x0F40_0000, true));
    assert!(!translation_ok(0x0F40_0001, 0x0F40_0000, true));
    assert!(!translation_ok(0x0F41_0000, 0x0F40_0000, true));
    assert!(translation_ok(0xFF00_0000_8000_0000, 0x8000_0123, false));
    assert!(!translation_ok(0xFF00_0000_0F40_0000, 0x0F40_0000, true));
    assert!(!translation_ok(0x8000_0000, 0x8000_0000, false));
};

/// Check one address and print the result.
fn check_address(name: &str, regime: Regime, va: u64, device: bool) -> bool {
    let par = translate(regime, va);
    let ok = translation_ok(par, va, device);
    uart::puts("[el1]    ");
    uart::puts(name);
    show(" va", va);
    show(" par", par);
    uart::puts(if ok { " ok\n" } else { " BAD\n" });
    ok
}

// ─── Printing ────────────────────────────────────────────────────────────────

fn show(name: &str, value: u64) {
    uart::puts(name);
    uart::puts("=0x");
    uart::put_hex(value);
}

/// Announce a step that might hang, and get the words out first.
fn announce(step: &str) {
    uart::puts(">> [el1] ");
    uart::puts(step);
    uart::puts("\n");
    uart::flush();
}

macro_rules! read_reg {
    ($name:literal) => {{
        let v: u64;
        // SAFETY: reading these registers has no side effects.
        unsafe { asm!(concat!("mrs {}, ", $name), out(reg) v, options(nomem, nostack, preserves_flags)) };
        v
    }};
}

macro_rules! write_reg {
    ($name:literal, $value:expr) => {{
        let v: u64 = $value;
        asm!(concat!("msr ", $name, ", {}"), in(reg) v, options(nostack, preserves_flags));
    }};
}

fn isb() {
    // SAFETY: a barrier.
    unsafe { asm!("isb", options(nostack, preserves_flags)) };
}

// ─── The move ────────────────────────────────────────────────────────────────

/// Move the kernel to EL1. Returns whether it is there now.
///
/// On refusal the kernel is still at EL2 and can carry on, with interrupts
/// masked and without a tick. The stack and all registers survive the move,
/// so the caller simply continues.
///
/// `heap` is an address the heap will use, if there is one: checked, not
/// touched.
///
/// # Safety
/// Boot services must have been exited, on the machine this was built for.
/// Call once. No firmware service may be called afterwards.
pub unsafe fn enter(dtb: u64, heap: Option<u64>) -> bool {
    show("[el1] DAIF on entry", read_reg!("daif"));
    uart::puts("\n");
    // Mask everything, SError included: nothing can handle one yet.
    unsafe { asm!("msr daifset, #0xf", options(nostack)) };
    isb();

    match interrupts::current_el() {
        1 => {
            uart::puts("[el1] Firmware runs at EL1: nothing to do\n");
            return true;
        }
        2 => {}
        _ => {
            uart::puts("[el1] Staying: reason=not-at-el2\n");
            return false;
        }
    }
    match unsafe { drop_from_el2(dtb, heap) } {
        Ok(()) => true,
        Err(Refusal(reason)) => {
            uart::puts("[el1] Staying at EL2: reason=");
            uart::puts(reason);
            uart::puts("\n");
            false
        }
    }
}

unsafe fn drop_from_el2(dtb: u64, heap: Option<u64>) -> Result<(), Refusal> {
    let gicd = platform::GICD_BASE as u64;
    let gicr = platform::GICR_BASE as u64;

    // 1. What did UEFI leave us?
    let hcr = read_reg!("hcr_el2");
    let sctlr = read_reg!("sctlr_el2");
    let tcr = read_reg!("tcr_el2");
    let ttbr = read_reg!("ttbr0_el2");
    let mair = read_reg!("mair_el2");
    let mdcr = read_reg!("mdcr_el2");
    let midr = read_reg!("midr_el1");
    let mpidr = read_reg!("mpidr_el1");
    show("[el1] 1 state: HCR", hcr);
    show(" SCTLR", sctlr);
    show(" TCR", tcr);
    show(" TTBR0", ttbr);
    show(" MAIR", mair);
    show(" VBAR", read_reg!("vbar_el2"));
    show("\n[el1]   CNTHCTL", read_reg!("cnthctl_el2"));
    show(" CNTVOFF", read_reg!("cntvoff_el2"));
    show(" CPTR", read_reg!("cptr_el2"));
    show(" MDCR", mdcr);
    show(" CNTFRQ", read_reg!("cntfrq_el0"));
    show(" SCTLR_EL1", read_reg!("sctlr_el1"));
    show("\n[el1]   MIDR", midr);
    show(" MPIDR", mpidr);
    show(" PFR0", read_reg!("id_aa64pfr0_el1"));
    show(" PFR1", read_reg!("id_aa64pfr1_el1"));
    show(" MMFR0", read_reg!("id_aa64mmfr0_el1"));
    show(" MMFR1", read_reg!("id_aa64mmfr1_el1"));
    uart::puts("\n");
    check_el2_state(hcr, sctlr, tcr)?;
    if !gicv3::sysreg_interface_present() {
        return Err(Refusal("no-gicv3"));
    }

    // Our own fault report at EL2, before anything below can fault. It stays
    // whatever happens next: UEFI's handlers are dead. It runs in the EL2
    // regime, where this image is already executable.
    let vectors = exceptions::table_address();
    let el2_vectors = core::ptr::addr_of!(EL2_STUB_VECTORS) as u64;
    if !exceptions::is_valid_vbar(vectors) || !exceptions::is_valid_vbar(el2_vectors) {
        return Err(Refusal("vectors-misaligned"));
    }
    // SAFETY: at EL2 with E2H clear, and the table is aligned.
    unsafe { write_reg!("vbar_el2", el2_vectors) };
    isb();

    // 2. Can EL2 reach the interrupt controller? The translation check
    // comes first; it cannot see a firewall, which only an access can hit.
    uart::puts("[el1] 2 interrupt controller, from EL2\n");
    if !(check_address("GICD", Regime::El2Write, gicd, true)
        & check_address("GICR", Regime::El2Write, gicr, true)
        & check_address("GICR+64K", Regime::El2Write, gicr + 0x1_0000, true))
    {
        return Err(Refusal("gic-not-mapped"));
    }
    announce("2a reading the distributor");
    // SAFETY: just checked that it is mapped as device memory.
    let d = unsafe { gicv3::distributor_snapshot() };
    show("[el1]    GICD_CTLR", d.gicd_ctlr as u64);
    show(" TYPER", d.gicd_typer as u64);
    show(" IIDR", d.gicd_iidr as u64);
    uart::puts("\n");
    announce("2b reading the redistributor");
    // SAFETY: as above.
    show("[el1]    GICR_TYPER", unsafe {
        gicv3::redistributor_typer()
    });
    uart::puts("\n");
    announce("2c trying the timer interrupts");
    // SAFETY: as above, and every interrupt is masked at the CPU.
    let owned = unsafe { gicv3::probe_ppi_ownership(TIMER_PPIS) };
    show("[el1]    wanted", TIMER_PPIS as u64);
    show(" ours", owned as u64);
    uart::puts("\n");
    // Not a reason to stay: the tick tries both timers and reports.

    // 3. Page tables.
    let tree = Tree::new(ttbr, tcr & 0x3F);
    announce("3a walking the page tables, read only");
    let mut seen = Walk::default();
    // SAFETY: TTBR0_EL2 is the live tree, and UEFI maps memory 1:1.
    unsafe { walk(tree.root, tree.level, tree.entries, mair, false, &mut seen)? };
    uart::puts("[el1]    ");
    uart::put_dec(seen.tables);
    uart::puts(" tables, ");
    uart::put_dec(seen.leaves);
    uart::puts(" leaves, ");
    uart::put_dec(seen.changed);
    uart::puts(" to change\n");

    announce("3b patching them");
    let mut patched = Walk::default();
    // SAFETY: as above; the first walk found every table writable.
    unsafe {
        walk(
            tree.root,
            tree.level,
            tree.entries,
            mair,
            true,
            &mut patched,
        )?;
        asm!("dsb ish", "isb", options(nostack, preserves_flags));
    }
    for (name, va) in [
        ("code", eret_to_el1 as *const () as u64),
        ("vectors", vectors),
        ("EL2 vectors", el2_vectors),
    ] {
        // SAFETY: as above.
        let leaf = unsafe { leaf_of(tree, va) };
        uart::puts("[el1]    ");
        uart::puts(name);
        show(" va", va);
        show(" leaf", leaf);
        uart::puts("\n");
        if leaf & DESC_VALID == 0 || !is_el1_code(leaf) {
            return Err(Refusal("code-not-executable-at-el1"));
        }
    }

    // 4. Registers. The CPU stays in the EL2 regime throughout, so none of
    // the EL1 values has any effect on the code running here.
    let sre = read_reg!("S3_4_C12_C9_5");
    announce("4 programming EL2 controls and the EL1 regime");
    let stay = |reason| {
        // SAFETY: puts back what UEFI had, still at EL2.
        unsafe {
            write_reg!("sctlr_el1", SCTLR_EL1_MMU_OFF);
            write_reg!("hcr_el2", hcr);
        }
        isb();
        Err(Refusal(reason))
    };
    // SAFETY: at EL2 with E2H clear, checked above. The values are
    // explained where they are defined.
    unsafe {
        // HCR_EL2.TGE has been hiding whatever is in SCTLR_EL1. Make that
        // harmless before TGE goes.
        write_reg!("sctlr_el1", SCTLR_EL1_MMU_OFF);
        isb();
        write_reg!("cntv_ctl_el0", interrupts::CNTV_CTL_IMASK);
        write_reg!("cntp_ctl_el0", interrupts::CNTV_CTL_IMASK);
        write_reg!("cnthp_ctl_el2", interrupts::CNTV_CTL_IMASK);
        write_reg!("vttbr_el2", 0);
        write_reg!("hcr_el2", HCR_EL2_FOR_EL1);
        #[cfg(feature = "pcie-probe-test")]
        write_reg!(
            "hcr_el2",
            HCR_EL2_FOR_EL1 | crate::pcie_test::pending_abort()
        );
        isb();
        write_reg!("cnthctl_el2", CNTHCTL_EL2_EL1_ACCESS);
        write_reg!("cntvoff_el2", 0);
        write_reg!("cptr_el2", CPTR_EL2_NO_TRAPS);
        write_reg!("hstr_el2", 0);
        write_reg!("vpidr_el2", midr);
        write_reg!("vmpidr_el2", mpidr);
        write_reg!("mdcr_el2", mdcr & MDCR_EL2_KEEP);
        // ICC_SRE_EL2: the GIC system registers, for EL1 too.
        write_reg!("S3_4_C12_C9_5", sre | ICC_SRE_EL2_SRE | ICC_SRE_EL2_ENABLE);
        isb();
    }
    if read_reg!("S3_4_C12_C9_5") & (ICC_SRE_EL2_SRE | ICC_SRE_EL2_ENABLE)
        != ICC_SRE_EL2_SRE | ICC_SRE_EL2_ENABLE
    {
        return stay("gic-system-registers-refused");
    }
    // SAFETY: as above.
    unsafe {
        // ICH_HCR_EL2: no virtual interrupt interface, no GIC traps.
        write_reg!("S3_4_C12_C11_0", 0);
        write_reg!("mair_el1", mair);
        write_reg!("tcr_el1", tcr_el1_from_el2(tcr));
        write_reg!("ttbr0_el1", tree.root);
        write_reg!("ttbr1_el1", 0);
        write_reg!("cpacr_el1", CPACR_EL1_FPEN);
        write_reg!("mdscr_el1", 0);
        write_reg!("cntkctl_el1", 0);
        write_reg!("vbar_el1", vectors);
        // Forget every EL1 translation of any earlier owner. Twice, because
        // of a Cortex-A78AE erratum (Arm 4193793); it costs nothing.
        asm!(
            "isb",
            "dsb ish",
            "tlbi alle1",
            "dsb ish",
            "tlbi alle1",
            "dsb ish",
            "isb",
            options(nostack, preserves_flags)
        );
        write_reg!("sctlr_el1", SCTLR_EL1_MMU_ON);
    }
    isb();
    show("[el1]    HCR", read_reg!("hcr_el2"));
    show(" SCTLR_EL1", read_reg!("sctlr_el1"));
    show(" TCR_EL1", read_reg!("tcr_el1"));
    show(" VBAR_EL1", read_reg!("vbar_el1"));
    show(" VBAR_EL2", read_reg!("vbar_el2"));
    uart::puts("\n");

    // 5. Would EL1 find everything it needs first?
    announce("5 checking EL1's view");
    let sp: u64;
    // SAFETY: reads the stack pointer.
    unsafe { asm!("mov {}, sp", out(reg) sp, options(nomem, nostack, preserves_flags)) };
    let data = core::ptr::addr_of!(EL2_FATAL_ACTIVE) as u64;
    let console = platform::UART_BASE as u64;
    use Regime::{El1Read, El1Write};
    let mut ok = true;
    ok &= check_address("code", El1Read, eret_to_el1 as *const () as u64, false);
    ok &= check_address("vectors", El1Read, vectors, false);
    ok &= check_address("device tree", El1Read, dtb, false);
    ok &= check_address("stack", El1Write, sp, false);
    ok &= check_address("data", El1Write, data, false);
    if let Some(heap) = heap {
        ok &= check_address("heap", El1Write, heap, false);
    }
    ok &= check_address("console", El1Write, console, true);
    ok &= check_address("GICD", El1Write, gicd, true);
    ok &= check_address("GICR", El1Write, gicr, true);
    ok &= check_address("GICR+64K", El1Write, gicr + 0x1_0000, true);
    if !ok {
        return stay("el1-view-incomplete");
    }

    // 6. Go.
    announce("6 eret");
    // SAFETY: the EL1 regime above maps this code, the stack and the
    // console exactly as EL2 did.
    unsafe {
        eret_to_el1();
        // One raw byte before anything else. If only this appears, EL1 can
        // run code and reach the console, and the fault is further on.
        uart::breadcrumb(b'1');
    }
    uart::puts("\n[el1] 7 running at EL");
    uart::put_dec(interrupts::current_el());
    uart::puts("\n");
    Ok(())
}

/// Continue the caller at EL1, on the same stack.
///
/// # Safety
/// The EL1 regime must be complete. See [`drop_from_el2`].
#[unsafe(naked)]
unsafe extern "C" fn eret_to_el1() {
    naked_asm!(
        "mov x9, sp",
        "msr sp_el1, x9",
        // Return to our caller, at EL1.
        "msr elr_el2, x30",
        "mov x9, #{spsr}",
        "msr spsr_el2, x9",
        // EL2 keeps a stack of its own, for the fault report.
        "adrp x9, {stack}",
        "add x9, x9, :lo12:{stack}",
        "add x9, x9, #{size}",
        "mov sp, x9",
        "isb",
        "eret",
        spsr = const SPSR_EL2_EL1H_DAIF,
        stack = sym EL2_STACK,
        size = const EL2_STACK_SIZE,
    )
}

// ─── What is left at EL2 ─────────────────────────────────────────────────────

const EL2_STACK_SIZE: usize = 4096;

#[repr(C, align(16))]
struct Stack(core::cell::UnsafeCell<[u8; EL2_STACK_SIZE]>);
// SAFETY: only the EL2 fault report uses it, on one core, once.
unsafe impl Sync for Stack {}
static EL2_STACK: Stack = Stack(core::cell::UnsafeCell::new([0; EL2_STACK_SIZE]));

global_asm!(
    r#"
.macro EL2_STUB_SLOT slot
    .balign 0x80
    mov     x0, #\slot
    b       el2_stub_common
.endm

    .section .text.el2_vectors, "ax"
    .balign 0x800
    .global el2_stub_vectors
el2_stub_vectors:
    .irp n, 0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15
    EL2_STUB_SLOT \n
    .endr
    .org el2_stub_vectors + 0x800

// Never returns, so nothing is saved.
el2_stub_common:
    adrp    x9, {stack}
    add     x9, x9, :lo12:{stack}
    add     x9, x9, #{size}
    mov     sp, x9
    mov     x1, x30
    bl      {fatal}
    b       .
"#,
    stack = sym EL2_STACK,
    size = const EL2_STACK_SIZE,
    fatal = sym el2_fatal,
);

extern "C" {
    #[link_name = "el2_stub_vectors"]
    static EL2_STUB_VECTORS: [u8; exceptions::VECTOR_TABLE_SIZE];
}

/// Set once the report starts, so that a fault inside it stops quietly.
static EL2_FATAL_ACTIVE: AtomicBool = AtomicBool::new(false);

/// Report an exception taken to EL2, then stop.
extern "C" fn el2_fatal(slot: u64, lr: u64) -> ! {
    if !EL2_FATAL_ACTIVE.load(Ordering::Relaxed) {
        EL2_FATAL_ACTIVE.store(true, Ordering::Relaxed);
        let esr = read_reg!("esr_el2");
        uart::puts("\n[el2] FATAL slot=");
        uart::put_dec(slot);
        show(" esr", esr);
        show(" ec", exceptions::esr_class(esr));
        uart::puts(" (");
        uart::puts(exceptions::class_name(exceptions::esr_class(esr)));
        uart::puts(")");
        show(" elr", read_reg!("elr_el2"));
        show(" far", read_reg!("far_el2"));
        show(" spsr", read_reg!("spsr_el2"));
        show(" hcr", read_reg!("hcr_el2"));
        show(" lr", lr);
        uart::puts("\n[el2] halted\n");
    }
    crate::cooling::end_fatal()
}
