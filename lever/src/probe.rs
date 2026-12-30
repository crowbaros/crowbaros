//! Harness instance readiness probing.
//!
//! Determines each configured instance's state (`off`, `not-installed`,
//! `not-signed-in`, `signed-in`, `ready`, `unsupported-version`), its program
//! version, and who is signed in where the harness exposes it, without ever
//! blocking Lever's `poll(2)` loop or leaving a harness process running.

use crate::factory;
pub use crate::harness::resolve_executable;
pub(crate) use crate::harness::task_failure::SIGN_IN_UNKNOWN;
use crate::keyring::{KEYRING_LOCKED_DETAIL, Keyring, KeyringStatus, LockedKeyring};
use crate::settings;
use crate::sys::{WakePipe, WakeSender};
pub use crate::version::parse_semver;
use crowbar_protocol::lever::{HarnessInstanceConfig, HarnessKind, InstanceState};
use std::collections::{HashMap, HashSet};
use std::io::{self, Read};
use std::os::fd::RawFd;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Maximum time a `--version` check may run before Lever terminates it.
const VERSION_TIMEOUT: Duration = Duration::from_secs(2);
const ACCOUNT_TIMEOUT: Duration = Duration::from_secs(8);
pub(crate) const ACCOUNT_CHECK_BUDGET: Duration = VERSION_TIMEOUT.saturating_add(ACCOUNT_TIMEOUT);
/// Maximum bytes read from a `--version` probe.
const MAX_VERSION_BYTES: usize = 4096;

/// Outcome of probing one harness instance.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProbeResult {
    pub confirmed_by: Option<crate::harness::AccountRequest>,
    pub account: Option<crate::harness::AccountIdentity>,
    pub installed: bool,
    pub state: InstanceState,
    pub version: Option<String>,
    pub signed_in_as: Option<String>,
    pub state_detail: Option<String>,
    pub sensitive_env_set: Vec<String>,
    pub keyring_locked: bool,
    /// True once the keyring has been queried (or is unneeded because
    /// `sensitive_env` is empty); false only on `quick_probe` before the first
    /// background keyring check finishes.
    pub keyring_probed: bool,
}

impl ProbeResult {
    pub(crate) fn same_status(&self, other: &Self) -> bool {
        Self {
            confirmed_by: other.confirmed_by,
            ..self.clone()
        } == *other
    }
}

/// Pluggable seam for probing harness instances (real OS binaries in
/// production; deterministic fakes in tests).
pub trait InstanceProber: Send + Sync {
    /// Full probe (may run `<program> --version` on a background thread).
    fn probe(&self, instance: &HarnessInstanceConfig) -> ProbeResult;

    /// Fast, synchronous filesystem-only check (no subprocess spawns) used
    /// before the first background probe completes.
    fn quick_probe(&self, instance: &HarnessInstanceConfig) -> ProbeResult {
        self.probe(instance)
    }

    /// Keyring-only probe (queries `Keyring::status` off the event loop,
    /// without starting any harness program).
    fn probe_keyring_only(&self, instance: &HarnessInstanceConfig) -> KeyringProbe {
        let res = self.probe(instance);
        let local_signin = (res.state == InstanceState::SignedIn).then(|| res.signed_in_as.clone());
        KeyringProbe {
            sensitive_env_set: res.sensitive_env_set,
            keyring_locked: res.keyring_locked,
            locked_detail: res.keyring_locked.then_some(res.state_detail).flatten(),
            keyring_probed: res.keyring_probed,
            local_signin,
        }
    }
}

/// Production prober that checks executable presence, version via
/// `<program> --version`, keyring status for `sensitive_env`, and harness
/// sign-in files/database.
#[derive(Clone)]
pub struct SystemInstanceProber {
    keyring: Arc<dyn Keyring>,
}

impl Default for SystemInstanceProber {
    fn default() -> Self {
        Self {
            keyring: Arc::new(LockedKeyring),
        }
    }
}

impl SystemInstanceProber {
    pub fn new(keyring: Arc<dyn Keyring>) -> Self {
        Self { keyring }
    }
}

impl InstanceProber for SystemInstanceProber {
    fn probe(&self, instance: &HarnessInstanceConfig) -> ProbeResult {
        probe_instance(instance, self.keyring.as_ref(), true)
    }

    fn quick_probe(&self, instance: &HarnessInstanceConfig) -> ProbeResult {
        probe_instance(instance, self.keyring.as_ref(), false)
    }

