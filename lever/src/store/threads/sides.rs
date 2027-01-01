use super::{IN_PLACE, Store};
use crate::excerpts;
use crate::harness::{ForkTurn, NativeFork, kept_access};
use crate::store::{AttachedDelegate, HandoffKind, MessageSource, NoteInput, PriorMessage, SideLink, SideStart};
use crowbar_protocol::lever::{AccessMode, SideContext, SideOrigin, SideSource};
use rusqlite::{OptionalExtension, Row, params};
use std::path::Path;

pub(super) fn origin(row: &Row<'_>) -> rusqlite::Result<Option<SideOrigin>> {
    let Some(thread) = row.get("side_parent")? else {
        return Ok(None);
    };
    Ok(Some(SideOrigin {
        thread,
        turn: row.get::<_, i64>("side_turn")? as u64,
        independent: row.get("side_independent")?,
        context: match row.get::<_, String>("side_context")?.as_str() {
            "native" => SideContext::Native,
            "handoff" => SideContext::Handoff,
            _ => SideContext::Checking,
        },
    }))
}

fn failed(e: rusqlite::Error) -> String {
    format!("Could not check the Side thread: {e}")
}

fn message_source(row: &Row<'_>) -> rusqlite::Result<MessageSource> {
    Ok(MessageSource {
        turn_id: row.get(0)?,
        input: row.get::<_, Option<i64>>(1)?.map(NoteInput),
    })
}

const BEFORE_MOVE: &str = "CASE WHEN p.session_instance IS NOT NULL AND p.harness_instance IS NOT p.session_instance THEN p.pre_move_mode END";

const PLANS: &str = "planning_session IS NOT NULL
    AND planning_session=coalesce(nullif(harness_session_id,''),planning_session)";

impl Store {
    pub(crate) fn side_origin(&self, child: &str) -> Result<Option<SideOrigin>, String> {
        self.conn
            .prepare_cached(
                "SELECT parent AS side_parent,parent_turn AS side_turn,independent AS side_independent,
                        context AS side_context FROM thread_sides WHERE child=?1",
            )
            .and_then(|mut q| q.query_row([child], origin))
            .optional()
            .map(Option::flatten)
            .map_err(failed)
    }

    pub(crate) fn side_link(&self, child: &str) -> Result<Option<SideLink>, String> {
        self.side_links("s.child=?1", [child]).map(|mut links| links.pop())
    }

    pub(crate) fn delegate_link(&self, child: &str) -> Result<Option<SideLink>, String> {
        self.delegate_links("t.child_thread=?1", [child])
            .map(|mut links| links.pop())
    }

