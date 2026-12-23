use super::OpenCodeAcpDialect;
use crate::acp::{AcpHarness, AcpReview};
use crate::harness::{Harness, HarnessConfig, HarnessLaunchOptions, HarnessSpawnError, ReviewSession};
use crate::sys;
use serde_json::{Value, json};
use std::os::fd::AsFd;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

pub(crate) const VERSION: &str = "2.4.5";
const AGENT: &str = "crowbar-review";
const INSTRUCTIONS: &str = "instructions.md";
const DESCRIPTION: &str = "Read-only review";

pub(crate) fn supported_launch(program: &str, args: &[String], free: bool) -> bool {
    free && !program.trim().is_empty() && args == ["acp"] && (!program.contains('/') || program.starts_with('/'))
}

pub(crate) fn free_model(model: &str) -> bool {
    model
        .strip_prefix("opencode/")
        .and_then(|id| id.strip_suffix("-free"))
        .is_some_and(|id| {
            !id.is_empty()
                && id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_'))
        })
}

fn permissions(collaborate: bool) -> serde_json::Map<String, Value> {
    let mut permissions = serde_json::Map::from_iter([("*".into(), json!("deny")), ("read".into(), json!("allow"))]);
    if collaborate {
        for tool in crate::mcp::DISCUSSION_TOOLS {
            permissions.insert(crowbar_protocol::lever::prefixed_tool_name(tool), json!("allow"));
        }
    }
    permissions
}

fn settings(collaborate: bool, instructions: &Path) -> Value {
    let permission = permissions(collaborate);
    json!({
        "permission":permission,
        "agent":{(AGENT):{"mode":"primary","description":DESCRIPTION,"permission":permission}},
        "instructions":[instructions], "default_agent":AGENT, "enabled_providers":["opencode"], "share":"disabled","autoupdate":false,"snapshot":false
    })
}

struct Review {
    config: HarnessConfig,
    home: PathBuf,
    target: ReviewSession,
}

impl Review {
    fn command(&self) -> Command {
        let mut cmd = self.config.command(&[], &[], &[]);
        cmd.current_dir(&self.target.cwd)
            .env_clear()
            .env("HOME", &self.home)
            .env("PATH", "/usr/bin:/bin")
            .env("LANG", "C.UTF-8")
            .env("OPENCODE_DISABLE_AUTOUPDATE", "1")
            .env("OPENCODE_DISABLE_CLAUDE_CODE", "1")
            .env("OPENCODE_DISABLE_PROJECT_CONFIG", "1")
            .env(
                "OPENCODE_CONFIG_CONTENT",
                settings(self.target.collaborate, &self.home.join(INSTRUCTIONS)).to_string(),
            );
        cmd
    }

    fn api(&self, args: &[&str], cancel: &UnixStream) -> Option<Value> {
        let mut cmd = self.command();
        cmd.args(["api", "--standalone"]).args(args);
        let output = sys::bounded_output_until(cmd, Duration::from_secs(8), 256 * 1024, Some(cancel.as_fd())).ok()?;
        if !output.success {
            return None;
        }
        serde_json::from_slice(&output.stdout).ok()
    }

    fn prepare(&self, existing: Option<String>, cancel: &UnixStream) -> Option<String> {
        let rules: Vec<_> = permissions(self.target.collaborate)
            .into_iter()
            .map(|(action, effect)| json!({"action":action,"resource":"*","effect":effect}))
            .collect();
        let expected = json!([
            {"type":"directory","path":self.home.join(".config/opencode")},
            {"type":"document","info":{
                "instructions":[self.home.join(INSTRUCTIONS)],
                "default_agent":AGENT,"update":"disable","share":"disabled","permissions":rules,
                "policies":[
                    {"action":"provider.use","resource":"*","effect":"deny"},
                    {"action":"provider.use","resource":"opencode","effect":"allow"}
                ],
                "agents":{(AGENT):{"description":DESCRIPTION,"mode":"primary","permissions":rules}},
                "snapshots":false
            }}
        ]);
        let location = json!({"directory": self.target.cwd});
        if self.api(&["GET", "/api/config"], cancel)? != expected
            || self.api(&["GET", "/api/mcp"], cancel)? != json!({"location":location,"data":[]})
        {
            return None;
        }
        let model = json!({
            "providerID": "opencode",
            "id": self.target.model.strip_prefix("opencode/")?,
            "variant": self.target.effort
        });
        let reply = if let Some(id) = &existing {
            self.api(&["session.get", "--param", &format!("sessionID={id}")], cancel)?
        } else {
            let body = json!({"title":"Review","agent":AGENT,"model":model,"permissions":rules});
            self.api(&["session.create", "-d", &body.to_string()], cancel)?
        };
        let session = &reply["data"];
        let id = session["id"].as_str()?;
        if !id.strip_prefix("ses_").is_some_and(|rest| !rest.is_empty())
            || existing.as_deref().is_some_and(|s| s != id)
            || session["location"] != location
            || session["agent"] != AGENT
            || session["model"] != model
            || session["permissions"] != json!(rules)
            || ["parentID", "fork", "revert", "metadata"]
                .iter()
                .any(|key| !session[key].is_null())
        {
            return None;
        }
        Some(id.to_owned())
    }
}

pub(super) fn spawn(
    config: &HarnessConfig,
    options: HarnessLaunchOptions,
    target: ReviewSession,
) -> Result<Box<dyn Harness>, HarnessSpawnError> {
    let refused = || HarnessSpawnError::Harness("OpenCode cannot verify this read-only session.".into());
    let thread = options.thread_id.ok_or_else(refused)?;

    if options.session_continuation_key.is_none()
        || !supported_launch(&config.program, &config.args, options.free_hosted_models)
        || !free_model(&target.model)
        || options.mcp_server.is_some()
    {
        return Err(refused());
    }
    let program = crate::harness::resolve_executable(&config.program, &config.env)
        .filter(|path| path.is_absolute())
        .and_then(|path| path.into_os_string().into_string().ok())
        .ok_or_else(refused)?;
    let home = options
        .review_home
        .filter(|path| path.is_absolute() && path.ends_with(&thread))
        .ok_or_else(refused)?;
    let config_dir = home.join(".config/opencode");
    crowbar_fs::refuse_symlink_ancestors(&config_dir)
        .and_then(|()| crowbar_fs::ensure_dir(&config_dir, 0o700))
        .map_err(|_| refused())?;
    if config_dir.read_dir().map_err(|_| refused())?.next().is_some() {
        return Err(refused());
    }
    let review = Review {
        config: HarnessConfig {
            program,
            env: Vec::new(),
            ..config.clone()
        },
        home: home.clone(),
        target: target.clone(),
    };
    let mut cmd = review.command();
    cmd.arg("acp");
    let check = AcpReview::new(
        thread,
        target,
        "OpenCode",
        VERSION,
        AGENT,
        Box::new(move |existing, cancel| review.prepare(existing, cancel)),
    );
    Ok(Box::new(AcpHarness::start(
        config,
        cmd,
        options.cgroup_dir.as_deref(),
        Box::new(OpenCodeAcpDialect::instructed_from(home.join(INSTRUCTIONS))),
        home,
        Some(check),
        false,
    )?))
}
