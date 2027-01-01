//! Lever's SQLite state store ([`database_in`]), kept in the person's home and
//! readable by the person alone.
//!
//! Keeps every thread, its turns, its acts, its requests, its subagents, its
//! steers/queued messages, and its notes in one harness-agnostic form.
//! Organized internally by aggregate while keeping [`Store`] concrete against
//! real SQLite.

mod catalogs;
mod connection;
mod folders;
mod patches;
mod records;
mod root_asks;
mod schema;
mod subagents;
mod threads;
mod turns;
mod waits;

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct AssignedTurn {
    pub task: String,
    pub child: crowbar_protocol::lever::TaskChild,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct NoteInput(pub(super) i64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NoteReplay {
    Ordinary,
    Withheld,
    Current(NoteInput),
}

impl NoteReplay {
    pub(crate) fn delivered(self, includes_text: bool) -> Option<NoteInput> {
        match self {
            Self::Current(input) if includes_text => Some(input),
            _ => None,
        }
    }
}

pub(crate) use threads::{
    Admission, AssignmentAnswer, BranchLimits, ConversationSend, ConversationTarget, Full, IncomingAssignment,
    IncomingResult, NextStart, NoteFilter, OutgoingTask, PlacesTaken, PrerequisiteResult, ResultRead, WaitingTask,
    left_out,
};

#[cfg(test)]
mod tests;

pub(crate) use patches::strip_base64_images_from_patch;
pub use records::*;
pub use root_asks::RootAskRecord;
pub use turns::ANSWER_BREAK;
pub(crate) use turns::{
    BeginTurnError, MAX_SHARED_PICTURES, NewQueuedTurn, NewSteer, PictureDigest, QueuedFolder, SteerAcceptance,
    TurnAttachments, full_path, meeting,
};
pub use waits::WaitRecord;
pub(crate) use waits::{GoalWake, ReminderTarget, ReportCheck, ReportFolder, UnsentReminder, WaitLift, WaitPlanCheck};

use crate::attachments::previews::{self, Kept};
use crate::sys;
use crowbar_protocol::lever::{DirectoryIdentity, LastPick};
use rusqlite::{Connection, OptionalExtension, params};
use std::borrow::Cow;
use std::fs::OpenOptions;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

/// Where the state folder `state` keeps the database this Lever opens. The
/// name holds the version of its schema and a fingerprint of the schema's
/// text, so a database with any other is another file, which Lever never opens.
pub fn database_in(state: &Path) -> PathBuf {
    state.join(schema::file_name(schema::SCHEMA_VERSION, schema::SCHEMA))
}

fn generated_image(
    store: &Store,
    row: &rusqlite::Row<'_>,
    at: usize,
) -> rusqlite::Result<Option<Box<crowbar_protocol::lever::GeneratedImageWire>>> {
    use crowbar_protocol::lever::{GeneratedImageSource, GeneratedImageWire};
    let Some(id) = row.get::<_, Option<String>>(at)? else {
        return Ok(None);
    };
    let source = match row.get(at + 4)? {
        Some(name) => GeneratedImageSource::Provider(name),
        None => GeneratedImageSource::Harness(row.get(at + 5)?),
    };
    let thread = row.get_ref(at + 7)?.as_str()?;
    let digest = row.get_ref(at + 8)?.as_blob()?;
    let thumbnail_base64 = store
        .path()
        .parent()
        .and_then(|state| previews::read(state, thread, Kept::GeneratedThumbnail, &id, digest))
        .map_or_else(String::new, |png| crate::fulcrum::encode_base64(&png));
    Ok(Some(Box::new(GeneratedImageWire {
        id,
        mime_type: row.get(at + 1)?,
        width: row.get(at + 2)?,
        height: row.get(at + 3)?,
        source,
        model: row.get(at + 6)?,
        thumbnail_base64,
    })))
}

const CACHED_STATEMENTS: usize = 128;

/// Minimum base64 characters starting with an image magic signature treated as
/// an encoded image payload (the smallest valid 1x1 PNG is 67 bytes = 92
/// base64 chars; 48 chars catches even partial payloads without
/// false-positiving on short mentions of the magic string).
const MIN_BASE64_IMAGE_RUN: usize = 48;
/// Base64 magic signatures for PNG (`89 50 4E 47 0D 0A 1A 0A`) and JPEG
/// (`FF D8 FF`), including JSON-escaped forward slashes (`\/9j\/`), paired with
/// their data-URI prefix and redaction placeholder.
const IMAGE_BASE64_MAGICS: &[(&str, &str, &str)] = &[
    ("iVBORw0KGgo", "data:image/png;base64,", "[PNG image omitted]"),
    ("/9j/", "data:image/jpeg;base64,", "[JPEG image omitted]"),
    (r"\/9j\/", r"data:image\/jpeg;base64,", "[JPEG image omitted]"),
];

fn find_next_image_magic(text: &str) -> Option<(usize, &'static str, &'static str, &'static str)> {
    let mut best: Option<(usize, &'static str, &'static str, &'static str)> = None;
    for &(magic, prefix, placeholder) in IMAGE_BASE64_MAGICS {
        if let Some(pos) = text.find(magic)
            && best.is_none_or(|(best_pos, _, _, _)| pos < best_pos)
        {
            best = Some((pos, magic, prefix, placeholder));
        }
    }
    best
}

fn has_any_image_magic(text: &str) -> bool {
    IMAGE_BASE64_MAGICS.iter().any(|(magic, _, _)| text.contains(magic))
}

fn is_base64_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'=' | b'-' | b'_')
}

/// Steps past one base64 character, raw CR/LF wrap, or JSON-escaped wrap/slash
/// (`\n`, `\r`, `\/`, `\\n`, `\\r`) starting at `bytes[i]`. Returns
/// `(bytes_consumed, base64_chars_added)`.
fn base64_scan_step(bytes: &[u8], i: usize) -> Option<(usize, usize)> {
    let b = bytes[i];
    if is_base64_char(b) {
        return Some((1, 1));
    }
    if matches!(b, b'\r' | b'\n') {
        return Some((1, 0));
    }
    if b == b'\\' && i + 1 < bytes.len() {
        match bytes[i + 1] {
            b'n' | b'r' => return Some((2, 0)),
            b'/' => return Some((2, 1)),
            b'\\' if i + 2 < bytes.len() && matches!(bytes[i + 2], b'n' | b'r') => return Some((3, 0)),
            _ => {}
        }
    }
    None
}

fn contains_base64_png_plain(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut offset = 0;
    while let Some((rel, magic, _, _)) = find_next_image_magic(&text[offset..]) {
        let start = offset + rel;
        let mut idx = start;
        let mut count = 0usize;
        while idx < bytes.len() {
            let Some((step, b64_added)) = base64_scan_step(bytes, idx) else {
                break;
            };
            idx += step;
            count += b64_added;
            if count >= MIN_BASE64_IMAGE_RUN {
                return true;
            }
        }
        offset = start + magic.len();
    }
    false
}

fn json_value_contains_base64_png(value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::String(s) => contains_base64_png_plain(s),
        serde_json::Value::Array(items) => items.iter().any(json_value_contains_base64_png),
        serde_json::Value::Object(map) => map
            .iter()
            .any(|(k, v)| contains_base64_png_plain(k) || json_value_contains_base64_png(v)),
        _ => false,
    }
}