    /// Children to check again since this was last asked: those that were
    /// restored, and those whose parent's access, folder or harness changed.
    pub(crate) fn take_delegates_to_keep(&self) -> Result<Vec<SideLink>, String> {
        let failed = |e| format!("could not check the parents that changed: {e}");
        let changed = self
            .conn
            .prepare_cached("SELECT 1 FROM delegates_to_check LIMIT 1")
            .and_then(|mut q| q.exists([]))
            .map_err(failed)?;
        if !changed {
            return Ok(Vec::new());
        }
        let links = self.delegate_links(
            "NOT c.archived AND c.id IN (
                 WITH RECURSIVE changed(id) AS (
                     SELECT id FROM delegates_to_check
                     UNION
                     SELECT b.child_thread FROM changed p JOIN task_groups o ON o.parent_thread=p.id
                       JOIN tasks b ON b.group_id=o.id
                      WHERE b.child_thread IS NOT NULL
                        AND NOT EXISTS (SELECT 1 FROM promotions WHERE child_thread=b.child_thread)
                 )
                 SELECT id FROM changed)",
            [],
        )?;
        self.conn
            .execute("DELETE FROM delegates_to_check", [])
            .map_err(failed)?;
        Ok(links)
    }

    fn delegate_links(&self, which: &str, params: impl rusqlite::Params) -> Result<Vec<SideLink>, String> {
        self.conn
            .prepare_cached(&format!(
                "SELECT c.id,g.parent_thread,t.instance,c.mode,t.chosen,p.mode,
                        coalesce(p.archived,0),{IN_PLACE},c.archived,{BEFORE_MOVE},
                        p.session_instance,coalesce((SELECT {PLANS} FROM threads WHERE id=p.id),0),
                        EXISTS(SELECT 1 FROM meta WHERE key='unreviewed_delegates:'||p.id AND value='yes'),
                        EXISTS(SELECT 1 FROM meta WHERE key='received_unreviewed:'||p.id AND value='yes')
                 FROM task_groups g JOIN tasks t ON t.group_id=g.id JOIN threads c ON c.id=t.child_thread
                 LEFT JOIN threads p ON p.id=g.parent_thread
                 WHERE t.limited_to='parent' AND {which}
                   AND NOT EXISTS (SELECT 1 FROM promotions WHERE child_thread=c.id)
                   AND NOT EXISTS (SELECT 1 FROM tasks later WHERE later.child_thread=c.id AND later.child_turn>t.child_turn)"
            ))
            .and_then(|mut q| {
                q.query_map(params, |r| {
                    let mode: String = r.get(3)?;
                    Ok(SideLink {
                        side: r.get(0)?,
                        parent: r.get(1)?,
                        instance: r.get(2)?,
                        independent: false,
                        own_mode: r.get::<_, Option<String>>(4)?.unwrap_or_else(|| mode.clone()),
                        mode,
                        parent_mode: r.get(5)?,
                        before_move: r.get(9)?,
                        parent_archived: r.get(6)?,
                        same_folder: r.get(7)?,
                        archived: r.get(8)?,
                        parent_session: r.get(10)?,
                        parent_plans: r.get(11)?,
                        parent_allows_unreviewed: r.get(12)?,
                        parent_received_unreviewed: r.get(13)?,
                        delegate: true,
                    })
                })?
                .collect()
            })
            .map_err(|e| format!("could not check the children at work: {e}"))
    }

    pub(crate) fn delegate_links_of(&self, children: &[&str]) -> Result<Vec<SideLink>, String> {
        let children = serde_json::to_string(children).map_err(|e| e.to_string())?;
        self.delegate_links("t.child_thread IN (SELECT value FROM json_each(?1))", [children])
    }

    pub(crate) fn attached_delegates(&self) -> Result<Vec<AttachedDelegate>, String> {
        self.conn
            .prepare(
                "SELECT t.child_thread,g.parent_thread,CASE WHEN t.ended_at IS NULL THEN g.parent_turn END
                 FROM tasks t JOIN task_groups g ON g.id=t.group_id
                 WHERE t.child_thread IS NOT NULL
                   AND NOT EXISTS (SELECT 1 FROM promotions WHERE child_thread=t.child_thread)
                   AND NOT EXISTS (SELECT 1 FROM tasks later
                       WHERE later.child_thread=t.child_thread AND later.child_turn>t.child_turn)",
            )
            .and_then(|mut q| {
                q.query_map([], |row| {
                    Ok(AttachedDelegate {
                        child: row.get(0)?,
                        parent: row.get(1)?,
                        given_in: row.get::<_, Option<i64>>(2)?.map(|turn| turn as u64),
                    })
                })?
                .collect()
            })
            .map_err(failed)
    }

    pub(crate) fn sides_to_keep(&self) -> Result<Vec<SideLink>, String> {
        self.side_links("NOT s.independent OR s.chosen IS NOT NULL", [])
    }

    fn side_links(&self, which: &str, params: impl rusqlite::Params) -> Result<Vec<SideLink>, String> {
        self.conn
            .prepare_cached(&format!(
                "SELECT s.child,s.parent,s.instance,s.independent,c.mode,
                        s.chosen,p.mode,coalesce(p.archived,0),coalesce(p.cwd=c.cwd,0),c.archived,{BEFORE_MOVE},
                        p.session_instance,coalesce((SELECT {PLANS} FROM threads WHERE id=p.id),0)
                 FROM thread_sides s JOIN threads c ON c.id=s.child LEFT JOIN threads p ON p.id=s.parent WHERE {which}"
            ))
            .and_then(|mut q| {
                q.query_map(params, |r| {
                    let mode: String = r.get(4)?;
                    Ok(SideLink {
                        side: r.get(0)?,
                        parent: r.get(1)?,
                        instance: r.get(2)?,
                        independent: r.get(3)?,
                        own_mode: r.get::<_, Option<String>>(5)?.unwrap_or_else(|| mode.clone()),
                        mode,
                        parent_mode: r.get(6)?,
                        parent_archived: r.get(7)?,
                        same_folder: r.get(8)?,
                        archived: r.get(9)?,
                        before_move: r.get(10)?,
                        parent_session: r.get(11)?,
                        parent_plans: r.get(12)?,
                        parent_allows_unreviewed: false,
                        parent_received_unreviewed: false,
                        delegate: false,
                    })
                })?
                .collect()
            })
            .map_err(failed)
    }

    pub(crate) fn attached_sides(&self) -> Result<Vec<(String, String)>, String> {
        self.conn
            .prepare("SELECT child,parent FROM thread_sides WHERE independent=0")
            .and_then(|mut q| {
                q.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                    .collect::<rusqlite::Result<_>>()
            })
            .map_err(failed)
    }

    pub(crate) fn set_side_mode(&self, child: &str, mode: &str, own: &str, now: i64) -> Result<(), String> {
        self.all_or_none("limit Side access", || {
            self.conn
                .execute(
                    "UPDATE threads SET mode=?1,updated_at=?2 WHERE id=?3",
                    params![mode, now, child],
                )
                .and_then(|_| {
                    self.conn.execute(
                        "UPDATE thread_sides SET chosen=nullif(?1,?2) WHERE child=?3",
                        params![own, mode, child],
                    )
                })
                .and_then(|_| {
                    self.conn.execute(
                        "UPDATE tasks SET chosen=nullif(?1,?2) WHERE child_thread=?3
                         AND child_turn=(SELECT max(child_turn) FROM tasks WHERE child_thread=?3)",
                        params![own, mode, child],
                    )
                })
                .map(|_| ())
                .map_err(failed)
        })
    }

    /// Forgets the wider mode a thread would return to, since the person chose
    /// the one it has.
    pub(crate) fn forget_side_choice(&self, child: &str) -> Result<(), String> {
        for forget in [
            "UPDATE thread_sides SET chosen=NULL WHERE child=?1",
            "UPDATE tasks SET chosen=NULL WHERE child_thread=?1 AND chosen IS NOT NULL",
        ] {
            self.conn
                .prepare_cached(forget)
                .and_then(|mut q| q.execute([child]))
                .map_err(failed)?;
        }
        Ok(())
    }

    pub(super) fn keep_side_choice(&self, child: &str, before: AccessMode, now: AccessMode) -> Result<(), String> {
        let chosen: Vec<String> = self
            .conn
            .prepare_cached(
                "SELECT chosen FROM thread_sides WHERE child=?1 AND chosen IS NOT NULL
                 UNION SELECT chosen FROM tasks WHERE child_thread=?1 AND chosen IS NOT NULL",
            )
            .and_then(|mut q| q.query_map([child], |row| row.get(0))?.collect())
            .map_err(failed)?;
        for own in chosen {
            let kept = AccessMode::parse(&own)
                .and_then(|own| kept_access(own, before, now))
                .map(AccessMode::id);
            for keep in [
                "UPDATE thread_sides SET chosen=?1 WHERE child=?2 AND chosen=?3",
                "UPDATE tasks SET chosen=?1 WHERE child_thread=?2 AND chosen=?3",
            ] {
                self.conn
                    .prepare_cached(keep)
                    .and_then(|mut q| q.execute(params![kept, child, own]))
                    .map_err(failed)?;
            }
        }
        Ok(())
    }

    pub(crate) fn set_planning(&self, thread: &str, session: Option<&str>) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE threads SET planning_session=?1 WHERE id=?2",
                params![session, thread],
            )
            .map(|_| ())
            .map_err(|e| format!("could not record planning: {e}"))
    }

    pub(crate) fn planning(&self, thread: &str) -> Result<bool, String> {
        self.conn
            .prepare_cached(&format!("SELECT {PLANS} FROM threads WHERE id=?1"))
            .and_then(|mut q| q.query_row([thread], |r| r.get(0)))
            .optional()
            .map(Option::unwrap_or_default)
            .map_err(|e| format!("could not read planning: {e}"))
    }

    pub(crate) fn last_turn_mode(&self, thread: &str) -> Result<Option<String>, String> {
        self.conn
            .query_row(
                "SELECT mode FROM turns WHERE thread_id=?1 AND turn_number=(
                     SELECT turn_number FROM thread_activity WHERE thread_id=?1)",
                [thread],
                |r| r.get(0),
            )
            .optional()
            .map(Option::flatten)
            .map_err(|e| format!("could not read the mode of the last turn: {e}"))
    }

    pub(crate) fn prior_side_message(
        &self,
        side: &str,
        turn: u64,
        parent: &str,
        text: &str,
    ) -> Result<Option<PriorMessage>, String> {
        self.conn
            .query_row(
                "WITH request AS (
                   SELECT id FROM turns WHERE thread_id=?1 AND turn_number<=?2
                     AND turn_number>coalesce((SELECT max(turn_number) FROM turns
                         WHERE thread_id=?1 AND turn_number<?2 AND state='done'),0))
                 SELECT turn_number,NULL,state FROM turns
                  WHERE thread_id=?3 AND message=?4 AND sent_by IN request
                    AND (state='working' OR prompted)
                 UNION ALL
                 SELECT turn_number,NULL,'steered' FROM steers
                  WHERE thread_id=?3 AND text=?4 AND sent_by IN request
                 UNION ALL
                 SELECT NULL,id,state FROM queued
                  WHERE thread_id=?3 AND text=?4 AND sent_by IN request AND state NOT IN ('dropped','removed')
                 LIMIT 1",
                params![side, turn as i64, parent, text],
                |r| {
                    Ok(PriorMessage {
                        turn: r.get::<_, Option<i64>>(0)?.map(|n| n as u64),
                        queued: r.get(1)?,
                        state: r.get(2)?,
                    })
                },
            )
            .optional()
            .map_err(failed)
    }

    pub(crate) fn auto_dispatch(&self, thread: &str, turn: u64) -> Result<(), String> {
        let (sent, reason): (bool, Option<String>) = self
            .conn
            .query_row(
                "SELECT prompted,error FROM turns WHERE thread_id=?1 AND turn_number=?2",
                params![thread, turn as i64],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .map_err(|_| "Could not verify that the harness accepted Auto.".to_owned())?;
        sent.then_some(())
            .ok_or_else(|| reason.unwrap_or_else(|| "Work stopped before the message was sent.".into()))
    }

    pub(crate) fn prompt_sent(&self, thread: &str, turn: u64) -> Result<(), String> {
        let refresh = self.conn.execute(
            "INSERT OR IGNORE INTO changed_waits SELECT t.id FROM tasks t
             JOIN turns c ON c.thread_id=t.child_thread AND c.turn_number=?2
             WHERE t.child_thread=?1 AND t.ended_at IS NULL AND NOT c.prompted",
            params![thread, turn as i64],
        );
        self.conn
            .execute(
                "UPDATE turns SET prompted=1 WHERE thread_id=?1 AND turn_number=?2 AND
                 (sent_by IS NOT NULL OR origin='assignment' OR EXISTS(SELECT 1 FROM goal_turns WHERE thread=?1 AND turn=?2)
                  OR EXISTS(SELECT 1 FROM task_input_turns WHERE turn=turns.id)
                  OR EXISTS(SELECT 1 FROM reminder_attempts WHERE turn=turns.id AND attempted)
                  OR origin='wait' AND EXISTS(SELECT 1 FROM thread_moves m JOIN promotions p ON p.child_thread=m.thread_id
                                             WHERE m.thread_id=?1 AND m.turn_number=?2 AND NOT m.failed)
                  OR EXISTS(SELECT 1 FROM tasks WHERE child_thread=?1 AND ended_at IS NULL)
                  OR mode IN ('auto',?3) AND turn_number=1 AND EXISTS(SELECT 1 FROM thread_launches WHERE thread=?1)
                  OR from_person AND EXISTS(SELECT 1 FROM goal_handoffs d WHERE d.thread=?1
                            AND (d.delivery_turn=?2 OR d.delivery_turn IS NULL)))",
                params![thread, turn as i64, crowbar_protocol::lever::AccessMode::AUTO.id()],
            )
            .map_err(|e| format!("could not record that the message was sent: {e}"))?;
        refresh
            .map(drop)
            .map_err(|e| format!("could not refresh the assignment after sending: {e}"))
    }

    pub(crate) fn sent_by(&self, thread: &str, turn: u64) -> Result<Option<MessageSource>, String> {
        self.conn
            .query_row(
                "SELECT sent_by,sent_input FROM turns WHERE thread_id=?1 AND turn_number=?2 AND sent_by IS NOT NULL",
                params![thread, turn as i64],
                message_source,
            )
            .optional()
            .map_err(|e| format!("could not find who sent the message: {e}"))
    }

    pub(crate) fn message_source(&self, thread: &str, turn: u64) -> Result<Option<MessageSource>, String> {
        self.conn
            .query_row(
                "SELECT id,(SELECT max(id) FROM goal_note_inputs WHERE turn_id=t.id)
                 FROM turns t WHERE thread_id=?1 AND turn_number=?2",
                params![thread, turn as i64],
                message_source,
            )
            .optional()
            .map_err(|e| format!("could not find the turn: {e}"))
    }

    pub(crate) fn has_attached_side(&self, parent: &str) -> Result<bool, String> {
        self.conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM thread_sides s JOIN threads c ON c.id=s.child
                 WHERE s.parent=?1 AND s.independent=0 AND c.archived=0)",
                [parent],
                |r| r.get(0),
            )
            .map_err(failed)
    }

    pub(crate) fn in_managed_copy(&self, thread: Option<&str>, cwd: &str) -> Result<bool, String> {
        let copies = self.copies_directory().map_err(|e| e.message().to_owned())?;
        let (owner, recorded) = self
            .conn
            .query_row(
                "SELECT copy_id IS NOT NULL,cwd FROM threads WHERE id=?1",
                [thread],
                |r| Ok((r.get::<_, bool>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()
            .map_err(failed)?
            .unwrap_or_default();
        Ok(owner
            || [cwd, recorded.as_str()]
                .iter()
                .any(|path| Path::new(path).starts_with(&copies)))
    }

    pub(crate) fn side_source_matches(&self, source: &SideSource) -> Result<bool, String> {
        self.conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM threads t
                 WHERE id=?1 AND archived=0 AND NOT needs_history AND NOT needs_handoff
                   AND cwd=?2 AND project_id IS ?3 AND project_choices IS NULL
                   AND (project_state IN ('matched','chosen') OR (project_state='pending' AND project_id IS NULL))
                   AND harness_instance=?4 AND session_instance=?4
                   AND coalesce(model,'')=?5 AND coalesce(effort,'')=?6
                   AND harness_session_id<>'' AND NOT EXISTS(SELECT 1 FROM thread_sides WHERE child=t.id)
                   AND NOT EXISTS(SELECT 1 FROM tasks WHERE child_thread=t.id)
                   AND NOT EXISTS(SELECT 1 FROM promotions WHERE child_thread=t.id))",
                params![
                    source.thread,
                    source.cwd,
                    source.project,
                    source.instance,
                    source.model,
                    source.effort
                ],
                |row| row.get(0),
            )
            .map_err(failed)
    }

    pub(crate) fn begin_side(&self, start: &SideStart<'_>, now: i64) -> Result<u64, String> {
        let source = &start.request.source;
        let mode = start.mode;
        self.all_or_none("start Side", || {
            if !self.side_source_matches(source)? || self.draft_settled(&start.request.draft_key)? {
                return Err("The source or draft changed before Side could start.".into());
            }
            let history = self.side_history(&source.thread, start.parent_turn).map_err(failed)?;
            self.conn
                .execute(
                    "INSERT INTO threads(id,title,cwd,project_id,project_state,harness_instance,harness_name,
                      session_instance,session_continuation_key,mode,model,effort,created_at,updated_at,
                      needs_handoff,handoff_kind)
                 SELECT ?1,?2,cwd,project_id,project_state,harness_instance,harness_name,
                      harness_instance,session_continuation_key,?3,model,effort,?4,?4,1,?6 FROM threads WHERE id=?5",
                    params![
                        start.child,
                        start.title,
                        mode,
                        now,
                        source.thread,
                        HandoffKind::Side.as_str()
                    ],
                )
                .map_err(failed)?;
            self.conn
                .execute(
                    "INSERT INTO thread_sides(child,parent,parent_turn,instance,cwd,history,native_source)
                 VALUES(?1,?2,?3,?4,?5,?6,
                   (SELECT harness_session_id FROM threads JOIN turns ON thread_id=threads.id
                    WHERE threads.id=?2 AND turn_number=?3 AND state='done' AND ended_at IS NOT NULL))",
                    params![
                        start.child,
                        source.thread,
                        start.parent_turn as i64,
                        source.instance,
                        source.cwd,
                        history
                    ],
                )
                .map_err(failed)?;
            if let Some((copy, folder)) = start.copy {
                self.share_copy_folder(start.child, &source.cwd, copy, folder)
                    .map_err(failed)?;
            }
            self.inherit_access(start.child, &source.thread)?;
            self.conn
                .execute(
                    "INSERT INTO draft_sends(key,thread_id) VALUES(?1,?2)",
                    params![start.request.draft_key, start.child],
                )
                .map_err(failed)?;
            let turn = self.create_turn(start.child, &start.request.text, None, now)?;
            if start.request.has_quotes {
                self.mark_turn_quotes(start.child, turn)?;
            }
            self.person_wrote(start.child, turn, None)?;
            Ok(turn)
        })
    }

    fn side_history(&self, parent: &str, turn: u64) -> rusqlite::Result<String> {
        let mut query = self.conn.prepare(
            "SELECT turn_number,state,CASE WHEN sent_input IS NULL AND (origin IS NULL OR (origin='launch' AND sender IS NOT NULL))
                        THEN substr(message,1,?3) ELSE '' END,
                    CASE WHEN EXISTS(SELECT 1 FROM goal_note_readers WHERE id=turns.id)
                         THEN '' ELSE substr(reply,-?3) END,sender
             FROM live_turns turns WHERE thread_id=?1 AND turn_number<=?2 AND NOT import_pending
             ORDER BY turn_number DESC LIMIT 32",
        )?;
        let mut steers = self.conn.prepare(
            "SELECT substr(text,1,?3),sender FROM steers WHERE thread_id=?1 AND turn_number=?2 AND sent_input IS NULL ORDER BY id DESC LIMIT 8",
        )?;
        let mut history = excerpts::SideHistory::default();
        let mut rows = query.query(params![parent, turn as i64, excerpts::MAX_HANDOFF_BYTES as i64])?;
        while let Some(row) = rows.next()? {
            let number = row.get::<_, i64>(0)?;
            let followups = steers
                .query_map(params![parent, number, 4096], |r| {
                    Ok((r.get::<_, String>(0)?, Self::read_sender(r, 1)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            if !history.add(
                number as u64,
                &row.get::<_, String>(1)?,
                &row.get::<_, String>(2)?,
                Self::read_sender(row, 4)?.as_ref(),
                &row.get::<_, String>(3)?,
                &followups,
            ) {
                break;
            }
        }
        Ok(history.finish())
    }

    pub(crate) fn native_side(&self, child: &str, instance: &str) -> rusqlite::Result<Option<NativeFork>> {
        let Some((parent, boundary, session, continuation_key)) = self.conn.query_row(
            "SELECT p.id,s.parent_turn,p.harness_session_id,p.session_continuation_key FROM thread_sides s
             JOIN threads p ON p.id=s.parent JOIN threads c ON c.id=s.child
             WHERE s.child=?1 AND s.context='checking' AND s.parent_turn BETWEEN 1 AND 32 AND p.archived=0
               AND c.harness_session_id IS NULL AND p.harness_instance=?2 AND p.session_instance=?2
               AND p.session_continuation_key<>'' AND c.session_continuation_key=p.session_continuation_key
               AND p.harness_session_id=s.native_source AND p.harness_session_id<>'' AND p.project_id IS c.project_id AND p.cwd=c.cwd
               AND NOT p.needs_handoff AND NOT p.needs_history AND p.project_choices IS NULL",
            params![child,instance],
            |r| Ok((r.get::<_,String>(0)?, r.get::<_,i64>(1)?,r.get(2)?,r.get(3)?)),
        ).optional()? else {
            return Ok(None);
        };
        let mut query = self.conn.prepare(
            "SELECT continuation_ref,message,answer FROM turns t WHERE thread_id=?1 AND turn_number BETWEEN 1 AND ?2
             AND state='done' AND ended_at IS NOT NULL AND NOT import_pending AND continuation_ref<>''
             AND shares IS NULL AND origin IS NULL AND sender IS NULL AND images IS NULL AND documents IS NULL
             AND length(CAST(message AS BLOB)) + length(CAST(answer AS BLOB))<=?3
             AND NOT EXISTS(SELECT 1 FROM goal_note_readers WHERE id=t.id)
             AND NOT EXISTS(SELECT 1 FROM steers WHERE thread_id=t.thread_id AND turn_number=t.turn_number)
             AND NOT EXISTS(SELECT 1 FROM acts WHERE thread_id=t.thread_id AND turn_number=t.turn_number)
             ORDER BY turn_number",
        )?;
        let mut budget = excerpts::MAX_HANDOFF_BYTES;
        let rows = query.query_map(params![parent, boundary, budget as i64], |r| {
            Ok(ForkTurn {
                reference: r.get(0)?,
                message: r.get(1)?,
                answer: r.get(2)?,
            })
        })?;
        let mut turns = Vec::new();
        for row in rows {
            let row = row?;
            let Some(left) = budget.checked_sub(row.message.len() + row.answer.len()) else {
                return Ok(None);
            };
            budget = left;
            turns.push(row);
        }
        Ok((turns.len() == boundary as usize).then_some(NativeFork {
            session,
            continuation_key,
            turns,
            known_sessions: None,
        }))
    }

    pub(crate) fn side_history_for(&self, child: &str) -> Result<Option<String>, String> {
        self.conn
            .query_row(
                "SELECT history FROM thread_sides WHERE child=?1 AND context='checking'",
                [child],
                |r| r.get::<_, Option<String>>(0),
            )
            .optional()
            .map(Option::flatten)
            .map_err(failed)
    }

    pub(super) fn settle_side(&self, child: &str, native: bool) -> rusqlite::Result<bool> {
        self.conn
            .execute(
                "UPDATE thread_sides SET context=?1,history=NULL,native_source=NULL WHERE child=?2 AND context='checking'",
                params![if native { "native" } else { "handoff" }, child],
            )
            .map(|n| n == 1)
    }

    pub(crate) fn side_prompt(&self, child: &str) -> Result<Option<String>, String> {
        self.all_or_none("record Side context", || {
            let history = self.side_history_for(child)?;
            self.settle_side(child, false).map_err(failed)?;
            Ok(history)
        })
    }

    pub(crate) fn promote_side(&self, child: &str, parent: &str, mode: &str, over: &[String]) -> Result<bool, String> {
        self.all_or_none("make Side independent", || {
            let promoted = self.conn.execute(
                "UPDATE thread_sides AS s SET independent=1,chosen=(SELECT nullif(?3,mode) FROM threads WHERE id=s.child)
                 WHERE child=?1 AND parent=?2 AND NOT independent
                 AND EXISTS(SELECT 1 FROM threads c WHERE c.id=s.child AND c.archived=0 AND c.cwd=s.cwd)",
                params![child,parent,mode],
            ).map_err(failed)? == 1;
            if promoted {
                self.forget_these_waiting_modes(child, over)?;
            }
            Ok(promoted)
        })
    }
}
