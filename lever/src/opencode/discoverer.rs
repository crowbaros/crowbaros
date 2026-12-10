//! OpenCode session discovery, SQLite watch specs, and background session export classification.

use super::jsonc::parse_jsonc;
use crate::discovery::{Classified, KnownSessions, Listing, SessionDiscoverer, spec_has_data, watch_specs_from_paths};
use crate::harness::{ExternalSession, HarnessConfig};
use crate::sys;
use crowbar_fs::dir_watcher::Target;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// The person's name for a provider OpenCode has Models from, which it gives
/// only an ID: the provider's own spelling for those known here, and the ID
/// as it is for any other.
pub(crate) fn provider_name(id: &str) -> String {
    const NAMES: [(&str, &str); 12] = [
        ("opencode", "OpenCode"),
        ("anthropic", "Anthropic"),
        ("openai", "OpenAI"),
        ("google", "Google"),
        ("github-copilot", "GitHub Copilot"),
        ("openrouter", "OpenRouter"),
        ("amazon-bedrock", "Amazon Bedrock"),
        ("azure", "Azure"),
        ("xai", "xAI"),
        ("ollama", "Ollama"),
        ("lmstudio", "LM Studio"),
        ("mistral", "Mistral"),
    ];
    NAMES
        .iter()
        .find(|(known, _)| *known == id)
        .map_or_else(|| id.to_string(), |(_, name)| (*name).to_string())
}

fn data_dir_from<F>(mut lookup: F) -> Option<PathBuf>
where
    F: FnMut(&str) -> Option<String>,
{
    lookup("XDG_DATA_HOME")
        .filter(|v| !v.is_empty())
        .map(|x| PathBuf::from(x).join("opencode"))
        .or_else(|| {
            lookup("HOME")
                .filter(|v| !v.is_empty())
                .map(|h| PathBuf::from(h).join(".local/share/opencode"))
        })
}

/// OpenCode's data directory (`$XDG_DATA_HOME/opencode`, or
/// `$HOME/.local/share/opencode`), respecting `env` overrides over Lever's own.
pub(crate) fn data_dir(env: &[(String, String)]) -> Option<PathBuf> {
    data_dir_from(|key| env_var(env, key))
}

/// A variable as a harness of the instance has it: the last its
/// environment names, or else Lever's own.
pub(super) fn configured_var(env: &[(String, String)], key: &str) -> Option<String> {
    env.iter()
        .rev()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.clone())
        .or_else(|| std::env::var(key).ok())
}

/// A variable from the harness's environment, over Lever's own, when it is
/// not empty.
pub(super) fn env_var(env: &[(String, String)], key: &str) -> Option<String> {
    configured_var(env, key).filter(|v| !v.is_empty())
}

/// Resolves OpenCode's database path from a variable lookup without lexical
/// collapsing so callers can either normalize lexically or canonicalize
/// symlinks first. Returns `None` for `:memory:` or when no data directory can
/// be determined.
pub(super) fn database_path_from<F>(mut lookup: F) -> Option<PathBuf>
where
    F: FnMut(&str) -> Option<String>,
{
    let name = lookup("OPENCODE_DB")
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "opencode.db".to_string());
    if name == ":memory:" {
        return None;
    }
    let path = PathBuf::from(&name);
    let path = if path.is_absolute() {
        path
    } else {
        data_dir_from(&mut lookup)?.join(path)
    };
    Some(path)
}

/// OpenCode's database, as a release build of OpenCode finds it:
/// `OPENCODE_DB` when set, or `opencode.db`, taken from its data directory
/// unless absolute. `None` for one kept in memory, which has no file to
/// watch.
pub(crate) fn database_path(env: &[(String, String)]) -> Option<PathBuf> {
    database_path_from(|key| env_var(env, key)).map(|path| sys::normalize_lexical(&path))
}

