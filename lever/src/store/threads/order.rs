use super::{
    CheckedFolder, ChosenCopy, DelegatePlan, FinishedTask, Store, TASK_COLUMNS, TaskReturn, assignment_prompt,
    from_json, task_summary,
};
use crate::store::{CopyRoot, NoteInput, NoteReplay};
use crowbar_protocol::lever::{Assignment, LaunchWorkspace, StartNeed, TaskPrerequisite, TaskState, TaskSummary};
use rusqlite::{OptionalExtension, params};
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

const STANDING: &str = "CASE WHEN p.state='done' THEN 'met'
    WHEN p.state IN ('starting','working') THEN 'pending'
    WHEN p.state='interrupted' AND EXISTS (SELECT 1 FROM resumable_tasks r WHERE r.task=p.id)
         AND (p.read_turn IS NULL OR NOT EXISTS (
           SELECT 1 FROM tasks o WHERE o.id=g.within_task AND o.ended_at IS NULL)) THEN 'pending'
    ELSE 'lost' END";

pub(super) const HELD_BACK: &str = "CASE WHEN g.id IN (SELECT id FROM paused_groups) THEN 'paused'
    WHEN parent.waits_stopped AND NOT g.report_only_stop THEN 'stopped'
    WHEN g.delivery='held' AND g.needs_decision
         AND EXISTS (SELECT 1 FROM tasks o WHERE o.id=g.within_task AND o.state IN ('interrupted','stopped')) THEN 'broken-off'
    WHEN EXISTS (
        SELECT 1 FROM goal_group_origins s WHERE s.group_id=g.id AND (
            EXISTS(SELECT 1 FROM queued q WHERE q.thread_id=g.parent_thread AND q.from_person
                AND q.state IN ('queued','steering','confirming') AND (q.goal IS NULL OR q.goal=s.goal))
            OR EXISTS(SELECT 1 FROM turns b LEFT JOIN goal_turns w ON w.thread=b.thread_id AND w.turn=b.turn_number
                WHERE b.thread_id=g.parent_thread AND b.turn_number>g.parent_turn AND b.from_person
                  AND b.state='working' AND (w.goal IS NULL OR w.goal=s.goal))))
        THEN 'instruction'
    ELSE 'free' END";

const WAITING: &str = "t.ended_at IS NULL AND t.state='starting' AND t.id IN (SELECT task FROM waiting_tasks)";

pub(super) fn ready_to_start() -> String {
    format!(
        "{WAITING} AND (g.delivery IN ('collecting','held') OR g.report_only_stop) AND NOT parent.archived
         AND NOT EXISTS (SELECT 1 FROM task_prerequisites d JOIN tasks p ON p.id=d.prerequisite
                         WHERE d.task=t.id AND {STANDING}<>'met')"
    )
}

pub(in crate::store) const ANY_WAITING: &str =
    "SELECT 1 FROM tasks WHERE ended_at IS NULL AND state='starting' LIMIT 1";

const PREREQUISITE_ANSWER_BYTES: usize = 16 * 1024;

pub(crate) struct WaitingTask {
    pub parent: String,
    pub project: Option<String>,
    pub task: TaskSummary,
    pub assignment: Assignment,
    pub copy_root: Option<CopyRoot>,
    pub allowed: bool,
    pub folder: CheckedFolder,
}

fn works_in_a_copy(choice: &Assignment) -> bool {
    matches!(choice.workspace, Some(LaunchWorkspace::Copy(_)))
}

impl WaitingTask {
    pub(crate) fn prompt(&self) -> Cow<'_, str> {
        assignment_prompt(&self.assignment, None)
    }
}

pub(crate) struct PrerequisiteResult {
    pub note_input: Option<NoteInput>,
    pub task: TaskSummary,
    pub answer: Option<String>,
    pub note: Option<&'static str>,
    pub truncated: bool,
}

type Ended = Vec<(String, Option<TaskReturn>)>;

struct LostPrerequisite {
    task: String,
    prerequisite: TaskPrerequisite,
    never_started: bool,
    resumable: bool,
}

