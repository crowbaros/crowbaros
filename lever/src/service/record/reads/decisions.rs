use super::super::{GoalWork, Recorded};
use crate::service::turns::RequestTarget;
use crowbar_protocol::lever::{
    Decision, DecisionLink, DecisionOrigin, DecisionReason, DecisionTarget, RequestLink, ThreadSummary,
};
use std::collections::HashMap;

fn decision(thread: &ThreadSummary, link: DecisionLink, reason: DecisionReason, helper: bool) -> Decision {
    let origin = if helper {
        DecisionOrigin::Subagent
    } else if thread.side.as_ref().is_some_and(|s| !s.independent) {
        DecisionOrigin::Side
    } else if thread.parent.as_ref().is_some_and(|p| !p.independent) {
        DecisionOrigin::Delegate
    } else {
        DecisionOrigin::Thread
    };
    Decision {
        link,
        reason,
        origin,
        project: thread.project.clone(),
        project_name: None,
        goal: None,
    }
}

impl<'a> Recorded<'a> {
    fn reason(&self, link: &RequestLink, bridge: &impl Fn(u64) -> DecisionReason) -> DecisionReason {
        if link.share {
            use crowbar_protocol::lever::{
                SHARE_KIND_CLIPBOARD, SHARE_KIND_SELECTION, share_kind_is_capture, share_kind_is_recording,
                share_kind_is_use,
            };
            return match self
                .turns
                .shares()
                .waiting_share(&link.request)
                .map(|share| share.kind.as_str())
            {
                Some(SHARE_KIND_CLIPBOARD) => DecisionReason::Clipboard,
                Some(SHARE_KIND_SELECTION) => DecisionReason::Selection,
                Some(kind) if share_kind_is_capture(kind) => DecisionReason::Capture,
                Some(kind) if share_kind_is_use(kind) => DecisionReason::Use,
                Some(kind) if share_kind_is_recording(kind) => DecisionReason::Recording,
                _ => DecisionReason::Share,
            };
        }
        if let Some(waiting) = self.waiting_request(&link.request) {
            if let RequestTarget::Bridge(peer) = waiting.target {
                return bridge(peer);
            }
            let request = &waiting.record;
            return match request.kind.as_str() {
                crate::mcp::TOOL_REQUEST_SECRET => DecisionReason::PrivateInput,
                "question" => DecisionReason::Question,
                "command" => DecisionReason::Command,
                "edit" => DecisionReason::Edit,
                "delete" => DecisionReason::Delete,
                "move" => DecisionReason::Move,
                "read" => DecisionReason::Read,
                "fetch" => DecisionReason::Fetch,
                "plan" => DecisionReason::Plan,
                crate::mcp::TOOL_GENERATE_IMAGE => DecisionReason::Image,
                _ => DecisionReason::Request,
            };
        }
        DecisionReason::Request
    }

    pub(in crate::service) fn decisions(
        &self,
        threads: &[ThreadSummary],
        confirmations: impl Iterator<Item = (u64, &'a GoalWork)>,
        bridge: impl Fn(u64) -> DecisionReason,
        include_desktop: bool,
    ) -> Result<Vec<Decision>, String> {
        let asks = if include_desktop {
            self.store.desktop_decisions()?
        } else {
            Vec::new()
        };
        let unavailable = self.turns.unavailable_history();
        let owners = threads
            .iter()
            .filter(|thread| {
                !thread.archived
                    && thread.closing.is_none()
                    && (thread.waiting || thread.result_on_hold || asks.iter().any(|ask| ask.thread == thread.thread))
                    && !unavailable.contains(&thread.thread.as_str())
            })
            .map(|thread| (thread.thread.as_str(), thread))
            .collect::<HashMap<_, _>>();
        if owners.is_empty() {
            return Ok(Vec::new());
        }
        let mut pending = self.goal_requests(confirmations);
        pending.retain(|request| owners.contains_key(request.link.thread.as_str()));
        let mut rows = Vec::new();
        for request in &pending {
            let link = &request.link;
            rows.push(decision(
                owners[link.thread.as_str()],
                link.clone().into(),
                self.reason(link, &bridge),
                request.helper.is_some(),
            ));
        }
        for link in asks {
            if let Some(thread) = owners.get(link.thread.as_str()) {
                rows.push(decision(thread, link, DecisionReason::DesktopAsk, false));
            }
        }
        for thread in owners.values() {
            if thread.waiting || thread.result_on_hold {
                for link in self.store.task_decision_links(&thread.thread)? {
                    let reason = match link.target {
                        DecisionTarget::Recovery { .. } => DecisionReason::Interrupted,
                        DecisionTarget::Review { .. } => DecisionReason::ResultOnHold,
                        DecisionTarget::Start { .. } => DecisionReason::TaskStart,
                        _ => continue,
                    };
                    rows.push(decision(thread, link, reason, false));
                }
            }
        }
        self.store
            .label_decisions(&mut rows, pending, &unavailable)
            .map_err(|error| error.message().to_owned())?;
        rows.sort_by(|a, b| a.order().cmp(&b.order()));
        Ok(rows)
    }

    pub(in crate::service) fn check_task_decision(&self, link: &DecisionLink) -> Result<bool, String> {
        Ok(link.target.group().is_some()
            && !self.being_deleted(&link.thread)
            && !self.holds_old_session(&link.thread)
            && self.store.task_decision_links(&link.thread)?.contains(link))
    }
}
