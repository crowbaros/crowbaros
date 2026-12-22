use super::{DiscussionPage, DiscussionScope, NewTaskMessage, PostResult, ReviewFolder, Store};
use crowbar_protocol::lever::{TaskChild, TaskDiscussion, TaskMessage, TaskMessageKind, TaskSummary};
use rusqlite::{OptionalExtension, params};

const MESSAGE_LIMIT: i64 = 12;
const REPLY_LIMIT: i64 = 4;

fn failed(e: rusqlite::Error) -> String {
    format!("Could not read the task discussion: {e}")
}

fn visible(message: &TaskMessage, scope: &DiscussionScope) -> bool {
    scope.sender.thread == scope.parent
        || message.sender.thread == scope.sender.thread
        || message.to.as_ref().is_none_or(|to| *to == scope.sender.thread)
}

impl Store {
    pub(crate) fn discussion(
        &self,
        scope: &DiscussionScope,
        folder: &ReviewFolder,
    ) -> Result<Option<DiscussionPage>, String> {
        let Some(open) = self
            .conn
            .query_row(
                "SELECT g.delivery='collecting' AND NOT g.stopped AND NOT p.waits_stopped
             FROM task_groups g JOIN task_discussions d ON d.group_id=g.id
             JOIN threads p ON p.id=g.parent_thread
             WHERE g.id=?1 AND g.kind='research' AND g.parent_thread=?2 AND g.folder_id=?3
               AND NOT p.archived AND p.cwd=?4 AND NOT EXISTS(
                 SELECT 1 FROM tasks t WHERE t.group_id=g.id AND t.cwd<>p.cwd)",
                params![scope.group, scope.parent, folder.identity, folder.cwd],
                |r| r.get::<_, bool>(0),
            )
            .optional()
            .map_err(failed)?
        else {
            return Ok(None);
        };
        let members = self
            .conn
            .prepare(
                "SELECT t.child_thread,t.child_turn FROM tasks t JOIN threads c ON c.id=t.child_thread
             JOIN turns a ON a.thread_id=c.id AND a.turn_number=t.child_turn
             WHERE t.group_id=?1 AND t.ended_at IS NULL AND t.stop_scope IS NULL
               AND NOT c.archived AND NOT c.waits_stopped AND a.state='working' AND a.origin='research'
               AND c.cwd=t.cwd AND c.mode=t.access AND a.mode=t.access AND t.access=?2 AND c.harness_instance=t.instance
               AND c.model=t.model AND c.effort=t.effort
               AND NOT EXISTS(SELECT 1 FROM promotions WHERE child_thread=c.id)
               AND NOT EXISTS(SELECT 1 FROM tasks later WHERE later.child_thread=c.id AND later.child_turn>t.child_turn)
             ORDER BY t.position",
            )
            .map_err(failed)?
            .query_map(params![scope.group, crate::harness::REVIEW_ACCESS.id()], |r| {
                Ok(TaskChild {
                    thread: r.get(0)?,
                    turn: r.get::<_, i64>(1)? as u64,
                })
            })
            .map_err(failed)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(failed)?;
        if scope.sender.thread != scope.parent && (!open || !members.contains(&scope.sender)) {
            return Ok(None);
        }
        let Some(discussion) = self
            .group_tasks(&scope.parent, &scope.group)?
            .into_iter()
            .next()
            .and_then(|task| task.discussion)
        else {
            return Ok(None);
        };
        Ok(Some(DiscussionPage {
            group: scope.group.clone(),
            parent: scope.parent.clone(),
            open: open && !members.is_empty() && !discussion.limited,
            members,
            limited: discussion.limited,
            untrusted_evidence: true,
            messages: discussion.messages.into_iter().filter(|m| visible(m, scope)).collect(),
        }))
    }

