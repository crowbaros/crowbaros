//! Lever's harness-instance settings file (`~/.config/crowbaros/lever.json`)
//! and live `inotify` watcher (ADR 0062).
//!
//! Holds the configured harness instances and the start for new threads, and
//! nothing secret. With no file on disk Lever behaves as on a fresh install:
//! OpenCode at Base's path and on, Claude Code listed and off. A file that
//! cannot be read or fails validation leaves the last good settings in place
//! and records why.

use crate::harness::{self, HarnessConfig, HarnessDialect};
use crate::sys;
use crate::watcher::{StoreWatcher, WatchSpec};
use crowbar_ipc::protocol::{
    HarnessInstanceConfig, HarnessKind, InstanceModelsConfig, NewThreadStart, SecretValue, TitleModel,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::fs::OpenOptions;
use std::io::{ErrorKind, Read, Write};
use std::os::fd::RawFd;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

/// Fixed instance ID for the built-in OpenCode harness (ADR 0062).
pub const OPENCODE_INSTANCE_ID: &str = "opencode";
/// Fixed instance ID for the built-in Claude Code harness (ADR 0062).
pub const CLAUDE_CODE_INSTANCE_ID: &str = "claude-code";
/// Base's bundled OpenCode binary path.
pub const BASE_OPENCODE_PROGRAM: &str = "/usr/local/bin/opencode";
/// Default Claude Code binary path installed by its recipe (`claude-code.toml`).
pub const DEFAULT_CLAUDE_CODE_PROGRAM: &str = "~/.local/bin/claude";
/// Default accent colour for OpenCode (CrowbarOS Ice).
pub const DEFAULT_OPENCODE_ACCENT: &str = "#49D7E8";
/// Default accent colour for Claude Code.
pub const DEFAULT_CLAUDE_CODE_ACCENT: &str = "#D97757";
/// Default accent colour for generic ACP commands.
pub const DEFAULT_ACP_ACCENT: &str = "#6D8191";
/// Current schema version of `lever.json`.
pub const SETTINGS_VERSION: u32 = 1;
/// Hard ceiling on settings file size so a malformed file cannot exhaust memory.
const MAX_SETTINGS_BYTES: usize = 1024 * 1024;
/// Starting modes permitted for new threads.
const STARTING_MODES: [&str; 2] = ["ask-first", "full-access"];

/// Default location of Lever's settings file:
/// `$XDG_CONFIG_HOME/crowbaros/lever.json` when `XDG_CONFIG_HOME` is an
/// absolute path, otherwise `$HOME/.config/crowbaros/lever.json`.
pub fn default_settings_path() -> PathBuf {
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        let path = PathBuf::from(xdg);
        if path.is_absolute() {
            return path.join("crowbaros").join("lever.json");
        }
    }
    if let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
        let path = PathBuf::from(home);
        if path.is_absolute() {
            return path.join(".config").join("crowbaros").join("lever.json");
        }
    }
    PathBuf::from(".config/crowbaros/lever.json")
}

/// Whether `id` is one of the two fixed built-in instance IDs.
pub fn is_builtin(id: &str) -> bool {
    matches!(id, OPENCODE_INSTANCE_ID | CLAUDE_CODE_INSTANCE_ID)
}

/// Default configuration of the built-in OpenCode instance.
pub fn builtin_opencode() -> HarnessInstanceConfig {
    HarnessInstanceConfig {
        id: OPENCODE_INSTANCE_ID.to_string(),
        kind: HarnessKind::OpenCode,
        name: "OpenCode".to_string(),
        accent: DEFAULT_OPENCODE_ACCENT.to_string(),
        enabled: true,
        program: BASE_OPENCODE_PROGRAM.to_string(),
        config_dir: None,
        args: vec!["acp".to_string()],
        env: BTreeMap::new(),
        sensitive_env: Vec::new(),
        free_hosted_models: false,
        models: InstanceModelsConfig::default(),
        watch_paths: Vec::new(),
    }
}

/// Default configuration of the built-in Claude Code instance.
pub fn builtin_claude_code() -> HarnessInstanceConfig {
    HarnessInstanceConfig {
        id: CLAUDE_CODE_INSTANCE_ID.to_string(),
        kind: HarnessKind::ClaudeCode,
        name: "Claude Code".to_string(),
        accent: DEFAULT_CLAUDE_CODE_ACCENT.to_string(),
        enabled: false,
        program: DEFAULT_CLAUDE_CODE_PROGRAM.to_string(),
        config_dir: None,
        args: Vec::new(),
        env: BTreeMap::new(),
        sensitive_env: Vec::new(),
        free_hosted_models: false,
        models: InstanceModelsConfig::default(),
        watch_paths: Vec::new(),
    }
}

