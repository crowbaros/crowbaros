use super::{Activity, GoalRevision, ProjectError, VISIBLE};
use crate::store::threads::order::HELD_BACK;
use crate::store::{GoalWake, Store};
use crowbar_protocol::lever::{GoalContinuation, GoalContinuationState as State, goal_hold_reason};
use rusqlite::{Row, params};
use serde_json::Value;

const RECENT: usize = 12;

fn dependencies() -> String {
    format!("{VISIBLE}, dependencies AS (
    SELECT w.revision,w.thread,w.turn AS source_turn,NULL AS return_turn,
           a.id AS wait,NULL AS task,a.what,CASE WHEN json_valid(a.spec) THEN a.spec->>'$.note' END AS plan,a.note_input,
           a.held,coalesce(a.pending,CASE WHEN a.held IS NOT NULL THEN d.receipt END) AS event,d.cwd,coalesce(d.copy_id,w.work_copy) AS copy_id,
           NULL AS task_state,NULL AS arrival,NULL AS prerequisite,NULL AS comparison,NULL AS partial,
           NULL AS outcome,0 AS attempted,a.created_at AS opened,0 AS position,0 AS instruction,NULL AS held_group
    FROM visible v JOIN goal_turn_evidence w ON w.id=v.id JOIN waits a ON a.goal_source=w.id JOIN goal_wakes d ON d.wait_id=a.id
    WHERE w.goal=?1 AND w.revision BETWEEN ?4 AND ?5
    UNION ALL
    SELECT w.revision,w.thread,w.wake_turn,w.turn,w.wake_wait,NULL,w.wake_what,w.wake_note,w.wake_input,w.wake_hold,w.wake_event,
           w.cwd,w.work_copy,NULL,NULL,NULL,NULL,NULL,t.state,w.dispatch_attempted OR t.prompted,t.created_at,0,0,NULL
    FROM visible v JOIN goal_turn_evidence w ON w.id=v.id JOIN turns t ON t.thread_id=w.thread AND t.turn_number=w.turn
    WHERE w.goal=?1 AND w.revision BETWEEN ?4 AND ?5 AND w.wake_wait IS NOT NULL
    UNION ALL
    SELECT w.revision,g.parent_thread,g.parent_turn,coalesce(t.return_turn,t.read_turn),
           NULL,t.id,NULL,NULL,NULL,coalesce(b.wake_hold,CASE WHEN a.arrival='on-hold' THEN d.held END),NULL,
           coalesce(t.copy->>'$.copy_path',child.cwd,t.cwd),coalesce(t.goal_copy_id,t.copy->>'$.copy_id',d.copy_id),
           t.state,a.arrival,
           (SELECT p.id FROM task_prerequisites k JOIN tasks p ON p.id=k.prerequisite
            WHERE k.task=t.id AND p.state<>'done'
            ORDER BY CASE WHEN p.state IN ('failed','refused','stopped') THEN 0
                          WHEN p.state='interrupted' THEN 1 ELSE 2 END,p.position LIMIT 1),
           CASE WHEN c.compared_at IS NOT NULL THEN c.file_count END,c.incomplete,
           r.state,coalesce(b.dispatch_attempted OR r.prompted,0),t.created_at,t.position,
           CASE WHEN t.state='starting' AND t.id IN (SELECT task FROM waiting_tasks) THEN {HELD_BACK}='instruction' ELSE 0 END,
           CASE WHEN a.arrival='on-hold' THEN g.id END
    FROM goal_group_origins w JOIN task_groups g ON g.id=w.group_id JOIN tasks t ON t.group_id=g.id
    JOIN threads parent ON parent.id=g.parent_thread
    JOIN task_arrivals a ON a.task=t.id LEFT JOIN goal_wakes d ON d.group_id=g.id
    LEFT JOIN turns r ON r.thread_id=g.parent_thread AND r.turn_number=coalesce(t.return_turn,t.read_turn)
    LEFT JOIN goal_turns b ON b.thread=r.thread_id AND b.turn=r.turn_number
    LEFT JOIN goal_turns child ON child.thread=t.child_thread AND child.turn=t.child_turn
    LEFT JOIN turns assigned ON assigned.thread_id=t.child_thread AND assigned.turn_number=t.child_turn
    LEFT JOIN turn_changes c ON c.turn_id=assigned.id
    WHERE w.goal=?1 AND w.revision BETWEEN ?4 AND ?5
      AND g.parent_thread NOT IN (SELECT value FROM json_each(?3))
      AND NOT EXISTS(SELECT 1 FROM fleet_inbox f WHERE f.task=t.id)
      AND (g.parent_thread=?7 OR EXISTS(SELECT 1 FROM visible v WHERE v.thread=g.parent_thread AND v.turn=g.parent_turn))
      AND (t.child_thread IS NULL OR EXISTS(SELECT 1 FROM visible v
            WHERE v.thread=t.child_thread AND v.turn=t.child_turn AND v.assignment=t.id))
      AND NOT EXISTS(SELECT 1 FROM fleet_outbox f WHERE f.task=t.id))
    SELECT *,EXISTS(SELECT 1 FROM goal_revisions r WHERE r.goal=?1 AND r.revision>dependencies.revision
         AND (r.action='correct' OR r.state IN ('stopped','finished'))) AS past
    FROM dependencies
    ORDER BY past,
             (outcome IS 'working' OR (return_turn IS NULL AND held IS NULL
                AND arrival IS NOT 'never' AND arrival IS NOT 'on-hold')) DESC,
             (held IS NOT NULL OR arrival IS 'on-hold') DESC,
             opened DESC,source_turn DESC,position,wait,task LIMIT ?6")
}

