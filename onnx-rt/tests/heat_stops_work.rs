// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Inference refused or stopped because of heat (OpenSpec
//! `orin-thermal-fan-v1`, task 4.4).
//!
//! In a test binary of its own, because the kernel's work gate is one
//! global: closing it would fail every other test running beside it.

use std::sync::atomic::{AtomicU32, Ordering::SeqCst};
use std::sync::{Mutex, MutexGuard};

use smallaios_onnx_rt::llm::{
    DecoderError, DecoderStep, GenerationConfig, GenerationLoop, SamplingParams, Tokenizer,
};
use smallaios_onnx_rt::onnx_types::{
    AttributeProto, AttributeType, GraphProto, ModelProto, NodeProto, OperatorSetIdProto,
    TensorProto, ValueInfoProto,
};
use smallaios_onnx_rt::session::{InferenceInput, Session, SessionConfig, SessionError};
use smallaios_onnx_rt::sub_executor::{bool_scalar, f32_scalar, i64_scalar};
use smallaios_onnx_rt::tensor::Tensor;
use smallaios_sched_types::work_gate::{self, Reason};

/// How often the monitor ran, and at which run it acts. 0: never.
static RUNS: AtomicU32 = AtomicU32::new(0);
static STOP_AT: AtomicU32 = AtomicU32::new(0);
static REFUSE_AT: AtomicU32 = AtomicU32::new(0);

fn monitor() {
    let run = RUNS.fetch_add(1, SeqCst) + 1;
    if run == STOP_AT.load(SeqCst) {
        work_gate::stop(Reason::TooHot);
    }
    if run == REFUSE_AT.load(SeqCst) {
        work_gate::refuse(Reason::TooHot);
    }
}

/// One test at a time, with an open gate.
fn cool() -> MutexGuard<'static, ()> {
    static ONE: Mutex<()> = Mutex::new(());
    let guard = ONE.lock().unwrap_or_else(|e| e.into_inner());
    for counter in [&RUNS, &STOP_AT, &REFUSE_AT] {
        counter.store(0, SeqCst);
    }
    work_gate::set_monitor(monitor);
    work_gate::allow();
    assert!(!work_gate::is_working());
    guard
}

fn node(op: &str, inputs: &[&str], outputs: &[&str]) -> NodeProto {
    NodeProto {
        op_type: op.into(),
        name: format!("{op}-{}", outputs[0]),
        input: inputs.iter().map(|s| s.to_string()).collect(),
        output: outputs.iter().map(|s| s.to_string()).collect(),
        ..NodeProto::default()
    }
}

fn info(name: &str, elem_type: i32) -> ValueInfoProto {
    ValueInfoProto {
        name: name.into(),
        elem_type,
        shape: vec![1],
    }
}

fn session(graph: GraphProto) -> Session {
    let model = ModelProto {
        ir_version: 9,
        opset_import: vec![OperatorSetIdProto {
            domain: String::new(),
            version: 21,
        }],
        graph: Some(graph),
        ..ModelProto::default()
    };
    let mut session = Session::new(SessionConfig::default()).unwrap();
    session.initialize(&model).unwrap();
    session
}

fn input(name: &str, tensor: Tensor) -> InferenceInput {
    InferenceInput {
        name: name.into(),
        tensor,
    }
}

fn one() -> TensorProto {
    TensorProto {
        dims: vec![1],
        data_type: 1,
        name: "one".into(),
        raw_data: 1.0f32.to_le_bytes().to_vec(),
        ..TensorProto::default()
    }
}

/// Four additions in a row.
fn chain() -> (Session, Vec<InferenceInput>) {
    let session = session(GraphProto {
        name: "chain".into(),
        node: vec![
            node("Add", &["x", "one"], &["a"]),
            node("Add", &["a", "one"], &["b"]),
            node("Add", &["b", "one"], &["c"]),
            node("Add", &["c", "one"], &["y"]),
        ],
        input: vec![info("x", 1)],
        output: vec![info("y", 1)],
        initializer: vec![one()],
    });
    (session, vec![input("x", f32_scalar(0.0))])
}

