//! Lever's harness-instance settings file (`~/.config/crowbaros/lever.json`)
//! and live `inotify` watcher.
//!
//! Holds the configured harness instances, the start for new threads, the
//! direct Providers and the Capability slots, and nothing secret. With no file on disk Lever behaves as on a fresh install:
//! OpenCode on and the other built-ins off. A file that
//! cannot be read or fails validation leaves the last good settings in place
//! and records why.

use crate::factory;
use crate::harness::{self, HarnessConfig};
use crowbar_fs::dir_watcher::{DirWatcher, Target};
use crowbar_fs::{ReadError, crowbar_config_path, read_regular_bounded, write_private_atomic, xdg_config_dir};
pub use crowbar_protocol::lever::is_valid_instance_id;
use crowbar_protocol::lever::{
    CapabilitySettings, CapabilityTarget, CopyRetention, DelegationSettings, HarnessInstanceConfig, HarnessKind,
    MAX_PROVIDER_MODELS, MAX_PROVIDER_NAME_CHARS, MAX_PROVIDERS, NewThreadStart, ProjectCapabilityPolicy,
    ProjectCapabilityRule, ProjectDelegation, ProviderConfig, SETTINGS_FILE_NAME, STARTING_MODES, SecretValue,
    TitleModel, check_base_url, expand_tilde, is_valid_model_id, is_valid_secret_name,
};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::os::fd::RawFd;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

pub use crowbar_protocol::lever::{
    ANTIGRAVITY_INSTANCE_ID, CLAUDE_CODE_INSTANCE_ID, CODEX_INSTANCE_ID, OPENCODE_INSTANCE_ID,
};
/// Current schema version of `lever.json`.
pub const SETTINGS_VERSION: u32 = 8;
const COPY_RETENTION_SETTINGS_VERSION: u32 = 7;
const MCP_SETTINGS_VERSION: u32 = 6;
const BASIC_SETTINGS_VERSION: u32 = 1;
const PROJECT_SETTINGS_VERSION: u32 = 2;
const CAPABILITY_SETTINGS_VERSION: u32 = 3;
const PROJECT_CAPABILITY_SETTINGS_VERSION: u32 = 4;
const DELEGATION_SETTINGS_VERSION: u32 = 5;
/// Hard ceiling on settings file size so a malformed file cannot exhaust memory.
const MAX_SETTINGS_BYTES: usize = 1024 * 1024;

/// Default location of Lever's settings file:
/// `$XDG_CONFIG_HOME/crowbaros/lever.json` when `XDG_CONFIG_HOME` is an
/// absolute path, otherwise `$HOME/.config/crowbaros/lever.json`.
pub fn default_settings_path() -> PathBuf {
    crowbar_config_path(SETTINGS_FILE_NAME)
        .unwrap_or_else(|_| Path::new(crowbar_fs::PERSON_CONFIG_DIR).join(SETTINGS_FILE_NAME))
}

pub fn is_builtin(instance: &HarnessInstanceConfig) -> bool {
    let spec = factory::describe(instance.kind);
    let Some(id) = spec.builtin_id else {
        return false;
    };
    instance.id == id
        || (spec.allow_builtin_suffix
            && instance
                .id
                .strip_prefix(id)
                .and_then(|part| part.strip_prefix('-'))
                .is_some_and(|n| n.parse::<u32>().is_ok_and(|i| i >= 2)))
}

pub use crate::factory::{builtin_claude_code, builtin_codex, builtin_opencode};

pub fn builtin_default(instance: &HarnessInstanceConfig) -> Option<HarnessInstanceConfig> {
    if !is_builtin(instance) {
        return None;
    }
    let mut default = factory::describe(instance.kind).builtin_instance?();
    default.id.clone_from(&instance.id);
    Some(default)
}

/// Built-in instances on a fresh install with no settings file.
pub fn default_instances() -> Vec<HarnessInstanceConfig> {
    factory::ALL_HARNESS_SPECS
        .iter()
        .filter_map(|spec| spec.builtin_instance.map(|build| build()))
        .collect()
}

/// Default accent colour for a harness kind.
pub fn default_accent(kind: HarnessKind) -> &'static str {
    factory::describe(kind).default_accent
}

/// OpenCode's default config directory (`$XDG_CONFIG_HOME/opencode` or
/// `$HOME/.config/opencode`).
pub fn default_opencode_config_dir() -> Option<PathBuf> {
    xdg_config_dir().ok().map(|d| d.join("opencode"))
}

/// The environment variables Lever starts or inspects `instance` with:
/// [`HarnessInstanceConfig::effective_env`], with OpenCode's default config
/// directory as [`default_opencode_config_dir`] resolves it.
pub fn effective_env(instance: &HarnessInstanceConfig) -> Vec<(String, String)> {
    instance.effective_env(default_opencode_config_dir().as_deref())
}

/// Converts a `HarnessInstanceConfig` into the adapter-level `HarnessConfig`.
pub fn to_harness_config(instance: &HarnessInstanceConfig) -> HarnessConfig {
    to_harness_config_with_secrets(instance, &[])
}

/// Converts a `HarnessInstanceConfig` into the adapter-level `HarnessConfig`
/// and overlays resolved sensitive environment values read from the keyring.
pub fn to_harness_config_with_secrets(
    instance: &HarnessInstanceConfig,
    secrets: &[(String, SecretValue)],
) -> HarnessConfig {
    let program = expand_tilde(&instance.program).to_string_lossy().into_owned();
    let args = instance.effective_args();
    let watch_paths = instance.watch_paths.iter().map(|p| expand_tilde(p)).collect();
    HarnessConfig {
        id: instance.id.clone(),
        name: instance.name.clone(),
        program,
        args,
        env: instance.effective_env_with_secrets(default_opencode_config_dir().as_deref(), secrets),
        watch_paths,
        kind: instance.kind,
    }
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
    BASIC_SETTINGS_VERSION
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
    /// Which harness instance and Model write a thread's title.
    #[serde(default, skip_serializing_if = "TitleModel::is_empty")]
    pub titles: TitleModel,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<String>,
    #[serde(default, skip_serializing_if = "CopyRetention::is_forever")]
    pub copy_retention: CopyRetention,
    #[serde(default, skip_serializing_if = "DelegationSettings::is_default")]
    pub delegation: DelegationSettings,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub project_delegation: Vec<ProjectDelegation>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub project_capabilities: Vec<ProjectCapabilityPolicy>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub providers: Vec<ProviderConfig>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mcp_servers: Vec<crowbar_protocol::lever::SharedMcpServer>,
    #[serde(default, skip_serializing_if = "CapabilitySettings::is_default")]
    pub capabilities: CapabilitySettings,
}

impl Default for LeverSettings {
    fn default() -> Self {
        Self {
            version: default_version(),
            instances: default_instances(),
            new_thread: NewThreadStart::default(),
            titles: TitleModel::default(),
            machine: None,
            copy_retention: CopyRetention::default(),
            delegation: DelegationSettings::default(),
            project_delegation: Vec::new(),
            project_capabilities: Vec::new(),
            providers: Vec::new(),
            mcp_servers: Vec::new(),
            capabilities: CapabilitySettings::default(),
        }
    }
}

impl LeverSettings {
    fn file_version(&self) -> u32 {
        if !self.delegation.resources.is_default() {
            SETTINGS_VERSION
        } else if !self.copy_retention.is_forever() {
            COPY_RETENTION_SETTINGS_VERSION
        } else if !self.mcp_servers.is_empty() {
            MCP_SETTINGS_VERSION
        } else if !self.delegation.default_limits() {
            DELEGATION_SETTINGS_VERSION
        } else if !self.project_capabilities.is_empty() {
            PROJECT_CAPABILITY_SETTINGS_VERSION
        } else if !self.providers.is_empty() || !self.capabilities.is_default() {
            CAPABILITY_SETTINGS_VERSION
        } else if !self.project_delegation.is_empty() {
            PROJECT_SETTINGS_VERSION
        } else {
            BASIC_SETTINGS_VERSION
        }
    }

    pub fn provider(&self, id: &str) -> Option<&ProviderConfig> {
        self.providers.iter().find(|p| p.id == id)
    }

