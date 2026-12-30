// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Step 10 of the Orin's GPU: the language model that `llm.rs` has loaded and
//! that has answered on the CPU answers once more, with every product with a
//! weight matrix worked out by the GPU (OpenSpec `orin-ga10b-compute-v1`,
//! design decision 26).
//!
//! The runtime knows no GPU, and the steps no model. This file joins them: it is
//! a [`Model`] for the steps, and a [`Launcher`] for the runtime.
//!
//! **The CPU never steps in for the GPU.** Every product goes to the launcher,
//! an error ends the answer, and at the end the number of products and launches
//! must be what so many tokens need. The CPU's own answer from before is only
//! compared with.
//!
//! **Only an answer that is known** may be compared with, so the CPU must have
//! given the recorded one. With another prompt or model there is no step 10.

#![cfg(all(feature = "orin-gpu", feature = "llm", target_os = "uefi"))]

extern crate alloc;

use alloc::boxed::Box;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::cell::RefCell;
use core::fmt::{self, Write};

use smallaios_arch_nvidia::tegra234::answer::{Count, Ended, Gpu, Model, Part, Product, Said};
use smallaios_kernel::sched::timer::read_cntfrq;
use smallaios_kernel::screen::talk::Voice;
use smallaios_onnx_rt::llm::report::{farthest, Rate, Speed, USUAL_DISTANCE};
use smallaios_onnx_rt::llm::{DecoderError, DecoderStep, FinishReason, GenerationLoop};
use smallaios_onnx_rt::model_loader::panels::{Launch, Launcher, PanelLayout, PanelProducts};
use smallaios_onnx_rt::model_loader::products::{Checked, MatrixProduct};
use smallaios_onnx_rt::model_loader::TensorView;

use crate::gpu::say;
use crate::llm::{self, say_llm, Kept, Measured};
use crate::uart;

/// What Granite 4.0 350M answers to the usual question, without the token that
/// ends it: `onnx-rt/tests/fixtures/granite-4.0-350m/reference.json`, and what
/// this board has said on 2026-12-28.
const REFERENCE: (&[u32], FinishReason) =
    (&[791, 6864, 315, 9822, 374, 12366, 13], FinishReason::Stop);

/// Or the tiny model of the tests: `chat` in
/// `onnx-rt/tests/fixtures/granite-tiny/reference.json`.
fn reference() -> (&'static [u32], FinishReason) {
    #[cfg(feature = "cooling-test")]
    if crate::cooling_test::has("llm-tiny") {
        return crate::gpu_test_launch::TINY_ANSWER;
    }
    REFERENCE
}

/// The model in memory, and where each of its matrices is in the copy. Never
/// freed: its tokenizer has a hundred thousand words, each a piece of memory of its
/// own, and the PMU cannot wait for that.
pub struct Answering {
    kept: Kept,
    layout: PanelLayout,
}

/// The model, if it stays for step 10 and has said on the CPU what it must. Else
/// a line says why not.
/// `is_wanted`: whether step 10 is permitted at all.
pub fn take(is_wanted: bool) -> Option<&'static mut Answering> {
    let Some(kept) = llm::take_kept() else {
        if is_wanted {
            say(format_args!(
                "NOTE: the model has given no answer on the CPU, so it gives none with the GPU"
            ));
        }
        return None;
    };
    let (tokens, finish) = reference();
    if kept.tokens != tokens || kept.finish != finish {
        say(format_args!(
            "NOTE: the CPU's answer is not the recorded one, {tokens:?}. Step 10 is only for that"
        ));
        return None;
    }
    match kept.session.panel_layout() {
        Ok(layout) => {
            say(format_args!(
                "The CPU's answer is the recorded one. For the GPU: {} weight matrices, {} bytes \
                 in the kernel's order",
                layout.matrices(),
                layout.bytes()
            ));
            Some(Box::leak(Box::new(Answering { kept, layout })))
        }
        Err(why) => {
            say(format_args!("NOTE: no weights for the GPU: {why}"));
            None
        }
    }
}

impl Model for Answering {
    fn bytes(&self) -> usize {
        self.layout.bytes()
    }

    fn fill(&self, copy: &mut [u8], go_on: &mut dyn FnMut() -> bool) -> Result<(), String> {
        let filled = self.layout.fill(self.kept.session.weights(), copy, go_on);
        filled.map_err(|why| why.to_string())
    }

    fn check(&self, copy: &[u8], go_on: &mut dyn FnMut() -> bool) -> Result<(), String> {
        let checked = self.layout.check(self.kept.session.weights(), copy, go_on);
        checked.map_err(|why| why.to_string())
    }

    fn answer(&mut self, gpu: &mut dyn Gpu) -> Result<Said, Ended> {
        // The stack of the steps is UEFI's, and too small for the runtime.
        let mut result = Err(Ended::Wrong("there is no memory for its stack"));
        let used = llm::on_own_stack(&mut || result = self.both_parts(gpu));
        if let Some(used) = used {
            gpu.tell(format_args!(
                "the model used {} KiB of its stack",
                used.div_ceil(1024)
            ));
            llm::say_highest_temperature();
        }
        result
    }
}

