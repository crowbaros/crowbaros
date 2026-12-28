use super::{ProjectCopy, ProjectError, Store, invalid};
use crate::project::recovery::integration::{Assignment, Source};
use crowbar_protocol::lever::{CopyStart, INTEGRATION_STALE};
use rusqlite::{OptionalExtension, params};
use std::collections::BTreeSet;

impl Store {
    pub(crate) fn integration_later_work(
        &self,
        project: &str,
        copy: &str,
        path: &str,
        watermark: i64,
        task: Option<&str>,
    ) -> Result<bool, ProjectError> {
        Ok(self.conn.query_row(
            "SELECT EXISTS(
               SELECT 1 FROM turns later JOIN threads h ON h.id=later.thread_id
               LEFT JOIN turn_changes edits ON edits.turn_id=later.id AND edits.project=?2
               WHERE later.id>?1 AND h.project_id=?2 AND (h.copy_id=?3 OR h.cwd=?4)
                 AND (edits.files IS NULL OR edits.incomplete
                      OR NOT edits.project_unchanged OR edits.file_count>0)
                 AND (?5 IS NULL OR NOT EXISTS(
                     SELECT 1 FROM goal_turns w
                     WHERE w.thread=later.thread_id AND w.turn=later.turn_number
                       AND w.assignment IS NOT NULL AND w.assignment<>?5))
             )",
            params![watermark, project, copy, path, task],
            |row| row.get(0),
        )?)
    }

    pub(crate) fn integration_source(&self, copy: &ProjectCopy, users: &[String]) -> Result<Source, ProjectError> {
        if *self.managed_copy(&copy.project, &copy.id)? != *copy {
            return Err(invalid(INTEGRATION_STALE));
        }
        let thread = self
            .conn
            .query_row("SELECT id FROM threads WHERE copy_id=?1", [&copy.id], |row| {
                row.get::<_, String>(0)
            })
            .optional()?;
        if let Some(owner) = &thread
            && self.thread_copy(owner)?.as_deref() != Some(copy)
        {
            return Err(invalid(INTEGRATION_STALE));
        }
        let first_turn = self
            .conn
            .query_row(
                "SELECT r.point FROM recovery_points r JOIN turns w ON w.id=r.turn_id
             WHERE r.project=?1 AND w.thread_id=?2 AND w.turn_number=1",
                params![copy.project, thread],
                |row| row.get(0),
            )
            .optional()?;
        let other_acts = self.conn.query_row(
            "SELECT count(*) FROM acts WHERE thread_id IN (SELECT value FROM json_each(?1))
             AND kind NOT IN ('read','edit','search','think')",
            [super::encode(&users)?],
            |row| row.get(0),
        )?;
        let turn_watermark = self.conn.query_row(
            "SELECT coalesce(max(t.id),0) FROM turns t JOIN threads h ON h.id=t.thread_id
             WHERE h.project_id=?1 AND (h.copy_id=?2 OR h.cwd=?3)",
            params![copy.project, copy.id, copy.working.path],
            |row| row.get(0),
        )?;
        let mut assignment = self.conn.query_row(
            "SELECT t.id,g.parent_thread,w.id,r.point,t.files,
                t.state='done' AND t.limited_to='parent' AND w.state='done' AND w.stop_when IS NULL
                AND g.stopped=0 AND g.delivery NOT IN ('held','suppressed') AND NOT g.on_hold
                AND NOT child.archived AND NOT parent.archived AND parent.project_id=?3
                AND child.cwd=?4 AND parent.cwd=?5 AND t.cwd=?5 AND g.folder_id=?6
                AND t.copy->>'$.copy_path'=?4 AND t.copy->>'$.copy_source'=?5
                AND NOT EXISTS (SELECT 1 FROM promotions WHERE child_thread=child.id)
                AND NOT w.incomplete AND t.child_turn=1 AND t.starts=1 AND g.within_task IS NULL
                AND NOT EXISTS (SELECT 1 FROM turns later WHERE later.thread_id=child.id AND later.id>w.id)
                AND NOT EXISTS (SELECT 1 FROM tasks sibling JOIN task_groups other ON other.id=sibling.group_id
                    WHERE sibling.id<>t.id AND (sibling.group_id=g.id OR sibling.child_thread=child.id
                      OR (other.parent_thread=g.parent_thread AND other.parent_turn=g.parent_turn AND sibling.copy IS NOT NULL)))
                AND start.stop_when IS NULL AND start.state IN ('working','done')
                AND (start.origin IS NULL OR start.origin IN ('harness','task-result'))
                AND EXISTS (SELECT 1 FROM turns active WHERE active.thread_id=g.parent_thread AND active.state='working'
                    AND active.stop_when IS NULL AND (active.turn_number IN (g.parent_turn,g.return_turn,t.return_turn)
                      OR active.origin='harness' AND active.continues IN (g.parent_turn,g.return_turn,t.return_turn))),
                t.access,w.mode,start.mode
             FROM tasks t JOIN task_groups g ON g.id=t.group_id JOIN threads parent ON parent.id=g.parent_thread
             JOIN turns start ON start.thread_id=g.parent_thread AND start.turn_number=g.parent_turn
             JOIN threads child ON child.id=t.child_thread
             JOIN turns w ON w.thread_id=child.id AND w.turn_number=t.child_turn
             LEFT JOIN recovery_points r ON r.turn_id=w.id AND r.project=?3
             WHERE t.copy->>'$.copy_id'=?1 AND child.id=?2 ORDER BY t.child_turn DESC LIMIT 1",
            params![copy.id, thread, copy.project, copy.working.path, copy.source.path, copy.source.identity],
            |row| {
                let files: Option<String> = row.get(4)?;
                let expected = files.as_deref().and_then(|value| serde_json::from_str(value).ok()).unwrap_or_default();
                let data = Assignment {
                    task: row.get(0)?, parent: row.get(1)?, turn_id: row.get(2)?,
                    point: row.get::<_, Option<String>>(3)?.unwrap_or_default(),
                    expected, reported: BTreeSet::new(),
                    automatic: row.get::<_, Option<bool>>(5)?.unwrap_or(false)
                        && (6usize..=8).all(|column| row.get::<_,String>(column)
                            .is_ok_and(|mode| crowbar_protocol::lever::same_access(&mode, "full-access")))
                        && users.len() == 1 && copy.from.as_slice() == std::slice::from_ref(&copy.source) && copy.start == CopyStart::Current,
                };
                Ok(data)
            }
        ).optional()?;
        if let Some(task) = &mut assignment
            && task.automatic
        {
            let mut query = self.conn.prepare_cached(
                "SELECT path FROM recovery_edits WHERE turn_id=?1 GROUP BY path HAVING min(certain)=1 LIMIT 1024",
            )?;
            task.reported = query
                .query_map([task.turn_id], |row| row.get(0))?
                .collect::<rusqlite::Result<_>>()?;
        }
        Ok(Source {
            copy: copy.clone(),
            thread,
            first_turn,
            assignment,
            other_acts,
            turn_watermark,
        })
    }
}
