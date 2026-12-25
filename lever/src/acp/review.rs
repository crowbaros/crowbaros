use super::{AcpDialect, AcpTransport, PendingRpc};
use crate::harness::{Failure, HarnessEvent, LimitedSession, task_failure};
use agent_client_protocol_schema::v1::{AGENT_METHOD_NAMES, McpServer, ResumeSessionRequest, SessionId};
use crowbar_protocol::lever::FailureCause;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::Arc;
use std::task::Poll;
use std::thread::JoinHandle;

type Prepare = Box<dyn FnOnce(Option<String>, &UnixStream) -> Option<String> + Send>;

type Recorded = Arc<dyn Fn(&str, &UnixStream) -> bool + Send + Sync>;

pub(crate) struct LimitedProbe {
    pub(crate) prompt: String,
    pub(crate) workspace: fn(&Path) -> bool,
    pub(crate) recorded: Recorded,
    pub(crate) effort_id: &'static str,
    pub(crate) read_tool: &'static str,
}

#[derive(Default)]
struct ProbeState {
    pending_turn: Option<u64>,
    session: Option<String>,
    selections: Option<Value>,
    cancel_sent: bool,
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

enum Next {
    Open(Option<String>),
    Cancel(String),
    Prepared(String),
}

struct Check {
    turn: u64,
    wake: UnixStream,
    worker: JoinHandle<Option<Next>>,
    failure: &'static str,
}

pub(crate) struct AcpLimited {
    thread: String,
    pub(super) target: LimitedSession,
    agent: &'static str,
    min_version: (u64, u64, u64),
    mode: &'static str,
    prepare: Option<Prepare>,
    check: Option<Check>,
    probe: Option<LimitedProbe>,
    state: ProbeState,
    tools: HashMap<String, String>,
    servers: Vec<McpServer>,
}

pub(super) fn failed(thread: &str, turn: u64) -> HarnessEvent {
    failed_for(thread, turn, task_failure::TOOLS)
}

/// A request of the check that the harness refused. Only a provider it could
/// not reach may pass by itself.
pub(super) fn rejected(thread: &str, turn: u64, cause: Option<FailureCause>) -> HarnessEvent {
    HarnessEvent::SessionFailed {
        thread_id: thread.to_owned(),
        turn,
        failure: Failure::new(
            task_failure::TOOLS,
            cause.filter(|cause| *cause == FailureCause::Unreachable),
        ),
        no_models: false,
    }
}

fn failed_for(thread: &str, turn: u64, reason: &'static str) -> HarnessEvent {
    HarnessEvent::SessionFailed {
        thread_id: thread.to_owned(),
        turn,
        failure: reason.into(),
        no_models: false,
    }
}

impl Drop for AcpLimited {
    fn drop(&mut self) {
        if let Some(check) = self.check.take() {
            drop(check.wake);
            if self.probe.is_none() {
                let _ = check.worker.join();
            }
        }
    }
}

impl AcpLimited {
    pub(crate) fn new(
        thread: String,
        target: LimitedSession,
        agent: &'static str,
        min_version: (u64, u64, u64),
        mode: &'static str,
        prepare: Prepare,
    ) -> Box<Self> {
        Box::new(Self {
            thread,
            target,
            agent,
            min_version,
            mode,
            prepare: Some(prepare),
            check: None,
            probe: None,
            state: ProbeState::default(),
            tools: HashMap::new(),
            servers: Vec::new(),
        })
    }

    pub(crate) fn probe(&mut self, probe: LimitedProbe) {
        self.probe = Some(probe);
    }

    pub(super) fn probes_session(&self) -> bool {
        self.probe.is_some()
    }

    pub(super) fn awaiting_prompt(&self) -> Option<(&str, u64)> {
        Some((&self.thread, self.state.pending_turn?))
    }

    pub(super) fn prompt_sent(&mut self) {
        self.state.pending_turn = None;
    }

    pub(super) fn accept_tool(&mut self, dialect: &dyn AcpDialect, update: &Value) -> bool {
        let Some(id) = update["toolCallId"].as_str().filter(|id| !id.is_empty()) else {
            return false;
        };
        let start = update["sessionUpdate"] == "tool_call";
        let Some(name) = (if start {
            update["name"].as_str()
        } else {
            self.tools.get(id).map(String::as_str)
        }) else {
            return false;
        };
        if !dialect.limited_tool(update, name) {
            return false;
        }
        let read = self.probe.as_ref().map_or("read", |probe| probe.read_tool);
        let kind = if name == read {
            "read"
        } else if self.target.collaborate
            && crate::mcp::DISCUSSION_TOOLS
                .iter()
                .any(|tool| crowbar_protocol::lever::prefixed_tool_name(tool) == name)
        {
            "other"
        } else {
            return false;
        };
        let allowed = if start {
            update["kind"] == kind && self.tools.insert(id.into(), name.into()).is_none()
        } else {
            (update["kind"].is_null() || update["kind"] == kind) && (update["name"].is_null() || update["name"] == name)
        };
        if matches!(update["status"].as_str(), Some("completed" | "failed")) {
            self.tools.remove(id);
        }
        allowed
    }

