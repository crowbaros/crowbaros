//! OpenCode session discovery, SQLite watch specs, and background session export classification.

use super::environment::{configured_var, env_var};
use super::jsonc::parse_jsonc;
use crate::discovery::{
    Classified, DiscoveryWaits, KnownSessions, Listing, SessionDiscoverer, StoreWrites, Verification, spec_has_data,
    watch_specs_from_paths,
};
use crate::harness::{ExternalSession, HarnessConfig};
use crate::sys;
use crate::watcher::StoreWatcher;
use crowbar_fs::dir_watcher::Target;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};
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
pub(crate) fn build_discovery_env(config: &HarnessConfig) -> crate::acp::SpawnEnvResult {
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
    let content = super::permissions::config_for_spawn(Value::Object(cfg_map), &mut env_set, &[])?;
    env_set.push(("OPENCODE_CONFIG_CONTENT".to_string(), content));
    env_set.push(("OPENCODE_DISABLE_FREE_MODELS".to_string(), "1".to_string()));
    env_set.push(("OPENCODE_DISABLE_MODELS_FETCH".to_string(), "1".to_string()));
    Ok((env_set, vec!["PWD", crate::actions::ENV_THREAD_ID]))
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
    config: Arc<HarnessConfig>,
    lister: Box<dyn SessionDiscoverer>,
    pub(super) cli_timeout: Duration,
    pub(super) foreground_wait: Duration,
    pub(super) classify_budget: Duration,
    pub(super) export_retry: Duration,
    work: Mutex<ExportWork>,
    /// Sessions whose export failed.
    failures: Mutex<HashMap<String, Failures>>,
}

/// The files beside an SQLite database that its writes also change.
const SQLITE_SIDECARS: [&str; 3] = ["-wal", "-journal", "-shm"];
/// How long a pass starts exports for; what is left goes to the next pass.
const CLASSIFY_BUDGET: Duration = Duration::from_secs(2);
/// The least time left of a pass's budget that a later export starts with.
const EXPORT_FLOOR: Duration = Duration::from_millis(500);
/// The longest a session whose export failed waits before it is tried again.
/// The wait doubles each time it fails.
const EXPORT_RETRY_MAX: Duration = Duration::from_secs(300);
/// The most a `session export` may print.
const CLI_MAX_STDOUT: usize = 64 * 1024 * 1024;

impl OpenCodeSessionDiscoverer {
    pub(crate) fn new(config: HarnessConfig, lister: Box<dyn SessionDiscoverer>) -> Self {
        Self::with_cli_timeout(config, lister, DiscoveryWaits::DEFAULT.export_timeout)
    }

    pub(super) fn with_cli_timeout(
        config: HarnessConfig,
        lister: Box<dyn SessionDiscoverer>,
        cli_timeout: Duration,
    ) -> Self {
        Self {
            config: Arc::new(config),
            lister,
            cli_timeout,
            foreground_wait: DiscoveryWaits::DEFAULT.export_foreground,
            classify_budget: CLASSIFY_BUDGET,
            export_retry: DiscoveryWaits::DEFAULT.export_retry,
            work: Mutex::default(),
            failures: Mutex::new(HashMap::new()),
        }
    }

    fn run_cli_export(config: &HarnessConfig, session_id: &str, timeout: Duration) -> Export {
        let (env_set, env_remove) = build_discovery_env(config).map_err(|_| ExportError::Failed)?;
        let mut cmd = config.command(&[], &env_set, &env_remove);
        cmd.args(["session", "export", "--standalone", session_id]);
        match sys::bounded_output(cmd, timeout, CLI_MAX_STDOUT) {
            Ok(out) if out.success => {
                parse_cli_session_export(&String::from_utf8_lossy(&out.stdout)).ok_or(ExportError::Failed)
            }
            Err(err) if err == sys::TIMED_OUT => Err(ExportError::TimedOut),
            _ => Err(ExportError::Failed),
        }
    }

    fn first_export(
        &self,
        session: &ExternalSession,
        mut confirm: Option<Confirmation>,
        work: &mut ExportWork,
        known: &KnownSessions,
        found: &mut Classified,
    ) -> Option<Export> {
        let mut startup = if session.stamp.is_none() && confirm.is_none() {
            StoreWatcher::new(self.watch_specs()).ok().flatten()
        } else {
            None
        };
        let started = Instant::now();
        let timeout = self.cli_timeout;
        let id = session.harness_session_id.clone();
        let config = Arc::clone(&self.config);
        let (send, result) = mpsc::channel();
        let Ok(worker) = std::thread::Builder::new().name("lever-export".into()).spawn(move || {
            let export = Self::run_cli_export(&config, &id, timeout);
            let _ = send.send((Instant::now(), export));
        }) else {
            return Some(Err(ExportError::Failed));
        };
        if let Some(Confirmation::Unstamped(check)) = &mut confirm {
            check.expect_startup_write(started);
        }
        let completed = match result.recv_timeout(self.foreground_wait.saturating_sub(started.elapsed())) {
            Ok((_, export)) if confirm.is_none() || !export.as_ref().is_ok_and(ExportSummary::positive) => {
                return Some(export);
            }
            Ok(done) => Some(done),
            Err(mpsc::RecvTimeoutError::Disconnected) => return Some(Err(ExportError::Failed)),
            Err(mpsc::RecvTimeoutError::Timeout) => None,
        };
        if confirm.is_none() && session.stamp.is_some() {
            confirm = work
                .stamped
                .remove(&session.harness_session_id)
                .map(Confirmation::Stamped);
        }
        work.pending = Some(PendingExport {
            id: session.harness_session_id.clone(),
            stamp: session.stamp.clone(),
            started,
            invalidated: false,
            updated: false,
            listing_wrote: known.listing_writes > 0,
            startup_write: startup.as_mut().is_some_and(StoreWatcher::drain_changed),
            confirmation: confirm,
            result,
            completed,
        });
        found.rescan_when_done = Some(worker);
        None
    }

