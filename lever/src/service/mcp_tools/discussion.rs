use super::super::decode::{DiscussionAction, DiscussionCall};
use super::super::instances::{FolderRules, ProjectCheck, ProjectResult};
use super::super::wire::Effects;
use super::tasks::tool_json;
use super::{McpCall, RequestOutcome, Service, mcp, mcp_result, task_reply};
use crate::store::{CheckedFolder, DiscussionScope, NewTaskMessage, PostResult, TaskEvidence};
use crowbar_protocol::lever::TaskChild;
use std::time::{Duration, Instant};

const UNAVAILABLE: &str = "This task discussion is unavailable. Continue without it.";
const INDEPENDENT: &str = "This assignment works independently. Put what you found in your answer.";
const MAX_WAITS: usize = 16;

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Read {
    group: Option<String>,
    #[serde(default)]
    after: u64,
    #[serde(default)]
    wait_ms: u64,
}

fn refused(reason: &str) -> RequestOutcome {
    RequestOutcome {
        reply: Some(mcp_result(false, reason.into(), None)),
        ..Default::default()
    }
}

fn name(text: &str) -> bool {
    text.len() <= 128 && !text.trim().is_empty() && !text.contains(mcp::unsafe_launch_character)
}

fn parse(call: &McpCall<'_>) -> Option<(Option<String>, DiscussionAction)> {
    let args = call.arguments;
    if !args.is_object() || args.get("group").is_some_and(|v| v.as_str().is_none_or(|s| !name(s))) {
        return None;
    }
    if call.tool == mcp::TOOL_TASK_MESSAGE {
        let mut post: NewTaskMessage = serde_json::from_value(args.clone()).ok()?;
        if !name(&post.key)
            || !name(&post.to)
            || post.text.len() > mcp::MAX_TASK_MESSAGE_BYTES
            || !mcp::safe_launch_message(&post.text)
            || crate::excerpts::is_harness_slash_command(&post.text)
            || args
                .get("reply_to")
                .is_some_and(|v| v.as_u64().is_none_or(|id| id == 0))
        {
            return None;
        }
        return Some((post.group.take(), DiscussionAction::Post(post)));
    }
    let read: Read = serde_json::from_value(args.clone()).ok()?;
    if read.wait_ms > mcp::MAX_DISCUSSION_WAIT_MS || read.after > i64::MAX as u64 {
        return None;
    }
    Some((
        read.group,
        DiscussionAction::Read {
            after: read.after,
            until: Instant::now() + Duration::from_millis(read.wait_ms),
        },
    ))
}

impl Service {
    pub(super) fn may_discuss(&self, thread: &str) -> bool {
        self.may_have_delegates(thread) || matches!(self.recorded().delegate_link(thread), Ok(Some(_)))
    }

    pub(super) fn start_discussion(&mut self, peer: u64, thread: &str, call: &McpCall<'_>) -> RequestOutcome {
        let Some(caller) = self.claim_main_call(thread, call, None) else {
            return task_reply(self.not_main(thread, super::tasks::STALE_CALLER));
        };
        if !super::super::requests::task_scope(self.secret_files(), thread, call.arguments) {
            return refused("Keep private input and shares out of task messages.");
        }
        let Some((group, action)) = parse(call) else {
            return refused("Give only task message fields. Keep text within 1024 bytes and waits within 30 seconds.");
        };
        let sender = TaskChild {
            thread: thread.into(),
            turn: caller.turn,
        };
        let Ok(seat) = self.recorded().discussion_seat(&sender) else {
            return refused(UNAVAILABLE);
        };
        let seat = seat.filter(|seat| group.as_ref().is_none_or(|id| *id == seat.group));
        let (parent, group) = match (seat, group) {
            (Some(seat), _) if seat.exchanges => (seat.parent, seat.group),
            (Some(_), _) => return refused(INDEPENDENT),
            (None, _) if !self.may_have_delegates(thread) => return refused(UNAVAILABLE),
            (None, Some(group)) => (thread.into(), group),
            (None, None) => return refused("Give the group ID from the assignment receipt."),
        };
        let scope = DiscussionScope { parent, group, sender };
        self.check_discussion(peer, Box::new(DiscussionCall { caller, scope, action }))
    }

    fn check_discussion(&mut self, peer: u64, call: Box<DiscussionCall>) -> RequestOutcome {
        let Some(active) = self.turns.working_turn(&call.scope.sender.thread) else {
            return refused(UNAVAILABLE);
        };
        let folders = self.folder_rules(active.cwd.clone());
        task_reply(self.check_project_folders(peer, ProjectCheck::Discussion { call, folders }))
    }