/// Where a database that is a link leads, even when the file it leads to is
/// not there yet: SQLite makes it there, and its sidecars beside it. Each
/// link on the way is followed from the folder it is really in, as the
/// system follows it.
fn link_target(db: &Path) -> Option<PathBuf> {
    if let Ok(target) = std::fs::canonicalize(db) {
        return Some(target);
    }
    const MAX_LINKS: usize = 40;
    let mut current = db.to_path_buf();
    for _ in 0..MAX_LINKS {
        let Ok(link) = std::fs::read_link(&current) else {
            break;
        };
        let joined = if link.is_absolute() {
            link
        } else {
            let dir = current.parent()?;
            std::fs::canonicalize(dir)
                .unwrap_or_else(|_| dir.to_path_buf())
                .join(link)
        };
        current = match (
            joined.parent().and_then(|dir| std::fs::canonicalize(dir).ok()),
            joined.file_name(),
        ) {
            (Some(dir), Some(name)) => dir.join(name),
            _ => sys::normalize_lexical(&joined),
        };
    }
    (current != db).then_some(current)
}

/// Watches a SQLite database and the files beside it its writes change.
fn database_watch(db: &Path) -> Option<Target> {
    let (dir, name) = (db.parent()?, db.file_name()?.to_str()?);
    let mut filenames = vec![name.to_string()];
    filenames.extend(SQLITE_SIDECARS.iter().map(|side| format!("{name}{side}")));
    Some(Target {
        dir: dir.to_path_buf(),
        filenames,
    })
}

/// Builds a sanitized environment for one-shot OpenCode discovery/export
/// commands: never enables free hosted Models, never contacts
/// `models.opencode.ai`, disables self-update, strips `CROWBAR_THREAD_ID`, and
/// removes `PWD` so `.current_dir(...)` is honored.
pub(crate) fn build_discovery_env(config: &HarnessConfig) -> (Vec<(String, String)>, Vec<&'static str>) {
    let existing_config = configured_var(&config.env, "OPENCODE_CONFIG_CONTENT");
    let mut env_set: Vec<(String, String)> = config
        .env
        .iter()
        .filter(|(k, _)| {
            k != "OPENCODE_CONFIG_CONTENT"
                && k != "OPENCODE_DISABLE_FREE_MODELS"
                && k != "OPENCODE_DISABLE_MODELS_FETCH"
                && k != "PWD"
                && k != crate::actions::ENV_THREAD_ID
        })
        .cloned()
        .collect();
    let mut cfg_map = existing_config
        .as_deref()
        .and_then(parse_jsonc)
        .and_then(|val| val.as_object().cloned())
        .unwrap_or_default();
    cfg_map.insert("update".to_string(), json!("disable"));
    env_set.push((
        "OPENCODE_CONFIG_CONTENT".to_string(),
        Value::Object(cfg_map).to_string(),
    ));
    env_set.push(("OPENCODE_DISABLE_FREE_MODELS".to_string(), "1".to_string()));
    env_set.push(("OPENCODE_DISABLE_MODELS_FETCH".to_string(), "1".to_string()));
    (env_set, vec!["PWD", crate::actions::ENV_THREAD_ID])
}

/// Computes the watch specs for OpenCode's database and configured extra watch paths.
pub(crate) fn watch_specs_for(config: &HarnessConfig) -> Vec<Target> {
    let mut watch_specs = watch_specs_from_paths(&config.watch_paths);
    if let Some(db) = database_path(&config.env) {
        watch_specs.extend(database_watch(&db));
        // Also watch the resolved symlink target because SQLite creates sidecars alongside it.
        if let Some(target) = link_target(&db)
            && target != db
        {
            watch_specs.extend(database_watch(&target));
        }
    }
    watch_specs
}

/// OpenCode's [`SessionDiscoverer`]: watches OpenCode's own database
/// ([`database_path`] and its WAL/journal sidecars), lists sessions across all
/// folders via short-lived ACP `session/list`, and classifies each brand-new
/// unseen session with OpenCode's own `opencode session export` so subagents
/// and empty sessions are never listed as threads. OpenCode is never kept
/// running for this.
///
/// A session becomes a thread only on positive evidence that it is a
/// top-level session with a message: its export has messages and no parent. A
/// session whose export fails is left for a later pass, tried again after a
/// wait that grows each time, and only an export that names a parent marks it
/// a subagent for good.
pub(crate) struct OpenCodeSessionDiscoverer {
    config: HarnessConfig,
    lister: Box<dyn SessionDiscoverer>,
    watch_specs: Vec<Target>,
    cli_timeout: Duration,
    /// Sessions whose export failed.
    failures: Mutex<HashMap<String, Failures>>,
}

