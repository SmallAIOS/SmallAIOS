// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! The container binary must not report more than it does.
//!
//! Each test starts the real `smallaios-container` binary and looks at
//! what it answers or prints:
//!
//! - `/metrics` gives the number of models that can answer and the
//!   number of requests handed to an inference handler.
//! - `--health-check` asks the running server at `/healthz` and ends
//!   with an error when there is no good answer. That includes a server
//!   that is busy with another request.
//! - With `SMALLAIOS_BUS_BACKEND=can` the log says that no CAN message
//!   reaches a model.
//!
//! None of them can run under Miri, which cannot start a process.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Child, Command, Output, Stdio};
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const BINARY: &str = env!("CARGO_BIN_EXE_smallaios-container");

/// Minimal valid ONNX Relu model with input `x` and output `y` of shape
/// 3x4x5, the same bytes as in `onnx-rt/tests/test_real_model.rs`.
const RELU_MODEL: &[u8] = &[
    0x08, 0x07, 0x12, 0x0c, 0x62, 0x61, 0x63, 0x6b, 0x65, 0x6e, 0x64, 0x2d, 0x74, 0x65, 0x73, 0x74,
    0x3a, 0x4b, 0x0a, 0x0c, 0x0a, 0x01, 0x78, 0x12, 0x01, 0x79, 0x22, 0x04, 0x52, 0x65, 0x6c, 0x75,
    0x12, 0x09, 0x74, 0x65, 0x73, 0x74, 0x5f, 0x72, 0x65, 0x6c, 0x75, 0x5a, 0x17, 0x0a, 0x01, 0x78,
    0x12, 0x12, 0x0a, 0x10, 0x08, 0x01, 0x12, 0x0c, 0x0a, 0x02, 0x08, 0x03, 0x0a, 0x02, 0x08, 0x04,
    0x0a, 0x02, 0x08, 0x05, 0x62, 0x17, 0x0a, 0x01, 0x79, 0x12, 0x12, 0x0a, 0x10, 0x08, 0x01, 0x12,
    0x0c, 0x0a, 0x02, 0x08, 0x03, 0x0a, 0x02, 0x08, 0x04, 0x0a, 0x02, 0x08, 0x05, 0x42, 0x04, 0x0a,
    0x00, 0x10, 0x09,
];

/// A port that was free a moment ago: the system chooses it, and the
/// listener is closed again before the port is handed out.
fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// A running server that is stopped when the value is dropped.
struct Server {
    child: Option<Child>,
    stdout: Option<JoinHandle<Vec<u8>>>,
    port: u16,
}

impl Server {
    /// Starts the binary on a free port and waits until it says that it
    /// listens there.
    ///
    /// A connection would be no proof: the tests run side by side, and the
    /// port can go to another program between `free_port` and the start. The
    /// server then ends with "failed to bind", and the next port is tried.
    fn start(model_dir: &std::path::Path, env: &[(&str, &str)]) -> Self {
        for _ in 0..10 {
            let mut server = Self::spawn(free_port(), model_dir, env);
            let ready = server.wait_until_ready();
            if ready == Ok(()) {
                return server;
            }
            let output = server.stop();
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(
                ready == Err(RecvTimeoutError::Disconnected) && stderr.contains("failed to bind"),
                "server did not start ({ready:?})\nstdout:\n{}\nstderr:\n{stderr}",
                String::from_utf8_lossy(&output.stdout),
            );
        }
        panic!("ten ports in a row were taken by other programs");
    }

    fn spawn(port: u16, model_dir: &std::path::Path, env: &[(&str, &str)]) -> Self {
        let mut command = Command::new(BINARY);
        command
            .env("SMALLAIOS_PORT", port.to_string())
            .env("SMALLAIOS_MODEL_DIR", model_dir)
            .env("SMALLAIOS_GPU_BACKEND", "cpu")
            .env_remove("SMALLAIOS_BUS_BACKEND")
            .env_remove("SMALLAIOS_CAN_DEVICE")
            .env_remove("SMALLAIOS_CAN_ROUTING")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for (name, value) in env {
            command.env(name, value);
        }
        Server {
            child: Some(command.spawn().expect("start smallaios-container")),
            stdout: None,
            port,
        }
    }

    /// Waits for the line that the server prints once the port is its own.
    /// `Disconnected` means that it ended before that.
    fn wait_until_ready(&mut self) -> Result<(), RecvTimeoutError> {
        let stdout = self.child.as_mut().unwrap().stdout.take().unwrap();
        let (ready, wait) = channel();
        self.stdout = Some(std::thread::spawn(move || {
            let mut ready = Some(ready);
            let mut printed = Vec::new();
            let mut stdout = BufReader::new(stdout);
            loop {
                let start = printed.len();
                if stdout.read_until(b'\n', &mut printed).unwrap_or(0) == 0 {
                    return printed;
                }
                if printed[start..].starts_with(b"Ready. Listening on ") {
                    if let Some(ready) = ready.take() {
                        let _ = ready.send(());
                    }
                }
            }
        }));
        wait.recv_timeout(Duration::from_secs(20))
    }