/// Default built-in configuration for `id`, if `id` is built in.
pub fn builtin_default(id: &str) -> Option<HarnessInstanceConfig> {
    match id {
        OPENCODE_INSTANCE_ID => Some(builtin_opencode()),
        CLAUDE_CODE_INSTANCE_ID => Some(builtin_claude_code()),
        _ => None,
    }
}

/// Built-in instances on a fresh install with no settings file.
pub fn default_instances() -> Vec<HarnessInstanceConfig> {
    vec![builtin_opencode(), builtin_claude_code()]
}

/// Default accent colour for a harness kind.
pub fn default_accent(kind: HarnessKind) -> &'static str {
    match kind {
        HarnessKind::OpenCode => DEFAULT_OPENCODE_ACCENT,
        HarnessKind::ClaudeCode => DEFAULT_CLAUDE_CODE_ACCENT,
        HarnessKind::Acp => DEFAULT_ACP_ACCENT,
    }
}

/// Expands a leading `~` or `~/` against `$HOME`.
pub fn expand_tilde(raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    if trimmed == "~"
        && let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty())
    {
        return PathBuf::from(home);
    }
    if let Some(rest) = trimmed.strip_prefix("~/")
        && let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty())
    {
        return PathBuf::from(home).join(rest);
    }
    PathBuf::from(trimmed)
}

/// OpenCode's default config directory (`$XDG_CONFIG_HOME/opencode` or
/// `$HOME/.config/opencode`).
pub fn default_opencode_config_dir() -> Option<PathBuf> {
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        let p = PathBuf::from(xdg);
        if p.is_absolute() {
            return Some(p.join("opencode"));
        }
    }
    std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(|h| PathBuf::from(h).join(".config").join("opencode"))
}

/// Builds the effective environment variables for spawning or inspecting
/// `instance`.
///
/// For an OpenCode instance with a custom `config_dir` (different from the
/// default `~/.config/opencode`), OpenCode 2.4.x stores its settings in
/// `OPENCODE_CONFIG_DIR`, its sign-in credentials and session SQLite database
/// (`opencode.db`) under `XDG_DATA_HOME/opencode`, its background server state
/// (`service.json`) under `XDG_STATE_HOME/opencode`, and caches under
/// `XDG_CACHE_HOME/opencode`. Setting all four under `config_dir` (unless
/// explicitly overridden in `instance.env`) keeps each OpenCode instance's
/// sign-in, sessions, and discovery database completely separate.
pub fn effective_env(instance: &HarnessInstanceConfig) -> Vec<(String, String)> {
    let mut env: Vec<(String, String)> = instance.env.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    let has_key = |env: &[(String, String)], key: &str| env.iter().any(|(k, _)| k == key);

    if let Some(raw_dir) = instance.config_dir.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let dir = expand_tilde(raw_dir);
        match instance.kind {
            HarnessKind::OpenCode => {
                let is_default = default_opencode_config_dir().as_deref() == Some(dir.as_path());
                if !is_default {
                    if !has_key(&env, "OPENCODE_CONFIG_DIR") {
                        env.push(("OPENCODE_CONFIG_DIR".to_string(), dir.to_string_lossy().into_owned()));
                    }
                    if !has_key(&env, "XDG_DATA_HOME") {
                        env.push((
                            "XDG_DATA_HOME".to_string(),
                            dir.join("data").to_string_lossy().into_owned(),
                        ));
                    }
                    if !has_key(&env, "XDG_STATE_HOME") {
                        env.push((
                            "XDG_STATE_HOME".to_string(),
                            dir.join("state").to_string_lossy().into_owned(),
                        ));
                    }
                    if !has_key(&env, "XDG_CACHE_HOME") {
                        env.push((
                            "XDG_CACHE_HOME".to_string(),
                            dir.join("cache").to_string_lossy().into_owned(),
                        ));
                    }
                }
            }
            HarnessKind::ClaudeCode => {
                if !has_key(&env, "CLAUDE_CONFIG_DIR") {
                    env.push(("CLAUDE_CONFIG_DIR".to_string(), dir.to_string_lossy().into_owned()));
                }
            }
            HarnessKind::Acp => {}
        }
    }

    env
}