    fn probe_keyring_only(&self, instance: &HarnessInstanceConfig) -> KeyringProbe {
        let mut kr = probe_keyring(instance, self.keyring.as_ref(), true);
        if !kr.keyring_locked && instance.enabled {
            kr.local_signin = detect_local_signin(instance, &kr.sensitive_env_set);
        }
        kr
    }
}

/// Summary of an instance's keyring state during probing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyringProbe {
    pub sensitive_env_set: Vec<String>,
    pub keyring_locked: bool,
    pub locked_detail: Option<String>,
    pub keyring_probed: bool,
    /// Zero-subprocess local sign-in detection (auth files / env / set
    /// sensitive API keys) collected off the event loop when unlocked.
    pub local_signin: Option<Option<String>>,
}

pub(crate) fn probe_keyring(
    instance: &HarnessInstanceConfig,
    keyring: &dyn Keyring,
    query_keyring: bool,
) -> KeyringProbe {
    let holds_signin = query_keyring && instance.enabled && factory::describe(instance.kind).signin_in_keyring;
    if instance.sensitive_env.is_empty() && !holds_signin {
        return KeyringProbe {
            sensitive_env_set: Vec::new(),
            keyring_locked: false,
            locked_detail: None,
            keyring_probed: true,
            local_signin: None,
        };
    }
    if !query_keyring {
        return KeyringProbe {
            sensitive_env_set: Vec::new(),
            keyring_locked: true,
            locked_detail: Some(KEYRING_LOCKED_DETAIL.to_string()),
            keyring_probed: false,
            local_signin: None,
        };
    }
    match keyring.status(&instance.id, &instance.sensitive_env) {
        KeyringStatus::Locked(reason) => KeyringProbe {
            sensitive_env_set: Vec::new(),
            keyring_locked: true,
            locked_detail: Some(reason),
            keyring_probed: true,
            local_signin: None,
        },
        KeyringStatus::Unlocked { set } => KeyringProbe {
            sensitive_env_set: set,
            keyring_locked: false,
            locked_detail: None,
            keyring_probed: true,
            local_signin: None,
        },
    }
}

/// Runs pure file/env sign-in detection without starting any harness subprocess.
pub(crate) fn detect_local_signin(
    instance: &HarnessInstanceConfig,
    sensitive_env_set: &[String],
) -> Option<Option<String>> {
    let env = settings::effective_env(instance);
    (factory::describe(instance.kind).detect_local_signin)(&env, sensitive_env_set)
}

/// Returns whether an instance's set sensitive environment variables satisfy
/// its provider API key check without spawning any subprocesses.
pub(crate) fn sensitive_env_implies_signin(kind: HarnessKind, sensitive_env_set: &[String]) -> bool {
    let vars = factory::describe(kind).signin_env_vars;
    sensitive_env_set.iter().any(|k| vars.contains(&k.as_str()))
}

