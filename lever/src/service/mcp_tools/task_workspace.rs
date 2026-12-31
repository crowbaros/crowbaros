// SPDX-License-Identifier: MIT
use super::super::{ActionInvocationRequest, decode::MainCaller, fulcrum_link::ThreadDisplay};
use super::{Card, ErrorCode, Log, RequestOutcome, Service, caller, error_outcome};
use crate::actions::ActionTool;
use crate::fulcrum::DesktopContext;
use crowbar_protocol::lever::{WorkspaceAction as Action, WorkspaceExpectation, action_tool_name};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Selection {
    action: Action,
    task: String,
    window: Option<String>,
    workspace: i32,
}

#[derive(PartialEq, Eq)]
struct Scope {
    target: WorkspaceExpectation,
    mode: String,
    socket: ThreadDisplay,
}

pub(super) struct Reviewed {
    caller: MainCaller,
    scope: Scope,
}

struct Plan {
    thing: &'static str,
    act: &'static str,
    arguments: Value,
}

impl Selection {
    pub(super) fn parse(args: Value) -> Option<Self> {
        let selection: Self = serde_json::from_value(args).ok()?;
        let valid_window = match selection.window.as_deref() {
            None => selection.action == Action::Return,
            Some(id) => {
                id.len() <= 18
                    && super::super::coords::is_valid_window_id(id)
                    && !id.bytes().any(|byte| byte.is_ascii_uppercase())
            }
        };
        (!selection.task.is_empty()
            && selection.task.len() <= 128
            && (1..=9).contains(&selection.workspace)
            && valid_window)
            .then_some(selection)
    }

    pub(super) fn card(&self) -> Card {
        let detail = match &self.window {
            Some(window) if self.action != Action::Return => format!(
                "Task {} · Window {window}\nThe window stays with the child. This grants no share.",
                self.task
            ),
            _ => format!("Task {}\nEnd this visit and show your workspace.", self.task),
        };
        Card {
            title: crate::mcp::workspace_approval_title(self.action, self.workspace),
            detail,
            replaces: Vec::new(),
            elsewhere: None,
            system_copy: None,
        }
    }

    fn resolve(&self, desktop: &DesktopContext) -> Option<(WorkspaceExpectation, Plan)> {
        if desktop.locked || desktop.workspace != self.workspace || desktop.displays.is_empty() {
            return None;
        }
        let window = self
            .window
            .as_deref()
            .and_then(|id| desktop.windows.iter().find(|w| w.id == id));
        let visiting = desktop.visiting.as_deref();
        let owner = if self.action == Action::Return {
            let visited = visiting?;
            if window.is_some_and(|w| w.thread.as_deref() != Some(visited) || !w.in_agent_workspace()) {
                return None;
            }
            visited
        } else {
            window.filter(|w| w.in_agent_workspace())?.thread.as_deref()?
        };
        if owner.is_empty() || self.action == Action::Visit && visiting == Some(owner) {
            return None;
        }
        let expected = WorkspaceExpectation {
            thread: owner.into(),
            workspace: self.workspace.try_into().ok()?,
            visiting: desktop.visiting.clone(),
        };
        let (thing, act, arguments) = match self.action {
            Action::Visit => ("windows", "focus", json!({"window": self.window, "expected": expected})),
            Action::Return => (
                "workspaces",
                "show",
                json!({"workspace": self.workspace, "expected": expected}),
            ),
            Action::BringHere => (
                "windows",
                "move",
                json!({"window": self.window, "workspace": self.workspace, "expected": expected}),
            ),
        };
        Some((expected, Plan { thing, act, arguments }))
    }
}

const UNAVAILABLE: &str =
    "The child or window is unavailable or the workspace changed. Check desktop_context and the current task.";
const NO_DESKTOP: &str = "The desktop is unavailable. Check desktop_context before trying again.";

fn refused(message: &str) -> RequestOutcome {
    error_outcome(ErrorCode::Refused, message)
}

