pub(crate) mod image_gen;
mod questions;
pub(crate) mod review;
mod rules;
mod settings;
pub(crate) use settings::import_mcp;
mod sign_in;
mod tools;
mod workers;

use crate::acp::{self, AcpDialect, AcpHarness};
use crate::discovery::{SessionDiscoverer, watch_specs_from_paths};
use crate::harness::{
    Harness, HarnessConfig, HarnessKindSpec, HarnessLaunchOptions, HarnessSpawnError, canonicalize_best_effort,
    instance_home_dir,
};
use crate::keyring::Keyring;
use crate::mcp::{MCP_SERVER_NAME, McpServerSpec, conversation_meta_key};
use agent_client_protocol_schema::v1::{
    Error as AcpError, ErrorCode, Implementation, PermissionOption, ToolCallUpdateFields, ToolKind,
};
use crowbar_protocol::lever::{
    ANTIGRAVITY_INHERITED_ENV, ANTIGRAVITY_INSTANCE_ID, DEFAULT_ANTIGRAVITY_PROGRAM, FailureCause,
    HarnessInstanceConfig, HarnessKind, expand_tilde_from, instance_sign_in_hint,
};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::Arc;

const KIND: HarnessKind = HarnessKind::Antigravity;
const NETWORK_NOTICE: &str = "⚠ There was a network issue connecting to the server, please try again.";

fn builtin_instance() -> HarnessInstanceConfig {
    HarnessInstanceConfig {
        id: ANTIGRAVITY_INSTANCE_ID.into(),
        kind: KIND,
        name: KIND.label().into(),
        accent: KIND.default_accent().into(),
        enabled: false,
        program: DEFAULT_ANTIGRAVITY_PROGRAM.into(),
        config_dir: None,
        args: KIND.default_args().iter().map(|arg| (*arg).into()).collect(),
        env: Default::default(),
        sensitive_env: Vec::new(),
        free_hosted_models: false,
        background_compaction: None,
        prompt_suggestions: true,
        models: Default::default(),
        watch_paths: Vec::new(),
    }
}

fn continuation_key(instance: &HarnessInstanceConfig, home: &Path) -> String {
    let folder = instance.config_dir.as_deref().map_or_else(
        || instance_home_dir(instance, home).join(".gemini"),
        |dir| expand_tilde_from(dir, Some(home.as_os_str())),
    );
    store_key(&instance.id, &folder)
}

fn store_key(id: &str, folder: &Path) -> String {
    let digest = Sha256::digest(canonicalize_best_effort(folder).as_os_str().as_encoded_bytes());
    format!("antigravity:{id}:{digest:x}")
}

fn session_folder(config: &HarnessConfig, home: &Path) -> PathBuf {
    config
        .args
        .windows(2)
        .find(|pair| pair[0] == "--gemini-dir")
        .map_or_else(|| home.join(".gemini"), |pair| PathBuf::from(&pair[1]))
}

fn spawn_antigravity(
    config: &HarnessConfig,
    mut options: HarnessLaunchOptions,
) -> Result<Box<dyn Harness>, HarnessSpawnError> {
    if let Some(session) = options.image_generation.take() {
        return image_gen::spawn(config, options, session);
    }
    if let Some(target) = options.limited.take() {
        return review::spawn(config, options, target);
    }
    let dialect = AntigravityDialect {
        server: tools::LeverServer::for_thread(&options),
        ..Default::default()
    };
    Ok(Box::new(AcpHarness::spawn_with_dialect(
        config,
        options,
        Box::new(dialect),
    )?))
}

pub(crate) const HARNESS_SPEC: HarnessKindSpec = HarnessKindSpec {
    limited_efforts: &["high"],
    default_accent: KIND.default_accent(),
    builtin_id: Some(ANTIGRAVITY_INSTANCE_ID),
    allow_builtin_suffix: true,
    builtin_instance: Some(builtin_instance),
    isolates_added_config_dir: KIND.isolates_added_config_dir(),
    identifies_task_caller: true,
    version_args: |instance| instance.enabled.then_some(&[]),
    version_probe_scrub_inherited_env: ANTIGRAVITY_INHERITED_ENV,
    account_probe_needs_keyring: true,
    signin_in_keyring: true,
    probe_account: Some(sign_in::probe),
    spawn: spawn_antigravity,
    continuation_key,
    default_mode: KIND.default_mode(),
    known_modes: crowbar_protocol::lever::ANTIGRAVITY_MODES,
    typed_switch: None,
    native_image_generator: Some(image_gen::SPEC),
    settings_files: settings::FILES,
    person_settings: settings::of_person,
    person_settings_variables: &settings::VARIABLES,
    ..acp::HARNESS_SPEC
};

