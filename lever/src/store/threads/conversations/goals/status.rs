mod continuations;
mod decisions;
mod evidence;
mod paired;

use super::{GoalRequest, GoalRevision, GoalState, ProjectError};
use crate::store::threads::{ATTACHED_BRANCH, from_json, single_line_preview};
use crowbar_protocol::lever::{
    ActState, GoalApplication, GoalAttention, GoalChanges, GoalCheck, GoalDesktopAsk, GoalResult, GoalStatus, GoalTask,
    GoalVersionGroup, GoalWait, RequestLink, StartNeed, TaskChild, TaskState, TurnState, note_hides_text,
    task_start_status,
};
use rusqlite::{Connection, OptionalExtension, params};
use std::collections::{BTreeMap, BTreeSet};

const TASKS: usize = 8;
const VERSION_GROUPS: usize = 8;
const VISIBLE: &str = "WITH visible AS (
    SELECT w.id,w.goal,w.revision,w.thread,w.turn,w.assignment,w.completed,w.latest_application
    FROM goal_turns w JOIN threads h ON h.id=w.thread
    WHERE w.goal=?1 AND NOT h.archived AND h.project_choices IS NULL
      AND NOT EXISTS (SELECT 1 FROM thread_sides s WHERE s.child=w.thread AND NOT s.independent)
      AND (h.project_id=?2 AND h.project_state IN ('chosen','matched') OR h.project_id IS NULL AND EXISTS (
        SELECT 1 FROM tasks a WHERE a.id=w.assignment AND a.child_thread=w.thread AND a.limited_to<>'parent'))
      AND w.thread NOT IN (SELECT value FROM json_each(?3)))";
const VISIBLE_TASKS: &str = "WHERE w.goal=?1
    AND (EXISTS (SELECT 1 FROM visible v WHERE v.thread=g.parent_thread AND v.turn=g.parent_turn)
        OR EXISTS (SELECT 1 FROM goal_routes r JOIN project_goals p ON p.id=r.goal
            WHERE r.group_id=g.id AND p.thread=g.parent_thread AND p.project=?2
            AND p.thread NOT IN (SELECT value FROM json_each(?3))))
    AND NOT EXISTS (SELECT 1 FROM fleet_inbox f WHERE f.task=t.id)
    AND NOT EXISTS (SELECT 1 FROM promotions p WHERE p.child_thread=t.child_thread)
    AND NOT EXISTS (SELECT 1 FROM fleet_outbox f WHERE f.task=t.id
        AND f.binding->'$.goal' IS NULL AND f.summary->>'$.independent')";

pub(super) struct Activity<'a> {
    db: &'a Connection,
    project: &'a str,
    unavailable_history: &'a [&'a str],
    unavailable: String,
    requests: BTreeMap<String, BTreeSet<RequestLink>>,
}

fn preview(text: Option<String>) -> Option<String> {
    single_line_preview(text).filter(|line| !note_hides_text(line))
}

