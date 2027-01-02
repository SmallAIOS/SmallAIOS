// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! The scheduler tick: a 1000 Hz timer interrupt and the idle loop's
//! heartbeat.
//!
//! [`start`] brings up the GICv3 and the EL1 virtual timer and lets the
//! CPU take interrupts. From then on [`on_irq`] runs a thousand times a
//! second and advances the kernel's tick counter
//! (`smallaios_kernel::sched::timer`). [`idle_loop`] sleeps between
//! interrupts and prints one line a second, so a serial console shows
//! that interrupts are arriving and at the right rate.
//!
//! The scheduler stays cooperative. The tick only counts time; it does
//! not preempt anything.
//!
//! Built for QEMU `virt` on bare metal, and for the UEFI builds, where it
//! starts only once the kernel has left UEFI and is at EL1 (OpenSpec
//! `unikernel-orin-bringup-v1` task 2.15).

use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use smallaios_kernel::sched::timer;

use crate::interrupts::{self, Timer};
use crate::{gicv3, uart};

/// Counter cycles per tick. Zero until [`start`] has programmed the timer.
static INTERVAL: AtomicU64 = AtomicU64::new(0);
/// Whether the tick runs on the physical timer instead of the virtual one.
static USE_PHYSICAL: AtomicBool = AtomicBool::new(false);
/// Counter value when the timer was started.
static EPOCH: AtomicU64 = AtomicU64::new(0);
/// Timer interrupts taken. Fewer than the tick count if any ran late.
static TIMER_IRQS: AtomicU64 = AtomicU64::new(0);
/// Timer interrupts taken before the deadline, see [`on_irq`].
static EARLY: AtomicU64 = AtomicU64::new(0);
/// Acknowledgements that returned no interrupt.
static SPURIOUS: AtomicU64 = AtomicU64::new(0);
/// Interrupts from a source nothing enabled.
static UNEXPECTED: AtomicU64 = AtomicU64::new(0);

/// How long to wait for the first timer interrupt to reach the CPU, in
/// tick periods. The timer is set one period ahead.
const FIRST_IRQ_WAIT_TICKS: u64 = 100;

/// Add one to a counter that only the interrupt handler writes.
///
/// A plain load and store, not an atomic add: there is one core and the
/// handler cannot be interrupted, so nothing can come between the two.
fn bump(counter: &AtomicU64) {
    counter.store(counter.load(Ordering::Relaxed) + 1, Ordering::Relaxed);
}

/// The timer in use.
fn active_timer() -> Timer {
    if USE_PHYSICAL.load(Ordering::Relaxed) {
        Timer::Physical
    } else {
        Timer::Virtual
    }
}

/// Stop the tick, whichever timer it runs on.
pub fn stop() {
    Timer::Virtual.stop();
    Timer::Physical.stop();
}

/// Timer interrupts taken so far.
pub fn timer_irqs() -> u64 {
    TIMER_IRQS.load(Ordering::Relaxed)
}

/// Address of the timer-interrupt counter, for the self-test's assembly.
#[cfg(feature = "irq-selftest")]
pub fn timer_irqs_ptr() -> *const u64 {
    TIMER_IRQS.as_ptr()
}

/// Handle one IRQ. Called from the vector table with interrupts masked.
///
/// Does not print: the idle loop may be in the middle of a line, and the
/// console driver waits on the UART. The one exception is the last resort in
/// `heat::watch`, which switches the board off.
pub fn on_irq() {
    let iar = gicv3::icc_iar();
    let intid = gicv3::iar_intid(iar);
    if gicv3::is_special_intid(intid) {
        // Nothing to acknowledge and nothing to end.
        bump(&SPURIOUS);
        return;
    }

    let tick_timer = active_timer();
    if intid == tick_timer.irq() {
        let (next, elapsed) = timer::next_deadline(
            tick_timer.deadline(),
            tick_timer.counter(),
            INTERVAL.load(Ordering::Relaxed),
        );
        // Moving the deadline into the future lowers the timer's
        // interrupt line. That comes before the end-of-interrupt below to
        // give the line time to fall. Under QEMU it falls at once.
        tick_timer.set_deadline(next);
        timer::tick_n(elapsed);
        // The line takes time to fall on hardware, and nothing here waits
        // for it. If the interrupt controller still sees it high when the
        // interrupt is ended, the same interrupt is taken again with no
        // time gone by. Harmless, but it is not a tick.
        bump(if elapsed > 0 { &TIMER_IRQS } else { &EARLY });
    } else {
        // Nothing else is enabled. Switch the source off so it cannot
        // fire for ever, and count it for the heartbeat line.
        gicv3::disable_irq(intid);
        bump(&UNEXPECTED);
    }
    gicv3::icc_eoir(iar);
    #[cfg(all(feature = "uefi", target_os = "uefi"))]
    crate::heat::watch();
}

