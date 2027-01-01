use super::{AT_WORK, ATTACHED_BRANCH, DELEGATE_THREADS, Store, THREAD_ROOT, UNSETTLED_ASSIGNMENT_WORK};
use crate::project::ProjectError;
use crowbar_protocol::lever::{DelegationSettings, MAX_ACTIVE_DELEGATES, TaskChild, TaskDelegates};
use rusqlite::{OptionalExtension, params};
use std::collections::{BTreeSet, HashSet};

const MOST_LEVELS: usize = 16;

pub(super) const IN_OWN_COPY: &str = "c.copy_id=t.copy->>'$.copy_id'";

pub(super) const CHILD_FOLDER_ID: &str = "CASE WHEN c.copy_id=t.copy->>'$.copy_id'
    THEN (SELECT l.folder_identity FROM thread_launches l WHERE l.thread=c.id) ELSE g.folder_id END";

pub(super) const IN_PLACE: &str = "coalesce(p.cwd=t.cwd AND (c.cwd=t.cwd OR c.copy_id=t.copy->>'$.copy_id'),0)";

const UNREAD: &str = "m.group_id=o.id AND m.state<>'refused' AND m.return_turn IS NULL AND m.read_turn IS NULL";

const ON_HOLD: &str = "EXISTS (SELECT 1 FROM task_groups o CROSS JOIN tasks m ON m.group_id=o.id
    CROSS JOIN task_arrivals a ON a.task=m.id
    WHERE o.within_task=t.id AND o.delivery='held' AND a.arrival='on-hold' AND m.read_turn IS NULL AND m.state<>'refused')";

const TO_READ: &str = "SELECT m.id FROM tasks t CROSS JOIN task_groups o ON o.within_task=t.id
    CROSS JOIN tasks m ON m.group_id=o.id CROSS JOIN task_arrivals a ON a.task=m.id
    WHERE t.child_thread=?1 AND t.ended_at IS NULL AND o.delivery='held' AND a.arrival='on-hold' AND m.read_turn IS NULL
      AND m.ended_at IS NOT NULL AND (m.state='interrupted' OR o.on_hold AND m.state<>'refused')
    ORDER BY o.seq,m.position";

fn results_can_return() -> String {
    format!(
        "EXISTS (SELECT 1 FROM task_groups o WHERE o.within_task=t.id AND (o.delivery IN ('collecting','ready')
            OR o.delivery='held' AND EXISTS (SELECT 1 FROM tasks m WHERE {UNREAD})))"
    )
}

const OPEN_TASK: &str = "t.child_thread=?1 AND t.ended_at IS NULL AND ?2>=t.child_turn
    AND NOT EXISTS (SELECT 1 FROM turns l WHERE l.thread_id=?1 AND l.turn_number>t.child_turn
        AND l.turn_number<=?2 AND l.origin IS NOT 'harness')";

const WORK_BELOW: &str = "WITH RECURSIVE below(id,depth) AS (
    SELECT value,0 FROM json_each(?1)
    UNION ALL
    SELECT b.id,w.depth+1 FROM below w CROSS JOIN task_groups o ON o.within_task=w.id CROSS JOIN tasks b ON b.group_id=o.id
     WHERE w.depth<?2 AND NOT EXISTS (SELECT 1 FROM promotions WHERE child_thread=b.child_thread)
)";

pub(super) fn attached_groups(roots: &str) -> String {
    group_tree(roots, false)
}

pub(super) fn group_tree(roots: &str, include_finished: bool) -> String {
    format!(
        "WITH RECURSIVE roots(id) AS ({roots}), attached(id,origin) AS (
             SELECT id,id FROM roots
             UNION
             SELECT g.id,a.origin FROM attached a CROSS JOIN tasks t ON t.group_id=a.id
               CROSS JOIN task_groups g ON g.within_task=t.id
             WHERE ({include_finished} OR NOT g.stopped AND g.delivery IN ('collecting','ready','held','suppressed'))
               AND NOT EXISTS (SELECT 1 FROM promotions WHERE child_thread=t.child_thread)
         )"
    )
}

pub(in crate::store) fn suppressed_groups_to_stop() -> String {
    let groups = attached_groups("SELECT root.id");
    format!(
        "SELECT root.id,root.parent_thread,root.parent_turn,caller.by_person FROM task_groups root
         CROSS JOIN (SELECT 1 AS by_person UNION ALL SELECT 0) caller
         WHERE root.report_only_stop AND EXISTS (
             {groups}
             SELECT 1 FROM attached a CROSS JOIN task_groups g ON g.id=a.id
             WHERE g.delivery IN ('collecting','ready','held') OR g.id IN (SELECT id FROM paused_groups)
                OR EXISTS (SELECT 1 FROM assignments_to_stop t WHERE t.group_id=a.id)
                OR EXISTS (SELECT 1 FROM group_inputs i WHERE i.group_id=a.id)
                OR caller.by_person AND EXISTS (SELECT 1 FROM deferred_group_holds d WHERE d.group_id=a.id))"
    )
}

