use super::returns::Arrival;
use super::{
    Admission, CheckedFolder, RecoveryPlan, RecoveryTurn, Store, TASK_COLUMNS, TaskReturn, TaskSummary, task_summary,
};
use crate::harness::LIMITED_ACCESS;
use crowbar_protocol::lever::{
    GoalHold, MAX_ACTIVE_DELEGATES, RecoverTasks, RecoveryAction, RecoveryState, TaskRecovery, TurnOrigin,
};
use rusqlite::{OptionalExtension, params};

pub(super) fn summary(
    row: &rusqlite::Row<'_>,
    independent: bool,
    arrival: Arrival,
) -> rusqlite::Result<Option<TaskRecovery>> {
    let revision = row.get::<_, i64>("recovery_version")? as u64;
    let delivery: String = row.get("delivery")?;
    let closed = matches!(delivery.as_str(), "delivered" | "manual");
    let turn = row
        .get::<_, Option<i64>>("arrival_turn")?
        .filter(|_| closed || arrival == Arrival::Arrived)
        .map(|turn| turn as u64);
    let state = match (delivery.as_str(), turn) {
        (_, Some(turn)) if row.get("arrival_interrupted")? => RecoveryState::ReturnInterrupted { turn },
        ("suppressed", _) if revision > 0 => RecoveryState::Suppressed,
        (_, Some(turn)) if revision > 0 => {
            if row.get("only_read")? {
                RecoveryState::Read { turn }
            } else {
                RecoveryState::Claimed { turn }
            }
        }
        ("held", _) if !independent && row.get("eligible_for_recovery")? => {
            if row.get::<_, Option<bool>>("prompt_may_have_been_sent")? == Some(false) {
                RecoveryState::Unsent
            } else {
                RecoveryState::Uncertain
            }
        }
        ("held", _) if row.get("resumed")? => RecoveryState::Resumed,
        ("held", _) if matches!(arrival, Arrival::Next | Arrival::Later) => RecoveryState::Returning,
        ("held", _) => RecoveryState::Held,
        ("collecting", _) if arrival == Arrival::OnHold => RecoveryState::Held,
        ("collecting", _) if revision > 0 => RecoveryState::Resumed,
        ("ready", _) if revision > 0 => RecoveryState::Returning,
        _ => return Ok(None),
    };
    Ok(Some(TaskRecovery {
        return_hold: None,
        revision,
        state,
    }))
}

impl Store {
    pub(crate) fn set_report_harnesses(&self, runnable: &[String], active_only: &[String]) -> Result<(), String> {
        let ids = serde_json::to_string(runnable).map_err(|e| e.to_string())?;
        let active = serde_json::to_string(active_only).map_err(|e| e.to_string())?;
        self.conn
            .execute(
                "INSERT INTO report_harnesses(rowid,runnable,active_only) VALUES(1,?1,?2)
             ON CONFLICT(rowid) DO UPDATE SET runnable=excluded.runnable,active_only=excluded.active_only
             WHERE runnable<>excluded.runnable OR active_only<>excluded.active_only",
                [ids, active],
            )
            .map_err(|e| format!("Could not refresh the harnesses for pending reports. {e}"))?;
        Ok(())
    }

    pub(crate) fn take_recovery_changes(&self) -> Result<Vec<(String, TaskSummary)>, String> {
        let failed = |e| format!("could not read assignment changes: {e}");
        if !self
            .conn
            .prepare_cached("SELECT 1 FROM changed_recoveries LIMIT 1")
            .map_err(failed)?
            .exists([])
            .map_err(failed)?
        {
            return Ok(Vec::new());
        }
        let mut query = self
            .conn
            .prepare_cached(&format!(
                "SELECT g.parent_thread,{TASK_COLUMNS} FROM changed_recoveries r
             CROSS JOIN task_groups g ON g.id=r.id JOIN tasks t ON t.group_id=g.id
             WHERE NOT g.stopped OR t.id IN (SELECT task FROM task_arrivals
                 WHERE task=t.id AND arrival='arrived' AND turn_interrupted) ORDER BY g.seq,t.position"
            ))
            .map_err(failed)?;
        let changes = query
            .query_map([], |r| Ok((r.get(0)?, task_summary(r)?)))
            .map_err(failed)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(failed)?;
        self.conn
            .execute("DELETE FROM changed_recoveries", [])
            .map_err(failed)?;
        self.with_changes(changes)
    }

