//! Harness instance readiness probing (ADR 0062).
//!
//! Determines each configured instance's state (`off`, `not-installed`,
//! `not-signed-in`, `signed-in`, `ready`, `unsupported-version`), its program
//! version, and who is signed in where the harness exposes it, without ever
//! blocking Lever's `poll(2)` loop or leaving a harness process running.

use crate::keyring::{KEYRING_LOCKED_DETAIL, Keyring, KeyringStatus, LockedKeyring};
use crate::opencode;
use crate::settings;
use crowbar_ipc::protocol::{HarnessInstanceConfig, HarnessKind, InstanceState};
use rusqlite::{Connection, OpenFlags};
use std::collections::HashMap;
use std::io::{self, Read};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Oldest OpenCode version Lever supports.
pub const MIN_OPENCODE_VERSION: (u64, u64, u64) = (2, 0, 0);
/// Oldest Claude Code version Lever supports (`2.1.49` effort levels, `2.1.111`
/// `auto` mode without opt-in flag & `xhigh`, `<=2.1.144` `apply_flag_settings`,
/// `2.1.211` `forwardSubagentText`, `2.1.285` background subagent `can_use_tool`
/// stdio routing).
pub const MIN_CLAUDE_CODE_VERSION: (u64, u64, u64) = (2, 1, 285);
/// Maximum time a `--version` check may run before Lever terminates it.
const VERSION_TIMEOUT: Duration = Duration::from_secs(2);
/// Maximum bytes read from a `--version` probe.
const MAX_VERSION_BYTES: usize = 4096;

/// Provider API key environment variables recognized by OpenCode.
const OPENCODE_API_KEY_VARS: &[&str] = &[
    "OPENCODE_API_KEY",
    "OPENAI_API_KEY",
    "ANTHROPIC_API_KEY",
    "OPENROUTER_API_KEY",
    "GEMINI_API_KEY",
    "GOOGLE_GENERATIVE_AI_API_KEY",
    "XAI_API_KEY",
    "MISTRAL_API_KEY",
    "GROQ_API_KEY",
    "DEEPSEEK_API_KEY",
    "AZURE_OPENAI_API_KEY",
    "AWS_ACCESS_KEY_ID",
    "AWS_BEARER_TOKEN_BEDROCK",
];

/// Environment variables that sign Claude Code in on their own: an API key,
/// a bearer token for a gateway, or a long-lived token from `claude
/// setup-token`. Lever's account probe runs without the instance's sensitive
/// values, so one of these set in the keyring counts as a sign-in.
const CLAUDE_CODE_SIGNIN_VARS: &[&str] = &["ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN", "CLAUDE_CODE_OAUTH_TOKEN"];

fn claude_code_signin_var_set(sensitive_env_set: &[String]) -> bool {
    sensitive_env_set
        .iter()
        .any(|k| CLAUDE_CODE_SIGNIN_VARS.contains(&k.as_str()))
}

/// Outcome of probing one harness instance.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProbeResult {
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
    if instance.sensitive_env.is_empty() {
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
    match instance.kind {
        HarnessKind::OpenCode => detect_opencode_signin(&env, sensitive_env_set),
        HarnessKind::ClaudeCode => detect_claude_code_signin(&env, sensitive_env_set),
        HarnessKind::Acp => None,
    }
}

/// Returns whether an instance's set sensitive environment variables satisfy
/// its provider API key check without spawning any subprocesses.
pub(crate) fn sensitive_env_implies_signin(kind: HarnessKind, sensitive_env_set: &[String]) -> bool {
    match kind {
        HarnessKind::OpenCode => sensitive_env_set
            .iter()
            .any(|k| OPENCODE_API_KEY_VARS.contains(&k.as_str())),
        HarnessKind::ClaudeCode => claude_code_signin_var_set(sensitive_env_set),
        HarnessKind::Acp => false,
    }
}