    fn discussion_available(&self, scope: &DiscussionScope) -> bool {
        let record = self.recorded();
        !record.group_stop_pending(&scope.group)
            && [&scope.parent, &scope.sender.thread]
                .into_iter()
                .all(|id| !record.stop_pending(Some(id)) && !record.stop_stands(id) && !record.being_deleted(id))
            && record.working_turn_number(&scope.sender.thread) == Some(scope.sender.turn)
    }

    fn can_receive_discussion(
        &self,
        call: &DiscussionCall,
        folders: &FolderRules,
        result: &ProjectResult,
        folder: &CheckedFolder,
    ) -> bool {
        let scope = &call.scope;
        let thread = &scope.sender.thread;
        let caller = &call.caller;
        let Some(active) = self.turns.working_turn(thread) else {
            return false;
        };
        if !self.discussion_available(scope) || !caller.discussion_valid(self, thread) {
            return false;
        }
        if scope.parent == *thread {
            return self
                .verify_task_recipient(
                    thread,
                    active,
                    &caller.session,
                    folder,
                    TaskEvidence::Discussion(&scope.group),
                )
                .is_ok();
        }
        let (instance, session) = match self.limited_slot(thread) {
            Some((instance, session, false)) if session.collaborate => {
                (instance, self.verified_limited_session(thread, active, folders, result))
            }
            Some(_) => return false,
            None => {
                let Some(instance) = self.ordinary_slot(thread) else {
                    return false;
                };
                let session = self.verified_delegate_session(thread, active, folders, result);
                (instance, session.map(Some))
            }
        };
        !active.from_person
            && !self.session_disputed(instance, &caller.session)
            && !self.session_owned_or_loading_elsewhere(instance, thread, &caller.session)
            && self.task_session_available(instance, thread, &caller.session)
            && matches!(session, Ok(Some(sid)) if sid == caller.session)
    }

    pub(in super::super) fn checked_discussion(
        &mut self,
        peer: u64,
        call: Box<DiscussionCall>,
        folders: &FolderRules,
        result: &ProjectResult,
    ) -> RequestOutcome {
        let Some(folder) = result
            .folder()
            .filter(|folder| self.can_receive_discussion(&call, folders, result, folder))
        else {
            return refused(UNAVAILABLE);
        };
        let scope = &call.scope;
        match &call.action {
            DiscussionAction::Post(post) => {
                let record = self.recorded();
                if record.stop_pending(Some(&post.to)) || record.stop_stands(&post.to) || record.being_deleted(&post.to)
                {
                    return refused(UNAVAILABLE);
                }
                let Ok((result, broadcasts)) = self.record().post_message(scope, folder, post) else {
                    return refused("Lever could not save the task message.");
                };
                let reply = match result {
                    PostResult::Sent(message) => tool_json(&message),
                    PostResult::Refused(reason) => mcp_result(false, reason.into(), None),
                };
                RequestOutcome {
                    reply: Some(reply),
                    broadcasts,
                    ..Default::default()
                }
            }
            DiscussionAction::Read { after, until } => {
                let Ok(Some(mut page)) = self.recorded().discussion(scope, folder) else {
                    return refused(UNAVAILABLE);
                };
                page.messages.retain(|message| message.id > *after);
                if page.open && page.messages.is_empty() && Instant::now() < *until {
                    if self.mcp.discussions.len() >= MAX_WAITS || self.mcp.discussions.contains_key(&peer) {
                        return refused("Too many task messages are waiting for a reply.");
                    }
                    self.mcp.discussions.insert(peer, call);
                    return RequestOutcome::default();
                }
                if scope.sender.thread == scope.parent
                    && self
                        .record()
                        .heard_of(&scope.parent, scope.sender.turn, &[&scope.group])
                        .is_err()
                {
                    return refused(UNAVAILABLE);
                }
                RequestOutcome {
                    reply: Some(tool_json(&page)),
                    ..Default::default()
                }
            }
        }
    }

    pub(in super::super) fn next_discussion_wait(&self) -> Option<Duration> {
        let now = Instant::now();
        self.mcp
            .discussions
            .values()
            .filter_map(|call| match call.action {
                DiscussionAction::Read { until, .. } => Some(until.saturating_duration_since(now)),
                DiscussionAction::Post(_) => None,
            })
            .min()
    }

    pub(in super::super) fn finish_discussions(&mut self, effects: &mut Effects) {
        if self.mcp.discussions.is_empty() {
            return;
        }
        let now = Instant::now();
        for (peer, call) in std::mem::take(&mut self.mcp.discussions) {
            if !self.discussion_available(&call.scope) {
                effects.push_outcome(Some(peer), refused(UNAVAILABLE));
            } else if let DiscussionAction::Read { after, until } = call.action
                && now < until
                && self.recorded().waiting_for_message(&call.scope, after)
            {
                self.mcp.discussions.insert(peer, call);
            } else {
                effects.push_outcome(Some(peer), self.check_discussion(peer, call));
            }
        }
    }
}