    fn collect_pending(
        &self,
        work: &mut ExportWork,
        unseen: &mut Vec<ExternalSession>,
        known: &KnownSessions,
        found: &mut Classified,
        ready: &mut Vec<ExternalSession>,
    ) -> Option<(String, Confirmation)> {
        let mut held = work.pending.take()?;
        if let Some(Confirmation::Unstamped(check)) = &mut held.confirmation {
            check.observe_writes();
            found.changed_after |= check.changed;
        }
        let current = unseen.iter().position(|s| s.harness_session_id == held.id);
        let Some(export) = known.listing_started.and_then(|at| held.take_before(at)) else {
            if let Some(index) = current {
                let session = unseen.remove(index);
                held.invalidated |= session.stamp.is_some() != held.stamp.is_some();
                held.updated |= session.stamp != held.stamp;
            } else {
                held.invalidated = true;
            }
            work.pending = Some(held);
            return None;
        };
        let i = current.filter(|_| !held.invalidated)?;
        let stamped = held.stamp.is_some() && unseen[i].stamp.is_some();
        let changed = held.updated || held.stamp != unseen[i].stamp;
        if changed && !stamped {
            return None;
        }
        let export = match export {
            Ok(summary) if !stamped => match held.confirmation.take() {
                None if summary.positive() => {
                    return Some((
                        held.id,
                        Confirmation::Unstamped(UnstampedConfirmation {
                            summary,
                            startup_write: held.startup_write,
                            database: database_version(&self.config),
                            watcher: StoreWatcher::watch(self.watch_specs(), true).ok().flatten(),
                            writes_during_listing: 0,
                            changed: false,
                        }),
                    ));
                }
                Some(Confirmation::Unstamped(previous)) if previous.confirms(&summary, &self.config) => Ok(summary),
                _ if summary.positive() => {
                    work.record_inconclusive(&unseen[i], true, Instant::now(), self.export_retry);
                    return None;
                }
                _ => {
                    self.failures().remove(&held.id);
                    work.inconclusive.remove(&held.id);
                    if held.startup_write {
                        work.verifications
                            .insert(held.id.clone(), ForegroundCheck::StartupWriter);
                    }
                    work.record_quiet(held.id, held.started, QuietExport::BackgroundRecheck);
                    return None;
                }
            },
            Ok(summary) if changed && !summary.positive() => return None,
            Err(_) if changed => return None,
            other => other,
        };
        if let Some((session, summary)) = self.finish_export(unseen[i].clone(), export, held.started, found, work) {
            if let (Some(stamp), Some(current)) = (held.stamp, &session.stamp) {
                let previous = match &held.confirmation {
                    Some(Confirmation::Stamped(last)) => Some(last),
                    _ => None,
                };
                let mut result = StampedExport::new(stamp, summary, previous, held.listing_wrote);
                match result.review(current, known.listing_writes, held.updated) {
                    StampedReview::Export => {
                        return previous.is_none().then_some((held.id, Confirmation::Stamped(result)));
                    }
                    StampedReview::Confirmed => ready.push(session),
                    StampedReview::CheckWrites => {
                        work.stamped.insert(held.id, result);
                        found.sessions.push(session);
                    }
                }
            } else {
                work.verifications
                    .insert(held.id, ForegroundCheck::Relisted { delayed: true });
                found.sessions.push(session);
            }
        }
        unseen.remove(i);
        None
    }

    fn finish_export(
        &self,
        mut session: ExternalSession,
        export: Export,
        started: Instant,
        found: &mut Classified,
        work: &mut ExportWork,
    ) -> Option<(ExternalSession, ExportSummary)> {
        let sid = session.harness_session_id.clone();
        let Ok(mut summary) = export else {
            let retry = self.failed(&session);
            found.retry_at = Some(found.retry_at.map_or(retry, |at| at.min(retry)));
            return None;
        };
        self.failures().remove(&sid);
        if !summary.positive() {
            work.inconclusive.remove(&sid);
        }
        work.verifications.remove(&sid);
        if summary.has_parent {
            session.is_subagent = true;
        } else if summary.archived || !summary.has_messages {
            if let Some(stamp) = session.stamp {
                found.quiet.push((sid, stamp));
            } else {
                found.quiet_since.get_or_insert(started);
                work.record_quiet(sid, started, QuietExport::ForegroundRecheck);
            }
            return None;
        } else {
            session.created = summary.created_secs.or(session.created);
            session.title = session.title.or(summary.title.take());
        }
        work.unstamped_quiet.remove(&sid);
        Some((session, summary))
    }