    pub(crate) fn post_message(
        &self,
        scope: &DiscussionScope,
        folder: &ReviewFolder,
        post: &NewTaskMessage,
    ) -> Result<(PostResult, Option<TaskSummary>), String> {
        self.all_or_none("send a task message", || {
            let refused = |reason| Ok((PostResult::Refused(reason), None));
            let Some(page) = self.discussion(scope, folder)? else {
                return refused("This task discussion is unavailable.");
            };
            let to = match post.to.as_str() {
                "group" => None,
                "parent" => Some(scope.parent.clone()),
                id => Some(id.into()),
            };
            let prior = self
                .conn
                .query_row(
                    "SELECT entry FROM task_messages WHERE group_id=?1 AND sender=?2 AND caller_key=?3",
                    params![scope.group, scope.sender.thread, post.key],
                    |r| r.get::<_, String>(0),
                )
                .optional()
                .map_err(failed)?;
            if let Some(prior) = prior {
                let saved: TaskMessage = serde_json::from_str(&prior).map_err(|e| e.to_string())?;
                if saved.sender != scope.sender
                    || saved.to != to
                    || saved.text != post.text
                    || saved.kind != post.kind
                    || saved.reply_to != post.reply_to
                {
                    return refused("That key already names a different message.");
                }
                return Ok((PostResult::Sent(saved), None));
            }
            if page.limited {
                return refused(TaskDiscussion::LIMIT_NOTICE);
            }
            if !page.open
                || to.as_ref().is_some_and(|id| {
                    *id == scope.sender.thread || (*id != scope.parent && !page.members.iter().any(|m| m.thread == *id))
                })
            {
                return refused("Choose another active member of this group, the parent or the group.");
            }
            let reply = post.reply_to.and_then(|id| page.messages.iter().find(|m| m.id == id));
            if post.reply_to.is_some() && reply.is_none_or(|m| m.sender.thread == scope.sender.thread) {
                return refused("Reply to a message you received in this group.");
            }
            match post.kind {
                TaskMessageKind::Question if to.as_ref() != Some(&scope.parent) || reply.is_some() => {
                    return refused("Address an ordinary question to the parent.");
                }
                TaskMessageKind::Answer
                    if scope.sender.thread != scope.parent
                        || !reply.is_some_and(|m| {
                            m.kind == TaskMessageKind::Question && to.as_ref() == Some(&m.sender.thread)
                        }) =>
                {
                    return refused("The parent can answer an ordinary question from this group.");
                }
                TaskMessageKind::Answer
                    if page
                        .messages
                        .iter()
                        .any(|m| m.kind == TaskMessageKind::Answer && m.reply_to == post.reply_to) =>
                {
                    return refused("The parent already answered that question.");
                }
                _ => {}
            }
            let sent = self
                .conn
                .query_row(
                    "SELECT sent FROM task_discussions WHERE group_id=?1",
                    [&scope.group],
                    |r| r.get::<_, i64>(0),
                )
                .map_err(failed)?;
            let depth = match reply {
                Some(message) => self
                    .conn
                    .query_row(
                        "SELECT depth+1 FROM task_messages WHERE group_id=?1 AND number=?2",
                        params![scope.group, message.id as i64],
                        |r| r.get::<_, i64>(0),
                    )
                    .map_err(failed)?,
                None => 0,
            };
            let limit = sent >= MESSAGE_LIMIT || depth > REPLY_LIMIT;
            let result = if limit {
                PostResult::Refused(TaskDiscussion::LIMIT_NOTICE)
            } else {
                let entry = TaskMessage {
                    id: (sent + 1) as u64,
                    sender: scope.sender.clone(),
                    to,
                    origin: reply.map_or_else(|| scope.sender.clone(), |m| m.origin.clone()),
                    text: post.text.clone(),
                    kind: post.kind,
                    reply_to: post.reply_to,
                };
                self.conn
                    .execute(
                        "INSERT INTO task_messages(group_id,number,caller_key,depth,entry) VALUES (?1,?2,?3,?4,?5)",
                        params![
                            scope.group,
                            sent + 1,
                            post.key,
                            depth,
                            serde_json::to_string(&entry).map_err(|e| e.to_string())?
                        ],
                    )
                    .map_err(failed)?;
                PostResult::Sent(entry)
            };
            self.conn
                .execute(
                    "UPDATE task_discussions SET revision=revision+1,limited=?2,sent=sent+?3 WHERE group_id=?1",
                    params![scope.group, limit, !limit],
                )
                .map_err(failed)?;
            let updated = self.group_tasks(&scope.parent, &scope.group)?.into_iter().next();
            Ok((result, updated))
        })
    }

    pub(crate) fn research_history(&self, parent: &str, before: u64) -> Result<serde_json::Value, String> {
        let failed = |e| format!("Could not read the earlier turns: {e}");
        let mut query = self
            .conn
            .prepare(
                "SELECT turn_number,message,answer FROM turns t
             WHERE thread_id=?1 AND turn_number<?2 AND state='done' AND NOT import_pending
               AND origin IS NULL AND context IS NULL AND shares IS NULL AND images IS NULL AND documents IS NULL
               AND length(CAST(message AS BLOB))+length(CAST(answer AS BLOB))<=16384
               AND NOT EXISTS (SELECT 1 FROM requests q WHERE q.thread_id=t.thread_id AND q.turn_number=t.turn_number)
               AND NOT EXISTS (SELECT 1 FROM steers s WHERE s.thread_id=t.thread_id AND s.turn_number=t.turn_number)
             ORDER BY turn_number DESC LIMIT 8",
            )
            .map_err(failed)?;
        let mut history = Vec::new();
        let mut remaining = 16 * 1024;
        let mut rows = query.query(params![parent, before as i64]).map_err(failed)?;
        while let Some(row) = rows.next().map_err(failed)? {
            let message: String = row.get(1).map_err(failed)?;
            let answer: String = row.get(2).map_err(failed)?;
            if [message.as_str(), answer.as_str()].into_iter().any(|text| {
                crate::fulcrum::strip_share_fences(text) != text || crate::store::contains_base64_png_payload(text)
            }) {
                continue;
            }
            let entry = serde_json::json!({
                "turn": row.get::<_,i64>(0).map_err(failed)?,
                "person":message,
                "agent":answer
            });
            let size = entry.to_string().len();
            if size > remaining {
                break;
            }
            remaining -= size;
            history.push(entry);
        }
        history.reverse();
        Ok(serde_json::Value::Array(history))
    }
}