    /// Turns off every Capability slot that names a Provider or Harness
    /// instance no longer configured, so no other backend takes its place.
    pub fn turn_off_missing_targets(&mut self) {
        let providers: HashSet<String> = self.providers.iter().map(|p| p.id.clone()).collect();
        let instances: HashSet<String> = self.instances.iter().map(|i| i.id.clone()).collect();
        for slot in self.capabilities.slots_mut() {
            let gone = slot.provider().is_some_and(|id| !providers.contains(id))
                || slot.instance().is_some_and(|id| !instances.contains(id));
            if gone {
                *slot = CapabilityTarget::Off;
            }
        }
    }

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
    if !is_builtin(inst)
        && factory::ALL_HARNESS_SPECS
            .iter()
            .any(|spec| !spec.allow_builtin_suffix && spec.builtin_id == Some(inst.id.as_str()))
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
    inst.validate_launch()?;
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
    if nt.switches.keys().any(|id| id.trim().is_empty() || has_control(id)) {
        return Err("Invalid starting switch.".to_string());
    }
    if let Some(mode) = nt.mode.as_deref() {
        if !harness::is_mode(mode) {
            return Err(format!("There is no mode {mode}."));
        }
        if !crowbar_protocol::lever::starting_mode(mode) {
            return Err("Choose a starting mode available on the harness.".to_string());
        }
        if crowbar_protocol::lever::AccessMode::parse(mode).is_some() && nt.instance.is_none() {
            return Err("Choose a harness instance for this starting mode.".to_string());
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

pub(crate) fn validate_delegation(settings: &DelegationSettings) -> Result<(), String> {
    if settings.disabled.iter().any(|id| !is_valid_instance_id(id)) {
        return Err("Use a valid harness instance ID for delegation.".into());
    }
    let (levels, active) = (DelegationSettings::LEVELS, DelegationSettings::ACTIVE);
    if !levels.contains(&settings.levels) {
        return Err(format!(
            "Choose {} to {} levels of delegates.",
            levels.start(),
            levels.end()
        ));
    }
    if !active.contains(&settings.per_project) || settings.project_limits.values().any(|limit| !active.contains(limit))
    {
        return Err(format!(
            "Choose {} to {} delegates at once per project.",
            active.start(),
            active.end()
        ));
    }
    if settings.project_limits.keys().any(|id| !is_valid_instance_id(id)) {
        return Err("Choose a valid project for each limit.".into());
    }
    for (limits, range, resource) in [
        (&settings.resources.cpu_percent, 1..=100_000, "CPU percentage"),
        (&settings.resources.memory_mib, 64..=4_194_304, "memory in MiB"),
    ] {
        if limits.projects.keys().any(|id| !is_valid_instance_id(id)) {
            return Err("Choose a valid project for each resource limit.".into());
        }
        for limit in std::iter::once(&limits.default).chain(limits.projects.values()) {
            if let crowbar_protocol::lever::ResourceLimit::Maximum(value) = limit
                && !range.contains(value)
            {
                return Err(format!("Choose {} to {} for {resource}.", range.start(), range.end()));
            }
        }
    }
    if !active.contains(&settings.active) {
        return Err(format!(
            "Choose {} to {} delegates at once.",
            active.start(),
            active.end()
        ));
    }
    Ok(())
}

pub(crate) fn validate_project_folder(folder: &str) -> Result<(), String> {
    let path = Path::new(folder);
    if !path.is_absolute()
        || has_control(folder)
        || folder.len() >= 4096
        || path.components().any(|part| part == std::path::Component::ParentDir)
    {
        return Err("Choose an absolute project folder without '..'.".into());
    }
    Ok(())
}

fn validate_project_folders<'a>(folders: impl ExactSizeIterator<Item = &'a str>, setting: &str) -> Result<(), String> {
    if folders.len() > 32 {
        return Err(format!("Choose up to 32 project folders for {setting}."));
    }
    let mut seen = HashSet::new();
    for folder in folders {
        validate_project_folder(folder)?;
        if !seen.insert(Path::new(folder)) {
            return Err(format!("Set {setting} once per project folder."));
        }
    }
    Ok(())
}

pub(crate) fn validate_projects(projects: &[ProjectDelegation]) -> Result<(), String> {
    validate_project_folders(projects.iter().map(|p| p.folder.as_str()), "delegation")?;
    if projects
        .iter()
        .flat_map(|p| &p.allowed)
        .any(|id| !is_valid_instance_id(id))
    {
        return Err("Use a valid harness instance ID for the project.".into());
    }
    Ok(())
}

pub(crate) fn validate_project_capabilities(projects: &[ProjectCapabilityPolicy]) -> Result<(), String> {
    validate_project_folders(projects.iter().map(|p| p.folder.as_str()), "capabilities")?;
    for project in projects {
        let valid = match &project.image_generation {
            ProjectCapabilityRule::Off {} => true,
            ProjectCapabilityRule::Allow { providers, harnesses } => {
                providers.len() <= MAX_PROVIDERS && providers.iter().chain(harnesses).all(|id| is_valid_instance_id(id))
            }
            ProjectCapabilityRule::Provider { provider, model } => {
                is_valid_instance_id(provider) && model.as_deref().is_none_or(is_valid_model_id)
            }
            ProjectCapabilityRule::Harness { instance } => is_valid_instance_id(instance),
        };
        if !valid {
            return Err("Choose valid Provider, Model and harness IDs for the project.".into());
        }
    }
    Ok(())
}

/// Validates one Provider configuration.
pub fn validate_provider(provider: &ProviderConfig) -> Result<(), String> {
    if !is_valid_instance_id(&provider.id) {
        return Err(format!(
            "Invalid Provider ID {:?}: use 1-64 letters, digits, '-' or '_', starting with a letter or digit.",
            provider.id
        ));
    }
    let name = provider.name.trim();
    if name != provider.name
        || name.is_empty()
        || name.chars().count() > MAX_PROVIDER_NAME_CHARS
        || has_control(&provider.name)
    {
        return Err(format!(
            "Invalid name for Provider '{}': expected 1-{MAX_PROVIDER_NAME_CHARS} printable characters.",
            provider.id
        ));
    }
    if let Some(raw) = provider.base_url.as_deref() {
        let url = check_base_url(raw).map_err(|e| format!("Invalid base URL for Provider '{}': {e}", provider.id))?;
        if url.is_insecure() && !provider.allow_insecure_http {
            return Err(format!(
                "Provider '{}' uses plain HTTP to another machine. Use HTTPS, or allow plain HTTP for this Provider.",
                provider.id
            ));
        }
    }
    if provider.requires_secret() && provider.api_key_secret.is_none() {
        return Err(format!(
            "Provider '{}' calls {}'s hosted service and needs an API key secret name.",
            provider.id,
            provider.kind.label()
        ));
    }
    if let Some(secret) = provider.api_key_secret.as_deref()
        && !is_valid_secret_name(secret)
    {
        return Err(format!(
            "Invalid API key secret name {secret:?} for Provider '{}': use 1-128 letters, digits, '_', '-' or '.'.",
            provider.id
        ));
    }
    if provider.models.len() > MAX_PROVIDER_MODELS {
        return Err(format!(
            "Provider '{}' lists more than {MAX_PROVIDER_MODELS} Models.",
            provider.id
        ));
    }
    let mut models = HashSet::new();
    for model in provider.default_model.iter().chain(&provider.models) {
        if !is_valid_model_id(model) {
            return Err(format!("Invalid Model ID {model:?} for Provider '{}'.", provider.id));
        }
    }
    for model in &provider.models {
        if !models.insert(model.as_str()) {
            return Err(format!("Provider '{}' lists Model '{model}' twice.", provider.id));
        }
    }
    Ok(())
}

/// Validates the configured Providers and Capability slots against the
/// harness instances they may name.
pub fn validate_capabilities(
    providers: &[ProviderConfig],
    capabilities: &CapabilitySettings,
    instances: &[HarnessInstanceConfig],
) -> Result<(), String> {
    if providers.len() > MAX_PROVIDERS {
        return Err(format!("Configure up to {MAX_PROVIDERS} Providers."));
    }
    let mut ids = HashSet::new();
    let mut names = HashSet::new();
    for provider in providers {
        validate_provider(provider)?;
        if !ids.insert(provider.id.as_str()) {
            return Err(format!("Duplicate Provider ID '{}'.", provider.id));
        }
        if !names.insert(provider.name.trim().to_lowercase()) {
            return Err(format!("Duplicate Provider name '{}'.", provider.name.trim()));
        }
    }
    for (slot, target) in capabilities.slots() {
        match target {
            CapabilityTarget::Auto | CapabilityTarget::Off => {}
            CapabilityTarget::Provider { provider, model } => {
                if !ids.contains(provider.as_str()) {
                    return Err(format!(
                        "Capability {slot} names Provider '{provider}', which is not configured."
                    ));
                }
                if let Some(model) = model.as_deref()
                    && !is_valid_model_id(model)
                {
                    return Err(format!("Invalid Model ID {model:?} for capability {slot}."));
                }
            }
            CapabilityTarget::Harness { instance } => {
                if !instances.iter().any(|i| &i.id == instance) {
                    return Err(format!(
                        "Capability {slot} names harness instance '{instance}', which is not configured."
                    ));
                }
            }
        }
    }
    Ok(())
}

/// Validates a complete `LeverSettings` document.
pub fn validate_settings(settings: &LeverSettings) -> Result<(), String> {
    if !matches!(
        settings.version,
        BASIC_SETTINGS_VERSION
            | PROJECT_SETTINGS_VERSION
            | CAPABILITY_SETTINGS_VERSION
            | PROJECT_CAPABILITY_SETTINGS_VERSION
            | DELEGATION_SETTINGS_VERSION
            | MCP_SETTINGS_VERSION
            | COPY_RETENTION_SETTINGS_VERSION
            | SETTINGS_VERSION
    ) {
        return Err(format!("Unsupported settings file version {}.", settings.version));
    }
    if settings.version != settings.file_version() {
        return Err(format!(
            "Use settings version {} for these choices.",
            settings.file_version()
        ));
    }
    let mut ids = HashSet::new();
    let mut builtins = HashSet::new();
    for inst in &settings.instances {
        validate_instance(inst)?;
        if is_builtin(inst) && !builtins.insert(inst.kind) {
            return Err(format!("Duplicate built-in harness for {}.", inst.kind.label()));
        }
        if !ids.insert(inst.id.as_str()) {
            return Err(format!("Duplicate harness instance ID '{}'.", inst.id));
        }
    }
    crate::shared_mcp::validate_servers(&settings.mcp_servers)?;
    validate_new_thread(&settings.new_thread)?;
    for (id, mode) in &settings.new_thread.remembered_modes {
        if crowbar_protocol::lever::is_auto_mode(mode)
            || !crowbar_protocol::lever::is_known_mode(mode)
            || !settings.instance(id).is_some_and(|i| {
                i.kind.permits_mode(mode)
                    && i.kind.configured_access() == crowbar_protocol::lever::AccessMode::parse(mode).is_some()
            })
        {
            return Err("Choose access offered by this harness instance.".into());
        }
    }
    if let Some(mode) = settings.new_thread.mode.as_deref() {
        let instance = settings
            .new_thread
            .instance
            .as_deref()
            .and_then(|id| settings.instance(id));
        if instance.is_some_and(|i| !i.kind.permits_mode(i.kind.starting_mode(mode)))
            || (crowbar_protocol::lever::AccessMode::parse(mode).is_some()
                && !instance.is_some_and(|i| i.kind.configured_access()))
        {
            return Err("This harness does not offer the chosen access.".into());
        }
    }
    validate_titles(&settings.titles)?;
    if settings
        .machine
        .as_deref()
        .is_some_and(|label| !is_valid_instance_id(label))
    {
        return Err("Use 1-64 letters, digits, '-' or '_' for this machine's label.".into());
    }
    validate_delegation(&settings.delegation)?;
    validate_projects(&settings.project_delegation)?;
    validate_project_capabilities(&settings.project_capabilities)?;
    if settings
        .project_delegation
        .iter()
        .flat_map(|p| &p.allowed)
        .any(|id| !ids.contains(id.as_str()))
    {
        return Err("Choose configured harness instances for project delegation.".into());
    }
    validate_capabilities(&settings.providers, &settings.capabilities, &settings.instances)?;
    Ok(())
}

/// Normalizes an instance's fields (trimming whitespace, filling default accent,
/// and assigning an isolated default config folder to added instances that use one).
pub fn normalize_instance(mut inst: HarnessInstanceConfig) -> HarnessInstanceConfig {
    let spec = factory::describe(inst.kind);
    inst.name = inst.name.trim().to_string();
    inst.program = inst.program.trim().to_string();
    inst.config_dir = inst.config_dir.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    if !is_builtin(&inst) && inst.config_dir.is_none() {
        inst.config_dir = inst.kind.isolated_config_dir(crowbar_fs::PERSON_CONFIG_DIR, &inst.id);
    }
    if inst.accent.trim().is_empty() {
        inst.accent = spec.default_accent.to_string();
    } else {
        inst.accent = inst.accent.trim().to_string();
    }
    if !inst.kind.native_background_compaction() && !inst.kind.idle_compaction() {
        inst.background_compaction = None;
    }
    if !spec.supports_free_hosted_models {
        inst.free_hosted_models = false;
    }
    inst
}

/// Ensures all built-in harness instances are present in `instances`. A
/// built-in omitted from a hand-edited settings file is restored disabled so it
/// can never disappear while respecting the author's intent not to enable it.
fn ensure_builtins_present(instances: &mut Vec<HarnessInstanceConfig>) {
    for mut builtin in default_instances() {
        if instances.iter().any(|i| i.kind == builtin.kind && is_builtin(i)) {
            continue;
        }
        if factory::describe(builtin.kind).allow_builtin_suffix {
            let base = builtin.id.clone();
            let mut n = 2;
            while instances.iter().any(|i| i.id == builtin.id) {
                builtin.id = format!("{base}-{n}");
                n += 1;
            }
        }
        builtin.enabled = false;
        instances.push(builtin);
    }
}

/// Outcome of reading Lever's settings file from disk.
#[derive(Debug)]
pub enum ReadSettings {
    Missing,
    Loaded(Box<LeverSettings>, Vec<u8>),
    Error(String),
}

/// Reads and validates Lever's settings file without blocking on FIFOs or
/// loading unbounded files.
pub fn read_settings_file(path: &Path) -> ReadSettings {
    let raw = match read_regular_bounded(path, MAX_SETTINGS_BYTES as u64) {
        Ok(raw) => raw,
        Err(ReadError::NotFound(_)) if !path.is_symlink() => return ReadSettings::Missing,
        Err(ReadError::NotRegularFile) => {
            return ReadSettings::Error(format!("Settings path {} is not a regular file.", path.display()));
        }
        Err(ReadError::TooLarge { max_bytes }) => {
            return ReadSettings::Error(format!(
                "Settings file {} is larger than {max_bytes} bytes.",
                path.display()
            ));
        }
        Err(ReadError::NotFound(e) | ReadError::PermissionDenied(e) | ReadError::Io(e)) => {
            return ReadSettings::Error(format!("Could not read settings file {}: {e}", path.display()));
        }
    };
    if !raw.trim_ascii_start().starts_with(b"{") {
        return ReadSettings::Error("Lever settings must be a JSON object.".into());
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
    ReadSettings::Loaded(Box::new(settings), raw)
}

/// Atomically writes `settings` to `path` with mode `0600` (whole or not at
/// all). Returns the exact serialized bytes written.
pub fn write_settings_file(path: &Path, settings: &LeverSettings) -> Result<Vec<u8>, String> {
    validate_settings(settings)?;
    if path.parent().is_none_or(|p| p.as_os_str().is_empty()) {
        return Err(format!("Settings path {} has no parent directory.", path.display()));
    }
    let mut bytes = serde_json::to_vec_pretty(settings).map_err(|e| format!("Could not serialize settings: {e}"))?;
    bytes.push(b'\n');
    if bytes.len() > MAX_SETTINGS_BYTES {
        return Err(format!(
            "Settings file {} would exceed {} bytes.",
            path.display(),
            MAX_SETTINGS_BYTES
        ));
    }
    write_private_atomic(path, &bytes).map_err(|e| format!("Could not write settings file {}: {e}", path.display()))?;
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
    watcher: Option<DirWatcher>,
    settings: LeverSettings,
    has_valid_settings: bool,
    error: Option<String>,
    last_raw: Option<Vec<u8>>,
    revisions: HashMap<String, String>,
    project_revision: u64,
    retention_current: Arc<Mutex<bool>>,
    reload_pending: bool,
}

pub(crate) struct CopyRemovalCheck {
    retention_current: Arc<Mutex<bool>>,
    file_current: Box<dyn Fn() -> bool + Send>,
}

impl CopyRemovalCheck {
    pub(crate) fn hold(&self) -> Option<MutexGuard<'_, bool>> {
        let guard = self.retention_current.try_lock().ok()?;
        (*guard && (self.file_current)()).then_some(guard)
    }
}

fn matches_saved_settings(path: &Path, expected: Option<&[u8]>) -> bool {
    match read_regular_bounded(path, MAX_SETTINGS_BYTES as u64) {
        Ok(raw) => Some(raw.as_slice()) == expected,
        Err(ReadError::NotFound(_)) => expected.is_none() && !path.is_symlink(),
        Err(_) => false,
    }
}

impl SettingsManager {
    /// Opens `path` as Lever's settings file, falling back to fresh-install
    /// defaults when missing (or when unreadable at startup, recording the
    /// error), and arms an `inotify` watcher on it.
    pub fn from_file(path: PathBuf) -> Self {
        let watcher = DirWatcher::replacing(Vec::new(), SETTINGS_EVENTS)
            .ok()
            .map(|(mut watcher, _)| {
                arm_settings_watch(&mut watcher, &path, settings_targets(&path));
                watcher
            });
        let (settings, error, last_raw) = match read_settings_file(&path) {
            ReadSettings::Missing => (LeverSettings::default(), None, None),
            ReadSettings::Loaded(s, raw) => (*s, None, Some(raw)),
            ReadSettings::Error(err) => (LeverSettings::default(), Some(err), None),
        };
        Self {
            path: Some(path),
            watcher,
            settings,
            has_valid_settings: error.is_none(),
            error,
            last_raw,
            revisions: HashMap::new(),
            project_revision: 0,
            retention_current: Arc::new(Mutex::new(true)),
            reload_pending: false,
        }
    }

    /// Creates an in-memory settings manager with no backing file (for
    /// in-process unit tests).
    #[cfg(any(test, feature = "test-support"))]
    pub fn in_memory(settings: LeverSettings) -> Self {
        Self {
            path: None,
            watcher: None,
            settings,
            has_valid_settings: true,
            error: None,
            last_raw: None,
            revisions: HashMap::new(),
            project_revision: 0,
            retention_current: Arc::new(Mutex::new(true)),
            reload_pending: false,
        }
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    pub fn path_string(&self) -> Option<String> {
        self.path.as_ref().map(|p| p.to_string_lossy().into_owned())
    }

    pub fn watcher_fd(&self) -> Option<RawFd> {
        self.watcher.as_ref().map(DirWatcher::raw_fd)
    }

    pub fn settings(&self) -> &LeverSettings {
        &self.settings
    }

    pub(crate) fn project_budgets(&self) -> Option<&crowbar_protocol::lever::ProjectBudgets> {
        self.has_valid_settings.then_some(&self.settings.delegation.resources)
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub(crate) fn reload_pending(&self) -> bool {
        self.reload_pending
    }

    /// Drains the file watcher and reloads the settings file if it changed.
    /// A bad file leaves `self.settings` (the last good settings) untouched.
    pub fn on_watcher_readable(&mut self) -> ReloadOutcome {
        let changed = self.watcher.as_mut().is_some_and(|watcher| watcher.drain().changed);
        if !changed && !self.reload_pending {
            return ReloadOutcome::Unchanged;
        }
        self.reload_now()
    }

    /// Re-reads the backing settings file unconditionally.
    pub fn reload_now(&mut self) -> ReloadOutcome {
        let current = self.retention_current.clone();
        let mut active = match current.try_lock() {
            Ok(active) => active,
            Err(std::sync::TryLockError::Poisoned(lock)) => lock.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => {
                self.reload_pending = true;
                return ReloadOutcome::Unchanged;
            }
        };
        self.reload_pending = false;
        let outcome = self.reload_file();
        if outcome != ReloadOutcome::Unchanged {
            *active = false;
            self.retention_current = Arc::new(Mutex::new(true));
        }
        outcome
    }

    fn reload_file(&mut self) -> ReloadOutcome {
        let Some(path) = self.path.as_ref() else {
            return ReloadOutcome::Unchanged;
        };
        if let Some(watcher) = self.watcher.as_mut() {
            arm_settings_watch(watcher, path, settings_targets(path));
        }
        match read_settings_file(path) {
            ReadSettings::Missing if self.last_raw.is_some() || self.error.is_some() => self.reload_failed(
                "Lever’s settings file is missing. Restore it or restart Lever to use the defaults.".into(),
            ),
            ReadSettings::Missing => ReloadOutcome::Unchanged,
            ReadSettings::Loaded(next, raw) => {
                let next = *next;
                if self.last_raw.as_deref() == Some(raw.as_slice()) && self.error.is_none() {
                    return ReloadOutcome::Unchanged;
                }
                let changed = self.settings != next || self.error.is_some();
                self.activate(next);
                self.error = None;
                self.last_raw = Some(raw);
                if changed {
                    ReloadOutcome::Updated
                } else {
                    ReloadOutcome::Unchanged
                }
            }
            ReadSettings::Error(err) => self.reload_failed(err),
        }
    }

    fn reload_failed(&mut self, err: String) -> ReloadOutcome {
        if self.error.as_deref() == Some(err.as_str()) {
            return ReloadOutcome::Unchanged;
        }
        self.revisions.clear();
        self.project_revision = self.project_revision.wrapping_add(1);
        self.error = Some(err.clone());
        self.last_raw = None;
        ReloadOutcome::Error(err)
    }

    pub(crate) fn project_revision(&self) -> u64 {
        self.project_revision
    }

    fn activate(&mut self, next: LeverSettings) {
        self.has_valid_settings = true;
        if self.settings.instances != next.instances
            || self.settings.project_delegation != next.project_delegation
            || self.settings.project_capabilities != next.project_capabilities
            || self.settings.capabilities != next.capabilities
            || self.settings.providers != next.providers
            || self.settings.delegation != next.delegation
        {
            self.project_revision = self.project_revision.wrapping_add(1);
        }
        self.revisions.retain(|id, _| {
            next.instance(id)
                .is_some_and(|instance| self.settings.instance(id) == Some(instance))
        });
        self.settings = next;
    }

    pub(crate) fn instance_revision(&mut self, expected: &HarnessInstanceConfig) -> Option<String> {
        if self.settings.instance(&expected.id) != Some(expected) || !self.backing_file_unchanged() {
            return None;
        }
        Some(
            self.revisions
                .entry(expected.id.clone())
                .or_insert_with(|| crate::sys::random_hex(16))
                .clone(),
        )
    }

    pub(crate) fn matches_revision(&self, id: &str, revision: &str) -> bool {
        self.revisions.get(id).is_some_and(|current| current == revision) && self.backing_file_unchanged()
    }

    pub(crate) fn backing_file_unchanged(&self) -> bool {
        self.path()
            .is_none_or(|path| self.error.is_none() && matches_saved_settings(path, self.last_raw.as_deref()))
    }

    pub(crate) fn check_on_worker(&self) -> impl Fn() -> bool + Send + Sync + 'static {
        let path = self.path().map(Path::to_path_buf);
        let expected = self.last_raw.clone();
        let readable = self.error.is_none();
        move || {
            readable
                && path
                    .as_deref()
                    .is_none_or(|path| matches_saved_settings(path, expected.as_deref()))
        }
    }

    pub(crate) fn copy_removal_check(&self) -> CopyRemovalCheck {
        CopyRemovalCheck {
            retention_current: self.retention_current.clone(),
            file_current: Box::new(self.check_on_worker()),
        }
    }

    /// Validates, atomically persists (when file-backed), and activates `next`.
    pub fn save(&mut self, mut next: LeverSettings) -> Result<(), String> {
        if self.reload_pending {
            return Err("Lever is reading a change to the settings file. Try again in a moment.".into());
        }
        next.version = next.file_version();
        next.instances = next.instances.into_iter().map(normalize_instance).collect();
        ensure_builtins_present(&mut next.instances);
        validate_settings(&next)?;
        let current = self.retention_current.clone();
        let changing = (next.copy_retention != self.settings.copy_retention)
            .then(|| {
                current
                    .try_lock()
                    .map_err(|_| "Lever is finishing a copy removal. Choose the period again.")
            })
            .transpose()?;
        if let Some(path) = self.path.as_ref() {
            let raw = write_settings_file(path, &next)?;
            self.last_raw = Some(raw);
        }
        if let Some(mut active) = changing {
            *active = false;
            self.retention_current = Arc::new(Mutex::new(true));
        }
        self.activate(next);
        self.error = None;
        Ok(())
    }

    /// Turns on free hosted Models as the store last kept the choice, when no
    /// settings file says.
    pub fn restore_free_models_if_no_file(&mut self, enabled: bool) {
        if self.last_raw.is_none()
            && self.error.is_none()
            && enabled
            && let Some(oc) = self.settings.instance_mut(OPENCODE_INSTANCE_ID)
        {
            oc.free_hosted_models = true;
        }
    }

    /// Takes the starting mode as the store last kept it, when no settings
    /// file says.
    pub fn restore_default_mode_if_no_file(&mut self, mode: &str) {
        if self.last_raw.is_none()
            && self.error.is_none()
            && self.settings.new_thread.mode.is_none()
            && STARTING_MODES.contains(&mode)
        {
            self.settings.new_thread.mode = Some(mode.to_string());
        }
    }
}

const SETTINGS_EVENTS: u32 = libc::IN_MODIFY
    | libc::IN_ATTRIB
    | libc::IN_CREATE
    | libc::IN_MOVED_FROM
    | libc::IN_MOVED_TO
    | libc::IN_DELETE
    | libc::IN_DELETE_SELF
    | libc::IN_MOVE_SELF;

fn arm_settings_watch(watcher: &mut DirWatcher, path: &Path, mut targets: Vec<Target>) {
    for _ in 0..16 {
        watcher.replace_targets(targets.clone());
        let current = settings_targets(path);
        if current == targets {
            break;
        }
        targets = current;
    }
}

fn settings_targets(path: &Path) -> Vec<Target> {
    let mut targets = Vec::new();
    let mut dir = PathBuf::from(".");
    let mut remaining = path.to_path_buf();
    'resolve: for _ in 0..=40 {
        let mut parts = remaining.components();
        while let Some(part) = parts.next() {
            let std::path::Component::Normal(name) = part else {
                dir.push(part);
                continue;
            };
            let target = Target {
                dir: dir.clone(),
                filenames: vec![name.to_string_lossy().into_owned()],
            };
            if !targets.contains(&target) {
                targets.push(target);
            }
            let entry = dir.join(name);
            if !parts.as_path().as_os_str().is_empty() && entry.symlink_metadata().is_ok_and(|meta| meta.is_dir()) {
                dir = entry;
                continue;
            }
            if let Ok(link) = entry.read_link() {
                remaining = link.join(parts.as_path());
                continue 'resolve;
            }
            return targets;
        }
        break;
    }
    targets
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sys;
    use crowbar_protocol::lever::{DEFAULT_OPENCODE_PROGRAM, InstanceModelsConfig};
    use std::collections::BTreeMap;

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
        assert_eq!(mgr.settings().instances.len(), 4);
        let oc = mgr.settings().instance(OPENCODE_INSTANCE_ID).unwrap();
        assert!(oc.enabled);
        assert_eq!(oc.program, DEFAULT_OPENCODE_PROGRAM);
        assert_eq!(oc.args, vec!["acp"]);
        assert!(!oc.free_hosted_models);
        let cc = mgr.settings().instance(CLAUDE_CODE_INSTANCE_ID).unwrap();
        assert!(!cc.enabled);
        assert_eq!(cc.kind, HarnessKind::ClaudeCode);
        assert_eq!(mgr.settings().instance(CODEX_INSTANCE_ID), Some(&builtin_codex()));
        assert!(!builtin_codex().enabled);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn remove_settings_after_loading(invalid: bool) {
        let dir = temp_dir("deleted");
        let path = dir.join("lever.json");
        let mut manager = SettingsManager::from_file(path.clone());
        let mut settings = LeverSettings::default();
        settings.project_delegation.push(ProjectDelegation {
            folder: dir.to_str().unwrap().into(),
            allowed: Default::default(),
        });
        manager.save(settings).unwrap();
        manager.on_watcher_readable();
        let saved = manager.settings().clone();
        if invalid {
            std::fs::write(&path, "{").unwrap();
            assert!(matches!(manager.on_watcher_readable(), ReloadOutcome::Error(_)));
            assert!(manager.error().unwrap().contains("JSON"));
        }
        std::fs::remove_file(&path).unwrap();
        let change = manager.on_watcher_readable();
        let reason = manager.error().unwrap_or_default().to_lowercase();
        assert!(
            reason.contains("missing"),
            "deleted file, previous parse error {invalid}: {change:?}"
        );
        assert!(reason.contains("restore") && reason.contains("restart"), "{reason}");
        assert!(matches!(change, ReloadOutcome::Error(_)));
        assert_eq!(manager.settings(), &saved);
        assert!(!manager.backing_file_unchanged());
        assert_eq!(manager.reload_now(), ReloadOutcome::Unchanged);
        write_settings_file(&path, &saved).unwrap();
        assert_eq!(manager.on_watcher_readable(), ReloadOutcome::Updated);
        assert!(manager.error().is_none());
        assert!(manager.backing_file_unchanged());
        assert_eq!(manager.settings(), &saved);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn deleted_settings_explain_how_to_restore_the_file_and_keep_its_limits() {
        remove_settings_after_loading(false);
    }

    #[test]
    fn deleted_settings_replace_an_old_parse_error_with_the_missing_file_reason() {
        remove_settings_after_loading(true);
    }

    #[test]
    fn an_untouched_install_inherits_defaults_and_saved_choices_survive_migration() {
        let dir = temp_dir("starting-modes");
        for mode in [None, Some("ask-first"), Some("full-access"), Some("auto")] {
            let path = dir.join(mode.unwrap_or("unset"));
            let mut mgr = SettingsManager::from_file(path.clone());
            if let Some(mode) = mode {
                mgr.restore_default_mode_if_no_file(mode);
            }
            assert_eq!(mgr.settings().new_thread.mode.as_deref(), mode);
            mgr.save(mgr.settings().clone()).unwrap();
            let mut reloaded = SettingsManager::from_file(path);
            reloaded.restore_default_mode_if_no_file("full-access");
            assert_eq!(reloaded.settings().new_thread.mode.as_deref(), mode);
            let start = &reloaded.settings().new_thread;
            assert_eq!(
                start.start_mode(Some(&builtin_opencode())),
                if mode == Some("ask-first") {
                    "ask-first"
                } else {
                    "full-access"
                }
            );
            assert_eq!(start.start_mode(Some(&builtin_claude_code())), mode.unwrap_or("auto"));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_revision_expires_on_removal_recreation_or_restart() {
        let dir = temp_dir("revision");
        let path = dir.join("lever.json");
        let mut mgr = SettingsManager::from_file(path.clone());
        let mut config = builtin_codex();
        config.id = "other".into();
        let mut added = mgr.settings().clone();
        added.instances.push(normalize_instance(config));
        mgr.save(added.clone()).unwrap();
        let other = added.instance("other").unwrap();
        let revision = mgr.instance_revision(other).unwrap();
        assert!(mgr.matches_revision("other", &revision));
        assert!(!mgr.matches_revision(CODEX_INSTANCE_ID, &revision));
        let restarted = SettingsManager::from_file(path.clone());
        assert!(!restarted.matches_revision("other", &revision));

        mgr.save(LeverSettings::default()).unwrap();
        mgr.save(added.clone()).unwrap();
        assert!(!mgr.matches_revision("other", &revision));
        let restored = mgr.instance_revision(other).unwrap();
        assert_ne!(restored, revision);
        let mut changed = added.clone();
        changed.instance_mut("other").unwrap().name = "New name".into();
        write_settings_file(&path, &changed).unwrap();
        assert!(!mgr.matches_revision("other", &restored));
        assert_eq!(mgr.reload_now(), ReloadOutcome::Updated);
        write_settings_file(&path, &added).unwrap();
        assert_eq!(mgr.reload_now(), ReloadOutcome::Updated);
        assert!(!mgr.matches_revision("other", &restored));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn an_edit_on_disk_is_visible_before_the_settings_watcher_runs() {
        let dir = temp_dir("pending-edit");
        let path = dir.join("lever.json");
        let mut mgr = SettingsManager::from_file(path.clone());
        assert!(mgr.backing_file_unchanged());
        mgr.save(mgr.settings().clone()).unwrap();
        assert!(mgr.backing_file_unchanged());
        let mut edited = mgr.settings().clone();
        edited.instances[0].enabled = false;
        write_settings_file(&path, &edited).unwrap();
        assert!(!mgr.backing_file_unchanged());
        assert_eq!(mgr.reload_now(), ReloadOutcome::Updated);
        assert!(mgr.backing_file_unchanged());
        std::fs::remove_file(&path).unwrap();
        assert!(!mgr.backing_file_unchanged());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn project_limits_cannot_disappear_through_a_malformed_settings_file() {
        let dir = temp_dir("project-settings");
        let path = dir.join("lever.json");
        let mut mgr = SettingsManager::from_file(path.clone());
        let mut settings = mgr.settings().clone();
        settings.project_delegation.push(ProjectDelegation {
            folder: dir.to_str().unwrap().into(),
            allowed: Default::default(),
        });
        mgr.save(settings).unwrap();
        let saved = mgr.settings().clone();
        assert_eq!(saved.version, 2);
        let json = serde_json::to_value(&saved).unwrap();
        for bad in [
            serde_json::json!([]),
            serde_json::json!({"version": 2}),
            serde_json::json!({"version": 1, "project_delegation":json["project_delegation"]}),
            serde_json::json!({"version": 2, "project_delegation":[{"folder":dir,"allowed":["missing"]}]}),
            serde_json::json!({"version": 3, "project_delegation":json["project_delegation"]}),
        ] {
            std::fs::write(&path, serde_json::to_vec(&bad).unwrap()).unwrap();
            assert!(matches!(mgr.reload_now(), ReloadOutcome::Error(_)));
            assert_eq!(mgr.settings(), &saved);
            assert!(mgr.error().is_some());
            write_settings_file(&path, &saved).unwrap();
            assert_eq!(mgr.reload_now(), ReloadOutcome::Updated);
        }
        std::fs::remove_dir_all(dir).unwrap();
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
            background_compaction: None,
            prompt_suggestions: true,
            models: InstanceModelsConfig::default(),
            watch_paths: Vec::new(),
        });
        mgr.save(next.clone()).unwrap();
        assert_eq!(mgr.settings().instances.len(), 5);

        std::fs::write(&path, "{ not json").unwrap();
        let outcome = mgr.reload_now();
        assert!(matches!(outcome, ReloadOutcome::Error(_)));
        assert!(mgr.error().is_some());
        assert_eq!(mgr.settings(), &next, "last good settings stay in place");

        write_settings_file(&path, &LeverSettings::default()).unwrap();
        assert_eq!(mgr.reload_now(), ReloadOutcome::Updated);
        assert!(mgr.error().is_none());
        assert_eq!(mgr.settings().instances.len(), 4);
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

        let default_env = effective_env(&builtin_opencode());
        assert!(default_env.is_empty());
    }

    #[test]
    fn antigravity_can_be_pinned_with_each_starting_mode_it_offers() {
        let mut settings = LeverSettings::default();
        settings.new_thread.instance = Some(ANTIGRAVITY_INSTANCE_ID.into());
        for (mode, valid) in [("full-access", true), ("ask-first", true), ("unrestricted", false)] {
            settings.new_thread.mode = Some(mode.into());
            assert_eq!(validate_settings(&settings).is_ok(), valid, "{mode}");
        }
    }

    #[test]
    fn an_existing_acp_command_keeps_its_id_and_selection_when_antigravity_is_added() {
        let dir = temp_dir("upgrade-agy");
        let path = dir.join("lever.json");
        let mut settings = LeverSettings::default();
        settings.instances.retain(|i| i.kind != HarnessKind::Antigravity);
        let custom = HarnessInstanceConfig {
            kind: HarnessKind::Acp,
            id: ANTIGRAVITY_INSTANCE_ID.into(),
            name: "My command".into(),
            program: "custom".into(),
            ..builtin_opencode()
        };
        settings.instances.push(custom.clone());
        settings.new_thread.instance = Some(custom.id.clone());
        write_settings_file(&path, &settings).unwrap();
        let mgr = SettingsManager::from_file(path);
        assert!(mgr.error().is_none());
        assert_eq!(mgr.settings().instance(&custom.id), Some(&custom));
        assert_eq!(mgr.settings().new_thread, settings.new_thread);
        let builtin = mgr.settings().instance("builtin-antigravity-2").unwrap();
        assert_eq!(builtin.kind, HarnessKind::Antigravity);
        assert!(!builtin.enabled);
        assert_eq!(builtin_default(builtin).as_ref(), Some(builtin));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn an_existing_codex_instance_keeps_its_own_kind_name_and_id_after_upgrade() {
        let dir = temp_dir("upgrade");
        let path = dir.join("lever.json");
        let mut custom = builtin_opencode();
        custom.kind = HarnessKind::Acp;
        custom.id = "codex".into();
        custom.name = "Codex".into();
        custom.program = "custom-wrapper".into();
        let mut settings = LeverSettings::default();
        settings.instances.retain(|i| i.kind != HarnessKind::Codex);
        settings.instances.push(custom.clone());
        settings.new_thread.instance = Some(custom.id.clone());
        write_settings_file(&path, &settings).unwrap();
        let mgr = SettingsManager::from_file(path);
        assert!(mgr.error().is_none());
        assert_eq!(mgr.settings().instance("codex"), Some(&custom));
        assert_eq!(mgr.settings().new_thread.instance.as_deref(), Some("codex"));
        assert_eq!(mgr.settings().instance(CODEX_INSTANCE_ID), Some(&builtin_codex()));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn old_instances_occupying_builtin_ids_keep_their_settings_after_reload_and_reset() {
        let dir = temp_dir("occupied-ids");
        let path = dir.join("lever.json");
        let mut settings = LeverSettings::default();
        settings.instances.retain(|i| i.kind != HarnessKind::Codex);
        let first_custom = settings.instances.len();
        for id in [CODEX_INSTANCE_ID, "builtin-codex-2"] {
            settings.instances.push(HarnessInstanceConfig {
                id: id.into(),
                kind: HarnessKind::Acp,
                program: "custom".into(),
                ..builtin_opencode()
            });
        }
        write_settings_file(&path, &settings).unwrap();
        let mut mgr = SettingsManager::from_file(path.clone());
        assert!(mgr.error().is_none());
        let mut after = mgr.settings().clone();
        for custom in &settings.instances[first_custom..] {
            assert_eq!(after.instance(&custom.id), Some(custom));
            assert!(builtin_default(custom).is_none());
        }
        let builtin = after.instance_mut("builtin-codex-3").unwrap();
        assert!(is_builtin(builtin));
        builtin.enabled = true;
        *builtin = builtin_default(builtin).unwrap();
        assert_eq!(builtin.id, "builtin-codex-3");
        assert!(!builtin.enabled);
        assert!(builtin.config_dir.is_none());
        after.instances.retain(|i| i.id != CODEX_INSTANCE_ID);
        mgr.save(after.clone()).unwrap();
        assert_eq!(SettingsManager::from_file(path).settings(), &after);
        std::fs::remove_dir_all(dir).unwrap();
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
        assert_eq!(loaded.instances.len(), 4);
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
        assert_eq!(mgr.settings().instances.len(), 4);

        let mut updated = LeverSettings::default();
        updated.new_thread.mode = Some("full-access".into());
        write_settings_file(&path, &updated).unwrap();

        assert_eq!(mgr.on_watcher_readable(), ReloadOutcome::Updated);
        assert_eq!(mgr.settings().new_thread.mode.as_deref(), Some("full-access"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn watcher_finds_a_settings_folder_created_between_lookup_and_watch_placement() {
        let dir = temp_dir("staged");
        let path = dir.join("config/app/lever.json");
        let mut manager = SettingsManager::from_file(path.clone());
        std::fs::create_dir(dir.join("config")).unwrap();
        let watcher = manager.watcher.as_mut().unwrap();
        assert!(watcher.drain().changed);
        let planned = settings_targets(&path);
        std::fs::create_dir(dir.join("config/app")).unwrap();
        arm_settings_watch(watcher, &path, planned);
        assert!(matches!(read_settings_file(&path), ReadSettings::Missing));
        let mut settings = LeverSettings::default();
        settings.new_thread.mode = Some("full-access".into());
        write_settings_file(&path, &settings).unwrap();
        assert_eq!(manager.on_watcher_readable(), ReloadOutcome::Updated);
        assert_eq!(manager.settings().new_thread.mode.as_deref(), Some("full-access"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn watcher_recovers_when_read_permission_on_the_settings_file_returns() {
        use std::os::unix::fs::PermissionsExt;

        let dir = temp_dir("permissions");
        let path = dir.join("lever.json");
        write_settings_file(&path, &LeverSettings::default()).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
        let mut manager = SettingsManager::from_file(path.clone());
        let unreadable = manager.error().is_some();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        if unreadable {
            assert_eq!(manager.on_watcher_readable(), ReloadOutcome::Updated);
            assert!(manager.error().is_none());
        } else {
            assert!(manager.watcher.as_mut().unwrap().drain().changed);
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn watcher_follows_a_retargeted_settings_link_even_when_the_contents_match() {
        use std::os::unix::fs::symlink;

        let dir = temp_dir("linked");
        let path = dir.join("lever.json");
        let link = dir.join("active");
        let first = dir.join("one/settings");
        let second = dir.join("two/settings");
        let mut settings = LeverSettings::default();
        write_settings_file(&first, &settings).unwrap();
        write_settings_file(&second, &settings).unwrap();
        symlink("one/settings", &link).unwrap();
        symlink("active", &path).unwrap();
        let mut manager = SettingsManager::from_file(path);
        symlink("two/settings", dir.join("next")).unwrap();
        std::fs::rename(dir.join("next"), &link).unwrap();
        assert_eq!(manager.on_watcher_readable(), ReloadOutcome::Unchanged);
        settings.new_thread.mode = Some("full-access".into());
        write_settings_file(&second, &settings).unwrap();
        assert_eq!(manager.on_watcher_readable(), ReloadOutcome::Updated);
        assert_eq!(manager.settings().new_thread.mode.as_deref(), Some("full-access"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_broken_settings_link_waits_for_its_destination_to_appear() {
        let dir = temp_dir("missing-target");
        let path = dir.join("lever.json");
        let mut manager = SettingsManager::from_file(path.clone());
        std::os::unix::fs::symlink("active/settings", &path).unwrap();
        assert!(!manager.backing_file_unchanged());
        assert!(matches!(manager.on_watcher_readable(), ReloadOutcome::Error(_)));
        write_settings_file(&dir.join("active/settings"), &LeverSettings::default()).unwrap();
        assert_eq!(manager.on_watcher_readable(), ReloadOutcome::Updated);
        assert!(manager.error().is_none());
        assert!(manager.backing_file_unchanged());
        std::fs::remove_dir_all(dir).unwrap();
    }

    fn a_provider(id: &str, name: &str) -> ProviderConfig {
        ProviderConfig {
            id: id.into(),
            kind: crowbar_protocol::lever::ProviderKind::OpenaiImages,
            name: name.into(),
            base_url: None,
            api_key_secret: Some("API_KEY".into()),
            default_model: None,
            models: Vec::new(),
            enabled: true,
            allow_insecure_http: false,
        }
    }

    fn with_capabilities() -> LeverSettings {
        let mut settings = LeverSettings::default();
        settings.providers.push(a_provider("openai", "OpenAI"));
        settings.providers.push(ProviderConfig {
            api_key_secret: None,
            base_url: Some("http://127.0.0.1:8080/v1beta".into()),
            models: vec!["gemini-2.5-flash-image".into(), "local-model".into()],
            default_model: Some("local-model".into()),
            ..a_provider("local", "Local")
        });
        settings.capabilities.image_generation = CapabilityTarget::Provider {
            provider: "local".into(),
            model: Some("gemini-2.5-flash-image".into()),
        };
        settings
    }

    #[test]
    fn providers_and_capabilities_round_trip_and_choose_the_settings_version() {
        let dir = temp_dir("capabilities-round-trip");
        let path = dir.join("lever.json");
        for (settings, version) in [
            (LeverSettings::default(), 1),
            (with_capabilities(), 3),
            (
                LeverSettings {
                    capabilities: CapabilitySettings {
                        image_generation: CapabilityTarget::Off,
                    },
                    ..LeverSettings::default()
                },
                3,
            ),
            (
                LeverSettings {
                    capabilities: CapabilitySettings {
                        image_generation: CapabilityTarget::Harness {
                            instance: ANTIGRAVITY_INSTANCE_ID.into(),
                        },
                    },
                    ..LeverSettings::default()
                },
                3,
            ),
        ] {
            let mut mgr = SettingsManager::from_file(path.clone());
            mgr.save(settings.clone()).unwrap();
            assert_eq!(mgr.settings().version, version);
            let raw = std::fs::read(&path).unwrap();
            let json: serde_json::Value = serde_json::from_slice(&raw).unwrap();
            assert_eq!(json["version"], version);
            assert_eq!(json.get("providers").is_some(), !settings.providers.is_empty());
            assert_eq!(json.get("capabilities").is_some(), !settings.capabilities.is_default());
            let ReadSettings::Loaded(loaded, _) = read_settings_file(&path) else {
                panic!("expected loaded settings");
            };
            assert_eq!(loaded.providers, settings.providers);
            assert_eq!(loaded.capabilities, settings.capabilities);
            assert_eq!(&*loaded, mgr.settings());
            std::fs::remove_file(&path).unwrap();
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn earlier_settings_files_load_with_no_providers_and_automatic_and_move_to_version_three_on_save() {
        let dir = temp_dir("capabilities-migrate");
        let path = dir.join("lever.json");
        for raw in [
            serde_json::json!({"version": 1}),
            serde_json::json!({"version": 1, "instances": []}),
            serde_json::json!({"version": 2, "project_delegation": [{"folder": dir, "allowed": []}]}),
        ] {
            std::fs::write(&path, serde_json::to_vec(&raw).unwrap()).unwrap();
            let mut mgr = SettingsManager::from_file(path.clone());
            assert!(mgr.error().is_none(), "{raw}: {:?}", mgr.error());
            assert!(mgr.settings().providers.is_empty());
            assert!(mgr.settings().capabilities.image_generation.is_auto());
            let before = mgr.settings().clone();
            mgr.save(before.clone()).unwrap();
            assert_eq!(mgr.settings().version, before.version);
            let mut next = before;
            next.providers.push(a_provider("openai", "OpenAI"));
            mgr.save(next).unwrap();
            assert_eq!(mgr.settings().version, CAPABILITY_SETTINGS_VERSION);
            assert_eq!(SettingsManager::from_file(path.clone()).settings(), mgr.settings());
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn adding_and_removing_a_project_capability_round_trips_each_earlier_file_version() {
        let dir = temp_dir("project-capability-versions");
        let path = dir.join("lever.json");
        for delegation in [false, true] {
            for providers in [false, true] {
                let mut original = if providers {
                    with_capabilities()
                } else {
                    LeverSettings::default()
                };
                if delegation {
                    original.project_delegation.push(ProjectDelegation {
                        folder: "/work".into(),
                        allowed: Default::default(),
                    });
                }
                let mut manager = SettingsManager::from_file(path.clone());
                manager.save(original).unwrap();
                let saved = manager.settings().clone();
                assert_eq!(
                    saved.version,
                    if providers {
                        3
                    } else if delegation {
                        2
                    } else {
                        1
                    }
                );
                let mut next = saved.clone();
                next.project_capabilities.push(ProjectCapabilityPolicy {
                    folder: "/work".into(),
                    image_generation: ProjectCapabilityRule::Provider {
                        provider: "missing".into(),
                        model: Some("ink".into()),
                    },
                });
                manager.save(next).unwrap();
                let loaded = SettingsManager::from_file(path.clone());
                assert_eq!(loaded.settings().version, 4);
                assert_eq!(loaded.settings(), manager.settings());
                let mut cleared = loaded.settings().clone();
                cleared.project_capabilities.clear();
                manager.save(cleared).unwrap();
                assert_eq!(SettingsManager::from_file(path.clone()).settings(), &saved);
            }
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn project_places_round_trip_and_a_bad_override_keeps_the_last_good_settings() {
        let dir = temp_dir("project-places");
        let path = dir.join("lever.json");
        let mut manager = SettingsManager::from_file(path.clone());
        let mut settings = LeverSettings::default();
        settings.delegation.per_project = 4;
        settings.delegation.project_limits.insert("p-book".into(), 1);
        manager.save(settings).unwrap();
        let loaded = SettingsManager::from_file(path.clone());
        assert_eq!(loaded.settings(), manager.settings());
        assert_eq!(loaded.settings().version, DELEGATION_SETTINGS_VERSION);
        assert_eq!(loaded.settings().delegation.project_limit("p-book"), 1);
        assert_eq!(loaded.settings().delegation.project_limit("p-other"), 4);
        for (part, value) in [
            ("per_project", serde_json::json!(0)),
            ("per_project", serde_json::json!(17)),
            ("project_limits", serde_json::json!({"p-book":0})),
            ("project_limits", serde_json::json!({"p-book":17})),
            ("project_limits", serde_json::json!({"":2})),
        ] {
            let mut bad = serde_json::to_value(manager.settings()).unwrap();
            bad["delegation"][part] = value;
            std::fs::write(&path, serde_json::to_vec(&bad).unwrap()).unwrap();
            assert!(matches!(manager.reload_now(), ReloadOutcome::Error(_)));
            assert_eq!(manager.settings(), loaded.settings());
            write_settings_file(&path, loaded.settings()).unwrap();
            manager.reload_now();
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn project_budgets_save_and_reject_invalid_or_unversioned_limits_without_losing_a_good_choice() {
        use crowbar_protocol::lever::ResourceLimit::{Maximum, Unlimited};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("lever.json");
        let mut manager = SettingsManager::from_file(path.clone());
        let mut settings = LeverSettings::default();
        let budgets = &mut settings.delegation.resources;
        budgets.cpu_percent.default = Maximum(150);
        budgets.memory_mib.default = Maximum(4096);
        budgets.cpu_percent.projects.insert("p-book".into(), Unlimited);
        budgets.memory_mib.projects.insert("p-trip".into(), Maximum(2048));
        manager.save(settings).unwrap();
        let loaded = SettingsManager::from_file(path.clone());
        assert_eq!(loaded.settings(), manager.settings());
        assert_eq!(loaded.settings().version, 8);
        let budgets = &loaded.settings().delegation.resources;
        assert_eq!(budgets.for_project("p-book").cpu_percent, Unlimited);
        assert_eq!(budgets.for_project("p-book").memory_mib, Maximum(4096));
        assert_eq!(budgets.for_project("p-trip").cpu_percent, Maximum(150));
        assert_eq!(budgets.for_project("p-trip").memory_mib, Maximum(2048));
        for (part, value) in [
            ("cpu_percent", serde_json::json!({"default":{"maximum":0}})),
            ("cpu_percent", serde_json::json!({"projects":{"bad/path":"unlimited"}})),
            ("memory_mib", serde_json::json!({"projects":{"p-trip":{"maximum":63}}})),
            ("memory_mib", serde_json::json!({"default":{"maximum":4_194_305}})),
            ("memory_mib", serde_json::json!({"projects":{"p-trip":null}})),
            ("unknown", serde_json::json!({})),
        ] {
            let mut bad = serde_json::to_value(manager.settings()).unwrap();
            bad["delegation"]["resources"][part] = value;
            std::fs::write(&path, serde_json::to_vec(&bad).unwrap()).unwrap();
            assert!(matches!(manager.reload_now(), ReloadOutcome::Error(_)));
            assert_eq!(manager.settings(), loaded.settings());
            assert!(matches!(manager.reload_now(), ReloadOutcome::Unchanged));
            assert!(manager.error().is_some());
            write_settings_file(&path, loaded.settings()).unwrap();
            assert!(matches!(manager.reload_now(), ReloadOutcome::Updated));
            assert!(manager.error().is_none());
        }
        let mut old = serde_json::to_value(manager.settings()).unwrap();
        old["version"] = serde_json::json!(6);
        std::fs::write(&path, serde_json::to_vec(&old).unwrap()).unwrap();
        assert!(matches!(manager.reload_now(), ReloadOutcome::Error(_)));
        assert_eq!(manager.settings(), loaded.settings());
        manager.save(LeverSettings::default()).unwrap();
        assert_eq!(manager.settings().version, 1);
    }

    #[test]
    fn project_budgets_preserve_copy_retention_and_restore_its_version_when_cleared() {
        use crowbar_protocol::lever::ResourceLimit::Maximum;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("lever.json");
        let mut manager = SettingsManager::from_file(path.clone());
        for choice in CopyRetention::ALL {
            manager
                .save(LeverSettings {
                    copy_retention: choice,
                    ..Default::default()
                })
                .unwrap();
            let before = std::fs::read(&path).unwrap();
            let mut limited = manager.settings().clone();
            assert_eq!(limited.version, if choice.is_forever() { 1 } else { 7 });
            limited.delegation.resources.cpu_percent.default = Maximum(75);
            limited.version = 7;
            assert!(validate_settings(&limited).is_err(), "{choice:?}");
            manager.save(limited).unwrap();
            let mut restored = SettingsManager::from_file(path.clone()).settings().clone();
            assert_eq!(&restored, manager.settings());
            assert_eq!(restored.version, 8);
            assert_eq!(restored.copy_retention, choice);
            restored.delegation.resources = Default::default();
            manager.save(restored).unwrap();
            assert_eq!(std::fs::read(&path).unwrap(), before);
        }
    }

    #[test]
    fn shared_mcp_settings_require_version_six_and_removal_restores_the_earlier_file() {
        use crowbar_protocol::lever::{McpSetup, McpTarget, SharedMcpServer};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("lever.json");
        let server = SharedMcpServer {
            id: "123456789abc".into(),
            revision: "a".repeat(32),
            setup: McpSetup {
                name: "books".into(),
                target: McpTarget::Http {
                    address: "https://example.org/mcp".into(),
                },
                variables: vec!["Authorization".into()],
                enabled: false,
                start_with_session: false,
                excluded: vec!["example".into()],
            },
        };
        for version in 1..=DELEGATION_SETTINGS_VERSION {
            let mut original = LeverSettings::default();
            match version {
                PROJECT_SETTINGS_VERSION => original.project_delegation.push(ProjectDelegation {
                    folder: "/work".into(),
                    allowed: Default::default(),
                }),
                CAPABILITY_SETTINGS_VERSION => original = with_capabilities(),
                PROJECT_CAPABILITY_SETTINGS_VERSION => original.project_capabilities.push(ProjectCapabilityPolicy {
                    folder: "/work".into(),
                    image_generation: ProjectCapabilityRule::Off {},
                }),
                DELEGATION_SETTINGS_VERSION => original.delegation.levels = 1,
                _ => {}
            }
            let mut manager = SettingsManager::from_file(path.clone());
            manager.save(original).unwrap();
            let before = std::fs::read(&path).unwrap();
            let mut next = manager.settings().clone();
            assert_eq!(next.version, version);
            next.mcp_servers.push(server.clone());
            assert!(validate_settings(&next).is_err());
            manager.save(next).unwrap();
            let mut loaded = SettingsManager::from_file(path.clone()).settings().clone();
            assert_eq!(loaded.version, MCP_SETTINGS_VERSION);
            let original_mcp = std::fs::read(&path).unwrap();
            for choice in CopyRetention::ALL {
                loaded.copy_retention = choice;
                manager.save(loaded.clone()).unwrap();
                let saved = SettingsManager::from_file(path.clone());
                assert_eq!(saved.settings().copy_retention, choice);
                assert_eq!(
                    saved.settings().version,
                    if choice.is_forever() {
                        MCP_SETTINGS_VERSION
                    } else {
                        COPY_RETENTION_SETTINGS_VERSION
                    }
                );
            }
            loaded.copy_retention = CopyRetention::Forever;
            manager.save(loaded.clone()).unwrap();
            assert_eq!(std::fs::read(&path).unwrap(), original_mcp);
            assert_eq!(loaded.mcp_servers, std::slice::from_ref(&server));
            loaded.mcp_servers.clear();
            manager.save(loaded).unwrap();
            assert_eq!(std::fs::read(&path).unwrap(), before);
        }
    }

    #[test]
    fn a_retention_save_cannot_pass_the_final_permission_before_the_removal_is_committed() {
        let dir = tempfile::tempdir().unwrap();
        let mut manager = SettingsManager::from_file(dir.path().join("lever.json"));
        let mut next = manager.settings().clone();
        next.copy_retention = CopyRetention::OneDay;
        manager.save(next.clone()).unwrap();
        let current = manager.copy_removal_check();
        let queued = manager.copy_removal_check();
        let (ready, held) = std::sync::mpsc::sync_channel(0);
        let (release, wait) = std::sync::mpsc::sync_channel(0);
        let worker = std::thread::spawn(move || {
            let guard = current.hold().unwrap();
            ready.send(()).unwrap();
            wait.recv().unwrap();
            drop(guard);
        });
        held.recv().unwrap();
        next.copy_retention = CopyRetention::Forever;
        let attempted = manager.save(next.clone());
        release.send(()).unwrap();
        worker.join().unwrap();
        assert!(attempted.is_err());
        assert_eq!(manager.settings().copy_retention, CopyRetention::OneDay);
        manager.save(next).unwrap();
        assert_eq!(manager.settings().copy_retention, CopyRetention::Forever);
        assert!(queued.hold().is_none());
    }

    #[test]
    fn retention_reloads_wait_for_a_removal_and_retire_outstanding_permission_checks() {
        for replace in ["forever", "missing", "invalid"] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("lever.json");
            let mut manager = SettingsManager::from_file(path.clone());
            let mut finite = manager.settings().clone();
            finite.copy_retention = CopyRetention::OneDay;
            manager.save(finite).unwrap();
            let saved = std::fs::read(&path).unwrap();
            let current = manager.copy_removal_check();
            let queued = manager.copy_removal_check();
            let held = current.hold().unwrap();
            match replace {
                "forever" => {
                    write_settings_file(&path, &LeverSettings::default()).unwrap();
                }
                "missing" => std::fs::remove_file(&path).unwrap(),
                _ => std::fs::write(&path, b"{").unwrap(),
            }
            assert_eq!(manager.on_watcher_readable(), ReloadOutcome::Unchanged, "{replace}");
            assert_eq!(manager.reload_now(), ReloadOutcome::Unchanged, "{replace}");
            assert_eq!(manager.settings().copy_retention, CopyRetention::OneDay);
            assert!(manager.error().is_none());
            assert!(!manager.backing_file_unchanged());
            assert!(manager.save(manager.settings().clone()).is_err());
            drop(held);
            let outcome = manager.on_watcher_readable();
            if replace == "forever" {
                assert_eq!(outcome, ReloadOutcome::Updated);
                assert_eq!(manager.settings().copy_retention, CopyRetention::Forever);
            } else {
                assert!(matches!(outcome, ReloadOutcome::Error(_)), "{replace}");
                assert!(manager.error().is_some());
                assert_eq!(manager.settings().copy_retention, CopyRetention::OneDay);
                assert!(manager.copy_removal_check().hold().is_none());
            }
            assert_eq!(manager.on_watcher_readable(), ReloadOutcome::Unchanged);
            std::fs::write(&path, saved).unwrap();
            assert!(queued.hold().is_none());
            assert_eq!(manager.on_watcher_readable(), ReloadOutcome::Updated);
            assert!(manager.copy_removal_check().hold().is_some());
        }
    }

    #[test]
    fn automatic_copy_retention_requires_a_known_period_and_its_own_settings_version() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("lever.json");
        for raw in [
            r#"{"version":1,"copy_retention":"one-day"}"#,
            r#"{"version":7,"copy_retention":"immediate"}"#,
            r#"{"version":7,"copy_retention":1}"#,
            r#"{"version":7}"#,
            r#"{"version":8,"copy_retention":"one-day"}"#,
        ] {
            std::fs::write(&path, raw).unwrap();
            let manager = SettingsManager::from_file(path.clone());
            assert!(manager.error().is_some(), "{raw}");
            assert_eq!(manager.settings().copy_retention, CopyRetention::Forever);
        }
    }

    #[test]
    fn limits_on_delegates_keep_to_their_range_and_only_a_change_moves_the_file_version() {
        let dir = temp_dir("delegate-limits");
        let path = dir.join("lever.json");
        let mut originals = vec![LeverSettings::default(), with_capabilities()];
        for original in originals.clone() {
            let mut limited = original.clone();
            limited.project_delegation.push(ProjectDelegation {
                folder: "/work".into(),
                allowed: Default::default(),
            });
            let mut capable = limited.clone();
            capable.project_capabilities.push(ProjectCapabilityPolicy {
                folder: "/work".into(),
                image_generation: ProjectCapabilityRule::Off {},
            });
            originals.extend([limited, capable]);
        }
        for original in originals {
            let mut manager = SettingsManager::from_file(path.clone());
            manager.save(original).unwrap();
            let saved = manager.settings().clone();
            let written = std::fs::read(&path).unwrap();
            assert!(saved.version < DELEGATION_SETTINGS_VERSION);
            for (levels, active) in [(1, 8), (3, 16), (5, 1)] {
                let mut changed = saved.clone();
                changed.delegation.levels = levels;
                changed.delegation.active = active;
                manager.save(changed).unwrap();
                let loaded = SettingsManager::from_file(path.clone());
                assert_eq!(loaded.settings(), manager.settings());
                assert_eq!(loaded.settings().version, DELEGATION_SETTINGS_VERSION);
                let limits = &loaded.settings().delegation;
                assert_eq!((limits.levels, limits.active), (levels, active));
                for (part, wrong, reason) in [
                    ("levels", 0, "Choose 1 to 5 levels of delegates."),
                    ("levels", 6, "Choose 1 to 5 levels of delegates."),
                    ("active", 0, "Choose 1 to 16 delegates at once."),
                    ("active", 17, "Choose 1 to 16 delegates at once."),
                ] {
                    let mut bad = serde_json::to_value(manager.settings()).unwrap();
                    bad["delegation"][part] = wrong.into();
                    std::fs::write(&path, serde_json::to_vec(&bad).unwrap()).unwrap();
                    assert!(matches!(manager.reload_now(), ReloadOutcome::Error(why) if why.contains(reason)));
                    assert_eq!(manager.settings(), loaded.settings());
                    write_settings_file(&path, loaded.settings()).unwrap();
                    assert_eq!(manager.reload_now(), ReloadOutcome::Updated);
                }
                manager.save(saved.clone()).unwrap();
                assert_eq!(std::fs::read(&path).unwrap(), written);
            }
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn malformed_limits_do_not_replace_the_last_good_project_capabilities() {
        use serde_json::json;
        let dir = temp_dir("project-capability-invalid");
        let path = dir.join("lever.json");
        let mut manager = SettingsManager::from_file(path.clone());
        let mut valid = with_capabilities();
        valid.project_capabilities.push(ProjectCapabilityPolicy {
            folder: "/work".into(),
            image_generation: ProjectCapabilityRule::Off {},
        });
        manager.save(valid).unwrap();
        let saved = manager.settings().clone();
        let good = serde_json::to_value(&saved).unwrap();
        let mut invalid = Vec::new();
        for version in [1, 2, 3, 5] {
            let mut bad = good.clone();
            bad["version"] = json!(version);
            invalid.push(bad);
        }
        for folder in ["relative", "/work/../other", "/a\nb", &format!("/{}", "x".repeat(4095))] {
            let mut bad = good.clone();
            bad["project_capabilities"][0]["folder"] = json!(folder);
            invalid.push(bad);
        }
        for rule in [
            json!({"mode":"allow","providers":["bad id"]}),
            json!({"mode":"allow","harnesses":[""]}),
            json!({"mode":"provider","provider":"local","model":" bad"}),
            json!({"mode":"provider","provider":"?"}),
            json!({"mode":"harness","instance":" bad"}),
            json!({"mode":"allow","harneses":["one"]}),
            json!({"mode":"off","api_key":"example"}),
            json!({"mode":"auto"}),
        ] {
            let mut bad = good.clone();
            bad["project_capabilities"][0]["image_generation"] = rule;
            invalid.push(bad);
        }
        for records in [
            json!([]),
            json!([{"folder":"/work"}]),
            json!([{"folder":"/work","image_generation":{"mode":"off"},"unknown":false}]),
            json!([good["project_capabilities"][0],{"folder":"/work/.","image_generation":{"mode":"off"}}]),
            json!(
                (0..33)
                    .map(|index| json!({"folder":format!("/work/{index}"),"image_generation":{"mode":"off"}}))
                    .collect::<Vec<_>>()
            ),
        ] {
            let mut bad = good.clone();
            bad["project_capabilities"] = records;
            invalid.push(bad);
        }
        for bad in invalid {
            std::fs::write(&path, serde_json::to_vec(&bad).unwrap()).unwrap();
            assert!(matches!(manager.reload_now(), ReloadOutcome::Error(_)), "{bad}");
            assert_eq!(manager.settings(), &saved);
            assert!(manager.error().is_some());
            write_settings_file(&path, &saved).unwrap();
            assert_eq!(manager.reload_now(), ReloadOutcome::Updated);
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn invalid_providers_and_capabilities_are_refused_without_replacing_the_last_good_settings() {
        let dir = temp_dir("capabilities-invalid");
        let path = dir.join("lever.json");
        let mut mgr = SettingsManager::from_file(path.clone());
        mgr.save(with_capabilities()).unwrap();
        let saved = mgr.settings().clone();
        let good = serde_json::to_value(&saved).unwrap();
        let with = |edit: &dyn Fn(&mut serde_json::Value)| {
            let mut value = good.clone();
            edit(&mut value);
            value
        };
        let bad_files = [
            with(&|v| v["version"] = 2.into()),
            with(&|v| v["version"] = 4.into()),
            with(&|v| v["providers"][0]["id"] = "bad id".into()),
            with(&|v| v["providers"][0]["id"] = "".into()),
            with(&|v| v["providers"][0]["id"] = "local".into()),
            with(&|v| v["providers"][0]["name"] = "local".into()),
            with(&|v| v["providers"][0]["name"] = "Open\u{7}AI".into()),
            with(&|v| v["providers"][0]["name"] = "Open\nAI".into()),
            with(&|v| v["providers"][0]["name"] = " ".into()),
            with(&|v| v["providers"][0]["name"] = " OpenAI ".into()),
            with(&|v| v["providers"][0]["kind"] = "dall-e".into()),
            with(&|v| v["providers"][0]["base_url"] = "api.openai.com".into()),
            with(&|v| v["providers"][0]["base_url"] = "https://key@api.openai.com".into()),
            with(&|v| v["providers"][0]["base_url"] = "https://api.openai.com/?key=1".into()),
            with(&|v| v["providers"][0]["base_url"] = "http://192.0.2.5:8080".into()),
            with(&|v| v["providers"][0]["api_key_secret"] = "API KEY".into()),
            with(&|v| {
                v["providers"][0].as_object_mut().unwrap().remove("api_key_secret");
            }),
            with(&|v| {
                v["providers"][1]["kind"] = "google-gemini".into();
                v["providers"][1].as_object_mut().unwrap().remove("api_key_secret");
            }),
            with(&|v| v["providers"][0]["default_model"] = " padded".into()),
            with(&|v| v["providers"][0]["models"] = serde_json::json!(["a", "a"])),
            with(&|v| v["providers"][0]["models"] = serde_json::json!(["bad\u{0}model"])),
            with(&|v| {
                v["capabilities"]["image_generation"] = serde_json::json!({"mode": "provider", "provider": "nope"});
            }),
            with(&|v| {
                v["capabilities"]["image_generation"] = serde_json::json!({"mode": "harness", "instance": "nope"});
            }),
            with(&|v| {
                v["capabilities"]["image_generation"] =
                    serde_json::json!({"mode": "provider", "provider": "local", "model": "a\nb"});
            }),
            with(&|v| v["capabilities"]["image_generation"] = serde_json::json!({"mode": "sometimes"})),
            with(&|v| v["providers"] = serde_json::json!({"id": "x"})),
        ];
        for bad in bad_files {
            std::fs::write(&path, serde_json::to_vec(&bad).unwrap()).unwrap();
            assert!(matches!(mgr.reload_now(), ReloadOutcome::Error(_)), "{bad}");
            assert_eq!(mgr.settings(), &saved, "{bad}");
            assert!(mgr.error().is_some());
            write_settings_file(&path, &saved).unwrap();
            assert_eq!(mgr.reload_now(), ReloadOutcome::Updated);
        }
        let mut too_many = saved.clone();
        too_many.providers = (0..=MAX_PROVIDERS)
            .map(|n| a_provider(&format!("p{n}"), &format!("P{n}")))
            .collect();
        assert!(mgr.save(too_many).is_err());
        let mut lan = saved.clone();
        lan.providers[0].base_url = Some("http://192.0.2.5:8080".into());
        assert!(mgr.save(lan.clone()).is_err());
        lan.providers[0].allow_insecure_http = true;
        mgr.save(lan).unwrap();
        assert_eq!(SettingsManager::from_file(path).settings(), mgr.settings());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_slot_naming_a_removed_provider_or_instance_turns_off() {
        let mut settings = with_capabilities();
        settings.turn_off_missing_targets();
        assert_eq!(settings.capabilities, with_capabilities().capabilities);
        settings.providers.retain(|p| p.id != "local");
        settings.turn_off_missing_targets();
        assert_eq!(settings.capabilities.image_generation, CapabilityTarget::Off);
        settings.capabilities.image_generation = CapabilityTarget::Harness {
            instance: ANTIGRAVITY_INSTANCE_ID.into(),
        };
        settings.instances.retain(|i| i.id != ANTIGRAVITY_INSTANCE_ID);
        settings.turn_off_missing_targets();
        assert_eq!(settings.capabilities.image_generation, CapabilityTarget::Off);
        settings.capabilities.image_generation = CapabilityTarget::Auto;
        settings.turn_off_missing_targets();
        assert!(settings.capabilities.image_generation.is_auto());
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