/// A loop that adds one, a thousand times.
fn looping() -> (Session, Vec<InferenceInput>) {
    loop_over(GraphProto {
        name: "body".into(),
        node: vec![
            node("Identity", &["cond_in"], &["cond_out"]),
            node("Add", &["sum", "one"], &["sum_out"]),
        ],
        input: vec![info("i", 7), info("cond_in", 9), info("sum", 1)],
        output: vec![info("cond_out", 9), info("sum_out", 1)],
        initializer: vec![],
    })
}

/// A loop without operators, a thousand times.
fn empty_loop() -> (Session, Vec<InferenceInput>) {
    loop_over(GraphProto {
        name: "body".into(),
        node: vec![],
        input: vec![info("i", 7), info("cond_in", 9), info("sum", 1)],
        output: vec![info("cond_in", 9), info("sum", 1)],
        initializer: vec![],
    })
}

fn loop_over(body: GraphProto) -> (Session, Vec<InferenceInput>) {
    let mut node = node("Loop", &["M", "cond", "x"], &["y"]);
    node.attribute = vec![AttributeProto {
        name: "body".into(),
        attr_type: AttributeType::Graph,
        g: Some(Box::new(body)),
        ..AttributeProto::default()
    }];
    let session = session(GraphProto {
        name: "looping".into(),
        node: vec![node],
        input: vec![info("M", 7), info("cond", 9), info("x", 1)],
        output: vec![info("y", 1)],
        initializer: vec![one()],
    });
    let inputs = vec![
        input("M", i64_scalar(1000)),
        input("cond", bool_scalar(true)),
        input("x", f32_scalar(0.0)),
    ];
    (session, inputs)
}

fn stopped(result: Result<impl Sized, SessionError>) -> Reason {
    match result {
        Err(SessionError::Stopped(reason)) => reason,
        Err(other) => panic!("expected a stop, got {other}"),
        Ok(_) => panic!("expected a stop, got a result"),
    }
}

fn refused(result: Result<impl Sized, SessionError>) -> Reason {
    match result {
        Err(SessionError::Refused(reason)) => reason,
        Err(other) => panic!("expected a refusal, got {other}"),
        Ok(_) => panic!("expected a refusal, got a result"),
    }
}

#[test]
fn the_monitor_runs_before_every_operator() {
    let _cool = cool();
    let (session, inputs) = chain();
    session.run(&inputs).unwrap();
    // Once before the work, once before each operator. The optimizer may
    // have joined operators, but at least one is left.
    let whole = RUNS.load(SeqCst);
    assert!(whole >= 2, "{whole}");

    let (session, inputs) = looping();
    RUNS.store(0, SeqCst);
    session.run(&inputs).unwrap();
    // One for the start, one for the loop, one for each of the additions.
    assert!(RUNS.load(SeqCst) >= 1002, "{}", RUNS.load(SeqCst));
}

#[test]
fn hot_work_is_refused_and_says_why() {
    let _cool = cool();
    let (session, inputs) = chain();
    work_gate::refuse(Reason::TooHot);
    let error = session.run(&inputs).err().unwrap();
    assert_eq!(error.to_string(), "inference refused: the chip is too hot");
    assert_eq!(refused(session.run(&inputs)), Reason::TooHot);
    #[cfg(feature = "std")]
    assert_eq!(refused(session.run_with_profile(&inputs)), Reason::TooHot);
    assert!(!work_gate::is_working());
    work_gate::allow();
    session.run(&inputs).unwrap();
}

#[test]
fn a_refusal_lets_running_work_finish() {
    let _cool = cool();
    let (session, inputs) = looping();
    REFUSE_AT.store(500, SeqCst);
    session.run(&inputs).unwrap();
    assert_eq!(refused(session.run(&inputs)), Reason::TooHot);
}

#[test]
fn a_stop_ends_work_at_the_next_operator() {
    let _cool = cool();
    let (session, inputs) = chain();
    STOP_AT.store(2, SeqCst);
    assert_eq!(stopped(session.run(&inputs)), Reason::TooHot);
    assert_eq!(RUNS.load(SeqCst), 2);
    assert!(!work_gate::is_working());
}