    /// Sends one request and returns (status code, body).
    fn request(&self, request: &str) -> (u16, String) {
        let mut stream = TcpStream::connect(("127.0.0.1", self.port)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        stream.write_all(request.as_bytes()).unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        let (head, body) = response.split_once("\r\n\r\n").expect("a full response");
        let status = head.split_whitespace().nth(1).unwrap().parse().unwrap();
        (status, body.to_string())
    }

    fn get(&self, path: &str) -> (u16, String) {
        self.request(&format!("GET {path} HTTP/1.1\r\nHost: localhost\r\n\r\n"))
    }

    fn post(&self, path: &str, body: &str) -> (u16, String) {
        self.request(&format!(
            "POST {path} HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        ))
    }

    /// Stops the server and returns everything it printed.
    fn stop(&mut self) -> Output {
        let mut child = self.child.take().expect("server is running");
        let _ = child.kill();
        let mut output = child.wait_with_output().expect("collect server output");
        if let Some(stdout) = self.stdout.take() {
            output.stdout = stdout.join().expect("read the server's output");
        }
        output
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// Runs `--health-check` against `port` and returns its result.
fn health_check(port: u16) -> Output {
    Command::new(BINARY)
        .arg("--health-check")
        .env("SMALLAIOS_PORT", port.to_string())
        .output()
        .expect("run --health-check")
}

/// The value of one metric line, for example `models_loaded 1`.
fn metric(body: &str, name: &str) -> u64 {
    let line = body
        .lines()
        .find(|line| line.split(' ').next() == Some(name))
        .unwrap_or_else(|| panic!("no line for {name} in:\n{body}"));
    line.rsplit(' ').next().unwrap().parse().unwrap()
}

/// The names of all metrics in the answer.
fn metric_names(body: &str) -> Vec<&str> {
    body.lines()
        .filter(|line| !line.starts_with('#') && !line.is_empty())
        .map(|line| line.split(' ').next().unwrap())
        .collect()
}

#[test]
#[cfg_attr(miri, ignore = "starts a process")]
fn a_taken_port_is_not_mistaken_for_the_server() {
    let models = tempfile::tempdir().unwrap();
    let other = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = other.local_addr().unwrap().port();

    // A connection to this port works, and still it is not our server.
    let mut server = Server::spawn(port, models.path(), &[]);
    assert_eq!(
        server.wait_until_ready(),
        Err(RecvTimeoutError::Disconnected)
    );
    let stderr = String::from_utf8_lossy(&server.stop().stderr).into_owned();
    assert!(stderr.contains("failed to bind"), "{stderr}");
}

#[test]
#[cfg_attr(miri, ignore = "starts a process")]
fn metrics_report_one_loaded_model_and_two_requests() {
    let models = tempfile::tempdir().unwrap();
    std::fs::write(models.path().join("relu.onnx"), RELU_MODEL).unwrap();
    let server = Server::start(models.path(), &[]);

    let (status, body) = server.get("/metrics");
    assert_eq!(status, 200, "{body}");
    assert_eq!(metric(&body, "models_loaded"), 1, "{body}");
    assert_eq!(metric(&body, "inference_requests_total"), 0, "{body}");

    let data = vec!["-1.5"; 60].join(",");
    let inference = format!(
        r#"{{"model":"relu","inputs":{{"x":{{"shape":[3,4,5],"dtype":"float32","data":[{data}]}}}}}}"#
    );
    for _ in 0..2 {
        let (status, body) = server.post("/v1/inference", &inference);
        assert_eq!(status, 200, "{body}");
    }

    let (status, body) = server.get("/metrics");
    assert_eq!(status, 200, "{body}");
    assert_eq!(metric(&body, "models_loaded"), 1, "{body}");
    assert_eq!(metric(&body, "inference_requests_total"), 2, "{body}");
    // Nothing is reported that the server does not count.
    assert_eq!(
        metric_names(&body),
        ["models_loaded", "inference_requests_total"],
        "{body}"
    );
}

#[test]
#[cfg_attr(miri, ignore = "starts a process")]
fn metrics_do_not_count_a_file_that_cannot_answer() {
    let models = tempfile::tempdir().unwrap();
    // Passes the header check of the model manager, but is no model.
    std::fs::write(
        models.path().join("broken.onnx"),
        [0x08, 0x07, 0x12, 0x04, b't', b'e', b's', b't'],
    )
    .unwrap();
    let server = Server::start(models.path(), &[]);

    // A request that is refused is still a request that was received.
    let (status, _) = server.post("/v1/chat/completions", r#"{"model":"broken"}"#);
    assert_ne!(status, 200);

    let (_, body) = server.get("/metrics");
    assert_eq!(metric(&body, "models_loaded"), 0, "{body}");
    assert_eq!(metric(&body, "inference_requests_total"), 1, "{body}");
}

#[test]
#[cfg_attr(miri, ignore = "starts a process")]
fn health_check_passes_while_the_server_runs() {
    let models = tempfile::tempdir().unwrap();
    let server = Server::start(models.path(), &[]);

    let output = health_check(server.port);
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "ok");
}

/// A known limit, written down in `docs/getting-started.rst` and in the
/// compose file: the server answers one request at a time, so the check
/// fails while another client keeps it busy, although the server works.
/// When `/healthz` is answered beside a running request, this test and
/// those two texts change together.
#[test]
#[cfg_attr(miri, ignore = "starts a process")]
fn health_check_fails_while_another_client_holds_the_server() {
    let models = tempfile::tempdir().unwrap();
    let server = Server::start(models.path(), &[]);

    // Half a request: the server waits for the rest of it.
    let mut busy = TcpStream::connect(("127.0.0.1", server.port)).unwrap();
    busy.write_all(b"POST /v1/inference HTTP/1.1\r\n").unwrap();

    let output = health_check(server.port);
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty(), "nothing may look like success");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("no full answer"), "{stderr}");

    // The server was alive all the time: with the other client gone, the
    // same check passes.
    drop(busy);
    let output = health_check(server.port);
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
#[cfg_attr(miri, ignore = "starts a process")]
fn health_check_fails_without_a_server() {
    // Port 1 is for an old service that nobody runs. A port that is only free
    // right now could go to the server of another test.
    let output = health_check(1);

    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty(), "nothing may look like success");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("health check failed"), "{stderr}");
}

/// A listener that gives each connection the same answer, or none.
fn fake_server(answer: Option<&'static str>) -> (u16, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let worker = std::thread::spawn(move || {
        // A check that never connects must not hold up the test.
        listener.set_nonblocking(true).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut stream = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(_) if Instant::now() > deadline => return,
                Err(_) => std::thread::sleep(Duration::from_millis(10)),
            }
        };
        stream.set_nonblocking(false).unwrap();
        match answer {
            Some(answer) => {
                let mut request = [0u8; 512];
                let _ = stream.read(&mut request);
                let _ = stream.write_all(answer.as_bytes());
            }
            // Keep the connection open and silent for longer than the
            // check waits.
            None => std::thread::sleep(Duration::from_secs(5)),
        }
    });
    (port, worker)
}

