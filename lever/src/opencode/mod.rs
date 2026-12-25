//! What Lever reads of the person's own OpenCode settings: their rules for
//! commands and edits, so the Ask first agent Lever adds keeps them.

mod dialect;
mod discoverer;
mod environment;
mod instructions;
mod jsonc;
mod permissions;
mod probe;
pub(crate) mod review;
#[cfg(test)]
mod tests;

use crate::acp::{self, AcpHarness};
use crate::discovery::{SessionDiscoverer, watch_specs_from_paths};
use crate::harness::{
    FirstTitleTiming, GuidanceFiles, Harness, HarnessConfig, HarnessKindSpec, HarnessLaunchOptions, HarnessSpawnError,
    InstructionChannel, SettingsAbove, SettingsFiles,
};
use crate::keyring::Keyring;
use crowbar_protocol::lever::{
    DEFAULT_OPENCODE_PROGRAM, HarnessInstanceConfig, HarnessKind, InstanceModelsConfig, OPENCODE_CONFIG_DIR_ENV,
};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[cfg(test)]
pub(crate) use dialect::OpenCodeAcpDialect;
#[cfg(not(test))]
use dialect::OpenCodeAcpDialect;
#[cfg(test)]
use discoverer::{ExportSummary, database_path, parse_cli_session_export};
use discoverer::{OpenCodeSessionDiscoverer, build_discovery_env, provider_name, watch_specs_for};
#[cfg(test)]
use jsonc::parse_jsonc;
use permissions::{ASK_FIRST_AGENT, build_harness_env_with_mcp, person_settings};
#[cfg(test)]
use permissions::{
    ASK_FIRST_EXPLORE_SUBAGENT, ASK_FIRST_GENERAL_SUBAGENT, OPENCODE_MCP_TIMEOUT_MS, ask_first_permission,
    build_harness_env, matches_wildcard, opencode_config_content, opencode_config_content_with_mcp,
};

const BUILTIN_INSTANCE_ID: &str = crowbar_protocol::lever::OPENCODE_INSTANCE_ID;

pub(crate) fn builtin_instance() -> HarnessInstanceConfig {
    HarnessInstanceConfig {
        id: BUILTIN_INSTANCE_ID.to_string(),
        kind: HarnessKind::OpenCode,
        name: "OpenCode".to_string(),
        accent: HarnessKind::OpenCode.default_accent().to_string(),
        enabled: true,
        program: DEFAULT_OPENCODE_PROGRAM.to_string(),
        config_dir: None,
        args: HarnessKind::OpenCode
            .default_args()
            .iter()
            .map(|a| (*a).to_string())
            .collect(),
        env: BTreeMap::new(),
        sensitive_env: Vec::new(),
        free_hosted_models: false,
        background_compaction: None,
        prompt_suggestions: true,
        models: InstanceModelsConfig::default(),
        watch_paths: Vec::new(),
    }
}

fn spawn_opencode(
    config: &HarnessConfig,
    mut options: HarnessLaunchOptions,
) -> Result<Box<dyn Harness>, HarnessSpawnError> {
    if let Some(target) = options.limited.take() {
        return review::spawn(config, options, target);
    }
    Ok(Box::new(AcpHarness::spawn_with_dialect(
        config,
        options,
        Box::new(OpenCodeAcpDialect::default()),
    )?))
}

fn opencode_skills_dir(instance: &HarnessInstanceConfig, home_dir: &Path, xdg_config_dir: &Path) -> Option<PathBuf> {
    let base =
        crate::harness::instance_config_dir(instance, Some(OPENCODE_CONFIG_DIR_ENV), home_dir).unwrap_or_else(|| {
            let effective_home = crate::harness::instance_home_dir(instance, home_dir);
            let xdg = instance
                .env
                .get("XDG_CONFIG_HOME")
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .map(|raw| crowbar_protocol::lever::expand_tilde_from(raw, Some(effective_home.as_os_str())))
                .filter(|p| p.is_absolute())
                .unwrap_or_else(|| {
                    if effective_home.as_ref() == home_dir {
                        xdg_config_dir.to_path_buf()
                    } else {
                        effective_home.join(".config")
                    }
                });
            xdg.join("opencode")
        });
    Some(base.join("skills"))
}

const OPENCODE_KNOWN_MODES: &[&str] = &["ask-first", "plan", "full-access"];