#[test]
fn a_stop_ends_a_loop_inside_an_operator() {
    let _cool = cool();
    let (session, inputs) = looping();
    STOP_AT.store(700, SeqCst);
    assert_eq!(stopped(session.run(&inputs)), Reason::TooHot);
    assert_eq!(RUNS.load(SeqCst), 700, "went on after the stop");
    assert!(!work_gate::is_working());
}

#[test]
fn a_loop_without_operators_is_watched_and_stopped() {
    let _cool = cool();
    let (session, inputs) = empty_loop();
    session.run(&inputs).unwrap();
    assert!(RUNS.load(SeqCst) >= 1000, "{}", RUNS.load(SeqCst));
    RUNS.store(0, SeqCst);
    STOP_AT.store(300, SeqCst);
    assert_eq!(stopped(session.run(&inputs)), Reason::TooHot);
    assert_eq!(RUNS.load(SeqCst), 300);
}

/// A model that always says "a", slowly getting hot.
struct Endless {
    steps: u32,
}

fn logits() -> Vec<f32> {
    vec![1.0, 0.0]
}

impl DecoderStep for Endless {
    fn prefill(&mut self, _tokens: &[u32]) -> Result<Vec<f32>, DecoderError> {
        Ok(logits())
    }
    fn step(&mut self, _token: u32) -> Result<Vec<f32>, DecoderError> {
        self.steps += 1;
        Ok(logits())
    }
    fn reset(&mut self) {}
}

fn generate(model: &mut Endless) -> Result<usize, DecoderError> {
    let tokenizer = Tokenizer::from_json(
        r#"{"pre_tokenizer":{"type":"ByteLevel"},"model":{"type":"BPE","vocab":{"a":0,"b":1},"merges":[]}}"#,
    )
    .unwrap();
    let config = GenerationConfig {
        max_tokens: 50,
        eos_token_ids: vec![],
        stop_sequences: vec![],
        sampling: SamplingParams {
            temperature: 0.0,
            top_k: 0,
            top_p: 1.0,
            seed: 1,
        },
    };
    GenerationLoop::new(model, &tokenizer)
        .generate(&[1], &config, &mut |_| true)
        .map(|output| output.tokens.len())
}

#[test]
fn a_text_is_one_piece_of_work() {
    let _cool = cool();
    // Refused part way: the text under way still gets all its tokens.
    REFUSE_AT.store(10, SeqCst);
    assert_eq!(generate(&mut Endless { steps: 0 }), Ok(50));
    // The next one does not start.
    let mut model = Endless { steps: 0 };
    let result = generate(&mut model);
    assert_eq!(result, Err(DecoderError::Refused(Reason::TooHot)));
    assert_eq!(model.steps, 0);
}

#[test]
fn a_stopped_text_fails_and_does_not_resume() {
    let _cool = cool();
    let mut model = Endless { steps: 0 };
    STOP_AT.store(10, SeqCst);
    let result = generate(&mut model);
    assert_eq!(result, Err(DecoderError::Stopped(Reason::TooHot)));
    assert_eq!(
        result.unwrap_err().to_string(),
        "generation stopped: the chip is too hot"
    );
    let steps = model.steps;
    assert!(steps < 10, "{steps}");
    // Cool again. Nothing goes on by itself; a new request works.
    work_gate::allow();
    assert_eq!(model.steps, steps);
    assert!(!work_gate::is_working());
    assert_eq!(generate(&mut model), Ok(50));
}

/// Opening the gate between the stop and the next operator must not let the
/// stopped work slip through.
#[test]
fn work_stopped_and_allowed_at_once_still_ends() {
    let _cool = cool();
    fn stop_and_allow() {
        if RUNS.fetch_add(1, SeqCst) == 20 {
            work_gate::stop(Reason::TooHot);
            work_gate::allow();
        }
    }
    work_gate::set_monitor(stop_and_allow);
    let (session, inputs) = looping();
    assert_eq!(stopped(session.run(&inputs)), Reason::TooHot);
    work_gate::set_monitor(monitor);
}
