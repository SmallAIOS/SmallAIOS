// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! One try to stop the channel after step 6 or 7 has failed. The board goes
//! off next, whatever comes of it. But an engine that still works may write
//! meanwhile, so the channel is taken off. A copy engine is then put into reset
//! in every case, the graphics engine never: FECS runs in it.
//!
//! No error ends this, and nothing here waits for long.

use super::access::answered;
use super::channel_run::{Kind, Step};
use super::copy;
use super::copy_report::Explained;
use super::devices::Host;
use super::prepare::pass_fences;
use super::regs::{self, Register};
use super::steps::Board;

/// Between two looks, and how many of them come between two looks at the
/// temperature.
const ROUND_US: u64 = 100;
const ROUNDS_PER_TURN: u32 = 100;

/// The method words that may hold something for an engine.
const METHODS: [Register; 4] = [
    regs::PBDMA_METHOD_0,
    regs::PBDMA_METHOD_1,
    regs::PBDMA_METHOD_2,
    regs::PBDMA_METHOD_3,
];

/// Whether the channel is off its PBDMA and off its engine, and since when
/// this was tried.
pub(super) struct Off {
    pub pbdma: bool,
    pub engine: bool,
    pub start: u64,
}

pub(super) const fn said(off: bool) -> &'static str {
    if off {
        "off"
    } else {
        "NOT off"
    }
}

impl<B: Board, K: Kind> Step<'_, '_, B, K> {
    /// Only for a channel that the GPU knows.
    pub(super) fn take_off(&mut self) -> Option<Off> {
        let host = self.host.take()?;
        let start = self.going.board.now();
        let _ = self.going.board.boundary();
        self.going.board.announce(format_args!(
            "one try to stop the channel: write {:#08x}, {:#08x} and {:#08x}",
            host.runlist(regs::RUNLIST_OFF).offset(),
            host.channel().offset(),
            host.runlist(regs::RUNLIST_PREEMPT).offset()
        ));
        self.set(host.runlist(regs::RUNLIST_OFF), regs::RUNLIST_IS_OFF);
        let channel = host.channel();
        let state = self.answer(channel).unwrap_or(0);
        for (fault, forget) in [
            (
                regs::CHANNEL_PBDMA_FAULTED,
                regs::CHANNEL_FORGET_PBDMA_FAULT,
            ),
            (
                regs::CHANNEL_ENGINE_FAULTED,
                regs::CHANNEL_FORGET_ENGINE_FAULT,
            ),
        ] {
            if state & fault != 0 {
                self.set(channel, forget);
            }
        }
        self.set(channel, regs::CHANNEL_DISABLE);
        // The manual: first the preempt, then clear what holds it up.
        self.set(host.runlist(regs::RUNLIST_PREEMPT), regs::PREEMPT_ALL);

        let clear = |step: &mut Self| {
            step.clear_events(
                [regs::PBDMA_EVENTS_0, regs::PBDMA_EVENTS_1].map(|r| host.pbdma(r)),
                METHODS.map(|r| host.pbdma(r)),
                host.pbdma(regs::PBDMA_TARGET),
                host.runlist(regs::RUNLIST_CONFIG),
            );
        };
        let schedule = host.pbdma(regs::PBDMA_SCHEDULE);
        let engine = host.runlist(regs::ENGINE_STATUS);
        let off_pbdma = self.until_gone(schedule, false, clear);
        let off_engine = self.until_gone(engine, true, clear);
        self.host = Some(host);
        Some(Off {
            pbdma: off_pbdma,
            engine: off_engine,
            start,
        })
    }

    /// A write whose refusal changes nothing here.
    fn set(&mut self, register: Register, value: u32) {
        let _ = self.window.write_quietly(register, value);
    }

    fn answer(&mut self, register: Register) -> Option<u32> {
        let value = self.window.read_unjudged(register).ok()?;
        answered(register, value).ok()
    }

