//! Thread CRUD, metadata, discovery/history import, project moves, and lifecycle.

mod branches;
mod conversations;
mod decisions;
mod delegates;
mod discussion;
mod fleet;
mod forks;
mod goal_notes;
mod instructions;
mod launches;
mod links;
mod order;
mod ownership;
mod paired;
mod pause;
mod project_queue;
mod projects;
mod recovery;
mod retries;
mod returns;
mod search;
mod sides;
mod timing;
mod usage;

pub(crate) use branches::{Admission, AssignmentAnswer, BranchLimits, Full, PlacesTaken};
use branches::{CHILD_FOLDER_ID, IN_OWN_COPY, IN_PLACE};
pub(super) use branches::{assignment_continuations, paused_groups, suppressed_groups_to_stop};
pub(crate) use conversations::{ConversationSend, ConversationTarget};
pub(crate) use delegates::left_out;
pub(crate) use fleet::{IncomingAssignment, IncomingResult, OutgoingTask};
#[cfg(test)]
pub(in crate::store) use order::ANY_WAITING;
pub(crate) use order::{PrerequisiteResult, WaitingTask};
pub(crate) use projects::NoteFilter;
pub(crate) use retries::NextStart;
pub(crate) use returns::ResultRead;

use super::Store;
use super::records::*;
use crate::harness::{ImportedAct, SessionHistory, Switches};
use crate::project::ProjectError;
use crate::sys;
use crowbar_protocol::lever::{
    AccessMode, ActState, DelegateAccess, HarnessKind, NotePlace, SubagentState, TaskChild, TaskCopy, TaskHistory,
    TaskParent, TaskPrerequisite, TaskState, TaskSummary, ThreadState, TurnOrigin, TurnState,
};
use returns::Arrival;
use rusqlite::{OptionalExtension, params, params_from_iter, types::Value as SqlValue};
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;

fn idle_branch(asks: &str) -> String {
    format!(
        "WITH RECURSIVE roots(id,turn) AS (VALUES (?1,NULL)), {ATTACHED_BRANCH},
            owners(id) AS (SELECT id FROM roots UNION ALL SELECT child FROM branch)
        SELECT NOT EXISTS(SELECT 1 FROM turns WHERE thread_id IN owners AND state='working')
            AND NOT EXISTS(SELECT 1 FROM requests WHERE thread_id IN owners AND state='waiting')
            AND NOT EXISTS(SELECT 1 FROM {asks} WHERE thread_id IN owners)
            AND NOT EXISTS(SELECT 1 FROM subagents WHERE thread_id IN owners AND state='working')
            AND NOT EXISTS(SELECT 1 FROM queued WHERE thread_id IN owners AND state IN ('queued','steering','confirming'))"
    )
}

fn read_switches(row: &rusqlite::Row<'_>, column: &str) -> rusqlite::Result<Switches> {
    let saved: Option<String> = row.get(column)?;
    Ok(saved
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default())
}

fn switches_column(switches: &Switches) -> Option<String> {
    (!switches.is_empty()).then(|| serde_json::json!(switches).to_string())
}

pub(super) fn task_for_agent(row: &rusqlite::Row<'_>) -> rusqlite::Result<TaskSummary> {
    let mut task = task_summary(row)?;
    if row.get("protected_brief")? {
        task.purpose = None;
        task.group_purpose = None;
        for earlier in &mut task.after {
            earlier.purpose = None;
        }
    }
    Ok(task)
}

fn thread_copy_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Option<Box<crowbar_protocol::lever::ThreadCopy>>> {
    let Some(copy_id) = row.get("copy_id")? else {
        return Ok(None);
    };
    Ok(Some(Box::new(crowbar_protocol::lever::ThreadCopy {
        copy_id,
        copy_path: row.get("copy_path")?,
        copy_source: row.get("copy_source")?,
        copy_branch: row.get("copy_branch")?,
        copy_recovery: row
            .get::<_, Option<String>>("copy_recovery")?
            .and_then(|point| serde_json::from_str(&point).ok()),
        copy_removed: row.get("copy_removed")?,
    })))
}

struct SnapshotColumns {
    harness_name: Option<String>,
    kind: Option<String>,
    accent: Option<String>,
    model: Option<String>,
    mode: Option<String>,
    effort: Option<String>,
    mode_tightened: bool,
}

fn build_pending_move(session_instance: Option<&str>, to: &str, cols: SnapshotColumns) -> Option<PendingMoveSnapshot> {
    let from = session_instance?;
    if from == to {
        return None;
    }
    Some(PendingMoveSnapshot {
        from_instance: from.to_string(),
        harness_name: cols.harness_name,
        kind: cols.kind.as_deref().and_then(HarnessKind::from_word),
        accent: cols.accent,
        model: cols.model,
        mode: cols.mode,
        effort: cols.effort,
        mode_tightened: cols.mode_tightened,
    })
}

fn placeholders(start_idx: usize, count: usize) -> String {
    (0..count)
        .map(|i| format!("?{}", start_idx + i))
        .collect::<Vec<_>>()
        .join(", ")
}

fn row_to_thread_move(r: &rusqlite::Row<'_>) -> rusqlite::Result<ThreadMoveRecord> {
    let from_kind: Option<String> = r.get(4)?;
    let to_kind: Option<String> = r.get(9)?;
    Ok(ThreadMoveRecord {
        id: r.get(0)?,
        turn: r.get::<_, i64>(1)? as u64,
        from_instance: r.get(2)?,
        from_harness_name: r.get(3)?,
        from_kind: from_kind.as_deref().and_then(HarnessKind::from_word),
        from_accent: r.get(5)?,
        from_model: r.get(6)?,
        to_instance: r.get(7)?,
        to_harness_name: r.get(8)?,
        to_kind: to_kind.as_deref().and_then(HarnessKind::from_word),
        to_accent: r.get(10)?,
        to_model: r.get(11)?,
        mode_changed_to: r.get(12)?,
        continued_session: r.get::<_, i64>(13)? != 0,
        failed: r.get::<_, i64>(14)? != 0,
        error: r.get(15)?,
        created_at: r.get(16)?,
    })
}

/// Where a place in an answer falls in the answer as kept, with its images
/// taken out: as far in as what came before the place comes to once kept.
/// An act read from a harness's history is placed in the answer as the
/// harness told it, and shows by its place in the answer Lever keeps.
fn place_in_kept(answer: &str, kept: &str, at: u64) -> u64 {
    let mut at = usize::try_from(at).unwrap_or(usize::MAX).min(answer.len());
    while !answer.is_char_boundary(at) {
        at -= 1;
    }
    if answer.len() == kept.len() {
        return at as u64;
    }
    let mut place = super::strip_base64_png_payloads(&answer[..at]).len().min(kept.len());
    while !kept.is_char_boundary(place) {
        place -= 1;
    }
    place as u64
}

pub(in crate::store::threads) const DELEGATE_THREADS: &str = "WITH delegates AS (
    SELECT child_thread,parent_thread,parent_turn,group_id,task_id,limited_to,instance,model,effort,cwd,folder_id,access,1 AS independent,
           discussion_profile,can_delegate,fleet
      FROM promotions
    UNION ALL
    SELECT t.child_thread,g.parent_thread,g.parent_turn,t.group_id,t.id,t.limited_to,t.instance,t.model,t.effort,t.cwd,g.folder_id,t.access,0,
           EXISTS(SELECT 1 FROM task_discussions d WHERE d.group_id=g.id),t.can_delegate,
           (SELECT summary FROM fleet_inbox WHERE task=t.id)
      FROM tasks t JOIN task_groups g ON g.id=t.group_id
     WHERE t.child_thread IS NOT NULL AND t.child_thread NOT IN (SELECT child_thread FROM promotions)
       AND NOT EXISTS (SELECT 1 FROM tasks later WHERE later.child_thread=t.child_thread AND later.child_turn>t.child_turn)
)";

pub(super) const UNSETTLED_ASSIGNMENT_WORK: &str = "EXISTS (
    SELECT 1 FROM (
        SELECT turn_number FROM subagents WHERE thread_id=t.child_thread
          AND turn_number>=t.child_turn AND state IN ('working','interrupted')
        UNION ALL
        SELECT turn_number FROM requests WHERE thread_id=t.child_thread
          AND turn_number>=t.child_turn AND state='waiting'
        UNION ALL
        SELECT turn_number FROM turns WHERE thread_id=t.child_thread
          AND turn_number>t.child_turn AND origin='harness' AND state IN ('working','interrupted')
    ) related WHERE NOT EXISTS (
        SELECT 1 FROM turns later WHERE later.thread_id=t.child_thread
          AND later.turn_number>t.child_turn AND later.turn_number<=related.turn_number
          AND later.origin IS NOT 'harness'
    )
)";

const AT_WORK: &str = "NOT EXISTS (SELECT 1 FROM promotions WHERE child_thread=t.child_thread)
    AND t.id NOT IN (SELECT task FROM fleet_outbox WHERE summary->>'$.independent')
    AND (t.ended_at IS NULL
      OR EXISTS (SELECT 1 FROM turns c WHERE c.thread_id=t.child_thread AND c.state='working')
      OR EXISTS (SELECT 1 FROM queued q WHERE q.thread_id=t.child_thread
          AND q.state IN ('queued','steering','confirming')))";

const ACCESS_THREADS: &str = "WITH saved AS (
    SELECT t.id,t.baseline_instance,t.mode,t.baseline,t.cwd AS folder
    FROM threads t LEFT JOIN project_copies c ON c.id=coalesce(t.copy_id,CASE WHEN instr(t.cwd,'/copies/c-') THEN
        (SELECT id FROM project_copies WHERE json_extract(setup,'$')='removed'
         AND (t.cwd=details->>'$.working.path' OR instr(t.cwd,(details->>'$.working.path')||'/')=1)) END)
    WHERE t.baseline IS NOT NULL AND json_extract(c.setup,'$') IS NOT 'removed'
      AND t.baseline_instance IN (SELECT value FROM json_each(?1)))";

const THREAD_ROOT: &str = "WITH RECURSIVE roots(id,turn) AS (VALUES (?1,?2)),";

pub(super) const ATTACHED_BRANCH: &str = "turn_groups(id) AS (
    SELECT g.id FROM roots r JOIN task_groups g ON g.parent_thread=r.id
     WHERE r.turn IS NOT NULL AND (g.parent_turn=r.turn OR g.within_task IN (
         SELECT id FROM tasks WHERE child_thread=r.id AND ended_at IS NULL AND child_turn<=r.turn))
    UNION
    SELECT g.id FROM turn_groups a CROSS JOIN tasks t ON t.group_id=a.id
      CROSS JOIN task_groups g ON g.within_task=t.id
     WHERE NOT EXISTS (SELECT 1 FROM promotions WHERE child_thread=t.child_thread)
), turn_tasks(id) AS (
    SELECT t.id FROM turn_groups g JOIN tasks t ON t.group_id=g.id
     WHERE (t.ended_at IS NULL OR t.id IN (SELECT id FROM assignment_inputs_to_stop WHERE whole_thread))
       AND NOT EXISTS (SELECT 1 FROM promotions WHERE child_thread=t.child_thread)
    UNION
    SELECT p.id FROM turn_tasks w CROSS JOIN tasks t ON t.id=w.id
      CROSS JOIN task_groups g ON g.id=t.group_id CROSS JOIN tasks p ON p.id=g.within_task
     WHERE p.group_id IN (SELECT id FROM turn_groups)
       AND p.child_turn=(SELECT turn_number FROM thread_activity WHERE thread_id=p.child_thread)
), branch(child) AS (
    SELECT s.child FROM roots r JOIN thread_sides s ON s.parent=r.id
     WHERE NOT s.independent AND (r.turn IS NULL OR r.turn=(SELECT turn_number FROM thread_activity WHERE thread_id=r.id))
    UNION
    SELECT t.child_thread FROM roots r JOIN task_groups g ON g.parent_thread=r.id
      JOIN tasks t ON t.group_id=g.id
     WHERE r.turn IS NULL AND t.child_thread IS NOT NULL
       AND t.child_thread NOT IN (SELECT child_thread FROM promotions)
    UNION
    SELECT t.child_thread FROM turn_tasks w JOIN tasks t ON t.id=w.id WHERE t.child_thread IS NOT NULL
    UNION
    SELECT s.child FROM branch b JOIN thread_sides s ON s.parent=b.child WHERE NOT s.independent
    UNION
    SELECT t.child_thread FROM branch b JOIN task_groups g ON g.parent_thread=b.child
      JOIN tasks t ON t.group_id=g.id
     WHERE t.child_thread IS NOT NULL AND t.child_thread NOT IN (SELECT child_thread FROM promotions)
)";

fn thread_stop_groups() -> String {
    format!(
        "{THREAD_ROOT} {ATTACHED_BRANCH}
         SELECT id FROM task_groups WHERE ?1 IS NULL OR parent_thread IN (SELECT child FROM branch)
            OR parent_thread=?1 AND ?2 IS NULL OR id IN (SELECT id FROM turn_groups)"
    )
}

const TASK_COLUMNS: &str = "g.id,g.parent_turn,t.id,t.position,t.state,t.instance,t.model,t.effort,
                    t.child_thread,t.child_turn,COALESCE(
                        (SELECT c.created_at FROM turns a JOIN turns c ON c.thread_id=a.thread_id
                           AND c.turn_number=COALESCE(a.continues,a.turn_number)
                         WHERE a.thread_id=t.child_thread AND a.turn_number=t.child_turn
                           AND c.assignment_start IN ('resume','send-again')), t.created_at),
                    t.ended_at,
                    CASE WHEN t.state='refused' OR t.state='failed' AND t.child_thread IS NULL THEN substr(t.error,1,512)
                         WHEN t.state='failed' THEN (SELECT substr(ct.error,1,512) FROM turns ct
                               WHERE ct.thread_id=t.child_thread AND ct.turn_number=t.child_turn AND ct.state='failed')
                    END,g.purpose,t.purpose,t.limited_to,
                    EXISTS (SELECT 1 FROM promotions p WHERE p.child_thread=t.child_thread),
                    CASE WHEN t.state IN ('starting','working') AND t.child_thread IS NOT NULL THEN COALESCE(
                        (SELECT a.title FROM acts a WHERE a.thread_id=t.child_thread AND a.turn_number=t.child_turn AND a.state='working' ORDER BY a.seq DESC LIMIT 1),
                        (SELECT text FROM (
                            SELECT a.title AS text, a.seq AS seq FROM acts a WHERE a.thread_id=t.child_thread AND a.turn_number=t.child_turn
                            UNION ALL
                            SELECT substr(th.body,1,256) AS text, th.seq AS seq FROM live_thoughts th WHERE th.thread_id=t.child_thread AND th.turn_number=t.child_turn
                        ) ORDER BY seq DESC LIMIT 1)
                    ) WHEN t.ended_at IS NOT NULL THEN (
                        SELECT COALESCE(nullif(substr(p.answer,1,512),''), p.act_title)
                        FROM interrupted_progress p WHERE p.task=t.id
                    ) END,
                    CASE WHEN t.state IN ('done','interrupted') AND t.child_thread IS NOT NULL THEN
                        (SELECT substr(ct.answer,1,512) FROM turns ct
                         WHERE ct.thread_id=t.child_thread AND ct.turn_number=t.child_turn AND ct.state='done')
                      ELSE (SELECT substr(answer,1,512) FROM fleet_outbox WHERE task=t.id)
                    END,
                    t.at,t.seq,g.stopped,g.delivery,g.recovery_version,g.report,
                    (SELECT a.arrival FROM task_arrivals a WHERE a.task=t.id) AS arrival,
                    (SELECT a.turn FROM task_arrivals a WHERE a.task=t.id) AS arrival_turn,
                    (SELECT a.only_read FROM task_arrivals a WHERE a.task=t.id) AS only_read,
                    (SELECT a.turn_interrupted FROM task_arrivals a WHERE a.task=t.id) AS arrival_interrupted,
                    CASE WHEN t.progress_turn IS NOT NULL THEN
                        (SELECT nullif(p.turn_number,t.child_turn) FROM interrupted_progress p WHERE p.task=t.id)
                    END AS progress_turn,
                    (SELECT d.prompt_may_have_been_sent FROM task_dispatch d WHERE d.task=t.id)
                        AS prompt_may_have_been_sent,
                    t.ended_at IS NULL AND t.decided AS resumed,
                    EXISTS (SELECT 1 FROM resumable_tasks r WHERE r.task=t.id) AS eligible_for_recovery,
                    CASE WHEN t.position=0 THEN (
                        SELECT json_object('revision',d.revision,'limited',json(CASE WHEN d.limited THEN 'true' ELSE 'false' END),
                            'messages',(SELECT json_group_array(json(m.entry) ORDER BY m.number)
                                        FROM task_messages m WHERE m.group_id=d.group_id))
                        FROM task_discussions d WHERE d.group_id=g.id
                    ) END AS discussion,
                    EXISTS (SELECT 1 FROM tasks_asking a WHERE a.task=t.id) AS waiting_for_person,
                    CASE WHEN EXISTS (SELECT 1 FROM task_groups o WHERE o.within_task=t.id)
                           OR EXISTS (SELECT 1 FROM fleet_stop_branches p WHERE p.assignment=t.id) THEN (
                        WITH RECURSIVE below(id) AS (
                            SELECT t.id
                            UNION
                            SELECT b.id FROM below w CROSS JOIN task_groups o ON o.within_task=w.id CROSS JOIN tasks b ON b.group_id=o.id
                            WHERE NOT EXISTS (SELECT 1 FROM promotions WHERE child_thread=b.child_thread)
                              AND NOT EXISTS (SELECT 1 FROM fleet_outbox f WHERE f.task=b.id AND f.summary->>'$.independent')
                        ), members(id) AS (
                            SELECT id FROM below WHERE id<>t.id
                            UNION
                            SELECT p.member FROM fleet_stop_branches p WHERE p.assignment=t.id
                        ), paired_stops AS (
                            SELECT o.parent_thread,b.ended_at,f.summary->>'$.state' AS state
                              FROM members w CROSS JOIN fleet_outbox f ON f.task=w.id
                              CROSS JOIN tasks b ON b.id=w.id CROSS JOIN task_groups o ON o.id=b.group_id
                             WHERE NOT (f.summary->>'$.independent')
                               AND (b.stop_scope IS NOT NULL OR f.summary->>'$.state'='stopping'
                                 OR (EXISTS (SELECT 1 FROM stopped_assignments WHERE id=t.id)
                                     OR EXISTS (SELECT 1 FROM fleet_stop_branches p WHERE p.assignment=t.id AND p.member=b.id))
                                    AND f.summary->>'$.state'='outcome-unknown')
                        )
                        SELECT json_object(
                            'pending_stops',(SELECT json_group_array(DISTINCT parent_thread ORDER BY parent_thread)
                                               FROM paired_stops WHERE ended_at IS NULL),
                            'stop_revision',(SELECT count(*) FROM fleet_stop_branches p WHERE p.assignment=t.id),
                            'stop_unconfirmed',EXISTS (SELECT 1 FROM paired_stops WHERE state='outcome-unknown')
                               OR EXISTS (SELECT 1 FROM fleet_stop_branches p WHERE p.assignment=t.id
                                   AND (p.lost='stop-unconfirmed' OR p.lost='closed' AND
                                       EXISTS (SELECT 1 FROM stopped_assignments WHERE id=t.id))),
                            'working',(SELECT count(*) FROM below w CROSS JOIN tasks b ON b.id=w.id
                                       WHERE t.ended_at IS NULL AND b.id<>t.id AND b.state='working'),
                            'starting',(SELECT count(*) FROM below w CROSS JOIN tasks b ON b.id=w.id
                                        WHERE t.ended_at IS NULL AND b.id<>t.id AND b.state='starting'),
                            'awaited',EXISTS (SELECT 1 FROM tasks_waiting_for_delegates a WHERE a.task=t.id),
                            'project_limit',(SELECT a.project_limit FROM answer_waits a WHERE a.task=t.id),
                            'waiting',EXISTS (SELECT 1 FROM below w CROSS JOIN task_groups o ON o.within_task=w.id
                                           CROSS JOIN tasks b ON b.group_id=o.id CROSS JOIN task_arrivals a ON a.task=b.id
                                         WHERE o.delivery='held' AND a.arrival='on-hold' AND b.read_turn IS NULL
                                           AND b.state<>'refused')
                                   OR EXISTS (SELECT 1 FROM below w CROSS JOIN start_needs n ON n.task=w.id
                                         WHERE w.id<>t.id)
                                   OR EXISTS (SELECT 1 FROM below w CROSS JOIN tasks_asking a ON a.task=w.id
                                         WHERE w.id<>t.id))
                    ) END AS below,
                    CASE WHEN t.state='failed' THEN EXISTS (
                        SELECT 1 FROM turns ct WHERE ct.thread_id=t.child_thread AND ct.turn_number=t.child_turn
                          AND ct.started_from IS NOT NULL
                    ) END AS checked_folder,
                    CASE WHEN t.limited_to='parent' THEN (
                        SELECT json_group_array(json(o.entry)) FROM (
                            SELECT json_object('thread',p.thread_id,
                                'title',CASE WHEN p.thread_id<>g.parent_thread THEN coalesce(
                                    (SELECT nullif(trim(h.title),'') FROM threads h WHERE h.id=p.thread_id),'another thread') END,
                                'evidence',w.evidence,'files',json_group_array(DISTINCT w.path),
                                'count',count(DISTINCT w.path)) AS entry
                            FROM work_overlaps w JOIN turns p ON p.id=w.turn_id
                            WHERE w.task=t.id AND (w.evidence<>'expected' OR t.ended_at IS NULL AND p.state='working')
                            GROUP BY p.thread_id,w.evidence) o)
                    END AS overlaps,t.cwd AS work_folder,
                    t.starts,t.start_failure,t.last_start_failed,
                    t.state IN ('failed','stopped','interrupted') AND EXISTS (
                        SELECT 1 FROM turns c WHERE c.thread_id=t.child_thread AND c.turn_number=t.child_turn
                          AND c.assignment_start='initial' AND c.started_from IS NULL) AS never_sent,
                    CASE WHEN t.state='failed' THEN (SELECT ct.failure FROM turns ct
                        WHERE ct.thread_id=t.child_thread AND ct.turn_number=t.child_turn AND ct.state='failed')
                    END AS turn_failure,
                    EXISTS (SELECT 1 FROM turns ct WHERE ct.thread_id=t.child_thread AND ct.turn_number=t.child_turn
                        AND ct.error_is_ours) AS error_is_ours,
                    coalesce((SELECT c.mode FROM threads c WHERE c.id=t.child_thread),t.access) AS mode,
                    t.why,
                    CASE WHEN EXISTS (SELECT 1 FROM waiting_tasks w WHERE w.task=t.id) THEN (
                        SELECT json_group_array(json_object('task',p.id,'position',p.position,'purpose',p.purpose,
                            'state',p.state) ORDER BY p.position)
                        FROM task_prerequisites d JOIN tasks p ON p.id=d.prerequisite WHERE d.task=t.id)
                    END AS waited_for,
                    CASE WHEN t.state='starting' THEN
                        (SELECT n.need FROM start_needs n WHERE n.task=t.id)
                    END AS needs,t.copy,
                    EXISTS (SELECT 1 FROM preparing_task_copies c WHERE c.task=t.id) AS preparing_copy,
                    (SELECT CAST(value AS INTEGER) FROM meta WHERE key='task_queue:'||t.id) AS project_limit,
                    coalesce((SELECT summary FROM fleet_outbox WHERE task=t.id),
                             (SELECT summary FROM fleet_inbox WHERE task=t.id)) AS fleet,
                    t.stop_scope IS NOT NULL AS stopping,t.used_goal_notes,g.report_only_stop,t.system_copy,
                    CASE WHEN g.report_only_stop THEN EXISTS (
                        SELECT 1 FROM suppressed_groups_to_stop s WHERE s.id=g.id AND s.by_person
                    ) ELSE 0 END AS group_work_pending,
                    CASE WHEN t.ended_at IS NOT NULL THEN t.state END AS copy_end,
                    (SELECT value FROM meta WHERE key='task_role:'||t.id) AS task_role,
                    (SELECT CAST(value AS INTEGER) FROM meta WHERE key='pause_revision:'||g.id) AS pause_revision,
                    (SELECT inherited FROM paused_groups WHERE id=g.id) AS inherited_pause,
                    EXISTS (SELECT 1 FROM fleet_outbox f WHERE f.task=t.id AND f.contact>0) AS external_work,
                    EXISTS (SELECT 1 FROM assignment_inputs WHERE task=t.id AND asking) AS desktop_ask,
                    EXISTS (SELECT 1 FROM assignment_inputs WHERE task=t.id AND running) AS desktop_running,
                    EXISTS (SELECT 1 FROM live_assignment_inputs WHERE task=t.id) AS input_work,
                    EXISTS (SELECT 1 FROM acts a JOIN turns c ON c.thread_id=a.thread_id AND c.turn_number=a.turn_number
                        WHERE a.thread_id=t.child_thread AND a.turn_number>=t.child_turn
                            AND (t.ended_at IS NULL OR c.id IN (SELECT turn FROM task_input_turns WHERE task=t.id))
                            AND (a.state='background' OR c.state='working' AND a.state='working')
                            AND NOT EXISTS (SELECT 1 FROM pending_requests q WHERE q.thread_id=t.child_thread AND q.act_id=a.id)
                        UNION ALL
                        SELECT 1 FROM subagents s JOIN subagent_acts a ON a.subagent_id=s.id
                        WHERE s.thread_id=t.child_thread AND s.turn_number>=t.child_turn
                            AND (t.ended_at IS NULL OR EXISTS (SELECT 1 FROM assignment_inputs i
                                 WHERE i.task=t.id AND i.turn_number=s.turn_number))
                            AND (a.state='background' OR s.state='working' AND a.state='working')
                            AND NOT EXISTS (SELECT 1 FROM pending_requests q WHERE q.thread_id=t.child_thread AND q.act_id=a.id)
                    ) AS finishing,
                    EXISTS (SELECT 1 FROM turns c WHERE c.thread_id=t.child_thread AND c.turn_number>=t.child_turn
                            AND (t.ended_at IS NULL OR c.id IN (SELECT turn FROM task_input_turns WHERE task=t.id))
                            AND c.state='working' AND (c.prompted OR c.started_from IS NOT NULL OR c.origin='harness')
                            AND NOT EXISTS (SELECT 1 FROM waiting_decisions q WHERE q.blocking AND q.thread_id=c.thread_id
                                AND q.turn_number=c.turn_number AND q.subagent_id IS NULL))
                        OR EXISTS (SELECT 1 FROM subagents s WHERE s.thread_id=t.child_thread
                            AND s.turn_number>=t.child_turn AND s.state='working'
                            AND (t.ended_at IS NULL OR EXISTS (SELECT 1 FROM assignment_inputs i
                                 WHERE i.task=t.id AND i.turn_number=s.turn_number))
                            AND NOT EXISTS (SELECT 1 FROM waiting_decisions q WHERE q.blocking AND q.thread_id=s.thread_id
                                AND q.subagent_id=s.id)) AS in_flight";

