//! What Lever reads of the person's own OpenCode settings: their rules for
//! commands and edits, so the Ask first agent Lever adds keeps them.

mod dialect;
mod discoverer;
mod jsonc;
mod permissions;
#[cfg(test)]
mod tests;

pub(crate) use dialect::OpenCodeAcpDialect;
#[cfg(test)]
use discoverer::{ExportSummary, parse_cli_session_export};
pub(crate) use discoverer::{
    OpenCodeSessionDiscoverer, build_discovery_env, data_dir, database_path, is_opencode_config, provider_name,
    watch_specs_for,
};
#[cfg(test)]
use jsonc::parse_jsonc;
pub(crate) use permissions::{ASK_FIRST_AGENT, build_harness_env_with_mcp, person_settings};
#[cfg(test)]
use permissions::{
    ASK_FIRST_EXPLORE_SUBAGENT, ASK_FIRST_GENERAL_SUBAGENT, OPENCODE_MCP_TIMEOUT_MS, ask_first_permission,
    matches_wildcard,
};
#[cfg(test)]
pub(crate) use permissions::{build_harness_env, opencode_config_content, opencode_config_content_with_mcp};
