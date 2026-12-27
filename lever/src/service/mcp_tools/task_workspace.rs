// SPDX-License-Identifier: MIT
use super::super::{ActionInvocationRequest, decode::MainCaller};
use super::{Card, ErrorCode, Log, RequestOutcome, Service, caller, error_outcome};
use crate::actions::ActionTool;
use crate::fulcrum::DesktopContext;
use crowbar_protocol::lever::action_tool_name;
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Action {
    Visit,
    Return,
    BringHere,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Selection {
    action: Action,
    task: String,
    window: String,
    workspace: i32,
}

#[derive(PartialEq, Eq)]
struct Scope {
    owner: String,
    visiting: Option<String>,
    mode: String,
    socket: std::path::PathBuf,
}

pub(super) struct Reviewed {
    caller: MainCaller,
    scope: Scope,
}

struct Plan {
    thing: &'static str,
    act: &'static str,
    arguments: Value,
    return_after_move: bool,
}

impl Selection {
    pub(super) fn parse(args: Value) -> Option<Self> {
        let selection: Self = serde_json::from_value(args).ok()?;
        let id = &selection.window;
        (!selection.task.is_empty()
            && selection.task.len() <= 128
            && (1..=9).contains(&selection.workspace)
            && id.len() <= 18
            && super::super::coords::is_valid_window_id(id)
            && !id.bytes().any(|byte| byte.is_ascii_uppercase()))
        .then_some(selection)
    }

    pub(super) fn card(&self) -> Card {
        let title = match self.action {
            Action::Visit => "Visit the child’s workspace and give its window the keyboard?".into(),
            Action::Return => format!("Return to workspace {}?", self.workspace),
            Action::BringHere => format!("Bring the child’s window to workspace {}?", self.workspace),
        };
        Card {
            title,
            detail: format!(
                "Task {} · Window {}\nThe window stays with the child. This grants no share.",
                self.task, self.window
            ),
            replaces: Vec::new(),
            elsewhere: None,
        }
    }

    fn resolve<'a>(&self, desktop: &'a DesktopContext) -> Option<(&'a str, Plan)> {
        if desktop.locked || desktop.workspace != self.workspace || desktop.displays.is_empty() {
            return None;
        }
        let window = desktop
            .windows
            .iter()
            .find(|w| w.id == self.window && w.in_agent_workspace())?;
        let owner = window.thread.as_deref().filter(|id| !id.is_empty())?;
        let visiting = window.display.is_some();
        let (thing, act, arguments) = match self.action {
            Action::Visit if !visiting => ("windows", "focus", json!({"window": self.window})),
            Action::Return if visiting => ("workspaces", "show", json!({"workspace": self.workspace})),
            Action::BringHere => (
                "windows",
                "move",
                json!({"window": self.window, "workspace": self.workspace}),
            ),
            _ => return None,
        };
        let return_after_move = self.action == Action::BringHere
            && desktop
                .windows
                .iter()
                .any(|w| w.in_agent_workspace() && w.display.is_some());
        Some((
            owner,
            Plan {
                thing,
                act,
                arguments,
                return_after_move,
            },
        ))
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

    fn assigned_window(&self, parent: &str, task: &str, owner: &str) -> bool {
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
    ) -> Result<(Scope, Plan), RequestOutcome> {
        let mode = caller.action_mode(self, thread).ok_or_else(|| refused(caller::STALE))?;
        let (socket, desktop) = self
            .desktop_for_thread_action(thread)
            .ok_or_else(|| refused(NO_DESKTOP))?;
        let (owner, plan) = selection.resolve(&desktop).ok_or_else(|| refused(UNAVAILABLE))?;
        if !self.assigned_window(thread, &selection.task, owner) {
            return Err(refused(UNAVAILABLE));
        }
        let visiting = desktop
            .windows
            .iter()
            .find(|w| w.in_agent_workspace() && w.display.is_some())
            .and_then(|w| w.thread.clone());
        Ok((
            Scope {
                owner: owner.into(),
                visiting,
                mode,
                socket,
            },
            plan,
        ))
    }

    pub(super) fn review_workspace(
        &mut self,
        thread: &str,
        caller: &MainCaller,
        selection: &Selection,
    ) -> Result<Box<Reviewed>, RequestOutcome> {
        let (scope, _) = self.workspace_plan(thread, caller, selection)?;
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
        let (scope, plan) = match self.workspace_plan(thread, caller, selection) {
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
        let return_to = if plan.return_after_move {
            let Some(show) = self.workspace_action("workspaces", "show") else {
                return refused(NO_DESKTOP);
            };
            Some((show, selection.workspace))
        } else {
            None
        };
        let cgroup_dir = self.cgroups.prepare_thread_group(thread, log);
        self.pending_actions.spawn(ActionInvocationRequest {
            peer_id,
            thread_id: thread.into(),
            turn: Some(caller.turn),
            bin,
            action,
            arguments: plan.arguments,
            return_to,
            cgroup_dir,
            wayland_display: Some(scope.socket),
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
        let back = Selection::parse(json!({"task":"first","action":"return","window":"0x1","workspace":4})).unwrap();
        assert_eq!(back.resolve(&empty_visit()).map(|(owner, _)| owner), Some("one"));
    }

    #[test]
    fn task_workspace_regression_bringing_a_sibling_here_ends_an_empty_visit() {
        let bring =
            Selection::parse(json!({"task":"second","action":"bring_here","window":"0x2","workspace":4})).unwrap();
        let desktop = empty_visit();
        let (owner, plan) = bring.resolve(&desktop).unwrap();
        assert_eq!(owner, "two");
        assert!(plan.return_after_move);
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
        for shown in [None, Some(0), Some(1)] {
            for (index, window) in desktop.windows.iter_mut().enumerate() {
                window.display = (shown == Some(index)).then(|| "A".into());
            }
            for action in ["visit", "return", "bring_here"] {
                let selection = Selection::parse(json!({
                    "task":"second","action":action,"window":"0x2","workspace":4
                }))
                .unwrap();
                let expected = match (action, shown) {
                    ("visit", Some(1)) => None,
                    ("visit", _) => Some(("windows", "focus", json!({"window":"0x2"}), false)),
                    ("return", Some(1)) => Some(("workspaces", "show", json!({"workspace":4}), false)),
                    ("return", _) => None,
                    _ => Some((
                        "windows",
                        "move",
                        json!({"window":"0x2","workspace":4}),
                        shown.is_some(),
                    )),
                };
                let actual = selection.resolve(&desktop).map(|(owner, plan)| {
                    assert_eq!(owner, "two");
                    (plan.thing, plan.act, plan.arguments, plan.return_after_move)
                });
                assert_eq!(actual, expected);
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
                    assert!(selection.resolve(&changed).is_none());
                }
            }
        }
    }
}