#[derive(Default)]
pub(crate) struct AntigravityDialect {
    instance_id: Option<String>,
    store_key: Option<String>,
    folder: Option<PathBuf>,
    worker_links: bool,
    callers_unnamed: bool,
    server: Option<tools::LeverServer>,
}

pub(crate) const CALLERS_UNKNOWN: &str = "Antigravity does not say which agent made the call. Lever needs the main agent’s name to start or direct other work, search across projects or ask for another thread. Use Antigravity 1.5.30 or later with caller names.";

/// The oldest CLI seen to tell the main agent's tool calls from a helper's.
pub(crate) const NAMES_CALLERS: (u64, u64, u64) = (1, 5, 30);

fn server_version(agent: Option<&Implementation>) -> Option<(u64, u64, u64)> {
    let info = agent.filter(|info| info.name == "Antigravity ACP Server")?;
    let version = info.version.trim();
    let version = version.strip_prefix("agy_acp_server_").unwrap_or(version);
    let version = version.strip_prefix('v').unwrap_or(version);
    crate::version::parse_semver(version)
}

/// Whether this is the CLI's own server, in a version that takes a follow-up
/// during a turn and records its workers.
fn supported_server(agent: Option<&Implementation>) -> bool {
    server_version(agent).is_some_and(|version| version >= (1, 5, 0))
}

fn native_metadata(update: &Value) -> bool {
    let meta = &update["_meta"];
    meta.is_null() || (meta.is_object() && meta.get("is_mcp_tool_call").is_none_or(|v| v == false))
}

fn native_tool(update: &Value) -> Option<&str> {
    if update["kind"] != "other" || !native_metadata(update) {
        return None;
    }
    let name = update["name"].as_str()?;
    if update["title"].as_str()?.strip_prefix("Run ")? != name {
        return None;
    }
    Some(name)
}

fn label(value: &Value) -> Option<&str> {
    value
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= 64 && s.chars().all(|c| c.is_alphanumeric() || " ._-".contains(c)))
}

fn named(action: &str, value: &Value) -> String {
    label(value).map_or_else(|| action.to_owned(), |label| format!("{action} · {label}"))
}

impl AcpDialect for AntigravityDialect {
    fn limited_tool(&self, update: &Value, name: &str) -> bool {
        name == "read_file"
            && native_metadata(update)
            && update["toolCallId"].as_str().is_some_and(|id| !id.contains(':'))
            && update["kind"] == "read"
            && update["name"] == "read_file"
    }

    fn prepare_spawn_env(&self, config: &HarnessConfig, _options: HarnessLaunchOptions) -> acp::SpawnEnvResult {
        Ok((config.env.clone(), ANTIGRAVITY_INHERITED_ENV.to_vec()))
    }

    fn prepare_discovery_env(&self, config: &HarnessConfig) -> acp::SpawnEnvResult {
        let (env, mut remove) = acp::GenericAcpDialect.prepare_discovery_env(config)?;
        remove.extend_from_slice(ANTIGRAVITY_INHERITED_ENV);
        Ok((env, remove))
    }

    fn bind_session_store(&mut self, config: &HarnessConfig, home: &Path) {
        let folder = session_folder(config, home);
        self.instance_id = Some(config.id.clone());
        self.store_key = Some(store_key(&config.id, &folder));
        self.folder = Some(folder);
    }

    fn on_initialize(&mut self, agent: Option<&Implementation>) {
        self.worker_links = supported_server(agent);
        self.callers_unnamed = server_version(agent).is_none_or(|version| version < NAMES_CALLERS);
    }

