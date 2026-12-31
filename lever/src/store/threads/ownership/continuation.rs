use super::{Store, failed};
use crate::store::{GoalDelivery, GoalWake};
use crowbar_protocol::lever::MAX_GOAL_BYTES;
use rusqlite::{OptionalExtension, params};
use std::task::Poll;

const MAX_AUTOMATIC_TURNS: i64 = 12;
const MAX_START_ATTEMPTS: i64 = 3;
const SELECTED_WAKES: &str = "SELECT d.wake FROM goal_recipients d JOIN movable_goal_wakes a ON a.wake=d.wake
    JOIN threads h ON h.id=a.thread
    JOIN project_conversations c ON c.thread=h.id AND c.project=h.project_id
    JOIN projects p ON p.id=c.project
    WHERE h.id=?1 AND h.pending_task_move AND NOT h.archived AND NOT h.waits_stopped
      AND p.visibility='visible' AND p.archive_id IS NULL AND h.project_choices IS NULL
      AND h.project_state IN ('chosen','matched') AND NOT h.needs_history
      AND h.session_instance=d.instance AND h.harness_instance<>d.instance
      AND h.pre_move_mode=d.mode AND h.pre_move_model IS d.model
      AND h.cwd=d.cwd AND h.copy_id IS d.copy_id";

impl Store {
    pub(in crate::store::threads) fn stage_goal_move(
        &self,
        thread: &str,
        movement: &str,
        session: &str,
        delivery: GoalDelivery,
    ) -> Result<(), String> {
        let (turn, mode): (i64, String) = self
            .conn
            .query_row(
                "SELECT t.turn_number,t.mode FROM thread_moves m
             JOIN turns t ON t.thread_id=m.thread_id AND t.turn_number=m.turn_number
             WHERE m.thread_id=?1 AND m.id=?2 AND NOT m.failed AND t.state='working'
               AND t.from_person AND t.sent_by IS NULL",
                params![thread, movement],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .map_err(failed)?;
        let delivery = (delivery == GoalDelivery::ThisTurn).then_some(turn);
        self.conn
            .execute(
                "INSERT INTO goal_handoffs(thread,movement,session,mode,delivery_turn) VALUES (?1,?2,?3,?4,?5)",
                params![thread, movement, session, mode, delivery],
            )
            .map_err(failed)?;
        self.conn
            .execute(
                &format!("UPDATE goal_wakes SET pending_move=?2 WHERE rowid IN (
                    {SELECTED_WAKES} AND EXISTS (
                        SELECT 1 FROM thread_moves m JOIN turns t ON t.thread_id=m.thread_id AND t.turn_number=m.turn_number
                        WHERE m.thread_id=h.id AND m.id=?2 AND NOT m.failed AND m.from_instance=d.instance
                          AND t.state='working' AND t.from_person AND t.sent_by IS NULL
                          AND m.to_instance=h.harness_instance AND m.to_model IS h.model))"),
                params![thread, movement],
            )
            .map(|_| ())
            .map_err(failed)
    }

    pub(crate) fn deferred_goal_move_matches(&self, thread: &str) -> Result<Option<bool>, String> {
        self.conn
            .prepare_cached(
                "SELECT h.mode=d.mode AND h.model IS m.to_model AND h.harness_instance=m.to_instance
             FROM goal_handoffs d JOIN thread_moves m ON m.id=d.movement JOIN threads h ON h.id=d.thread
             WHERE d.thread=?1 AND d.delivery_turn IS NULL",
            )
            .and_then(|mut query| query.query_row([thread], |row| row.get(0)).optional())
            .map_err(failed)
    }

    pub(crate) fn deliver_goal_handoff(&self, thread: &str, turn: u64) -> Result<(), String> {
        self.conn.execute(
            "UPDATE goal_handoffs SET delivery_turn=?2 WHERE thread=?1 AND delivery_turn IS NULL
             AND EXISTS (SELECT 1 FROM thread_moves m JOIN turns t ON t.thread_id=m.thread_id AND t.turn_number=m.turn_number
                         WHERE m.id=goal_handoffs.movement AND m.turn_number<?2 AND NOT m.failed
                           AND t.state='done' AND t.prompted AND NOT t.incomplete)",
            params![thread,turn as i64],
        ).map(|_| ()).map_err(failed)
    }

    pub(crate) fn poll_goal_wake(
        &self,
        thread: &str,
        wake: GoalWake<'_>,
        unavailable: &[&str],
    ) -> Result<Poll<Option<&'static str>>, String> {
        let hold = self.goal_wake_hold_with_history(thread, wake, unavailable)?;
        if hold != Some("goal-access") {
            return Ok(Poll::Ready(hold));
        }
        let (wait, group) = match wake {
            GoalWake::Wait(wait) => (Some(wait), None),
            GoalWake::Report(group) | GoalWake::Assignment { group, .. } => (None, Some(group)),
            GoalWake::Group(_) | GoalWake::Turn(_) => return Ok(Poll::Ready(hold)),
        };
        let moving = self
            .conn
            .prepare_cached(&format!(
                "SELECT 1 FROM goal_wakes WHERE (wait_id=?2 OR group_id=?3)
             AND (pending_move IS NOT NULL OR rowid IN ({SELECTED_WAKES}))"
            ))
            .and_then(|mut query| query.exists(params![thread, wait, group]))
            .map_err(failed)?;
        Ok(if moving { Poll::Pending } else { Poll::Ready(hold) })
    }

