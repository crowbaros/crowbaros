use crowbar_protocol::lever::{AccessMode, CONFIGURED_ACCESS, Review, WriteScope};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[derive(Clone, Debug, Default, Deserialize)]
struct Workspace {
    #[serde(default)]
    network_access: bool,
    #[serde(default)]
    exclude_slash_tmp: bool,
    #[serde(default)]
    exclude_tmpdir_env_var: bool,
    #[serde(default)]
    writable_roots: Vec<String>,
}

#[derive(Clone, Debug, Deserialize)]
struct Config {
    sandbox_mode: Option<String>,
    approval_policy: Option<String>,
    approvals_reviewer: Option<String>,
    sandbox_workspace_write: Option<Workspace>,
    projects: Option<BTreeMap<String, Project>>,
    default_permissions: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
struct Project {
    trust_level: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Requirements {
    allowed_sandbox_modes: Option<Vec<String>>,
    allowed_approval_policies: Option<Vec<String>>,
    allowed_approvals_reviewers: Option<Vec<String>>,
    allowed_permission_profiles: Option<Vec<String>>,
}

fn sandbox(mode: AccessMode) -> &'static str {
    match mode.writes {
        WriteScope::ReadOnly => "read-only",
        WriteScope::Workspace => "workspace-write",
        WriteScope::Unrestricted => "danger-full-access",
    }
}

fn approval(mode: AccessMode) -> &'static str {
    match mode.review {
        Review::Never => "never",
        Review::OnRequest => "on-request",
        Review::Untrusted => "untrusted",
    }
}

fn reviewer(mode: AccessMode) -> &'static str {
    if mode.automatic { "auto_review" } else { "user" }
}

impl Requirements {
    fn permits(&self, mode: AccessMode) -> bool {
        let allows = |list: &Option<Vec<String>>, value: &str| {
            list.as_ref().is_none_or(|items| items.iter().any(|v| v == value))
        };
        allows(&self.allowed_sandbox_modes, sandbox(mode))
            && allows(&self.allowed_approval_policies, approval(mode))
            && allows(&self.allowed_approvals_reviewers, reviewer(mode))
    }
}

#[derive(Clone, Debug)]
pub(super) struct Access {
    configured: AccessMode,
    selected: AccessMode,
    requirements: Requirements,
    config: Config,
}

impl Access {
    pub(super) fn read(result: &Value) -> Result<Self, String> {
        let config: Config = serde_json::from_value(result["config"].clone())
            .map_err(|_| "Codex has an unsupported access policy. Check it in Codex.")?;
        if config.default_permissions.is_some() {
            return Err("Codex uses a custom permissions profile. Continue in Codex.".into());
        }
        let writes = match config.sandbox_mode.as_deref() {
            Some("read-only") | None => WriteScope::ReadOnly,
            Some("workspace-write") => WriteScope::Workspace,
            Some("danger-full-access") => WriteScope::Unrestricted,
            _ => return Err("Codex uses a sandbox Lever cannot verify. Continue in Codex.".into()),
        };
        let review = match config.approval_policy.as_deref() {
            Some("never") => Review::Never,
            Some("untrusted") => Review::Untrusted,
            Some("on-request") | None => Review::OnRequest,
            _ => return Err("Codex uses a request policy Lever cannot verify. Continue in Codex.".into()),
        };
        let automatic = match config.approvals_reviewer.as_deref() {
            Some("user") | None => false,
            Some("auto_review" | "guardian_subagent") => true,
            _ => return Err("Codex uses a reviewer Lever cannot verify. Continue in Codex.".into()),
        };
        let workspace = config.sandbox_workspace_write.clone().unwrap_or_default();
        if !workspace.writable_roots.is_empty() {
            return Err("Codex allows writes in additional folders. Check these folders and continue in Codex.".into());
        }
        let configured = AccessMode {
            writes,
            review,
            automatic,
            network: writes == WriteScope::Unrestricted || writes == WriteScope::Workspace && workspace.network_access,
            exclude_tmp: writes == WriteScope::Workspace && workspace.exclude_slash_tmp,
            exclude_tmpdir: writes == WriteScope::Workspace && workspace.exclude_tmpdir_env_var,
        };
        Ok(Self {
            configured,
            selected: configured,
            requirements: Requirements::default(),
            config,
        })
    }

