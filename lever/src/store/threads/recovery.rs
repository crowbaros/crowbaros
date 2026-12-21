use super::{RecoveryPlan, RecoveryTurn, ReviewFolder, ReviewReturn, Store, TASK_COLUMNS, TaskSummary, task_summary};
use crate::harness::REVIEW_ACCESS;
use crowbar_protocol::lever::{
    MAX_ACTIVE_REVIEWS, RecoverTasks, RecoveryAction, RecoveryState, TaskKind, TaskRecovery, TurnOrigin,
};
use rusqlite::{OptionalExtension, params};

pub(super) fn summary(row: &rusqlite::Row<'_>, independent: bool) -> rusqlite::Result<Option<TaskRecovery>> {
    let revision = row.get::<_, i64>("recovery_version")? as u64;
    let state = match row.get::<_, String>("delivery")?.as_str() {
        "held" => match row.get::<_, Option<bool>>("unsent")? {
            Some(true) if !independent => RecoveryState::Unsent,
            Some(false) if !independent => RecoveryState::Uncertain,
            _ => RecoveryState::Held,
        },
        "suppressed" if revision > 0 => RecoveryState::Suppressed,
        "collecting" if revision > 0 => RecoveryState::Resumed,
        "ready" if revision > 0 => RecoveryState::Returning,
        "delivered" => {
            let turn = row.get::<_, i64>("return_turn")? as u64;
            if row.get::<_, Option<String>>("return_state")?.as_deref() == Some("interrupted") {
                RecoveryState::ReturnInterrupted { turn }
            } else if revision > 0 {
                RecoveryState::Claimed { turn }
            } else {
                return Ok(None);
            }
        }
        _ => return Ok(None),
    };
    Ok(Some(TaskRecovery { revision, state }))
}

impl Store {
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
             ORDER BY g.seq,t.position"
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
        Ok(changes)
    }

    pub(crate) fn recovery_plan(
        &self,
        request: &RecoverTasks,
        folder: &ReviewFolder,
    ) -> Result<Option<RecoveryPlan>, String> {
        let failed = |e| format!("could not check the interrupted group: {e}");
        let target = self
            .conn
            .query_row(
                "SELECT g.parent_turn,p.harness_instance FROM task_groups g JOIN threads p ON p.id=g.parent_thread
             WHERE g.id=?1 AND g.parent_thread=?2 AND g.delivery='held' AND g.return_turn IS NULL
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
                    Ok(ReviewReturn {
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
        let tasks = self.group_tasks(&request.group)?;
        if tasks.len() > MAX_ACTIVE_REVIEWS || request.action.request(&request.thread, &tasks).as_ref() != Some(request)
        {
            return Ok(None);
        }
        let mut turns = Vec::new();
        if !matches!(request.action, RecoveryAction::ReturnResults {}) {
            for task in tasks.iter().filter(|task| request.action.selects(task)) {
                let Some(child) = &task.child else { return Ok(None) };
                let origin = match task.kind {
                    TaskKind::Review => TurnOrigin::Review,
                    TaskKind::Research => TurnOrigin::Research,
                    TaskKind::Other(_) => return Ok(None),
                };
                let turn = self.conn.query_row(
                    "SELECT c.message,c.done_when,c.stop_when,h.harness_session_id,h.session_continuation_key
                     FROM tasks t JOIN threads h ON h.id=t.child_thread
                     JOIN turns c ON c.thread_id=h.id AND c.turn_number=t.child_turn
                     WHERE t.id=?1 AND t.access=?2 AND h.mode=t.access AND h.cwd=t.cwd
                       AND h.harness_instance=t.instance AND h.session_instance=t.instance
                       AND h.model=t.model AND h.effort=t.effort
                       AND NOT h.needs_history AND NOT h.needs_handoff AND c.ended_at IS NOT NULL
                       AND NOT EXISTS (SELECT 1 FROM turns WHERE thread_id=h.id AND state='working')
                       AND NOT EXISTS (SELECT 1 FROM requests WHERE thread_id=h.id AND state='waiting')
                       AND NOT EXISTS (SELECT 1 FROM queued WHERE thread_id=h.id AND state IN ('queued','steering','confirming','uncertain'))
                       AND NOT EXISTS (SELECT 1 FROM subagents WHERE thread_id=h.id AND state='working')",
                    params![task.id, REVIEW_ACCESS.id()],
                    |r| Ok(RecoveryTurn {
                        child: child.clone(),
                        task: task.id.clone(),
                        instance: task.instance.clone(),
                        model: task.model.clone(),
                        effort: task.effort.clone().unwrap_or_default(),
                        origin,
                        message: r.get(0)?,
                        done_when: r.get(1)?,
                        stop_when: r.get(2)?,
                        session: r.get(3)?,
                        continuation_key: r.get(4)?,
                    }),
                ).optional().map_err(failed)?;
                let Some(turn) = turn else { return Ok(None) };
                turns.push(turn);
            }
            if turns.is_empty() {
                return Ok(None);
            }
        }
        Ok(Some(RecoveryPlan { target, turns }))
    }

    pub(crate) fn recover_assignments(
        &self,
        request: &RecoverTasks,
        folder: &ReviewFolder,
        plan: &RecoveryPlan,
        now: i64,
    ) -> Result<Vec<TaskSummary>, String> {
        let changed = "The group changed. Check the assignments again.";
        self.all_or_none("resume the assignments", || {
            if self.recovery_plan(request, folder)?.as_ref() != Some(plan)
                || !plan.turns.is_empty()
                    && self.active_reviews(&request.thread)?.len() + plan.turns.len() > MAX_ACTIVE_REVIEWS
            {
                return Err(changed.into());
            }
            for saved in &plan.turns {
                let child = &saved.child;
                let turn = self.create_turn(&child.thread, &saved.message, None, Some(saved.origin.clone()), now)?;
                self.conn
                    .execute(
                        "UPDATE turns SET done_when=?3,stop_when=?4 WHERE thread_id=?1 AND turn_number=?2",
                        params![child.thread, turn as i64, saved.done_when, saved.stop_when],
                    )
                    .map_err(|e| format!("could not save assignment conditions: {e}"))?;
                let admission = match request.action {
                    RecoveryAction::SendAgain { .. } => "send-again",
                    _ => "resume",
                };
                let updated = self
                    .conn
                    .execute(
                        "UPDATE tasks SET child_turn=?4,state='working',ended_at=NULL,error=NULL,admission=?5
                     WHERE id=?1 AND child_thread=?2 AND child_turn=?3 AND state='interrupted' AND stop_scope IS NULL",
                        params![saved.task, child.thread, child.turn as i64, turn as i64, admission],
                    )
                    .map_err(|e| format!("could not resume the assignment: {e}"))?;
                if updated != 1 {
                    return Err(changed.into());
                }
            }
            let updated = self
                .conn
                .execute(
                    "UPDATE task_groups SET delivery=CASE
                    WHEN ?3 THEN 'ready'
                    WHEN EXISTS (SELECT 1 FROM tasks WHERE group_id=?1 AND state='interrupted') THEN 'held'
                    ELSE 'collecting' END
                 WHERE id=?1 AND delivery='held' AND recovery_version=?2 AND return_turn IS NULL",
                    params![request.group, request.revision as i64, plan.turns.is_empty()],
                )
                .map_err(|e| format!("could not save the recovery decision: {e}"))?;
            if updated != 1 {
                return Err(changed.into());
            }
            self.group_tasks(&request.group)
        })
    }
}