    fn plan_exports(
        &self,
        unseen: &mut Vec<ExternalSession>,
        known: &KnownSessions,
        repeated_listing: bool,
        work: &mut ExportWork,
        found: &mut Classified,
        ready: &mut Vec<ExternalSession>,
    ) -> Vec<ExternalSession> {
        let mut foreground_checks = Vec::new();
        unseen.retain(|session| {
            if self.resolve_held_result(session, known, repeated_listing, work, found, ready) {
                return false;
            }
            if let Some(retry) = self.backing_off(session) {
                found.retry_at = Some(found.retry_at.map_or(retry, |at| at.min(retry)));
                return false;
            }
            match work.next_export(&session.harness_session_id, known.writes, Instant::now()) {
                ExportPlan::Regular => return true,
                ExportPlan::ForegroundOnly => foreground_checks.push(session.clone()),
                ExportPlan::RetryAt(retry) => found.retry_at = Some(found.retry_at.map_or(retry, |at| at.min(retry))),
                ExportPlan::Reconcile(at) => found.reconcile = Some(at),
                ExportPlan::QuietSince(at) => {
                    found.quiet_since = Some(found.quiet_since.map_or(at, |prior| prior.min(at)));
                }
                ExportPlan::Quiet => {}
            }
            false
        });
        foreground_checks
    }

    fn resolve_held_result(
        &self,
        session: &ExternalSession,
        known: &KnownSessions,
        repeated_listing: bool,
        work: &mut ExportWork,
        found: &mut Classified,
        ready: &mut Vec<ExternalSession>,
    ) -> bool {
        let id = &session.harness_session_id;
        if let Some(&ForegroundCheck::Relisted { delayed }) = work.verifications.get(id) {
            work.verifications.remove(id);
            if known.unverified.contains_key(id) {
                work.record_inconclusive(session, delayed, Instant::now(), self.export_retry);
            }
            return false;
        }
        let Some(held) = known.unverified.get(id) else {
            return false;
        };
        let mut verified = session.clone();
        verified.created = held.created.or(verified.created);
        verified.title = verified.title.or_else(|| held.title.clone());
        verified.is_subagent = held.is_subagent;
        if let Some(stamp) = &session.stamp {
            if let Some(last) = work.stamped.get_mut(id) {
                match last.review(stamp, known.listing_writes, false) {
                    StampedReview::Export => return false,
                    StampedReview::Confirmed => {
                        ready.push(verified);
                        return true;
                    }
                    StampedReview::CheckWrites => {}
                }
            } else if held.stamp != session.stamp {
                return false;
            }
        } else if held.stamp.is_some() {
            return false;
        } else {
            let check = work
                .verifications
                .entry(id.clone())
                .or_insert(ForegroundCheck::Required);
            let ForegroundCheck::Exported(last) = check else {
                return false;
            };
            let startup =
                (known.startup_writes.is_none() || repeated_listing) && last.only_startup_write(known, &self.config);
            if !last.startup_expected || !startup {
                if !last.last_attempt {
                    last.record_listing(known, startup);
                    return false;
                }
                work.verifications.remove(id);
                work.record_inconclusive(session, false, Instant::now(), self.export_retry);
                return false;
            }
            *check = ForegroundCheck::Relisted { delayed: false };
        }
        found.sessions.push(verified);
        true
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
        let wait = self
            .export_retry
            .saturating_mul(1 << failed.count.clamp(1, 8).saturating_sub(1))
            .min(EXPORT_RETRY_MAX);
        failed.retry = Instant::now() + wait;
        failed.stamp.clone_from(&session.stamp);
        failed.retry
    }
}

impl SessionDiscoverer for OpenCodeSessionDiscoverer {
    fn set_waits(&mut self, waits: DiscoveryWaits) {
        self.cli_timeout = waits.export_timeout;
        self.foreground_wait = waits.export_foreground;
        self.export_retry = waits.export_retry;
    }

    fn watch_specs(&self) -> Vec<Target> {
        watch_specs_for(&self.config)
    }

    fn has_store_data(&self) -> bool {
        self.watch_specs().iter().any(spec_has_data)
    }

    fn list_sessions(&self) -> Result<Listing, String> {
        let mut work = self.work.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(Confirmation::Unstamped(check)) = work.pending.as_mut().and_then(|held| held.confirmation.as_mut())
        else {
            drop(work);
            return self.lister.list_sessions();
        };
        check.observe_writes();
        let listing = self.lister.list_sessions()?;
        if let Some(watcher) = &mut check.watcher {
            let writes = watcher.drain_write_bound();
            check.changed |= writes == Some(0);
            check.writes_during_listing = writes.unwrap_or_default();
        }
        Ok(listing)
    }