impl LostPrerequisite {
    fn reason(&self) -> String {
        let outcome = match self.prerequisite.state {
            TaskState::Stopped => "was stopped",
            TaskState::Interrupted if self.resumable => "was interrupted",
            TaskState::Interrupted => "was interrupted and can’t be resumed",
            TaskState::Refused => "didn’t start",
            _ if self.never_started => "didn’t start",
            _ => "failed",
        };
        format!("This task waited for {}, which {outcome}.", self.prerequisite.name())
    }
}

impl Store {
    pub(super) fn save_waiting(
        &self,
        task: &str,
        choice: &Assignment,
        (allowed, copy, tools): (bool, Option<&ChosenCopy>, crate::store::DelegateTools),
        earlier: &[Option<String>],
    ) -> Result<(), String> {
        let failed = |e| format!("could not save what the task waits for: {e}");
        let mut decided = choice.clone();
        if let Some(copy) = copy {
            decided.workspace = Some(LaunchWorkspace::Copy(Box::new(copy.options.clone())));
            self.conn
                .execute(
                    "UPDATE tasks SET copy=?2 WHERE id=?1",
                    params![task, serde_json::to_string(copy).map_err(|e| e.to_string())?],
                )
                .map_err(failed)?;
        } else if tools == crate::store::DelegateTools::SystemCopy {
            decided.workspace = Some(LaunchWorkspace::SystemCopy {});
        } else if works_in_a_copy(choice) {
            decided.workspace = Some(LaunchWorkspace::Root { folder: None });
        }
        let assignment = serde_json::to_string(&decided).map_err(|e| e.to_string())?;
        self.conn
            .execute(
                "INSERT INTO waiting_tasks (task,assignment,allowed) VALUES (?1,?2,?3)",
                params![task, assignment, allowed],
            )
            .map_err(failed)?;
        for position in &choice.after {
            let prerequisite = (*position as usize)
                .checked_sub(1)
                .and_then(|index| earlier.get(index))
                .and_then(Option::as_ref)
                .ok_or("A task can only wait for earlier tasks of its group that can start.")?;
            self.conn
                .execute(
                    "INSERT OR IGNORE INTO task_prerequisites (task,prerequisite) VALUES (?1,?2)",
                    params![task, prerequisite],
                )
                .map_err(failed)?;
        }
        Ok(())
    }

    pub(crate) fn waiting_assignments(&self, now: i64) -> Result<Vec<crate::store::WaitingAssignment>, String> {
        self.conn
            .prepare_cached(&format!(
                "SELECT g.parent_thread,t.id,m.value FROM tasks t JOIN task_groups g ON g.id=t.group_id
             LEFT JOIN meta m ON m.key='task_deadline:'||t.id WHERE {WAITING} AND t.child_thread IS NULL ORDER BY t.id"
            ))
            .and_then(|mut query| {
                query
                    .query_map([], |row| {
                        Ok(crate::store::WaitingAssignment {
                            parent: row.get(0)?,
                            task: row.get(1)?,
                            deadline: super::timing::deadline(row.get(2)?, now),
                        })
                    })?
                    .collect()
            })
            .map_err(|error| format!("could not read waiting assignments: {error}"))
    }

    pub(crate) fn any_waiting(&self) -> Result<bool, String> {
        self.conn
            .prepare_cached(ANY_WAITING)
            .and_then(|mut query| query.exists([]))
            .map_err(|e| format!("could not look for tasks that wait: {e}"))
    }

    pub(crate) fn due_tasks(&self) -> Result<Vec<WaitingTask>, String> {
        self.due(None, "free")
    }

    pub(crate) fn tasks_ready_under_a_stop(&self) -> Result<Vec<WaitingTask>, String> {
        self.due(None, "stopped")
    }

    pub(crate) fn tasks_ready_under_broken_off_work(&self) -> Result<Vec<WaitingTask>, String> {
        self.due(None, "broken-off")
    }

    pub(crate) fn due_task(&self, task: &str) -> Result<Option<WaitingTask>, String> {
        self.due(Some(task), "free").map(|mut tasks| tasks.pop())
    }