    pub(super) fn for_cwd(mut self, cwd: &str) -> Self {
        let trust = self
            .config
            .projects
            .as_ref()
            .and_then(|p| p.get(cwd))
            .and_then(|p| p.trust_level.as_deref());
        if matches!(trust, Some("trusted" | "untrusted")) {
            if self.config.sandbox_mode.is_none() {
                self.configured.writes = WriteScope::Workspace;
                if let Some(ws) = &self.config.sandbox_workspace_write {
                    self.configured.network = ws.network_access;
                    self.configured.exclude_tmp = ws.exclude_slash_tmp;
                    self.configured.exclude_tmpdir = ws.exclude_tmpdir_env_var;
                }
            }
            if trust == Some("untrusted") && self.config.approval_policy.is_none() {
                self.configured.review = Review::Untrusted;
            }
        }
        self.selected = self.configured;
        self
    }

    pub(super) fn limit(&mut self, result: &Value) -> Result<(), String> {
        if !result["requirements"].is_null() {
            self.requirements = serde_json::from_value(result["requirements"].clone())
                .map_err(|_| "Codex has access requirements Lever cannot verify.")?;
            if self.requirements.allowed_permission_profiles.is_some() {
                return Err("Codex requires a permission profile. Continue in Codex.".into());
            }
        }
        Ok(())
    }

    pub(super) fn modes(&self) -> Vec<String> {
        let mut modes = Vec::new();
        for id in [
            self.configured_id(),
            "read-only".into(),
            "workspace-write".into(),
            "unrestricted".into(),
        ] {
            if !modes.contains(&id) && AccessMode::parse(&id).is_some_and(|m| self.requirements.permits(m)) {
                modes.push(id);
            }
        }
        modes
    }

    pub(super) fn select(&self, requested: &str, cwd: &str) -> Result<Self, String> {
        let mut next = self.clone().for_cwd(cwd);
        let invalid = "Choose access for this thread before continuing.";
        let selected = if requested == CONFIGURED_ACCESS {
            next.configured
        } else if let Some(id) = requested.strip_prefix("choose:") {
            if !next.modes().iter().any(|mode| mode == id) {
                return Err(invalid.into());
            }
            AccessMode::parse(id).ok_or(invalid)?
        } else {
            let (baseline, mode) = requested.split_once('/').unwrap_or((requested, requested));
            let previous = AccessMode::parse(mode).ok_or(invalid)?;
            if baseline == next.configured_id() {
                previous
            } else if next.configured.within(previous) {
                next.configured
            } else {
                return Err("Codex access has changed. Choose access before continuing this thread.".into());
            }
        };
        if !next.requirements.permits(selected) {
            if requested.strip_prefix("choose:").is_none()
                && next.requirements.permits(next.configured)
                && next.configured.within(selected)
            {
                next.selected = next.configured;
                return Ok(next);
            }
            return Err("Codex policy does not allow this access. Choose an available mode.".into());
        }
        next.selected = selected;
        Ok(next)
    }

    pub(super) fn id(&self) -> String {
        self.selected.id()
    }
    pub(super) fn configured_id(&self) -> String {
        self.configured.id()
    }
    pub(super) fn full_access(&self) -> bool {
        self.selected.writes == WriteScope::Unrestricted && self.selected.review == Review::Never
    }

    fn policy(&self) -> Value {
        let mode = self.selected;
        match mode.writes {
            WriteScope::ReadOnly => json!({"type":"readOnly","networkAccess":false}),
            WriteScope::Workspace => json!({
                "type":"workspaceWrite","networkAccess":mode.network,"writableRoots":[],
                "excludeSlashTmp":mode.exclude_tmp,"excludeTmpdirEnvVar":mode.exclude_tmpdir
            }),
            WriteScope::Unrestricted => json!({"type":"dangerFullAccess"}),
        }
    }

    fn apply_review(&self, params: &mut Value) {
        params["approvalPolicy"] = json!(approval(self.selected));
        params["approvalsReviewer"] = json!(reviewer(self.selected));
    }