/// Converts a `HarnessInstanceConfig` into the adapter-level `HarnessConfig`.
pub fn to_harness_config(instance: &HarnessInstanceConfig) -> HarnessConfig {
    let program = expand_tilde(&instance.program).to_string_lossy().into_owned();
    let args = match instance.kind {
        HarnessKind::OpenCode if instance.args.is_empty() => vec!["acp".to_string()],
        _ => instance.args.clone(),
    };
    let dialect = match instance.kind {
        HarnessKind::OpenCode => Some(HarnessDialect::OpenCodeAcp),
        HarnessKind::Acp => Some(HarnessDialect::GenericAcp),
        HarnessKind::ClaudeCode => Some(HarnessDialect::ClaudeCode),
    };
    let watch_paths = instance.watch_paths.iter().map(|p| expand_tilde(p)).collect();
    HarnessConfig {
        id: instance.id.clone(),
        name: instance.name.clone(),
        program,
        args,
        env: effective_env(instance),
        watch_paths,
        dialect,
    }
}

/// Converts a `HarnessInstanceConfig` into the adapter-level `HarnessConfig`
/// and overlays resolved sensitive environment values read from the keyring.
pub fn to_harness_config_with_secrets(
    instance: &HarnessInstanceConfig,
    secrets: &[(String, SecretValue)],
) -> HarnessConfig {
    let mut cfg = to_harness_config(instance);
    for (k, v) in secrets {
        cfg.env.retain(|(ek, _)| ek != k);
        cfg.env.push((k.clone(), v.as_str().to_string()));
    }
    cfg
}

/// Validates a single environment variable name.
pub fn is_valid_env_name(name: &str) -> bool {
    !name.is_empty() && !name.contains('=') && !name.contains('\0') && !has_control(name)
}

/// Whether two configs produce identical harness launch settings (so running
/// processes need not be restarted when idle).
pub fn launch_settings_equal(a: &HarnessInstanceConfig, b: &HarnessInstanceConfig) -> bool {
    a.kind == b.kind
        && a.program == b.program
        && a.config_dir == b.config_dir
        && a.args == b.args
        && a.env == b.env
        && a.sensitive_env == b.sensitive_env
        && a.free_hosted_models == b.free_hosted_models
}

/// Whether two configs produce identical discovery settings.
pub fn discovery_settings_equal(a: &HarnessInstanceConfig, b: &HarnessInstanceConfig) -> bool {
    a.enabled == b.enabled
        && a.kind == b.kind
        && a.program == b.program
        && a.config_dir == b.config_dir
        && a.args == b.args
        && a.env == b.env
        && a.sensitive_env == b.sensitive_env
        && a.watch_paths == b.watch_paths
}

fn default_version() -> u32 {
    SETTINGS_VERSION
}

/// Full contents of `~/.config/crowbaros/lever.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeverSettings {
    #[serde(default = "default_version")]
    pub version: u32,
    #[serde(default = "default_instances")]
    pub instances: Vec<HarnessInstanceConfig>,
    #[serde(default)]
    pub new_thread: NewThreadStart,
    /// Which harness instance and Model write a thread's title (ADR 0065).
    #[serde(default, skip_serializing_if = "TitleModel::is_empty")]
    pub titles: TitleModel,
}

impl Default for LeverSettings {
    fn default() -> Self {
        Self {
            version: SETTINGS_VERSION,
            instances: default_instances(),
            new_thread: NewThreadStart::default(),
            titles: TitleModel::default(),
        }
    }
}

impl LeverSettings {
    pub fn instance(&self, id: &str) -> Option<&HarnessInstanceConfig> {
        self.instances.iter().find(|i| i.id == id)
    }

    pub fn instance_mut(&mut self, id: &str) -> Option<&mut HarnessInstanceConfig> {
        self.instances.iter_mut().find(|i| i.id == id)
    }

    pub fn enabled_instances(&self) -> impl Iterator<Item = &HarnessInstanceConfig> {
        self.instances.iter().filter(|i| i.enabled)
    }
}

/// Validates an instance ID: 1..=64 ASCII `[a-zA-Z0-9_-]` starting with an
/// alphanumeric character.
pub fn is_valid_instance_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id.as_bytes()[0].is_ascii_alphanumeric()
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

fn is_valid_accent(accent: &str) -> bool {
    if accent.is_empty() {
        return true;
    }
    accent.len() == 7 && accent.starts_with('#') && accent.as_bytes()[1..].iter().all(u8::is_ascii_hexdigit)
}