fn sanitize_json_value(value: &mut serde_json::Value) -> bool {
    match value {
        serde_json::Value::String(s) => {
            if contains_base64_png_plain(s) {
                *s = strip_base64_png_payloads(s).into_owned();
                true
            } else {
                false
            }
        }
        serde_json::Value::Array(items) => {
            let mut changed = false;
            for item in items {
                changed |= sanitize_json_value(item);
            }
            changed
        }
        serde_json::Value::Object(map) => {
            let mut changed = false;
            let has_png_key = map.keys().any(|k| contains_base64_png_plain(k));
            if has_png_key {
                let mut rebuilt = serde_json::Map::with_capacity(map.len());
                for (k, mut v) in std::mem::take(map) {
                    let safe_k = strip_base64_png_payloads(&k).into_owned();
                    sanitize_json_value(&mut v);
                    rebuilt.insert(safe_k, v);
                }
                *map = rebuilt;
                return true;
            }
            for v in map.values_mut() {
                changed |= sanitize_json_value(v);
            }
            changed
        }
        _ => false,
    }
}

/// Returns whether `text` contains a base64-encoded PNG or JPEG image payload,
/// including line-wrapped payloads encoded inside JSON string literals.
pub fn contains_base64_png_payload(text: &str) -> bool {
    if contains_base64_png_plain(text) {
        return true;
    }
    if has_any_image_magic(text)
        && let Ok(value) = serde_json::from_str::<serde_json::Value>(text)
    {
        return json_value_contains_base64_png(&value);
    }
    false
}

