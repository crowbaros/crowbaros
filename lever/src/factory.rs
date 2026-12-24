//! Production [`HarnessFactory`] routing instances to their adapter, and the
//! one place that hands the ACP adapter what a specific harness needs: its
//! dialect and its session discoverer.

use crate::acp;
#[cfg(test)]
use crate::acp::{AcpDialect, GenericAcpDialect};
use crate::antigravity;
use crate::claude;
use crate::codex;
use crate::discovery::SessionDiscoverer;
use crate::harness::{
    Harness, HarnessConfig, HarnessFactory, HarnessKindSpec, HarnessLaunchOptions, HarnessSpawnError,
    NativeImageGeneratorSpec,
};
use crate::keyring::Keyring;
use crate::opencode;
#[cfg(test)]
use crate::opencode::OpenCodeAcpDialect;
use crowbar_protocol::lever::{HarnessInstanceConfig, HarnessKind, ReviewCapabilities, ReviewStatus, ReviewTools};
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
static CODEX_KIND: KindRegistration = KindRegistration {
    spec: &codex::HARNESS_SPEC,
    discoverer: codex::discoverer,
};
static ANTIGRAVITY_KIND: KindRegistration = KindRegistration {
    spec: &antigravity::HARNESS_SPEC,
    discoverer: antigravity::discoverer,
};
static ACP_KIND: KindRegistration = KindRegistration {
    spec: &acp::HARNESS_SPEC,
    discoverer: acp::discoverer,
};

/// Every harness kind Lever recognizes, in built-in display order.
pub(crate) const ALL_HARNESS_SPECS: &[&HarnessKindSpec] = &[
    &opencode::HARNESS_SPEC,
    &claude::HARNESS_SPEC,
    &codex::HARNESS_SPEC,
    &antigravity::HARNESS_SPEC,
    &acp::HARNESS_SPEC,
];

fn registration(kind: HarnessKind) -> &'static KindRegistration {
    match kind {
        HarnessKind::OpenCode => &OPENCODE_KIND,
        HarnessKind::Codex => &CODEX_KIND,
        HarnessKind::ClaudeCode => &CLAUDE_CODE_KIND,
        HarnessKind::Antigravity => &ANTIGRAVITY_KIND,
        HarnessKind::Acp => &ACP_KIND,
    }
}

/// Static description of `kind`, owned by its adapter module.
pub(crate) fn describe(kind: HarnessKind) -> &'static HarnessKindSpec {
    registration(kind).spec
}

/// Native image-generation contract declared by `kind`, if any.
pub(crate) fn native_image_generator(kind: HarnessKind) -> Option<NativeImageGeneratorSpec> {
    describe(kind).native_image_generator
}

/// Whether `instance` and its detected CLI `version` satisfy the adapter's
/// safety preconditions for ephemeral headless image generation.
pub(crate) fn supports_ephemeral_image_generation(instance: &HarnessInstanceConfig, version: Option<&str>) -> bool {
    let Some(image_spec) = native_image_generator(instance.kind) else {
        return false;
    };
    (image_spec.supports_ephemeral)(instance, version)
}

pub(crate) fn unsupported_version(instance: &HarnessInstanceConfig, version: Option<&str>) -> Option<String> {
    let spec = describe(instance.kind);
    let min = spec.min_version?;
    let parsed = version.and_then(crate::version::parse_semver);
    (parsed? < min).then(|| {
        format!(
            "Version {} is older than Lever supports (requires {}.{}.{} or newer).",
            version.unwrap_or_default(),
            min.0,
            min.1,
            min.2
        )
    })
}