fn has_control(s: &str) -> bool {
    s.chars().any(char::is_control)
}

/// Validates one harness instance configuration.
pub fn validate_instance(inst: &HarnessInstanceConfig) -> Result<(), String> {
    if !is_valid_instance_id(&inst.id) {
        return Err(format!(
            "Invalid harness instance ID {:?}: use 1-64 letters, digits, '-' or '_', starting with a letter or digit.",
            inst.id
        ));
    }
    if let Some(builtin) = builtin_default(&inst.id)
        && inst.kind != builtin.kind
    {
        return Err(format!("Built-in harness instance '{}' cannot change kind.", inst.id));
    }
    let name = inst.name.trim();
    if name.is_empty() || name.chars().count() > 80 || has_control(name) {
        return Err(format!(
            "Invalid name for harness instance '{}': expected 1-80 printable characters.",
            inst.id
        ));
    }
    if !is_valid_accent(&inst.accent) {
        return Err(format!(
            "Invalid accent colour {:?} for harness instance '{}': expected #RRGGBB.",
            inst.accent, inst.id
        ));
    }
    let program = inst.program.trim();
    if program.is_empty() || has_control(program) {
        return Err(format!(
            "Invalid program path for harness instance '{}': expected a non-empty path.",
            inst.id
        ));
    }
    if let Some(dir) = inst.config_dir.as_deref()
        && (dir.trim().is_empty() || has_control(dir))
    {
        return Err(format!(
            "Invalid config folder for harness instance '{}': expected a non-empty path or null.",
            inst.id
        ));
    }
    for arg in &inst.args {
        if arg.contains('\0') {
            return Err(format!(
                "Invalid launch argument for harness instance '{}': NUL bytes are not allowed.",
                inst.id
            ));
        }
    }
    for (k, v) in &inst.env {
        if !is_valid_env_name(k) {
            return Err(format!(
                "Invalid environment variable name {:?} for harness instance '{}'.",
                k, inst.id
            ));
        }
        if v.contains('\0') {
            return Err(format!(
                "Invalid environment variable value for '{}' on harness instance '{}'.",
                k, inst.id
            ));
        }
    }
    let mut seen_sensitive = HashSet::new();
    for k in &inst.sensitive_env {
        if !is_valid_env_name(k) {
            return Err(format!(
                "Invalid sensitive environment variable name {:?} for harness instance '{}'.",
                k, inst.id
            ));
        }
        if !seen_sensitive.insert(k.as_str()) {
            return Err(format!(
                "Duplicate sensitive environment variable '{}' on harness instance '{}'.",
                k, inst.id
            ));
        }
        if inst.env.contains_key(k) {
            return Err(format!(
                "Environment variable '{}' on harness instance '{}' cannot be both plain and sensitive.",
                k, inst.id
            ));
        }
    }
    for added in &inst.models.added {
        if added.id.trim().is_empty() || has_control(&added.id) {
            return Err(format!(
                "Invalid added Model ID {:?} on harness instance '{}'.",
                added.id, inst.id
            ));
        }
    }
    Ok(())
}

/// Validates the configured start for new threads.
pub fn validate_new_thread(nt: &NewThreadStart) -> Result<(), String> {
    if let Some(id) = nt.instance.as_deref()
        && !is_valid_instance_id(id)
    {
        return Err(format!("Invalid starting harness instance ID {id:?}."));
    }
    if let Some(model) = nt.model.as_deref()
        && (model.trim().is_empty() || has_control(model))
    {
        return Err("Invalid starting Model ID.".to_string());
    }
    if let Some(effort) = nt.effort.as_deref()
        && (effort.trim().is_empty() || has_control(effort))
    {
        return Err("Invalid starting effort.".to_string());
    }
    if let Some(mode) = nt.mode.as_deref() {
        if !harness::is_mode(mode) {
            return Err(format!("There is no mode {mode}."));
        }
        if !STARTING_MODES.contains(&mode) {
            return Err("New threads can start in ask-first or full-access.".to_string());
        }
    }
    Ok(())
}

