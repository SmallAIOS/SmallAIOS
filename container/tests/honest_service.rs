// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! The container binary must not report more than it does.
//!
//! Each test starts the real `smallaios-container` binary and looks at
//! what it answers or prints:
//!
//! - `--health-check` asks the running server at `/healthz` and ends
//!   with an error when there is no good answer.
//!
//! None of them can run under Miri, which cannot start a process.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

const BINARY: &str = env!("CARGO_BIN_EXE_smallaios-container");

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
    port: u16,
}

impl Server {
    /// Starts the binary on a free port and waits until it accepts
    /// connections.
    fn start(model_dir: &std::path::Path, env: &[(&str, &str)]) -> Self {
        let port = free_port();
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
        let mut server = Server {
            child: Some(command.spawn().expect("start smallaios-container")),
            port,
        };
        let deadline = Instant::now() + Duration::from_secs(20);
        while TcpStream::connect(("127.0.0.1", port)).is_err() {
            if Instant::now() > deadline {
                let output = server.stop();
                panic!(
                    "server did not start on port {port}\nstdout:\n{}\nstderr:\n{}",
                    String::from_utf8_lossy(&output.stdout),
                    String::from_utf8_lossy(&output.stderr)
                );
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        server
    }

    /// Stops the server and returns everything it printed.
    fn stop(&mut self) -> Output {
        let mut child = self.child.take().expect("server is running");
        let _ = child.kill();
        child.wait_with_output().expect("collect server output")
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

#[test]
#[cfg_attr(miri, ignore = "starts a process")]
fn health_check_fails_without_a_server() {
    let output = health_check(free_port());

    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty(), "nothing may look like success");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("health check failed"), "{stderr}");
}

/// A listener that gives each connection the same answer, or none.
fn fake_server(answer: Option<&'static str>) -> (u16, std::thread::JoinHandle<()>) {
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
