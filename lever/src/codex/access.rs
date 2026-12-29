use super::copies::InCopy;
use crate::harness::{Failure, GIVEN, kept_access};
use crowbar_protocol::lever::{AccessMode, AccessSource, CONFIGURED_ACCESS, Review, WriteScope};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::Path;

const SCOPE_CHANGED: &str = "Codex returned different access. Check the folder policy and choose access again.";
const NO_LONGER_ALLOWED: &str = "Codex’s policy no longer allows this thread’s access. Refresh its Models in Lever Settings, then choose a mode it offers or try again.";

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

pub(super) fn sandbox(mode: AccessMode) -> &'static str {
    match mode.writes {
        WriteScope::ReadOnly => "read-only",
        WriteScope::Workspace => "workspace-write",
        WriteScope::Unrestricted => "danger-full-access",
    }
}

pub(super) fn approval(mode: AccessMode) -> &'static str {
    match mode.review {
        Review::Never => "never",
        Review::OnRequest => "on-request",
        Review::Untrusted => "untrusted",
    }
}

pub(super) fn reviewer(mode: AccessMode) -> &'static str {
    if mode.automatic { "auto_review" } else { "user" }
}

fn automatic_review(name: &str) -> Option<bool> {
    match name {
        "user" => Some(false),
        "auto_review" | "guardian_subagent" => Some(true),
        _ => None,
    }
}

fn every_mode() -> Vec<AccessMode> {
    let mut modes = Vec::new();
    for writes in [WriteScope::ReadOnly, WriteScope::Workspace, WriteScope::Unrestricted] {
        for review in [Review::Untrusted, Review::OnRequest, Review::Never] {
            for bits in 0..16 {
                let mode = AccessMode {
                    writes,
                    review,
                    automatic: bits & 1 != 0,
                    network: bits & 2 != 0,
                    exclude_tmp: bits & 4 != 0,
                    exclude_tmpdir: bits & 8 != 0,
                };
                modes.extend(AccessMode::parse(&mode.id()).filter(|parsed| *parsed == mode));
            }
        }
    }
    modes
}

impl Requirements {
    fn permits(&self, mode: AccessMode) -> bool {
        let allows = |list: &Option<Vec<String>>, value: &str| {
            list.as_ref().is_none_or(|items| items.iter().any(|v| v == value))
        };
        allows(&self.allowed_sandbox_modes, sandbox(mode))
            && allows(&self.allowed_approval_policies, approval(mode))
            && self
                .allowed_approvals_reviewers
                .as_ref()
                .is_none_or(|items| items.iter().any(|item| automatic_review(item) == Some(mode.automatic)))
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct EffectiveSandbox {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    network_access: bool,
    #[serde(default)]
    exclude_slash_tmp: bool,
    #[serde(default)]
    exclude_tmpdir_env_var: bool,
    #[serde(default)]
    writable_roots: Vec<String>,
}

impl EffectiveSandbox {
    fn mode(&self, result: &Value) -> Option<AccessMode> {
        let writes = match self.kind.as_str() {
            "readOnly" if !self.network_access => WriteScope::ReadOnly,
            "workspaceWrite" => WriteScope::Workspace,
            "dangerFullAccess" => WriteScope::Unrestricted,
            _ => return None,
        };
        if !self.writable_roots.is_empty()
            || writes != WriteScope::Workspace && (self.exclude_slash_tmp || self.exclude_tmpdir_env_var)
            || !result["activePermissionProfile"].is_null()
        {
            return None;
        }
        let review = match result["approvalPolicy"].as_str()? {
            "never" => Review::Never,
            "on-request" => Review::OnRequest,
            "untrusted" => Review::Untrusted,
            _ => return None,
        };
        let automatic = automatic_review(result["approvalsReviewer"].as_str()?)?;
        Some(AccessMode {
            writes,
            review,
            automatic,
            network: writes == WriteScope::Unrestricted || self.network_access,
            exclude_tmp: self.exclude_slash_tmp,
            exclude_tmpdir: self.exclude_tmpdir_env_var,
        })
    }
}

#[derive(Clone, Debug)]
pub(super) struct Access {
    cwd: String,
    copy: Option<InCopy>,
    configured: AccessMode,
    source: Option<AccessSource>,
    workspace_source: Option<AccessSource>,
    selected: AccessMode,
    requirements: Requirements,
    config: Config,
}

pub(super) fn access_source(origins: &Value, writes: WriteScope) -> Option<AccessSource> {
    let mut managed = false;
    let mut user = false;
    let mut project = false;
    let mut profile = false;
    for (key, origin) in origins.as_object()? {
        if !matches!(key.as_str(), "sandbox_mode" | "approval_policy" | "approvals_reviewer")
            && !(writes == WriteScope::Workspace && key.starts_with("sandbox_workspace_write."))
        {
            continue;
        }
        let name = &origin["name"];
        match name["type"].as_str() {
            Some("user") if name["profile"].is_null() => user = true,
            Some("user") => profile = true,
            Some("project") => project = true,
            Some("sessionFlags" | "packagedDefaults") => continue,
            _ => managed = true,
        }
    }
    if managed {
        return Some(if user || project || profile {
            AccessSource::ManagedAndFile
        } else {
            AccessSource::Managed
        });
    }
    match (user, project, profile) {
        (false, false, false) => None,
        (true, false, false) => Some(AccessSource::User),
        (false, true, false) => Some(AccessSource::Project),
        (false, false, true) => Some(AccessSource::Profile),
        (true, true, false) => Some(AccessSource::UserAndProject),
        (true, false, true) => Some(AccessSource::UserAndProfile),
        (false, true, true) => Some(AccessSource::ProfileAndProject),
        (true, true, true) => Some(AccessSource::UserProfileAndProject),
    }
}

impl Access {
    pub(super) fn read(result: &Value) -> Result<Self, Failure> {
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
        let automatic = automatic_review(config.approvals_reviewer.as_deref().unwrap_or("user"))
            .ok_or("Codex uses a reviewer Lever cannot verify. Continue in Codex.")?;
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
            cwd: String::new(),
            copy: None,
            configured,
            source: access_source(&result["origins"], WriteScope::ReadOnly),
            workspace_source: access_source(&result["origins"], WriteScope::Workspace),
            selected: configured,
            requirements: Requirements::default(),
            config,
        })
    }