/// Validates which harness instance and Model write titles. A Model is one
/// of an instance's, so it is named only with its instance.
pub fn validate_titles(titles: &TitleModel) -> Result<(), String> {
    if let Some(id) = titles.instance.as_deref()
        && !is_valid_instance_id(id)
    {
        return Err(format!("Invalid harness instance ID {id:?} for titles."));
    }
    if let Some(model) = titles.model.as_deref() {
        if model.trim().is_empty() || has_control(model) {
            return Err("Invalid Model ID for titles.".to_string());
        }
        if titles.instance.is_none() {
            return Err("A Model for titles is named with its harness instance.".to_string());
        }
    }
    Ok(())
}

/// Validates a complete `LeverSettings` document.
pub fn validate_settings(settings: &LeverSettings) -> Result<(), String> {
    if settings.version != SETTINGS_VERSION {
        return Err(format!(
            "Unsupported settings file version {} (expected {}).",
            settings.version, SETTINGS_VERSION
        ));
    }
    let mut ids = HashSet::new();
    for inst in &settings.instances {
        validate_instance(inst)?;
        if !ids.insert(inst.id.as_str()) {
            return Err(format!("Duplicate harness instance ID '{}'.", inst.id));
        }
    }
    validate_new_thread(&settings.new_thread)?;
    validate_titles(&settings.titles)?;
    Ok(())
}

/// Normalizes an instance's fields (trimming whitespace, filling default accent,
/// and assigning an isolated default config folder to added OpenCode instances).
pub fn normalize_instance(mut inst: HarnessInstanceConfig) -> HarnessInstanceConfig {
    inst.name = inst.name.trim().to_string();
    inst.program = inst.program.trim().to_string();
    inst.config_dir = inst.config_dir.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    if ((inst.kind == HarnessKind::OpenCode && inst.id != OPENCODE_INSTANCE_ID)
        || (inst.kind == HarnessKind::ClaudeCode && inst.id != CLAUDE_CODE_INSTANCE_ID))
        && inst.config_dir.is_none()
    {
        inst.config_dir = Some(format!("~/.config/crowbaros/harnesses/{}", inst.id));
    }
    if inst.accent.trim().is_empty() {
        inst.accent = default_accent(inst.kind).to_string();
    } else {
        inst.accent = inst.accent.trim().to_string();
    }
    if inst.kind != HarnessKind::OpenCode {
        inst.free_hosted_models = false;
    }
    inst
}

/// Ensures both built-in harness instances are present in `instances`. A
/// built-in omitted from a hand-edited settings file is restored disabled so it
/// can never disappear while respecting the author's intent not to enable it.
fn ensure_builtins_present(instances: &mut Vec<HarnessInstanceConfig>) {
    for mut builtin in default_instances() {
        if !instances.iter().any(|i| i.id == builtin.id) {
            builtin.enabled = false;
            instances.push(builtin);
        }
    }
}

/// Outcome of reading Lever's settings file from disk.
#[derive(Debug)]
pub enum ReadSettings {
    Missing,
    Loaded(LeverSettings, Vec<u8>),
    Error(String),
}

/// Reads and validates Lever's settings file without blocking on FIFOs or
/// loading unbounded files.
pub fn read_settings_file(path: &Path) -> ReadSettings {
    let file = match OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == ErrorKind::NotFound => return ReadSettings::Missing,
        Err(e) => {
            return ReadSettings::Error(format!("Could not read settings file {}: {e}", path.display()));
        }
    };
    let meta = match file.metadata() {
        Ok(m) => m,
        Err(e) => {
            return ReadSettings::Error(format!("Could not inspect settings file {}: {e}", path.display()));
        }
    };
    if !meta.is_file() {
        return ReadSettings::Error(format!("Settings path {} is not a regular file.", path.display()));
    }
    if meta.len() > MAX_SETTINGS_BYTES as u64 {
        return ReadSettings::Error(format!(
            "Settings file {} is larger than {} bytes.",
            path.display(),
            MAX_SETTINGS_BYTES
        ));
    }
    let mut raw = Vec::new();
    let mut limited = file.take((MAX_SETTINGS_BYTES + 1) as u64);
    if let Err(e) = limited.read_to_end(&mut raw) {
        return ReadSettings::Error(format!("Could not read settings file {}: {e}", path.display()));
    }
    if raw.len() > MAX_SETTINGS_BYTES {
        return ReadSettings::Error(format!(
            "Settings file {} is larger than {} bytes.",
            path.display(),
            MAX_SETTINGS_BYTES
        ));
    }
    let mut settings: LeverSettings = match serde_json::from_slice(&raw) {
        Ok(s) => s,
        Err(e) => {
            return ReadSettings::Error(format!("Settings file {} is not valid JSON: {e}", path.display()));
        }
    };
    settings.instances = settings.instances.into_iter().map(normalize_instance).collect();
    ensure_builtins_present(&mut settings.instances);
    if let Err(e) = validate_settings(&settings) {
        return ReadSettings::Error(format!("Settings file {} is invalid: {e}", path.display()));
    }
    ReadSettings::Loaded(settings, raw)
}

