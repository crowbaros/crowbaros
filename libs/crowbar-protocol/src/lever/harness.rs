// SPDX-License-Identifier: MIT

use super::serde_helpers::{default_true, deserialize_lenient_vec, is_false};
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};

/// Lever's canonical mode IDs and their human-readable names.
pub const CANONICAL_MODES: [(&str, &str); 5] = [
    ("ask-first", "Ask first"),
    ("accept-edits", "Accept edits"),
    ("auto", "Auto"),
    ("plan", "Plan"),
    ("full-access", "Full access"),
];

/// Returns the canonical human-readable name for a built-in mode ID, if known.
pub fn canonical_mode_name(id: &str) -> Option<&'static str> {
    CANONICAL_MODES
        .iter()
        .find(|(mode_id, _)| *mode_id == id)
        .map(|(_, name)| *name)
}

/// Resolves a mode's display name: first from Lever's offered mode list, then
/// from [`canonical_mode_name`], falling back to the raw ID.
pub fn mode_name(id: &str, modes: &[ModeInfo]) -> String {
    if let Some(mode) = modes.iter().find(|m| m.id == id && !m.name.trim().is_empty()) {
        return mode.name.clone();
    }
    canonical_mode_name(id)
        .or_else(|| super::access_label(id))
        .unwrap_or(id)
        .to_string()
}

/// A mode's display name with every limit it has.
pub fn full_mode_name(id: &str) -> String {
    super::AccessMode::parse(id).map_or_else(|| mode_name(id, &[]), super::AccessMode::display_name)
}

/// Whether Lever knows what a mode allows.
pub fn is_known_mode(id: &str) -> bool {
    canonical_mode_name(id).is_some() || super::AccessMode::parse(id).is_some()
}

/// Whether two modes give the same access. Full access has another name in
/// harnesses that Lever gives their access by its parts.
pub fn same_access(one: &str, other: &str) -> bool {
    let full = |id: &str| {
        id == "full-access"
            || super::AccessMode::parse(id).is_some_and(|mode| {
                mode.writes == super::WriteScope::Unrestricted && mode.review == super::Review::Never
            })
    };
    one == other || full(one) && full(other)
}

/// Whether a thread in this mode can change files, by itself or after the
/// person allows it. A mode Lever does not know counts as one that can't.
pub fn mode_can_write(id: &str) -> bool {
    match super::AccessMode::parse(id) {
        Some(mode) => mode.writes != super::WriteScope::ReadOnly,
        None => id != "plan" && is_known_mode(id),
    }
}

/// Clamps a steered-message byte offset `at` within `whole` (already rendered
/// up to `from`), ensuring it never moves backwards or splits a UTF-8 code point.
pub fn steer_offset(whole: &str, from: usize, at: usize) -> usize {
    let clamped = at.min(whole.len());
    if clamped >= from && whole.is_char_boundary(clamped) {
        clamped
    } else {
        from
    }
}

/// The file in the person's CrowbarOS settings folder that holds Lever's
/// harness instances and what a new thread starts with.
pub const SETTINGS_FILE_NAME: &str = "lever.json";

/// Fixed instance ID for the built-in OpenCode harness.
pub const OPENCODE_INSTANCE_ID: &str = "opencode";
/// Fixed instance ID for the built-in Claude Code harness.
pub const CLAUDE_CODE_INSTANCE_ID: &str = "claude-code";

/// The program an OpenCode instance starts unless the person names another:
/// where Base installs the OpenCode it ships.
pub const DEFAULT_OPENCODE_PROGRAM: &str = "/usr/local/bin/opencode";

/// The environment variable OpenCode reads for the folder its settings are
/// in.
pub const OPENCODE_CONFIG_DIR_ENV: &str = "OPENCODE_CONFIG_DIR";

/// The environment variable Claude Code reads for the folder its settings
/// and sign-in are in.
pub const CLAUDE_CONFIG_DIR_ENV: &str = "CLAUDE_CONFIG_DIR";

/// The program a Claude Code instance starts unless the person names
/// another: where the `claude-code` recipe links it, under the person's home.
pub const DEFAULT_CLAUDE_CODE_PROGRAM: &str = "~/.local/bin/claude";

pub const ANTIGRAVITY_MODES: &[&str] = &["ask-first", "accept-edits", "auto", "plan", "full-access"];
pub const ANTIGRAVITY_INSTANCE_ID: &str = "builtin-antigravity";
pub const DEFAULT_ANTIGRAVITY_PROGRAM: &str = "agy";
pub const ANTIGRAVITY_INHERITED_ENV: &[&str] = &[
    "GEMINI_API_KEY",
    "GOOGLE_API_KEY",
    "GOOGLE_APPLICATION_CREDENTIALS",
    "GEMINI_HOME",
];

pub const CODEX_INSTANCE_ID: &str = "builtin-codex";
pub const DEFAULT_CODEX_PROGRAM: &str = "~/.local/bin/codex";
pub const CODEX_HOME_ENV: &str = "CODEX_HOME";

/// Built-in and custom harness kinds Lever recognizes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum HarnessKind {
    #[serde(rename = "opencode")]
    OpenCode,
    ClaudeCode,
    Codex,
    Antigravity,
    Acp,
}

impl HarnessKind {
    /// Every harness kind Lever recognizes, in built-in display order.
    pub const ALL: [Self; 5] = [
        Self::OpenCode,
        Self::ClaudeCode,
        Self::Codex,
        Self::Antigravity,
        Self::Acp,
    ];

