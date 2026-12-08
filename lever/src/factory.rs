//! Production [`HarnessFactory`] routing instances to their adapter, and the
//! one place that hands the ACP adapter what a specific harness needs: its
//! dialect and its session discoverer.

use crate::acp::{AcpDialect, AcpHarness, AcpSessionDiscoverer, GenericAcpDialect};
use crate::claude::ClaudeHarness;
use crate::discovery::{SessionDiscoverer, watch_specs_from_paths};
use crate::harness::{Harness, HarnessConfig, HarnessDialect, HarnessFactory, HarnessLaunchOptions, HarnessSpawnError};
use crate::keyring::Keyring;
use crate::opencode::{self, OpenCodeAcpDialect, OpenCodeSessionDiscoverer};
use crate::watcher::WatchSpec;
use std::sync::Arc;

/// Production [`HarnessFactory`] routing Claude Code instances to
/// [`ClaudeHarness`] and ACP instances to [`AcpHarness`].
#[derive(Debug, Default, Clone, Copy)]
pub struct ProductionHarnessFactory;

impl HarnessFactory for ProductionHarnessFactory {
    fn spawn(
        &mut self,
        config: &HarnessConfig,
        options: HarnessLaunchOptions,
    ) -> Result<Box<dyn Harness>, HarnessSpawnError> {
        match config.dialect.unwrap_or_default() {
            HarnessDialect::ClaudeCode => Ok(Box::new(ClaudeHarness::spawn_with_options(config, options)?)),
            HarnessDialect::OpenCodeAcp | HarnessDialect::GenericAcp => Ok(Box::new(AcpHarness::spawn_with_dialect(
                config,
                options,
                acp_dialect_for_config(config),
            )?)),
        }
    }
}

/// Selects the ACP dialect from `config.dialect`.
fn acp_dialect_for_config(config: &HarnessConfig) -> Box<dyn AcpDialect> {
    match config.dialect.unwrap_or_default() {
        HarnessDialect::OpenCodeAcp => Box::new(OpenCodeAcpDialect::default()),
        HarnessDialect::GenericAcp | HarnessDialect::ClaudeCode => Box::new(GenericAcpDialect),
    }
}

/// Selects the right [`SessionDiscoverer`] for a configured ACP/OpenCode harness.
///
/// A harness with its own store or subagent rules plugs in here behind the
/// single [`SessionDiscoverer`] contract, as OpenCode does. Any other ACP
/// harness configured with `--harness-watch` gets the generic
/// [`AcpSessionDiscoverer`].
#[cfg(test)]
fn discoverer_for_harness(config: &HarnessConfig) -> Option<Box<dyn SessionDiscoverer>> {
    discoverer_for_harness_inner(config, None, Vec::new())
}

/// Selects a [`SessionDiscoverer`] for `config`, supplying a [`Keyring`] and
/// `sensitive_env` variable names so one-shot discovery reads sensitive values
/// right before spawning the child process on the background discovery thread.
pub(crate) fn discoverer_for_harness_with_keyring(
    config: &HarnessConfig,
    keyring: Arc<dyn Keyring>,
    sensitive_env: Vec<String>,
) -> Option<Box<dyn SessionDiscoverer>> {
    discoverer_for_harness_inner(config, Some(keyring), sensitive_env)
}

