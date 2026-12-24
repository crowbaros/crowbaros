//! SQLite schema definition, how a store made by another Lever is met, and startup crash recovery.

use super::sidecar;
use super::threads::{ATTACHED_BRANCH, UNSETTLED_ASSIGNMENT_WORK};
use rusqlite::{Connection, OpenFlags, Transaction, TransactionBehavior, params};
use std::fs::File;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// The version of the schema this Lever writes, and the only one it reads.
/// A database with a newer version is not opened, and one with an older
/// version is set aside.
pub(super) const SCHEMA_VERSION: u32 = 67;

const LOCK_WAIT: Duration = Duration::from_secs(5);
const LOCK_RETRY: Duration = Duration::from_millis(20);

pub(super) enum Found {
    Empty,
    Current,
    Older(Option<u32>),
}

fn open_to_inspect(path: &Path) -> rusqlite::Result<Connection> {
    let open = |access| {
        let conn = Connection::open_with_flags(path, access)?;
        conn.busy_timeout(LOCK_WAIT)?;
        is_empty(&conn)?;
        Ok(conn)
    };
    match open(OpenFlags::SQLITE_OPEN_READ_ONLY) {
        Err(e) if has_unfinished_write(&e) => {
            open(OpenFlags::SQLITE_OPEN_READ_WRITE)?.close().map_err(|(_, e)| e)?;
            open(OpenFlags::SQLITE_OPEN_READ_ONLY)
        }
        opened => opened,
    }
}

fn has_unfinished_write(error: &rusqlite::Error) -> bool {
    error
        .sqlite_error()
        .is_some_and(|e| e.extended_code == rusqlite::ffi::SQLITE_READONLY_ROLLBACK)
}

pub(super) fn inspect(path: &Path) -> Result<Found, String> {
    let unreadable =
        |e: rusqlite::Error| format!("could not read the schema version of database {}: {e}", path.display());
    let conn = open_to_inspect(path).map_err(unreadable)?;
    if is_empty(&conn).map_err(unreadable)? {
        return Ok(Found::Empty);
    }
    let has_meta = conn
        .query_row(
            "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'meta')",
            [],
            |r| r.get::<_, bool>(0),
        )
        .map_err(unreadable)?;
    if !has_meta {
        return Ok(Found::Older(None));
    }
    let text = match conn.query_row("SELECT value FROM meta WHERE key = 'schema_version'", [], |r| {
        r.get::<_, String>(0)
    }) {
        Ok(text) => text,
        Err(rusqlite::Error::QueryReturnedNoRows) => return Ok(Found::Older(None)),
        Err(e) => return Err(unreadable(e)),
    };
    match text.parse::<u32>() {
        Ok(SCHEMA_VERSION) => Ok(Found::Current),
        Ok(stored) if stored < SCHEMA_VERSION => Ok(Found::Older(Some(stored))),
        Ok(stored) => Err(format!(
            "database {} has schema version {stored}, newer than this Lever's {SCHEMA_VERSION}; it was written by a newer Lever",
            path.display()
        )),
        Err(_) => Err(format!(
            "database {} has a schema version this Lever cannot read: {text:?}",
            path.display()
        )),
    }
}

fn is_empty(conn: &Connection) -> rusqlite::Result<bool> {
    conn.query_row("SELECT NOT EXISTS (SELECT 1 FROM sqlite_master)", [], |r| r.get(0))
}

