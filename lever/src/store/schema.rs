//! SQLite schema definition and startup crash recovery.

use super::threads::{
    ATTACHED_BRANCH, UNSETTLED_ASSIGNMENT_WORK, assignment_continuations, paused_groups, suppressed_groups_to_stop,
};
use rusqlite::{Connection, ErrorCode, Transaction, TransactionBehavior, params};
use sha2::{Digest, Sha256};
use std::path::Path;

pub(super) const SCHEMA_VERSION: u32 = 79;

/// How a subagent that worked when Lever ended is recorded: as stopped where
/// the person had asked for a Stop, and as interrupted otherwise.
pub(super) const STATE_WHEN_LOST: &str = "CASE WHEN EXISTS (SELECT 1 FROM meta \
     WHERE key = 'stopping_subagent:' || subagents.id) THEN 'stopped' ELSE 'interrupted' END";

pub(super) const TURN_WHEN_LOST: &str = "CASE WHEN EXISTS (SELECT 1 FROM stopping_turns \
     WHERE id=turns.id) THEN 'stopped' ELSE 'interrupted' END";

pub(super) fn end_lost_turns(conn: &Connection, thread: Option<&str>, now: i64) -> Result<(), String> {
    conn.execute(
        &format!(
            "UPDATE turns SET state={TURN_WHEN_LOST}, ended_at=?1,
                resume_after=CASE WHEN resume_after IS NOT NULL
                    AND EXISTS (SELECT 1 FROM stopping_turns WHERE id=turns.id)
                    AND EXISTS (
                        SELECT 1 FROM turns report
                        WHERE report.thread_id=turns.thread_id AND report.turn_number=turns.resume_after
                          AND (report.state='interrupted' OR (report.state='working' AND NOT EXISTS (
                              SELECT 1 FROM stopping_turns WHERE id=report.id))))
                    THEN NULL ELSE resume_after END
             WHERE state='working' AND (thread_id=?2 OR (?2 IS NULL AND id NOT IN (SELECT turn_id FROM resumable_turns)))"
        ),
        params![now, thread],
    )
    .map(drop)
    .map_err(|e| format!("could not end working turns: {e}"))
}

pub(super) fn file_name(version: u32, schema: &str) -> String {
    let digest = format!("{:x}", Sha256::digest(schema));
    format!("lever-v{version}-{}.sqlite", &digest[..8])
}

fn create_if_empty(conn: &Connection) -> rusqlite::Result<()> {
    let tx = Transaction::new_unchecked(conn, TransactionBehavior::Immediate)?;
    if tx.query_row("SELECT NOT EXISTS (SELECT 1 FROM sqlite_master)", [], |r| r.get(0))? {
        tx.execute_batch(SCHEMA)?;
    }
    tx.commit()
}

fn create_lookups(conn: &Connection) -> rusqlite::Result<()> {
    let create = || {
        let tx = Transaction::new_unchecked(conn, TransactionBehavior::Immediate)?;
        tx.execute_batch(LOOKUPS)?;
        tx.commit()
    };
    match create() {
        Err(error) if error.sqlite_error_code() == Some(ErrorCode::DiskFull) => {
            let _ = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)");
            Ok(())
        }
        made => made,
    }
}

/// Whether every index in [`LOOKUPS`] is there. A disk too full for them
/// leaves the database without them until the next start.
pub(super) fn has_lookups(conn: &Connection) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT count(*) = ?2 FROM main.sqlite_master WHERE type = 'index' AND instr(?1, ' EXISTS ' || name || ' ON ')",
        params![LOOKUPS, LOOKUPS.matches("CREATE INDEX ").count() as i64],
        |row| row.get(0),
    )
}

pub(super) fn withdraw_all_waiting(conn: &Connection) -> Result<(), String> {
    conn.execute(
        "UPDATE requests SET state='withdrawn',answer=CASE
             WHEN kind<>?1 THEN answer WHEN answer='delivering' THEN 'uncertain' ELSE 'restarted' END
         WHERE (state='waiting' AND id NOT IN (SELECT request_id FROM held_access))
            OR (kind=?1 AND state='answered' AND answer IN ('submitted','delivering'))",
        [crate::mcp::TOOL_REQUEST_SECRET],
    )
    .map(drop)
    .map_err(|e| format!("could not withdraw waiting requests: {e}"))
}

fn recover_turns_and_requests(conn: &Connection, now: i64) -> Result<(), String> {
    let failed = |e| format!("could not recover turns and requests: {e}");
    let tx = conn.unchecked_transaction().map_err(failed)?;
    end_lost_turns(&tx, None, now)?;
    tx.execute(
        "INSERT INTO notes(id,thread_id,turn_number,raw_json,plain_text,after_turn,seq)
         SELECT m.id,m.thread_id,m.turn_number,'{}',?1,1,
                (SELECT coalesce(max(seq),0) FROM notes WHERE thread_id=m.thread_id)
                  + row_number() OVER (PARTITION BY m.thread_id ORDER BY m.turn_number)
         FROM missing_reminder_notes m",
        ["Lever couldn’t confirm whether this reminder was sent. It won’t be sent again automatically."],
    )
    .map_err(failed)?;
    withdraw_all_waiting(&tx)?;
    if tx
        .prepare(
            "SELECT 1 FROM missing_reminder_notes
             UNION ALL
             SELECT 1 FROM turns t JOIN reminder_attempts a ON a.turn=t.id
             WHERE t.state='working' AND t.id NOT IN (SELECT turn FROM unsent_reminders)
             UNION ALL
             SELECT 1 FROM requests r JOIN turns t USING(thread_id,turn_number)
             JOIN reminder_attempts a ON a.turn=t.id
             WHERE r.state='waiting' AND r.id NOT IN (SELECT request_id FROM held_access)",
        )
        .and_then(|mut query| query.exists([]))
        .map_err(failed)?
    {
        return Err("Lever couldn’t save the outcome of a reminder. Try starting Lever again.".into());
    }
    tx.commit().map_err(failed)
}