#[test]
#[cfg_attr(miri, ignore = "starts a process")]
fn health_check_fails_on_an_answer_that_is_not_healthy() {
    let answers = [
        "HTTP/1.1 503 Service Unavailable\r\nContent-Length: 20\r\n\r\n{\"status\":\"healthy\"}",
        "HTTP/1.1 200 OK\r\nContent-Length: 22\r\n\r\n{\"status\":\"unhealthy\"}",
        "HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok",
        "SSH-2.0-other-service\r\n",
    ];
    for answer in answers {
        let (port, worker) = fake_server(Some(answer));
        let output = health_check(port);
        worker.join().unwrap();

        assert_eq!(output.status.code(), Some(1), "answer: {answer}");
        assert!(output.stdout.is_empty(), "answer: {answer}");
    }
}

#[test]
#[cfg_attr(miri, ignore = "starts a process")]
fn health_check_gives_up_on_a_silent_server() {
    let (port, worker) = fake_server(None);
    let started = Instant::now();
    let output = health_check(port);
    let waited = started.elapsed();

    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    // The compose file allows the check 5 seconds.
    assert!(waited < Duration::from_secs(5), "waited {waited:?}");
    worker.join().unwrap();
}

#[test]
#[cfg_attr(miri, ignore = "starts a process")]
fn can_backend_says_that_the_routing_file_is_not_read() {
    let models = tempfile::tempdir().unwrap();
    let routes = models.path().join("can-routes.toml");
    std::fs::write(&routes, "[[route]]\ncan_id = 0x100\n").unwrap();
    let mut server = Server::start(
        models.path(),
        &[
            ("SMALLAIOS_BUS_BACKEND", "can"),
            ("SMALLAIOS_CAN_ROUTING", routes.to_str().unwrap()),
        ],
    );

    let output = server.stop();
    let stderr = String::from_utf8_lossy(&output.stderr);
    let line = stderr
        .lines()
        .find(|line| line.contains("routing file is not read yet, no CAN message reaches a model"))
        .unwrap_or_else(|| panic!("the warning is missing in:\n{stderr}"));
    assert!(line.contains(routes.to_str().unwrap()), "{line}");
    // The path is not printed as if it were in use.
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(!stdout.contains("routing="), "{stdout}");
}

#[test]
#[cfg_attr(miri, ignore = "starts a process")]
fn can_backend_without_a_routing_file_says_that_nothing_is_routed() {
    let models = tempfile::tempdir().unwrap();
    let mut server = Server::start(models.path(), &[("SMALLAIOS_BUS_BACKEND", "can")]);

    let output = server.stop();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("no routing table, no CAN message reaches a model"),
        "{stderr}"
    );
}