    fn due(&self, task: Option<&str>, held_back: &str) -> Result<Vec<WaitingTask>, String> {
        let failed = |e| format!("could not read the tasks that can start: {e}");
        let ready = ready_to_start();
        let mut due = self
            .conn
            .prepare_cached(&format!(
                "SELECT g.parent_thread,{TASK_COLUMNS},g.folder_id,w.assignment,w.allowed,
                       json_extract(t.copy,'$.root') AS copy_root,
                       (SELECT value FROM meta WHERE key='task_project:'||g.id) AS admitted_project
                 FROM tasks t JOIN task_groups g ON g.id=t.group_id JOIN waiting_tasks w ON w.task=t.id
                 JOIN threads parent ON parent.id=g.parent_thread
                 WHERE {ready} AND (?1 IS NULL OR t.id=?1) AND {HELD_BACK}=?2
                 ORDER BY g.seq,t.position"
            ))
            .map_err(failed)?
            .query_map(params![task, held_back], |row| {
                Ok(WaitingTask {
                    parent: row.get(0)?,
                    project: row.get("admitted_project")?,
                    task: task_summary(row)?,
                    assignment: from_json(row, "assignment", &row.get::<_, String>("assignment")?)?,
                    copy_root: row
                        .get::<_, Option<String>>("copy_root")?
                        .map(|root| from_json(row, "copy_root", &root))
                        .transpose()?,
                    allowed: row.get("allowed")?,
                    folder: CheckedFolder {
                        cwd: row.get("work_folder")?,
                        identity: row.get("folder_id")?,
                    },
                })
            })
            .map_err(failed)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(failed)?;
        for waiting in &mut due {
            if waiting.project.is_none() && !waiting.task.after.is_empty() {
                waiting.project = self.delegation_project(&waiting.parent)?;
            }
        }
        Ok(due)
    }

    fn lost_prerequisites(&self) -> Result<Vec<LostPrerequisite>, String> {
        let failed = |e| format!("could not check what the tasks wait for: {e}");
        let mut lost = self
            .conn
            .prepare_cached(&format!(
                "SELECT t.id,p.id,p.position,CASE WHEN g.note_input IS NULL THEN p.purpose END,
                    p.state,p.id IN (SELECT task FROM waiting_tasks),
                    p.id IN (SELECT task FROM resumable_tasks)
                 FROM tasks t JOIN task_groups g ON g.id=t.group_id
                 JOIN task_prerequisites d ON d.task=t.id JOIN tasks p ON p.id=d.prerequisite
                 WHERE {WAITING} AND g.id NOT IN (SELECT id FROM paused_groups)
                   AND {STANDING}='lost' ORDER BY g.seq,t.position,p.position"
            ))
            .map_err(failed)?
            .query_map([], |row| {
                Ok(LostPrerequisite {
                    task: row.get(0)?,
                    prerequisite: TaskPrerequisite {
                        task: row.get(1)?,
                        position: row.get::<_, i64>(2)? as u64,
                        purpose: row.get(3)?,
                        state: TaskState::from(row.get::<_, String>(4)?),
                    },
                    never_started: row.get(5)?,
                    resumable: row.get(6)?,
                })
            })
            .map_err(failed)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(failed)?;
        lost.dedup_by(|next, first| next.task == first.task);
        Ok(lost)
    }

    pub(crate) fn end_held_out(&self, now: i64) -> Result<Vec<FinishedTask>, String> {
        if self.lost_prerequisites()?.is_empty() {
            return Ok(Vec::new());
        }
        self.all_or_none("end the tasks that can no longer start", || {
            let mut ended = Vec::new();
            self.end_dependents(&mut ended, now)?;
            self.ended_tasks(ended)
        })
    }

    pub(super) fn end_what_waits_for_read_work(&self, now: i64) -> Result<Vec<FinishedTask>, String> {
        let mut ended = Vec::new();
        self.end_dependents(&mut ended, now)?;
        self.ended_tasks(ended)
    }

    pub(crate) fn not_started(&self, task: &str, reason: &str, now: i64) -> Result<Vec<FinishedTask>, String> {
        self.end_unstarted(task, Some(reason), now)
    }

    pub(crate) fn cancel_waiting(&self, task: &str, now: i64) -> Result<Vec<FinishedTask>, String> {
        self.end_unstarted(task, None, now)
    }

    fn end_unstarted(&self, task: &str, reason: Option<&str>, now: i64) -> Result<Vec<FinishedTask>, String> {
        self.all_or_none("end a task that has not started", || {
            let mut ended = Vec::new();
            if self.end_one(task, reason, &mut ended, now)? {
                self.end_dependents(&mut ended, now)?;
            }
            self.ended_tasks(ended)
        })
    }