impl<'a> Activity<'a> {
    pub(super) fn new(
        db: &'a Connection,
        project: &'a str,
        thread: &str,
        pending: &[GoalRequest<'_>],
        unavailable: &'a [&'a str],
    ) -> Result<Self, ProjectError> {
        let mut excluded = unavailable.iter().map(|id| (*id).to_owned()).collect::<BTreeSet<_>>();
        if db.prepare_cached("SELECT 1 FROM promotions")?.exists([])? {
            let mut independent = db.prepare_cached(&format!(
                "WITH RECURSIVE roots(id,turn) AS (SELECT child_thread,NULL FROM promotions), {ATTACHED_BRANCH}
                 SELECT id FROM roots UNION ALL SELECT child FROM branch"
            ))?;
            for id in independent.query_map([], |row| row.get::<_, String>(0))? {
                excluded.insert(id?);
            }
        }
        let mut requests = BTreeMap::<String, BTreeSet<RequestLink>>::new();
        let mut owner = db.prepare_cached(
            "SELECT w.goal FROM goal_turns w JOIN project_goals g ON g.id=w.goal
             JOIN threads h ON h.id=w.thread
             WHERE w.thread=?1 AND w.turn=?2 AND g.project=?3 AND g.thread=?4
               AND NOT h.archived AND h.project_choices IS NULL
               AND (h.project_id=g.project AND h.project_state IN ('chosen','matched') OR h.project_id IS NULL AND EXISTS (
                 SELECT 1 FROM tasks t WHERE t.id=w.assignment AND t.child_thread=h.id AND t.limited_to<>'parent'))
               AND NOT EXISTS (SELECT 1 FROM goal_revisions r WHERE r.goal=w.goal
                               AND r.revision>w.revision AND (r.state IN ('stopped','finished') OR r.action='correct'))
               AND (?5 IS NULL OR EXISTS (SELECT 1 FROM subagents s
                    WHERE s.id=?5 AND s.thread_id=w.thread AND s.owner_turn=w.turn))",
        )?;
        let mut proposal = db.prepare_cached(
            "SELECT 1 FROM project_goals g JOIN goal_revisions r ON r.goal=g.id
             JOIN turns t ON t.thread_id=g.thread AND t.turn_number=?3
             JOIN threads h ON h.id=g.thread
             WHERE g.project=?1 AND g.thread=?2 AND g.id=?4 AND r.revision=?5 AND r.state='open'
               AND t.state='working' AND t.from_person AND t.sent_by IS NULL
               AND NOT h.archived AND h.project_id=g.project AND h.project_choices IS NULL
               AND h.project_state IN ('chosen','matched')
               AND NOT EXISTS (SELECT 1 FROM goal_turns w WHERE w.thread=g.thread AND w.turn=t.turn_number)
               AND r.revision=(SELECT max(revision) FROM goal_revisions WHERE goal=g.id)",
        )?;
        for GoalRequest { link, helper, target } in pending {
            if excluded.contains(&link.thread) {
                continue;
            }
            let bound: Option<String> = owner
                .query_row(params![link.thread, link.turn as i64, project, thread, helper], |row| {
                    row.get(0)
                })
                .optional()?;
            let goal = match (bound, target) {
                (Some(goal), None) => goal,
                (_, Some(_)) if link.share || helper.is_some() || link.thread != thread => continue,
                (Some(goal), Some(work)) if goal == work.goal => goal,
                (None, Some(work))
                    if proposal.exists(params![
                        project,
                        thread,
                        link.turn as i64,
                        work.goal,
                        work.expected_revision as i64
                    ])? =>
                {
                    work.goal.clone()
                }
                _ => continue,
            };
            requests.entry(goal).or_default().insert(link.clone());
        }
        Ok(Self {
            db,
            project,
            unavailable_history: unavailable,
            unavailable: serde_json::to_string(&excluded).map_err(|e| ProjectError::Storage(e.to_string()))?,
            requests,
        })
    }

    pub(super) fn visible_turn(&self, goal: &str, thread: &str, turn: u64) -> rusqlite::Result<bool> {
        self.db
            .prepare_cached(&format!("{VISIBLE} SELECT 1 FROM visible WHERE thread=?4 AND turn=?5"))?
            .exists(params![goal, self.project, self.unavailable, thread, turn as i64])
    }

    pub(super) fn check_destinations(&self, goal: &mut GoalRevision) -> rusqlite::Result<()> {
        for route in &mut goal.routes {
            let Some(target) = &route.destination else { continue };
            route.unavailable = if route.independent {
                self.unavailable_history.contains(&target.thread.as_str())
                    || !self
                        .db
                        .prepare_cached("SELECT 1 FROM threads WHERE id=?1 AND NOT archived")?
                        .exists([&target.thread])?
            } else {
                !self.visible_turn(&goal.goal, &target.thread, target.turn)?
            };
        }
        Ok(())
    }