pub(crate) fn background_compaction(instance: &HarnessInstanceConfig, version: Option<&str>) -> Option<bool> {
    match instance.kind {
        HarnessKind::Codex if version.and_then(crate::version::parse_semver) >= codex::HARNESS_SPEC.min_version => {
            instance.background_compaction
        }
        HarnessKind::OpenCode if version.and_then(crate::version::parse_semver)? >= (2, 3, 1) => {
            instance.background_compaction
        }
        _ => None,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReviewVerification {
    Account,
    Store,
}

pub(crate) fn supports_desktop_assignment(kind: HarnessKind) -> bool {
    kind == HarnessKind::Codex
}

pub(crate) fn review_verification(kind: HarnessKind) -> Option<ReviewVerification> {
    match kind {
        HarnessKind::Codex => Some(ReviewVerification::Account),
        HarnessKind::ClaudeCode => Some(ReviewVerification::Store),
        _ => None,
    }
}

pub(crate) fn review_store(
    instance: &HarnessInstanceConfig,
    resolve: impl FnOnce(&[String]) -> Option<HarnessConfig>,
) -> Option<String> {
    if instance.kind != HarnessKind::ClaudeCode {
        return None;
    }
    let variables: Vec<_> = instance
        .sensitive_env
        .iter()
        .filter(|name| claude::account_variable(name))
        .cloned()
        .collect();
    Some(claude::review_store_key(&resolve(&variables)?, &variables))
}

pub(crate) fn can_resume_parent(
    instance: &HarnessInstanceConfig,
    saved: Option<&str>,
    configured: &str,
    account: Option<&crate::harness::AccountIdentity>,
    resolve: impl FnOnce() -> Option<HarnessConfig>,
) -> bool {
    match instance.kind {
        HarnessKind::Codex => account.is_some_and(|identity| {
            saved == Some(identity.continuation_key.as_str())
                && if instance.sensitive_env.is_empty() {
                    identity.store == configured
                } else {
                    resolve()
                        .and_then(|config| codex::configured_store(&config).ok())
                        .as_ref()
                        == Some(&identity.store)
                }
        }),
        HarnessKind::ClaudeCode if claude::private_account(&instance.sensitive_env) => {
            saved.is_some_and(|key| resolve().is_some_and(|config| claude::private_session_matches(&config, key)))
        }
        _ => saved.is_none_or(|key| key == configured),
    }
}

pub(crate) fn can_resume_review(kind: HarnessKind, configured: &str, saved: &str) -> bool {
    match kind {
        HarnessKind::Codex => codex::plausible_account_key(configured, saved),
        _ => configured == saved,
    }
}

pub(crate) fn review_key_known(key: &str) -> bool {
    !key.is_empty() && !claude::instance_only_key(key)
}

pub(crate) fn private_review_store(key: &str) -> bool {
    key.starts_with("opencode:") || key.starts_with("antigravity:")
}

/// Whether a harness of this kind reviews where the person's other files are
/// hidden, so that a path outside its folder may name another file there.
pub(crate) fn review_sees_only_its_folder(kind: HarnessKind) -> bool {
    kind == HarnessKind::ClaudeCode
}

pub(crate) fn can_collaborate(kind: HarnessKind) -> bool {
    matches!(kind, HarnessKind::Codex | HarnessKind::OpenCode)
}

pub(crate) fn review_capabilities(
    instance: &HarnessInstanceConfig,
    version: Option<&str>,
    cwd: &str,
) -> ReviewCapabilities {
    let tools = match instance.kind {
        HarnessKind::Codex => ReviewTools::Commands,
        HarnessKind::ClaudeCode if claude::sandbox::offered(instance, version, cwd) => ReviewTools::CommandsWithScratch,
        _ => ReviewTools::FilesOnly,
    };
    ReviewCapabilities {
        tools,
        file_reads: true,
        project_writes: false,
        session_in_folder: instance.kind == HarnessKind::ClaudeCode && claude::sandbox::may_save_inside(instance, cwd),
        command_network: crate::harness::REVIEW_ACCESS.network,
        provider_network: true,
        free_hosted: instance.kind == HarnessKind::OpenCode && instance.free_hosted_models,
        integrations: Vec::new(),
    }
}

pub(crate) fn work_capabilities(instance: &HarnessInstanceConfig, command_network: bool) -> ReviewCapabilities {
    ReviewCapabilities {
        tools: ReviewTools::Commands,
        file_reads: true,
        project_writes: true,
        session_in_folder: false,
        command_network,
        provider_network: true,
        free_hosted: instance.kind == HarnessKind::OpenCode && instance.free_hosted_models,
        integrations: Vec::new(),
    }
}

pub(crate) fn select_review_tools(
    kind: HarnessKind,
    offered: ReviewTools,
    required: Option<ReviewTools>,
) -> Result<ReviewTools, &'static str> {
    match required {
        None => Ok(offered),
        Some(tools) if offered == tools => Ok(tools),
        Some(ReviewTools::FilesOnly) if kind == HarnessKind::ClaudeCode => Ok(ReviewTools::FilesOnly),
        Some(ReviewTools::FilesOnly) => Err("This harness cannot disable commands. Choose a files-only reviewer."),
        Some(ReviewTools::Commands) if offered == ReviewTools::CommandsWithScratch => Ok(offered),
        Some(ReviewTools::Commands) => Err("This reviewer cannot run commands. Choose a reviewer that can run them."),
        Some(ReviewTools::CommandsWithScratch) => {
            Err("This reviewer cannot run commands with private scratch space. Check the available reviewers.")
        }
    }
}

pub(crate) fn review_model(kind: HarnessKind, model: &str) -> bool {
    match kind {
        HarnessKind::OpenCode => opencode::review::free_model(model),
        HarnessKind::Antigravity => model == antigravity::review::MODEL,
        _ => true,
    }
}

pub(crate) fn check_review_program(instance: &HarnessInstanceConfig) -> Result<(), &'static str> {
    if instance.kind == HarnessKind::OpenCode
        && !instance.program.contains('/')
        && instance.sensitive_env.iter().any(|k| k == "PATH")
    {
        return Err("Choose an absolute program path for OpenCode reviews when the keyring sets PATH.");
    }
    Ok(())
}

