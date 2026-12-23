use crate::acp::LeverCall;
use crate::actions::ActionPermission;
use crate::harness::HarnessLaunchOptions;
use crate::mcp;
use crowbar_protocol::lever::TOOL_PREFIX;
use serde_json::Value;
use sha2::{Digest, Sha256};

pub(super) struct LeverServer {
    name: String,
    actions: Vec<ActionPermission>,
}

impl LeverServer {
    pub(super) fn for_thread(options: &HarnessLaunchOptions) -> Option<Self> {
        let thread = options.thread_id.as_deref().filter(|id| !id.is_empty())?;
        let server = options.mcp_server.as_ref()?;
        let digest = format!("{:x}", Sha256::digest(thread));
        Some(Self {
            name: format!("{TOOL_PREFIX}{}", &digest[..12]),
            actions: server.action_permissions.clone(),
        })
    }

    pub(super) fn name(&self) -> &str {
        &self.name
    }

    pub(super) fn call<'a>(&self, update: &'a Value) -> Option<LeverCall<'a>> {
        let input = &update["rawInput"];
        if update["name"] != "call_mcp_tool" || update["kind"] != "execute" || input["ServerName"] != self.name.as_str()
        {
            return None;
        }
        let tool = input["ToolName"].as_str()?;
        (mcp::is_builtin_tool(tool) || self.actions.iter().any(|action| action.tool_name == tool)).then(|| LeverCall {
            tool,
            arguments: &input["Arguments"],
            guarded: mcp::needs_no_second_ask(tool, &self.actions),
        })
    }
}

#[cfg(test)]
mod tests;