fn discoverer_for_harness_inner(
    config: &HarnessConfig,
    keyring: Option<Arc<dyn Keyring>>,
    sensitive_env: Vec<String>,
) -> Option<Box<dyn SessionDiscoverer>> {
    let make_acp = |specs: Vec<WatchSpec>| -> AcpSessionDiscoverer {
        let dialect = acp_dialect_for_config(config);
        match keyring.as_ref() {
            Some(kr) if !sensitive_env.is_empty() => AcpSessionDiscoverer::with_keyring(
                config.clone(),
                specs,
                dialect,
                Arc::clone(kr),
                sensitive_env.clone(),
            ),
            _ => AcpSessionDiscoverer::new(config.clone(), specs, dialect),
        }
    };
    let explicit_watch = watch_specs_from_paths(&config.watch_paths);
    if !explicit_watch.is_empty() {
        return Some(Box::new(make_acp(explicit_watch)));
    }
    let use_opencode = match config.dialect {
        Some(HarnessDialect::OpenCodeAcp) => true,
        Some(HarnessDialect::GenericAcp | HarnessDialect::ClaudeCode) => false,
        None => opencode::is_opencode_config(config),
    };
    if use_opencode {
        let specs = opencode::watch_specs_for(config);
        let lister = Box::new(make_acp(specs.clone()));
        return Some(Box::new(OpenCodeSessionDiscoverer::new(config.clone(), specs, lister)));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp::{self, McpServerSpec};
    use serde_json::Value;
    use std::path::{Path, PathBuf};

    #[test]
    fn generic_acp_dialect_injects_no_opencode_env_or_extensions() {
        let cfg = HarnessConfig {
            id: "gemini".into(),
            name: "Gemini".into(),
            program: "/usr/bin/gemini".into(),
            args: vec!["--acp".into()],
            env: vec![("CUSTOM".into(), "1".into())],
            watch_paths: Vec::new(),
            dialect: Some(HarnessDialect::GenericAcp),
        };
        let dialect = acp_dialect_for_config(&cfg);
        let (env_set, env_remove) = dialect.prepare_spawn_env(&cfg, HarnessLaunchOptions::default());
        assert_eq!(env_set, vec![("CUSTOM".into(), "1".into())]);
        assert!(env_remove.is_empty());
        let (disc_set, disc_remove) = dialect.prepare_discovery_env(&cfg);
        assert_eq!(disc_set, vec![("CUSTOM".into(), "1".into())]);
        assert_eq!(disc_remove, vec!["PWD"]);
        assert!(dialect.initialize_client_meta().is_none());
        assert!(dialect.steering_method().is_none());
        assert!(dialect.child_update_notification_method().is_none());
        assert!(!dialect.holds_prompt_during_subagent_request());
        assert_eq!(dialect.harness_mode("ask-first"), Some("ask-first"));
        let spec = McpServerSpec::crowbar(PathBuf::from("/bin/lever"), Path::new("/tmp/t.sock"), "a", "s");
        assert!(
            !dialect
                .enrich_mcp_server(&spec)
                .env
                .iter()
                .any(|(k, _)| k == mcp::ENV_MCP_META_SESSION_KEY)
        );

        let mut oc = OpenCodeAcpDialect::default();
        assert!(oc.holds_prompt_during_subagent_request());
        assert!(
            oc.enrich_mcp_server(&spec)
                .env
                .contains(&(mcp::ENV_MCP_META_SESSION_KEY.into(), "ai.opencode/sessionID".into()))
        );
        let (oc_env, _) = oc.prepare_spawn_env(
            &cfg,
            HarnessLaunchOptions {
                free_hosted_models: false,
                mcp_server: Some(spec.clone()),
                ..HarnessLaunchOptions::default()
            },
        );
        let oc_cfg: Value =
            serde_json::from_str(&oc_env.iter().find(|(k, _)| k == "OPENCODE_CONFIG_CONTENT").unwrap().1).unwrap();
        assert_eq!(oc_cfg["mcp"]["crowbar"]["codemode"], false);
        assert!(oc.include_acp_mcp_server(&spec), "non-opencode harness still uses ACP");
        oc.on_initialize(Some("opencode"));
        assert!(
            !oc.include_acp_mcp_server(&spec),
            "real opencode must not re-add crowbar via ACP and clobber codemode: false"
        );
    }

    #[test]
    fn wrapper_launcher_gets_opencode_dialect_consistently_across_launch_and_discovery() {
        let wrapper_cfg = HarnessConfig {
            id: "harness-1".into(),
            name: "Custom Wrapper".into(),
            program: "/usr/local/bin/agent-wrapper".into(),
            args: vec!["acp".into()],
            env: vec![
                ("XDG_DATA_HOME".into(), "/tmp/fake-xdg-data".into()),
                ("OPENCODE_DB".into(), String::new()),
            ],
            watch_paths: Vec::new(),
            dialect: None,
        };
        let dialect = acp_dialect_for_config(&wrapper_cfg);
        let (spawn_env, _) = dialect.prepare_spawn_env(&wrapper_cfg, HarnessLaunchOptions::default());
        assert!(
            spawn_env.iter().any(|(k, _)| k == "OPENCODE_CONFIG_CONTENT"),
            "wrapper launcher using default dialect must keep OpenCode spawn env"
        );
        let (disc_env, _) = dialect.prepare_discovery_env(&wrapper_cfg);
        assert!(
            disc_env.iter().any(|(k, _)| k == "OPENCODE_CONFIG_CONTENT"),
            "wrapper launcher using default dialect must keep OpenCode discovery env"
        );
        assert_eq!(dialect.steering_method(), Some("_session/steering"));
        assert!(dialect.holds_prompt_during_subagent_request());

        let explicit_oc = HarnessConfig {
            dialect: Some(HarnessDialect::OpenCodeAcp),
            ..wrapper_cfg.clone()
        };
        let oc_disc = discoverer_for_harness(&explicit_oc).expect("explicit opencode dialect gets discoverer");
        assert!(oc_disc.needs_classification());
        assert!(
            oc_disc
                .watch_specs()
                .iter()
                .any(|s| s.dir == Path::new("/tmp/fake-xdg-data/opencode")),
            "explicit opencode wrapper must watch OpenCode's DB path: {:?}",
            oc_disc.watch_specs()
        );

        let explicit_generic = HarnessConfig {
            name: "OpenCode".into(),
            program: "/usr/local/bin/opencode".into(),
            dialect: Some(HarnessDialect::GenericAcp),
            ..wrapper_cfg.clone()
        };
        assert!(discoverer_for_harness(&explicit_generic).is_none());

        let mut factory = ProductionHarnessFactory;
        let cat_wrapper = HarnessConfig {
            program: "/bin/cat".into(),
            args: Vec::new(),
            ..wrapper_cfg
        };
        let harness = factory
            .spawn(&cat_wrapper, HarnessLaunchOptions::default())
            .expect("spawn via production factory");
        assert!(harness.capabilities().holds_prompt_during_subagent_request);
        harness.kill_tree(&[]);
    }
}
