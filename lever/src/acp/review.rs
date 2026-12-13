use super::{AcpDialect, AcpTransport, PendingRpc};
use crate::harness::{HarnessEvent, ReviewSession};
use agent_client_protocol_schema::v1::{AGENT_METHOD_NAMES, ResumeSessionRequest, SessionId};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::net::UnixStream;
use std::task::Poll;
use std::thread::JoinHandle;

type Prepare = Box<dyn FnOnce(Option<String>, &UnixStream) -> Option<String> + Send>;

pub(crate) struct ReviewProbe {
    pub(crate) prompt: &'static str,
    pub(crate) answer: String,
    pub(crate) effort_id: &'static str,
    pub(crate) read_tool: &'static str,
}

#[derive(Default)]
struct ProbeState {
    session: Option<String>,
    selections: Option<Value>,
    answered: bool,
}

pub(crate) enum Step {
    Open,
    Model,
    Effort,
    Mode,
    Probe,
}

pub(super) struct CheckedSession {
    pub thread: String,
    pub turn: u64,
    pub session: String,
    pub selections: Value,
}

struct Check {
    turn: u64,
    wake: UnixStream,
    worker: JoinHandle<Option<String>>,
}

pub(crate) struct AcpReview {
    thread: String,
    pub(super) target: ReviewSession,
    agent: &'static str,
    version: &'static str,
    mode: &'static str,
    prepare: Option<Prepare>,
    check: Option<Check>,
    probe: Option<ReviewProbe>,
    state: ProbeState,
    reads: HashSet<String>,
}

pub(super) fn failed(thread: &str, turn: u64) -> HarnessEvent {
    HarnessEvent::SessionFailed {
        thread_id: thread.to_owned(),
        turn,
        message: "The harness could not verify the folder, Model, effort and read-only review permissions.".into(),
        no_models: false,
    }
}

impl Drop for AcpReview {
    fn drop(&mut self) {
        if let Some(check) = self.check.take() {
            drop(check.wake);
            let _ = check.worker.join();
        }
    }
}

impl AcpReview {
    pub(crate) fn new(
        thread: String,
        target: ReviewSession,
        agent: &'static str,
        version: &'static str,
        mode: &'static str,
        prepare: Prepare,
    ) -> Box<Self> {
        Box::new(Self {
            thread,
            target,
            agent,
            version,
            mode,
            prepare: Some(prepare),
            check: None,
            probe: None,
            state: ProbeState::default(),
            reads: HashSet::new(),
        })
    }

    pub(crate) fn probe(&mut self, probe: ReviewProbe) {
        self.probe = Some(probe);
    }

    pub(super) fn accept_read(&mut self, dialect: &dyn AcpDialect, update: &Value) -> bool {
        let Some(id) = update["toolCallId"].as_str().filter(|id| !id.is_empty()) else {
            return false;
        };
        if !dialect.review_read(update) {
            return false;
        }
        let read = self.probe.as_ref().map_or("read", |probe| probe.read_tool);
        let allowed = if update["sessionUpdate"] == "tool_call" {
            update["kind"] == "read" && update["name"] == read && self.reads.insert(id.to_owned())
        } else {
            self.reads.contains(id)
                && (update["kind"].is_null() || update["kind"] == "read")
                && (update["name"].is_null() || update["name"] == read)
        };
        if matches!(update["status"].as_str(), Some("completed" | "failed")) {
            self.reads.remove(id);
        }
        allowed
    }

    pub(super) fn supported(&self, init: &Value) -> bool {
        init["agentInfo"]["name"] == self.agent
            && init["agentInfo"]["version"] == self.version
            && init["agentCapabilities"]["sessionCapabilities"]["resume"].is_object()
    }

    pub(super) fn fd(&self) -> Option<RawFd> {
        Some(self.check.as_ref()?.wake.as_raw_fd())
    }

    pub(super) fn begin(
        &mut self,
        thread: &str,
        turn: u64,
        cwd: &str,
        existing: Option<&str>,
        transport: &mut AcpTransport,
        pending: &mut std::collections::HashMap<i64, PendingRpc>,
    ) -> bool {
        if thread != self.thread || cwd != self.target.cwd || existing == Some("") || (turn > 1 && existing.is_none()) {
            return false;
        }
        if self.probe.is_some() {
            let id = if let Some(session) = existing {
                self.state.session = Some(session.to_owned());
                let request = ResumeSessionRequest::new(SessionId::new(session.to_owned()), cwd);
                transport.send_request(AGENT_METHOD_NAMES.session_resume, &request)
            } else {
                transport.send_request(
                    AGENT_METHOD_NAMES.session_new,
                    &agent_client_protocol_schema::v1::NewSessionRequest::new(cwd),
                )
            };
            pending.insert(
                id,
                PendingRpc::CheckReview {
                    thread_id: thread.into(),
                    turn,
                    step: Step::Open,
                },
            );
            let _ = transport.process.on_writable();
            return true;
        }
        self.start_check(turn, existing.map(str::to_owned))
    }