    fn worker_caller<'a>(&self, call: &'a str) -> Option<&'a str> {
        self.worker_links.then(|| workers::caller(call)).flatten()
    }

    fn worker_links(&self, session_id: &str) -> Option<Box<dyn acp::WorkerLinks>> {
        if !self.worker_links {
            return None;
        }
        workers::follow(self.folder.as_deref()?, session_id)
    }

    fn session_store_key(&self) -> Option<&str> {
        self.store_key.as_deref()
    }

    fn new_session_error_message(&self, error: AcpError) -> String {
        if error.code == ErrorCode::AuthRequired
            && error.message == "Authentication required"
            && let Some(hint) = self.instance_id.as_deref().and_then(instance_sign_in_hint)
        {
            return hint;
        }
        error.message
    }

    fn failure_notice(&self, text: &str) -> Option<FailureCause> {
        (text.trim() == NETWORK_NOTICE).then_some(FailureCause::Unreachable)
    }

    fn requires_mode_confirmation(&self) -> bool {
        true
    }

    fn steers_with_prompt(&self, agent: Option<&Implementation>) -> bool {
        supported_server(agent)
    }

    fn question_forms(&self) -> Option<&dyn acp::QuestionForms> {
        Some(self)
    }

    fn permission_command(&self, fields: &ToolCallUpdateFields) -> Option<String> {
        if fields.kind != Some(ToolKind::Execute) {
            return None;
        }
        let input = fields.raw_input.as_ref()?;
        ["CommandLine", "commandLine", "command_line"]
            .into_iter()
            .find_map(|key| input.get(key)?.as_str().filter(|s| !s.trim().is_empty()))
            .map(str::to_owned)
    }

    fn permission_warning<'a>(&self, option: &'a PermissionOption) -> Option<&'a str> {
        let warning = option.meta.as_ref()?.get("agy.security.warning")?;
        ["message", "title"]
            .into_iter()
            .find_map(|key| warning.get(key)?.as_str().map(str::trim).filter(|s| !s.is_empty()))
    }

    fn answers_in_full_access(&self) -> bool {
        !KIND.owns_full_access()
    }

    fn enrich_mcp_server(&self, spec: &McpServerSpec) -> McpServerSpec {
        let mut spec = spec.clone();
        if spec.name == MCP_SERVER_NAME {
            if let Some(server) = &self.server {
                server.name().clone_into(&mut spec.name);
            }
            spec.env.push(conversation_meta_key("antigravity.google/"));
        }
        spec
    }

    fn requires_session_token(&self) -> bool {
        true
    }

    fn caller_not_named(&mut self) {
        self.callers_unnamed = true;
    }

    fn callers_unknown(&self) -> Option<&'static str> {
        self.callers_unnamed.then_some(CALLERS_UNKNOWN)
    }

    fn lever_call<'a>(&self, update: &'a Value) -> Option<acp::LeverCall<'a>> {
        self.server.as_ref()?.call(update)
    }

    fn rule_restricts(&self, tool: &str) -> bool {
        self.folder
            .as_deref()
            .is_none_or(|folder| rules::restricts(folder, tool))
    }

    fn generates_image(&self, update: &Value) -> bool {
        update["name"] == image_gen::NATIVE_TOOL
    }

    fn tool_description(&self, update: &Value) -> Option<(String, Option<String>)> {
        let name = native_tool(update)?;
        let input = &update["rawInput"];
        let description = match name {
            "invoke_subagent" => (
                named("Start subagent", &input["Role"]),
                input["Prompt"].as_str().map(str::to_owned),
            ),
            "swarm" => match input["action"].as_str()? {
                "add" => {
                    let tasks = input["tasks"].as_array().map_or(&[][..], Vec::as_slice);
                    let count = input["n"].as_u64().unwrap_or(1).max(tasks.len() as u64);
                    let action = if count > 1 {
                        format!("Add {count} Swarm workers")
                    } else {
                        "Add Swarm worker".to_owned()
                    };
                    let mut brief = input["brief"].as_str().unwrap_or_default().to_owned();
                    for task in tasks
                        .iter()
                        .filter_map(Value::as_str)
                        .filter(|task| !task.trim().is_empty())
                    {
                        if !brief.is_empty() {
                            brief.push_str("\n\n");
                        }
                        brief.push_str(task);
                    }
                    (named(&action, &input["name"]), (!brief.is_empty()).then_some(brief))
                }
                "kill" => (named("Stop Swarm worker", &input["name"]), None),
                "status" => ("Check Swarm status".into(), None),
                _ => return None,
            },
            "post_message" => ("Post to the Swarm board".into(), None),
            "read_board" => ("Read the Swarm board".into(), None),
            "swarm_wait" => ("Wait for the Swarm board".into(), None),
            _ => return None,
        };
        Some(description)
    }

    fn mode_pairs(&self) -> &'static [(&'static str, &'static str)] {
        &[
            ("ask-first", "default"),
            ("accept-edits", "accept-edits"),
            ("auto", "auto"),
            ("plan", "plan"),
            ("full-access", "accept-edits"),
        ]
    }
}