fn probe_instance(instance: &HarnessInstanceConfig, keyring: &dyn Keyring, run_version: bool) -> ProbeResult {
    let spec = factory::describe(instance.kind);
    let env = settings::effective_env(instance);
    let program_path = resolve_executable(&instance.program, &env);
    let version_args = (spec.version_args)(instance).filter(|_| run_version);
    let KeyringProbe {
        sensitive_env_set,
        keyring_locked,
        locked_detail,
        keyring_probed,
        local_signin: _,
    } = probe_keyring(instance, keyring, run_version);

    if !instance.enabled {
        let version = if let Some(args) = version_args {
            program_path
                .as_deref()
                .and_then(|p| probe_program_version(instance.kind, p, args, &env))
        } else {
            None
        };
        return ProbeResult {
            confirmed_by: None,
            account: None,
            installed: program_path.is_some(),
            state: InstanceState::Off,
            version,
            signed_in_as: None,
            state_detail: None,
            sensitive_env_set,
            keyring_locked,
            keyring_probed,
        };
    }

    let Some(program_path) = program_path else {
        return ProbeResult {
            confirmed_by: None,
            account: None,
            installed: false,
            state: InstanceState::NotInstalled,
            version: None,
            signed_in_as: None,
            state_detail: Some(format!("{} was not found.", instance.program)),
            sensitive_env_set,
            keyring_locked,
            keyring_probed,
        };
    };

    let version = if let Some(args) = version_args {
        probe_program_version(instance.kind, &program_path, args, &env)
    } else {
        None
    };

    if run_version && let Some(reason) = factory::unsupported_version(instance, version.as_deref()) {
        return ProbeResult {
            confirmed_by: None,
            account: None,
            installed: true,
            state: InstanceState::UnsupportedVersion,
            version,
            signed_in_as: None,
            state_detail: Some(reason),
            sensitive_env_set,
            keyring_locked,
            keyring_probed,
        };
    }

    if !instance.sensitive_env.is_empty() && keyring_locked {
        return ProbeResult {
            confirmed_by: None,
            account: None,
            installed: true,
            state: InstanceState::Locked,
            version,
            signed_in_as: None,
            state_detail: locked_detail.or_else(|| Some(KEYRING_LOCKED_DETAIL.to_string())),
            sensitive_env_set: Vec::new(),
            keyring_locked: true,
            keyring_probed,
        };
    }

    let signin_locked = spec.signin_in_keyring && keyring_locked;
    let mut probe_account = spec.probe_account.filter(|_| run_version && !signin_locked);
    let env = if run_version && spec.account_probe_needs_keyring && !instance.sensitive_env.is_empty() {
        match keyring.read_env(&instance.id, &instance.sensitive_env) {
            Ok(secrets) => settings::to_harness_config_with_secrets(instance, &secrets).env,
            Err(_) if !spec.tracks_signin => {
                probe_account = None;
                env
            }
            Err(err) => {
                return ProbeResult {
                    confirmed_by: None,
                    account: None,
                    installed: true,
                    state: InstanceState::Locked,
                    version,
                    signed_in_as: None,
                    state_detail: Some(err.message().to_string()),
                    sensitive_env_set: Vec::new(),
                    keyring_locked: true,
                    keyring_probed,
                };
            }
        }
    } else {
        env
    };
    if let Some(probe_account) = probe_account
        && let Some(probe) = probe_account(&program_path, instance, &env, ACCOUNT_TIMEOUT)
    {
        let effective_version = version.clone().or(probe.version);
        if let Some(reason) = factory::unsupported_version(instance, effective_version.as_deref()) {
            return ProbeResult {
                confirmed_by: None,
                account: None,
                installed: true,
                state: InstanceState::UnsupportedVersion,
                version: effective_version,
                signed_in_as: None,
                state_detail: Some(reason),
                sensitive_env_set,
                keyring_locked: false,
                keyring_probed,
            };
        }
        if probe.authenticated {
            return ProbeResult {
                confirmed_by: Some(probe.request),
                account: probe.identity,
                installed: true,
                state: InstanceState::SignedIn,
                version: effective_version,
                signed_in_as: probe.signed_in_as,
                state_detail: None,
                sensitive_env_set,
                keyring_locked: false,
                keyring_probed,
            };
        }
        if sensitive_env_implies_signin(instance.kind, &sensitive_env_set) {
            return ProbeResult {
                confirmed_by: Some(probe.request),
                account: None,
                installed: true,
                state: InstanceState::SignedIn,
                version: effective_version,
                signed_in_as: None,
                state_detail: None,
                sensitive_env_set,
                keyring_locked: false,
                keyring_probed,
            };
        }
        return ProbeResult {
            confirmed_by: Some(probe.request),
            account: None,
            installed: true,
            state: InstanceState::NotSignedIn,
            version: effective_version,
            signed_in_as: None,
            state_detail: None,
            sensitive_env_set,
            keyring_locked: false,
            keyring_probed,
        };
    }

    match (spec.detect_local_signin)(&env, &sensitive_env_set) {
        Some(who) => ProbeResult {
            confirmed_by: None,
            account: None,
            installed: true,
            state: InstanceState::SignedIn,
            version,
            signed_in_as: who,
            state_detail: None,
            sensitive_env_set,
            keyring_locked: false,
            keyring_probed,
        },
        None if probe_account.is_some() && spec.tracks_signin => ProbeResult {
            confirmed_by: None,
            account: None,
            installed: true,
            state: InstanceState::SignInUnknown,
            version,
            signed_in_as: None,
            state_detail: Some(SIGN_IN_UNKNOWN.into()),
            sensitive_env_set,
            keyring_locked: false,
            keyring_probed,
        },
        None => ProbeResult {
            confirmed_by: None,
            account: None,
            installed: true,
            state: spec.unknown_signin_state(),
            version,
            signed_in_as: None,
            state_detail: None,
            sensitive_env_set,
            keyring_locked: signin_locked,
            keyring_probed,
        },
    }
}

/// Minimum supported `(major, minor, patch)` version for known harness kinds.
pub fn min_supported_version(kind: HarnessKind) -> Option<(u64, u64, u64)> {
    factory::describe(kind).min_version
}