/// Why this instance cannot take read-only work, before a session is opened.
/// A session still has to pass its own checks.
pub(crate) fn review_block(
    instance: &HarnessInstanceConfig,
    version: Option<&str>,
) -> Option<(ReviewStatus, &'static str)> {
    let too_old = |reason| Some((ReviewStatus::UnsupportedVersion, reason));
    let settings = |reason| Some((ReviewStatus::UnsupportedSettings, reason));
    let parsed = version.and_then(crate::version::parse_semver);
    match instance.kind {
        HarnessKind::Codex | HarnessKind::Acp => None,
        _ if parsed.is_none() => Some((
            ReviewStatus::Unverified,
            "Lever could not read the version of this harness. Check the program in Lever Settings.",
        )),
        HarnessKind::ClaudeCode if !claude::supports_review(version) => {
            too_old("Reviews need Claude Code 2.1.345 or newer.")
        }
        HarnessKind::ClaudeCode if !instance.args.is_empty() => {
            settings("Claude Code reviews need an instance without extra arguments.")
        }
        HarnessKind::ClaudeCode => None,
        HarnessKind::Antigravity if parsed.is_some_and(|v| v < antigravity::review::MIN_VERSION) => {
            too_old("Reviews need Antigravity 1.5.30 or newer.")
        }
        HarnessKind::Antigravity if !antigravity::review::supported(instance) => settings(
            "Antigravity reviews need the default config folder and sign-in. Clear the instance’s Config folder and environment.",
        ),
        HarnessKind::Antigravity => None,
        HarnessKind::OpenCode if parsed.is_none_or(|v| v < opencode::review::MIN_VERSION) => {
            too_old("Reviews need OpenCode 2.4.5 or newer. Base includes one.")
        }
        HarnessKind::OpenCode if !instance.free_hosted_models => {
            settings("Turn on Free hosted Models to use OpenCode for reviews.")
        }
        HarnessKind::OpenCode
            if check_review_program(instance).is_err()
                || !opencode::review::supported_launch(
                    &crowbar_protocol::lever::expand_tilde(&instance.program).to_string_lossy(),
                    &instance.effective_args(),
                    true,
                ) =>
        {
            settings("OpenCode reviews need an absolute program path and acp as the only argument.")
        }
        HarnessKind::OpenCode => None,
    }
}

/// Why a harness that is not running yet will not tell Lever its main agent
/// from its helpers, if it will not. A version not read yet passes, because
/// the harness is asked again once it runs.
pub(crate) fn callers_unknown(kind: HarnessKind, version: Option<&str>) -> Option<&'static str> {
    let version = version.and_then(crate::version::parse_semver)?;
    (kind == HarnessKind::Antigravity && version < antigravity::NAMES_CALLERS).then_some(antigravity::CALLERS_UNKNOWN)
}

pub(crate) fn review_efforts(instance: &HarnessInstanceConfig, version: Option<&str>) -> &'static [&'static str] {
    if review_block(instance, version).is_some() {
        return &[];
    }
    describe(instance.kind).review_efforts
}

/// Default configuration of the built-in OpenCode instance.
pub fn builtin_opencode() -> HarnessInstanceConfig {
    opencode::builtin_instance()
}

/// Default configuration of the built-in Claude Code instance.
pub fn builtin_claude_code() -> HarnessInstanceConfig {
    claude::builtin_instance()
}

pub fn builtin_codex() -> HarnessInstanceConfig {
    codex::builtin_instance()
}

/// Production [`HarnessFactory`] routing each configured instance to its
/// adapter through [`describe`].
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct ProductionHarnessFactory;

impl HarnessFactory for ProductionHarnessFactory {
    #[cfg(any(test, feature = "test-support"))]
    fn isolate_stores_for_test(&self) -> bool {
        false
    }

