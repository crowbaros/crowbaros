use super::{InputOwner, StoppedGroupInputs, Store, TaskChild, TaskSummary};
use crowbar_protocol::lever::{PauseState, TaskPause};
use rusqlite::OptionalExtension;

fn failed(e: rusqlite::Error) -> String {
    format!("could not check the group pause: {e}")
}

pub(super) fn summary(row: &rusqlite::Row<'_>, attached: bool, waiting: bool) -> rusqlite::Result<Option<TaskPause>> {
    let Some(revision) = row.get::<_, Option<i64>>("pause_revision")? else {
        return Ok(None);
    };
    let inherited = row.get::<_, Option<bool>>("inherited_pause")?;
    let state = if inherited.is_none() {
        PauseState::Released
    } else if row.get::<_, bool>("desktop_running")? {
        PauseState::Finishing
    } else if row.get::<_, bool>("desktop_ask")? {
        PauseState::Desktop
    } else if !attached && waiting {
        PauseState::Waiting
    } else if !attached {
        PauseState::Paused
    } else if row.get::<_, bool>("external_work")? {
        PauseState::Unsupported
    } else if row.get::<_, bool>("finishing")? {
        PauseState::Finishing
    } else if row.get::<_, bool>("in_flight")? {
        PauseState::Unsupported
    } else if waiting {
        PauseState::Waiting
    } else {
        PauseState::Paused
    };
    Ok(Some(TaskPause {
        revision: revision as u64,
        state,
        inherited: inherited.unwrap_or(false),
    }))
}

impl Store {
    pub(crate) fn group_paused(&self, group: &str) -> Result<bool, String> {
        self.conn
            .prepare_cached("SELECT 1 FROM paused_groups WHERE id=?1")
            .and_then(|mut query| query.exists([group]))
            .map_err(failed)
    }

    pub(crate) fn wait_paused(&self, id: &str) -> Result<bool, String> {
        self.conn
            .prepare_cached("SELECT 1 FROM paused_waits WHERE id=?1")
            .and_then(|mut query| query.exists([id]))
            .map_err(failed)
    }

    pub(crate) fn assignment_paused(&self, thread: &str) -> Result<bool, String> {
        self.conn
            .prepare_cached("SELECT 1 FROM paused_assignments WHERE child_thread=?1")
            .and_then(|mut query| query.exists([thread]))
            .map_err(failed)
    }

    pub(crate) fn request_paused(&self, thread: &str, turn: u64) -> Result<bool, String> {
        self.conn
            .prepare_cached(
                "SELECT 1 FROM paused_assignments a WHERE a.child_thread=?1
                   AND (a.ended_at IS NULL OR EXISTS (SELECT 1 FROM meta WHERE key='pause_interruption:'||a.id))
                 UNION ALL
                 SELECT 1 FROM assignment_inputs WHERE thread_id=?1 AND turn_number=?2
                   AND group_id IN (SELECT id FROM paused_groups)",
            )
            .and_then(|mut query| query.exists(rusqlite::params![thread, turn as i64]))
            .map_err(failed)
    }

    pub(crate) fn queue_paused(&self, thread: &str) -> Result<bool, String> {
        self.conn
            .prepare_cached(
                "SELECT 1 FROM paused_assignments WHERE child_thread=?1
                 UNION ALL
                 SELECT 1 FROM assignment_messages WHERE id=(
                    SELECT id FROM queued WHERE thread_id=?1 AND state='queued' ORDER BY seq LIMIT 1)
                   AND group_id IN (SELECT id FROM paused_groups)",
            )
            .and_then(|mut query| query.exists([thread]))
            .map_err(failed)
    }

    pub(crate) fn queue_held_by_pause(&self, thread: &str) -> Result<bool, String> {
        self.conn
            .prepare_cached(
                "SELECT 1 FROM tasks t JOIN meta p ON p.key='pause_revision:'||t.group_id
                 WHERE t.child_thread=?1 AND NOT EXISTS (SELECT 1 FROM promotions WHERE child_thread=?1)
                   AND (t.ended_at IS NULL OR EXISTS (
                       SELECT 1 FROM assignment_messages m WHERE m.thread_id=?1 AND m.child_turn<=t.child_turn)
                       OR EXISTS (SELECT 1 FROM queued q WHERE q.thread_id=?1 AND q.state='queued'
                                  AND (q.return_from<=t.child_turn
                                       OR EXISTS (SELECT 1 FROM meta WHERE key='paused_reply:'||q.id AND value=t.id))))",
            )
            .and_then(|mut query| query.exists([thread]))
            .map_err(failed)
    }

