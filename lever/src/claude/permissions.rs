use super::{CanUseToolRequest, HashMap, RunState, SubagentOwner, workflow};
use serde_json::Value;
use std::time::{Duration, Instant};

pub(super) struct Deferred {
    pub(super) request: CanUseToolRequest,
    workflows: Vec<u64>,
    expires: Instant,
}

impl Deferred {
    pub(super) fn timeout(&self) -> Duration {
        self.expires.saturating_duration_since(Instant::now())
    }
}

enum Target {
    Parent,
    Helper(String, Option<u64>),
    AwaitReader,
    Refuse,
}

pub(super) struct Owners<'a> {
    pub(super) thread: Option<&'a str>,
    pub(super) calls: &'a HashMap<String, String>,
    pub(super) tasks: &'a HashMap<String, SubagentOwner>,
    pub(super) workflows: &'a HashMap<String, workflow::Workflow>,
}

pub(super) enum Route {
    Show(CanUseToolRequest, Option<String>),
    Wait(Deferred),
    Refuse(CanUseToolRequest),
}

impl Owners<'_> {
    fn live_workflows(&self) -> impl Iterator<Item = u64> {
        self.workflows
            .keys()
            .filter_map(|id| self.tasks.get(id))
            .filter(|group| group.state == RunState::Working && Some(group.thread.as_str()) == self.thread)
            .map(|group| group.control_run)
    }

    fn resuming(&self, previous: &SubagentOwner, current: Option<&SubagentOwner>) -> bool {
        let Some(folder) = previous
            .parent
            .as_ref()
            .and_then(|id| self.tasks.get(id)?.workflow_folder.as_deref())
        else {
            return false;
        };
        self.workflows.iter().any(|(id, workflow)| {
            previous.parent.as_ref() != Some(id)
                && current.is_none_or(|owner| owner.parent.as_ref() == Some(id))
                && workflow.resumes(folder)
                && self.tasks.get(id).is_some_and(|group| {
                    group.state == RunState::Working && group.workflow_folder.as_deref() == Some(folder)
                })
        })
    }

    fn permission_target(&self, request: &CanUseToolRequest) -> Target {
        let call = request.tool_use_id.as_ref().and_then(|id| self.calls.get(id));
        let agent = request.agent_id.as_deref();
        let (id, owner) = if let Some(id) = call {
            let Some(owner) = self.tasks.get(id) else {
                return Target::Refuse;
            };
            if agent.is_some_and(|agent| agent != owner.native_task) {
                return Target::Refuse;
            }
            (id, owner)
        } else if let Some(agent) = agent {
            let matches = self.tasks.iter().filter(|(_, owner)| owner.native_task == agent);
            let mut live = matches.clone().filter(|(_, owner)| owner.state != RunState::Ended);
            let current = live.next();
            if live.next().is_some()
                || matches
                    .filter(|(_, owner)| owner.state == RunState::Ended)
                    .any(|(_, previous)| !self.resuming(previous, current.map(|(_, owner)| owner)))
            {
                return Target::Refuse;
            }
            let Some((id, owner)) = current else {
                return if workflow::is_reader_id(agent) && self.live_workflows().next().is_some() {
                    Target::AwaitReader
                } else {
                    Target::Parent
                };
            };
            if owner.parent.is_none() && id != agent {
                return Target::Refuse;
            }
            (id, owner)
        } else {
            return Target::Parent;
        };
        if owner.state != RunState::Working || owner.ambiguous || Some(owner.thread.as_str()) != self.thread {
            return Target::Refuse;
        }
        let group = if let Some(parent) = &owner.parent {
            let Some(group) = self
                .tasks
                .get(parent)
                .filter(|group| group.state == RunState::Working && group.thread == owner.thread)
            else {
                return Target::Refuse;
            };
            Some(group.control_run)
        } else {
            None
        };
        if owner.reported {
            Target::Helper(id.clone(), group)
        } else {
            Target::AwaitReader
        }
    }

    pub(super) fn route(&self, request: CanUseToolRequest, raw: &Value, waiting: usize) -> Route {
        match self.permission_target(&request) {
            Target::Parent => Route::Show(request, None),
            Target::Helper(id, _) => Route::Show(request, Some(id)),
            Target::AwaitReader if waiting < 32 && raw.to_string().len() <= 256 * 1024 => Route::Wait(Deferred {
                request,
                workflows: self.live_workflows().collect(),
                expires: Instant::now() + Duration::from_secs(2),
            }),
            Target::AwaitReader | Target::Refuse => Route::Refuse(request),
        }
    }

    pub(super) fn retry(&self, deferred: Deferred) -> Route {
        if deferred.timeout().is_zero() {
            return Route::Refuse(deferred.request);
        }
        match self.permission_target(&deferred.request) {
            Target::Helper(id, Some(run)) if deferred.workflows.contains(&run) => {
                Route::Show(deferred.request, Some(id))
            }
            Target::AwaitReader if self.live_workflows().any(|run| deferred.workflows.contains(&run)) => {
                Route::Wait(deferred)
            }
            _ => Route::Refuse(deferred.request),
        }
    }
}