    fn spawn(
        &mut self,
        config: &HarnessConfig,
        options: HarnessLaunchOptions,
    ) -> Result<Box<dyn Harness>, HarnessSpawnError> {
        let spec = describe(config.kind);
        if options.desktop_assignment
            && (!supports_desktop_assignment(config.kind)
                || options.review.is_none()
                || options.thread_id.is_none()
                || options.cgroup_dir.is_none()
                || options.wayland_display.is_some()
                || options.unsaved)
        {
            return Err(HarnessSpawnError::Harness(
                "The desktop task needs a restricted session in its own control group.".into(),
            ));
        }
        if options.image_generation.is_some() {
            if spec.native_image_generator.is_none() {
                return Err(HarnessSpawnError::Harness(
                    "This harness does not support ephemeral native image generation.".into(),
                ));
            }
            if options.review.is_some()
                || options.mcp_server.is_some()
                || options.wayland_display.is_some()
                || !options.unsaved
            {
                return Err(HarnessSpawnError::Harness(
                    "Ephemeral image generation requires an unsaved session with no MCP bridge or desktop socket."
                        .into(),
                ));
            }
        }
        if let Some(tools) = options.review.as_ref().and_then(|review| review.tools) {
            let fits = match config.kind {
                HarnessKind::Codex => tools == ReviewTools::Commands,
                HarnessKind::ClaudeCode => matches!(tools, ReviewTools::FilesOnly | ReviewTools::CommandsWithScratch),
                _ => tools == ReviewTools::FilesOnly,
            };
            if !fits {
                return Err(HarnessSpawnError::Harness(
                    crate::harness::review_failure::CHANGED.into(),
                ));
            }
        }
        if options.review.as_ref().is_some_and(|review| {
            !spec.review_efforts.contains(&review.effort.as_str())
                || review.collaborate && !can_collaborate(config.kind)
        }) {
            return Err(HarnessSpawnError::Harness(
                "This harness cannot verify a read-only session.".into(),
            ));
        }
        (spec.spawn)(config, options)
    }
}

