// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Step 7: a channel with a compute context on the graphics engine. No kernel
//! runs: the channel selects the compute class and leaves two marks.
//!
//! It begins where step 6 has ended: the copy is complete, its channel is off,
//! and NVIDIA's programs for PMU, FECS and GPCCS run. `first_context.rs` has
//! the first two thirds: get the engine ready, and let FECS make the first
//! image of a context. This file has the entry, the channel that uses a copy of
//! that image, and the last looks.
//!
//! **Memory decides.** Marks, FECS's answers and the comparisons make a pass.
//! Error words can only take one away, and only those that have answered.
//!
//! **One context and one channel in a boot, no second try.** Every failure is
//! followed by a report, one try to stop the channel if there is one, a look at
//! the memory, and the board switches itself off.
//!
//! **With a limit of 8** the memory of our kernels is in the channel's tables
//! from the start, and between the second mark and the stop come the launches
//! of step 8, see `vector_run.rs`. Without them nothing here is different. A
//! limit of 9 does the same for step 9, whose launches follow those, see
//! `matrix_run.rs`, and one of 10 for the answer of a model: `answer_run.rs`.

use alloc::boxed::Box;

use super::access::{answered, MemoryUnit};
use super::acr::{bring_out, look_for_strays};
use super::answer::Model;
use super::answer_run::Answered;
use super::channel::What;
use super::channel_run::{self, ChannelMemory, Kind, NO_MEMORY};
use super::channel_walk;
use super::context_report::Reached;
use super::context_walk::{CheckedChannel, CheckedContext, Outside};
use super::copy_report::Explained;
use super::copy_stop::said;
use super::falcons::Layout;
use super::first_context::{ErrorWords, FecsMethodOpen, Unfinished};
use super::image::Image;
use super::matrix::{Case, Filled, Matrix};
use super::matrix_run::Products;
use super::programs::{check_clocks, Known, Running};
use super::region;
use super::regs;
use super::steps::{Board, End, Failure, Going, KERNEL_STEP, MEMORY_UNKNOWN, STATE_UNKNOWN};
use super::vector::Vector;
use super::vector_run::SmWords;

const STEP_7_MS: u64 = 10_000;
/// After a failure, how long an answer of FECS is waited for, only to print it.
const LAST_ANSWER_MS: u64 = 200;

/// What step 7 has that step 6 has not.
pub(super) struct Computing;

impl Kind for Computing {
    type Reached = Reached;
    type Memory = CheckedChannel;
    type Own = Own;
    const PATIENT: bool = true;
}

pub(super) type Step<'a, 'b, B> = channel_run::Step<'a, 'b, B, Computing>;

/// What step 7 remembers beside the channel.
pub(super) struct Own {
    pub layout: Layout,
    pub image_bytes: u32,
    /// The memory of step 6. BAR2 still shows its method buffer.
    pub copied: Box<channel_walk::CheckedChannel>,
    /// What the GPCs get of the hub's memory unit.
    pub memory_unit: MemoryUnit,
    /// Until FECS has saved the first image.
    pub context: Option<CheckedContext>,
    /// A method of FECS that got no answer.
    pub open: FecsMethodOpen,
    /// The settings for the lists that are not as they were.
    pub unfinished: Unfinished,
    /// The region of the netlist and the entry that is being written.
    pub entry: Option<(u32, usize)>,
    /// When the PMU was last looked after.
    pub served_at: u64,
    /// The longest wait for the engine, in microseconds.
    pub longest: u64,
    /// Memory faults that were there at the first look. None: no answer.
    pub old_faults: Option<u32>,
    pub errors: ErrorWords,
    /// Which step this is by now, 7 to 10, and which is the last one.
    pub number: u32,
    pub limit: u32,
    /// For step 8: our kernels, until they are in the GPU's memory, that memory,
    /// and the error words of the SMs.
    pub kernels: Option<Box<Image<'static>>>,
    pub vector: Option<Box<Vector>>,
    /// Changed words of descriptors whose values were told, one bit for each.
    pub words_told: u64,
    /// Launches whose doorbell was rung.
    pub rung: usize,
    pub sm_words: SmWords,
    /// For step 9: its memory, and what its results were like.
    pub matrix: Option<Box<Matrix>>,
    /// Which case it is, and for case 3 the weights in high memory until the
    /// matrix has them.
    pub case: Case,
    pub weights: Option<Filled>,
    pub products: Products,
    /// For step 10: the model, until it has answered, and what the GPU did for it.
    pub model: Option<&'static mut dyn Model>,
    pub answered: Answered,
    /// Microseconds: bind, the five lists, save.
    pub times: [u64; 7],
}