pub(super) fn initialize(conn: &Connection, path: &Path, now: i64) -> Result<(), String> {
    let failed = |e| format!("could not initialize database {}: {e}", path.display());
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA synchronous = NORMAL;
         PRAGMA foreign_keys = ON;
         PRAGMA busy_timeout = 5000;",
    )
    .map_err(failed)?;
    create_if_empty(conn).map_err(failed)?;
    create_lookups(conn).map_err(failed)?;
    super::connection::text::prepare(conn).map_err(failed)?;

    conn.execute_batch(&format!(
        "CREATE TEMP TRIGGER keep_departure_archived BEFORE UPDATE OF archived ON main.threads
         WHEN NOT NEW.archived AND EXISTS(SELECT 1 FROM meta WHERE key='thread_departure:'||OLD.id)
         BEGIN
             SELECT RAISE(ABORT,'This conversation moved to a paired machine.');
         END;
         CREATE TEMP TRIGGER keep_pending_delivery BEFORE DELETE ON main.threads
         WHEN EXISTS(SELECT 1 FROM meta WHERE key='thread_delivery:'||OLD.id)
         BEGIN
             SELECT RAISE(ABORT,'Check the receipt for the move before deleting this record.');
         END;
         CREATE TEMP TRIGGER forget_departure AFTER DELETE ON main.threads
         BEGIN
             DELETE FROM meta WHERE key='thread_departure:'||OLD.id;
         END;
         CREATE TEMP TRIGGER leave_auto AFTER UPDATE OF mode,planning_session,pre_move_mode ON main.threads
         WHEN NEW.mode NOT IN ('auto','{0}') OR NEW.planning_session IS NOT NULL
           OR NEW.pre_move_mode NOT IN ('auto','{0}')
         BEGIN
             DELETE FROM meta WHERE key='unreviewed_delegates:'||NEW.id;
         END;
         CREATE TEMP TRIGGER reset_usage AFTER UPDATE OF harness_session_id, session_instance ON main.threads
         WHEN NEW.harness_session_id IS NOT OLD.harness_session_id OR NEW.session_instance IS NOT OLD.session_instance
         BEGIN
             DELETE FROM meta WHERE key='activity_usage:'||NEW.id;
         END;
         CREATE TEMP TRIGGER clear_result_usage AFTER INSERT ON main.turns
         WHEN NEW.state='working'
         BEGIN
             UPDATE meta SET value=CASE json_extract(value,'$.tokens.scope')
                 WHEN 'session' THEN json_remove(value,'$.result_estimate')
                 ELSE json_remove(value,'$.tokens','$.result_estimate') END
             WHERE key='activity_usage:'||NEW.thread_id AND json_valid(value);
         END;
         CREATE TEMP TRIGGER forget_group AFTER DELETE ON main.threads
         BEGIN
             DELETE FROM meta WHERE key='process_group:'||OLD.id;
         END;
         CREATE TEMP TRIGGER forget_usage AFTER DELETE ON main.threads
         BEGIN
             DELETE FROM meta WHERE key='activity_usage:'||OLD.id;
         END;
         CREATE TEMP TRIGGER forget_unreviewed_delegates AFTER DELETE ON main.threads
         BEGIN
             DELETE FROM meta WHERE key IN ('unreviewed_delegates:'||OLD.id, 'received_unreviewed:'||OLD.id);
         END;
         CREATE TEMP TRIGGER task_private_turn AFTER INSERT ON main.requests
         WHEN NEW.kind='{1}' BEGIN
             INSERT OR IGNORE INTO task_input_turns(turn,task)
             SELECT turn,task FROM open_assignment_turns WHERE thread_id=NEW.thread_id AND turn_number=NEW.turn_number;
         END;
         CREATE TEMP TRIGGER closed_private_request AFTER UPDATE OF state ON main.requests
         WHEN OLD.kind='{1}' AND (OLD.state='waiting' OR OLD.answer IN ('submitted','delivering'))
           AND NEW.state<>'waiting' AND NEW.answer NOT IN ('submitted','delivering','provided')
         BEGIN
             INSERT INTO meta(key,value) VALUES('private_outcomes:'||NEW.thread_id, json_array(NEW.id))
             ON CONFLICT(key) DO UPDATE SET value=json_insert(value,'$[#]',NEW.id);
         END;
         CREATE TEMP VIEW stopping_turns AS
         SELECT t.id,t.thread_id,t.turn_number FROM main.turns t JOIN main.meta m ON m.key='stopping_turn:'||t.id
         WHERE t.state='working';
         CREATE TEMP TRIGGER stopping_turn_ended AFTER UPDATE OF state ON main.turns
         WHEN OLD.state='working' AND NEW.state<>'working' BEGIN
             DELETE FROM meta WHERE key='stopping_turn:'||NEW.id;
         END;
         CREATE TEMP TRIGGER forget_private_outcomes AFTER DELETE ON main.threads
         BEGIN
             DELETE FROM meta WHERE key='private_outcomes:'||OLD.id;
         END;",
        crowbar_protocol::lever::AccessMode::AUTO.id(),
        crate::mcp::TOOL_REQUEST_SECRET
    ))
    .map_err(failed)?;
    conn.execute_batch(&format!(
        "CREATE TEMP VIEW ended_root_asks AS
         SELECT id FROM main.root_asks WHERE EXISTS (SELECT 1 FROM meta WHERE key='ended_desktop_ask:'||id);
         CREATE TEMP TRIGGER forget_desktop_end AFTER DELETE ON main.root_asks BEGIN
             DELETE FROM meta WHERE key='ended_desktop_ask:'||OLD.id;
         END;
         CREATE TEMP VIEW pending_root_asks AS
         SELECT rowid AS position, * FROM main.root_asks
         WHERE NOT desktop_ask_ended(id) AND id NOT IN (SELECT id FROM ended_root_asks);
         CREATE TEMP TABLE waiting_shares (thread_id TEXT, turn_number INTEGER, subagent_id TEXT, UNIQUE(thread_id,turn_number,subagent_id));
         CREATE TEMP VIEW pending_requests AS
         SELECT thread_id,turn_number,act_id,subagent_id,NOT request_deferred(id) AS blocking FROM main.requests
         WHERE state='waiting' AND NOT request_ended(id);
         CREATE TEMP VIEW waiting_decisions AS
         SELECT thread_id,turn_number,subagent_id,blocking FROM pending_requests
         UNION ALL SELECT thread_id,turn_number,subagent_id,1 FROM waiting_shares;
         CREATE TEMP VIEW pending_private_inputs AS
         SELECT thread_id,turn_number FROM main.requests
         WHERE kind='{}' AND state='answered' AND answer IN ('submitted','delivering');
         CREATE TEMP VIEW stopped_assignments AS
         SELECT id,ended_at,by_group FROM (
             SELECT t.id,t.ended_at,t.stop_scope,g.stopped OR g.delivery='suppressed' AND NOT g.report_only_stop AS by_group
             FROM tasks t JOIN task_groups g ON g.id=t.group_id
         ) WHERE stop_scope IS NOT NULL OR by_group;
         CREATE TEMP VIEW assignment_inputs AS
         SELECT c.thread_id,c.turn_number,c.state,c.origin,t.id AS task,t.group_id,
             desktop_running(c.thread_id||':'||c.turn_number) AS running,
             EXISTS (SELECT 1 FROM pending_root_asks a WHERE a.thread_id=c.thread_id AND a.turn_number=c.turn_number) AS asking
         FROM task_input_turns d JOIN turns c ON c.id=d.turn JOIN tasks t ON t.id=d.task
         WHERE t.child_thread=c.thread_id AND NOT EXISTS (SELECT 1 FROM promotions WHERE child_thread=c.thread_id);
         CREATE TEMP VIEW live_assignment_inputs AS
         SELECT i.task,i.thread_id,i.turn_number,i.state,i.origin FROM assignment_inputs i
         WHERE i.state='working' OR EXISTS (
            SELECT 1 FROM waiting_decisions q WHERE q.thread_id=i.thread_id AND q.turn_number=i.turn_number
            UNION ALL SELECT 1 FROM pending_private_inputs p WHERE p.thread_id=i.thread_id AND p.turn_number=i.turn_number
            UNION ALL SELECT 1 FROM acts a WHERE a.thread_id=i.thread_id AND a.turn_number=i.turn_number AND a.state='background'
            UNION ALL SELECT 1 FROM subagents s WHERE s.thread_id=i.thread_id AND s.turn_number=i.turn_number
              AND (s.state='working' OR EXISTS (SELECT 1 FROM subagent_acts a WHERE a.subagent_id=s.id AND a.state='background')));
         CREATE TEMP VIEW assignment_continuations AS {};
         CREATE TEMP VIEW tasks_waiting_for_delegates AS SELECT task FROM assignment_continuations WHERE delegated;
         CREATE TEMP VIEW tasks_with_pending_work AS SELECT task FROM assignment_continuations
           WHERE delegated OR was_paused AND (saved_step OR live_step OR paused AND (queued OR due));
         CREATE TEMP VIEW tasks_kept_at_restart AS SELECT task FROM assignment_continuations
           WHERE delegated OR was_paused AND (saved_step OR saved_message OR due);
         CREATE TEMP VIEW paused_groups AS {};
         CREATE TEMP VIEW paused_assignments AS
         SELECT t.id,t.group_id,t.child_thread,t.ended_at FROM tasks t
         WHERE t.group_id IN (SELECT id FROM paused_groups)
           AND (t.ended_at IS NULL OR EXISTS (SELECT 1 FROM live_assignment_inputs i WHERE i.task=t.id)
                OR t.state='interrupted'
                AND EXISTS (SELECT 1 FROM meta WHERE key='pause_interruption:'||t.id))
           AND NOT EXISTS (SELECT 1 FROM promotions WHERE child_thread=t.child_thread);
         CREATE TEMP VIEW assignment_inputs_to_stop AS
         SELECT task AS id,state='working' AND origin IS NOT 'harness' AS whole_thread FROM live_assignment_inputs
         UNION ALL SELECT id,1 FROM paused_assignments WHERE ended_at IS NOT NULL
           AND EXISTS (SELECT 1 FROM meta WHERE key='pause_interruption:'||id);
         CREATE TEMP VIEW assignments_to_stop AS
         SELECT t.id,t.group_id,t.position,t.child_thread,t.child_turn,t.ended_at FROM tasks t
         WHERE (t.ended_at IS NULL OR EXISTS (SELECT 1 FROM assignment_inputs_to_stop i WHERE i.id=t.id))
           AND NOT EXISTS (SELECT 1 FROM promotions WHERE child_thread=t.child_thread)
           AND NOT EXISTS (SELECT 1 FROM fleet_outbox f WHERE f.task=t.id AND f.summary->>'$.independent');
         CREATE TEMP VIEW suppressed_groups_to_stop AS {};
         CREATE TEMP VIEW suppressed_groups_to_refresh AS
         SELECT id FROM task_groups WHERE report_only_stop
             OR within_task IS NOT NULL AND delivery='suppressed' AND NOT stopped;
         CREATE TEMP VIEW assignment_waits AS
         SELECT w.id,w.thread_id,t.id AS task,t.group_id,t.child_turn,w.held,w.pending IS NOT NULL AS due
         FROM waits w JOIN meta m ON m.key='wait_source:'||w.id
             JOIN tasks t ON t.id=m.value AND t.child_thread=w.thread_id
         WHERE NOT EXISTS (SELECT 1 FROM promotions WHERE child_thread=w.thread_id);",
        crate::mcp::TOOL_REQUEST_SECRET,
        assignment_continuations(),
        paused_groups(),
        suppressed_groups_to_stop()
    ))
    .map_err(|e| format!("could not follow the work of delegates: {e}"))?;
    conn.execute_batch(
        "CREATE TEMP TRIGGER interrupted_return AFTER UPDATE OF state ON main.turns
         WHEN NEW.origin='task-result' AND NEW.state='interrupted'
         BEGIN
             UPDATE task_groups SET recovery_version=recovery_version+1
             WHERE parent_thread=NEW.thread_id AND (return_turn=NEW.turn_number OR delivery='delivered'
                 AND EXISTS (SELECT 1 FROM tasks WHERE group_id=task_groups.id AND return_turn=NEW.turn_number));
         END;",
    )
    .map_err(|e| format!("could not track interrupted reports: {e}"))?;

    conn.execute_batch(
        "CREATE TEMP VIEW deferred_markers AS
         SELECT key,value FROM meta WHERE key GLOB 'deferred_steer:*' OR key GLOB 'deferred_wait:*';
         CREATE TEMP TRIGGER revoke_deferred_marker INSTEAD OF DELETE ON deferred_markers BEGIN
             DELETE FROM meta WHERE key=OLD.key;
             SELECT RAISE(ABORT,'Could not revoke the deferred message') WHERE EXISTS (
                 SELECT 1 FROM meta WHERE key=OLD.key);
         END;
         CREATE TEMP TRIGGER turn_quotes_removed AFTER DELETE ON main.turns BEGIN
             DELETE FROM meta WHERE key IN ('turn_quotes:'||OLD.id,'stopping_turn:'||OLD.id,'personal_steer:'||OLD.id);
             DELETE FROM deferred_markers WHERE key='deferred_steer:'||OLD.id OR key='deferred_wait:'||OLD.id||':'||value;
         END;
         CREATE TEMP TRIGGER parked_inputs AFTER UPDATE OF ended_at ON main.tasks
         WHEN OLD.ended_at IS NULL AND NEW.ended_at IS NOT NULL AND NEW.stop_scope IS NULL
           AND NEW.child_thread IS NOT NULL
           AND EXISTS (SELECT 1 FROM meta WHERE key='pause_revision:'||NEW.group_id)
         BEGIN
             INSERT OR IGNORE INTO meta(key,value)
             SELECT 'pause_interruption:'||NEW.id, NEW.id
             WHERE NEW.state='interrupted' AND NEW.group_id IN (SELECT id FROM paused_groups);
             INSERT OR IGNORE INTO meta(key,value)
             SELECT 'queued_assignment:'||id, NEW.id FROM queued
             WHERE thread_id=NEW.child_thread AND state='queued' AND NOT requires_caller AND return_from IS NULL;
         END;
         CREATE TEMP VIEW paused_waits AS
         SELECT * FROM assignment_waits WHERE group_id IN (SELECT id FROM paused_groups);
         CREATE TEMP VIEW assignment_messages AS
         SELECT q.id,q.thread_id,q.turn_number,t.id AS task,t.group_id,t.child_turn FROM queued q
             JOIN meta m ON m.key='queued_assignment:'||q.id
             JOIN tasks t ON t.id=m.value AND t.child_thread=q.thread_id
         WHERE q.state='queued' AND NOT EXISTS (SELECT 1 FROM promotions WHERE child_thread=q.thread_id);
         CREATE TEMP VIEW releasable_inputs AS
         SELECT i.thread_id,i.group_id,i.task,i.key,i.wait_id FROM (
             SELECT thread_id,group_id,task,'wait_source:'||id AS key,id AS wait_id FROM assignment_waits WHERE held IS NULL
             UNION ALL
             SELECT thread_id,group_id,task,'queued_assignment:'||id,NULL FROM assignment_messages q
             WHERE NOT EXISTS (SELECT 1 FROM meta WHERE key='stopping_queued:'||q.id)
         ) i JOIN stopped_assignments s ON s.id=i.task WHERE s.ended_at IS NOT NULL;
         CREATE TEMP TRIGGER release_input INSTEAD OF DELETE ON releasable_inputs BEGIN
             UPDATE waits SET reminder_task=NULL WHERE id=OLD.wait_id AND reminder_task=OLD.task;
             DELETE FROM meta WHERE key=OLD.key;
             SELECT RAISE(ABORT,'Could not release the assignment input') WHERE EXISTS (
                 SELECT 1 FROM meta WHERE key=OLD.key
                 UNION ALL SELECT 1 FROM waits WHERE id=OLD.wait_id AND reminder_task=OLD.task);
         END;
         CREATE TEMP VIEW deferred_steers AS
         SELECT m.key,t.id,t.thread_id,t.turn_number,t.state FROM meta m CROSS JOIN turns t ON t.id=m.value
         WHERE m.key GLOB 'deferred_steer:*' AND m.key='deferred_steer:'||t.id;
         CREATE TEMP VIEW deferred_waits AS
         SELECT w.seq FROM deferred_steers d JOIN waits w ON w.thread_id=d.thread_id
         WHERE d.state NOT IN ('working','stopped')
           AND EXISTS (SELECT 1 FROM meta WHERE key='deferred_wait:'||d.id||':'||w.seq AND value=w.seq);
         CREATE TEMP VIEW deferred_group_holds AS
         SELECT m.key,a.group_id,a.thread_id FROM meta m CROSS JOIN waits w ON w.seq=m.value
             JOIN assignment_waits a ON a.id=w.id
         WHERE m.key GLOB 'deferred_wait:*' AND a.held IS NOT NULL;
         CREATE TEMP TRIGGER forget_steer_waits INSTEAD OF DELETE ON deferred_steers BEGIN
             DELETE FROM deferred_markers WHERE key=OLD.key OR key='deferred_wait:'||OLD.id||':'||value;
         END;
         CREATE TEMP TRIGGER forget_steer_hold AFTER UPDATE OF held ON main.waits BEGIN
             DELETE FROM deferred_markers WHERE key GLOB 'deferred_wait:*' AND value=OLD.seq;
         END;
         CREATE TEMP TRIGGER settle_steer AFTER UPDATE OF state ON main.turns
         WHEN OLD.state='working' AND NEW.state<>'working'
           AND EXISTS (SELECT 1 FROM meta WHERE key='deferred_steer:'||NEW.id)
         BEGIN
             DELETE FROM deferred_steers WHERE id=NEW.id AND NEW.state='stopped';
             INSERT OR IGNORE INTO meta(key,value) SELECT 'personal_steer:'||NEW.id,'1'
             WHERE NEW.state<>'stopped' AND NOT NEW.from_person
               AND EXISTS (SELECT 1 FROM tasks WHERE child_thread=NEW.thread_id);
             DELETE FROM releasable_inputs WHERE thread_id=NEW.thread_id AND NEW.state<>'stopped';
         END;
         CREATE TEMP TRIGGER settle_steer_waits AFTER UPDATE OF waits_stopped ON main.threads BEGIN
             DELETE FROM deferred_steers WHERE thread_id=NEW.id AND (NEW.waits_stopped OR state<>'working');
         END;
         CREATE TEMP VIEW personal_follow_ups AS
         SELECT t.id AS task FROM tasks t JOIN turns a
           ON a.thread_id=t.child_thread AND a.turn_number=t.child_turn WHERE EXISTS (
             SELECT 1 FROM turns m WHERE m.thread_id=t.child_thread AND m.turn_number>=coalesce(a.continues,a.turn_number)
               AND (m.from_person AND m.turn_number>coalesce(a.continues,a.turn_number)
                    OR EXISTS (SELECT 1 FROM meta WHERE key='personal_steer:'||m.id))
               AND m.state<>'stopped' AND NOT EXISTS (SELECT 1 FROM stopping_turns s WHERE s.id=m.id)
             UNION ALL
             SELECT 1 FROM queued q WHERE q.thread_id=t.child_thread AND q.turn_number>=coalesce(a.continues,a.turn_number)
               AND from_person AND state='queued'
               AND NOT EXISTS (SELECT 1 FROM meta WHERE key='stopping_queued:'||q.id));
         CREATE TEMP TRIGGER release_settled_inputs AFTER UPDATE OF ended_at ON main.tasks
         WHEN OLD.ended_at IS NULL AND NEW.ended_at IS NOT NULL AND NEW.child_thread IS NOT NULL
           AND EXISTS (SELECT 1 FROM stopped_assignments WHERE id=NEW.id)
           AND EXISTS (SELECT 1 FROM personal_follow_ups WHERE task=NEW.id)
         BEGIN
             DELETE FROM releasable_inputs WHERE task=NEW.id;
         END;
         CREATE TEMP VIEW stopping_messages AS
         SELECT id,thread_id FROM queued WHERE id IN (SELECT value FROM meta WHERE key GLOB 'stopping_queued:*');
         CREATE TEMP TABLE stopped_group_inputs (
             thread_id TEXT NOT NULL, turn_number INTEGER NOT NULL, queued_id TEXT, group_id TEXT NOT NULL
         );
         CREATE TEMP TRIGGER remember_stopped_message AFTER INSERT ON stopped_group_inputs
         WHEN NEW.queued_id IS NOT NULL BEGIN
             INSERT OR IGNORE INTO meta(key,value) VALUES ('stopping_queued:'||NEW.queued_id,NEW.queued_id);
             SELECT RAISE(ABORT,'Could not record the message Stop') WHERE NOT EXISTS (
                 SELECT 1 FROM meta WHERE key='stopping_queued:'||NEW.queued_id AND value=NEW.queued_id);
         END;
         CREATE TEMP TABLE stopped_group_waits (id TEXT PRIMARY KEY) WITHOUT ROWID;
         CREATE TEMP TABLE stopping_groups (
             id TEXT PRIMARY KEY, by_person INTEGER NOT NULL
         ) WITHOUT ROWID;
         CREATE TEMP TRIGGER forget_interruption AFTER DELETE ON main.tasks BEGIN
             DELETE FROM meta WHERE key='pause_interruption:'||OLD.id;
         END;
         CREATE TEMP VIEW messages_held_by_pause AS
         SELECT q.id,a.id AS task,a.group_id FROM queued q JOIN paused_assignments a ON a.child_thread=q.thread_id
         WHERE q.state='queued' AND NOT q.requires_caller
           AND NOT EXISTS (SELECT 1 FROM meta WHERE key='queued_assignment:'||q.id);
         CREATE TEMP TRIGGER queued_input AFTER INSERT ON main.queued
         WHEN NEW.state='queued' BEGIN
             INSERT INTO meta(key,value) SELECT 'queued_assignment:'||NEW.id,task
             FROM assignment_inputs WHERE thread_id=NEW.thread_id AND turn_number=NEW.return_from;
             INSERT OR IGNORE INTO meta(key,value)
             SELECT 'paused_reply:'||id,task FROM messages_held_by_pause WHERE id=NEW.id;
         END;
         CREATE TEMP TRIGGER steer_queued AFTER UPDATE OF state ON main.queued
         WHEN NEW.state='queued' BEGIN
             DELETE FROM releasable_inputs WHERE NEW.from_person AND thread_id=NEW.thread_id;
             INSERT OR IGNORE INTO meta(key,value)
             SELECT 'paused_reply:'||id,task FROM messages_held_by_pause WHERE id=NEW.id;
         END;
         CREATE TEMP TRIGGER queued_metadata_removed AFTER DELETE ON main.queued BEGIN
             DELETE FROM meta WHERE key IN ('queued_quotes:'||OLD.id,'queued_assignment:'||OLD.id,
                                          'paused_reply:'||OLD.id,'stopping_queued:'||OLD.id);
         END;
         CREATE TEMP TRIGGER parked_message_dropped AFTER UPDATE OF state ON main.queued
         WHEN NEW.state='dropped' BEGIN
             DELETE FROM meta WHERE key IN ('queued_assignment:'||OLD.id,'paused_reply:'||OLD.id,'stopping_queued:'||OLD.id);
         END;
         CREATE TEMP TRIGGER wait_removed AFTER DELETE ON main.waits BEGIN
             DELETE FROM meta WHERE key='wait_source:'||OLD.id;
             DELETE FROM deferred_markers WHERE key GLOB 'deferred_wait:*' AND value=OLD.seq;
             DELETE FROM stopped_group_waits WHERE id=OLD.id;
         END;
         CREATE TEMP TRIGGER group_wait_released AFTER UPDATE OF held ON main.waits
         WHEN OLD.held='stop' AND NEW.held IS NOT 'stop' BEGIN
             DELETE FROM stopped_group_waits WHERE id=OLD.id;
         END;
         CREATE TEMP TRIGGER stopping_subagent_ended AFTER UPDATE OF state ON main.subagents
         WHEN NEW.state<>'working' BEGIN
             DELETE FROM meta WHERE key='stopping_subagent:'||NEW.id;
         END;
         CREATE TEMP TRIGGER stopping_subagent_removed AFTER DELETE ON main.subagents BEGIN
             DELETE FROM meta WHERE key='stopping_subagent:'||OLD.id;
         END;
         CREATE TEMP TRIGGER access_answered AFTER UPDATE OF state ON main.requests
         WHEN OLD.kind='choose-access' AND NEW.state<>'waiting' BEGIN
             DELETE FROM meta WHERE key='held_access:'||OLD.id;
         END;
         CREATE TEMP TRIGGER access_removed AFTER DELETE ON main.requests
         WHEN OLD.kind='choose-access' BEGIN
             DELETE FROM meta WHERE key='held_access:'||OLD.id;
         END;
         CREATE TEMP VIEW held_access AS
         SELECT t.id AS turn_id, r.id AS request_id, t.thread_id, t.turn_number, m.value AS binding
         FROM requests r JOIN turns t USING(thread_id,turn_number)
         JOIN meta m ON m.key='held_access:'||r.id
         WHERE r.kind='choose-access' AND r.state='waiting' AND t.state='working' AND NOT t.prompted
           AND NOT EXISTS (SELECT 1 FROM reminder_attempts WHERE turn=t.id AND attempted)
           AND NOT EXISTS (SELECT 1 FROM stopping_turns WHERE id=t.id);
         CREATE TEMP VIEW local_reminder_tasks AS
         SELECT t.id,t.child_thread,t.child_turn,t.group_id,t.replaced_turn,h.archived,h.needs_handoff FROM tasks t
         JOIN threads h ON h.id=t.child_thread
         WHERE t.limited_to='parent'
           AND NOT EXISTS (SELECT 1 FROM fleet_inbox WHERE task=t.id)
           AND NOT EXISTS (SELECT 1 FROM fleet_outbox WHERE task=t.id);
         CREATE TEMP VIEW reminder_promotions AS
         SELECT p.child_thread,p.task_id,p.child_turn,p.folder_id AS promotion_folder,
                h.needs_handoff OR (h.session_instance IS NOT NULL AND h.session_instance<>h.harness_instance) AS needs_handoff,
                p.limited_to='parent' AND p.fleet IS NULL AND p.cwd=h.cwd AND NOT h.archived AS current
         FROM promotions p JOIN threads h ON h.id=p.child_thread;
         CREATE TEMP VIEW reminder_admissions AS
         SELECT * FROM (
             SELECT w.id,w.reminder_task AS task,
                    CASE WHEN m.value IS NOT w.reminder_task THEN NULL
                         WHEN p.child_thread IS NOT NULL THEN
                             CASE WHEN p.current AND p.task_id=w.reminder_task THEN p.child_turn END
                         WHEN t.replaced_turn IS NULL AND NOT EXISTS (
                             SELECT 1 FROM meta WHERE key='task_retry:'||t.id) THEN t.child_turn END AS child_turn,
                    p.child_thread IS NOT NULL AS independent,p.promotion_folder,
                    (SELECT CAST(value AS INTEGER) FROM meta WHERE key='pause_revision:'||t.group_id) AS pause_revision,
                    coalesce(p.needs_handoff,t.needs_handoff) AS handoff
             FROM waits w LEFT JOIN meta m ON m.key='wait_source:'||w.id
             LEFT JOIN reminder_promotions p ON p.child_thread=w.thread_id
             LEFT JOIN local_reminder_tasks t ON t.id=w.reminder_task AND t.child_thread=w.thread_id AND p.child_thread IS NULL
             WHERE w.reminder_task IS NOT NULL
         ) WHERE child_turn IS NULL OR independent OR NOT handoff;
         CREATE TEMP VIEW unsent_reminders AS
         SELECT a.*,t.thread_id,t.turn_number,t.message,
                EXISTS (SELECT 1 FROM reminder_promotions p WHERE p.current AND p.child_thread=t.thread_id
                          AND p.task_id=a.task AND p.child_turn=a.assigned) AS independent,
                a.retired_instance IS NOT NULL OR h.needs_handoff
                  OR (h.session_instance IS NOT NULL AND h.session_instance<>h.harness_instance) AS needs_handoff,
                a.retired_instance IS h.harness_instance AND h.session_instance IS h.harness_instance
                  AND h.needs_handoff AND h.handoff_kind IS 'harness'
                  AND h.handoff_from_harness IS NULL AND NOT h.needs_history AS retired
         FROM turns t JOIN reminder_attempts a ON a.turn=t.id JOIN threads h ON h.id=t.thread_id
         WHERE t.state='working' AND t.origin='wait' AND NOT t.prompted AND NOT a.attempted
           AND NOT EXISTS (SELECT 1 FROM stopping_turns WHERE id=t.id);
         CREATE TEMP VIEW missing_reminder_notes AS
         SELECT 'note-reminder-'||t.id AS id,t.thread_id,t.turn_number
         FROM reminder_attempts a JOIN turns t ON t.id=a.turn
         WHERE a.attempted AND NOT t.prompted
           AND NOT EXISTS (SELECT 1 FROM notes WHERE id='note-reminder-'||t.id
                           AND thread_id=t.thread_id AND turn_number=t.turn_number);
         CREATE TEMP VIEW resumable_turns AS
         SELECT turn_id FROM held_access UNION ALL SELECT turn FROM unsent_reminders",
    )
    .map_err(failed)?;
    recover_tasks(conn, now)?;
    conn.execute(
        "UPDATE turns SET state='failed',ended_at=?1,
            error='Lever restarted before sending. Attach your Share again and resend this message.'
         WHERE id IN (SELECT turn_id FROM held_access WHERE binding->>'$.had_share')",
        [now],
    )
    .map_err(failed)?;

    // Recover stale working/waiting rows left behind by an abrupt exit.
    recover_turns_and_requests(conn, now)?;
    conn.execute(
        "UPDATE subagents SET pending_launch = NULL WHERE pending_launch IS NOT NULL",
        [],
    )
    .map_err(|e| format!("could not retire pending launches: {e}"))?;
    conn.execute(
        &format!("UPDATE subagents SET state = {STATE_WHEN_LOST}, ended_at = ?1 WHERE state = 'working'"),
        params![now],
    )
    .map_err(|e| format!("could not mark interrupted subagents: {e}"))?;
    conn.execute(
        "UPDATE acts SET state = 'failed', detail = 'Lever stopped before the command ended.' WHERE state = 'background'",
        [],
    )
    .map_err(|e| format!("could not end background commands: {e}"))?;
    conn.execute(
        "UPDATE subagent_acts SET state = 'failed', detail = 'Lever stopped before the command ended.' WHERE state = 'background'",
        [],
    )
    .map_err(|e| format!("could not end subagent commands: {e}"))?;
    conn.execute(
        "UPDATE compactions SET state = 'cancelled', ended_at = COALESCE(ended_at, ?1) WHERE state = 'in-progress'",
        params![now],
    )
    .map_err(|e| format!("could not recover in-progress compactions: {e}"))?;
    conn.execute(
        "UPDATE queued SET state = 'uncertain' WHERE state IN ('steering','confirming')",
        [],
    )
    .map_err(|e| format!("could not mark messages with uncertain delivery: {e}"))?;
    conn.execute(
        "UPDATE queued SET state = 'dropped' WHERE requires_caller=1 AND state = 'queued'",
        [],
    )
    .map_err(|e| format!("could not withdraw messages without a live caller: {e}"))?;

    conn.execute_batch(
        "CREATE TEMP TABLE changed_threads (id TEXT PRIMARY KEY) WITHOUT ROWID;
         CREATE TEMP TABLE pending_pictures (id TEXT PRIMARY KEY, thread_id TEXT NOT NULL) WITHOUT ROWID;
         CREATE TEMP TRIGGER picture_added AFTER INSERT ON main.videos WHEN NEW.is_picture
         BEGIN
             INSERT INTO pending_pictures VALUES (NEW.id, NEW.thread_id);
         END;
         CREATE TEMP TRIGGER picture_removed AFTER DELETE ON main.videos WHEN OLD.is_picture
         BEGIN
             DELETE FROM pending_pictures WHERE id=OLD.id;
         END;
         CREATE TEMP TABLE changed_recoveries (id TEXT PRIMARY KEY) WITHOUT ROWID;
         CREATE TEMP TABLE delegates_to_check (id TEXT PRIMARY KEY) WITHOUT ROWID;
         CREATE TEMP TABLE changed_children (id TEXT PRIMARY KEY) WITHOUT ROWID;
         CREATE TEMP TABLE changed_waits (id TEXT PRIMARY KEY) WITHOUT ROWID;
         CREATE TEMP TABLE changed_note_plans (id TEXT PRIMARY KEY,thread TEXT NOT NULL,turn INTEGER NOT NULL) WITHOUT ROWID;
         CREATE TEMP TABLE start_needs (task TEXT PRIMARY KEY, need TEXT NOT NULL) WITHOUT ROWID;
         CREATE TEMP TABLE preparing_task_copies (task TEXT PRIMARY KEY) WITHOUT ROWID;
         CREATE TEMP TABLE resting_task_copies (task TEXT PRIMARY KEY) WITHOUT ROWID;
         CREATE TEMP TABLE project_start_checks (task TEXT PRIMARY KEY, waiting_for TEXT) WITHOUT ROWID;
         CREATE TEMP TABLE answer_waits (task TEXT PRIMARY KEY, project_limit INTEGER NOT NULL) WITHOUT ROWID;
         CREATE TEMP TABLE history_places (id TEXT PRIMARY KEY, revision INTEGER NOT NULL, matched TEXT) WITHOUT ROWID;
         CREATE TEMP TRIGGER history_place_changed AFTER UPDATE OF project_id, project_choices, cwd, harness_instance, archived ON main.threads
         WHEN NEW.project_id IS NOT OLD.project_id OR NEW.cwd IS NOT OLD.cwd OR NEW.archived IS NOT OLD.archived
           OR NEW.harness_instance IS NOT OLD.harness_instance
           OR (OLD.project_id IS NOT NULL AND (NEW.project_choices IS NULL)<>(OLD.project_choices IS NULL))
         BEGIN
             INSERT INTO history_places VALUES (NEW.id,
                 CASE WHEN OLD.project_id IS NULL AND NEW.project_state='matched'
                       AND NEW.cwd IS OLD.cwd AND NEW.archived IS OLD.archived
                       AND NEW.harness_instance IS OLD.harness_instance THEN 0 ELSE 1 END,
                 CASE WHEN NEW.project_state='matched' THEN NEW.project_id END)
             ON CONFLICT(id) DO UPDATE SET revision=revision+excluded.revision, matched=excluded.matched;
         END;
         CREATE TEMP TRIGGER forget_history_place AFTER DELETE ON main.threads
         BEGIN
             DELETE FROM history_places WHERE id=OLD.id;
         END;
         CREATE TEMP TRIGGER forget_access_source AFTER UPDATE OF mode, harness_instance, mode_named, access_config ON main.threads
         WHEN NEW.mode IS NOT OLD.mode OR NEW.harness_instance IS NOT OLD.harness_instance OR NEW.mode_named OR NEW.access_config IS NULL OR NEW.mode IS NOT NEW.access_config
         BEGIN
             DELETE FROM meta WHERE key='access_source:'||OLD.id;
         END;
         CREATE TEMP TRIGGER delete_access_source AFTER DELETE ON main.threads
         BEGIN
             DELETE FROM meta WHERE key='access_source:'||OLD.id;
         END;
         CREATE TEMP TRIGGER forget_task_choices AFTER DELETE ON main.tasks
         BEGIN
             DELETE FROM meta WHERE key IN ('task_role:'||OLD.id,'task_retry:'||OLD.id,'refused_system_copy:'||OLD.id,
                                          'message_member:'||OLD.id,'task_replaced_by:'||OLD.id);
         END;
         CREATE TEMP TRIGGER forget_task_project AFTER DELETE ON main.task_groups
         BEGIN
             DELETE FROM meta WHERE key IN ('task_project:'||OLD.id,'task_pause:'||OLD.id,'pause_revision:'||OLD.id);
         END;
         CREATE TEMP VIEW assigned_desktop_work AS
         SELECT d.thread_id,d.turn_number,d.group_id,d.task FROM assignment_inputs d
         WHERE d.running OR EXISTS (SELECT 1 FROM root_asks a
                                    WHERE a.thread_id=d.thread_id AND a.turn_number=d.turn_number);
         CREATE TEMP VIEW group_inputs AS
         SELECT thread_id,group_id FROM assignment_waits WHERE held IS NULL
         UNION ALL SELECT thread_id,group_id FROM assignment_messages
         UNION ALL SELECT thread_id,group_id FROM assigned_desktop_work;
         CREATE TEMP VIEW group_input_owners AS
         SELECT t.id,t.group_id,t.child_thread FROM tasks t
         WHERE (t.id IN (SELECT id FROM assignment_inputs_to_stop) OR t.ended_at IS NULL AND EXISTS (
                    SELECT 1 FROM waits WHERE thread_id=t.child_thread
                    UNION ALL SELECT 1 FROM root_asks WHERE thread_id=t.child_thread
                    UNION ALL SELECT 1 FROM assignment_messages WHERE thread_id=t.child_thread
                    UNION ALL SELECT 1 FROM queued q WHERE thread_id=t.child_thread AND state='queued'
                      AND (return_from IS NOT NULL OR EXISTS (SELECT 1 FROM meta WHERE key='paused_reply:'||q.id))
                    UNION ALL SELECT 1 FROM turns c WHERE c.thread_id=t.child_thread
                      AND desktop_running(c.thread_id||':'||c.turn_number)))
           AND NOT EXISTS (SELECT 1 FROM promotions WHERE child_thread=t.child_thread);
         CREATE TEMP TRIGGER withdraw_stopped_question AFTER INSERT ON stopped_group_inputs
         WHEN NEW.queued_id IS NULL
         BEGIN
             DELETE FROM root_asks WHERE thread_id=NEW.thread_id AND turn_number=NEW.turn_number;
             SELECT RAISE(ABORT,'Could not withdraw the desktop question') WHERE EXISTS (
                 SELECT 1 FROM root_asks WHERE thread_id=NEW.thread_id AND turn_number=NEW.turn_number);
         END;
         CREATE TEMP TRIGGER stop_group_inputs AFTER UPDATE OF delivery ON main.task_groups
         WHEN NEW.delivery='suppressed' AND OLD.id IN (SELECT id FROM stopping_groups)
         BEGIN
             INSERT INTO stopped_group_inputs
             SELECT thread_id,turn_number,NULL,group_id FROM assigned_desktop_work WHERE group_id=OLD.id;
             INSERT INTO stopped_group_inputs
             SELECT thread_id,turn_number,id,group_id FROM assignment_messages
             WHERE group_id=OLD.id AND OLD.id IN (SELECT id FROM stopping_groups WHERE by_person);
             DELETE FROM deferred_markers WHERE key IN (SELECT key FROM deferred_group_holds WHERE group_id=OLD.id)
               AND OLD.id IN (SELECT id FROM stopping_groups WHERE by_person);
             INSERT OR IGNORE INTO stopped_group_waits SELECT id FROM assignment_waits
             WHERE group_id=OLD.id AND held IS NULL AND (due OR OLD.id IN (SELECT id FROM stopping_groups WHERE by_person));
             DELETE FROM releasable_inputs WHERE group_id=OLD.id
               AND EXISTS (SELECT 1 FROM personal_follow_ups p WHERE p.task=releasable_inputs.task);
         END;
         CREATE TEMP TRIGGER hold_stopped_reminder AFTER INSERT ON stopped_group_waits
         BEGIN
             UPDATE waits SET held='stop',held_at=unixepoch(),pending=NULL WHERE id=NEW.id AND held IS NULL;
             SELECT RAISE(ABORT,'Could not stop the assignment reminder') WHERE EXISTS (
                 SELECT 1 FROM waits WHERE id=NEW.id AND held IS NOT 'stop');
         END;
         CREATE TEMP TRIGGER end_group_pause AFTER UPDATE OF delivery ON main.task_groups
         WHEN OLD.delivery IN ('collecting','ready','held','suppressed') AND NEW.delivery NOT IN ('collecting','ready','held')
           AND NOT NEW.report_only_stop
           AND EXISTS (SELECT 1 FROM meta WHERE key='pause_revision:'||OLD.id)
         BEGIN
             DELETE FROM meta WHERE key='task_pause:'||OLD.id;
             DELETE FROM meta WHERE key IN (SELECT 'pause_interruption:'||id FROM tasks WHERE group_id=OLD.id);
             UPDATE meta SET value=value+1 WHERE key='pause_revision:'||OLD.id;
             INSERT INTO changed_waits SELECT id FROM tasks WHERE group_id=OLD.id ON CONFLICT(id) DO NOTHING;
         END;
         CREATE TEMP TRIGGER forget_task_deadline AFTER DELETE ON main.tasks
         BEGIN
             DELETE FROM meta WHERE key='task_deadline:'||OLD.id;
         END;
         CREATE TEMP TRIGGER forget_project_wait AFTER DELETE ON main.waiting_tasks
         BEGIN
             DELETE FROM meta WHERE key='task_queue:'||OLD.task;
         END;
         CREATE TEMP TRIGGER wait_over AFTER UPDATE OF state ON main.tasks
         WHEN OLD.state='starting' AND NEW.state<>'starting'
         BEGIN
             INSERT INTO changed_waits VALUES (NEW.id) ON CONFLICT(id) DO NOTHING;
             DELETE FROM start_needs WHERE task=NEW.id;
             DELETE FROM preparing_task_copies WHERE task=NEW.id;
             DELETE FROM resting_task_copies WHERE task=NEW.id;
             DELETE FROM project_start_checks WHERE task=NEW.id;
         END;
         CREATE TEMP TRIGGER prerequisite_changed AFTER UPDATE OF state ON main.tasks
         WHEN NEW.state<>OLD.state
         BEGIN
             INSERT INTO changed_waits SELECT d.task FROM main.task_prerequisites d JOIN main.tasks t ON t.id=d.task
             WHERE d.prerequisite=NEW.id AND t.state='starting' ON CONFLICT(id) DO NOTHING;
         END;
         INSERT INTO delegates_to_check SELECT DISTINCT g.parent_thread
             FROM main.tasks t JOIN main.task_groups g ON g.id=t.group_id WHERE t.limited_to='parent';
         CREATE TEMP TRIGGER delegate_parent AFTER UPDATE OF mode,cwd,archived,planning_session,harness_instance,session_instance,pre_move_mode
         ON main.threads
         WHEN EXISTS (SELECT 1 FROM main.task_groups WHERE parent_thread=NEW.id)
         BEGIN
             INSERT OR IGNORE INTO delegates_to_check VALUES (NEW.id);
         END;
         CREATE TEMP TRIGGER child_mode AFTER UPDATE OF mode ON main.threads
         WHEN NEW.mode IS NOT OLD.mode AND EXISTS (SELECT 1 FROM main.tasks WHERE child_thread=NEW.id)
         BEGIN
             INSERT OR IGNORE INTO changed_children VALUES (NEW.id);
         END;
         CREATE TEMP TRIGGER delegate_restored AFTER UPDATE OF archived ON main.threads
         WHEN OLD.archived AND NOT NEW.archived
         BEGIN
             INSERT OR IGNORE INTO delegates_to_check VALUES (NEW.id);
         END;
         CREATE TEMP VIEW tasks_asking AS
         SELECT t.id AS task FROM main.tasks t WHERE t.ended_at IS NULL AND (EXISTS (
             SELECT 1 FROM (
                 SELECT turn_number FROM waiting_decisions WHERE thread_id=t.child_thread
                 UNION ALL
                 SELECT turn_number FROM assignment_inputs WHERE task=t.id AND asking
             ) q WHERE t.group_id IN (SELECT id FROM paused_groups)
                 OR q.turn_number>=t.child_turn AND NOT EXISTS (
                 SELECT 1 FROM main.turns later WHERE later.thread_id=t.child_thread
                   AND later.turn_number>t.child_turn AND later.turn_number<=q.turn_number
                   AND later.origin IS NOT 'harness'))
             OR t.stop_scope IS NULL AND EXISTS (
                 SELECT 1 FROM main.fleet_outbox f WHERE f.task=t.id
                   AND NOT (f.summary->>'$.unconfirmed') AND NOT (f.summary->>'$.independent')
                   AND f.summary->>'$.state' IN ('question','local-decision')))
         UNION ALL
         SELECT i.task FROM assignment_inputs i JOIN waiting_decisions q USING(thread_id,turn_number)
          WHERE i.group_id IN (SELECT id FROM paused_groups);
         CREATE TEMP VIEW undispatched_attempts AS
         SELECT c.thread_id,c.turn_number,c.mode,c.assignment_start,c.state FROM main.turns c
         WHERE c.state IN ('interrupted','failed','stopped') AND c.origin='assignment'
           AND c.assignment_start IS NOT NULL AND c.started_from IS NULL
           AND c.answer='' AND c.continuation_ref IS NULL
           AND NOT EXISTS (SELECT 1 FROM acts a WHERE a.thread_id=c.thread_id AND a.turn_number=c.turn_number)
           AND NOT EXISTS (SELECT 1 FROM thoughts a WHERE a.thread_id=c.thread_id AND a.turn_number=c.turn_number)
           AND NOT EXISTS (SELECT 1 FROM requests a WHERE a.thread_id=c.thread_id AND a.turn_number=c.turn_number)
           AND NOT EXISTS (SELECT 1 FROM subagents a WHERE a.thread_id=c.thread_id AND a.turn_number=c.turn_number)
           AND NOT EXISTS (SELECT 1 FROM compactions a WHERE a.thread_id=c.thread_id AND a.turn_number=c.turn_number)
           AND NOT EXISTS (SELECT 1 FROM steers a WHERE a.thread_id=c.thread_id AND a.turn_number=c.turn_number);
         CREATE TEMP VIEW unsent_assignments AS
         SELECT thread_id,turn_number,mode FROM undispatched_attempts
         WHERE state='interrupted' AND assignment_start IN ('initial','resume');
         CREATE TEMP VIEW undispatched_repeats AS
         SELECT t.id AS task FROM main.tasks t JOIN undispatched_attempts c
           ON c.thread_id=t.child_thread AND c.turn_number=t.child_turn
         WHERE c.assignment_start='send-again' AND (c.state=t.state OR t.state='stopped');
         CREATE TEMP VIEW task_dispatch AS
         SELECT t.id AS task, CASE
           WHEN t.child_thread IS NULL AND t.deleted_prompt_may_have_been_sent IS NOT NULL
           THEN t.deleted_prompt_may_have_been_sent
           WHEN t.state='interrupted' THEN NOT EXISTS (
             SELECT 1 FROM unsent_assignments c WHERE c.thread_id=t.child_thread
               AND c.turn_number=t.child_turn AND (t.limited_to='parent' OR c.mode=t.access))
           WHEN EXISTS (SELECT 1 FROM undispatched_repeats r WHERE r.task=t.id) THEN 1
         END AS prompt_may_have_been_sent
         FROM main.tasks t
         WHERE t.state IN ('interrupted','failed','stopped');
         CREATE TEMP VIEW resumable_tasks AS
         SELECT t.id AS task FROM main.tasks t
           JOIN main.turns c ON c.thread_id=t.child_thread AND c.turn_number=t.child_turn
           JOIN main.threads h ON h.id=c.thread_id
         WHERE t.state='interrupted' AND t.stop_scope IS NULL AND t.limited_to<>'parent'
           AND c.state='interrupted' AND c.origin='assignment' AND c.mode=t.access
           AND NOT h.archived AND NOT h.waits_stopped
           AND NOT EXISTS (SELECT 1 FROM main.promotions p WHERE p.child_thread=t.child_thread)
           AND NOT EXISTS (SELECT 1 FROM main.turns later WHERE later.thread_id=h.id AND later.turn_number>c.turn_number)
           AND NOT EXISTS (SELECT 1 FROM main.steers s WHERE s.thread_id=h.id AND s.turn_number=c.turn_number);
         CREATE TEMP VIEW releasing_tasks AS
         SELECT t.id AS task FROM main.tasks t JOIN main.task_groups g ON g.id=t.group_id
         WHERE t.decided OR NOT g.needs_decision
           AND NOT EXISTS (SELECT 1 FROM main.task_prerequisites p WHERE p.task=t.id);
         CREATE TEMP VIEW released_groups AS
         SELECT g.id FROM main.task_groups g
         WHERE g.delivery='held' AND g.report<>'each' AND g.within_task IS NOT NULL AND NOT EXISTS (
             SELECT 1 FROM main.tasks o WHERE o.group_id=g.id AND o.state='interrupted'
               AND o.return_turn IS NULL AND o.read_turn IS NULL);
         CREATE TEMP VIEW task_arrivals AS
         SELECT a.task,a.arrival,a.turn,a.only_read,EXISTS (
             SELECT 1 FROM main.turns r WHERE r.thread_id=a.parent_thread AND r.turn_number=a.turn
               AND r.origin='task-result' AND r.state='interrupted') AS turn_interrupted
         FROM (SELECT t.id AS task,g.parent_thread,CASE
             WHEN t.return_turn IS NOT NULL OR t.read_turn IS NOT NULL AND t.state<>'interrupted' THEN 'arrived'
             WHEN g.delivery NOT IN ('collecting','ready','held')
               OR t.state='refused' AND (g.report='each' OR g.id IN (SELECT id FROM released_groups WHERE id=g.id)) THEN 'never'
             WHEN g.delivery='ready' THEN 'next'
             WHEN t.state='interrupted' OR g.delivery='held' AND g.report<>'each'
               AND g.id NOT IN (SELECT id FROM released_groups WHERE id=g.id) THEN 'on-hold'
             WHEN g.delivery='held' AND g.on_hold AND NOT EXISTS (
               SELECT 1 FROM main.tasks o JOIN releasing_tasks d ON d.task=o.id
               WHERE o.group_id=g.id AND o.ended_at IS NULL) THEN 'on-hold'
             WHEN t.ended_at IS NULL OR g.report<>'each' AND (g.delivery='collecting' OR EXISTS (
               SELECT 1 FROM main.tasks o WHERE o.group_id=g.id AND o.ended_at IS NULL)) THEN 'later'
             WHEN g.on_hold THEN 'on-hold'
             ELSE 'next' END AS arrival,
           COALESCE(t.return_turn,t.read_turn,g.return_turn,(SELECT max(COALESCE(o.return_turn,o.read_turn))
             FROM main.tasks o WHERE o.group_id=g.id)) AS turn,
           t.return_turn IS NULL AND (t.read_turn IS NOT NULL OR g.return_turn IS NULL) AS only_read
           FROM main.tasks t JOIN main.task_groups g ON g.id=t.group_id) a;
         CREATE TEMP VIEW interrupted_progress AS
         SELECT t.id AS task,p.turn_number,p.answer,
           (SELECT a.title FROM acts a WHERE a.thread_id=p.thread_id AND a.turn_number=p.turn_number
              AND a.kind<>'question' AND NOT EXISTS (SELECT 1 FROM requests q
                WHERE q.thread_id=a.thread_id AND q.turn_number=a.turn_number AND q.act_id=a.id)
            ORDER BY a.seq DESC LIMIT 1) AS act_title
         FROM main.tasks t JOIN main.turns p ON p.thread_id=t.child_thread AND p.turn_number=CASE
           WHEN t.progress_turn IS NOT NULL AND EXISTS (SELECT 1 FROM undispatched_repeats r WHERE r.task=t.id)
           THEN t.progress_turn WHEN t.state='interrupted' THEN t.child_turn END
         WHERE t.state IN ('interrupted','failed','stopped') AND p.state='interrupted';
         CREATE TEMP VIEW goal_turn_evidence AS
         SELECT w.*,coalesce(w.copy_id,t.goal_copy_id) AS work_copy
         FROM main.goal_turns w LEFT JOIN main.tasks t ON t.id=w.assignment;
         CREATE TEMP VIEW goal_denials AS
         SELECT id,thread_id,turn_number,proposed_goal FROM main.requests
         WHERE state='answered' AND kind NOT IN ('question','keep_note') AND answer IN ('no','never','declined');
         CREATE TEMP VIEW declined_assignments AS
         SELECT t.id AS task,r.thread_id,r.turn_number FROM main.tasks t
         JOIN goal_denials r ON r.thread_id=t.child_thread AND r.turn_number=t.child_turn
         UNION ALL
         SELECT w.assignment,r.thread_id,r.turn_number FROM main.goal_turns w
         JOIN goal_denials r ON r.thread_id=w.thread AND r.turn_number=w.turn WHERE w.assignment IS NOT NULL;
         CREATE TEMP TRIGGER retain_assignment_denial AFTER UPDATE OF child_turn ON main.tasks
         WHEN OLD.child_turn IS NOT NULL AND NEW.child_turn IS NOT OLD.child_turn AND NOT NEW.retained_goal_denial
           AND EXISTS (SELECT 1 FROM goal_denials WHERE thread_id=OLD.child_thread AND turn_number=OLD.child_turn)
         BEGIN
             UPDATE tasks SET retained_goal_denial=1 WHERE id=NEW.id;
         END;
         CREATE TEMP VIEW held_goal_reports AS
         SELECT g.id,g.parent_thread,g.parent_turn,coalesce(r.goal,w.goal) AS goal
         FROM main.task_groups g
         LEFT JOIN main.goal_routes r ON r.group_id=g.id
         LEFT JOIN main.goal_turns w ON w.thread=g.parent_thread AND w.turn=g.parent_turn
         WHERE g.delivery='held' AND (r.goal IS NOT NULL OR w.goal IS NOT NULL);
         CREATE TEMP VIEW held_report_checks AS
         SELECT w.group_id,w.held,w.cwd,w.copy_id,g.parent_thread,g.recovery_version,g.folder_id
         FROM main.task_groups g JOIN main.goal_wakes w ON w.group_id=g.id
         WHERE g.delivery='held' AND (w.held IS NULL OR w.held IN ('goal-folder','goal-access'))
           AND (w.held='goal-folder' OR w.copy_id IS NOT NULL OR EXISTS (
               SELECT 1 FROM main.shared_copy_folders s WHERE s.thread=g.parent_thread AND s.cwd=w.cwd));
         CREATE TEMP TABLE report_harnesses (runnable TEXT NOT NULL, active_only TEXT NOT NULL);
         CREATE TEMP TRIGGER recovery_folder AFTER UPDATE OF held ON main.goal_wakes
         WHEN OLD.group_id IS NOT NULL AND NEW.held IS NOT OLD.held
           AND (OLD.held IN ('goal-folder','goal-access') OR OLD.held IS NULL
               AND EXISTS (SELECT 1 FROM held_report_checks WHERE group_id=NEW.group_id))
         BEGIN
             INSERT INTO changed_recoveries VALUES(OLD.group_id) ON CONFLICT DO NOTHING;
         END;
         CREATE TEMP TRIGGER recovery_harnesses AFTER UPDATE ON report_harnesses
         BEGIN
             INSERT INTO changed_recoveries SELECT g.id FROM held_goal_reports g JOIN main.goal_wakes w ON w.group_id=g.id
             WHERE (w.instance IN (SELECT value FROM json_each(OLD.runnable)))
                <> (w.instance IN (SELECT value FROM json_each(NEW.runnable))) ON CONFLICT DO NOTHING;
         END;
         CREATE TEMP TRIGGER recovery_goal_turn AFTER INSERT ON main.goal_turns
         BEGIN
             INSERT INTO changed_recoveries SELECT id FROM held_goal_reports
             WHERE parent_thread=NEW.thread AND goal=NEW.goal ON CONFLICT DO NOTHING;
         END;
         CREATE TEMP TRIGGER recovery_goal_access AFTER UPDATE OF model,copy_id,pending_task_move,needs_history,project_id ON main.threads
         WHEN NEW.model IS NOT OLD.model OR NEW.copy_id IS NOT OLD.copy_id OR NEW.project_id IS NOT OLD.project_id
           OR NEW.pending_task_move IS NOT OLD.pending_task_move OR NEW.needs_history IS NOT OLD.needs_history
         BEGIN
             INSERT INTO changed_recoveries SELECT id FROM held_goal_reports
             WHERE parent_thread=NEW.id ON CONFLICT DO NOTHING;
         END;
         CREATE TEMP TRIGGER recovery_goal_project AFTER UPDATE OF visibility,archive_id ON main.projects
         WHEN NEW.visibility IS NOT OLD.visibility OR NEW.archive_id IS NOT OLD.archive_id
         BEGIN
             INSERT INTO changed_recoveries SELECT id FROM held_goal_reports
             WHERE goal IN (SELECT id FROM main.project_goals WHERE project=NEW.id) ON CONFLICT DO NOTHING;
         END;
         CREATE TEMP TRIGGER recovery_goal_denied AFTER UPDATE OF state,answer ON main.requests
         WHEN EXISTS (SELECT 1 FROM goal_denials WHERE id=NEW.id)
         BEGIN
             INSERT INTO changed_recoveries SELECT id FROM held_goal_reports
             WHERE parent_thread=NEW.thread_id AND (parent_turn=NEW.turn_number OR goal=NEW.proposed_goal OR goal IN (
                 SELECT goal FROM main.goal_turns WHERE thread=NEW.thread_id AND turn=NEW.turn_number))
             UNION ALL
             SELECT g.id FROM declined_assignments r JOIN main.tasks t ON t.id=r.task
             JOIN main.task_groups g ON g.id=t.group_id
             WHERE r.thread_id=NEW.thread_id AND r.turn_number=NEW.turn_number AND g.delivery='held'
             ON CONFLICT DO NOTHING;
         END;
         CREATE TEMP TRIGGER recovery_goal_interrupted AFTER UPDATE OF state ON main.turns
         WHEN NEW.state IN ('interrupted','stopped') OR NEW.state='failed' AND NEW.prompted
         BEGIN
             INSERT INTO changed_recoveries SELECT id FROM held_goal_reports
             WHERE parent_thread=NEW.thread_id AND (parent_turn=NEW.turn_number OR goal IN (
                 SELECT goal FROM main.goal_turns WHERE thread=NEW.thread_id AND turn=NEW.turn_number))
             ON CONFLICT DO NOTHING;
         END;
         CREATE TEMP TRIGGER recovery_goal_closed AFTER INSERT ON main.goal_revisions
         WHEN NEW.state IN ('stopped','finished') OR NEW.action='correct'
         BEGIN
             INSERT INTO changed_recoveries SELECT id FROM held_goal_reports
             WHERE goal=NEW.goal ON CONFLICT DO NOTHING;
         END;
         CREATE TEMP TRIGGER recovery_delivery AFTER UPDATE OF delivery ON main.task_groups
         WHEN NEW.delivery='held' OR OLD.recovery_version>0
         BEGIN
             UPDATE task_groups SET recovery_version=recovery_version+1 WHERE id=NEW.id;
         END;
         CREATE TEMP TRIGGER suppressed_group_result AFTER UPDATE OF ended_at ON main.tasks
         WHEN OLD.ended_at IS NULL AND NEW.ended_at IS NOT NULL
         BEGIN
             INSERT INTO changed_recoveries SELECT id FROM suppressed_groups_to_refresh
             WHERE id=NEW.group_id ON CONFLICT DO NOTHING;
         END;
         CREATE TEMP TRIGGER suppressed_group_detachment AFTER UPDATE OF summary ON main.fleet_outbox
         WHEN NEW.summary->>'$.independent' AND NOT coalesce(OLD.summary->>'$.independent',0)
         BEGIN
             INSERT INTO changed_recoveries SELECT g.id FROM tasks t JOIN suppressed_groups_to_refresh g ON g.id=t.group_id
             WHERE t.id=NEW.task ON CONFLICT DO NOTHING;
         END;
         CREATE TEMP TRIGGER suppressed_group_input BEFORE DELETE ON main.meta
         WHEN OLD.key GLOB 'queued_assignment:*' OR OLD.key GLOB 'wait_source:*' OR OLD.key GLOB 'deferred_wait:*'
         BEGIN
             INSERT INTO changed_recoveries SELECT id FROM suppressed_groups_to_refresh
             WHERE id IN (
                 SELECT group_id FROM tasks WHERE id=OLD.value AND OLD.key NOT GLOB 'deferred_wait:*'
                 UNION ALL SELECT group_id FROM deferred_group_holds WHERE key=OLD.key)
             ON CONFLICT DO NOTHING;
         END;
         CREATE TEMP TRIGGER report_interrupted AFTER UPDATE OF state ON main.turns
         WHEN NEW.origin='task-result' AND NEW.state='interrupted'
         BEGIN
             INSERT INTO changed_recoveries SELECT id FROM main.task_groups g WHERE g.parent_thread=NEW.thread_id
               AND EXISTS (SELECT 1 FROM main.tasks t WHERE t.group_id=g.id AND NEW.turn_number IN (t.return_turn,t.read_turn))
             ON CONFLICT(id) DO NOTHING;
         END;
         CREATE TEMP TRIGGER recovery_owner AFTER UPDATE OF harness_instance,session_instance,harness_session_id,mode,cwd,archived,waits_stopped ON main.threads
         WHEN NEW.harness_instance IS NOT OLD.harness_instance OR NEW.session_instance IS NOT OLD.session_instance
           OR NEW.harness_session_id IS NOT OLD.harness_session_id OR NEW.mode IS NOT OLD.mode OR NEW.cwd IS NOT OLD.cwd
           OR NEW.archived IS NOT OLD.archived OR NEW.waits_stopped IS NOT OLD.waits_stopped
         BEGIN
             UPDATE task_groups SET recovery_version=recovery_version+1
             WHERE delivery='held' AND parent_thread=NEW.id;
         END;
         CREATE TEMP TRIGGER side_choice AFTER UPDATE OF mode ON main.threads
         WHEN NEW.mode IS NOT OLD.mode
         BEGIN
             UPDATE thread_sides SET chosen=NULL WHERE child=NEW.id;
             UPDATE tasks SET chosen=NULL WHERE child_thread=NEW.id AND chosen IS NOT NULL;
         END;
         CREATE TEMP TRIGGER recovery_child_waits AFTER UPDATE OF waits_stopped ON main.threads
         WHEN NEW.waits_stopped IS NOT OLD.waits_stopped
         BEGIN
             UPDATE task_groups SET recovery_version=recovery_version+1 WHERE delivery='held'
             AND id IN (SELECT group_id FROM tasks WHERE child_thread=NEW.id AND state='interrupted' AND stop_scope IS NULL);
         END;
         CREATE TEMP TRIGGER recovery_promotion AFTER INSERT ON main.promotions
         BEGIN
             UPDATE task_groups SET recovery_version=recovery_version+1
             WHERE delivery='held' AND id=NEW.group_id;
         END;
         CREATE TEMP TRIGGER recovery_followup AFTER INSERT ON main.turns
         WHEN NEW.turn_number>1
         BEGIN
             UPDATE task_groups SET recovery_version=recovery_version+1 WHERE delivery='held'
             AND id IN (SELECT group_id FROM tasks WHERE child_thread=NEW.thread_id
                        AND child_turn<NEW.turn_number AND state='interrupted');
         END;
         CREATE TEMP TRIGGER recovery_child AFTER UPDATE OF stop_scope,child_thread ON main.tasks
         WHEN NEW.child_thread IS NOT OLD.child_thread OR (OLD.state='interrupted' AND NEW.stop_scope IS NOT OLD.stop_scope)
         BEGIN
             UPDATE task_groups SET recovery_version=recovery_version+1
             WHERE delivery='held' AND id=OLD.group_id;
         END;
         CREATE TEMP TRIGGER paired_stop_link AFTER INSERT ON main.fleet_stop_branches
         BEGIN
             INSERT INTO changed_children SELECT child_thread FROM tasks
              WHERE id=NEW.assignment AND child_thread IS NOT NULL ON CONFLICT DO NOTHING;
         END;
         CREATE TEMP TRIGGER recovery_paired_stop AFTER UPDATE OF stop_scope ON main.tasks
         WHEN OLD.stop_scope IS NULL AND NEW.stop_scope IS NOT NULL
              AND EXISTS (SELECT 1 FROM main.fleet_outbox WHERE task=NEW.id)
         BEGIN
             UPDATE task_groups SET recovery_version=recovery_version+1
              WHERE delivery='held' AND id IN (
                 WITH RECURSIVE above(id) AS (
                     SELECT within_task FROM task_groups WHERE id=NEW.group_id
                     UNION
                     SELECT g.within_task FROM above a JOIN tasks t ON t.id=a.id
                       JOIN task_groups g ON g.id=t.group_id
                      WHERE NOT EXISTS (SELECT 1 FROM promotions WHERE child_thread=t.child_thread)
                 )
                 SELECT t.group_id FROM above a JOIN tasks t ON t.id=a.id
                  WHERE t.ended_at IS NOT NULL AND NOT EXISTS (SELECT 1 FROM promotions WHERE child_thread=t.child_thread)
              );
         END;
         CREATE TEMP TRIGGER recovery_change AFTER UPDATE OF recovery_version ON main.task_groups
         BEGIN
             INSERT INTO changed_recoveries VALUES (NEW.id) ON CONFLICT(id) DO NOTHING;
         END;
         CREATE TEMP TRIGGER thread_list_change AFTER UPDATE OF updated_at, unread, project_id, project_choices, cwd, archived, finished ON main.threads
         WHEN NEW.updated_at IS NOT OLD.updated_at OR NEW.unread IS NOT OLD.unread
           OR NEW.project_id IS NOT OLD.project_id OR NEW.project_choices IS NOT OLD.project_choices
           OR NEW.cwd IS NOT OLD.cwd OR NEW.archived IS NOT OLD.archived OR NEW.finished IS NOT OLD.finished
         BEGIN
             INSERT OR IGNORE INTO changed_threads VALUES (NEW.id);
         END;
         CREATE TEMP VIEW decision_threads(id) AS
             SELECT thread_id FROM pending_requests
             UNION SELECT thread_id FROM waiting_shares
             UNION SELECT parent_thread FROM task_groups WHERE delivery='held'
             UNION SELECT g.parent_thread FROM start_needs n JOIN tasks t ON t.id=n.task
                  JOIN task_groups g ON g.id=t.group_id;
         CREATE TEMP TRIGGER decision_goal_change AFTER INSERT ON main.goal_revisions WHEN NEW.revision>1
         BEGIN
             INSERT INTO changed_threads SELECT id FROM decision_threads WHERE id IN (
                 SELECT thread FROM goal_turns WHERE goal=NEW.goal
                 UNION SELECT thread FROM project_goals WHERE id=NEW.goal)
             ON CONFLICT(id) DO NOTHING;
         END;
         CREATE TEMP TRIGGER decision_project_change AFTER UPDATE OF name,visibility,archive_id ON main.projects
         WHEN NEW.name IS NOT OLD.name OR NEW.visibility IS NOT OLD.visibility OR NEW.archive_id IS NOT OLD.archive_id
         BEGIN
             INSERT INTO changed_threads SELECT d.id FROM decision_threads d JOIN threads h ON h.id=d.id
             WHERE h.project_id=NEW.id OR h.project_id IS NULL ON CONFLICT(id) DO NOTHING;
         END;
         CREATE TEMP TRIGGER held_group_change AFTER UPDATE OF delivery,on_hold,needs_decision,recovery_version ON main.task_groups
         WHEN OLD.delivery='held' OR NEW.delivery='held'
         BEGIN
             INSERT INTO changed_threads VALUES (NEW.parent_thread) ON CONFLICT(id) DO NOTHING;
         END;
         CREATE TEMP TRIGGER held_result_change AFTER UPDATE OF ended_at,read_turn,return_turn,decided ON main.tasks
         BEGIN
             INSERT INTO changed_threads
             SELECT parent_thread FROM task_groups WHERE delivery='held' AND (id=NEW.group_id OR within_task=NEW.id)
             ON CONFLICT(id) DO NOTHING;
         END;
         CREATE TEMP TRIGGER parent_activity AFTER UPDATE OF delivery ON main.task_groups
         WHEN OLD.delivery='collecting' AND NEW.delivery<>'collecting'
         BEGIN
             INSERT OR IGNORE INTO changed_threads
             SELECT child_thread FROM tasks WHERE group_id=OLD.id AND child_thread IS NOT NULL;
         END;",
    )
    .map_err(|e| format!("could not track thread list changes: {e}"))?;

    Ok(())
}