/// Selects the ACP dialect from `config.kind`.
#[cfg(test)]
fn acp_dialect_for_config(config: &HarnessConfig) -> Box<dyn AcpDialect> {
    match config.kind {
        HarnessKind::OpenCode => Box::new(OpenCodeAcpDialect::default()),
        HarnessKind::Antigravity => Box::<antigravity::AntigravityDialect>::default(),
        HarnessKind::Acp | HarnessKind::ClaudeCode | HarnessKind::Codex => Box::new(GenericAcpDialect),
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
    if config.kind != HarnessKind::ClaudeCode && !config.watch_paths.is_empty() {
        return acp::discoverer(config, keyring, sensitive_env);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp::{self, McpServerSpec};
    use crowbar_protocol::lever::{CLAUDE_CONFIG_DIR_ENV, InstanceModelsConfig};
    use serde_json::Value;
    use std::collections::BTreeMap;
    use std::os::unix::fs::symlink;
    use std::path::{Path, PathBuf};

    #[test]
    fn a_reviewer_that_may_save_its_session_under_the_folder_says_so() {
        let mut claude = test_instance("claude", HarnessKind::ClaudeCode);
        claude
            .env
            .insert(CLAUDE_CONFIG_DIR_ENV.into(), "/projects/book/.account".into());
        for (folder, told) in [("/projects/book", true), ("/projects/other", false)] {
            let access = review_capabilities(&claude, None, folder);
            assert_eq!(access.tools, ReviewTools::FilesOnly);
            assert_eq!(access.session_in_folder, told, "{folder}");
            assert_eq!(
                access.description().contains("may save its own session"),
                told,
                "{folder}"
            );
        }
        for hidden in ["HOME", CLAUDE_CONFIG_DIR_ENV] {
            let mut claude = test_instance("claude", HarnessKind::ClaudeCode);
            claude.sensitive_env = vec![hidden.into()];
            assert!(
                review_capabilities(&claude, None, "/projects/book").session_in_folder,
                "{hidden}"
            );
        }
        let codex = review_capabilities(&test_instance("codex", HarnessKind::Codex), None, "/projects/book");
        assert!(!codex.session_in_folder);
    }

    #[test]
    fn every_review_requirement_is_honored_or_refused_before_launch() {
        use HarnessKind::{Antigravity, ClaudeCode, Codex, OpenCode};
        use ReviewTools::{Commands, CommandsWithScratch, FilesOnly};
        for (kind, offered) in [
            (ClaudeCode, CommandsWithScratch),
            (ClaudeCode, FilesOnly),
            (Codex, Commands),
            (OpenCode, FilesOnly),
            (Antigravity, FilesOnly),
        ] {
            assert_eq!(select_review_tools(kind, offered, None), Ok(offered));
            for required in ReviewTools::ALL {
                let expected = match required {
                    FilesOnly => (kind != Codex).then_some(FilesOnly),
                    Commands => (offered != FilesOnly).then_some(offered),
                    CommandsWithScratch => (offered == CommandsWithScratch).then_some(offered),
                };
                assert_eq!(
                    select_review_tools(kind, offered, Some(required)).ok(),
                    expected,
                    "{kind:?} {offered:?} {required:?}"
                );
            }
        }
    }

    #[test]
    fn codex_background_compaction_needs_a_verified_cli() {
        let mut instance = builtin_codex();
        instance.background_compaction = Some(true);
        for version in [None, Some("unknown"), Some("0.176.0")] {
            assert_eq!(background_compaction(&instance, version), None);
        }
        for version in ["0.177.0", "0.180.0", "1.0.0"] {
            assert_eq!(background_compaction(&instance, Some(version)), Some(true));
        }
    }

    #[test]
    fn opencode_background_compaction_requires_a_supported_version() {
        let mut instance = builtin_opencode();
        instance.background_compaction = Some(false);
        for version in [None, Some("unknown"), Some("2.3.0")] {
            assert_eq!(background_compaction(&instance, version), None);
        }
        for version in ["2.3.1", "2.4.5"] {
            assert_eq!(background_compaction(&instance, Some(version)), Some(false));
        }
    }

    #[test]
    fn antigravity_reviews_require_the_checked_cli_model_effort_and_default_sign_in() {
        let mut instance = (antigravity::HARNESS_SPEC.builtin_instance.unwrap())();
        instance.enabled = true;
        for version in [None, Some("unknown"), Some("1.5.28")] {
            assert!(review_efforts(&instance, version).is_empty());
        }
        for version in ["1.5.30", "1.6.3", "2.0.0"] {
            assert_eq!(review_efforts(&instance, Some(version)), &["high"]);
        }
        let (major, minor, patch) = antigravity::review::MIN_VERSION;
        for version in [None, Some("unknown")] {
            let (status, reason) = review_block(&instance, version).unwrap();
            assert_eq!(status, ReviewStatus::Unverified);
            assert!(reason.contains("could not read the version"), "{reason}");
        }
        let (_, reason) = review_block(&instance, Some("1.0.0")).unwrap();
        assert!(reason.contains(&format!("{major}.{minor}.{patch}")), "{reason}");
        assert!(review_model(instance.kind, "gemini-4-neon"));
        assert!(!review_model(instance.kind, "other"));
        instance.config_dir = Some("/tmp/other".into());
        assert!(review_efforts(&instance, Some("1.5.30")).is_empty());
        instance.config_dir = None;
        instance.sensitive_env.push("GEMINI_API_KEY".into());
        assert!(review_efforts(&instance, Some("1.5.30")).is_empty());
        instance.sensitive_env.clear();
        instance.env.insert("HOME".into(), "/tmp/different".into());
        assert!(review_efforts(&instance, Some("1.5.30")).is_empty());
    }

    #[test]
    fn opencode_review_targets_require_free_models_and_the_verified_cli() {
        let mut instance = builtin_opencode();
        assert!(review_efforts(&instance, Some("2.4.5")).is_empty());
        instance.free_hosted_models = true;
        for version in [None, Some("unknown"), Some("2.4.4")] {
            assert!(review_efforts(&instance, version).is_empty());
        }
        for version in ["2.4.5", "2.6.7", "3.0.0"] {
            assert!(review_efforts(&instance, Some(version)).contains(&"high"));
        }
        let (major, minor, patch) = opencode::review::MIN_VERSION;
        let (_, reason) = review_block(&instance, Some("1.0.0")).unwrap();
        assert!(reason.contains(&format!("{major}.{minor}.{patch}")), "{reason}");
        instance.program = "opencode".into();
        instance.sensitive_env.push("PATH".into());
        assert!(review_efforts(&instance, Some("2.4.5")).is_empty());
        instance.sensitive_env.clear();
        instance.args.push("--config".into());
        assert!(review_efforts(&instance, Some("2.4.5")).is_empty());
        instance.args.pop();
        instance.program.clear();
        assert!(review_efforts(&instance, Some("2.4.5")).is_empty());
        instance.program = "./opencode".into();
        assert!(review_efforts(&instance, Some("2.4.5")).is_empty());
    }

    #[test]
    fn only_an_antigravity_too_old_to_name_callers_is_refused_before_it_runs() {
        for (version, named) in [
            (None, true),
            (Some("1.5.29"), false),
            (Some("1.5.30"), true),
            (Some("9.0.0"), true),
        ] {
            assert_eq!(
                callers_unknown(HarnessKind::Antigravity, version).is_none(),
                named,
                "{version:?}"
            );
            assert!(callers_unknown(HarnessKind::OpenCode, version).is_none());
        }
    }

    #[test]
    fn claude_review_targets_require_a_known_capable_version_and_no_extra_arguments() {
        let mut instance = builtin_claude_code();
        assert!(review_efforts(&instance, None).is_empty());
        assert!(review_efforts(&instance, Some("2.1.337")).is_empty());
        assert!(review_efforts(&instance, Some("2.1.345")).contains(&"high"));
        instance.args.push("--tools=default".into());
        assert!(review_efforts(&instance, Some("2.1.345")).is_empty());
    }

    struct TestDir(PathBuf);

    impl TestDir {
        fn new(label: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "crowbar-lever-factory-{label}-{}-{}",
                std::process::id(),
                crate::sys::random_hex(6)
            ));
            std::fs::create_dir_all(&path).expect("create test dir");
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn test_instance(id: &str, kind: HarnessKind) -> HarnessInstanceConfig {
        HarnessInstanceConfig {
            id: id.to_string(),
            kind,
            name: id.to_string(),
            accent: kind.default_accent().to_string(),
            enabled: true,
            program: "/usr/bin/true".to_string(),
            config_dir: None,
            args: Vec::new(),
            env: BTreeMap::new(),
            sensitive_env: Vec::new(),
            free_hosted_models: false,
            background_compaction: None,
            prompt_suggestions: true,
            models: InstanceModelsConfig::default(),
            watch_paths: Vec::new(),
        }
    }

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
        let (env_set, env_remove) = dialect
            .prepare_spawn_env(&cfg, HarnessLaunchOptions::default())
            .unwrap();
        assert_eq!(env_set, vec![("CUSTOM".into(), "1".into())]);
        assert!(env_remove.is_empty());
        let (disc_set, disc_remove) = dialect.prepare_discovery_env(&cfg).unwrap();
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
        let (oc_env, _) = oc
            .prepare_spawn_env(
                &cfg,
                HarnessLaunchOptions {
                    free_hosted_models: false,
                    mcp_server: Some(spec.clone()),
                    ..HarnessLaunchOptions::default()
                },
            )
            .unwrap();
        let oc_cfg: Value =
            serde_json::from_str(&oc_env.iter().find(|(k, _)| k == "OPENCODE_CONFIG_CONTENT").unwrap().1).unwrap();
        assert_eq!(oc_cfg["mcp"]["crowbar"]["codemode"], false);
        assert!(oc.include_acp_mcp_server(&spec), "non-opencode harness still uses ACP");
        oc.on_initialize(Some(&agent_client_protocol_schema::v1::Implementation::new(
            "opencode", "1",
        )));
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
        let (spawn_env, _) = dialect
            .prepare_spawn_env(&wrapper_cfg, HarnessLaunchOptions::default())
            .unwrap();
        assert!(
            spawn_env.iter().any(|(k, _)| k == "OPENCODE_CONFIG_CONTENT"),
            "wrapper launcher using default dialect must keep OpenCode spawn env"
        );
        let (disc_env, _) = dialect.prepare_discovery_env(&wrapper_cfg).unwrap();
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

    #[test]
    fn claude_continuation_key_handles_defaults_symlinks_overrides_and_home() {
        let dir = TestDir::new("claude-ck");
        let home = std::fs::canonicalize(dir.path()).expect("canonical home");
        let spec = describe(HarnessKind::ClaudeCode);

        let a = test_instance("claude-a", HarnessKind::ClaudeCode);
        let b = test_instance("claude-b", HarnessKind::ClaudeCode);
        let expected_default = format!("claude:home:{}", home.join(".claude").display());
        assert_eq!(spec.continuation_key(&a, &home), expected_default);
        assert_eq!(spec.continuation_key(&b, &home), expected_default);

        std::fs::create_dir_all(home.join(".claude")).expect("create .claude");
        assert_eq!(spec.continuation_key(&a, &home), expected_default);

        let real_cfg = home.join("claude-work");
        let link_cfg = home.join("claude-work-link");
        symlink(&real_cfg, &link_cfg).expect("dangling claude dir symlink");

        let mut via_real = test_instance("claude-real", HarnessKind::ClaudeCode);
        via_real
            .env
            .insert(CLAUDE_CONFIG_DIR_ENV.into(), real_cfg.to_string_lossy().into_owned());
        let mut via_link = test_instance("claude-link", HarnessKind::ClaudeCode);
        via_link
            .env
            .insert(CLAUDE_CONFIG_DIR_ENV.into(), link_cfg.to_string_lossy().into_owned());
        assert_eq!(
            spec.continuation_key(&via_real, &home),
            spec.continuation_key(&via_link, &home)
        );
        assert_ne!(spec.continuation_key(&via_real, &home), expected_default);

        std::fs::create_dir_all(&real_cfg).expect("create real claude dir");
        assert_eq!(
            spec.continuation_key(&via_real, &home),
            spec.continuation_key(&via_link, &home)
        );

        let mut env_beats_config_dir = test_instance("claude-precedence", HarnessKind::ClaudeCode);
        env_beats_config_dir.config_dir = Some(home.join("ignored-dir").to_string_lossy().into_owned());
        env_beats_config_dir
            .env
            .insert(CLAUDE_CONFIG_DIR_ENV.into(), "~/claude-work".into());
        assert_eq!(
            spec.continuation_key(&env_beats_config_dir, &home),
            spec.continuation_key(&via_real, &home)
        );

        let mut empty_env_clears_config_dir = test_instance("claude-empty-env", HarnessKind::ClaudeCode);
        empty_env_clears_config_dir.config_dir = Some(real_cfg.to_string_lossy().into_owned());
        empty_env_clears_config_dir
            .env
            .insert(CLAUDE_CONFIG_DIR_ENV.into(), String::new());
        assert_eq!(
            spec.continuation_key(&empty_env_clears_config_dir, &home),
            expected_default
        );

        let alt_home = home.join("alt-home");
        std::fs::create_dir_all(&alt_home).expect("create alt home");
        let mut custom_home = test_instance("claude-home", HarnessKind::ClaudeCode);
        custom_home
            .env
            .insert("HOME".into(), alt_home.to_string_lossy().into_owned());
        assert_eq!(
            spec.continuation_key(&custom_home, &home),
            format!("claude:home:{}", alt_home.join(".claude").display())
        );

        let mut relative_cfg = test_instance("claude-rel", HarnessKind::ClaudeCode);
        relative_cfg
            .env
            .insert("HOME".into(), alt_home.to_string_lossy().into_owned());
        relative_cfg
            .env
            .insert(CLAUDE_CONFIG_DIR_ENV.into(), "profiles/team".into());
        assert_eq!(
            spec.continuation_key(&relative_cfg, &home),
            format!("claude:home:{}", alt_home.join("profiles/team").display())
        );
    }

    #[test]
    fn opencode_continuation_key_handles_defaults_symlinks_config_dir_memory_and_home() {
        let dir = TestDir::new("opencode-ck");
        let home = std::fs::canonicalize(dir.path()).expect("canonical home");
        let spec = describe(HarnessKind::OpenCode);

        let a = test_instance("opencode", HarnessKind::OpenCode);
        let mut b = test_instance("opencode-default-cfg", HarnessKind::OpenCode);
        b.config_dir = Some("~/.config/opencode".into());
        let expected_default = format!(
            "opencode:db:{}",
            home.join(".local/share/opencode/opencode.db").display()
        );
        assert_eq!(spec.continuation_key(&a, &home), expected_default);
        assert_eq!(spec.continuation_key(&b, &home), expected_default);

        let default_db = home.join(".local/share/opencode/opencode.db");
        std::fs::create_dir_all(default_db.parent().unwrap()).expect("create default db parent");
        std::fs::write(&default_db, b"").expect("create default db");
        assert_eq!(spec.continuation_key(&a, &home), expected_default);

        let isolated_dir = home.join("isolated-oc");
        let mut isolated = test_instance("opencode-work", HarnessKind::OpenCode);
        isolated.config_dir = Some(isolated_dir.to_string_lossy().into_owned());
        let expected_isolated = format!(
            "opencode:db:{}",
            isolated_dir.join("data/opencode/opencode.db").display()
        );
        assert_eq!(spec.continuation_key(&isolated, &home), expected_isolated);
        assert_ne!(spec.continuation_key(&isolated, &home), expected_default);

        let mut via_xdg = test_instance("opencode-xdg", HarnessKind::OpenCode);
        via_xdg.env.insert(
            "XDG_DATA_HOME".into(),
            isolated_dir.join("data").to_string_lossy().into_owned(),
        );
        assert_eq!(spec.continuation_key(&via_xdg, &home), expected_isolated);

        let real_data = home.join("real-data");
        std::fs::create_dir_all(&real_data).expect("create real data");
        let link_data = home.join("link-data");
        symlink(&real_data, &link_data).expect("symlink xdg data");
        let mut xdg_real = test_instance("oc-xdg-real", HarnessKind::OpenCode);
        xdg_real
            .env
            .insert("XDG_DATA_HOME".into(), real_data.to_string_lossy().into_owned());
        let mut xdg_link = test_instance("oc-xdg-link", HarnessKind::OpenCode);
        xdg_link
            .env
            .insert("XDG_DATA_HOME".into(), link_data.to_string_lossy().into_owned());
        assert_eq!(
            spec.continuation_key(&xdg_real, &home),
            spec.continuation_key(&xdg_link, &home)
        );

        let real_db = home.join("dbs/shared.db");
        let link_db = home.join("shared-link.db");
        symlink(&real_db, &link_db).expect("dangling db symlink");
        let mut db_real = test_instance("oc-db-real", HarnessKind::OpenCode);
        db_real
            .env
            .insert("OPENCODE_DB".into(), real_db.to_string_lossy().into_owned());
        let mut db_link = test_instance("oc-db-link", HarnessKind::OpenCode);
        db_link
            .env
            .insert("OPENCODE_DB".into(), link_db.to_string_lossy().into_owned());
        assert_eq!(
            spec.continuation_key(&db_real, &home),
            spec.continuation_key(&db_link, &home)
        );
        assert_ne!(spec.continuation_key(&db_real, &home), expected_default);

        let mut rel_db = test_instance("oc-rel-db", HarnessKind::OpenCode);
        rel_db
            .env
            .insert("XDG_DATA_HOME".into(), real_data.to_string_lossy().into_owned());
        rel_db.env.insert("OPENCODE_DB".into(), "sub/../profile.db".into());
        assert_eq!(
            spec.continuation_key(&rel_db, &home),
            format!("opencode:db:{}", real_data.join("opencode/profile.db").display())
        );

        let mut mem_a = test_instance("oc-mem-a", HarnessKind::OpenCode);
        mem_a.env.insert("OPENCODE_DB".into(), ":memory:".into());
        let mut mem_b = test_instance("oc-mem-b", HarnessKind::OpenCode);
        mem_b.env.insert("OPENCODE_DB".into(), ":memory:".into());
        assert_eq!(spec.continuation_key(&mem_a, &home), "opencode:memory:oc-mem-a");
        assert_eq!(spec.continuation_key(&mem_b, &home), "opencode:memory:oc-mem-b");
        assert_ne!(
            spec.continuation_key(&mem_a, &home),
            spec.continuation_key(&mem_b, &home)
        );

        let alt_home = home.join("alt-home");
        std::fs::create_dir_all(&alt_home).expect("create alt home");
        let mut custom_home = test_instance("oc-home", HarnessKind::OpenCode);
        custom_home
            .env
            .insert("HOME".into(), alt_home.to_string_lossy().into_owned());
        assert_eq!(
            spec.continuation_key(&custom_home, &home),
            format!(
                "opencode:db:{}",
                alt_home.join(".local/share/opencode/opencode.db").display()
            )
        );

        let mut cleared_xdg = test_instance("oc-cleared-xdg", HarnessKind::OpenCode);
        cleared_xdg.config_dir = Some(isolated_dir.to_string_lossy().into_owned());
        cleared_xdg.env.insert("XDG_DATA_HOME".into(), String::new());
        assert_eq!(spec.continuation_key(&cleared_xdg, &home), expected_default);
    }

    #[test]
    fn acp_continuation_key_is_always_per_instance_and_known_modes_match_adapters() {
        let dir = TestDir::new("acp-ck");
        let home = std::fs::canonicalize(dir.path()).expect("canonical home");
        let spec = describe(HarnessKind::Acp);

        let mut first = test_instance("acp-one", HarnessKind::Acp);
        first.program = "/usr/bin/custom-acp".into();
        first.args = vec!["--acp".into()];
        first.env.insert("SHARED_VAR".into(), "same".into());
        let mut second = first.clone();
        second.id = "acp-two".into();

        assert_eq!(spec.continuation_key(&first, &home), "acp:instance:acp-one");
        assert_eq!(spec.continuation_key(&second, &home), "acp:instance:acp-two");
        assert_ne!(
            spec.continuation_key(&first, &home),
            spec.continuation_key(&second, &home)
        );

        assert_eq!(
            describe(HarnessKind::ClaudeCode).known_modes,
            &["ask-first", "accept-edits", "auto", "plan", "full-access"]
        );
        assert_eq!(
            describe(HarnessKind::OpenCode).known_modes,
            &["ask-first", "plan", "full-access"]
        );
        assert!(describe(HarnessKind::Acp).known_modes.is_empty());
    }
}
