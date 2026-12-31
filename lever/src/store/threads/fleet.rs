use super::{
    CheckedFolder, FinishedTask, FleetContact, Store, TASK_COLUMNS, fleet_digest, fleet_slot, from_json, task_summary,
};
use crowbar_protocol::lever::{
    FleetCheck, FleetChild, FleetPair, FleetTaskId, FleetTaskReceipt, FleetTaskState, FleetTaskView, FleetWork,
    TaskSummary,
};
use rusqlite::{OptionalExtension, params};

pub(crate) struct OutgoingTask {
    pub pair: FleetPair,
    pub id: FleetTaskId,
    pub work: FleetWork,
    pub folder: CheckedFolder,
    pub contact: i64,
    pub stopped: bool,
    pub ended: bool,
    pub summary: FleetTaskView,
    answer: Option<String>,
}

pub(crate) enum IncomingAssignment {
    Unknown,
    Closed(FleetTaskState),
    Accepted(Box<TaskSummary>),
}

pub(crate) enum IncomingResult {
    Answer(Option<String>, Option<FleetCheck>),
    Withheld,
    Deleted { child: FleetChild, independent: bool },
}

fn failed(error: rusqlite::Error) -> String {
    format!("could not check the paired assignment: {error}")
}

impl Store {
    pub(super) fn record_paired_stops(&self, reached: Option<&str>) -> Result<(), String> {
        self.conn
            .execute(
                "WITH RECURSIVE reached(thread) AS (
                    SELECT value FROM json_each(?1)
                    UNION ALL SELECT id FROM threads WHERE ?1 IS NULL
                 ), latest(thread,assignment,parent,seq) AS NOT MATERIALIZED (
                    SELECT t.child_thread,t.id,g.parent_thread,g.seq FROM tasks t JOIN task_groups g ON g.id=t.group_id
                     WHERE t.child_turn=(SELECT max(child_turn) FROM tasks WHERE child_thread=t.child_thread)
                       AND NOT EXISTS (SELECT 1 FROM promotions WHERE child_thread=t.child_thread)
                 ), owners(thread,member,origin,closed_group) AS (
                    SELECT g.parent_thread,t.id,g.within_task,CASE WHEN t.ended_at IS NOT NULL THEN g.seq END FROM fleet_outbox f
                      JOIN tasks t ON t.id=f.task JOIN task_groups g ON g.id=t.group_id
                     WHERE g.parent_thread IN reached AND NOT (f.summary->>'$.independent')
                       AND ((t.ended_at IS NULL AND t.stop_scope IS NOT NULL) OR f.summary->>'$.state'='outcome-unknown')
                    UNION
                    SELECT s.parent,o.member,o.origin,o.closed_group FROM owners o JOIN thread_sides s ON s.child=o.thread
                     WHERE NOT s.independent AND s.parent IN reached
                    UNION
                    SELECT l.parent,o.member,o.origin,o.closed_group FROM owners o JOIN latest l ON l.thread=o.thread
                     WHERE l.parent IN reached AND (o.closed_group IS NULL OR l.seq<o.closed_group)
                 ), links(assignment,member) AS (
                    SELECT l.assignment,o.member FROM owners o JOIN latest l ON l.thread=o.thread
                     WHERE l.assignment IS NOT o.origin AND (o.closed_group IS NULL OR l.seq<o.closed_group)
                    UNION
                    SELECT a.id,l.member FROM links l JOIN tasks t ON t.id=l.assignment
                      JOIN task_groups g ON g.id=t.group_id JOIN tasks a ON a.id=g.within_task
                     WHERE NOT EXISTS (SELECT 1 FROM promotions WHERE child_thread=a.child_thread)
                 )
                 INSERT INTO fleet_stop_branches(assignment,member)
                 SELECT assignment,member FROM links WHERE true
                 ON CONFLICT DO NOTHING",
                [reached],
            )
            .map(drop)
            .map_err(failed)
    }

    pub(super) fn keep_unknown_stops(&self, thread: &str) -> Result<(), String> {
        self.conn
            .execute(
                "WITH RECURSIVE lost(member,origin,requested) AS (
                    SELECT t.id,g.within_task,t.stop_scope IS NOT NULL FROM task_groups g
                      JOIN tasks t ON t.group_id=g.id JOIN fleet_outbox f ON f.task=t.id
                     WHERE g.parent_thread=?1 AND f.summary->>'$.state'='outcome-unknown'
                       AND NOT (f.summary->>'$.independent')
                 ), above(member,assignment,requested) AS (
                    SELECT member,origin,requested FROM lost
                    UNION
                    SELECT l.member,p.assignment,1 FROM lost l JOIN fleet_stop_branches p ON p.member=l.member
                    UNION
                    SELECT a.member,g.within_task,a.requested FROM above a JOIN tasks t ON t.id=a.assignment
                      JOIN task_groups g ON g.id=t.group_id
                     WHERE NOT EXISTS (SELECT 1 FROM promotions WHERE child_thread=t.child_thread)
                 )
                 INSERT INTO fleet_stop_branches(assignment,member,lost)
                 SELECT t.id,a.member,CASE WHEN a.requested OR t.stop_scope IS NOT NULL OR g.stopped OR g.delivery='suppressed' AND NOT g.report_only_stop
                                           THEN 'stop-unconfirmed' ELSE 'closed' END
                   FROM above a JOIN tasks t ON t.id=a.assignment
                   JOIN task_groups g ON g.id=t.group_id
                  WHERE NOT EXISTS (SELECT 1 FROM promotions WHERE child_thread=t.child_thread)
                 ON CONFLICT(assignment,member) DO UPDATE SET lost='stop-unconfirmed'",
                [thread],
            )
            .map(drop)
            .map_err(failed)
    }

    pub(crate) fn activity_paired(&self) -> Result<Vec<(String, crowbar_protocol::lever::PairedAssignment)>, String> {
        self.conn
            .prepare_cached(
                "SELECT g.parent_thread,t.id,f.summary->'$.machine' AS machine,f.contact>0,t.stop_scope IS NOT NULL
                 FROM fleet_outbox f JOIN tasks t ON t.id=f.task JOIN task_groups g ON g.id=t.group_id
                 WHERE t.ended_at IS NULL AND NOT (f.summary->>'$.independent')
                   AND (t.stop_scope IS NOT NULL OR g.delivery IN ('collecting','ready','held'))
                 ORDER BY t.id",
            )
            .and_then(|mut query| {
                query
                    .query_map([], |row| {
                        Ok((
                            row.get(0)?,
                            crowbar_protocol::lever::PairedAssignment {
                                task: row.get(1)?,
                                machine: from_json(row, "machine", &row.get::<_, String>(2)?)?,
                                contacted: row.get(3)?,
                                stopping: row.get(4)?,
                            },
                        ))
                    })?
                    .collect()
            })
            .map_err(failed)
    }

    pub(crate) fn attached_fleet_work(&self, parent: &str) -> Result<Option<FleetContact>, String> {
        self.conn
            .query_row(
                "SELECT min(f.contact) FROM task_groups g JOIN tasks t ON t.group_id=g.id
                 JOIN fleet_outbox f ON f.task=t.id WHERE g.parent_thread=?1 AND t.ended_at IS NULL
                 AND NOT (f.summary->>'$.independent')",
                [parent],
                |row| row.get::<_, Option<i64>>(0),
            )
            .map(|contact| match contact {
                None => None,
                Some(0) => Some(FleetContact::Unsent),
                Some(_) => Some(FleetContact::Contacted),
            })
            .map_err(failed)
    }

    pub(crate) fn open_handoffs(&self, parent: &str, pair: &FleetPair, thread: &str) -> Result<Vec<String>, String> {
        let pair = serde_json::to_string(pair).map_err(|e| e.to_string())?;
        self.conn
            .prepare_cached(
                "SELECT f.task FROM fleet_outbox f JOIN tasks t ON t.id=f.task JOIN task_groups g ON g.id=t.group_id
             WHERE g.parent_thread=?1 AND f.pair=?2 AND f.binding->>'$.thread'=?3
               AND f.contact>0 AND t.ended_at IS NULL AND f.summary->>'$.handoff'",
            )
            .and_then(|mut query| {
                query
                    .query_map(params![parent, pair, thread], |row| row.get(0))?
                    .collect()
            })
            .map_err(failed)
    }

    pub(crate) fn fleet_outgoing(&self, parent: &str, task: &str) -> Result<Option<OutgoingTask>, String> {
        self.conn
            .query_row(
                "SELECT f.pair,f.binding,f.work,f.summary,f.contact,t.cwd,g.folder_id,t.stop_scope IS NOT NULL,
                    t.ended_at IS NOT NULL,f.answer
             FROM fleet_outbox f JOIN tasks t ON t.id=f.task JOIN task_groups g ON g.id=t.group_id
             WHERE f.task=?1 AND g.parent_thread=?2",
                params![task, parent],
                |row| {
                    Ok(OutgoingTask {
                        pair: from_json(row, "pair", &row.get::<_, String>(0)?)?,
                        id: from_json(row, "binding", &row.get::<_, String>(1)?)?,
                        work: from_json(row, "work", &row.get::<_, String>(2)?)?,
                        summary: from_json(row, "summary", &row.get::<_, String>(3)?)?,
                        contact: row.get(4)?,
                        folder: CheckedFolder {
                            cwd: row.get(5)?,
                            identity: row.get(6)?,
                        },
                        stopped: row.get(7)?,
                        ended: row.get(8)?,
                        answer: row.get(9)?,
                    })
                },
            )
            .optional()
            .map_err(failed)
    }

    pub(crate) fn fleet_revoked(&self, pair: &FleetPair) -> Result<Vec<(String, TaskSummary)>, String> {
        let serialized = serde_json::to_string(pair).map_err(|e| e.to_string())?;
        self.all_or_none("mark the lost pairing", || {
            self.forget_thread_route(pair).map_err(failed)?;
            let ids = self
                .conn
                .prepare(
                    "UPDATE fleet_outbox SET contact=contact+1,
                    summary=json_set(summary,'$.unconfirmed',json('true'))
                 WHERE pair=?1 AND contact>0 AND task IN (SELECT id FROM tasks WHERE ended_at IS NULL)
                 RETURNING binding",
                )
                .and_then(|mut statement| {
                    statement
                        .query_map([serialized], |row| from_json(row, "binding", &row.get::<_, String>(0)?))?
                        .collect::<Result<Vec<FleetTaskId>, _>>()
                })
                .map_err(failed)?;
            ids.into_iter()
                .map(|id| {
                    let task = self.fleet_member(&id)?;
                    Ok((id.parent, task))
                })
                .collect()
        })
    }

    pub(crate) fn ended_tasks_above(&self, group: &str) -> Result<Vec<(String, TaskSummary)>, String> {
        let tasks = self.conn
            .prepare_cached(&format!(
                "WITH RECURSIVE above(id) AS (
                    SELECT within_task FROM task_groups WHERE id=?1
                    UNION
                    SELECT p.assignment FROM tasks m JOIN fleet_stop_branches p ON p.member=m.id WHERE m.group_id=?1
                    UNION
                    SELECT g.within_task FROM above a CROSS JOIN tasks t ON t.id=a.id
                      CROSS JOIN task_groups g ON g.id=t.group_id
                     WHERE NOT EXISTS (SELECT 1 FROM promotions WHERE child_thread=t.child_thread)
                 )
                 SELECT g.parent_thread,{TASK_COLUMNS} FROM above a CROSS JOIN tasks t ON t.id=a.id
                   CROSS JOIN task_groups g ON g.id=t.group_id
                  WHERE t.ended_at IS NOT NULL AND NOT EXISTS (SELECT 1 FROM promotions WHERE child_thread=t.child_thread)"
            ))
            .and_then(|mut q| {
                q.query_map([group], |row| Ok((row.get(0)?,task_summary(row)?)))?
                    .collect::<rusqlite::Result<Vec<_>>>()
            })
            .map_err(failed)?;
        self.with_changes(tasks)
    }

    pub(crate) fn fleet_contact(&self, outgoing: &OutgoingTask, stop: bool) -> Result<(i64, TaskSummary), String> {
        self.all_or_none("save the contact with the task’s machine", || {
            let id = &outgoing.id;
            if stop && !outgoing.ended {
                self.conn
                    .execute(
                        "UPDATE tasks SET stop_scope=coalesce(stop_scope,'task') WHERE id=?1 AND ended_at IS NULL
                     AND NOT EXISTS (SELECT 1 FROM fleet_outbox WHERE task=?1 AND summary->>'$.independent')",
                        [&id.task],
                    )
                    .map_err(failed)?;
            }
            let contact = self
                .conn
                .query_row(
                    "UPDATE fleet_outbox SET contact=contact+1,
                    summary=CASE WHEN ?3 THEN summary ELSE json_set(summary,'$.unconfirmed',json('true')) END
                 WHERE task=?1 AND contact=?2 RETURNING contact",
                    params![id.task, outgoing.contact, outgoing.ended],
                    |row| row.get(0),
                )
                .map_err(failed)?;
            Ok((contact, self.fleet_member(id)?))
        })
    }

    fn fleet_member(&self, id: &FleetTaskId) -> Result<TaskSummary, String> {
        self.conn
            .query_row(
                &format!(
                    "SELECT g.parent_thread,{TASK_COLUMNS}
                 FROM tasks t JOIN task_groups g ON g.id=t.group_id
                 WHERE t.id=?1 AND g.id=?2 AND g.parent_thread=?3 AND g.parent_turn=?4 AND t.position=?5"
                ),
                params![id.task, id.group, id.parent, id.turn as i64, id.position],
                task_summary,
            )
            .map_err(failed)
    }

    pub(crate) fn end_fleet_wait(
        &self,
        outgoing: &OutgoingTask,
        state: FleetTaskState,
        now: i64,
    ) -> Result<FinishedTask, String> {
        self.all_or_none("end the local wait for a paired assignment", || {
            let id = &outgoing.id;
            let mut summary = outgoing.summary.clone();
            let FleetTaskView::Outgoing {
                state: saved,
                unconfirmed,
                ..
            } = &mut summary
            else {
                return Err("Choose an outgoing assignment.".into());
            };
            let allowed = match state {
                FleetTaskState::OutcomeUnknown => outgoing.contact > 0 && *unconfirmed,
                FleetTaskState::Stopped => outgoing.contact == 0 && *saved == FleetTaskState::Unsent,
                _ => false,
            };
            if !allowed || outgoing.ended {
                return Err("Check the assignment before closing it.".into());
            }
            *saved = state;
            *unconfirmed = false;
            let updated = self
                .conn
                .execute(
                    "UPDATE fleet_outbox SET summary=?3,contact=CASE WHEN contact=0 THEN 0 ELSE contact+1 END
                 WHERE task=?1 AND contact=?2 AND (contact=0 OR summary->>'$.unconfirmed')
                   AND EXISTS (SELECT 1 FROM tasks WHERE id=?1 AND ended_at IS NULL)",
                    params![
                        id.task,
                        outgoing.contact,
                        serde_json::to_string(&summary).map_err(|e| e.to_string())?
                    ],
                )
                .map_err(failed)?;
            if updated != 1 {
                return Err("The assignment changed. Check the task before closing it.".into());
            }
            self.apply_fleet_state(id, state, now)
        })
    }

    fn apply_fleet_state(&self, id: &FleetTaskId, state: FleetTaskState, now: i64) -> Result<FinishedTask, String> {
        let (stored, reason) = match state {
            FleetTaskState::Done => ("done", None),
            FleetTaskState::Stopped => ("stopped", None),
            FleetTaskState::Interrupted => ("interrupted", None),
            FleetTaskState::Failed => ("failed", Some("Check the assigned thread on its machine.")),
            FleetTaskState::Refused => (
                "failed",
                Some("The destination refused this assignment. Check its available targets and limits."),
            ),
            FleetTaskState::OutcomeUnknown => (
                "failed",
                Some("The local wait ended. Work may still be running on the assigned machine."),
            ),
            _ => ("working", None),
        };
        self.conn
            .execute(
                "UPDATE tasks SET state=?2,ended_at=?3,error=?4 WHERE id=?1 AND ended_at IS NULL",
                params![id.task, stored, state.ended().then_some(now), reason],
            )
            .map_err(failed)?;
        let ready = if state.ended() {
            self.finish_group(&id.parent, &self.fleet_member(id)?)?
        } else {
            None
        };
        Ok(FinishedTask {
            assignment: (id.parent.clone(), self.fleet_member(id)?),
            ready,
            held: Vec::new(),
        })
    }

    pub(crate) fn reconcile_fleet(
        &self,
        contact: i64,
        receipt: &FleetTaskReceipt,
        now: i64,
    ) -> Result<Option<FinishedTask>, String> {
        self.apply_fleet_receipt(contact, receipt, now, false)
    }

    pub(crate) fn observe_handoff(
        &self,
        contact: i64,
        receipt: &FleetTaskReceipt,
        now: i64,
    ) -> Result<Option<FinishedTask>, String> {
        self.apply_fleet_receipt(contact, receipt, now, true)
    }

    fn apply_fleet_receipt(
        &self,
        contact: i64,
        receipt: &FleetTaskReceipt,
        now: i64,
        observing: bool,
    ) -> Result<Option<FinishedTask>, String> {
        self.all_or_none("match the result to the paired assignment", || {
            let id = &receipt.id;
            let Some(saved) = self.fleet_outgoing(&id.parent, &id.task)? else {
                return Err("The parent no longer has this assignment.".into());
            };
            let FleetTaskView::Outgoing {
                child,
                handoff,
                independent,
                state,
                check,
                notice,
                unconfirmed,
                ..
            } = &saved.summary
            else {
                return Err("This assignment has no destination.".into());
            };
            if contact <= 0
                || contact != saved.contact
                || observing && (!*handoff || saved.ended)
                || !observing && !saved.ended && !*unconfirmed
                || !receipt.matches(&saved.id, &saved.pair)
                || child.is_some() && child != &receipt.child
                || *independent && !receipt.independent
                || saved.ended && (*state != receipt.state || child != &receipt.child)
            {
                return Err("The receipt does not match the assignment on this machine.".into());
            }
            if receipt.state == FleetTaskState::Unconfirmed {
                return Ok(None);
            }
            if saved.ended {
                if saved.answer == receipt.result && *notice == receipt.notice && *check == receipt.check {
                    if *independent == receipt.independent {
                        return Ok(None);
                    }
                } else if !receipt.notice.is_some_and(|next| next.replaces(*notice)) {
                    return Err("A completed assignment cannot return a different answer.".into());
                }
            }
            let summary = FleetTaskView::Outgoing {
                goal: id.goal.clone(),
                check: receipt.check,
                machine: saved.pair.peer,
                thread: id.thread.clone(),
                handoff: *handoff,
                state: receipt.state,
                child: receipt.child.clone(),
                limits: Some(receipt.limits),
                notice: receipt.notice,
                unconfirmed: false,
                independent: receipt.independent,
            };
            if observing && summary == saved.summary {
                return Ok(None);
            }
            self.conn
                .execute(
                    "UPDATE fleet_outbox SET summary=?2,answer=?3,contact=contact+?4 WHERE task=?1",
                    params![
                        id.task,
                        serde_json::to_string(&summary).map_err(|e| e.to_string())?,
                        receipt.result,
                        observing
                    ],
                )
                .map_err(failed)?;
            if saved.ended {
                return Ok(Some(FinishedTask {
                    assignment: (id.parent.clone(), self.fleet_member(id)?),
                    ready: None,
                    held: Vec::new(),
                }));
            }
            self.apply_fleet_state(id, receipt.state, now).map(Some)
        })
    }

    pub(crate) fn incoming_assignment(
        &self,
        id: &FleetTaskId,
        work: Option<&FleetWork>,
    ) -> Result<IncomingAssignment, String> {
        let Some((binding, hash, outcome, task)) = self
            .conn
            .query_row(
                "SELECT binding,work_hash,outcome,task FROM fleet_inbox WHERE pairing=?1 AND (member_hash=?2 OR slot_hash=?3)",
                params![id.pairing, fleet_digest(&id.task)?,fleet_slot(id)?],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, Option<String>>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, Option<String>>(3)?,
                    ))
                },
            )
            .optional()
            .map_err(failed)?
        else {
            return Ok(IncomingAssignment::Unknown);
        };
        let changed = match work.zip(hash) {
            Some((work, hash)) => hash != fleet_digest(work)?,
            None => false,
        };
        if binding != fleet_digest(id)? || changed {
            return Err("This request changed a saved assignment.".into());
        }
        let Some(task) = task else {
            return Ok(IncomingAssignment::Closed(match outcome.as_str() {
                "stopped" => FleetTaskState::Stopped,
                "refused" => FleetTaskState::Refused,
                _ => FleetTaskState::Unconfirmed,
            }));
        };
        let summary = self
            .conn
            .query_row(
                &format!(
                    "SELECT g.parent_thread,{TASK_COLUMNS} FROM tasks t JOIN task_groups g ON g.id=t.group_id
                     WHERE t.id=?1 AND g.parent_thread=?2"
                ),
                params![task, id.thread],
                task_summary,
            )
            .map_err(failed)?;
        Ok(IncomingAssignment::Accepted(Box::new(summary)))
    }

    pub(crate) fn close_incoming(&self, id: &FleetTaskId, refused: Option<&FleetWork>) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT INTO fleet_inbox(pairing,member_hash,slot_hash,binding,work_hash,outcome) VALUES (?1,?2,?3,?4,?5,?6)
             ON CONFLICT(pairing,member_hash) DO NOTHING",
                params![
                    id.pairing,
                    fleet_digest(&id.task)?,
                    fleet_slot(id)?,
                    fleet_digest(id)?,
                    refused.map(fleet_digest).transpose()?,
                    if refused.is_some() { "refused" } else { "stopped" }
                ],
            )
            .map(drop)
            .map_err(failed)
    }

    pub(crate) fn withhold_fleet_result(&self, task: &str) -> Result<(), String> {
        let updated = self
            .conn
            .execute(
                "UPDATE fleet_inbox SET withheld=1 WHERE task=?1 AND deleted_child IS NULL
             AND EXISTS (SELECT 1 FROM tasks WHERE id=?1 AND ended_at IS NOT NULL)",
                [task],
            )
            .map_err(failed)?;
        if updated != 1 {
            return Err("The assigned thread changed.".into());
        }
        Ok(())
    }

    pub(crate) fn fleet_result(&self, task: &str) -> Result<IncomingResult, String> {
        self.conn
            .query_row(
                "SELECT f.deleted_child,f.independent,f.withheld,
                    CASE WHEN NOT f.withheld AND c.answer<>'' THEN substr(c.answer,1,16385) END,
                    (SELECT CASE WHEN a.state IN ('pending','working') AND c.state='stopped' THEN 'stopped'
                              ELSE a.state END FROM acts a WHERE a.thread_id=t.child_thread AND a.turn_number=t.child_turn
                         AND a.test_command ORDER BY a.rowid DESC LIMIT 1)
             FROM fleet_inbox f JOIN tasks t ON t.id=f.task
             LEFT JOIN turns c ON c.thread_id=t.child_thread AND c.turn_number=t.child_turn
             WHERE t.id=?1 AND t.ended_at IS NOT NULL",
                [task],
                |row| {
                    if let Some(saved) = row.get::<_, Option<String>>(0)? {
                        return Ok(IncomingResult::Deleted {
                            child: from_json(row, "deleted_child", &saved)?,
                            independent: row.get(1)?,
                        });
                    }
                    if row.get(2)? {
                        return Ok(IncomingResult::Withheld);
                    }
                    let mut answer: Option<String> = row.get(3)?;
                    if let Some(text) = answer.as_mut().filter(|text| text.len() > 16 * 1024) {
                        text.truncate(text.floor_char_boundary(16 * 1024));
                        text.push_str("\n[The rest of the answer is on the assigned machine.]");
                    }
                    let check = row.get::<_, Option<String>>(4)?.map(|state| match state.as_str() {
                        "done" => FleetCheck::Finished,
                        "failed" => FleetCheck::Failed,
                        "stopped" => FleetCheck::Stopped,
                        "pending"|"working"|"interrupted"=>FleetCheck::Interrupted,
                        _ => FleetCheck::Unknown,
                    });
                    Ok(IncomingResult::Answer(answer, check))
                },
            )
            .map_err(failed)
    }
}