/// The step's GPU as the runtime sees it.
struct OnTheGpu<'a, 'b>(&'a RefCell<&'b mut dyn Gpu>);

/// The step knows why the GPU has failed, so here it only ends the answer.
fn to_decoder(why: Ended) -> DecoderError {
    match why {
        Ended::Stopped(why) => DecoderError::Stopped(why),
        Ended::Refused(why) => DecoderError::Refused(why),
        Ended::Gpu => DecoderError::Backend("the GPU has failed".to_string()),
        Ended::Wrong(why) => DecoderError::Backend(why.to_string()),
    }
}

impl Launcher for OnTheGpu<'_, '_> {
    fn launch(
        &mut self,
        launch: Launch,
        input: &[f32],
        output: &mut [f32],
    ) -> Result<(), DecoderError> {
        let Launch { at, rows, cols } = launch;
        let product = Product { at, rows, cols };
        let mut gpu = self.0.borrow_mut();
        gpu.multiply(product, input, output).map_err(to_decoder)
    }

    fn between(&mut self) -> Result<(), DecoderError> {
        self.0.borrow_mut().between().map_err(to_decoder)
    }
}

/// Remembers which matrix is at work, for the report.
struct Named<'a, P> {
    products: P,
    name: &'a mut String,
}

impl<P: MatrixProduct> MatrixProduct for Named<'_, P> {
    fn multiply(
        &mut self,
        name: &str,
        weight: &TensorView<'_>,
        input: &[f32],
        output: &mut [f32],
    ) -> Result<(), DecoderError> {
        self.name.clear();
        self.name.push_str(name);
        #[cfg(feature = "cooling-test")]
        crate::gpu_test_launch::cpu_fails()?;
        self.products.multiply(name, weight, input, output)
    }

    fn between(&mut self) -> Result<(), DecoderError> {
        self.products.between()
    }
}

/// The details, for a line of their own, and the reason that the step tells. If it
/// was the GPU or the work gate, the step has its own.
struct Failed(DecoderError, &'static str);

const OTHER_COUNT: &str = "it counts other products than so many tokens need";
/// Everything that is neither the GPU's nor a wrong result.
const ON_THE_CPU: &str = "something has failed on the CPU: the line 'the model has ended early' \
                          says what";

fn on_the_cpu(why: DecoderError) -> Failed {
    Failed(why, ON_THE_CPU)
}

fn wrong(details: String, reason: &'static str) -> Failed {
    Failed(DecoderError::Backend(details), reason)
}

/// Text that ends a line of its own on serial, whatever was there.
struct Line<'a>(&'a str);

impl fmt::Display for Line<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.lines().try_for_each(|line| f.write_str(line))
    }
}

impl Answering {
    fn both_parts(&mut self, gpu: &mut dyn Gpu) -> Result<Said, Ended> {
        let gpu = RefCell::new(gpu);
        let mut name = String::new();
        let compared = self.compare_one_token(&gpu, &mut name);
        let result = compared.and_then(|(compared, equal)| {
            let (answer, farthest) = self.answer_again(&gpu, &mut name)?;
            Ok(Said {
                compared,
                answer,
                equal,
                farthest,
                usual: USUAL_DISTANCE,
            })
        });
        result.map_err(|Failed(why, reason)| {
            let mut gpu = gpu.borrow_mut();
            gpu.tell(format_args!(
                "the model has ended early, at or after the matrix {name}: {}",
                Line(&why.to_string())
            ));
            match why {
                DecoderError::Stopped(why) => Ended::Stopped(why),
                DecoderError::Refused(why) => Ended::Refused(why),
                _ => Ended::Wrong(reason),
            }
        })
    }

    /// All products of the prompt's first token, each result against the weights
    /// in the file. Returns also how many have the CPU's bits.
    #[inline(never)]
    fn compare_one_token(
        &mut self,
        gpu: &RefCell<&mut dyn Gpu>,
        name: &mut String,
    ) -> Result<(Count, usize), Failed> {
        let begun = gpu.borrow_mut().begin(Part::Compared);
        begun.map_err(|why| on_the_cpu(to_decoder(why)))?;
        let mut products = PanelProducts::new(&self.layout, OnTheGpu(gpu));
        let named = Named {
            products: &mut products,
            name,
        };
        let mut checked = Checked::new(named, || gpu.borrow_mut().between().map_err(to_decoder));
        let token = &self.kept.prompt[..1];
        let result = self.kept.session.through(&mut checked).prefill(token);
        if let Err(why) = result {
            return Err(match checked.outside {
                true => Failed(why, "a product is outside its bound"),
                false => on_the_cpu(why),
            });
        }
        let Checked {
            count,
            equal,
            unequal_rows,
            first_unequal,
            worst,
            ..
        } = checked;
        let mut gpu = gpu.borrow_mut();
        gpu.tell(format_args!(
            "the first token's products: {count} of {} compared, all within the bound. BITS EQUAL \
             TO THE CPU'S IN {equal} OF {count}. The largest error is {worst:.4} of what is permitted",
            self.layout.matrices()
        ));
        if let Some(first) = first_unequal {
            gpu.tell(format_args!(
                "NOTE: {unequal_rows} RESULTS HAVE OTHER BITS. That is no failure, but somebody has \
                 to explain it before the next boot. The first one: {first}"
            ));
        }
        let count = Count {
            products: products.products,
            launches: products.launches,
        };
        if count.products != self.layout.matrices() {
            let details = format!(
                "{} products for {} weight matrices",
                count.products,
                self.layout.matrices()
            );
            return Err(wrong(details, OTHER_COUNT));
        }
        Ok((count, equal))
    }