    pub(super) fn read(
        &mut self,
        goal: &GoalRevision,
        queue: Option<&crowbar_protocol::lever::ProjectQueue>,
        include_notes: bool,
    ) -> Result<GoalStatus, ProjectError> {
        let mut status = GoalStatus {
            kind: GoalAttention::Unknown,
            next: String::new(),
            requests: self.requests.remove(&goal.goal).into_iter().flatten().collect(),
            decisions: Vec::new(),
            instruction_turn: None,
            desktop_asks: Vec::new(),
            result: None,
            changes: None,
            check: None,
            integration: self
                .db
                .prepare_cached(
                    "SELECT point,revision FROM goal_integrations WHERE goal=?1 ORDER BY sequence DESC LIMIT 1",
                )?
                .query_row([&goal.goal], |row| {
                    Ok(GoalApplication {
                        point: row.get(0)?,
                        revision: row.get::<_, i64>(1)? as u64,
                    })
                })
                .optional()?,
            wait: None,
            evidence: Vec::new(),
            earlier_evidence: false,
            tasks: Vec::new(),
            more_tasks: false,
            version_groups: Vec::new(),
            more_version_groups: false,
        };
        let mut closed = 0;
        let mut later_failure = false;
        if status.integration.is_some()
            || goal.scope.as_ref().is_some_and(|scope| scope.groups > 0)
            || self
                .db
                .prepare_cached(
                    "SELECT 1 FROM goal_turns WHERE goal=?1 UNION ALL SELECT 1 FROM goal_routes WHERE goal=?1",
                )?
                .exists([&goal.goal])?
        {
            closed = self
                .db
                .prepare_cached(
                    "SELECT coalesce(max(CASE WHEN action='correct' THEN revision-1 ELSE revision END),0)
                 FROM goal_revisions WHERE goal=?1 AND (state IN ('stopped','finished') OR action='correct')",
                )?
                .query_row([&goal.goal], |row| row.get::<_, i64>(0))? as u64;
            if let Some(scope) = &goal.scope {
                if scope.background > 0 {
                    status.desktop_asks = self
                        .db
                        .prepare_cached(&format!(
                            "{VISIBLE} SELECT w.thread,w.turn,a.id FROM visible w
                         JOIN pending_root_asks a ON a.thread_id=w.thread AND a.turn_number=w.turn
                         WHERE w.revision>?4 ORDER BY a.created_at,a.id"
                        ))?
                        .query_map(
                            params![goal.goal, self.project, self.unavailable, closed as i64],
                            |row| {
                                Ok(GoalDesktopAsk {
                                    thread: row.get(0)?,
                                    turn: row.get::<_, i64>(1)? as u64,
                                    id: row.get(2)?,
                                })
                            },
                        )?
                        .collect::<rusqlite::Result<_>>()?;
                }
                if scope.waits > 0 {
                    status.wait = self.wait(&goal.goal, closed)?;
                }
            }
            if let Some((result, after_application)) = self.result(&goal.goal, closed)? {
                later_failure = after_application
                    && result.revision > closed
                    && matches!(
                        result.state,
                        TurnState::Failed | TurnState::Interrupted | TurnState::Stopped
                    );
                status.result = Some(result);
            }
            status.changes = self.changes(&goal.goal)?;
            status.check = self.check(&goal.goal)?;
            self.instructions(goal, &mut status)?;
            self.file_evidence(&goal.goal, &mut status)?;
            if include_notes {
                self.note_evidence(&goal.goal, &mut status)?;
            }
            status.tasks = self.tasks(&goal.goal, closed)?;
            status.more_tasks = status.tasks.len() > TASKS;
            status.tasks.truncate(TASKS);
            status.version_groups = self.version_groups(&goal.goal, &status)?;
            status.more_version_groups = status.version_groups.len() > VERSION_GROUPS;
            status.version_groups.truncate(VERSION_GROUPS);
            if let Some(queue) = queue {
                for task in status.tasks.iter_mut().filter(|task| task.paired.is_none()) {
                    if let Some(live) = queue.for_goal(Some(&goal.goal)).find(|a| a.task == task.id) {
                        task.waiting.clone_from(&live.waiting_for);
                    }
                }
            }
        }
        (status.kind, status.next) = attention(goal, &status, closed, later_failure);
        Ok(status)
    }