fn probe_instance(instance: &HarnessInstanceConfig, keyring: &dyn Keyring, run_version: bool) -> ProbeResult {
    let env = settings::effective_env(instance);
    let program_path = resolve_executable(&instance.program, &env);
    let should_probe_version = run_version && (instance.kind != HarnessKind::Acp || instance.args.is_empty());
    let KeyringProbe {
        sensitive_env_set,
        keyring_locked,
        locked_detail,
        keyring_probed,
        local_signin: _,
    } = probe_keyring(instance, keyring, run_version);

    if !instance.enabled {
        let version = if should_probe_version {
            program_path
                .as_deref()
                .and_then(|p| probe_program_version(instance.kind, p, &env))
        } else {
            None
        };
        return ProbeResult {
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

    let version = if should_probe_version {
        probe_program_version(instance.kind, &program_path, &env)
    } else {
        None
    };

    if let Some(ref ver_str) = version
        && let Some(min) = min_supported_version(instance.kind)
        && let Some(parsed) = parse_semver(ver_str)
        && parsed < min
    {
        return ProbeResult {
            installed: true,
            state: InstanceState::UnsupportedVersion,
            version: Some(ver_str.clone()),
            signed_in_as: None,
            state_detail: Some(format!(
                "Version {ver_str} is older than Lever supports (requires {}.{}.{} or newer).",
                min.0, min.1, min.2
            )),
            sensitive_env_set,
            keyring_locked,
            keyring_probed,
        };
    }

    if !instance.sensitive_env.is_empty() && keyring_locked {
        return ProbeResult {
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

    match instance.kind {
        HarnessKind::Acp => ProbeResult {
            installed: true,
            state: InstanceState::Ready,
            version,
            signed_in_as: None,
            state_detail: None,
            sensitive_env_set,
            keyring_locked: false,
            keyring_probed,
        },
        HarnessKind::OpenCode => match detect_opencode_signin(&env, &sensitive_env_set) {
            Some(who) => ProbeResult {
                installed: true,
                state: InstanceState::SignedIn,
                version,
                signed_in_as: who,
                state_detail: None,
                sensitive_env_set,
                keyring_locked: false,
                keyring_probed,
            },
            None => ProbeResult {
                installed: true,
                state: InstanceState::NotSignedIn,
                version,
                signed_in_as: None,
                state_detail: None,
                sensitive_env_set,
                keyring_locked: false,
                keyring_probed,
            },
        },
        HarnessKind::ClaudeCode => {
            if run_version
                && let Some(probe) = crate::claude::probe::probe_claude_account(
                    &program_path,
                    &instance.args,
                    &env,
                    Duration::from_secs(8),
                )
            {
                let effective_version = version.clone().or(probe.version);
                if let Some(ref ver_str) = effective_version
                    && let Some(parsed) = parse_semver(ver_str)
                    && parsed < MIN_CLAUDE_CODE_VERSION
                {
                    return ProbeResult {
                        installed: true,
                        state: InstanceState::UnsupportedVersion,
                        version: Some(ver_str.clone()),
                        signed_in_as: None,
                        state_detail: Some(format!(
                            "Version {ver_str} is older than Lever supports (requires {}.{}.{} or newer).",
                            MIN_CLAUDE_CODE_VERSION.0, MIN_CLAUDE_CODE_VERSION.1, MIN_CLAUDE_CODE_VERSION.2
                        )),
                        sensitive_env_set,
                        keyring_locked: false,
                        keyring_probed,
                    };
                }
                if probe.authenticated {
                    return ProbeResult {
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
                if claude_code_signin_var_set(&sensitive_env_set) {
                    return ProbeResult {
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
            match detect_claude_code_signin(&env, &sensitive_env_set) {
                Some(who) => ProbeResult {
                    installed: true,
                    state: InstanceState::SignedIn,
                    version,
                    signed_in_as: who,
                    state_detail: None,
                    sensitive_env_set,
                    keyring_locked: false,
                    keyring_probed,
                },
                None => ProbeResult {
                    installed: true,
                    state: InstanceState::NotSignedIn,
                    version,
                    signed_in_as: None,
                    state_detail: None,
                    sensitive_env_set,
                    keyring_locked: false,
                    keyring_probed,
                },
            }
        }
    }
}

/// Minimum supported `(major, minor, patch)` version for known harness kinds.
pub fn min_supported_version(kind: HarnessKind) -> Option<(u64, u64, u64)> {
    match kind {
        HarnessKind::OpenCode => Some(MIN_OPENCODE_VERSION),
        HarnessKind::ClaudeCode => Some(MIN_CLAUDE_CODE_VERSION),
        HarnessKind::Acp => None,
    }
}

/// Resolves `program` (expanding `~/` or searching `PATH`) and returns its
/// path if it exists as an executable regular file.
pub fn resolve_executable(program: &str, env: &[(String, String)]) -> Option<PathBuf> {
    let expanded = settings::expand_tilde(program);
    if expanded.components().count() > 1 || expanded.is_absolute() {
        return is_executable_file(&expanded).then_some(expanded);
    }
    let path_var = env
        .iter()
        .rev()
        .find(|(k, _)| k == "PATH")
        .map(|(_, v)| v.clone())
        .or_else(|| std::env::var("PATH").ok())?;
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(&expanded);
        if is_executable_file(&candidate) {
            return Some(candidate);
        }
    }
    None
}

fn is_executable_file(path: &Path) -> bool {
    std::fs::metadata(path)
        .map(|m| m.is_file() && (m.permissions().mode() & 0o111 != 0))
        .unwrap_or(false)
}

/// Runs `<program> --version` with a short timeout, scrubbing internal MCP and
/// parent harness environment variables, and parses a clean version string.
fn probe_program_version(kind: HarnessKind, program: &Path, env: &[(String, String)]) -> Option<String> {
    use crate::claude::transport::SCRUBBED_CLAUDE_ENV;
    use crate::mcp;

    let mut worker = {
        let mut attempts = 0;
        loop {
            let mut cmd = Command::new(program);
            cmd.arg("--version")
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
            if kind == HarnessKind::ClaudeCode {
                for key in SCRUBBED_CLAUDE_ENV {
                    cmd.env_remove(key);
                }
            }
            for (k, v) in env {
                if matches!(
                    k.as_str(),
                    mcp::ENV_MCP_SOCKET | mcp::ENV_MCP_AUTH | mcp::ENV_MCP_SESSION | mcp::ENV_MCP_META_SESSION_KEY
                ) || (kind == HarnessKind::ClaudeCode
                    && k != "CLAUDE_CONFIG_DIR"
                    && SCRUBBED_CLAUDE_ENV.contains(&k.as_str()))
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
    // Fall back to a bounded first line when the program outputs a non-semver
    // version string.
    let truncated: String = first_line.chars().take(64).collect();
    (!truncated.is_empty()).then_some(truncated)
}

/// Parses a `MAJOR.MINOR[.PATCH]` prefix from a version string.
pub fn parse_semver(s: &str) -> Option<(u64, u64, u64)> {
    let s = s.trim();
    let s = s.strip_prefix('v').or_else(|| s.strip_prefix('V')).unwrap_or(s);
    let core = s.split(['-', '+']).next().unwrap_or(s);
    let mut parts = core.split('.');
    let major: u64 = parts.next()?.parse().ok()?;
    let minor: u64 = parts.next()?.parse().ok()?;
    let patch: u64 = match parts.next() {
        Some(p) => p.parse().ok()?,
        None => 0,
    };
    Some((major, minor, patch))
}

/// Checks whether an OpenCode instance has any configured sign-in or provider
/// without starting OpenCode or creating its database.
///
/// Returns `Some(signed_in_as)` when signed in / configured, or `None` when
/// not signed in.
fn detect_opencode_signin(env: &[(String, String)], sensitive_env_set: &[String]) -> Option<Option<String>> {
    // 1. Check OpenCode's SQLite database read-only when it already exists.
    if let Some(db_path) = opencode::database_path(env)
        && db_path.is_file()
        && let Ok(conn) = Connection::open_with_flags(
            &db_path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
    {
        // Try reading account email/name first (OpenCode 2.4.x).
        if let Ok(mut stmt) = conn.prepare("SELECT email FROM account WHERE email IS NOT NULL AND email <> '' LIMIT 1")
            && let Ok(email) = stmt.query_row([], |r| r.get::<_, String>(0))
        {
            return Some(Some(email));
        }
        for table in ["credential", "account"] {
            let query = format!("SELECT 1 FROM {table} LIMIT 1");
            if let Ok(mut stmt) = conn.prepare(&query)
                && stmt.query_row([], |r| r.get::<_, i64>(0)).is_ok()
            {
                return Some(None);
            }
        }
    }

    // 2. Check legacy `auth.json` in OpenCode's data directory.
    if let Some(data_dir) = opencode::data_dir(env) {
        let auth_json = data_dir.join("auth.json");
        if let Ok(raw) = std::fs::read_to_string(&auth_json)
            && let Ok(serde_json::Value::Object(map)) = serde_json::from_str(&raw)
            && !map.is_empty()
        {
            return Some(None);
        }
    }

    // 3. Check configured providers in `opencode.json` / `opencode.jsonc` /
    //    `OPENCODE_CONFIG`.
    let docs = opencode::person_settings(env, None);
    for doc in &docs {
        if let Some(serde_json::Value::Object(providers)) = doc.get("provider")
            && !providers.is_empty()
        {
            return Some(None);
        }
    }

    // 4. Check standard provider API key environment variables (sensitive
    //    keys set in the unlocked keyring, explicit on the instance, or
    //    inherited by Lever).
    for &key in OPENCODE_API_KEY_VARS {
        if sensitive_env_set.iter().any(|k| k == key) {
            return Some(None);
        }
        let found = env
            .iter()
            .rev()
            .find(|(k, _)| k == key)
            .map(|(_, v)| !v.trim().is_empty())
            .unwrap_or_else(|| std::env::var(key).is_ok_and(|v| !v.trim().is_empty()));
        if found {
            return Some(None);
        }
    }

    None
}

/// Lightweight filesystem check for Claude Code sign-in used for quick startup
/// probes or when `<program>` cannot run the `initialize` probe directly.
fn detect_claude_code_signin(env: &[(String, String)], sensitive_env_set: &[String]) -> Option<Option<String>> {
    let explicit_config_dir = env
        .iter()
        .rev()
        .find(|(k, _)| k == "CLAUDE_CONFIG_DIR")
        .map(|(_, v)| PathBuf::from(v))
        .filter(|p| !p.as_os_str().is_empty());
    let home_dir = env
        .iter()
        .rev()
        .find(|(k, _)| k == "HOME")
        .map(|(_, v)| PathBuf::from(v))
        .or_else(|| std::env::var_os("HOME").map(PathBuf::from));

    let email = {
        let state_json = explicit_config_dir
            .as_ref()
            .map(|d| d.join(".claude.json"))
            .or_else(|| home_dir.as_ref().map(|h| h.join(".claude.json")));
        state_json
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
            .and_then(|v| {
                v.get("oauthAccount")
                    .and_then(|a| a.get("emailAddress").or_else(|| a.get("email")))
                    .and_then(serde_json::Value::as_str)
                    .and_then(crate::claude::format::sanitize_account_label)
            })
    };

    let has_signin_var = claude_code_signin_var_set(sensitive_env_set)
        || CLAUDE_CODE_SIGNIN_VARS.iter().any(|key| {
            env.iter()
                .rev()
                .find(|(k, _)| k == key)
                .map(|(_, v)| !v.trim().is_empty())
                .unwrap_or_else(|| std::env::var(key).is_ok_and(|v| !v.trim().is_empty()))
        });
    if has_signin_var {
        return Some(email);
    }

    let creds_dir = explicit_config_dir.or_else(|| home_dir.map(|h| h.join(".claude")));
    if let Some(dir) = creds_dir {
        let creds = dir.join(".credentials.json");
        if let Ok(raw) = std::fs::read_to_string(&creds)
            && let Ok(serde_json::Value::Object(map)) = serde_json::from_str(&raw)
            && !map.is_empty()
        {
            return Some(email);
        }
    }
    None
}

/// Payload of a completed background probe batch.
#[derive(Debug)]
pub enum ProbeBatchResults {
    /// Full probe results (including version and sign-in checks).
    Full(HashMap<String, ProbeResult>),
    /// Keyring-only refresh results (no harness programs were started).
    KeyringOnly(HashMap<String, KeyringProbe>),
}

/// Result batch delivered from the background probe thread to Lever's `poll(2)` loop.
#[derive(Debug)]
pub struct ProbeBatch {
    pub generation: u64,
    pub results: ProbeBatchResults,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ProbeMode {
    Full,
    KeyringOnly,
}

/// Non-blocking runner for [`InstanceProber`] integrated with Lever's
/// `poll(2)` loop over a self-pipe.
pub struct ProbeRunner {
    prober: Arc<dyn InstanceProber>,
    read_fd: OwnedFd,
    write_fd: Arc<OwnedFd>,
    pending: Arc<Mutex<Option<ProbeBatch>>>,
    next_gen: u64,
    in_flight_gen: Option<u64>,
    queued: Option<(ProbeMode, Vec<HarnessInstanceConfig>)>,
}

impl ProbeRunner {
    pub fn new(prober: Box<dyn InstanceProber>) -> io::Result<Self> {
        let mut fds = [0 as RawFd; 2];
        // SAFETY: `fds` is a valid two-element array for `pipe2`.
        if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_NONBLOCK | libc::O_CLOEXEC) } != 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `pipe2` returned two owned descriptors.
        let read_fd = unsafe { OwnedFd::from_raw_fd(fds[0]) };
        let write_fd = Arc::new(unsafe { OwnedFd::from_raw_fd(fds[1]) });
        Ok(Self {
            prober: Arc::from(prober),
            read_fd,
            write_fd,
            pending: Arc::new(Mutex::new(None)),
            next_gen: 0,
            in_flight_gen: None,
            queued: None,
        })
    }

    pub fn fd(&self) -> RawFd {
        self.read_fd.as_raw_fd()
    }

    pub fn in_flight(&self) -> bool {
        self.in_flight_gen.is_some()
    }

    pub fn quick_probe(&self, instance: &HarnessInstanceConfig) -> ProbeResult {
        self.prober.quick_probe(instance)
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
        let prober = Arc::clone(&self.prober);
        let pending = Arc::clone(&self.pending);
        let write_fd = Arc::clone(&self.write_fd);
        let spawned = std::thread::Builder::new()
            .name("lever-probe".to_string())
            .spawn(move || {
                let results = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match mode {
                    ProbeMode::Full => {
                        let mut out = HashMap::with_capacity(instances.len());
                        for inst in &instances {
                            out.insert(inst.id.clone(), prober.probe(inst));
                        }
                        ProbeBatchResults::Full(out)
                    }
                    ProbeMode::KeyringOnly => {
                        let mut out = HashMap::with_capacity(instances.len());
                        for inst in &instances {
                            out.insert(inst.id.clone(), prober.probe_keyring_only(inst));
                        }
                        ProbeBatchResults::KeyringOnly(out)
                    }
                }))
                .unwrap_or_else(|_| match mode {
                    ProbeMode::Full => ProbeBatchResults::Full(HashMap::new()),
                    ProbeMode::KeyringOnly => ProbeBatchResults::KeyringOnly(HashMap::new()),
                });
                if let Ok(mut guard) = pending.lock() {
                    *guard = Some(ProbeBatch { generation, results });
                }
                let byte = 1u8;
                // SAFETY: writing one byte to an owned non-blocking pipe descriptor.
                unsafe {
                    let _ = libc::write(write_fd.as_raw_fd(), (&raw const byte).cast(), 1);
                }
            });
        if spawned.is_err() {
            // Wake the poll loop with an empty batch so callers waiting on
            // `generation` are never stranded if thread creation fails.
            if let Ok(mut guard) = self.pending.lock() {
                *guard = Some(ProbeBatch {
                    generation,
                    results: match mode {
                        ProbeMode::Full => ProbeBatchResults::Full(HashMap::new()),
                        ProbeMode::KeyringOnly => ProbeBatchResults::KeyringOnly(HashMap::new()),
                    },
                });
            }
            let byte = 1u8;
            // SAFETY: writing one byte to an owned non-blocking pipe descriptor.
            unsafe {
                let _ = libc::write(self.write_fd.as_raw_fd(), (&raw const byte).cast(), 1);
            }
        }
    }

    /// Drains the wake pipe, returns any completed batch, and starts a queued
    /// follow-up probe if one arrived while this batch ran.
    pub fn take_result(&mut self) -> Option<ProbeBatch> {
        let mut buf = [0u8; 64];
        loop {
            // SAFETY: draining an owned non-blocking pipe descriptor.
            let n = unsafe { libc::read(self.read_fd.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
            if n <= 0 {
                break;
            }
        }
        let batch = self.pending.lock().ok().and_then(|mut g| g.take())?;
        self.in_flight_gen = None;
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

    #[test]
    fn extracts_and_compares_semver_versions() {
        assert_eq!(extract_version_string("opencode v2.4.5\n"), Some("2.4.5".into()));
        assert_eq!(extract_version_string("2.1.12 (Claude Code)\n"), Some("2.1.12".into()));
        assert_eq!(extract_version_string("v1.9.0-beta.1"), Some("1.9.0-beta.1".into()));
        assert_eq!(parse_semver("2.4.5"), Some((2, 4, 5)));
        assert_eq!(parse_semver("1.9.0-beta.1"), Some((1, 9, 0)));
        assert!(parse_semver("1.9.0").unwrap() < MIN_OPENCODE_VERSION);
        assert!(parse_semver("2.4.1").unwrap() >= MIN_OPENCODE_VERSION);
        assert!(parse_semver("2.1.284").unwrap() < MIN_CLAUDE_CODE_VERSION);
        assert!(parse_semver("2.1.285").unwrap() >= MIN_CLAUDE_CODE_VERSION);
        assert!(parse_semver("2.1.337").unwrap() >= MIN_CLAUDE_CODE_VERSION);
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

    #[test]
    fn queued_probe_requests_merge_by_instance_id_instead_of_dropping_earlier_instances() {
        struct SlowProber(Arc<std::sync::Barrier>);
        impl InstanceProber for SlowProber {
            fn probe(&self, _instance: &HarnessInstanceConfig) -> ProbeResult {
                self.0.wait();
                ProbeResult {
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
        let barrier = Arc::new(std::sync::Barrier::new(2));
        let mut runner = ProbeRunner::new(Box::new(SlowProber(Arc::clone(&barrier)))).unwrap();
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

        let _g1 = runner.request_probe(vec![a.clone()]);
        // While g1 is blocked in SlowProber, queue [a, b] and then [c]; all three must run.
        let _g2 = runner.request_probe(vec![a.clone(), b.clone()]);
        let g3 = runner.request_probe(vec![c.clone()]);
        assert_eq!(runner.queued.as_ref().map(|(_, v)| v.len()), Some(3));

        // Release g1, take g1 (which starts the merged batch), then release the 3 probes in the merged batch.
        barrier.wait();
        let mut got1 = None;
        for _ in 0..100 {
            if let Some(batch) = runner.take_result() {
                got1 = Some(batch);
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(got1.is_some());
        for _ in 0..3 {
            barrier.wait();
        }
        let mut got2 = None;
        for _ in 0..100 {
            if let Some(batch) = runner.take_result() {
                got2 = Some(batch);
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let batch = got2.expect("merged queued batch finished");
        assert_eq!(batch.generation, g3);
        let ProbeBatchResults::Full(results) = batch.results else {
            panic!("expected Full probe batch");
        };
        assert!(results.contains_key("a"));
        assert!(results.contains_key("b"));
        assert!(results.contains_key("c"));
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

        // Even if an instance's env carries CROWBAR_MCP_AUTH or CLAUDECODE, probe_program_version scrubs it.
        let env = vec![
            (crate::mcp::ENV_MCP_AUTH.to_string(), "leaked-secret".to_string()),
            ("CLAUDECODE".to_string(), "1".to_string()),
        ];
        let ver = probe_program_version(HarnessKind::ClaudeCode, &script, &env);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(ver.as_deref(), Some("2.1.337"));
    }
}