pub(in crate::store::threads) const CHILD_MODE: &str =
    "coalesce((SELECT mode FROM main.threads WHERE id=child_thread),'') AS child_mode";

const TASK_HISTORY_GROUPS: i64 = 16;
const MAX_TASK_PREVIEW_CHARS: usize = 160;

fn first_line_preview(raw: Option<String>) -> Option<String> {
    let raw = raw?;
    let line = raw.lines().find(|line| !line.trim().is_empty())?;
    single_line_preview(Some(line.to_string()))
}

fn single_line_preview(raw: Option<String>) -> Option<String> {
    let raw = raw?;
    let mut out = String::new();
    let mut chars = 0usize;
    let mut truncated = false;
    for word in raw.split_whitespace() {
        let mut word_has_visible = false;
        for ch in word.chars() {
            if ch.is_control() {
                continue;
            }
            if !word_has_visible && !out.is_empty() {
                if chars + 1 >= MAX_TASK_PREVIEW_CHARS {
                    truncated = true;
                    break;
                }
                out.push(' ');
                chars += 1;
            }
            if chars >= MAX_TASK_PREVIEW_CHARS {
                truncated = true;
                break;
            }
            out.push(ch);
            chars += 1;
            word_has_visible = true;
        }
        if truncated {
            break;
        }
    }
    if out.is_empty() {
        return None;
    }
    if truncated {
        out.push('…');
    }
    Some(out)
}

fn task_system_copy(row: &rusqlite::Row<'_>) -> rusqlite::Result<Option<Box<crowbar_protocol::lever::TaskSystemCopy>>> {
    use crowbar_protocol::lever::SystemCopyState as State;
    let Some(saved) = row.get::<_, Option<String>>("system_copy")? else {
        return Ok(None);
    };
    let mut copy: crowbar_protocol::lever::TaskSystemCopy = from_json(row, "system_copy", &saved)?;
    let end = row.get::<_, Option<String>>("copy_end")?.map(TaskState::from);
    copy.ended = end.is_some();
    let stopped = match copy.state {
        State::Preparing => end == Some(TaskState::Stopped),
        State::Running | State::Comparing | State::Selecting | State::Asking | State::Checking => copy.ended,
        _ => false,
    };
    if stopped {
        copy.state = State::Stopped;
        copy.pending_record = None;
    }
    Ok(Some(Box::new(copy)))
}

fn task_summary(r: &rusqlite::Row<'_>) -> rusqlite::Result<TaskSummary> {
    let mut fleet: Option<Box<crowbar_protocol::lever::FleetTaskView>> = r
        .get::<_, Option<String>>("fleet")?
        .map(|data| from_json(r, "fleet", &data))
        .transpose()?;
    let independent = r.get::<_, bool>(17)?
        || matches!(
            fleet.as_deref(),
            Some(crowbar_protocol::lever::FleetTaskView::Outgoing { independent: true, .. })
        );
    let ended: Option<i64> = r.get(12)?;
    let arrival: Arrival = r.get("arrival")?;
    let child = match r.get::<_, Option<String>>(9)? {
        Some(thread) => Some(TaskChild {
            thread,
            turn: r.get::<_, i64>(10)? as u64,
        }),
        None => None,
    };
    let state = TaskState::from(r.get::<_, String>(5)?);
    let below = branches::below(r)?;
    let return_pending = arrival == Arrival::Next || arrival == Arrival::Later && ended.is_none() && independent;
    let recovery = recovery::summary(r, independent, arrival)?;
    let retry = retries::summary(r, ended.is_none())?;
    let maybe_sent: Option<bool> = r.get("prompt_may_have_been_sent")?;
    let after: Vec<TaskPrerequisite> = r
        .get::<_, Option<String>>("waited_for")?
        .map_or(Ok(Vec::new()), |saved| from_json(r, "waited_for", &saved))?;
    let project_limit: Option<u8> = r.get("project_limit")?;
    let error = match state {
        TaskState::Refused => r.get(13)?,
        TaskState::Failed if !after.is_empty() || project_limit.is_some() || fleet.is_some() && child.is_none() => {
            r.get(13)?
        }
        TaskState::Failed if child.is_some() => {
            let reason: Option<String> = r.get(13)?;
            let failure = r
                .get::<_, Option<String>>("turn_failure")?
                .and_then(|failure| serde_json::from_str(&failure).ok());
            let last_start_failed: bool = r.get("last_start_failed")?;
            let explanation = crate::harness::task_failure::explanation(
                reason.as_deref(),
                r.get("error_is_ours")?,
                failure.as_ref(),
                retry
                    .as_ref()
                    .filter(|retry| last_start_failed && retry.attempt >= retry.limit),
                r.get("checked_folder")?,
                r.get("never_sent")?,
            );
            Some(explanation.into_owned())
        }
        TaskState::Interrupted if child.is_some() && maybe_sent == Some(false) => {
            Some("The task was interrupted before its prompt was sent. No work had started for this assignment.".into())
        }
        TaskState::Interrupted if child.is_some() => {
            Some("The task was interrupted. Check the child thread for saved work before continuing.".into())
        }
        _ => None,
    };
    let mut copy: Option<Box<TaskCopy>> = r
        .get::<_, Option<String>>("copy")?
        .map(|saved| from_json(r, "copy", &saved))
        .transpose()?;
    if let Some(copy) = &mut copy {
        copy.preparing = r.get("preparing_copy")?;
    }
    let folder = match copy.as_ref().and_then(|copy| copy.made.as_ref()) {
        Some(made) => made.copy_path.clone(),
        None => r.get("work_folder")?,
    };
    let waiting = r.get::<_, bool>("waiting_for_person")? || ended.is_none() && below.waiting();
    let stopping = ended.is_none() && r.get::<_, bool>("stopping")?;
    let mut group_stopped = r.get::<_, bool>("stopped")?;
    if let Some(crowbar_protocol::lever::FleetTaskView::Outgoing { state, independent, .. }) = fleet.as_deref_mut() {
        use crowbar_protocol::lever::FleetTaskState;
        group_stopped |= r.get::<_, String>("delivery")? == "suppressed" && !r.get::<_, bool>("report_only_stop")?;
        if stopping && !*independent {
            *state = FleetTaskState::Stopping;
        }
    }
    let used_goal_notes: bool = r.get("used_goal_notes")?;
    let mut role: Option<Box<crowbar_protocol::lever::TaskRole>> = r
        .get::<_, Option<String>>("task_role")?
        .map(|data| from_json(r, "task_role", &data))
        .transpose()?;
    if let Some(role) = &mut role {
        role.supplied = match state {
            TaskState::Done => Some(true),
            TaskState::Starting | TaskState::Refused => Some(false),
            _ if maybe_sent == Some(false) || r.get::<_, bool>("never_sent")? => Some(false),
            _ => None,
        };
    }
    Ok(TaskSummary {
        role,
        fleet,
        system_copy: task_system_copy(r)?,
        access: limited_to(r)?,
        mode: r.get("mode")?,
        why: r.get("why")?,
        copy,
        changes: None,
        discussion: r
            .get::<_, Option<String>>("discussion")?
            .map(|data| from_json(r, "discussion", &data))
            .transpose()?,
        recovery,
        retry,
        waiting,
        delegates: below.delegates(),
        independent,
        group: r.get(1)?,
        turn: r.get::<_, i64>(2)? as u64,
        id: r.get(3)?,
        position: r.get::<_, i64>(4)? as u64,
        state,
        instance: r.get(6)?,
        model: r.get(7)?,
        effort: Some(r.get(8)?),
        child,
        started: r.get(11)?,
        ended,
        error,
        group_purpose: r.get(14)?,
        purpose: r.get(15)?,
        activity: if used_goal_notes {
            None
        } else {
            first_line_preview(r.get(18)?)
        },
        progress_turn: r.get::<_, Option<i64>>("progress_turn")?.map(|turn| turn as u64),
        prompt_may_have_been_sent: maybe_sent,
        excerpt: if used_goal_notes {
            None
        } else {
            single_line_preview(r.get(19)?)
        },
        at: Some(r.get::<_, i64>(20)? as u64),
        seq: Some(r.get::<_, i64>(21)? as u64),
        group_stopped,
        group_work_pending: r.get("group_work_pending")?,
        stopping,
        pause: pause::summary(
            r,
            !independent && (ended.is_none() || r.get("input_work")?),
            r.get("waiting_for_person")?,
        )?,
        return_pending,
        report: r.get::<_, String>("report")?.into(),
        overlaps: overlaps(r.get("overlaps")?, &folder).map_err(|error| {
            let column = r.as_ref().column_index("overlaps").unwrap_or_default();
            rusqlite::Error::FromSqlConversionFailure(column, rusqlite::types::Type::Text, Box::new(error))
        })?,
        after,
        project_limit,
        needs: r.get::<_, Option<String>>("needs")?.map(Into::into),
    })
}

fn from_json<T: serde::de::DeserializeOwned>(row: &rusqlite::Row<'_>, name: &str, text: &str) -> rusqlite::Result<T> {
    serde_json::from_str(text).map_err(|error| {
        let column = row.as_ref().column_index(name).unwrap_or_default();
        rusqlite::Error::FromSqlConversionFailure(column, rusqlite::types::Type::Text, Box::new(error))
    })
}

fn limited_to(row: &rusqlite::Row<'_>) -> rusqlite::Result<DelegateAccess> {
    DelegateAccess::parse(&row.get::<_, String>("limited_to")?).ok_or_else(|| {
        rusqlite::Error::FromSqlConversionFailure(
            row.as_ref().column_index("limited_to").unwrap_or_default(),
            rusqlite::types::Type::Text,
            "The saved access is unknown.".into(),
        )
    })
}

fn task_parent(row: &rusqlite::Row<'_>) -> rusqlite::Result<TaskParent> {
    Ok(TaskParent {
        system_copy: task_system_copy(row)?,
        fleet: row
            .get::<_, Option<String>>("fleet")?
            .map(|data| from_json(row, "fleet", &data))
            .transpose()?,
        access: limited_to(row)?,
        mode: row.get("child_mode")?,
        thread: row.get("parent_thread")?,
        turn: row.get::<_, i64>("parent_turn")? as u64,
        group: row.get("group_id")?,
        task: row.get("task_id")?,
        independent: row.get("independent")?,
        activity: None,
    })
}

enum ActOwner<'a> {
    Turn(i64),
    Subagent(&'a str),
}

impl Store {
    pub(crate) fn waited_turn(&self, thread: &str, turn: Option<u64>) -> rusqlite::Result<WaitedTurn> {
        self.conn
            .prepare_cached(
                "SELECT substr(t.title,1,256), a.turn_number, a.state, substr(a.reply,1,512)
               FROM threads t LEFT JOIN live_turns a ON a.thread_id=t.id
                AND a.turn_number=COALESCE(?2,(SELECT turn_number FROM thread_activity WHERE thread_id=t.id))
              WHERE t.id=?1 AND (?2 IS NULL OR a.turn_number=?2)",
            )?
            .query_row(params![thread, turn.map(|n| n as i64)], |row| {
                Ok(WaitedTurn {
                    title: row.get(0)?,
                    turn: row.get::<_, Option<i64>>(1)?.map(|n| n as u64),
                    state: row
                        .get::<_, Option<String>>(2)?
                        .map_or(ThreadState::Idle, ThreadState::from),
                    preview: row.get(3)?,
                })
            })
    }