pub(super) fn drop_stopped_messages(
    conn: &Connection,
    thread: Option<&str>,
) -> Result<std::collections::HashSet<String>, String> {
    let failed = |e| format!("could not drop the group's queued messages: {e}");
    let dropped = conn
        .prepare_cached(
            "UPDATE queued SET state='dropped' WHERE state='queued' AND id IN (
                 SELECT id FROM stopping_messages WHERE ?1 IS NULL OR thread_id=?1) RETURNING id",
        )
        .and_then(|mut q| q.query_map([thread], |row| row.get(0))?.collect())
        .map_err(failed)?;
    if conn
        .prepare_cached("SELECT 1 FROM stopping_messages WHERE ?1 IS NULL OR thread_id=?1")
        .and_then(|mut q| q.exists([thread]))
        .map_err(failed)?
    {
        return Err("Could not withdraw the group's queued messages.".into());
    }
    Ok(dropped)
}

pub(super) fn recover_tasks(conn: &Connection, now: i64) -> Result<(), String> {
    let failed = |e| format!("could not recover tasks: {e}");
    let tx = conn.unchecked_transaction().map_err(failed)?;
    drop_stopped_messages(&tx, None)?;
    tx.execute(
        "DELETE FROM waits WHERE retry_after_stop IS NOT NULL AND EXISTS (
            SELECT 1 FROM turns WHERE thread_id=waits.thread_id AND turn_number>json_extract(waits.spec,'$.retry.retry.turn'))",
        [],
    )
    .map_err(failed)?;
    tx.execute(
        "UPDATE waits SET held='stop',held_at=?1,pending=NULL WHERE held IS NULL AND retry_after_stop IS NOT 1
            AND thread_id IN (SELECT id FROM threads WHERE waits_stopped=1)",
        [now],
    )
    .map_err(failed)?;
    tx.execute(
        &format!(
            "WITH RECURSIVE roots(id,turn) AS (SELECT id,NULL FROM threads WHERE archived=1), {ATTACHED_BRANCH}
             UPDATE queued SET state='dropped' WHERE state IN ('queued','steering') AND (
                 thread_id IN (SELECT child_thread FROM tasks WHERE ended_at IS NULL AND stop_scope='thread'
                     UNION ALL SELECT b.child FROM branch b JOIN threads c ON c.id=b.child WHERE c.waits_stopped=1)
                 OR seq IN (SELECT q.seq FROM tasks t JOIN queued q ON q.thread_id=t.child_thread
                     WHERE (t.ended_at IS NULL OR t.state='interrupted')
                       AND t.stop_queue_through IS NOT NULL AND q.seq<=t.stop_queue_through))"
        ),
        [],
    )
    .map_err(failed)?;
    tx.execute(
        "UPDATE tasks SET state='stopped',ended_at=?1 WHERE ended_at IS NULL
         AND (stop_scope IS NOT NULL OR EXISTS (
             SELECT 1 FROM stopping_turns WHERE thread_id=tasks.child_thread AND turn_number=tasks.child_turn))
         AND id NOT IN (SELECT task FROM fleet_outbox)",
        [now],
    )
    .map_err(failed)?;
    tx.execute(
        &format!(
            "UPDATE tasks AS t SET state=c.state, ended_at=c.ended_at
             FROM turns c
             WHERE t.ended_at IS NULL AND c.thread_id=t.child_thread AND c.turn_number=t.child_turn
               AND c.state IN ('done','failed','stopped','interrupted') AND c.ended_at IS NOT NULL
               AND NOT {UNSETTLED_ASSIGNMENT_WORK} AND t.id NOT IN (SELECT task FROM tasks_kept_at_restart)"
        ),
        [],
    )
    .map_err(failed)?;
    tx.execute(
        "UPDATE tasks SET state='interrupted',ended_at=?1 WHERE ended_at IS NULL
           AND id NOT IN (SELECT task FROM waiting_tasks) AND id NOT IN (SELECT task FROM fleet_outbox)
           AND id NOT IN (SELECT task FROM tasks_kept_at_restart)",
        [now],
    )
    .map_err(failed)?;
    tx.execute(
        "UPDATE fleet_outbox SET summary=json_set(summary,'$.unconfirmed',json('true'))
         WHERE contact>0 AND task IN (SELECT id FROM tasks WHERE ended_at IS NULL)",
        [],
    )
    .map_err(failed)?;
    tx.execute(
        "UPDATE task_groups SET delivery='held', on_hold=1, needs_decision=1, recovery_version=recovery_version+1
         WHERE delivery IN ('collecting','ready','held')",
        [],
    )
    .and_then(|_| tx.execute("UPDATE tasks SET decided=0 WHERE decided", []))
    .map_err(failed)?;
    tx.commit().map_err(failed)
}