    fn result(&self, goal: &str, closed: u64) -> rusqlite::Result<Option<(GoalResult, bool)>> {
        self.db
            .prepare_cached(&format!(
                "{VISIBLE}, latest AS (
                SELECT w.thread,w.turn,w.revision,w.assignment,w.id AS work,w.latest_application,t.state,t.id FROM visible w
                JOIN turns t ON t.thread_id=w.thread AND t.turn_number=w.turn
                WHERE t.state<>'working' AND NOT t.import_pending
                ORDER BY w.revision>?4 DESC,(w.revision<=?4 AND t.state='stopped'),w.completed DESC,t.ended_at DESC,t.id DESC LIMIT 1)
             SELECT l.thread,l.turn,l.revision,l.assignment,l.state,
                    CASE WHEN l.state='done' AND NOT EXISTS(SELECT 1 FROM goal_note_sources WHERE turn_id=l.id)
                         AND NOT EXISTS(SELECT 1 FROM goal_note_readers WHERE id=l.id)
                         AND NOT EXISTS(SELECT 1 FROM tasks WHERE id=l.assignment AND used_goal_notes)
                         THEN substr(t.answer,1,512) END, l.state='done' AND t.answer<>''
                    ,coalesce(l.latest_application >= (SELECT max(sequence) FROM goal_integrations WHERE goal=?1),0)
             FROM latest l JOIN turns t ON t.id=l.id"
            ))?
            .query_row(params![goal, self.project, self.unavailable, closed as i64], |row| {
                Ok((GoalResult {
                    thread: row.get(0)?,
                    turn: row.get::<_, i64>(1)? as u64,
                    revision: row.get::<_, i64>(2)? as u64,
                    task: row.get(3)?,
                    state: TurnState::from(row.get::<_, String>(4)?),
                    excerpt: preview(row.get(5)?),
                    answered: row.get(6)?,
                }, row.get(7)?))
            })
            .optional()
    }

    fn wait(&self, goal: &str, closed: u64) -> rusqlite::Result<Option<GoalWait>> {
        self.db
            .prepare_cached(&format!(
                "{VISIBLE} SELECT w.thread,w.turn,a.id,substr(a.what,1,256),a.held IS NOT NULL
             FROM visible w JOIN waits a ON a.goal_source=w.id WHERE w.revision>?4 AND a.held IS NOT 'passed'
             ORDER BY a.seq DESC LIMIT 1"
            ))?
            .query_row(params![goal, self.project, self.unavailable, closed as i64], |row| {
                Ok(GoalWait {
                    thread: row.get(0)?,
                    turn: row.get::<_, i64>(1)? as u64,
                    id: row.get(2)?,
                    what: preview(row.get(3)?).unwrap_or_else(|| "A saved event".into()),
                    held: row.get(4)?,
                })
            })
            .optional()
    }

    fn changes(&self, goal: &str) -> rusqlite::Result<Option<GoalChanges>> {
        self.db
            .prepare_cached(&format!(
                "{VISIBLE} SELECT w.thread,w.turn,c.file_count,c.incomplete FROM visible w
             JOIN turns t ON t.thread_id=w.thread AND t.turn_number=w.turn
             JOIN turn_changes c ON c.turn_id=t.id AND c.project=?2
             WHERE t.state<>'working' AND c.files IS NOT NULL AND (c.file_count>0 OR c.incomplete)
             ORDER BY c.compared_at DESC,w.completed DESC,t.id DESC LIMIT 1"
            ))?
            .query_row(params![goal, self.project, self.unavailable], |row| {
                Ok(GoalChanges {
                    thread: row.get(0)?,
                    turn: row.get::<_, i64>(1)? as u64,
                    files: row.get(2)?,
                    incomplete: row.get(3)?,
                })
            })
            .optional()
    }

    fn check(&self, goal: &str) -> rusqlite::Result<Option<GoalCheck>> {
        self.db
            .prepare_cached(&format!(
                "{VISIBLE} SELECT w.thread,w.turn,a.id,a.state,t.state
             FROM visible w JOIN acts a ON a.thread_id=w.thread AND a.turn_number=w.turn
             JOIN turns t ON t.thread_id=w.thread AND t.turn_number=w.turn
             WHERE a.test_command ORDER BY a.rowid DESC LIMIT 1"
            ))?
            .query_row(params![goal, self.project, self.unavailable], |row| {
                let mut state = ActState::from(row.get::<_, String>(3)?);
                if matches!(state, ActState::Working | ActState::Pending) {
                    state = match TurnState::from(row.get::<_, String>(4)?) {
                        TurnState::Working => state,
                        TurnState::Stopped => ActState::Stopped,
                        _ => ActState::Other("interrupted".into()),
                    };
                }
                Ok(GoalCheck {
                    thread: row.get(0)?,
                    turn: row.get::<_, i64>(1)? as u64,
                    id: row.get(2)?,
                    state,
                })
            })
            .optional()
    }

    fn version_groups(&self, goal: &str, status: &GoalStatus) -> rusqlite::Result<Vec<GoalVersionGroup>> {
        if !status.more_tasks {
            let mut seen = BTreeSet::new();
            return Ok(status
                .tasks
                .iter()
                .filter(|task| task.version.is_some() && seen.insert(&task.group))
                .map(|task| GoalVersionGroup {
                    group: task.group.clone(),
                    thread: task.thread.clone(),
                    turn: task.turn,
                })
                .collect());
        }
        self.db
            .prepare_cached(&format!(
                "{VISIBLE} SELECT g.id,g.parent_thread,g.parent_turn
             FROM goal_group_origins w JOIN task_groups g ON g.id=w.group_id
             JOIN tasks t ON t.group_id=g.id
             {VISIBLE_TASKS} AND t.copy->>'$.alternative.decision' IS NOT NULL
             GROUP BY g.id ORDER BY g.seq DESC LIMIT ?4"
            ))?
            .query_map(
                params![goal, self.project, self.unavailable, VERSION_GROUPS as i64 + 1],
                |row| {
                    Ok(GoalVersionGroup {
                        group: row.get(0)?,
                        thread: row.get(1)?,
                        turn: row.get::<_, i64>(2)? as u64,
                    })
                },
            )?
            .collect()
    }

    fn tasks(&self, goal: &str, closed: u64) -> rusqlite::Result<Vec<GoalTask>> {
        self.db
            .prepare_cached(&format!(
                "{VISIBLE} SELECT t.id,g.id,g.parent_thread,g.parent_turn,t.state,
                CASE WHEN g.note_input IS NULL THEN substr(coalesce(t.purpose,g.purpose),1,512) END,
                c.thread,c.turn,
                CASE WHEN p.id IS NOT NULL AND json_extract(p.setup,'$') IS NOT 'removed' THEN h.copy_id END,
                n.need,
                (SELECT CAST(value AS INTEGER) FROM meta WHERE key='task_queue:'||t.id),
                EXISTS (SELECT 1 FROM task_prerequisites d JOIN tasks r ON r.id=d.prerequisite
                        WHERE d.task=t.id AND r.state<>'done'),
                EXISTS (SELECT 1 FROM preparing_task_copies x WHERE x.task=t.id),
                CASE WHEN h.copy_id=t.goal_copy_id AND t.state='done' AND child.state='done' AND NOT child.incomplete
                     AND child.assignment_start='initial' AND edits.base=h.cwd
                     AND edits.files IS NOT NULL AND edits.compared_at IS NOT NULL AND NOT edits.incomplete
                     AND (edits.file_count>0 OR edits.project_unchanged)
                     AND NOT EXISTS (SELECT 1 FROM goal_turns other WHERE other.assignment=t.id AND other.id<>c.id)
                     AND NOT EXISTS (SELECT 1 FROM task_groups nested WHERE nested.within_task=t.id)
                     AND NOT EXISTS (SELECT 1 FROM project_copies p WHERE p.id=h.copy_id AND p.detached_work>child.id)
                     AND NOT EXISTS (
                         SELECT 1 FROM copy_work later
                         JOIN threads later_thread ON later_thread.id=later.thread
                         WHERE later.copy=h.copy_id AND later.turn_id>child.id
                           AND (later_thread.copy_id IS NOT h.copy_id
                                OR later.assignment IS NULL OR later.assignment=t.id)
                     )
                     THEN edits.file_count END,
                w.revision,t.copy->>'$.alternative.decision',t.copy->>'$.alternative.chosen' AS chosen,
                f.summary AS fleet,f.pair AS pairing,link.link AS saved_link,substr(f.answer,1,512) AS excerpt,
                t.instance,t.model,t.effort,t.limited_to,
                t.ended_at IS NULL AND t.stop_scope IS NOT NULL AS stopping,
                CASE WHEN g.delivery='held' AND w.revision>?4 AND f.binding->'$.goal' IS NOT NULL
                     AND t.ended_at IS NOT NULL THEN coalesce((SELECT held FROM goal_wakes WHERE group_id=g.id),'') END AS held_report
             FROM goal_group_origins w JOIN task_groups g ON g.id=w.group_id
             JOIN tasks t ON t.group_id=g.id
             LEFT JOIN fleet_outbox f ON f.task=t.id
             LEFT JOIN project_links link ON link.local=f.binding->>'$.goal.project' AND link.owner=f.binding->>'$.destination'
             LEFT JOIN visible c ON c.thread=t.child_thread AND c.turn=t.child_turn AND c.assignment=t.id
             LEFT JOIN threads h ON h.id=c.thread
             LEFT JOIN project_copies p ON p.id=h.copy_id
             LEFT JOIN turns child ON child.thread_id=c.thread AND child.turn_number=c.turn
             LEFT JOIN turn_changes edits ON edits.turn_id=child.id AND edits.project=?2
             LEFT JOIN start_needs n ON n.task=t.id
             {VISIBLE_TASKS}
             ORDER BY f.task IS NOT NULL AND t.ended_at IS NULL AND NOT (f.summary->>'$.independent')
                      AND (t.stop_scope IS NOT NULL OR f.summary->>'$.state' IN ('local-decision','question')) DESC,
                      f.binding->'$.goal' IS NOT NULL AND t.ended_at IS NULL AND NOT (f.summary->>'$.independent') DESC,
                      w.revision>?4 AND t.ended_at IS NULL DESC,
                      held_report IS NOT NULL DESC,
                      g.seq DESC,t.position LIMIT ?5"
            ))?
            .query_map(
                params![goal, self.project, self.unavailable, closed as i64, TASKS as i64 + 1],
                |row| {
                    let group = row.get::<_, String>(1)?;
                    let thread = row.get::<_, String>(2)?;
                    let state = TaskState::from(row.get::<_, String>(4)?);
                    let paired = paired::assignment(row)?;
                    let waiting = if let Some(held) = row.get::<_, Option<String>>("held_report")? {
                        Some(paired::held_report(self.db, &thread, &group, &held)?)
                    } else if paired.is_none() && state == TaskState::Starting {
                        let need = row.get::<_, Option<String>>(9)?.map(StartNeed::from);
                        let reason = task_start_status(need.as_ref(), row.get(10)?, row.get(12)?);
                        if reason.is_none() && row.get::<_, bool>(11)? {
                            Some("Waiting for earlier tasks to succeed.".into())
                        } else {
                            reason
                        }
                    } else {
                        None
                    };
                    let child = match row.get(6)? {
                        Some(thread) => Some(TaskChild {
                            thread,
                            turn: row.get::<_, i64>(7)? as u64,
                        }),
                        None => None,
                    };
                    let version = match row.get::<_, Option<i64>>(15)? {
                        Some(decision) => Some(Box::new(crowbar_protocol::lever::GoalVersion {
                            assigned_revision: row.get::<_, i64>(14)? as u64,
                            decision: decision as u64,
                            chosen: row
                                .get::<_, Option<String>>("chosen")?
                                .map(|data| from_json(row, "chosen", &data))
                                .transpose()?,
                        })),
                        None => None,
                    };
                    Ok(GoalTask {
                        paired,
                        id: row.get(0)?,
                        group,
                        version,
                        thread,
                        turn: row.get::<_, i64>(3)? as u64,
                        state,
                        purpose: preview(row.get(5)?),
                        child,
                        copy: row.get(8)?,
                        changed_files: row.get(13)?,
                        waiting,
                    })
                },
            )?
            .collect()
    }
}