pub(super) fn set_aside(path: &Path, version: Option<u32>) -> Result<PathBuf, String> {
    let failed = |e: &dyn std::fmt::Display| {
        format!(
            "could not set aside database {}, which an older Lever wrote: {e}",
            path.display()
        )
    };
    let _held = hold_finished(path).map_err(|e| failed(&e))?;
    crate::sys::chmod(path, 0o600).map_err(|e| failed(&e))?;

    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let kept = version.map_or_else(|| format!("{stem}-unversioned"), |v| format!("{stem}-v{v}"));
    let mut number = 1;
    loop {
        let name = if number == 1 {
            format!("{kept}.sqlite")
        } else {
            format!("{kept}-{number}.sqlite")
        };
        let target = path.with_file_name(name);
        if is_there(&sidecar(&target, "-wal")).map_err(|e| failed(&e))?
            || is_there(&sidecar(&target, "-journal")).map_err(|e| failed(&e))?
        {
            number += 1;
            continue;
        }
        match crowbar_fs::placement::rename_noreplace(path, &target) {
            Ok(()) => {
                let _ = crowbar_fs::sync_parent_dir(&target);
                return Ok(target);
            }
            Err(e) if e.kind() == ErrorKind::AlreadyExists => number += 1,
            Err(e) => return Err(failed(&e)),
        }
    }
}

fn hold_finished(path: &Path) -> Result<File, String> {
    let text = |e: std::io::Error| e.to_string();
    let written = path.canonicalize().map_err(text)?;
    let give_up = Instant::now() + LOCK_WAIT;
    loop {
        finish_writes(path, give_up)?;
        let held = hold_alone(path, give_up).map_err(text)?;
        if !is_there(&sidecar(&written, "-wal")).map_err(text)?
            && !is_there(&sidecar(&written, "-journal")).map_err(text)?
        {
            return Ok(held);
        }
        drop(held);
        if Instant::now() >= give_up {
            return Err("another program left a write to it unfinished".into());
        }
        std::thread::sleep(LOCK_RETRY);
    }
}

fn finish_writes(path: &Path, give_up: Instant) -> Result<(), String> {
    let text = |e: rusqlite::Error| e.to_string();
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE).map_err(text)?;
    conn.busy_timeout(give_up.saturating_duration_since(Instant::now()))
        .map_err(text)?;
    for mode in ["truncate", "delete"] {
        let journal: String = conn
            .query_row(&format!("PRAGMA journal_mode = {mode}"), [], |r| r.get(0))
            .map_err(text)?;
        if journal != mode {
            return Err("its write-ahead log could not be finished".into());
        }
    }
    conn.close().map_err(|(_, e)| text(e))
}

fn hold_alone(path: &Path, give_up: Instant) -> std::io::Result<File> {
    let file = File::open(path)?;
    loop {
        match crate::sys::hold_alone(&file) {
            Ok(()) => return Ok(file),
            Err(e) if e.kind() != ErrorKind::WouldBlock => return Err(e),
            Err(_) if Instant::now() >= give_up => return Err(std::io::Error::other("another program has it open")),
            Err(_) => std::thread::sleep(LOCK_RETRY),
        }
    }
}