/// The files beside an SQLite database that its writes also change.
const SQLITE_SIDECARS: [&str; 3] = ["-wal", "-journal", "-shm"];
/// How long one `opencode session` command may run before it is ended.
const CLI_TIMEOUT: Duration = Duration::from_secs(15);
/// How long a pass starts exports for; what is left goes to the next pass.
const CLASSIFY_BUDGET: Duration = Duration::from_secs(2);
/// The least time left of a pass's budget that a later export starts with.
const EXPORT_FLOOR: Duration = Duration::from_millis(500);
/// How long a session whose export failed waits before it is tried again,
/// doubling each time it fails, up to [`EXPORT_RETRY_MAX`].
const EXPORT_RETRY: Duration = Duration::from_secs(5);
const EXPORT_RETRY_MAX: Duration = Duration::from_secs(300);
/// The most a `session export` may print.
const CLI_MAX_STDOUT: usize = 64 * 1024 * 1024;

impl OpenCodeSessionDiscoverer {
    pub(crate) fn new(config: HarnessConfig, watch_specs: Vec<Target>, lister: Box<dyn SessionDiscoverer>) -> Self {
        Self::with_cli_timeout(config, watch_specs, lister, CLI_TIMEOUT)
    }

    pub(super) fn with_cli_timeout(
        config: HarnessConfig,
        watch_specs: Vec<Target>,
        lister: Box<dyn SessionDiscoverer>,
        cli_timeout: Duration,
    ) -> Self {
        Self {
            config,
            lister,
            watch_specs,
            cli_timeout,
            failures: Mutex::new(HashMap::new()),
        }
    }

    /// Runs `opencode session <args>`, bounded in time and output.
    fn run_cli(&self, args: &[&str], timeout: Duration) -> Ran {
        let (env_set, env_remove) = build_discovery_env(&self.config);
        let mut cmd = Command::new(&self.config.program);
        cmd.arg("session").args(args).env_remove("PWD");
        for key in &env_remove {
            cmd.env_remove(key);
        }
        for (key, value) in &env_set {
            cmd.env(key, value);
        }
        match sys::run_bounded(cmd, timeout, CLI_MAX_STDOUT) {
            Ok(out) if out.success => Ran::Printed(String::from_utf8_lossy(&out.stdout).into_owned()),
            Err(err) if err == sys::TIMED_OUT => Ran::TimedOut,
            _ => Ran::Failed,
        }
    }

    fn run_cli_export(&self, session_id: &str, timeout: Duration) -> Result<ExportSummary, Ran> {
        match self.run_cli(&["export", "--standalone", session_id], timeout) {
            Ran::Printed(out) => parse_cli_session_export(&out).ok_or(Ran::Failed),
            other => Err(other),
        }
    }

    pub(super) fn failures(&self) -> std::sync::MutexGuard<'_, HashMap<String, Failures>> {
        self.failures.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// When a session whose export failed lately may be tried again, while
    /// it may not yet. One the harness has changed since may be at once.
    fn backing_off(&self, session: &ExternalSession) -> Option<Instant> {
        self.failures()
            .get(&session.harness_session_id)
            .filter(|failed| failed.stamp == session.stamp)
            .map(|failed| failed.retry)
            .filter(|retry| Instant::now() < *retry)
    }

    /// A session's export failed: it waits longer each time before the
    /// next. Returns when it may be tried again.
    fn failed(&self, session: &ExternalSession) -> Instant {
        let mut failures = self.failures();
        let failed = failures.entry(session.harness_session_id.clone()).or_insert(Failures {
            count: 0,
            retry: Instant::now(),
            stamp: None,
        });
        if failed.stamp != session.stamp {
            failed.count = 0;
        }
        failed.count = failed.count.saturating_add(1);
        let wait = EXPORT_RETRY
            .saturating_mul(1 << failed.count.clamp(1, 8).saturating_sub(1))
            .min(EXPORT_RETRY_MAX);
        failed.retry = Instant::now() + wait;
        failed.stamp.clone_from(&session.stamp);
        failed.retry
    }
}

impl SessionDiscoverer for OpenCodeSessionDiscoverer {
    fn watch_specs(&self) -> Vec<Target> {
        self.watch_specs.clone()
    }