pub(crate) fn can_record_scope(text: &str) -> bool {
    !contains_base64_png_payload(text) && (!text.contains('<') || crate::fulcrum::strip_share_fences(text) == text)
}

fn withhold_act_detail(
    kind: Option<&str>,
    title: Option<&str>,
    previous: Option<(&str, &str)>,
    replaces_detail: bool,
) -> bool {
    let (previous_kind, previous_title) = previous.unwrap_or(("other", ""));
    let title = title.unwrap_or(previous_title);
    let kind = kind.unwrap_or(previous_kind);
    crate::mcp::private_tool_detail(previous_kind, previous_title)
        || crate::mcp::private_tool_detail(kind, title)
        || (!replaces_detail && crate::mcp::unnamed_act(kind, title))
}

/// Redacts an act detail at the SQLite persistence boundary if it contains a
/// raw base64 PNG or JPEG image payload (SQLite never stores image payloads).
pub(super) fn sanitize_act_detail_for_storage(detail: Option<&str>) -> Option<String> {
    detail.filter(|d| !contains_base64_png_payload(d)).map(str::to_string)
}

/// Redacts base64 PNG/JPEG payloads inside a JSON-serialized string (such as
/// `notes.raw_json`) by decoding JSON strings first so `\n`-escaped line
/// breaks inside base64 strings cannot split the run across escapes.
pub(super) fn sanitize_json_str_for_storage(raw: &str) -> Cow<'_, str> {
    if !has_any_image_magic(raw) {
        return Cow::Borrowed(raw);
    }
    if let Ok(mut value) = serde_json::from_str::<serde_json::Value>(raw) {
        if sanitize_json_value(&mut value) {
            return match serde_json::to_string(&value) {
                Ok(serialized) => Cow::Owned(serialized),
                Err(_) => strip_base64_png_payloads(raw),
            };
        }
        return Cow::Borrowed(raw);
    }
    strip_base64_png_payloads(raw)
}

/// Replaces any embedded base64 PNG or JPEG payloads (including
/// `data:image/png;base64,` and `data:image/jpeg;base64,` URIs) with a short
/// placeholder before storing text in SQLite.
pub fn strip_base64_png_payloads(text: &str) -> Cow<'_, str> {
    if !contains_base64_png_plain(text) {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0usize;
    let bytes = text.as_bytes();
    while let Some((rel, magic, prefix, placeholder)) = find_next_image_magic(&text[cursor..]) {
        let magic_start = cursor + rel;
        let mut end = magic_start;
        let mut b64_count = 0usize;
        while end < bytes.len() {
            let Some((step, b64_added)) = base64_scan_step(bytes, end) else {
                break;
            };
            end += step;
            b64_count += b64_added;
        }
        if b64_count >= MIN_BASE64_IMAGE_RUN {
            let replace_start = if text[cursor..magic_start].to_ascii_lowercase().ends_with(prefix) {
                magic_start - prefix.len()
            } else {
                magic_start
            };
            out.push_str(&text[cursor..replace_start]);
            out.push_str(placeholder);
            cursor = end;
        } else {
            let next = magic_start + magic.len();
            out.push_str(&text[cursor..next]);
            cursor = next;
        }
    }
    out.push_str(&text[cursor..]);
    Cow::Owned(out)
}

