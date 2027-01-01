//! Waits that outlast their turn: each is kept with its
//! thread, through a restart of Lever or the machine, until it ends.

mod reminders;
pub(crate) use reminders::{ReminderTarget, UnsentReminder};

use super::{AssignedTurn, NoteInput, Store};
use crate::project::FolderFingerprint;
use crowbar_protocol::lever::TurnOrigin;
use rusqlite::{OptionalExtension, Row, params};

pub(crate) struct ReportFolder {
    pub(crate) owner: Option<String>,
    pub(crate) thread: String,
    pub(crate) group: String,
    pub(crate) revision: u64,
    pub(crate) folder: crate::project::Folder,
}

pub(crate) enum ReportCheck {
    Ready,
    AccessDenied,
    FolderChanged,
}

#[derive(Clone, Copy)]
pub(crate) enum GoalWake<'a> {
    Wait(&'a str),
    Group(&'a str),
    Report(&'a str),
    Assignment { group: &'a str, task: &'a str },
    Turn(u64),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum WaitLift {
    Message,
    DeferredSteer,
}

pub(crate) enum WaitPlanCheck<'a> {
    Notes,
    Sources,
    Lift(&'a str, WaitLift),
}

/// One wait that outlasts its turn, as the record keeps it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct WaitRecord {
    /// Lever's ID for it, `w-...`.
    pub id: String,
    pub thread_id: String,
    /// What it waits on: `window_opened`, `window_closed`, `process_exited`,
    /// or `time`.
    pub kind: String,
    /// The wait's filters and times, as JSON.
    pub spec: String,
    /// What it waits on, in words the person reads.
    pub what: String,
    /// Whether it waits again after its turn starts.
    pub repeat: bool,
    /// Why it is held, including a goal that needs review.
    pub held: Option<String>,
    pub held_at: Option<i64>,
    pub lifted_at: Option<i64>,
    /// For a wait on the clock, when it next comes.
    pub next_at: Option<i64>,
    /// The event kept as JSON until the thread is free and the minute
    /// between turns has passed.
    pub pending: Option<String>,
    /// When it started a turn, within the last hour.
    pub fired: Vec<i64>,
    /// How many turns it has started.
    pub turns: u64,
    pub created_at: i64,
}

impl WaitRecord {
    pub(crate) fn held_by_goal(&self) -> bool {
        self.held
            .as_deref()
            .and_then(crowbar_protocol::lever::goal_hold_reason)
            .is_some()
    }

    pub(crate) fn lifts_on_message(&self) -> bool {
        !matches!(self.held.as_deref(), None | Some("passed" | "assignment-changed")) && !self.held_by_goal()
    }
}

const COLUMNS: &str =
    "id, thread_id, kind, spec, what, repeat, held, held_at, lifted_at, next_at, pending, fired, turns, created_at";

fn wait_from_row(db: &rusqlite::Connection, r: &Row<'_>, unavailable: &[&str]) -> rusqlite::Result<WaitRecord> {
    let fired: String = r.get(11)?;
    let thread_id: String = r.get(1)?;
    let mut spec: String = r.get(3)?;
    let held: Option<String> = r.get(6)?;
    if let Some(source) = r.get::<_, Option<i64>>(14)?
        && (held.as_deref() == Some("goal-note") || !Store::goal_notes_visible(db, source, &thread_id, unavailable)?)
    {
        let mut value: serde_json::Value = serde_json::from_str(&spec).unwrap_or_default();
        if let Some(fields) = value.as_object_mut() {
            fields.remove("note");
        }
        spec = value.to_string();
    }
    Ok(WaitRecord {
        id: r.get(0)?,
        thread_id,
        kind: r.get(2)?,
        spec,
        what: r.get(4)?,
        repeat: r.get(5)?,
        held,
        held_at: r.get(7)?,
        lifted_at: r.get(8)?,
        next_at: r.get(9)?,
        pending: r.get(10)?,
        fired: serde_json::from_str(&fired).unwrap_or_default(),
        turns: r.get::<_, i64>(12)?.max(0) as u64,
        created_at: r.get(13)?,
    })
}

impl Store {
    /// Keeps a new wait with its thread.
    pub fn insert_wait(&self, wait: &WaitRecord) -> Result<(), String> {
        self.insert_wait_on(wait, None, &[])
    }

    pub(crate) fn insert_wait_on(
        &self,
        wait: &WaitRecord,
        turn: Option<u64>,
        unavailable: &[&str],
    ) -> Result<(), String> {
        self.insert_planned_wait(wait, turn, unavailable, false)
    }

    pub(crate) fn insert_planned_wait(
        &self,
        wait: &WaitRecord,
        turn: Option<u64>,
        unavailable: &[&str],
        retry: bool,
    ) -> Result<(), String> {
        self.all_or_none("save the wait and its origin", || {
            if let Some(turn) = turn {
                self.check_goal_turn(&wait.thread_id, turn)?;
            }
            let turn = turn.map(|turn| turn as i64);
            let note_input = if retry {
                None
            } else {
                self.conn
                    .prepare_cached(
                        "SELECT last_input FROM goal_note_readers WHERE thread_id=?1 AND turn_number=?2
                       AND CASE WHEN json_valid(?3) THEN json_type(?3,'$.note')='text' END",
                    )
                    .and_then(|mut q| {
                        q.query_row(params![wait.thread_id, turn, wait.spec], |r| r.get(0))
                            .optional()
                    })
                    .map_err(|e| format!("Could not check the wait's plan. {e}"))?
            };
            if let Some(source) = note_input
                && !Self::goal_notes_visible(&self.conn, source, &wait.thread_id, unavailable)
                    .map_err(|e| format!("Could not check the wait's notes. {e}"))?
            {
                return Err(
                    "A project note used for this plan changed or is unavailable. Check the notes and set a new wait."
                        .into(),
                );
            }
            let (goal, assignment): (Option<i64>, Option<String>) = self
                .conn
                .query_row(
                    "SELECT (SELECT id FROM goal_turns WHERE thread=?1 AND turn=?2),
                            (SELECT task FROM assignment_inputs WHERE thread_id=?1 AND turn_number=?2
                             UNION ALL SELECT task FROM open_assignment_turns WHERE thread_id=?1 AND turn_number=?2
                             LIMIT 1)",
                    params![wait.thread_id, turn],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .map_err(|e| format!("could not read the wait’s origin: {e}"))?;
            let fired = serde_json::to_string(&wait.fired).unwrap_or_else(|_| "[]".to_string());
            self.conn
                .query_row(
                    &format!(
                        "INSERT INTO waits ({COLUMNS},goal_source,note_input,retry_after_stop,reminder_task)
                         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,
                            CASE WHEN ?17 THEN (SELECT waits_stopped FROM threads WHERE id=?2) END,
                            CASE WHEN ?3='time' AND NOT ?6 AND NOT ?17 AND ?15 IS NULL
                                 THEN (SELECT id FROM local_reminder_tasks WHERE id=?18 AND child_thread=?2) END) RETURNING id"
                    ),
                    params![
                        wait.id,
                        wait.thread_id,
                        wait.kind,
                        wait.spec,
                        wait.what,
                        wait.repeat,
                        wait.held,
                        wait.held_at,
                        wait.lifted_at,
                        wait.next_at,
                        wait.pending,
                        fired,
                        wait.turns as i64,
                        wait.created_at,
                        goal,
                        note_input,
                        retry,
                        assignment,
                    ],
                    |_| Ok(()),
                )
                .map_err(|e| format!("could not keep the wait: {e}"))?;
            if let Some(task) = assignment {
                self.conn
                    .query_row(
                        "INSERT INTO meta(key,value) VALUES ('wait_source:'||?1,?2) RETURNING value",
                        params![wait.id, task],
                        |_| Ok(()),
                    )
                    .map_err(|e| format!("could not keep the wait’s assignment: {e}"))?;
            }
            if retry {
                self.check_goal_wake(&wait.thread_id, GoalWake::Wait(&wait.id))?;
            }
            Ok(())
        })
    }

    /// Every wait, or one thread's, in the order they were set.
    pub fn waits(&self, thread_id: Option<&str>) -> Result<Vec<WaitRecord>, String> {
        self.listed_waits(thread_id, &[], |_, _| {})
    }

    pub(crate) fn listed_waits(
        &self,
        thread_id: Option<&str>,
        unavailable: &[&str],
        mut receive: impl FnMut(&WaitRecord, NoteInput),
    ) -> Result<Vec<WaitRecord>, String> {
        let sql = match thread_id {
            Some(_) => format!("SELECT {COLUMNS},note_input FROM waits WHERE thread_id = ?1 ORDER BY seq"),
            None => format!("SELECT {COLUMNS},note_input FROM waits ORDER BY seq"),
        };
        let mut stmt = self
            .conn
            .prepare(&sql)
            .map_err(|e| format!("could not read waits: {e}"))?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(thread_id), |row| {
                let wait = wait_from_row(&self.conn, row, unavailable)?;
                if let Some(input) = row.get(14)? {
                    receive(&wait, NoteInput(input));
                }
                Ok(wait)
            })
            .map_err(|e| format!("could not read waits: {e}"))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("could not read a wait: {e}"))
    }

    pub(crate) fn scheduled_retry(&self, thread: &str, lift: WaitLift) -> Result<Option<WaitRecord>, String> {
        self.conn
            .prepare_cached(&format!(
                "SELECT {COLUMNS},note_input FROM waits WHERE thread_id=?1 AND retry_after_stop IS NOT NULL
                   AND (?2 OR seq IN (SELECT seq FROM deferred_waits))"
            ))
            .and_then(|mut query| {
                query.query_row(params![thread, lift == WaitLift::Message], |row| {
                    wait_from_row(&self.conn, row, &[])
                })
            })
            .optional()
            .map_err(|error| format!("Could not read the scheduled retry. {error}"))
    }

    pub fn wait(&self, id: &str) -> Result<Option<WaitRecord>, String> {
        self.conn
            .query_row(
                &format!("SELECT {COLUMNS},note_input FROM waits WHERE id = ?1"),
                params![id],
                |row| wait_from_row(&self.conn, row, &[]),
            )
            .optional()
            .map_err(|e| format!("could not read the wait: {e}"))
    }

    /// Ends a wait. Returns whether there was one.
    pub fn delete_wait(&self, id: &str) -> Result<bool, String> {
        let n = self
            .conn
            .execute("DELETE FROM waits WHERE id = ?1", params![id])
            .map_err(|e| format!("could not end the wait: {e}"))?;
        if n == 0 && self.wait(id)?.is_some() {
            return Err("could not end the wait".into());
        }
        Ok(n > 0)
    }

    /// Ends every wait of a thread, and returns them.
    pub fn delete_thread_waits(&self, thread_id: &str) -> Result<Vec<WaitRecord>, String> {
        let waits = self.waits(Some(thread_id))?;
        self.conn
            .execute("DELETE FROM waits WHERE thread_id = ?1", params![thread_id])
            .map_err(|e| format!("could not end the thread's waits: {e}"))?;
        Ok(waits)
    }

    /// Holds every wait of a thread, or every wait, that is not held yet, for
    /// `reason`, and drops what each had yet to start a turn for. A held wait
    /// has nothing it waits to start a turn for. Returns the waits it held.
    pub fn hold_waits(&self, thread_id: Option<&str>, reason: &str, now: i64) -> Result<Vec<WaitRecord>, String> {
        self.all_or_none("hold waits", || {
            let held: Vec<WaitRecord> = self
                .waits(thread_id)?
                .into_iter()
                .filter(|w| w.held.is_none())
                .collect();
            for wait in &held {
                self.conn
                    .execute(
                        "UPDATE waits SET held = ?2, held_at = ?3, pending = NULL WHERE id = ?1",
                        params![wait.id, reason, now],
                    )
                    .map_err(|e| format!("could not hold the wait: {e}"))?;
            }
            held.iter()
                .map(|w| self.wait(&w.id))
                .collect::<Result<Vec<_>, _>>()
                .map(|v| v.into_iter().flatten().collect())
        })
    }

    /// Holds one wait for `reason`, and drops what it had yet to start a turn for.
    pub fn hold_wait(&self, id: &str, reason: &str, now: i64) -> Result<Option<WaitRecord>, String> {
        self.conn
            .execute(
                "UPDATE waits SET held = ?2, held_at = ?3, pending = NULL WHERE id = ?1",
                params![id, reason, now],
            )
            .map_err(|e| format!("could not hold the wait: {e}"))?;
        let wait = self.wait(id)?;
        if wait.as_ref().is_some_and(|wait| {
            wait.held.as_deref() != Some(reason) || wait.held_at != Some(now) || wait.pending.is_some()
        }) {
            return Err("Could not confirm the hold on the wait.".into());
        }
        Ok(wait)
    }

    pub(crate) fn waits_to_lift(&self, thread_id: &str, lift: WaitLift) -> Result<Vec<WaitRecord>, String> {
        let failed = |e| format!("could not read the held waits: {e}");
        let mut query = self
            .conn
            .prepare_cached(&format!(
                "SELECT {COLUMNS},note_input FROM waits WHERE thread_id=?1
                   AND (?2 OR seq IN (SELECT seq FROM deferred_waits)) ORDER BY seq"
            ))
            .map_err(failed)?;
        let mut held = query
            .query_map(params![thread_id, lift == WaitLift::Message], |row| {
                wait_from_row(&self.conn, row, &[])
            })
            .map_err(failed)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(failed)?;
        held.retain(WaitRecord::lifts_on_message);
        Ok(held)
    }

    /// Lifts holds for a move, a thread Stop or coming too often. A wait held
    /// for coming too often forgets when it started turns. A wait held by
    /// a thread Stop keeps those times. Passed waits and waits held for a
    /// goal stay held.
    /// Returns the waits it lifted.
    pub fn lift_waits(&self, thread_id: &str, now: i64) -> Result<Vec<WaitRecord>, String> {
        self.lift_selected_waits(thread_id, now, WaitLift::Message)
    }

    pub(crate) fn lift_selected_waits(
        &self,
        thread_id: &str,
        now: i64,
        lift: WaitLift,
    ) -> Result<Vec<WaitRecord>, String> {
        self.all_or_none("lift waits", || {
            let held = self.waits_to_lift(thread_id, lift)?;
            self.set_waits_stopped(Some(thread_id), false)?;
            for wait in &held {
                self.conn
                    .execute(
                        "UPDATE waits SET held = NULL, lifted_at = ?2, \
                         fired = CASE WHEN held = 'too-often' THEN '[]' ELSE fired END WHERE id = ?1",
                        params![wait.id, now],
                    )
                    .map_err(|e| format!("could not lift the wait: {e}"))?;
            }
            if lift == WaitLift::Message {
                self.release_stopped_inputs(thread_id)?;
            } else {
                for wait in &held {
                    self.conn
                        .execute(
                            "DELETE FROM releasable_inputs WHERE thread_id=?1 AND key='wait_source:'||?2",
                            params![thread_id, wait.id],
                        )
                        .map_err(|e| format!("could not release the stopped assignment’s reminder: {e}"))?;
                }
            }
            held.iter()
                .map(|w| self.wait(&w.id))
                .collect::<Result<Vec<_>, _>>()
                .map(|v| v.into_iter().flatten().collect())
        })
    }

    /// Keeps the event a wait has yet to start a turn for, or clears it.
    pub fn set_wait_pending(&self, id: &str, pending: Option<&str>) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE waits SET pending = ?2 WHERE id = ?1 AND held IS NULL
                    AND (goal_source IS NULL OR repeat OR pending IS NULL OR ?2 IS NULL)",
                params![id, pending],
            )
            .map_err(|e| format!("could not keep the wait's event: {e}"))?;
        Ok(())
    }

    /// Sets when a wait on the clock next comes.
    pub(crate) fn set_wait_schedule(&self, wait: &WaitRecord) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE waits SET next_at = ?2, spec = ?3, lifted_at = ?4 WHERE id = ?1",
                params![wait.id, wait.next_at, wait.spec, wait.lifted_at],
            )
            .map_err(|e| format!("could not keep when the wait next comes: {e}"))?;
        Ok(())
    }

    pub(crate) fn begin_wait_turn(&self, wait: &WaitRecord, message: &str, now: i64) -> Result<u64, String> {
        self.claim_wait(wait, message, now, None)
    }

    pub(crate) fn begin_reminder_turn(
        &self,
        wait: &WaitRecord,
        message: &str,
        now: i64,
        target: &ReminderTarget,
        folder: Option<FolderFingerprint>,
    ) -> Result<u64, String> {
        self.claim_wait(wait, message, now, Some((target, folder)))
    }

    fn claim_wait(
        &self,
        wait: &WaitRecord,
        message: &str,
        now: i64,
        reminder: Option<(&ReminderTarget, Option<FolderFingerprint>)>,
    ) -> Result<u64, String> {
        const READY: &str = "id = ?1 AND thread_id = ?2 AND pending = ?3 AND turns = ?4 AND held IS NULL \
             AND EXISTS (SELECT 1 FROM threads WHERE id = ?2 AND waits_stopped = 0 AND archived = 0) \
             AND NOT EXISTS (SELECT 1 FROM queued WHERE thread_id = ?2 AND state IN ('queued','steering','confirming')) \
             AND NOT EXISTS (SELECT 1 FROM turns WHERE thread_id = ?2 AND state = 'working')";
        self.all_or_none("begin a wait turn", || {
            self.check_goal_wake(&wait.thread_id, GoalWake::Wait(&wait.id))?;
            let assignment = self.parked_assignment(&wait.thread_id, None, Some(&wait.id))?;
            let claim = if let Some((target, folder)) = reminder {
                let (owner, independent) = match target {
                    ReminderTarget::Assigned { owner, independent, .. } => (owner, *independent),
                    ReminderTarget::Handoff { owner, .. } if folder.is_some() => (owner, true),
                    _ => return Err("The reminder’s assignment changed.".into()),
                };
                if self.reminder_assignment(wait)?.as_ref() != Some(target)
                    || assignment != (!independent).then_some(owner.child.turn)
                    || self.wait_paused(&wait.id)?
                    || self.assignment_paused(&wait.thread_id)?
                {
                    return Err("The reminder is no longer ready for this assignment.".into());
                }
                Some(&owner.task)
            } else {
                None
            };
            let note_input = self
                .conn
                .query_row("SELECT note_input FROM waits WHERE id=?1", [&wait.id], |r| {
                    r.get::<_, Option<i64>>(0)
                })
                .optional()
                .map_err(|e| format!("Could not read the wait’s plan. {e}"))?
                .flatten();
            let source: Option<i64> = self
                .conn
                .query_row(
                    "SELECT w.turn FROM waits a JOIN goal_turns w ON w.id=a.goal_source WHERE a.id=?1 AND w.thread=?2",
                    params![wait.id, wait.thread_id],
                    |row| row.get(0),
                )
                .optional()
                .map_err(|e| format!("could not read the wait’s origin: {e}"))?;
            let taken = if wait.repeat {
                let fired = serde_json::to_string(&wait.fired).map_err(|e| e.to_string())?;
                self.conn.execute(
                    &format!(
                        "UPDATE waits SET fired = ?5, turns = turns + 1, next_at = ?6, spec = ?7, pending = NULL \
                              WHERE repeat = 1 AND {READY}"
                    ),
                    params![
                        wait.id,
                        wait.thread_id,
                        wait.pending,
                        wait.turns as i64,
                        fired,
                        wait.next_at,
                        wait.spec
                    ],
                )
            } else {
                self.conn.execute(
                    &format!(
                        "DELETE FROM waits WHERE repeat = 0 AND {READY}
                           AND (SELECT task FROM reminder_admissions WHERE id=?1) IS ?5"
                    ),
                    params![
                        wait.id,
                        wait.thread_id,
                        wait.pending,
                        wait.turns as i64,
                        claim
                    ],
                )
            }
            .map_err(|e| format!("could not consume the pending wait: {e}"))?;
            if taken != 1 {
                return Err("The wait is no longer ready.".into());
            }
            let turn = self.create_turn(&wait.thread_id, message, Some(TurnOrigin::Wait), now)?;
            if let Some(assigned) = assignment {
                self.bind_input_turn(&wait.thread_id, turn, assigned)?;
            }
            if let Some((ReminderTarget::Assigned { owner, .. }, folder)) = reminder {
                self.conn
                    .query_row(
                        "INSERT INTO reminder_attempts(turn,wait_id,task,assigned,folder)
                         SELECT c.id,?3,?4,?5,?6 FROM turns c
                         WHERE c.thread_id=?1 AND c.turn_number=?2
                           AND (EXISTS (SELECT 1 FROM task_input_turns WHERE turn=c.id AND task=?4)
                              OR EXISTS (SELECT 1 FROM reminder_promotions WHERE current AND NOT needs_handoff AND child_thread=?1
                                         AND task_id=?4 AND child_turn=?5))
                         RETURNING turn",
                        params![
                            wait.thread_id,
                            turn as i64,
                            wait.id,
                            owner.task,
                            owner.child.turn as i64,
                            folder.map(|f| f.0)
                        ],
                        |_| Ok(()),
                    )
                    .map_err(|e| format!("Could not save the reminder’s assignment. {e}"))?;
            }
            if let Some(note_input) = note_input {
                self.inherit_goal_notes(note_input, &wait.thread_id, turn)?;
            }
            if let Some(source) = source {
                self.inherit_goal(&wait.thread_id, turn, source as u64)?;
                self.check_goal_turn(&wait.thread_id, turn)?;
                self.conn
                    .execute(
                        "UPDATE goal_turns SET wake_turn=?3,wake_wait=?4,wake_what=?5,wake_event=?6,
                        wake_note=CASE WHEN json_valid(?7) THEN ?7->>'$.note' END,
                        wake_input=(SELECT last_input FROM goal_note_readers WHERE thread_id=?1 AND turn_number=?2),
                        wake_root=CASE WHEN json_valid(?7) THEN ?7->>'$.goal_root' END
                     WHERE thread=?1 AND turn=?2",
                        params![
                            wait.thread_id,
                            turn as i64,
                            source,
                            wait.id,
                            wait.what,
                            wait.pending,
                            wait.spec
                        ],
                    )
                    .map_err(|e| format!("could not keep the goal’s wait receipt: {e}"))?;
                if wait.repeat {
                    self.conn
                        .execute(
                            "UPDATE goal_wakes SET failures=0,receipt=NULL WHERE wait_id=?1",
                            [&wait.id],
                        )
                        .map_err(|e| format!("could not reset the goal’s wait: {e}"))?;
                }
            }
            self.continue_assignment_notes(&wait.thread_id, turn)?;
            Ok(turn)
        })
    }

    pub(crate) fn failed_goal_wait(
        &self,
        id: &str,
        reason: Option<&str>,
        now: i64,
    ) -> Result<Option<WaitRecord>, String> {
        self.all_or_none("check a goal’s wait", || {
            if reason == Some("goal-note") {
                self.remove_wait_plan(id)?;
            }
            match self.goal_wake_failed(GoalWake::Wait(id), reason)? {
                Some(held) => self.hold_wait(id, &held, now),
                None if reason == Some("goal-note") && self.wait(id)?.is_some_and(|wait| wait.held.is_none()) => {
                    self.hold_wait(id, "goal-note", now)
                }
                None => Ok(None),
            }
        })
    }

    pub(crate) fn waits_allowed(&self, thread: &str) -> Result<bool, String> {
        self.conn
            .query_row("SELECT waits_stopped=0 FROM threads WHERE id=?1", [thread], |row| {
                row.get(0)
            })
            .map_err(|e| format!("could not check the thread's Stop: {e}"))
    }

    /// Notes that the person stopped a thread, or every thread: no wait is
    /// set on it until their next message, through a restart.
    pub fn set_waits_stopped(&self, thread_id: Option<&str>, stopped: bool) -> Result<(), String> {
        match thread_id {
            Some(tid) => self.conn.execute(
                "UPDATE threads SET waits_stopped = ?2 WHERE id = ?1",
                params![tid, stopped],
            ),
            None => self
                .conn
                .execute("UPDATE threads SET waits_stopped = ?1", params![stopped]),
        }
        .map_err(|e| format!("could not keep the thread's Stop: {e}"))?;
        Ok(())
    }

    /// The threads the person stopped whose next message has yet to come.
    pub fn waits_stopped_threads(&self) -> Result<Vec<String>, String> {
        let mut stmt = self
            .conn
            .prepare("SELECT id FROM threads WHERE waits_stopped = 1")
            .map_err(|e| format!("could not read stopped threads: {e}"))?;
        let rows = stmt
            .query_map([], |r| r.get::<_, String>(0))
            .map_err(|e| format!("could not read stopped threads: {e}"))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("could not read a stopped thread: {e}"))
    }
}
