//! SQLite schema definition, incremental migrations, and startup crash recovery.

use super::threads::{ATTACHED_BRANCH, UNSETTLED_ASSIGNMENT_WORK};
use rusqlite::{Connection, OpenFlags, params};
use std::path::Path;

/// The version of the schema this Lever writes. A database whose stored
/// version is newer was written by a newer Lever and is not opened.
pub(super) const SCHEMA_VERSION: u32 = 68;

const LIMITED_TO: &str = "TEXT NOT NULL DEFAULT 'read-only'
    CHECK (limited_to IN ('parent','files-only','commands','commands-with-scratch','read-only'))";

const KEEP_TASK_LIMITS: &str = "
    UPDATE tasks SET limited_to=coalesce(
        (SELECT 'parent' FROM task_groups g WHERE g.id=tasks.group_id AND g.kind='work'),
        (SELECT c.review_tools FROM threads c WHERE c.id=tasks.child_thread
          AND c.review_tools IN ('files-only','commands','commands-with-scratch')),
        'read-only');";

const KEEP_INDEPENDENT_LIMITS: &str = "
    UPDATE promotions SET limited_to=CASE WHEN kind='work' THEN 'parent' ELSE coalesce(
        (SELECT c.review_tools FROM threads c WHERE c.id=promotions.child_thread
          AND c.review_tools IN ('files-only','commands','commands-with-scratch')),
        'read-only') END;";

fn stored_text(conn: &Connection) -> Option<String> {
    conn.query_row("SELECT value FROM meta WHERE key = 'schema_version'", [], |r| {
        r.get::<_, String>(0)
    })
    .ok()
}

fn stored_version(conn: &Connection) -> Option<u32> {
    stored_text(conn).and_then(|v| v.parse().ok())
}