/// Returns the length (`1` or `2`) of a trailing incomplete escape sequence
/// (`\` or `\\`) at `bytes[pos..]` that could be completed by the next chunk
/// into `\n`, `\r`, `\/`, `\\n`, or `\\r`.
fn trailing_incomplete_escape_len(bytes: &[u8], pos: usize) -> usize {
    let rem = bytes.len().saturating_sub(pos);
    if rem == 1 && bytes[pos] == b'\\' {
        1
    } else if rem == 2 && bytes[pos] == b'\\' && bytes[pos + 1] == b'\\' {
        2
    } else {
        0
    }
}

/// Stateful chunk-boundary-safe redactor for streamed harness text (answers and
/// subagent messages) so a base64 PNG or JPEG payload split across chunks
/// (including raw or JSON-escaped line wraps) can never enter SQLite or its
/// WAL, while ordinary prose streams with zero buffering.
#[derive(Default)]
pub struct StreamingPngRedactor {
    pending: String,
    /// Leading magic char (`'i'` for PNG or `'/'` for JPEG) emitted at the end
    /// of the previous chunk when `pending` was empty.
    prev_magic_lead: Option<char>,
    /// True when `pending` begins with a synthetic leading char that was
    /// already emitted on a prior chunk (so if `pending` is later released as
    /// harmless non-image text, that char is not emitted twice).
    pending_synthetic_lead: bool,
    /// True while discarding the tail of an already-redacted base64 image run.
    in_image: bool,
    /// Partial trailing `\` or `\\` held while `in_image` is true in case the
    /// next chunk completes `\n`, `\r`, `\/`, `\\n`, or `\\r`.
    in_image_escape: String,
}

impl StreamingPngRedactor {
    fn take_prefix_for_emit(&mut self, len: usize) -> String {
        let mut s: String = self.pending.drain(..len).collect();
        if self.pending_synthetic_lead {
            self.pending_synthetic_lead = false;
            if s.starts_with(['i', '/', '\\']) {
                s.remove(0);
            }
        }
        s
    }