fn opencode_continuation_key(instance: &HarnessInstanceConfig, home_dir: &Path) -> String {
    let effective_home = crate::harness::instance_home_dir(instance, home_dir);
    let inherit_process_env = std::env::var_os("HOME").as_deref() == Some(effective_home.as_os_str());

    let default_config_dir = instance
        .env
        .get("XDG_CONFIG_HOME")
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(|raw| crowbar_protocol::lever::expand_tilde_from(raw, Some(effective_home.as_os_str())))
        .filter(|p| p.is_absolute())
        .or_else(|| inherit_process_env.then(|| crowbar_fs::xdg_config_dir().ok()).flatten())
        .unwrap_or_else(|| effective_home.join(".config"))
        .join("opencode");

    let derived_xdg_data_home = instance
        .config_dir
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|raw| crowbar_protocol::lever::expand_tilde_from(raw, Some(effective_home.as_os_str())))
        .filter(|dir| dir != &default_config_dir)
        .map(|dir| dir.join("data"));

    let db_path = discoverer::database_path_from(|key| match key {
        "OPENCODE_DB" => instance
            .env
            .get(key)
            .cloned()
            .or_else(|| inherit_process_env.then(|| std::env::var(key).ok()).flatten()),
        "XDG_DATA_HOME" => instance
            .env
            .get(key)
            .cloned()
            .or_else(|| derived_xdg_data_home.as_ref().map(|p| p.to_string_lossy().into_owned()))
            .or_else(|| inherit_process_env.then(|| std::env::var(key).ok()).flatten()),
        "HOME" => Some(effective_home.to_string_lossy().into_owned()),
        _ => None,
    });

    match db_path {
        Some(path) => {
            let resolved = if path.is_absolute() {
                path
            } else {
                effective_home.join(path)
            };
            let canonical = crate::harness::canonicalize_best_effort(&resolved);
            format!("opencode:db:{}", canonical.to_string_lossy())
        }
        None => format!("opencode:memory:{}", instance.id),
    }
}

/// Description of the OpenCode harness kind.
pub(crate) const HARNESS_SPEC: HarnessKindSpec = HarnessKindSpec {
    identifies_task_caller: true,
    limited_efforts: &["minimal", "low", "medium", "high", "xhigh", "max"],
    default_accent: HarnessKind::OpenCode.default_accent(),
    builtin_id: Some(BUILTIN_INSTANCE_ID),
    allow_builtin_suffix: false,
    builtin_instance: Some(builtin_instance),
    isolates_added_config_dir: HarnessKind::OpenCode.isolates_added_config_dir(),
    supports_free_hosted_models: HarnessKind::OpenCode.supports_free_hosted_models(),
    tracks_signin: HarnessKind::OpenCode.tracks_signin(),
    live_models_imply_signin: true,
    min_version: Some(probe::MIN_OPENCODE_VERSION),
    version_args: |_| Some(&[]),
    version_probe_scrub_inherited_env: &[],
    version_probe_keep_configured_env: &[],
    signin_env_vars: probe::OPENCODE_API_KEY_VARS,
    detect_local_signin: probe::detect_opencode_signin,
    account_probe_needs_keyring: false,
    signin_in_keyring: false,
    probe_account: None,
    small_title_model: None,
    first_title_timing: FirstTitleTiming::HarnessOwned,
    spawn: spawn_opencode,
    sweep_at_start: Some(instructions::sweep),
    skills_dir: opencode_skills_dir,
    also_reads_skills: &[".agents/skills", ".claude/skills"],
    instructions: InstructionChannel::EachStart,
    guidance_files: GuidanceFiles {
        names: &[&["AGENTS.md", "CLAUDE.md"]],
        within_repository: true,
    },
    settings_files: SettingsFiles {
        names: &[
            "opencode.json",
            "opencode.jsonc",
            ".opencode/opencode.json",
            ".opencode/opencode.jsonc",
        ],
        above: SettingsAbove::RepositoryOrRoot,
    },
    continuation_key: opencode_continuation_key,
    known_modes: OPENCODE_KNOWN_MODES,
    models_follow_cwd: true,
    typed_switch: None,
    native_image_generator: None,
};

const _: () = assert!(HARNESS_SPEC.small_title_model.is_some() == HarnessKind::OpenCode.has_small_title_model());

pub(crate) fn discoverer(
    config: &HarnessConfig,
    keyring: Option<Arc<dyn Keyring>>,
    sensitive_env: Vec<String>,
) -> Option<Box<dyn SessionDiscoverer>> {
    let explicit_watch = watch_specs_from_paths(&config.watch_paths);
    if !explicit_watch.is_empty() {
        return Some(Box::new(acp::make_discoverer(
            config,
            explicit_watch,
            Box::new(OpenCodeAcpDialect::default()),
            keyring.as_ref(),
            &sensitive_env,
        )));
    }
    Some(Box::new(export_discoverer(config, keyring.as_ref(), &sensitive_env)))
}

fn export_discoverer(
    config: &HarnessConfig,
    keyring: Option<&Arc<dyn Keyring>>,
    sensitive_env: &[String],
) -> OpenCodeSessionDiscoverer {
    let lister = Box::new(acp::make_discoverer(
        config,
        watch_specs_for(config),
        Box::new(OpenCodeAcpDialect::default()),
        keyring,
        sensitive_env,
    ));
    OpenCodeSessionDiscoverer::new(config.clone(), lister)
}