/// Atomically writes `settings` to `path` with mode `0600` (whole or not at
/// all). Returns the exact serialized bytes written.
pub fn write_settings_file(path: &Path, settings: &LeverSettings) -> Result<Vec<u8>, String> {
    validate_settings(settings)?;
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| format!("Settings path {} has no parent directory.", path.display()))?;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(parent)
        .map_err(|e| format!("Could not create settings directory {}: {e}", parent.display()))?;

    let mut bytes = serde_json::to_vec_pretty(settings).map_err(|e| format!("Could not serialize settings: {e}"))?;
    bytes.push(b'\n');
    if bytes.len() > MAX_SETTINGS_BYTES {
        return Err(format!(
            "Settings file {} would exceed {} bytes.",
            path.display(),
            MAX_SETTINGS_BYTES
        ));
    }

    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("lever.json");
    let tmp = parent.join(format!(".{name}.{}.{}.tmp", std::process::id(), sys::random_hex(6)));
    let write_res = (|| -> std::io::Result<()> {
        let mut file = OpenOptions::new().create_new(true).write(true).mode(0o600).open(&tmp)?;
        sys::fchmod(&file, 0o600)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        Ok(())
    })();
    if let Err(e) = write_res {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("Could not write settings file {}: {e}", path.display()));
    }
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("Could not replace settings file {}: {e}", path.display()));
    }
    Ok(bytes)
}

/// Result of reloading Lever's settings file after an `inotify` wake.
#[derive(Debug, PartialEq, Eq)]
pub enum ReloadOutcome {
    Unchanged,
    Updated,
    Error(String),
}

/// Owns Lever's active harness settings, the path to `lever.json`, the last
/// parse/read error (if any), and the `inotify` watcher for live updates.
pub struct SettingsManager {
    path: Option<PathBuf>,
    watcher: Option<StoreWatcher>,
    settings: LeverSettings,
    error: Option<String>,
    last_raw: Option<Vec<u8>>,
}

impl SettingsManager {
    /// Opens `path` as Lever's settings file, falling back to fresh-install
    /// defaults when missing (or when unreadable at startup, recording the
    /// error), and arms an `inotify` watcher on it.
    pub fn from_file(path: PathBuf) -> Self {
        let (settings, error, last_raw) = match read_settings_file(&path) {
            ReadSettings::Missing => (LeverSettings::default(), None, None),
            ReadSettings::Loaded(s, raw) => (s, None, Some(raw)),
            ReadSettings::Error(err) => (LeverSettings::default(), Some(err), None),
        };
        let watcher = build_watcher(&path);
        Self {
            path: Some(path),
            watcher,
            settings,
            error,
            last_raw,
        }
    }

