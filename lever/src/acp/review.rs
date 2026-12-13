use super::{AcpDialect, AcpTransport, PendingRpc};
use crate::harness::{HarnessEvent, ReviewSession};
use agent_client_protocol_schema::v1::{AGENT_METHOD_NAMES, ResumeSessionRequest, SessionId};
use serde_json::Value;
use std::collections::HashSet;
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::net::UnixStream;
use std::thread::JoinHandle;

type Prepare = Box<dyn FnOnce(Option<String>, &UnixStream) -> Option<String> + Send>;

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
            reads: HashSet::new(),
        })
    }

    pub(super) fn accept_read(&mut self, dialect: &dyn AcpDialect, update: &Value) -> bool {
        let Some(id) = update["toolCallId"].as_str().filter(|id| !id.is_empty()) else {
            return false;
        };
        if !dialect.review_read(update) {
            return false;
        }
        let allowed = if update["sessionUpdate"] == "tool_call" {
            update["kind"] == "read" && update["name"] == "read" && self.reads.insert(id.to_owned())
        } else {
            self.reads.contains(id)
                && (update["kind"].is_null() || update["kind"] == "read")
                && (update["name"].is_null() || update["name"] == "read")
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

    pub(super) fn begin(&mut self, thread: &str, turn: u64, cwd: &str, existing: Option<&str>) -> bool {
        if thread != self.thread || cwd != self.target.cwd || existing == Some("") || (turn > 1 && existing.is_none()) {
            return false;
        }
        let (Some(prepare), Ok((wake, cancel))) = (self.prepare.take(), UnixStream::pair()) else {
            return false;
        };
        let existing = existing.map(str::to_owned);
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
            ("effort", "thought_level", self.target.effort.as_str()),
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

    pub(super) fn poll(
        &mut self,
        transport: &mut AcpTransport,
        pending: &mut std::collections::HashMap<i64, PendingRpc>,
        events: &mut Vec<HarnessEvent>,
    ) -> bool {
        let Some(check) = &self.check else { return true };
        if !check.worker.is_finished() {
            return false;
        }
        let Some(Check { turn, worker, .. }) = self.check.take() else {
            return false;
        };
        let thread_id = self.thread.clone();
        let Ok(Some(session_id)) = worker.join() else {
            events.push(failed(&thread_id, turn));
            return false;
        };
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
        true
    }
}