    fn end_dependents(&self, ended: &mut Ended, now: i64) -> Result<(), String> {
        loop {
            let lost = self.lost_prerequisites()?;
            if lost.is_empty() {
                return Ok(());
            }
            for one in lost {
                if !self.end_one(&one.task, Some(&one.reason()), ended, now)? {
                    return Err("A waiting task could not be ended.".into());
                }
            }
        }
    }

    fn end_one(&self, task: &str, reason: Option<&str>, ended: &mut Ended, now: i64) -> Result<bool, String> {
        let (state, scope) = if reason.is_some() {
            ("failed", None)
        } else {
            ("stopped", Some("task"))
        };
        let group: Option<String> = self
            .conn
            .query_row(
                &format!(
                    "UPDATE tasks AS t SET state=?2,stop_scope=?3,error=?4,ended_at=?5
                     WHERE t.id=?1 AND {WAITING} RETURNING group_id"
                ),
                params![task, state, scope, reason, now],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| format!("could not end the waiting task: {e}"))?;
        let Some(group) = group else { return Ok(false) };
        if reason.is_none() {
            self.stopped_by_parent(&group)?;
        }
        let (parent, summary) = self.assigned_task(task)?;
        ended.push((task.to_owned(), self.finish_group(&parent, &summary)?));
        Ok(true)
    }

    fn ended_tasks(&self, ended: Ended) -> Result<Vec<FinishedTask>, String> {
        ended
            .into_iter()
            .map(|(task, ready)| {
                Ok(FinishedTask {
                    assignment: self.assigned_task(&task)?,
                    ready,
                    held: Vec::new(),
                })
            })
            .collect()
    }

    pub(super) fn assigned_task(&self, task: &str) -> Result<(String, TaskSummary), String> {
        self.conn
            .query_row(
                &format!(
                    "SELECT g.parent_thread,{TASK_COLUMNS} FROM tasks t JOIN task_groups g ON g.id=t.group_id WHERE t.id=?1"
                ),
                [task],
                |row| Ok((row.get(0)?, task_summary(row)?)),
            )
            .map_err(|e| format!("could not read the task: {e}"))
    }

    pub(super) fn stop_waiting(&self) -> Result<(), String> {
        self.conn
            .execute(
                &format!(
                    "UPDATE tasks AS t SET state='stopped',stop_scope=COALESCE(stop_scope,'thread'),ended_at=unixepoch()
                     WHERE {WAITING} AND group_id IN (
                        SELECT id FROM task_groups WHERE delivery='suppressed' AND (NOT report_only_stop
                           OR NOT EXISTS (SELECT 1 FROM meta WHERE key='pause_revision:'||task_groups.id)))"
                ),
                [],
            )
            .map(drop)
            .map_err(|e| format!("could not stop the waiting tasks: {e}"))
    }

    pub(super) fn close_waiting(&self, group: &str, now: i64) -> Result<(), String> {
        self.conn
            .execute(
                &format!(
                    "UPDATE tasks AS t SET state='failed',error='The group was closed before this task started.',ended_at=?2
                     WHERE {WAITING} AND group_id=?1"
                ),
                params![group, now],
            )
            .map(drop)
            .map_err(|e| format!("could not end the group's waiting tasks: {e}"))
    }