/// Bring up the interrupt controller and the tick timer.
///
/// Each step prints its name before it starts and its result afterwards,
/// so if the machine hangs the last line on the console names the step.
/// Returns whether interrupts are now running. When it returns `false` the
/// timer is off, interrupts are masked, and boot carries on without a tick.
///
/// # Safety
/// Call once, on the boot CPU, after [`crate::exceptions::install`].
pub unsafe fn start() -> bool {
    let el = interrupts::current_el();
    if el != 1 {
        uart::puts("[irq]  SKIP reason=not-el1: running at EL");
        uart::put_dec(el);
        uart::puts(", the tick needs EL1. Interrupts stay off.\n");
        return false;
    }
    if !gicv3::sysreg_interface_present() {
        uart::puts("[irq]  SKIP reason=no-gicv3: this CPU has no GICv3 interface.\n");
        uart::puts("[irq]       Under QEMU, start with -M virt,gic-version=3.\n");
        uart::puts("[irq]       Interrupts stay off.\n");
        return false;
    }
    let frequency = timer::read_cntfrq();
    let Some(interval) = timer::tick_interval(frequency, timer::TICK_RATE_HZ) else {
        uart::puts("[irq]  SKIP reason=no-counter-frequency: CNTFRQ_EL0=");
        uart::put_dec(frequency);
        uart::puts(". Interrupts stay off.\n");
        return false;
    };
    timer::set_frequency(frequency);
    INTERVAL.store(interval, Ordering::Relaxed);

    begin(1, "distributor");
    gicv3::init_gicd();
    uart::puts("on\n");

    if bring_up(Timer::Virtual, frequency, interval) {
        return true;
    }
    uart::puts("[irq]  Trying the physical timer instead\n");
    if bring_up(Timer::Physical, frequency, interval) {
        return true;
    }
    uart::puts("[irq]  No timer interrupt. Interrupts stay off.\n");
    false
}

/// Steps 2 to 5 of [`start`], with one particular timer.
unsafe fn bring_up(tick_timer: Timer, frequency: u64, interval: u64) -> bool {
    USE_PHYSICAL.store(tick_timer == Timer::Physical, Ordering::Relaxed);

    begin(2, "redistributor");
    if let Err(e) = gicv3::init_gicr(tick_timer.irq()) {
        return fail(2, e.name());
    }
    uart::puts("awake, INTID ");
    uart::put_dec(tick_timer.irq() as u64);
    uart::puts(" enabled\n");

    begin(3, "CPU interface");
    if let Err(e) = gicv3::init_icc() {
        return fail(3, e.name());
    }
    uart::puts("on\n");

    begin(4, tick_timer.name());
    let now = tick_timer.counter();
    EPOCH.store(now, Ordering::Relaxed);
    tick_timer.start(now.wrapping_add(interval));
    uart::puts("armed: counter ");
    uart::put_dec(frequency);
    uart::puts(" Hz, tick ");
    uart::put_dec(timer::TICK_RATE_HZ);
    uart::puts(" Hz, interval ");
    uart::put_dec(interval);
    uart::puts("\n");

    // Interrupts are still masked. ISR_EL1 shows a pending IRQ anyway, so
    // this proves the path timer -> redistributor -> CPU interface before
    // anything can be taken. If it never shows up, say where it stopped.
    begin(5, "first tick");
    let patience = interval.saturating_mul(FIRST_IRQ_WAIT_TICKS);
    let waiting_since = tick_timer.counter();
    while interrupts::pending_at_cpu() & interrupts::ISR_EL1_IRQ == 0 {
        if tick_timer.counter().wrapping_sub(waiting_since) >= patience {
            let control = tick_timer.control();
            let at_gic = gicv3::ppi_pending(tick_timer.irq());
            tick_timer.stop();
            fail(5, first_irq_failure(control, at_gic));
            uart::puts("[irq]       timer control=0x");
            uart::put_hex(control);
            uart::puts(" ISR_EL1=0x");
            uart::put_hex(interrupts::pending_at_cpu());
            uart::puts("\n");
            return false;
        }
        core::hint::spin_loop();
    }

    let ticks_before = timer::tick_count();
    interrupts::irq_unmask();
    // `irq_unmask` ends with a synchronisation, so the pending interrupt
    // has been taken by the time it returns.
    if timer::tick_count() == ticks_before {
        interrupts::irq_mask();
        tick_timer.stop();
        return fail(5, "pending-but-not-taken");
    }
    uart::puts("taken\n");
    true
}