/// Indexes that only make reads faster. They are outside [`SCHEMA`], so adding
/// one keeps the database's name and its history. An index whose definition
/// changes needs a new name, and the one it replaces a `DROP INDEX IF EXISTS`.
pub(super) const LOOKUPS: &str = "
CREATE INDEX IF NOT EXISTS acts_by_call ON acts(thread_id, harness_call_id, seq) WHERE harness_call_id IS NOT NULL;
CREATE INDEX IF NOT EXISTS acts_by_seq ON acts(thread_id, seq) WHERE seq > 0;
CREATE INDEX IF NOT EXISTS thoughts_by_seq ON thoughts(thread_id, seq) WHERE seq > 0;
CREATE INDEX IF NOT EXISTS compactions_by_seq ON compactions(thread_id, seq) WHERE seq > 0;
CREATE INDEX IF NOT EXISTS subagents_by_seq ON subagents(thread_id, seq) WHERE seq > 0;
CREATE INDEX IF NOT EXISTS steers_by_seq ON steers(thread_id, seq) WHERE seq > 0;
CREATE INDEX IF NOT EXISTS notes_by_seq ON notes(thread_id, activity_seq) WHERE activity_seq > 0;
CREATE INDEX IF NOT EXISTS threads_by_session ON threads(harness_session_id);
CREATE INDEX IF NOT EXISTS pending_waits ON waits(thread_id) WHERE pending IS NOT NULL AND held IS NULL;
CREATE INDEX IF NOT EXISTS input_turns_by_task ON task_input_turns(task);
CREATE INDEX IF NOT EXISTS tasks_by_copy ON tasks(copy->>'$.copy_id') WHERE copy IS NOT NULL;
";