    pub(super) fn apply_thread(&self, params: &mut Value) {
        self.apply_review(params);
        params["sandbox"] = json!(sandbox(self.selected));
        if self.selected.writes == WriteScope::Workspace {
            params["config"]["sandbox_workspace_write"] = json!({
                "network_access":self.selected.network,
                "exclude_slash_tmp":self.selected.exclude_tmp,
                "exclude_tmpdir_env_var":self.selected.exclude_tmpdir,
                "writable_roots":[]
            });
        }
    }

    pub(super) fn apply_turn(&self, params: &mut Value) {
        self.apply_review(params);
        params["sandboxPolicy"] = self.policy();
    }

    pub(super) fn verify_thread(&self, result: &Value) -> Result<(), String> {
        let effective = &result["sandbox"];
        let expected = self.policy();
        let bool_field = |k: &str| {
            effective.get(k).map_or(Some(false), Value::as_bool) == Some(expected[k].as_bool().unwrap_or(false))
        };
        let valid = effective["type"] == expected["type"]
            && result["approvalPolicy"] == approval(self.selected)
            && result["approvalsReviewer"] == reviewer(self.selected)
            && bool_field("networkAccess")
            && bool_field("excludeSlashTmp")
            && bool_field("excludeTmpdirEnvVar")
            && effective
                .get("writableRoots")
                .is_none_or(|v| v.as_array().is_some_and(Vec::is_empty));
        if !valid {
            return Err("Codex returned different access. Check the folder policy and choose access again.".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn configured_access_follows_folder_trust_and_policy() {
        let access = Access::read(&json!({"config":{
            "sandbox_mode":null, "approval_policy":null,
            "projects":{"/work":{"trust_level":"untrusted"}}
        }}))
        .unwrap();
        assert_eq!(access.id(), "read-only");
        let mut here = access.for_cwd("/work");
        assert_eq!(here.modes()[0], "workspace-write+untrusted");
        here.limit(&json!({"requirements":{"allowedSandboxModes":["read-only"]}}))
            .unwrap();
        assert_eq!(here.modes(), ["read-only"]);
        assert!(here.select("choose:unrestricted", "/work").is_err());
    }

    #[test]
    fn continuation_applies_tighter_config_but_never_widens() {
        let full =
            Access::read(&json!({"config":{"sandbox_mode":"danger-full-access","approval_policy":"never"}})).unwrap();
        let read = Access::read(&json!({"config":{"sandbox_mode":"read-only"}})).unwrap();
        assert!(full.select("configured", "/").unwrap().full_access());
        assert!(full.select("read-only", "/").is_err());
        assert_eq!(full.select("unrestricted/read-only", "/").unwrap().id(), "read-only");
        assert_eq!(read.select("unrestricted", "/").unwrap().id(), "read-only");
        assert!(read.select("choose:unrestricted", "/").unwrap().full_access());
        assert!(read.select("ask-first", "/").is_err());
    }

    #[test]
    fn policy_is_applied_before_resume_and_checked_before_a_prompt() {
        let access = Access::read(&json!({"config":{"sandbox_mode":"workspace-write",
            "sandbox_workspace_write":{"exclude_slash_tmp":true}}}))
        .unwrap();
        let mut params = json!({});
        access.apply_thread(&mut params);
        assert_eq!(params["sandbox"], "workspace-write");
        assert_eq!(params["config"]["sandbox_workspace_write"]["exclude_slash_tmp"], true);
        let mut turn = json!({});
        access.apply_turn(&mut turn);
        params["sandbox"] = turn["sandboxPolicy"].clone();
        access.verify_thread(&params).unwrap();
        params["sandbox"].as_object_mut().unwrap().remove("excludeSlashTmp");
        assert!(access.verify_thread(&params).is_err());
        params["sandbox"]["excludeSlashTmp"] = json!(true);
        params["sandbox"]["networkAccess"] = json!(true);
        assert!(access.verify_thread(&params).is_err());
        params["sandbox"]["networkAccess"] = json!(false);
        params["sandbox"]["writableRoots"] = json!(["/other"]);
        assert!(access.verify_thread(&params).is_err());
    }
}
