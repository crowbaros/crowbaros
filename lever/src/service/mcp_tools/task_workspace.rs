// SPDX-License-Identifier: MIT
use super::super::{ActionInvocationRequest, decode::MainCaller};
use super::{ErrorCode, Log, RequestOutcome, Service, caller, error_outcome};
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

    pub(super) fn task_workspace(
        &mut self,
        peer_id: u64,
        thread: &str,
        caller: &MainCaller,
        selection: &Selection,
        log: &mut Log,
    ) -> RequestOutcome {
        if caller.action_mode(self, thread).is_none() {
            return refused(caller::STALE);
        }
        self.refresh_actions();
        let wayland_display = self.thread_wayland_socket(thread, log);
        self.sync_fulcrum_wayland_generation();
        let Some(wayland_display) = wayland_display else {
            return refused(NO_DESKTOP);
        };
        let Some(desktop) = self.fetch_fulcrum_snapshot() else {
            return refused(NO_DESKTOP);
        };
        let Some((owner, plan)) = selection.resolve(&desktop) else {
            return refused(UNAVAILABLE);
        };
        if !self.assigned_window(thread, &selection.task, owner) {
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
            wayland_display: Some(wayland_display),
        });
        RequestOutcome::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