    fn needs_classification(&self) -> bool {
        true
    }

    fn classify_sessions(&self, sessions: Vec<ExternalSession>, known: &KnownSessions) -> Classified {
        let started = Instant::now();
        let mut found = Classified::default();
        let (mut unseen, seen): (Vec<_>, Vec<_>) = sessions.into_iter().partition(|s| known.unseen(s));
        found.sessions = seen.into_iter().filter(|s| !known.is_quiet(s)).collect();
        let known_count = found.sessions.len();
        let mut work = self.work.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        work.retain_listed(&unseen, known);
        let current = ListingWrite::observe(known, &self.config);
        let writes = work.listing_write.as_ref().zip(current.as_ref());
        let repeated = writes.is_some_and(|(previous, current)| previous.repeated(current));
        let repeated_write = known.listing_writes > 0 && repeated;
        found.repeated_startup =
            writes.is_some_and(|(previous, current)| current.startup && previous.same_activity(current));
        if let Some(Confirmation::Unstamped(check)) = work.pending.as_mut().and_then(|held| held.confirmation.as_mut())
        {
            let writes = std::mem::take(&mut check.writes_during_listing);
            let expected = usize::from(known.listing_writes) + usize::from(known.startup_writes == Some(1));
            check.changed |=
                writes > expected || (known.startup_writes.is_some() || known.listing_writes > 0) && !repeated;
        }
        let mut ready = Vec::new();
        let mut confirm = self.collect_pending(&mut work, &mut unseen, known, &mut found, &mut ready);
        let mut foreground_checks = self.plan_exports(&mut unseen, known, repeated, &mut work, &mut found, &mut ready);
        if !ready.is_empty() && confirm.is_none() {
            found.repeated_confirmation =
                repeated_write && found.sessions.len() == known_count && found.quiet.is_empty();
            work.defer_foreground_checks(known, &self.config, repeated_write);
        }
        let first = known_count + ready.len();
        found.sessions.splice(known_count..known_count, ready);
        let relisted = found.sessions.len() > known_count;
        if relisted && confirm.is_none() {
            found.more = !unseen.is_empty() || !foreground_checks.is_empty();
            unseen.clear();
            foreground_checks.clear();
        } else {
            found.more = work.order(&mut unseen, confirm.as_ref().map(|(id, _)| id.as_str()), known);
        }
        let regular = unseen.len();
        let total = regular + foreground_checks.len();
        let mut new_session_ready = false;
        for (index, session) in unseen.into_iter().chain(foreground_checks).enumerate() {
            let foreground_only = index >= regular;
            let full_timeout = index == 0 && !foreground_only && work.pending.is_none();
            let left = self.classify_budget.saturating_sub(started.elapsed());
            let verification = work.verifications.get(&session.harness_session_id);
            let quiet = work.unstamped_quiet.get(&session.harness_session_id);
            let recheck = quiet.is_some()
                || verification.is_some()
                || work.inconclusive.contains_key(&session.harness_session_id);
            let report_first = found.sessions.len() > known_count
                && (verification.is_some()
                    || matches!(quiet, Some(QuietExport::BackgroundRecheck(_)))
                    || new_session_ready && recheck);
            if !full_timeout && (report_first || left < EXPORT_FLOOR) {
                found.more = true;
                break;
            }
            found.changed_after = true;
            let export_started = Instant::now();
            if !foreground_only {
                found.export_write_since.get_or_insert(export_started);
            }
            let check = verification.map(|plan| plan.start(export_started, known, &self.config));
            let export = if full_timeout && self.cli_timeout > self.foreground_wait {
                let check = confirm
                    .take()
                    .filter(|(id, _)| *id == session.harness_session_id)
                    .map(|(_, summary)| summary);
                let Some(export) = self.first_export(&session, check, &mut work, known, &mut found) else {
                    continue;
                };
                export
            } else {
                Self::run_cli_export(&self.config, &session.harness_session_id, left.min(self.cli_timeout))
            };
            let positive = export.as_ref().is_ok_and(ExportSummary::positive);
            if foreground_only && !positive {
                work.unstamped_quiet.insert(
                    session.harness_session_id,
                    QuietExport::BackgroundRecheck(export_started),
                );
                continue;
            }
            if !full_timeout && left < self.cli_timeout && matches!(export, Err(ExportError::TimedOut)) {
                work.interrupted
                    .insert(session.harness_session_id, (session.stamp, started));
                found.more = true;
                break;
            }
            new_session_ready |= !recheck && positive;
            let check = check
                .filter(|_| positive)
                .map(|check| (session.harness_session_id.clone(), check));
            if let Some((session, summary)) = self.finish_export(session, export, export_started, &mut found, &mut work)
            {
                if let Some(stamp) = &session.stamp {
                    let id = &session.harness_session_id;
                    let result =
                        StampedExport::new(stamp.clone(), summary, work.stamped.get(id), known.listing_writes > 0);
                    work.stamped.insert(id.clone(), result);
                }
                found.sessions.push(session);
            }
            if let Some((id, check)) = check {
                work.verifications.insert(id, ForegroundCheck::Exported(check));
                found.more |= index + 1 < total;
                break;
            }
        }
        found.pending = work.pending.is_some();
        found.more |= !found.pending && !work.interrupted.is_empty();
        found.rechecking = work
            .pending
            .as_ref()
            .is_some_and(|p| work.unstamped_quiet.contains_key(&p.id));
        work.listing_write = ListingWrite::observe(known, &self.config);
        if found.sessions.len() > first {
            found.verification = Some(Verification {
                since: known.listing_started.unwrap_or(started),
                listing_writes: repeated_write.then_some((started, known.listing_writes)),
                first,
                relisted,
            });
        }
        found
    }
}