    pub(super) fn in_copy(self, copy: Option<InCopy>) -> Self {
        Self { copy, ..self }
    }

    pub(super) fn copy_mut(&mut self) -> Option<&mut InCopy> {
        self.copy.as_mut()
    }

    pub(super) fn for_cwd(mut self, cwd: &str) -> Self {
        cwd.clone_into(&mut self.cwd);
        let listed = self.copy.as_ref().map_or(cwd, |copy| &copy.source);
        let trust = self.config.projects.as_ref().and_then(|projects| {
            let project = projects.get(listed).or_else(|| {
                let root = Path::new(listed).ancestors().find(|dir| dir.join(".git").exists())?;
                projects.get(root.to_str()?)
            })?;
            project.trust_level.as_deref()
        });
        if matches!(trust, Some("trusted" | "untrusted")) {
            if self.config.sandbox_mode.is_none() {
                self.configured.writes = WriteScope::Workspace;
                if let Some(ws) = &self.config.sandbox_workspace_write {
                    self.configured.network = ws.network_access;
                    self.configured.exclude_tmp = ws.exclude_slash_tmp;
                    self.configured.exclude_tmpdir = ws.exclude_tmpdir_env_var;
                }
            }
            if trust == Some("untrusted") && (self.config.approval_policy.is_none() || self.source.is_none()) {
                self.configured.review = Review::Untrusted;
                self.source.get_or_insert(AccessSource::User);
                self.workspace_source.get_or_insert(AccessSource::User);
            }
        }
        self.selected = self.configured;
        self
    }

    pub(super) fn limit(&mut self, result: &Value) -> Result<(), Failure> {
        if !result["requirements"].is_null() {
            self.requirements = serde_json::from_value(result["requirements"].clone())
                .map_err(|_| "Codex has access requirements Lever cannot verify.")?;
            if self.requirements.allowed_permission_profiles.is_some() {
                return Err("Codex requires a permission profile. Continue in Codex.".into());
            }
        }
        Ok(())
    }

    fn configured_source(&self) -> Option<AccessSource> {
        if self.configured.writes == WriteScope::Workspace {
            self.workspace_source
        } else {
            self.source
        }
    }

    pub(super) fn source(&self) -> Option<AccessSource> {
        self.configured_source()
            .filter(|_| self.requirements.permits(self.configured))
    }

