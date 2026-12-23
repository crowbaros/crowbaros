use super::super::turns::TurnDispatch;
use super::{McpCall, RequestOutcome, Service, WireReply, fulcrum, mcp};
use crate::harness::REVIEW_ACCESS;

pub(super) const STARTING: &str = "The parent thread isn’t ready yet. Wait a moment, then make the same call again.";
pub(super) const UNAVAILABLE: &str = "The desktop task lost its workspace or access. Stop and report what remains.";
const OWN_WINDOW: &str = "Choose a window this task opened. Other windows are outside the assignment.";

pub(super) fn limit_context(snapshot: &mut fulcrum::DesktopContext, child: &str) {
    let owned = |window: &fulcrum::DesktopWindow| window.thread.as_deref() == Some(child);
    snapshot.windows.retain(owned);
    snapshot.active = snapshot.active.take().filter(owned);
    snapshot.workspace = crowbar_protocol::lever::AGENT_WORKSPACE;
    snapshot.pointer_display = None;
    snapshot.displays.clear();
}

fn owns_window(snapshot: &fulcrum::DesktopContext, child: &str, id: &str) -> bool {
    let id = fulcrum::normalize_window_id(id);
    super::super::coords::is_valid_window_id(&id)
        && snapshot
            .windows
            .iter()
            .find(|window| fulcrum::normalize_window_id(&window.id) == id)
            .is_some_and(|window| window.thread.as_deref() == Some(child))
}

impl Service {
    pub(super) fn desktop_launch_action(&self) -> Option<&crate::actions::ActionTool> {
        self.actions.get(&mcp::desktop::start_tool()).filter(|action| {
            action.thing == "apps"
                && action.act == "start"
                && action.mutates
                && !action.needs_root
                && action.input_schema["properties"]["id"]["type"] == "string"
        })
    }

    pub(super) fn desktop_tool_list(&mut self, child: &str) -> RequestOutcome {
        self.drain_fulcrum_events();
        self.refresh_actions();
        let tools = if (self.desktop_current(child) || self.desktop_parent_starting(child))
            && let Some(action) = self.desktop_launch_action()
        {
            mcp::desktop::definitions(action.to_mcp_tool_json())
        } else {
            Vec::new()
        };
        RequestOutcome {
            reply: Some(WireReply::McpTools { tools, complete: true }.into()),
            ..RequestOutcome::default()
        }
    }

    fn desktop_caller(&self, child: &str, call: &McpCall<'_>) -> bool {
        let Some(sid) = call.meta_session.filter(|id| !id.is_empty()) else {
            return false;
        };
        let Some((instance, session, false)) = self.review_slot(child) else {
            return false;
        };
        let Some(harness) = self.thread_harness(child) else {
            return false;
        };
        let Some(active) = self.turns.working_turn(child) else {
            return false;
        };
        matches!(&active.dispatch, TurnDispatch::PromptInFlight { session_id } if session_id == sid)
            && !call.session.is_empty()
            && self.mcp.thread_for_session_token(call.session) == Some(child)
            && harness.session_for_thread(child) == Some(sid)
            && harness.thread_for_session(sid) == Some(child)
            && !harness.is_subagent_session(sid)
            && !self.session_disputed(instance, sid)
            && !self.session_owned_or_loading_elsewhere(instance, child, sid)
            && self.task_session_available(instance, child, sid)
            && harness.session_current_mode(sid) == Some(&REVIEW_ACCESS.id())
            && harness.session_current_model(sid) == Some(&session.model)
            && harness.session_effort(sid).is_some_and(|e| e.current == session.effort)
            && harness.bridge_requires_confirmation() == Some(true)
            && self.pending_share_alias(child).is_none()
            && self.desktop_current(child)
    }

    fn desktop_refusal(&self, child: &str) -> &'static str {
        if self.desktop_parent_starting(child) {
            STARTING
        } else {
            UNAVAILABLE
        }
    }

    pub(super) fn check_desktop_call(&mut self, child: &str, call: &McpCall<'_>) -> Result<(), &'static str> {
        self.drain_fulcrum_events();
        if !self.desktop_caller(child, call) {
            return Err(self.desktop_refusal(child));
        }
        if let Some(id) = mcp::desktop::window(call.tool, call.arguments)? {
            let snapshot = self.fetch_fulcrum_snapshot().ok_or(UNAVAILABLE)?;
            if !self.desktop_current(child) {
                return Err(self.desktop_refusal(child));
            }
            if !owns_window(&snapshot, child, id) {
                return Err(OWN_WINDOW);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_persons_focus_and_other_windows_stay_out_of_the_assignment_even_on_lock() {
        for locked in [false, true] {
            for workspace in [0, 1] {
                let window = |id: &str, thread: Option<&str>| json!({"id":id, "title":id, "app_id":"calculator", "workspace":workspace, "thread":thread});
                let mut snapshot: fulcrum::DesktopContext = serde_json::from_value(json!({
                    "workspace":5,"locked":locked,"active":window("0xa",None),
                    "pointer_display":"other","windows":[window("0xa",None),window("0xb",Some("parent")),
                        window("0xc",Some("child")),window("0xd",Some("sibling"))]
                }))
                .unwrap();
                for id in ["0xa", "0xb", "0xd", "0xe", "display", "0x000A"] {
                    assert!(!owns_window(&snapshot, "child", id));
                }
                assert!(owns_window(&snapshot, "child", "0x00C"));
                limit_context(&mut snapshot, "child");
                assert_eq!(snapshot.windows.len(), 1);
                assert_eq!(snapshot.windows[0].id, "0xc");
                assert!(snapshot.active.is_none() && snapshot.pointer_display.is_none());
                assert_eq!(snapshot.locked, locked);
                assert_eq!(snapshot.workspace, 0);
            }
        }
    }
}