impl Service {
    fn workspace_action(&self, thing: &str, act: &str) -> Option<ActionTool> {
        self.actions
            .get(&action_tool_name(thing, act))
            .filter(|a| a.thing == thing && a.act == act && a.mutates && !a.needs_root && !a.prepared)
            .cloned()
    }

    fn assigned_child(&self, parent: &str, task: &str, owner: &str) -> bool {
        let record = self.recorded();
        let Ok(Some((source, summary))) = record.task_for_child(owner) else {
            return false;
        };
        source == parent
            && summary.id == task
            && record.delegate_available(parent, owner)
            && matches!(record.task_parent(owner), Ok(Some(link)) if summary.matches_workspace_owner(parent, owner, &link))
    }

    fn workspace_plan(
        &mut self,
        thread: &str,
        caller: &MainCaller,
        selection: &Selection,
        reviewed: bool,
        log: &mut Log,
    ) -> Result<(Scope, Plan), RequestOutcome> {
        let mode = caller.action_mode(self, thread).ok_or_else(|| refused(caller::STALE))?;
        let (socket, desktop) = self
            .desktop_for_thread_action(thread, reviewed, log)
            .ok_or_else(|| refused(NO_DESKTOP))?;
        if caller.action_mode(self, thread).as_ref() != Some(&mode) {
            return Err(refused(
                "The live main session or its access changed. Check the workspace again from a new turn.",
            ));
        }
        let (target, plan) = selection.resolve(&desktop).ok_or_else(|| refused(UNAVAILABLE))?;
        if !self.assigned_child(thread, &selection.task, &target.thread) {
            return Err(refused(UNAVAILABLE));
        }
        Ok((Scope { target, mode, socket }, plan))
    }

    pub(super) fn review_workspace(
        &mut self,
        thread: &str,
        caller: &MainCaller,
        selection: &Selection,
        log: &mut Log,
    ) -> Result<Box<Reviewed>, RequestOutcome> {
        let (scope, _) = self.workspace_plan(thread, caller, selection, false, log)?;
        Ok(Box::new(Reviewed {
            caller: caller.clone(),
            scope,
        }))
    }