    pub(crate) fn take_changed_children(&self) -> Result<Vec<(String, TaskSummary)>, String> {
        let failed = |e| format!("could not read the children whose mode changed: {e}");
        let changed = self
            .conn
            .prepare_cached("SELECT 1 FROM changed_children LIMIT 1")
            .and_then(|mut q| q.exists([]))
            .map_err(failed)?;
        if !changed {
            return Ok(Vec::new());
        }
        let tasks = self
            .conn
            .prepare_cached(&format!(
                "SELECT g.parent_thread,{TASK_COLUMNS} FROM changed_children c
                 CROSS JOIN tasks t ON t.child_thread=c.id JOIN task_groups g ON g.id=t.group_id
                 ORDER BY g.seq,t.position"
            ))
            .and_then(|mut q| {
                q.query_map([], |r| Ok((r.get(0)?, task_summary(r)?)))?
                    .collect::<Result<Vec<_>, _>>()
            })
            .map_err(failed)?;
        self.conn.execute("DELETE FROM changed_children", []).map_err(failed)?;
        self.with_changes(tasks)
    }

    pub(crate) fn recovering_assignment(&self, child: &str, turn: u64) -> Result<bool, String> {
        self.conn
            .query_row(
                "SELECT COALESCE(assignment_start IN ('resume','send-again'),0)
                 FROM turns WHERE thread_id=?1 AND turn_number=?2",
                params![child, turn as i64],
                |row| row.get(0),
            )
            .map_err(|e| format!("could not check the assignment's recovery decision: {e}"))
    }

    pub(crate) fn unchecked_assignment(&self, thread: &str, turn: u64) -> Result<bool, String> {
        self.conn
            .query_row(
                "SELECT assignment_start IS NOT NULL AND started_from IS NULL
                 FROM turns WHERE thread_id=?1 AND turn_number=?2",
                params![thread, turn as i64],
                |row| row.get(0),
            )
            .optional()
            .map(|unchecked| unchecked.unwrap_or(true))
            .map_err(|e| format!("could not check the assignment: {e}"))
    }

    pub(crate) fn held_report_folder(
        &self,
        after: &str,
        owner: Option<&str>,
    ) -> Result<Option<crate::store::ReportFolder>, crate::project::ProjectError> {
        Ok(self
            .conn
            .prepare_cached(
                "SELECT w.parent_thread,w.group_id,w.recovery_version,w.cwd,w.folder_id FROM held_report_checks w
             JOIN threads t ON t.id=w.parent_thread
             JOIN goal_group_origins a ON a.group_id=w.group_id JOIN project_goals p ON p.id=a.goal
             WHERE t.cwd=w.cwd AND t.copy_id IS w.copy_id AND NOT t.archived
               AND (?1 IS NULL OR (p.thread=?1 AND w.group_id>?2))
             ORDER BY w.group_id<=?2,w.group_id LIMIT 1",
            )?
            .query_row(params![owner, after], |r| {
                Ok(crate::store::ReportFolder {
                    owner: owner.map(str::to_owned),
                    thread: r.get(0)?,
                    group: r.get(1)?,
                    revision: r.get::<_, i64>(2)? as u64,
                    folder: crate::project::Folder {
                        path: r.get(3)?,
                        identity: r.get(4)?,
                    },
                })
            })
            .optional()?)
    }

    pub(crate) fn update_report_hold(
        &self,
        thread: &str,
        group: &str,
        revision: u64,
        folder: &crate::project::Folder,
        check: crate::store::ReportCheck,
    ) -> Result<(), String> {
        let hold = match check {
            crate::store::ReportCheck::Ready => None,
            crate::store::ReportCheck::AccessDenied => Some("goal-access"),
            crate::store::ReportCheck::FolderChanged => Some("goal-folder"),
        };
        self.conn
            .execute(
                "UPDATE goal_wakes SET held=?6 WHERE group_id=?1 AND held IS NOT ?6 AND cwd=?2
             AND EXISTS (SELECT 1 FROM held_report_checks WHERE group_id=?1)
             AND EXISTS (SELECT 1 FROM task_groups g JOIN threads t ON t.id=g.parent_thread
               WHERE g.id=?1 AND g.parent_thread=?3 AND g.delivery='held' AND g.recovery_version=?4
                 AND g.folder_id=?5 AND t.cwd=?2 AND t.copy_id IS goal_wakes.copy_id AND NOT t.archived)",
                params![group, folder.path, thread, revision as i64, folder.identity, hold],
            )
            .map_err(|e| format!("Could not confirm the folder for these results. {e}"))?;
        Ok(())
    }

    pub(super) fn goal_report_hold(&self, group: &str) -> Result<Option<GoalHold>, String> {
        let parent: Option<String> = self
            .conn
            .prepare_cached(
                "SELECT g.parent_thread FROM task_groups g JOIN goal_group_origins o ON o.group_id=g.id WHERE g.id=?1",
            )
            .and_then(|mut query| query.query_row([group], |row| row.get(0)).optional())
            .map_err(|e| format!("could not read the report’s goal: {e}"))?;
        let Some(parent) = parent else { return Ok(None) };
        Ok(self
            .goal_wake_hold(&parent, crate::store::GoalWake::Group(group))?
            .and_then(GoalHold::from_code))
    }

