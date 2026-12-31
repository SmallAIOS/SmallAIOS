// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Further cores that only compute (OpenSpec `orin-baremetal-llm-cpu-v1`,
//! design decision 9; stage S5 of `orin-llm-speed-v1`).
//!
//! The first core runs the system: tick, console, temperature, the
//! generation loop. The others are started by the firmware (PSCI `CPU_ON`)
//! when the stage file asks for them, and then do one thing: work out the
//! rows of a product that the first core hands them. A worker has no heap, no
//! console, no interrupt, no timer, no device and no firmware call. Whatever
//! it does wrong, the first core says it.
//!
//! The hand-over itself, and what the device tree says, are in
//! `smallaios_kernel::cores`, where they are tested without a machine. Here
//! are the registers, the entry code and the words.
//!
//! # The record of a core
//!
//! One for each core, 128 bytes apart. Words, because assembly reads them:
//!
//! | Part | Written by | Read by |
//! |---|---|---|
//! | start (`STACK` to `TEST`) | the first core, before `CPU_ON`, never again | the entry code, with the MMU still off |
//! | report (`R_…`) | the worker, once, before it stores "online" | the first core, after it has read "online" |
//! | fault (`F_…`) | the worker's vectors, before they store "faulted" | the first core, after it has read "faulted" |
//! | panic (`P_…`) | the worker's panic path, before it stores "panicked" | the first core, after it has read "panicked" |
//! | `JOBS` | the worker | the worker |
//!
//! The states are in the hand-over's own words (`Pool::state_word`), stored
//! with a store that releases, so each part is whole when its state is seen.

#![cfg(all(feature = "more-cores", target_os = "uefi"))]

extern crate alloc;

use core::arch::{asm, global_asm};
use core::cell::UnsafeCell;
use core::fmt::Write;
use core::sync::atomic::{
    AtomicBool, AtomicU32, AtomicU64, AtomicUsize,
    Ordering::{Acquire, Relaxed, Release},
};

use smallaios_kernel::cores::stages::{self, Cores};
use smallaios_kernel::cores::{psci, Alone, Host, Idle, Lane, Lent, Limits, Pool, State, MOST};
use smallaios_kernel::work_gate::{self, Reason, Work};
use smallaios_onnx_rt::llm::DecoderError;
use smallaios_onnx_rt::model_loader::products::Helpers;

use crate::el2::{CNTHCTL_EL2_EL1_ACCESS, CPTR_EL2_NO_TRAPS, SPSR_EL2_EL1H_DAIF};
use crate::uefi::{BootServices, Handle, Status, SystemTable};
use crate::uefi_el1::{HCR_EL2_FOR_EL1, SCTLR_EL1_MMU_OFF};
use crate::uefi_files::Opened;
use crate::{cooling, exceptions, interrupts, uart};

/// A line of this module.
macro_rules! say {
    ($($arg:tt)*) => {{
        uart::puts("[smp]  ");
        let _ = writeln!(crate::llm::Console, $($arg)*);
    }};
}

// ─── What is asked for ───────────────────────────────────────────────────────

/// Cores asked for by the stage file, the first one included.
static ASKED: AtomicUsize = AtomicUsize::new(1);

/// How many cores the stage file asks for. 1 without it.
pub fn asked() -> usize {
    ASKED.load(Relaxed)
}

/// Look for `\gpu\stages.txt` beside the kernel and its line `cores N`.
/// Without the file or the line nothing is said, and one core computes.
///
/// # Safety
/// Boot services must be running, and `image` and `system_table` be UEFI's.
pub unsafe fn read_stages(image: Handle, system_table: *const SystemTable) {
    let mut buffer = [0u8; stages::MAX_BYTES];
    // SAFETY: as the caller promises.
    let services: &BootServices = unsafe { &*(*system_table).boot_services };
    // SAFETY: as the caller promises; everything opened is closed here.
    let read = unsafe {
        let Ok(root) = Opened::root(services, image) else {
            return;
        };
        let file = match root.open("gpu").and_then(|gpu| gpu.open("stages.txt")) {
            Ok(file) => file,
            Err(Status::NOT_FOUND) => return,
            Err(status) => {
                say!(
                    "\\gpu\\stages.txt: opening it failed, status={:#x}. One core",
                    status.0
                );
                return;
            }
        };
        let mut length = 0;
        loop {
            match file.read(&mut buffer[length..]) {
                Ok(0) => break Ok(length),
                Ok(more) => length += more,
                Err(error) => break Err(error),
            }
            if length == buffer.len() {
                break Ok(length);
            }
        }
    };
    match read.map(|length| stages::cores(&buffer[..length])) {
        Ok(Cores::NotAsked) => {}
        Ok(Cores::Asked(cores)) => ASKED.store(cores, Relaxed),
        Ok(Cores::Wrong) => {
            say!("\\gpu\\stages.txt: its line \"cores\" is not a number from 1 to {MOST}. One core")
        }
        Err((what, status)) => {
            say!(
                "\\gpu\\stages.txt: {what} failed, status={:#x}. One core",
                status.0
            )
        }
    }
}

// ─── The records ─────────────────────────────────────────────────────────────