fn is_there(path: &Path) -> std::io::Result<bool> {
    match path.symlink_metadata() {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

fn create(conn: &Connection) -> rusqlite::Result<()> {
    let tx = Transaction::new_unchecked(conn, TransactionBehavior::Immediate)?;
    if is_empty(&tx)? {
        tx.execute_batch(SCHEMA)?;
        tx.execute(
            "INSERT INTO meta (key, value) VALUES ('schema_version', ?1)",
            params![SCHEMA_VERSION.to_string()],
        )?;
    }
    tx.commit()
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
    create(conn).map_err(failed)?;

    recover_tasks(conn, now)?;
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

    // Recover stale working/waiting rows left behind by an abrupt exit.
    conn.execute(
        "UPDATE turns SET state = 'interrupted', ended_at = ?1 WHERE state = 'working'",
        params![now],
    )
    .map_err(|e| format!("could not mark interrupted turns: {e}"))?;
    conn.execute(
        "UPDATE subagents SET state = 'interrupted', ended_at = ?1 WHERE state = 'working'",
        params![now],
    )
    .map_err(|e| format!("could not mark interrupted subagents: {e}"))?;
    conn.execute(
        "UPDATE acts SET state = 'failed', detail = 'Lever stopped before the command ended.' WHERE state = 'background'",
        [],
    )
    .map_err(|e| format!("could not end background commands: {e}"))?;
    conn.execute(
        "UPDATE compactions SET state = 'cancelled', ended_at = COALESCE(ended_at, ?1) WHERE state = 'in-progress'",
        params![now],
    )
    .map_err(|e| format!("could not recover in-progress compactions: {e}"))?;
    conn.execute("UPDATE requests SET state = 'withdrawn' WHERE state = 'waiting'", [])
        .map_err(|e| format!("could not withdraw waiting requests: {e}"))?;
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
         CREATE TEMP TABLE changed_recoveries (id TEXT PRIMARY KEY) WITHOUT ROWID;
         CREATE TEMP TABLE work_to_check (id TEXT PRIMARY KEY) WITHOUT ROWID;
         INSERT INTO work_to_check SELECT DISTINCT parent_thread FROM main.task_groups WHERE kind='work';
         CREATE TEMP TRIGGER work_parent AFTER UPDATE OF mode,cwd,archived,planning_session,harness_instance,session_instance,pre_move_mode
         ON main.threads
         WHEN EXISTS (SELECT 1 FROM main.task_groups WHERE parent_thread=NEW.id AND kind='work')
         BEGIN
             INSERT OR IGNORE INTO work_to_check VALUES (NEW.id);
         END;
         CREATE TEMP TRIGGER work_restored AFTER UPDATE OF archived ON main.threads
         WHEN OLD.archived AND NOT NEW.archived
         BEGIN
             INSERT OR IGNORE INTO work_to_check VALUES (NEW.id);
         END;
         CREATE TEMP VIEW undispatched_attempts AS
         SELECT c.thread_id,c.turn_number,c.mode,c.origin,c.review_admission,c.state FROM main.turns c
         WHERE c.state IN ('interrupted','failed','stopped') AND c.origin IN ('review','research','desktop','work')
           AND c.review_admission IS NOT NULL AND c.review_source IS NULL
           AND c.answer='' AND c.continuation_ref IS NULL
           AND NOT EXISTS (SELECT 1 FROM acts a WHERE a.thread_id=c.thread_id AND a.turn_number=c.turn_number)
           AND NOT EXISTS (SELECT 1 FROM thoughts a WHERE a.thread_id=c.thread_id AND a.turn_number=c.turn_number)
           AND NOT EXISTS (SELECT 1 FROM requests a WHERE a.thread_id=c.thread_id AND a.turn_number=c.turn_number)
           AND NOT EXISTS (SELECT 1 FROM subagents a WHERE a.thread_id=c.thread_id AND a.turn_number=c.turn_number)
           AND NOT EXISTS (SELECT 1 FROM compactions a WHERE a.thread_id=c.thread_id AND a.turn_number=c.turn_number)
           AND NOT EXISTS (SELECT 1 FROM steers a WHERE a.thread_id=c.thread_id AND a.turn_number=c.turn_number);
         CREATE TEMP VIEW unsent_assignments AS
         SELECT thread_id,turn_number,mode,origin FROM undispatched_attempts
         WHERE state='interrupted' AND review_admission IN ('initial','resume');
         CREATE TEMP VIEW undispatched_repeats AS
         SELECT t.id AS task FROM main.tasks t JOIN undispatched_attempts c
           ON c.thread_id=t.child_thread AND c.turn_number=t.child_turn
         WHERE c.review_admission='send-again' AND (c.state=t.state OR t.state='stopped');
         CREATE TEMP VIEW task_dispatch AS
         SELECT t.id AS task, CASE
           WHEN t.child_thread IS NULL AND t.deleted_prompt_may_have_been_sent IS NOT NULL
           THEN t.deleted_prompt_may_have_been_sent
           WHEN t.state='interrupted' THEN NOT EXISTS (
             SELECT 1 FROM unsent_assignments c WHERE c.thread_id=t.child_thread
               AND c.turn_number=t.child_turn AND c.origin=g.kind AND c.mode=t.access)
           WHEN EXISTS (SELECT 1 FROM undispatched_repeats r WHERE r.task=t.id) THEN 1
         END AS prompt_may_have_been_sent
         FROM main.tasks t JOIN main.task_groups g ON g.id=t.group_id
         WHERE t.state IN ('interrupted','failed','stopped');
         CREATE TEMP VIEW task_arrivals AS
         SELECT a.task,a.arrival,a.turn,a.only_read,EXISTS (
             SELECT 1 FROM main.turns r WHERE r.thread_id=a.parent_thread AND r.turn_number=a.turn
               AND r.origin='task-result' AND r.state='interrupted') AS turn_interrupted
         FROM (SELECT t.id AS task,g.parent_thread,CASE
             WHEN t.return_turn IS NOT NULL OR t.read_turn IS NOT NULL AND t.state<>'interrupted' THEN 'arrived'
             WHEN g.delivery NOT IN ('collecting','ready','held') OR g.report='each' AND t.state='refused' THEN 'never'
             WHEN g.delivery='ready' THEN 'next'
             WHEN t.state='interrupted' OR g.delivery='held' AND g.report<>'each' THEN 'on-hold'
             WHEN t.ended_at IS NULL OR g.report<>'each' THEN 'later'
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
         CREATE TEMP TRIGGER recovery_delivery AFTER UPDATE OF delivery ON main.task_groups
         WHEN NEW.delivery='held' OR OLD.recovery_version>0
         BEGIN
             UPDATE task_groups SET recovery_version=recovery_version+1 WHERE id=NEW.id;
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
         CREATE TEMP TRIGGER research_activity AFTER UPDATE OF delivery ON main.task_groups
         WHEN OLD.kind='research' AND OLD.delivery='collecting' AND NEW.delivery<>'collecting'
         BEGIN
             INSERT OR IGNORE INTO changed_threads
             SELECT child_thread FROM tasks WHERE group_id=OLD.id AND child_thread IS NOT NULL;
         END;",
    )
    .map_err(|e| format!("could not track thread list changes: {e}"))?;

    Ok(())
}

pub(super) fn recover_tasks(conn: &Connection, now: i64) -> Result<(), String> {
    let failed = |e| format!("could not recover tasks: {e}");
    let tx = conn.unchecked_transaction().map_err(failed)?;
    tx.execute(
        "UPDATE waits SET held='stop',held_at=?1,pending=NULL WHERE held IS NULL AND thread_id IN
            (SELECT id FROM threads WHERE waits_stopped=1)",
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
                     WHERE t.ended_at IS NULL AND t.stop_queue_through IS NOT NULL AND q.seq<=t.stop_queue_through))"
        ),
        [],
    )
    .map_err(failed)?;
    tx.execute(
        "UPDATE tasks SET state='stopped',ended_at=?1 WHERE ended_at IS NULL AND stop_scope IS NOT NULL",
        [now],
    )
    .map_err(failed)?;
    tx.execute(
        &format!(
            "UPDATE tasks AS t SET state=c.state, ended_at=c.ended_at
             FROM turns c
             WHERE t.ended_at IS NULL AND c.thread_id=t.child_thread AND c.turn_number=t.child_turn
               AND c.state IN ('done','failed','stopped','interrupted') AND c.ended_at IS NOT NULL
               AND NOT {UNSETTLED_ASSIGNMENT_WORK}"
        ),
        [],
    )
    .map_err(failed)?;
    tx.execute(
        "UPDATE tasks SET state='interrupted',ended_at=?1 WHERE ended_at IS NULL",
        [now],
    )
    .map_err(failed)?;
    tx.execute(
        "UPDATE task_groups SET delivery='held', on_hold=1, recovery_version=recovery_version+1
         WHERE delivery IN ('collecting','ready','held')",
        [],
    )
    .map_err(failed)?;
    tx.commit().map_err(failed)
}