    pub(crate) fn begin_waiting(
        &self,
        task: &str,
        plan: &DelegatePlan,
        now: i64,
        project_limit: u8,
    ) -> Result<Option<(String, TaskSummary)>, String> {
        self.record_task_start("start the waiting task", std::slice::from_ref(plan), || {
            let Some(waiting) = self.due_task(task)? else {
                return Ok(None);
            };
            if !self.waiting_goal_current(&waiting)? {
                return Ok(None);
            }
            self.check_goal_wake(
                &waiting.parent,
                crate::store::GoalWake::Assignment {
                    group: &waiting.task.group,
                    task: &waiting.task.id,
                },
            )?;
            if let Some(project) = &waiting.project {
                if self.delegation_project(&waiting.parent)?.as_ref() != Some(project)
                    || self.project_capacity(project, project_limit)?.active >= usize::from(project_limit)
                {
                    return Ok(None);
                }
                self.bind_group_project(&waiting.task.group, project)?;
            } else if waiting.assignment.after.is_empty() {
                return Err("This task has no project admission.".into());
            }
            let choice = &waiting.assignment;
            if plan.access() != waiting.task.access || plan.mode() != waiting.task.mode {
                return Err("A waiting task starts only with the access it was given.".into());
            }
            if plan.copy().is_some() != works_in_a_copy(choice)
                || (plan.tools() == crate::store::DelegateTools::SystemCopy) != waiting.task.system_copy.is_some()
            {
                return Err("A waiting task starts only in the place it was given.".into());
            }
            if let (Some(root), Some(taken)) = (&waiting.copy_root, plan.copy()) {
                let managed = self
                    .copy_for_thread(&waiting.parent)
                    .map_err(|error| error.message().to_owned())?;
                if !root.matches(&taken.copy.source, managed.as_ref().map(|(copy, _)| copy.as_ref()))
                    || waiting
                        .project
                        .as_ref()
                        .is_some_and(|project| *project != taken.copy.project)
                {
                    return Err("A waiting task needs a copy of the folder it was given.".into());
                }
            }
            let (child, turn) = self
                .begin_child(
                    &waiting.parent,
                    &waiting.folder.cwd,
                    choice,
                    &waiting.prompt(),
                    plan,
                    now,
                )?
                .ok_or("A waiting task needs a child to start.")?;
            let started = self
                .conn
                .execute(
                    &format!(
                        "UPDATE tasks AS t SET state='working',child_thread=?2,child_turn=?3,created_at=?4,system_copy=?5
                         WHERE t.id=?1 AND {WAITING}"
                    ),
                    params![task, child, turn, now, super::delegates::system_copy_start(plan,Some(&child))?],
                )
                .and_then(|started| {
                    self.conn.execute("DELETE FROM waiting_tasks WHERE task=?1", [task])?;
                    Ok(started)
                })
                .map_err(|e| format!("could not start the waiting task: {e}"))?;
            if started != 1 {
                return Err("The task no longer waits.".into());
            }
            self.bind_assignment_goal(task)?;
            self.save_own_mode(&waiting.parent, task, choice, plan)?;
            self.assigned_task(task).map(Some)
        })
    }

    pub(crate) fn prerequisite_results(
        &self,
        task: &str,
        unavailable: &[&str],
    ) -> Result<Vec<PrerequisiteResult>, String> {
        let failed = |e| format!("could not read what the task waited for: {e}");
        self.conn
            .prepare(&format!(
                "SELECT g.parent_thread,{TASK_COLUMNS},(SELECT max(id) FROM goal_note_inputs WHERE turn_id=c.id) AS answer_input,receiver.child_thread AS recipient,
                 g.note_input IS NOT NULL AS protected_brief,
                 CASE WHEN c.id IS NOT NULL THEN coalesce(substr(CAST(c.answer AS BLOB),1,?2),X'') END AS answer_start
                 FROM task_prerequisites d JOIN tasks t ON t.id=d.prerequisite JOIN task_groups g ON g.id=t.group_id
                 JOIN tasks receiver ON receiver.id=d.task
                 LEFT JOIN turns c ON c.thread_id=t.child_thread AND c.turn_number=t.child_turn
                 WHERE d.task=?1 ORDER BY t.position"
            ))
            .map_err(failed)?
            .query_map(params![task, PREREQUISITE_ANSWER_BYTES as i64 + 1], |row| {
                let recipient: Option<String> = row.get("recipient")?;
                let replay = self.task_answer_replay(row, recipient.as_deref(), unavailable)?;
                let withhold = replay == NoteReplay::Withheld;
                let bytes: Option<Vec<u8>> = if withhold { None } else { row.get("answer_start")? };
                let truncated = bytes.as_ref().is_some_and(|text| text.len() > PREREQUISITE_ANSWER_BYTES);
                let answer = bytes.map(|mut text| {
                    text.truncate(PREREQUISITE_ANSWER_BYTES);
                    text.utf8_chunks().next().map_or("", |chunk| chunk.valid()).to_owned()
                });
                Ok(PrerequisiteResult {
                    note_input: replay.delivered(answer.as_ref().is_some_and(|text| !text.is_empty())),
                    task: super::task_for_agent(row)?,
                    note: withhold.then_some(super::goal_notes::WITHHELD),
                    truncated,
                    answer,
                })
            })
            .map_err(failed)?
            .collect::<Result<_, _>>()
            .map_err(failed)
    }