#[derive(Default)]
struct ExportWork {
    pending: Option<PendingExport>,
    interrupted: HashMap<String, (Option<String>, Instant)>,
    unstamped_quiet: HashMap<String, QuietExport>,
    inconclusive: HashMap<String, (ExternalSession, ConfirmationRetry)>,
    verifications: HashMap<String, ForegroundCheck>,
    stamped: HashMap<String, StampedExport>,
    listing_write: Option<ListingWrite>,
}

struct ListingWrite {
    fingerprint: u64,
    startup: bool,
    count: u8,
    database: DatabaseVersion,
    wal: Option<(u64, u64, u64)>,
}

impl ListingWrite {
    fn observe(known: &KnownSessions, config: &HarnessConfig) -> Option<Self> {
        let startup = match known.startup_writes {
            Some(1) => true,
            None if known.listing_writes > 0 => false,
            _ => return None,
        };
        let db = std::fs::canonicalize(database_path(&config.env)?).ok()?;
        let database = file_version(&db)?;
        let mut path = db.into_os_string();
        path.push("-wal");
        let wal = match std::fs::metadata(path) {
            Ok(file) => Some((file.dev(), file.ino(), file.len())),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
            Err(_) => return None,
        };
        Some(Self {
            fingerprint: known.listing_fingerprint,
            startup,
            count: known.listing_writes,
            database,
            wal,
        })
    }

    fn same_activity(&self, current: &Self) -> bool {
        self.startup == current.startup && self.count == current.count && self.database == current.database
    }

    fn repeated(&self, current: &Self) -> bool {
        self.same_activity(current)
            && self.fingerprint == current.fingerprint
            && match (self.wal, current.wal) {
                (None, None) => true,
                (Some((device, inode, size)), Some((dev, ino, len))) => device == dev && inode == ino && size <= len,
                _ => false,
            }
    }
}

struct StampedExport {
    stamp: String,
    summary: ExportSummary,
    check: StampedCheck,
}

enum StampedCheck {
    Exported,
    Matched { listing_wrote: bool },
    Relisted,
    Reconfirmed,
}

enum StampedReview {
    Export,
    CheckWrites,
    Confirmed,
}

impl StampedExport {
    fn new(stamp: String, summary: ExportSummary, previous: Option<&Self>, listing_wrote: bool) -> Self {
        let check = match previous {
            Some(last) if last.summary.same_classification(&summary) => match last.check {
                StampedCheck::Relisted => StampedCheck::Reconfirmed,
                _ => StampedCheck::Matched { listing_wrote },
            },
            _ => StampedCheck::Exported,
        };
        Self { stamp, summary, check }
    }

    fn review(&mut self, stamp: &str, listing_writes: u8, updated_during_export: bool) -> StampedReview {
        let confirmed = match self.check {
            StampedCheck::Reconfirmed => true,
            StampedCheck::Matched { listing_wrote } => listing_wrote && listing_writes > 0,
            _ if updated_during_export || self.stamp != stamp => return StampedReview::Export,
            StampedCheck::Relisted => true,
            StampedCheck::Exported => false,
        };
        if confirmed {
            return StampedReview::Confirmed;
        }
        stamp.clone_into(&mut self.stamp);
        self.check = StampedCheck::Relisted;
        StampedReview::CheckWrites
    }
}

enum QuietExport {
    Checked(Instant),
    ForegroundRecheck(Instant),
    BackgroundRecheck(Instant),
}

enum ConfirmationRetry {
    Immediate,
    FirstAt(Instant),
    LastAt(Instant),
    UntilWrite(Instant),
}

enum ExportPlan {
    Regular,
    ForegroundOnly,
    RetryAt(Instant),
    Reconcile(Instant),
    QuietSince(Instant),
    Quiet,
}

impl ExportWork {
    fn defer_foreground_checks(&mut self, known: &KnownSessions, config: &HarnessConfig, repeated_write: bool) {
        for (id, check) in &mut self.verifications {
            if let ForegroundCheck::Exported(last) = check
                && last.startup_before_listing.is_some()
                && !known.unverified.contains_key(id)
            {
                let startup = repeated_write && last.only_startup_write(known, config);
                last.record_listing(known, startup);
            }
        }
    }