pub(super) const SCHEMA: &str = "
CREATE TABLE meta (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
CREATE TABLE harness_catalogs (
    instance TEXT NOT NULL,
    cwd TEXT NOT NULL,
    fingerprint BLOB NOT NULL CHECK(length(fingerprint) = 32),
    offers BLOB NOT NULL,
    PRIMARY KEY (instance, cwd)
);
CREATE TABLE threads (
    id TEXT PRIMARY KEY,
    title TEXT NOT NULL,
    cwd TEXT NOT NULL,
    harness_instance TEXT NOT NULL,
    session_instance TEXT,
    session_continuation_key TEXT,
    harness_name TEXT NOT NULL,
    harness_session_id TEXT,
    model TEXT,
    mode TEXT NOT NULL,
    effort TEXT,
    switches TEXT,
    needs_history INTEGER NOT NULL DEFAULT 0,
    needs_handoff INTEGER NOT NULL DEFAULT 0,
    handoff_kind TEXT,
    handoff_from_harness TEXT,
    pre_move_harness_name TEXT,
    pre_move_kind TEXT,
    pre_move_accent TEXT,
    pre_move_model TEXT,
    pre_move_mode TEXT,
    pre_move_effort TEXT,
    pre_move_named INTEGER NOT NULL DEFAULT 0,
    pending_mode_tightened INTEGER NOT NULL DEFAULT 0,
    title_by TEXT,
    title_through_turn INTEGER DEFAULT 1,
    unread INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    archived INTEGER NOT NULL DEFAULT 0,
    access_config TEXT,
    access_cwd TEXT,
    access_instance TEXT,
    access_session_id TEXT,
    waits_stopped INTEGER NOT NULL DEFAULT 0,
    pending_task_move INTEGER NOT NULL DEFAULT 0,
    project_archive TEXT,
    finished INTEGER NOT NULL DEFAULT 0 CHECK(finished IN (0,1)),
    copy_id TEXT REFERENCES project_copies(id),
    moved_from_cwd TEXT,
    moved_from_folder BLOB,
    planning_session TEXT,
    mode_named INTEGER NOT NULL DEFAULT 0,
    baseline TEXT,
    baseline_instance TEXT,
    project_id TEXT REFERENCES projects(id),
    project_choices TEXT,
    project_state TEXT NOT NULL DEFAULT 'pending' CHECK(project_state IN ('pending','opening','matched','chosen','unavailable'))
);
CREATE UNIQUE INDEX copy_owner ON threads(copy_id) WHERE copy_id IS NOT NULL;
CREATE INDEX thread_working_folder ON threads(cwd);
CREATE INDEX pending_folders ON threads(project_state,cwd) WHERE project_state IN ('opening','pending');
CREATE TABLE thread_moves (
    id TEXT PRIMARY KEY,
    thread_id TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
    turn_number INTEGER NOT NULL,
    from_instance TEXT NOT NULL,
    from_harness_name TEXT NOT NULL,
    from_kind TEXT,
    from_accent TEXT,
    from_model TEXT,
    to_instance TEXT NOT NULL,
    to_harness_name TEXT NOT NULL,
    to_kind TEXT,
    to_accent TEXT,
    to_model TEXT,
    mode_changed_to TEXT,
    continued_session INTEGER NOT NULL DEFAULT 0,
    failed INTEGER NOT NULL DEFAULT 0,
    error TEXT,
    created_at INTEGER NOT NULL,
    UNIQUE(thread_id, turn_number)
);
CREATE TABLE ignored_sessions (
    harness_instance TEXT NOT NULL,
    harness_session_id TEXT NOT NULL,
    reason TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    thread_id TEXT,
    continuation_key TEXT,
    PRIMARY KEY (harness_instance, harness_session_id)
);
CREATE INDEX idx_ignored_sessions_ck ON ignored_sessions(continuation_key, harness_session_id);
CREATE TABLE quiet_sessions (
    harness_instance TEXT NOT NULL,
    harness_session_id TEXT NOT NULL,
    stamp TEXT NOT NULL,
    PRIMARY KEY (harness_instance, harness_session_id)
);
CREATE TABLE idle_compactions (
    thread_id TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
    session_store TEXT NOT NULL,
    session_id TEXT NOT NULL,
    PRIMARY KEY (thread_id, session_store, session_id)
);
CREATE TABLE turns (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    thread_id TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
    goal_project TEXT REFERENCES projects(id) ON DELETE SET NULL,
    child_session_notes INTEGER NOT NULL DEFAULT 0 CHECK(child_session_notes IN (0,1)),
    turn_number INTEGER NOT NULL,
    message TEXT NOT NULL,
    shares TEXT,
    answer TEXT NOT NULL DEFAULT '',
    state TEXT NOT NULL,
    error TEXT,
    mode TEXT,
    origin TEXT,
    created_at INTEGER NOT NULL,
    ended_at INTEGER,
    continuation_ref TEXT,
    import_pending INTEGER NOT NULL DEFAULT 0,
    images TEXT,
    documents TEXT,
    delegate TEXT,
    assignment_start TEXT CHECK(assignment_start IN ('initial','resume','send-again')),
    started_from TEXT,
    done_when TEXT,
    stop_when TEXT,
    failure TEXT,
    error_is_ours INTEGER NOT NULL DEFAULT 0,
    incomplete INTEGER NOT NULL DEFAULT 0,
    private_activity INTEGER NOT NULL DEFAULT 0 CHECK(private_activity IN (0,1)),
    from_person INTEGER NOT NULL DEFAULT 0,
    sent_by INTEGER,
    sent_input INTEGER,
    sender TEXT,
    prompted INTEGER NOT NULL DEFAULT 0,
    continues INTEGER,
    resume_after INTEGER CHECK(resume_after>turn_number),
    UNIQUE(thread_id, turn_number)
);
CREATE TRIGGER title_source_turns AFTER UPDATE OF title,title_by ON threads
WHEN NEW.title IS NOT OLD.title OR NEW.title_by IS NOT OLD.title_by
BEGIN
    UPDATE threads SET title_through_turn=CASE WHEN NEW.title_by='person' THEN 1
        WHEN NEW.needs_history OR OLD.needs_history OR NEW.title_through_turn IS NULL THEN NULL
        ELSE (SELECT max(turn_number) FROM turns WHERE thread_id=NEW.id) END
    WHERE id=NEW.id;
END;
CREATE INDEX working_turns ON turns(thread_id, turn_number) WHERE state = 'working';
CREATE INDEX goal_project_turns ON turns(goal_project) WHERE goal_project IS NOT NULL;
CREATE INDEX child_note_turns ON turns(thread_id,turn_number) WHERE child_session_notes;
CREATE TRIGGER end_child_note_session AFTER UPDATE OF harness_session_id,session_instance ON threads
WHEN OLD.harness_session_id<>'' AND
    (NEW.harness_session_id IS NOT OLD.harness_session_id OR NEW.session_instance IS NOT OLD.session_instance)
BEGIN
    UPDATE turns SET child_session_notes=0 WHERE thread_id=NEW.id AND child_session_notes;
END;
CREATE UNIQUE INDEX resuming_turns ON turns(thread_id,resume_after) WHERE resume_after IS NOT NULL;
CREATE INDEX completed_replies ON turns(thread_id,coalesce(resume_after,turn_number) DESC,turn_number)
    WHERE state='done' AND ended_at IS NOT NULL AND import_pending=0 AND answer<>'';
CREATE VIEW thread_activity AS
    SELECT t.id AS thread_id, newest.turn_number AS latest_turn,
           coalesce(prompt.turn_number,newest.turn_number) AS turn_number
      FROM threads t
      LEFT JOIN turns newest ON newest.thread_id=t.id AND newest.turn_number=(
          SELECT max(turn_number) FROM turns WHERE thread_id=t.id)
      LEFT JOIN turns prompt ON prompt.thread_id=t.id AND prompt.resume_after=newest.turn_number
          AND newest.state<>'working';
CREATE TABLE acts (
    id TEXT PRIMARY KEY,
    thread_id TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
    turn_number INTEGER NOT NULL,
    harness_call_id TEXT NOT NULL,
    kind TEXT NOT NULL,
    title TEXT NOT NULL,
    state TEXT NOT NULL,
    detail TEXT,
    seq INTEGER NOT NULL,
    at INTEGER,
    test_command INTEGER NOT NULL DEFAULT 0,
    UNIQUE(thread_id, turn_number, harness_call_id)
);
CREATE INDEX test_commands ON acts(thread_id,turn_number) WHERE test_command;
CREATE TABLE thoughts (
    id TEXT PRIMARY KEY,
    thread_id TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
    turn_number INTEGER NOT NULL,
    harness_thought_id TEXT,
    text TEXT NOT NULL DEFAULT '',
    seq INTEGER NOT NULL,
    at INTEGER NOT NULL,
    UNIQUE(thread_id, turn_number, harness_thought_id)
);
CREATE INDEX thoughts_by_turn ON thoughts(thread_id, turn_number);
CREATE TABLE text_parts (
    turn_id INTEGER NOT NULL REFERENCES turns(id) ON DELETE CASCADE,
    thought TEXT NOT NULL,
    bytes INTEGER NOT NULL,
    text TEXT NOT NULL,
    PRIMARY KEY(turn_id,thought,bytes)
) WITHOUT ROWID;
CREATE VIEW saved_text AS
    SELECT turn_id,thought,group_concat(text,'' ORDER BY bytes) AS body
    FROM text_parts GROUP BY turn_id,thought;
CREATE TRIGGER finish_text AFTER UPDATE OF state ON turns
WHEN OLD.state='working' AND NEW.state<>'working'
 AND EXISTS(SELECT 1 FROM text_parts WHERE turn_id=NEW.id)
BEGIN
    UPDATE turns SET answer=answer||s.body FROM saved_text s
        WHERE turns.id=NEW.id AND s.turn_id=NEW.id AND s.thought='';
    UPDATE thoughts SET text=text||s.body FROM saved_text s
        WHERE s.turn_id=NEW.id AND s.thought=thoughts.id;
    DELETE FROM text_parts WHERE turn_id=NEW.id;
END;
CREATE TABLE compactions (
    id TEXT PRIMARY KEY,
    thread_id TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
    turn_number INTEGER NOT NULL,
    harness_compaction_id TEXT,
    state TEXT NOT NULL,
    started_at INTEGER NOT NULL,
    ended_at INTEGER,
    seq INTEGER NOT NULL,
    at INTEGER NOT NULL,
    UNIQUE(thread_id, turn_number, harness_compaction_id)
);
CREATE INDEX compactions_by_turn ON compactions(thread_id, turn_number);
CREATE TABLE notes (
    id TEXT PRIMARY KEY,
    thread_id TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
    turn_number INTEGER NOT NULL,
    raw_json TEXT NOT NULL,
    plain_text TEXT NOT NULL,
    after_turn INTEGER NOT NULL DEFAULT 0,
    seq INTEGER NOT NULL,
    at INTEGER,
    activity_seq INTEGER
);
CREATE INDEX notes_by_turn ON notes(thread_id, turn_number);
CREATE TABLE requests (
    id TEXT PRIMARY KEY,
    thread_id TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
    turn_number INTEGER NOT NULL,
    act_id TEXT,
    subagent_id TEXT,
    proposed_goal TEXT REFERENCES project_goals(id) ON DELETE SET NULL,
    kind TEXT NOT NULL,
    title TEXT NOT NULL,
    detail TEXT,
    path TEXT,
    answers TEXT NOT NULL,
    state TEXT NOT NULL,
    answer TEXT,
    seq INTEGER NOT NULL,
    questions TEXT,
    choice TEXT
);
CREATE INDEX requests_by_turn ON requests(thread_id, turn_number);
CREATE INDEX waiting_requests ON requests(thread_id) WHERE state = 'waiting';
CREATE TABLE subagents (
    id TEXT PRIMARY KEY,
    parent TEXT REFERENCES subagents(id) ON DELETE SET NULL,
    thread_id TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
    turn_number INTEGER NOT NULL,
    owner_turn INTEGER CHECK(owner_turn=turn_number),
    pending_launch INTEGER CHECK(pending_launch IS NULL OR owner_turn IS NULL),
    harness_instance TEXT NOT NULL,
    harness_session_id TEXT NOT NULL,
    title TEXT NOT NULL,
    state TEXT NOT NULL,
    error TEXT,
    created_at INTEGER NOT NULL,
    ended_at INTEGER,
    seq INTEGER NOT NULL,
    at INTEGER
);
CREATE UNIQUE INDEX live_subagent_session ON subagents(thread_id, harness_session_id) WHERE state='working';
CREATE INDEX pending_launches ON subagents(thread_id,pending_launch) WHERE pending_launch IS NOT NULL;
CREATE INDEX subagent_runs ON subagents(thread_id, harness_session_id, seq DESC);
CREATE INDEX subagents_by_turn ON subagents(thread_id, turn_number);
CREATE INDEX working_subagents ON subagents(thread_id, turn_number) WHERE state = 'working';
CREATE TABLE subagent_messages (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    subagent_id TEXT NOT NULL REFERENCES subagents(id) ON DELETE CASCADE,
    role TEXT NOT NULL,
    text TEXT NOT NULL,
    seq INTEGER NOT NULL,
    place INTEGER
);
CREATE INDEX subagent_message_order ON subagent_messages(subagent_id, seq);
CREATE TABLE steers (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    thread_id TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
    turn_number INTEGER NOT NULL,
    text TEXT NOT NULL,
    shares TEXT,
    at INTEGER NOT NULL,
    seq INTEGER NOT NULL,
    created_at INTEGER NOT NULL,
    images TEXT,
    documents TEXT,
    sent_by INTEGER,
    sent_input INTEGER,
    sender TEXT
);
CREATE INDEX steers_by_turn ON steers(thread_id, turn_number);
CREATE TABLE queued (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    id TEXT NOT NULL UNIQUE,
    thread_id TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
    turn_number INTEGER NOT NULL,
    text TEXT NOT NULL,
    from_surface INTEGER NOT NULL DEFAULT 0,
    from_person INTEGER NOT NULL DEFAULT 0,
    had_shares INTEGER NOT NULL DEFAULT 0,
    state TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    requires_caller INTEGER NOT NULL DEFAULT 0,
    return_from INTEGER,
    images TEXT,
    documents TEXT,
    delegate TEXT,
    sent_by INTEGER,
    sent_input INTEGER,
    sender TEXT,
    mode TEXT,
    goal TEXT,
    goal_revision INTEGER,
    goal_mode TEXT,
    goal_instance TEXT,
    goal_source INTEGER REFERENCES goal_turns(id) ON DELETE SET NULL,
    CHECK(goal IS NULL OR goal_source IS NULL),
    CHECK((goal IS NULL)=(goal_revision IS NULL)),
    FOREIGN KEY(goal,goal_revision) REFERENCES goal_revisions(goal,revision) ON DELETE SET NULL
);
CREATE INDEX queued_goal ON queued(goal) WHERE goal IS NOT NULL;
CREATE INDEX queued_source ON queued(goal_source) WHERE goal_source IS NOT NULL;
CREATE INDEX queued_by_turn ON queued(thread_id, turn_number);
CREATE INDEX waiting_messages ON queued(thread_id, turn_number) WHERE state = 'queued';
CREATE TABLE root_asks (
    id TEXT PRIMARY KEY,
    thread_id TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
    turn_number INTEGER NOT NULL,
    request TEXT NOT NULL,
    title TEXT NOT NULL,
    created_at INTEGER NOT NULL
);
CREATE TRIGGER private_root_ask AFTER INSERT ON root_asks
BEGIN
    UPDATE turns SET private_activity=1 WHERE thread_id=NEW.thread_id AND turn_number=NEW.turn_number;
END;
CREATE TABLE subagent_acts (
    id TEXT PRIMARY KEY,
    subagent_id TEXT NOT NULL REFERENCES subagents(id) ON DELETE CASCADE,
    thread_id TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
    harness_call_id TEXT NOT NULL,
    kind TEXT NOT NULL,
    title TEXT NOT NULL,
    state TEXT NOT NULL,
    detail TEXT,
    seq INTEGER NOT NULL,
    at INTEGER,
    UNIQUE(subagent_id, harness_call_id)
);
CREATE TABLE waits (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    id TEXT NOT NULL UNIQUE,
    thread_id TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
    kind TEXT NOT NULL,
    spec TEXT NOT NULL,
    what TEXT NOT NULL,
    repeat INTEGER NOT NULL DEFAULT 0,
    held TEXT,
    held_at INTEGER,
    lifted_at INTEGER,
    next_at INTEGER,
    pending TEXT,
    fired TEXT NOT NULL DEFAULT '[]',
    turns INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL,
    goal_source INTEGER REFERENCES goal_turns(id) ON DELETE SET NULL,
    note_input INTEGER REFERENCES goal_note_inputs(id) ON DELETE CASCADE,
    reminder_task TEXT,
    retry_after_stop INTEGER CHECK(retry_after_stop IS NULL OR (kind='time' AND repeat=0 AND retry_after_stop IN (0,1)))
);
CREATE UNIQUE INDEX wait_retry ON waits(thread_id) WHERE retry_after_stop IS NOT NULL;
CREATE TRIGGER stop_retry AFTER UPDATE OF waits_stopped ON threads
WHEN NEW.waits_stopped=1
BEGIN
    UPDATE waits SET retry_after_stop=0 WHERE thread_id=NEW.id AND retry_after_stop=1;
END;
CREATE INDEX wait_goal ON waits(goal_source) WHERE goal_source IS NOT NULL;
CREATE INDEX wait_note_input ON waits(note_input) WHERE note_input IS NOT NULL;
CREATE TABLE task_groups (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    id TEXT NOT NULL UNIQUE,
    parent_thread TEXT NOT NULL,
    parent_turn INTEGER NOT NULL,
    note_input INTEGER REFERENCES goal_note_inputs(id) ON DELETE CASCADE,
    caller_key TEXT NOT NULL,
    request_hash TEXT NOT NULL,
    delivery TEXT NOT NULL DEFAULT 'manual' CHECK (delivery IN ('manual','collecting','ready','held','suppressed','delivered')),
    return_turn INTEGER,
    created_at INTEGER NOT NULL,
    recovery_version INTEGER NOT NULL DEFAULT 0,
    purpose TEXT,
    folder_id TEXT NOT NULL,
    stopped INTEGER NOT NULL DEFAULT 0 CHECK(stopped=0 OR (stopped=1 AND delivery='suppressed')),
    report_only_stop INTEGER NOT NULL DEFAULT 0 CHECK(report_only_stop=0 OR (report_only_stop=1 AND delivery='suppressed' AND NOT stopped)),
    report TEXT NOT NULL DEFAULT 'group',
    on_hold INTEGER NOT NULL DEFAULT 0,
    needs_decision INTEGER NOT NULL DEFAULT 0 CHECK(needs_decision=0 OR on_hold<>0),
    heard_turn INTEGER,
    within_task TEXT,
    FOREIGN KEY(parent_thread, parent_turn) REFERENCES turns(thread_id, turn_number) ON DELETE CASCADE,
    FOREIGN KEY(parent_thread, return_turn) REFERENCES turns(thread_id, turn_number) ON DELETE CASCADE,
    UNIQUE(parent_thread, parent_turn, caller_key),
    UNIQUE(parent_thread, return_turn),
    CHECK ((delivery = 'delivered') = (return_turn IS NOT NULL))
);
CREATE INDEX task_groups_history ON task_groups(parent_thread, seq);
CREATE INDEX held_task_groups ON task_groups(parent_thread, parent_turn, seq) WHERE delivery='held';
CREATE INDEX ready_task_groups ON task_groups(parent_thread,id) WHERE delivery='ready';
CREATE INDEX groups_within_task ON task_groups(within_task) WHERE within_task IS NOT NULL;
CREATE TABLE task_version_paths (
    group_id TEXT PRIMARY KEY NOT NULL REFERENCES task_groups(id) ON DELETE CASCADE,
    paths BLOB NOT NULL,
    fingerprint BLOB NOT NULL CHECK(length(fingerprint) = 32)
);
CREATE TABLE task_discussions (
    group_id TEXT PRIMARY KEY NOT NULL REFERENCES task_groups(id) ON DELETE CASCADE,
    revision INTEGER NOT NULL DEFAULT 0,
    sent INTEGER NOT NULL DEFAULT 0,
    limited INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE task_messages (
    group_id TEXT NOT NULL REFERENCES task_discussions(group_id) ON DELETE CASCADE,
    number INTEGER NOT NULL,
    caller_key TEXT NOT NULL,
    depth INTEGER NOT NULL,
    entry TEXT NOT NULL,
    note_input INTEGER REFERENCES goal_note_inputs(id) ON DELETE CASCADE,
    sender TEXT GENERATED ALWAYS AS (json_extract(entry,'$.sender.thread')) NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
    origin TEXT GENERATED ALWAYS AS (json_extract(entry,'$.origin.thread')) NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
    recipient TEXT GENERATED ALWAYS AS (json_extract(entry,'$.to')) REFERENCES threads(id) ON DELETE CASCADE,
    reply_to INTEGER GENERATED ALWAYS AS (json_extract(entry,'$.reply_to')),
    PRIMARY KEY(group_id,number),
    FOREIGN KEY(group_id,reply_to) REFERENCES task_messages(group_id,number) ON DELETE CASCADE,
    UNIQUE(group_id,sender,caller_key)
);
CREATE TRIGGER forget_task_message AFTER DELETE ON task_messages BEGIN
    UPDATE task_discussions SET revision=revision+1 WHERE group_id=OLD.group_id;
END;
CREATE TABLE tasks (
    id TEXT PRIMARY KEY NOT NULL,
    group_id TEXT NOT NULL REFERENCES task_groups(id) ON DELETE CASCADE,
    position INTEGER NOT NULL CHECK (position BETWEEN 0 AND 2),
    instance TEXT NOT NULL,
    model TEXT NOT NULL,
    effort TEXT NOT NULL,
    cwd TEXT NOT NULL,
    access TEXT NOT NULL,
    limited_to TEXT NOT NULL CHECK (limited_to IN ('parent','files-only','commands','commands-with-scratch')),
    state TEXT NOT NULL CHECK (state IN ('starting','working','done','failed','stopped','interrupted','refused')),
    created_at INTEGER NOT NULL,
    ended_at INTEGER,
    error TEXT,
    child_thread TEXT,
    child_turn INTEGER,
    purpose TEXT,
    stop_scope TEXT CHECK(stop_scope IN ('thread','task')),
    at INTEGER NOT NULL,
    seq INTEGER NOT NULL,
    stop_queue_through INTEGER,
    chosen TEXT,
    why TEXT,
    files TEXT,
    copy TEXT,
    system_copy TEXT CHECK (system_copy IS NULL OR (copy IS NULL AND limited_to<>'parent' AND can_delegate=0)),
    progress_turn INTEGER,
    starts INTEGER NOT NULL DEFAULT 1,
    start_failure TEXT,
    last_start_failed INTEGER NOT NULL DEFAULT 0,
    person_chose INTEGER NOT NULL CHECK(person_chose IN (0,1)),
    deleted_prompt_may_have_been_sent INTEGER CHECK(deleted_prompt_may_have_been_sent IN (0,1)),
    retained_goal_denial INTEGER NOT NULL DEFAULT 0 CHECK(retained_goal_denial IN (0,1)),
    used_goal_notes INTEGER NOT NULL DEFAULT 0 CHECK(used_goal_notes IN (0,1)),
    goal_sent_turn INTEGER CHECK(goal_sent_turn>0),
    goal_attempt_turn INTEGER CHECK(goal_attempt_turn>0),
    goal_copy_id TEXT,
    replaced_turn INTEGER,
    return_turn INTEGER,
    read_turn INTEGER,
    notice_turn INTEGER,
    can_delegate INTEGER NOT NULL DEFAULT 0 CHECK(can_delegate IN (0,1)),
    decided INTEGER NOT NULL DEFAULT 0 CHECK(decided IN (0,1)),
    UNIQUE(child_thread, child_turn),
    FOREIGN KEY(child_thread, child_turn) REFERENCES turns(thread_id, turn_number) ON DELETE SET NULL,
    UNIQUE(group_id, position),
    CHECK ((child_thread IS NULL) = (child_turn IS NULL)),
    CHECK (state <> 'refused' OR child_thread IS NULL),
    CHECK ((state IN ('starting','working')) = (ended_at IS NULL))
);
CREATE INDEX active_tasks ON tasks(group_id) WHERE ended_at IS NULL;
CREATE INDEX task_child_history ON tasks(child_thread);
CREATE INDEX tasks_with_parent_access ON tasks(group_id) WHERE limited_to='parent';
CREATE TABLE task_input_turns (
    turn INTEGER PRIMARY KEY REFERENCES turns(id) ON DELETE CASCADE,
    task TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE
);
CREATE TABLE reminder_attempts (
    turn INTEGER PRIMARY KEY REFERENCES turns(id) ON DELETE CASCADE,
    wait_id TEXT NOT NULL,
    task TEXT NOT NULL,
    assigned INTEGER NOT NULL,
    retired_instance TEXT,
    withdrawal_turn INTEGER,
    folder BLOB CHECK(folder IS NULL OR typeof(folder)='blob' AND length(folder)=32),
    attempted INTEGER NOT NULL DEFAULT 0 CHECK(attempted IN (0,1))
);
CREATE VIEW open_assignment_turns AS
SELECT c.thread_id,c.turn_number,c.id AS turn,t.id AS task
FROM turns c JOIN tasks t ON t.child_thread=c.thread_id
WHERE t.ended_at IS NULL AND t.child_turn<=c.turn_number
  AND NOT EXISTS (SELECT 1 FROM turns l WHERE l.thread_id=c.thread_id AND l.turn_number>t.child_turn
                  AND l.turn_number<=c.turn_number AND l.origin IS NOT 'harness')
  AND NOT EXISTS (SELECT 1 FROM promotions WHERE child_thread=c.thread_id);
CREATE TRIGGER task_desktop_turn AFTER INSERT ON root_asks BEGIN
    INSERT OR IGNORE INTO task_input_turns(turn,task)
    SELECT turn,task FROM open_assignment_turns WHERE thread_id=NEW.thread_id AND turn_number=NEW.turn_number;
END;
CREATE UNIQUE INDEX active_child ON tasks(child_thread) WHERE ended_at IS NULL;
CREATE TABLE fleet_outbox (
    task TEXT PRIMARY KEY NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    pair TEXT NOT NULL,
    binding TEXT NOT NULL,
    work TEXT NOT NULL,
    summary TEXT NOT NULL,
    contact INTEGER NOT NULL DEFAULT 0,
    answer TEXT
);
CREATE TABLE fleet_stop_branches (
    assignment TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    member TEXT REFERENCES fleet_outbox(task) ON DELETE SET NULL,
    lost TEXT CHECK (lost IN ('closed','stop-unconfirmed')),
    UNIQUE(assignment,member)
);
CREATE INDEX fleet_stop_member ON fleet_stop_branches(member);
CREATE TRIGGER stop_fleet_group AFTER UPDATE OF delivery ON task_groups
WHEN NEW.delivery='suppressed' AND NOT NEW.report_only_stop AND (OLD.delivery<>'suppressed' OR OLD.report_only_stop) BEGIN
    UPDATE tasks SET stop_scope=coalesce(stop_scope,'thread')
    WHERE group_id=NEW.id AND ended_at IS NULL
      AND id IN (SELECT task FROM fleet_outbox WHERE NOT (summary->>'$.independent'));
    UPDATE tasks SET state='stopped',ended_at=unixepoch()
    WHERE group_id=NEW.id AND ended_at IS NULL AND stop_scope IS NOT NULL
      AND id IN (SELECT task FROM fleet_outbox WHERE contact=0);
    UPDATE fleet_outbox SET summary=json_set(summary,'$.state','stopped','$.unconfirmed',json('false'))
    WHERE contact=0 AND task IN (SELECT id FROM tasks WHERE group_id=NEW.id AND state='stopped');
END;
CREATE TABLE fleet_inbox (
    pairing TEXT NOT NULL,
    member_hash TEXT NOT NULL,
    slot_hash TEXT NOT NULL,
    binding TEXT NOT NULL,
    work_hash TEXT,
    outcome TEXT NOT NULL CHECK(outcome IN ('accepted','refused','stopped')),
    task TEXT UNIQUE REFERENCES tasks(id) ON DELETE SET NULL,
    summary TEXT,
    deleted_child TEXT,
    independent INTEGER NOT NULL DEFAULT 0,
    withheld INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (pairing,member_hash),
    UNIQUE (pairing,slot_hash)
) WITHOUT ROWID;
CREATE TRIGGER forget_fleet_source AFTER UPDATE OF task ON fleet_inbox
WHEN NEW.task IS NULL BEGIN
    UPDATE fleet_inbox SET summary=NULL,deleted_child=NULL,independent=0,withheld=0
    WHERE pairing=NEW.pairing AND member_hash=NEW.member_hash;
END;
CREATE TABLE waiting_tasks (
    task TEXT PRIMARY KEY NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    assignment TEXT NOT NULL,
    allowed INTEGER NOT NULL CHECK (allowed IN (0,1))
);
CREATE TABLE task_prerequisites (
    task TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    prerequisite TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    PRIMARY KEY (task, prerequisite)
) WITHOUT ROWID;
CREATE INDEX task_dependents ON task_prerequisites(prerequisite);
CREATE TABLE promotions (
    child_thread TEXT PRIMARY KEY NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
    fleet TEXT,
    parent_thread TEXT NOT NULL,
    parent_turn INTEGER NOT NULL,
    group_id TEXT NOT NULL,
    task_id TEXT NOT NULL,
    instance TEXT NOT NULL,
    model TEXT NOT NULL,
    effort TEXT NOT NULL,
    cwd TEXT NOT NULL,
    access TEXT NOT NULL,
    limited_to TEXT NOT NULL CHECK (limited_to IN ('parent','files-only','commands','commands-with-scratch')),
    child_turn INTEGER NOT NULL,
    folder_id TEXT NOT NULL,
    discussion_profile INTEGER NOT NULL DEFAULT 0,
    can_delegate INTEGER NOT NULL DEFAULT 0 CHECK(can_delegate IN (0,1))
);
CREATE TABLE projects (
    id TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL,
    pinned INTEGER NOT NULL DEFAULT 0 CHECK(pinned IN (0,1)),
    visibility TEXT NOT NULL DEFAULT 'visible' CHECK(visibility IN ('visible','missing','removed')),
    archive_id TEXT,
    archive_epoch INTEGER NOT NULL DEFAULT 0,
    scripts TEXT NOT NULL DEFAULT '[]',
    trusted_setup TEXT NOT NULL DEFAULT '[]',
    default_instance TEXT,
    default_model TEXT,
    default_effort TEXT,
    default_mode TEXT,
    default_switches TEXT,
    default_workspace TEXT NOT NULL DEFAULT 'root' CHECK(default_workspace IN ('root','copy')),
    icon TEXT NOT NULL DEFAULT 'folder'
);
CREATE TABLE project_folders (
    project TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    path TEXT NOT NULL,
    identity TEXT NOT NULL,
    main INTEGER NOT NULL CHECK(main IN (0,1)),
    missing INTEGER NOT NULL DEFAULT 0 CHECK(missing IN (0,1)),
    PRIMARY KEY(project,identity),
    UNIQUE(project,path)
);
CREATE UNIQUE INDEX primary_folder ON project_folders(project) WHERE main=1;
CREATE INDEX folder_identity ON project_folders(identity);
CREATE INDEX folders_by_path ON project_folders(path);
CREATE TABLE project_links (
    local TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    owner TEXT NOT NULL,
    project TEXT NOT NULL,
    link TEXT NOT NULL,
    PRIMARY KEY(local,owner),
    UNIQUE(owner,project)
);
CREATE TABLE linked_messages (
    operation BLOB PRIMARY KEY NOT NULL,
    destination BLOB NOT NULL,
    digest BLOB,
    thread TEXT REFERENCES threads(id) ON DELETE SET NULL,
    turn INTEGER NOT NULL,
    start TEXT
);
CREATE INDEX linked_thread ON linked_messages(thread);
CREATE TRIGGER retire_linked_thread AFTER UPDATE OF project_id,cwd ON threads
WHEN NEW.project_id IS NOT OLD.project_id OR NEW.cwd IS NOT OLD.cwd
BEGIN
    UPDATE linked_messages SET thread=NULL,digest=NULL,start=NULL WHERE thread=OLD.id;
END;
CREATE TRIGGER forget_linked_message AFTER UPDATE OF thread ON linked_messages
WHEN NEW.thread IS NULL AND OLD.thread IS NOT NULL
BEGIN
    UPDATE linked_messages SET digest=NULL,start=NULL WHERE operation=NEW.operation;
END;
CREATE TABLE project_copies (
    sequence INTEGER PRIMARY KEY,
    id TEXT NOT NULL UNIQUE,
    project TEXT NOT NULL REFERENCES projects(id),
    request_key TEXT NOT NULL,
    request TEXT NOT NULL,
    source_identity TEXT NOT NULL,
    branch TEXT,
    details TEXT NOT NULL,
    working_path TEXT GENERATED ALWAYS AS (CASE WHEN json_valid(details) THEN details->>'$.working.path' END),
    detached_work INTEGER NOT NULL DEFAULT 0,
    setup TEXT,
    UNIQUE(project,request_key),
    UNIQUE(source_identity,branch)
);
CREATE INDEX copies_by_project ON project_copies(project,sequence);
CREATE INDEX copies_by_working_path ON project_copies(project,working_path);
CREATE TABLE project_notes (
    sequence INTEGER PRIMARY KEY,
    id TEXT NOT NULL UNIQUE,
    project TEXT NOT NULL REFERENCES projects(id),
    kind TEXT NOT NULL CHECK(kind IN ('decision','fact','question','reference')),
    text TEXT NOT NULL,
    source TEXT,
    from_agent INTEGER NOT NULL CHECK(from_agent IN (0,1)),
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    revision INTEGER NOT NULL
);
CREATE INDEX notes_by_project ON project_notes(project,created_at,sequence);
CREATE TABLE project_conversations (
    project TEXT PRIMARY KEY NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    thread TEXT NOT NULL UNIQUE REFERENCES threads(id) ON DELETE CASCADE,
    UNIQUE(project,thread)
);
CREATE TABLE project_goals (
    sequence INTEGER PRIMARY KEY AUTOINCREMENT,
    id TEXT NOT NULL UNIQUE,
    project TEXT NOT NULL,
    thread TEXT NOT NULL,
    turn INTEGER NOT NULL,
    FOREIGN KEY(project,thread) REFERENCES project_conversations(project,thread) ON DELETE CASCADE,
    FOREIGN KEY(thread,turn) REFERENCES turns(thread_id,turn_number) ON DELETE CASCADE
);
CREATE INDEX conversation_goals ON project_goals(project,thread,sequence);
CREATE INDEX goals_by_turn ON project_goals(thread,turn);
CREATE TABLE goal_keys (
    key_hash BLOB PRIMARY KEY NOT NULL
);
CREATE TABLE goal_revisions (
    goal TEXT NOT NULL REFERENCES project_goals(id) ON DELETE CASCADE,
    revision INTEGER NOT NULL CHECK(revision>0),
    text TEXT NOT NULL,
    done_when TEXT,
    stop_when TEXT,
    state TEXT NOT NULL CHECK(state IN ('open','finished','stopped','awaiting-review')),
    actor TEXT NOT NULL CHECK(actor IN ('drawer','terminal','agent')),
    action TEXT NOT NULL CHECK(action IN ('add','edit','correct','finish','reopen','stop','resume')),
    changed INTEGER NOT NULL,
    key_hash BLOB NOT NULL UNIQUE REFERENCES goal_keys(key_hash),
    digest BLOB NOT NULL,
    PRIMARY KEY(goal,revision)
);
CREATE TABLE goal_requests (
    goal TEXT NOT NULL,
    revision INTEGER NOT NULL,
    thread TEXT NOT NULL,
    turn INTEGER NOT NULL,
    PRIMARY KEY(goal,revision),
    FOREIGN KEY(goal,revision) REFERENCES goal_revisions(goal,revision) ON DELETE CASCADE,
    FOREIGN KEY(thread,turn) REFERENCES turns(thread_id,turn_number) ON DELETE CASCADE
);
CREATE INDEX goal_requests_by_turn ON goal_requests(thread,turn);
CREATE TABLE goal_integrations (
    sequence INTEGER PRIMARY KEY AUTOINCREMENT,
    point TEXT NOT NULL UNIQUE,
    goal TEXT NOT NULL,
    revision INTEGER NOT NULL,
    FOREIGN KEY(goal,revision) REFERENCES goal_revisions(goal,revision) ON DELETE CASCADE
);
CREATE INDEX integrations_by_goal ON goal_integrations(goal,sequence);
CREATE TABLE goal_turns (
    id INTEGER PRIMARY KEY,
    thread TEXT NOT NULL,
    turn INTEGER NOT NULL,
    goal TEXT NOT NULL,
    revision INTEGER NOT NULL,
    assignment TEXT REFERENCES tasks(id) ON DELETE CASCADE,
    dispatch_attempted INTEGER NOT NULL DEFAULT 0 CHECK(dispatch_attempted IN (0,1)),
    completed INTEGER UNIQUE,
    latest_application INTEGER,
    instance TEXT,
    copy_id TEXT,
    cwd TEXT,
    wake_turn INTEGER,
    wake_mode TEXT,
    wake_model TEXT,
    wake_wait TEXT,
    wake_what TEXT,
    wake_note TEXT,
    wake_input INTEGER REFERENCES goal_note_inputs(id) ON DELETE CASCADE,
    wake_event TEXT,
    wake_root TEXT,
    wake_hold TEXT,
    UNIQUE(thread,turn),
    FOREIGN KEY(thread,turn) REFERENCES turns(thread_id,turn_number) ON DELETE CASCADE,
    FOREIGN KEY(goal,revision) REFERENCES goal_revisions(goal,revision) ON DELETE CASCADE
);
CREATE INDEX goal_work ON goal_turns(goal,revision);
CREATE INDEX goal_assignments ON goal_turns(assignment) WHERE assignment IS NOT NULL;
CREATE INDEX returned_plans ON goal_turns(wake_input) WHERE wake_input IS NOT NULL;
CREATE INDEX returned_plan_wait ON goal_turns(wake_wait) WHERE wake_note IS NOT NULL;
CREATE INDEX group_note_input ON task_groups(note_input) WHERE note_input IS NOT NULL;
CREATE INDEX message_note_input ON task_messages(note_input) WHERE note_input IS NOT NULL;
CREATE TABLE goal_note_sources (
    id INTEGER PRIMARY KEY,
    sequence INTEGER NOT NULL UNIQUE,
    turn_id INTEGER NOT NULL REFERENCES turns(id) ON DELETE CASCADE,
    project TEXT REFERENCES projects(id) ON DELETE SET NULL,
    note TEXT REFERENCES project_notes(id) ON DELETE SET NULL,
    revision INTEGER NOT NULL,
    UNIQUE(turn_id,note,revision)
);
CREATE INDEX goal_notes_by_note ON goal_note_sources(note) WHERE note IS NOT NULL;
CREATE TABLE goal_note_inputs (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    turn_id INTEGER NOT NULL REFERENCES turns(id) ON DELETE CASCADE,
    source INTEGER REFERENCES goal_note_sources(id) ON DELETE SET NULL,
    reader TEXT REFERENCES threads(id) ON DELETE SET NULL,
    UNIQUE(turn_id,source,reader)
);
CREATE INDEX goal_note_inputs_by_turn ON goal_note_inputs(turn_id,id);
CREATE INDEX goal_note_inputs_by_source ON goal_note_inputs(source) WHERE source IS NOT NULL;
CREATE INDEX goal_note_inputs_by_reader ON goal_note_inputs(reader) WHERE reader IS NOT NULL;
CREATE VIEW goal_note_readers AS
    SELECT id,thread_id,turn_number,(SELECT max(id) FROM goal_note_inputs WHERE turn_id=t.id) AS last_input
    FROM turns t WHERE EXISTS(SELECT 1 FROM goal_note_inputs WHERE turn_id=t.id);
CREATE TRIGGER goal_destination AFTER INSERT ON goal_turns
BEGIN
    UPDATE turns SET goal_project=(SELECT project FROM project_goals WHERE id=NEW.goal)
        WHERE thread_id=NEW.thread AND turn_number=NEW.turn;
    UPDATE goal_turns SET instance=t.harness_instance,copy_id=t.copy_id,cwd=t.cwd,
        wake_mode=t.mode,wake_model=t.model FROM threads t
        WHERE t.id=NEW.thread AND goal_turns.id=NEW.id;
END;
CREATE TRIGGER goal_completion AFTER UPDATE OF ended_at ON turns
WHEN OLD.ended_at IS NULL AND NEW.ended_at IS NOT NULL
BEGIN
    UPDATE goal_turns SET completed=(SELECT coalesce(max(completed),0)+1 FROM goal_turns),
        latest_application=(SELECT max(sequence) FROM goal_integrations WHERE goal=goal_turns.goal)
        WHERE thread=NEW.thread_id AND turn=NEW.turn_number;
END;
CREATE TRIGGER goal_assignment_dispatch AFTER UPDATE OF prompted,started_from ON turns
WHEN NEW.origin='assignment' AND (NEW.prompted OR NEW.started_from IS NOT NULL)
BEGIN
    UPDATE tasks SET goal_attempt_turn=NEW.turn_number,
        goal_sent_turn=CASE WHEN NEW.prompted THEN NEW.turn_number ELSE goal_sent_turn END
    WHERE child_thread=NEW.thread_id AND child_turn=NEW.turn_number;
END;
CREATE TABLE goal_routes (
    group_id TEXT PRIMARY KEY NOT NULL REFERENCES task_groups(id) ON DELETE CASCADE,
    goal TEXT NOT NULL,
    revision INTEGER NOT NULL,
    linked_after_completion INTEGER CHECK(linked_after_completion>=0),
    linked_prior_denials TEXT CHECK(linked_prior_denials IS NULL OR json_type(linked_prior_denials)='array'),
    CHECK((linked_after_completion IS NULL)=(linked_prior_denials IS NULL)),
    FOREIGN KEY(goal,revision) REFERENCES goal_revisions(goal,revision) ON DELETE CASCADE
);
CREATE INDEX groups_by_goal ON goal_routes(goal,revision);
CREATE VIEW goal_group_origins AS
    SELECT group_id,goal,revision,NULL AS assignment FROM goal_routes
    UNION ALL
    SELECT g.id,w.goal,w.revision,w.assignment FROM task_groups g
        JOIN goal_turns w ON w.thread=g.parent_thread AND w.turn=g.parent_turn
        WHERE NOT EXISTS (SELECT 1 FROM goal_routes r WHERE r.group_id=g.id);
CREATE TABLE goal_handoffs (
    thread TEXT PRIMARY KEY NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
    movement TEXT NOT NULL UNIQUE REFERENCES thread_moves(id) ON DELETE CASCADE,
    session TEXT NOT NULL,
    mode TEXT NOT NULL,
    delivery_turn INTEGER
);
CREATE TABLE goal_wakes (
    wait_id TEXT UNIQUE REFERENCES waits(id) ON DELETE CASCADE,
    group_id TEXT UNIQUE REFERENCES task_groups(id) ON DELETE CASCADE,
    instance TEXT NOT NULL,
    mode TEXT NOT NULL,
    model TEXT,
    cwd TEXT NOT NULL,
    copy_id TEXT,
    failures INTEGER NOT NULL DEFAULT 0,
    held TEXT,
    receipt TEXT,
    pending_move TEXT REFERENCES goal_handoffs(movement) ON DELETE SET NULL,
    recipient TEXT REFERENCES thread_moves(id) ON DELETE SET NULL,
    recipient_mode TEXT,
    CHECK((wait_id IS NULL) <> (group_id IS NULL))
);
CREATE INDEX pending_goal_moves ON goal_wakes(pending_move) WHERE pending_move IS NOT NULL;
CREATE VIEW goal_recipients AS
    SELECT w.rowid AS wake,w.wait_id,w.group_id,w.cwd,w.copy_id,
        CASE WHEN m.id IS NULL THEN w.instance ELSE m.to_instance END AS instance,
        CASE WHEN m.id IS NULL THEN w.mode ELSE w.recipient_mode END AS mode,
        CASE WHEN m.id IS NULL THEN w.model ELSE m.to_model END AS model
    FROM goal_wakes w LEFT JOIN thread_moves m ON m.id=w.recipient;
CREATE VIEW movable_goal_wakes AS
    SELECT d.rowid AS wake,a.thread_id AS thread FROM goal_wakes d JOIN waits a ON a.id=d.wait_id
        WHERE d.held IS NULL AND a.held IS NULL AND a.goal_source IS NOT NULL
          AND (a.note_input IS NULL OR CASE WHEN json_valid(a.spec) THEN json_type(a.spec,'$.note')='text' END)
    UNION ALL
    SELECT d.rowid,g.parent_thread FROM goal_wakes d JOIN task_groups g ON g.id=d.group_id
        WHERE d.held IS NULL AND g.delivery IN ('collecting','ready') AND NOT g.on_hold AND NOT g.stopped;
CREATE TRIGGER invalidate_goal_move AFTER UPDATE OF harness_instance,session_instance,harness_session_id,
    mode,model,cwd,copy_id,project_id,archived,waits_stopped,needs_handoff ON threads
WHEN EXISTS (SELECT 1 FROM goal_handoffs WHERE thread=NEW.id)
BEGIN
    UPDATE goal_wakes SET pending_move=NULL WHERE pending_move IN (
        SELECT d.movement FROM goal_handoffs d JOIN thread_moves m ON m.id=d.movement
        WHERE d.thread=NEW.id AND (NEW.mode IS NOT d.mode OR NEW.model IS NOT m.to_model
            OR NEW.harness_session_id IS NOT d.session OR NEW.waits_stopped OR NEW.archived));
    DELETE FROM goal_handoffs WHERE thread=NEW.id AND (
        NEW.cwd IS NOT OLD.cwd OR NEW.copy_id IS NOT OLD.copy_id OR NEW.project_id IS NOT OLD.project_id
        OR NEW.harness_instance IS NOT NEW.session_instance OR (delivery_turn IS NULL AND NOT NEW.needs_handoff)
        OR NOT EXISTS (SELECT 1 FROM thread_moves m WHERE m.id=goal_handoffs.movement
                       AND m.to_instance=NEW.harness_instance));
END;
CREATE TRIGGER settle_goal_move AFTER UPDATE OF ended_at ON turns
WHEN OLD.ended_at IS NULL AND NEW.ended_at IS NOT NULL AND EXISTS (
    SELECT 1 FROM goal_handoffs WHERE thread=NEW.thread_id AND (delivery_turn=NEW.turn_number
        OR delivery_turn IS NULL AND NEW.from_person AND (NEW.state<>'done' OR NOT NEW.prompted OR NEW.incomplete)))
BEGIN
    UPDATE goal_wakes SET recipient=m.id,recipient_mode=h.mode
    FROM goal_handoffs d JOIN thread_moves m ON m.id=d.movement JOIN threads h ON h.id=m.thread_id
    WHERE d.thread=NEW.thread_id AND d.delivery_turn=NEW.turn_number AND pending_move=m.id
      AND d.mode=h.mode AND d.session=h.harness_session_id
      AND NEW.state='done' AND NEW.prompted AND NEW.from_person AND NEW.sent_by IS NULL AND NOT NEW.incomplete
      AND NOT m.failed AND m.to_instance=h.harness_instance AND h.session_instance=m.to_instance
      AND h.model IS m.to_model AND h.mode=NEW.mode AND NOT h.archived AND NOT h.waits_stopped
      AND h.cwd=goal_wakes.cwd AND h.copy_id IS goal_wakes.copy_id
      AND goal_wakes.rowid IN (SELECT wake FROM movable_goal_wakes WHERE thread=NEW.thread_id);
    DELETE FROM goal_handoffs WHERE thread=NEW.thread_id;
END;
CREATE INDEX held_report_folders ON goal_wakes(group_id) WHERE group_id IS NOT NULL AND held IN ('goal-folder','goal-access');
CREATE TRIGGER goal_wait AFTER INSERT ON waits WHEN NEW.goal_source IS NOT NULL
BEGIN
    INSERT INTO goal_wakes(wait_id,instance,mode,model,cwd,copy_id)
    SELECT NEW.id,harness_instance,mode,model,cwd,copy_id FROM threads WHERE id=NEW.thread_id;
END;
CREATE TRIGGER held_goal_wait AFTER UPDATE OF held ON waits
WHEN NEW.goal_source IS NOT NULL AND (
    NEW.held IS NULL OR OLD.pending IS NOT NULL OR
    (NEW.held='goal-folder' AND OLD.held<>NEW.held)
)
BEGIN
    UPDATE goal_wakes SET receipt=CASE WHEN NEW.held IS NOT NULL THEN OLD.pending END WHERE wait_id=NEW.id;
END;
CREATE TRIGGER release_goal_wait AFTER UPDATE OF goal_source ON waits
WHEN OLD.goal_source IS NOT NULL AND NEW.goal_source IS NULL
BEGIN
    DELETE FROM goal_wakes WHERE wait_id=NEW.id;
    UPDATE waits SET spec=json_remove(spec,'$.goal_folder','$.goal_root','$.goal_file')
        WHERE id=NEW.id AND CASE WHEN json_valid(spec) THEN
            json_type(spec,'$.goal_folder') IS NOT NULL OR json_type(spec,'$.goal_root') IS NOT NULL END;
END;
CREATE TRIGGER release_goal_groups AFTER DELETE ON goal_turns
BEGIN
    DELETE FROM goal_wakes WHERE group_id IN (
        SELECT g.id FROM task_groups g WHERE g.parent_thread=OLD.thread AND g.parent_turn=OLD.turn
            AND NOT EXISTS(SELECT 1 FROM goal_routes r WHERE r.group_id=g.id));
END;
CREATE TRIGGER retire_goal BEFORE DELETE ON project_goals
BEGIN
    DELETE FROM goal_wakes WHERE group_id IN (SELECT group_id FROM goal_routes WHERE goal=OLD.id);
    UPDATE queued SET state='dropped' WHERE state='queued' AND
        (goal=OLD.id OR goal_source IN (SELECT id FROM goal_turns WHERE goal=OLD.id));
    UPDATE waits SET held='goal',held_at=unixepoch(),pending=NULL
        WHERE held IS NOT 'passed' AND goal_source IN (SELECT id FROM goal_turns WHERE goal=OLD.id);
END;
CREATE TRIGGER leave_project AFTER UPDATE OF project_id ON threads
WHEN NEW.project_id IS NOT OLD.project_id
BEGIN
    DELETE FROM project_conversations WHERE thread=OLD.id;
END;
CREATE TABLE draft_sends (
    key TEXT PRIMARY KEY NOT NULL,
    thread_id TEXT,
    conversation TEXT,
    queued TEXT,
    digest BLOB,
    withdrawn INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX draft_thread ON draft_sends(thread_id);
CREATE INDEX draft_queue ON draft_sends(queued) WHERE queued IS NOT NULL;
CREATE TRIGGER withdraw_conversation_message AFTER UPDATE OF state ON queued
WHEN NEW.state='dropped'
BEGIN
    UPDATE draft_sends SET thread_id=NULL,queued=NULL,digest=NULL,withdrawn=1 WHERE queued=NEW.id;
END;
CREATE UNIQUE INDEX first_draft ON draft_sends(thread_id) WHERE conversation IS NULL;
CREATE TRIGGER retire_conversation AFTER DELETE ON project_conversations
BEGIN
    UPDATE draft_sends SET thread_id=NULL,queued=NULL,digest=NULL WHERE thread_id=OLD.thread AND conversation=OLD.project;
END;
CREATE TABLE turn_changes (
    turn_id INTEGER PRIMARY KEY REFERENCES turns(id) ON DELETE CASCADE,
    project TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    file_count INTEGER NOT NULL DEFAULT 0,
    incomplete INTEGER NOT NULL DEFAULT 1,
    project_unchanged INTEGER NOT NULL DEFAULT 0 CHECK(project_unchanged IN (0,1)),
    files TEXT,
    base TEXT,
    compared_at INTEGER
);
CREATE VIEW copy_work AS
    SELECT c.id AS copy,t.id AS turn_id,h.id AS thread,w.assignment
    FROM project_copies c JOIN threads h ON h.project_id=c.project AND (h.copy_id=c.id OR h.cwd=c.working_path)
    JOIN turns t ON t.thread_id=h.id
    LEFT JOIN turn_changes e ON e.turn_id=t.id AND e.project=c.project
    LEFT JOIN goal_turns w ON w.thread=h.id AND w.turn=t.turn_number
    WHERE e.files IS NULL OR e.incomplete OR NOT e.project_unchanged OR e.file_count>0;
CREATE TRIGGER keep_deleted_copy_work BEFORE DELETE ON threads
BEGIN
    UPDATE project_copies SET detached_work=max(detached_work,coalesce((
        SELECT max(turn_id) FROM copy_work WHERE copy=project_copies.id AND thread=OLD.id
    ),0)) WHERE project=OLD.project_id AND (id=OLD.copy_id OR working_path=OLD.cwd);
END;
CREATE TRIGGER keep_moved_copy_work BEFORE UPDATE OF project_id,cwd,copy_id ON threads
WHEN OLD.project_id IS NOT NEW.project_id OR OLD.cwd IS NOT NEW.cwd OR OLD.copy_id IS NOT NEW.copy_id
BEGIN
    UPDATE project_copies SET detached_work=max(detached_work,coalesce((
        SELECT max(turn_id) FROM copy_work WHERE copy=project_copies.id AND thread=OLD.id
    ),0)) WHERE project=OLD.project_id AND (id=OLD.copy_id OR working_path=OLD.cwd);
END;
CREATE TABLE recovery_points (
    turn_id INTEGER PRIMARY KEY REFERENCES turns(id) ON DELETE CASCADE,
    project TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    point TEXT NOT NULL UNIQUE
);
CREATE TABLE recovery_edits (
    turn_id INTEGER NOT NULL,
    thread_id TEXT,
    turn_number INTEGER NOT NULL,
    path TEXT NOT NULL,
    certain INTEGER NOT NULL,
    newest_turn INTEGER NOT NULL,
    first_edited_at INTEGER NOT NULL,
    edited_at INTEGER NOT NULL,
    PRIMARY KEY(turn_id,path,certain,newest_turn)
) WITHOUT ROWID;
CREATE TABLE turn_diffs (
    turn_id INTEGER NOT NULL REFERENCES turn_changes(turn_id) ON DELETE CASCADE,
    file INTEGER NOT NULL,
    diff TEXT NOT NULL,
    PRIMARY KEY(turn_id,file)
);
CREATE TABLE turn_edits (
    turn_id INTEGER NOT NULL REFERENCES turns(id) ON DELETE CASCADE,
    path TEXT NOT NULL,
    newest_turn INTEGER NOT NULL,
    first_edited_at INTEGER NOT NULL,
    edited_at INTEGER NOT NULL,
    PRIMARY KEY(turn_id,path,newest_turn)
) WITHOUT ROWID;
CREATE TABLE work_overlaps (
    task TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    turn_id INTEGER NOT NULL REFERENCES turns(id) ON DELETE CASCADE,
    path TEXT NOT NULL,
    evidence TEXT NOT NULL CHECK(evidence IN ('reported','unattributed','expected')),
    PRIMARY KEY(task,turn_id,path)
) WITHOUT ROWID;
CREATE INDEX overlaps_by_turn ON work_overlaps(turn_id);
CREATE TABLE thread_launches (
    thread TEXT PRIMARY KEY REFERENCES threads(id) ON DELETE CASCADE,
    source TEXT,
    source_turn INTEGER,
    folder_identity TEXT NOT NULL,
    folder_fingerprint BLOB NOT NULL,
    configured_access INTEGER NOT NULL,
    receipt TEXT NOT NULL
);
CREATE TABLE launch_requests (
    caller TEXT NOT NULL,
    request_id TEXT NOT NULL,
    digest BLOB NOT NULL,
    thread TEXT REFERENCES threads(id) ON DELETE SET NULL,
    preparing_copy TEXT REFERENCES project_copies(id) ON DELETE CASCADE,
    PRIMARY KEY(caller,request_id)
) WITHOUT ROWID;
CREATE INDEX launch_target ON launch_requests(thread);
CREATE INDEX copy_reservation ON launch_requests(preparing_copy) WHERE preparing_copy IS NOT NULL;
CREATE TABLE shared_copy_folders (
    thread TEXT PRIMARY KEY NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
    cwd TEXT NOT NULL,
    copy_id TEXT NOT NULL REFERENCES project_copies(id),
    folder_fingerprint BLOB NOT NULL
);
CREATE TABLE thread_sides (
    child TEXT PRIMARY KEY NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
    parent TEXT NOT NULL,
    parent_turn INTEGER NOT NULL,
    independent INTEGER NOT NULL DEFAULT 0,
    instance TEXT NOT NULL,
    cwd TEXT NOT NULL,
    native_source TEXT,
    context TEXT NOT NULL DEFAULT 'checking' CHECK(context IN ('checking','handoff','native')),
    history TEXT,
    chosen TEXT
);
CREATE INDEX attached_sides ON thread_sides(parent) WHERE independent=0;
CREATE INDEX sides_by_parent ON thread_sides(parent);
CREATE TABLE thread_forks (
    thread_id TEXT PRIMARY KEY,
    request_key TEXT UNIQUE NOT NULL,
    source TEXT NOT NULL,
    boundary INTEGER NOT NULL,
    message TEXT NOT NULL,
    latest INTEGER NOT NULL,
    before INTEGER NOT NULL DEFAULT 0,
    native INTEGER NOT NULL DEFAULT 0,
    folder_identity TEXT,
    folder_fingerprint BLOB
);
CREATE TABLE generated_images (
    id TEXT PRIMARY KEY,
    thread_id TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
    act_id TEXT UNIQUE REFERENCES acts(id) ON DELETE CASCADE,
    subagent_act_id TEXT UNIQUE REFERENCES subagent_acts(id) ON DELETE CASCADE,
    path TEXT NOT NULL,
    sha256 TEXT NOT NULL,
    bytes INTEGER NOT NULL,
    mime_type TEXT NOT NULL,
    width INTEGER NOT NULL,
    height INTEGER NOT NULL,
    provider TEXT,
    harness TEXT,
    model TEXT NOT NULL,
    thumbnail_sha256 BLOB NOT NULL,
    CHECK ((act_id IS NULL) <> (subagent_act_id IS NULL)),
    CHECK ((provider IS NULL) <> (harness IS NULL))
);
CREATE INDEX generated_images_by_thread ON generated_images(thread_id);
CREATE TABLE viewed_images (
    id TEXT PRIMARY KEY,
    thread_id TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
    sha256 TEXT NOT NULL,
    width INTEGER NOT NULL,
    height INTEGER NOT NULL,
    thumbnail_sha256 BLOB NOT NULL,
    copy_sha256 BLOB,
    copy_bytes INTEGER,
    used INTEGER NOT NULL,
    UNIQUE (thread_id, sha256),
    CHECK ((copy_sha256 IS NULL) = (copy_bytes IS NULL))
);
CREATE TABLE act_images (
    image_id TEXT NOT NULL REFERENCES viewed_images(id) ON DELETE CASCADE,
    act_id TEXT REFERENCES acts(id) ON DELETE CASCADE,
    subagent_act_id TEXT REFERENCES subagent_acts(id) ON DELETE CASCADE,
    position INTEGER NOT NULL,
    name TEXT,
    path TEXT,
    bytes INTEGER,
    sha256 TEXT,
    UNIQUE (act_id, position),
    UNIQUE (subagent_act_id, position),
    CHECK ((act_id IS NULL) <> (subagent_act_id IS NULL)),
    CHECK ((path IS NULL) = (bytes IS NULL) AND (path IS NULL) = (sha256 IS NULL))
);
CREATE INDEX act_images_by_image ON act_images(image_id);
CREATE TABLE shared_pictures (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    sha256 BLOB NOT NULL UNIQUE
);
CREATE TABLE videos (
    id TEXT PRIMARY KEY,
    thread_id TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
    turn_id INTEGER NOT NULL REFERENCES turns(id) ON DELETE CASCADE,
    message_id INTEGER REFERENCES subagent_messages(id) ON DELETE CASCADE,
    at INTEGER NOT NULL,
    name TEXT NOT NULL,
    path TEXT NOT NULL,
    identity TEXT,
    width INTEGER,
    height INTEGER,
    still_sha256 BLOB,
    is_picture INTEGER NOT NULL,
    image_id TEXT REFERENCES viewed_images(id),
    picture_sha256 TEXT,
    picture_bytes INTEGER,
    CHECK (is_picture OR image_id IS NULL),
    CHECK ((picture_sha256 IS NULL) = (picture_bytes IS NULL)),
    CHECK ((still_sha256 IS NULL) = (width IS NULL) AND (still_sha256 IS NULL) = (height IS NULL))
);
CREATE UNIQUE INDEX videos_by_place ON videos(turn_id, COALESCE(message_id, 0), at);
CREATE INDEX videos_by_thread ON videos(thread_id);
CREATE INDEX videos_by_image ON videos(image_id) WHERE image_id IS NOT NULL;
CREATE INDEX videos_by_message ON videos(message_id) WHERE message_id IS NOT NULL;
CREATE TABLE session_instructions (
    thread_id TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
    turn_number INTEGER NOT NULL,
    session TEXT NOT NULL,
    digest TEXT NOT NULL,
    given TEXT NOT NULL,
    PRIMARY KEY (thread_id, turn_number)
);
CREATE INDEX instructions_by_session ON session_instructions(session);
";