const SCHEMA: &str = "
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
    harness_instance TEXT,
    session_instance TEXT,
    session_continuation_key TEXT,
    harness_name TEXT,
    harness_session_id TEXT,
    model TEXT,
    mode TEXT,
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
    pending_mode_tightened INTEGER NOT NULL DEFAULT 0,
    title_by TEXT,
    unread INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    archived INTEGER NOT NULL DEFAULT 0,
    access_config TEXT,
    access_cwd TEXT,
    access_instance TEXT,
    access_session_id TEXT,
    waits_stopped INTEGER NOT NULL DEFAULT 0,
    review_tools TEXT,
    pending_task_move INTEGER NOT NULL DEFAULT 0,
    project_archive TEXT,
    finished INTEGER NOT NULL DEFAULT 0 CHECK(finished IN (0,1)),
    copy_id TEXT REFERENCES project_copies(id),
    moved_from_cwd TEXT,
    moved_from_folder BLOB,
    planning_session TEXT,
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
    harness_instance TEXT NOT NULL DEFAULT 'opencode',
    harness_session_id TEXT NOT NULL,
    reason TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    thread_id TEXT,
    continuation_key TEXT,
    PRIMARY KEY (harness_instance, harness_session_id)
);
CREATE INDEX idx_ignored_sessions_ck ON ignored_sessions(continuation_key, harness_session_id);
CREATE TABLE quiet_sessions (
    harness_instance TEXT NOT NULL DEFAULT 'opencode',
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
    turn_number INTEGER NOT NULL,
    message TEXT NOT NULL,
    context TEXT,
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
    review_admission TEXT CHECK(review_admission IN ('initial','resume','send-again')),
    review_source TEXT,
    done_when TEXT,
    stop_when TEXT,
    failure TEXT,
    incomplete INTEGER NOT NULL DEFAULT 0,
    from_person INTEGER NOT NULL DEFAULT 0,
    sent_by INTEGER,
    prompted INTEGER NOT NULL DEFAULT 0,
    UNIQUE(thread_id, turn_number)
);
CREATE INDEX working_turns ON turns(thread_id, turn_number) WHERE state = 'working';
CREATE INDEX completed_replies ON turns(thread_id,turn_number) WHERE state='done' AND ended_at IS NOT NULL AND import_pending=0 AND answer<>'';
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
    UNIQUE(thread_id, turn_number, harness_call_id)
);
CREATE TABLE thoughts (
    id TEXT PRIMARY KEY,
    thread_id TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
    turn_number INTEGER NOT NULL,
    harness_thought_id TEXT,
    text TEXT NOT NULL DEFAULT '',
    seq INTEGER NOT NULL,
    at INTEGER,
    UNIQUE(thread_id, turn_number, harness_thought_id)
);
CREATE INDEX thoughts_by_turn ON thoughts(thread_id, turn_number);
CREATE TABLE compactions (
    id TEXT PRIMARY KEY,
    thread_id TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
    turn_number INTEGER NOT NULL,
    harness_compaction_id TEXT,
    state TEXT NOT NULL,
    started_at INTEGER NOT NULL,
    ended_at INTEGER,
    seq INTEGER NOT NULL,
    at INTEGER,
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
    thread_id TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
    turn_number INTEGER NOT NULL,
    harness_instance TEXT,
    harness_session_id TEXT NOT NULL,
    title TEXT NOT NULL,
    state TEXT NOT NULL,
    error TEXT,
    created_at INTEGER NOT NULL,
    ended_at INTEGER,
    seq INTEGER NOT NULL,
    at INTEGER,
    UNIQUE(thread_id, harness_session_id)
);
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
    context TEXT,
    shares TEXT,
    at INTEGER NOT NULL,
    seq INTEGER,
    created_at INTEGER NOT NULL,
    images TEXT,
    documents TEXT,
    sent_by INTEGER
);
CREATE INDEX steers_by_turn ON steers(thread_id, turn_number);
CREATE TABLE queued (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    id TEXT NOT NULL UNIQUE,
    thread_id TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
    turn_number INTEGER NOT NULL,
    text TEXT NOT NULL,
    context TEXT,
    from_surface INTEGER NOT NULL DEFAULT 0,
    from_person INTEGER NOT NULL DEFAULT 0,
    had_shares INTEGER NOT NULL DEFAULT 0,
    state TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    requires_caller INTEGER NOT NULL DEFAULT 0,
    images TEXT,
    documents TEXT,
    delegate TEXT,
    sent_by INTEGER
);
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
    created_at INTEGER NOT NULL
);
CREATE TABLE task_groups (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    id TEXT NOT NULL UNIQUE,
    parent_thread TEXT NOT NULL,
    parent_turn INTEGER NOT NULL,
    caller_key TEXT NOT NULL,
    request_hash TEXT NOT NULL,
    delivery TEXT NOT NULL DEFAULT 'manual' CHECK (delivery IN ('manual','collecting','ready','held','suppressed','delivered')),
    return_turn INTEGER,
    created_at INTEGER NOT NULL,
    recovery_version INTEGER NOT NULL DEFAULT 0,
    purpose TEXT,
    folder_id TEXT,
    stopped INTEGER NOT NULL DEFAULT 0 CHECK(stopped=0 OR (stopped=1 AND delivery='suppressed')),
    kind TEXT NOT NULL DEFAULT 'review' CHECK(kind IN ('review','research','desktop','work')),
    report TEXT NOT NULL DEFAULT 'group',
    on_hold INTEGER NOT NULL DEFAULT 0,
    heard_turn INTEGER,
    FOREIGN KEY(parent_thread, parent_turn) REFERENCES turns(thread_id, turn_number) ON DELETE CASCADE,
    FOREIGN KEY(parent_thread, return_turn) REFERENCES turns(thread_id, turn_number) ON DELETE CASCADE,
    UNIQUE(parent_thread, parent_turn, caller_key),
    UNIQUE(parent_thread, return_turn),
    CHECK ((delivery = 'delivered') = (return_turn IS NOT NULL))
);
CREATE INDEX task_groups_history ON task_groups(parent_thread, seq);
CREATE INDEX held_task_groups ON task_groups(parent_thread, parent_turn, seq) WHERE delivery='held';
CREATE INDEX ready_task_groups ON task_groups(parent_thread,id) WHERE delivery='ready';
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
    effort TEXT,
    cwd TEXT NOT NULL,
    access TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('starting','working','done','failed','stopped','interrupted','refused')),
    created_at INTEGER NOT NULL,
    ended_at INTEGER,
    error TEXT,
    child_thread TEXT,
    child_turn INTEGER,
    purpose TEXT,
    stop_scope TEXT CHECK(stop_scope IN ('thread','task')),
    at INTEGER,
    seq INTEGER,
    stop_queue_through INTEGER,
    chosen TEXT,
    files TEXT,
    progress_turn INTEGER,
    starts INTEGER NOT NULL DEFAULT 1,
    start_failure TEXT,
    last_start_failed INTEGER NOT NULL DEFAULT 0,
    person_chose INTEGER CHECK(person_chose IN (0,1)),
    deleted_prompt_may_have_been_sent INTEGER CHECK(deleted_prompt_may_have_been_sent IN (0,1)),
    replaced_turn INTEGER,
    return_turn INTEGER,
    read_turn INTEGER,
    notice_turn INTEGER,
    UNIQUE(child_thread, child_turn),
    FOREIGN KEY(child_thread, child_turn) REFERENCES turns(thread_id, turn_number) ON DELETE SET NULL,
    UNIQUE(group_id, position),
    CHECK ((child_thread IS NULL) = (child_turn IS NULL)),
    CHECK (state <> 'refused' OR child_thread IS NULL),
    CHECK ((state IN ('starting','working')) = (ended_at IS NULL))
);
CREATE INDEX active_tasks ON tasks(group_id) WHERE ended_at IS NULL;
CREATE INDEX task_child_history ON tasks(child_thread);
CREATE UNIQUE INDEX active_child ON tasks(child_thread) WHERE ended_at IS NULL;
CREATE TABLE promotions (
    child_thread TEXT PRIMARY KEY NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
    parent_thread TEXT NOT NULL,
    parent_turn INTEGER NOT NULL,
    group_id TEXT NOT NULL,
    task_id TEXT NOT NULL,
    kind TEXT NOT NULL,
    instance TEXT NOT NULL,
    model TEXT NOT NULL,
    effort TEXT NOT NULL,
    cwd TEXT NOT NULL,
    access TEXT NOT NULL,
    child_turn INTEGER,
    folder_id TEXT,
    discussion_profile INTEGER NOT NULL DEFAULT 0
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
CREATE TABLE project_copies (
    sequence INTEGER PRIMARY KEY,
    id TEXT NOT NULL UNIQUE,
    project TEXT NOT NULL REFERENCES projects(id),
    request_key TEXT NOT NULL,
    request TEXT NOT NULL,
    source_identity TEXT NOT NULL,
    branch TEXT,
    details TEXT NOT NULL,
    setup TEXT,
    UNIQUE(project,request_key),
    UNIQUE(source_identity,branch)
);
CREATE INDEX copies_by_project ON project_copies(project,sequence);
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
CREATE TABLE draft_sends (
    key TEXT PRIMARY KEY NOT NULL,
    thread_id TEXT UNIQUE
);
CREATE TABLE turn_changes (
    turn_id INTEGER PRIMARY KEY REFERENCES turns(id) ON DELETE CASCADE,
    project TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    file_count INTEGER NOT NULL DEFAULT 0,
    incomplete INTEGER NOT NULL DEFAULT 1,
    files TEXT,
    base TEXT
);
CREATE TABLE turn_diffs (
    turn_id INTEGER NOT NULL REFERENCES turn_changes(turn_id) ON DELETE CASCADE,
    file INTEGER NOT NULL,
    diff TEXT NOT NULL,
    PRIMARY KEY(turn_id,file)
);
CREATE TABLE turn_edits (
    turn_id INTEGER NOT NULL REFERENCES turns(id) ON DELETE CASCADE,
    path TEXT NOT NULL,
    edited_at INTEGER NOT NULL,
    newest_turn INTEGER NOT NULL,
    PRIMARY KEY(turn_id,path)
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
    receipt TEXT NOT NULL,
    project_baseline TEXT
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
CREATE TABLE thread_sides (
    child TEXT PRIMARY KEY NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
    parent TEXT NOT NULL,
    parent_turn INTEGER NOT NULL,
    independent INTEGER NOT NULL DEFAULT 0,
    instance TEXT NOT NULL,
    model TEXT NOT NULL,
    effort TEXT NOT NULL,
    cwd TEXT NOT NULL,
    folder_id TEXT NOT NULL,
    access TEXT NOT NULL,
    native_source TEXT,
    context TEXT NOT NULL DEFAULT 'checking' CHECK(context IN ('checking','handoff','native')),
    history TEXT,
    read_only INTEGER NOT NULL DEFAULT 1,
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
    CHECK ((still_sha256 IS NULL) = (width IS NULL) AND (still_sha256 IS NULL) = (height IS NULL))
);
CREATE UNIQUE INDEX videos_by_place ON videos(turn_id, COALESCE(message_id, 0), at);
CREATE INDEX videos_by_thread ON videos(thread_id);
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