    fn has_store_data(&self) -> bool {
        self.watch_specs.iter().any(spec_has_data)
    }

    fn list_sessions(&self) -> Result<Listing, String> {
        self.lister.list_sessions()
    }

    fn needs_classification(&self) -> bool {
        true
    }

    fn classify_sessions(&self, sessions: Vec<ExternalSession>, known: &KnownSessions) -> Classified {
        let started = Instant::now();
        let mut found = Classified::default();
        let (mut unseen, seen): (Vec<_>, Vec<_>) = sessions.into_iter().partition(|s| known.unseen(s));
        found.sessions = seen.into_iter().filter(|s| !known.is_quiet(s)).collect();
        // Sort newest first so recent sessions are not delayed behind older unclassified ones.
        unseen.sort_by(|a, b| b.updated.cmp(&a.updated).then_with(|| b.stamp.cmp(&a.stamp)));
        for mut session in unseen {
            let sid = session.harness_session_id.clone();
            if let Some(retry) = self.backing_off(&session) {
                found.retry_at = Some(found.retry_at.map_or(retry, |at| at.min(retry)));
                continue;
            }
            let left = CLASSIFY_BUDGET.saturating_sub(started.elapsed());
            if found.changed_after && left < EXPORT_FLOOR {
                found.more = true;
                break;
            }
            // Give the first export full cli_timeout so subsequent slow ones only consume remaining pass budget.
            let first = !found.changed_after;
            let timeout = if first {
                self.cli_timeout
            } else {
                left.min(self.cli_timeout)
            };
            found.changed_after = true;
            // Export is required to distinguish empty/renamed/child sessions from real user threads.
            let summary = match self.run_cli_export(&sid, timeout) {
                Ok(summary) => summary,
                Err(Ran::TimedOut) if !first => {
                    found.more = true;
                    break;
                }
                Err(_) => {
                    let retry = self.failed(&session);
                    found.retry_at = Some(found.retry_at.map_or(retry, |at| at.min(retry)));
                    continue;
                }
            };
            self.failures().remove(&sid);
            if summary.has_parent {
                session.is_subagent = true;
                found.sessions.push(session);
            } else if summary.archived || !summary.has_messages {
                if let Some(stamp) = session.stamp.clone() {
                    found.quiet.push((sid, stamp));
                }
            } else {
                session.created = summary.created_secs.or(session.created);
                if session.title.is_none() {
                    session.title = summary.title;
                }
                found.sessions.push(session);
            }
        }
        found
    }
}

/// How a `session` command ran.
#[derive(Debug, PartialEq, Eq)]
enum Ran {
    Printed(String),
    TimedOut,
    Failed,
}

/// A session whose export failed: how often in a row, when it may be tried
/// again, and its stamp then.
#[derive(Debug)]
pub(super) struct Failures {
    pub(super) count: u32,
    pub(super) retry: Instant,
    stamp: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct ExportSummary {
    pub(super) has_parent: bool,
    pub(super) has_messages: bool,
    pub(super) archived: bool,
    pub(super) title: Option<String>,
    pub(super) created_secs: Option<i64>,
}

pub(super) fn parse_cli_session_export(stdout: &str) -> Option<ExportSummary> {
    let val: Value = serde_json::from_str(stdout.trim()).ok()?;
    let info = val.get("info")?;
    let has_parent = ["parentID", "parentId", "parent_id"].iter().any(|k| {
        info.get(*k)
            .and_then(Value::as_str)
            .is_some_and(|s| !s.trim().is_empty())
    });
    let has_messages = val
        .get("messages")
        .and_then(Value::as_array)
        .is_some_and(|m| !m.is_empty());
    let archived = info
        .get("time")
        .and_then(|t| t.get("archived"))
        .is_some_and(|a| !a.is_null());
    let title = info
        .get("title")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(str::to_string);
    let created_secs = info
        .get("time")
        .and_then(|t| t.get("created"))
        .and_then(Value::as_i64)
        .filter(|ms| *ms > 0)
        .map(|ms| ms / 1000);
    Some(ExportSummary {
        has_parent,
        has_messages,
        archived,
        title,
        created_secs,
    })
}