    /// Parses a harness kind from its canonical wire/CLI word.
    pub fn from_word(word: &str) -> Option<Self> {
        match word {
            "opencode" => Some(Self::OpenCode),
            "claude-code" => Some(Self::ClaudeCode),
            "codex" => Some(Self::Codex),
            "antigravity" => Some(Self::Antigravity),
            "acp" => Some(Self::Acp),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::OpenCode => "opencode",
            Self::ClaudeCode => "claude-code",
            Self::Codex => "codex",
            Self::Antigravity => "antigravity",
            Self::Acp => "acp",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::OpenCode => "OpenCode",
            Self::ClaudeCode => "Claude Code",
            Self::Codex => "Codex",
            Self::Antigravity => "Antigravity",
            Self::Acp => "Agent Client Protocol",
        }
    }

    /// Short uppercase monogram shown when no graphical mark is drawn for this kind.
    pub const fn monogram(self) -> &'static str {
        match self {
            Self::OpenCode => "OC",
            Self::ClaudeCode => "CC",
            Self::Codex => "CX",
            Self::Antigravity => "AG",
            Self::Acp => "ACP",
        }
    }

    /// Default `#RRGGBB` accent colour for instances of this kind.
    pub const fn default_accent(self) -> &'static str {
        match self {
            Self::OpenCode => "#49D7E8",
            Self::ClaudeCode => "#D97757",
            Self::Codex => "#56A8FF",
            Self::Antigravity => "#8AB4F8",
            Self::Acp => "#6D8191",
        }
    }

    /// The program an instance of this kind starts unless the person names
    /// another. An Agent Client Protocol command is the person's own, so
    /// that kind has none.
    pub const fn default_program(self) -> Option<&'static str> {
        match self {
            Self::OpenCode => Some(DEFAULT_OPENCODE_PROGRAM),
            Self::ClaudeCode => Some(DEFAULT_CLAUDE_CODE_PROGRAM),
            Self::Codex => Some(DEFAULT_CODEX_PROGRAM),
            Self::Antigravity => Some(DEFAULT_ANTIGRAVITY_PROGRAM),
            Self::Acp => None,
        }
    }

    /// Default launch arguments used when an instance's `args` list is empty.
    pub const fn default_args(self) -> &'static [&'static str] {
        match self {
            Self::OpenCode | Self::Antigravity => &["acp"],
            Self::ClaudeCode | Self::Codex | Self::Acp => &[],
        }
    }

    /// Whether added (non-built-in) instances of this kind get an isolated
    /// default configuration folder under the person's CrowbarOS config directory.
    pub const fn isolates_added_config_dir(self) -> bool {
        match self {
            Self::OpenCode | Self::ClaudeCode | Self::Codex | Self::Antigravity => true,
            Self::Acp => false,
        }
    }

    /// Default isolated configuration folder path
    /// (`~/<person_config_dir>/harnesses/<instance_id>`) for an added instance
    /// of this kind, or `None` when the kind does not isolate added instances
    /// or `instance_id` is empty.
    pub fn isolated_config_dir(self, person_config_dir: &str, instance_id: &str) -> Option<String> {
        if self.isolates_added_config_dir() && !instance_id.is_empty() {
            Some(format!("~/{person_config_dir}/harnesses/{instance_id}"))
        } else {
            None
        }
    }

    pub const fn native_background_compaction(self) -> bool {
        matches!(self, Self::OpenCode | Self::Codex)
    }

    pub const fn background_compaction_hint(self) -> Option<&'static str> {
        match self {
            Self::ClaudeCode | Self::Antigravity => {
                Some("Run /compact after 30 seconds idle at 80% of the limit. Can use tokens and delay a reply.")
            }
            Self::OpenCode => Some("Requires OpenCode 2.3.1 or later. Default follows OpenCode. Can use extra tokens."),
            Self::Codex => Some("Experimental. Default follows Codex. Preparing summaries can use extra tokens."),
            Self::Acp => None,
        }
    }

    pub const fn may_omit_compaction_boundary(self) -> bool {
        matches!(self, Self::OpenCode | Self::Antigravity | Self::Acp)
    }

    pub const fn idle_compaction(self) -> bool {
        matches!(self, Self::ClaudeCode | Self::Antigravity)
    }

    /// Whether instances of this kind offer free hosted Models.
    pub const fn supports_free_hosted_models(self) -> bool {
        match self {
            Self::OpenCode => true,
            Self::ClaudeCode | Self::Codex | Self::Antigravity | Self::Acp => false,
        }
    }

    pub const fn can_share_signin_across_folders(self) -> bool {
        matches!(self, Self::Antigravity)
    }

    pub const fn offers_signin(self) -> bool {
        self.tracks_signin() || matches!(self, Self::Antigravity)
    }

    /// Whether an instance of this kind counts as not signed in until a check
    /// finds a sign-in. Without it an instance is `Ready` until a check says
    /// otherwise.
    pub const fn tracks_signin(self) -> bool {
        match self {
            Self::OpenCode | Self::ClaudeCode | Self::Codex => true,
            Self::Antigravity | Self::Acp => false,
        }
    }

    /// Whether Lever knows a small Model of this kind to prefer when writing
    /// thread titles.
    pub const fn has_small_title_model(self) -> bool {
        match self {
            Self::ClaudeCode => true,
            Self::OpenCode | Self::Codex | Self::Antigravity | Self::Acp => false,
        }
    }

    pub const fn default_mode(self) -> &'static str {
        match self {
            Self::OpenCode => "full-access",
            Self::ClaudeCode | Self::Antigravity => "auto",
            Self::Codex => super::AccessMode::AUTO_ID,
            Self::Acp => "ask-first",
        }
    }

    pub fn starting_mode(self, choice: &str) -> &str {
        match (self, choice) {
            (Self::OpenCode, "auto") => "full-access",
            (Self::Codex, "ask-first") => "read-only",
            (Self::Codex, "auto") => super::AccessMode::AUTO_ID,
            (Self::Codex, "full-access") => "unrestricted",
            _ => choice,
        }
    }

    pub fn permits_mode(self, mode: &str) -> bool {
        match self {
            Self::Antigravity => ANTIGRAVITY_MODES.contains(&mode),
            Self::OpenCode => !super::is_auto_mode(mode),
            _ => true,
        }
    }

    /// Whether Full access is a mode of the harness itself. Lever provides it
    /// for Antigravity by answering the CLI's requests, so the CLI's own rules
    /// and sandbox can still limit the session.
    pub const fn owns_full_access(self) -> bool {
        !matches!(self, Self::Antigravity)
    }

    pub const fn configured_access(self) -> bool {
        matches!(self, Self::Codex)
    }

    /// The vendor-app recipe that installs this kind's default program, if
    /// CrowbarOS ships one.
    pub const fn install_recipe(self) -> Option<&'static str> {
        match self {
            Self::ClaudeCode => Some("claude-code"),
            Self::Codex => Some("codex"),
            Self::Antigravity => Some("antigravity-cli"),
            Self::OpenCode | Self::Acp => None,
        }
    }
}