    pub(super) fn supported(&self, init: &Value) -> bool {
        init["agentInfo"]["name"] == self.agent
            && init["agentInfo"]["version"]
                .as_str()
                .and_then(crate::version::parse_semver)
                .is_some_and(|version| version >= self.min_version)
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
        servers: Vec<McpServer>,
    ) -> bool {
        if thread != self.thread || cwd != self.target.cwd || existing == Some("") || (turn > 1 && existing.is_none()) {
            return false;
        }
        let existing = existing.map(str::to_owned);
        self.servers = servers;
        if let Some(probe) = &self.probe {
            self.state.pending_turn = Some(turn);
            let workspace = probe.workspace;
            let cwd = self.target.cwd.clone();
            self.start_check(turn, task_failure::CUSTOMIZED, move |_| {
                workspace(Path::new(&cwd)).then_some(Next::Open(existing))
            })
        } else {
            self.prepare_session(turn, existing)
        }
    }

    fn open(
        &mut self,
        turn: u64,
        existing: Option<String>,
        transport: &mut AcpTransport,
        pending: &mut std::collections::HashMap<i64, PendingRpc>,
    ) {
        let cwd = &self.target.cwd;
        self.state.session = existing;
        let id = if let Some(session) = &self.state.session {
            let request = ResumeSessionRequest::new(SessionId::new(session.clone()), cwd);
            transport.send_request(AGENT_METHOD_NAMES.session_resume, &request)
        } else {
            transport.send_request(
                AGENT_METHOD_NAMES.session_new,
                &agent_client_protocol_schema::v1::NewSessionRequest::new(cwd),
            )
        };
        pending.insert(
            id,
            PendingRpc::CheckLimited {
                thread_id: self.thread.clone(),
                turn,
                step: Step::Open,
            },
        );
    }

    fn prepare_session(&mut self, turn: u64, existing: Option<String>) -> bool {
        let Some(prepare) = self.prepare.take() else {
            return false;
        };
        let failure = if self.probe.is_some() {
            task_failure::RECORD
        } else {
            task_failure::TOOLS
        };
        self.start_check(turn, failure, move |cancel| {
            prepare(existing, cancel).map(Next::Prepared)
        })
    }

    fn start_check(
        &mut self,
        turn: u64,
        failure: &'static str,
        run: impl FnOnce(&UnixStream) -> Option<Next> + Send + 'static,
    ) -> bool {
        let Ok((wake, cancel)) = UnixStream::pair() else {
            return false;
        };
        let Ok(worker) = std::thread::Builder::new()
            .name("review-session".into())
            .spawn(move || run(&cancel))
        else {
            return false;
        };
        self.check = Some(Check {
            turn,
            wake,
            worker,
            failure,
        });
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

    pub(super) fn keeps_selections(&self, update: &Value) -> bool {
        update["sessionUpdate"] == "config_option_update" && self.selections(update)
    }

    pub(super) fn check_update(&self, params: &Value) -> bool {
        if self.probe.is_none() || self.state.session.as_deref().is_none_or(|s| params["sessionId"] != s) {
            return false;
        }
        let update = &params["update"];
        match update["sessionUpdate"].as_str() {
            Some("usage_update" | "session_info_update") => true,
            Some("config_option_update") => {
                (self.state.selections.is_none() && !self.state.cancel_sent) || self.selections(update)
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
                let recorded = probe.recorded.clone();
                let session = session.to_owned();
                if !self.start_check(turn, task_failure::RECORD, move |cancel| {
                    recorded(&session, cancel).then_some(Next::Cancel(session))
                }) {
                    return None;
                }
                (id, Step::Probe)
            }
            Step::Probe if result["stopReason"] == "cancelled" && self.state.cancel_sent => {
                return self.prepare_session(turn, Some(session.to_owned())).then_some(());
            }
            _ => return None,
        };
        pending.insert(
            id,
            PendingRpc::CheckLimited {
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
        let Some(Check {
            turn, worker, failure, ..
        }) = self.check.take()
        else {
            return Poll::Pending;
        };
        let thread_id = self.thread.clone();
        let Ok(Some(next)) = worker.join() else {
            events.push(failed_for(&thread_id, turn, failure));
            return Poll::Pending;
        };
        match next {
            Next::Open(existing) => self.open(turn, existing, transport, pending),
            Next::Cancel(session) => {
                self.state.cancel_sent = true;
                let cancel = super::CancelNotification::new(SessionId::new(session));
                transport.send_notification(AGENT_METHOD_NAMES.session_cancel, &cancel);
            }
            Next::Prepared(session_id) => {
                if let Some(selections) = self.state.selections.take() {
                    return Poll::Ready(Some(CheckedSession {
                        thread: thread_id,
                        turn,
                        session: session_id,
                        selections,
                    }));
                }
                let req = ResumeSessionRequest::new(SessionId::new(session_id.clone()), &self.target.cwd)
                    .mcp_servers(std::mem::take(&mut self.servers));
                let id = transport.send_request(AGENT_METHOD_NAMES.session_resume, &req);
                pending.insert(
                    id,
                    PendingRpc::ResumeLimited {
                        thread_id,
                        turn,
                        session_id,
                    },
                );
            }
        }
        let _ = transport.process.on_writable();
        Poll::Ready(None)
    }
}