    pub fn push(&mut self, chunk: &str) -> String {
        let mut out = String::new();
        let owned_rest;
        let mut rest = chunk;

        if self.in_image {
            let combined: &str = if self.in_image_escape.is_empty() {
                rest
            } else {
                let mut buf = std::mem::take(&mut self.in_image_escape);
                buf.push_str(rest);
                owned_rest = buf;
                &owned_rest
            };
            let bytes = combined.as_bytes();
            let mut idx = 0usize;
            while idx < bytes.len() {
                if let Some((step, _)) = base64_scan_step(bytes, idx) {
                    idx += step;
                } else {
                    break;
                }
            }
            let partial = trailing_incomplete_escape_len(bytes, idx);
            if idx + partial == bytes.len() {
                if partial > 0 {
                    self.in_image_escape.push_str(&combined[idx..]);
                }
                return out;
            }
            self.in_image = false;
            rest = &combined[idx..];
        }

        if rest.is_empty() {
            return out;
        }

        if self.pending.is_empty() {
            match self.prev_magic_lead {
                Some('i') if rest.starts_with('V') => {
                    self.pending.push('i');
                    self.pending_synthetic_lead = true;
                }
                Some('/') if rest.starts_with('9') => {
                    self.pending.push('/');
                    self.pending_synthetic_lead = true;
                }
                Some('\\') if rest.starts_with('/') => {
                    self.pending.push('\\');
                    self.pending_synthetic_lead = true;
                }
                _ => {}
            }
        }
        self.pending.push_str(rest);
        self.prev_magic_lead = None;

        let mut search_from = 0usize;
        while let Some((rel, magic, prefix, placeholder)) = find_next_image_magic(&self.pending[search_from..]) {
            let magic_start = search_from + rel;
            let bytes = self.pending.as_bytes();
            let mut end = magic_start;
            let mut b64_count = 0usize;
            while end < bytes.len() {
                let Some((step, b64_added)) = base64_scan_step(bytes, end) else {
                    break;
                };
                end += step;
                b64_count += b64_added;
            }
            let partial_esc = trailing_incomplete_escape_len(bytes, end);
            let replace_start = if self.pending[..magic_start].to_ascii_lowercase().ends_with(prefix) {
                magic_start - prefix.len()
            } else {
                magic_start
            };
            if b64_count >= MIN_BASE64_IMAGE_RUN {
                let reaches_end = end + partial_esc == self.pending.len();
                if reaches_end {
                    let trailing_esc = self.pending[end..].to_string();
                    if replace_start > 0 {
                        out.push_str(&self.take_prefix_for_emit(replace_start));
                    }
                    self.pending.clear();
                    self.pending_synthetic_lead = false;
                    self.in_image = true;
                    self.in_image_escape = trailing_esc;
                    out.push_str(placeholder);
                    return out;
                }
                if replace_start > 0 {
                    out.push_str(&self.take_prefix_for_emit(replace_start));
                    let remaining_end = end - replace_start;
                    self.pending.drain(..remaining_end);
                } else {
                    self.pending_synthetic_lead = false;
                    self.pending.drain(..end);
                }
                out.push_str(placeholder);
                search_from = 0;
            } else if end + partial_esc == self.pending.len() {
                if replace_start > 0 {
                    out.push_str(&self.take_prefix_for_emit(replace_start));
                }
                return out;
            } else {
                search_from = magic_start + magic.len();
            }
        }

        let hold = trailing_magic_prefix_len(&self.pending);
        let emit_len = self.pending.len() - hold;
        if emit_len > 0 {
            out.push_str(&self.take_prefix_for_emit(emit_len));
        }
        if self.pending.is_empty() {
            if out.ends_with('i') {
                self.prev_magic_lead = Some('i');
            } else if out.ends_with('/') {
                self.prev_magic_lead = Some('/');
            } else if out.ends_with('\\') {
                self.prev_magic_lead = Some('\\');
            }
        }
        out
    }

    pub fn flush(&mut self) -> String {
        self.in_image = false;
        self.prev_magic_lead = None;
        let mut out = std::mem::take(&mut self.in_image_escape);
        let len = self.pending.len();
        out.push_str(&self.take_prefix_for_emit(len));
        out
    }
}

/// Returns the length (`>= 2`) of the longest suffix of `s` that is a proper
/// prefix of any entry in [`IMAGE_BASE64_MAGICS`], or `0` if none.
fn trailing_magic_prefix_len(s: &str) -> usize {
    let mut best = 0usize;
    for &(magic, prefix, _) in IMAGE_BASE64_MAGICS {
        let max_len = (magic.len() - 1).min(s.len());
        for len in (2..=max_len).rev() {
            if s.is_char_boundary(s.len() - len) && s.ends_with(&magic[..len]) {
                let before = s.len() - len;
                let total = if before >= prefix.len()
                    && s.is_char_boundary(before - prefix.len())
                    && s[before - prefix.len()..before].eq_ignore_ascii_case(prefix)
                {
                    len + prefix.len()
                } else {
                    len
                };
                best = best.max(total);
                break;
            }
        }
    }
    best
}