    fn add_task_details<'a>(&self, tasks: impl IntoIterator<Item = &'a mut TaskSummary>) -> Result<(), String> {
        let mut holds = HashMap::new();
        for task in tasks {
            if let Some(recovery) = task.recovery.as_mut().filter(|r| r.state.held()) {
                recovery.return_hold = match holds.get(&task.group) {
                    Some(reason) => *reason,
                    None => {
                        let reason = self.goal_report_hold(&task.group)?;
                        holds.insert(task.group.clone(), reason);
                        reason
                    }
                };
            }
            self.add_file_changes(task)?;
        }
        Ok(())
    }

    pub(crate) fn with_changes<T>(&self, mut tasks: T) -> Result<T, String>
    where
        for<'a> &'a mut T: IntoIterator<Item = &'a mut (String, TaskSummary)>,
    {
        self.add_task_details((&mut tasks).into_iter().map(|(_, task)| task))?;
        Ok(tasks)
    }

    pub(crate) fn interrupted_system_copies(&self) -> Result<Vec<(String, TaskSummary)>, String> {
        let failed = |e| format!("could not read interrupted system changes: {e}");
        self.conn
            .prepare_cached(&format!(
                "SELECT g.parent_thread,{TASK_COLUMNS} FROM tasks t JOIN task_groups g ON g.id=t.group_id
             WHERE t.system_copy IS NOT NULL AND t.system_copy->>'$.state' IN ('applying','interrupted')"
            ))
            .map_err(failed)?
            .query_map([], |row| Ok((row.get(0)?, task_summary(row)?)))
            .map_err(failed)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(failed)
            .and_then(|tasks| self.with_changes(tasks))
    }

    pub(crate) fn save_system_copy(
        &self,
        child: &str,
        turn: Option<u64>,
        task: Option<&str>,
        copy: &mut crowbar_protocol::lever::TaskSystemCopy,
    ) -> Result<(), String> {
        let before = copy.revision;
        copy.revision = before.checked_add(1).ok_or("Too many changes to this system copy.")?;
        let saved = serde_json::to_string(copy).map_err(|error| error.to_string())?;
        let changed = self
            .conn
            .execute(
                "UPDATE tasks SET system_copy=?3 WHERE (child_thread=?1 AND child_turn=?2 OR id=?5)
             AND system_copy->>'$.owner'=?1 AND ?3->>'$.owner'=?1
             AND (system_copy->>'$.id' IS NULL OR system_copy->>'$.id'=?3->>'$.id')
             AND system_copy->>'$.revision'=?4",
                params![child, turn.map(|turn| turn as i64), saved, before as i64, task],
            )
            .map_err(|error| format!("could not save the system copy: {error}"))?;
        if changed != 1 {
            return Err("The system copy or its owner changed.".into());
        }
        Ok(())
    }

    pub(crate) fn active_task_for_child(&self, child_thread: &str) -> Result<Option<(String, TaskSummary)>, String> {
        self.conn
            .prepare_cached(&format!(
                "SELECT g.parent_thread,{TASK_COLUMNS} FROM task_groups g JOIN tasks t ON g.id=t.group_id \
                 WHERE t.child_thread=?1 AND t.ended_at IS NULL AND t.state IN ('starting','working') \
                 ORDER BY g.seq DESC, t.position DESC LIMIT 1"
            ))
            .and_then(|mut q| q.query_row([child_thread], |row| Ok((row.get::<_, String>(0)?, task_summary(row)?))))
            .optional()
            .map_err(|e| format!("could not read the active child task: {e}"))
    }

    pub(crate) fn delegate_thread(&self, thread: &str) -> Result<Option<DelegateThread>, String> {
        self.conn
            .query_row(
                &format!(
                    "{DELEGATE_THREADS} SELECT *,{CHILD_MODE},
                    (SELECT system_copy FROM tasks WHERE id=delegates.task_id) AS system_copy,
                    (SELECT state FROM tasks WHERE id=delegates.task_id AND ended_at IS NOT NULL) AS copy_end
                 FROM delegates WHERE child_thread=?1"
                ),
                [thread],
                |row| {
                    Ok(DelegateThread {
                        parent: task_parent(row)?,
                        instance: row.get("instance")?,
                        can_delegate: row.get("can_delegate")?,
                    })
                },
            )
            .optional()
            .map_err(|e| format!("could not read the task's parent: {e}"))
    }

    pub(crate) fn task_parent(&self, thread: &str) -> Result<Option<TaskParent>, String> {
        Ok(self.delegate_thread(thread)?.map(|delegate| delegate.parent))
    }

    #[cfg(test)]
    pub(crate) fn promote(&self, thread: &str, task: &str) -> Result<Vec<(String, TaskSummary)>, String> {
        self.promote_in(thread, task, None, &[])
    }

    /// Makes a child independent, in `mode` when it cannot keep its own.
    pub(crate) fn promote_in(
        &self,
        thread: &str,
        task: &str,
        mode: Option<&str>,
        over: &[String],
    ) -> Result<Vec<(String, TaskSummary)>, String> {
        self.all_or_none("make the thread independent", || {
            let changed = self.conn.execute(
                &format!("{DELEGATE_THREADS}
                 INSERT INTO promotions (child_thread,parent_thread,parent_turn,group_id,task_id,limited_to,instance,model,effort,cwd,access,
                                         child_turn,folder_id,discussion_profile,can_delegate,fleet)
                 SELECT r.child_thread,r.parent_thread,r.parent_turn,r.group_id,r.task_id,r.limited_to,r.instance,r.model,r.effort,c.cwd,
                        CASE WHEN r.limited_to='parent' THEN c.mode ELSE r.access END,t.child_turn,{CHILD_FOLDER_ID},r.discussion_profile,r.can_delegate,r.fleet
                 FROM delegates r JOIN threads c ON c.id=r.child_thread JOIN tasks t ON t.id=r.task_id
                 JOIN task_groups g ON g.id=t.group_id
                 WHERE r.child_thread=?1 AND r.task_id=?2 AND r.independent=0 AND c.archived=0 AND t.system_copy IS NULL
                   AND (t.ended_at IS NOT NULL OR t.stop_scope IS NULL)
                   AND c.harness_instance=r.instance AND (c.cwd=r.cwd OR {IN_OWN_COPY})
                   AND (r.limited_to='parent' OR c.model=r.model AND c.effort=r.effort AND c.mode=r.access AND r.access=?3)"),
                params![thread,task,crate::harness::LIMITED_ACCESS.id()],
            ).map_err(|e| format!("could not make the thread independent: {e}"))?;
            if changed == 0 {
                return Ok(Vec::new());
            }
            if let Some(mode) = mode {
                self.conn
                    .execute("UPDATE threads SET mode=?1 WHERE id=?2", params![mode, thread])
                    .and_then(|_| {
                        self.conn.execute(
                            "UPDATE promotions SET access=?1 WHERE child_thread=?2",
                            params![mode, thread],
                        )
                    })
                    .map_err(|e| format!("could not lower the thread's access: {e}"))?;
            }
            self.release_goal_branch(thread)?;
            self.forget_these_waiting_modes(thread, over)?;
            let mut assignments = self.assignments_for_child(thread, false)?;
            assignments.extend(self.release_inherited_pause(thread)?);
            Ok(assignments)
        })
    }

    pub(crate) fn attached_children(&self, parent: &str, turn: Option<u64>) -> Result<Vec<String>, String> {
        let failed = |e| format!("could not read attached children: {e}");
        self.conn
            .prepare(&format!("{THREAD_ROOT} {ATTACHED_BRANCH} SELECT child FROM branch"))
            .map_err(failed)?
            .query_map(params![parent, turn.map(|n| n as i64)], |r| r.get(0))
            .map_err(failed)?
            .collect::<Result<_, _>>()
            .map_err(failed)
    }

    pub(crate) fn cancel_task(&self, child: &TaskChild) -> Result<(), String> {
        let roots = "SELECT g.id FROM task_groups g JOIN tasks t ON t.id=g.within_task
                     WHERE t.child_thread=?1 AND t.child_turn=?2 AND t.ended_at IS NULL
                       AND NOT EXISTS (SELECT 1 FROM promotions WHERE child_thread=t.child_thread)";
        let scope = params![child.thread, child.turn as i64];
        self.save_task_stop(roots, scope, false, || {
            let stopped: Option<(String, String)> = self
                .conn
                .query_row(
                    "UPDATE tasks SET stop_scope=COALESCE(stop_scope,'task')
                     WHERE child_thread=?1 AND child_turn=?2 AND ended_at IS NULL
                       AND child_thread NOT IN (SELECT child_thread FROM promotions) RETURNING group_id,id",
                    params![child.thread, child.turn as i64],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()
                .map_err(|e| format!("could not cancel the assignment: {e}"))?;
            let Some((group, task)) = stopped else {
                return Ok(());
            };
            self.conn
                .execute(
                    "INSERT INTO stopped_group_inputs
                     SELECT thread_id,turn_number,NULL,group_id FROM assigned_desktop_work WHERE task=?1",
                    [&task],
                )
                .and_then(|_| {
                    self.conn.execute(
                        "INSERT OR IGNORE INTO stopped_group_waits
                         SELECT id FROM assignment_waits WHERE task=?1 AND held IS NULL AND due",
                        [&task],
                    )
                })
                .map_err(|e| format!("could not stop the assignment’s questions and reminders: {e}"))?;
            self.stopped_by_parent(&group)?;
            self.stop_work_below(&[task], false)
        })
    }

    pub(crate) fn thread_stop_includes_group(
        &self,
        thread: &str,
        turn: Option<u64>,
        group: &str,
    ) -> Result<bool, String> {
        let assignment = match turn {
            Some(turn) => self.input_assignment(thread, turn)?.filter(|&end| turn <= end),
            None => None,
        };
        let continued = branches::group_tree(
            "SELECT g.id FROM task_groups g JOIN tasks t ON t.id=g.within_task
             WHERE t.child_thread=?1 AND t.child_turn=?4 AND g.parent_turn<=?2",
            true,
        );
        self.conn
            .prepare_cached(&format!(
                "{continued} SELECT 1 WHERE ?3 IN ({}) OR ?3 IN (SELECT id FROM attached)",
                thread_stop_groups()
            ))
            .and_then(|mut query| {
                query.exists(params![
                    thread,
                    turn.map(|n| n as i64),
                    group,
                    assignment.map(|n| n as i64)
                ])
            })
            .map_err(|e| format!("could not check the groups in the thread Stop: {e}"))
    }

    fn stop_deferred_steer(&self, thread: &str, turn: Option<u64>) -> Result<(), String> {
        self.conn
            .execute(
                "DELETE FROM deferred_steers WHERE thread_id=?1 AND (?2 IS NULL OR turn_number=?2)",
                params![thread, turn.map(|n| n as i64)],
            )
            .map(drop)
            .map_err(|e| format!("could not stop the pending message: {e}"))
    }

    pub(crate) fn stop_tasks_and_inputs(
        &self,
        thread: Option<&str>,
        turn: Option<u64>,
        returns_from: Option<u64>,
        input_turns: &[TaskChild],
    ) -> Result<Vec<(String, String)>, String> {
        self.save_task_stop(
            &thread_stop_groups(),
            params![thread, turn.map(|n| n as i64)],
            true,
            || {
                for input in input_turns {
                    self.stop_deferred_steer(&input.thread, Some(input.turn))?;
                    self.conn
                        .execute(
                            "UPDATE tasks SET stop_scope='task'
                             WHERE ended_at IS NOT NULL AND stop_scope IS NULL AND id IN (
                                 SELECT i.task FROM assignment_inputs i JOIN task_groups g ON g.id=i.group_id
                                 WHERE i.thread_id=?1 AND i.turn_number=?2
                                   AND (i.thread_id=?3 OR g.delivery IN ('manual','delivered')))",
                            params![input.thread, input.turn as i64, thread],
                        )
                        .map_err(|e| format!("could not stop the assignment's input: {e}"))?;
                }
                self.mark_tasks_stopped(thread, turn, returns_from)
            },
        )
    }

    fn mark_tasks_stopped(
        &self,
        thread: Option<&str>,
        turn: Option<u64>,
        returns_from: Option<u64>,
    ) -> Result<Vec<(String, String)>, String> {
        let mut reached = thread.map(|parent| self.attached_children(parent, turn)).transpose()?;
        let turn = turn.map(|n| n as i64);
        if let (Some(parent), Some(branch)) = (thread, &mut reached)
            && self
                .conn
                .query_row(
                    "SELECT EXISTS (SELECT 1 FROM tasks WHERE child_thread=?1 AND ended_at IS NULL
                                AND (?2 IS NULL OR child_turn<=?2))",
                    params![parent, turn],
                    |row| row.get::<_, bool>(0),
                )
                .map_err(|e| format!("could not read the open assignment: {e}"))?
        {
            branch.push(parent.to_owned());
        }
        self.conn
            .execute(
                &format!(
                    "{THREAD_ROOT} {ATTACHED_BRANCH}
                 UPDATE tasks SET stop_scope='thread' WHERE
                   (ended_at IS NULL AND (?1 IS NULL OR (child_thread=?1 AND (?2 IS NULL OR child_turn<=?2))
                    OR child_thread IN (SELECT child FROM branch)))
                   OR (state='interrupted' AND child_thread=?1 AND (?2 IS NULL OR child_turn=?2)
                    AND group_id IN (SELECT id FROM task_groups WHERE delivery='held'))"
                ),
                params![thread, turn],
            )
            .map_err(|e| format!("could not record the task Stop: {e}"))?;
        let failed = |e| format!("could not suppress the return: {e}");
        let mut statement = self
            .conn
            .prepare(&format!(
                "{THREAD_ROOT} {ATTACHED_BRANCH}
                 UPDATE task_groups SET delivery='suppressed',
                   report_only_stop=CASE WHEN parent_thread=?1 AND parent_turn<>?2 AND ?3 IS NULL
                       AND (report_only_stop OR delivery<>'suppressed' AND (
                            EXISTS (SELECT 1 FROM tasks t WHERE t.group_id=task_groups.id AND t.child_thread IS NOT NULL)
                            OR id IN (SELECT id FROM paused_groups)
                            OR EXISTS (SELECT 1 FROM meta WHERE key='pause_revision:'||task_groups.id)))
                       AND NOT EXISTS (SELECT 1 FROM tasks t WHERE t.id=task_groups.within_task
                           AND t.child_thread=?1 AND t.ended_at IS NULL AND t.child_turn<=?2)
                     THEN 1 ELSE 0 END
                 WHERE ((delivery IN ('collecting','ready','held') OR report_only_stop
                        OR delivery='suppressed' AND id IN (SELECT id FROM paused_groups))
                   AND (?1 IS NULL OR (parent_thread=?1 AND ?3 IS NULL) OR id IN (SELECT id FROM turn_groups)
                    OR parent_thread IN (SELECT child FROM branch)))
                   OR id IN (SELECT id FROM stopping_groups)
                 RETURNING parent_thread,id,EXISTS (
                     SELECT 1 FROM tasks t JOIN promotions p ON p.child_thread=t.child_thread
                     WHERE t.group_id=task_groups.id AND t.ended_at IS NULL) OR EXISTS (
                     SELECT 1 FROM tasks t JOIN fleet_outbox f ON f.task=t.id
                     WHERE t.group_id=task_groups.id AND t.ended_at IS NULL),within_task"
            ))
            .map_err(failed)?;
        let mut rows = statement
            .query(params![thread, turn, returns_from.map(|n| n as i64)])
            .map_err(failed)?;
        let mut promoted = Vec::new();
        let mut givers = Vec::new();
        while let Some(row) = rows.next().map_err(failed)? {
            if row.get(2).map_err(failed)? {
                promoted.push((row.get(0).map_err(failed)?, row.get(1).map_err(failed)?));
            }
            givers.extend(row.get::<_, Option<String>>(3).map_err(failed)?);
        }
        if reached.as_ref().is_none_or(|threads| !threads.is_empty()) {
            let branches = reached.map(|threads| serde_json::json!(threads).to_string());
            self.record_paired_stops(branches.as_deref())?;
        }
        self.stop_waiting()?;
        self.stop_unanswered(&givers)?;
        Ok(promoted)
    }

    pub(crate) fn is_assigned_turn(&self, thread: &str, turn: u64) -> Result<bool, String> {
        self.conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM tasks WHERE child_thread=?1 AND child_turn=?2 AND ended_at IS NULL)",
                params![thread, turn as i64],
                |r| r.get(0),
            )
            .map_err(|e| format!("could not check the turn's task: {e}"))
    }

    pub(crate) fn finish_task(&self, thread: &str, turn: u64, now: i64) -> Result<TaskEnding, String> {
        self.all_or_none("save the task outcome", || {
            if self.assignment_waits(thread, turn)? {
                return Ok(TaskEnding::Awaits);
            }
            let count = self
                .conn
                .execute(
                    &format!(
                        "UPDATE tasks AS t SET state=CASE
                     WHEN t.stop_scope IS NOT NULL THEN 'stopped'
                     WHEN {UNSETTLED_ASSIGNMENT_WORK} THEN 'interrupted'
                     ELSE c.state END,ended_at=?3
                 FROM turns c
                 WHERE t.child_thread=?1 AND t.child_turn=?2 AND t.ended_at IS NULL
                   AND c.thread_id=t.child_thread AND c.turn_number=t.child_turn
                   AND c.state IN ('done','failed','stopped','interrupted') AND c.ended_at IS NOT NULL"
                    ),
                    params![thread, turn as i64, now],
                )
                .map_err(|e| format!("could not finish the task: {e}"))?;
            if count == 0 {
                if self.is_assigned_turn(thread, turn)? {
                    return Err("The assigned turn has no saved ending.".into());
                }
                return Ok(TaskEnding::NotAssigned);
            }
            let read = || {
                self.child_assignment(thread, Some(turn))?
                    .ok_or("The finished task has no parent.".to_string())
            };
            let mut assignment = read()?;
            let held = if matches!(assignment.1.state, TaskState::Interrupted | TaskState::Stopped) {
                self.hold_results_for(&assignment.1.id)?
            } else {
                Vec::new()
            };
            let ready = self.finish_group(&assignment.0, &assignment.1)?;
            if assignment.1.state == TaskState::Interrupted || ready.is_some() && assignment.1.recovery.is_some() {
                assignment = read()?;
            }
            Ok(TaskEnding::Finished(Box::new(FinishedTask {
                assignment,
                ready,
                held,
            })))
        })
    }

    pub(crate) fn task_for_child(&self, thread: &str) -> Result<Option<(String, TaskSummary)>, String> {
        self.child_assignment(thread, None)
    }

    pub(crate) fn assignments_for_child(
        &self,
        thread: &str,
        input_changed: bool,
    ) -> Result<Vec<(String, TaskSummary)>, String> {
        let failed = |e| format!("could not read the child's assignments: {e}");
        self.conn
            .prepare_cached(&format!(
                "SELECT g.parent_thread,{TASK_COLUMNS}
                 FROM tasks t JOIN task_groups g ON g.id=t.group_id
                 WHERE t.child_thread=?1 AND (NOT ?2 OR t.ended_at IS NULL OR
                   (t.group_id IN (SELECT id FROM paused_groups) AND t.id IN
                      (SELECT task FROM assignment_inputs WHERE thread_id=?1)))
                    OR t.group_id IN (
                        SELECT m.group_id FROM tasks m JOIN suppressed_groups_to_refresh o ON o.id=m.group_id
                        WHERE m.child_thread=?1)
                 ORDER BY t.child_turn,g.seq,t.position"
            ))
            .map_err(failed)?
            .query_map(params![thread, input_changed], |row| {
                Ok((row.get(0)?, task_summary(row)?))
            })
            .map_err(failed)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(failed)
            .and_then(|tasks| self.with_changes(tasks))
    }

    pub(crate) fn child_assignment(
        &self,
        thread: &str,
        turn: Option<u64>,
    ) -> Result<Option<(String, TaskSummary)>, String> {
        self.conn
            .prepare_cached(&format!(
                "SELECT g.parent_thread,{TASK_COLUMNS}
             FROM tasks t JOIN task_groups g ON g.id=t.group_id
             WHERE t.child_thread=?1 AND (?2 IS NULL OR t.child_turn=?2) ORDER BY t.child_turn DESC LIMIT 1"
            ))
            .and_then(|mut q| {
                q.query_row(params![thread, turn.map(|n| n as i64)], |row| {
                    Ok((row.get(0)?, task_summary(row)?))
                })
            })
            .optional()
            .map_err(|e| format!("could not read the child's task: {e}"))
            .and_then(|task| self.with_changes(task))
    }

    pub(crate) fn earlier_tasks(
        &self,
        thread: &str,
        before: u64,
        include_group: Option<&str>,
    ) -> Result<Vec<TaskSummary>, String> {
        let failed = |e| format!("could not read earlier tasks: {e}");
        let mut tasks = self
            .conn
            .prepare(&format!(
                "SELECT g.seq,{TASK_COLUMNS}
                 FROM (SELECT group_id FROM tasks WHERE ended_at IS NULL
                       UNION SELECT ?3 WHERE ?3 IS NOT NULL
                       UNION SELECT id FROM paused_groups
                       UNION SELECT id FROM suppressed_groups_to_stop WHERE by_person AND parent_thread=?1 AND parent_turn<?2
                       UNION SELECT id FROM task_groups WHERE parent_thread=?1 AND delivery='ready'
                       UNION SELECT id FROM (SELECT id FROM task_groups
                         WHERE parent_thread=?1 AND parent_turn<?2 AND delivery='held'
                         ORDER BY parent_turn DESC,seq DESC LIMIT {TASK_HISTORY_GROUPS})) pending
                 CROSS JOIN task_groups g ON g.id=pending.group_id
                 JOIN tasks t ON t.group_id=g.id
                 WHERE g.parent_thread=?1 AND g.parent_turn<?2
                 ORDER BY g.parent_turn,g.seq,t.position"
            ))
            .map_err(failed)?
            .query_map(params![thread, before as i64, include_group], task_summary)
            .map_err(failed)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(failed)?;
        self.add_task_details(&mut tasks)?;
        Ok(tasks)
    }

    fn attach_tasks(&self, thread: &str, first: i64, last: i64, turns: &mut [TurnRecord]) -> Result<(), String> {
        let failed = |e| format!("could not read the turns' tasks: {e}");
        let mut stmt = self
            .conn
            .prepare(&format!(
                "SELECT g.seq,{TASK_COLUMNS} FROM task_groups g JOIN tasks t ON t.group_id=g.id
             WHERE g.parent_thread=?1 AND g.parent_turn BETWEEN ?2 AND ?3
             ORDER BY g.seq,t.position"
            ))
            .map_err(failed)?;
        let rows = stmt
            .query_map(params![thread, first, last], task_summary)
            .map_err(failed)?;
        for row in rows {
            let mut task = row.map_err(failed)?;
            self.add_task_details([&mut task])?;
            if let Ok(index) = turns.binary_search_by_key(&task.turn, |turn| turn.turn) {
                turns[index].tasks.push(task);
            }
        }
        Ok(())
    }

    pub(crate) fn groups_collecting(&self, parent: Option<&str>) -> Result<HashSet<String>, String> {
        let failed = |e| format!("could not check pending tasks: {e}");
        self.conn
            .prepare(
                "SELECT g.id FROM tasks t JOIN task_groups g ON g.id=t.group_id
             WHERE t.ended_at IS NULL AND g.delivery='collecting'
               AND (?1 IS NULL OR g.parent_thread=?1)",
            )
            .map_err(failed)?
            .query_map([parent], |r| r.get(0))
            .map_err(failed)?
            .collect::<Result<_, _>>()
            .map_err(failed)
    }

    pub(crate) fn task_history(&self, thread: &str, before: Option<u64>) -> Result<TaskHistory, String> {
        let parent = self.task_parent(thread)?;
        let failed = |e| format!("could not read task history: {e}");
        let mut stmt = self
            .conn
            .prepare_cached(&format!(
                "SELECT g.seq,{TASK_COLUMNS}
             FROM (SELECT seq,id,parent_thread,parent_turn,purpose,stopped,delivery,report_only_stop,recovery_version,report FROM task_groups
                   WHERE parent_thread=?1 AND seq < ?2
                     AND EXISTS (SELECT 1 FROM tasks WHERE group_id=task_groups.id)
                   ORDER BY seq DESC LIMIT ?3) g
             JOIN tasks t ON t.group_id=g.id
             ORDER BY g.seq DESC,t.position"
            ))
            .map_err(failed)?;
        let mut rows = stmt
            .query(params![
                thread,
                before.and_then(|n| i64::try_from(n).ok()).unwrap_or(i64::MAX),
                TASK_HISTORY_GROUPS + 1
            ])
            .map_err(failed)?;
        let mut page = TaskHistory {
            thread: thread.into(),
            archived: self.is_thread_archived(thread)?,
            parent,
            tasks: vec![],
            parent_activity: None,
            before: None,
        };
        let mut groups = 0;
        let mut last = None;
        while let Some(row) = rows.next().map_err(failed)? {
            let seq = row.get::<_, i64>(0).map_err(failed)? as u64;
            if last != Some(seq) {
                if groups == TASK_HISTORY_GROUPS {
                    page.before = last;
                    break;
                }
                groups += 1;
                last = Some(seq);
            }
            page.tasks.push(task_summary(row).map_err(failed)?);
        }
        self.add_task_details(&mut page.tasks)?;
        Ok(page)
    }

    pub fn thread_meta(&self, thread_id: &str) -> Result<Option<ThreadMeta>, String> {
        struct MetaRow {
            cwd: String,
            harness_instance: String,
            session_instance: Option<String>,
            session_continuation_key: Option<String>,
            harness_name: String,
            harness_session_id: Option<String>,
            model: Option<String>,
            mode: String,
            effort: Option<String>,
            switches: Switches,
            needs_history: bool,
            needs_handoff: bool,
            handoff_kind: Option<String>,
            handoff_from_harness: Option<String>,
            snapshot: SnapshotColumns,
        }
        let row: Option<MetaRow> = self
            .conn
            .query_row(
                "SELECT cwd, harness_instance, session_instance, session_continuation_key, \
                        harness_name, harness_session_id, model, mode, effort, \
                        needs_history, needs_handoff, handoff_kind, handoff_from_harness, \
                        pre_move_harness_name, pre_move_kind, pre_move_accent, \
                        pre_move_model, pre_move_mode, pre_move_effort, pending_mode_tightened, switches \
                 FROM threads WHERE id = ?1",
                params![thread_id],
                |r| {
                    Ok(MetaRow {
                        cwd: r.get(0)?,
                        harness_instance: r.get(1)?,
                        session_instance: r.get(2)?,
                        session_continuation_key: r.get(3)?,
                        harness_name: r.get(4)?,
                        harness_session_id: r.get(5)?,
                        model: r.get(6)?,
                        mode: r.get(7)?,
                        effort: r.get(8)?,
                        switches: read_switches(r, "switches")?,
                        needs_history: r.get(9)?,
                        needs_handoff: r.get(10)?,
                        handoff_kind: r.get(11)?,
                        handoff_from_harness: r.get(12)?,
                        snapshot: SnapshotColumns {
                            harness_name: r.get(13)?,
                            kind: r.get(14)?,
                            accent: r.get(15)?,
                            model: r.get(16)?,
                            mode: r.get(17)?,
                            effort: r.get(18)?,
                            mode_tightened: r.get::<_, i64>(19)? != 0,
                        },
                    })
                },
            )
            .optional()
            .map_err(|e| format!("could not query thread: {e}"))?;
        let Some(row) = row else {
            return Ok(None);
        };
        let (latest_turn, current_turn) = self
            .conn
            .query_row(
                "SELECT latest_turn,turn_number FROM thread_activity WHERE thread_id=?1",
                params![thread_id],
                |r| {
                    Ok((
                        r.get::<_, Option<i64>>(0)?.map(|n| n as u64),
                        r.get::<_, Option<i64>>(1)?.map(|n| n as u64),
                    ))
                },
            )
            .map_err(|e| format!("could not query latest turn: {e}"))?;
        let working_turn: Option<u64> = self
            .conn
            .query_row(
                "SELECT turn_number FROM turns WHERE thread_id = ?1 AND state = 'working' \
                 ORDER BY turn_number DESC LIMIT 1",
                params![thread_id],
                |r| r.get::<_, i64>(0),
            )
            .optional()
            .map_err(|e| format!("could not query working turn: {e}"))?
            .map(|n| n as u64);
        let pending_move = build_pending_move(row.session_instance.as_deref(), &row.harness_instance, row.snapshot);
        Ok(Some(ThreadMeta {
            cwd: row.cwd,
            harness_instance: row.harness_instance,
            session_instance: row.session_instance,
            session_continuation_key: row.session_continuation_key,
            harness_name: row.harness_name,
            harness_session_id: row.harness_session_id,
            model: row.model,
            effort: row.effort,
            switches: row.switches,
            mode: row.mode,
            latest_turn,
            current_turn,
            working_turn,
            needs_history: row.needs_history,
            needs_handoff: row.needs_handoff,
            handoff_kind: HandoffKind::from_column(row.handoff_kind.as_deref()),
            handoff_from_harness: row.handoff_from_harness,
            pending_move,
        }))
    }

    /// Moves a thread to a project folder, clearing its previous harness
    /// session ID (and remembering it as ignored, associated with `thread_id`
    /// so discovery does not re-import it as a second thread and deleting the
    /// thread still asks the harness to delete retired sessions) and marking
    /// whether the next fresh session must be handed the thread's prior turns.
    fn change_project_session(
        &self,
        thread_id: &str,
        new_cwd: &str,
        needs_handoff: bool,
        old_session_id: Option<&str>,
        now: i64,
    ) -> Result<(), String> {
        let (instance_id, continuation_key) = self.thread_session_scope(thread_id)?;
        let (cur_needs, cur_kind, cur_from, needs_history): (bool, Option<String>, Option<String>, bool) = self
            .conn
            .query_row(
                "SELECT needs_handoff, handoff_kind, handoff_from_harness, needs_history FROM threads WHERE id = ?1",
                params![thread_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .map_err(|e| format!("could not read thread handoff state: {e}"))?;
        let needs_handoff = needs_handoff || needs_history;
        let (next_kind, next_from) = if needs_handoff {
            let kind = if cur_needs {
                HandoffKind::from_column(cur_kind.as_deref())
                    .unwrap_or(HandoffKind::Project)
                    .combine(HandoffKind::Project)
            } else {
                HandoffKind::Project
            };
            (Some(kind.as_str()), if cur_needs { cur_from } else { None })
        } else {
            (None, None)
        };
        self.conn
            .execute(
                "UPDATE threads SET cwd = ?1, \
                     harness_session_id = CASE WHEN needs_history THEN harness_session_id END, \
                     access_session_id = NULL, needs_handoff = ?2, \
                     handoff_kind = ?3, handoff_from_harness = ?4, updated_at = ?5 WHERE id = ?6",
                params![new_cwd, needs_handoff, next_kind, next_from, now, thread_id],
            )
            .map_err(|e| format!("could not update thread project folder: {e}"))?;
        if let Some(sid) = old_session_id.filter(|s| !s.is_empty()) {
            self.conn
                    .execute(
                        "INSERT INTO ignored_sessions (harness_instance, harness_session_id, reason, created_at, thread_id, continuation_key) \
                         VALUES (?1, ?2, 'moved', ?3, ?4, ?5) \
                         ON CONFLICT(harness_instance, harness_session_id) DO UPDATE SET \
                             reason = excluded.reason, \
                             thread_id = excluded.thread_id, \
                             continuation_key = COALESCE(excluded.continuation_key, ignored_sessions.continuation_key) \
                         WHERE ignored_sessions.reason <> 'scheduled'",
                        params![instance_id, sid, now, thread_id, continuation_key],
                    )
                    .map_err(|e| format!("could not record moved session: {e}"))?;
            self.forget_quiet_session(&instance_id, sid)?;
        }
        Ok(())
    }

    pub(crate) fn set_session_schedule(
        &self,
        thread: &str,
        session: &str,
        active: bool,
        now: i64,
    ) -> Result<(), String> {
        if !active {
            self.conn.execute(
                "DELETE FROM ignored_sessions WHERE thread_id = ?1 AND harness_session_id = ?2 AND reason = 'scheduled'
                 AND EXISTS (SELECT 1 FROM threads t WHERE t.id = ?1 AND t.harness_session_id = ?2
                   AND COALESCE(t.session_instance, t.harness_instance) = ignored_sessions.harness_instance
                   AND t.session_continuation_key IS ignored_sessions.continuation_key)",
                params![thread, session],
            ).map_err(|e| format!("could not release the scheduled session: {e}"))?;
            return Ok(());
        }
        let saved = self.conn.execute(
            "INSERT INTO ignored_sessions (harness_instance, harness_session_id, reason, created_at, thread_id, continuation_key)
             SELECT COALESCE(session_instance, harness_instance), harness_session_id, 'scheduled', ?3, id, session_continuation_key
             FROM threads WHERE id = ?1 AND harness_session_id = ?2 AND harness_session_id <> ''
             ON CONFLICT(harness_instance, harness_session_id) DO UPDATE SET created_at = excluded.created_at
             WHERE reason = 'scheduled' AND thread_id = excluded.thread_id AND continuation_key IS excluded.continuation_key",
            params![thread, session, now],
        ).map_err(|e| format!("could not record the scheduled session: {e}"))?;
        if saved != 1 {
            return Err("The scheduled session no longer belongs to this thread.".into());
        }
        Ok(())
    }

    pub(crate) fn retire_scheduled_sessions(&self, target: Option<(&str, &str)>) -> Result<(), String> {
        self.all_or_none("retire scheduled sessions", || {
            let mut query = self
                .conn
                .prepare(
                    "SELECT t.id FROM ignored_sessions i JOIN threads t ON t.id = i.thread_id
                 WHERE i.reason = 'scheduled' AND i.harness_session_id = t.harness_session_id
                   AND i.harness_instance = COALESCE(t.session_instance, t.harness_instance)
                   AND i.continuation_key IS t.session_continuation_key
                   AND (?1 IS NULL OR (t.id = ?1 AND t.harness_session_id = ?2))",
                )
                .map_err(|e| format!("could not check scheduled sessions: {e}"))?;
            let (thread, session) = target.unzip();
            let threads = query
                .query_map(params![thread, session], |row| row.get::<_, String>(0))
                .and_then(Iterator::collect::<rusqlite::Result<Vec<_>>>)
                .map_err(|e| format!("could not read scheduled sessions: {e}"))?;
            if threads.is_empty()
                && let Some((id, expected)) = target
                && self
                    .thread_meta(id)?
                    .is_some_and(|meta| meta.harness_session_id.as_deref() == Some(expected))
            {
                return Err("The scheduled session no longer matches its saved owner.".into());
            }
            for id in threads {
                self.retire_reminder_session(&id)?;
                self.mark_handoff_in_transaction(&id, HandoffKind::Harness, None)?;
                let saved = self
                    .conn
                    .execute(
                        "UPDATE threads SET harness_session_id = NULL, access_session_id = NULL WHERE id = ?1",
                        [id],
                    )
                    .map_err(|e| format!("could not retire the scheduled session: {e}"))?;
                if saved != 1 {
                    return Err("Could not retire the scheduled session.".into());
                }
            }
            Ok(())
        })
    }

    pub(crate) fn check_session_resume(
        &self,
        instance: &str,
        key: Option<&str>,
        session: &str,
    ) -> Result<(), ProjectError> {
        let retired: bool = self
            .conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM ignored_sessions WHERE reason = 'scheduled' AND harness_session_id = ?1
             AND (harness_instance = ?2 OR (?3 <> '' AND continuation_key = ?3)))",
                params![session, instance, key],
                |row| row.get(0),
            )
            .map_err(|e| ProjectError::Storage(format!("could not check the session before resuming: {e}")))?;
        if retired {
            return Err(ProjectError::Refused(
                "This session has scheduled jobs that must not start again.",
            ));
        }
        Ok(())
    }

    /// Returns `(harness_instance, harness_session_id)` pairs previously retired
    /// by `thread_id` across all prior instances so deleting the thread asks
    /// each harness to delete those transcripts. Excludes any session currently
    /// owned by a live thread in the same instance or `continuation_key`.
    pub fn retired_sessions_for_thread(&self, thread_id: &str) -> Result<Vec<(String, String)>, String> {
        Ok(self
            .retired_sessions_with_keys_for_thread(thread_id)?
            .into_iter()
            .map(|(inst, sid, _)| (inst, sid))
            .collect())
    }

    /// Returns `(harness_instance, harness_session_id, continuation_key)` tuples
    /// previously retired by `thread_id` across all prior instances, excluding
    /// any session currently owned by a live thread in the same instance or
    /// `continuation_key`.
    pub fn retired_sessions_with_keys_for_thread(
        &self,
        thread_id: &str,
    ) -> Result<Vec<(String, String, Option<String>)>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT i.harness_instance, i.harness_session_id, i.continuation_key \
                 FROM ignored_sessions i \
                 WHERE i.thread_id = ?1 AND i.harness_session_id <> '' \
                   AND NOT EXISTS ( \
                       SELECT 1 FROM threads t \
                       WHERE t.harness_session_id = i.harness_session_id \
                         AND t.harness_session_id IS NOT NULL \
                         AND t.harness_session_id <> '' \
                         AND ( \
                             COALESCE(t.session_instance, t.harness_instance) = i.harness_instance \
                             OR ( \
                                 i.continuation_key IS NOT NULL \
                                 AND i.continuation_key <> '' \
                                 AND t.session_continuation_key = i.continuation_key \
                             ) \
                         ) \
                   ) \
                 ORDER BY i.created_at ASC, i.rowid ASC",
            )
            .map_err(|e| format!("could not prepare retired sessions query: {e}"))?;
        let rows = stmt
            .query_map(params![thread_id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                ))
            })
            .map_err(|e| format!("could not query retired sessions: {e}"))?;
        rows.collect::<Result<_, _>>()
            .map_err(|e| format!("could not read retired sessions: {e}"))
    }

    /// Persists that `session_id` has been deleted on `instance_id` for
    /// `thread_id` so a partial failure on a later session never retries an
    /// already-deleted session.
    pub fn mark_session_deleted_for_instance(
        &self,
        thread_id: &str,
        instance_id: &str,
        session_id: &str,
        continuation_key: Option<&str>,
        now: i64,
    ) -> Result<(), String> {
        if session_id.is_empty() {
            return Ok(());
        }
        self.all_or_none("mark deleted session", || {
            self.conn
                .execute(
                    "UPDATE threads SET harness_session_id = NULL, access_session_id = NULL \
                     WHERE id = ?1 AND harness_session_id = ?2 \
                       AND COALESCE(session_instance, harness_instance) = ?3",
                    params![thread_id, session_id, instance_id],
                )
                .map_err(|e| format!("could not clear deleted session id: {e}"))?;
            self.conn
                .execute(
                    "INSERT INTO ignored_sessions (harness_instance, harness_session_id, reason, created_at, thread_id, continuation_key) \
                     VALUES (?1, ?2, 'deleted', ?3, NULL, ?4) \
                     ON CONFLICT(harness_instance, harness_session_id) DO UPDATE SET \
                         reason = 'deleted', \
                         thread_id = NULL, \
                         continuation_key = COALESCE(excluded.continuation_key, ignored_sessions.continuation_key)",
                    params![instance_id, session_id, now, continuation_key],
                )
                .map_err(|e| format!("could not record deleted session: {e}"))?;
            self.forget_quiet_session(instance_id, session_id)?;
            Ok(())
        })
    }

    /// Persists that `session_id` has been deleted on the thread's current
    /// session instance.
    pub fn mark_session_deleted(&self, thread_id: &str, session_id: &str, now: i64) -> Result<(), String> {
        if session_id.is_empty() {
            return Ok(());
        }
        let (instance_id, continuation_key) = self.thread_session_scope(thread_id)?;
        self.mark_session_deleted_for_instance(thread_id, &instance_id, session_id, continuation_key.as_deref(), now)
    }

    /// Marks that a thread's next fresh session requires a `<thread-history>`
    /// handoff, composing `Project` and `Harness` into `ProjectAndHarness`.
    pub fn mark_handoff_needed(
        &self,
        thread_id: &str,
        kind: HandoffKind,
        from_harness: Option<&str>,
    ) -> Result<(), String> {
        self.all_or_none("mark thread handoff needed", || {
            self.mark_handoff_in_transaction(thread_id, kind, from_harness)
        })
    }

    fn mark_handoff_in_transaction(
        &self,
        thread_id: &str,
        kind: HandoffKind,
        from_harness: Option<&str>,
    ) -> Result<(), String> {
        let existing: Option<(bool, Option<String>, Option<String>)> = self
            .conn
            .query_row(
                "SELECT needs_handoff, handoff_kind, handoff_from_harness FROM threads WHERE id = ?1",
                params![thread_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(|e| format!("could not read thread handoff state: {e}"))?;
        let Some((cur_needs, cur_kind, cur_from)) = existing else {
            return Err(format!("there is no thread {thread_id}"));
        };
        let next_kind = if cur_needs {
            HandoffKind::from_column(cur_kind.as_deref())
                .unwrap_or(HandoffKind::Project)
                .combine(kind)
        } else {
            kind
        };
        let next_from = from_harness.map(str::to_string).or(cur_from);
        let saved = self
            .conn
            .execute(
                "UPDATE threads SET needs_handoff = 1, handoff_kind = ?1, handoff_from_harness = ?2 WHERE id = ?3",
                params![next_kind.as_str(), next_from, thread_id],
            )
            .map_err(|e| format!("could not mark thread handoff needed: {e}"))?;
        if saved != 1 {
            return Err("Could not save the thread’s history handoff.".into());
        }
        Ok(())
    }

    /// Clears the pending history-handoff flag and metadata once a fresh
    /// session has received the thread's prior turns.
    pub fn clear_needs_handoff(&self, thread_id: &str) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE threads SET needs_handoff = 0, handoff_kind = NULL, handoff_from_harness = NULL WHERE id = ?1",
                params![thread_id],
            )
            .and_then(|_| self.settle_side(thread_id, false))
            .map_err(|e| format!("could not clear thread handoff flag: {e}"))?;
        Ok(())
    }

    /// Clears the pending history-handoff flag and metadata.
    pub fn clear_handoff_needed(&self, thread_id: &str) -> Result<(), String> {
        self.clear_needs_handoff(thread_id)
    }

    /// Updates the persisted continuation key of a thread's owning session.
    pub fn set_thread_session_continuation_key(
        &self,
        thread_id: &str,
        continuation_key: Option<&str>,
    ) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE threads SET session_continuation_key = ?1 WHERE id = ?2",
                params![continuation_key, thread_id],
            )
            .map_err(|e| format!("could not update thread session continuation key: {e}"))?;
        Ok(())
    }

    /// Enters or retargets an uncommitted cross-harness move. Preserves the
    /// original `pre_move_*` snapshot across `A -> B -> C` retargets.
    pub fn set_pending_move_target(
        &self,
        thread_id: &str,
        update: &PendingMoveUpdate<'_>,
        now: i64,
    ) -> Result<(), String> {
        self.all_or_none("set pending move target", || {
            let row: Option<(String, Option<String>)> = self
                .conn
                .query_row(
                    "SELECT harness_instance, session_instance FROM threads WHERE id = ?1",
                    params![thread_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
                .map_err(|e| format!("could not read thread instance state: {e}"))?;
            let Some((cur_harness, cur_session)) = row else {
                return Err(format!("there is no thread {thread_id}"));
            };
            let Some(session_inst) = cur_session else {
                return Err(format!("thread {thread_id} has no session_instance for a pending move"));
            };
            if session_inst == update.target_instance {
                return Err(format!(
                    "thread {thread_id} target {} matches its session_instance",
                    update.target_instance
                ));
            }
            let already_pending = cur_harness != session_inst;
            if already_pending {
                self.conn
                    .execute(
                        "UPDATE threads \
                         SET harness_instance = ?1, harness_name = ?2, model = ?3, mode = ?4, \
                             effort = ?5, pending_mode_tightened = ?6, updated_at = ?7, \
                             mode_named = ?10 OR mode_named AND harness_instance = ?1 AND mode IS ?4, \
                             pending_task_move = pending_task_move OR ?9 \
                         WHERE id = ?8",
                        params![
                            update.target_instance,
                            update.target_harness_name,
                            update.target_model,
                            update.target_mode,
                            update.target_effort,
                            i64::from(update.mode_tightened),
                            now,
                            thread_id,
                            update.task_handoff,
                            update.mode_named,
                        ],
                    )
                    .map_err(|e| format!("could not retarget pending move: {e}"))?;
            } else {
                self.conn
                    .execute(
                        "UPDATE threads \
                         SET harness_instance = ?1, harness_name = ?2, model = ?3, mode = ?4, \
                             effort = ?5, pending_mode_tightened = ?6, \
                             pre_move_harness_name = ?7, pre_move_kind = ?8, pre_move_accent = ?9, \
                             pre_move_model = ?10, pre_move_mode = ?11, pre_move_effort = ?12, \
                             pre_move_named = mode_named, mode_named = ?16, \
                             updated_at = ?13, pending_task_move = ?15 \
                         WHERE id = ?14",
                        params![
                            update.target_instance,
                            update.target_harness_name,
                            update.target_model,
                            update.target_mode,
                            update.target_effort,
                            i64::from(update.mode_tightened),
                            update.pre_move_harness_name,
                            update.pre_move_kind.map(HarnessKind::as_str),
                            update.pre_move_accent,
                            update.pre_move_model,
                            update.pre_move_mode,
                            update.pre_move_effort,
                            now,
                            thread_id,
                            update.task_handoff,
                            update.mode_named,
                        ],
                    )
                    .map_err(|e| format!("could not enter pending move: {e}"))?;
            }
            self.forget_waiting_modes(thread_id)
        })
    }

    /// Cancels an uncommitted cross-harness move by returning to
    /// `session_instance`, applying `mode_override` when given (or restoring
    /// `pre_move_mode` otherwise) and applying the reconciled `effort`, while
    /// clearing all `pre_move_*` snapshot columns. Returns the resulting mode.
    pub fn cancel_pending_move(
        &self,
        thread_id: &str,
        harness_name: &str,
        model: Option<&str>,
        mode_override: Option<&str>,
        effort: Option<&str>,
        now: i64,
    ) -> Result<String, String> {
        self.all_or_none("cancel pending move", || {
            let row: Option<(Option<String>, String, Option<String>)> = self
                .conn
                .query_row(
                    "SELECT session_instance, mode, pre_move_mode FROM threads WHERE id = ?1",
                    params![thread_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()
                .map_err(|e| format!("could not read pending move snapshot: {e}"))?;
            let Some((session_instance, cur_mode, pre_move_mode)) = row else {
                return Err(format!("there is no thread {thread_id}"));
            };
            let Some(session_inst) = session_instance else {
                return Err(format!("thread {thread_id} has no session_instance to restore"));
            };
            let restore_access = mode_override.is_none() && pre_move_mode.is_some();
            let restored_mode = mode_override.map(str::to_string).or(pre_move_mode).unwrap_or(cur_mode);
            self.conn
                .execute(
                    "UPDATE threads \
                     SET harness_instance = ?1, harness_name = ?2, model = ?3, mode = ?4, effort = ?5, \
                         access_config = CASE WHEN ?8 AND access_instance = ?1 THEN access_config END, \
                         access_cwd = CASE WHEN ?8 AND access_instance = ?1 THEN access_cwd END, \
                         access_instance = CASE WHEN ?8 AND access_instance = ?1 THEN access_instance END, \
                         access_session_id = CASE WHEN ?8 AND access_instance = ?1 THEN access_session_id END, \
                         pre_move_harness_name = NULL, pre_move_kind = NULL, pre_move_accent = NULL, \
                         pre_move_model = NULL, pre_move_mode = NULL, pre_move_effort = NULL, \
                         mode_named = ?9 OR pre_move_named, pre_move_named = 0, \
                         pending_mode_tightened = 0, pending_task_move = 0, updated_at = ?6 \
                     WHERE id = ?7",
                    params![
                        session_inst,
                        harness_name,
                        model,
                        restored_mode,
                        effort,
                        now,
                        thread_id,
                        restore_access,
                        mode_override.is_some()
                    ],
                )
                .map_err(|e| format!("could not cancel pending move: {e}"))?;
            self.forget_waiting_modes(thread_id)?;
            Ok(restored_mode)
        })
    }

    /// Updates target harness/model/mode/effort on a thread without entering a
    /// pending move (used for 0-turn threads and same-session updates).
    pub fn set_thread_target_same_session(
        &self,
        thread_id: &str,
        target: &SameSessionTarget<'_>,
        now: i64,
    ) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE threads \
                 SET harness_instance = COALESCE(?1, harness_instance), \
                     harness_name = COALESCE(?2, harness_name), \
                     model = ?3, \
                     mode = COALESCE(?4, mode), \
                     access_config = NULL, access_cwd = NULL, access_instance = NULL, access_session_id = NULL, \
                     mode_named = ?8, baseline = NULL, baseline_instance = NULL, \
                     effort = ?5, \
                     pre_move_harness_name = NULL, pre_move_kind = NULL, pre_move_accent = NULL, \
                     pre_move_model = NULL, pre_move_mode = NULL, pre_move_effort = NULL, pre_move_named = 0, \
                     pending_mode_tightened = 0, pending_task_move = 0, \
                     updated_at = ?6 \
                 WHERE id = ?7",
                params![
                    target.harness_instance,
                    target.harness_name,
                    target.model,
                    target.mode,
                    target.effort,
                    now,
                    thread_id,
                    target.mode_named,
                ],
            )
            .map_err(|e| format!("could not update thread target: {e}"))?;
        self.forget_waiting_modes(thread_id)
    }

    /// Clears `pending_mode_tightened` while preserving `pre_move_mode` when
    /// the person explicitly changes mode during a pending move.
    pub fn clear_pending_mode_tightened(&self, thread_id: &str) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE threads SET pending_mode_tightened = 0 WHERE id = ?1",
                params![thread_id],
            )
            .map_err(|e| format!("could not clear pending_mode_tightened: {e}"))?;
        Ok(())
    }

    /// Atomically commits a cross-harness move on turn start: optionally
    /// retires the old session (and its subagents' continuation-key
    /// visibility), flips `session_instance` / `session_continuation_key` /
    /// `harness_session_id`, clears `pre_move_*`, composes `handoff_kind`, and
    /// upserts the `thread_moves` row anchored to the turn.
    pub fn commit_thread_move(
        &self,
        thread_id: &str,
        commit: &CommitThreadMove<'_>,
        now: i64,
    ) -> Result<ThreadMoveRecord, String> {
        self.commit_move_with_access(thread_id, commit, None, None, now)
    }

    pub(crate) fn commit_move_with_access(
        &self,
        thread_id: &str,
        commit: &CommitThreadMove<'_>,
        configured: Option<&str>,
        goal_handoff: Option<GoalDelivery>,
        now: i64,
    ) -> Result<ThreadMoveRecord, String> {
        self.all_or_none("commit thread move", || {
            self.check_session_resume(commit.new_instance, commit.new_continuation_key, commit.new_session_id).map_err(|error| error.message().to_owned())?;
            let existing: Option<(bool, Option<String>, Option<String>)> = self
                .conn
                .query_row(
                    "SELECT needs_handoff, handoff_kind, handoff_from_harness FROM threads WHERE id = ?1",
                    params![thread_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()
                .map_err(|e| format!("could not read thread for move commit: {e}"))?;
            let Some((cur_needs_handoff, cur_handoff_kind, cur_handoff_from)) = existing else {
                return Err(format!("there is no thread {thread_id}"));
            };

            if let Some(retired) = commit.retire_old_session {
                let same_live = retired.session_id == commit.new_session_id
                    && (retired.instance_id == commit.new_instance
                        || (retired.continuation_key.is_some()
                            && retired.continuation_key == commit.new_continuation_key));
                if !retired.session_id.is_empty() && !same_live {
                    self.conn
                        .execute(
                            "INSERT INTO ignored_sessions (harness_instance, harness_session_id, reason, created_at, thread_id, continuation_key) \
                             VALUES (?1, ?2, 'moved', ?3, ?4, ?5) \
                             ON CONFLICT(harness_instance, harness_session_id) DO UPDATE SET \
                                 reason = excluded.reason, \
                                 thread_id = excluded.thread_id, \
                                 continuation_key = COALESCE(excluded.continuation_key, ignored_sessions.continuation_key) \
                             WHERE ignored_sessions.reason <> 'scheduled'",
                            params![
                                retired.instance_id,
                                retired.session_id,
                                now,
                                thread_id,
                                retired.continuation_key,
                            ],
                        )
                        .map_err(|e| format!("could not retire previous harness session: {e}"))?;
                    self.forget_quiet_session(retired.instance_id, retired.session_id)?;
                }
                if retired.continuation_key.is_some() {
                    self.conn
                        .execute(
                            "INSERT INTO ignored_sessions (harness_instance, harness_session_id, reason, created_at, thread_id, continuation_key) \
                             SELECT harness_instance, harness_session_id, 'subagent', ?3, NULL, ?4 \
                             FROM subagents \
                             WHERE thread_id = ?1 \
                               AND harness_instance = ?2 \
                               AND harness_session_id <> '' \
                             ON CONFLICT(harness_instance, harness_session_id) DO UPDATE SET \
                                 continuation_key = COALESCE(excluded.continuation_key, ignored_sessions.continuation_key) \
                             WHERE ignored_sessions.reason <> 'scheduled'",
                            params![thread_id, retired.instance_id, now, retired.continuation_key],
                        )
                        .map_err(|e| format!("could not preserve retired subagent sessions: {e}"))?;
                }
            }

            if !commit.new_session_id.is_empty() {
                self.conn
                    .execute(
                        "UPDATE threads SET harness_session_id = '', access_session_id = NULL \
                         WHERE harness_session_id = ?1 AND id <> ?2 \
                           AND (COALESCE(session_instance, harness_instance) = ?3 \
                                OR (?4 IS NOT NULL AND ?4 <> '' AND session_continuation_key = ?4))",
                        params![
                            commit.new_session_id,
                            thread_id,
                            commit.new_instance,
                            commit.new_continuation_key,
                        ],
                    )
                    .map_err(|e| format!("could not reassign committed session id: {e}"))?;
                self.conn
                    .execute(
                        "DELETE FROM ignored_sessions \
                         WHERE harness_session_id = ?1 \
                           AND (harness_instance = ?2 \
                                OR (?3 IS NOT NULL AND ?3 <> '' AND continuation_key = ?3))",
                        params![
                            commit.new_session_id,
                            commit.new_instance,
                            commit.new_continuation_key,
                        ],
                    )
                    .map_err(|e| format!("could not clear ignored entry for committed session: {e}"))?;
            }

            let (final_needs_handoff, final_handoff_kind, final_handoff_from) =
                if let Some((new_kind, from_harness)) = commit.handoff {
                    let composed = if cur_needs_handoff {
                        HandoffKind::from_column(cur_handoff_kind.as_deref())
                            .unwrap_or(HandoffKind::Project)
                            .combine(new_kind)
                    } else {
                        new_kind
                    };
                    let from = from_harness.map(str::to_string).or(cur_handoff_from);
                    (true, Some(composed.as_str().to_string()), from)
                } else {
                    (cur_needs_handoff, cur_handoff_kind, cur_handoff_from)
                };

            let movement = self.upsert_thread_move_unguarded(thread_id, &commit.move_record, now)?;
            if let Some(delivery) = goal_handoff
                && self.has_open_goals(thread_id).map_err(|error| error.message().to_owned())?
            {
                self.stage_goal_move(thread_id, &movement.id, commit.new_session_id, delivery)?;
            }
            self.conn
                .execute(
                    "UPDATE threads \
                     SET harness_instance = ?1, harness_name = ?2, session_instance = ?1, \
                         session_continuation_key = ?3, harness_session_id = ?4, \
                         access_config = ?10, access_cwd = CASE WHEN ?10 IS NOT NULL THEN cwd END, \
                         access_instance = CASE WHEN ?10 IS NOT NULL THEN ?1 END, \
                         access_session_id = CASE WHEN ?10 IS NOT NULL THEN ?4 END, \
                         baseline = ?10, baseline_instance = CASE WHEN ?10 IS NOT NULL THEN ?1 END, \
                         mode_named = mode_named AND ?10 IS NULL, pre_move_named = 0, \
                         needs_handoff = ?5, handoff_kind = ?6, handoff_from_harness = ?7, \
                         pre_move_harness_name = NULL, pre_move_kind = NULL, pre_move_accent = NULL, \
                         pre_move_model = NULL, pre_move_mode = NULL, pre_move_effort = NULL, \
                         pending_mode_tightened = 0, pending_task_move = 0, updated_at = ?8 \
                     WHERE id = ?9",
                    params![
                        commit.new_instance,
                        commit.new_harness_name,
                        commit.new_continuation_key,
                        commit.new_session_id,
                        final_needs_handoff,
                        final_handoff_kind,
                        final_handoff_from,
                        now,
                        thread_id,
                        configured,
                    ],
                )
                .map_err(|e| format!("could not update thread on move commit: {e}"))?;

            Ok(movement)
        })
    }

    /// Inserts or updates a `thread_moves` row anchored to `(thread_id, turn_number)`.
    pub fn upsert_thread_move(
        &self,
        thread_id: &str,
        record: &NewThreadMove<'_>,
        now: i64,
    ) -> Result<ThreadMoveRecord, String> {
        self.all_or_none("upsert thread move", || {
            self.upsert_thread_move_unguarded(thread_id, record, now)
        })
    }

    fn upsert_thread_move_unguarded(
        &self,
        thread_id: &str,
        record: &NewThreadMove<'_>,
        now: i64,
    ) -> Result<ThreadMoveRecord, String> {
        let id = format!("mv-{}", sys::random_hex(6));
        let safe_error = record.error.map(|e| super::strip_base64_png_payloads(e).into_owned());
        self.conn
            .execute(
                "INSERT INTO thread_moves (\
                     id, thread_id, turn_number, from_instance, from_harness_name, from_kind, from_accent, from_model, \
                     to_instance, to_harness_name, to_kind, to_accent, to_model, mode_changed_to, \
                     continued_session, failed, error, created_at\
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18) \
                 ON CONFLICT(thread_id, turn_number) DO UPDATE SET \
                     from_instance = excluded.from_instance, \
                     from_harness_name = excluded.from_harness_name, \
                     from_kind = excluded.from_kind, \
                     from_accent = excluded.from_accent, \
                     from_model = excluded.from_model, \
                     to_instance = excluded.to_instance, \
                     to_harness_name = excluded.to_harness_name, \
                     to_kind = excluded.to_kind, \
                     to_accent = excluded.to_accent, \
                     to_model = excluded.to_model, \
                     mode_changed_to = excluded.mode_changed_to, \
                     continued_session = excluded.continued_session, \
                     failed = excluded.failed, \
                     error = excluded.error",
                params![
                    id,
                    thread_id,
                    record.turn_number as i64,
                    record.from_instance,
                    record.from_harness_name,
                    record.from_kind.map(HarnessKind::as_str),
                    record.from_accent,
                    record.from_model,
                    record.to_instance,
                    record.to_harness_name,
                    record.to_kind.map(HarnessKind::as_str),
                    record.to_accent,
                    record.to_model,
                    record.mode_changed_to,
                    i64::from(record.continued_session),
                    i64::from(record.failed),
                    safe_error,
                    now,
                ],
            )
            .map_err(|e| format!("could not upsert thread move: {e}"))?;
        self.conn
            .query_row(
                "SELECT id, turn_number, from_instance, from_harness_name, from_kind, from_accent, from_model, \
                        to_instance, to_harness_name, to_kind, to_accent, to_model, mode_changed_to, \
                        continued_session, failed, error, created_at \
                 FROM thread_moves WHERE thread_id = ?1 AND turn_number = ?2",
                params![thread_id, record.turn_number as i64],
                row_to_thread_move,
            )
            .map_err(|e| format!("could not read upserted thread move: {e}"))
    }

    /// Marks an existing `thread_moves` row as failed with `error`, returning
    /// the updated record if a move row exists for `(thread_id, turn_number)`.
    pub fn mark_thread_move_failed(
        &self,
        thread_id: &str,
        turn_number: u64,
        error: &str,
    ) -> Result<Option<ThreadMoveRecord>, String> {
        let safe_error = super::strip_base64_png_payloads(error);
        let changed = self
            .conn
            .execute(
                "UPDATE thread_moves SET failed = 1, error = ?1 WHERE thread_id = ?2 AND turn_number = ?3",
                params![safe_error.as_ref(), thread_id, turn_number as i64],
            )
            .map_err(|e| format!("could not mark thread move failed: {e}"))?;
        if changed == 0 {
            return Ok(None);
        }
        self.conn
            .query_row(
                "SELECT id, turn_number, from_instance, from_harness_name, from_kind, from_accent, from_model, \
                        to_instance, to_harness_name, to_kind, to_accent, to_model, mode_changed_to, \
                        continued_session, failed, error, created_at \
                 FROM thread_moves WHERE thread_id = ?1 AND turn_number = ?2",
                params![thread_id, turn_number as i64],
                row_to_thread_move,
            )
            .optional()
            .map_err(|e| format!("could not read failed thread move: {e}"))
    }

    /// Clears `failed` and `error` on the newest `thread_moves` row for
    /// `thread_id` when that row is failed and targeted the thread's current
    /// `session_instance`, returning the updated record if cleared.
    pub fn clear_failed_thread_move(&self, thread_id: &str) -> Result<Option<ThreadMoveRecord>, String> {
        let session_instance: Option<String> = self
            .conn
            .query_row(
                "SELECT session_instance FROM threads WHERE id = ?1",
                params![thread_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| format!("could not query thread session_instance: {e}"))?
            .flatten()
            .filter(|s: &String| !s.is_empty());
        let Some(session_instance) = session_instance else {
            return Ok(None);
        };
        let latest: Option<(i64, String, i64)> = self
            .conn
            .query_row(
                "SELECT turn_number, to_instance, failed FROM thread_moves WHERE thread_id = ?1 \
                 ORDER BY turn_number DESC LIMIT 1",
                params![thread_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(|e| format!("could not query latest thread move: {e}"))?;
        let Some((turn_number, to_instance, failed)) = latest else {
            return Ok(None);
        };
        if failed == 0 || to_instance != session_instance {
            return Ok(None);
        }
        self.conn
            .execute(
                "UPDATE thread_moves SET failed = 0, error = NULL WHERE thread_id = ?1 AND turn_number = ?2",
                params![thread_id, turn_number],
            )
            .map_err(|e| format!("could not clear failed thread move: {e}"))?;
        self.conn
            .query_row(
                "SELECT id, turn_number, from_instance, from_harness_name, from_kind, from_accent, from_model, \
                        to_instance, to_harness_name, to_kind, to_accent, to_model, mode_changed_to, \
                        continued_session, failed, error, created_at \
                 FROM thread_moves WHERE thread_id = ?1 AND turn_number = ?2",
                params![thread_id, turn_number],
                row_to_thread_move,
            )
            .optional()
            .map_err(|e| format!("could not read cleared thread move: {e}"))
    }

    /// Returns all recorded moves for `thread_id` in turn order.
    pub fn thread_moves(&self, thread_id: &str) -> Result<Vec<ThreadMoveRecord>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, turn_number, from_instance, from_harness_name, from_kind, from_accent, from_model, \
                        to_instance, to_harness_name, to_kind, to_accent, to_model, mode_changed_to, \
                        continued_session, failed, error, created_at \
                 FROM thread_moves WHERE thread_id = ?1 ORDER BY turn_number ASC",
            )
            .map_err(|e| format!("could not prepare thread moves query: {e}"))?;
        let rows = stmt
            .query_map(params![thread_id], row_to_thread_move)
            .map_err(|e| format!("could not query thread moves: {e}"))?;
        rows.collect::<Result<_, _>>()
            .map_err(|e| format!("could not read thread move row: {e}"))
    }

    /// Returns `(known_thread_sessions, known_subagents_and_ignored)` for one
    /// harness instance so session discovery skips sessions Lever already owns
    /// or has already classified as subagents/ignored in that instance.
    pub fn known_harness_sessions(&self, instance_id: &str) -> Result<(HashSet<String>, HashSet<String>), String> {
        self.known_harness_sessions_for_peers(&[instance_id], "")
    }

    /// Returns `(known_thread_sessions, known_subagents_and_ignored)` across
    /// all peer instances and any sessions recorded under `continuation_key`
    /// (including retired/deleted sessions from instances later removed from
    /// configuration).
    pub fn known_harness_sessions_for_peers(
        &self,
        peer_instances: &[&str],
        continuation_key: &str,
    ) -> Result<(HashSet<String>, HashSet<String>), String> {
        let has_peers = !peer_instances.is_empty();
        let has_ck = !continuation_key.is_empty();
        if !has_peers && !has_ck {
            return Ok((HashSet::new(), HashSet::new()));
        }

        let mut owned = HashSet::new();
        {
            let mut sql = String::from(
                "SELECT harness_session_id FROM threads \
                 WHERE harness_session_id IS NOT NULL AND harness_session_id <> '' AND (",
            );
            let mut args: Vec<SqlValue> = Vec::new();
            let mut clauses: Vec<String> = Vec::new();
            if has_peers {
                let start = args.len() + 1;
                for &inst in peer_instances {
                    args.push(SqlValue::Text(inst.to_string()));
                }
                clauses.push(format!(
                    "COALESCE(session_instance, harness_instance) IN ({})",
                    placeholders(start, peer_instances.len())
                ));
            }
            if has_ck {
                args.push(SqlValue::Text(continuation_key.to_string()));
                clauses.push(format!("session_continuation_key = ?{}", args.len()));
            }
            sql.push_str(&clauses.join(" OR "));
            sql.push(')');
            let mut stmt = self
                .conn
                .prepare(&sql)
                .map_err(|e| format!("could not prepare known thread sessions query: {e}"))?;
            let rows = stmt
                .query_map(params_from_iter(args.iter()), |r| r.get::<_, String>(0))
                .map_err(|e| format!("could not query known thread sessions: {e}"))?;
            for row in rows {
                owned.insert(row.map_err(|e| format!("could not read known thread session: {e}"))?);
            }
        }

        let mut ignored = HashSet::new();
        {
            let mut sub_args: Vec<SqlValue> = Vec::new();
            let mut sub_clauses: Vec<String> = Vec::new();
            if has_peers {
                let start = sub_args.len() + 1;
                for &inst in peer_instances {
                    sub_args.push(SqlValue::Text(inst.to_string()));
                }
                sub_clauses.push(format!(
                    "s.harness_instance IN ({})",
                    placeholders(start, peer_instances.len())
                ));
            }
            if has_ck {
                sub_args.push(SqlValue::Text(continuation_key.to_string()));
                sub_clauses.push(format!(
                    "(t.session_continuation_key = ?{} AND s.harness_instance = COALESCE(t.session_instance, t.harness_instance))",
                    sub_args.len()
                ));
            }
            let sub_sql = format!(
                "SELECT s.harness_session_id FROM subagents s \
                 JOIN threads t ON t.id = s.thread_id \
                 WHERE s.harness_session_id <> '' AND ({})",
                sub_clauses.join(" OR ")
            );
            let mut stmt = self
                .conn
                .prepare(&sub_sql)
                .map_err(|e| format!("could not prepare known subagent sessions query: {e}"))?;
            let rows = stmt
                .query_map(params_from_iter(sub_args.iter()), |r| r.get::<_, String>(0))
                .map_err(|e| format!("could not query known subagent sessions: {e}"))?;
            for row in rows {
                ignored.insert(row.map_err(|e| format!("could not read known subagent session: {e}"))?);
            }
        }
        {
            let mut ign_args: Vec<SqlValue> = Vec::new();
            let mut ign_clauses: Vec<String> = Vec::new();
            if has_peers {
                let start = ign_args.len() + 1;
                for &inst in peer_instances {
                    ign_args.push(SqlValue::Text(inst.to_string()));
                }
                ign_clauses.push(format!(
                    "harness_instance IN ({})",
                    placeholders(start, peer_instances.len())
                ));
            }
            if has_ck {
                ign_args.push(SqlValue::Text(continuation_key.to_string()));
                ign_clauses.push(format!("continuation_key = ?{}", ign_args.len()));
            }
            let ign_sql = format!(
                "SELECT harness_session_id FROM ignored_sessions WHERE {}",
                ign_clauses.join(" OR ")
            );
            let mut stmt = self
                .conn
                .prepare(&ign_sql)
                .map_err(|e| format!("could not prepare ignored sessions query: {e}"))?;
            let rows = stmt
                .query_map(params_from_iter(ign_args.iter()), |r| r.get::<_, String>(0))
                .map_err(|e| format!("could not query ignored sessions: {e}"))?;
            for row in rows {
                ignored.insert(row.map_err(|e| format!("could not read ignored session: {e}"))?);
            }
        }
        Ok((owned, ignored))
    }

    /// Returns every non-empty harness session ID recorded across all threads,
    /// subagents, and ignored sessions regardless of instance or continuation
    /// key.
    pub fn all_known_harness_sessions(&self) -> Result<HashSet<String>, String> {
        let mut known = HashSet::new();
        for (label, sql) in [
            (
                "thread",
                "SELECT harness_session_id FROM threads WHERE harness_session_id IS NOT NULL AND harness_session_id <> ''",
            ),
            (
                "subagent",
                "SELECT harness_session_id FROM subagents WHERE harness_session_id <> ''",
            ),
            (
                "ignored",
                "SELECT harness_session_id FROM ignored_sessions WHERE harness_session_id <> ''",
            ),
        ] {
            let mut stmt = self
                .conn
                .prepare(sql)
                .map_err(|e| format!("could not prepare all {label} sessions query: {e}"))?;
            let rows = stmt
                .query_map([], |r| r.get::<_, String>(0))
                .map_err(|e| format!("could not query all {label} sessions: {e}"))?;
            for row in rows {
                known.insert(row.map_err(|e| format!("could not read {label} session: {e}"))?);
            }
        }
        Ok(known)
    }

    /// Sessions a harness instance's own export found empty or archived, by the
    /// `updated` stamp they had then: not looked at again until it changes.
    pub fn quiet_sessions(&self, instance_id: &str) -> Result<HashMap<String, String>, String> {
        self.quiet_sessions_for_peers(&[instance_id], "")
    }

    /// Sessions found empty or archived across a peer group of instances
    /// sharing a store.
    pub fn quiet_sessions_for_peers(
        &self,
        peer_instances: &[&str],
        _continuation_key: &str,
    ) -> Result<HashMap<String, String>, String> {
        if peer_instances.is_empty() {
            return Ok(HashMap::new());
        }
        let sql = format!(
            "SELECT harness_session_id, MAX(stamp) FROM quiet_sessions \
             WHERE harness_instance IN ({}) GROUP BY harness_session_id",
            placeholders(1, peer_instances.len())
        );
        let args: Vec<SqlValue> = peer_instances
            .iter()
            .map(|&inst| SqlValue::Text(inst.to_string()))
            .collect();
        let mut stmt = self
            .conn
            .prepare(&sql)
            .map_err(|e| format!("could not read quiet sessions: {e}"))?;
        let rows = stmt
            .query_map(params_from_iter(args.iter()), |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(|e| format!("could not read quiet sessions: {e}"))?;
        rows.collect::<Result<_, _>>()
            .map_err(|e| format!("could not read quiet sessions: {e}"))
    }

    pub fn remember_quiet_session(
        &self,
        instance_id: &str,
        harness_session_id: &str,
        stamp: &str,
    ) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT OR REPLACE INTO quiet_sessions (harness_instance, harness_session_id, stamp) VALUES (?1, ?2, ?3)",
                params![instance_id, harness_session_id, stamp],
            )
            .map_err(|e| format!("could not record a quiet session: {e}"))?;
        Ok(())
    }

    /// Remembers a harness session ID that must never be listed as a top-level
    /// thread (a subagent session or a deleted session whose copy may remain).
    pub fn remember_ignored_session(
        &self,
        instance_id: &str,
        harness_session_id: &str,
        reason: &str,
        now: i64,
    ) -> Result<(), String> {
        if harness_session_id.is_empty() {
            return Ok(());
        }
        self.conn
            .execute(
                "INSERT OR IGNORE INTO ignored_sessions (harness_instance, harness_session_id, reason, created_at) VALUES (?1, ?2, ?3, ?4)",
                params![instance_id, harness_session_id, reason, now],
            )
            .map_err(|e| format!("could not record ignored session: {e}"))?;
        self.forget_quiet_session(instance_id, harness_session_id)
    }

    /// Records an ignored session together with its optional owning `thread_id`
    /// and `continuation_key` so sibling instances continue to ignore it even
    /// if `instance_id` is later removed from configuration.
    pub fn ignore_session_with_key(
        &self,
        instance_id: &str,
        harness_session_id: &str,
        reason: &str,
        thread_id: Option<&str>,
        continuation_key: Option<&str>,
        now: i64,
    ) -> Result<(), String> {
        if harness_session_id.is_empty() {
            return Ok(());
        }
        self.conn
            .execute(
                "INSERT INTO ignored_sessions (harness_instance, harness_session_id, reason, created_at, thread_id, continuation_key) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6) \
                 ON CONFLICT(harness_instance, harness_session_id) DO UPDATE SET \
                     reason = excluded.reason, \
                     thread_id = CASE WHEN excluded.reason = 'deleted' THEN NULL ELSE COALESCE(excluded.thread_id, ignored_sessions.thread_id) END, \
                     continuation_key = COALESCE(excluded.continuation_key, ignored_sessions.continuation_key) \
                 WHERE ignored_sessions.reason <> 'scheduled' OR excluded.reason = 'deleted'",
                params![instance_id, harness_session_id, reason, now, thread_id, continuation_key],
            )
            .map_err(|e| format!("could not record ignored session: {e}"))?;
        self.forget_quiet_session(instance_id, harness_session_id)
    }

    fn forget_quiet_session(&self, instance_id: &str, harness_session_id: &str) -> Result<(), String> {
        self.conn
            .execute(
                "DELETE FROM quiet_sessions WHERE harness_instance = ?1 AND harness_session_id = ?2",
                params![instance_id, harness_session_id],
            )
            .map_err(|e| format!("could not forget a quiet session: {e}"))?;
        Ok(())
    }

    pub(crate) fn task_session_available(
        &self,
        thread: &str,
        session: &str,
        peers: &[String],
        key: &str,
    ) -> Result<bool, String> {
        let instances = placeholders(4, peers.len());
        let args = [session, thread, key]
            .into_iter()
            .chain(peers.iter().map(String::as_str));
        self.conn
            .query_row(
                &format!(
                    "SELECT NOT EXISTS (
                        SELECT 1 FROM threads WHERE harness_session_id=?1 AND id<>?2
                          AND (COALESCE(session_instance,harness_instance) IN ({instances})
                               OR (?3<>'' AND session_continuation_key=?3))
                        UNION ALL
                        SELECT 1 FROM subagents s JOIN threads t ON s.thread_id=t.id
                        WHERE s.harness_session_id=?1
                          AND (s.harness_instance IN ({instances})
                               OR (?3<>'' AND t.session_continuation_key=?3
                                   AND s.harness_instance=COALESCE(t.session_instance,t.harness_instance)))
                        UNION ALL
                        SELECT 1 FROM ignored_sessions WHERE harness_session_id=?1
                          AND NOT (reason='moved' AND thread_id IS ?2)
                          AND (harness_instance IN ({instances}) OR (?3<>'' AND continuation_key=?3))
                    )"
                ),
                params_from_iter(args),
                |row| row.get(0),
            )
            .map_err(|e| format!("could not check the parent session owner: {e}"))
    }

    /// Looks up a thread by its owning session instance and `harness_session_id`,
    /// returning `(thread_id, title, updated_at, needs_history)` if present.
    pub fn thread_by_harness_session(
        &self,
        instance_id: &str,
        harness_session_id: &str,
    ) -> Result<Option<(String, String, i64, bool)>, String> {
        self.thread_by_harness_session_for_peers(&[instance_id], "", harness_session_id)
    }

    /// Looks up a thread owning `harness_session_id` across `peer_instances` or
    /// matching `continuation_key`.
    pub fn thread_by_harness_session_for_peers(
        &self,
        peer_instances: &[&str],
        continuation_key: &str,
        harness_session_id: &str,
    ) -> Result<Option<(String, String, i64, bool)>, String> {
        let has_peers = !peer_instances.is_empty();
        let has_ck = !continuation_key.is_empty();
        if !has_peers && !has_ck {
            return Ok(None);
        }
        let mut args: Vec<SqlValue> = vec![SqlValue::Text(harness_session_id.to_string())];
        let mut clauses: Vec<String> = Vec::new();
        if has_peers {
            let start = args.len() + 1;
            for &inst in peer_instances {
                args.push(SqlValue::Text(inst.to_string()));
            }
            clauses.push(format!(
                "COALESCE(session_instance, harness_instance) IN ({})",
                placeholders(start, peer_instances.len())
            ));
        }
        if has_ck {
            args.push(SqlValue::Text(continuation_key.to_string()));
            clauses.push(format!("session_continuation_key = ?{}", args.len()));
        }
        let sql = format!(
            "SELECT id, title, updated_at, needs_history FROM threads \
             WHERE harness_session_id = ?1 AND ({}) LIMIT 1",
            clauses.join(" OR ")
        );
        self.conn
            .query_row(&sql, params_from_iter(args.iter()), |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })
            .optional()
            .map_err(|e| format!("could not query thread by harness session: {e}"))
    }

    /// Records a newly discovered external session together with its optional
    /// `session_continuation_key`, setting `session_instance = harness_instance`.
    pub fn create_discovered_thread_with_key(&self, thread: &NewDiscoveredThread<'_>) -> Result<(), String> {
        let safe_title = super::strip_base64_png_payloads(thread.title);
        self.all_or_none("create discovered thread", || {
            self.conn
                .execute(
                    "INSERT INTO threads (id, title, cwd, harness_instance, session_instance, session_continuation_key, \
                     harness_name, harness_session_id, mode, needs_history, title_by, title_through_turn, created_at, updated_at) \
                     VALUES (?1, ?2, ?3, ?4, ?4, ?5, ?6, ?7, ?8, 1, 'harness', NULL, ?9, ?10)",
                    params![
                        thread.id,
                        safe_title.as_ref(),
                        thread.cwd,
                        thread.harness_instance,
                        thread.session_continuation_key,
                        thread.harness_name,
                        thread.harness_session_id,
                        thread.mode,
                        thread.created,
                        thread.updated,
                    ],
                )
                .map_err(|e| format!("could not create discovered thread: {e}"))?;
            self.forget_quiet_session(thread.harness_instance, thread.harness_session_id)
        })
    }

    /// Records a newly discovered external session as a thread whose history
    /// will be read from the harness when opened (`needs_history = 1`).
    #[expect(
        clippy::too_many_arguments,
        reason = "row insertion helper maps directly onto threads table columns"
    )]
    pub fn create_discovered_thread(
        &self,
        id: &str,
        title: &str,
        cwd: &str,
        harness_instance: &str,
        harness_name: &str,
        harness_session_id: &str,
        mode: &str,
        created: i64,
        updated: i64,
    ) -> Result<(), String> {
        self.create_discovered_thread_with_key(&NewDiscoveredThread {
            id,
            title,
            cwd,
            harness_instance,
            session_continuation_key: None,
            harness_name,
            harness_session_id,
            mode,
            created,
            updated,
        })
    }

    pub(crate) fn relocate_discovered_thread(
        &self,
        thread: &str,
        key: &str,
        previous: &[String],
        cwd: &str,
    ) -> Result<bool, String> {
        let folders = serde_json::to_string(previous).map_err(|e| e.to_string())?;
        let changed = self
            .conn
            .execute(
                "UPDATE threads SET cwd=?4, project_state='pending', project_id=NULL, project_choices=NULL
             WHERE id=?1 AND session_continuation_key=?2 AND cwd<>?4
               AND cwd IN (SELECT value FROM json_each(?3))
               AND needs_history=1 AND needs_handoff=0 AND archived=0
               AND project_state NOT IN ('opening','chosen') AND copy_id IS NULL AND access_cwd IS NULL
               AND session_instance=harness_instance AND pre_move_harness_name IS NULL
               AND NOT EXISTS (SELECT 1 FROM turns WHERE thread_id=?1)",
                params![thread, key, folders, cwd],
            )
            .map_err(|e| format!("could not update a discovered thread's folder: {e}"))?;
        Ok(changed != 0)
    }

    /// Updates a discovered thread's metadata only in its current working
    /// folder. Returns `true` if the row changed.
    pub fn update_discovered_thread(
        &self,
        thread_id: &str,
        cwd: &str,
        title: Option<&str>,
        updated: i64,
        refresh: bool,
    ) -> Result<bool, String> {
        let safe_title = title.map(|t| super::strip_base64_png_payloads(t).into_owned());
        let changed = self
            .conn
            .execute(
                "UPDATE threads \
                 SET title = CASE WHEN title_by IN ('model', 'person') THEN title ELSE COALESCE(?1, title) END, \
                     updated_at = MAX(updated_at, ?2), needs_history = 1 \
                 WHERE id = ?3 AND cwd = ?5 AND (needs_history = 1 OR ?4) \
                   AND ((?1 IS NOT NULL AND title <> ?1 AND COALESCE(title_by, 'harness') = 'harness') \
                        OR updated_at < ?2 \
                        OR (needs_history = 0 AND EXISTS (SELECT 1 FROM turns WHERE thread_id=?3 AND import_pending=1)))",
                params![safe_title.as_deref(), updated, thread_id, refresh, cwd],
            )
            .map_err(|e| format!("could not update discovered thread: {e}"))?;
        Ok(changed > 0)
    }

    pub(crate) fn bind_turn_reference(&self, thread_id: &str, turn: u64, reference: &str) -> Result<(), String> {
        let changed = self
            .conn
            .execute(
                "UPDATE turns SET continuation_ref=?3 WHERE thread_id=?1 AND turn_number=?2",
                params![thread_id, turn as i64, reference],
            )
            .map_err(|e| format!("Could not save the turn reference: {e}"))?;
        if changed != 1 {
            return Err("Could not save a reference for a missing turn.".into());
        }
        Ok(())
    }

    fn history_updates<'a>(
        &self,
        thread_id: &str,
        history: &'a SessionHistory,
    ) -> Result<Vec<(i64, &'a crate::harness::ImportedTurn)>, String> {
        let last: i64 = self
            .conn
            .query_row(
                "SELECT COALESCE(MAX(turn_number),0) FROM turns WHERE thread_id=?1",
                [thread_id],
                |r| r.get(0),
            )
            .map_err(|e| format!("Could not read the last turn: {e}"))?;
        let mut pending = HashMap::new();
        let mut reference = None;
        if last > 0 {
            let mut statement = self
                .conn
                .prepare(
                    "SELECT turn_number, continuation_ref, import_pending FROM turns
                 WHERE thread_id=?1 AND continuation_ref IS NOT NULL
                   AND (import_pending OR turn_number=(SELECT MAX(turn_number) FROM turns
                        WHERE thread_id=?1 AND continuation_ref IS NOT NULL))
                 ORDER BY turn_number",
                )
                .map_err(|e| format!("Could not prepare turn references: {e}"))?;
            let rows = statement
                .query_map([thread_id], |r| {
                    Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, bool>(2)?))
                })
                .map_err(|e| format!("Could not read turn references: {e}"))?;
            for row in rows {
                let (number, id, incomplete) = row.map_err(|e| format!("Could not read turn reference: {e}"))?;
                if incomplete {
                    pending.insert(id.clone(), number);
                }
                reference = Some(id);
            }
        }
        let skip = if last == 0 {
            0
        } else {
            reference
                .and_then(|id| {
                    history
                        .turns
                        .iter()
                        .rposition(|turn| turn.reference.as_ref() == Some(&id))
                })
                .map_or(history.turns.len(), |at| at + 1)
        };
        let mut updates = Vec::new();
        for turn in &history.turns[..skip] {
            if let Some(number) = turn.reference.as_ref().and_then(|id| pending.remove(id)) {
                self.conn
                    .execute(
                        "DELETE FROM notes WHERE thread_id=?1 AND turn_number=?2 AND after_turn=0 AND at IS NULL",
                        params![thread_id, number],
                    )
                    .map_err(|e| format!("Could not refresh incomplete turn notes: {e}"))?;
                updates.push((number, turn));
            }
        }
        updates.extend(
            history
                .turns
                .iter()
                .skip(skip)
                .enumerate()
                .map(|(i, t)| (last + i as i64 + 1, t)),
        );
        Ok(updates)
    }

    fn import_acts(
        &self,
        thread_id: &str,
        owner: ActOwner<'_>,
        seq: &mut i64,
        acts: &[ImportedAct],
        answer: &str,
        kept: &str,
    ) -> Result<(), String> {
        let (sql, owner) = match owner {
            ActOwner::Turn(turn) => (
                "INSERT OR IGNORE INTO acts (id, thread_id, turn_number, harness_call_id, kind, title, state, detail, seq, at, test_command)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                SqlValue::Integer(turn),
            ),
            ActOwner::Subagent(id) => (
                "INSERT OR IGNORE INTO subagent_acts (id, thread_id, subagent_id, harness_call_id, kind, title, state, detail, seq, at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                SqlValue::Text(id.to_owned()),
            ),
        };
        if acts.is_empty() {
            return Ok(());
        }
        let mut insert = self
            .conn
            .prepare_cached(sql)
            .map_err(|e| format!("could not prepare imported acts: {e}"))?;
        let columns = insert.parameter_count();
        for act in acts {
            *seq += 1;
            let title = super::strip_base64_png_payloads(&act.title);
            let detail = super::sanitize_act_detail_for_storage(
                act.detail
                    .as_deref()
                    .filter(|_| !crate::mcp::private_tool_detail(&act.kind, &title)),
            );
            let values = params![
                format!("act-{}", sys::random_hex(6)),
                thread_id,
                owner,
                act.harness_call_id,
                act.kind,
                title.as_ref(),
                act.state,
                detail,
                *seq,
                act.at.map(|at| place_in_kept(answer, kept, at) as i64),
                test_command(&act.kind, &title),
            ];
            insert
                .execute(&values[..columns])
                .map_err(|e| format!("could not insert imported act: {e}"))?;
        }
        Ok(())
    }

    /// Atomically writes an imported [`SessionHistory`] into a discovered
    /// thread's record and clears `needs_history`. All turns, acts, notes, and
    /// subagents are committed together or rolled back on failure.
    /// The thread keeps a Model or effort the person chose before it was
    /// opened, and otherwise takes the session's own. It keeps its mode: a
    /// harness reports its own default for a loaded session, and the mode is
    /// the person's, chosen for each message.
    pub fn import_thread_history(
        &self,
        thread_id: &str,
        history: &SessionHistory,
        fallback_title: Option<&str>,
        now: i64,
    ) -> Result<bool, String> {
        self.all_or_none("import thread history", || {
            let row: Option<(String, i64, i64, bool, bool)> = self
                .conn
                .query_row(
                    "SELECT title, created_at, updated_at, needs_history,
                            needs_handoff AND handoff_kind IN ('project','project-and-harness')
                     FROM threads WHERE id = ?1",
                    params![thread_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                )
                .optional()
                .map_err(|e| format!("could not query thread for history import: {e}"))?;
            let Some((cur_title, created_at, updated_at, needs_history, retire)) = row else {
                return Err(format!("there is no thread {thread_id}"));
            };
            if !needs_history {
                return Ok(false);
            }

            let turn_time = updated_at.max(created_at);
            let mut activity_seq = self.next_activity_seq(thread_id)? - 1;
            let mut note_seq: i64 = 0;

            let subagent_instance = self.thread_instance_scope(thread_id)?;
            for (turn_number, turn) in self.history_updates(thread_id, history)? {
                let safe_message = super::strip_base64_png_payloads(&turn.message);
                let safe_answer = super::strip_base64_png_payloads(&turn.answer);
                self.conn
                    .execute(
                        "INSERT INTO turns (thread_id, turn_number, message, answer, state, mode, origin, created_at, ended_at, continuation_ref, import_pending)
                         VALUES (?1, ?2, ?3, ?4, 'done', NULL, ?5, ?6, ?7, ?8, ?9)
                         ON CONFLICT(thread_id, turn_number) DO UPDATE SET
                            message=excluded.message, answer=excluded.answer, ended_at=excluded.ended_at,
                            import_pending=excluded.import_pending
                         WHERE turns.import_pending AND turns.continuation_ref=excluded.continuation_ref",
                        params![
                            thread_id,
                            turn_number,
                            safe_message.as_ref(),
                            safe_answer.as_ref(),
                            turn.origin.as_ref().map(TurnOrigin::as_str),
                            created_at,
                            turn_time,
                            turn.reference,
                            turn.in_progress,
                        ],
                    )
                    .map_err(|e| format!("could not insert imported turn: {e}"))?;

                for (raw_json, plain_text) in &turn.notes {
                    note_seq += 1;
                    let note_id = format!("note-{}", sys::random_hex(6));
                    let safe_raw = super::sanitize_json_str_for_storage(raw_json);
                    let safe_plain = super::strip_base64_png_payloads(plain_text);
                    self.conn
                        .execute(
                            "INSERT INTO notes (id, thread_id, turn_number, raw_json, plain_text, after_turn, seq) \
                             VALUES (?1, ?2, ?3, ?4, ?5, 0, ?6)",
                            params![
                                note_id,
                                thread_id,
                                turn_number,
                                safe_raw.as_ref(),
                                safe_plain.as_ref(),
                                note_seq
                            ],
                        )
                        .map_err(|e| format!("could not insert imported note: {e}"))?;
                }

                if turn.in_progress {
                    continue;
                }
                let mut next_act = 0;
                let mut imported = HashMap::new();
                for sub in &turn.subagents {
                    let end = sub.after_acts.unwrap_or(turn.acts.len()).clamp(next_act, turn.acts.len());
                    self.import_acts(
                        thread_id,
                        ActOwner::Turn(turn_number),
                        &mut activity_seq,
                        &turn.acts[next_act..end],
                        &turn.answer,
                        &safe_answer,
                    )?;
                    next_act = end;
                    activity_seq += 1;
                    let sub_id = format!("sub-{}", sys::random_hex(6));
                    let safe_sub_title = super::strip_base64_png_payloads(&sub.title);
                    let safe_sub_error = sub
                        .error
                        .as_deref()
                        .map(|e| super::strip_base64_png_payloads(e).into_owned());
                    let inserted = self
                        .conn
                        .execute(
                            "INSERT OR IGNORE INTO subagents (id, thread_id, turn_number, owner_turn, harness_instance, harness_session_id, title, state, error, created_at, ended_at, seq, at, parent) \
                             VALUES (?1, ?2, ?3, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
                            params![
                                sub_id,
                                thread_id,
                                turn_number,
                                subagent_instance,
                                sub.harness_session_id,
                                safe_sub_title.as_ref(),
                                sub.state,
                                safe_sub_error.as_deref(),
                                created_at,
                                turn_time,
                                activity_seq,
                                sub.at.map(|at| place_in_kept(&turn.answer, &safe_answer, at) as i64),
                                sub.parent.as_deref().and_then(|id| imported.get(id)),
                            ],
                        )
                        .map_err(|e| format!("could not insert imported subagent: {e}"))?;
                    if inserted == 0 {
                        continue;
                    }
                    imported.insert(sub.harness_session_id.as_str(), sub_id.clone());
                    let safe_prompt = super::strip_base64_png_payloads(sub.prompt.as_deref().unwrap_or_default());
                    let safe_reply = super::strip_base64_png_payloads(&sub.answer);
                    for (seq, role, text) in [(1, "prompt", &safe_prompt), (2, "answer", &safe_reply)] {
                        if !text.is_empty() {
                            self.conn
                                .execute(
                                    "INSERT INTO subagent_messages (subagent_id, role, text, seq) VALUES (?1, ?2, ?3, ?4)",
                                    params![sub_id, role, text.as_ref(), seq],
                                )
                                .map_err(|e| format!("could not insert imported subagent message: {e}"))?;
                        }
                    }
                    let mut child_seq = 0;
                    self.import_acts(
                        thread_id,
                        ActOwner::Subagent(&sub_id),
                        &mut child_seq,
                        &sub.acts,
                        &sub.answer,
                        &safe_reply,
                    )?;
                }
                self.import_acts(
                    thread_id,
                    ActOwner::Turn(turn_number),
                    &mut activity_seq,
                    &turn.acts[next_act..],
                    &turn.answer,
                    &safe_answer,
                )?;
            }

            let new_title = history
                .title
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .or_else(|| {
                    (cur_title.trim().is_empty() || cur_title == "Thread")
                        .then_some(fallback_title)
                        .flatten()
                })
                .map(|t| super::strip_base64_png_payloads(t).into_owned());
            self.conn
                .execute(
                    "UPDATE threads \
                     SET needs_history = 0, \
                         harness_session_id = CASE WHEN NOT ?6 THEN harness_session_id END, \
                         title = CASE WHEN title_by IN ('model', 'person') THEN title ELSE COALESCE(?1, title) END, \
                         model = COALESCE(model, ?2), \
                         effort = COALESCE(effort, ?3), \
                         updated_at = MAX(updated_at, ?4) \
                     WHERE id = ?5",
                    params![
                        new_title.as_deref(),
                        history.model.as_deref(),
                        history.effort.as_deref(),
                        now.min(turn_time.max(created_at)),
                        thread_id,
                        retire,
                    ],
                )
                .map_err(|e| format!("could not finalize imported thread: {e}"))?;
            Ok(retire)
        })
    }

    fn record_access_source(&self, thread: &str, source: InheritedAccess) -> Result<(), String> {
        let value = serde_json::to_string(&source).map_err(|e| e.to_string())?;
        self.conn
            .execute(
                "INSERT OR REPLACE INTO meta(key,value) VALUES ('access_source:'||?1,?2)",
                params![thread, value],
            )
            .map(|_| ())
            .map_err(|e| format!("could not save the source of thread access: {e}"))
    }

    pub(crate) fn inherited_access(&self, thread: &str) -> Result<Option<InheritedAccess>, String> {
        let saved = self
            .conn
            .query_row(
                "SELECT value FROM meta WHERE key='access_source:'||?1",
                [thread],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .map_err(|e| format!("could not read the source of thread access: {e}"))?;
        saved
            .map(|value| serde_json::from_str(&value).map_err(|e| e.to_string()))
            .transpose()
    }

    pub(crate) fn access_config(&self, thread_id: &str) -> Result<Option<(String, String)>, String> {
        self.session_access(thread_id, false)
    }

    pub(crate) fn session_access(
        &self,
        thread_id: &str,
        include_source: bool,
    ) -> Result<Option<(String, String)>, String> {
        self.conn
            .query_row(
                "SELECT access_config, access_cwd FROM threads WHERE id = ?1 \
                 AND access_config IS NOT NULL AND (?2 OR access_instance = harness_instance) \
                 AND access_instance = session_instance AND access_session_id = harness_session_id \
                 AND access_session_id <> ''",
                params![thread_id, include_source],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(|e| format!("could not read thread access: {e}"))
    }

    pub(crate) fn instance_access_folders(&self, instance: &str) -> Result<Vec<crate::harness::AccessFolder>, String> {
        let mut query = self
            .conn
            .prepare(&format!("{ACCESS_THREADS} SELECT DISTINCT folder FROM saved"))
            .map_err(|e| e.to_string())?;
        let rows = query
            .query_map([serde_json::json!([instance]).to_string()], |row| {
                row.get::<_, String>(0)
            })
            .map_err(|e| e.to_string())?;
        rows.map(|row| {
            let folder = row.map_err(|e| e.to_string())?;
            let source = match self.delegates_copy(&folder).map_err(|e| e.message().to_owned())? {
                Some(copy) => {
                    let below = std::path::Path::new(&folder)
                        .strip_prefix(&copy.working.path)
                        .map_err(|_| "The working folder no longer matches its copy.")?;
                    if below.as_os_str().is_empty() {
                        copy.source.path
                    } else {
                        std::path::Path::new(&copy.source.path)
                            .join(below)
                            .to_string_lossy()
                            .into_owned()
                    }
                }
                None => folder.clone(),
            };
            Ok(crate::harness::AccessFolder { folder, source })
        })
        .collect()
    }

    pub(crate) fn keep_instance_access(
        &self,
        instances: &[String],
        baselines: &crate::harness::AccessBaselines,
    ) -> Result<bool, String> {
        let mut updates = HashMap::new();
        let mut missing = false;
        let mut query = self
            .conn
            .prepare(&format!(
                "{ACCESS_THREADS} SELECT id,baseline_instance,folder,mode,baseline FROM saved"
            ))
            .map_err(|e| e.to_string())?;
        let mut rows = query
            .query([serde_json::json!(instances).to_string()])
            .map_err(|e| e.to_string())?;
        while let Some(row) = rows.next().map_err(|e| e.to_string())? {
            let value = |n: usize| row.get::<_, String>(n).map_err(|e| e.to_string());
            let folder = value(2)?;
            let Some(projection) = baselines.get(&value(1)?).and_then(|m| m.get(&folder)) else {
                missing = true;
                continue;
            };
            if let (Some(mode), Some(baseline)) = (AccessMode::parse(&value(3)?), AccessMode::parse(&value(4)?))
                && projection.preserves(mode, baseline)
            {
                updates.insert(value(0)?, &projection.after);
            }
        }
        self.conn
            .execute(
                "UPDATE threads SET baseline = saved.value FROM json_each(?1) AS saved WHERE threads.id = saved.key",
                [serde_json::json!(updates).to_string()],
            )
            .map_err(|e| format!("could not keep thread access: {e}"))?;
        Ok(!missing)
    }

    pub(crate) fn saved_access(&self, thread: &str) -> Result<SavedAccess, String> {
        self.conn
            .query_row(
                "SELECT mode_named, CASE WHEN baseline_instance = harness_instance THEN baseline END \
                 FROM threads WHERE id = ?1",
                [thread],
                |r| {
                    Ok(SavedAccess {
                        named: r.get(0)?,
                        baseline: r.get(1)?,
                    })
                },
            )
            .optional()
            .map(Option::unwrap_or_default)
            .map_err(|e| format!("could not read what a thread's access follows: {e}"))
    }

    pub(crate) fn assigned_mode(&self, child: &str, turn: u64) -> Result<Option<String>, String> {
        self.conn
            .query_row(
                "SELECT access FROM tasks WHERE child_thread = ?1 AND child_turn = ?2",
                params![child, turn as i64],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| format!("could not read the access an assignment gives: {e}"))
    }

    pub(super) fn inherit_access(&self, child: &str, parent: &str) -> Result<(), String> {
        let baseline: Option<String> = self
            .conn
            .query_row(
                "SELECT p.baseline FROM threads p JOIN threads c ON c.harness_instance = p.baseline_instance \
                 WHERE p.id = ?1 AND c.id = ?2",
                [parent, child],
                |r| r.get(0),
            )
            .optional()
            .map(Option::flatten)
            .map_err(|e| format!("could not read what the parent's access follows: {e}"))?;
        self.save_access(child, &SavedAccess::begun(baseline.as_deref()))
    }

    pub(in crate::store) fn save_effective_mode(
        &self,
        thread_id: &str,
        mode: &str,
        configured: Option<&str>,
        cwd: Option<&str>,
        session: Option<&str>,
    ) -> Result<(), String> {
        let changed = self
            .conn
            .execute(
                "UPDATE threads SET mode = ?1, access_config = ?2, access_cwd = ?3, \
                     access_instance = CASE WHEN ?2 IS NOT NULL THEN harness_instance END, \
                     access_session_id = CASE WHEN ?2 IS NOT NULL THEN ?5 END, \
                     baseline = ?2, baseline_instance = CASE WHEN ?2 IS NOT NULL THEN harness_instance END, \
                     mode_named = 0 WHERE id = ?4",
                params![mode, configured, cwd, thread_id, session],
            )
            .map_err(|e| e.to_string())?;
        if changed != 1 {
            return Err("Could not save the thread’s access.".into());
        }
        Ok(())
    }

    pub(crate) fn set_effective_access(
        &self,
        thread_id: &str,
        turn: Option<u64>,
        (mode, source): (&str, Option<InheritedAccess>),
        configured: &str,
        cwd: &str,
        session: Option<&str>,
    ) -> Result<(), String> {
        let confirmed = mode != crowbar_protocol::lever::CHOOSE_ACCESS && session.is_some_and(|s| !s.is_empty());
        self.all_or_none("record thread access", || {
            let saved = self.saved_access(thread_id)?;
            let before = saved.baseline.as_deref().filter(|_| confirmed && !saved.named);
            if let Some((before, now)) = before.and_then(AccessMode::parse).zip(AccessMode::parse(configured)) {
                self.keep_side_choice(thread_id, before, now)?;
            }
            self.save_effective_mode(
                thread_id,
                mode,
                confirmed.then_some(configured),
                confirmed.then_some(cwd),
                session,
            )?;
            if let Some(source) = source.filter(|s| confirmed && (mode == configured || s.0.is_none())) {
                self.record_access_source(thread_id, source)?;
            } else {
                self.conn
                    .execute("DELETE FROM meta WHERE key='access_source:'||?1", [thread_id])
                    .map_err(|e| format!("could not clear the source of thread access: {e}"))?;
            }
            if let Some(turn) = turn {
                self.conn
                    .execute(
                        "UPDATE turns SET mode = ?1 WHERE thread_id = ?2 AND turn_number = ?3",
                        params![mode, thread_id, turn as i64],
                    )
                    .map_err(|e| e.to_string())?;
            }
            Ok(())
        })
    }

    pub fn set_thread_mode(&self, thread_id: &str, mode: &str, now: i64) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE threads SET mode = ?1, updated_at = ?2, mode_named = mode_named AND mode IS ?1, \
                 access_config = CASE WHEN harness_instance <> session_instance THEN access_config END WHERE id = ?3",
                params![mode, now, thread_id],
            )
            .map_err(|e| format!("could not update thread mode: {e}"))?;
        Ok(())
    }

    pub(crate) fn choose_thread_mode(&self, thread_id: &str, mode: &str, now: i64) -> Result<(), String> {
        self.all_or_none("save the chosen mode", || self.keep_chosen_mode(thread_id, mode, now))
    }

    pub(crate) fn choose_held_access(
        &self,
        thread: &str,
        turn: u64,
        request: &str,
        answer: &str,
        mode: &str,
        now: i64,
    ) -> Result<RequestRecord, String> {
        self.all_or_none("choose access for the waiting message", || {
            let changed = self
                .conn
                .execute(
                    "UPDATE turns SET mode=?1 WHERE thread_id=?2 AND turn_number=?3
                 AND id IN (SELECT turn_id FROM held_access WHERE request_id=?4)",
                    params![mode, thread, turn as i64, request],
                )
                .map_err(|e| e.to_string())?;
            if changed != 1 {
                return Err("This message no longer needs an access choice.".into());
            }
            self.conn
                .execute(
                    "UPDATE goal_turns SET wake_mode=?3 WHERE thread=?1 AND turn=?2 AND wake_wait IS NOT NULL
                 AND wake_mode IN ('auto',?4) AND NOT dispatch_attempted AND wake_hold IS NULL",
                    params![
                        thread,
                        turn as i64,
                        mode,
                        crowbar_protocol::lever::AccessMode::AUTO.id()
                    ],
                )
                .map_err(|e| format!("could not choose access for the reminder: {e}"))?;
            self.keep_chosen_mode(thread, mode, now)?;
            self.end_request(
                request,
                &crowbar_protocol::lever::RequestState::Answered,
                Some(answer),
                &Default::default(),
                now,
            )?
            .map(|(_, _, record)| record)
            .ok_or_else(|| "This message no longer needs an access choice.".into())
        })
    }

    fn keep_chosen_mode(&self, thread_id: &str, mode: &str, now: i64) -> Result<(), String> {
        self.set_thread_mode(thread_id, mode, now)?;
        self.conn
            .query_row(
                "UPDATE threads SET mode_named=1 WHERE id=?1 AND mode=?2 RETURNING id",
                params![thread_id, mode],
                |_| Ok(()),
            )
            .map_err(|e| format!("could not keep the chosen mode: {e}"))?;
        self.independent_access_choice(thread_id, mode)?;
        self.forget_side_choice(thread_id)?;
        self.forget_waiting_modes(thread_id)
    }

    fn forget_waiting_modes(&self, thread_id: &str) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE queued SET mode = NULL WHERE thread_id = ?1 AND mode IS NOT NULL",
                [thread_id],
            )
            .map(|_| ())
            .map_err(|e| format!("could not update the waiting messages: {e}"))
    }

    pub(crate) fn waiting_modes(&self, thread_id: &str) -> Result<Vec<String>, String> {
        self.conn
            .prepare_cached("SELECT DISTINCT mode FROM queued WHERE thread_id = ?1 AND mode IS NOT NULL")
            .and_then(|mut query| query.query_map([thread_id], |row| row.get(0))?.collect())
            .map_err(|e| format!("could not read the modes of waiting messages: {e}"))
    }

    fn forget_these_waiting_modes(&self, thread_id: &str, modes: &[String]) -> Result<(), String> {
        for mode in modes {
            self.conn
                .execute(
                    "UPDATE queued SET mode = NULL WHERE thread_id = ?1 AND mode = ?2",
                    [thread_id, mode],
                )
                .map_err(|e| format!("could not update the waiting messages: {e}"))?;
        }
        Ok(())
    }

    pub(crate) fn set_mode_before_move(&self, thread_id: &str, mode: &str, now: i64) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE threads SET pre_move_named = pre_move_named AND pre_move_mode IS ?1, pre_move_mode = ?1, updated_at = ?2 WHERE id = ?3",
                params![mode, now, thread_id],
            )
            .map_err(|e| format!("could not update the mode before a move: {e}"))?;
        Ok(())
    }

    pub fn set_thread_model(&self, thread_id: &str, model: &str, now: i64) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE threads SET model = ?1, updated_at = ?2 WHERE id = ?3",
                params![model, now, thread_id],
            )
            .map_err(|e| format!("could not update thread model: {e}"))?;
        Ok(())
    }

    /// Saves a thread's effort, or that it has none.
    pub fn set_thread_effort(&self, thread_id: &str, effort: Option<&str>, now: i64) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE threads SET effort = ?1, updated_at = ?2 WHERE id = ?3",
                params![effort, now, thread_id],
            )
            .map_err(|e| format!("could not update thread effort: {e}"))?;
        Ok(())
    }

    /// Saves the switches chosen for a thread, each on or off.
    pub fn set_thread_switches(&self, thread_id: &str, switches: &Switches, now: i64) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE threads SET switches = ?1, updated_at = ?2 WHERE id = ?3",
                params![switches_column(switches), now, thread_id],
            )
            .map_err(|e| format!("could not update thread switches: {e}"))?;
        Ok(())
    }

    /// Records the session the harness gave a thread. A session is one
    /// thread's alone within its harness instance, so any other thread in the
    /// same instance on this ID loses it: that harness has given the ID out
    /// again, and what it now holds under it is this thread's. Other instances
    /// may independently use the same session ID without colliding.
    pub fn set_harness_session_id(&self, thread_id: &str, session_id: &str) -> Result<(), String> {
        let (instance_id, continuation_key) = self.thread_session_scope(thread_id)?;
        self.set_harness_session_id_for_peers(
            thread_id,
            session_id,
            &[instance_id.as_str()],
            continuation_key.as_deref(),
        )
    }

    /// Records the session the harness gave a thread across a peer group of
    /// instances sharing `continuation_key`.
    pub fn set_harness_session_id_for_peers(
        &self,
        thread_id: &str,
        session_id: &str,
        peer_instances: &[&str],
        continuation_key: Option<&str>,
    ) -> Result<(), String> {
        self.register_session(thread_id, session_id, peer_instances, continuation_key, false, false)
    }

    pub(crate) fn register_session(
        &self,
        thread_id: &str,
        session_id: &str,
        peer_instances: &[&str],
        continuation_key: Option<&str>,
        native_fork: bool,
        needs_handoff: bool,
    ) -> Result<(), String> {
        let both = self
            .conn
            .unchecked_transaction()
            .map_err(|e| format!("could not store harness session id: {e}"))?;
        if native_fork
            && self
                .settle_side(thread_id, true)
                .map_err(|e| format!("could not record the Side session: {e}"))?
        {
            self.clear_needs_handoff(thread_id)?;
        } else if native_fork {
            let saved = both
                .execute(
                    "UPDATE thread_forks SET native=1 WHERE thread_id=?1 AND native=0
                     AND EXISTS(SELECT 1 FROM threads WHERE id=?1 AND copy_id IS NULL AND handoff_kind='fork')",
                    [thread_id],
                )
                .map_err(|e| format!("could not record the fork session: {e}"))?;
            if saved != 1 {
                return Err("The fork no longer matches the requested session.".into());
            }
            self.clear_needs_handoff(thread_id)?;
        }
        if needs_handoff {
            self.mark_handoff_in_transaction(thread_id, HandoffKind::Harness, None)?;
        }
        let (instance_id, stored_ck) = self.thread_session_scope(thread_id)?;
        let effective_ck = continuation_key.or(stored_ck.as_deref());
        let mut effective_peers: Vec<&str> = peer_instances.to_vec();
        if !effective_peers.contains(&instance_id.as_str()) {
            effective_peers.push(instance_id.as_str());
        }

        for instance in &effective_peers {
            self.check_session_resume(instance, effective_ck, session_id)
                .map_err(|error| error.message().to_owned())?;
        }

        {
            let mut args: Vec<SqlValue> = vec![
                SqlValue::Text(session_id.to_string()),
                SqlValue::Text(thread_id.to_string()),
            ];
            let start = args.len() + 1;
            for &inst in &effective_peers {
                args.push(SqlValue::Text(inst.to_string()));
            }
            let mut scope_clause = format!(
                "COALESCE(session_instance, harness_instance) IN ({})",
                placeholders(start, effective_peers.len())
            );
            if let Some(ck) = effective_ck.filter(|s| !s.is_empty()) {
                args.push(SqlValue::Text(ck.to_string()));
                let _ = write!(scope_clause, " OR session_continuation_key = ?{}", args.len());
            }
            let sql = format!(
                "UPDATE threads SET harness_session_id = '', access_session_id = NULL \
                 WHERE harness_session_id = ?1 AND id <> ?2 AND ({scope_clause})"
            );
            self.conn
                .execute(&sql, params_from_iter(args.iter()))
                .map_err(|e| format!("could not store harness session id: {e}"))?;
        }

        {
            let mut args: Vec<SqlValue> = vec![SqlValue::Text(session_id.to_string())];
            let start = args.len() + 1;
            for &inst in &effective_peers {
                args.push(SqlValue::Text(inst.to_string()));
            }
            let mut scope_clause = format!("harness_instance IN ({})", placeholders(start, effective_peers.len()));
            if let Some(ck) = effective_ck.filter(|s| !s.is_empty()) {
                args.push(SqlValue::Text(ck.to_string()));
                let _ = write!(scope_clause, " OR continuation_key = ?{}", args.len());
            }
            let sql = format!("DELETE FROM ignored_sessions WHERE harness_session_id = ?1 AND ({scope_clause})");
            self.conn
                .execute(&sql, params_from_iter(args.iter()))
                .map_err(|e| format!("could not store harness session id: {e}"))?;
        }

        self.conn
            .execute(
                "INSERT INTO ignored_sessions (harness_instance, harness_session_id, reason, created_at, continuation_key) \
                 SELECT COALESCE(session_instance, harness_instance), harness_session_id, 'replaced', strftime('%s', 'now'), \
                        COALESCE(?3, session_continuation_key) \
                 FROM threads \
                 WHERE id = ?1 AND harness_session_id IS NOT NULL AND harness_session_id NOT IN ('', ?2) \
                 ON CONFLICT(harness_instance, harness_session_id) DO UPDATE SET \
                     continuation_key = COALESCE(excluded.continuation_key, ignored_sessions.continuation_key) \
                 WHERE ignored_sessions.reason <> 'scheduled'",
                params![thread_id, session_id, effective_ck],
            )
            .map_err(|e| format!("could not store harness session id: {e}"))?;

        if session_id.is_empty() {
            self.conn
                .execute(
                    "UPDATE threads SET harness_session_id = ?1, access_session_id = NULL, \
                     session_continuation_key = COALESCE(?2, session_continuation_key) \
                     WHERE id = ?3",
                    params![session_id, continuation_key, thread_id],
                )
                .map_err(|e| format!("could not store harness session id: {e}"))?;
        } else {
            self.conn
                .execute(
                    "UPDATE threads SET harness_session_id = ?1, \
                     access_session_id = CASE WHEN access_session_id = ?1 THEN ?1 END, \
                     session_instance = COALESCE(session_instance, harness_instance), \
                     session_continuation_key = COALESCE(?2, session_continuation_key) \
                     WHERE id = ?3",
                    params![session_id, continuation_key, thread_id],
                )
                .map_err(|e| format!("could not store harness session id: {e}"))?;
        }
        both.commit()
            .map_err(|e| format!("could not store harness session id: {e}"))
    }

    /// Gives a thread the title `by` wrote, and says whether it took it. A
    /// harness's title for its session never replaces one a Model or the
    /// person wrote. Only a harness's title is activity of the thread: one
    /// the person or a Model wrote leaves the thread where it is in the list.
    pub fn set_thread_title(&self, thread_id: &str, title: &str, by: TitleBy, now: i64) -> Result<bool, String> {
        let safe_title = super::strip_base64_png_payloads(title);
        if by == TitleBy::Harness {
            return self.all_or_none("save the harness title", || {
                let recordable = super::can_record_scope(title);
                let adopted = self
                    .conn
                    .query_row(
                        "SELECT title_through_turn FROM threads WHERE id=?1 AND title=?2 \
                         AND title_by IS NULL AND NOT needs_history",
                        params![thread_id, safe_title.as_ref()],
                        |row| row.get(0),
                    )
                    .optional()
                    .map_err(|e| format!("could not read the source of the title: {e}"))?;
                let changed = self
                    .conn
                    .execute(
                        "UPDATE threads SET title = ?1, title_by = 'harness', updated_at = ?2, \
                             title_through_turn = CASE WHEN ?4 THEN title_through_turn END \
                         WHERE id = ?3 AND COALESCE(title_by, 'harness') = 'harness'",
                        params![safe_title.as_ref(), now, thread_id, recordable],
                    )
                    .map_err(|e| format!("could not update thread title: {e}"))?;
                if changed > 0
                    && recordable
                    && let Some(source) = adopted
                {
                    self.save_title_source(thread_id, source)?;
                }
                Ok(changed > 0)
            });
        }
        let changed = self
            .conn
            .execute(
                "UPDATE threads SET title = ?1, title_by = ?2 WHERE id = ?3",
                params![safe_title.as_ref(), by.as_str(), thread_id],
            )
            .map_err(|e| format!("could not update thread title: {e}"))?;
        Ok(changed > 0)
    }

    fn save_title_source(&self, thread: &str, source: Option<i64>) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE threads SET title_through_turn=?2 WHERE id=?1",
                params![thread, source],
            )
            .map_err(|e| format!("could not save the source of the title: {e}"))?;
        Ok(())
    }

    pub(crate) fn title_source_known(&self, thread: &str) -> Result<bool, String> {
        self.conn
            .query_row(
                "SELECT title_through_turn IS NOT NULL FROM threads WHERE id=?1",
                [thread],
                |row| row.get(0),
            )
            .map_err(|e| format!("could not check the source of the title: {e}"))
    }

    pub(crate) fn set_model_title(
        &self,
        thread: &str,
        title: &str,
        through_turn: Option<u64>,
        now: i64,
    ) -> Result<bool, String> {
        self.all_or_none("save the generated title", || {
            let previous = self
                .conn
                .query_row(
                    "SELECT title_through_turn FROM threads WHERE id=?1 AND title=?2",
                    params![thread, super::strip_base64_png_payloads(title).as_ref()],
                    |row| row.get::<_, Option<i64>>(0),
                )
                .optional()
                .map_err(|e| format!("could not read the source of the title: {e}"))?;
            let source = previous.unwrap_or_else(|| through_turn.and_then(|turn| i64::try_from(turn).ok()));
            let written = self.set_thread_title(thread, title, TitleBy::Model, now)?;
            if written {
                self.save_title_source(thread, source)?;
            }
            Ok(written)
        })
    }

    /// A thread's title and who wrote it.
    pub fn thread_title(&self, thread_id: &str) -> Result<Option<(String, Option<TitleBy>)>, String> {
        self.conn
            .query_row(
                "SELECT title, title_by FROM threads WHERE id = ?1",
                params![thread_id],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?)),
            )
            .optional()
            .map(|row| row.map(|(title, by)| (title, TitleBy::from_column(by.as_deref()))))
            .map_err(|e| format!("could not read thread title: {e}"))
    }

    /// Marks a thread unread, or read, and says whether that changed it.
    pub fn set_thread_unread(&self, thread_id: &str, unread: bool) -> Result<bool, String> {
        let changed = self
            .conn
            .execute(
                "UPDATE threads SET unread = ?2 WHERE id = ?1 AND unread <> ?2",
                params![thread_id, unread],
            )
            .map_err(|e| format!("could not mark the thread read or unread: {e}"))?;
        Ok(changed > 0)
    }

    pub(crate) fn threads_for_instances(&self, ids: &HashSet<String>) -> Result<Vec<String>, String> {
        let ids = serde_json::to_string(ids).map_err(|e| e.to_string())?;
        let failed = |e| format!("could not read threads for renamed harnesses: {e}");
        self.conn
            .prepare("SELECT id FROM threads WHERE harness_instance IN (SELECT value FROM json_each(?1))")
            .map_err(failed)?
            .query_map([ids], |r| r.get(0))
            .map_err(failed)?
            .collect::<Result<_, _>>()
            .map_err(failed)
    }

    pub(crate) fn take_list_changes(&self) -> Result<HashSet<String>, String> {
        let failed = |e| format!("could not read thread list changes: {e}");
        self.conn
            .prepare("DELETE FROM changed_threads RETURNING id")
            .map_err(failed)?
            .query_map([], |r| r.get(0))
            .map_err(failed)?
            .collect::<Result<_, _>>()
            .map_err(failed)
    }

    pub(crate) fn changed_threads(&self, ids: &HashSet<String>) -> Result<Vec<ThreadSummary>, String> {
        let ids = serde_json::to_string(ids).map_err(|e| e.to_string())?;
        self.thread_summaries(
            "t.id IN (
                SELECT value FROM json_each(?1)
                UNION
                SELECT child.child_thread FROM tasks live
                JOIN task_groups parent ON parent.id=live.group_id
                JOIN tasks child ON child.group_id=live.group_id
                WHERE live.ended_at IS NULL AND parent.delivery='collecting'
                  AND parent.parent_thread IN (SELECT value FROM json_each(?1))
                  AND child.child_thread IS NOT NULL
             )",
            params![ids, -1, 0],
        )
    }

    pub fn list_threads(&self) -> Result<Vec<ThreadSummary>, String> {
        self.thread_summaries("1", params![-1, 0])
    }

    pub(super) fn prepare_thread_summaries(&self, filter: &str) -> Result<rusqlite::Statement<'_>, String> {
        let last_reply = forks::LAST_REPLY;
        let result_on_hold = format!(
            "EXISTS (SELECT 1 FROM {} AND {})",
            returns::HELD_RESULTS,
            returns::OWNER_ENDED
        );
        self.conn
            .prepare(&format!(
                "SELECT t.id, t.title, t.cwd, t.model, t.created_at, t.updated_at, \
                        (SELECT COUNT(*) FROM turns WHERE thread_id = t.id), \
                        (SELECT state FROM turns WHERE thread_id = t.id AND turn_number=activity.turn_number), \
                        EXISTS (SELECT 1 FROM requests WHERE thread_id = t.id AND state = 'waiting'), \
                        t.mode, t.archived, t.effort, \
                        EXISTS (SELECT 1 FROM subagents WHERE thread_id = t.id AND state = 'working'), \
                        (SELECT COUNT(*) FROM subagents WHERE thread_id = t.id), \
                        t.harness_instance, t.harness_name, t.unread, \
                        COALESCE(p.parent_thread,g.parent_thread) AS parent_thread,
                        COALESCE(p.parent_turn,g.parent_turn) AS parent_turn,
                        COALESCE(p.group_id,a.group_id) AS group_id,
                        COALESCE(p.task_id,a.id) AS task_id,
                        COALESCE(p.limited_to,a.limited_to) AS limited_to, p.child_thread IS NOT NULL AS independent,
                        t.mode AS child_mode,
                        COALESCE(p.fleet,(SELECT summary FROM fleet_inbox WHERE task=a.id)) AS fleet,
                        t.project_id, t.project_choices, t.rowid AS list_order,
                        EXISTS (SELECT 1 FROM queued WHERE thread_id = t.id AND state = 'queued') AS has_queued,
                        {last_reply} AS last_reply, f.source, f.boundary, f.message, f.before, f.native,
                        c.id AS copy_id, c.details->>'$.working.path' AS copy_path,
                        coalesce(c.branch,c.details->>'$.git.branch') AS copy_branch, c.details->>'$.source.path' AS copy_source,
                        c.details->>'$.start.recovery-point' AS copy_recovery,
                        json_extract(c.setup,'$') IS 'removed' AS copy_removed,
                        s.parent AS side_parent,s.parent_turn AS side_turn,s.independent AS side_independent,s.context AS side_context,
                        t.finished, {result_on_hold} AS result_on_hold,
                        EXISTS(SELECT 1 FROM project_conversations pc
                            WHERE pc.project=t.project_id AND pc.thread=t.id) AS conversation,
                        activity.turn_number AS current_turn, a.system_copy,
                        CASE WHEN a.ended_at IS NOT NULL THEN a.state END AS copy_end,
                        t.archived AND EXISTS(SELECT 1 FROM meta WHERE key='thread_departure:'||t.id) AS moved_away
                 FROM threads t
                 JOIN thread_activity activity ON activity.thread_id=t.id
                 LEFT JOIN thread_sides s ON s.child=t.id
                 LEFT JOIN promotions p ON p.child_thread=t.id
                 LEFT JOIN tasks a ON p.child_thread IS NULL AND a.child_thread=t.id AND a.child_turn=(
                     SELECT MAX(child_turn) FROM tasks WHERE child_thread=t.id
                 )
                 LEFT JOIN task_groups g ON g.id=a.group_id
                 LEFT JOIN shared_copy_folders w ON w.thread=t.id AND w.cwd=t.cwd
                 LEFT JOIN project_copies c ON c.id=coalesce(t.copy_id,w.copy_id,CASE WHEN instr(t.cwd,'/copies/c-') THEN
                    (SELECT id FROM project_copies WHERE json_extract(setup,'$')='removed' AND
                     (t.cwd=details->>'$.working.path' OR instr(t.cwd,(details->>'$.working.path')||'/')=1)) END)
                 LEFT JOIN thread_forks f ON f.thread_id=t.id
                 WHERE {filter} \
                 ORDER BY t.updated_at DESC, t.rowid DESC \
                 LIMIT ? OFFSET ?"
            ))
            .map_err(|e| format!("could not prepare thread page query: {e}"))
    }

    fn thread_summaries(&self, filter: &str, params: impl rusqlite::Params) -> Result<Vec<ThreadSummary>, String> {
        let mut stmt = self.prepare_thread_summaries(filter)?;
        let rows = stmt
            .query_map(params, |r| {
                let turn_state = r
                    .get::<_, Option<String>>(7)?
                    .map_or(ThreadState::Idle, ThreadState::from);
                let subagent_working: bool = r.get(12)?;
                let working = turn_state == ThreadState::Working || subagent_working;
                let state = if working { ThreadState::Working } else { turn_state };
                Ok(ThreadSummary {
                    moved_away: r.get("moved_away")?,
                    conversation: r.get("conversation")?,
                    current_turn: r.get::<_, Option<i64>>("current_turn")?.map(|n| n as u64),
                    copy: thread_copy_row(r)?,
                    order: r.get("list_order")?,
                    queued: r.get("has_queued")?,
                    last_reply: r.get::<_, Option<i64>>("last_reply")?.map(|n| n as u64),
                    fork: forks::origin(r)?,
                    project: r.get("project_id")?,
                    project_choices: r
                        .get::<_, Option<String>>("project_choices")?
                        .map_or_default(|ids| ids.split(',').map(str::to_string).collect()),
                    side: sides::origin(r)?,
                    parent: r
                        .get::<_, Option<String>>("parent_thread")?
                        .map(|_| task_parent(r))
                        .transpose()?,
                    archived: r.get(10)?,
                    finished: r.get("finished")?,
                    id: r.get(0)?,
                    title: r.get(1)?,
                    cwd: r.get(2)?,
                    harness_instance: r.get(14)?,
                    harness_name: r.get(15)?,
                    model: r.get(3)?,
                    effort: r.get(11)?,
                    started: r.get(4)?,
                    updated: r.get(5)?,
                    turns: r.get::<_, i64>(6)? as u64,
                    state,
                    working,
                    waiting: r.get(8)?,
                    result_on_hold: r.get("result_on_hold")?,
                    mode: r.get(9)?,
                    subagents: r.get::<_, i64>(13)? as u64,
                    unread: r.get(16)?,
                })
            })
            .map_err(|e| format!("could not query thread page: {e}"))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| format!("could not read thread page row: {e}"))?);
        }
        Ok(out)
    }

    pub(crate) fn finish_thread(&self, thread: &str, turns: u64, finished: bool) -> Result<bool, String> {
        let Ok(turns) = i64::try_from(turns) else {
            return Ok(false);
        };
        self.conn
            .execute(
                &format!(
                    "UPDATE threads SET finished=?3 WHERE id=?1 AND NOT archived AND finished<>?3
                 AND (SELECT COUNT(*) FROM turns WHERE thread_id=?1)=?2
                 AND ({})",
                    idle_branch("root_asks")
                ),
                params![thread, turns, finished],
            )
            .map(|n| n == 1)
            .map_err(|e| format!("Could not save the thread’s finished state. {e}"))
    }

    /// Returns the parent and group IDs of reports cancelled while independent children still work.
    pub fn archive_thread(&self, thread: &str, archived: bool) -> Result<Vec<(String, String)>, String> {
        self.all_or_none("archive thread", || {
            let mut promoted = Vec::new();
            if archived {
                promoted = self.mark_tasks_stopped(Some(thread), None, None)?;
                self.conn.execute(
                    &format!("{THREAD_ROOT} {ATTACHED_BRANCH} UPDATE threads SET waits_stopped=1 WHERE id IN (SELECT child FROM branch)"),
                    params![thread,None::<i64>],
                ).map_err(|e| format!("could not stop the children's waits: {e}"))?;
            }
            self.conn
                .execute(
                    "UPDATE threads SET archived = ?2 WHERE id = ?1",
                    params![thread, archived],
                )
                .map_err(|e| format!("could not archive thread: {e}"))?;
            Ok(promoted)
        })
    }

    /// Returns `true` if `thread` is archived or no longer exists.
    pub fn is_thread_archived(&self, thread: &str) -> Result<bool, String> {
        let archived: Option<bool> = self
            .conn
            .query_row("SELECT archived FROM threads WHERE id = ?1", params![thread], |r| {
                r.get(0)
            })
            .optional()
            .map_err(|e| format!("could not read archived state: {e}"))?;
        Ok(archived.unwrap_or(true))
    }

    /// Deletes a thread, and remembers its harness session and its
    /// subagents' sessions as deleted in the same transaction, so a listing
    /// of the harness's sessions taken before the delete never brings them
    /// back as threads.
    pub fn delete_thread(&self, thread: &str, now: i64) -> Result<Vec<(String, TaskSummary)>, String> {
        self.all_or_none("delete thread", || {
            let failed = |e| format!("could not read the deleted thread’s assignments: {e}");
            let assignments: String = self.conn.query_row(
                "SELECT json_group_array(id) FROM (
                    SELECT t.id FROM tasks t JOIN task_groups g ON g.id=t.group_id
                    WHERE EXISTS (SELECT 1 FROM work_overlaps w JOIN turns p ON p.id=w.turn_id
                            WHERE w.task=t.id AND p.thread_id=?1)
                        OR g.delivery<>'held' AND (t.child_thread=?1 OR
                        (t.position=0 AND EXISTS(SELECT 1 FROM task_messages m WHERE m.group_id=g.id
                            AND ?1 IN (m.sender,m.recipient,m.origin))))
                    ORDER BY t.child_turn
                )", [thread], |row| row.get(0),
            ).map_err(failed)?;
            self.conn
                .execute("DELETE FROM meta WHERE key IN (SELECT 'queued_folder:' || id FROM queued WHERE thread_id=?1)", [thread])
                .map_err(|e| format!("could not forget the thread's queued folders: {e}"))?;
            self.conn
                .execute(
                    "INSERT INTO ignored_sessions (harness_instance, harness_session_id, reason, created_at, thread_id, continuation_key) \
                     SELECT COALESCE(session_instance, harness_instance), harness_session_id, 'deleted', ?2, NULL, session_continuation_key \
                     FROM threads \
                     WHERE id = ?1 AND harness_session_id IS NOT NULL AND harness_session_id <> '' \
                     ON CONFLICT(harness_instance, harness_session_id) DO UPDATE SET \
                         reason = 'deleted', \
                         thread_id = NULL, \
                         continuation_key = COALESCE(excluded.continuation_key, ignored_sessions.continuation_key)",
                    params![thread, now],
                )
                .map_err(|e| format!("could not delete thread: {e}"))?;
            self.conn
                .execute(
                    "INSERT INTO ignored_sessions (harness_instance, harness_session_id, reason, created_at, thread_id, continuation_key) \
                     SELECT s.harness_instance, \
                            s.harness_session_id, \
                            'deleted', \
                            ?2, \
                            NULL, \
                            CASE \
                                WHEN s.harness_instance = COALESCE(t.session_instance, t.harness_instance) \
                                THEN t.session_continuation_key \
                                ELSE NULL \
                            END \
                     FROM subagents s JOIN threads t ON t.id = s.thread_id \
                     WHERE s.thread_id = ?1 AND s.harness_session_id <> '' \
                     ON CONFLICT(harness_instance, harness_session_id) DO UPDATE SET \
                         reason = 'deleted', \
                         thread_id = NULL, \
                         continuation_key = COALESCE(excluded.continuation_key, ignored_sessions.continuation_key)",
                    params![thread, now],
                )
                .map_err(|e| format!("could not delete thread: {e}"))?;
            self.conn
                .execute(
                    "UPDATE ignored_sessions SET reason = 'deleted', thread_id = NULL WHERE thread_id = ?1",
                    params![thread],
                )
                .map_err(|e| format!("could not delete thread: {e}"))?;
            self.conn
                .execute(
                    "UPDATE launch_requests SET preparing_copy=NULL WHERE caller=?1 AND preparing_copy IS NOT NULL",
                    [thread],
                )
                .map_err(|e| format!("could not release the thread's reserved copies: {e}"))?;
            self.conn.execute(
                "UPDATE tasks SET progress_turn=NULL,deleted_prompt_may_have_been_sent=(
                    SELECT d.prompt_may_have_been_sent FROM task_dispatch d WHERE d.task=tasks.id
                ),retained_goal_denial=retained_goal_denial OR EXISTS (
                    SELECT 1 FROM declined_assignments WHERE task=tasks.id
                ) WHERE child_thread=?1",
                [thread],
            ).map_err(|e| format!("could not preserve the assignment's dispatch history: {e}"))?;
            self.conn.execute(
                "UPDATE fleet_inbox SET deleted_child=json_object('thread',t.child_thread,'turn',t.child_turn),
                    independent=EXISTS (SELECT 1 FROM promotions p WHERE p.child_thread=t.child_thread)
                 FROM tasks t WHERE fleet_inbox.task=t.id AND t.child_thread=?1 AND t.ended_at IS NOT NULL",
                [thread],
            ).map_err(failed)?;
            self.keep_unknown_stops(thread)?;
            self.conn
                .execute("DELETE FROM threads WHERE id = ?1", params![thread])
                .map_err(|e| format!("could not delete thread: {e}"))?;
            self.forget_recovery_thread(thread)?;
            self.conn.prepare_cached(&format!(
                "SELECT g.parent_thread,{TASK_COLUMNS} FROM json_each(?1) deleted
                 CROSS JOIN tasks t ON t.id=deleted.value JOIN task_groups g ON g.id=t.group_id
                 ORDER BY deleted.key"
            )).map_err(failed)?
                .query_map([assignments], |row| Ok((row.get(0)?, task_summary(row)?)))
                .map_err(failed)?
                .collect::<Result<Vec<_>,_>>().map_err(failed)
                .and_then(|tasks| self.with_changes(tasks))
        })
    }

    pub fn get_thread(&self, thread_id: &str) -> Result<Option<ThreadRecord>, String> {
        self.get_thread_turns(thread_id, 0, u64::MAX)
    }

    pub(crate) fn resume_starts(&self, thread: &str, count: u64) -> Result<(u64, Option<u64>, Option<u64>), String> {
        self.conn
            .query_row(
                "WITH recent AS (
                     SELECT turn_number FROM turns WHERE thread_id=?1 ORDER BY turn_number DESC LIMIT ?2
                 ), live AS (
                     SELECT turn_number FROM turns WHERE thread_id=?1 AND state='working'
                     UNION ALL SELECT turn_number FROM subagents WHERE thread_id=?1 AND state='working'
                     UNION ALL SELECT turn_number FROM requests INDEXED BY waiting_requests
                               WHERE thread_id=?1 AND state='waiting'
                     UNION ALL SELECT turn_number FROM queued WHERE thread_id=?1 AND state='queued'
                 )
                 SELECT COALESCE((SELECT MIN(turn_number) FROM recent),0), MIN(turn_number),
                        (SELECT turn_number FROM thread_activity WHERE thread_id=?1) FROM live",
                params![thread, count as i64],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)? as u64,
                        r.get::<_, Option<i64>>(1)?.map(|n| n as u64),
                        r.get::<_, Option<i64>>(2)?.map(|n| n as u64),
                    ))
                },
            )
            .map_err(|e| format!("could not find the first turns to resume: {e}"))
    }

    /// The number of a thread's newest turn before turn `before`, if it has
    /// one.
    pub fn turn_before(&self, thread_id: &str, before: u64) -> Result<Option<u64>, String> {
        let before = i64::try_from(before).unwrap_or(i64::MAX);
        self.conn
            .query_row(
                "SELECT MAX(turn_number) FROM turns WHERE thread_id = ?1 AND turn_number < ?2",
                params![thread_id, before],
                |r| r.get::<_, Option<i64>>(0),
            )
            .map(|turn| turn.and_then(|turn| u64::try_from(turn).ok()))
            .map_err(|e| format!("could not query turns: {e}"))
    }

    /// A thread's record with only its turns numbered `first` to `last`.
    pub fn get_thread_turns(&self, thread_id: &str, first: u64, last: u64) -> Result<Option<ThreadRecord>, String> {
        let first = i64::try_from(first).unwrap_or(i64::MAX);
        let last = i64::try_from(last).unwrap_or(i64::MAX);
        struct ThreadHeaderRow {
            needs_history: bool,
            copy: Option<Box<crowbar_protocol::lever::ThreadCopy>>,
            project: Option<String>,
            fork: Option<crowbar_protocol::lever::ForkOrigin>,
            id: String,
            title: String,
            cwd: String,
            harness_instance: String,
            session_instance: Option<String>,
            harness_name: String,
            model: Option<String>,
            mode: String,
            started: i64,
            updated: i64,
            effort: Option<String>,
            switches: Switches,
            snapshot: SnapshotColumns,
        }
        let row: Option<ThreadHeaderRow> = self
            .conn
            .query_row(
                "SELECT t.id, title, t.cwd, harness_instance, session_instance, harness_name, \
                        model, mode, created_at, updated_at, effort, \
                        pre_move_harness_name, pre_move_kind, pre_move_accent, \
                        pre_move_model, pre_move_mode, pre_move_effort, pending_mode_tightened, \
                        f.source, f.boundary, f.message, f.before, f.native, c.id AS copy_id, c.details->>'$.working.path' AS copy_path,
                        coalesce(c.branch,c.details->>'$.git.branch') AS copy_branch, c.details->>'$.source.path' AS copy_source,
                        c.details->>'$.start.recovery-point' AS copy_recovery,
                        json_extract(c.setup,'$') IS 'removed' AS copy_removed, \
                        CASE WHEN project_state IN ('chosen','matched') AND project_choices IS NULL THEN project_id END AS owner, \
                        t.needs_history AND coalesce(t.harness_session_id,'')<>'' AS needs_history, switches \
                 FROM threads t LEFT JOIN thread_forks f ON f.thread_id=t.id
                 LEFT JOIN shared_copy_folders w ON w.thread=t.id AND w.cwd=t.cwd
                 LEFT JOIN project_copies c ON c.id=coalesce(t.copy_id,w.copy_id,CASE WHEN instr(t.cwd,'/copies/c-') THEN
                    (SELECT id FROM project_copies WHERE json_extract(setup,'$')='removed' AND
                     (t.cwd=details->>'$.working.path' OR instr(t.cwd,(details->>'$.working.path')||'/')=1)) END) WHERE t.id = ?1",
                params![thread_id],
                |r| {
                    Ok(ThreadHeaderRow {
                        needs_history: r.get("needs_history")?,
                        copy: thread_copy_row(r)?,
                        project: r.get("owner")?,
                        fork: forks::origin(r)?,
                        id: r.get(0)?,
                        title: r.get(1)?,
                        cwd: r.get(2)?,
                        harness_instance: r.get(3)?,
                        session_instance: r.get(4)?,
                        harness_name: r.get(5)?,
                        model: r.get(6)?,
                        mode: r.get(7)?,
                        started: r.get(8)?,
                        updated: r.get(9)?,
                        effort: r.get(10)?,
                        switches: read_switches(r, "switches")?,
                        snapshot: SnapshotColumns {
                            harness_name: r.get(11)?,
                            kind: r.get(12)?,
                            accent: r.get(13)?,
                            model: r.get(14)?,
                            mode: r.get(15)?,
                            effort: r.get(16)?,
                            mode_tightened: r.get::<_, i64>(17)? != 0,
                        },
                    })
                },
            )
            .optional()
            .map_err(|e| format!("could not query thread: {e}"))?;
        let Some(header) = row else {
            return Ok(None);
        };

        let shared = self.shared_counts(thread_id, first as u64, last as u64)?;
        let mut turn_stmt = self
            .conn
            .prepare(
                "SELECT turn_number, message, shares, reply, state, error, mode, created_at, ended_at, origin, images, documents, delegate,
                        c.file_count, c.incomplete, failure, turns.incomplete, turns.sender
                 FROM live_turns turns LEFT JOIN turn_changes c ON c.turn_id=turns.id AND c.project=(
                     SELECT project_id FROM threads WHERE id=?1 AND archived=0 AND project_choices IS NULL
                     AND project_state IN ('matched','chosen')
                 ) WHERE thread_id = ?1 AND turn_number BETWEEN ?2 AND ?3 ORDER BY turn_number ASC",
            )
            .map_err(|e| format!("could not prepare turns query: {e}"))?;
        let turn_rows = turn_stmt
            .query_map(params![thread_id, first, last], |r| {
                let raw_shares: Option<String> = r.get(2)?;
                let shares = raw_shares
                    .and_then(|s| serde_json::from_str(&s).ok())
                    .unwrap_or_default();
                let raw_images: Option<String> = r.get(10)?;
                let images = raw_images
                    .and_then(|s| serde_json::from_str(&s).ok())
                    .unwrap_or_default();
                let raw_documents: Option<String> = r.get(11)?;
                let documents = raw_documents
                    .and_then(|s| serde_json::from_str(&s).ok())
                    .unwrap_or_default();
                let raw_delegate: Option<String> = r.get(12)?;
                let delegate = raw_delegate.and_then(|s| serde_json::from_str(&s).ok());
                Ok(TurnRecord {
                    turn: r.get::<_, i64>(0)? as u64,
                    changes: match r.get(13)? {
                        Some(files) => Some(crowbar_protocol::lever::ChangeSummary {
                            files,
                            incomplete: r.get(14)?,
                            with_others: shared.get(&(r.get::<_, i64>(0)? as u64)).copied().unwrap_or_default(),
                        }),
                        None => None,
                    },
                    message: r.get(1)?,
                    shares,
                    images,
                    documents,
                    delegate,
                    answer: r.get(3)?,
                    videos: Vec::new(),
                    state: TurnState::from(r.get::<_, String>(4)?),
                    error: r.get(5)?,
                    failure: r
                        .get::<_, Option<String>>(15)?
                        .and_then(|failure| serde_json::from_str(&failure).ok()),
                    incomplete: r.get(16)?,
                    mode: r.get(6)?,
                    started: r.get(7)?,
                    ended: r.get(8)?,
                    origin: r.get::<_, Option<String>>(9)?.map(TurnOrigin::from),
                    sender: Self::read_sender(r, 17)?,
                    acts: Vec::new(),
                    thoughts: Vec::new(),
                    compactions: Vec::new(),
                    requests: Vec::new(),
                    share_requests: Vec::new(),
                    notes: Vec::new(),
                    subagents: Vec::new(),
                    tasks: Vec::new(),
                    steered: Vec::new(),
                    queued: Vec::new(),
                })
            })
            .map_err(|e| format!("could not query turns: {e}"))?;
        let mut turns = Vec::new();
        for row in turn_rows {
            turns.push(row.map_err(|e| format!("could not read turn row: {e}"))?);
        }

        self.attach_tasks(thread_id, first, last, &mut turns)?;

        let mut act_stmt = self
            .conn
            .prepare(
                "SELECT a.turn_number, a.id, a.kind, a.title, a.state,
                        CASE WHEN a.kind='generate_image' AND a.state='done' THEN NULL ELSE a.detail END, a.at, a.seq,
                        g.id, g.mime_type, g.width, g.height, g.provider, g.harness, g.model, g.thread_id, g.thumbnail_sha256
                 FROM acts a LEFT JOIN generated_images g ON g.act_id = a.id
                 WHERE a.thread_id = ?1 AND a.turn_number BETWEEN ?2 AND ?3 ORDER BY a.seq ASC",
            )
            .map_err(|e| format!("could not prepare acts query: {e}"))?;
        let act_rows = act_stmt
            .query_map(params![thread_id, first, last], |r| {
                Ok((
                    r.get::<_, i64>(0)? as u64,
                    ActRecord {
                        generated_image: super::generated_image(self, r, 8)?,
                        viewed_images: Vec::new(),
                        id: r.get(1)?,
                        kind: r.get(2)?,
                        title: r.get(3)?,
                        state: ActState::from(r.get::<_, String>(4)?),
                        detail: r.get(5)?,
                        at: r.get::<_, Option<i64>>(6)?.map(|at| at as u64),
                        seq: r.get::<_, Option<i64>>(7)?.map(|seq| seq as u64),
                    },
                ))
            })
            .map_err(|e| format!("could not query acts: {e}"))?;
        for row in act_rows {
            let (turn_number, act) = row.map_err(|e| format!("could not read act row: {e}"))?;
            if let Some(turn) = turns.iter_mut().find(|t| t.turn == turn_number) {
                turn.acts.push(act);
            }
        }
        self.attach_viewed_images(thread_id, first, last, &mut turns)?;

        let mut thought_stmt = self
            .conn
            .prepare(
                "SELECT turn_number, id, body, at, seq \
                 FROM live_thoughts WHERE thread_id = ?1 AND turn_number BETWEEN ?2 AND ?3 ORDER BY seq ASC",
            )
            .map_err(|e| format!("could not prepare thoughts query: {e}"))?;
        let thought_rows = thought_stmt
            .query_map(params![thread_id, first, last], |r| {
                Ok((
                    r.get::<_, i64>(0)? as u64,
                    ThoughtRecord {
                        id: r.get(1)?,
                        text: r.get(2)?,
                        at: r.get::<_, i64>(3)? as u64,
                        seq: r.get::<_, i64>(4)? as u64,
                    },
                ))
            })
            .map_err(|e| format!("could not query thoughts: {e}"))?;
        for row in thought_rows {
            let (turn_number, thought) = row.map_err(|e| format!("could not read thought row: {e}"))?;
            if let Some(turn) = turns.iter_mut().find(|t| t.turn == turn_number) {
                turn.thoughts.push(thought);
            }
        }

        let mut compaction_stmt = self
            .conn
            .prepare(
                "SELECT turn_number, id, state, started_at, ended_at, at, seq \
                 FROM compactions WHERE thread_id = ?1 AND turn_number BETWEEN ?2 AND ?3 ORDER BY seq ASC",
            )
            .map_err(|e| format!("could not prepare compactions query: {e}"))?;
        let compaction_rows = compaction_stmt
            .query_map(params![thread_id, first, last], |r| {
                Ok((
                    r.get::<_, i64>(0)? as u64,
                    CompactionRecord {
                        id: r.get(1)?,
                        state: crowbar_protocol::lever::CompactionState::from(r.get::<_, String>(2)?),
                        started: r.get(3)?,
                        ended: r.get(4)?,
                        at: r.get::<_, i64>(5)? as u64,
                        seq: r.get::<_, i64>(6)? as u64,
                    },
                ))
            })
            .map_err(|e| format!("could not query compactions: {e}"))?;
        for row in compaction_rows {
            let (turn_number, compaction) = row.map_err(|e| format!("could not read compaction row: {e}"))?;
            if let Some(turn) = turns.iter_mut().find(|t| t.turn == turn_number) {
                turn.compactions.push(compaction);
            }
        }

        for (turn_number, request) in self.requests_in(thread_id, None, first, last)? {
            if let Some(turn) = turns.iter_mut().find(|t| t.turn == turn_number) {
                turn.requests.push(request);
            }
        }

        let mut note_stmt = self
            .conn
            .prepare(
                "SELECT turn_number, id, plain_text, at, activity_seq \
                 FROM notes WHERE thread_id = ?1 AND turn_number BETWEEN ?2 AND ?3 ORDER BY seq ASC",
            )
            .map_err(|e| format!("could not prepare notes query: {e}"))?;
        let note_rows = note_stmt
            .query_map(params![thread_id, first, last], |r| {
                Ok((
                    r.get::<_, i64>(0)? as u64,
                    NoteRecord {
                        id: r.get(1)?,
                        text: r.get(2)?,
                        told: r
                            .get::<_, Option<i64>>(3)?
                            .zip(r.get::<_, Option<i64>>(4)?)
                            .map(|(at, order)| NotePlace {
                                at: at as u64,
                                order: order as u64,
                            }),
                        progress: false,
                    },
                ))
            })
            .map_err(|e| format!("could not query notes: {e}"))?;
        for row in note_rows {
            let (turn_number, note) = row.map_err(|e| format!("could not read note row: {e}"))?;
            if let Some(turn) = turns.iter_mut().find(|t| t.turn == turn_number) {
                turn.notes.push(note);
            }
        }

        let mut sub_stmt = self
            .conn
            .prepare(
                "SELECT turn_number, id, title, state, error, created_at, ended_at, at, seq, parent \
                 FROM subagents WHERE thread_id = ?1 AND turn_number BETWEEN ?2 AND ?3 ORDER BY seq ASC",
            )
            .map_err(|e| format!("could not prepare subagents query: {e}"))?;
        let sub_rows = sub_stmt
            .query_map(params![thread_id, first, last], |r| {
                Ok((
                    r.get::<_, i64>(0)? as u64,
                    SubagentRecord {
                        parent: r.get(9)?,
                        controls: None,
                        id: r.get(1)?,
                        title: r.get(2)?,
                        state: SubagentState::from(r.get::<_, String>(3)?),
                        error: r.get(4)?,
                        started: r.get(5)?,
                        ended: r.get(6)?,
                        at: r.get::<_, Option<i64>>(7)?.map(|at| at as u64),
                        seq: r.get::<_, Option<i64>>(8)?.map(|seq| seq as u64),
                        messages: Vec::new(),
                        acts: Vec::new(),
                    },
                ))
            })
            .map_err(|e| format!("could not query subagents: {e}"))?;
        for row in sub_rows {
            let (turn_number, mut sub) = row.map_err(|e| format!("could not read subagent row: {e}"))?;
            sub.messages = self.subagent_messages(&sub.id)?;
            sub.acts = self.subagent_acts(&sub.id)?;
            if let Some(turn) = turns.iter_mut().find(|t| t.turn == turn_number) {
                turn.subagents.push(sub);
            }
        }
        self.attach_videos(thread_id, first, last, &mut turns)?;

        let mut steer_stmt = self
            .conn
            .prepare("SELECT turn_number, text, shares, at, images, documents, seq, created_at, sender FROM steers WHERE thread_id = ?1 AND turn_number BETWEEN ?2 AND ?3 ORDER BY id ASC")
            .map_err(|e| format!("could not prepare steers query: {e}"))?;
        let steer_rows = steer_stmt
            .query_map(params![thread_id, first, last], |r| {
                let raw_shares: Option<String> = r.get(2)?;
                let raw_images: Option<String> = r.get(4)?;
                let raw_documents: Option<String> = r.get(5)?;
                Ok((
                    r.get::<_, i64>(0)? as u64,
                    SteerRecord {
                        text: r.get(1)?,
                        shares: raw_shares
                            .and_then(|s| serde_json::from_str(&s).ok())
                            .unwrap_or_default(),
                        images: raw_images
                            .and_then(|s| serde_json::from_str(&s).ok())
                            .unwrap_or_default(),
                        documents: raw_documents
                            .and_then(|s| serde_json::from_str(&s).ok())
                            .unwrap_or_default(),
                        at: r.get::<_, i64>(3)? as u64,
                        seq: r.get::<_, i64>(6)? as u64,
                        created_at: r.get(7)?,
                        sender: Self::read_sender(r, 8)?,
                    },
                ))
            })
            .map_err(|e| format!("could not query steers: {e}"))?;
        for row in steer_rows {
            let (turn_number, steer) = row.map_err(|e| format!("could not read steer row: {e}"))?;
            if let Some(turn) = turns.iter_mut().find(|t| t.turn == turn_number) {
                turn.steered.push(steer);
            }
        }

        for (turn_number, queued) in self.queued_in(thread_id, true, first, last)? {
            if let Some(turn) = turns.iter_mut().find(|t| t.turn == turn_number) {
                turn.queued.push(queued);
            }
        }

        let moves = self.thread_moves(thread_id)?;
        let pending_move = build_pending_move(
            header.session_instance.as_deref(),
            &header.harness_instance,
            header.snapshot,
        );
        let working = turns.iter().any(|turn| {
            turn.state == TurnState::Working || turn.subagents.iter().any(|s| s.state == SubagentState::Working)
        });
        Ok(Some(ThreadRecord {
            access_source: self.inherited_access(thread_id)?.and_then(|access| access.0),
            needs_history: header.needs_history,
            copy: header.copy,
            project: header.project,
            fork: header.fork,
            parent: self.task_parent(thread_id)?,
            side: self.side_origin(thread_id)?,
            id: header.id,
            title: header.title,
            cwd: header.cwd,
            harness_instance: header.harness_instance,
            session_instance: header.session_instance,
            harness_name: header.harness_name,
            model: header.model,
            effort: header.effort,
            switches: header.switches,
            mode: header.mode,
            started: header.started,
            updated: header.updated,
            working,
            pending_move,
            moves,
            turns,
        }))
    }
}