    pub(super) fn selected_source(&self, requested: &str) -> Option<AccessSource> {
        self.source().filter(|_| {
            self.selected == self.configured && !requested.starts_with("choose:") && !requested.starts_with(GIVEN)
        })
    }

    pub(super) fn requires_mode(&self) -> bool {
        if self.configured_source().is_some() {
            return !self.requirements.permits(self.configured);
        }
        !self.requirements.permits(self.configured)
            && !["read-only", "workspace-write", "unrestricted"]
                .iter()
                .filter_map(|id| AccessMode::parse(id))
                .any(|mode| self.requirements.permits(mode))
    }

    pub(super) fn modes(&self) -> Vec<String> {
        let mut modes = Vec::new();
        for id in [
            self.configured_id(),
            "read-only".into(),
            "workspace-write".into(),
            AccessMode::AUTO.id(),
            "unrestricted".into(),
        ] {
            if !modes.contains(&id) && AccessMode::parse(&id).is_some_and(|m| self.requirements.permits(m)) {
                modes.push(id);
            }
        }
        modes
    }

    pub(super) fn forbidden(&self) -> Vec<String> {
        every_mode()
            .into_iter()
            .filter(|mode| !self.requirements.permits(*mode))
            .map(AccessMode::id)
            .collect()
    }

    pub(super) fn requests_auto(&self, requested: &str) -> bool {
        if requested == CONFIGURED_ACCESS {
            return self.configured == AccessMode::AUTO || self.configured_source().is_none() && !self.requires_mode();
        }
        let mode = requested
            .strip_prefix("choose:")
            .or_else(|| requested.strip_prefix(GIVEN))
            .or_else(|| requested.split_once('/').map(|(_, mode)| mode))
            .unwrap_or(requested);
        AccessMode::parse(mode) == Some(AccessMode::AUTO)
    }

