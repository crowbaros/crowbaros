use super::{Model, Value, json};
use crate::harness::{ReviewSession, review_failure};
use crate::mcp::{self, McpServerSpec};
use serde::Deserialize;
use std::collections::BTreeSet;
use std::time::{Duration, Instant};

/// Longer than Codex gives a tool server to start.
pub(super) const BRIDGE_START_TIMEOUT: Duration = Duration::from_secs(60);

/// Features a session must confirm are off. A version that no longer lists
/// one of them may have made it permanent.
const OFF: &[&str] = &[
    "multi_agent",
    "multi_agent_v2",
    "hooks",
    "apps",
    "plugins",
    "remote_plugin",
    "skill_mcp_dependency_install",
    "goals",
    "memories",
    "computer_use",
    "image_generation",
    "shell_snapshot",
];

/// Features the minimum version has on that a read-only session may keep.
/// Lever turns off every other one, so a new feature never reaches a
/// reviewer unchecked.
const KEPT: &[&str] = &[
    "api_key_cyber_access_programs",
    "api_key_model_discovery",
    "auth_elicitation",
    "bedrock_setup_wizard",
    "browser_annotation_api",
    "browser_use",
    "browser_use_external",
    "browser_use_full_cdp_access",
    "cli_daybreak",
    "code_mode_host",
    "code_mode_host_output_truncation",
    "code_mode_interrupt",
    "command_sessions_world_state",
    "compaction_image_budget",
    "concurrent_reasoning_summaries",
    "content_item_kinds",
    "daemon_auto_start",
    "daemon_updates",
    "defer_async_user_messaging",
    "defer_goal_tools",
    "deferred_tool_world_state",
    "enable_request_compression",
    "fast_mode",
    "gateway_setup_wizard",
    "gcp_setup_wizard",
    "guardian_approval",
    "guardian_include_additional_context",
    "guardian_reuse_parent_compaction",
    "hide_model_catalog_in_context",
    "in_app_browser",
    "in_app_chat",
    "in_app_dictation",
    "in_app_local_automation",
    "in_app_updates",
    "in_app_voice",
    "incremental_tools",
    "incremental_tools_legacy",
    "incremental_tools_legacy_gcp",
    "instant_interrupt",
    "mcp_connection_sharing",
    "mcp_lazy_stdio_startup",
    "mcp_oauth_refresh_coordination",
    "mcp_shared_repl_cwd",
    "mentions_v2",
    "model_catalog_in_context",
    "model_catalog_lookup",
    "omit_skill_descriptions",
    "pets",
    "pets_creation",
    "plugin_sharing",
    "prediction_preserve_parent_tools",
    "reasoning_effort_override",
    "retain_client_tool_outputs",
    "shell_tool",
    "sleep_tool",
    "system_proxy_fallback",
    "tool_call_mcp_elicitation",
    "tool_suggest",
    "tui_workspace",
    "ultrafast_mode",
    "unbounded_connection_retries",
    "unified_exec",
    "unified_exec_tty",
    "unified_image_budget",
    "untrusted_as_tool_output",
    "view_image",
    "workspace_dependencies",
    "write_stdin_approval",
];

/// Turns features off before the session opens, since plugins load when
/// Codex starts. Codex exits when these name a feature it does not know,
/// and a session that cannot confirm one of them is refused anyway.
pub(super) fn restrict(args: &mut Vec<String>) {
    args.extend([
        "-c".into(),
        "agents.enabled=false".into(),
        "-c".into(),
        "web_search=\"disabled\"".into(),
    ]);
    for name in OFF {
        args.extend(["-c".into(), format!("features.{name}=false")]);
    }
}

#[derive(Deserialize)]
struct Feature {
    name: String,
    stage: String,
    enabled: bool,
}

impl Feature {
    fn list(result: &Value) -> Result<Vec<Self>, String> {
        if !result.get("nextCursor").is_some_and(Value::is_null) {
            return Err(review_failure::VERSION.into());
        }
        Vec::deserialize(&result["data"]).map_err(|_| review_failure::VERSION.into())
    }