pub struct Store {
    path: PathBuf,
    state_identity: DirectoryIdentity,
    conn: connection::StoreConnection,
    recovering_reminders: Vec<RecoveringReminder>,
}

impl Store {
    pub(crate) fn set_request_deferred(&self, id: &str, deferred: bool) {
        self.conn.set_request_deferred(id, deferred);
    }

    pub(crate) fn request_end_pending(&self, id: &str) {
        self.conn.request_end_pending(id, true);
    }

    fn with_full_sync<T, E: From<rusqlite::Error>>(&self, write: impl FnOnce() -> Result<T, E>) -> Result<T, E> {
        let synchronous: i64 = self.conn.pragma_query_value(None, "synchronous", |row| row.get(0))?;
        self.conn.pragma_update(None, "synchronous", "FULL")?;
        let result = write();
        self.conn.pragma_update(None, "synchronous", synchronous)?;
        result
    }

    #[cfg(feature = "test-support")]
    pub(crate) fn count_queries_for_test(&self) -> usize {
        use rusqlite::trace::TraceEventCodes;
        thread_local! {
            static SEEN: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
        }
        let count = |_: rusqlite::trace::TraceEvent<'_>| SEEN.set(SEEN.get() + 1);
        self.conn.trace_v2(TraceEventCodes::SQLITE_TRACE_PROFILE, Some(count));
        SEEN.take()
    }

    pub(crate) fn catalogs(&self) -> catalogs::Catalogs<'_> {
        catalogs::Catalogs(&self.conn)
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn has_lookups(&self) -> Result<bool, String> {
        schema::has_lookups(&self.conn).map_err(|e| format!("could not check the lookup indexes: {e}"))
    }

    /// Opens or creates the SQLite database at `path` in WAL mode with
    /// person-only (`0600`) permissions on the database and its sidecar files.
    /// Keeps pending access choices and unsent reminders for recovery.
    /// Other working turns become stopped or interrupted.
    pub fn open(path: &Path, now: i64) -> Result<Self, String> {
        let name = path.file_name().ok_or("Missing database file name.")?;
        let state = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let state = state
            .canonicalize()
            .map_err(|e| format!("could not resolve state directory {}: {e}", state.display()))?;
        let state_identity = DirectoryIdentity::at(&state)
            .map_err(|e| format!("could not read state directory {}: {e}", state.display()))?;
        let database = state.join(name);
        let path = database.as_path();
        let file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(false)
            .mode(0o600)
            .open(path)
            .map_err(|e| format!("could not create database {}: {e}", path.display()))?;
        sys::fchmod(&file, 0o600).map_err(|e| format!("could not set mode on {}: {e}", path.display()))?;
        drop(file);

        let conn = Connection::open(path).map_err(|e| format!("could not open database {}: {e}", path.display()))?;
        conn.set_prepared_statement_cache_capacity(CACHED_STATEMENTS);
        let conn = connection::StoreConnection::new(conn)?;
        schema::initialize(&conn, path, now)?;
        tighten_permissions(path)?;
        let recovering_reminders = conn
            .prepare(
                "SELECT r.thread_id,r.turn_number,h.request_id FROM unsent_reminders r
                 LEFT JOIN held_access h ON h.turn_id=r.turn ORDER BY r.turn",
            )
            .and_then(|mut query| {
                query
                    .query_map([], |row| {
                        Ok(RecoveringReminder {
                            thread: row.get(0)?,
                            turn: row.get::<_, i64>(1)? as u64,
                            request: row.get(2)?,
                        })
                    })?
                    .collect::<rusqlite::Result<Vec<_>>>()
            })
            .map_err(|e| format!("Could not identify the reminders to recover. {e}"))?;
        let store = Self {
            recovering_reminders,
            path: database,
            state_identity,
            conn,
        };
        store.retire_scheduled_sessions(None)?;
        Ok(store)
    }

    pub(crate) fn take_recovering_reminders(&mut self) -> Vec<RecoveringReminder> {
        std::mem::take(&mut self.recovering_reminders)
    }