fn observation(raw: &str) -> Option<String> {
    let event: Value = serde_json::from_str(raw).ok()?;
    match event["event"].as_str()? {
        "process_exited" => {
            let process = &event["process"];
            let pid = process["pid"].as_u64()?;
            Some(if let Some(code) = process["exit_code"].as_i64() {
                format!("Process {pid} exited with code {code}.")
            } else if let Some(signal) = process["signal"].as_i64() {
                format!("Process {pid} ended on signal {signal}.")
            } else {
                format!("Process {pid} ended. Exit status unknown. Read the current result again.")
            })
        }
        "file_changed" => {
            let file = &event["file"];
            let path = file["path"].as_str()?;
            let change = file["change"].as_str()?;
            let state = match file["observed"]["bytes"].as_u64() {
                Some(1) => " · 1 byte".into(),
                Some(bytes) => format!(" · {bytes} bytes"),
                None if file["observed"]["missing"] == true => " · missing".into(),
                None if file["observed"]["folder"] == true => " · folder".into(),
                None => String::new(),
            };
            Some(format!("{path} · {change}{state}. Check the current file."))
        }
        "service_failed" => Some("The service failed.".into()),
        _ => None,
    }
}

fn wait_outcome(raw: Option<&str>) -> Option<(State, &'static str)> {
    let event: Value = serde_json::from_str(raw?).ok()?;
    match event["event"].as_str()? {
        "process_exited"
            if event["process"]["signal"].is_number()
                || event["process"]["exit_code"].as_i64().is_some_and(|code| code != 0) =>
        {
            Some((State::Blocked, "The process failed. Check its output and what remains."))
        }
        "service_failed" => Some((State::Blocked, "Check the failed service before continuing.")),
        _ => None,
    }
}

fn status(r: &Row<'_>, event: Option<&str>, held: Option<&str>) -> rusqlite::Result<(State, String)> {
    let outcome: Option<String> = r.get("outcome")?;
    let arrival: Option<String> = r.get("arrival")?;
    let task: Option<String> = r.get("task_state")?;
    let prerequisite: Option<String> = r.get("prerequisite")?;
    let copy = r.get::<_, Option<String>>("copy_id")?.is_some();
    let result = if (r.get::<_, bool>("past")? && outcome.is_none()) || held == Some("goal") {
        (
            State::Held,
            "Earlier instructions. Review what took effect before relying on this work.",
        )
    } else if let Some(reason) = held.and_then(goal_hold_reason) {
        (State::Held, reason)
    } else if held == Some("stop") {
        (
            State::Held,
            "The thread stopped. Check the event before sending a new message.",
        )
    } else if held == Some("passed") {
        (
            State::Held,
            "The event passed during Stop. Check what happened and set a new wait if needed.",
        )
    } else if held.is_some() {
        (State::Held, "The wait is on hold. Check Waiting before continuing.")
    } else if matches!(outcome.as_deref(), Some("failed" | "interrupted" | "stopped")) {
        if r.get::<_, bool>("attempted")? {
            (
                State::Held,
                "The return may have reached the Agent. Check what took effect before sending new work.",
            )
        } else {
            (
                State::Held,
                "The return stopped before delivery. Review it and send a new message to continue.",
            )
        }
    } else if arrival.as_deref() == Some("on-hold") {
        (
            State::Held,
            "Review the saved result in Tasks. Work may already have taken effect.",
        )
    } else if arrival.as_deref() == Some("never") {
        (
            State::Held,
            "No report will start. Check the assignment before giving new work.",
        )
    } else if let Some(id) = prerequisite {
        return Ok(if task.as_deref() == Some("failed") {
            (
                State::Blocked,
                format!("Not started. Prerequisite {id} did not succeed. Check it before giving the remaining work."),
            )
        } else {
            (State::Waiting, format!("Waiting for prerequisite {id} to succeed."))
        });
    } else if r.get::<_, bool>("instruction")? {
        (State::Waiting, "Waiting for your latest message to be handled.")
    } else if matches!(task.as_deref(), Some("failed" | "refused" | "stopped")) {
        (
            State::Blocked,
            "The assignment did not finish. Check the task and give only the remaining work.",
        )
    } else if outcome.as_deref() == Some("working") {
        (State::Pending, "The return turn is in progress.")
    } else if outcome.as_deref() == Some("done") {
        wait_outcome(event).unwrap_or(if copy {
            (
                State::Returned,
                "Check the changes in the original. Work in a copy stays there.",
            )
        } else {
            (
                State::Returned,
                "The Agent received the result. Check the goal against the current files.",
            )
        })
    } else if arrival.as_deref() == Some("next") || event.is_some() {
        (State::Pending, "Ready for the next turn after queued messages.")
    } else if task.as_deref() == Some("done") {
        (State::Waiting, "The result waits for the other tasks in this group.")
    } else if task.is_some() {
        (State::Waiting, "Waiting for the assignment to finish.")
    } else {
        (State::Waiting, "The event will start a turn.")
    };
    Ok((result.0, result.1.to_string()))
}