    fn retain_listed(&mut self, unseen: &[ExternalSession], known: &KnownSessions) {
        self.stamped.retain(|id, last| {
            known
                .unverified
                .get(id)
                .is_some_and(|s| s.stamp.as_ref() == Some(&last.stamp))
        });
        if self.inconclusive.is_empty() && self.unstamped_quiet.is_empty() && self.verifications.is_empty() {
            return;
        }
        let listed: HashMap<_, _> = unseen.iter().map(|s| (&s.harness_session_id, s)).collect();
        self.inconclusive.retain(|id, (session, retry)| {
            listed.get(id).copied() == Some(session)
                && !matches!(retry, ConfirmationRetry::UntilWrite(at) if known.writes.idle > Some(*at))
        });
        self.verifications
            .retain(|id, _| listed.get(id).is_some_and(|s| s.stamp.is_none()));
        self.unstamped_quiet
            .retain(|id, _| listed.get(id).is_some_and(|s| s.stamp.is_none()));
    }

    fn record_quiet(&mut self, id: String, started: Instant, recheck: fn(Instant) -> QuietExport) {
        self.unstamped_quiet
            .entry(id)
            .and_modify(|state| *state = recheck(started))
            .or_insert(QuietExport::Checked(started));
    }

    fn record_inconclusive(&mut self, session: &ExternalSession, delayed: bool, now: Instant, wait: Duration) {
        let id = &session.harness_session_id;
        let retry = match self.inconclusive.get(id).map(|(_, retry)| retry) {
            None if delayed => ConfirmationRetry::Immediate,
            None | Some(ConfirmationRetry::Immediate) => ConfirmationRetry::FirstAt(now + wait),
            Some(ConfirmationRetry::FirstAt(_)) => ConfirmationRetry::LastAt(now + wait * 2),
            Some(ConfirmationRetry::LastAt(_)) => ConfirmationRetry::UntilWrite(now),
            Some(ConfirmationRetry::UntilWrite(_)) => return,
        };
        self.inconclusive.insert(id.clone(), (session.clone(), retry));
    }

    fn next_export(&self, id: &str, writes: StoreWrites, now: Instant) -> ExportPlan {
        if let Some((_, retry)) = self.inconclusive.get(id) {
            match retry {
                ConfirmationRetry::UntilWrite(_) => return ExportPlan::Quiet,
                ConfirmationRetry::FirstAt(at) | ConfirmationRetry::LastAt(at) if now < *at => {
                    return ExportPlan::RetryAt(*at);
                }
                _ => {}
            }
        }
        match self.unstamped_quiet.get(id) {
            None => ExportPlan::Regular,
            Some(QuietExport::Checked(at)) if writes.latest >= Some(*at) => ExportPlan::Regular,
            Some(QuietExport::ForegroundRecheck(at)) if writes.foreground >= Some(*at) => ExportPlan::Regular,
            Some(QuietExport::ForegroundRecheck(at)) if writes.foreground_only >= Some(*at) => {
                ExportPlan::ForegroundOnly
            }
            Some(QuietExport::Checked(at) | QuietExport::ForegroundRecheck(at)) => {
                ExportPlan::QuietSince(writes.latest.map_or(*at, |latest| latest.max(*at)))
            }
            Some(QuietExport::BackgroundRecheck(started)) => {
                if writes.background >= Some(*started) {
                    ExportPlan::Regular
                } else if writes.foreground_only >= Some(*started) {
                    ExportPlan::ForegroundOnly
                } else if let Some(at) = writes.latest.filter(|at| at >= started) {
                    ExportPlan::Reconcile(at)
                } else {
                    ExportPlan::QuietSince(*started)
                }
            }
        }
    }

    fn order(&mut self, unseen: &mut Vec<ExternalSession>, confirm: Option<&str>, known: &KnownSessions) -> bool {
        let now = Instant::now();
        let revisit = |session: &ExternalSession| {
            let id = &session.harness_session_id;
            let recheck = self.verifications.contains_key(id)
                || self.inconclusive.contains_key(id)
                || match self.unstamped_quiet.get(id) {
                    Some(QuietExport::Checked(at)) => now.duration_since(*at) >= EXPORT_FLOOR,
                    Some(_) => true,
                    None => false,
                };
            (recheck, recheck && !known.unverified.contains_key(id))
        };
        unseen.sort_by(|a, b| {
            b.updated
                .cmp(&a.updated)
                .then_with(|| b.stamp.cmp(&a.stamp))
                .then_with(|| revisit(a).cmp(&revisit(b)))
        });
        if self.interrupted.is_empty() && confirm.is_none() {
            return false;
        }
        let mut waiting = std::mem::take(&mut self.interrupted);
        let mut oldest = None;
        for (index, session) in unseen.iter().enumerate() {
            if let Some((id, (stamp, at))) = waiting.remove_entry(&session.harness_session_id) {
                if (self.pending.is_none() || stamp != session.stamp) && oldest.is_none_or(|(_, first)| at < first) {
                    oldest = Some((index, at));
                }
                self.interrupted.insert(id, (stamp, at));
            }
        }
        let confirmation = confirm.and_then(|id| unseen.iter().position(|s| s.harness_session_id == id));
        let untried = unseen.len() > self.interrupted.len();
        let postpone = self.pending.is_some() && untried && oldest.is_some();
        if !postpone && let Some(index) = confirmation.or_else(|| oldest.map(|(index, _)| index)) {
            self.interrupted.remove(&unseen[index].harness_session_id);
            unseen[..=index].rotate_right(1);
        }
        unseen.retain(|s| !self.interrupted.contains_key(&s.harness_session_id));
        postpone
    }
}

