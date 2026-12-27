// SPDX-License-Identifier: MIT
use super::{AgentSurface, WorkspaceTarget};
use crate::agent::{AgentRenderSnapshot, AgentState};
use crate::agent_workspaces::{self, MenuEntry, WindowAction};
use crate::channel::Receiver;
use crate::compositor::{AGENT_WORKSPACE, Request, Snapshot, WorkspaceOutcome};
use crowbar_protocol::lever::{TaskSummary, WorkspaceAction};
use gpui::{Context, Task};
use std::time::Duration;

#[derive(Clone, Debug, Hash, PartialEq, Eq)]
pub(super) struct Assignment {
    front: String,
    parent: String,
    task: String,
    pub(super) child: String,
}

impl Assignment {
    pub(super) fn current(state: &AgentState, parent: &str, task: &TaskSummary) -> Option<Self> {
        if !state.connected() || state.is_busy() || state.list_view() {
            return None;
        }
        let child = &task.child.as_ref()?.thread;
        let open = |id: &str| {
            state
                .threads()
                .iter()
                .find(|row| row.thread == id && !row.archived && row.closing.is_none())
        };
        open(parent)?;
        let row = open(child)?;
        if !task.matches_workspace_owner(parent, child, row.parent.as_deref()?) {
            return None;
        }
        Some(Self {
            front: state.thread()?.into(),
            parent: parent.into(),
            task: task.id.clone(),
            child: child.clone(),
        })
    }

    pub(super) fn matches(&self, controller: &AgentRenderSnapshot) -> bool {
        let state = &controller.state;
        let Some(parent) = std::iter::once(state)
            .chain(controller.parent_state.as_deref())
            .find(|state| state.thread() == Some(self.parent.as_str()))
        else {
            return false;
        };
        parent
            .tasks()
            .find(|task| task.id == self.task)
            .and_then(|task| Self::current(state, &self.parent, task))
            .as_ref()
            == Some(self)
    }

    pub(super) fn windows(&self, snapshot: &Snapshot) -> Option<Vec<MenuEntry>> {
        if !available(snapshot) {
            return None;
        }
        let mut entries = agent_workspaces::window_entries(snapshot, &self.child, crate::agent::types::human_app_name);
        entries.retain(|entry| entry.action == WindowAction::BringHere);
        entries.sort_unstable_by(|a, b| (a.minimized, &a.window).cmp(&(b.minimized, &b.window)));
        Some(entries)
    }
}

fn available(snapshot: &Snapshot) -> bool {
    snapshot.connected && !snapshot.locked && (1..=9).contains(&snapshot.workspace)
}

#[derive(Clone, Hash, PartialEq, Eq)]
pub(super) enum Action {
    Visit(String),
    Return,
    Bring(String),
}

#[derive(Clone, Hash, PartialEq, Eq)]
pub(super) struct Choice {
    pub(super) assignment: Assignment,
    pub(super) action: Action,
    pub(super) home: i32,
    pub(super) visiting: Option<String>,
}

impl Choice {
    pub(super) fn requests(&self, snapshot: &Snapshot) -> Option<Vec<Request>> {
        if !available(snapshot) || snapshot.workspace != self.home || snapshot.visiting != self.visiting {
            return None;
        }
        let child = self.assignment.child.as_str();
        let visiting = snapshot.visiting.as_deref() == Some(child);
        let owns = |window: &str| {
            snapshot.clients.iter().any(|client| {
                client.address == window
                    && client.thread.as_deref() == Some(child)
                    && client.workspace.id == AGENT_WORKSPACE
            })
        };
        match &self.action {
            Action::Return if visiting => Some(vec![Request::arrange(WorkspaceAction::Return, child, None, snapshot)]),
            Action::Visit(window) if !visiting && owns(window) => Some(vec![Request::arrange(
                WorkspaceAction::Visit,
                child,
                Some(window.clone()),
                snapshot,
            )]),
            Action::Bring(window) if owns(window) => Some(agent_workspaces::bring_here(window.clone(), snapshot)),
            _ => None,
        }
    }
}

#[derive(Default)]
pub(super) struct Feedback {
    pub(super) notice: Option<&'static str>,
    waiting: Option<Task<()>>,
}

impl AgentSurface {
    pub(super) fn switch_workspace(&mut self, thread: String, target: WorkspaceTarget, cx: &mut Context<Self>) {
        let m = self.model.read(cx);
        let (action, request) = match target {
            WorkspaceTarget::Agent => (WorkspaceAction::Visit, Request::Show { thread }),
            WorkspaceTarget::Personal(_) => {
                let Some(visited) = m.snapshot.visiting.as_deref() else {
                    return self.workspace_result(None, cx);
                };
                (
                    WorkspaceAction::Return,
                    Request::arrange(WorkspaceAction::Return, visited, None, &m.snapshot),
                )
            }
        };
        let reply = m.compositor.agent_workspace_requests(vec![request]);
        self.workspace_result(Some((action, reply)), cx);
    }

    pub(super) fn use_task_workspace(&mut self, choice: &Choice, cx: &mut Context<Self>) {
        let m = self.model.read(cx);
        if choice.requests(&m.snapshot).is_none() || !choice.assignment.matches(&m.agent.render_snapshot()) {
            return self.workspace_result(None, cx);
        }
        let action = match choice.action {
            Action::Visit(_) => WorkspaceAction::Visit,
            Action::Return => WorkspaceAction::Return,
            Action::Bring(_) => WorkspaceAction::BringHere,
        };
        let choice = choice.clone();
        let reply = m
            .compositor
            .checked_workspace_requests(move |snapshot| choice.requests(snapshot));
        self.workspace_result(Some((action, reply)), cx);
    }

    pub(super) fn workspace_result(
        &mut self,
        pending: Option<(WorkspaceAction, Receiver<WorkspaceOutcome>)>,
        cx: &mut Context<Self>,
    ) {
        const CHANGED: &str = "The window or workspace changed. Check the task and try again.";
        if self.workspace_feedback.notice.take().is_some() {
            cx.notify();
        }
        self.workspace_feedback.waiting = Some(cx.spawn(async move |this, cx| {
            let message = match pending {
                None => CHANGED,
                Some((action, reply)) => match reply.recv().await {
                    Ok(WorkspaceOutcome::Applied) => return,
                    Ok(WorkspaceOutcome::Changed) => CHANGED,
                    Ok(WorkspaceOutcome::Unavailable) | Err(_) => "The desktop is unavailable. Try again.",
                    Ok(WorkspaceOutcome::Failed) => match action {
                        WorkspaceAction::Visit => "Couldn’t visit that workspace. Check the window and try again.",
                        WorkspaceAction::Return => "Couldn’t return to your workspace. Try again.",
                        WorkspaceAction::BringHere => "Couldn’t bring that window here. Check the task and try again.",
                    },
                },
            };
            let _ = this.update(cx, |this, cx| {
                this.workspace_feedback.notice = Some(message);
                cx.notify();
            });
            cx.background_executor().timer(Duration::from_secs(5)).await;
            let _ = this.update(cx, |this, cx| {
                this.workspace_feedback.notice = None;
                cx.notify();
            });
        }));
    }
}