    pub(crate) fn recovery_tasks(&self, request: &RecoverTasks) -> Result<Vec<TaskSummary>, String> {
        let tasks = self.group_tasks(&request.thread, &request.group)?;
        if tasks.len() > MAX_ACTIVE_DELEGATES
            || request.action.request(&request.thread, &tasks).as_ref() != Some(request)
        {
            return Ok(Vec::new());
        }
        Ok(tasks)
    }

    pub(crate) fn recovery_plan(
        &self,
        request: &RecoverTasks,
        folder: &CheckedFolder,
    ) -> Result<Option<RecoveryPlan>, String> {
        let failed = |e| format!("could not check the interrupted group: {e}");
        let target = self
            .conn
            .query_row(
                "SELECT g.parent_turn,p.harness_instance FROM task_groups g JOIN threads p ON p.id=g.parent_thread
             WHERE g.id=?1 AND g.parent_thread=?2 AND g.delivery='held' AND g.return_turn IS NULL
               AND g.id NOT IN (SELECT id FROM paused_groups)
               AND g.recovery_version=?3 AND g.folder_id=?4 AND p.cwd=?5
               AND NOT p.archived AND NOT p.waits_stopped AND NOT p.pending_task_move AND NOT p.needs_history
               AND p.harness_instance=p.session_instance
               AND NOT EXISTS (SELECT 1 FROM tasks WHERE group_id=g.id AND cwd<>p.cwd)",
                params![
                    request.group,
                    request.thread,
                    request.revision as i64,
                    folder.identity,
                    folder.cwd
                ],
                |row| {
                    Ok(TaskReturn {
                        tasks: Vec::new(),
                        recovered: true,
                        parent: request.thread.clone(),
                        group: request.group.clone(),
                        turn: row.get::<_, i64>(0)? as u64,
                        instance: row.get(1)?,
                        cwd: folder.cwd.clone(),
                    })
                },
            )
            .optional()
            .map_err(failed)?;
        let Some(target) = target else { return Ok(None) };
        let tasks = self.recovery_tasks(request)?;
        if tasks.is_empty() {
            return Ok(None);
        }
        let mut turns = Vec::new();
        if matches!(request.action, RecoveryAction::ReturnResults {}) {
            if self
                .goal_wake_hold(&request.thread, crate::store::GoalWake::Group(&request.group))?
                .is_some()
            {
                return Ok(None);
            }
        } else {
            for task in tasks.iter().filter(|task| request.action.selects(task)) {
                let Some(child) = &task.child else { return Ok(None) };
                let turn = self.conn.query_row(
                    "SELECT c.message,c.done_when,c.stop_when,h.harness_session_id,h.session_continuation_key,
                         c.turn_number=(SELECT count(*) FROM unsent_assignments u WHERE u.thread_id=h.id
                                         AND u.mode=t.access AND u.turn_number BETWEEN 1 AND c.turn_number)
                     FROM tasks t JOIN threads h ON h.id=t.child_thread
                     JOIN turns c ON c.thread_id=h.id AND c.turn_number=t.child_turn
                     WHERE t.id=?1 AND t.limited_to<>'parent' AND t.access=?2 AND h.mode=t.access AND h.cwd=t.cwd
                       AND h.harness_instance=t.instance AND h.session_instance=t.instance
                       AND h.model=t.model AND h.effort=t.effort
                       AND NOT h.needs_history AND NOT h.needs_handoff AND c.ended_at IS NOT NULL
                       AND NOT EXISTS (SELECT 1 FROM turns WHERE thread_id=h.id AND state='working')
                       AND NOT EXISTS (SELECT 1 FROM requests WHERE thread_id=h.id AND state='waiting')
                       AND NOT EXISTS (SELECT 1 FROM queued WHERE thread_id=h.id AND state IN ('queued','steering','confirming','uncertain'))
                       AND NOT EXISTS (SELECT 1 FROM subagents WHERE thread_id=h.id AND state='working')",
                    params![task.id, LIMITED_ACCESS.id()],
                    |r| Ok(RecoveryTurn {
                        system_copy_revision: task.system_copy.as_ref().map(|copy| copy.revision),
                        child: child.clone(),
                        task: task.id.clone(),
                        instance: task.instance.clone(),
                        model: task.model.clone(),
                        effort: task.effort.clone().unwrap_or_default(),
                        access: task.access,
                        message: r.get(0)?,
                        done_when: r.get(1)?,
                        stop_when: r.get(2)?,
                        session: r.get(3)?,
                        continuation_key: r.get(4)?,
                        session_empty: r.get(5)?,
                    }),
                ).optional().map_err(failed)?;
                let Some(turn) = turn else { return Ok(None) };
                turns.push(turn);
            }
            if turns.is_empty() {
                return Ok(None);
            }
        }
        let project = if turns.is_empty() {
            None
        } else {
            self.group_project(&request.group, &request.thread)?
        };
        Ok(Some(RecoveryPlan { project, target, turns }))
    }

