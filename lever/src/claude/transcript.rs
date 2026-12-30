use super::format::redact_claude_text;
use crate::discovery::{meta_indicates_subagent, parse_rfc3339_unix};
use crate::fulcrum::{strip_share_fences, visible_share_blocks};
use crate::harness::ExternalSession;
use crowbar_fs::{open_dir_beneath_nofollow, open_regular_beneath_nofollow};
use rustix::fs::{Dir, FileType};
use serde_json::Value;
use std::ffi::OsStr;
use std::fs::{File, Metadata};
use std::io::{BufRead, BufReader, Read};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

pub(super) const MAX_TRANSCRIPT: u64 = 64 * 1024 * 1024;
pub(super) const MAX_LINE: u64 = 8 * 1024 * 1024;

pub(super) fn entries(root: &Path, dir: &Path) -> std::io::Result<Dir> {
    Ok(Dir::new(open_dir_beneath_nofollow(root, dir)?)?)
}

pub(super) fn projects(root: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut dirs = Vec::new();
    for entry in entries(root, Path::new(""))?.flatten() {
        let name = entry.file_name().to_bytes();
        if matches!(name, b"." | b"..") {
            continue;
        }
        let path = Path::new(OsStr::from_bytes(name));
        if entry.file_type() == FileType::Directory
            || (entry.file_type() == FileType::Unknown && open_dir_beneath_nofollow(root, path).is_ok())
        {
            dirs.push(path.to_owned());
        }
    }
    dirs.sort_unstable();
    Ok(dirs)
}

pub(super) struct Transcript {
    file: File,
    pub(super) metadata: Metadata,
}

impl Transcript {
    pub(super) fn open(root: &Path, relative: &Path, limit: u64) -> Result<Self, ()> {
        let (file, metadata) = open_regular_beneath_nofollow(root, relative, Some(limit)).map_err(|_| ())?;
        Ok(Self { file, metadata })
    }

    pub(super) fn rows(self, mut visit: impl FnMut(Value) -> Result<(), ()>) -> Result<(), ()> {
        let mut left = self.metadata.len();
        let mut input = BufReader::new(self.file.take(left));
        let mut line = Vec::new();
        while left > 0 {
            line.clear();
            let read = (&mut input)
                .take(MAX_LINE + 1)
                .read_until(b'\n', &mut line)
                .map_err(|_| ())? as u64;
            if read == 0 || read > MAX_LINE {
                return Err(());
            }
            left -= read;
            if line.iter().all(u8::is_ascii_whitespace) {
                continue;
            }
            let entry: Value = serde_json::from_slice(&line).map_err(|_| ())?;
            if !entry.is_object() {
                return Err(());
            }
            visit(entry)?;
        }
        Ok(())
    }

    pub(super) fn main_session(
        self,
        id: &str,
        mut visit: impl FnMut(&Value, Option<&str>),
    ) -> Result<Option<ExternalSession>, ()> {
        let modified = self
            .metadata
            .modified()
            .ok()
            .and_then(|v| v.duration_since(UNIX_EPOCH).ok());
        let mut summary = Summary::default();
        let mut pending: Option<(Value, String)> = None;
        self.rows(|row| {
            if row["entrypoint"] == "crowbar-lever" {
                summary.lever = true;
            }
            if row["sessionId"].as_str().is_some_and(|sid| sid != id) {
                return Err(());
            }
            match row["type"].as_str() {
                Some("custom-title") => summary.custom = title(&row["customTitle"], id),
                Some("ai-title") => summary.generated = title(&row["aiTitle"], id),
                Some("summary") => summary.summary = title(&row["summary"], id),
                Some("relocated") if row["sessionId"] == id && main_message(&row) => {
                    let next = folder(&row["relocatedCwd"])?;
                    if let Some(previous) = summary.cwd.replace(next) {
                        summary.relocated_from.push(previous);
                    }
                }
                Some("user" | "assistant") if main_message(&row) => {
                    if row["sessionId"] != id {
                        return Err(());
                    }
                    if let Some(stamp) = row["timestamp"].as_str().and_then(parse_rfc3339_unix) {
                        summary.created.get_or_insert(stamp);
                        summary.updated = Some(stamp);
                    }
                    if row["type"] == "assistant" {
                        if let Some((command, text)) = pending.take() {
                            summary.prompt(&command, &text, id)?;
                            visit(&command, Some(&text));
                        }
                        visit(&row, None);
                    } else {
                        pending = None;
                        match user_prompt(&row) {
                            Some(Prompt::Command(text)) => pending = Some((row, text)),
                            Some(Prompt::Message(text)) => {
                                summary.prompt(&row, &text, id)?;
                                visit(&row, Some(&text));
                            }
                            None => visit(&row, None),
                        }
                    }
                }
                _ => {}
            }
            Ok(())
        })?;
        let (Some(first), Some(cwd)) = (summary.first, summary.cwd) else {
            return Ok(None);
        };
        if summary.lever {
            return Ok(None);
        }
        let updated = summary.updated.or_else(|| modified.map(|d| d.as_secs() as i64));
        Ok(Some(ExternalSession {
            continuation_key: None,
            harness_session_id: id.to_owned(),
            cwd,
            relocated_from: summary.relocated_from,
            title: Some(
                summary
                    .custom
                    .or(summary.generated)
                    .or(summary.summary)
                    .unwrap_or(first),
            ),
            created: summary.created.or(updated),
            updated,
            stamp: modified.map(|d| d.as_nanos().to_string()),
            is_subagent: false,
        }))
    }
}