/// Readiness state of a configured harness instance.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum InstanceState {
    Off,
    NotInstalled,
    CheckingSignIn,
    SignInUnknown,
    NotSignedIn,
    SignedIn,
    /// An enabled, installed harness whose sign-in Lever does not know.
    Ready,
    Locked,
    UnsupportedVersion,
}

impl InstanceState {
    /// The state that decides whether an instance of `kind` may be given work.
    /// Where only the harness itself can say who is signed in, its last answer
    /// may be out of date, so `NotSignedIn` is for the person to see and counts
    /// as `Ready` here.
    pub const fn for_work(self, kind: HarnessKind) -> Self {
        match self {
            Self::NotSignedIn if !kind.tracks_signin() => Self::Ready,
            _ => self,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::NotInstalled => "not-installed",
            Self::CheckingSignIn => "checking-sign-in",
            Self::SignInUnknown => "sign-in-unknown",
            Self::NotSignedIn => "not-signed-in",
            Self::SignedIn => "signed-in",
            Self::Ready => "ready",
            Self::Locked => "locked",
            Self::UnsupportedVersion => "unsupported-version",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::NotInstalled => "not installed",
            Self::CheckingSignIn => "checking sign-in",
            Self::SignInUnknown => "sign-in unknown",
            Self::NotSignedIn => "not signed in",
            Self::SignedIn => "signed in",
            Self::Ready => "ready",
            Self::Locked => "locked",
            Self::UnsupportedVersion => "unsupported version",
        }
    }
}

/// A Model added manually to a harness instance's list in Lever's settings.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AddedModel {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_name: Option<String>,
}

/// Per-instance Model list customizations stored in Lever's settings file.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstanceModelsConfig {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hidden: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub starred: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub order: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub added: Vec<AddedModel>,
}

impl InstanceModelsConfig {
    pub fn is_empty(&self) -> bool {
        self.hidden.is_empty() && self.starred.is_empty() && self.order.is_empty() && self.added.is_empty()
    }
}

/// One configured harness instance as stored in `~/.config/crowbaros/lever.json`
/// and exchanged over Lever's wire protocol.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HarnessInstanceConfig {
    pub id: String,
    pub kind: HarnessKind,
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub accent: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub program: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_dir: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    /// Names of environment variables whose values live in the keyring rather
    /// than the settings file.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sensitive_env: Vec<String>,
    /// Whether OpenCode's free hosted Models are enabled for this instance.
    #[serde(default, skip_serializing_if = "is_false")]
    pub free_hosted_models: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background_compaction: Option<bool>,
    #[serde(default = "default_true")]
    pub prompt_suggestions: bool,
    #[serde(default, skip_serializing_if = "InstanceModelsConfig::is_empty")]
    pub models: InstanceModelsConfig,
    /// Optional on-disk store paths watched for sessions started outside Lever
    /// (for generic ACP commands and tests).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub watch_paths: Vec<String>,
}

/// Whether `id` may name a harness instance: 1 to 64 ASCII letters, digits,
/// `-` or `_`, the first a letter or a digit.
pub fn is_valid_instance_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id.as_bytes()[0].is_ascii_alphanumeric()
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

/// Expands a leading `~` or `~/` in `raw` against `home`, trimming outer
/// whitespace. Unexpanded paths and `~other/...` forms are returned verbatim.
pub fn expand_tilde_from(raw: &str, home: Option<&OsStr>) -> PathBuf {
    let trimmed = raw.trim();
    if let Some(home) = home.filter(|v| !v.is_empty()) {
        if trimmed == "~" {
            return PathBuf::from(home);
        }
        if let Some(rest) = trimmed.strip_prefix("~/") {
            return PathBuf::from(home).join(rest);
        }
    }
    PathBuf::from(trimmed)
}

