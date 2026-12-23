use super::Store;
use crate::excerpts;
use crate::harness::{ForkTurn, NativeFork, REVIEW_ACCESS};
use crate::store::{ReviewFolder, SideStart};
use crowbar_protocol::lever::{SideContext, SideOrigin, SideSource};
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

    pub(crate) fn side_link(&self, child: &str) -> Result<Option<(String, bool, String)>, String> {
        self.conn
            .prepare_cached("SELECT parent,independent,instance FROM thread_sides WHERE child=?1")
            .and_then(|mut q| q.query_row([child], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))))
            .optional()
            .map_err(failed)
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

    pub(crate) fn in_managed_copy(&self, thread: &str, cwd: &str) -> Result<bool, String> {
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
                   AND harness_instance=?4 AND session_instance=?4 AND model=?5 AND effort=?6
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

    pub(crate) fn side_folder_matches(&self, child: &str, folder: &ReviewFolder) -> Result<bool, String> {
        self.conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM thread_sides s JOIN threads c ON c.id=s.child
                 LEFT JOIN threads p ON p.id=s.parent WHERE c.id=?1 AND c.archived=0
                 AND c.cwd=s.cwd AND s.cwd=?2 AND same_folder(s.folder_id,?3) AND c.mode=s.access
                 AND c.harness_instance=s.instance AND c.session_instance=s.instance
                 AND c.model=s.model AND c.effort=s.effort AND c.project_choices IS NULL
                 AND (s.independent OR (p.archived=0 AND p.cwd=s.cwd AND p.project_id IS c.project_id
                 AND p.project_choices IS NULL AND p.project_state NOT IN ('opening','unavailable'))))",
                params![child, folder.cwd, folder.identity],
                |r| r.get(0),
            )
            .map_err(failed)
    }

    pub(crate) fn begin_side(&self, start: &SideStart<'_>, now: i64) -> Result<u64, String> {
        let source = &start.request.source;
        let mode = REVIEW_ACCESS.id();
        self.all_or_none("start Side", || {
            if !self.side_source_matches(source)? || self.draft_settled(&start.request.draft_key)? {
                return Err("The source or draft changed before Side could start.".into());
            }
            let history = self.side_history(&source.thread, start.parent_turn).map_err(failed)?;
            self.conn.execute(
                "INSERT INTO threads(id,title,cwd,project_id,project_state,harness_instance,harness_name,
                      session_instance,session_continuation_key,mode,model,effort,created_at,updated_at)
                 SELECT ?1,?2,cwd,project_id,project_state,harness_instance,harness_name,
                      harness_instance,session_continuation_key,?3,model,effort,?4,?4 FROM threads WHERE id=?5",
                params![start.child, start.title, mode, now, source.thread],
            ).map_err(failed)?;
            self.conn.execute(
                "INSERT INTO thread_sides(child,parent,parent_turn,instance,model,effort,cwd,folder_id,access,history,native_source)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,
                   (SELECT harness_session_id FROM threads JOIN turns ON thread_id=threads.id
                    WHERE threads.id=?2 AND turn_number=?3 AND state='done' AND ended_at IS NOT NULL))",
                params![start.child,source.thread,start.parent_turn as i64,source.instance,source.model,source.effort,
                        source.cwd,start.folder.identity,mode,history],
            ).map_err(failed)?;
            self.conn.execute(
                "INSERT INTO draft_sends(key,thread_id) VALUES(?1,?2)",
                params![start.request.draft_key,start.child],
            ).map_err(failed)?;
            self.create_turn(start.child, &start.request.text, None, None, now)
        })
    }

    fn side_history(&self, parent: &str, turn: u64) -> rusqlite::Result<String> {
        let mut query = self.conn.prepare(
            "SELECT turn_number,state,CASE WHEN origin IS NULL THEN substr(message,1,?3) ELSE '' END,
                    substr(answer,-?3)
             FROM turns WHERE thread_id=?1 AND turn_number<=?2 AND NOT import_pending
             ORDER BY turn_number DESC LIMIT 32",
        )?;
        let mut steers = self.conn.prepare(
            "SELECT substr(text,1,?3) FROM steers WHERE thread_id=?1 AND turn_number=?2 ORDER BY id DESC LIMIT 8",
        )?;
        let mut history = excerpts::SideHistory::default();
        let mut rows = query.query(params![parent, turn as i64, excerpts::MAX_HANDOFF_BYTES as i64])?;
        while let Some(row) = rows.next()? {
            let number = row.get::<_, i64>(0)?;
            let mut followups = steers
                .query_map(params![parent, number, 4096], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            followups.reverse();
            if !history.add(
                number as u64,
                &row.get::<_, String>(1)?,
                &row.get::<_, String>(2)?,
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
             AND context IS NULL AND shares IS NULL AND origin IS NULL AND images IS NULL AND documents IS NULL
             AND length(CAST(message AS BLOB)) + length(CAST(answer AS BLOB))<=?3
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

    pub(crate) fn side_prompt(&self, child: &str, native: bool) -> Result<Option<String>, String> {
        self.all_or_none("record Side context", || {
            let history = self
                .conn
                .query_row(
                    "SELECT history FROM thread_sides WHERE child=?1 AND context='checking'",
                    [child],
                    |r| r.get::<_, String>(0),
                )
                .optional()
                .map_err(failed)?;
            if history.is_some() {
                self.conn
                    .execute(
                        "UPDATE thread_sides SET context=?1,history=NULL,native_source=NULL WHERE child=?2",
                        params![if native { "native" } else { "handoff" }, child],
                    )
                    .map_err(failed)?;
            }
            Ok(history.filter(|_| !native))
        })
    }

    pub(crate) fn promote_side(&self, child: &str, parent: &str) -> Result<bool, String> {
        self.conn.execute(
            "UPDATE thread_sides AS s SET independent=1 WHERE child=?1 AND parent=?2 AND NOT independent AND access=?3
             AND EXISTS(SELECT 1 FROM threads c WHERE c.id=s.child AND c.archived=0 AND c.cwd=s.cwd
                 AND c.mode=s.access AND c.model=s.model AND c.effort=s.effort AND c.harness_instance=s.instance)",
            params![child,parent,REVIEW_ACCESS.id()],
        ).map(|n| n==1).map_err(failed)
    }
}