    fn start_check(&mut self, turn: u64, existing: Option<String>) -> bool {
        let (Some(prepare), Ok((wake, cancel))) = (self.prepare.take(), UnixStream::pair()) else {
            return false;
        };
        let Ok(worker) = std::thread::Builder::new()
            .name("review-session".into())
            .spawn(move || prepare(existing, &cancel))
        else {
            return false;
        };
        self.check = Some(Check { turn, wake, worker });
        true
    }

    pub(super) fn selections(&self, result: &Value) -> bool {
        let Some(options) = result["configOptions"].as_array() else {
            return false;
        };
        let required = [
            ("model", "model", self.target.model.as_str()),
            (
                self.probe.as_ref().map_or("effort", |p| p.effort_id),
                "thought_level",
                self.target.effort.as_str(),
            ),
            ("mode", "mode", self.mode),
        ];
        options.len() == required.len()
            && required.iter().all(|&(id, category, expected)| {
                options.iter().any(|o| {
                    o["id"] == id
                        && o["category"] == category
                        && o["type"] == "select"
                        && o["currentValue"] == expected
                        && o["options"]
                            .as_array()
                            .is_some_and(|choices| choices.iter().filter(|item| item["value"] == expected).count() == 1)
                })
            })
    }

    pub(super) fn check_update(&mut self, params: &Value) -> bool {
        let Some(probe) = &self.probe else { return false };
        if self.state.session.as_deref().is_none_or(|s| params["sessionId"] != s) {
            return false;
        }
        let update = &params["update"];
        match update["sessionUpdate"].as_str() {
            Some("usage_update" | "session_info_update") => true,
            Some("config_option_update") => self.state.selections.is_none() || self.selections(update),
            Some("agent_message_chunk")
                if self.state.selections.is_some()
                    && !self.state.answered
                    && update["content"]["type"] == "text"
                    && update["content"]["text"] == probe.answer =>
            {
                self.state.answered = true;
                true
            }
            _ => false,
        }
    }

    pub(super) fn advance(
        &mut self,
        turn: u64,
        step: Step,
        result: Value,
        transport: &mut AcpTransport,
        pending: &mut std::collections::HashMap<i64, PendingRpc>,
    ) -> Option<()> {
        let probe = self.probe.as_ref()?;
        if matches!(step, Step::Open) {
            let session = result["sessionId"].as_str()?;
            if session.is_empty() || self.state.session.as_deref().is_some_and(|s| s != session) {
                return None;
            }
            self.state.session = Some(session.into());
        }
        let session = self.state.session.as_deref()?;
        let mut select = |name: &str, value: &str| {
            transport.send_request(
                AGENT_METHOD_NAMES.session_set_config_option,
                &json!({
                    "sessionId":session, "configId":name, "value":value
                }),
            )
        };
        let (id, next) = match step {
            Step::Open => (select("model", &self.target.model), Step::Model),
            Step::Model => (select(probe.effort_id, &self.target.effort), Step::Effort),
            Step::Effort => (select("mode", self.mode), Step::Mode),
            Step::Mode if self.selections(&result) => {
                self.state.selections = Some(result);
                let id = transport.send_request(
                    AGENT_METHOD_NAMES.session_prompt,
                    &json!({
                        "sessionId":session, "prompt":[{"type":"text","text":probe.prompt}]
                    }),
                );
                (id, Step::Probe)
            }
            Step::Probe if result["stopReason"] == "end_turn" && self.state.answered => {
                return self.start_check(turn, Some(session.to_owned())).then_some(());
            }
            _ => return None,
        };
        pending.insert(
            id,
            PendingRpc::CheckReview {
                thread_id: self.thread.clone(),
                turn,
                step: next,
            },
        );
        let _ = transport.process.on_writable();
        Some(())
    }

    pub(super) fn poll(
        &mut self,
        transport: &mut AcpTransport,
        pending: &mut std::collections::HashMap<i64, PendingRpc>,
        events: &mut Vec<HarnessEvent>,
    ) -> Poll<Option<CheckedSession>> {
        let Some(check) = &self.check else {
            return Poll::Ready(None);
        };
        if !check.worker.is_finished() {
            return Poll::Pending;
        }
        let Some(Check { turn, worker, .. }) = self.check.take() else {
            return Poll::Pending;
        };
        let thread_id = self.thread.clone();
        let Ok(Some(session_id)) = worker.join() else {
            events.push(failed(&thread_id, turn));
            return Poll::Pending;
        };
        if let Some(selections) = self.state.selections.take() {
            return Poll::Ready(Some(CheckedSession {
                thread: thread_id,
                turn,
                session: session_id,
                selections,
            }));
        }
        let req = ResumeSessionRequest::new(SessionId::new(session_id.clone()), &self.target.cwd);
        let id = transport.send_request(AGENT_METHOD_NAMES.session_resume, &req);
        pending.insert(
            id,
            PendingRpc::ResumeReview {
                thread_id,
                turn,
                session_id,
            },
        );
        let _ = transport.process.on_writable();
        Poll::Ready(None)
    }
}