/// Expands a leading `~` or `~/` in `raw` against `$HOME`, after trimming
/// surrounding whitespace. Any other path, and every path while `$HOME` is
/// unset or empty, is returned as trimmed.
pub fn expand_tilde(raw: &str) -> PathBuf {
    expand_tilde_from(raw, std::env::var_os("HOME").as_deref())
}

const SIGN_IN_START: &str = "Authentication required. Sign in with `crowbar-agent login --harness ";
const SIGN_IN_END: &str = "`, then try again.";

/// The sign-in instruction for the instance that could not open a session.
pub fn instance_sign_in_hint(id: &str) -> Option<String> {
    is_valid_instance_id(id).then(|| format!("{SIGN_IN_START}{id}{SIGN_IN_END}"))
}

/// Whether the entire message is a sign-in instruction for one valid instance.
pub fn is_instance_sign_in_hint(message: &str) -> bool {
    message
        .strip_prefix(SIGN_IN_START)
        .and_then(|rest| rest.strip_suffix(SIGN_IN_END))
        .is_some_and(is_valid_instance_id)
}

/// Setup guidance for the instance whose Model list is empty.
pub fn model_setup_hint(target: Option<&HarnessInstanceConfig>) -> String {
    let Some(target) = target.filter(|i| i.enabled && is_valid_instance_id(&i.id)) else {
        return "Check the harness in Lever Settings.".into();
    };
    let id = &target.id;
    if target.can_enable_free_models() {
        format!("Run `crowbar-agent free-models --harness {id} on` or `crowbar-agent login --harness {id}`.")
    } else if target.kind.offers_signin() {
        format!("If needed, sign in with `crowbar-agent login --harness {id}`.")
    } else {
        format!("Check Models for {id} in Lever Settings.")
    }
}

impl HarnessInstanceConfig {
    /// Whether this instance can turn on free hosted Models.
    pub fn can_enable_free_models(&self) -> bool {
        self.enabled && self.kind.supports_free_hosted_models() && !self.free_hosted_models
    }

    pub fn validate_launch(&self) -> Result<(), String> {
        if self.kind == HarnessKind::Antigravity {
            if self.env.contains_key("GEMINI_HOME")
                || self
                    .sensitive_env
                    .iter()
                    .any(|key| matches!(key.as_str(), "GEMINI_HOME" | "HOME"))
                || self
                    .env
                    .get("HOME")
                    .is_some_and(|home| !Path::new(home).is_absolute() || home != home.trim())
            {
                return Err("Use Config folder for Antigravity. Leave HOME unset or give it an absolute path in the environment.".into());
            }
            if let Some((command, flags)) = self.args.split_first()
                && (command != "acp"
                    || flags
                        .iter()
                        .any(|flag| !matches!(flag.as_str(), "--stdio" | "--disable-telemetry" | "--sandbox")))
            {
                return Err("Use acp with optional --stdio, --disable-telemetry or --sandbox for Antigravity. Set its folder in Config folder.".into());
            }
            if let Some(dir) = &self.config_dir
                && !expand_tilde(dir).is_absolute()
            {
                return Err("Antigravity needs an absolute config folder or a path starting with ~/.".into());
            }
        }
        Ok(())
    }

    pub fn effective_args(&self) -> Vec<String> {
        let mut args = if self.args.is_empty() {
            self.kind.default_args().iter().map(|arg| (*arg).to_owned()).collect()
        } else {
            self.args.clone()
        };
        if self.kind == HarnessKind::Antigravity
            && let Some(dir) = self.config_dir.as_deref().filter(|dir| !dir.trim().is_empty())
        {
            args.push("--gemini-dir".into());
            args.push(expand_tilde(dir).to_string_lossy().into_owned());
        }
        args
    }

    pub fn codex_home(&self, home: &Path) -> PathBuf {
        self.profile_dir(home, CODEX_HOME_ENV, ".codex", &[])
    }

    pub fn claude_home(&self, home: &Path) -> PathBuf {
        self.profile_dir(home, CLAUDE_CONFIG_DIR_ENV, ".claude", &[])
    }

    fn profile_dir(&self, home: &Path, key: &str, default: &str, secrets: &[(String, SecretValue)]) -> PathBuf {
        let value = |name: &str| {
            secrets
                .iter()
                .rev()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.as_str())
                .or_else(|| self.env.get(name).map(String::as_str))
        };
        let home = value("HOME").map(Path::new).filter(|p| p.is_absolute()).unwrap_or(home);
        let dir = value(key)
            .or(self.config_dir.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(default);
        home.join(expand_tilde_from(dir, Some(home.as_os_str())))
    }

