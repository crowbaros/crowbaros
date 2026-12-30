// SPDX-License-Identifier: MIT
use crate::agent::{AgentController, AgentState};
use crate::agent_workspaces::{self, MenuEntry, WindowAction};
use crate::compositor::{AGENT_WORKSPACE, Client, Request, Snapshot};
use crowbar_protocol::lever::{GoalTask, TaskSummary, WorkspaceAction};

#[derive(Clone, Debug, Hash, PartialEq, Eq)]
pub(super) struct Assignment {
    front: String,
    pub(super) parent: String,
    task: String,
    group: String,
    pub(super) turn: u64,
    child_turn: u64,
    pub(super) child: String,
}

impl Assignment {
    pub(super) fn current(state: &AgentState, parent: &str, task: &TaskSummary) -> Option<Self> {
        if !state.connected() || state.is_busy() || state.list_view() {
            return None;
        }
        let link = task.child.as_ref()?;
        let child = &link.thread;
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
            group: task.group.clone(),
            turn: task.turn,
            child_turn: link.turn,
            child: child.clone(),
        })
    }

    pub(super) fn matches(&self, controller: &AgentController) -> bool {
        let state = controller.state();
        let beside = controller.parent_state();
        let Some(parent) = std::iter::once(state)
            .chain(beside.as_deref())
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

    pub(super) fn window<'a>(&self, snapshot: &'a Snapshot, id: &str) -> Option<&'a Client> {
        if !available(snapshot) {
            return None;
        }
        snapshot.clients.iter().find(|client| {
            client.address == id
                && client.thread.as_ref() == Some(&self.child)
                && client.workspace.id == AGENT_WORKSPACE
        })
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
    pub(super) fn for_goal(state: &AgentState, task: &GoalTask, snapshot: &Snapshot) -> Option<Self> {
        let parent = state.thread().filter(|thread| *thread == task.thread)?;
        let current = state
            .tasks()
            .find(|t| t.id == task.id && t.group == task.group && t.turn == task.turn && t.child == task.child)?;
        let assignment = Assignment::current(state, parent, current)?;
        let action = if snapshot.visiting.as_ref() == Some(&assignment.child) {
            Action::Return
        } else {
            Action::Visit(assignment.windows(snapshot)?.first()?.window.clone())
        };
        let choice = Self {
            assignment,
            action,
            home: snapshot.workspace,
            visiting: snapshot.visiting.clone(),
        };
        choice.requests(snapshot)?;
        Some(choice)
    }

    pub(super) fn requests(&self, snapshot: &Snapshot) -> Option<Vec<Request>> {
        if !available(snapshot) || snapshot.workspace != self.home || snapshot.visiting != self.visiting {
            return None;
        }
        let child = self.assignment.child.as_str();
        let visiting = snapshot.visiting.as_deref() == Some(child);
        let owns = |window: &str| self.assignment.window(snapshot, window).is_some();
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