    fn unwanted(&self) -> bool {
        self.stage != "removed" && !KEPT.contains(&self.name.as_str())
    }
}

/// Whether the session gives a full list of features without `name` on.
pub(super) fn feature_missing(result: &Value, name: &str) -> bool {
    Feature::list(result).is_ok_and(|features| !features.iter().any(|f| f.name == name && f.enabled))
}

fn named(reason: &str, name: &str) -> String {
    let name: String = name
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
        .take(64)
        .collect();
    format!("{reason} Feature: {name}.")
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Tools {
    Verified,
    /// The bridge's connection in this session is not up yet.
    Starting,
}

/// What Codex has said about the bridge of the session being opened.
#[derive(Default)]
pub(super) struct BridgeStart {
    settled: BTreeSet<String>,
    asked_again: u8,
    opened: Option<(Box<Value>, Instant)>,
}

impl BridgeStart {
    /// Holds an opened session until its bridge settles. When it already
    /// has, gives the session back to ask about its tools again, three
    /// times at most.
    pub(super) fn hold(&mut self, opened: Box<Value>, failure: &str) -> Result<Option<Box<Value>>, String> {
        if !opened["thread"]["id"]
            .as_str()
            .is_some_and(|id| self.settled.contains(id))
        {
            self.opened = Some((opened, Instant::now() + BRIDGE_START_TIMEOUT));
            return Ok(None);
        }
        if self.asked_again == 3 {
            return Err(failure.into());
        }
        self.asked_again += 1;
        Ok(Some(opened))
    }

    /// Notes that `thread`'s bridge has settled, and gives back its session
    /// if that is the one held.
    pub(super) fn settle(&mut self, thread: &str) -> Option<Box<Value>> {
        self.settled.insert(thread.into());
        self.opened
            .take_if(|(opened, _)| opened["thread"]["id"] == thread)
            .map(|(opened, _)| opened)
    }

    pub(super) fn timeout(&self) -> Option<Duration> {
        let (_, deadline) = self.opened.as_ref()?;
        Some(deadline.saturating_duration_since(Instant::now()))
    }

    pub(super) fn timed_out(&self) -> bool {
        self.timeout().is_some_and(|left| left.is_zero())
    }

    #[cfg(test)]
    pub(super) fn expire(&mut self) {
        if let Some((_, deadline)) = &mut self.opened {
            *deadline = Instant::now();
        }
    }
}

pub(super) struct Review {
    session: ReviewSession,
    servers: BTreeSet<String>,
    features: BTreeSet<String>,
    desktop: bool,
}

impl Review {
    pub(super) fn new(session: ReviewSession) -> Self {
        Self {
            session,
            servers: BTreeSet::new(),
            features: OFF.iter().map(ToString::to_string).collect(),
            desktop: false,
        }
    }

    pub(super) fn desktop(session: ReviewSession) -> Self {
        Self {
            desktop: true,
            ..Self::new(session)
        }
    }

    fn bridged(&self) -> bool {
        self.desktop || self.session.collaborate
    }

    fn verified_tools(&self, tools: &Value) -> bool {
        if self.desktop {
            return mcp::desktop::verified_tools(tools);
        }
        tools.as_object().is_some_and(|tools| {
            tools.len() == mcp::DISCUSSION_TOOLS.len()
                && mcp::DISCUSSION_TOOLS
                    .iter()
                    .all(|&name| tools.get(name).is_some_and(|tool| tool["name"] == name))
        })
    }

    fn verify_servers(&self, servers: &[McpServerSpec]) -> Result<(), String> {
        if !self.desktop {
            return if self.session.accepts_servers(servers) {
                Ok(())
            } else {
                Err("The tool servers do not match this read-only assignment.".into())
            };
        }
        let [server] = servers else {
            return Err("A desktop task needs its own Crowbar bridge.".into());
        };
        if server.name != mcp::MCP_SERVER_NAME
            || server.args != ["mcp-bridge"]
            || !server.action_permissions.is_empty()
            || server.env.len() != 3
            || ![mcp::ENV_MCP_AUTH, mcp::ENV_MCP_SESSION, mcp::ENV_MCP_SOCKET]
                .iter()
                .all(|key| server.env.iter().any(|(name, value)| name == key && !value.is_empty()))
        {
            return Err("The desktop task’s Crowbar bridge is unavailable.".into());
        }
        Ok(())
    }

    pub(super) fn check_models(&self, models: &[Model]) -> Result<(), String> {
        if !models.iter().any(|m| {
            !m.hidden
                && m.id == self.session.model
                && m.supported_reasoning_efforts
                    .iter()
                    .any(|level| level.reasoning_effort == self.session.effort)
        }) {
            return Err(review_failure::MODEL.into());
        }
        Ok(())
    }

    pub(super) fn configure(&mut self, config: &Value) -> Result<(), String> {
        if config["agents"]["enabled"] != false || config["web_search"] != "disabled" {
            return Err(review_failure::TOOLS.into());
        }
        for setting in ["notify", "hooks", "profile"] {
            if !config[setting].is_null() {
                return Err(format!(
                    "Use a Codex instance without {setting} for a read-only session."
                ));
            }
        }
        if !config["plugins"]
            .as_object()
            .is_some_and(|p| p.values().all(|v| v["enabled"] == false))
        {
            return Err("Codex must confirm that all plugins are disabled for a read-only session.".into());
        }
        let servers = config["mcp_servers"]
            .as_object()
            .ok_or("Codex did not report its tool servers.")?;
        if self.session.collaborate && servers.contains_key(mcp::MCP_SERVER_NAME) {
            return Err(review_failure::DISCUSSION.into());
        }
        self.servers = servers.keys().cloned().collect();
        if self.desktop && self.servers.contains(mcp::MCP_SERVER_NAME) {
            return Err(review_failure::DESKTOP.into());
        }
        Ok(())
    }

    pub(super) fn turn_off(&mut self, features: &Value) -> Result<(), String> {
        let features = Feature::list(features)?;
        self.features.extend(
            features
                .into_iter()
                .filter(Feature::unwanted)
                .map(|feature| feature.name),
        );
        Ok(())
    }

    pub(super) fn check_features(&self, session: &Value) -> Result<(), String> {
        let features = Feature::list(session)?;
        for name in OFF {
            match features.iter().find(|feature| feature.name == *name) {
                None => return Err(named(review_failure::VERSION, name)),
                Some(feature) if feature.enabled => return Err(named(review_failure::FEATURES, name)),
                Some(_) => {}
            }
        }
        match features.iter().find(|feature| feature.enabled && feature.unwanted()) {
            Some(feature) => Err(named(review_failure::FEATURES, &feature.name)),
            None => Ok(()),
        }
    }

    pub(super) fn apply(&self, params: &mut Value, fresh: bool, servers: &[McpServerSpec]) -> Result<(), String> {
        self.verify_servers(servers)?;
        let mut config = json!({"agents.enabled":false,"web_search":"disabled","mcp_servers":{},
            "model_reasoning_effort":self.session.effort});
        for name in &self.features {
            config[format!("features.{name}")] = json!(false);
        }
        for name in &self.servers {
            config["mcp_servers"][name] = json!({"enabled":false});
        }
        for server in servers {
            let mut bridge = super::events::server_config(server);
            bridge["default_tools_approval_mode"] = json!("approve");
            if self.session.collaborate {
                bridge["enabled_tools"] = json!(mcp::DISCUSSION_TOOLS);
            }
            config["mcp_servers"][&server.name] = bridge;
        }
        params["model"] = json!(self.session.model);
        params["config"] = config;
        if fresh {
            params["allowProviderModelFallback"] = json!(false);
        }
        Ok(())
    }

    pub(super) fn verify(&self, result: &Value) -> Result<(), String> {
        if result["model"] != self.session.model
            || result["reasoningEffort"] != self.session.effort
            || result["cwd"] != self.session.cwd
            || !result["thread"]["parentThreadId"].is_null()
            || !result["thread"]["source"]["subAgent"].is_null()
            || result["sandbox"]["networkAccess"] != false
            || !result.get("activePermissionProfile").is_some_and(Value::is_null)
        {
            return Err("Codex did not confirm the requested read-only session.".into());
        }
        Ok(())
    }

    pub(super) fn tools_failure(&self) -> &'static str {
        if self.desktop {
            review_failure::DESKTOP
        } else if self.session.collaborate {
            review_failure::DISCUSSION
        } else {
            review_failure::SERVERS
        }
    }

    pub(super) fn check_tools(&self, result: &Value) -> Result<Tools, String> {
        let error = self.tools_failure();
        let rows = result["data"].as_array().ok_or(error)?;
        let mut expected = self.servers.clone();
        if self.bridged() {
            expected.insert(mcp::MCP_SERVER_NAME.into());
        }
        let mut tools = Tools::Verified;
        if !result.get("nextCursor").is_some_and(Value::is_null)
            || rows.iter().any(|row| {
                let permitted = if self.bridged() && row["name"] == mcp::MCP_SERVER_NAME {
                    if row["runtimeStatus"] == "starting" {
                        tools = Tools::Starting;
                    }
                    tools == Tools::Starting
                        || row["runtimeStatus"] == "connected" && self.verified_tools(&row["tools"])
                } else {
                    row["runtimeStatus"] == "disabled" && row["tools"] == json!({})
                };
                !row["name"].as_str().is_some_and(|name| expected.remove(name))
                    || !permitted
                    || row["resources"] != json!([])
                    || row["resourceTemplates"] != json!([])
            })
            || !expected.is_empty()
        {
            return Err(error.into());
        }
        Ok(tools)
    }

    pub(super) fn matches(&self, model: Option<&str>, effort: Option<&str>) -> bool {
        model == Some(self.session.model.as_str()) && effort == Some(self.session.effort.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn session() -> ReviewSession {
        ReviewSession {
            cwd: "/project".into(),
            model: "sample".into(),
            effort: "medium".into(),
            tools: None,
            collaborate: false,
        }
    }

    #[test]
    fn only_a_desktop_session_can_be_given_one_session_bound_bridge() {
        let review = Review::new(session());
        let desktop = Review::desktop(session());
        let bridge = McpServerSpec::crowbar("/lever".into(), Path::new("/socket"), "auth", "session");
        assert!(review.verify_servers(&[]).is_ok());
        assert!(review.verify_servers(std::slice::from_ref(&bridge)).is_err());
        assert!(desktop.verify_servers(&[]).is_err());
        assert!(desktop.verify_servers(std::slice::from_ref(&bridge)).is_ok());
        assert!(desktop.verify_servers(&[bridge.clone(), bridge.clone()]).is_err());
        for index in 0..bridge.env.len() {
            let mut missing = bridge.clone();
            missing.env[index].1.clear();
            assert!(desktop.verify_servers(&[missing]).is_err());
        }
        let mut other = bridge.clone();
        other.name = "another".into();
        assert!(desktop.verify_servers(&[other]).is_err());
        let mut other = bridge;
        other.args.push("other".into());
        assert!(desktop.verify_servers(&[other]).is_err());
    }

    #[test]
    fn the_desktop_bridge_shares_one_server_table_and_leaves_asking_to_lever() {
        let mut desktop = Review::desktop(session());
        desktop.servers.insert("example".into());
        let bridge = McpServerSpec::crowbar("/lever".into(), Path::new("/socket"), "auth", "session");
        let mut params = json!({});
        desktop.apply(&mut params, true, &[bridge]).unwrap();
        let config = params["config"].as_object().unwrap();
        assert!(!config.keys().any(|key| key.starts_with("mcp_servers.")));
        assert_eq!(config["mcp_servers"]["example"], json!({"enabled":false}));
        let bridge = &config["mcp_servers"][mcp::MCP_SERVER_NAME];
        assert_eq!(bridge["enabled"], true);
        assert_eq!(bridge["default_tools_approval_mode"], "approve");
        assert!(desktop.apply(&mut json!({}), true, &[]).is_err());
    }

    #[test]
    fn an_opened_session_waits_for_its_bridge_and_asks_again_a_few_times() {
        let opened = || Box::new(json!({"thread":{"id":"one"}}));
        let mut start = BridgeStart::default();
        assert_eq!(start.settle("one"), None);
        for _ in 0..3 {
            assert_eq!(start.hold(opened(), "late"), Ok(Some(opened())));
        }
        assert_eq!(start.hold(opened(), "late"), Err("late".into()));
        let mut start = BridgeStart::default();
        assert_eq!(start.settle("two"), None);
        assert_eq!(start.hold(opened(), "late"), Ok(None));
        assert_eq!(start.settle("two"), None);
        assert_eq!(start.settle("one"), Some(opened()));
        assert_eq!(start.settle("one"), None);
    }

    #[test]
    fn each_kind_of_child_accepts_only_its_own_tools() {
        let named = |names: Vec<String>| -> Value {
            names
                .into_iter()
                .map(|name| (name.clone(), json!({"name":name})))
                .collect::<serde_json::Map<_, _>>()
                .into()
        };
        let desktop_tools = mcp::desktop::definitions(json!({"name":mcp::desktop::start_tool()}));
        let sets = [
            named(vec![]),
            named(mcp::DISCUSSION_TOOLS.iter().map(ToString::to_string).collect()),
            named(
                desktop_tools
                    .iter()
                    .map(|tool| tool["name"].as_str().unwrap().to_owned())
                    .collect(),
            ),
        ];
        let children = [
            Review::new(session()),
            Review::new(ReviewSession {
                collaborate: true,
                ..session()
            }),
            Review::desktop(session()),
        ];
        for (kind, child) in children.iter().enumerate() {
            for (set, tools) in sets.iter().enumerate() {
                let status = json!({"nextCursor":null,"data":[{"name":mcp::MCP_SERVER_NAME,
                    "runtimeStatus":"connected","tools":tools,"resources":[],"resourceTemplates":[]}]});
                assert_eq!(
                    child.check_tools(&status) == Ok(Tools::Verified),
                    kind != 0 && kind == set,
                    "{kind} {set}"
                );
            }
        }
    }

    fn listed(rows: &[(&str, &str, bool)]) -> Value {
        let data: Vec<_> = rows
            .iter()
            .map(|(name, stage, enabled)| json!({"name":name,"stage":stage,"enabled":enabled,"defaultEnabled":true}))
            .collect();
        json!({"data":data,"nextCursor":null})
    }

    #[test]
    fn a_session_keeps_only_the_features_lever_knows_and_must_confirm_the_rest_are_off() {
        let before: Vec<_> = OFF
            .iter()
            .chain(KEPT)
            .map(|name| (*name, "stable", true))
            .chain([("new_tool", "stable", true), ("kept_on", "removed", true)])
            .collect();
        let after: Vec<_> = before
            .iter()
            .map(|&(name, stage, _)| (name, stage, KEPT.contains(&name) || stage == "removed"))
            .collect();
        let mut review = Review::new(session());
        review.turn_off(&listed(&before)).unwrap();
        let mut params = json!({});
        review.apply(&mut params, true, &[]).unwrap();
        for (name, stage, _) in &before {
            let turned_off = params["config"].get(format!("features.{name}")) == Some(&json!(false));
            assert_eq!(turned_off, !KEPT.contains(name) && *stage != "removed", "{name}");
        }
        assert_eq!(review.check_features(&listed(&after)), Ok(()));
        for (index, (name, stage, enabled)) in after.iter().enumerate() {
            let mut on = after.clone();
            on[index].2 = true;
            let mut gone = after.clone();
            gone.remove(index);
            let required = OFF.contains(name);
            assert_eq!(review.check_features(&listed(&on)).is_ok(), *enabled, "{name} on");
            assert_eq!(review.check_features(&listed(&gone)).is_ok(), !required, "{name} gone");
            if required {
                on[index].1 = "removed";
                assert!(review.check_features(&listed(&on)).is_err(), "{name} {stage} for good");
                assert!(review.check_features(&listed(&gone)).unwrap_err().contains(name));
            }
        }
        let mut paged = listed(&after);
        paged["nextCursor"] = json!("next");
        for unknown in [
            paged,
            json!({}),
            json!({"data":[],"nextCursor":null}),
            json!({"data":[{"name":"hooks"}],"nextCursor":null}),
        ] {
            assert!(review.check_features(&unknown).is_err(), "{unknown}");
        }
    }

    #[test]
    fn codex_starts_with_everything_a_reviewer_must_not_have_off() {
        let mut args = Vec::new();
        restrict(&mut args);
        for name in OFF {
            assert!(args.contains(&format!("features.{name}=false")), "{name} {args:?}");
        }
        assert_eq!(args.len(), 2 * (OFF.len() + 2));
    }

    #[test]
    fn a_collaborator_refuses_a_config_that_already_names_the_message_server() {
        let config = json!({"agents":{"enabled":false},"web_search":"disabled","plugins":{},
            "mcp_servers":{"example":{"enabled":true}}});
        for collaborate in [false, true] {
            let mut review = Review::new(ReviewSession {
                collaborate,
                ..session()
            });
            assert_eq!(review.configure(&config), Ok(()));
            let mut taken = config.clone();
            taken["mcp_servers"][mcp::MCP_SERVER_NAME] = json!({"enabled":true});
            let expected = if collaborate {
                Err(review_failure::DISCUSSION.to_owned())
            } else {
                Ok(())
            };
            assert_eq!(review.configure(&taken), expected);
        }
    }

    #[test]
    fn desktop_needs_the_entire_verified_tool_set_and_no_other_service_or_resources() {
        let mut review = Review::new(session());
        let mut desktop = Review::desktop(session());
        let mut config = json!({"agents":{"enabled":false},"web_search":"disabled","plugins":{},
            "mcp_servers":{"example":{"enabled":true}}});
        review.configure(&config).unwrap();
        desktop.configure(&config).unwrap();
        let mut status = json!({"nextCursor":null,"data":[{
            "name":"example","runtimeStatus":"disabled","tools":{},"resources":[],"resourceTemplates":[]
        }]});
        assert_eq!(review.check_tools(&status), Ok(Tools::Verified));
        assert!(desktop.check_tools(&status).is_err());
        let mut tools = json!({});
        for tool in mcp::desktop::definitions(json!({"name":mcp::desktop::start_tool()})) {
            let name = tool["name"].as_str().unwrap().to_owned();
            tools[name] = tool;
        }
        status["data"]
            .as_array_mut()
            .unwrap()
            .push(json!({"name":mcp::MCP_SERVER_NAME,"runtimeStatus":"connected",
            "tools":tools,"resources":[],"resourceTemplates":[]}));
        assert_eq!(desktop.check_tools(&status), Ok(Tools::Verified));
        assert!(review.check_tools(&status).is_err());
        for (path, bad) in [
            ("/nextCursor", json!("next")),
            ("/data/0/runtimeStatus", json!("connected")),
            ("/data/1/runtimeStatus", json!("disabled")),
            ("/data/1/runtimeStatus", json!("failed")),
            ("/data/1/runtimeStatus", json!("cancelled")),
            ("/data/1/runtimeStatus", json!("ready")),
            ("/data/1/resources", json!([{}])),
            ("/data/1/resourceTemplates", json!([{}])),
            ("/data/1/tools", json!({})),
            ("/data/1/name", json!("example")),
        ] {
            let mut changed = status.clone();
            *changed.pointer_mut(path).unwrap() = bad;
            assert!(desktop.check_tools(&changed).is_err(), "{path}");
        }
        for tools in [json!({}), status["data"][1]["tools"].clone()] {
            let mut starting = status.clone();
            starting["data"][1]["runtimeStatus"] = json!("starting");
            starting["data"][1]["tools"] = tools;
            assert_eq!(desktop.check_tools(&starting), Ok(Tools::Starting));
            starting["data"][0]["runtimeStatus"] = json!("connected");
            assert!(desktop.check_tools(&starting).is_err());
        }
        config["mcp_servers"][mcp::MCP_SERVER_NAME] = json!({"enabled":true});
        assert!(desktop.configure(&config).is_err());
    }
}
