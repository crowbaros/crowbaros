//! A stand-in for Base's root helper: it takes Lever's requests
//! on a socket of the test's, records each, and answers as the test says,
//! as the real one does once Fulcrum has the person's answer.

use crowbar_ipc::frames::{self, FramedStream};
use serde_json::{Value, json};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How the stand-in answers one request.
pub(crate) enum Answer {
    /// The person said yes: `result` for the act.
    Yes(Value),
    /// The person said no.
    No,
    /// It failed with this message.
    Fail { message: String, nothing_applied: bool },
    /// A Stop refused it at Fulcrum.
    Stopped,
    /// The person said yes: the act begins (`running`), then goes on as the
    /// inner answer says.
    Begin(Box<Answer>),
    /// It waits until the test sends an answer on the channel, or Lever
    /// goes away (which it reports on `withdrawn`).
    Hold(mpsc::Receiver<Answer>),
    /// It asks for the person's password, as off the desktop, and reports on
    /// `withdrawn` if Lever hangs up without sending a frame.
    Password,
}

pub(crate) struct FakeRootHelper {
    pub path: PathBuf,
    /// Every request Lever sent, in order.
    pub requests: Arc<Mutex<Vec<Value>>>,
    /// Requests that Lever withdrew while they waited.
    pub withdrawn: Arc<Mutex<Vec<Value>>>,
}

impl FakeRootHelper {
    /// Listens at `path`; `answer` is called for each request, in order.
    pub(crate) fn spawn(path: &Path, answer: impl FnMut(&Value) -> Answer + Send + 'static) -> Self {
        let _ = std::fs::remove_file(path);
        let listener = UnixListener::bind(path).unwrap();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let withdrawn = Arc::new(Mutex::new(Vec::new()));
        let (reqs, gone) = (requests.clone(), withdrawn.clone());
        let answer = Arc::new(Mutex::new(answer));
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { return };
                let (reqs, gone, answer) = (reqs.clone(), gone.clone(), answer.clone());
                std::thread::spawn(move || {
                    let deadline = Instant::now() + Duration::from_secs(5);
                    let mut framed = FramedStream::from_stream(stream, 1024 * 1024);
                    let Ok(hello) = framed.read_frame_bytes_before(deadline) else {
                        return;
                    };
                    assert!(frames::states_version(&hello, 1));
                    framed.write_frame_before(&json!({ "version": 1 }), deadline).unwrap();
                    let request: Value = framed.read_frame_before(deadline).unwrap();
                    reqs.lock().unwrap().push(request.clone());
                    let mut decided = (answer.lock().unwrap())(&request);
                    loop {
                        match decided {
                            Answer::Hold(rx) => loop {
                                if framed.is_peer_closed() {
                                    gone.lock().unwrap().push(request.clone());
                                    return;
                                }
                                match rx.recv_timeout(Duration::from_millis(20)) {
                                    Ok(next) => {
                                        decided = next;
                                        break;
                                    }
                                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                                    Err(mpsc::RecvTimeoutError::Disconnected) => return,
                                }
                            },
                            Answer::Yes(result) => {
                                if request["act"]["act"] != "applied" {
                                    let _ = framed.write_frame(
                                        &json!({ "reply": "output", "stream": "stdout", "text": "ran\n" }),
                                    );
                                }
                                let _ = framed.write_frame(&json!({ "reply": "ok", "result": result }));
                                return;
                            }
                            Answer::No => {
                                let _ = framed.write_frame(&json!({
                                    "reply": "error", "code": "permission-denied", "message": "Refused at Fulcrum's ask."
                                }));
                                return;
                            }
                            Answer::Begin(next) => {
                                if request["act"]["args"]["delegated_copy"].is_string() {
                                    let _ =
                                        framed.write_frame(&json!({"reply":"check_selection","record":"a-1a2b3c4d"}));
                                    let check =
                                        framed.read_frame_before::<Value>(Instant::now() + Duration::from_secs(10));
                                    if !check.is_ok_and(|check| check == json!({"current":true})) {
                                        gone.lock().unwrap().push(request.clone());
                                        return;
                                    }
                                }
                                let _ = framed.write_frame(&json!({ "reply": "running" }));
                                decided = *next;
                            }
                            Answer::Stopped => {
                                let _ = framed.write_frame(&json!({
                                    "reply": "error", "code": "permission-denied",
                                    "message": "Stopped at Fulcrum's ask: the person stopped the Agent."
                                }));
                                return;
                            }
                            Answer::Fail {
                                message,
                                nothing_applied,
                            } => {
                                let code = if nothing_applied { "not-applied" } else { "io-error" };
                                let _ = framed.write_frame(&json!({"reply":"error","code":code,"message":message}));
                                return;
                            }
                            Answer::Password => {
                                let _ = framed.write_frame(&json!({
                                    "reply": "password", "act": "command: /usr/bin/true\nin: /",
                                    "account": "crowbar", "wrong": false
                                }));
                                if matches!(
                                    framed.read_frame_bytes_before(Instant::now() + Duration::from_secs(5)),
                                    Err(frames::FrameError::Closed)
                                ) {
                                    gone.lock().unwrap().push(request.clone());
                                }
                                return;
                            }
                        }
                    }
                });
            }
        });
        Self {
            path: path.to_path_buf(),
            requests,
            withdrawn,
        }
    }

    /// A stand-in that says yes to every act, answering with the action or
    /// command it was asked for and the thread Lever tagged it with.
    pub(crate) fn always_yes(path: &Path) -> Self {
        Self::spawn(path, |request| Answer::Yes(echo(request)))
    }

    pub(crate) fn requests(&self) -> Vec<Value> {
        self.requests.lock().unwrap().clone()
    }

    pub(crate) fn wait_for_requests(&self, count: usize) -> Vec<Value> {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let requests = self.requests();
            if requests.len() >= count {
                return requests;
            }
            assert!(
                Instant::now() < deadline,
                "the root helper was sent {} requests",
                requests.len()
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    pub(crate) fn wait_for_withdrawn(&self, count: usize) -> Vec<Value> {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let gone = self.withdrawn.lock().unwrap().clone();
            if gone.len() >= count {
                return gone;
            }
            assert!(Instant::now() < deadline, "Lever withdrew {} requests", gone.len());
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

/// What the stand-in answers yes with: `action` as "<thing>_<act>" (or
/// "command"), and the `thread` Lever tagged the request with.
pub(crate) fn echo(request: &Value) -> Value {
    let act = &request["act"];
    let action = match act["kind"].as_str() {
        Some("action") => format!(
            "{}_{}",
            act["thing"].as_str().unwrap_or(""),
            act["act"].as_str().unwrap_or("")
        ),
        Some("command") => "command".to_string(),
        _ => "batch".to_string(),
    };
    json!({ "action": action, "thread": request["thread_id"], "leak": "NONE" })
}

/// The act's result in a tool's text: the JSON after "Result: ".
pub(crate) fn result_of(text: &str) -> Value {
    let line = text
        .lines()
        .find_map(|line| line.strip_prefix("Result: "))
        .unwrap_or_else(|| panic!("no result in {text:?}"));
    serde_json::from_str(line).unwrap()
}