    fn until_gone(
        &mut self,
        register: Register,
        is_engine: bool,
        mut clear: impl FnMut(&mut Self),
    ) -> bool {
        let start = self.going.board.now();
        let mut last = None;
        loop {
            let late = self.going.since(start) >= regs::PREEMPT_MS * 1000;
            for _ in 0..ROUNDS_PER_TURN {
                clear(self);
                let now = self.answer(register);
                last = now.or(last);
                if now.is_some_and(|value| Self::is_gone(value, is_engine)) {
                    return true;
                }
                if late {
                    break;
                }
                self.going.pause(ROUND_US);
            }
            // The PMU's program may be why we are here.
            let _ = self.serve();
            let _ = self.going.board.boundary();
            if late {
                break;
            }
        }
        match last {
            Some(value) => self
                .going
                .tell(format_args!("last: {}", Explained(register, value))),
            None => self
                .going
                .tell(format_args!("{} does not answer", register.name())),
        }
        false
    }

    /// An event that waits keeps the PBDMA from letting go of the channel.
    ///
    /// "No valid context" comes back until its reason is gone. NVIDIA's manual
    /// has two ways: a method for a copy engine on a runlist that has none is
    /// thrown away. Otherwise the PBDMA is told that there are contexts.
    fn clear_events(
        &mut self,
        [events, more_events]: [Register; 2],
        methods: [Register; 4],
        target: Register,
        config: Register,
    ) {
        if let Some(value) = self.answer(events).filter(|value| *value != 0) {
            self.set(events, value);
        }
        let Some(value) = self.answer(more_events).filter(|value| *value != 0) else {
            return;
        };
        if value >> regs::CONTEXT_NOT_VALID_BIT & 1 == 1 {
            let for_copy_engine = self.answer(methods[0]).is_some_and(|method| {
                method >> regs::METHOD_SUBCHANNEL_SHIFT & regs::METHOD_SUBCHANNEL_MASK
                    == regs::COPY_SUBCHANNEL
            });
            let has_one = self
                .answer(config)
                .is_some_and(|config| config >> regs::SUBCHANNEL_4_BIT & 1 == 1);
            if for_copy_engine && !has_one {
                for method in methods {
                    if let Some(value) = self.answer(method) {
                        let _ = self
                            .window
                            .write_to_stop(method, value & regs::METHOD_NOT_VALID);
                    }
                }
            } else {
                let _ = self.window.write_to_stop(target, regs::CONTEXTS_VALID);
            }
        }
        self.set(more_events, value);
    }
}

impl<B: Board> copy::Step<'_, '_, B> {
    pub(super) fn stop_after_failure(&mut self) {
        let Some(engine) = self.host.as_ref().and_then(Host::copy_engine) else {
            return;
        };
        let (control, bit) = (engine.copy(regs::COPY_CONTROL), engine.bit());
        let Some(off) = self.take_off() else {
            return;
        };
        if !off.engine {
            self.hold(control);
        }
        self.going.board.announce(format_args!(
            "write {:#08x}: the copy engine into reset, for good",
            regs::ENGINES_SWITCH.offset()
        ));
        let in_reset = self.switch_engines(bit, false);
        let took = self.going.since(off.start);
        self.going.tell(format_args!(
            "{} after {took} us: the channel is {} its PBDMA and {} its engine, and the copy \
             engine is {} reset",
            match in_reset {
                Ok(()) => "stopped",
                Err(_) => "NOT stopped",
            },
            said(off.pbdma),
            said(off.engine),
            if in_reset.is_ok() { "in" } else { "NOT in" }
        ));
        if let Err(why) = in_reset {
            self.going.tell(format_args!("also: {why}"));
        }
        let _ = pass_fences(self.window);
    }

    /// Ask the copy engine to stand still where it is.
    fn hold(&mut self, control: Register) {
        let Some(value) = self.answer(control) else {
            return;
        };
        self.set(control, value | regs::COPY_HOLD);
        for _ in 0..regs::HOLD_ROUNDS {
            if self
                .answer(control)
                .is_some_and(|value| value & regs::COPY_HOLDS != 0)
            {
                self.going
                    .tell(format_args!("the copy engine stands still"));
                return;
            }
            self.going.pause(ROUND_US);
        }
        self.going.tell(format_args!(
            "the copy engine does not stand still when asked"
        ));
    }
}