    pub(crate) fn start_checkpoints(&mut self) -> Result<(), String> {
        self.conn.start_checkpoints(&self.path)
    }

    pub(crate) fn schedule_checkpoint(&mut self) {
        self.conn.schedule_checkpoint();
    }

    pub(crate) fn text_wait(&self) -> Option<std::time::Duration> {
        self.conn.text_wait()
    }

    pub(crate) fn save_due_text(&self) -> Option<String> {
        self.conn.save_due_text()
    }

    pub(crate) fn retrying_text(&self, thread: &str) -> bool {
        self.conn.retrying_text(thread)
    }

    pub(crate) fn save_text(&self, thread: Option<&str>) -> Result<(), String> {
        self.conn.save_text(thread)
    }

    pub fn close(self) -> Result<(), String> {
        self.save_text(None)?;
        let path = self.path;
        self.conn
            .close()
            .map_err(|e| format!("could not close database {}: {e}", path.display()))?;
        tighten_permissions(&path)?;
        Ok(())
    }

    /// Runs `write` in one transaction, which is rolled back when it fails.
    fn all_or_none<T>(&self, what: &str, write: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
        let all = self
            .conn
            .unchecked_transaction()
            .map_err(|e| format!("could not {what}: {e}"))?;
        let done = write()?;
        all.commit().map_err(|e| format!("could not {what}: {e}"))?;
        Ok(done)
    }