// The start part.
const STACK: usize = 0;
const TTBR0: usize = 1;
const TCR: usize = 2;
const MAIR: usize = 3;
const SCTLR: usize = 4;
const CPACR: usize = 5;
const FPCR: usize = 6;
const VBAR_EL1: usize = 7;
const VBAR_EL2: usize = 8;
const ENTRY: usize = 9;
const NUMBER: usize = 10;
/// The address of the word that holds the core's state.
const STATE: usize = 11;
const HCR: usize = 12;
const CNTHCTL: usize = 13;
const CPTR: usize = 14;
const SCTLR_OFF: usize = 15;
/// Test builds: what this core is to do wrong.
const TEST: usize = 16;
// The report.
const R_MPIDR: usize = 24;
const R_MIDR: usize = 25;
const R_LEVEL: usize = 26;
const R_FPCR: usize = 27;
const R_ISAR0: usize = 28;
const R_ISAR1: usize = 29;
const R_PFR0: usize = 30;
// The fault.
const F_LEVEL: usize = 32;
const F_SLOT: usize = 33;
const F_ESR: usize = 34;
const F_ELR: usize = 35;
const F_FAR: usize = 36;
const F_SPSR: usize = 37;
const F_LR: usize = 38;
const F_SP: usize = 39;
// The panic.
const P_FILE: usize = 40;
const P_LENGTH: usize = 41;
const P_LINE: usize = 42;
/// Jobs this core had a part in. Its own.
#[cfg(feature = "cooling-test")]
const JOBS: usize = 43;
const WORDS: usize = 48;

#[repr(C, align(128))]
struct Record(UnsafeCell<[u64; WORDS]>);

// SAFETY: who writes which word when is in the module's description. No two
// cores write the same word, and a word is read by another core only after
// the state that publishes it.
unsafe impl Sync for Record {}

const _: () = assert!(core::mem::size_of::<Record>() == 384);
// The parts are on cache lines of their own.
const _: () = assert!(R_MPIDR * 8 == 192 && F_LEVEL * 8 == 256 && P_FILE * 8 == 320);

impl Record {
    fn get(&self, word: usize) -> u64 {
        assert!(word < WORDS);
        // SAFETY: inside the record; see the module's description for who
        // may read which word when.
        unsafe { self.0.get().cast::<u64>().add(word).read_volatile() }
    }

    fn set(&self, word: usize, value: u64) {
        assert!(word < WORDS);
        // SAFETY: as in `get`, for writes.
        unsafe { self.0.get().cast::<u64>().add(word).write_volatile(value) }
    }
}

static RECORDS: [Record; MOST] = [const { Record(UnsafeCell::new([0; WORDS])) }; MOST];
static POOL: Pool = Pool::new();

/// A worker's stack: 64 KiB.
const STACK_WORDS: usize = 64 * 1024 / 8;
/// This many words at its end must stay unused.
const MARGIN: usize = 512;
/// What the unused part holds.
const UNUSED: u64 = 0x5AFE_C04E_5AFE_C04E;

#[repr(C, align(4096))]
struct Stack(UnsafeCell<[u64; STACK_WORDS]>);

// SAFETY: a stack belongs to one worker. The first core fills it before that
// worker exists, and afterwards only reads words to see whether they changed.
unsafe impl Sync for Stack {}

static STACKS: [Stack; MOST - 1] = [const { Stack(UnsafeCell::new([0; STACK_WORDS])) }; MOST - 1];

fn stack_word(core: usize, word: usize) -> *mut u64 {
    assert!((1..MOST).contains(&core) && word < STACK_WORDS);
    // SAFETY: inside that core's stack.
    unsafe { STACKS[core - 1].0.get().cast::<u64>().add(word) }
}

/// Whether the firmware was asked for a core. From then on a panic or a fatal
/// error has to ask which core it is on, and the others have to be stopped.
static STARTED: AtomicBool = AtomicBool::new(false);
/// The affinity of each core. That of the first one is written before any
/// other core exists.
static AFFINITY: [AtomicU64; MOST] = [const { AtomicU64::new(0) }; MOST];

// ─── Registers ───────────────────────────────────────────────────────────────

macro_rules! read_reg {
    ($name:literal) => {{
        let value: u64;
        // SAFETY: reading this register has no side effect.
        unsafe {
            asm!(concat!("mrs {}, ", $name), out(reg) value, options(nomem, nostack, preserves_flags))
        };
        value
    }};
}

fn own_affinity() -> u64 {
    psci::affinity(read_reg!("mpidr_el1"))
}

/// The number of the core this runs on. 0 before any other core exists.
fn this_core() -> usize {
    if !STARTED.load(Acquire) {
        return 0;
    }
    let own = own_affinity();
    (1..MOST)
        .find(|&core| POOL.state(core) != State::Off && AFFINITY[core].load(Relaxed) == own)
        .unwrap_or(0)
}

/// Whether this is a core that only computes.
pub fn on_worker() -> bool {
    this_core() != 0
}

fn micros() -> u64 {
    let (count, frequency) = (cooling::counter(), cooling::frequency());
    (count / frequency) * 1_000_000 + (count % frequency) * 1_000_000 / frequency
}

/// Give way to another core, where there is something to give: QEMU with one
/// thread for all cores runs the next one. On a real core it does nothing.
fn give_way() {
    // SAFETY: a hint.
    unsafe { asm!("yield", options(nomem, nostack, preserves_flags)) };
}

/// Wake cores that sleep in `wfe`. The barrier first: without it the event
/// could overtake the store it announces, and the core would look, see the
/// old value and sleep.
fn wake() {
    // SAFETY: a barrier and an event; neither changes memory.
    unsafe { asm!("dsb ishst", "sev", options(nostack, preserves_flags)) };
}