pub(in crate::store) fn paused_groups() -> String {
    let groups = attached_groups(
        "SELECT g.id FROM meta m CROSS JOIN task_groups g ON g.id=m.value
         WHERE m.key GLOB 'task_pause:*' AND NOT g.stopped
           AND g.delivery IN ('collecting','ready','held','suppressed')",
    );
    format!(
        "{groups} SELECT id,max(id<>origin) AS inherited,
            CASE WHEN count(*)=1 THEN min(origin) END AS sole_owner FROM attached GROUP BY id"
    )
}

pub(in crate::store) fn assignment_continuations() -> String {
    let results_can_return = results_can_return();
    format!(
        "SELECT t.id AS task,
            {results_can_return} AND NOT {UNSETTLED_ASSIGNMENT_WORK} AS delegated,
            EXISTS (SELECT 1 FROM meta WHERE key='pause_revision:'||t.group_id)
              AND NOT EXISTS (SELECT 1 FROM promotions WHERE child_thread=t.child_thread) AS was_paused,
            t.group_id IN (SELECT id FROM paused_groups) AS paused,
            EXISTS (SELECT 1 FROM queued WHERE thread_id=t.child_thread AND state='queued') AS queued,
            EXISTS (SELECT 1 FROM queued WHERE thread_id=t.child_thread AND state='queued'
                     AND NOT requires_caller) AS saved_message,
            EXISTS (SELECT 1 FROM waits WHERE thread_id=t.child_thread AND pending IS NOT NULL AND held IS NULL) AS due,
            EXISTS (SELECT 1 FROM assignment_inputs WHERE task=t.id AND asking)
              OR EXISTS (SELECT 1 FROM unsent_reminders WHERE task=t.id)
              OR EXISTS (SELECT 1 FROM held_access WHERE thread_id=t.child_thread AND turn_number>=t.child_turn
                         AND NOT coalesce(binding->>'$.had_share',0)) AS saved_step,
            EXISTS (SELECT 1 FROM assignment_inputs WHERE task=t.id AND running)
              OR EXISTS (SELECT 1 FROM pending_private_inputs WHERE thread_id=t.child_thread) AS live_step
         FROM tasks t JOIN turns c ON c.thread_id=t.child_thread AND c.turn_number=t.child_turn
         WHERE t.ended_at IS NULL AND t.stop_scope IS NULL AND c.state IN ('done','failed') AND c.ended_at IS NOT NULL"
    )
}