#[derive(Default)]
struct Summary {
    cwd: Option<String>,
    relocated_from: Vec<String>,
    first: Option<String>,
    custom: Option<String>,
    generated: Option<String>,
    summary: Option<String>,
    created: Option<i64>,
    updated: Option<i64>,
    lever: bool,
}

impl Summary {
    fn prompt(&mut self, row: &Value, text: &str, id: &str) -> Result<(), ()> {
        if self.cwd.is_none() {
            self.cwd = Some(folder(&row["cwd"])?);
        }
        self.first.get_or_insert_with(|| short_title(text, id));
        Ok(())
    }
}

fn folder(value: &Value) -> Result<String, ()> {
    value
        .as_str()
        .filter(|cwd| Path::new(cwd).is_absolute() && !cwd.contains('\0'))
        .map(str::to_owned)
        .ok_or(())
}

fn title(value: &Value, id: &str) -> Option<String> {
    let text = strip_share_fences(value.as_str()?);
    (!text.trim().is_empty()).then(|| short_title(&text, id))
}

fn short_title(text: &str, id: &str) -> String {
    let line = text.trim().lines().next().unwrap_or_default();
    redact_claude_text(line, vec![id]).chars().take(100).collect()
}

fn main_message(row: &Value) -> bool {
    row["isSidechain"] != true
        && row["isMeta"] != true
        && row["isCompactSummary"] != true
        && row["agentId"].is_null()
        && row["teamName"].is_null()
        && row["parentToolUseId"].is_null()
        && row["parent_tool_use_id"].is_null()
        && !meta_indicates_subagent(row.as_object())
}

enum Prompt {
    Message(String),
    Command(String),
}

fn user_prompt(row: &Value) -> Option<Prompt> {
    let content = &row["message"]["content"];
    let text = if let Some(text) = content.as_str() {
        text.to_owned()
    } else {
        let blocks = content.as_array()?;
        if blocks.iter().any(|block| block["type"] == "tool_result") {
            return None;
        }
        let parts = blocks.iter().filter_map(|block| match block["type"].as_str()? {
            "text" => block["text"].as_str(),
            "image" => Some("[Image]"),
            "document" => Some("[Document]"),
            _ => None,
        });
        visible_share_blocks(parts)
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join("\n")
    };
    let text = strip_share_fences(&text);
    let first = text.trim_start();
    if first.starts_with("<command-name>") || first.starts_with("<command-message>") {
        let field = |start, end| Some(first.split_once(start)?.1.split_once(end)?.0.trim());
        let name = field("<command-name>", "</command-name>")?.trim_start_matches('/');
        if name.is_empty() || name.contains(char::is_whitespace) || name.contains(['<', '>']) {
            return None;
        }
        let args = field("<command-args>", "</command-args>").unwrap_or_default();
        return Some(Prompt::Command(if args.is_empty() {
            format!("/{name}")
        } else {
            format!("/{name} {args}")
        }));
    }
    if first.is_empty()
        || [
            "<local-command-",
            "<session-start-hook>",
            "<task-notification>",
            "[Request interrupted by user",
        ]
        .iter()
        .any(|prefix| first.starts_with(prefix))
    {
        return None;
    }
    Some(Prompt::Message(text))
}
