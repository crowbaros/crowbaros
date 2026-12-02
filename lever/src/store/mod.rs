//! Lever's SQLite state store (`lever.sqlite`), kept in the person's home and
//! readable by the person alone.
//!
//! Keeps every thread, its turns, its acts, its requests, its subagents, its
//! steers/queued messages, and its notes in one harness-agnostic form.
//! Organized internally by aggregate while keeping [`Store`] concrete against
//! real SQLite.

mod records;
mod schema;
mod subagents;
mod threads;
mod turns;

#[cfg(test)]
mod tests;

pub use records::*;

use crate::harness::STARTING_MODE;
use crate::sys;
use rusqlite::{Connection, OptionalExtension, params};
use std::borrow::Cow;
use std::fs::OpenOptions;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

/// Minimum base64 characters starting with the PNG signature `iVBORw0KGgo`
/// treated as an encoded PNG payload (the smallest valid 1x1 PNG is 67 bytes
/// = 92 base64 chars; 48 chars catches even partial PNG payloads without
/// false-positiving on short mentions of the magic string).
const MIN_BASE64_PNG_RUN: usize = 48;
const PNG_BASE64_MAGIC: &str = "iVBORw0KGgo";

fn is_base64_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'=' | b'-' | b'_')
}

/// Returns whether `text` contains a base64-encoded PNG image payload.
pub fn contains_base64_png_payload(text: &str) -> bool {
    let mut offset = 0;
    while let Some(rel) = text[offset..].find(PNG_BASE64_MAGIC) {
        let start = offset + rel;
        let mut count = 0usize;
        for &b in &text.as_bytes()[start..] {
            if is_base64_char(b) {
                count += 1;
                if count >= MIN_BASE64_PNG_RUN {
                    return true;
                }
            } else if matches!(b, b'\r' | b'\n') {
                continue;
            } else {
                break;
            }
        }
        offset = start + PNG_BASE64_MAGIC.len();
    }
    false
}

/// Redacts an act detail at the SQLite persistence boundary if it contains a
/// raw base64 PNG image payload (ADR 0044: SQLite never stores image payloads).
pub(super) fn sanitize_act_detail_for_storage(detail: Option<&str>) -> Option<String> {
    detail.filter(|d| !contains_base64_png_payload(d)).map(str::to_string)
}

/// Replaces any embedded base64 PNG payloads (including `data:image/png;base64,`
/// URIs) with a short placeholder before storing imported history text.
pub fn strip_base64_png_payloads(text: &str) -> Cow<'_, str> {
    if !contains_base64_png_payload(text) {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0usize;
    let bytes = text.as_bytes();
    while let Some(rel) = text[cursor..].find(PNG_BASE64_MAGIC) {
        let magic_start = cursor + rel;
        let mut end = magic_start;
        let mut b64_count = 0usize;
        while end < bytes.len() {
            let b = bytes[end];
            if is_base64_char(b) {
                b64_count += 1;
                end += 1;
            } else if matches!(b, b'\r' | b'\n') {
                end += 1;
            } else {
                break;
            }
        }
        if b64_count >= MIN_BASE64_PNG_RUN {
            // Also strip an immediately preceding `data:image/png;base64,` prefix if present.
            let prefix = "data:image/png;base64,";
            let replace_start = if text[cursor..magic_start].to_ascii_lowercase().ends_with(prefix) {
                magic_start - prefix.len()
            } else {
                magic_start
            };
            out.push_str(&text[cursor..replace_start]);
            out.push_str("[PNG image omitted]");
            cursor = end;
        } else {
            let next = magic_start + PNG_BASE64_MAGIC.len();
            out.push_str(&text[cursor..next]);
            cursor = next;
        }
    }
    out.push_str(&text[cursor..]);
    Cow::Owned(out)
}

pub struct Store {
    pub(super) path: PathBuf,
    pub(super) conn: Connection,
}

impl Store {
    /// Opens or creates the SQLite database at `path` in WAL mode with
    /// person-only (`0600`) permissions on the database and its sidecar files.
    /// Any turn left in `working` state by a prior Lever process is marked
    /// `interrupted`.
    pub fn open(path: &Path, now: i64) -> Result<Self, String> {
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
        schema::initialize(&conn, path, now)?;
        tighten_permissions(path)?;
        Ok(Self {
            path: path.to_path_buf(),
            conn,
        })
    }

    pub fn close(self) -> Result<(), String> {
        let path = self.path;
        self.conn
            .close()
            .map_err(|(_, e)| format!("could not close database {}: {e}", path.display()))?;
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

    /// Whether Lever has observed Models offered while free hosted Models were
    /// off (for example, after the person signed in to a provider).
    pub fn provider_models_seen(&self) -> Result<bool, String> {
        let value: Option<String> = self
            .conn
            .query_row("SELECT value FROM meta WHERE key = 'provider_models_seen'", [], |r| {
                r.get(0)
            })
            .optional()
            .map_err(|e| format!("could not read provider_models_seen setting: {e}"))?;
        Ok(value.as_deref() == Some("true"))
    }

    /// Saves whether Lever has observed Models offered while free hosted Models
    /// were off.
    pub fn set_provider_models_seen(&self, seen: bool) -> Result<(), String> {
        let value = if seen { "true" } else { "false" };
        self.conn
            .execute(
                "INSERT OR REPLACE INTO meta (key, value) VALUES ('provider_models_seen', ?1)",
                params![value],
            )
            .map_err(|e| format!("could not save provider_models_seen setting: {e}"))?;
        Ok(())
    }

    /// The mode new threads start in: `ask-first` until the person chooses
    /// another.
    pub fn default_mode(&self) -> Result<String, String> {
        let value: Option<String> = self
            .conn
            .query_row("SELECT value FROM meta WHERE key = 'default_mode'", [], |r| r.get(0))
            .optional()
            .map_err(|e| format!("could not read default_mode setting: {e}"))?;
        Ok(value.unwrap_or_else(|| STARTING_MODE.to_string()))
    }

    /// Saves the mode new threads start in.
    pub fn set_default_mode(&self, mode: &str) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT OR REPLACE INTO meta (key, value) VALUES ('default_mode', ?1)",
                params![mode],
            )
            .map_err(|e| format!("could not save default_mode setting: {e}"))?;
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
