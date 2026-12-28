use super::{
    CHILD_FOLDER_ID, CheckedFolder, DiscussionPage, DiscussionScope, DiscussionSeat, IN_OWN_COPY, NewTaskMessage,
    PostResult, Store,
};
use crowbar_protocol::lever::{TaskChild, TaskDiscussion, TaskMessage, TaskMessageKind, TaskSummary};
use rusqlite::{OptionalExtension, params};

const MESSAGE_LIMIT: i64 = 12;
const REPLY_LIMIT: i64 = 4;
const HISTORY_BYTES: usize = 16 * 1024;
const OPEN: &str = "g.delivery IN ('collecting','held') AND NOT g.stopped";
const VISIBLE: &str = "(?2=?3 OR m.sender=?3 OR m.recipient IS NULL OR m.recipient=?3)";
const LOST_NOTE: &str =
    "Lever cannot verify the project notes used for this message. Check the notes before sending it.";

fn failed(e: rusqlite::Error) -> String {
    format!("Could not read the task discussion: {e}")
}

impl Store {
    pub(crate) fn discussion_seat(&self, member: &TaskChild) -> Result<Option<DiscussionSeat>, String> {
        self.conn
            .query_row(
                "SELECT g.parent_thread,g.id,EXISTS(SELECT 1 FROM task_discussions d WHERE d.group_id=g.id)
                 FROM tasks t JOIN task_groups g ON g.id=t.group_id
                 WHERE t.child_thread=?1 AND t.child_turn=?2 AND t.ended_at IS NULL
                   AND NOT EXISTS(SELECT 1 FROM promotions WHERE child_thread=t.child_thread)",
                params![member.thread, member.turn as i64],
                |row| {
                    Ok(DiscussionSeat {
                        parent: row.get(0)?,
                        group: row.get(1)?,
                        exchanges: row.get(2)?,
                    })
                },
            )
            .optional()
            .map_err(failed)
    }