    pub(crate) fn recover_assignments(
        &self,
        request: &RecoverTasks,
        folder: &CheckedFolder,
        plan: &RecoveryPlan,
        Admission {
            limits,
            project_limit,
            now,
            ..
        }: Admission,
    ) -> Result<Vec<TaskSummary>, String> {
        let changed = "The group changed. Check the assignments again.";
        self.all_or_none("resume the assignments", || {
            if self.recovery_plan(request, folder)?.as_ref() != Some(plan) {
                return Err(changed.into());
            }
            if plan.turns.is_empty() {
                self.close_waiting(&request.group, now)?;
            } else {
                if self.delegation_project(&request.thread)? != plan.project
                    || !limits
                        .places(self.places_taken(&request.thread)?)
                        .is_ok_and(|places| plan.turns.len() <= places)
                {
                    return Err(changed.into());
                }
                if let Some(project) = &plan.project {
                    if self.project_capacity(project, project_limit)?.available() < plan.turns.len() {
                        return Err(changed.into());
                    }
                    self.bind_group_project(&request.group, project)?;
                }
            }
            let updated = self
                .conn
                .execute(
                    "UPDATE task_groups SET on_hold=CASE WHEN ?3=0 THEN 0 ELSE on_hold END,
                        needs_decision=CASE WHEN ?3=0 THEN 0 ELSE needs_decision END,delivery=CASE
                        WHEN ?3=0 THEN 'ready'
                        WHEN ?3<(SELECT count(*) FROM tasks WHERE group_id=?1 AND state='interrupted') THEN 'held'
                        ELSE 'collecting' END
                     WHERE id=?1 AND delivery='held' AND recovery_version=?2 AND return_turn IS NULL",
                    params![request.group, request.revision as i64, plan.turns.len() as i64],
                )
                .map_err(|e| format!("could not save the recovery decision: {e}"))?;
            if updated != 1 {
                return Err(changed.into());
            }
            for saved in &plan.turns {
                let child = &saved.child;
                let turn = self.create_turn(&child.thread, &saved.message, Some(TurnOrigin::Assignment), now)?;
                if let Some(source) = self.task_note_source(&saved.task)? {
                    self.inherit_goal_notes(source, &child.thread, turn)?;
                }
                let admission = match request.action {
                    RecoveryAction::SendAgain { .. } => "send-again",
                    _ => "resume",
                };
                self.record_assignment(
                    &child.thread,
                    turn as i64,
                    admission,
                    saved.done_when.as_deref(),
                    saved.stop_when.as_deref(),
                )?;
                let updated = self
                    .conn
                    .execute(
                        "UPDATE tasks SET child_turn=?4,state='working',ended_at=NULL,error=NULL,decided=1,
                        starts=1,start_failure=NULL,last_start_failed=0,
                        return_turn=NULL,read_turn=NULL,notice_turn=NULL,replaced_turn=NULL,
                        goal_attempt_turn=CASE WHEN ?5='send-again' THEN coalesce(goal_attempt_turn,child_turn) ELSE goal_attempt_turn END,
                        progress_turn=CASE WHEN ?5='send-again' THEN (
                            SELECT p.turn_number FROM interrupted_progress p WHERE p.task=tasks.id
                              AND (p.answer<>'' OR p.act_title IS NOT NULL)
                        ) END
                     WHERE id=?1 AND child_thread=?2 AND child_turn=?3 AND state='interrupted' AND stop_scope IS NULL",
                        params![saved.task, child.thread, child.turn as i64, turn as i64, admission],
                    )
                    .map_err(|e| format!("could not resume the assignment: {e}"))?;
                if updated != 1 {
                    return Err(changed.into());
                }
                self.conn
                    .execute("DELETE FROM meta WHERE key IN ('task_retry:'||?1,'task_replaced_by:'||?1)", [&saved.task])
                    .map_err(|e| format!("could not renew the resumed task’s retry: {e}"))?;
                self.bind_assignment_goal(&saved.task)?;
            }
            self.group_tasks(&request.thread, &request.group)
        })
    }
}