    pub(crate) fn set_preparing_copies(
        &self,
        preparing: &BTreeSet<String>,
        resting: &BTreeSet<String>,
    ) -> Result<(), String> {
        let failed = |e| format!("could not note which copies are being made: {e}");
        let saved = |sql: &str| -> Result<BTreeSet<String>, String> {
            self.conn
                .prepare_cached(sql)
                .and_then(|mut query| query.query_map([], |row| row.get(0))?.collect())
                .map_err(failed)
        };
        let current = saved("SELECT task FROM preparing_task_copies")?;
        let paused = saved("SELECT task FROM resting_task_copies")?;
        if current == *preparing && paused == *resting {
            return Ok(());
        }
        self.all_or_none("note which copies are being made", || {
            for task in paused.symmetric_difference(resting) {
                let sql = if resting.contains(task) {
                    "INSERT INTO resting_task_copies VALUES (?1)"
                } else {
                    "DELETE FROM resting_task_copies WHERE task=?1"
                };
                self.conn.execute(sql, [task]).map_err(failed)?;
                self.conn
                    .execute("INSERT OR IGNORE INTO changed_waits VALUES (?1)", [task])
                    .map_err(failed)?;
            }
            for task in current.symmetric_difference(preparing) {
                let sql = if preparing.contains(task) {
                    "INSERT INTO preparing_task_copies VALUES (?1)"
                } else {
                    "DELETE FROM preparing_task_copies WHERE task=?1"
                };
                self.conn.execute(sql, [task]).map_err(failed)?;
                self.conn
                    .execute("INSERT OR IGNORE INTO changed_waits VALUES (?1)", [task])
                    .map_err(failed)?;
            }
            Ok(())
        })
    }

    pub(crate) fn set_start_needs(&self, needs: &BTreeMap<String, StartNeed>) -> Result<(), String> {
        let failed = |e| format!("could not note what the starts need: {e}");
        let noted: BTreeMap<String, StartNeed> = self
            .conn
            .prepare_cached("SELECT task,need FROM start_needs")
            .and_then(|mut query| {
                query
                    .query_map([], |row| Ok((row.get(0)?, row.get::<_, String>(1)?.into())))?
                    .collect()
            })
            .map_err(failed)?;
        if noted == *needs {
            return Ok(());
        }
        self.all_or_none("note what the starts need", || {
            self.conn.execute("DELETE FROM start_needs", []).map_err(failed)?;
            for (task, need) in needs {
                self.conn
                    .execute("INSERT INTO start_needs VALUES (?1,?2)", params![task, need.as_str()])
                    .map_err(failed)?;
            }
            for task in noted.keys().chain(needs.keys()) {
                if noted.get(task) != needs.get(task) {
                    self.conn
                        .execute("INSERT OR IGNORE INTO changed_waits VALUES (?1)", [task])
                        .map_err(failed)?;
                }
            }
            Ok(())
        })
    }

    pub(crate) fn take_changed_waits(&self) -> Result<Vec<(String, TaskSummary)>, String> {
        let failed = |e| format!("could not read the waiting tasks that changed: {e}");
        let changed = self
            .conn
            .prepare_cached("SELECT 1 FROM changed_waits LIMIT 1")
            .and_then(|mut query| query.exists([]))
            .map_err(failed)?;
        if !changed {
            return Ok(Vec::new());
        }
        let tasks = self
            .conn
            .prepare_cached(&format!(
                "SELECT g.parent_thread,{TASK_COLUMNS} FROM changed_waits c
                 CROSS JOIN tasks t ON t.id=c.id JOIN task_groups g ON g.id=t.group_id ORDER BY g.seq,t.position"
            ))
            .and_then(|mut query| {
                query
                    .query_map([], |row| Ok((row.get(0)?, task_summary(row)?)))?
                    .collect::<Result<Vec<_>, _>>()
            })
            .map_err(failed)?;
        self.conn.execute("DELETE FROM changed_waits", []).map_err(failed)?;
        self.with_changes(tasks)
    }
}