struct PendingExport {
    id: String,
    stamp: Option<String>,
    started: Instant,
    invalidated: bool,
    updated: bool,
    listing_wrote: bool,
    startup_write: bool,
    confirmation: Option<Confirmation>,
    result: mpsc::Receiver<(Instant, Export)>,
    completed: Option<(Instant, Export)>,
}

impl PendingExport {
    fn take_before(&mut self, listing: Instant) -> Option<Export> {
        if self.completed.is_none() {
            self.completed = match self.result.try_recv() {
                Ok(result) => Some(result),
                Err(mpsc::TryRecvError::Disconnected) => return Some(Err(ExportError::Failed)),
                Err(mpsc::TryRecvError::Empty) => return None,
            };
        }
        if self.completed.as_ref()?.0 >= listing {
            return None;
        }
        self.completed.take().map(|(_, export)| export)
    }
}

type DatabaseVersion = (u64, u64, i64, i64);

enum ForegroundCheck {
    Required,
    StartupWriter,
    Exported(ForegroundExport),
    Relisted { delayed: bool },
}

impl ForegroundCheck {
    fn start(&self, started: Instant, known: &KnownSessions, config: &HarnessConfig) -> ForegroundExport {
        let (startup_expected, last_attempt) = match self {
            Self::Required | Self::Relisted { .. } => (false, false),
            Self::StartupWriter => (true, false),
            Self::Exported(last) => (last.only_startup_write(known, config), true),
        };
        ForegroundExport {
            started,
            database: database_version(config),
            listing: known.listing_fingerprint,
            startup_before_listing: None,
            startup_expected,
            last_attempt,
        }
    }
}

struct ForegroundExport {
    started: Instant,
    database: Option<DatabaseVersion>,
    listing: u64,
    startup_before_listing: Option<(Instant, u8)>,
    startup_expected: bool,
    last_attempt: bool,
}

impl ForegroundExport {
    fn record_listing(&mut self, known: &KnownSessions, startup: bool) {
        self.startup_before_listing = known
            .writes
            .latest
            .filter(|_| startup)
            .map(|at| (at, known.listing_writes));
    }

    fn only_startup_write(&self, known: &KnownSessions, config: &HarnessConfig) -> bool {
        let single = known.writes.previous[0] < Some(self.started)
            && known
                .writes
                .latest
                .is_some_and(|at| at >= self.started && at < self.started + EXPORT_FLOOR);
        let followed_by_listing = self.startup_before_listing.is_some_and(|(at, count)| {
            count == known.listing_writes
                && match count {
                    1 => known.writes.previous[0] == Some(at),
                    2 => known.writes.previous.contains(&Some(at)),
                    _ => false,
                }
        });
        self.listing == known.listing_fingerprint
            && (single || followed_by_listing)
            && self.database.is_some()
            && database_version(config) == self.database
    }
}

fn database_version(config: &HarnessConfig) -> Option<DatabaseVersion> {
    file_version(&database_path(&config.env)?)
}

fn file_version(path: &Path) -> Option<DatabaseVersion> {
    let file = std::fs::metadata(path).ok()?;
    Some((file.dev(), file.ino(), file.ctime(), file.ctime_nsec()))
}

enum Confirmation {
    Stamped(StampedExport),
    Unstamped(UnstampedConfirmation),
}

struct UnstampedConfirmation {
    summary: ExportSummary,
    startup_write: bool,
    database: Option<DatabaseVersion>,
    watcher: Option<StoreWatcher>,
    writes_during_listing: usize,
    changed: bool,
}

impl UnstampedConfirmation {
    fn expect_startup_write(&mut self, started: Instant) {
        let Some(watcher) = &mut self.watcher else { return };
        if self.startup_write && self.database.is_some() {
            let mut fd = libc::pollfd {
                fd: watcher.fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            while let Some(left) = EXPORT_FLOOR.checked_sub(started.elapsed()) {
                let wait = left.as_millis().max(1) as i32;
                if !matches!(sys::poll(std::slice::from_mut(&mut fd), wait), Ok(1)) {
                    break;
                }
                if let Some(writes) = watcher.drain_write_bound() {
                    self.changed |= writes != 1;
                    break;
                }
            }
        }
    }

    fn observe_writes(&mut self) {
        self.changed |= self.watcher.as_mut().is_some_and(StoreWatcher::drain_changed);
    }

    fn confirms(&self, summary: &ExportSummary, config: &HarnessConfig) -> bool {
        self.summary.same_classification(summary)
            && self.watcher.is_some()
            && !self.changed
            && self.database == database_version(config)
    }
}

type Export = Result<ExportSummary, ExportError>;

enum ExportError {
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

impl ExportSummary {
    fn positive(&self) -> bool {
        self.has_parent || self.has_messages && !self.archived
    }