    fn touch_thread(&self, thread_id: &str, now: i64) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE threads SET updated_at = ?1 WHERE id = ?2",
                params![now, thread_id],
            )
            .map_err(|e| format!("could not touch thread timestamp: {e}"))?;
        Ok(())
    }

    pub(super) fn thread_session_scope(&self, thread_id: &str) -> Result<(String, Option<String>), String> {
        let row: Option<(String, Option<String>)> = self
            .conn
            .query_row(
                "SELECT COALESCE(session_instance, harness_instance), session_continuation_key \
                 FROM threads WHERE id = ?1",
                params![thread_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(|e| format!("could not read thread session scope: {e}"))?;
        row.ok_or_else(|| format!("there is no thread {thread_id}"))
    }

    pub(super) fn thread_instance_scope(&self, thread_id: &str) -> Result<String, String> {
        Ok(self.thread_session_scope(thread_id)?.0)
    }

    /// Whether the person has enabled free hosted Models when the harness offers them.
    /// Defaults to `false` until the person explicitly chooses them.
    pub fn free_hosted_models(&self) -> Result<bool, String> {
        let value: Option<String> = self
            .conn
            .query_row("SELECT value FROM meta WHERE key = 'free_hosted_models'", [], |r| {
                r.get(0)
            })
            .optional()
            .map_err(|e| format!("could not read free_hosted_models setting: {e}"))?;
        Ok(value.as_deref() == Some("true"))
    }

    /// Saves the person's choice for free hosted Models.
    pub fn set_free_hosted_models(&self, enabled: bool) -> Result<(), String> {
        let value = if enabled { "true" } else { "false" };
        self.conn
            .execute(
                "INSERT OR REPLACE INTO meta (key, value) VALUES ('free_hosted_models', ?1)",
                params![value],
            )
            .map_err(|e| format!("could not save free_hosted_models setting: {e}"))?;
        Ok(())
    }

    /// A saved starting choice, if the person made one.
    pub fn default_mode(&self) -> Result<Option<String>, String> {
        self.conn
            .query_row("SELECT value FROM meta WHERE key = 'default_mode'", [], |r| r.get(0))
            .optional()
            .map_err(|e| format!("could not read default_mode setting: {e}"))
    }

    /// Saves the mode new threads start in.
    pub fn set_default_mode(&self, mode: Option<&str>) -> Result<(), String> {
        let Some(mode) = mode else {
            return self
                .conn
                .execute("DELETE FROM meta WHERE key = 'default_mode'", [])
                .map(|_| ())
                .map_err(|e| format!("could not clear default_mode setting: {e}"));
        };
        self.conn
            .execute(
                "INSERT OR REPLACE INTO meta (key, value) VALUES ('default_mode', ?1)",
                params![mode],
            )
            .map_err(|e| format!("could not save default_mode setting: {e}"))?;
        Ok(())
    }

    /// Reads the last harness instance, Model, and effort picked by the person
    /// (persisted across Lever restarts).
    pub fn last_pick(&self) -> Result<LastPick, String> {
        let value: Option<String> = self
            .conn
            .query_row("SELECT value FROM meta WHERE key = 'last_pick'", [], |r| r.get(0))
            .optional()
            .map_err(|e| format!("could not read last_pick setting: {e}"))?;
        Ok(value
            .and_then(|raw| serde_json::from_str::<LastPick>(&raw).ok())
            .unwrap_or_default())
    }

    /// Saves the last harness instance, Model, and effort picked by the person.
    pub fn set_last_pick(&self, pick: &LastPick) -> Result<(), String> {
        let encoded = serde_json::to_string(pick).map_err(|e| format!("could not encode last_pick: {e}"))?;
        self.conn
            .execute(
                "INSERT OR REPLACE INTO meta (key, value) VALUES ('last_pick', ?1)",
                params![encoded],
            )
            .map_err(|e| format!("could not save last_pick setting: {e}"))?;
        Ok(())
    }

    pub(crate) fn pending_provider_removals(&self) -> rusqlite::Result<Vec<String>> {
        self.conn
            .prepare("SELECT value FROM meta WHERE key GLOB 'remove_provider_key:*'")?
            .query_map([], |row| row.get(0))?
            .collect()
    }

    pub(crate) fn mark_provider_removal(&self, id: &str, pending: bool) -> rusqlite::Result<()> {
        let key = format!("remove_provider_key:{id}");
        if pending {
            self.conn.execute(
                "INSERT OR REPLACE INTO meta (key, value) VALUES (?1, ?2)",
                params![key, id],
            )?;
        } else {
            self.conn.execute("DELETE FROM meta WHERE key = ?1", [key])?;
        }
        Ok(())
    }

    /// Whether Lever has observed Models offered for `instance_id` while free
    /// hosted Models were off.
    pub fn instance_provider_models_seen(&self, instance_id: &str) -> Result<bool, String> {
        let key = format!("provider_models_seen:{instance_id}");
        let value: Option<String> = self
            .conn
            .query_row("SELECT value FROM meta WHERE key = ?1", params![key], |r| r.get(0))
            .optional()
            .map_err(|e| format!("could not read provider_models_seen setting: {e}"))?;
        Ok(value.as_deref() == Some("true"))
    }

    /// Saves whether Lever has observed Models offered for `instance_id` while
    /// free hosted Models were off.
    pub fn set_instance_provider_models_seen(&self, instance_id: &str, seen: bool) -> Result<(), String> {
        let key = format!("provider_models_seen:{instance_id}");
        let value = if seen { "true" } else { "false" };
        self.conn
            .execute(
                "INSERT OR REPLACE INTO meta (key, value) VALUES (?1, ?2)",
                params![key, value],
            )
            .map_err(|e| format!("could not save provider_models_seen setting: {e}"))?;
        Ok(())
    }
}

fn tighten_permissions(db_path: &Path) -> Result<(), String> {
    let mut paths = vec![db_path.to_path_buf()];
    for suffix in ["-wal", "-shm"] {
        let mut s = db_path.as_os_str().to_os_string();
        s.push(suffix);
        paths.push(PathBuf::from(s));
    }
    for p in paths {
        if p.exists() {
            sys::chmod(&p, 0o600).map_err(|e| format!("could not set mode on {}: {e}", p.display()))?;
        }
    }
    Ok(())
}