fn attention(goal: &GoalRevision, status: &GoalStatus, closed: u64, later_failure: bool) -> (GoalAttention, String) {
    use GoalAttention::*;
    match goal.state {
        GoalState::Finished => return (Finished, "Reopen to continue.".into()),
        GoalState::Stopped => return (Stopped, "Check what took effect before resuming.".into()),
        GoalState::Other(_) => return (Unknown, "Check this goal before sending work.".into()),
        _ => {}
    }
    if status.request_count() > 0 {
        let next = match (status.requests.len(), status.desktop_asks.len()) {
            (0, 1) => "Answer the ask on the desktop.".into(),
            (0, n) => format!("Check the {n} asks on the desktop."),
            (1, 0) => "Open the request in the drawer.".into(),
            (n, 0) => format!("Open each of the {n} requests in the drawer."),
            _ => "Check the requests in the drawer and on the desktop.".into(),
        };
        return (Decision, next);
    }
    if let Some(next) = paired::attention(status, closed, goal.revision) {
        return next;
    }
    if goal.state == GoalState::AwaitingReview {
        return (Review, "Review the result and decide what to keep.".into());
    }
    if let Some(scope) = goal.scope.as_deref() {
        if scope.turn.is_some() || scope.working > 0 || scope.background > 0 {
            return (Underway, "Follow the work or stop this goal.".into());
        }
        if let Some(wait) = &status.wait {
            let reason = if wait.held {
                format!("Wait on hold · {}", wait.what)
            } else {
                format!("Waiting for an event · {}", wait.what)
            };
            return (Waiting, reason);
        }
        if scope.starting > 0 {
            let reason = status.tasks.iter().find_map(|task| task.waiting.clone());
            return (Waiting, reason.unwrap_or_else(|| "Waiting for a task to start.".into()));
        }
        if scope.queued > 0 {
            return (Waiting, "Message queued until the conversation is free.".into());
        }
        if scope.reports > 0 {
            return (Review, "Check the results waiting to return.".into());
        }
        return (Waiting, "Waiting for task results.".into());
    }
    if let Some(application) = &status.integration
        && application.revision > closed
        && !later_failure
    {
        let next = if application.revision == goal.revision {
            "Review the selected changes and the check in the project."
        } else {
            "Compare the saved changes with the current instructions."
        };
        return (Review, next.into());
    }
    if status.result.is_none()
        && let Some(paired) = status
            .tasks
            .iter()
            .filter_map(|task| task.paired.as_ref())
            .find(|p| p.revision > closed)
    {
        return (Review, paired.next(goal.revision).into());
    }
    if let Some(result) = &status.result
        && result.revision > closed
    {
        let same_turn = |thread: &str, turn| result.thread == thread && result.turn == turn;
        let evidence = result.has_answer()
            || status
                .changes
                .as_ref()
                .is_some_and(|change| same_turn(&change.thread, change.turn))
            || status
                .check
                .as_ref()
                .is_some_and(|check| same_turn(&check.thread, check.turn));
        return match result.state {
            TurnState::Done if evidence => {
                let next = if result.revision < goal.revision {
                    "Compare the earlier result with your revised goal."
                } else {
                    "Review the result before finishing this goal."
                };
                (Review, next.into())
            }
            TurnState::Interrupted => (
                Waiting,
                "Work was interrupted. Check the saved work before continuing.".into(),
            ),
            TurnState::Failed => (Waiting, "The turn failed. Check the thread before trying again.".into()),
            TurnState::Stopped => (Waiting, "The turn stopped. Send a message to continue.".into()),
            _ => (Waiting, "No answer saved. Check the thread before continuing.".into()),
        };
    }
    (Waiting, "No work underway. Send a message for this goal.".into())
}