fn failed(e: rusqlite::Error) -> String {
    format!("could not follow the work of delegates: {e}")
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Lineage {
    pub origin: String,
    pub level: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct BranchLimits {
    pub levels: u8,
    pub active: usize,
}

#[derive(Clone, Copy)]
pub(crate) struct Admission {
    pub by_person: bool,
    pub limits: BranchLimits,
    pub project_limit: u8,
    pub now: i64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct PlacesTaken {
    pub parent: usize,
    pub branch: usize,
    pub level: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Full {
    LastLevel,
    Parent,
    Branch,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct BelowTask {
    pub task: String,
    pub child: Option<TaskChild>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AssignmentAnswer {
    MoreToCome,
    OnHold,
    Final,
}

pub(crate) struct OpenTask {
    pub id: String,
    pub stopped: bool,
}

#[derive(Default, serde::Deserialize)]
pub(super) struct Below {
    working: u32,
    starting: u32,
    awaited: u8,
    project_limit: Option<u8>,
    waiting: u8,
    pending_stops: Vec<String>,
    stop_unconfirmed: u8,
    stop_revision: u32,
}

impl Below {
    pub(super) fn waiting(&self) -> bool {
        self.waiting != 0
    }

    pub(super) fn delegates(self) -> Option<TaskDelegates> {
        let delegates = TaskDelegates {
            working: self.working,
            starting: self.starting,
            awaited: self.awaited != 0,
            project_limit: self.project_limit.filter(|_| self.awaited != 0),
            pending_stops: self.pending_stops,
            stop_unconfirmed: self.stop_unconfirmed != 0,
            stop_revision: self.stop_revision,
        };
        (delegates.working + delegates.starting > 0
            || delegates.awaited
            || delegates.has_paired_stop()
            || self.stop_revision > 0)
            .then_some(delegates)
    }
}

pub(super) fn below(row: &rusqlite::Row<'_>) -> rusqlite::Result<Below> {
    let Some(saved) = row.get::<_, Option<String>>("below")? else {
        return Ok(Below::default());
    };
    serde_json::from_str(&saved).map_err(|error| {
        let column = row.as_ref().column_index("below").unwrap_or_default();
        rusqlite::Error::FromSqlConversionFailure(column, rusqlite::types::Type::Text, Box::new(error))
    })
}

impl From<&DelegationSettings> for BranchLimits {
    fn from(settings: &DelegationSettings) -> Self {
        Self {
            levels: settings.levels,
            active: settings.active.into(),
        }
    }
}

impl Default for BranchLimits {
    fn default() -> Self {
        Self::from(&DelegationSettings::default())
    }
}

impl BranchLimits {
    pub(crate) fn places(self, taken: PlacesTaken) -> Result<usize, Full> {
        let parent = MAX_ACTIVE_DELEGATES.saturating_sub(taken.parent);
        let branch = self.active.saturating_sub(taken.branch);
        match parent.min(branch) {
            0 if parent == 0 => Err(Full::Parent),
            0 => Err(Full::Branch),
            free => Ok(free),
        }
    }

    pub(crate) fn room(self, taken: PlacesTaken) -> Result<usize, Full> {
        if taken.level >= self.levels {
            return Err(Full::LastLevel);
        }
        self.places(taken)
    }
}

impl Store {
    pub(crate) fn cancel_would_end_pause(&self, parent: &str, group: &str, task: Option<&str>) -> Result<bool, String> {
        self.conn
            .prepare_cached(
                "WITH RECURSIVE branch(id) AS (
                    SELECT id FROM task_groups WHERE parent_thread=?1 AND id=?2
                    UNION
                    SELECT g.id FROM branch b CROSS JOIN tasks t ON t.group_id=b.id
                      CROSS JOIN task_groups g ON g.within_task=t.id
                    WHERE (b.id<>?2 OR ?3 IS NULL OR t.id=?3)
                      AND NOT EXISTS (SELECT 1 FROM promotions WHERE child_thread=t.child_thread)
                 ) SELECT 1 FROM branch WHERE id IN (SELECT id FROM paused_groups)",
            )
            .and_then(|mut query| query.exists(params![parent, group, task]))
            .map_err(failed)
    }

    pub(crate) fn paused_requests(&self, parent: &str, group: &str) -> Result<Vec<(TaskChild, String)>, String> {
        self.conn
            .prepare_cached(
                "SELECT DISTINCT t.child_thread,q.turn_number,
                        CASE WHEN q.turn_number=t.child_turn THEN t.access ELSE c.mode END
                   FROM paused_groups a
                   JOIN task_groups g ON g.id=a.id JOIN tasks t ON t.group_id=a.id
                   JOIN task_groups owner ON owner.id=a.sole_owner
                   JOIN waiting_decisions q ON q.thread_id=t.child_thread
                   LEFT JOIN turns c ON c.thread_id=q.thread_id AND c.turn_number=q.turn_number
                 WHERE owner.parent_thread=?1 AND owner.id=?2 AND NOT owner.stopped
                   AND (t.ended_at IS NULL OR EXISTS (SELECT 1 FROM assignment_inputs i
                      WHERE i.task=t.id AND i.turn_number=q.turn_number))
                   AND NOT EXISTS (SELECT 1 FROM promotions WHERE child_thread=t.child_thread)
                 ORDER BY g.seq,t.position,q.turn_number",
            )
            .and_then(|mut q| {
                q.query_map([parent, group], |row| {
                    let child = TaskChild {
                        thread: row.get(0)?,
                        turn: row.get::<_, i64>(1)? as u64,
                    };
                    Ok((child, row.get(2)?))
                })?
                .collect()
            })
            .map_err(failed)
    }

    pub(super) fn release_inherited_pause(&self, thread: &str) -> Result<Vec<(String, super::TaskSummary)>, String> {
        let groups = attached_groups(
            "SELECT g.id FROM task_groups g JOIN tasks t ON t.id=g.within_task
             WHERE t.child_thread=?1 AND t.group_id IN (SELECT id FROM paused_groups)
               AND NOT g.stopped AND g.delivery IN ('collecting','ready','held','suppressed')",
        );
        let released = self
            .conn
            .prepare_cached(&format!(
                "{groups} SELECT parent_thread,id FROM task_groups
                WHERE id IN (SELECT id FROM attached) ORDER BY seq"
            ))
            .and_then(|mut q| q.query_map([thread], |row| Ok((row.get(0)?, row.get(1)?)))?.collect())
            .map_err(failed)?;
        self.pause_changed(released)
    }

    pub(super) fn save_task_stop<T>(
        &self,
        roots: &str,
        scope: impl rusqlite::Params,
        by_person: bool,
        stop: impl FnOnce() -> Result<T, String>,
    ) -> Result<T, String> {
        self.all_or_none("save the task Stop", || {
            let groups = attached_groups(&format!(
                "SELECT id FROM task_groups WHERE NOT stopped AND delivery IN ('collecting','ready','held','suppressed')
                 AND id IN ({roots})"
            ));
            self.conn
                .execute(
                    &format!(
                        "{groups} INSERT INTO stopping_groups
                         SELECT DISTINCT id,{by_person} FROM attached
                         WHERE EXISTS (SELECT 1 FROM meta WHERE key='pause_revision:'||attached.id)
                            OR EXISTS (SELECT 1 FROM group_inputs WHERE group_id=attached.id)
                            OR {by_person} AND (EXISTS (SELECT 1 FROM group_input_owners WHERE group_id=attached.id)
                                OR EXISTS (SELECT 1 FROM deferred_group_holds WHERE group_id=attached.id))"
                    ),
                    scope,
                )
                .map_err(failed)?;
            let result = stop()?;
            self.conn.execute("DELETE FROM stopping_groups", []).map_err(failed)?;
            Ok(result)
        })
    }

    pub(super) fn group_input_owners(&self, group: &str) -> Result<Vec<(String, String)>, String> {
        let groups =
            attached_groups("SELECT id FROM task_groups WHERE id=?1 AND NOT stopped AND delivery<>'delivered'");
        self.conn
            .prepare_cached(&format!(
                "{groups} SELECT id,child_thread FROM group_input_owners WHERE group_id IN (SELECT id FROM attached)"
            ))
            .and_then(|mut q| q.query_map([group], |row| Ok((row.get(0)?, row.get(1)?)))?.collect())
            .map_err(failed)
    }

    pub(super) fn group_input_turns(&self, group: &str) -> Result<Vec<TaskChild>, String> {
        let groups =
            attached_groups("SELECT id FROM task_groups WHERE id=?1 AND NOT stopped AND delivery<>'delivered'");
        self.input_turns_in(
            &format!("{groups} SELECT id FROM tasks WHERE group_id IN (SELECT id FROM attached)"),
            [group],
        )
    }

    pub(crate) fn task_input_turns(&self, task: &str) -> Result<Vec<TaskChild>, String> {
        let groups = attached_groups(
            "SELECT id FROM task_groups WHERE within_task=?1 AND NOT stopped AND delivery<>'delivered'",
        );
        self.input_turns_in(
            &format!("{groups} SELECT ?1 UNION ALL SELECT id FROM tasks WHERE group_id IN (SELECT id FROM attached)"),
            [task],
        )
    }

    pub(crate) fn input_turns_for_stop(&self, thread: &str, turn: u64) -> Result<Vec<TaskChild>, String> {
        self.live_input_turns(
            &format!(
                "thread_id=?1 AND turn_number=?2 OR task IN (
                    {THREAD_ROOT} {ATTACHED_BRANCH} SELECT id FROM tasks WHERE group_id IN (SELECT id FROM turn_groups))"
            ),
            params![thread, turn as i64],
        )
    }

    pub(crate) fn input_turns_on_threads(
        &self,
        root: Option<&str>,
        threads: &[String],
    ) -> Result<Vec<TaskChild>, String> {
        self.live_input_turns(
            "thread_id IN (SELECT ?1 UNION ALL SELECT value FROM json_each(?2))",
            params![root, serde_json::json!(threads).to_string()],
        )
    }

    fn input_turns_in(&self, tasks: &str, scope: impl rusqlite::Params) -> Result<Vec<TaskChild>, String> {
        self.live_input_turns(&format!("task IN ({tasks})"), scope)
    }

    fn live_input_turns(&self, filter: &str, scope: impl rusqlite::Params) -> Result<Vec<TaskChild>, String> {
        self.conn
            .prepare_cached(&format!(
                "SELECT thread_id,turn_number FROM live_assignment_inputs WHERE {filter}"
            ))
            .and_then(|mut q| {
                q.query_map(scope, |row| {
                    Ok(TaskChild {
                        thread: row.get(0)?,
                        turn: row.get::<_, i64>(1)? as u64,
                    })
                })?
                .collect()
            })
            .map_err(failed)
    }

    pub(crate) fn group_stop_includes_group(&self, group: &str, pending: &str) -> Result<bool, String> {
        let groups = group_tree("SELECT ?1", true);
        self.conn
            .prepare_cached(&format!("{groups} SELECT 1 FROM attached WHERE id=?2"))
            .and_then(|mut query| query.exists([group, pending]))
            .map_err(failed)
    }

    pub(super) fn groups_under(&self, group: &str) -> Result<Vec<(String, String)>, String> {
        let groups = attached_groups("SELECT ?1");
        self.conn
            .prepare_cached(&format!(
                "{groups} SELECT parent_thread,id FROM task_groups WHERE id IN (SELECT id FROM attached) ORDER BY seq"
            ))
            .and_then(|mut q| q.query_map([group], |row| Ok((row.get(0)?, row.get(1)?)))?.collect())
            .map_err(failed)
    }

    pub(crate) fn threads_above(&self, thread: &str) -> Result<Vec<String>, String> {
        let mut parent = self
            .conn
            .prepare_cached(
                "SELECT g.parent_thread FROM tasks t JOIN task_groups g ON g.id=t.group_id
                 WHERE t.child_thread=?1 AND NOT EXISTS (SELECT 1 FROM promotions WHERE child_thread=?1)
                 ORDER BY t.child_turn DESC LIMIT 1",
            )
            .map_err(failed)?;
        let mut above: Vec<String> = Vec::new();
        while let Some(next) = parent
            .query_row([above.last().map_or(thread, String::as_str)], |row| row.get(0))
            .optional()
            .map_err(failed)?
        {
            if above.len() == MOST_LEVELS {
                return Err("could not find the thread at the top of this work".into());
            }
            above.push(next);
        }
        Ok(above)
    }

    pub(crate) fn in_place(&self, child: &str) -> Result<bool, String> {
        self.conn
            .prepare_cached(&format!(
                "SELECT {IN_PLACE} FROM tasks t JOIN task_groups g ON g.id=t.group_id
                 JOIN threads c ON c.id=t.child_thread JOIN threads p ON p.id=g.parent_thread
                 WHERE t.child_thread=?1 ORDER BY t.child_turn DESC LIMIT 1"
            ))
            .and_then(|mut q| q.query_row([child], |row| row.get(0)).optional())
            .map(Option::unwrap_or_default)
            .map_err(failed)
    }

    pub(crate) fn lineage(&self, thread: &str) -> Result<Lineage, String> {
        let mut above = self.threads_above(thread)?;
        Ok(Lineage {
            level: above.len() as u8,
            origin: above.pop().unwrap_or_else(|| thread.to_owned()),
        })
    }

    pub(crate) fn active_in_branch(&self, origin: &str) -> Result<HashSet<String>, String> {
        self.conn
            .prepare_cached(&format!(
                "WITH RECURSIVE branch(id) AS (
                     SELECT ?1
                     UNION
                     SELECT t.child_thread FROM branch b CROSS JOIN task_groups g ON g.parent_thread=b.id
                       CROSS JOIN tasks t ON t.group_id=g.id
                      WHERE t.child_thread IS NOT NULL
                        AND NOT EXISTS (SELECT 1 FROM promotions WHERE child_thread=t.child_thread)
                 )
                 SELECT DISTINCT COALESCE(t.child_thread,t.id) FROM branch b
                   CROSS JOIN task_groups g ON g.parent_thread=b.id CROSS JOIN tasks t ON t.group_id=g.id WHERE {AT_WORK}"
            ))
            .and_then(|mut q| q.query_map([origin], |row| row.get(0))?.collect())
            .map_err(failed)
    }

    pub(crate) fn places_taken(&self, thread: &str) -> Result<PlacesTaken, String> {
        let lineage = self.lineage(thread)?;
        Ok(PlacesTaken {
            parent: self.active_delegates(thread)?.len(),
            branch: self.active_in_branch(&lineage.origin)?.len(),
            level: lineage.level,
        })
    }

    pub(super) fn giving_task(&self, thread: &str, turn: u64) -> Result<Option<OpenTask>, String> {
        self.conn
            .query_row(
                &format!(
                    "SELECT t.id,t.stop_scope IS NOT NULL OR g.stopped
                     FROM assignment_inputs i JOIN tasks t ON t.id=i.task JOIN task_groups g ON g.id=i.group_id
                     WHERE i.thread_id=?1 AND i.turn_number=?2
                     UNION ALL
                     SELECT t.id,t.stop_scope IS NOT NULL FROM tasks t WHERE {OPEN_TASK} LIMIT 1"
                ),
                params![thread, turn as i64],
                |row| {
                    Ok(OpenTask {
                        id: row.get(0)?,
                        stopped: row.get(1)?,
                    })
                },
            )
            .optional()
            .map_err(failed)
    }

    fn tasks_below(&self, tasks: &[String]) -> Result<Vec<(BelowTask, bool)>, String> {
        let tasks = serde_json::to_string(tasks).map_err(|e| e.to_string())?;
        self.conn
            .prepare_cached(&format!(
                "{WORK_BELOW} SELECT t.id,t.child_thread,t.child_turn,
                       t.ended_at IS NULL OR t.id IN (SELECT id FROM assignment_inputs_to_stop WHERE whole_thread)
                 FROM below w CROSS JOIN tasks t ON t.id=w.id WHERE w.depth>0 ORDER BY w.depth,t.rowid"
            ))
            .and_then(|mut q| {
                q.query_map(params![tasks, MOST_LEVELS as i64], |row| {
                    let thread: Option<String> = row.get(1)?;
                    let turn: Option<i64> = row.get(2)?;
                    let below = BelowTask {
                        task: row.get(0)?,
                        child: thread.zip(turn).map(|(thread, turn)| TaskChild {
                            thread,
                            turn: turn as u64,
                        }),
                    };
                    Ok((below, row.get(3)?))
                })?
                .collect()
            })
            .map_err(failed)
    }

    pub(crate) fn work_below(&self, tasks: &[String]) -> Result<Vec<BelowTask>, String> {
        let below = self.tasks_below(tasks)?;
        Ok(below
            .into_iter()
            .filter_map(|(task, open)| open.then_some(task))
            .collect())
    }

    pub(super) fn threads_working_on(&self, group: &str, members: &[TaskChild]) -> Result<Vec<String>, String> {
        let below = self.work_below(&self.attached_tasks(group)?)?;
        let members = members.iter().map(|child| child.thread.clone());
        Ok(members
            .chain(below.into_iter().filter_map(|task| Some(task.child?.thread)))
            .collect())
    }

    pub(super) fn threads_attached_below(&self, children: &[String]) -> Result<BTreeSet<String>, String> {
        let children = serde_json::to_string(children).map_err(|e| e.to_string())?;
        self.conn
            .prepare_cached(&format!(
                "WITH RECURSIVE roots(id,turn) AS (SELECT value,NULL FROM json_each(?1)), {ATTACHED_BRANCH}
                 SELECT child FROM branch"
            ))
            .and_then(|mut q| q.query_map([children], |row| row.get(0))?.collect())
            .map_err(failed)
    }

    pub(super) fn stop_work_below(&self, tasks: &[String], by_person: bool) -> Result<(), String> {
        let below = self.tasks_below(tasks)?.into_iter().map(|(task, _)| task.task);
        let all: Vec<_> = tasks.iter().cloned().chain(below).collect();
        let (given, below) = (serde_json::json!(tasks).to_string(), serde_json::json!(all).to_string());
        self.conn
            .execute(
                "UPDATE tasks SET stop_scope=COALESCE(stop_scope,'task'),
                    stop_queue_through=CASE WHEN ?3 THEN (SELECT MAX(seq) FROM queued) ELSE stop_queue_through END
                 WHERE ended_at IS NULL AND id IN (SELECT value FROM json_each(?2))
                   AND id NOT IN (SELECT value FROM json_each(?1))",
                params![given, below, by_person],
            )
            .and_then(|_| {
                self.conn.execute(
                    "UPDATE task_groups SET delivery='suppressed',report_only_stop=0
                     WHERE (delivery IN ('collecting','ready','held') OR report_only_stop
                        OR id IN (SELECT id FROM stopping_groups))
                       AND within_task IN (SELECT value FROM json_each(?1))",
                    [&below],
                )
            })
            .map_err(|e| format!("could not stop the work given under the assignment: {e}"))?;
        self.stop_waiting()
    }

    pub(super) fn stop_attached_work(&self, children: &[String]) -> Result<(), String> {
        let attached = self.threads_attached_below(children)?;
        let owners: Vec<_> = children.iter().chain(&attached).collect();
        let (attached, owners) = (
            serde_json::json!(attached).to_string(),
            serde_json::json!(owners).to_string(),
        );
        self.conn
            .execute(
                "UPDATE tasks SET stop_scope=COALESCE(stop_scope,'task'),stop_queue_through=(SELECT MAX(seq) FROM queued)
                 WHERE ended_at IS NULL AND child_thread IN (SELECT value FROM json_each(?1))",
                [attached],
            )
            .and_then(|_| {
                self.conn.execute(
                    "UPDATE task_groups SET delivery='suppressed',report_only_stop=0
                     WHERE (delivery IN ('collecting','ready','held') OR report_only_stop OR id IN (SELECT id FROM paused_groups))
                       AND parent_thread IN (SELECT value FROM json_each(?1))",
                    [&owners],
                )
            })
            .map_err(|e| format!("could not stop the work of the attached threads: {e}"))?;
        self.record_paired_stops(Some(&owners))?;
        self.stop_waiting()
    }

    pub(super) fn stop_unanswered(&self, tasks: &[String]) -> Result<(), String> {
        if tasks.is_empty() {
            return Ok(());
        }
        let results_can_return = results_can_return();
        self.conn
            .execute(
                &format!(
                    "UPDATE tasks AS t SET stop_scope='task'
                     WHERE t.id IN (SELECT value FROM json_each(?1)) AND t.ended_at IS NULL AND t.stop_scope IS NULL
                       AND NOT {results_can_return} AND EXISTS (SELECT 1 FROM turns c
                         WHERE c.thread_id=t.child_thread AND c.turn_number=t.child_turn AND c.state<>'working')"
                ),
                [serde_json::json!(tasks).to_string()],
            )
            .map(drop)
            .map_err(|e| format!("could not stop the assignment that waited for this work: {e}"))
    }

    pub(super) fn hold_results_for(&self, task: &str) -> Result<Vec<String>, String> {
        let failed = |e| format!("could not hold the results of an assignment that broke off: {e}");
        let held: Vec<String> = self
            .conn
            .prepare_cached(
                "UPDATE task_groups SET delivery='held',on_hold=1,needs_decision=1
                 WHERE within_task=?1 AND delivery IN ('collecting','ready','held') RETURNING id",
            )
            .and_then(|mut q| q.query_map([task], |row| row.get(0))?.collect())
            .map_err(failed)?;
        self.conn
            .execute(
                "UPDATE tasks SET decided=0 WHERE decided AND group_id IN (SELECT value FROM json_each(?1))",
                [serde_json::json!(held).to_string()],
            )
            .map_err(failed)?;
        Ok(held)
    }

    pub(super) fn assignment_waits(&self, thread: &str, turn: u64) -> Result<bool, String> {
        self.conn
            .query_row(
                "SELECT EXISTS (SELECT 1 FROM tasks_with_pending_work WHERE task IN (
                     SELECT id FROM tasks WHERE child_thread=?1 AND child_turn=?2 AND ended_at IS NULL))",
                params![thread, turn as i64],
                |row| row.get(0),
            )
            .map_err(failed)
    }

    pub(crate) fn child_waits(&self, thread: &str) -> Result<bool, String> {
        self.conn
            .prepare_cached(
                "SELECT EXISTS (SELECT 1 FROM tasks_waiting_for_delegates WHERE task IN (
                     SELECT id FROM tasks WHERE child_thread=?1 AND ended_at IS NULL))",
            )
            .and_then(|mut q| q.query_row([thread], |row| row.get(0)))
            .map_err(failed)
    }

    pub(crate) fn tasks_to_finish(&self) -> Result<Vec<(String, u64)>, String> {
        self.conn
            .prepare_cached(
                "SELECT t.child_thread,t.child_turn FROM tasks t
                 CROSS JOIN turns c ON c.thread_id=t.child_thread AND c.turn_number=t.child_turn
                 WHERE t.child_thread IS NOT NULL AND t.ended_at IS NULL AND c.ended_at IS NOT NULL
                   AND c.state IN ('done','failed','stopped','interrupted')
                   AND NOT EXISTS (SELECT 1 FROM tasks_with_pending_work w WHERE w.task=t.id)",
            )
            .and_then(|mut q| {
                q.query_map([], |row| Ok((row.get(0)?, row.get::<_, i64>(1)? as u64)))?
                    .collect()
            })
            .map_err(failed)
    }

    pub(crate) fn assignment_waiting_for(&self, group: &str) -> Result<Option<String>, String> {
        self.conn
            .query_row(
                "SELECT t.id FROM task_groups g JOIN tasks t ON t.id=g.within_task
                 WHERE g.id=?1 AND t.child_thread=g.parent_thread AND t.ended_at IS NULL AND t.stop_scope IS NULL",
                [group],
                |row| row.get(0),
            )
            .optional()
            .map_err(failed)
    }

    pub(crate) fn answer_from(&self, group: &str) -> Result<Option<AssignmentAnswer>, String> {
        let Some(task) = self.assignment_waiting_for(group)? else {
            return Ok(None);
        };
        self.conn
            .query_row(
                "WITH RECURSIVE stuck(task) AS (
                     SELECT d.task FROM task_groups o CROSS JOIN tasks p ON p.group_id=o.id
                       CROSS JOIN task_prerequisites d ON d.prerequisite=p.id
                      WHERE o.within_task=?1 AND p.state='interrupted'
                     UNION SELECT d.task FROM stuck s CROSS JOIN task_prerequisites d ON d.prerequisite=s.task
                 )
                 SELECT max((o.delivery<>'held' OR a.arrival<>'on-hold')
                            AND NOT (m.state='starting' AND m.id IN (SELECT task FROM stuck))),
                        max(o.delivery='held' AND a.arrival='on-hold')
                 FROM task_groups o CROSS JOIN tasks m ON m.group_id=o.id CROSS JOIN task_arrivals a ON a.task=m.id
                 WHERE o.within_task=?1 AND a.arrival IN ('next','later','on-hold') AND m.state<>'refused'
                   AND (o.delivery='ready' OR m.read_turn IS NULL) AND NOT (o.id=?2 AND a.arrival='next')",
                [&task, group],
                |row| Ok((row.get::<_, Option<bool>>(0)?, row.get::<_, Option<bool>>(1)?)),
            )
            .map(|(comes, held)| {
                Some(if comes == Some(true) {
                    AssignmentAnswer::MoreToCome
                } else if held == Some(true) {
                    AssignmentAnswer::OnHold
                } else {
                    AssignmentAnswer::Final
                })
            })
            .map_err(failed)
    }

    pub(crate) fn results_to_read(&self, thread: &str) -> Result<Vec<String>, String> {
        self.conn
            .prepare_cached(TO_READ)
            .and_then(|mut q| q.query_map([thread], |row| row.get(0))?.collect())
            .map_err(failed)
    }

    pub(crate) fn reading_ends_tasks(&self, thread: &str) -> Result<bool, String> {
        self.conn
            .prepare_cached(
                "SELECT EXISTS (SELECT 1 FROM tasks t CROSS JOIN task_groups o ON o.within_task=t.id
                   CROSS JOIN tasks m ON m.group_id=o.id CROSS JOIN task_prerequisites d ON d.task=m.id
                   CROSS JOIN tasks p ON p.id=d.prerequisite
                 WHERE t.child_thread=?1 AND t.ended_at IS NULL AND m.state='starting'
                   AND p.state='interrupted' AND p.read_turn IS NULL)",
            )
            .and_then(|mut q| q.query_row([thread], |row| row.get(0)))
            .map_err(failed)
    }

    pub(crate) fn answers_on_hold(&self) -> Result<HashSet<String>, String> {
        self.conn
            .prepare_cached(&format!(
                "SELECT t.child_thread FROM tasks t WHERE t.ended_at IS NULL
                   AND {ON_HOLD}
                   AND EXISTS (SELECT 1 FROM tasks_waiting_for_delegates w WHERE w.task=t.id)"
            ))
            .and_then(|mut q| q.query_map([], |row| row.get(0))?.collect())
            .map_err(failed)
    }

    pub(crate) fn parents_of_starts_that_need_the_person(&self) -> Result<HashSet<String>, String> {
        self.conn
            .prepare_cached(
                "SELECT g.parent_thread FROM start_needs n CROSS JOIN tasks t ON t.id=n.task
                 CROSS JOIN task_groups g ON g.id=t.group_id",
            )
            .and_then(|mut q| q.query_map([], |row| row.get(0))?.collect())
            .map_err(failed)
    }

    pub(crate) fn set_waiting_shares(&self, shares: &BTreeSet<(String, u64, Option<String>)>) -> Result<(), String> {
        let shares = serde_json::to_string(shares).map_err(|e| e.to_string())?;
        self.conn
            .execute("DELETE FROM waiting_shares", [])
            .and_then(|_| {
                self.conn.execute(
                    "INSERT INTO waiting_shares SELECT value->>0,value->>1,value->>2 FROM json_each(?1)",
                    [shares],
                )
            })
            .map(drop)
            .map_err(|e| format!("could not note the shares that wait: {e}"))
    }

    pub(crate) fn went_on_after(&self, assigned: &TaskChild) -> Result<bool, String> {
        self.conn
            .query_row(
                "SELECT EXISTS (SELECT 1 FROM turns WHERE thread_id=?1 AND turn_number>?2 AND origin IS NOT 'harness')",
                params![assigned.thread, assigned.turn as i64],
                |row| row.get(0),
            )
            .map_err(failed)
    }

    pub(crate) fn has_given_work(&self, thread: &str) -> Result<bool, String> {
        self.conn
            .query_row(
                "SELECT EXISTS (SELECT 1 FROM task_groups WHERE parent_thread=?1)",
                [thread],
                |row| row.get(0),
            )
            .map_err(failed)
    }

    fn report_assignment(&self, group: &str) -> Result<Option<u64>, String> {
        self.conn
            .prepare_cached(
                "SELECT t.child_turn FROM task_groups g JOIN assignment_inputs i
                   ON i.task=g.within_task AND i.thread_id=g.parent_thread AND i.turn_number=g.parent_turn
                 JOIN tasks t ON t.id=i.task JOIN task_groups owner ON owner.id=t.group_id
                 WHERE g.id=?1 AND t.ended_at IS NOT NULL AND NOT owner.stopped",
            )
            .and_then(|mut query| {
                query
                    .query_row([group], |row| Ok(row.get::<_, i64>(0)? as u64))
                    .optional()
            })
            .map_err(failed)
    }

    pub(super) fn carry_assignment(&self, group: &str, thread: &str, turn: u64) -> Result<(), String> {
        let Some(task) = self.assignment_waiting_for(group)? else {
            if let Some(assigned) = self.report_assignment(group)? {
                self.bind_input_turn(thread, turn, assigned)?;
            }
            return Ok(());
        };
        if let Some(source) = self.task_note_source(&task)? {
            self.inherit_goal_notes(source, thread, turn)?;
        }
        self.conn
            .execute(
                "UPDATE turns AS n SET continues=COALESCE(a.continues,a.turn_number),done_when=a.done_when,
                    stop_when=a.stop_when,started_from=CASE WHEN t.limited_to='parent' THEN a.started_from END
                 FROM tasks t JOIN turns a ON a.thread_id=t.child_thread AND a.turn_number=t.child_turn
                 WHERE t.id=?1 AND n.thread_id=t.child_thread AND n.turn_number=?2",
                params![task, turn as i64],
            )
            .and_then(|_| {
                self.conn
                    .execute("UPDATE tasks SET child_turn=?2 WHERE id=?1", params![task, turn as i64])
            })
            .map(drop)
            .map_err(|e| format!("could not go on with the assignment: {e}"))
    }

    pub(crate) fn copy_owner(&self, thread: &str) -> Result<Option<String>, ProjectError> {
        let mut current = thread.to_owned();
        let mut inside: Option<String> = None;
        for _ in 0..=MOST_LEVELS {
            let folder = self
                .conn
                .prepare_cached(
                    "SELECT coalesce(t.copy_id,p.copy_id),t.cwd,coalesce(p.id,t.id)
                     FROM threads t LEFT JOIN thread_sides s ON s.child=t.id AND s.cwd=t.cwd
                     LEFT JOIN shared_copy_folders w ON w.thread=s.child AND w.cwd=s.cwd
                     LEFT JOIN threads p ON p.id=s.parent AND p.copy_id=w.copy_id AND p.cwd=s.cwd
                     WHERE t.id=?1",
                )?
                .query_row([&current], |row| {
                    Ok((
                        row.get::<_, Option<String>>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                    ))
                })
                .optional()?;
            let Some((owned, cwd, owner)) = folder else {
                return Ok(None);
            };
            let Some((copy, _)) = self.copy_id_in_path(&cwd)? else {
                return Ok(None);
            };
            if inside.as_ref().is_some_and(|inside| *inside != copy) {
                return Ok(None);
            }
            if owned.as_ref() == Some(&copy) {
                return Ok(Some(owner));
            }
            inside = Some(copy);
            let parent = self
                .conn
                .prepare_cached(&format!(
                    "{DELEGATE_THREADS} SELECT parent_thread FROM delegates WHERE child_thread=?1"
                ))?
                .query_row([&current], |row| row.get(0))
                .optional()?;
            let Some(parent) = parent else { return Ok(None) };
            current = parent;
        }
        Err(ProjectError::Storage(
            "Could not find the thread that owns this copy.".into(),
        ))
    }
}