    /// The environment variables this instance's harness starts with, for
    /// the harness itself and for its sign-in alike: the instance's own
    /// `env`, in name order, followed by what its `config_dir` adds.
    ///
    /// `config_dir` is trimmed and expanded with [`expand_tilde`]; unset or
    /// blank, it adds nothing.
    ///
    /// - An OpenCode instance whose directory differs from
    ///   `default_opencode_config_dir` gets `OPENCODE_CONFIG_DIR` set to the
    ///   directory, and `XDG_DATA_HOME`, `XDG_STATE_HOME`, and
    ///   `XDG_CACHE_HOME` set to its `data`, `state`, and `cache`
    ///   subdirectories. OpenCode 2.4.x keeps its settings in the first, its
    ///   sign-in and session database under the second, its background
    ///   server's state under the third, and its caches under the fourth, so
    ///   the four together keep one instance's sign-in and sessions apart
    ///   from another's. An instance at the default directory gets none of
    ///   them. `default_opencode_config_dir` is where OpenCode looks when
    ///   nothing tells it otherwise, as the caller resolves it; `None` means
    ///   the caller knows no default, so every directory counts as custom.
    /// - A Claude Code instance resolves `CLAUDE_CONFIG_DIR` or `config_dir`
    ///   from its own home, so changing projects keeps the same account.
    /// - An Agent Client Protocol command gets nothing from `config_dir`.
    ///
    /// A variable the instance names in `env` takes precedence. Values kept
    /// in the keyring (`sensitive_env`) are not part of the result.
    pub fn effective_env(&self, default_opencode_config_dir: Option<&Path>) -> Vec<(String, String)> {
        self.effective_env_from(std::env::var_os("HOME").as_deref(), default_opencode_config_dir)
    }

    /// Resolves the launch environment with keyring values, including a
    /// private account folder, without putting them in the instance settings.
    pub fn effective_env_with_secrets(
        &self,
        default_opencode_config_dir: Option<&Path>,
        secrets: &[(String, SecretValue)],
    ) -> Vec<(String, String)> {
        let home = std::env::var_os("HOME");
        let mut env = self.effective_env_from(home.as_deref(), default_opencode_config_dir);
        for (key, value) in secrets {
            env.retain(|(name, _)| name != key);
            env.push((key.clone(), value.as_str().to_owned()));
        }
        let profile = match self.kind {
            HarnessKind::ClaudeCode => Some((CLAUDE_CONFIG_DIR_ENV, ".claude")),
            HarnessKind::Codex => Some((CODEX_HOME_ENV, ".codex")),
            _ => None,
        };
        if !secrets.is_empty()
            && let Some((key, default)) = profile
            && let Some((_, path)) = env.iter_mut().find(|(name, _)| name == key)
            && (self.kind == HarnessKind::Codex || !path.trim().is_empty())
        {
            *path = self
                .profile_dir(Path::new(home.as_deref().unwrap_or_default()), key, default, secrets)
                .to_string_lossy()
                .into_owned();
        }
        env
    }

    pub(super) fn effective_env_from(
        &self,
        home: Option<&OsStr>,
        default_opencode_config_dir: Option<&Path>,
    ) -> Vec<(String, String)> {
        let mut env: Vec<(String, String)> = self.env.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        if self.kind == HarnessKind::Codex {
            let dir = self.codex_home(Path::new(home.unwrap_or_default()));
            env.retain(|(k, _)| k != CODEX_HOME_ENV);
            env.push((CODEX_HOME_ENV.to_owned(), dir.to_string_lossy().into_owned()));
            return env;
        }
        if self.kind == HarnessKind::ClaudeCode
            && let Some((_, value)) = env.iter_mut().find(|(key, _)| key == CLAUDE_CONFIG_DIR_ENV)
        {
            if !value.trim().is_empty() {
                *value = self
                    .claude_home(Path::new(home.unwrap_or_default()))
                    .to_string_lossy()
                    .into_owned();
            }
            return env;
        }
        let Some(raw_dir) = self.config_dir.as_deref().map(str::trim).filter(|s| !s.is_empty()) else {
            return env;
        };
        let dir = expand_tilde_from(raw_dir, home);
        let derived: Vec<(&str, PathBuf)> = match self.kind {
            HarnessKind::OpenCode if default_opencode_config_dir == Some(dir.as_path()) => Vec::new(),
            HarnessKind::OpenCode => vec![
                (OPENCODE_CONFIG_DIR_ENV, dir.clone()),
                ("XDG_DATA_HOME", dir.join("data")),
                ("XDG_STATE_HOME", dir.join("state")),
                ("XDG_CACHE_HOME", dir.join("cache")),
            ],
            HarnessKind::ClaudeCode => vec![(
                CLAUDE_CONFIG_DIR_ENV,
                self.claude_home(Path::new(home.unwrap_or_default())),
            )],
            HarnessKind::Acp | HarnessKind::Codex | HarnessKind::Antigravity => Vec::new(),
        };
        for (key, value) in derived {
            if !self.env.contains_key(key) {
                env.push((key.to_string(), value.to_string_lossy().into_owned()));
            }
        }
        env
    }
}

/// A secret string on the person socket whose `Debug` output is always
/// redacted and whose backing bytes are wiped on drop.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SecretValue(String);

impl SecretValue {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<String> for SecretValue {
    fn from(value: String) -> Self {
        Self(value)
    }
}

impl From<&str> for SecretValue {
    fn from(value: &str) -> Self {
        Self(value.to_string())
    }
}

impl std::fmt::Debug for SecretValue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("\"[redacted]\"")
    }
}

impl Drop for SecretValue {
    fn drop(&mut self) {
        let mut bytes = std::mem::take(&mut self.0).into_bytes();
        crowbar_ipc::secret::wipe(&mut bytes);
    }
}