/// Write these bytes from the cache to memory: a core reads them with its
/// caches off.
fn clean(start: u64, length: u64) {
    let line = 4u64 << (read_reg!("ctr_el0") >> 16 & 0xF);
    let mut at = start & !(line - 1);
    while at < start + length {
        // SAFETY: the address is inside mapped memory of this image, and
        // cleaning changes no content.
        unsafe { asm!("dc cvac, {}", in(reg) at, options(nostack, preserves_flags)) };
        at += line;
    }
    // SAFETY: a barrier.
    unsafe { asm!("dsb sy", "isb", options(nostack, preserves_flags)) };
}

/// Forget these bytes in this core's cache, so that the next read sees what
/// another core wrote with its caches off. Only for lines this core never
/// writes after it cleaned them: a changed line would be written back first.
fn refresh(start: u64, length: u64) {
    let line = 4u64 << (read_reg!("ctr_el0") >> 16 & 0xF);
    let mut at = start & !(line - 1);
    while at < start + length {
        // SAFETY: as in `clean`.
        unsafe { asm!("dc civac, {}", in(reg) at, options(nostack, preserves_flags)) };
        at += line;
    }
    // SAFETY: a barrier.
    unsafe { asm!("dsb sy", options(nostack, preserves_flags)) };
}

// ─── Entering a worker ───────────────────────────────────────────────────────