    pub(crate) fn waiting_for_message(&self, scope: &DiscussionScope, after: u64) -> bool {
        self.conn
            .prepare_cached(&format!(
                "SELECT EXISTS (
               SELECT 1 FROM task_discussions d JOIN task_groups g ON g.id=d.group_id
               WHERE g.id=?1 AND g.parent_thread=?2 AND {OPEN} AND NOT d.limited
               AND EXISTS (SELECT 1 FROM tasks t WHERE t.group_id=g.id AND t.ended_at IS NULL AND t.stop_scope IS NULL
                 AND (?2=?3 OR t.child_thread=?3) AND t.child_thread NOT IN (SELECT child_thread FROM promotions))
               AND NOT EXISTS (SELECT 1 FROM task_messages m WHERE m.group_id=g.id AND m.number>?4 AND {VISIBLE}))"
            ))
            .and_then(|mut statement| {
                statement.query_row(
                    params![scope.group, scope.parent, scope.sender.thread, after as i64],
                    |r| r.get(0),
                )
            })
            .unwrap_or(false)
    }

    fn discussion_members(
        &self,
        scope: &DiscussionScope,
        folder: &CheckedFolder,
    ) -> Result<Option<DiscussionPage>, String> {
        let Some((open, limited)) = self
            .conn
            .query_row(
                &format!(
                    "SELECT {OPEN} AND NOT p.waits_stopped,d.limited
             FROM task_groups g JOIN task_discussions d ON d.group_id=g.id
             JOIN threads p ON p.id=g.parent_thread
             LEFT JOIN tasks t ON t.group_id=g.id AND t.child_thread=?5 LEFT JOIN threads c ON c.id=t.child_thread
             WHERE g.id=?1 AND g.parent_thread=?2 AND {CHILD_FOLDER_ID}=?3
               AND NOT p.archived AND coalesce(c.cwd,p.cwd)=?4 AND NOT EXISTS(
                 SELECT 1 FROM tasks m WHERE m.group_id=g.id AND m.cwd<>p.cwd)"
                ),
                params![
                    scope.group,
                    scope.parent,
                    folder.identity,
                    folder.cwd,
                    scope.sender.thread
                ],
                |r| Ok((r.get::<_, bool>(0)?, r.get::<_, bool>(1)?)),
            )
            .optional()
            .map_err(failed)?
        else {
            return Ok(None);
        };
        let members = self
            .conn
            .prepare(&format!(
                "SELECT t.child_thread,t.child_turn FROM tasks t JOIN threads c ON c.id=t.child_thread
             JOIN turns a ON a.thread_id=c.id AND a.turn_number=t.child_turn
             WHERE t.group_id=?1 AND t.ended_at IS NULL AND t.stop_scope IS NULL
               AND NOT c.archived AND NOT c.waits_stopped AND a.state='working' AND a.origin IN ('assignment','task-result')
               AND (c.cwd=t.cwd OR {IN_OWN_COPY}) AND c.harness_instance=t.instance AND c.model=t.model AND c.effort=t.effort
               AND (t.limited_to='parent' OR t.access=?2 AND c.mode=t.access AND a.mode=t.access)
               AND NOT EXISTS(SELECT 1 FROM promotions WHERE child_thread=c.id)
               AND NOT EXISTS(SELECT 1 FROM tasks later WHERE later.child_thread=c.id AND later.child_turn>t.child_turn)
             ORDER BY t.position"
            ))
            .map_err(failed)?
            .query_map(params![scope.group, crate::harness::LIMITED_ACCESS.id()], |r| {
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
        Ok(Some(DiscussionPage {
            group: scope.group.clone(),
            parent: scope.parent.clone(),
            open: open && !members.is_empty() && !limited,
            members,
            limited,
            untrusted_evidence: true,
            messages: Vec::new(),
        }))
    }

    fn visible_messages(&self, scope: &DiscussionScope, after: u64) -> Result<Vec<TaskMessage>, String> {
        let entries: String = self
            .conn
            .prepare_cached(&format!(
                "SELECT json_group_array(json(m.entry) ORDER BY m.number)
                 FROM task_messages m WHERE m.group_id=?1 AND m.number>?4 AND {VISIBLE}"
            ))
            .and_then(|mut q| {
                q.query_row(
                    params![scope.group, scope.parent, scope.sender.thread, after as i64],
                    |row| row.get(0),
                )
            })
            .map_err(failed)?;
        serde_json::from_str(&entries).map_err(|e| e.to_string())
    }

    pub(crate) fn read_discussion(
        &self,
        scope: &DiscussionScope,
        folder: &CheckedFolder,
        after: u64,
        wait: bool,
        unavailable: &[&str],
    ) -> Result<Option<DiscussionPage>, String> {
        self.all_or_none("read the task messages", || {
            let Some(mut page) = self.discussion_members(scope, folder)? else {
                return Ok(None);
            };
            page.messages = self.visible_messages(scope, after)?;
            for message in &mut page.messages {
                self.deliver_message(scope, message, unavailable)?;
            }
            if scope.sender.thread == scope.parent && !(wait && page.open && page.messages.is_empty()) {
                self.heard_of(&scope.parent, scope.sender.turn, &[&scope.group])?;
            }
            Ok(Some(page))
        })
    }

    pub(crate) fn post_task_message(
        &self,
        scope: &DiscussionScope,
        folder: &CheckedFolder,
        post: &NewTaskMessage,
        unavailable: &[&str],
    ) -> Result<(PostResult, Option<TaskSummary>), String> {
        self.all_or_none("send a task message", || {
            let refused = |reason| Ok((PostResult::Refused(reason), None));
            let Some(page) = self.discussion_members(scope, folder)? else {
                return refused("This task discussion is unavailable. Continue without it.");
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
                if !self.message_receipt_visible(scope, saved.id, unavailable)? {
                    return refused(LOST_NOTE);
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
            let messages = if post.reply_to.is_some() {
                self.visible_messages(scope, 0)?
            } else {
                Vec::new()
            };
            let reply = post.reply_to.and_then(|id| messages.iter().find(|m| m.id == id));
            if post.reply_to.is_some() && reply.is_none_or(|m| m.sender.thread == scope.sender.thread) {
                return refused("Reply to a message you received in this group.");
            }
            match post.kind {
                TaskMessageKind::Question if to.as_ref() != Some(&scope.parent) || reply.is_some() => {
                    return refused("Address an ordinary question to the parent.");
                }
                TaskMessageKind::Question if !self.turn_working(&scope.parent)? => {
                    return refused(
                        "The parent has finished its turn and cannot answer. Continue without an answer, or put the question in your result.",
                    );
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
                    if messages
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
                let source = self.note_reader(&scope.sender.thread, scope.sender.turn)?;
                if let Some(source) = source
                    && Self::goal_notes_visible(&self.conn, source, &scope.sender.thread, unavailable)
                        .map_err(failed)? != Some(true)
                {
                    return refused(LOST_NOTE);
                }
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
                if let Some(source) = source {
                    self.save_message_sources(&scope.group, entry.id, source)?;
                }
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

    fn turn_working(&self, thread: &str) -> Result<bool, String> {
        self.conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM turns WHERE thread_id=?1 AND state='working')",
                [thread],
                |r| r.get(0),
            )
            .map_err(|e| format!("Could not check the parent’s turn: {e}"))
    }

    pub(crate) fn parent_history(&self, parent: &str, before: u64) -> Result<serde_json::Value, String> {
        let failed = |e| format!("Could not read the earlier turns: {e}");
        let mut query = self
            .conn
            .prepare(
                "SELECT turn_number,message,CASE WHEN EXISTS(SELECT 1 FROM goal_note_readers WHERE id=t.id)
                    THEN '' ELSE answer END AS shared_answer,sender FROM turns t
             WHERE thread_id=?1 AND turn_number<?2 AND state='done' AND NOT import_pending
               AND origin IS NULL AND shares IS NULL AND images IS NULL AND documents IS NULL
               AND length(CAST(message AS BLOB))+length(CAST(shared_answer AS BLOB))<=?3
               AND NOT EXISTS (SELECT 1 FROM requests q WHERE q.thread_id=t.thread_id AND q.turn_number=t.turn_number)
               AND NOT EXISTS (SELECT 1 FROM steers s WHERE s.thread_id=t.thread_id AND s.turn_number=t.turn_number)
             ORDER BY turn_number DESC LIMIT 8",
            )
            .map_err(failed)?;
        let mut history = Vec::new();
        let mut remaining = HISTORY_BYTES - "[]".len();
        let mut rows = query
            .query(params![parent, before as i64, HISTORY_BYTES as i64])
            .map_err(failed)?;
        while let Some(row) = rows.next().map_err(failed)? {
            let message: String = row.get(1).map_err(failed)?;
            let answer: String = row.get(2).map_err(failed)?;
            if [message.as_str(), answer.as_str()].into_iter().any(|text| {
                crate::fulcrum::strip_share_fences(text) != text || crate::store::contains_base64_png_payload(text)
            }) {
                continue;
            }
            let turn = row.get::<_, i64>(0).map_err(failed)?;
            let entry = match Self::read_sender(row, 3).map_err(failed)? {
                Some(sender) => serde_json::json!({
                    "turn":turn, "sender":sender, "message":message, "agent":answer
                }),
                None => serde_json::json!({"turn":turn, "person":message, "agent":answer}),
            };
            let size = crate::format::escape_prompt_json(&entry.to_string()).len() + usize::from(!history.is_empty());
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