/// One harness instance together with its probed state, version, and sign-in.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HarnessInstanceStatus {
    #[serde(flatten)]
    pub config: HarnessInstanceConfig,
    #[serde(default)]
    pub builtin: bool,
    /// Whether the instance's program was found at the last look. An
    /// instance that is off still says so, so that Lever Settings can offer
    /// to install it.
    #[serde(default = "default_true")]
    pub installed: bool,
    pub state: InstanceState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signed_in_as: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state_detail: Option<String>,
    /// Names of `sensitive_env` variables whose values are currently present
    /// in the keyring (person socket only; never values). Empty while locked.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sensitive_env_set: Vec<String>,
    /// Whether the keyring is currently locked or unavailable for this
    /// instance's sensitive environment variables (person socket only).
    #[serde(default, skip_serializing_if = "is_false")]
    pub keyring_locked: bool,
}

/// Choices for all harnesses, in increasing order of access.
pub const STARTING_MODES: [&str; 3] = ["ask-first", "auto", "full-access"];

pub const AUTO_START_HINT: &str = "OpenCode has no Auto and starts in Full access.";

/// Configured starting harness instance, Model, effort, mode, and switches for new threads.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewThreadStart {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub remembered_modes: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    #[serde(default, skip_serializing_if = "Switches::is_empty")]
    pub switches: Switches,
}

impl NewThreadStart {
    pub fn is_empty(&self) -> bool {
        self.remembered_modes.is_empty()
            && self.instance.is_none()
            && self.model.is_none()
            && self.effort.is_none()
            && self.mode.is_none()
            && self.switches.is_empty()
    }
}

/// Last harness instance, Model, and effort picked by the person, persisted by
/// Lever across restarts.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LastPick {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
}

impl LastPick {
    pub fn is_empty(&self) -> bool {
        self.instance.is_none() && self.model.is_none() && self.effort.is_none()
    }
}

/// The harness instance and Model that write a thread's title.
/// With no instance, the thread's own harness writes it; with no Model, that
/// harness's small Model where Lever knows one, and the thread's otherwise.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TitleModel {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

impl TitleModel {
    pub fn is_empty(&self) -> bool {
        self.instance.is_none() && self.model.is_none()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DelegationWhen {
    #[default]
    WheneverUseful,
    AskBeforeDelegating,
    OnlyWhenIAsk,
}

impl DelegationWhen {
    pub fn label(self) -> &'static str {
        match self {
            Self::WheneverUseful => "Whenever useful",
            Self::AskBeforeDelegating => "Ask before delegating",
            Self::OnlyWhenIAsk => "Only when I ask",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DelegationSettings {
    pub when: DelegationWhen,
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub disabled: BTreeSet<String>,
    /// How many levels of delegates can work below an originating thread.
    #[serde(skip_serializing_if = "default_levels")]
    pub levels: u8,
    /// How many delegates can be at work at once under an originating
    /// thread, counting every level.
    #[serde(skip_serializing_if = "default_active")]
    pub active: u8,
    /// How many assignments can run at once across a project's parents.
    #[serde(skip_serializing_if = "default_project_limit")]
    pub per_project: u8,
    /// Choices for individual projects, keyed by Lever project ID.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub project_limits: BTreeMap<String, u8>,
    #[serde(skip_serializing_if = "super::ProjectBudgets::is_default")]
    pub resources: super::ProjectBudgets,
}

impl Default for DelegationSettings {
    fn default() -> Self {
        Self {
            when: DelegationWhen::default(),
            disabled: BTreeSet::new(),
            levels: Self::DEFAULT_LEVELS,
            active: Self::DEFAULT_ACTIVE,
            per_project: Self::DEFAULT_PER_PROJECT,
            project_limits: BTreeMap::new(),
            resources: Default::default(),
        }
    }
}

fn default_levels(levels: &u8) -> bool {
    *levels == DelegationSettings::DEFAULT_LEVELS
}

fn default_project_limit(limit: &u8) -> bool {
    *limit == DelegationSettings::DEFAULT_PER_PROJECT
}

fn default_active(active: &u8) -> bool {
    *active == DelegationSettings::DEFAULT_ACTIVE
}

impl<'de> Deserialize<'de> for DelegationSettings {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Default, Deserialize)]
        #[serde(remote = "DelegationSettings", default, deny_unknown_fields)]
        struct Fields {
            when: DelegationWhen,
            disabled: BTreeSet<String>,
            levels: u8,
            active: u8,
            per_project: u8,
            project_limits: BTreeMap<String, u8>,
            resources: super::ProjectBudgets,
        }

        struct Object;
        impl<'de> serde::de::Visitor<'de> for Object {
            type Value = DelegationSettings;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a delegation settings object")
            }

            fn visit_map<A: serde::de::MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
                Fields::deserialize(serde::de::value::MapAccessDeserializer::new(map))
            }
        }

        deserializer.deserialize_map(Object)
    }
}

impl DelegationSettings {
    /// The choices for `levels`. With one, a delegate gives no work to others.
    pub const LEVELS: RangeInclusive<u8> = 1..=5;
    pub const DEFAULT_LEVELS: u8 = 3;
    /// The choices for `active`.
    pub const ACTIVE: RangeInclusive<u8> = 1..=16;
    pub const DEFAULT_ACTIVE: u8 = 8;
    pub const DEFAULT_PER_PROJECT: u8 = 8;