global_asm!(
    r#"
    .section .text.smp_entry, "ax"
    .balign 0x800
    .global smp_el1_vectors
smp_el1_vectors:
    .irp n, 0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15
    .balign 0x80
    mrs     x0, tpidr_el1
    mov     x1, #\n
    str     x1, [x0, #{F_SLOT}]
    b       smp_fault_el1
    .endr
    .org smp_el1_vectors + 0x800

    .global smp_el2_vectors
smp_el2_vectors:
    .irp n, 0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15
    .balign 0x80
    mrs     x0, tpidr_el2
    mov     x1, #\n
    str     x1, [x0, #{F_SLOT}]
    b       smp_fault_el2
    .endr
    .org smp_el2_vectors + 0x800

// A worker's exception at EL1, whichever it is. Uses no stack: the stack may
// be what failed. Nothing is saved, because nothing goes on.
smp_fault_el1:
    mrs     x1, esr_el1
    str     x1, [x0, #{F_ESR}]
    mrs     x1, elr_el1
    str     x1, [x0, #{F_ELR}]
    mrs     x1, far_el1
    str     x1, [x0, #{F_FAR}]
    mrs     x1, spsr_el1
    str     x1, [x0, #{F_SPSR}]
    str     x30, [x0, #{F_LR}]
    mov     x1, sp
    str     x1, [x0, #{F_SP}]
    mov     x1, #1
    str     x1, [x0, #{F_LEVEL}]
    b       smp_fault_end

// The same at EL2: something trapped that should not have.
smp_fault_el2:
    mrs     x1, esr_el2
    str     x1, [x0, #{F_ESR}]
    mrs     x1, elr_el2
    str     x1, [x0, #{F_ELR}]
    mrs     x1, far_el2
    str     x1, [x0, #{F_FAR}]
    mrs     x1, spsr_el2
    str     x1, [x0, #{F_SPSR}]
    str     x30, [x0, #{F_LR}]
    mrs     x1, sp_el1
    str     x1, [x0, #{F_SP}]
    mov     x1, #2
    str     x1, [x0, #{F_LEVEL}]

// "Faulted", with a store that releases what was written above, and then
// nothing for ever. No interrupt is enabled for this core.
smp_fault_end:
    ldr     x1, [x0, #{STATE}]
    mov     w2, #{FAULTED}
    stlr    w2, [x1]
    dsb     ishst
    sev
1:  wfi
    b       1b

// Where the firmware starts a core: x0 is its record, the MMU and the caches
// are off, interrupts are masked. Position independent, and without a stack
// until one is set. Reads nothing but x0 and the record.
    .global smp_entry
smp_entry:
    msr     daifset, #0xf
    mov     x19, x0
    mrs     x20, CurrentEL
    lsr     x20, x20, #2
    cmp     x20, #2
    b.eq    2f
    cmp     x20, #1
    b.eq    1f
    // Any other level: nothing can be reported from here.
0:  wfi
    b       0b

    // At EL2, as on the Orin: what the first core did for itself, less what
    // is not this core's own.
2:  ldr     x9, [x19, #{SCTLR_OFF}]
    msr     sctlr_el1, x9
    isb
    mov     x9, #2                      // masked at the source
    msr     cntv_ctl_el0, x9
    msr     cntp_ctl_el0, x9
    msr     cnthp_ctl_el2, x9
    msr     vttbr_el2, xzr
    ldr     x9, [x19, #{HCR}]
    msr     hcr_el2, x9
    isb
    ldr     x9, [x19, #{CNTHCTL}]
    msr     cnthctl_el2, x9
    msr     cntvoff_el2, xzr
    ldr     x9, [x19, #{CPTR}]
    msr     cptr_el2, x9
    msr     hstr_el2, xzr
    mrs     x9, midr_el1
    msr     vpidr_el2, x9
    mrs     x9, mpidr_el1
    msr     vmpidr_el2, x9
    mrs     x9, mdcr_el2
    and     x9, x9, #0x1f
    msr     mdcr_el2, x9
    ldr     x9, [x19, #{VBAR_EL2}]
    msr     vbar_el2, x9
    msr     tpidr_el2, x19
    bl      smp_el1_regime
    // Forget every EL1 translation of an earlier owner. Twice, because of a
    // Cortex-A78AE erratum (Arm 4193793), as for the first core.
    isb
    dsb     ish
    tlbi    alle1
    dsb     ish
    tlbi    alle1
    dsb     ish
    isb
    ldr     x9, [x19, #{SCTLR}]
    msr     sctlr_el1, x9
    ldr     x9, [x19, #{STACK}]
    msr     sp_el1, x9
    adr     x9, 3f
    msr     elr_el2, x9
    mov     x9, #{SPSR}
    msr     spsr_el2, x9
    isb
    eret

    // At EL1: the same regime, switched on in place. The tables map this
    // code at its own address.
1:  mov     x9, #2
    msr     cntv_ctl_el0, x9
    msr     cntp_ctl_el0, x9
    bl      smp_el1_regime
    isb
    dsb     nsh
    tlbi    vmalle1
    dsb     nsh
    isb
    ldr     x9, [x19, #{SCTLR}]
    msr     sctlr_el1, x9
    isb
    msr     spsel, #1
    ldr     x9, [x19, #{STACK}]
    mov     sp, x9

    // At EL1 with the MMU on, on this core's own stack.
3:  ldr     x9, [x19, #{FPCR}]
    msr     fpcr, x9
    msr     fpsr, xzr
    mov     x0, x19
    mov     x1, x20
    mov     x29, xzr
    mov     x30, xzr
    ldr     x9, [x19, #{ENTRY}]
    br      x9

// The EL1 regime from the record. Uses x9 and x30 only.
smp_el1_regime:
    ldr     x9, [x19, #{MAIR}]
    msr     mair_el1, x9
    ldr     x9, [x19, #{TCR}]
    msr     tcr_el1, x9
    ldr     x9, [x19, #{TTBR0}]
    msr     ttbr0_el1, x9
    msr     ttbr1_el1, xzr
    ldr     x9, [x19, #{CPACR}]
    msr     cpacr_el1, x9
    msr     mdscr_el1, xzr
    msr     cntkctl_el1, xzr
    ldr     x9, [x19, #{VBAR_EL1}]
    msr     vbar_el1, x9
    msr     tpidr_el1, x19
    ret
    .global smp_entry_end
smp_entry_end:
"#,
    F_SLOT = const F_SLOT * 8,
    F_ESR = const F_ESR * 8,
    F_ELR = const F_ELR * 8,
    F_FAR = const F_FAR * 8,
    F_SPSR = const F_SPSR * 8,
    F_LR = const F_LR * 8,
    F_SP = const F_SP * 8,
    F_LEVEL = const F_LEVEL * 8,
    STATE = const STATE * 8,
    FAULTED = const State::Faulted as u32,
    SCTLR_OFF = const SCTLR_OFF * 8,
    HCR = const HCR * 8,
    CNTHCTL = const CNTHCTL * 8,
    CPTR = const CPTR * 8,
    VBAR_EL2 = const VBAR_EL2 * 8,
    SCTLR = const SCTLR * 8,
    STACK = const STACK * 8,
    SPSR = const SPSR_EL2_EL1H_DAIF,
    FPCR = const FPCR * 8,
    ENTRY = const ENTRY * 8,
    MAIR = const MAIR * 8,
    TCR = const TCR * 8,
    TTBR0 = const TTBR0 * 8,
    CPACR = const CPACR * 8,
    VBAR_EL1 = const VBAR_EL1 * 8,
);

extern "C" {
    #[link_name = "smp_el1_vectors"]
    static EL1_VECTORS: [u8; exceptions::VECTOR_TABLE_SIZE];
    #[link_name = "smp_el2_vectors"]
    static EL2_VECTORS: [u8; exceptions::VECTOR_TABLE_SIZE];
    #[link_name = "smp_entry"]
    static ENTRY_CODE: u8;
    #[link_name = "smp_entry_end"]
    static ENTRY_END: u8;
}

/// Never again. No interrupt is enabled for a worker, so it sleeps.
fn park() -> ! {
    loop {
        // SAFETY: sleeps; changes nothing.
        unsafe { asm!("wfi", options(nomem, nostack, preserves_flags)) };
    }
}

// What a core is to do wrong, in test builds.
#[cfg(feature = "cooling-test")]
mod wrong {
    pub const LOST: u64 = 1 << 0;
    pub const LATE: u64 = 1 << 1;
    pub const FAULT: u64 = 1 << 2;
    pub const HVC: u64 = 1 << 3;
    pub const PANIC: u64 = 1 << 4;
    pub const STACK: u64 = 1 << 5;
    pub const SLOW: u64 = 1 << 6;
    pub const STUCK: u64 = 1 << 7;
    pub const FPCR: u64 = 1 << 8;
}

/// In a test build, before a core reports: fail as asked.
#[cfg(feature = "cooling-test")]
fn test_at_arrival(record: &Record, core: usize) {
    let test = record.get(TEST);
    if test & wrong::LOST != 0 {
        park();
    }
    if test & wrong::LATE != 0 {
        cooling::wait(cooling::frequency() * 3);
    }
    if test & wrong::STACK != 0 {
        // SAFETY: this core's own stack, far below what it uses.
        unsafe { stack_word(core, MARGIN - 1).write_volatile(0) };
    }
    if test & wrong::FPCR != 0 {
        // SAFETY: rounding towards zero, in this core's own register.
        unsafe {
            asm!("msr fpcr, {}", in(reg) record.get(FPCR) | 3 << 22, options(nomem, nostack))
        };
    }
}

/// A worker's first Rust code: at EL1, MMU on, on its own stack.
extern "C" fn worker_main(record: &'static Record, level: u64) -> ! {
    let core = record.get(NUMBER) as usize;
    #[cfg(feature = "cooling-test")]
    test_at_arrival(record, core);
    record.set(R_MPIDR, read_reg!("mpidr_el1"));
    record.set(R_MIDR, read_reg!("midr_el1"));
    record.set(R_LEVEL, level);
    record.set(R_FPCR, read_reg!("fpcr"));
    record.set(R_ISAR0, read_reg!("id_aa64isar0_el1"));
    record.set(R_ISAR1, read_reg!("id_aa64isar1_el1"));
    record.set(R_PFR0, read_reg!("id_aa64pfr0_el1"));
    // "Online" publishes the report. If the first core gave up meanwhile,
    // this core never touches a job.
    if POOL.arrive(core) {
        POOL.serve(core, &mut Wfe { since: 0 });
    }
    park()
}

/// A worker without a job looks for about 20 us, then sleeps until an event.
/// `wfe` returns at once if the event came between the look and the sleep, so
/// no wake-up is lost.
struct Wfe {
    since: u64,
}

impl Idle for Wfe {
    fn wait(&mut self, looks: u32) {
        let now = cooling::counter();
        if looks == 0 {
            self.since = now;
        }
        if now.wrapping_sub(self.since) < cooling::frequency() / 50_000 {
            core::hint::spin_loop();
        } else {
            // SAFETY: sleeps until an event; changes nothing.
            unsafe { asm!("wfe", options(nomem, nostack, preserves_flags)) };
        }
    }
}

/// The end of a panic on a worker: say where through the record, and park.
/// The console is the first core's.
pub fn worker_panicked(info: &core::panic::PanicInfo) -> ! {
    let record: &'static Record = &RECORDS[this_core()];
    if let Some(location) = info.location() {
        record.set(P_FILE, location.file().as_ptr() as u64);
        record.set(P_LENGTH, location.file().len() as u64);
        record.set(P_LINE, u64::from(location.line()));
    }
    POOL.state_word(this_core())
        .store(State::Panicked as u32, Release);
    wake();
    park()
}

// ─── Starting ────────────────────────────────────────────────────────────────

/// How long a core has to show up.
const START_MS: u64 = 2000;
/// A product may take this long after the first core's own part has ended,
/// and so long may a core take to stop when told.
const LIMITS: Limits = Limits {
    overrun_us: 2_000_000,
    grace_us: 100_000,
};

fn test_flags(core: usize) -> u64 {
    #[cfg(feature = "cooling-test")]
    {
        let digit = [b'0' + core as u8];
        let number = core::str::from_utf8(&digit).unwrap_or("");
        [
            ("smp-lost@", wrong::LOST),
            ("smp-late@", wrong::LATE),
            ("smp-fault@", wrong::FAULT),
            ("smp-hvc@", wrong::HVC),
            ("smp-panic@", wrong::PANIC),
            ("smp-stack@", wrong::STACK),
            ("smp-slow@", wrong::SLOW),
            ("smp-stuck@", wrong::STUCK),
            ("smp-fpcr@", wrong::FPCR),
        ]
        .iter()
        .filter(|(flag, _)| crate::cooling_test::has_parts(flag, number))
        .fold(0, |all, (_, bit)| all | bit)
    }
    #[cfg(not(feature = "cooling-test"))]
    {
        let _ = core;
        0
    }
}

/// Start the cores that the stage file asks for, and say what became of each.
/// `upkeep` is called about once a millisecond while this waits.
///
/// Call once, at EL1 with the tick running, from the first core.
pub fn start(upkeep: &mut dyn FnMut()) {
    let asked = asked();
    let Some(fdt) = cooling::device_tree() else {
        say!("No further cores: there is no device tree");
        return;
    };
    let entered_at_el2 = crate::el2::BOOT_ENTRY_EL.load(Relaxed) == 2;
    let method = match psci::method(&fdt, entered_at_el2) {
        Ok(method) => method,
        Err(refusal) => {
            say!("No further cores: {refusal}");
            return;
        }
    };
    let hvc = method == psci::Method::Hvc;
    // SAFETY: the device tree says that the firmware answers this call, and
    // PSCI_VERSION changes nothing.
    let answer = unsafe { interrupts::psci_call(hvc, psci::VERSION, [0; 3]) };
    let (major, minor) = match psci::version(answer) {
        Ok(version) => version,
        Err(refusal) => {
            say!("No further cores: {refusal}");
            return;
        }
    };
    let own = read_reg!("mpidr_el1");
    let cpus = match psci::cpus(&fdt, own) {
        Ok(cpus) => cpus,
        Err(refusal) => {
            say!("No further cores: {refusal}");
            return;
        }
    };
    if cpus.count == 0 {
        say!("Asked for {asked} cores. Device tree: 1 core. The answer stays on 1 core");
        return;
    }
    say!(
        "Asked for {asked} cores. Device tree: {} cores, PSCI {major}.{minor} by {}",
        cpus.listed,
        method.name()
    );
    AFFINITY[0].store(psci::affinity(own), Relaxed);
    let wanted = cpus.others().iter().take(asked - 1);
    for (core, &affinity) in (1..).zip(wanted) {
        start_one(core, affinity, hvc, upkeep);
    }
}

fn start_one(core: usize, affinity: u64, hvc: bool, upkeep: &mut dyn FnMut()) {
    let record = &RECORDS[core];
    for word in 0..STACK_WORDS {
        // SAFETY: the stack of a core that does not run yet.
        unsafe { stack_word(core, word).write_volatile(UNUSED) };
    }
    let entry = &raw const ENTRY_CODE as u64;
    let end = &raw const ENTRY_END as u64;
    let el1_vectors = &raw const EL1_VECTORS as u64;
    record.set(STACK, stack_word(core, 0) as u64 + (STACK_WORDS * 8) as u64);
    record.set(TTBR0, read_reg!("ttbr0_el1"));
    record.set(TCR, read_reg!("tcr_el1"));
    record.set(MAIR, read_reg!("mair_el1"));
    record.set(SCTLR, read_reg!("sctlr_el1"));
    record.set(CPACR, read_reg!("cpacr_el1"));
    record.set(FPCR, read_reg!("fpcr"));
    record.set(VBAR_EL1, el1_vectors);
    record.set(VBAR_EL2, &raw const EL2_VECTORS as u64);
    record.set(
        ENTRY,
        worker_main as extern "C" fn(&'static Record, u64) -> ! as usize as u64,
    );
    record.set(NUMBER, core as u64);
    record.set(STATE, POOL.state_word(core).as_ptr() as u64);
    record.set(HCR, HCR_EL2_FOR_EL1);
    record.set(CNTHCTL, CNTHCTL_EL2_EL1_ACCESS);
    record.set(CPTR, CPTR_EL2_NO_TRAPS);
    record.set(SCTLR_OFF, SCTLR_EL1_MMU_OFF);
    record.set(TEST, test_flags(core));
    for word in R_MPIDR..WORDS {
        record.set(word, 0);
    }
    AFFINITY[core].store(affinity, Relaxed);
    POOL.starting(core);
    // The new core reads its record and its first code with the MMU and the
    // caches off, so both have to be in memory. QEMU has no caches: this is
    // not tested before the board.
    clean(record as *const Record as u64, size_of::<Record>() as u64);
    clean(el1_vectors, end - el1_vectors);
    STARTED.store(true, Release);

    let began = cooling::counter();
    // SAFETY: the device tree names this core and this way to the firmware.
    // The entry code needs nothing but the record, which is complete, in
    // memory, and never moves.
    let answer = unsafe {
        interrupts::psci_call(
            hvc,
            psci::CPU_ON,
            [affinity, entry, record as *const Record as u64],
        )
    };
    if answer != 0 {
        POOL.abandon(core);
        say!(
            "Core {core} ({affinity:#x}) NOT STARTED: the firmware answered {answer}, {}. Left out",
            psci::answer_name(answer)
        );
        return;
    }
    let frequency = cooling::frequency();
    let mut looked = began;
    loop {
        let state = POOL.state(core);
        let now = cooling::counter();
        if state != State::Starting {
            break;
        }
        if now.wrapping_sub(began) >= frequency / 1000 * START_MS {
            // Give up, unless it came this very moment.
            if POOL.abandon(core) {
                // A fault at EL2 is written with the caches off.
                refresh(record as *const Record as u64 + (F_LEVEL * 8) as u64, 64);
                if record.get(F_LEVEL) != 0 {
                    fatal_fault(core);
                }
                say!("Core {core} ({affinity:#x}) NOT STARTED: nothing from it in {START_MS} ms. Left out");
                return;
            }
            break;
        }
        if now.wrapping_sub(looked) >= frequency / 1000 {
            looked = now;
            upkeep();
        }
        give_way();
    }
    let took = cooling::counter().wrapping_sub(began) / (frequency / 1000);
    match POOL.state(core) {
        State::Online => {}
        State::Faulted => fatal_fault(core),
        State::Panicked => fatal_panic(core),
        other => {
            say!("Core {core} ({affinity:#x}) NOT STARTED: it is {other:?}. Left out");
            return;
        }
    }
    let differs = [
        ("MIDR", record.get(R_MIDR), read_reg!("midr_el1")),
        (
            "ID_AA64ISAR0",
            record.get(R_ISAR0),
            read_reg!("id_aa64isar0_el1"),
        ),
        (
            "ID_AA64ISAR1",
            record.get(R_ISAR1),
            read_reg!("id_aa64isar1_el1"),
        ),
        (
            "ID_AA64PFR0",
            record.get(R_PFR0),
            read_reg!("id_aa64pfr0_el1"),
        ),
        ("FPCR", record.get(R_FPCR), read_reg!("fpcr")),
    ]
    .into_iter()
    .find(|(_, theirs, ours)| theirs != ours);
    if let Some((name, theirs, ours)) = differs {
        POOL.leave_out(core);
        say!("Core {core} ({affinity:#x}) LEFT OUT: {name} {theirs:#x} is not core 0's {ours:#x}");
        return;
    }
    say!(
        "Core {core} ({affinity:#x}) runs after {took} ms, entered at EL{}",
        record.get(R_LEVEL)
    );
}

/// How many cores compute now, the first one included.
pub fn computing() -> usize {
    POOL.cores()
}

/// Say which cores compute, and from which size on a product is shared.
pub fn announce(threshold: usize) {
    uart::puts("[smp]  ");
    let _ = write!(crate::llm::Console, "{} cores compute:", computing());
    for (i, core) in POOL.taking_part().enumerate() {
        let _ = write!(
            crate::llm::Console,
            "{} {core}",
            if i == 0 { "" } else { "," }
        );
    }
    let _ = writeln!(
        crate::llm::Console,
        ". Rows are shared from {threshold} products on"
    );
}

// ─── Lending ─────────────────────────────────────────────────────────────────

/// Whether the rest of this answer stays on the first core.
static ALONE: AtomicBool = AtomicBool::new(false);
/// The step of the answer that is being worked out, and the one at which the
/// others left. `u32::MAX`: they did not.
static STEP: AtomicU32 = AtomicU32::new(0);
static ALONE_AT: AtomicU32 = AtomicU32::new(u32::MAX);
/// Products that were shared in this answer.
static SHARED: AtomicU32 = AtomicU32::new(0);

/// A new answer begins: the cores take part again, if they may.
pub fn begin_answer() {
    ALONE.store(false, Relaxed);
    STEP.store(0, Relaxed);
    ALONE_AT.store(u32::MAX, Relaxed);
    SHARED.store(0, Relaxed);
}

/// The answer is at this step: 0 for the prompt.
pub fn at_step(step: u32) {
    STEP.store(step, Relaxed);
}

/// How many products of this answer were shared, and the step from which on
/// the first core computed alone, if it did.
pub fn shared() -> (u32, Option<u32>) {
    let at = ALONE_AT.load(Relaxed);
    (SHARED.load(Relaxed), (at != u32::MAX).then_some(at))
}

struct FirstCore {
    work: Work<'static>,
}

impl Host for FirstCore {
    fn micros(&self) -> u64 {
        micros()
    }

    fn refused(&self) -> Option<Reason> {
        work_gate::refused()
    }

    fn boundary(&mut self) -> Result<(), Reason> {
        self.work.boundary()
    }

    fn wake(&self) {
        wake();
    }

    fn relax(&self) {
        give_way();
    }
}

/// The session's way to the other cores.
pub struct Lender;

impl Helpers for Lender {
    fn cores(&self) -> usize {
        if ALONE.load(Relaxed) {
            1
        } else {
            POOL.cores()
        }
    }

    fn lend(
        &self,
        name: &str,
        parts: usize,
        job: &(dyn Fn(usize, &Lane<'_>) + Sync),
    ) -> Result<bool, DecoderError> {
        if ALONE.load(Relaxed) {
            return Ok(false);
        }
        let work = work_gate::join().map_err(DecoderError::Stopped)?;
        let mut host = FirstCore { work };
        #[cfg(feature = "cooling-test")]
        let job = &|part: usize, lane: &Lane<'_>| {
            test_before_part(lane);
            job(part, lane);
        };
        // SAFETY: only the first core runs the session, and no job calls the
        // session. After `Stuck` and `Failed` this function does not return:
        // see `fatal`.
        let lent = unsafe { POOL.lend(parts, job, &mut host, LIMITS) };
        match lent {
            Lent::Done => {
                check_stacks();
                SHARED.fetch_add(1, Relaxed);
                Ok(true)
            }
            Lent::Alone(Alone::Refused(reason)) => {
                ALONE.store(true, Relaxed);
                ALONE_AT.store(STEP.load(Relaxed), Relaxed);
                say!(
                    "No new work, {}: the rest of this answer on 1 core",
                    reason.name()
                );
                Ok(false)
            }
            Lent::Alone(_) => Ok(false),
            Lent::Stopped { reason, idle_us } => {
                say!(
                    "All work stops: {} cores idle after {idle_us} us",
                    POOL.cores() - 1
                );
                Err(DecoderError::Stopped(reason))
            }
            Lent::Overran { core, rows } => {
                say!(
                    "Core {core} ({:#x}) overran {} ms and stopped after {rows} rows of {name}. \
                     No more rows are shared in this boot",
                    AFFINITY[core].load(Relaxed),
                    LIMITS.overrun_us / 1000
                );
                Err(DecoderError::Backend(alloc::format!("core {core} overran")))
            }
            Lent::Stuck {
                core,
                rows,
                waited_us,
            } => {
                // It may have faulted at EL2, where it writes with its caches off.
                refresh(
                    &RECORDS[core] as *const Record as u64 + (F_LEVEL * 8) as u64,
                    64,
                );
                if RECORDS[core].get(F_LEVEL) != 0 {
                    fatal_fault(core);
                }
                fatal(format_args!(
                    "core {core} ({:#x}) did not stop within {} ms: {rows} rows of {name}",
                    AFFINITY[core].load(Relaxed),
                    (LIMITS.overrun_us + waited_us) / 1000
                ))
            }
            Lent::Failed {
                core,
                state: State::Panicked,
            } => fatal_panic(core),
            Lent::Failed { core, .. } => fatal_fault(core),
        }
    }
}

/// In a test build, before a core works out its part: fail as asked.
#[cfg(feature = "cooling-test")]
fn test_before_part(lane: &Lane<'_>) {
    let core = this_core();
    if core == 0 {
        crate::cooling_test::point("shared");
        return;
    }
    let record = &RECORDS[core];
    let test = record.get(TEST);
    let jobs = record.get(JOBS) + 1;
    record.set(JOBS, jobs);
    if test & wrong::FAULT != 0 && jobs == 3 {
        // SAFETY: none. Nothing is mapped there, and that is the test.
        unsafe { ((1u64 << 47) as *const u64).read_volatile() };
    }
    if test & wrong::HVC != 0 {
        // SAFETY: ends in this core's EL2 vectors, which do not return.
        unsafe { asm!("hvc #0x5A") };
    }
    if test & wrong::PANIC != 0 {
        panic!("asked for by the device tree");
    }
    if test & wrong::STUCK != 0 && jobs == 3 {
        loop {
            core::hint::spin_loop();
        }
    }
    if test & wrong::SLOW != 0 && jobs == 3 {
        // Slow, but it listens.
        let began = cooling::counter();
        while !lane.stopped() && cooling::counter().wrapping_sub(began) < cooling::frequency() * 3 {
            core::hint::spin_loop();
        }
    }
}

/// The lowest words of every worker's stack must be as the first core left
/// them. There is no guard page, so this is looked at after every product.
fn check_stacks() {
    for (core, affinity) in AFFINITY.iter().enumerate().skip(1) {
        if POOL.state(core) != State::Online {
            continue;
        }
        // SAFETY: reads of a stack that exists; a torn read of a word that a
        // worker writes just now is still not the pattern.
        if (0..MARGIN).any(|word| unsafe { stack_word(core, word).read_volatile() } != UNUSED) {
            fatal(format_args!(
                "core {core} ({:#x}) has used its stack down to the last page",
                affinity.load(Relaxed)
            ));
        }
    }
}

// ─── The end ─────────────────────────────────────────────────────────────────

/// Whether a fatal error throws an answer of several cores away.
static ANSWER_DROPPED: AtomicBool = AtomicBool::new(false);

fn fatal(what: core::fmt::Arguments) -> ! {
    interrupts::irq_mask();
    uart::puts("\n");
    say!("FATAL: {what}");
    ANSWER_DROPPED.store(true, Relaxed);
    cooling::end_fatal()
}

fn fatal_fault(core: usize) -> ! {
    let record = &RECORDS[core];
    let esr = record.get(F_ESR);
    fatal(format_args!(
        "core {core} ({:#x}) faulted at EL{}, slot {}: esr={esr:#x} ({}) elr={:#x} far={:#x} \
         spsr={:#x} lr={:#x} sp={:#x}",
        AFFINITY[core].load(Relaxed),
        record.get(F_LEVEL),
        record.get(F_SLOT),
        exceptions::class_name(exceptions::esr_class(esr)),
        record.get(F_ELR),
        record.get(F_FAR),
        record.get(F_SPSR),
        record.get(F_LR),
        record.get(F_SP),
    ))
}

fn fatal_panic(core: usize) -> ! {
    let record = &RECORDS[core];
    let (file, length) = (
        record.get(P_FILE) as *const u8,
        record.get(P_LENGTH) as usize,
    );
    let file = if file.is_null() {
        "?"
    } else {
        // SAFETY: the worker stored the address and length of a file name
        // from a panic location, which is static text, before it stored
        // "panicked".
        unsafe { core::str::from_utf8_unchecked(core::slice::from_raw_parts(file, length)) }
    };
    fatal(format_args!(
        "core {core} ({:#x}) panicked at {file}:{}",
        AFFINITY[core].load(Relaxed),
        record.get(P_LINE)
    ))
}

/// For the end of every fatal error: tell the other cores to stop, give them
/// 100 ms, and say how many did. Does nothing if none was ever started.
pub fn stop_for_fatal() {
    static ONCE: AtomicBool = AtomicBool::new(false);
    if !STARTED.load(Acquire) || ONCE.swap(true, Relaxed) {
        return;
    }
    POOL.stop_all();
    wake();
    let began = cooling::counter();
    let (came, stopped) = loop {
        let (came, stopped) = POOL.stopped();
        if stopped == came || cooling::counter().wrapping_sub(began) >= cooling::frequency() / 10 {
            break (came, stopped);
        }
        give_way();
    };
    let dropped = if ANSWER_DROPPED.load(Relaxed) {
        "The answer is not used. "
    } else {
        ""
    };
    say!("{dropped}{stopped} of {came} other cores stopped");
}

/// Send the workers away for good, and say how much stack they used. After
/// this the first core is alone again. `why` ends the line.
pub fn retire(why: &str) {
    if !STARTED.load(Acquire) || POOL.is_retired() {
        return;
    }
    struct Waker;
    impl Host for Waker {
        fn micros(&self) -> u64 {
            micros()
        }
        fn refused(&self) -> Option<Reason> {
            None
        }
        fn boundary(&mut self) -> Result<(), Reason> {
            Ok(())
        }
        fn wake(&self) {
            wake();
        }
        fn relax(&self) {
            give_way();
        }
    }
    POOL.retire(&Waker);
    let began = cooling::counter();
    let (came, stopped) = loop {
        let (came, stopped) = POOL.stopped();
        if stopped == came || cooling::counter().wrapping_sub(began) >= cooling::frequency() / 10 {
            break (came, stopped);
        }
        give_way();
    };
    if came == 0 {
        return;
    }
    if stopped != came {
        fatal(format_args!(
            "only {stopped} of {came} other cores left when told to"
        ));
    }
    say!(
        "{came} {} retired{why}",
        if came == 1 { "core" } else { "cores" }
    );
    let most = (1..MOST)
        .filter(|&core| POOL.state(core) == State::Retired)
        .map(|core| {
            // SAFETY: the stack of a core that has parked for good.
            let unused = (0..STACK_WORDS)
                .take_while(|&word| unsafe { stack_word(core, word).read_volatile() } == UNUSED)
                .count();
            (STACK_WORDS - unused) * 8
        })
        .max()
        .unwrap_or(0);
    say!(
        "Most stack used by a worker: {} KiB of {} KiB",
        most.div_ceil(1024),
        STACK_WORDS * 8 / 1024
    );
}
