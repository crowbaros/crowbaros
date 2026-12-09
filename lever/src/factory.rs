//! Production [`HarnessFactory`] routing instances to their adapter, and the
//! one place that hands the ACP adapter what a specific harness needs: its
//! dialect and its session discoverer.

use crate::acp;
#[cfg(test)]
use crate::acp::{AcpDialect, GenericAcpDialect};
use crate::claude;
use crate::discovery::SessionDiscoverer;
use crate::harness::{
    Harness, HarnessConfig, HarnessFactory, HarnessKindSpec, HarnessLaunchOptions, HarnessSpawnError,
};
use crate::keyring::Keyring;
use crate::opencode;
#[cfg(test)]
use crate::opencode::OpenCodeAcpDialect;
use crowbar_protocol::lever::{HarnessInstanceConfig, HarnessKind};
use std::sync::Arc;

type DiscovererBuilder =
    fn(&HarnessConfig, Option<Arc<dyn Keyring>>, Vec<String>) -> Option<Box<dyn SessionDiscoverer>>;

struct KindRegistration {
    spec: &'static HarnessKindSpec,
    discoverer: DiscovererBuilder,
}

static OPENCODE_KIND: KindRegistration = KindRegistration {
    spec: &opencode::HARNESS_SPEC,
    discoverer: opencode::discoverer,
};
static CLAUDE_CODE_KIND: KindRegistration = KindRegistration {
    spec: &claude::HARNESS_SPEC,
    discoverer: claude::discoverer,
};
static ACP_KIND: KindRegistration = KindRegistration {
    spec: &acp::HARNESS_SPEC,
    discoverer: acp::discoverer,
};

/// Every harness kind Lever recognizes, in built-in display order.
pub(crate) const ALL_HARNESS_SPECS: &[&HarnessKindSpec] =
    &[&opencode::HARNESS_SPEC, &claude::HARNESS_SPEC, &acp::HARNESS_SPEC];

fn registration(kind: HarnessKind) -> &'static KindRegistration {
    match kind {
        HarnessKind::OpenCode => &OPENCODE_KIND,
        HarnessKind::ClaudeCode => &CLAUDE_CODE_KIND,
        HarnessKind::Acp => &ACP_KIND,
    }
}

/// Static description of `kind`, owned by its adapter module.
pub(crate) fn describe(kind: HarnessKind) -> &'static HarnessKindSpec {
    registration(kind).spec
}

/// Default configuration of the built-in OpenCode instance.
pub fn builtin_opencode() -> HarnessInstanceConfig {
    opencode::builtin_instance()
}

/// Default configuration of the built-in Claude Code instance.
pub fn builtin_claude_code() -> HarnessInstanceConfig {
    claude::builtin_instance()
}

/// Production [`HarnessFactory`] routing each configured instance to its
/// adapter through [`describe`].
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct ProductionHarnessFactory;

impl HarnessFactory for ProductionHarnessFactory {
    fn spawn(
        &mut self,
        config: &HarnessConfig,
        options: HarnessLaunchOptions,
    ) -> Result<Box<dyn Harness>, HarnessSpawnError> {
        (describe(config.kind).spawn)(config, options)
    }
}

/// Selects the ACP dialect from `config.kind`.
#[cfg(test)]
fn acp_dialect_for_config(config: &HarnessConfig) -> Box<dyn AcpDialect> {
    match config.kind {
        HarnessKind::OpenCode => Box::new(OpenCodeAcpDialect::default()),
        HarnessKind::Acp | HarnessKind::ClaudeCode => Box::new(GenericAcpDialect),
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
    if let Some(d) = (registration(config.kind).discoverer)(config, keyring.clone(), sensitive_env.clone()) {
        return Some(d);
    }
    if !config.watch_paths.is_empty() {
        return acp::discoverer(config, keyring, sensitive_env);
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
            kind: HarnessKind::Acp,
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
            kind: HarnessKind::OpenCode,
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
            kind: HarnessKind::OpenCode,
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
            kind: HarnessKind::Acp,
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
