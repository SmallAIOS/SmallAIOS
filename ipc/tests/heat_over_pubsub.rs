// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! A client on the message bus can tell "too hot, try later" from a fault.
//! In a test binary of its own, because the work gate is one global.

#![cfg(feature = "onnx")]

use smallaios_ipc::dataflow_runner::{serve_dataflow_runner, DataflowRunner, DataflowRunnerConfig};
use smallaios_ipc::inference_proto::{
    InferenceRequest, InferenceRequestType, InferenceResponse, ResponseStatus, TensorData,
    TensorDataType,
};
use smallaios_ipc::key_expr::KeyExpr;
use smallaios_ipc::pubsub::{Publisher, PublisherId, Subscriber};
use smallaios_ipc::router::SubscriptionId;
use smallaios_onnx_rt::onnx_types::{
    GraphProto, ModelProto, NodeProto, OperatorSetIdProto, ValueInfoProto,
};
use smallaios_onnx_rt::session::{Session, SessionConfig};
use smallaios_sched_types::work_gate::{self, Reason};

fn relu() -> Session {
    let info = |name: &str| ValueInfoProto {
        name: name.into(),
        elem_type: 1,
        shape: vec![1],
    };
    let model = ModelProto {
        ir_version: 9,
        opset_import: vec![OperatorSetIdProto {
            domain: String::new(),
            version: 21,
        }],
        graph: Some(GraphProto {
            name: "relu".into(),
            node: vec![NodeProto {
                op_type: "Relu".into(),
                name: "relu".into(),
                input: vec!["x".into()],
                output: vec!["y".into()],
                ..NodeProto::default()
            }],
            input: vec![info("x")],
            output: vec![info("y")],
            initializer: vec![],
        }),
        ..ModelProto::default()
    };
    let mut session = Session::new(SessionConfig::default()).unwrap();
    session.initialize(&model).unwrap();
    session
}

fn ask(runner: &DataflowRunner) -> ResponseStatus {
    let request = InferenceRequest {
        request_type: InferenceRequestType::RunInference,
        request_id: 7,
        model_id: 0,
        inputs: vec![TensorData {
            name: "x".into(),
            data_type: TensorDataType::Float32,
            shape: vec![1],
            data: 1.0f32.to_le_bytes().to_vec(),
        }],
        timeout_ms: 100,
    };
    let key = |s: &str| KeyExpr::new(s).unwrap();
    let mut subscriber = Subscriber::new(SubscriptionId(1), key("smallaios/inference/*/input"));
    let publisher = Publisher::new(PublisherId(1), key("smallaios/inference/relu/input"));
    subscriber
        .deliver(publisher.create_message(request.encode(), 1))
        .unwrap();
    let answers = serve_dataflow_runner(runner, &mut subscriber);
    InferenceResponse::decode(&answers[0].1).unwrap().status
}

#[test]
fn heat_is_reported_as_unavailable() {
    let mut runner = DataflowRunner::new(DataflowRunnerConfig::default());
    runner.register_session("relu".into(), relu());
    assert_eq!(ask(&runner), ResponseStatus::Ok);
    work_gate::refuse(Reason::TooHot);
    assert_eq!(ask(&runner), ResponseStatus::Unavailable);
    work_gate::allow();
    assert_eq!(ask(&runner), ResponseStatus::Ok);
}