    /// What so many tokens need: all matrices for each, but the last one, the
    /// output head, only for those whose next token somebody asks for.
    fn needed(&self, prompt: usize, steps: usize) -> Count {
        let launches = |name| self.layout.launches(name).into_iter().flatten().count();
        let of_head = self.kept.session.projections().last().map_or(0, launches);
        let all: usize = self.kept.session.projections().map(launches).sum();
        let without_head = prompt.saturating_sub(1);
        Count {
            products: (prompt + steps) * self.layout.matrices() - without_head,
            launches: (prompt + steps) * all - without_head * of_head,
        }
    }

    /// The answer once more, and how far its logits are from the CPU's.
    #[inline(never)]
    fn answer_again(
        &mut self,
        gpu: &RefCell<&mut dyn Gpu>,
        name: &mut String,
    ) -> Result<(Count, f32), Failed> {
        let begun = gpu.borrow_mut().begin(Part::Answer);
        begun.map_err(|why| on_the_cpu(to_decoder(why)))?;
        llm::show(
            Voice::Kernel,
            "\nOnce more, all matrix products on the GPU, the rest on the CPU\n",
        );
        uart::answer_begins();
        let mut products = PanelProducts::new(&self.layout, OnTheGpu(gpu));
        let mut named = Named {
            products: &mut products,
            name,
        };
        let mut through = self.kept.session.through(&mut named);
        let mut measured = Measured {
            decoder: &mut through,
            speed: Speed {
                ticks_per_second: read_cntfrq(),
                ..Speed::default()
            },
            logits: Some(Default::default()),
        };
        let result = GenerationLoop::new(&mut measured, &self.kept.tokenizer).generate(
            &self.kept.prompt,
            &self.kept.config,
            &mut |piece| {
                uart::answer(piece);
                llm::show(Voice::Model, piece);
                // The serial port is slow.
                gpu.borrow_mut().between().is_ok()
            },
        );
        let output = result.map_err(on_the_cpu)?;
        let (speed, logits) = (measured.speed, measured.logits.unwrap_or_default());
        let count = Count {
            products: products.products,
            launches: products.launches,
        };
        say_llm!("End of the GPU's answer: {:?}", output.finish_reason);
        // Again in one piece: a line of the steps may stand in the middle of it.
        uart::answer_begins();
        uart::answer(&output.text);
        say_llm!("GPU answer tokens: {:?}", output.tokens);
        say_llm!(
            "GPU for all matrix products, CPU for the rest: prompt {} tokens in {} ms, {} tokens/s; \
             answer {} steps in {} ms, {} tokens/s",
            speed.prompt_tokens,
            speed.prompt_ms(),
            Rate(speed.prompt_rate()),
            speed.steps,
            speed.step_ms(),
            Rate(speed.step_rate())
        );
        say_llm!(
            "CPU alone, before: prompt {} tokens/s, answer {} tokens/s",
            Rate(self.kept.speed.prompt_rate()),
            Rate(self.kept.speed.step_rate())
        );
        let far = self.tell_distances(&logits, gpu);
        llm::show(
            Voice::Kernel,
            &format!(
                "\n{} tokens/s. The CPU alone: {}",
                Rate(speed.step_rate()),
                Rate(self.kept.speed.step_rate())
            ),
        );
        if output.tokens != self.kept.tokens || output.finish_reason != self.kept.finish {
            let details = format!("its answer is not the CPU's, {:?}", self.kept.tokens);
            return Err(wrong(details, "its answer is not the CPU's"));
        }
        let needed = self.needed(self.kept.prompt.len(), speed.steps as usize);
        if count != needed {
            let details = format!("the GPU did {count:?}, and so many tokens need {needed:?}");
            return Err(wrong(details, OTHER_COUNT));
        }
        Ok((count, far))
    }

    /// Nobody compares the products of the answer, and a wrong one may leave its
    /// words alone. The logits after the prompt and after each step change.
    #[inline(never)]
    fn tell_distances(&self, logits: &[Vec<f32>], gpu: &RefCell<&mut dyn Gpu>) -> f32 {
        let mut line = String::new();
        let mut most = match logits.len() == self.kept.logits.len() {
            true => 0.0,
            false => f32::INFINITY,
        };
        for (ours, cpu) in logits.iter().zip(&self.kept.logits) {
            let far = farthest(ours, cpu);
            most = f32::max(most, far);
            let _ = write!(line, " {far:.6}");
            // An error stays, and ends the step.
            let _ = gpu.borrow_mut().between();
        }
        say_llm!("Largest distance of a logit from the CPU's, after the prompt and after each step:{line}");
        most
    }
}