/// Refuses a database at `path` that a newer Lever wrote, reading it without
/// changing it.
pub(super) fn refuse_newer(path: &Path) -> Result<(), String> {
    let unreadable =
        |e: rusqlite::Error| format!("could not read the schema version of database {}: {e}", path.display());
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(unreadable)?;
    conn.busy_timeout(std::time::Duration::from_secs(5))
        .map_err(unreadable)?;
    let has_meta = conn
        .query_row(
            "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'meta')",
            [],
            |r| r.get::<_, bool>(0),
        )
        .map_err(unreadable)?;
    if !has_meta {
        return Ok(());
    }
    let text = match conn.query_row("SELECT value FROM meta WHERE key = 'schema_version'", [], |r| {
        r.get::<_, String>(0)
    }) {
        Ok(text) => text,
        Err(rusqlite::Error::QueryReturnedNoRows) => return Ok(()),
        Err(e) => return Err(unreadable(e)),
    };
    match text.parse::<u32>() {
        Ok(stored) if stored <= SCHEMA_VERSION => Ok(()),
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

pub(super) fn initialize(conn: &Connection, path: &Path, now: i64) -> Result<(), String> {
    let prev_schema_version = stored_version(conn);
    if let Some(stored) = prev_schema_version.filter(|&v| v > SCHEMA_VERSION) {
        return Err(format!(
            "database {} has schema version {stored}, newer than this Lever's {SCHEMA_VERSION}; it was written by a newer Lever",
            path.display()
        ));
    }

    conn.execute_batch(
        "PRAGMA journal_mode = WAL;\n\
             PRAGMA synchronous = NORMAL;\n\
             PRAGMA foreign_keys = ON;\n\
             PRAGMA busy_timeout = 5000;\n\
             CREATE TABLE IF NOT EXISTS meta (\n\
                 key TEXT PRIMARY KEY,\n\
                 value TEXT NOT NULL\n\
             );\n\
             CREATE TABLE IF NOT EXISTS harness_catalogs (\n\
                 instance TEXT NOT NULL,\n\
                 cwd TEXT NOT NULL,\n\
                 fingerprint BLOB NOT NULL CHECK(length(fingerprint) = 32),\n\
                 offers BLOB NOT NULL,\n\
                 PRIMARY KEY (instance, cwd)\n\
             );\n\
             CREATE TABLE IF NOT EXISTS threads (\n\
                 id TEXT PRIMARY KEY,\n\
                 title TEXT NOT NULL,\n\
                 cwd TEXT NOT NULL,\n\
                 harness_instance TEXT,\n\
                 session_instance TEXT,\n\
                 session_continuation_key TEXT,\n\
                 harness_name TEXT,\n\
                 harness_session_id TEXT,\n\
                 model TEXT,\n\
                 mode TEXT,\n\
                 effort TEXT,\n\
                 switches TEXT,\n\
                 needs_history INTEGER NOT NULL DEFAULT 0,\n\
                 needs_handoff INTEGER NOT NULL DEFAULT 0,\n\
                 handoff_kind TEXT,\n\
                 handoff_from_harness TEXT,\n\
                 pre_move_harness_name TEXT,\n\
                 pre_move_kind TEXT,\n\
                 pre_move_accent TEXT,\n\
                 pre_move_model TEXT,\n\
                 pre_move_mode TEXT,\n\
                 pre_move_effort TEXT,\n\
                 pending_mode_tightened INTEGER NOT NULL DEFAULT 0,\n\
                 title_by TEXT,\n\
                 unread INTEGER NOT NULL DEFAULT 0,\n\
                 created_at INTEGER NOT NULL,\n\
                 updated_at INTEGER NOT NULL\n\
             );\n\
             CREATE TABLE IF NOT EXISTS thread_moves (\n\
                 id TEXT PRIMARY KEY,\n\
                 thread_id TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,\n\
                 turn_number INTEGER NOT NULL,\n\
                 from_instance TEXT NOT NULL,\n\
                 from_harness_name TEXT NOT NULL,\n\
                 from_kind TEXT,\n\
                 from_accent TEXT,\n\
                 from_model TEXT,\n\
                 to_instance TEXT NOT NULL,\n\
                 to_harness_name TEXT NOT NULL,\n\
                 to_kind TEXT,\n\
                 to_accent TEXT,\n\
                 to_model TEXT,\n\
                 mode_changed_to TEXT,\n\
                 continued_session INTEGER NOT NULL DEFAULT 0,\n\
                 failed INTEGER NOT NULL DEFAULT 0,\n\
                 error TEXT,\n\
                 created_at INTEGER NOT NULL,\n\
                 UNIQUE(thread_id, turn_number)\n\
             );\n\
             CREATE TABLE IF NOT EXISTS ignored_sessions (\n\
                 harness_instance TEXT NOT NULL DEFAULT 'opencode',\n\
                 harness_session_id TEXT NOT NULL,\n\
                 reason TEXT NOT NULL,\n\
                 created_at INTEGER NOT NULL,\n\
                 thread_id TEXT,\n\
                 continuation_key TEXT,\n\
                 PRIMARY KEY (harness_instance, harness_session_id)\n\
             );\n\
             CREATE TABLE IF NOT EXISTS quiet_sessions (\n\
                 harness_instance TEXT NOT NULL DEFAULT 'opencode',\n\
                 harness_session_id TEXT NOT NULL,\n\
                 stamp TEXT NOT NULL,\n\
                 PRIMARY KEY (harness_instance, harness_session_id)\n\
             );\n\
             CREATE TABLE IF NOT EXISTS idle_compactions (\n\
                 thread_id TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,\n\
                 session_store TEXT NOT NULL,\n\
                 session_id TEXT NOT NULL,\n\
                 PRIMARY KEY (thread_id, session_store, session_id)\n\
             );\n\
             CREATE TABLE IF NOT EXISTS turns (\n\
                 id INTEGER PRIMARY KEY AUTOINCREMENT,\n\
                 thread_id TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,\n\
                 turn_number INTEGER NOT NULL,\n\
                 message TEXT NOT NULL,\n\
                 context TEXT,\n\
                 shares TEXT,\n\
                 answer TEXT NOT NULL DEFAULT '',\n\
                 state TEXT NOT NULL,\n\
                 error TEXT,\n\
                 mode TEXT,\n\
                 origin TEXT,\n\
                 created_at INTEGER NOT NULL,\n\
                 ended_at INTEGER,\n\
                 UNIQUE(thread_id, turn_number)\n\
             );\n\
             CREATE INDEX IF NOT EXISTS working_turns ON turns(thread_id, turn_number) WHERE state = 'working';\n\
             CREATE TABLE IF NOT EXISTS acts (\n\
                 id TEXT PRIMARY KEY,\n\
                 thread_id TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,\n\
                 turn_number INTEGER NOT NULL,\n\
                 harness_call_id TEXT NOT NULL,\n\
                 kind TEXT NOT NULL,\n\
                 title TEXT NOT NULL,\n\
                 state TEXT NOT NULL,\n\
                 detail TEXT,\n\
                 seq INTEGER NOT NULL,\n\
                 at INTEGER,\n\
                 UNIQUE(thread_id, turn_number, harness_call_id)\n\
             );\n\
             CREATE TABLE IF NOT EXISTS thoughts (\n\
                 id TEXT PRIMARY KEY,\n\
                 thread_id TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,\n\
                 turn_number INTEGER NOT NULL,\n\
                 harness_thought_id TEXT,\n\
                 text TEXT NOT NULL DEFAULT '',\n\
                 seq INTEGER NOT NULL,\n\
                 at INTEGER,\n\
                 UNIQUE(thread_id, turn_number, harness_thought_id)\n\
             );\n\
             CREATE INDEX IF NOT EXISTS thoughts_by_turn ON thoughts(thread_id, turn_number);\n\
             CREATE TABLE IF NOT EXISTS compactions (\n\
                 id TEXT PRIMARY KEY,\n\
                 thread_id TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,\n\
                 turn_number INTEGER NOT NULL,\n\
                 harness_compaction_id TEXT,\n\
                 state TEXT NOT NULL,\n\
                 started_at INTEGER NOT NULL,\n\
                 ended_at INTEGER,\n\
                 seq INTEGER NOT NULL,\n\
                 at INTEGER,\n\
                 UNIQUE(thread_id, turn_number, harness_compaction_id)\n\
             );\n\
             CREATE INDEX IF NOT EXISTS compactions_by_turn ON compactions(thread_id, turn_number);\n\
             CREATE TABLE IF NOT EXISTS notes (\n\
                 id TEXT PRIMARY KEY,\n\
                 thread_id TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,\n\
                 turn_number INTEGER NOT NULL,\n\
                 raw_json TEXT NOT NULL,\n\
                 plain_text TEXT NOT NULL,\n\
                 after_turn INTEGER NOT NULL DEFAULT 0,\n\
                 seq INTEGER NOT NULL\n\
             );\n\
             CREATE INDEX IF NOT EXISTS notes_by_turn ON notes(thread_id, turn_number);\n\
             CREATE TABLE IF NOT EXISTS requests (\n\
                 id TEXT PRIMARY KEY,\n\
                 thread_id TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,\n\
                 turn_number INTEGER NOT NULL,\n\
                 act_id TEXT,\n\
                 subagent_id TEXT,\n\
                 kind TEXT NOT NULL,\n\
                 title TEXT NOT NULL,\n\
                 detail TEXT,\n\
                 path TEXT,\n\
                 answers TEXT NOT NULL,\n\
                 state TEXT NOT NULL,\n\
                 answer TEXT,\n\
                 seq INTEGER NOT NULL\n\
             );\n\
             CREATE INDEX IF NOT EXISTS requests_by_turn ON requests(thread_id, turn_number);\n\
             CREATE INDEX IF NOT EXISTS waiting_requests ON requests(thread_id) WHERE state = 'waiting';\n\
             CREATE TABLE IF NOT EXISTS subagents (\n\
                 id TEXT PRIMARY KEY,\n\
                 thread_id TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,\n\
                 turn_number INTEGER NOT NULL,\n\
                 harness_instance TEXT,\n\
                 harness_session_id TEXT NOT NULL,\n\
                 title TEXT NOT NULL,\n\
                 state TEXT NOT NULL,\n\
                 error TEXT,\n\
                 created_at INTEGER NOT NULL,\n\
                 ended_at INTEGER,\n\
                 seq INTEGER NOT NULL,\n\
                 at INTEGER,\n\
                 UNIQUE(thread_id, harness_session_id)\n\
             );\n\
             CREATE INDEX IF NOT EXISTS subagents_by_turn ON subagents(thread_id, turn_number);\n\
             CREATE INDEX IF NOT EXISTS working_subagents ON subagents(thread_id, turn_number) WHERE state = 'working';\n\
             CREATE TABLE IF NOT EXISTS subagent_messages (\n\
                 id INTEGER PRIMARY KEY AUTOINCREMENT,\n\
                 subagent_id TEXT NOT NULL REFERENCES subagents(id) ON DELETE CASCADE,\n\
                 role TEXT NOT NULL,\n\
                 text TEXT NOT NULL,\n\
                 seq INTEGER NOT NULL,\n\
                 place INTEGER\n\
             );\n\
             CREATE INDEX IF NOT EXISTS subagent_message_order ON subagent_messages(subagent_id, seq);\n\
             CREATE TABLE IF NOT EXISTS steers (\n\
                 id INTEGER PRIMARY KEY AUTOINCREMENT,\n\
                 thread_id TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,\n\
                 turn_number INTEGER NOT NULL,\n\
                 text TEXT NOT NULL,\n\
                 context TEXT,\n\
                 shares TEXT,\n\
                 at INTEGER NOT NULL,\n\
                 seq INTEGER,\n\
                 created_at INTEGER NOT NULL\n\
             );\n\
             CREATE INDEX IF NOT EXISTS steers_by_turn ON steers(thread_id, turn_number);\n\
             CREATE TABLE IF NOT EXISTS queued (\n\
                 seq INTEGER PRIMARY KEY AUTOINCREMENT,\n\
                 id TEXT NOT NULL UNIQUE,\n\
                 thread_id TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,\n\
                 turn_number INTEGER NOT NULL,\n\
                 text TEXT NOT NULL,\n\
                 context TEXT,\n\
                 from_surface INTEGER NOT NULL DEFAULT 0,\n\
                 from_person INTEGER NOT NULL DEFAULT 0,\n\
                 had_shares INTEGER NOT NULL DEFAULT 0,\n\
                 state TEXT NOT NULL,\n\
                 created_at INTEGER NOT NULL\n\
             );\n\
             CREATE INDEX IF NOT EXISTS queued_by_turn ON queued(thread_id, turn_number);\n\
             CREATE INDEX IF NOT EXISTS waiting_messages ON queued(thread_id, turn_number) WHERE state = 'queued';\n\
             CREATE TABLE IF NOT EXISTS root_asks (\n\
                 id TEXT PRIMARY KEY,\n\
                 thread_id TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,\n\
                 turn_number INTEGER NOT NULL,\n\
                 request TEXT NOT NULL,\n\
                 title TEXT NOT NULL,\n\
                 created_at INTEGER NOT NULL\n\
             );\n\
             CREATE TABLE IF NOT EXISTS subagent_acts (\n\
                 id TEXT PRIMARY KEY,\n\
                 subagent_id TEXT NOT NULL REFERENCES subagents(id) ON DELETE CASCADE,\n\
                 thread_id TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,\n\
                 harness_call_id TEXT NOT NULL,\n\
                 kind TEXT NOT NULL,\n\
                 title TEXT NOT NULL,\n\
                 state TEXT NOT NULL,\n\
                 detail TEXT,\n\
                 seq INTEGER NOT NULL,\n\
                 at INTEGER,\n\
                 UNIQUE(subagent_id, harness_call_id)\n\
             );\n\
             CREATE TABLE IF NOT EXISTS waits (\n\
                 seq INTEGER PRIMARY KEY AUTOINCREMENT,\n\
                 id TEXT NOT NULL UNIQUE,\n\
                 thread_id TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,\n\
                 kind TEXT NOT NULL,\n\
                 spec TEXT NOT NULL,\n\
                 what TEXT NOT NULL,\n\
                 repeat INTEGER NOT NULL DEFAULT 0,\n\
                 held TEXT,\n\
                 held_at INTEGER,\n\
                 lifted_at INTEGER,\n\
                 next_at INTEGER,\n\
                 pending TEXT,\n\
                 fired TEXT NOT NULL DEFAULT '[]',\n\
                 turns INTEGER NOT NULL DEFAULT 0,\n\
                 created_at INTEGER NOT NULL\n\
             );",
    )
    .map_err(|e| format!("could not initialize database {}: {e}", path.display()))?;

    ensure_column(conn, "threads", "model", "TEXT")?;
    ensure_column(conn, "threads", "archived", "INTEGER NOT NULL DEFAULT 0")?;
    ensure_column(conn, "turns", "context", "TEXT")?;
    ensure_column(conn, "threads", "mode", "TEXT")?;
    ensure_column(conn, "subagents", "at", "INTEGER")?;
    ensure_column(conn, "turns", "continuation_ref", "TEXT")?;
    ensure_column(conn, "turns", "import_pending", "INTEGER NOT NULL DEFAULT 0")?;
    ensure_column(conn, "threads", "access_config", "TEXT")?;
    ensure_column(conn, "threads", "access_cwd", "TEXT")?;
    ensure_column(conn, "threads", "access_instance", "TEXT")?;
    ensure_column(conn, "threads", "access_session_id", "TEXT")?;
    ensure_column(conn, "turns", "mode", "TEXT")?;
    ensure_column(conn, "threads", "effort", "TEXT")?;
    ensure_column(conn, "threads", "switches", "TEXT")?;
    ensure_column(conn, "requests", "subagent_id", "TEXT")?;
    ensure_column(conn, "turns", "origin", "TEXT")?;
    ensure_column(conn, "acts", "at", "INTEGER")?;
    ensure_column(conn, "subagent_acts", "at", "INTEGER")?;
    ensure_column(conn, "subagent_messages", "place", "INTEGER")?;
    ensure_column(conn, "threads", "needs_history", "INTEGER NOT NULL DEFAULT 0")?;
    ensure_column(conn, "threads", "needs_handoff", "INTEGER NOT NULL DEFAULT 0")?;
    ensure_column(conn, "ignored_sessions", "thread_id", "TEXT")?;
    ensure_column(conn, "queued", "from_surface", "INTEGER NOT NULL DEFAULT 0")?;
    ensure_column(conn, "queued", "from_person", "INTEGER NOT NULL DEFAULT 0")?;
    ensure_column(conn, "queued", "requires_caller", "INTEGER NOT NULL DEFAULT 0")?;
    ensure_column(conn, "queued", "had_shares", "INTEGER NOT NULL DEFAULT 0")?;
    ensure_column(conn, "turns", "shares", "TEXT")?;
    ensure_column(conn, "steers", "shares", "TEXT")?;
    ensure_column(conn, "turns", "images", "TEXT")?;
    ensure_column(conn, "steers", "images", "TEXT")?;
    ensure_column(conn, "queued", "images", "TEXT")?;
    ensure_column(conn, "turns", "documents", "TEXT")?;
    ensure_column(conn, "steers", "documents", "TEXT")?;
    ensure_column(conn, "queued", "documents", "TEXT")?;
    ensure_column(conn, "turns", "delegate", "TEXT")?;
    ensure_column(conn, "queued", "delegate", "TEXT")?;
    ensure_column(conn, "threads", "waits_stopped", "INTEGER NOT NULL DEFAULT 0")?;
    ensure_column(conn, "threads", "harness_instance", "TEXT")?;
    ensure_column(conn, "requests", "questions", "TEXT")?;
    ensure_column(conn, "requests", "choice", "TEXT")?;
    ensure_column(conn, "threads", "title_by", "TEXT")?;
    ensure_column(conn, "threads", "unread", "INTEGER NOT NULL DEFAULT 0")?;
    ensure_column(conn, "threads", "session_instance", "TEXT")?;
    ensure_column(conn, "threads", "session_continuation_key", "TEXT")?;
    ensure_column(conn, "threads", "handoff_kind", "TEXT")?;
    ensure_column(conn, "threads", "handoff_from_harness", "TEXT")?;
    ensure_column(conn, "threads", "pre_move_harness_name", "TEXT")?;
    ensure_column(conn, "threads", "pre_move_kind", "TEXT")?;
    ensure_column(conn, "threads", "pre_move_accent", "TEXT")?;
    ensure_column(conn, "threads", "pre_move_model", "TEXT")?;
    ensure_column(conn, "threads", "pre_move_mode", "TEXT")?;
    ensure_column(conn, "threads", "pre_move_effort", "TEXT")?;
    ensure_column(conn, "threads", "pending_mode_tightened", "INTEGER NOT NULL DEFAULT 0")?;
    ensure_column(conn, "subagents", "harness_instance", "TEXT")?;

    if prev_schema_version.is_some_and(|v| v < 13) {
        conn.execute(
            "UPDATE threads SET harness_instance = 'opencode' WHERE harness_instance IS NULL",
            [],
        )
        .map_err(|e| format!("could not backfill legacy thread harness_instance: {e}"))?;
    }
    migrate_session_tables_to_instance_scope(conn)?;
    ensure_column(conn, "ignored_sessions", "continuation_key", "TEXT")?;
    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_ignored_sessions_ck ON ignored_sessions(continuation_key, harness_session_id)",
        [],
    )
    .map_err(|e| format!("could not create ignored_sessions continuation_key index: {e}"))?;

    if prev_schema_version.is_some_and(|v| v < 14) {
        conn.execute(
            "UPDATE threads SET session_instance = COALESCE(harness_instance, 'opencode') \
             WHERE session_instance IS NULL \
               AND ((harness_session_id IS NOT NULL AND harness_session_id <> '') \
                    OR needs_history = 1 \
                    OR EXISTS (SELECT 1 FROM turns WHERE turns.thread_id = threads.id))",
            [],
        )
        .map_err(|e| format!("could not backfill thread session_instance: {e}"))?;
        conn.execute(
            "UPDATE threads SET handoff_kind = 'project' WHERE needs_handoff = 1 AND handoff_kind IS NULL",
            [],
        )
        .map_err(|e| format!("could not backfill thread handoff_kind: {e}"))?;
        conn.execute(
            "UPDATE subagents SET harness_instance = COALESCE(\
                 (SELECT t.session_instance FROM threads t WHERE t.id = subagents.thread_id),\
                 (SELECT t.harness_instance FROM threads t WHERE t.id = subagents.thread_id),\
                 'opencode'\
             ) WHERE harness_instance IS NULL",
            [],
        )
        .map_err(|e| format!("could not backfill subagent harness_instance: {e}"))?;
    }
    let migration = conn
        .unchecked_transaction()
        .map_err(|e| format!("could not start the task history upgrade: {e}"))?;
    let rebuild_tasks =
        prev_schema_version.is_none_or(|v| v < 23) && table_has_column(&migration, "tasks", "child_thread")?;
    if rebuild_tasks {
        ensure_column(&migration, "tasks", "purpose", "TEXT")?;
        ensure_column(
            &migration,
            "tasks",
            "stop_scope",
            "TEXT CHECK(stop_scope IN ('thread','task'))",
        )?;
        migration
            .execute_batch("ALTER TABLE tasks RENAME TO previous_tasks;")
            .map_err(|e| format!("could not prepare the task history upgrade: {e}"))?;
    }
    migration.execute_batch(
        "CREATE TABLE IF NOT EXISTS task_groups (
             seq INTEGER PRIMARY KEY AUTOINCREMENT,
             id TEXT NOT NULL UNIQUE,
             parent_thread TEXT NOT NULL,
             parent_turn INTEGER NOT NULL,
             caller_key TEXT NOT NULL,
             request_hash TEXT NOT NULL,
             delivery TEXT NOT NULL DEFAULT 'manual'
                 CHECK (delivery IN ('manual','collecting','ready','held','suppressed','delivered')),
             return_turn INTEGER,
             created_at INTEGER NOT NULL,
             FOREIGN KEY(parent_thread, parent_turn) REFERENCES turns(thread_id, turn_number) ON DELETE CASCADE,
             FOREIGN KEY(parent_thread, return_turn) REFERENCES turns(thread_id, turn_number) ON DELETE CASCADE,
             UNIQUE(parent_thread, parent_turn, caller_key),
             UNIQUE(parent_thread, return_turn),
             CHECK ((delivery = 'delivered') = (return_turn IS NOT NULL))
         );
         CREATE INDEX IF NOT EXISTS task_groups_history ON task_groups(parent_thread, seq);
         CREATE INDEX IF NOT EXISTS held_task_groups ON task_groups(parent_thread, parent_turn, seq) WHERE delivery='held';
         CREATE TABLE IF NOT EXISTS task_discussions (
             group_id TEXT PRIMARY KEY NOT NULL REFERENCES task_groups(id) ON DELETE CASCADE,
             revision INTEGER NOT NULL DEFAULT 0,
             sent INTEGER NOT NULL DEFAULT 0,
             limited INTEGER NOT NULL DEFAULT 0
         );
         CREATE TABLE IF NOT EXISTS task_messages (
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
         CREATE TRIGGER IF NOT EXISTS forget_task_message AFTER DELETE ON task_messages BEGIN
             UPDATE task_discussions SET revision=revision+1 WHERE group_id=OLD.group_id;
         END;
         CREATE TABLE IF NOT EXISTS tasks (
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
             UNIQUE(child_thread, child_turn),
             FOREIGN KEY(child_thread, child_turn) REFERENCES turns(thread_id, turn_number) ON DELETE SET NULL,
             UNIQUE(group_id, position),
             CHECK ((child_thread IS NULL) = (child_turn IS NULL)),
             CHECK (state <> 'refused' OR child_thread IS NULL),
             CHECK ((state IN ('starting','working')) = (ended_at IS NULL))
         );
         CREATE TABLE IF NOT EXISTS promotions (
             child_thread TEXT PRIMARY KEY NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
             parent_thread TEXT NOT NULL,
             parent_turn INTEGER NOT NULL,
             group_id TEXT NOT NULL,
             task_id TEXT NOT NULL,
             instance TEXT NOT NULL,
             model TEXT NOT NULL,
             effort TEXT NOT NULL,
             cwd TEXT NOT NULL,
             access TEXT NOT NULL
         );"
    ).map_err(|e| format!("could not open task history: {e}"))?;
    ensure_column(&migration, "threads", "pending_task_move", "INTEGER NOT NULL DEFAULT 0")?;
    ensure_column(
        &migration,
        "task_groups",
        "recovery_version",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    ensure_column(
        &migration,
        "turns",
        "review_admission",
        "TEXT CHECK(review_admission IN ('initial','resume','send-again'))",
    )?;
    ensure_column(&migration, "task_groups", "purpose", "TEXT")?;
    ensure_column(&migration, "task_groups", "folder_id", "TEXT")?;
    ensure_column(
        &migration,
        "task_groups",
        "stopped",
        "INTEGER NOT NULL DEFAULT 0 CHECK(stopped=0 OR (stopped=1 AND delivery='suppressed'))",
    )?;
    ensure_column(&migration, "promotions", "child_turn", "INTEGER")?;
    ensure_column(&migration, "promotions", "folder_id", "TEXT")?;
    ensure_column(
        &migration,
        "promotions",
        "discussion_profile",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    ensure_column(&migration, "turns", "review_source", "TEXT")?;
    ensure_column(&migration, "turns", "done_when", "TEXT")?;
    ensure_column(&migration, "turns", "stop_when", "TEXT")?;
    ensure_column(&migration, "turns", "failure", "TEXT")?;
    if !table_has_column(&migration, "turns", "incomplete")? {
        ensure_column(&migration, "turns", "incomplete", "INTEGER NOT NULL DEFAULT 0")?;
        migration
            .execute(
                "UPDATE turns SET incomplete = 1 WHERE state IN ('failed','interrupted')",
                [],
            )
            .map_err(|e| format!("could not mark earlier turns incomplete: {e}"))?;
    }
    ensure_column(&migration, "tasks", "at", "INTEGER")?;
    ensure_column(&migration, "tasks", "seq", "INTEGER")?;
    ensure_column(&migration, "tasks", "stop_queue_through", "INTEGER")?;
    ensure_column(&migration, "tasks", "chosen", "TEXT")?;
    ensure_column(&migration, "tasks", "files", "TEXT")?;
    ensure_column(&migration, "tasks", "progress_turn", "INTEGER")?;
    ensure_column(&migration, "tasks", "starts", "INTEGER NOT NULL DEFAULT 1")?;
    ensure_column(&migration, "tasks", "start_failure", "TEXT")?;
    ensure_column(&migration, "tasks", "last_start_failed", "INTEGER NOT NULL DEFAULT 0")?;
    ensure_column(
        &migration,
        "tasks",
        "person_chose",
        "INTEGER CHECK(person_chose IN (0,1))",
    )?;
    ensure_column(
        &migration,
        "tasks",
        "deleted_prompt_may_have_been_sent",
        "INTEGER CHECK(deleted_prompt_may_have_been_sent IN (0,1))",
    )?;
    if prev_schema_version.is_some_and(|v| v < 49) {
        migration
            .execute(
                "UPDATE tasks SET progress_turn=NULL WHERE child_thread IS NULL AND progress_turn IS NOT NULL",
                [],
            )
            .map_err(|e| format!("could not clear deleted assignment references: {e}"))?;
    }
    ensure_column(&migration, "steers", "seq", "INTEGER")?;
    ensure_column(&migration, "notes", "at", "INTEGER")?;
    ensure_column(&migration, "notes", "activity_seq", "INTEGER")?;
    if rebuild_tasks {
        migration
            .execute_batch(
                "INSERT INTO tasks (id,group_id,position,instance,model,effort,cwd,access,state,created_at,
                                 ended_at,error,child_thread,child_turn,purpose,stop_scope)
             SELECT id,group_id,position,instance,model,effort,cwd,access,state,created_at,
                    ended_at,error,child_thread,child_turn,purpose,stop_scope FROM previous_tasks;
             UPDATE turns SET origin='assignment' FROM tasks t
             WHERE turns.thread_id=t.child_thread AND turns.turn_number=t.child_turn AND turns.origin IS NULL;
             DROP TABLE previous_tasks;",
            )
            .map_err(|e| format!("could not upgrade the assigned turns: {e}"))?;
    }
    if !table_has_column(&migration, "tasks", "limited_to")? {
        for (table, kinds, limits) in [
            ("tasks", "task_groups", KEEP_TASK_LIMITS),
            ("promotions", "promotions", KEEP_INDEPENDENT_LIMITS),
        ] {
            ensure_column(&migration, table, "limited_to", LIMITED_TO)?;
            if table_has_column(&migration, kinds, "kind")? {
                ensure_column(&migration, "threads", "review_tools", "TEXT")?;
                migration
                    .execute_batch(limits)
                    .map_err(|e| format!("could not keep what earlier tasks may do: {e}"))?;
            }
        }
        migration
            .execute(
                "UPDATE turns SET origin='assignment' WHERE origin IN ('review','research','desktop','work')",
                [],
            )
            .map_err(|e| format!("could not mark the turns of earlier tasks: {e}"))?;
    }
    for (table, column) in [
        ("task_groups", "kind"),
        ("promotions", "kind"),
        ("threads", "review_tools"),
    ] {
        if table_has_column(&migration, table, column)? {
            migration
                .execute_batch(&format!("ALTER TABLE {table} DROP COLUMN {column};"))
                .map_err(|e| format!("could not remove {column} from {table}: {e}"))?;
        }
    }
    ensure_column(&migration, "task_groups", "report", "TEXT NOT NULL DEFAULT 'group'")?;
    ensure_column(&migration, "task_groups", "on_hold", "INTEGER NOT NULL DEFAULT 0")?;
    ensure_column(&migration, "task_groups", "heard_turn", "INTEGER")?;
    ensure_column(&migration, "tasks", "replaced_turn", "INTEGER")?;
    ensure_column(&migration, "turns", "from_person", "INTEGER NOT NULL DEFAULT 0")?;
    if !table_has_column(&migration, "tasks", "return_turn")? {
        for column in ["return_turn", "read_turn", "notice_turn"] {
            ensure_column(&migration, "tasks", column, "INTEGER")?;
        }
        migration
            .execute(
                "UPDATE tasks SET return_turn=g.return_turn,notice_turn=g.parent_turn
                 FROM task_groups g WHERE g.id=tasks.group_id",
                [],
            )
            .map_err(|e| format!("could not keep how earlier results were reported: {e}"))?;
    }
    if prev_schema_version.is_some_and(|v| v < 25) {
        migration
            .execute(
                "UPDATE threads SET pending_task_move=1 WHERE harness_instance<>session_instance
                 AND id IN (SELECT parent_thread FROM task_groups WHERE delivery IN ('collecting','ready'))",
                [],
            )
            .map_err(|e| format!("could not preserve pending parent moves: {e}"))?;
    }
    migration
        .execute_batch(
            "CREATE INDEX IF NOT EXISTS ready_task_groups ON task_groups(parent_thread,id) WHERE delivery='ready';
         CREATE INDEX IF NOT EXISTS active_tasks ON tasks(group_id) WHERE ended_at IS NULL;
         CREATE INDEX IF NOT EXISTS task_child_history ON tasks(child_thread);
         CREATE INDEX IF NOT EXISTS tasks_with_parent_access ON tasks(group_id)
             WHERE limited_to='parent';
         CREATE UNIQUE INDEX IF NOT EXISTS active_child ON tasks(child_thread) WHERE ended_at IS NULL;",
        )
        .map_err(|e| format!("could not index task history: {e}"))?;
    migration
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS projects (
                 id TEXT PRIMARY KEY NOT NULL,
                 name TEXT NOT NULL
             );
             CREATE TABLE IF NOT EXISTS project_folders (
                 project TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
                 path TEXT NOT NULL,
                 identity TEXT NOT NULL,
                 main INTEGER NOT NULL CHECK(main IN (0,1)),
                 PRIMARY KEY(project,identity),
                 UNIQUE(project,path)
             );
             CREATE UNIQUE INDEX IF NOT EXISTS primary_folder ON project_folders(project) WHERE main=1;
             CREATE INDEX IF NOT EXISTS folder_identity ON project_folders(identity);",
        )
        .map_err(|e| format!("could not prepare project folders: {e}"))?;
    migration
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS project_copies (
                 sequence INTEGER PRIMARY KEY,
                 id TEXT NOT NULL UNIQUE,
                 project TEXT NOT NULL REFERENCES projects(id),
                 request_key TEXT NOT NULL,
                 request TEXT NOT NULL,
                 source_identity TEXT NOT NULL,
                 branch TEXT,
                 details TEXT NOT NULL,
                 UNIQUE(project,request_key),
                 UNIQUE(source_identity,branch)
             );
             CREATE INDEX IF NOT EXISTS copies_by_project ON project_copies(project,sequence);",
        )
        .map_err(|e| format!("could not prepare project copies: {e}"))?;
    migration
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS project_notes (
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
             CREATE INDEX IF NOT EXISTS notes_by_project ON project_notes(project,created_at,sequence);",
        )
        .map_err(|e| format!("could not prepare project notes: {e}"))?;
    migration
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS draft_sends (
                 key TEXT PRIMARY KEY NOT NULL,
                 thread_id TEXT UNIQUE
             );",
        )
        .map_err(|e| format!("could not prepare draft receipts: {e}"))?;
    migration
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS turn_changes (
                 turn_id INTEGER PRIMARY KEY REFERENCES turns(id) ON DELETE CASCADE,
                 project TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
                 file_count INTEGER NOT NULL DEFAULT 0,
                 incomplete INTEGER NOT NULL DEFAULT 1,
                 files TEXT
             );
             CREATE TABLE IF NOT EXISTS turn_diffs (
                 turn_id INTEGER NOT NULL REFERENCES turn_changes(turn_id) ON DELETE CASCADE,
                 file INTEGER NOT NULL,
                 diff TEXT NOT NULL,
                 PRIMARY KEY(turn_id,file)
             );
             CREATE INDEX IF NOT EXISTS folders_by_path ON project_folders(path);
             CREATE TABLE IF NOT EXISTS turn_edits (
                 turn_id INTEGER NOT NULL REFERENCES turns(id) ON DELETE CASCADE,
                 path TEXT NOT NULL,
                 edited_at INTEGER NOT NULL,
                 newest_turn INTEGER NOT NULL,
                 PRIMARY KEY(turn_id,path)
             ) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS work_overlaps (
                 task TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
                 turn_id INTEGER NOT NULL REFERENCES turns(id) ON DELETE CASCADE,
                 path TEXT NOT NULL,
                 evidence TEXT NOT NULL CHECK(evidence IN ('reported','unattributed','expected')),
                 PRIMARY KEY(task,turn_id,path)
             ) WITHOUT ROWID;
             CREATE INDEX IF NOT EXISTS overlaps_by_turn ON work_overlaps(turn_id);",
        )
        .map_err(|e| format!("could not prepare turn changes: {e}"))?;
    ensure_column(&migration, "turn_changes", "base", "TEXT")?;
    ensure_column(
        &migration,
        "projects",
        "pinned",
        "INTEGER NOT NULL DEFAULT 0 CHECK(pinned IN (0,1))",
    )?;
    ensure_column(
        &migration,
        "projects",
        "visibility",
        "TEXT NOT NULL DEFAULT 'visible' CHECK(visibility IN ('visible','missing','removed'))",
    )?;
    ensure_column(&migration, "projects", "archive_id", "TEXT")?;
    ensure_column(&migration, "projects", "archive_epoch", "INTEGER NOT NULL DEFAULT 0")?;
    ensure_column(&migration, "threads", "project_archive", "TEXT")?;
    ensure_column(
        &migration,
        "threads",
        "finished",
        "INTEGER NOT NULL DEFAULT 0 CHECK(finished IN (0,1))",
    )?;
    ensure_column(
        &migration,
        "project_folders",
        "missing",
        "INTEGER NOT NULL DEFAULT 0 CHECK(missing IN (0,1))",
    )?;
    for column in ["scripts", "trusted_setup"] {
        ensure_column(&migration, "projects", column, "TEXT NOT NULL DEFAULT '[]'")?;
    }
    for column in [
        "default_instance",
        "default_model",
        "default_effort",
        "default_mode",
        "default_switches",
    ] {
        ensure_column(&migration, "projects", column, "TEXT")?;
    }
    ensure_column(
        &migration,
        "projects",
        "default_workspace",
        "TEXT NOT NULL DEFAULT 'root' CHECK(default_workspace IN ('root','copy'))",
    )?;
    migration
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS thread_launches (
                 thread TEXT PRIMARY KEY REFERENCES threads(id) ON DELETE CASCADE,
                 source TEXT,
                 source_turn INTEGER,
                 folder_identity TEXT NOT NULL,
                 folder_fingerprint BLOB NOT NULL,
                 configured_access INTEGER NOT NULL,
                 receipt TEXT NOT NULL
             );
             CREATE TABLE IF NOT EXISTS launch_requests (
                 caller TEXT NOT NULL,
                 request_id TEXT NOT NULL,
                 digest BLOB NOT NULL,
                 thread TEXT REFERENCES threads(id) ON DELETE SET NULL,
                 PRIMARY KEY(caller,request_id)
             ) WITHOUT ROWID;
             CREATE INDEX IF NOT EXISTS launch_target ON launch_requests(thread);",
        )
        .map_err(|e| format!("could not prepare independent launches: {e}"))?;
    ensure_column(&migration, "thread_launches", "project_baseline", "TEXT")?;
    ensure_column(&migration, "threads", "copy_id", "TEXT REFERENCES project_copies(id)")?;
    ensure_column(&migration, "threads", "moved_from_cwd", "TEXT")?;
    ensure_column(&migration, "threads", "moved_from_folder", "BLOB")?;
    ensure_column(&migration, "project_copies", "setup", "TEXT")?;
    if prev_schema_version.is_some_and(|v| v < 36) {
        migration
            .execute("UPDATE project_copies SET setup='\"used\"' WHERE setup IS NULL", [])
            .map_err(|e| format!("could not identify copies already in use: {e}"))?;
    }
    ensure_column(
        &migration,
        "launch_requests",
        "preparing_copy",
        "TEXT REFERENCES project_copies(id) ON DELETE CASCADE",
    )?;
    migration
        .execute_batch(
            "CREATE UNIQUE INDEX IF NOT EXISTS copy_owner ON threads(copy_id) WHERE copy_id IS NOT NULL;
             CREATE INDEX IF NOT EXISTS copy_reservation ON launch_requests(preparing_copy) WHERE preparing_copy IS NOT NULL;
             CREATE INDEX IF NOT EXISTS thread_working_folder ON threads(cwd);",
        )
        .map_err(|e| format!("could not index thread copies: {e}"))?;
    migration
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS thread_sides (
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
                 history TEXT
             );
             CREATE INDEX IF NOT EXISTS attached_sides ON thread_sides(parent) WHERE independent=0;
             CREATE INDEX IF NOT EXISTS sides_by_parent ON thread_sides(parent);",
        )
        .map_err(|e| format!("could not prepare Side threads: {e}"))?;
    ensure_column(&migration, "thread_sides", "read_only", "INTEGER NOT NULL DEFAULT 1")?;
    ensure_column(&migration, "thread_sides", "chosen", "TEXT")?;
    ensure_column(&migration, "threads", "planning_session", "TEXT")?;
    for table in ["turns", "steers", "queued"] {
        ensure_column(&migration, table, "sent_by", "INTEGER")?;
    }
    ensure_column(&migration, "turns", "prompted", "INTEGER NOT NULL DEFAULT 0")?;
    ensure_column(&migration, "projects", "icon", "TEXT NOT NULL DEFAULT 'folder'")?;
    if prev_schema_version.is_some_and(|v| v < 40) && table_has_column(&migration, "thread_forks", "copy_id")? {
        migration
            .execute("DROP TABLE thread_forks", [])
            .map_err(|e| format!("could not replace the earlier thread forks: {e}"))?;
    }
    migration
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS thread_forks (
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
             CREATE INDEX IF NOT EXISTS completed_replies ON turns(thread_id,turn_number)
             WHERE state='done' AND ended_at IS NOT NULL AND import_pending=0 AND answer<>'';",
        )
        .map_err(|e| format!("could not prepare thread forks: {e}"))?;
    ensure_column(&migration, "thread_forks", "before", "INTEGER NOT NULL DEFAULT 0")?;
    ensure_column(&migration, "thread_forks", "folder_identity", "TEXT")?;
    ensure_column(&migration, "thread_forks", "folder_fingerprint", "BLOB")?;
    ensure_column(&migration, "threads", "project_id", "TEXT REFERENCES projects(id)")?;
    ensure_column(&migration, "threads", "project_choices", "TEXT")?;
    ensure_column(
        &migration,
        "threads",
        "project_state",
        "TEXT NOT NULL DEFAULT 'pending' CHECK(project_state IN ('pending','opening','matched','chosen','unavailable'))",
    )?;
    migration
        .execute_batch(
            "CREATE INDEX IF NOT EXISTS pending_folders ON threads(project_state,cwd)
             WHERE project_state IN ('opening','pending');",
        )
        .map_err(|e| format!("could not index project folders: {e}"))?;
    if prev_schema_version.is_none_or(|v| v < 27) {
        migration
            .execute(
                "UPDATE threads SET project_state='opening' WHERE project_state='pending'
                 AND needs_handoff=1 AND handoff_kind IN ('project','project-and-harness')",
                [],
            )
            .map_err(|e| format!("could not identify existing project folders: {e}"))?;
    }
    migration
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS generated_images (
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
             CREATE INDEX IF NOT EXISTS generated_images_by_thread ON generated_images(thread_id);",
        )
        .map_err(|e| format!("could not prepare generated images: {e}"))?;
    migration
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS viewed_images (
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
             CREATE TABLE IF NOT EXISTS act_images (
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
             CREATE INDEX IF NOT EXISTS act_images_by_image ON act_images(image_id);
             CREATE TABLE IF NOT EXISTS shared_pictures (
                 seq INTEGER PRIMARY KEY AUTOINCREMENT,
                 sha256 BLOB NOT NULL UNIQUE
             );",
        )
        .map_err(|e| format!("could not prepare viewed images: {e}"))?;
    migration
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS videos (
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
             CREATE UNIQUE INDEX IF NOT EXISTS videos_by_place ON videos(turn_id, COALESCE(message_id, 0), at);
             CREATE INDEX IF NOT EXISTS videos_by_thread ON videos(thread_id);
             CREATE INDEX IF NOT EXISTS videos_by_message ON videos(message_id) WHERE message_id IS NOT NULL;",
        )
        .map_err(|e| format!("could not prepare videos: {e}"))?;
    migration
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS session_instructions (
                 thread_id TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
                 turn_number INTEGER NOT NULL,
                 session TEXT NOT NULL,
                 digest TEXT NOT NULL,
                 given TEXT NOT NULL,
                 PRIMARY KEY (thread_id, turn_number)
             );
             CREATE INDEX IF NOT EXISTS instructions_by_session ON session_instructions(session);",
        )
        .map_err(|e| format!("could not prepare session instructions: {e}"))?;
    migration
        .execute(
            "INSERT OR REPLACE INTO meta (key, value) VALUES ('schema_version', ?1)",
            params![SCHEMA_VERSION.to_string()],
        )
        .map_err(|e| format!("could not record schema version: {e}"))?;
    migration
        .commit()
        .map_err(|e| format!("could not commit the schema upgrade: {e}"))?;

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
         CREATE TEMP TABLE delegates_to_check (id TEXT PRIMARY KEY) WITHOUT ROWID;
         CREATE TEMP TABLE changed_children (id TEXT PRIMARY KEY) WITHOUT ROWID;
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
         CREATE TEMP VIEW undispatched_attempts AS
         SELECT c.thread_id,c.turn_number,c.mode,c.review_admission,c.state FROM main.turns c
         WHERE c.state IN ('interrupted','failed','stopped') AND c.origin='assignment'
           AND c.review_admission IS NOT NULL AND c.review_source IS NULL
           AND c.answer='' AND c.continuation_ref IS NULL
           AND NOT EXISTS (SELECT 1 FROM acts a WHERE a.thread_id=c.thread_id AND a.turn_number=c.turn_number)
           AND NOT EXISTS (SELECT 1 FROM thoughts a WHERE a.thread_id=c.thread_id AND a.turn_number=c.turn_number)
           AND NOT EXISTS (SELECT 1 FROM requests a WHERE a.thread_id=c.thread_id AND a.turn_number=c.turn_number)
           AND NOT EXISTS (SELECT 1 FROM subagents a WHERE a.thread_id=c.thread_id AND a.turn_number=c.turn_number)
           AND NOT EXISTS (SELECT 1 FROM compactions a WHERE a.thread_id=c.thread_id AND a.turn_number=c.turn_number)
           AND NOT EXISTS (SELECT 1 FROM steers a WHERE a.thread_id=c.thread_id AND a.turn_number=c.turn_number);
         CREATE TEMP VIEW unsent_assignments AS
         SELECT thread_id,turn_number,mode FROM undispatched_attempts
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
               AND c.turn_number=t.child_turn AND (t.limited_to='parent' OR c.mode=t.access))
           WHEN EXISTS (SELECT 1 FROM undispatched_repeats r WHERE r.task=t.id) THEN 1
         END AS prompt_may_have_been_sent
         FROM main.tasks t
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