fn entry(r: &Row<'_>, held: Option<&str>) -> rusqlite::Result<GoalContinuation> {
    let event: Option<String> = r.get("event")?;
    let (state, mut reason) = status(r, event.as_deref(), held)?;
    if held != Some("goal") && r.get::<_, bool>("past")? && r.get::<_, Option<i64>>("return_turn")?.is_some() {
        reason.push_str(" This was for earlier instructions. Review what took effect.");
    }
    if let Some(what) = r.get::<_, Option<String>>("what")? {
        reason = format!("{what} · {reason}");
    }
    let mut observed = event.as_deref().and_then(observation);
    if let Some(task) = r.get::<_, Option<String>>("task_state")? {
        let mut comparison = match r.get::<_, Option<i64>>("comparison")? {
            Some(1) => "1 file changed.".into(),
            Some(count) => format!("{count} files changed."),
            None => "No file comparison.".into(),
        };
        if r.get::<_, Option<i64>>("comparison")?.is_some() && r.get::<_, bool>("partial")? {
            comparison.insert_str(0, "Partial comparison · ");
        }
        observed = Some(format!("Assignment {task} · {comparison}"));
    }
    Ok(GoalContinuation {
        revision: r.get::<_, i64>("revision")? as u64,
        thread: r.get("thread")?,
        source_turn: r.get::<_, i64>("source_turn")? as u64,
        return_turn: r.get::<_, Option<i64>>("return_turn")?.map(|n| n as u64),
        wait: r.get("wait")?,
        task: r.get("task")?,
        plan: r.get("plan")?,
        state,
        reason,
        observed,
        folder: r.get("cwd")?,
        copy: r.get("copy_id")?,
    })
}

impl Activity<'_> {
    pub(in super::super) fn continuations(
        &self,
        goal: &mut GoalRevision,
        first: u64,
        owner: &str,
    ) -> Result<(), ProjectError> {
        let mut holds = std::collections::HashMap::new();
        let mut rows = self
            .db
            .prepare_cached(&dependencies())?
            .query_map(
                params![
                    goal.goal,
                    self.project,
                    self.unavailable,
                    first as i64,
                    goal.revision as i64,
                    RECENT as i64 + 1,
                    owner
                ],
                |row| {
                    let saved: Option<String> = row.get("held")?;
                    let Some(group) = row.get::<_, Option<String>>("held_group")? else {
                        let mut item = entry(row, saved.as_deref())?;
                        if item.plan.is_some()
                            && let Some(input) = row.get("note_input")?
                            && !Store::goal_notes_visible(self.db, input, &item.thread, self.unavailable_history)?
                        {
                            item.plan = None;
                        }
                        return Ok(item);
                    };
                    let current = match holds.entry(group) {
                        std::collections::hash_map::Entry::Occupied(hold) => *hold.get(),
                        std::collections::hash_map::Entry::Vacant(hold) => {
                            let thread: String = row.get("thread")?;
                            let reason = Store::goal_wake_hold_on(self.db, &thread, GoalWake::Group(hold.key()))?;
                            *hold.insert(reason)
                        }
                    };
                    entry(
                        row,
                        current.or(saved.as_deref().filter(|reason| *reason == "goal-retries")),
                    )
                },
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        goal.earlier_continuations = rows.len() > RECENT;
        rows.truncate(RECENT);
        goal.continuations = rows;
        Ok(())
    }
}