    pub fn project_limit(&self, project: &str) -> u8 {
        self.project_limits.get(project).copied().unwrap_or(self.per_project)
    }

    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// Whether all limits are the ones Lever starts with.
    pub fn default_limits(&self) -> bool {
        default_levels(&self.levels)
            && default_active(&self.active)
            && default_project_limit(&self.per_project)
            && self.project_limits.is_empty()
            && self.resources.is_default()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectDelegation {
    pub folder: String,
    pub allowed: BTreeSet<String>,
}

/// Full harness-instance snapshot carried by `instances` replies and events.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstancesSnapshot {
    #[serde(default, deserialize_with = "deserialize_lenient_vec")]
    pub instances: Vec<HarnessInstanceStatus>,
    #[serde(default)]
    pub new_thread: NewThreadStart,
    #[serde(default)]
    pub last_pick: LastPick,
    /// Which harness instance and Model write a thread's title.
    #[serde(default, skip_serializing_if = "TitleModel::is_empty")]
    pub titles: TitleModel,
    #[serde(default, skip_serializing_if = "DelegationSettings::is_default")]
    pub delegation: DelegationSettings,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub project_delegation: Vec<ProjectDelegation>,
    #[serde(default, skip_serializing_if = "super::CopyRetention::is_forever")]
    pub copy_retention: super::CopyRetention,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings_error: Option<String>,
}

/// A harness entry reported in Lever's `status` reply.
///
/// Serializes as `{ "id": ..., "name": ..., ... }`; also accepts a bare string
/// name or an object omitting `id` when deserializing for compatibility with
/// older fixtures.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct HarnessInfo {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<HarnessKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<InstanceState>,
}

impl<'de> Deserialize<'de> for HarnessInfo {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Raw {
            Name(String),
            Obj {
                #[serde(default)]
                id: String,
                name: String,
                #[serde(default)]
                kind: Option<HarnessKind>,
                #[serde(default)]
                accent: Option<String>,
                #[serde(default)]
                state: Option<InstanceState>,
            },
        }
        match Raw::deserialize(deserializer)? {
            Raw::Name(name) => Ok(Self {
                id: String::new(),
                name,
                kind: None,
                accent: None,
                state: None,
            }),
            Raw::Obj {
                id,
                name,
                kind,
                accent,
                state,
            } => Ok(Self {
                id,
                name,
                kind,
                accent,
                state,
            }),
        }
    }
}

/// Lever's `status` reply payload.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusInfo {
    #[serde(rename = "version")]
    pub lever_version: String,
    #[serde(default)]
    pub harness_started: bool,
    #[serde(default)]
    pub harnesses: Vec<HarnessInfo>,
    #[serde(default)]
    pub free_hosted_models: bool,
    #[serde(default = "default_true")]
    pub models_chosen: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_mode: Option<String>,
    #[serde(default, skip_serializing_if = "NewThreadStart::is_empty")]
    pub new_thread: NewThreadStart,
    #[serde(default, skip_serializing_if = "LastPick::is_empty")]
    pub last_pick: LastPick,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings_error: Option<String>,
}

/// A mode Lever offers for the harness.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModeInfo {
    pub id: String,
    #[serde(default)]
    pub name: String,
}

/// A Model the harness offers, with the provider it has it from.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelInfo {
    #[serde(default, skip_serializing_if = "is_false")]
    pub auto_unavailable: bool,
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_name: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub starred: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub added: bool,
    /// The switches this Model has, or `None` while Lever has not read them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub switches: Option<Vec<SwitchInfo>>,
}

impl ModelInfo {
    /// The name shown to the person: the Model's name, or its ID when empty.
    pub fn label(&self) -> &str {
        if self.name.trim().is_empty() {
            &self.id
        } else {
            &self.name
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DelegateModel {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub efforts: Option<Vec<String>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DelegateStatus {
    Available,
    DelegationOff,
    ProjectRestricted,
    ProjectUnavailable,
    SettingsError,
    Off,
    NotInstalled,
    UnsupportedVersion,
    Locked,
    CheckingSignIn,
    SignInUnknown,
    NotSignedIn,
    CatalogUnknown,
    NoModelSelection,
    NoModels,
    IncompatibleAccess,
    UnsupportedSettings,
    Unverified,
}

impl DelegateStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Available => "available",
            Self::ProjectRestricted => "this project does not allow delegation to this harness",
            Self::ProjectUnavailable => "check the project folders in Lever Settings",
            Self::DelegationOff => "delegation is off for this harness",
            Self::SettingsError => "check Lever Settings before delegating",
            Self::Off => "switched off",
            Self::NotInstalled => "not installed",
            Self::UnsupportedVersion => "unsupported version",
            Self::Locked => "keyring locked",
            Self::CheckingSignIn => "checking sign-in",
            Self::SignInUnknown => "sign-in unknown",
            Self::NotSignedIn => "sign-in required",
            Self::CatalogUnknown => "Models for this folder have not been checked",
            Self::NoModelSelection => "the harness cannot list Models",
            Self::NoModels => "no visible Models offered for this folder",
            Self::IncompatibleAccess => {
                "Lever can’t confirm the parent’s access in this folder. Check its mode in the parent thread, then try again."
            }
            Self::UnsupportedSettings => "its settings do not allow a read-only session",
            Self::Unverified => "Lever can’t verify a read-only session here",
        }
    }
}

/// What a thread's record says about giving its delegates project copies.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CopyOffer {
    /// Whether an assignment may ask for a copy. Making it can still fail.
    pub available: bool,
    /// Why an assignment may not ask for one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    /// The original project folder of a thread that works in a copy itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DelegateCapacity {
    /// The parent's own places.
    pub limit: usize,
    pub active: usize,
    /// How many assignments the parent can give, within its places and the
    /// room under its originating thread. Zero at the last level.
    pub available: usize,
    /// The delegates at work or waiting to start under the originating thread.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<BranchCapacity>,
    /// Project places are needed to start work, after admission by the parent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<ProjectCapacity>,
    #[serde(flatten)]
    pub depth: Option<DelegateDepth>,
}