/// Step 7, and with `kernels` step 8 behind it, step 9 if `limit` says so, and
/// step 10 if there is a `model`, whose weights are in the window. `number` is the
/// step that has come to its end, or has failed.
#[inline(never)]
pub(super) fn compute<B: Board>(
    board: &mut B,
    gpu: Running<B::Registers>,
    kernels: Option<Image<'static>>,
    (weights, model): (Option<Filled>, Option<&'static mut dyn Model>),
    limit: u32,
    number: &mut u32,
) -> Result<Running<B::Registers>, (Failure, End)> {
    let going = &mut Going::new(board, STEP_7_MS);
    let Running {
        window,
        mut pmu,
        known,
    } = gpu;
    let Known {
        layout,
        image_bytes,
        copied,
        memory_unit,
    } = known;
    let mut window = window.for_step_7();
    going.tell(format_args!(
        "GPU step 7: a compute context, and a channel with it on the graphics engine. No kernel \
         runs. Any failure switches the board off"
    ));
    let has_kernels = kernels.is_some();
    let Some(copied) = copied else {
        return Err((
            Failure::Channel("step 6 has left no memory for it"),
            STATE_UNKNOWN,
        ));
    };
    let own = Own {
        layout,
        image_bytes,
        copied,
        memory_unit,
        context: None,
        open: None,
        unfinished: Unfinished::None,
        entry: None,
        served_at: going.board.now(),
        longest: 0,
        old_faults: None,
        errors: ErrorWords::NONE,
        number: *number,
        limit,
        kernels: kernels.map(Box::new),
        vector: None,
        words_told: 0,
        rung: 0,
        sm_words: SmWords::NONE,
        matrix: None,
        case: if limit > KERNEL_STEP {
            going.board.matrix_case()
        } else {
            Case::Products
        },
        weights,
        products: Products::NONE,
        model,
        answered: Answered::NONE,
        times: [0; 7],
    };
    let mut step = Step::<B>::new(&mut window, &mut pmu, going, Reached::Look, own);
    let mut result = step.run(has_kernels);
    *number = step.own.number;
    if let Err(why) = result {
        step.report(why);
        step.end_after_failure();
    }
    let after = step.look_after(result.is_ok());
    if result.is_ok() {
        if let Err((why, _)) = after {
            step.report(why);
        } else {
            result = step.finish();
            if let Err(why) = result {
                step.report(why);
            }
        }
    }
    let copied = step.own.copied;
    match (result, after) {
        (Ok(()), Ok(())) => Ok(Running {
            window: window.for_step_5(),
            pmu,
            known: Known {
                layout,
                image_bytes,
                copied: Some(copied),
                memory_unit,
            },
        }),
        (Ok(()), Err((why, end))) => Err((why, end)),
        (Err(why), Ok(())) => Err((why, STATE_UNKNOWN)),
        (Err(why), Err((too, end))) => {
            going.tell(format_args!("also: {too}"));
            // What was written elsewhere counts more than why the step ended.
            Err((why, end))
        }
    }
}

/// The region without its guards.
pub(super) fn inside<B: Board>(board: &mut B) -> Result<(u64, u64), Failure> {
    let region = board.region().ok_or(Failure::NoMemory)?;
    Ok((region.base(), region.base() + region::SIZE))
}

impl<B: Board> Step<'_, '_, B> {
    #[inline(never)]
    fn run(&mut self, has_kernels: bool) -> Result<(), Failure> {
        let parts = self.look()?;
        self.reached = Reached::Engine;
        self.prepare_engine(&parts)?;
        self.reached = Reached::Tables;
        self.make_context(&parts)?;
        self.reached = Reached::Bind;
        self.bind()?;
        self.reached = Reached::State;
        self.load_state(&parts)?;
        self.reached = Reached::Methods;
        self.load_methods()?;
        self.reached = Reached::Save;
        self.save()?;

        self.reached = Reached::Channel;
        self.prepare_channel()?;
        let region = self.going.board.region().ok_or(Failure::NoMemory)?;
        let once = region
            .take_graphics_channel()
            .ok_or(Failure::Channel("there was one in this boot already"))?;
        let submitted = self.submit(once, [Reached::Submit, Reached::Submitted])?;
        for (which, reached, name, what) in [
            (
                0,
                Reached::MarkC1,
                "C1",
                "the host leaves a mark: the channel is scheduled and its commands are read",
            ),
            (
                1,
                Reached::MarkC2,
                "C2",
                "select the compute class, wait until the engine is idle, then leave a mark",
            ),
        ] {
            self.reached = reached;
            self.serve()?;
            self.going.next(format_args!(
                "ring the doorbell {:#08x}. Commands {name}: {what}",
                regs::DOORBELL.offset()
            ))?;
            let (took, get) = self.ring_and_wait(&submitted, which, name, |_| ())?;
            self.going.tell(format_args!(
                "mark {name} is there after {took} us. The channel's page says it has read {get} \
                 entries"
            ));
            self.trouble()?;
            self.pmu.settle(self.window, self.going)?;
            // Which context FECS has loaded.
            self.tell(&[regs::FECS_NO_CONTEXT])?;
        }
        self.reached = Reached::Checks;
        self.tell_whether_idle("mark C2")?;
        self.engine_is_well()?;
        self.new_error_words()?;
        self.tell(&[regs::GR_CLASS_ERROR, regs::FE_ERROR_INFO])?;
        if has_kernels {
            self.begin_step_8()?;
            self.run_kernels(&submitted)?;
            if self.own.matrix.is_some() {
                self.begin_step_9()?;
                self.run_products(&submitted)?;
                if let Some(model) = self.own.model.take() {
                    self.begin_step_10()?;
                    self.run_answer(&submitted, model)?;
                }
            }
        }
        self.reached = Reached::Stop;
        self.stop()?;
        self.reached = Reached::After;
        Ok(())
    }

    /// Mark C2, and the mark of a launch, come only once the engine was idle, so
    /// this proves nothing more after them.
    /// And by NVIDIA's driver the bit can say "busy" for no reason when no
    /// context is loaded, which may be so by now. So it is waited for, and what
    /// it says is only told.
    #[inline(never)]
    pub(super) fn tell_whether_idle(&mut self, mark: &str) -> Result<(), Failure> {
        // From here on a flag is this register's.
        self.pmu.settle(self.window, self.going)?;
        let register = regs::GR_STATUS;
        if self.is_silent(register) {
            return Ok(());
        }
        let (mut last, mut answer, mut errors) = (0, None, 0);
        let ended = self.wait(regs::LIST_MS, |step| {
            last = step.window.read_unjudged(register)?;
            let value = answered(register, last).ok();
            errors += u32::from(value.is_none());
            answer = value.or(answer);
            Ok(value.filter(|value| value & regs::GR_BUSY == 0).map(drop))
        })?;
        let Some(value) = answer else {
            return self.silence(register, last);
        };
        self.forgive(register, errors)?;
        if ended.found.is_some() {
            return Ok(());
        }
        self.going.tell(format_args!(
            "NOTE: still busy {} us after {mark}: {}. The mark says that it was idle",
            ended.took,
            Explained(register, value)
        ));
        let status = self.host()?.runlist(regs::ENGINE_STATUS);
        self.tell(&[regs::GR_ENGINE_STATUS, status])
    }

    /// What ends the engine's work after a failure, as far as anything can.
    #[inline(never)]
    fn end_after_failure(&mut self) {
        if self.reached < Reached::Bind {
            // Nobody works on our memory.
            return;
        }
        if self.reached >= Reached::Submitted {
            if let Some(off) = self.take_off() {
                let took = self.going.since(off.start);
                self.going.tell(format_args!(
                    "{} after {took} us: the channel is {} its PBDMA and {} its engine. The \
                     graphics engine is not put into reset: FECS runs in it",
                    if off.pbdma && off.engine {
                        "stopped"
                    } else {
                        "NOT stopped"
                    },
                    said(off.pbdma),
                    said(off.engine)
                ));
            }
            return;
        }
        if let Some(method) = self.own.open {
            let last = self.last_answer(method.done | method.refused, LAST_ANSWER_MS);
            match last {
                Some(value) => self.going.tell(format_args!(
                    "FECS, asked to {}, says at last: {}",
                    method.name,
                    Explained(regs::FECS_ANSWER, value)
                )),
                None => self.going.tell(format_args!(
                    "FECS, asked to {}, still says nothing",
                    method.name
                )),
            }
        }
        self.going.board.announce(format_args!(
            "write {:#08x}: no context",
            regs::FECS_NO_CONTEXT.offset()
        ));
        let _ = self.window.write_quietly(regs::FECS_NO_CONTEXT, 0);
    }

    /// Look at all memory, however the step went. Goes on when no more work is
    /// permitted.
    #[inline(never)]
    fn look_after(&mut self, passed: bool) -> Result<(), (Failure, End)> {
        let _ = self.going.board.boundary();
        if self.reached < Reached::Tables {
            // The GPU got no address in this step.
            return look_for_strays(self.going.board, None, "the memory handed out so far");
        }
        if passed {
            self.bring_out_patiently()
                .map_err(|why| (why, MEMORY_UNKNOWN))?;
        } else {
            bring_out(self.window, self.going)?;
        }
        self.serve_after(passed);
        let copied = self.look_at_step_6();
        self.serve_after(passed);
        let changed = self.look_at_memory(passed);
        self.serve_after(passed);
        let strays = look_for_strays(self.going.board, None, "the memory of the context");
        let _ = self.going.board.boundary();
        // Something beside our memory counts most, then a structure.
        for why in [copied.err(), changed.err()].into_iter().flatten() {
            if strays.is_ok() {
                return Err((why, STATE_UNKNOWN));
            }
            self.going.board.say(format_args!("also: {why}"));
        }
        strays
    }

    /// After a pass the PMU's program must be looked after here, too. What is
    /// wrong with it then shows again in the last looks.
    fn serve_after(&mut self, passed: bool) {
        let _ = self.going.board.boundary();
        if passed {
            let _ = self.serve();
        }
    }

    /// The memory of step 6 must be as that step has left it. The host may
    /// write to the method buffer, but nothing in this step gives it a method
    /// to keep there.
    #[inline(never)]
    fn look_at_step_6(&mut self) -> Result<(), Failure> {
        let board = &mut *self.going.board;
        let memory = &self.own.copied;
        for piece in memory.each().map(|piece| piece.memory()) {
            board.clean_and_invalidate(piece);
            let _ = board.boundary();
        }
        for tables in memory.tables() {
            board.clean_and_invalidate(tables);
        }
        let (after, unchanged) = memory.after();
        let [first, second] = after.buffer.map(Option::unwrap_or_default);
        match after.buffer_changed {
            None => board.say(format_args!("the method buffer is all zero")),
            Some(at) => board.say(format_args!(
                "NOTE: the chip has written to the method buffer, first at byte {at:#x}. It \
                 begins with {first:#x} {second:#x}"
            )),
        }
        let _ = board.boundary();
        // Methods that the host kept there count as a change.
        unchanged.map_err(Failure::ChannelMemory)?;
        if let Some(at) = memory.target_difference(What::First) {
            let start = memory.target().start();
            return Err(Failure::CopiedLater("a byte", start + at as u64));
        }
        board.say(format_args!("the memory of step 6 is as it was"));
        Ok(())
    }

    /// The channel's memory, once there is one. Before that FECS may write to
    /// the first image at any time, so nothing of it can be right or wrong.
    #[inline(never)]
    fn look_at_memory(&mut self, passed: bool) -> Result<(), Failure> {
        let before = self.roots_before();
        let inside = inside(self.going.board)?;
        let (work, launches) = match &self.own.vector {
            Some(vector) => (vector.shown(), vector.begun()),
            None => (&[][..], 0),
        };
        let outside = Outside {
            inside,
            before: &before,
            work,
        };
        let board = &mut *self.going.board;
        let Some(memory) = &self.memory else {
            return Ok(());
        };
        if self.reached >= Reached::Submitted {
            memory
                .look_again(launches, outside, |piece| {
                    board.clean_and_invalidate(piece);
                    let _ = board.boundary();
                })
                .map_err(Failure::ContextMemory)?;
            let [first, channel] = memory.kinds_set();
            let words = memory.words_written();
            let get = memory.read_up_to().unwrap_or(0);
            // The channel counts entries of the ring, which goes round.
            let rung = (2 + launches as u32) % (1 << regs::RING_ENTRIES_LOG2);
            board.say(format_args!(
                "the context's memory is as it must be. In its own image {words} words are other \
                 ones than in the first"
            ));
            let _ = board.boundary();
            board.say(format_args!(
                "the channel's page says it has read {get} entries of its ring{}",
                if passed && get != rung {
                    ". NOTE: that is another number than the doorbells"
                } else {
                    ""
                }
            ));
            self.tell_kind(&[("the first context", first), ("the channel", channel)]);
            self.look_at_launches(passed)?;
        }
        Ok(())
    }

    /// The last looks, and the answer.
    #[inline(never)]
    fn finish(&mut self) -> Result<(), Failure> {
        self.serve()?;
        self.trouble()?;
        self.second_pbdma()?;
        self.engine_is_well()?;
        self.cores_run()?;
        self.pmu.settle(self.window, self.going)?;
        check_clocks(self.going)?;
        let memory = self.memory.as_ref().ok_or(NO_MEMORY)?;
        for which in 0..2 {
            // Both were seen in time. They must still be there.
            if memory.mark(which) != memory.number(which) {
                let name = ["C1", "C2"][which];
                let [now, wanted] =
                    [memory.mark(which), memory.number(which)].map(Option::unwrap_or_default);
                return Err(Failure::WrongMark(name, now, wanted));
            }
        }
        let [bind, registers, bundles, each, long, methods, save] = self.own.times;
        self.going.tell(format_args!(
            "times: bind {bind} us, lists 5, 4, 28, 34, 7: {registers}, {bundles}, {each}, \
             {long}, {methods} us, save {save} us"
        ));
        let [submit, a, b, stop] = self.took;
        let longest = self.own.longest;
        self.going.tell(format_args!(
            "times: submit {submit} us, mark C1 {a} us, mark C2 {b} us, stop {stop} us, longest \
             wait for the engine {longest} us"
        ));
        if self.own.number > 7 {
            self.marks_are_there()?;
            if self.own.number > 9 {
                self.model_has_answered();
            } else if self.own.number > 8 {
                self.products_were_right();
            } else {
                self.kernels_have_run();
            }
            return Ok(());
        }
        let not_seen = self.own.errors.not_seen();
        self.going.tell(format_args!(
            "THE COMPUTE CONTEXT WORKS: both marks are there. Error words not seen: {not_seen}. \
             No kernel ran"
        ));
        Ok(())
    }
}
