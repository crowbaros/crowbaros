use super::{Model, Value, json};
use crate::harness::{ReviewSession, review_failure};
use crate::mcp::{self, McpServerSpec};
use std::collections::BTreeSet;

const DISABLED: &[&str] = &[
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
    "js_repl",
    "image_generation",
    "shell_snapshot",
    "remote_control",
];

pub(super) fn restrict(args: &mut Vec<String>) {
    args.extend([
        "-c".into(),
        "agents.enabled=false".into(),
        "-c".into(),
        "web_search=\"disabled\"".into(),
    ]);
    for flag in DISABLED {
        args.extend(["-c".into(), format!("features.{flag}=false")]);
    }
}

pub(super) struct Review {
    session: ReviewSession,
    servers: BTreeSet<String>,
}

impl Review {
    pub(super) fn new(session: ReviewSession) -> Self {
        Self {
            session,
            servers: BTreeSet::new(),
        }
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
        if config["agents"]["enabled"] != false
            || config["web_search"] != "disabled"
            || DISABLED.iter().any(|flag| config["features"][*flag] != false)
        {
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
        Ok(())
    }

    pub(super) fn apply(&self, params: &mut Value, fresh: bool, servers: &[McpServerSpec]) -> Result<(), String> {
        if !self.session.accepts_servers(servers) {
            return Err("The tool servers do not match this read-only assignment.".into());
        }
        let mut config = json!({"agents.enabled":false,"web_search":"disabled","mcp_servers":{},
            "model_reasoning_effort":self.session.effort});
        for flag in DISABLED {
            config[format!("features.{flag}")] = json!(false);
        }
        for name in &self.servers {
            config["mcp_servers"][name] = json!({"enabled":false});
        }
        if let [server] = servers {
            let mut bridge = super::events::server_config(server);
            bridge["enabled_tools"] = json!(mcp::DISCUSSION_TOOLS);
            bridge["default_tools_approval_mode"] = json!("approve");
            config["mcp_servers"][mcp::MCP_SERVER_NAME] = bridge;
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

    pub(super) fn check_tools(&self, result: &Value) -> Result<(), String> {
        let error = if self.session.collaborate {
            review_failure::DISCUSSION
        } else {
            review_failure::SERVERS
        };
        let rows = result["data"].as_array().ok_or(error)?;
        let mut expected = self.servers.clone();
        if self.session.collaborate {
            expected.insert(mcp::MCP_SERVER_NAME.into());
        }
        if !result.get("nextCursor").is_some_and(Value::is_null)
            || rows.iter().any(|row| {
                let permitted = if self.session.collaborate && row["name"] == mcp::MCP_SERVER_NAME {
                    row["runtimeStatus"] == "connected"
                        && row["tools"].as_object().is_some_and(|tools| {
                            tools.len() == mcp::DISCUSSION_TOOLS.len()
                                && mcp::DISCUSSION_TOOLS
                                    .iter()
                                    .all(|&name| tools.get(name).is_some_and(|tool| tool["name"] == name))
                        })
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
        Ok(())
    }

    pub(super) fn matches(&self, model: Option<&str>, effort: Option<&str>) -> bool {
        model == Some(self.session.model.as_str()) && effort == Some(self.session.effort.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_collaborator_refuses_a_config_that_already_names_the_message_server() {
        let mut config = json!({"agents":{"enabled":false},"web_search":"disabled","plugins":{},
            "features":{},"mcp_servers":{"example":{"enabled":true}}});
        for flag in DISABLED {
            config["features"][*flag] = json!(false);
        }
        for collaborate in [false, true] {
            let mut review = Review::new(ReviewSession {
                collaborate,
                tools: None,
                cwd: "/project".into(),
                model: "sample".into(),
                effort: "medium".into(),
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
}