    pub(crate) fn take_stopped_group_inputs(&self) -> Result<StoppedGroupInputs, String> {
        self.all_or_none("collect stopped group inputs", || {
            let mut stopped = StoppedGroupInputs::default();
            let mut query = self
                .conn
                .prepare_cached("DELETE FROM stopped_group_inputs RETURNING thread_id,turn_number,queued_id")
                .map_err(failed)?;
            let mut rows = query.query([]).map_err(failed)?;
            while let Some(row) = rows.next().map_err(failed)? {
                let thread: String = row.get(0).map_err(failed)?;
                let turn: i64 = row.get(1).map_err(failed)?;
                if let Some(id) = row.get::<_, Option<String>>(2).map_err(failed)? {
                    let mut dropped = self.queued_in(&thread, true, turn, turn)?;
                    dropped.retain(|(_, item)| item.id == id);
                    stopped.queued.push((thread, dropped));
                } else {
                    stopped.asks.push(TaskChild {
                        thread,
                        turn: turn as u64,
                    });
                }
            }
            let mut waits = self
                .conn
                .prepare_cached("DELETE FROM stopped_group_waits RETURNING id")
                .map_err(failed)?;
            let ids = waits.query_map([], |row| row.get::<_, String>(0)).map_err(failed)?;
            for id in ids {
                if let Some(wait) = self.wait(&id.map_err(failed)?)? {
                    stopped.waits.push(wait);
                }
            }
            Ok(stopped)
        })
    }

    pub(super) fn stage_group_inputs(&self, task: &str, thread: &str, whole_thread: bool) -> Result<(), String> {
        if whole_thread {
            self.conn
                .execute(
                    "INSERT INTO stopped_group_inputs
                     SELECT thread_id,turn_number,id FROM queued q WHERE thread_id=?1 AND state='queued'
                       AND return_from IS NULL AND NOT EXISTS (SELECT 1 FROM meta WHERE key='queued_assignment:'||q.id)
                       AND NOT EXISTS (SELECT 1 FROM stopped_group_inputs WHERE queued_id=q.id)
                       AND EXISTS (SELECT 1 FROM tasks WHERE id=?2 AND group_id IN (SELECT id FROM stopping_groups))",
                    [thread, task],
                )
                .map_err(failed)?;
        }
        self.conn
            .execute(
                "INSERT OR IGNORE INTO stopped_group_waits
                 SELECT w.id FROM waits w JOIN meta m ON m.key='wait_source:'||w.id
                 WHERE w.thread_id=?1 AND w.held IS NULL AND m.value=?2
                   AND EXISTS (SELECT 1 FROM tasks WHERE id=?2 AND group_id IN (SELECT id FROM stopping_groups))",
                [thread, task],
            )
            .map(drop)
            .map_err(failed)
    }