    pub(super) fn task_workspace(
        &mut self,
        peer_id: u64,
        thread: &str,
        caller: &MainCaller,
        selection: &Selection,
        reviewed: Option<&Reviewed>,
        log: &mut Log,
    ) -> RequestOutcome {
        let caller = reviewed.map_or(caller, |review| &review.caller);
        self.refresh_actions();
        let (scope, plan) = match self.workspace_plan(thread, caller, selection, reviewed.is_some(), log) {
            Ok(checked) => checked,
            Err(error) => return error,
        };
        if reviewed.is_some_and(|review| review.scope != scope) {
            return refused(UNAVAILABLE);
        }
        let Some(bin) = self.actions.binary().map(std::path::Path::to_path_buf) else {
            return refused(NO_DESKTOP);
        };
        let Some(action) = self.workspace_action(plan.thing, plan.act) else {
            return refused(NO_DESKTOP);
        };
        let Ok(cgroup_dir) = self.helper_group(thread) else {
            return refused(UNAVAILABLE);
        };
        self.pending_actions.spawn(ActionInvocationRequest {
            target: crate::service::action_worker::ActionTarget::Bridge(peer_id),
            thread_id: thread.into(),
            turn: Some(caller.turn),
            bin,
            action,
            arguments: plan.arguments,
            cgroup_dir,
            wayland_display: Some(scope.socket.path),
        });
        RequestOutcome::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_workspace_regression_approval_details_never_reach_history() {
        for action in ["visit", "return", "bring_here"] {
            for workspace in 1..=9 {
                let card = Selection::parse(json!({
                    "task":"private","action":action,"window":"0xab","workspace":workspace
                }))
                .unwrap()
                .card();
                assert!(card.detail.contains("private"));
                assert_eq!(
                    crate::thread_read::history_detail(&card.title, Some(&card.detail)),
                    None,
                    "{}",
                    card.title
                );
            }
        }
    }

    fn empty_visit() -> DesktopContext {
        serde_json::from_value(json!({
            "workspace":4,"active":null,"visiting":"one",
            "displays":[{"name":"A","width":1280,"height":800,"x":0,"y":0,"scale":120}],
            "windows":[{"id":"0x2","thread":"two","app_id":"Editor","title":"Chapter","workspace":0}]
        }))
        .unwrap()
    }

    #[test]
    fn task_workspace_regression_return_still_works_after_the_last_window_closes() {
        let desktop = empty_visit();
        for arguments in [
            json!({"task":"first","action":"return","window":"0x1","workspace":4}),
            json!({"task":"first","action":"return","workspace":4}),
        ] {
            let (target, plan) = Selection::parse(arguments).unwrap().resolve(&desktop).unwrap();
            assert_eq!(target.thread, "one");
            assert_eq!(
                plan.arguments,
                json!({"workspace":4,"expected":{"thread":"one","workspace":4,"visiting":"one"}})
            );
        }
        for action in ["visit", "bring_here"] {
            assert!(Selection::parse(json!({"task":"first","action":action,"workspace":4})).is_none());
        }
    }

    #[test]
    fn task_workspace_regression_bringing_a_sibling_here_ends_an_empty_visit() {
        let bring =
            Selection::parse(json!({"task":"second","action":"bring_here","window":"0x2","workspace":4})).unwrap();
        let (target, plan) = bring.resolve(&empty_visit()).unwrap();
        assert_eq!(target.thread, "two");
        assert_eq!(
            plan.arguments,
            json!({"window":"0x2","workspace":4,"expected":{"thread":"two","workspace":4,"visiting":"one"}})
        );
    }

    #[test]
    fn only_the_selected_live_window_in_its_agents_workspace_can_be_used() {
        let mut desktop: DesktopContext = serde_json::from_value(json!({
            "workspace":4,"active":null,
            "displays":[{"name":"A","width":1280,"height":800,"x":0,"y":0,"scale":120}],
            "windows":[
                {"id":"0x1","thread":"one","app_id":"Editor","title":"Chapter","workspace":0},
                {"id":"0x2","thread":"two","app_id":"Editor","title":"Chapter","workspace":0}
            ]
        }))
        .unwrap();
        for visiting in [None, Some("one"), Some("two")] {
            desktop.visiting = visiting.map(str::to_owned);
            let mut guard = json!({"thread":"two","workspace":4});
            if let Some(visited) = visiting {
                guard["visiting"] = json!(visited);
            }
            for action in ["visit", "return", "bring_here"] {
                let selection = Selection::parse(json!({
                    "task":"second","action":action,"window":"0x2","workspace":4
                }))
                .unwrap();
                let expected = match (action, visiting) {
                    ("visit", Some("two")) => None,
                    ("visit", _) => Some(("windows", "focus", json!({"window":"0x2","expected":guard}))),
                    ("return", Some("two")) => Some(("workspaces", "show", json!({"workspace":4,"expected":guard}))),
                    ("return", _) => None,
                    _ => Some((
                        "windows",
                        "move",
                        json!({"window":"0x2","workspace":4,"expected":guard}),
                    )),
                };
                for display in [None, Some("A")] {
                    desktop.windows[1].display = display.map(str::to_owned);
                    let actual = selection.resolve(&desktop).map(|(target, plan)| {
                        assert_eq!(target.thread, "two");
                        (plan.thing, plan.act, plan.arguments)
                    });
                    assert_eq!(actual, expected);
                }
                for change in 0..7 {
                    let mut changed = desktop.clone();
                    match change {
                        0 => changed.locked = true,
                        1 => changed.workspace = 3,
                        2 => changed.windows.truncate(1),
                        3 => changed.windows[1].thread = None,
                        4 => changed.windows[1].workspace = 4,
                        5 => changed.windows[1].id = "0x3".into(),
                        _ => changed.displays.clear(),
                    }
                    let can_return_without_a_window =
                        action == "return" && visiting.is_some() && matches!(change, 2 | 5);
                    assert_eq!(selection.resolve(&changed).is_some(), can_return_without_a_window);
                }
            }
        }
    }
}