fn table_has_column(conn: &Connection, table: &str, column: &str) -> Result<bool, String> {
    let mut stmt = conn
        .prepare(&format!("PRAGMA table_info({table})"))
        .map_err(|e| format!("could not inspect {table} table: {e}"))?;
    let cols = stmt
        .query_map([], |r| r.get::<_, String>(1))
        .map_err(|e| format!("could not read {table} schema: {e}"))?;
    for col in cols {
        if col.map_err(|e| format!("could not read column name: {e}"))? == column {
            return Ok(true);
        }
    }
    Ok(false)
}

fn ensure_column(conn: &Connection, table: &str, column: &str, sql_type: &str) -> Result<(), String> {
    if table_has_column(conn, table, column)? {
        return Ok(());
    }
    conn.execute(&format!("ALTER TABLE {table} ADD COLUMN {column} {sql_type}"), [])
        .map_err(|e| format!("could not migrate {table}.{column} column: {e}"))?;
    Ok(())
}

fn migrate_session_tables_to_instance_scope(conn: &Connection) -> Result<(), String> {
    if !table_has_column(conn, "ignored_sessions", "harness_instance")? {
        conn.execute_batch(
            "BEGIN IMMEDIATE;\n\
             CREATE TABLE ignored_sessions_v13 (\n\
                 harness_instance TEXT NOT NULL DEFAULT 'opencode',\n\
                 harness_session_id TEXT NOT NULL,\n\
                 reason TEXT NOT NULL,\n\
                 created_at INTEGER NOT NULL,\n\
                 thread_id TEXT,\n\
                 PRIMARY KEY (harness_instance, harness_session_id)\n\
             );\n\
             INSERT INTO ignored_sessions_v13 (harness_instance, harness_session_id, reason, created_at, thread_id)\n\
             SELECT 'opencode', harness_session_id, reason, created_at, thread_id FROM ignored_sessions;\n\
             DROP TABLE ignored_sessions;\n\
             ALTER TABLE ignored_sessions_v13 RENAME TO ignored_sessions;\n\
             COMMIT;",
        )
        .map_err(|e| format!("could not migrate ignored_sessions table: {e}"))?;
    }
    if !table_has_column(conn, "quiet_sessions", "harness_instance")? {
        conn.execute_batch(
            "BEGIN IMMEDIATE;\n\
             CREATE TABLE quiet_sessions_v13 (\n\
                 harness_instance TEXT NOT NULL DEFAULT 'opencode',\n\
                 harness_session_id TEXT NOT NULL,\n\
                 stamp TEXT NOT NULL,\n\
                 PRIMARY KEY (harness_instance, harness_session_id)\n\
             );\n\
             INSERT INTO quiet_sessions_v13 (harness_instance, harness_session_id, stamp)\n\
             SELECT 'opencode', harness_session_id, stamp FROM quiet_sessions;\n\
             DROP TABLE quiet_sessions;\n\
             ALTER TABLE quiet_sessions_v13 RENAME TO quiet_sessions;\n\
             COMMIT;",
        )
        .map_err(|e| format!("could not migrate quiet_sessions table: {e}"))?;
    }
    Ok(())
}