    /// Creates an in-memory settings manager with no backing file (for
    /// in-process unit tests).
    pub fn in_memory(settings: LeverSettings) -> Self {
        Self {
            path: None,
            watcher: None,
            settings,
            error: None,
            last_raw: None,
        }
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    pub fn path_string(&self) -> Option<String> {
        self.path.as_ref().map(|p| p.to_string_lossy().into_owned())
    }

    pub fn watcher_fd(&self) -> Option<RawFd> {
        self.watcher.as_ref().map(StoreWatcher::fd)
    }

    pub fn settings(&self) -> &LeverSettings {
        &self.settings
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// Drains the file watcher and reloads the settings file if it changed.
    /// A bad file leaves `self.settings` (the last good settings) untouched.
    pub fn on_watcher_readable(&mut self) -> ReloadOutcome {
        let changed = self.watcher.as_mut().is_some_and(StoreWatcher::drain_changed);
        if !changed {
            return ReloadOutcome::Unchanged;
        }
        self.reload_now()
    }

    /// Re-reads the backing settings file unconditionally.
    pub fn reload_now(&mut self) -> ReloadOutcome {
        let Some(path) = self.path.as_ref() else {
            return ReloadOutcome::Unchanged;
        };
        match read_settings_file(path) {
            ReadSettings::Missing => {
                let defaults = LeverSettings::default();
                let changed = self.settings != defaults || self.error.is_some() || self.last_raw.is_some();
                self.settings = defaults;
                self.error = None;
                self.last_raw = None;
                if changed {
                    ReloadOutcome::Updated
                } else {
                    ReloadOutcome::Unchanged
                }
            }
            ReadSettings::Loaded(next, raw) => {
                if self.last_raw.as_deref() == Some(raw.as_slice()) && self.error.is_none() {
                    return ReloadOutcome::Unchanged;
                }
                let changed = self.settings != next || self.error.is_some();
                self.settings = next;
                self.error = None;
                self.last_raw = Some(raw);
                if changed {
                    ReloadOutcome::Updated
                } else {
                    ReloadOutcome::Unchanged
                }
            }
            ReadSettings::Error(err) => {
                // Keep the last good settings in place and report why.
                let changed = self.error.as_deref() != Some(err.as_str());
                self.error = Some(err.clone());
                self.last_raw = None;
                if changed {
                    ReloadOutcome::Error(err)
                } else {
                    ReloadOutcome::Unchanged
                }
            }
        }
    }

    /// Validates, atomically persists (when file-backed), and activates `next`.
    pub fn save(&mut self, mut next: LeverSettings) -> Result<(), String> {
        next.version = SETTINGS_VERSION;
        next.instances = next.instances.into_iter().map(normalize_instance).collect();
        ensure_builtins_present(&mut next.instances);
        validate_settings(&next)?;
        if let Some(path) = self.path.as_ref() {
            let raw = write_settings_file(path, &next)?;
            self.last_raw = Some(raw);
        }
        self.settings = next;
        self.error = None;
        Ok(())
    }

    /// Migrates a legacy SQLite `free_hosted_models = true` flag when no
    /// settings file exists yet.
    pub fn apply_legacy_free_models_if_no_file(&mut self, legacy_enabled: bool) {
        if self.last_raw.is_none()
            && self.error.is_none()
            && legacy_enabled
            && let Some(oc) = self.settings.instance_mut(OPENCODE_INSTANCE_ID)
        {
            oc.free_hosted_models = true;
        }
    }

    /// Migrates a legacy SQLite `default_mode` when no settings file exists yet.
    pub fn apply_legacy_default_mode_if_no_file(&mut self, legacy_mode: &str) {
        if self.last_raw.is_none()
            && self.error.is_none()
            && self.settings.new_thread.mode.is_none()
            && STARTING_MODES.contains(&legacy_mode)
            && legacy_mode != harness::STARTING_MODE
        {
            self.settings.new_thread.mode = Some(legacy_mode.to_string());
        }
    }
}

fn build_watcher(path: &Path) -> Option<StoreWatcher> {
    let parent = path.parent()?.to_path_buf();
    let name = path.file_name()?.to_str()?.to_string();
    StoreWatcher::new(vec![WatchSpec::files(parent, vec![name])])
        .ok()
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "crowbar-lever-settings-{tag}-{}-{}",
            std::process::id(),
            sys::random_hex(6)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn missing_file_gives_fresh_install_defaults() {
        let dir = temp_dir("missing");
        let path = dir.join("lever.json");
        let mgr = SettingsManager::from_file(path);
        assert!(mgr.error().is_none());
        assert_eq!(mgr.settings().instances.len(), 2);
        let oc = mgr.settings().instance(OPENCODE_INSTANCE_ID).unwrap();
        assert!(oc.enabled);
        assert_eq!(oc.program, BASE_OPENCODE_PROGRAM);
        assert_eq!(oc.args, vec!["acp"]);
        assert!(!oc.free_hosted_models);
        let cc = mgr.settings().instance(CLAUDE_CODE_INSTANCE_ID).unwrap();
        assert!(!cc.enabled);
        assert_eq!(cc.kind, HarnessKind::ClaudeCode);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn bad_file_keeps_last_good_settings_and_reports_error() {
        let dir = temp_dir("bad");
        let path = dir.join("lever.json");
        let mut mgr = SettingsManager::from_file(path.clone());
        let mut next = mgr.settings().clone();
        next.instances.push(HarnessInstanceConfig {
            id: "custom-acp".into(),
            kind: HarnessKind::Acp,
            name: "Custom".into(),
            accent: "#112233".into(),
            enabled: true,
            program: "/bin/true".into(),
            config_dir: None,
            args: Vec::new(),
            env: BTreeMap::new(),
            sensitive_env: Vec::new(),
            free_hosted_models: false,
            models: InstanceModelsConfig::default(),
            watch_paths: Vec::new(),
        });
        mgr.save(next.clone()).unwrap();
        assert_eq!(mgr.settings().instances.len(), 3);

        // Corrupt the file on disk.
        std::fs::write(&path, "{ not json").unwrap();
        let outcome = mgr.reload_now();
        assert!(matches!(outcome, ReloadOutcome::Error(_)));
        assert!(mgr.error().is_some());
        assert_eq!(mgr.settings(), &next, "last good settings stay in place");

        // Fix the file on disk.
        write_settings_file(&path, &LeverSettings::default()).unwrap();
        assert_eq!(mgr.reload_now(), ReloadOutcome::Updated);
        assert!(mgr.error().is_none());
        assert_eq!(mgr.settings().instances.len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn second_opencode_instance_isolates_config_data_state_and_cache() {
        let mut work = builtin_opencode();
        work.id = "opencode-work".into();
        work.name = "OpenCode Work".into();
        work.config_dir = Some("/tmp/opencode-work".into());
        let env = effective_env(&work);
        let map: BTreeMap<String, String> = env.into_iter().collect();
        assert_eq!(
            map.get("OPENCODE_CONFIG_DIR").map(String::as_str),
            Some("/tmp/opencode-work")
        );
        assert_eq!(
            map.get("XDG_DATA_HOME").map(String::as_str),
            Some("/tmp/opencode-work/data")
        );
        assert_eq!(
            map.get("XDG_STATE_HOME").map(String::as_str),
            Some("/tmp/opencode-work/state")
        );
        assert_eq!(
            map.get("XDG_CACHE_HOME").map(String::as_str),
            Some("/tmp/opencode-work/cache")
        );

        // Built-in OpenCode with no custom config_dir does not override XDG vars.
        let default_env = effective_env(&builtin_opencode());
        assert!(default_env.is_empty());
    }

    #[test]
    fn validation_rejects_duplicate_ids_and_bad_accent() {
        let mut s = LeverSettings::default();
        s.instances.push(builtin_opencode());
        assert!(validate_settings(&s).is_err());

        let mut bad_accent = builtin_opencode();
        bad_accent.accent = "not-a-color".into();
        assert!(validate_instance(&bad_accent).is_err());

        let mut bad_builtin_kind = builtin_opencode();
        bad_builtin_kind.kind = HarnessKind::Acp;
        assert!(validate_instance(&bad_builtin_kind).is_err());
    }

    #[test]
    fn added_opencode_gets_isolated_default_config_dir_and_omitted_builtins_stay_disabled() {
        let mut work = builtin_opencode();
        work.id = "work".into();
        work.config_dir = None;
        let normalized = normalize_instance(work);
        assert_eq!(
            normalized.config_dir.as_deref(),
            Some("~/.config/crowbaros/harnesses/work")
        );

        let dir = temp_dir("builtins");
        let path = dir.join("lever.json");
        std::fs::write(&path, r#"{"version": 1, "instances": []}"#).unwrap();
        let ReadSettings::Loaded(loaded, _) = read_settings_file(&path) else {
            panic!("expected loaded settings");
        };
        assert_eq!(loaded.instances.len(), 2);
        assert!(!loaded.instance(OPENCODE_INSTANCE_ID).unwrap().enabled);
        assert!(!loaded.instance(CLAUDE_CODE_INSTANCE_ID).unwrap().enabled);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn watcher_detects_atomic_replace_and_creation_from_missing_dir() {
        let dir = temp_dir("watch");
        let path = dir.join("nested").join("lever.json");
        let mut mgr = SettingsManager::from_file(path.clone());
        assert!(mgr.watcher_fd().is_some());
        assert_eq!(mgr.settings().instances.len(), 2);

        let mut updated = LeverSettings::default();
        updated.new_thread.mode = Some("full-access".into());
        write_settings_file(&path, &updated).unwrap();

        assert_eq!(mgr.on_watcher_readable(), ReloadOutcome::Updated);
        assert_eq!(mgr.settings().new_thread.mode.as_deref(), Some("full-access"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn discovery_settings_equal_tracks_sensitive_env_changes() {
        let a = builtin_opencode();
        let mut b = a.clone();
        assert!(discovery_settings_equal(&a, &b));
        b.sensitive_env.push("OPENAI_API_KEY".into());
        assert!(!discovery_settings_equal(&a, &b));
    }
}
