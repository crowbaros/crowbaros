//! What Lever reads of the person's own OpenCode settings: their rules for
//! commands and edits, so the Ask first agent Lever adds keeps them.

mod dialect;
mod discoverer;
mod jsonc;
mod permissions;
mod probe;
#[cfg(test)]
mod tests;

use crate::acp::{self, AcpHarness};
use crate::discovery::{SessionDiscoverer, watch_specs_from_paths};
use crate::harness::{
    FirstTitleTiming, Harness, HarnessConfig, HarnessKindSpec, HarnessLaunchOptions, HarnessSpawnError,
};
use crate::keyring::Keyring;
use crowbar_protocol::lever::{DEFAULT_OPENCODE_PROGRAM, HarnessInstanceConfig, HarnessKind, InstanceModelsConfig};
use std::collections::BTreeMap;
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
const DEFAULT_ACCENT: &str = "#49D7E8";

pub(crate) fn builtin_instance() -> HarnessInstanceConfig {
    HarnessInstanceConfig {
        id: BUILTIN_INSTANCE_ID.to_string(),
        kind: HarnessKind::OpenCode,
        name: "OpenCode".to_string(),
        accent: DEFAULT_ACCENT.to_string(),
        enabled: true,
        program: DEFAULT_OPENCODE_PROGRAM.to_string(),
        config_dir: None,
        args: vec!["acp".to_string()],
        env: BTreeMap::new(),
        sensitive_env: Vec::new(),
        free_hosted_models: false,
        models: InstanceModelsConfig::default(),
        watch_paths: Vec::new(),
    }
}

fn spawn_opencode(
    config: &HarnessConfig,
    options: HarnessLaunchOptions,
) -> Result<Box<dyn Harness>, HarnessSpawnError> {
    Ok(Box::new(AcpHarness::spawn_with_dialect(
        config,
        options,
        Box::new(OpenCodeAcpDialect::default()),
    )?))
}

/// Description of the OpenCode harness kind.
pub(crate) const HARNESS_SPEC: HarnessKindSpec = HarnessKindSpec {
    default_accent: DEFAULT_ACCENT,
    default_args: &["acp"],
    builtin_id: Some(BUILTIN_INSTANCE_ID),
    builtin_instance: Some(builtin_instance),
    isolates_added_config_dir: true,
    supports_free_hosted_models: true,
    tracks_signin: true,
    live_models_imply_signin: true,
    min_version: Some(probe::MIN_OPENCODE_VERSION),
    probe_version_with_args: true,
    version_probe_scrub_inherited_env: &[],
    version_probe_keep_configured_env: &[],
    signin_env_vars: probe::OPENCODE_API_KEY_VARS,
    detect_local_signin: probe::detect_opencode_signin,
    probe_account: None,
    small_title_model: None,
    first_title_timing: FirstTitleTiming::HarnessOwned,
    spawn: spawn_opencode,
    sweep_at_start: None,
};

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
    let specs = watch_specs_for(config);
    let lister = Box::new(acp::make_discoverer(
        config,
        specs.clone(),
        Box::new(OpenCodeAcpDialect::default()),
        keyring.as_ref(),
        &sensitive_env,
    ));
    Some(Box::new(OpenCodeSessionDiscoverer::new(config.clone(), specs, lister)))
}