    fn same_classification(&self, other: &Self) -> bool {
        self.has_parent == other.has_parent
            && self.has_messages == other.has_messages
            && self.archived == other.archived
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn confirmation_retries_have_fixed_deadlines_and_then_need_new_evidence() {
        let id = "busy";
        let session = ExternalSession {
            harness_session_id: id.into(),
            continuation_key: None,
            cwd: "/tmp".into(),
            relocated_from: Vec::new(),
            title: None,
            created: None,
            updated: None,
            stamp: None,
            is_subagent: false,
        };
        for path in 0..8 {
            let mut work = ExportWork::default();
            let mut known = KnownSessions::default();
            let mut now = Instant::now();
            if path & 1 != 0 {
                work.record_inconclusive(&session, true, now, DiscoveryWaits::DEFAULT.export_retry);
                assert!(matches!(work.next_export(id, known.writes, now), ExportPlan::Regular));
            }
            for (step, seconds) in [5, 10].into_iter().enumerate() {
                work.record_inconclusive(
                    &session,
                    path & (1 << step) != 0,
                    now,
                    DiscoveryWaits::DEFAULT.export_retry,
                );
                let due = now + Duration::from_secs(seconds);
                let just_before = due.checked_sub(Duration::from_nanos(1)).unwrap();
                for at in [now, now + Duration::from_secs(1), just_before] {
                    known.writes.idle = Some(at);
                    known.listing_fingerprint += 1;
                    work.retain_listed(std::slice::from_ref(&session), &known);
                    assert!(matches!(work.next_export(id, known.writes, at), ExportPlan::RetryAt(t) if t == due));
                }
                assert!(matches!(work.next_export(id, known.writes, due), ExportPlan::Regular));
                now = due + Duration::from_secs(2);
            }
            work.record_inconclusive(&session, path & 4 != 0, now, DiscoveryWaits::DEFAULT.export_retry);
            known.writes.idle = Some(now);
            for seconds in [0, 5, 10, 20, 300, 3600] {
                let at = now + Duration::from_secs(seconds);
                known.writes.latest = Some(at);
                known.listing_fingerprint += 1;
                work.retain_listed(std::slice::from_ref(&session), &known);
                assert!(matches!(work.next_export(id, known.writes, at), ExportPlan::Quiet));
            }
            known.writes.idle = known.writes.latest;
            work.retain_listed(std::slice::from_ref(&session), &known);
            assert!(matches!(
                work.next_export(id, known.writes, known.writes.idle.unwrap()),
                ExportPlan::Regular
            ));
        }
    }

    #[test]
    fn a_quiet_foreground_recheck_can_use_an_extra_write_only_within_the_short_budget() {
        let start = Instant::now();
        let recheck = start + Duration::from_secs(1);
        let now = recheck + Duration::from_secs(1);
        let mut work = ExportWork::default();
        work.record_quiet("empty".into(), start, QuietExport::ForegroundRecheck);
        work.record_quiet("empty".into(), recheck, QuietExport::ForegroundRecheck);
        for latest in [start, recheck, now] {
            let mut writes = StoreWrites {
                latest: Some(latest),
                foreground: Some(start),
                ..StoreWrites::default()
            };
            let skipped = work.next_export("empty", writes, now);
            assert!(matches!(skipped, ExportPlan::QuietSince(at) if at == latest.max(recheck)));
            writes.foreground_only = Some(now);
            assert!(matches!(
                work.next_export("empty", writes, now),
                ExportPlan::ForegroundOnly
            ));
            writes.foreground = Some(now);
            assert!(matches!(work.next_export("empty", writes, now), ExportPlan::Regular));
        }
    }

    #[test]
    fn a_background_recheck_only_covers_writes_before_it_started() {
        let before = Instant::now();
        let started = before + Duration::from_secs(1);
        let during = started + Duration::from_secs(1);
        let finished = during + Duration::from_secs(1);
        let after = finished + Duration::from_secs(1);
        let mut work = ExportWork::default();
        work.record_quiet("empty".into(), before, QuietExport::ForegroundRecheck);
        work.record_quiet("empty".into(), started, QuietExport::BackgroundRecheck);
        for at in [before, started, during, finished, after] {
            let writes = StoreWrites {
                latest: Some(at),
                foreground: Some(at),
                foreground_only: Some(at),
                ..StoreWrites::default()
            };
            let plan = work.next_export("empty", writes, after);
            if at < started {
                assert!(matches!(plan, ExportPlan::QuietSince(when) if when == started));
            } else {
                assert!(matches!(plan, ExportPlan::ForegroundOnly));
            }
        }
    }
}