/// Runs `<program> --version` with a short timeout, scrubbing internal MCP and
/// parent harness environment variables, and parses a clean version string.
fn probe_program_version(
    kind: HarnessKind,
    program: &Path,
    args: &[String],
    env: &[(String, String)],
) -> Option<String> {
    use crate::mcp;

    let spec = factory::describe(kind);
    let mut worker = {
        let mut attempts = 0;
        loop {
            let mut cmd = Command::new(program);
            cmd.args(args)
                .arg("--version")
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            for key in [
                mcp::ENV_MCP_SOCKET,
                mcp::ENV_MCP_AUTH,
                mcp::ENV_MCP_SESSION,
                mcp::ENV_MCP_META_SESSION_KEY,
                crate::actions::ENV_THREAD_ID,
            ] {
                cmd.env_remove(key);
            }
            for key in spec.version_probe_scrub_inherited_env {
                cmd.env_remove(key);
            }
            for (k, v) in env {
                if matches!(
                    k.as_str(),
                    mcp::ENV_MCP_SOCKET | mcp::ENV_MCP_AUTH | mcp::ENV_MCP_SESSION | mcp::ENV_MCP_META_SESSION_KEY
                ) || (!spec.version_probe_keep_configured_env.contains(&k.as_str())
                    && spec.version_probe_scrub_inherited_env.contains(&k.as_str()))
                {
                    continue;
                }
                cmd.env(k, v);
            }
            match crate::sys::WorkerChild::spawn(cmd) {
                Ok(w) => break w,
                Err(e) if e.raw_os_error() == Some(libc::ETXTBSY) && attempts < 10 => {
                    attempts += 1;
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(_) => return None,
            }
        }
    };
    let stdout = worker.child().stdout.take();
    let stderr = worker.child().stderr.take();
    let (status, out_text, err_text) = std::thread::scope(|scope| {
        let out_handle = scope.spawn(move || {
            let mut buf = Vec::new();
            if let Some(s) = stdout {
                let _ = s.take(MAX_VERSION_BYTES as u64).read_to_end(&mut buf);
            }
            String::from_utf8_lossy(&buf).into_owned()
        });
        let err_handle = scope.spawn(move || {
            let mut buf = Vec::new();
            if let Some(s) = stderr {
                let _ = s.take(MAX_VERSION_BYTES as u64).read_to_end(&mut buf);
            }
            String::from_utf8_lossy(&buf).into_owned()
        });
        let status = worker.finish(VERSION_TIMEOUT);
        let out_text = out_handle.join().unwrap_or_default();
        let err_text = err_handle.join().unwrap_or_default();
        (status, out_text, err_text)
    });
    if !status.is_some_and(|s| s.success()) {
        return None;
    }
    let out = if out_text.trim().is_empty() { err_text } else { out_text };
    extract_version_string(&out)
}

/// Extracts a version token (e.g. `"2.4.5"` from `"opencode v2.4.5"` or
/// `"2.1.12 (Claude Code)"`), falling back to the first non-empty line.
pub fn extract_version_string(output: &str) -> Option<String> {
    let first_line = output.lines().map(str::trim).find(|l| !l.is_empty())?;
    for token in first_line.split_whitespace() {
        let trimmed = token.trim_matches(|c: char| matches!(c, '(' | ')' | ',' | ';'));
        let candidate = trimmed
            .strip_prefix('v')
            .or_else(|| trimmed.strip_prefix('V'))
            .unwrap_or(trimmed);
        if parse_semver(candidate).is_some() {
            return Some(candidate.to_string());
        }
    }
    let truncated: String = first_line.chars().take(64).collect();
    (!truncated.is_empty()).then_some(truncated)
}

/// Results a background probe has ready.
#[derive(Debug)]
pub enum ProbeBatchResults {
    /// Full probe results (including version and sign-in checks).
    Full(HashMap<String, ProbeResult>),
    /// Keyring-only refresh results (no harness programs were started).
    KeyringOnly(HashMap<String, KeyringProbe>),
}

/// Results delivered from the background probe threads to Lever's `poll(2)` loop.
/// A full probe delivers each instance as its check ends.
#[derive(Debug)]
pub struct ProbeBatch {
    pub generation: u64,
    pub results: ProbeBatchResults,
    /// Whether this generation has nothing more to deliver.
    pub finished: bool,
}

#[derive(Clone)]
struct ProbeOutbox {
    generation: u64,
    pending: Arc<Mutex<Option<ProbeBatch>>>,
    wake: WakeSender,
}

impl ProbeOutbox {
    fn deliver(&self, results: ProbeBatchResults, finished: bool) {
        if let Ok(mut pending) = self.pending.lock() {
            match (pending.as_mut(), results) {
                (
                    Some(ProbeBatch {
                        results: ProbeBatchResults::Full(held),
                        finished: held_finished,
                        ..
                    }),
                    ProbeBatchResults::Full(more),
                ) => {
                    held.extend(more);
                    *held_finished |= finished;
                }
                (_, results) => {
                    *pending = Some(ProbeBatch {
                        generation: self.generation,
                        results,
                        finished,
                    });
                }
            }
        }
        self.wake.wake();
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ProbeMode {
    Full,
    KeyringOnly,
}

fn probe_side_by_side(prober: &dyn InstanceProber, instances: &[HarnessInstanceConfig], outbox: &ProbeOutbox) {
    std::thread::scope(|scope| {
        for inst in instances {
            scope.spawn(|| {
                let result = HashMap::from([(inst.id.clone(), prober.probe(inst))]);
                outbox.deliver(ProbeBatchResults::Full(result), false);
            });
        }
    });
}

/// Non-blocking runner for [`InstanceProber`] integrated with Lever's
/// `poll(2)` loop over a self-pipe.
pub struct ProbeRunner {
    prober: Arc<dyn InstanceProber>,
    wake: WakePipe,
    pending: Arc<Mutex<Option<ProbeBatch>>>,
    next_gen: u64,
    in_flight_gen: Option<u64>,
    awaiting_full: HashSet<String>,
    queued: Option<(ProbeMode, Vec<HarnessInstanceConfig>)>,
}

impl ProbeRunner {
    pub fn new(prober: Box<dyn InstanceProber>) -> io::Result<Self> {
        let wake = WakePipe::new()?;
        Ok(Self {
            prober: Arc::from(prober),
            wake,
            pending: Arc::new(Mutex::new(None)),
            next_gen: 0,
            in_flight_gen: None,
            awaiting_full: HashSet::new(),
            queued: None,
        })
    }

    pub fn fd(&self) -> RawFd {
        self.wake.fd()
    }

    pub(crate) fn wake_sender(&self) -> WakeSender {
        self.wake.sender()
    }

    pub fn in_flight(&self) -> bool {
        self.in_flight_gen.is_some()
    }

    pub(crate) fn awaiting_full_generation(&self, id: &str) -> Option<u64> {
        self.in_flight_gen.filter(|_| self.awaiting_full.contains(id))
    }

    pub fn quick_probe(&self, instance: &HarnessInstanceConfig) -> ProbeResult {
        self.prober.quick_probe(instance)
    }

    pub(crate) fn account_check(
        &self,
        instance: HarnessInstanceConfig,
    ) -> impl FnOnce() -> Option<crate::harness::AccountIdentity> + Send + use<> {
        let prober = Arc::clone(&self.prober);
        move || {
            let result = prober.probe(&instance);
            if result.state == InstanceState::SignedIn && !result.keyring_locked {
                result.account
            } else {
                None
            }
        }
    }

    /// Starts probing `instances` on a background thread (or queues them if a
    /// probe is already running) and returns the generation ID of the probe
    /// that will cover them.
    pub fn request_probe(&mut self, instances: Vec<HarnessInstanceConfig>) -> u64 {
        self.enqueue_probe(ProbeMode::Full, instances)
    }

    /// Starts a keyring-only refresh on the background thread (never running
    /// harness programs) and returns its generation ID.
    pub fn request_keyring_probe(&mut self, instances: Vec<HarnessInstanceConfig>) -> u64 {
        self.enqueue_probe(ProbeMode::KeyringOnly, instances)
    }

    fn enqueue_probe(&mut self, mode: ProbeMode, instances: Vec<HarnessInstanceConfig>) -> u64 {
        self.next_gen = self.next_gen.wrapping_add(1).max(1);
        let generation = self.next_gen;
        if self.in_flight_gen.is_some() {
            match self.queued.as_mut() {
                Some((queued_mode, existing)) => {
                    if mode == ProbeMode::Full {
                        *queued_mode = ProbeMode::Full;
                    }
                    for inst in instances {
                        if let Some(pos) = existing.iter().position(|e| e.id == inst.id) {
                            existing[pos] = inst;
                        } else {
                            existing.push(inst);
                        }
                    }
                }
                None => self.queued = Some((mode, instances)),
            }
            return generation;
        }
        self.spawn_batch(generation, mode, instances);
        generation
    }

    fn spawn_batch(&mut self, generation: u64, mode: ProbeMode, instances: Vec<HarnessInstanceConfig>) {
        self.in_flight_gen = Some(generation);
        if mode == ProbeMode::Full {
            self.awaiting_full.extend(instances.iter().map(|inst| inst.id.clone()));
        }
        let prober = Arc::clone(&self.prober);
        let outbox = ProbeOutbox {
            generation,
            pending: Arc::clone(&self.pending),
            wake: self.wake.sender(),
        };
        let unstarted = outbox.clone();
        let nothing = move || match mode {
            ProbeMode::Full => ProbeBatchResults::Full(HashMap::new()),
            ProbeMode::KeyringOnly => ProbeBatchResults::KeyringOnly(HashMap::new()),
        };
        let spawned = std::thread::Builder::new()
            .name("lever-probe".to_string())
            .spawn(move || {
                let results = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match mode {
                    ProbeMode::Full => {
                        probe_side_by_side(prober.as_ref(), &instances, &outbox);
                        nothing()
                    }
                    ProbeMode::KeyringOnly => {
                        let mut out = HashMap::with_capacity(instances.len());
                        for inst in &instances {
                            out.insert(inst.id.clone(), prober.probe_keyring_only(inst));
                        }
                        ProbeBatchResults::KeyringOnly(out)
                    }
                }))
                .unwrap_or_else(|_| nothing());
                outbox.deliver(results, true);
            });
        if spawned.is_err() {
            // Notify poll loop on spawn failure so waiting callers are never stranded.
            unstarted.deliver(nothing(), true);
        }
    }

    /// Drains the wake pipe and returns the results that are ready. Once a
    /// probe has finished, starts a queued follow-up if one arrived while it ran.
    pub fn take_result(&mut self) -> Option<ProbeBatch> {
        self.wake.drain();
        let batch = self.pending.lock().ok().and_then(|mut g| g.take())?;
        if !batch.finished {
            if let ProbeBatchResults::Full(results) = &batch.results {
                for id in results.keys() {
                    self.awaiting_full.remove(id);
                }
            }
            return Some(batch);
        }
        self.in_flight_gen = None;
        self.awaiting_full.clear();
        if let Some((next_mode, next_instances)) = self.queued.take() {
            let generation = self.next_gen;
            self.spawn_batch(generation, next_mode, next_instances);
        }
        Some(batch)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn extracts_and_compares_semver_versions() {
        assert_eq!(extract_version_string("opencode v2.4.5\n"), Some("2.4.5".into()));
        assert_eq!(extract_version_string("2.1.12 (Claude Code)\n"), Some("2.1.12".into()));
        assert_eq!(extract_version_string("v1.9.0-beta.1"), Some("1.9.0-beta.1".into()));
        assert_eq!(parse_semver("2.4.5"), Some((2, 4, 5)));
        assert_eq!(parse_semver("1.9.0-beta.1"), Some((1, 9, 0)));
        let min_opencode = min_supported_version(HarnessKind::OpenCode).unwrap();
        let min_claude = min_supported_version(HarnessKind::ClaudeCode).unwrap();
        assert!(parse_semver("1.9.0").unwrap() < min_opencode);
        assert!(parse_semver("2.4.1").unwrap() >= min_opencode);
        assert!(parse_semver("2.1.284").unwrap() < min_claude);
        assert!(parse_semver("2.1.285").unwrap() >= min_claude);
        assert!(parse_semver("2.1.337").unwrap() >= min_claude);
    }

    #[test]
    fn detects_not_installed_and_unsupported_version_scripts() {
        let dir = std::env::temp_dir().join(format!(
            "crowbar-lever-probe-{}-{}",
            std::process::id(),
            crate::sys::random_hex(6)
        ));
        std::fs::create_dir_all(&dir).unwrap();

        let prober = SystemInstanceProber::default();
        let missing = HarnessInstanceConfig {
            program: dir.join("nope").to_string_lossy().into_owned(),
            ..settings::builtin_opencode()
        };
        let res = prober.probe(&missing);
        assert_eq!(res.state, InstanceState::NotInstalled);
        assert!(!res.installed);

        let old_script = dir.join("old-opencode");
        std::fs::write(&old_script, "#!/bin/sh\necho 'opencode v1.5.0'\n").unwrap();
        crate::sys::chmod(&old_script, 0o755).unwrap();
        let old_inst = HarnessInstanceConfig {
            program: old_script.to_string_lossy().into_owned(),
            config_dir: Some(dir.join("old-cfg").to_string_lossy().into_owned()),
            ..settings::builtin_opencode()
        };
        let res = prober.probe(&old_inst);
        assert_eq!(res.state, InstanceState::UnsupportedVersion);
        assert_eq!(res.version.as_deref(), Some("1.5.0"));

        let acp_script = dir.join("my-acp");
        std::fs::write(&acp_script, "#!/bin/sh\necho 'my-acp 0.3.2'\n").unwrap();
        crate::sys::chmod(&acp_script, 0o755).unwrap();
        let acp_inst = HarnessInstanceConfig {
            id: "my-acp".into(),
            kind: HarnessKind::Acp,
            name: "My ACP".into(),
            accent: "#112233".into(),
            enabled: true,
            program: acp_script.to_string_lossy().into_owned(),
            config_dir: None,
            args: Vec::new(),
            env: Default::default(),
            sensitive_env: Vec::new(),
            free_hosted_models: false,
            background_compaction: None,
            prompt_suggestions: true,
            models: Default::default(),
            watch_paths: Vec::new(),
        };
        let res = prober.probe(&acp_inst);
        assert_eq!(res.state, InstanceState::Ready);
        assert_eq!(res.version.as_deref(), Some("0.3.2"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn probes_sensitive_env_locked_and_unlocked_without_a_bus() {
        let dir = std::env::temp_dir().join(format!(
            "crowbar-lever-probe-sec-{}-{}",
            std::process::id(),
            crate::sys::random_hex(6)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("fake-oc");
        std::fs::write(&script, "#!/bin/sh\necho 'opencode v2.4.1'\n").unwrap();
        crate::sys::chmod(&script, 0o755).unwrap();

        let kr = crate::keyring::MemoryKeyring::locked();
        let prober = SystemInstanceProber::new(Arc::clone(&kr) as Arc<dyn Keyring>);
        let inst = HarnessInstanceConfig {
            id: "oc-secret".into(),
            program: script.to_string_lossy().into_owned(),
            config_dir: Some(dir.join("cfg").to_string_lossy().into_owned()),
            sensitive_env: vec!["OPENAI_API_KEY".into()],
            ..settings::builtin_opencode()
        };

        let locked = prober.probe(&inst);
        assert_eq!(locked.state, InstanceState::Locked);
        assert!(locked.keyring_locked);
        assert!(locked.sensitive_env_set.is_empty());

        kr.set_locked(false);
        let unset = prober.probe(&inst);
        assert_eq!(unset.state, InstanceState::NotSignedIn);
        assert!(!unset.keyring_locked);
        assert!(unset.sensitive_env_set.is_empty());

        kr.seed("oc-secret", "OPENAI_API_KEY", "sk-never-logged");
        let signed_in = prober.probe(&inst);
        assert_eq!(signed_in.state, InstanceState::SignedIn);
        assert!(!signed_in.keyring_locked);
        assert_eq!(signed_in.sensitive_env_set, vec!["OPENAI_API_KEY".to_string()]);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_claude_code_token_in_the_keyring_counts_as_a_sign_in() {
        let dir = std::env::temp_dir().join(format!(
            "crowbar-lever-probe-token-{}-{}",
            std::process::id(),
            crate::sys::random_hex(6)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let inst = HarnessInstanceConfig {
            config_dir: Some(dir.to_string_lossy().into_owned()),
            ..settings::builtin_claude_code()
        };
        for var in ["ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN", "CLAUDE_CODE_OAUTH_TOKEN"] {
            let set = vec![var.to_string()];
            assert!(sensitive_env_implies_signin(HarnessKind::ClaudeCode, &set), "{var}");
            assert_eq!(detect_local_signin(&inst, &set), Some(None), "{var}");
        }
        let other = vec!["SOME_OTHER_VALUE".to_string()];
        assert!(!sensitive_env_implies_signin(HarnessKind::ClaudeCode, &other));
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn next_batch(runner: &mut ProbeRunner) -> ProbeBatch {
        (0..2000)
            .find_map(|_| {
                std::thread::sleep(Duration::from_millis(5));
                runner.take_result()
            })
            .expect("the check never answered")
    }

    fn probed(batch: &ProbeBatch) -> Vec<String> {
        let ProbeBatchResults::Full(results) = &batch.results else {
            panic!("expected a full probe");
        };
        results.keys().cloned().collect()
    }

    fn finish(runner: &mut ProbeRunner) -> (u64, Vec<String>) {
        let mut ids = Vec::new();
        loop {
            let batch = next_batch(runner);
            ids.extend(probed(&batch));
            if batch.finished {
                ids.sort();
                return (batch.generation, ids);
            }
        }
    }

    #[test]
    fn queued_probe_requests_merge_by_instance_id_instead_of_dropping_earlier_instances() {
        struct SlowProber(Arc<Mutex<()>>);
        impl InstanceProber for SlowProber {
            fn probe(&self, _instance: &HarnessInstanceConfig) -> ProbeResult {
                drop(self.0.lock().unwrap());
                ProbeResult {
                    confirmed_by: None,
                    account: None,
                    installed: true,
                    state: InstanceState::Ready,
                    version: None,
                    signed_in_as: None,
                    state_detail: None,
                    sensitive_env_set: Vec::new(),
                    keyring_locked: false,
                    keyring_probed: true,
                }
            }
        }
        let gate = Arc::new(Mutex::new(()));
        let held = gate.lock().unwrap();
        let mut runner = ProbeRunner::new(Box::new(SlowProber(Arc::clone(&gate)))).unwrap();
        let a = HarnessInstanceConfig {
            id: "a".into(),
            ..settings::builtin_opencode()
        };
        let b = HarnessInstanceConfig {
            id: "b".into(),
            ..settings::builtin_opencode()
        };
        let c = HarnessInstanceConfig {
            id: "c".into(),
            ..settings::builtin_opencode()
        };

        let g1 = runner.request_probe(vec![a.clone()]);
        let _g2 = runner.request_probe(vec![a.clone(), b.clone()]);
        let g3 = runner.request_probe(vec![c.clone()]);
        assert_eq!(runner.queued.as_ref().map(|(_, v)| v.len()), Some(3));

        drop(held);
        assert_eq!(finish(&mut runner), (g1, vec!["a".to_string()]));
        assert_eq!(finish(&mut runner), (g3, ["a", "b", "c"].map(String::from).to_vec()));
    }

    #[test]
    fn each_harness_is_delivered_when_its_own_check_ends() {
        struct Gated(Arc<Mutex<()>>);
        impl InstanceProber for Gated {
            fn probe(&self, instance: &HarnessInstanceConfig) -> ProbeResult {
                if instance.id == "slow" {
                    drop(self.0.lock().unwrap());
                }
                probe_instance(instance, &LockedKeyring, false)
            }
        }
        let instances = ["slow", "quick"].map(|id| HarnessInstanceConfig {
            id: id.into(),
            ..settings::builtin_opencode()
        });
        let gate = Arc::new(Mutex::new(()));
        let held = gate.lock().unwrap();
        let mut runner = ProbeRunner::new(Box::new(Gated(Arc::clone(&gate)))).unwrap();
        let generation = runner.request_probe(instances.into());
        let first = next_batch(&mut runner);
        assert!(!first.finished && runner.in_flight());
        assert_eq!(probed(&first), ["quick"]);
        assert_eq!(runner.awaiting_full_generation("slow"), Some(generation));
        assert_eq!(runner.awaiting_full_generation("quick"), None);
        drop(held);
        assert_eq!(finish(&mut runner), (generation, vec!["slow".to_string()]));
        assert!(!runner.in_flight());
        assert_eq!(runner.awaiting_full_generation("slow"), None);
    }

    #[test]
    fn version_probe_scrubs_mcp_secrets_and_claude_parent_vars() {
        let dir = std::env::temp_dir().join(format!("crowbar-ver-probe-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let script = dir.join("fake-claude");
        std::fs::write(
            &script,
            "#!/bin/sh\nif [ -n \"${CROWBAR_MCP_AUTH:-}\" ] || [ -n \"${CLAUDECODE:-}\" ]; then exit 2; fi\necho \"2.1.337 (Claude Code)\"\n",
        )
        .unwrap();
        let mut perms = std::fs::metadata(&script).unwrap().permissions();
        perms.set_mode(0o700);
        std::fs::set_permissions(&script, perms).unwrap();

        let env = vec![
            (crate::mcp::ENV_MCP_AUTH.to_string(), "leaked-secret".to_string()),
            ("CLAUDECODE".to_string(), "1".to_string()),
        ];
        let ver = probe_program_version(HarnessKind::ClaudeCode, &script, &[], &env);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(ver.as_deref(), Some("2.1.337"));
    }
}