/// Announce a step and make sure the words are on the wire before it runs.
fn begin(step: u64, what: &str) {
    uart::puts("[irq]  ");
    uart::put_dec(step);
    uart::puts("/5 ");
    uart::puts(what);
    uart::puts(" ... ");
    uart::flush();
}

fn fail(step: u64, reason: &str) -> bool {
    uart::puts("failed\n[irq]  FAIL step=");
    uart::put_dec(step);
    uart::puts(" reason=");
    uart::puts(reason);
    uart::puts("\n");
    false
}

/// Where the first timer interrupt got stuck, from the timer's control
/// register and whether the redistributor has the interrupt pending.
pub const fn first_irq_failure(cntv_ctl: u64, pending_at_gic: bool) -> &'static str {
    if cntv_ctl & interrupts::CNTV_CTL_ISTATUS == 0 {
        // The counter passed the deadline and the timer did not notice.
        "timer-did-not-fire"
    } else if !pending_at_gic {
        "not-pending-at-redistributor"
    } else {
        // Pending in the redistributor but not signalled to the CPU:
        // wrong group, group disabled, or priority masked.
        "not-signalled-to-cpu"
    }
}

const _: () = assert!(matches!(
    first_irq_failure(0b001, false).as_bytes()[0],
    b't'
));
const _: () = assert!(matches!(
    first_irq_failure(0b101, false).as_bytes()[4],
    b'p'
));
const _: () = assert!(matches!(first_irq_failure(0b101, true).as_bytes()[4], b's'));

/// Milliseconds since the timer was started, from the counter itself.
///
/// The handler works out each new deadline and the number of ticks to
/// add from the previous deadline. If that arithmetic were wrong (for
/// example re-arming relative to "now"), the tick count would drift away
/// from this value. It does not show lost or late interrupts: the handler
/// makes those up, and they appear as `irqs` below `ticks` instead.
pub fn uptime_ms() -> u64 {
    let frequency = timer::frequency();
    if frequency == 0 {
        return 0;
    }
    let cycles = active_timer()
        .counter()
        .wrapping_sub(EPOCH.load(Ordering::Relaxed));
    // Split so the multiplication cannot overflow.
    (cycles / frequency) * 1000 + (cycles % frequency) * 1000 / frequency
}

/// Print the heartbeat line if another second has passed, and show the same on
/// the screen if there is one.
pub fn heartbeat_if_due() {
    static BEATS: AtomicU64 = AtomicU64::new(0);
    // Interrupt count first, tick count second. A tick that lands
    // between the two reads then only raises `ticks`, so the line
    // never shows more interrupts than ticks.
    let irqs = TIMER_IRQS.load(Ordering::Relaxed);
    let ticks = timer::tick_count();
    let due = timer::heartbeats_elapsed(ticks, timer::TICK_RATE_HZ);
    if due > BEATS.load(Ordering::Relaxed) {
        BEATS.store(due, Ordering::Relaxed);
        heartbeat(due, ticks, irqs);
        #[cfg(all(feature = "boot-screen", target_os = "uefi"))]
        crate::live_panel::refresh(due);
    }
}

/// Sleep between interrupts, watch the temperature where that is our job,
/// and print a heartbeat line every second.
pub fn idle_loop() -> ! {
    loop {
        #[cfg(all(feature = "uefi", target_os = "uefi"))]
        crate::heat::poll();
        #[cfg(all(feature = "orin-net", target_os = "uefi"))]
        crate::orin_net::poll();
        heartbeat_if_due();
        #[cfg(all(feature = "memory-watch", target_os = "uefi"))]
        crate::memory_watch::poll();
        // SAFETY: `wfi` idles the core until an interrupt is pending. If a
        // tick lands between the check above and here, the next one wakes
        // the loop a millisecond later.
        unsafe {
            core::arch::asm!("wfi", options(nomem, nostack, preserves_flags));
        }
    }
}

fn heartbeat(beat: u64, ticks: u64, irqs: u64) {
    uart::puts("[tick] heartbeat ");
    uart::put_dec(beat);
    uart::puts(" ticks=");
    uart::put_dec(ticks);
    uart::puts(" irqs=");
    uart::put_dec(irqs);
    uart::puts(" uptime_ms=");
    uart::put_dec(uptime_ms());
    uart::puts(" early=");
    uart::put_dec(EARLY.load(Ordering::Relaxed));
    uart::puts(" spurious=");
    uart::put_dec(SPURIOUS.load(Ordering::Relaxed));
    uart::puts(" unexpected=");
    uart::put_dec(UNEXPECTED.load(Ordering::Relaxed));
    #[cfg(all(feature = "orin-net", target_os = "uefi"))]
    crate::orin_net::heartbeat_fields();
    #[cfg(all(feature = "uefi", target_os = "uefi"))]
    crate::heat::heartbeat_fields();
    uart::puts("\n");
}