    pub(super) fn finish_group_input_stop(&self, task: &str) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE tasks SET stop_scope=coalesce(stop_scope,'task'), stop_queue_through=NULL
                 WHERE id=?1 AND (state='interrupted' OR stop_queue_through IS NOT NULL)",
                [task],
            )
            .map(drop)
            .map_err(failed)
    }

    pub(crate) fn input_assignment(&self, thread: &str, turn: u64) -> Result<Option<u64>, String> {
        self.conn
            .prepare_cached(
                "SELECT t.child_turn FROM turns source JOIN tasks t ON t.child_thread=source.thread_id
                 JOIN turns a ON a.thread_id=t.child_thread AND a.turn_number=t.child_turn
                 WHERE source.thread_id=?1 AND source.turn_number=?2
                   AND (coalesce(a.continues,a.turn_number)=coalesce(source.continues,source.turn_number)
                        OR EXISTS (SELECT 1 FROM task_input_turns WHERE turn=source.id AND task=t.id))
                   AND NOT EXISTS (SELECT 1 FROM promotions WHERE child_thread=?1)",
            )
            .and_then(|mut query| {
                query
                    .query_row(rusqlite::params![thread, turn as i64], |row| {
                        Ok(row.get::<_, i64>(0)? as u64)
                    })
                    .optional()
            })
            .map_err(failed)
    }

    pub(crate) fn input_owners(&self, thread: &str, turn: u64) -> Result<Vec<InputOwner>, String> {
        self.assignment_owners(thread, turn, false)
    }

    pub(crate) fn desktop_owners(&self, thread: &str, turn: u64) -> Result<Vec<InputOwner>, String> {
        self.assignment_owners(thread, turn, true)
    }

    fn assignment_owners(&self, thread: &str, turn: u64, include_delivered: bool) -> Result<Vec<InputOwner>, String> {
        let Some(assigned) = self.input_assignment(thread, turn)? else {
            return Ok(Vec::new());
        };
        self.conn
            .prepare_cached(
                "WITH RECURSIVE reports AS (
                     SELECT *,NOT ?3 OR delivery NOT IN ('manual','delivered') AS stops_with_parent_turn
                     FROM task_groups
                 ), owners(id,stops_with_task) AS (
                     SELECT id,1 FROM tasks WHERE child_thread=?1 AND child_turn=?2
                     UNION
                     SELECT g.within_task,o.stops_with_task AND g.stops_with_parent_turn
                     FROM owners o JOIN tasks t ON t.id=o.id JOIN reports g ON g.id=t.group_id
                     WHERE g.within_task IS NOT NULL AND (?3 OR g.delivery<>'delivered')
                       AND NOT EXISTS (SELECT 1 FROM promotions WHERE child_thread=g.parent_thread)
                 )
                 SELECT g.id,g.parent_thread,g.parent_turn,t.child_thread,t.child_turn,
                        g.stopped OR g.delivery='suppressed' AND NOT g.report_only_stop
                            OR o.stops_with_task AND t.stop_scope IS NOT NULL,
                        t.ended_at IS NULL,t.state='interrupted' AND g.delivery='held',o.stops_with_task,
                        g.stops_with_parent_turn
                 FROM owners o JOIN tasks t ON t.id=o.id JOIN reports g ON g.id=t.group_id",
            )
            .and_then(|mut query| {
                query
                    .query_map(rusqlite::params![thread, assigned as i64, include_delivered], |row| {
                        Ok(InputOwner {
                            group: row.get(0)?,
                            parent: TaskChild {
                                thread: row.get(1)?,
                                turn: row.get::<_, i64>(2)? as u64,
                            },
                            child: TaskChild {
                                thread: row.get(3)?,
                                turn: row.get::<_, i64>(4)? as u64,
                            },
                            stopped: row.get(5)?,
                            open: row.get(6)?,
                            interrupted_on_hold: row.get(7)?,
                            stops_with_task: row.get(8)?,
                            stops_with_parent_turn: row.get(9)?,
                        })
                    })?
                    .collect()
            })
            .map_err(failed)
    }

    pub(in crate::store) fn bind_input_turn(&self, thread: &str, turn: u64, assigned: u64) -> Result<(), String> {
        self.conn
            .query_row(
                "INSERT INTO task_input_turns(turn,task)
                 SELECT c.id,t.id FROM turns c JOIN tasks t ON t.child_thread=c.thread_id
                 WHERE c.thread_id=?1 AND c.turn_number=?2 AND t.child_turn=?3 RETURNING task",
                rusqlite::params![thread, turn as i64, assigned as i64],
                |_| Ok(()),
            )
            .map_err(failed)
    }

    pub(crate) fn request_assignment(&self, child: &TaskChild) -> Result<Option<(String, TaskSummary)>, String> {
        self.child_assignment(&child.thread, self.input_assignment(&child.thread, child.turn)?)
    }

    pub(crate) fn parked_assignment(
        &self,
        thread: &str,
        queued: Option<&str>,
        wait: Option<&str>,
    ) -> Result<Option<u64>, String> {
        self.conn
            .prepare_cached(
                "SELECT t.child_turn FROM meta m JOIN tasks t ON t.id=m.value
                 WHERE m.key IN ('queued_assignment:'||?2,'wait_assignment:'||?3) AND t.child_thread=?1
                   AND (?3 IS NOT NULL OR EXISTS (
                       SELECT 1 FROM tasks a JOIN meta p ON p.key='pause_revision:'||a.group_id
                       WHERE a.child_thread=?1 AND a.child_turn>=t.child_turn))
                   AND NOT EXISTS (SELECT 1 FROM promotions WHERE child_thread=?1)",
            )
            .and_then(|mut query| {
                query
                    .query_row(rusqlite::params![thread, queued, wait], |row| {
                        Ok(row.get::<_, i64>(0)? as u64)
                    })
                    .optional()
            })
            .map_err(failed)
    }

    pub(crate) fn set_group_pause(
        &self,
        parent: &str,
        group: &str,
        pause: bool,
    ) -> Result<Option<Vec<(String, TaskSummary)>>, String> {
        self.all_or_none("save the group pause", || {
            let current = self
                .conn
                .query_row(
                    "SELECT EXISTS (SELECT 1 FROM meta WHERE key='task_pause:'||g.id),
                            EXISTS (SELECT 1 FROM meta WHERE key='pause_revision:'||g.id)
                     FROM task_groups g JOIN threads p ON p.id=g.parent_thread
                     WHERE g.parent_thread=?1 AND g.id=?2 AND NOT g.stopped AND NOT p.archived
                       AND (g.delivery IN ('collecting','ready','held') OR g.report_only_stop
                            OR g.delivery='suppressed' AND EXISTS (SELECT 1 FROM meta WHERE key='pause_revision:'||g.id))
                       AND NOT EXISTS (SELECT 1 FROM paused_groups WHERE id=g.id AND inherited)",
                    [parent, group],
                    |row| Ok((row.get::<_, bool>(0)?, row.get::<_, bool>(1)?)),
                )
                .optional()
                .map_err(failed)?;
            let Some((current, recorded)) = current else {
                return Ok(None);
            };
            if current == pause {
                return Ok((current || recorded && !self.group_paused(group)?).then(Vec::new));
            }
            let changed = if pause {
                if self.group_paused(group)?
                    || !self
                        .group_tasks(parent, group)?
                        .iter()
                        .any(TaskSummary::can_pause)
                {
                    return Ok(None);
                }
                self.conn
                    .execute("INSERT INTO meta(key,value) VALUES('task_pause:'||?1,?1)", [group])
            } else {
                self.conn
                    .execute("DELETE FROM meta WHERE key='task_pause:'||?1", [group])
            }
            .map_err(failed)?;
            if changed != 1 {
                return Err("Lever could not save the group pause.".into());
            }
            self.pause_changed(self.groups_under(group)?).map(Some)
        })
    }

    pub(super) fn pause_changed(&self, groups: Vec<(String, String)>) -> Result<Vec<(String, TaskSummary)>, String> {
        let mut changes = Vec::new();
        for (parent, group) in groups {
            if self.group_paused(&group)? {
                self.conn
                    .execute(
                        "INSERT OR IGNORE INTO meta(key,value)
                         SELECT 'paused_reply:'||id,task FROM messages_held_by_pause WHERE group_id=?1",
                        [&group],
                    )
                    .map_err(failed)?;
                self.conn
                    .execute(
                        "INSERT OR REPLACE INTO meta(key,value)
                         SELECT 'wait_assignment:'||w.id,a.task FROM paused_waits a JOIN waits w USING(id)
                         WHERE a.group_id=?1 AND w.pending IS NOT NULL AND w.held IS NULL",
                        [&group],
                    )
                    .map_err(failed)?;
            } else {
                self.conn
                    .execute(
                        "DELETE FROM meta WHERE key IN (SELECT 'pause_interruption:'||id FROM tasks WHERE group_id=?1)",
                        [&group],
                    )
                    .map_err(failed)?;
            }
            let held: bool = self
                .conn
                .query_row(
                    "INSERT INTO meta(key,value) VALUES('pause_revision:'||?1,1)
                     ON CONFLICT(key) DO UPDATE SET value=value+1
                     RETURNING (SELECT delivery='held' FROM task_groups WHERE id=?1)",
                    [&group],
                    |row| row.get(0),
                )
                .map_err(failed)?;
            if held {
                self.conn
                    .query_row(
                        "UPDATE task_groups SET recovery_version=recovery_version+1
                         WHERE id=?1 AND delivery='held' RETURNING id",
                        [&group],
                        |_| Ok(()),
                    )
                    .map_err(failed)?;
            }
            for task in self.group_tasks(&parent, &group)? {
                changes.push((parent.clone(), task));
            }
        }
        Ok(changes)
    }
}