impl DelegateCapacity {
    pub fn can_start_now(self) -> bool {
        self.available > 0 && self.project.is_none_or(|project| project.available() > 0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectCapacity {
    pub limit: u8,
    pub active: usize,
    pub queued: usize,
}

impl ProjectCapacity {
    pub fn available(&self) -> usize {
        usize::from(self.limit)
            .saturating_sub(self.active)
            .saturating_sub(self.queued)
    }
}

/// For every limit and all possible counts, admission can use exactly the
/// places left after running and already queued assignments, down to zero.
#[cfg(kani)]
#[kani::proof]
fn project_places_never_wrap_or_skip_the_queue() {
    let project = ProjectCapacity {
        limit: kani::any(),
        active: kani::any(),
        queued: kani::any(),
    };
    let used = project.active as u128 + project.queued as u128;
    let limit = u128::from(project.limit);
    let available = project.available() as u128;
    if used >= limit {
        assert_eq!(available, 0);
    } else {
        assert_eq!(available + used, limit);
    }
    let mut capacity = DelegateCapacity {
        limit: kani::any(),
        active: kani::any(),
        available: kani::any(),
        branch: None,
        project: Some(project),
        depth: None,
    };
    assert_eq!(capacity.can_start_now(), capacity.available > 0 && used < limit);
    capacity.project = None;
    assert_eq!(capacity.can_start_now(), capacity.available > 0);
}

/// Delegates under an originating thread, at every level.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BranchCapacity {
    pub limit: usize,
    pub active: usize,
}

/// How far below its originating thread a thread is, and how far delegates
/// can go.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DelegateDepth {
    /// Zero for an originating thread.
    pub level: u8,
    pub levels: u8,
}

/// Switches by ID, each on or off. One that is absent has not been chosen.
pub type Switches = BTreeMap<String, bool>;

/// A setting a harness offers for a Model that is on or off, apart from its
/// effort.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SwitchInfo {
    pub id: String,
    #[serde(default)]
    pub name: String,
    /// One sentence on what it does and what it costs.
    #[serde(default)]
    pub description: String,
}

impl SwitchInfo {
    /// The name shown to the person, or the ID when it is blank.
    pub fn label(&self) -> &str {
        if self.name.trim().is_empty() {
            &self.id
        } else {
            &self.name
        }
    }
}

/// One effort level of a Model.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EffortInfo {
    pub id: String,
    #[serde(default)]
    pub name: String,
}

impl EffortInfo {
    /// Human-readable label, falling back to `id` when `name` is blank.
    pub fn label(&self) -> &str {
        if self.name.trim().is_empty() {
            &self.id
        } else {
            &self.name
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CommandKind {
    Skill,
    Compact,
    Planning,
    Speed,
    Context,
    Limits,
    #[default]
    #[serde(other)]
    Slash,
}

impl CommandKind {
    pub fn prefix(self) -> char {
        if self == Self::Skill { '$' } else { '/' }
    }

    fn is_slash(&self) -> bool {
        *self == Self::Slash
    }
}

/// A composer command offered by a harness instance or a thread.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandInfo {
    #[serde(default, skip_serializing_if = "CommandKind::is_slash")]
    pub kind: CommandKind,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
}

/// What Lever says the harness offers in a `models` reply or event.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Offer {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance: Option<String>,
    #[serde(default = "default_true")]
    pub supported: bool,
    #[serde(default, deserialize_with = "deserialize_lenient_vec")]
    pub models: Vec<ModelInfo>,
    #[serde(rename = "default", default)]
    pub default_model: Option<String>,
    #[serde(default)]
    pub free_hosted_models: bool,
    #[serde(default, deserialize_with = "deserialize_lenient_vec")]
    pub modes: Vec<ModeInfo>,
    /// Where the harness got the first mode, when it came from explicit settings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access_source: Option<super::AccessSource>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub requires_mode: bool,
    #[serde(default)]
    pub steering: bool,
}

impl Offer {
    pub fn initial_mode(&self) -> Option<&ModeInfo> {
        self.modes.first().filter(|_| !self.requires_mode)
    }
}

pub fn starting_mode(id: &str) -> bool {
    STARTING_MODES.contains(&id) || super::AccessMode::parse(id).is_some()
}

impl NewThreadStart {
    pub fn access_for(&self, instance: &str) -> Option<&str> {
        if let Some(mode) = self.remembered_modes.get(instance) {
            return Some(mode);
        }
        self.mode
            .as_deref()
            .filter(|mode| self.instance.as_deref() == Some(instance) && super::AccessMode::parse(mode).is_some())
    }
}

impl ModeInfo {
    pub fn description(&self) -> String {
        super::mode_description(&self.id)
    }
}