    pub(super) fn select(&self, requested: &str, cwd: &str) -> Result<Self, Failure> {
        if !Path::new(cwd).is_absolute() {
            return Err("Choose an absolute working folder for Codex.".into());
        }
        let mut next = self.clone().for_cwd(cwd);
        let invalid = "Choose access for this thread before continuing.";
        let inherited_auto = requested.split('/').next() == Some(AccessMode::AUTO_ID);
        if requested == CONFIGURED_ACCESS || inherited_auto {
            if next.requires_mode() {
                return Err(invalid.into());
            }
            if next.configured_source().is_none() {
                next.configured = AccessMode::AUTO;
            }
        }
        let selected = if requested == CONFIGURED_ACCESS {
            next.configured
        } else if let Some(id) = requested.strip_prefix("choose:") {
            if !next.modes().iter().any(|mode| mode == id) {
                return Err(invalid.into());
            }
            AccessMode::parse(id).ok_or(invalid)?
        } else if let Some(id) = requested.strip_prefix(GIVEN) {
            AccessMode::parse(id).ok_or(invalid)?
        } else {
            let (baseline, mode) = requested.split_once('/').unwrap_or((requested, requested));
            let previous = AccessMode::parse(mode).ok_or(invalid)?;
            let before = AccessMode::parse(baseline).unwrap_or(previous);
            kept_access(previous, before, next.configured)
                .ok_or("Codex access has changed. Choose access before continuing this thread.")?
        };
        if !next.requirements.permits(selected) {
            if requested.starts_with(GIVEN) {
                return Err(NO_LONGER_ALLOWED.into());
            }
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
    pub(super) fn configured_mode(&self) -> AccessMode {
        self.configured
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

    pub(super) fn for_title(&self, cwd: &str) -> Result<Self, Failure> {
        let mut title = self.select("choose:read-only", cwd)?;
        title.selected.review = Review::Never;
        if !self.requirements.permits(title.selected) {
            return Err("Codex policy does not allow unattended titles.".into());
        }
        Ok(title)
    }

    pub(super) fn for_limited(&self, cwd: &str) -> Result<Self, Failure> {
        let mut access = self.clone().for_cwd(cwd);
        access.selected = crate::harness::LIMITED_ACCESS;
        if !Path::new(cwd).is_absolute() || !self.requirements.permits(access.selected) {
            return Err("Codex policy does not allow unattended read-only work.".into());
        }
        Ok(access)
    }

    fn apply_scope(&self, params: &mut Value) {
        params["cwd"] = json!(self.cwd);
        params["runtimeWorkspaceRoots"] = json!([self.cwd]);
        params["approvalPolicy"] = json!(approval(self.selected));
        params["approvalsReviewer"] = json!(reviewer(self.selected));
    }

    pub(super) fn apply_thread(&self, params: &mut Value) {
        self.apply_scope(params);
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

    pub(super) fn after_opening(&mut self, session: &str) -> Option<(&'static str, Value)> {
        let policy = self.policy();
        self.copy.as_mut()?.after_opening(session, policy)
    }

    pub(super) fn apply_turn(&self, params: &mut Value) {
        self.apply_scope(params);
        params["sandboxPolicy"] = self.policy();
    }

    fn folder_matches(&self, report: &Value) -> bool {
        report["cwd"] == self.cwd
            && report["runtimeWorkspaceRoots"]
                .as_array()
                .is_some_and(|roots| roots.len() == 1 && roots[0] == self.cwd)
    }

    pub(super) fn verify_thread(&self, result: &Value) -> Result<(), Failure> {
        let sandbox = EffectiveSandbox::deserialize(&result["sandbox"]).map_err(|_| SCOPE_CHANGED)?;
        let expected = if self.copy.as_ref().is_some_and(InCopy::starts_read_only) {
            AccessMode {
                writes: WriteScope::ReadOnly,
                network: false,
                exclude_tmp: false,
                exclude_tmpdir: false,
                ..self.selected
            }
        } else {
            self.selected
        };
        if !self.folder_matches(result) || result["thread"]["cwd"] != self.cwd || sandbox.mode(result) != Some(expected)
        {
            return Err(SCOPE_CHANGED.into());
        }
        Ok(())
    }

    pub(super) fn settings(&mut self, result: &Value, child: bool) -> Result<bool, Failure> {
        let sandbox = EffectiveSandbox::deserialize(&result["sandboxPolicy"]).map_err(|_| SCOPE_CHANGED)?;
        let mode = sandbox.mode(result).ok_or(SCOPE_CHANGED)?;
        let local = result["environments"]
            .as_array()
            .is_some_and(|env| env.len() == 1 && env[0]["environmentId"] == "local" && self.folder_matches(&env[0]));
        if result["cwd"] != self.cwd
            || !local
            || result.get("runtimeWorkspaceRoots").is_some() && !self.folder_matches(result)
            || !mode.within(self.selected)
            || !self.requirements.permits(mode)
        {
            return Err(SCOPE_CHANGED.into());
        }
        if child || self.selected == mode {
            return Ok(false);
        }
        self.selected = mode;
        Ok(true)
    }
}

#[cfg(test)]
pub(crate) fn opened_mode(default: &str, requested: &str) -> Option<String> {
    let mut access = Access::read(&json!({"config":{}})).ok()?;
    access.configured = AccessMode::parse(default)?;
    access.config.sandbox_mode = Some(sandbox(access.configured).into());
    access.select(requested, "/work").ok().map(|opened| opened.id())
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
        assert_eq!(here.source(), Some(AccessSource::User));
        assert_eq!(
            here.select(CONFIGURED_ACCESS, "/work").unwrap().id(),
            "workspace-write+untrusted"
        );
        here.limit(&json!({"requirements":{"allowedSandboxModes":["read-only"]}}))
            .unwrap();
        assert!(here.requires_mode());
        assert_eq!(here.modes(), ["read-only"]);
        assert!(here.select("choose:unrestricted", "/work").is_err());
    }

    #[test]
    fn a_cached_auto_choice_remains_auto_after_the_file_setting_is_removed() {
        for trust in [None, Some("trusted")] {
            let access = Access::read(&json!({"config":{"projects":{"/work":{"trust_level":trust}}}})).unwrap();
            for requested in [
                AccessMode::AUTO_ID,
                "workspace-write+automatic/workspace-write+automatic",
            ] {
                let opened = access.select(requested, "/work").unwrap();
                assert_eq!(opened.id(), AccessMode::AUTO_ID);
                assert_eq!(opened.selected_source(requested), None);
            }
            assert_eq!(access.select("read-only", "/work").unwrap().id(), "read-only");
        }
    }

    #[test]
    fn a_session_in_a_delegates_copy_has_the_access_it_would_have_in_the_project() {
        const COPY: &str = "/state/copies/c-1";
        let mut copies = super::super::copies::Copies::default();
        copies.add(COPY, "/work");
        let levels = [None, Some("trusted"), Some("untrusted")];
        let modes = [
            "read-only",
            "workspace-write",
            "workspace-write+untrusted",
            "unrestricted",
        ];
        let mut requests = vec![CONFIGURED_ACCESS.to_owned()];
        for mode in modes {
            requests.extend([format!("choose:{mode}"), format!("{GIVEN}{mode}"), mode.to_owned()]);
            requests.extend(modes.map(|baseline| format!("{baseline}/{mode}")));
        }
        for sandbox in [
            None,
            Some("read-only"),
            Some("workspace-write"),
            Some("danger-full-access"),
        ] {
            for approval in [None, Some("never")] {
                for (source, own) in levels.iter().flat_map(|source| levels.map(|own| (source, own))) {
                    let read = json!({"layers":[],"config":{"sandbox_mode":sandbox,"approval_policy":approval,
                        "projects":{"/work":{"trust_level":source},COPY:{"trust_level":own}}}});
                    let project = Access::read(&read).unwrap();
                    let copy = copies.holding(COPY).unwrap().follow(&read).unwrap();
                    let copy = Access::read(&read).unwrap().in_copy(Some(copy));
                    for request in &requests {
                        let access = |from: &Access, cwd: &str| {
                            let selected = from.select(request, cwd).ok()?;
                            assert_eq!(selected.cwd, cwd);
                            Some((selected.id(), selected.configured_id(), selected.modes()))
                        };
                        assert_eq!(access(&copy, COPY), access(&project, "/work"), "{request} {read}");
                    }
                }
            }
        }
    }

    #[test]
    fn automatic_reviewer_aliases_match_both_policy_and_effective_settings() {
        for reviewer in ["auto_review", "guardian_subagent"] {
            let mut access = Access::read(&json!({"config":{"approvals_reviewer":reviewer}, "origins":{"approvals_reviewer":{"name":{"type":"user"}}}}))
                .unwrap()
                .for_cwd("/work");
            access
                .limit(&json!({"requirements":{"allowedApprovalsReviewers":[reviewer]}}))
                .unwrap();
            assert_eq!(access.modes(), ["read-only+automatic", "workspace-write+automatic"]);
            let selected = access.select("configured", "/work").unwrap();
            let mut result = json!({"thread":{"cwd":"/work"}});
            selected.apply_thread(&mut result);
            assert_eq!(result["approvalsReviewer"], "auto_review");
            result["sandbox"] = json!({"type":"readOnly"});
            result["approvalsReviewer"] = json!(reviewer);
            selected.verify_thread(&result).unwrap();
            result["approvalsReviewer"] = json!("user");
            assert!(selected.verify_thread(&result).is_err());
        }
    }

    #[test]
    fn continuation_applies_tighter_config_but_never_widens() {
        let full =
            Access::read(&json!({"config":{"sandbox_mode":"danger-full-access","approval_policy":"never"}, "origins":{"sandbox_mode":{"name":{"type":"user"}}}})).unwrap();
        let read = Access::read(&json!({"config":{"sandbox_mode":"read-only"}})).unwrap();
        assert!(full.select("configured", "/").unwrap().full_access());
        assert_eq!(full.select("read-only", "/").unwrap().id(), "read-only");
        assert_eq!(full.select("unrestricted/read-only", "/").unwrap().id(), "read-only");
        assert_eq!(read.select("unrestricted", "/").unwrap().id(), "read-only");
        assert!(read.select("choose:unrestricted", "/").unwrap().full_access());
        assert!(read.select("ask-first", "/").is_err());
    }

    #[test]
    fn a_choice_stands_unless_it_is_more_than_a_default_that_became_stricter() {
        let modes = every_mode();
        let mut access =
            Access::read(&json!({"config":{}, "origins":{"sandbox_mode":{"name":{"type":"user"}}}})).unwrap();
        for now in &modes {
            access.config.sandbox_mode = Some(sandbox(*now).into());
            access.configured = *now;
            for before in &modes {
                for chosen in &modes {
                    let kept = access.select(&format!("{}/{}", before.id(), chosen.id()), "/work");
                    let kept = kept.ok().map(|access| access.selected);
                    let expected = if before.within(*now) || chosen.within(*now) {
                        Some(*chosen)
                    } else {
                        Some(*now).filter(|now| now.within(*chosen))
                    };
                    assert_eq!(kept, expected, "{before:?} {now:?} {chosen:?}");
                    assert!(kept.is_none_or(|kept| kept.within(*chosen)));
                    assert!(kept.is_none_or(|kept| kept.within(*now) || before.within(*now)));
                    assert!(kept.is_some() || !chosen.within(*now) && !now.within(*chosen));
                }
            }
        }
    }

    fn subsets(values: &[&str]) -> Vec<Option<Vec<String>>> {
        (0..1 << values.len())
            .map(|bits: usize| {
                let kept = values.iter().enumerate().filter(|(at, _)| bits & 1 << at != 0);
                Some(kept.map(|(_, value)| (*value).to_owned()).collect())
            })
            .chain([None])
            .collect()
    }

    #[test]
    fn every_configuration_offers_only_allowed_modes_and_auto_exactly_when_allowed() {
        let mut access = Access::read(&json!({"config":{}})).unwrap();
        let modes = every_mode();
        let allows =
            |list: &Option<Vec<String>>, name: &str| list.as_ref().is_none_or(|rows| rows.iter().any(|s| s == name));
        for sandboxes in subsets(&["read-only", "workspace-write", "danger-full-access"]) {
            for policies in subsets(&["untrusted", "on-request", "never"]) {
                for reviewers in subsets(&["user", "auto_review", "guardian_subagent"]) {
                    access
                        .limit(&json!({"requirements":{
                            "allowedSandboxModes":sandboxes,
                            "allowedApprovalPolicies":policies,
                            "allowedApprovalsReviewers":reviewers,
                        }}))
                        .unwrap();
                    let auto = allows(&sandboxes, "workspace-write")
                        && allows(&policies, "on-request")
                        && (allows(&reviewers, "auto_review") || allows(&reviewers, "guardian_subagent"));
                    for &configured in &modes {
                        access.configured = configured;
                        let offered = access.modes();
                        let prior: Vec<_> = [
                            configured.id(),
                            "read-only".into(),
                            "workspace-write".into(),
                            "unrestricted".into(),
                        ]
                        .into_iter()
                        .filter(|id| offered.contains(id))
                        .collect();
                        assert_eq!(access.requires_mode(), prior.is_empty());
                        assert_eq!(offered.first().filter(|_| !access.requires_mode()), prior.first());
                        assert_eq!(
                            offered.iter().filter(|id| *id == "workspace-write+automatic").count(),
                            usize::from(auto)
                        );
                        for id in offered {
                            let mode = AccessMode::parse(&id).unwrap();
                            let scope = match mode.writes {
                                WriteScope::ReadOnly => "read-only",
                                WriteScope::Workspace => "workspace-write",
                                WriteScope::Unrestricted => "danger-full-access",
                            };
                            let policy = match mode.review {
                                Review::Untrusted => "untrusted",
                                Review::OnRequest => "on-request",
                                Review::Never => "never",
                            };
                            assert!(allows(&sandboxes, scope));
                            assert!(allows(&policies, policy));
                            assert!(if mode.automatic {
                                allows(&reviewers, "auto_review") || allows(&reviewers, "guardian_subagent")
                            } else {
                                allows(&reviewers, "user")
                            });
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn a_source_belongs_to_an_effective_access_setting_and_never_to_an_explicit_pick() {
        let read = json!({
            "config":{"projects":{"/work":{"trust_level":"trusted"}},"sandbox_workspace_write":{"network_access":true}},
            "origins":{"sandbox_workspace_write.network_access":{"name":{"type":"user"}},
                "projects./work.trust_level":{"name":{"type":"user"}},"model":{"name":{"type":"project"}}}
        });
        let access = Access::read(&read).unwrap();
        assert_eq!(access.source(), None);
        let mut here = access.for_cwd("/work");
        assert_eq!(here.source(), Some(AccessSource::User));
        assert_eq!(here.selected_source("choose:workspace-write+network"), None);
        assert_eq!(here.selected_source(CONFIGURED_ACCESS), Some(AccessSource::User));
        here.limit(&json!({"requirements":{"allowedSandboxModes":["read-only"]}}))
            .unwrap();
        assert_eq!(here.source(), None);
        let mixed = json!({"config":{"sandbox_mode":"danger-full-access","approval_policy":"on-request"},
            "origins":{"sandbox_mode":{"name":{"type":"user"}},"approval_policy":{"name":{"type":"project"}}}});
        assert_eq!(
            Access::read(&mixed).unwrap().source(),
            Some(AccessSource::UserAndProject)
        );
        let policy = json!({"config":{"sandbox_mode":"workspace-write","approval_policy":"on-request"},
            "origins":{"sandbox_mode":{"name":{"type":"user"}},"approval_policy":{"name":{"type":"system"}}}});
        assert_eq!(
            Access::read(&policy).unwrap().source(),
            Some(AccessSource::ManagedAndFile)
        );
        let defaults = json!({"config":{"sandbox_mode":"read-only"},
            "origins":{"sandbox_mode":{"name":{"type":"packagedDefaults"}}}});
        assert_eq!(Access::read(&defaults).unwrap().source(), None);
        for (name, expected) in [
            (json!({"type":"user","profile":"writing"}), AccessSource::Profile),
            (json!({"type":"project"}), AccessSource::Project),
            (json!({"type":"system"}), AccessSource::Managed),
        ] {
            let result = json!({"config":{"approval_policy":"never","sandbox_mode":"danger-full-access"},
                "origins":{"approval_policy":{"name":name}}});
            let access = Access::read(&result).unwrap();
            assert_eq!(access.source(), Some(expected));
            assert_eq!(access.modes()[0], "unrestricted");
        }
    }

    #[test]
    fn a_mode_lever_gives_opens_exactly_where_no_requirement_forbids_it() {
        let modes = every_mode();
        let mut access = Access::read(&json!({"config":{}})).unwrap();
        for sandboxes in subsets(&["read-only", "workspace-write", "danger-full-access"]) {
            for approvals in subsets(&["untrusted", "on-request", "never"]) {
                for reviewers in subsets(&["user", "guardian_subagent"]) {
                    access.requirements = Requirements {
                        allowed_sandbox_modes: sandboxes.clone(),
                        allowed_approval_policies: approvals.clone(),
                        allowed_approvals_reviewers: reviewers,
                        allowed_permission_profiles: None,
                    };
                    let forbidden = access.forbidden();
                    let offered = access.modes();
                    for mode in &modes {
                        let id = mode.id();
                        let given = access.select(&format!("{GIVEN}{id}"), "/work");
                        let given = given.ok().map(|access| access.selected);
                        let expected = (!forbidden.contains(&id)).then_some(*mode);
                        assert_eq!(given, expected, "{:?} {id}", access.requirements);
                        assert_eq!(
                            access.select(&format!("choose:{id}"), "/work").is_ok(),
                            offered.contains(&id),
                            "{:?} {id}",
                            access.requirements
                        );
                    }
                    assert_eq!(
                        access.for_limited("/work").is_ok(),
                        !forbidden.contains(&crate::harness::LIMITED_ACCESS.id()),
                        "{:?}",
                        access.requirements
                    );
                }
            }
        }
        for unknown in ["configured", "choose-access", "full-access", "read-only+network", ""] {
            assert!(
                access.select(&format!("{GIVEN}{unknown}"), "/work").is_err(),
                "{unknown}"
            );
        }
    }

    #[test]
    fn access_chosen_by_name_stands_when_codex_trusts_the_folder_after_the_session_began() {
        for (config, chosen) in [
            (json!({}), "unrestricted"),
            (json!({}), "workspace-write"),
            (json!({"approvals_reviewer":"auto_review"}), "unrestricted"),
            (json!({"approvals_reviewer":"auto_review"}), "workspace-write"),
            (
                json!({"sandbox_workspace_write":{"network_access":true}}),
                "unrestricted",
            ),
        ] {
            let read = |trust: Option<&str>| {
                let mut config = json!({ "config": config });
                if let Some(trust) = trust {
                    config["config"]["projects"] = json!({"/work":{"trust_level":trust}});
                }
                Access::read(&config).unwrap()
            };
            let opened = read(None).select(&format!("choose:{chosen}"), "/work").unwrap();
            let saved = format!("{}/{}", opened.configured_id(), opened.id());
            let trusted = read(Some("trusted")).select(&saved, "/work").unwrap();
            assert_ne!(trusted.configured_id(), opened.configured_id());
            assert_eq!(trusted.id(), chosen, "{config}");
            let mut required = read(Some("trusted"));
            required
                .limit(&json!({"requirements":{"allowedSandboxModes":["read-only"]}}))
                .unwrap();
            assert!(required.select(&saved, "/work").is_err(), "{config}");
        }
    }

    #[test]
    fn policy_is_applied_before_resume_and_checked_before_a_prompt() {
        let access = Access::read(&json!({"config":{"sandbox_mode":"workspace-write",
            "sandbox_workspace_write":{"exclude_slash_tmp":true}}}))
        .unwrap()
        .for_cwd("/work");
        let mut params = json!({"thread":{"cwd":"/work"}});
        access.apply_thread(&mut params);
        assert_eq!(params["sandbox"], "workspace-write");
        assert_eq!(params["runtimeWorkspaceRoots"], json!(["/work"]));
        assert_eq!(params["config"]["sandbox_workspace_write"]["exclude_slash_tmp"], true);
        let mut turn = json!({});
        access.apply_turn(&mut turn);
        assert_eq!(turn["runtimeWorkspaceRoots"], json!(["/work"]));
        assert_eq!(turn["cwd"], "/work");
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

    #[test]
    fn project_trust_applies_at_the_git_root_but_not_just_any_ancestor() {
        let root = std::env::temp_dir().join(format!("lever-trust-{}", crate::sys::random_hex(8)));
        let child = root.join("subfolder");
        let path = child.to_str().unwrap();
        std::fs::create_dir_all(&child).unwrap();
        let mut config = json!({"config":{"projects":{}}});
        config["config"]["projects"][root.to_str().unwrap()] = json!({"trust_level":"trusted"});
        let here = || Access::read(&config).unwrap().for_cwd(path).id();
        assert_eq!(here(), "read-only");
        std::fs::create_dir(root.join(".git")).unwrap();
        assert_eq!(here(), "workspace-write");
        config["config"]["projects"][root.to_str().unwrap()] = json!({"trust_level":"untrusted"});
        assert_eq!(
            Access::read(&config).unwrap().for_cwd(path).id(),
            "workspace-write+untrusted"
        );
        config["config"]["projects"][root.to_str().unwrap()] = json!({"trust_level":"trusted"});
        config["config"]["projects"][path] = json!({"trust_level":"untrusted"});
        assert_eq!(
            Access::read(&config).unwrap().for_cwd(path).id(),
            "workspace-write+untrusted"
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn the_reported_folder_roots_and_profile_must_match_the_request() {
        let access = Access::read(&json!({"config":{}})).unwrap().for_cwd("/work");
        let correct = json!({"cwd":"/work","thread":{"cwd":"/work"},"runtimeWorkspaceRoots":["/work"],
            "approvalPolicy":"on-request","approvalsReviewer":"user","sandbox":{"type":"readOnly"}});
        access.verify_thread(&correct).unwrap();
        for (key, value) in [
            ("cwd", json!("/other")),
            ("thread", json!({"cwd":"/other"})),
            ("runtimeWorkspaceRoots", json!(["/work", "/other"])),
            ("runtimeWorkspaceRoots", json!([])),
            ("runtimeWorkspaceRoots", Value::Null),
            ("activePermissionProfile", json!({"id":"custom","extends":":read-only"})),
        ] {
            let mut result = correct.clone();
            result[key] = value;
            assert!(access.verify_thread(&result).is_err());
        }
    }

    #[test]
    fn live_settings_only_tighten_the_verified_local_scope() {
        let mut access =
            Access::read(&json!({"config":{"sandbox_mode":"danger-full-access","approval_policy":"never"}}))
                .unwrap()
                .for_cwd("/work");
        let settings = json!({"cwd":"/work","approvalPolicy":"on-request","approvalsReviewer":"user",
            "sandboxPolicy":{"type":"readOnly"},"environments":[{"cwd":"/work","environmentId":"local","runtimeWorkspaceRoots":["/work"]}]});
        assert!(!access.settings(&settings, true).unwrap());
        assert_eq!(access.id(), "unrestricted");
        assert!(access.settings(&settings, false).unwrap());
        assert_eq!(access.id(), "read-only");
        assert!(!access.settings(&settings, false).unwrap());
        for (key, value) in [
            ("cwd", json!("/other")),
            ("sandboxPolicy", json!({"type":"workspaceWrite"})),
            ("activePermissionProfile", json!({"id":"other"})),
            (
                "environments",
                json!([{"cwd":"/work","environmentId":"other","runtimeWorkspaceRoots":["/work"]}]),
            ),
            (
                "environments",
                json!([{"cwd":"/work","environmentId":"local","runtimeWorkspaceRoots":["/work","/other"]}]),
            ),
        ] {
            let mut changed = settings.clone();
            changed[key] = value;
            assert!(access.settings(&changed, false).is_err());
            assert_eq!(access.id(), "read-only");
        }
    }
}