    pub(crate) fn goal_wake_hold(&self, thread: &str, wake: GoalWake<'_>) -> Result<Option<&'static str>, String> {
        self.goal_wake_hold_with_history(thread, wake, &[])
    }

    fn goal_wake_hold_with_history(
        &self,
        thread: &str,
        wake: GoalWake<'_>,
        unavailable: &[&str],
    ) -> Result<Option<&'static str>, String> {
        let visible = match wake {
            GoalWake::Wait(id) => self.wait_plan_visible(thread, id, unavailable)?,
            GoalWake::Turn(turn) => self.goal_inputs_visible(thread, turn, unavailable)?,
            GoalWake::Assignment { group, .. } => self.brief_notes_visible(thread, group, unavailable)?,
            GoalWake::Group(_) | GoalWake::Report(_) => true,
        };
        if !visible {
            return Ok(Some("goal-note"));
        }
        Self::goal_wake_hold_on(&self.conn, thread, wake).map_err(failed)
    }

    pub(in crate::store::threads) fn goal_wake_hold_on(
        db: &rusqlite::Connection,
        thread: &str,
        wake: GoalWake<'_>,
    ) -> rusqlite::Result<Option<&'static str>> {
        let report = matches!(wake, GoalWake::Report(_));
        let (wait, group, turn, assignment) = match wake {
            GoalWake::Wait(wait) => (Some(wait), None, None, None),
            GoalWake::Group(group) | GoalWake::Report(group) => (None, Some(group), None, None),
            GoalWake::Assignment { group, task } => (None, Some(group), None, Some(task)),
            GoalWake::Turn(turn) => (None, None, Some(turn as i64), None),
        };
        let reason = db.prepare_cached(
            "WITH origin(goal,revision,source,instance,mode,model,cwd,copy_id,retry_after_stop) AS (
             SELECT w.goal,w.revision,w.turn,d.instance,d.mode,d.model,d.cwd,d.copy_id,a.retry_after_stop
             FROM waits a JOIN goal_turns w ON w.id=a.goal_source LEFT JOIN goal_recipients d ON d.wait_id=a.id
             WHERE a.id=?2 AND w.thread=?1
             UNION ALL
             SELECT w.goal,w.revision,g.parent_turn,d.instance,d.mode,d.model,d.cwd,d.copy_id,NULL
             FROM task_groups g JOIN goal_group_origins w ON w.group_id=g.id LEFT JOIN goal_recipients d ON d.group_id=g.id
             WHERE g.id=?3 AND g.parent_thread=?1
             UNION ALL
             SELECT w.goal,w.revision,w.wake_turn,w.instance,w.wake_mode,w.wake_model,w.cwd,w.copy_id,NULL
             FROM goal_turns w
             WHERE w.thread=?1 AND w.turn=?4 AND w.wake_turn IS NOT NULL),
             source AS (
                 SELECT o.*,r.linked_after_completion,r.linked_prior_denials
                 FROM origin o LEFT JOIN goal_routes r ON r.goal=o.goal
                     AND r.group_id=coalesce(?3,(SELECT id FROM task_groups WHERE parent_thread=?1 AND return_turn=?4)))
             SELECT
                p.visibility<>'visible' OR p.archive_id IS NOT NULL OR owner.archived OR owner.project_id IS NOT p.id
                  OR t.archived OR t.cwd IS NOT s.cwd OR t.copy_id IS NOT s.copy_id
                  OR (?5 IS NULL AND EXISTS (SELECT 1 FROM held_report_checks
                       WHERE group_id=?3 AND held='goal-folder')),
                (t.waits_stopped AND s.retry_after_stop IS NOT 1)
                  OR t.harness_instance IS NOT s.instance OR t.mode IS NOT s.mode
                  OR t.model IS NOT s.model OR t.pending_task_move OR t.needs_history
                  OR (?5 IS NULL AND EXISTS (SELECT 1 FROM held_report_checks
                       WHERE group_id=?3 AND held='goal-access'))
                  OR ((?4 IS NOT NULL OR (?5 IS NULL AND EXISTS (
                        SELECT 1 FROM task_groups h WHERE h.id=?3 AND h.delivery='held')))
                      AND EXISTS (SELECT 1 FROM report_harnesses a
                        WHERE s.instance NOT IN (SELECT value FROM json_each(a.runnable))
                          AND (?4 IS NULL OR s.instance NOT IN (SELECT value FROM json_each(a.active_only))))),
                EXISTS(SELECT 1 FROM goal_denials r
                    LEFT JOIN goal_turns x ON x.thread=r.thread_id AND x.turn=r.turn_number
                    WHERE r.thread_id=?1 AND CASE WHEN s.linked_prior_denials IS NULL
                        THEN r.turn_number=s.source OR r.turn_number>s.source AND x.goal=s.goal
                        ELSE coalesce(r.proposed_goal,x.goal)=s.goal
                            AND r.id NOT IN (SELECT value FROM json_each(s.linked_prior_denials)) END)
                OR EXISTS(SELECT 1 FROM task_groups g JOIN tasks a ON a.group_id=g.id
                    WHERE g.parent_thread=?1 AND g.parent_turn=s.source
                      AND (a.retained_goal_denial OR EXISTS (SELECT 1 FROM declined_assignments WHERE task=a.id))
                      AND CASE
                          WHEN ?5 IS NOT NULL THEN g.id=?3 AND EXISTS (
                              SELECT 1 FROM task_prerequisites k WHERE k.task=?5 AND k.prerequisite=a.id)
                          WHEN ?4 IS NOT NULL THEN a.return_turn=?4
                          WHEN ?6 THEN g.id=?3 AND EXISTS (
                              SELECT 1 FROM task_arrivals r WHERE r.task=a.id AND r.arrival='next')
                          ELSE g.id=?3 AND a.ended_at IS NOT NULL AND a.return_turn IS NULL
                               AND (a.read_turn IS NULL OR a.state='interrupted')
                      END),
                EXISTS(SELECT 1 FROM turns b
                    LEFT JOIN goal_turns x ON x.thread=b.thread_id AND x.turn=b.turn_number AND x.goal=s.goal
                    WHERE b.thread_id=?1 AND CASE WHEN s.linked_after_completion IS NULL
                        THEN b.turn_number=s.source OR b.turn_number>s.source AND x.id IS NOT NULL
                        ELSE x.id IS NOT NULL AND (x.completed IS NULL OR x.completed>s.linked_after_completion) END
                    AND (b.state IN ('interrupted','stopped') OR b.state='failed' AND b.prompted
                        AND (b.turn_number<>s.source OR s.retry_after_stop IS NULL))),
                EXISTS(SELECT 1 FROM goal_revisions r WHERE r.goal=s.goal AND r.revision>s.revision
                    AND (r.state IN ('stopped','finished') OR r.action='correct')),
                (SELECT count(*) FROM goal_turns w WHERE w.goal=s.goal AND w.thread=?1 AND w.wake_turn IS NOT NULL
                    AND (?4 IS NULL OR w.turn<>?4) AND w.turn>coalesce((
                        SELECT max(x.turn) FROM goal_turns x JOIN turns b ON b.thread_id=x.thread AND b.turn_number=x.turn
                        WHERE x.goal=s.goal AND x.thread=?1 AND b.from_person),0)),
                ?4 IS NOT NULL AND EXISTS(SELECT 1 FROM queued q WHERE q.thread_id=?1 AND q.from_person
                    AND q.state IN ('queued','steering','confirming') AND (q.goal IS NULL OR q.goal=s.goal))
             FROM source s JOIN project_goals g ON g.id=s.goal JOIN projects p ON p.id=g.project
             JOIN threads owner ON owner.id=g.thread JOIN threads t ON t.id=?1"
        ).and_then(|mut query| query.query_row(params![thread, wait, group, turn, assignment, report], |r| {
            Ok(if r.get::<_,bool>(4)? {
                Some("goal")
            } else if r.get::<_,bool>(0)? {
                Some("goal-folder")
            } else if r.get::<_,bool>(1)? {
                Some("goal-access")
            } else if r.get::<_,bool>(2)? {
                Some("goal-denied")
            } else if r.get::<_,bool>(3)? {
                Some("goal-interrupted")
            } else if r.get::<_,i64>(5)? >= MAX_AUTOMATIC_TURNS {
                Some("goal-limit")
            } else if r.get::<_,bool>(6)? {
                Some("goal-message")
            } else {
                None
            })
        }).optional())?;
        Ok(reason.flatten())
    }

    pub(in crate::store) fn check_goal_wake(&self, thread: &str, wake: GoalWake<'_>) -> Result<(), String> {
        if let Some(held) = self.goal_wake_hold(thread, wake)? {
            return Err(crowbar_protocol::lever::goal_hold_reason(held)
                .unwrap_or("The goal changed. Check its current revision.")
                .into());
        }
        Ok(())
    }

    pub(in crate::store) fn goal_wake_failed(
        &self,
        wake: GoalWake<'_>,
        reason: Option<&str>,
    ) -> Result<Option<String>, String> {
        let (wait, group) = match wake {
            GoalWake::Wait(id) => (Some(id), None),
            GoalWake::Group(id) | GoalWake::Report(id) => (None, Some(id)),
            GoalWake::Assignment { .. } | GoalWake::Turn(_) => {
                return Err("This work is not waiting for a report or event.".into());
            }
        };
        self.conn.query_row(
            "UPDATE goal_wakes SET failures=failures+1,held=coalesce(?3,CASE WHEN failures+1>=?4 THEN 'goal-retries' END)
             WHERE wait_id=?1 AND EXISTS (SELECT 1 FROM waits WHERE id=?1 AND held IS NULL)
                OR group_id=?2 RETURNING held",
            params![wait,group,reason,MAX_START_ATTEMPTS], |r| r.get(0)
        ).optional().map(Option::flatten).map_err(failed)
    }

    pub(crate) fn goal_return_context(&self, thread: &str, turn: u64) -> Result<Option<serde_json::Value>, String> {
        self.conn.prepare_cached(
            "SELECT w.goal,w.revision,w.wake_turn,w.work_copy,w.cwd,r.revision,r.text,r.done_when,r.stop_when,
                    latest.turn_number,w.assignment,
                    CASE WHEN latest.turn_number>w.wake_turn AND length(CAST(latest.message AS BLOB))<=?3
                         THEN latest.message END
             FROM goal_turn_evidence w JOIN project_goals g ON g.id=w.goal
             JOIN goal_revisions r ON r.goal=w.goal AND r.revision=(SELECT max(revision) FROM goal_revisions WHERE goal=w.goal)
             LEFT JOIN turns latest ON w.assignment IS NULL AND latest.thread_id=w.thread
               AND latest.turn_number=(SELECT max(x.turn) FROM goal_turns x JOIN turns t ON t.thread_id=x.thread AND t.turn_number=x.turn
                 WHERE x.goal=w.goal AND x.thread=w.thread AND t.from_person AND t.sent_by IS NULL)
             WHERE w.thread=?1 AND w.turn=?2 AND w.wake_turn IS NOT NULL AND (g.thread=w.thread OR w.assignment IS NOT NULL)"
        ).and_then(|mut query| query.query_row(params![thread, turn as i64, MAX_GOAL_BYTES as i64], |r| {
            if let Some(assignment) = r.get::<_, Option<String>>(10)? {
                return Ok(serde_json::json!({
                    "assignment":assignment, "source_turn":r.get::<_,i64>(2)?,
                    "copy":r.get::<_,Option<String>>(3)?, "folder":r.get::<_,String>(4)?,
                }));
            }
            Ok(serde_json::json!({
                "goal": r.get::<_,String>(0)?, "source_revision": r.get::<_,i64>(1)?,
                "source_turn": r.get::<_,i64>(2)?, "copy":r.get::<_,Option<String>>(3)?, "folder":r.get::<_,String>(4)?,
                "revision":r.get::<_,i64>(5)?, "text":r.get::<_,String>(6)?,
                "done_when":r.get::<_,Option<String>>(7)?, "stop_when":r.get::<_,Option<String>>(8)?,
                "latest_message_turn":r.get::<_,Option<i64>>(9)?, "latest_message":r.get::<_,Option<String>>(11)?,
            }))
        }).optional()).map_err(failed)
    }

    pub(crate) fn pending_goal_return(&self, thread: &str, turn: u64) -> Result<bool, String> {
        self.conn
            .prepare_cached(
                "SELECT 1 FROM goal_turns WHERE thread=?1 AND turn=?2 AND wake_turn IS NOT NULL AND NOT dispatch_attempted",
            )
            .and_then(|mut query| query.exists(params![thread, turn as i64]))
            .map_err(failed)
    }

    pub(super) fn check_goal_dispatch(&self, thread: &str, turn: u64) -> Result<(), String> {
        let Some(reason) = self.goal_wake_hold(thread, GoalWake::Turn(turn))? else {
            return Ok(());
        };
        Err(self.hold_goal_dispatch(thread, turn, reason))
    }

    pub(crate) fn hold_goal_dispatch(&self, thread: &str, turn: u64, reason: &str) -> String {
        match self.conn.execute(
            "UPDATE goal_turns SET wake_hold=?3 WHERE thread=?1 AND turn=?2 AND wake_hold IS NULL AND NOT dispatch_attempted",
            params![thread,turn as i64,reason],
        ) {
            Ok(_) => crowbar_protocol::lever::goal_hold_reason(reason)
                .unwrap_or("The goal changed. Review this return.").into(),
            Err(error) => failed(error),
        }
    }
}