pub(crate) fn discoverer(
    config: &HarnessConfig,
    keyring: Option<Arc<dyn Keyring>>,
    sensitive_env: Vec<String>,
) -> Option<Box<dyn SessionDiscoverer>> {
    let mut paths = watch_specs_from_paths(&config.watch_paths);
    if paths.is_empty() {
        paths.push(crowbar_fs::dir_watcher::Target {
            dir: session_folder(config, &config.home_dir()).join("antigravity-cli/conversations"),
            filenames: Vec::new(),
        });
    }
    Some(Box::new(acp::make_discoverer(
        config,
        paths,
        Box::<AntigravityDialect>::default(),
        keyring.as_ref(),
        &sensitive_env,
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::acp::testing::{extract_effort, extract_model_catalog, extract_modes};
    use crate::harness::{HarnessEvent, ViewedImage};
    use agent_client_protocol_schema::v1::NewSessionResponse;
    use serde_json::json;

    #[test]
    fn replay_describes_native_workers_and_keeps_tool_output_and_other_tools_intact() {
        let dialect = AntigravityDialect::default();
        let mut history = acp::testing::HistoryBuilder::new();
        let add = json!({
            "sessionUpdate":"tool_call","kind":"other","name":"swarm","title":"Run swarm",
            "rawInput":{"action":"add","name":"cedar","n":2,"brief":"Check both files."},
            "status":"completed"
        });
        for (id, fields) in [
            ("batch", json!({})),
            ("mcp", json!({"_meta":{"is_mcp_tool_call":true}})),
            ("command", json!({"kind":"execute"})),
            ("alias", json!({"name":"something_else"})),
            ("custom", json!({"title":"Prepare the checks"})),
            (
                "failure",
                json!({"status":"failed","content":[{"type":"content","content":{"type":"text","text":"No slots."}}]}),
            ),
            (
                "invalid",
                json!({"rawInput":{"action":"add","name":"bad\nname","brief":"<shared-tree>private</shared-tree>"}}),
            ),
            ("share", json!({"title":"Read clipboard","rawOutput":"private"})),
            ("output", json!({"rawOutput":"Accepted."})),
            ("other", json!({"rawOutput":{"status":"ok"}})),
            (
                "tasks",
                json!({"rawInput":{"action":"add","tasks":["Read one.","Read two."],"brief":"Check these."}}),
            ),
        ] {
            let mut update = add.clone();
            update["toolCallId"] = json!(id);
            update
                .as_object_mut()
                .unwrap()
                .extend(fields.as_object().unwrap().clone());
            history.push_update(&update, &dialect);
        }
        history.push_update(
            &json!({"sessionUpdate":"tool_call_update","toolCallId":"batch","status":"completed"}),
            &dialect,
        );
        let mut repeated = add.clone();
        repeated["sessionUpdate"] = json!("tool_call_update");
        repeated["toolCallId"] = json!("failure");
        repeated["status"] = json!("failed");
        history.push_update(&repeated, &dialect);
        let (record, _, children) = history.finish(None, None);
        assert!(children.is_empty());
        let acts = &record.turns[0].acts;
        assert_eq!(acts[0].title, "Add 2 Swarm workers · cedar");
        assert_eq!(acts[0].detail.as_deref(), Some("Check both files."));
        for act in &acts[1..4] {
            assert_eq!(act.title, "Run swarm");
            assert_eq!(act.detail, None);
        }
        assert_eq!(acts[4].title, "Prepare the checks");
        assert_eq!(acts[5].detail.as_deref(), Some("No slots."));
        assert_eq!(acts[5].state, "failed");
        assert_eq!(acts[6].title, "Add Swarm worker");
        assert_eq!(acts[6].detail, None);
        assert_eq!(acts[7].title, "Read clipboard");
        assert_eq!(acts[7].detail, None);
        assert_eq!(acts[8].detail.as_deref(), Some("Accepted."));
        assert_eq!(acts[9].detail.as_deref(), Some("Check both files."));
        assert_eq!(acts[10].title, "Add 2 Swarm workers");
        assert_eq!(
            acts[10].detail.as_deref(),
            Some("Check these.\n\nRead one.\n\nRead two.")
        );
    }

    #[test]
    fn antigravity_version_check_only_runs_when_enabled_and_omits_session_arguments() {
        let mut instance = builtin_instance();
        assert_eq!((HARNESS_SPEC.version_args)(&instance), None);
        instance.enabled = true;
        assert_eq!((HARNESS_SPEC.version_args)(&instance), Some([].as_slice()));
    }

    #[test]
    fn antigravity_reports_the_file_of_an_image_it_reads_and_nothing_from_a_server() {
        let config = HarnessConfig {
            id: ANTIGRAVITY_INSTANCE_ID.into(),
            name: KIND.label().into(),
            program: "/bin/cat".into(),
            args: Vec::new(),
            env: Vec::new(),
            watch_paths: Vec::new(),
            kind: KIND,
        };
        let mut harness = AcpHarness::spawn_with_dialect(
            &config,
            HarnessLaunchOptions::default(),
            Box::<AntigravityDialect>::default(),
        )
        .unwrap();
        assert!(harness.bind_session("t", "s"));
        let mut run = |call: Value, output: &str| {
            let mut events = Vec::new();
            for (update, status) in [("tool_call", "in_progress"), ("tool_call_update", "completed")] {
                let mut call = call.clone();
                call["sessionUpdate"] = json!(update);
                call["status"] = json!(status);
                if status == "completed" {
                    call["rawOutput"] = json!(output);
                    call["content"] = json!([{"type":"content","content":{"type":"text","text":output}}]);
                }
                acp::testing::handle_message(
                    &mut harness,
                    json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s","update":call}}),
                    &mut events,
                );
            }
            events
                .into_iter()
                .filter_map(|event| match event {
                    HarnessEvent::ActImages { images, .. } => Some(images),
                    _ => None,
                })
                .flatten()
                .collect::<Vec<_>>()
        };
        let shown = "Showing binary file of type image/png (MediaResolution=high)";
        let read = json!({"toolCallId":"read","name":"read_file","args":{"Path":"/work/a.png"},"kind":"read",
            "title":"File a.png","locations":[{"path":"/work/a.png"}],"rawInput":{"Path":"/work/a.png"}});
        assert_eq!(
            run(read, shown),
            [ViewedImage {
                path: Some("/work/a.png".into()),
                data_base64: None
            }]
        );
        for server in ["pics", "crowbar"] {
            let input = json!({"Arguments":{},"ServerName":server,"ToolName":"snap"});
            let call = json!({"toolCallId":server,"name":"call_mcp_tool","args":input,"kind":"execute",
                "title":"MCP Tool snap","rawInput":input});
            assert_eq!(
                run(call, "here\n[Resource offloaded to file:///home/person/media_0.png]"),
                []
            );
        }
        Box::new(harness).kill_tree(&[]);
    }

    #[test]
    fn only_the_recognized_server_from_1_5_on_steers_with_prompts() {
        let dialect = AntigravityDialect::default();
        assert!(!dialect.steers_with_prompt(None));
        assert!(!dialect.steers_with_prompt(Some(&Implementation::new("Other", "1.5.29"))));
        for version in [
            "1.5.0",
            "1.5.29",
            "v1.5.28",
            "agy_acp_server_1.5.28",
            "1.6.3",
            "11.5.29",
        ] {
            let server = Implementation::new("Antigravity ACP Server", version);
            assert!(dialect.steers_with_prompt(Some(&server)), "{version}");
        }
        for version in ["", "1.4.99", "unknown", "agy_acp_server_"] {
            let server = Implementation::new("Antigravity ACP Server", version);
            assert!(!dialect.steers_with_prompt(Some(&server)), "{version}");
        }
    }

    #[test]
    fn antigravity_keeps_the_full_command_only_for_execution_requests() {
        let dialect = AntigravityDialect::default();
        let command = " printf ok\nprintf done ";
        for key in ["CommandLine", "commandLine", "command_line"] {
            let fields = ToolCallUpdateFields::new()
                .kind(ToolKind::Execute)
                .raw_input(json!({(key): command}));
            assert_eq!(dialect.permission_command(&fields).as_deref(), Some(command));
            assert_eq!(dialect.permission_command(&fields.kind(ToolKind::Edit)), None);
        }
        let fields = ToolCallUpdateFields::new()
            .kind(ToolKind::Execute)
            .raw_input(json!({"CommandLine":" ", "command":"other"}));
        assert_eq!(dialect.permission_command(&fields), None);
    }

    #[test]
    fn antigravity_uses_the_warning_title_when_there_is_no_message() {
        let dialect = AntigravityDialect::default();
        for (warning, expected) in [
            (
                json!({"title":"Check this choice", "message":" "}),
                Some("Check this choice"),
            ),
            (json!({"title":"  ", "message":false}), None),
            (json!({"risk":"internal value"}), None),
        ] {
            let option: PermissionOption = serde_json::from_value(json!({
                "optionId":"save", "kind":"allow_always", "name":"Always allow",
                "_meta":{"agy.security.warning":warning}
            }))
            .unwrap();
            assert_eq!(dialect.permission_warning(&option), expected);
        }
    }

    #[test]
    fn antigravity_selectors_use_the_ids_the_session_supplies() {
        let session: NewSessionResponse = serde_json::from_value(json!({
            "sessionId": "session",
            "configOptions": [
                {"id":"model", "category":"model", "name":"Model", "type":"select", "currentValue":"example",
                 "options":[{"value":"example", "name":"Example"}]},
                {"id":"thought_level", "category":"thought_level", "name":"Thinking", "type":"select", "currentValue":"high",
                 "options":[{"value":"low", "name":"Low"}, {"value":"medium", "name":"Medium"},
                            {"value":"high", "name":"High"}, {"value":"xhigh", "name":"Extra high"}]},
                {"id":"mode", "category":"mode", "name":"Mode", "type":"select", "currentValue":"default",
                 "options":[{"value":"default", "name":"Default"}, {"value":"plan", "name":"Plan"}]}
            ]
        })).unwrap();
        let options = session.config_options.unwrap();
        let dialect = AntigravityDialect::default();
        assert_eq!(
            dialect.mode_pairs().iter().map(|(mode, _)| *mode).collect::<Vec<_>>(),
            HARNESS_SPEC.known_modes
        );
        let (catalog, _) = extract_model_catalog(&options, &dialect).unwrap();
        assert_eq!(catalog.default_model.as_deref(), Some("example"));
        let (effort, id) = extract_effort(&options).unwrap();
        assert_eq!(id, "thought_level");
        assert_eq!(effort.current, "high");
        assert!(effort.offers("xhigh"));
        let modes = extract_modes(&options, &dialect).unwrap();
        assert_eq!(modes.current.as_deref(), Some("ask-first"));
        assert_eq!(modes.modes, ["ask-first", "plan"]);
        assert_eq!(dialect.harness_mode("full-access"), Some("accept-edits"));
        assert_eq!(dialect.lever_mode("accept-edits"), Some("accept-edits"));
    }

    #[test]
    fn antigravity_watches_the_session_folder_used_for_launch_unless_paths_are_explicit() {
        let mut instance = builtin_instance();
        let watched = |instance: &HarnessInstanceConfig| {
            let config = crate::settings::to_harness_config(instance);
            let paths = discoverer(&config, None, Vec::new()).unwrap().watch_specs();
            assert_eq!(paths.len(), 1);
            assert!(paths[0].filenames.is_empty());
            paths[0].dir.clone()
        };
        let home = crowbar_protocol::lever::expand_tilde("~");
        let conversations = "antigravity-cli/conversations";
        assert_eq!(watched(&instance), home.join(".gemini").join(conversations));
        instance.env.insert("HOME".into(), "/home/person".into());
        assert_eq!(
            watched(&instance),
            Path::new("/home/person/.gemini").join(conversations)
        );
        instance.config_dir = Some("~/work profile".into());
        assert_eq!(watched(&instance), home.join("work profile").join(conversations));
        instance.watch_paths = vec!["~/custom watch".into()];
        assert_eq!(watched(&instance), home.join("custom watch"));
    }

    #[test]
    fn antigravity_discovery_and_launch_identify_the_same_session_folder() {
        let home = crowbar_protocol::lever::expand_tilde("~");
        let mut instance = builtin_instance();
        for folder in [None, Some("~/work profile"), Some("/tmp/work profile")] {
            instance.config_dir = folder.map(str::to_string);
            let config = crate::settings::to_harness_config(&instance);
            let mut dialect = AntigravityDialect::default();
            dialect.bind_session_store(&config, &home);
            let key = continuation_key(&instance, &home);
            assert_eq!(dialect.session_store_key(), Some(key.as_str()), "{folder:?}");
        }
    }

    #[test]
    fn antigravity_continuation_requires_the_same_instance_and_folder() {
        let mut instance = builtin_instance();
        let home = Path::new("/home/person");
        let key = continuation_key(&instance, home);
        instance.config_dir = Some("~/.gemini".into());
        assert_eq!(continuation_key(&instance, home), key);
        instance.config_dir = Some("~/work".into());
        let work = continuation_key(&instance, home);
        assert_ne!(work, key);
        instance.id = "other".into();
        assert_ne!(continuation_key(&instance, home), work);
    }
}
