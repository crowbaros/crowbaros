// SPDX-License-Identifier: MIT
//! Fixed-fixture gallery scenes for capturing each Lever Settings page and
//! state without a live Lever service. Built only with `--features gallery`.

mod home;

use crate::backend::{BackendError, LeverBackend};
use crate::drawer_place::DrawerPlace;
use crate::state::{AddHarnessWizard, AddStep, CapabilityTarget, LeverSettingsState, PageId, ProviderSettingsState};
use crowbar_actions::vendor_apps::VendorAppDetails;
use crowbar_protocol::lever::{
    AccessChange, AccessChoice, AccessSource, AddedModel, AgentHomeReply, AgentHomeRequest, BackendReadiness,
    CapabilityAvailability, CapabilityBackend, CapabilityHarnessWire, CapabilityResolvedTarget, CapabilityStatus,
    ClientRequest, CopyRetention, CopyStorage, DEFAULT_OPENCODE_PROGRAM, DefinitionChange, DefinitionContext,
    DefinitionKind, DefinitionPath, DefinitionVersion, DelegationSettings, EffortInfo, Guidance, GuidanceTarget,
    HarnessGuidance, HarnessInstanceConfig, HarnessInstanceStatus, HarnessKind, ImageGenerationStatusWire,
    InstanceAccess, InstanceModelsConfig, InstanceState, InstancesSnapshot, InstructionSource, InstructionState,
    LastPick, ModelInfo, NewThreadStart, Offer, ProjectCapabilityPolicy, ProjectCapabilityRule,
    ProjectCapabilityStatus, ProjectDelegation, ProjectInfo, ProjectScript, ProjectSetupTrust, ProjectSummary,
    ProviderKeyStatus, ProviderKind, ProviderStatusWire, RepositoryGuidance, Route, RouteCandidate, SecretValue,
    SessionInstructions, SetCopyRetention, StatusInfo, SwitchInfo, TitleModel, UpdateProject, resolve_image_route,
};
use crowbar_vendor_apps::RecipeRevision;
use std::collections::BTreeMap;
use std::path::Path;

const COMMITS_IN_A_PAGE: usize = 4;
pub(crate) const SCENES: &[&str] = &[
    "harnesses",
    "codex-access",
    "many-models",
    "harness-default",
    "unsaved",
    "connecting",
    "settings-error",
    "sensitive-set",
    "sensitive-locked",
    "add-step-1",
    "add-step-2",
    "add-step-3",
    "threads",
    "threads-titles",
    "threads-switches",
    "project-limits",
    "project-instructions",
    "project-instructions-empty",
    "project-actions",
    "project-actions-empty",
    "project-capabilities",
    "project-capabilities-off",
    "project-capabilities-missing",
    "general",
    "copy-recovery",
    "stopped",
    "install-confirm",
    "installing",
    "install-failed",
    "installed",
    "providers-empty",
    "providers-configured",
    "providers-locked",
    "providers-http",
    "capabilities-automatic",
    "capabilities-ambiguous",
    "capabilities-harness",
    "capabilities-provider",
    "capabilities-off",
    "providers-unsaved",
];

const IMAGE_PROJECT: &str = "/projects/tide/release";

pub(crate) fn sample_project() -> ProjectSummary {
    ProjectSummary {
        archive: None,
        id: "release".into(),
        name: "Tide release".into(),
        primary: IMAGE_PROJECT.into(),
        folders: vec!["/projects/manual".into()],
        folder_identities: Default::default(),
        start: Default::default(),
        pinned: false,
        icon: Default::default(),
    }
}

#[derive(Default)]
struct GalleryHome(Vec<(DefinitionPath, Option<String>)>);

impl GalleryHome {
    fn for_scene(scene: &str) -> Self {
        let mut home = Self::default();
        let mut save = |path: &str, text: &str| {
            if let Ok(path) = DefinitionPath::try_from(path.to_owned()) {
                home.0.push((path, Some(text.to_owned())));
            }
        };
        if scene.starts_with("project-instructions") {
            save(
                "global/instructions/style.md",
                "Write short sentences. Say what you checked.",
            );
            save(
                "harness/codex/instructions/style.md",
                "Write short sentences. Name the files you changed.",
            );
            if scene != "project-instructions-empty" {
                save(
                    "project/release/skills/check/SKILL.md",
                    "---\nname: check\ndescription: Check release notes.\n---\nRead each change against its ticket.",
                );
                let own = "project/release/instructions/project.md";
                save(own, "Tide releases go out on Thursdays.");
                save(
                    own,
                    "Tide releases go out on Thursdays.\n\nKeep the release notes in plain language, one line for each change. Ask before changing a version number.",
                );
            }
        }
        home
    }

    fn revision(index: usize) -> String {
        format!("{:040x}", 0x51c3_a9e7_0000_0000_u64 + index as u64)
    }

    fn at(&self, path: &DefinitionPath, through: usize) -> Option<&str> {
        self.0
            .iter()
            .take(through)
            .rev()
            .find(|(changed, _)| changed == path)
            .and_then(|(_, text)| text.as_deref())
    }

    fn text_at(&self, path: &DefinitionPath, revision: &str) -> Option<&str> {
        let index = (0..self.0.len()).find(|index| Self::revision(*index) == revision)?;
        self.at(path, index + 1)
    }

    fn readable(path: &DefinitionPath, text: &str) -> bool {
        path.kind() != DefinitionKind::Skill || text.lines().next() == Some("---")
    }

    fn change(&mut self, path: DefinitionPath, expected: Option<&str>, text: Option<String>) -> Option<AgentHomeReply> {
        let reviewed = expected.map(|revision| self.text_at(&path, revision));
        if reviewed.unwrap_or_default() != self.at(&path, self.0.len()) {
            return None;
        }
        self.0.push((path.clone(), text));
        Some(AgentHomeReply::Saved {
            path,
            revision: Self::revision(self.0.len() - 1),
        })
    }

    fn paths(&self) -> Vec<DefinitionPath> {
        let mut paths: Vec<_> = self.0.iter().map(|(path, _)| path.clone()).collect();
        paths.sort();
        paths.dedup();
        paths.retain(|path| self.at(path, self.0.len()).is_some());
        paths
    }

    fn answer(&mut self, request: AgentHomeRequest) -> Option<AgentHomeReply> {
        let head = self.0.len().checked_sub(1).map(Self::revision);
        match request {
            AgentHomeRequest::List {} => Some(AgentHomeReply::List {
                revision: head,
                paths: self.paths(),
            }),
            AgentHomeRequest::Read { path, at } => {
                let revision = at.or(head)?;
                let text = self.text_at(&path, &revision)?.to_owned();
                Self::readable(&path, &text).then_some(AgentHomeReply::Read { path, revision, text })
            }
            AgentHomeRequest::Edit { path, expected, text } => self.change(path, expected.as_deref(), Some(text)),
            AgentHomeRequest::Remove { path, expected } => self.change(path, Some(&expected), None),
            AgentHomeRequest::Recover {
                path,
                revision,
                expected,
            } => {
                let text = self.text_at(&path, &revision)?.to_owned();
                self.change(path, expected.as_deref(), Some(text))
            }
            AgentHomeRequest::History { path, before } => {
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |now| now.as_secs() as i64);
                let end = before.map_or(self.0.len(), |before| {
                    (0..self.0.len())
                        .find(|index| Self::revision(*index) == before)
                        .unwrap_or(0)
                });
                let start = end.saturating_sub(COMMITS_IN_A_PAGE);
                let versions = (start..end)
                    .rev()
                    .filter(|index| self.0[*index].0 == path)
                    .map(|index| DefinitionVersion {
                        revision: Self::revision(index),
                        time: now - 90_000 * (self.0.len() - 1 - index) as i64,
                        change: match (self.at(&path, index), &self.0[index].1) {
                            (_, None) => DefinitionChange::Removed,
                            (None, Some(_)) => DefinitionChange::Created,
                            (Some(_), Some(_)) => DefinitionChange::Edited,
                        },
                    })
                    .collect();
                Some(AgentHomeReply::History {
                    versions,
                    before: (start > 0).then(|| Self::revision(start)),
                })
            }
            AgentHomeRequest::Resolve { .. } => None,
        }
    }

    fn guidance(&self, project: &str) -> Guidance {
        let sources: std::collections::BTreeMap<_, _> = self
            .paths()
            .into_iter()
            .filter(|path| matches!(path.kind(), DefinitionKind::Instruction | DefinitionKind::Skill))
            .filter_map(|path| Some((path.clone(), self.at(&path, self.0.len())?.to_owned())))
            .collect();
        let guide = format!("{IMAGE_PROJECT}/AGENTS.md");
        let harnesses = [
            ("opencode", "OpenCode"),
            ("codex", "Codex"),
            ("antigravity", "Antigravity"),
        ]
        .map(|(id, name)| {
            let context = DefinitionContext {
                machine: None,
                harness: Some(id.into()),
                project: Some(project.into()),
            };
            let mut found = Vec::new();
            for definition in context.resolve(&sources).unwrap_or_default() {
                found.extend(definition.shadowed.into_iter().map(|source| InstructionSource {
                    path: source.path,
                    state: InstructionState::Replaced,
                }));
                let path = definition.selected;
                let state = if Self::readable(&path, &sources[&path]) {
                    InstructionState::Applies
                } else {
                    InstructionState::Invalid
                };
                found.push(InstructionSource { path, state });
            }
            HarnessGuidance {
                instance: id.into(),
                name: name.into(),
                instructions: SessionInstructions {
                    revision: self.0.len().checked_sub(1).map(Self::revision),
                    sources: found,
                    withheld: (id == "antigravity")
                        .then(|| "Antigravity has no way to take instructions or personal skills from Lever.".into()),
                },
                repository: vec![RepositoryGuidance {
                    path: guide.clone(),
                    read_by_harness: id != "antigravity",
                }],
            }
        })
        .into();
        Guidance {
            target: GuidanceTarget::Project(project.into()),
            harnesses,
            started: None,
            capabilities: None,
        }
    }
}

pub(crate) fn sample_actions(scene: &str) -> ProjectInfo {
    let project = sample_project();
    let script = |id: &str, name: &str, command: &str, folder: Option<&str>, run_on_copy_create| ProjectScript {
        id: id.into(),
        name: name.into(),
        command: command.into(),
        icon: None,
        folder: folder.map(str::to_owned),
        run_on_copy_create,
    };
    let scripts = if scene == "project-actions" {
        vec![
            script(
                "pdf",
                "Build PDF",
                "make pdf && cp build/manual.pdf ~/Documents/",
                None,
                true,
            ),
            script(
                "tests",
                "Run tests",
                "cargo test --locked",
                Some("/projects/manual"),
                false,
            ),
        ]
    } else {
        Vec::new()
    };
    let trusted = scripts.first().map(|script: &ProjectScript| ProjectSetupTrust {
        script_id: script.id.clone(),
        command: script.command.clone(),
        copy_path: "/copies/c-release/release".into(),
    });
    ProjectInfo {
        id: project.id,
        revision: "one".into(),
        name: project.name,
        path: project.primary,
        folders: project.folders,
        pinned: false,
        defaults: Default::default(),
        default_workspace: String::new(),
        scripts,
        trusted_setup: Some(trusted.into_iter().collect()),
        thread_count: 0,
        exists_on_disk: true,
        is_git_repo: true,
        copies: Vec::new(),
        copies_before: None,
    }
}

pub(crate) struct GalleryBackend {
    copies: std::sync::Mutex<CopyStorage>,
    access: std::sync::Mutex<InstanceAccess>,
    capabilities: std::sync::Mutex<CapabilityStatus>,
    home: std::sync::Arc<std::sync::Mutex<GalleryHome>>,
    #[cfg(test)]
    pub(crate) opened: std::sync::Mutex<Vec<String>>,
    #[cfg(test)]
    pub(crate) saved_after_guidance: std::sync::Mutex<Option<AgentHomeRequest>>,
    pub(crate) actions: std::sync::Mutex<ProjectInfo>,
}

impl GalleryBackend {
    pub(crate) fn for_scene(scene: &str) -> (Self, ProviderSettingsState) {
        let mut providers = sample_provider_snapshot();
        match scene {
            "project-capabilities" | "project-capabilities-off" | "project-capabilities-missing" => {
                let local = ProviderStatusWire {
                    id: "studio".into(),
                    name: "Studio".into(),
                    base_url: "http://127.0.0.1:8080".into(),
                    default_model: "illustrator".into(),
                    models: vec!["illustrator".into(), "pencil".into()],
                    api_key_secret: None,
                    key_status: ProviderKeyStatus::NotRequired,
                    ..providers.image_generation.providers[0].clone()
                };
                providers.image_generation.providers.push(local);
                let inherited = match scene {
                    "project-capabilities-off" => ProjectCapabilityRule::Off {},
                    "project-capabilities-missing" => ProjectCapabilityRule::Provider {
                        provider: "absent".into(),
                        model: None,
                    },
                    _ => ProjectCapabilityRule::Allow {
                        providers: ["studio".into()].into(),
                        harnesses: ["antigravity".into()].into(),
                    },
                };
                providers.project_capabilities.push(ProjectCapabilityPolicy {
                    folder: "/projects/tide".into(),
                    image_generation: inherited,
                });
                if scene != "project-capabilities-missing" {
                    providers.project_capabilities.push(ProjectCapabilityPolicy {
                        folder: IMAGE_PROJECT.into(),
                        image_generation: ProjectCapabilityRule::Allow {
                            providers: ["studio".into(), "openai-images".into()].into(),
                            harnesses: Default::default(),
                        },
                    });
                }
            }
            "providers-empty" => providers.image_generation.providers.clear(),
            "providers-locked" => {
                for provider in &mut providers.image_generation.providers {
                    provider.key_status = ProviderKeyStatus::Locked;
                }
            }
            "capabilities-harness" => {
                providers.image_generation.configured = CapabilityTarget::Harness {
                    instance: "antigravity".into(),
                }
            }
            "capabilities-provider" => {
                providers.image_generation.configured = CapabilityTarget::Provider {
                    provider: "openai-images".into(),
                    model: Some("gpt-image-1".into()),
                }
            }
            "capabilities-off" => providers.image_generation.configured = CapabilityTarget::Off,
            "capabilities-automatic" => providers.image_generation.harnesses.clear(),
            "providers-http" => {
                let first = &mut providers.image_generation.providers[0];
                first.base_url = "http://images.example.org".into();
                first.allow_insecure_http = true;
                first.insecure_http_warning = true;
            }
            _ => {}
        }
        resolve_gallery(&mut providers.image_generation, None);
        let mut state = ProviderSettingsState::default();
        state.apply_status(providers.clone());
        if scene == "providers-unsaved"
            && let Some(draft) = state.draft.as_mut()
        {
            draft.name = "OpenAI Images (draft)".into();
        }
        let recovery = scene == "copy-recovery";
        let backend = Self {
            copies: std::sync::Mutex::new(CopyStorage {
                retention: if recovery {
                    CopyRetention::SevenDays
                } else {
                    CopyRetention::Forever
                },
                bytes: 5 << 29,
                copies: 6,
                prepared: u64::from(recovery),
                review_updates: u64::from(recovery),
                removing: u64::from(recovery),
                incomplete: recovery,
            }),
            access: std::sync::Mutex::new(InstanceAccess {
                mode: AccessChoice::AskFirst.mode().id(),
                source: Some(AccessSource::User),
                version: Some("initial".into()),
                conflict: false,
                auto_notice: None,
                complete: false,
            }),
            capabilities: std::sync::Mutex::new(providers),
            home: std::sync::Arc::new(std::sync::Mutex::new(GalleryHome::for_scene(scene))),
            #[cfg(test)]
            opened: std::sync::Mutex::default(),
            #[cfg(test)]
            saved_after_guidance: std::sync::Mutex::default(),
            actions: std::sync::Mutex::new(sample_actions(scene)),
        };
        (backend, state)
    }
}

impl LeverBackend for GalleryBackend {
    fn instance_access(&self, _: &str, change: Option<AccessChange>) -> Result<InstanceAccess, BackendError> {
        let mut access = self
            .access
            .lock()
            .map_err(|_| BackendError::Transport("The gallery stopped.".into()))?;
        if let Some(change) = change {
            access.conflict = access.version.as_ref() != Some(&change.version);
            if !access.conflict {
                access.complete = true;
                access.mode = change.choice.mode().id();
                access.version = Some(access.mode.clone());
            }
        }
        Ok(access.clone())
    }

    fn paired_home(&self, query: crate::backend::home::Query) -> Result<crate::backend::home::Answer, BackendError> {
        self.home_query(query)
    }

    fn agent_home(&self, request: AgentHomeRequest) -> Result<AgentHomeReply, BackendError> {
        self.home
            .lock()
            .ok()
            .and_then(|mut home| home.answer(request))
            .ok_or_else(|| BackendError::Refused {
                code: "refused".into(),
                message: "The saved definition changed.".into(),
            })
    }

    fn project_guidance(&self, project: &str) -> Result<Guidance, BackendError> {
        let guidance = self
            .home
            .lock()
            .map(|home| home.guidance(project))
            .map_err(|_| BackendError::Transport("The gallery stopped.".into()));
        #[cfg(test)]
        if let Some(edit) = self.saved_after_guidance.lock().unwrap().take() {
            self.agent_home(edit)?;
        }
        guidance
    }

    fn open_file(&self, path: &str) -> Result<(), BackendError> {
        #[cfg(test)]
        if let Ok(mut opened) = self.opened.lock() {
            opened.push(path.into());
        }
        let _ = path;
        Ok(())
    }

    fn status(&self) -> Result<StatusInfo, BackendError> {
        Ok(StatusInfo {
            lever_version: "0.1.0".into(),
            harness_started: false,
            harnesses: vec![],
            free_hosted_models: false,
            models_chosen: true,
            default_mode: Some("ask-first".into()),
            new_thread: NewThreadStart::default(),
            last_pick: LastPick::default(),
            settings_path: None,
            settings_error: None,
        })
    }

    fn instances(&self) -> Result<InstancesSnapshot, BackendError> {
        Ok(InstancesSnapshot {
            copy_retention: self.copy_storage()?.retention,
            ..sample_snapshot()
        })
    }

    fn check_instances(&self, _id: Option<&str>) -> Result<InstancesSnapshot, BackendError> {
        self.instances()
    }

    fn add_instance(
        &self,
        instance: HarnessInstanceConfig,
        secrets: BTreeMap<String, SecretValue>,
    ) -> Result<HarnessInstanceStatus, BackendError> {
        let sensitive_env_set = secrets.keys().cloned().collect();
        let installed = sample_snapshot()
            .instances
            .iter()
            .any(|other| other.config.program == instance.program && other.installed);
        Ok(HarnessInstanceStatus {
            config: instance,
            builtin: false,
            installed,
            state: if installed {
                InstanceState::NotSignedIn
            } else {
                InstanceState::NotInstalled
            },
            version: None,
            signed_in_as: None,
            state_detail: None,
            sensitive_env_set,
            keyring_locked: false,
        })
    }

    fn instance_revision(&self, _instance: &HarnessInstanceConfig) -> Result<String, BackendError> {
        Ok("gallery".into())
    }

    fn save_instance(
        &self,
        instance: HarnessInstanceConfig,
        _revision: Option<String>,
    ) -> Result<HarnessInstanceStatus, BackendError> {
        let builtin = sample_snapshot()
            .instances
            .iter()
            .any(|i| i.builtin && i.config.id == instance.id);
        Ok(HarnessInstanceStatus {
            config: instance,
            builtin,
            installed: true,
            state: InstanceState::SignedIn,
            version: Some("2.1.4".into()),
            signed_in_as: Some("person@example.org".into()),
            state_detail: None,
            sensitive_env_set: vec![],
            keyring_locked: false,
        })
    }

    fn remove_instance(&self, _id: &str) -> Result<(), BackendError> {
        Ok(())
    }

    fn reset_instance(&self, id: &str) -> Result<HarnessInstanceStatus, BackendError> {
        sample_snapshot()
            .instances
            .into_iter()
            .find(|i| i.config.id == id)
            .ok_or_else(|| BackendError::Refused {
                code: "no-instance".into(),
                message: format!("There is no harness instance '{id}'."),
            })
    }

    fn set_instance_secret(
        &self,
        instance: &str,
        name: &str,
        _value: SecretValue,
    ) -> Result<HarnessInstanceStatus, BackendError> {
        let mut status = self.reset_instance(instance)?;
        status.config.env.remove(name);
        if !status.config.sensitive_env.iter().any(|k| k == name) {
            status.config.sensitive_env.push(name.to_string());
        }
        if !status.sensitive_env_set.iter().any(|k| k == name) {
            status.sensitive_env_set.push(name.to_string());
        }
        status.keyring_locked = false;
        Ok(status)
    }

    fn remove_instance_secret(&self, instance: &str, name: &str) -> Result<HarnessInstanceStatus, BackendError> {
        let mut status = self.reset_instance(instance)?;
        status.config.sensitive_env.retain(|k| k != name);
        status.sensitive_env_set.retain(|k| k != name);
        Ok(status)
    }

    fn set_free_models(&self, _instance: &str, _enabled: bool) -> Result<(), BackendError> {
        Ok(())
    }

    fn models_in(
        &self,
        _cwd: Option<&str>,
        instance: &str,
        _refresh: bool,
        _include_hidden: bool,
    ) -> Result<Offer, BackendError> {
        Ok(sample_offer(instance))
    }

    fn efforts_in(&self, _cwd: Option<&str>, _instance: &str, _model: &str) -> Result<Vec<EffortInfo>, BackendError> {
        Ok(sample_efforts())
    }

    fn set_project_start(&self, _change: crowbar_protocol::lever::SetProjectStart) -> Result<(), BackendError> {
        Ok(())
    }

    fn project_info(&self, project: &str) -> Result<ProjectInfo, BackendError> {
        let info = self.actions.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        Ok(ProjectInfo {
            id: project.into(),
            ..info.clone()
        })
    }

    fn update_project(&self, change: UpdateProject) -> Result<String, BackendError> {
        let mut info = self.actions.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if change.expected_revision.as_deref() != Some(&info.revision) {
            return Err(BackendError::Refused {
                code: "project-changed".into(),
                message: "The project changed, so nothing was saved. Check its actions and try again.".into(),
            });
        }
        if let Some(scripts) = change.scripts {
            let trusted = info.trusted_setup.take().unwrap_or_default();
            info.trusted_setup = Some(
                trusted
                    .into_iter()
                    .filter(|trust| {
                        scripts
                            .iter()
                            .any(|script| script.id == trust.script_id && info.scripts.contains(script))
                    })
                    .collect(),
            );
            info.scripts = scripts;
        }
        if let Some(trusted) = change.trusted_setup {
            info.trusted_setup = Some(trusted);
        }
        info.revision.push('+');
        Ok(info.revision.clone())
    }

    fn set_new_thread(&self, new_thread: NewThreadStart) -> Result<NewThreadStart, BackendError> {
        Ok(new_thread)
    }

    fn copy_storage(&self) -> Result<CopyStorage, BackendError> {
        Ok(self
            .copies
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone())
    }

    fn set_copy_retention(&self, change: SetCopyRetention) -> Result<(), BackendError> {
        let mut copies = self.copies.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if copies.retention != change.expected {
            return Err(BackendError::Refused {
                code: "refused".into(),
                message: "Copy settings changed. Refresh and choose again.".into(),
            });
        }
        copies.retention = change.retention;
        Ok(())
    }

    fn set_delegation(
        &self,
        _expected: DelegationSettings,
        _delegation: DelegationSettings,
    ) -> Result<(), BackendError> {
        Ok(())
    }

    fn set_project_delegation(
        &self,
        _expected: Vec<ProjectDelegation>,
        _projects: Vec<ProjectDelegation>,
    ) -> Result<(), BackendError> {
        Ok(())
    }

    fn set_title_model(&self, titles: TitleModel) -> Result<TitleModel, BackendError> {
        Ok(titles)
    }

    fn launch_sign_in(&self, _instance_id: &str) -> Result<(), BackendError> {
        Ok(())
    }

    fn vendor_app(&self, recipe: &str) -> Result<VendorAppDetails, BackendError> {
        Ok(sample_vendor_app(recipe))
    }

    fn install_vendor_app(
        &self,
        _recipe: &str,
        _revision: RecipeRevision,
        on_output: &mut (dyn FnMut(&str) + Send),
    ) -> Result<(), BackendError> {
        on_output("Downloading Claude Code 2.1.340\n");
        Ok(())
    }

    fn read_drawer_place(&self) -> DrawerPlace {
        DrawerPlace {
            fraction: Some(0.38),
            popped: false,
        }
    }

    fn write_drawer_place(&self, _place: DrawerPlace) -> Result<(), BackendError> {
        Ok(())
    }

    fn project_capability_status(&self, folder: &str) -> Result<ProjectCapabilityStatus, BackendError> {
        let snapshot = self
            .capabilities
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let path = Path::new(folder);
        let applicable = snapshot
            .project_capabilities
            .iter()
            .filter(|rule| path.starts_with(&rule.folder));
        let effective = ProjectCapabilityRule::effective(applicable.clone().map(|p| &p.image_generation));
        let inherited = applicable.filter(|p| Path::new(&p.folder) != path).cloned().collect();
        let mut image = snapshot.image_generation.clone();
        resolve_gallery(&mut image, effective.as_ref());
        Ok(ProjectCapabilityStatus {
            folder: folder.into(),
            inherited,
            effective,
            state: image.state,
            resolved: image.resolved,
            reason: image.reason,
            reason_code: image.reason_code,
        })
    }

    fn capability_request(&self, request: ClientRequest) -> Result<CapabilityStatus, BackendError> {
        let mut snapshot = self
            .capabilities
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let ClientRequest::SetProjectCapabilities { expected, projects } = request {
            if expected != snapshot.project_capabilities {
                return Err(BackendError::Refused {
                    code: "refused".into(),
                    message: "The folder limits changed.".into(),
                });
            }
            snapshot.project_capabilities = projects;
            return Ok(snapshot.clone());
        }
        let image = &mut snapshot.image_generation;
        match request {
            ClientRequest::AddProvider { mut provider, api_key } => {
                if api_key.is_some() {
                    provider
                        .api_key_secret
                        .get_or_insert_with(|| crowbar_protocol::lever::DEFAULT_PROVIDER_SECRET_NAME.into());
                }
                image.providers.push(ProviderStatusWire {
                    base_url: provider.effective_base_url().into(),
                    default_model: provider.effective_default_model().into(),
                    insecure_http_warning: provider.allow_insecure_http,
                    key_status: if api_key.is_some() {
                        ProviderKeyStatus::Set
                    } else if provider.needs_secret() {
                        ProviderKeyStatus::NotSet
                    } else {
                        ProviderKeyStatus::NotRequired
                    },
                    id: provider.id,
                    kind: provider.kind,
                    name: provider.name,
                    models: provider.models,
                    enabled: provider.enabled,
                    api_key_secret: provider.api_key_secret,
                    allow_insecure_http: provider.allow_insecure_http,
                });
            }
            ClientRequest::UpdateProvider { provider, .. } => {
                if let Some(existing) = image.providers.iter_mut().find(|p| p.id == provider.id) {
                    if existing.base_url != provider.effective_base_url() {
                        existing.key_status = ProviderKeyStatus::NotSet;
                    }
                    existing.base_url = provider.effective_base_url().into();
                    existing.default_model = provider.effective_default_model().into();
                    existing.name = provider.name;
                    existing.models = provider.models;
                    existing.enabled = provider.enabled;
                    if provider.api_key_secret.is_some() {
                        existing.api_key_secret = provider.api_key_secret;
                    }
                    existing.allow_insecure_http = provider.allow_insecure_http;
                    existing.insecure_http_warning = provider.allow_insecure_http;
                    if existing.api_key_secret.is_none() {
                        existing.key_status = ProviderKeyStatus::NotRequired;
                    } else if existing.key_status == ProviderKeyStatus::NotRequired {
                        existing.key_status = ProviderKeyStatus::NotSet;
                    }
                }
            }
            ClientRequest::RemoveProvider { id, .. } => {
                image.providers.retain(|p| p.id != id);
                if image.configured.provider() == Some(&id) {
                    image.configured = CapabilityTarget::Off;
                }
            }
            ClientRequest::SetProviderSecret { provider, value, .. } => {
                if value.as_str().trim() != value.as_str() {
                    return Err(BackendError::Transport(
                        "Remove surrounding spaces from the API key.".into(),
                    ));
                }
                if let Some(p) = image.providers.iter_mut().find(|p| p.id == provider) {
                    p.key_status = ProviderKeyStatus::Set;
                    p.api_key_secret
                        .get_or_insert_with(|| crowbar_protocol::lever::DEFAULT_PROVIDER_SECRET_NAME.into());
                }
            }
            ClientRequest::RemoveProviderSecret { provider, .. } => {
                if let Some(p) = image.providers.iter_mut().find(|p| p.id == provider) {
                    if ProviderSettingsState::from_wire(p).requires_secret() {
                        p.key_status = ProviderKeyStatus::NotSet;
                    } else {
                        p.key_status = ProviderKeyStatus::NotRequired;
                        p.api_key_secret = None;
                    }
                }
            }
            ClientRequest::SetCapabilities { capabilities } => image.configured = capabilities.image_generation,
            _ => return Err(BackendError::Transport("Unknown gallery request.".into())),
        }
        resolve_gallery(image, None);
        Ok(snapshot.clone())
    }
}

fn resolve_gallery(image: &mut ImageGenerationStatusWire, limit: Option<&ProjectCapabilityRule>) {
    let harnesses = image.harnesses.iter().map(|h| RouteCandidate {
        backend: CapabilityBackend::Harness,
        id: h.instance.as_str(),
        readiness: if h.ready {
            BackendReadiness::Ready
        } else {
            BackendReadiness::NotRunnable
        },
    });
    let providers = image.providers.iter().map(|p| RouteCandidate {
        backend: CapabilityBackend::Provider,
        id: p.id.as_str(),
        readiness: match p.key_status {
            _ if !p.enabled => BackendReadiness::Disabled,
            ProviderKeyStatus::Set | ProviderKeyStatus::NotRequired => BackendReadiness::Ready,
            ProviderKeyStatus::NotSet => BackendReadiness::KeyNotSet,
            ProviderKeyStatus::Locked => BackendReadiness::KeyringLocked,
        },
    });
    let candidates = harnesses.chain(providers).collect::<Vec<_>>();
    let (route, model) = resolve_image_route(&image.configured, limit, None, None, &candidates);
    image.reason_code = route.reason();
    image.state = route.availability();
    image.resolved = match route {
        Route::Resolved(CapabilityBackend::Harness, id) => {
            image
                .harnesses
                .iter()
                .find(|h| h.instance == id)
                .map(|h| CapabilityResolvedTarget::Harness {
                    instance: h.instance.clone(),
                    name: h.name.clone(),
                    model: h.model.clone(),
                    capability_label: h.capability_label.clone(),
                })
        }
        Route::Resolved(CapabilityBackend::Provider, id) => {
            image
                .providers
                .iter()
                .find(|p| p.id == id)
                .map(|p| CapabilityResolvedTarget::Provider {
                    provider: p.id.clone(),
                    provider_name: p.name.clone(),
                    model: model.unwrap_or(&p.default_model).into(),
                })
        }
        _ => None,
    };
}

/// What `vendor-apps show` says of the Claude Code recipe CrowbarOS ships.
pub(crate) fn sample_vendor_app(recipe: &str) -> VendorAppDetails {
    VendorAppDetails {
        name: recipe.to_string(),
        title: "Claude Code".into(),
        description: "Anthropic's coding agent for the terminal".into(),
        kind: crowbar_actions::vendor_apps::recipe::AppKind::Download,
        address: None,
        taken_from: None,
        commands: Vec::new(),
        commands_added: Vec::new(),
        held: None,
        group: Some(crowbar_actions::vendor_apps::recipe::Group::Develop),
        maker: Some("Anthropic".into()),
        about: None,
        notes: vec![],
        homepage: Some("https://claude.com/product/claude-code".into()),
        format: Some("binary".into()),
        updates_itself: Some(true),
        needs_root: false,
        source: "shipped".into(),
        replaces_shipped: false,
        recipe_path: Some(format!(
            "{}/{recipe}.toml",
            crowbar_actions::vendor_apps::recipe::SHIPPED_RECIPES_DIR
        )),
        recipe_error: None,
        toml: Some(include_str!("../../../libs/crowbar-actions/recipes/claude-code.toml").into()),
        origin: Some("https://downloads.claude.ai/claude-code-releases".into()),
        entry: None,
        installed: false,
        version: None,
        version_error: None,
        running: Vec::new(),
        installed_path: None,
        links: BTreeMap::new(),
        creates: vec![format!("{}/claude", crowbar_actions::apps::PERSONAL_BIN)],
        root_packages: vec![],
        root_install: vec![],
        root_remove: vec![],
        system: None,
        missing_packages: vec![],
        missing_packages_bytes: None,
        removes_packages: vec![],
        removes_packages_error: None,
        keeps: vec![],
        trash_error: None,
        trash_waits_for: Vec::new(),
        work: vec![],
        holds: None,
        setup: None,
        next: None,
        latest: None,
        latest_error: None,
    }
}

fn sample_snapshot() -> InstancesSnapshot {
    let mut work_env = BTreeMap::new();
    work_env.insert("OPENAI_BASE_URL".into(), "https://models.example.org/v1".into());
    InstancesSnapshot {
        copy_retention: Default::default(),
        project_delegation: vec![],
        instances: vec![
            HarnessInstanceStatus {
                config: HarnessInstanceConfig {
                    id: "opencode".into(),
                    kind: HarnessKind::OpenCode,
                    name: "OpenCode".into(),
                    accent: "#49D7E8".into(),
                    enabled: true,
                    program: DEFAULT_OPENCODE_PROGRAM.into(),
                    config_dir: None,
                    args: vec!["acp".into()],
                    env: BTreeMap::new(),
                    sensitive_env: vec![],
                    free_hosted_models: false,
                    background_compaction: None,
                    prompt_suggestions: true,
                    models: InstanceModelsConfig {
                        hidden: vec!["openai/gpt-4o-mini".into()],
                        starred: vec!["anthropic/claude-sonnet-4".into()],
                        order: vec!["anthropic/claude-sonnet-4".into(), "openai/gpt-5".into()],
                        added: vec![AddedModel {
                            id: "local/qwen-coder".into(),
                            name: "Qwen Coder (local)".into(),
                            provider: Some("ollama".into()),
                            provider_name: Some("Ollama".into()),
                        }],
                    },
                    watch_paths: vec![],
                },
                builtin: true,
                installed: true,
                state: InstanceState::SignedIn,
                version: Some("2.1.4".into()),
                signed_in_as: Some("person@example.org".into()),
                state_detail: None,
                sensitive_env_set: vec![],
                keyring_locked: false,
            },
            HarnessInstanceStatus {
                config: HarnessInstanceConfig {
                    id: "claude-code".into(),
                    kind: HarnessKind::ClaudeCode,
                    name: "Claude Code".into(),
                    accent: "#D97757".into(),
                    enabled: false,
                    program: "~/.local/bin/claude".into(),
                    config_dir: None,
                    args: vec![],
                    env: BTreeMap::new(),
                    sensitive_env: vec![],
                    free_hosted_models: false,
                    background_compaction: None,
                    prompt_suggestions: true,
                    models: InstanceModelsConfig::default(),
                    watch_paths: vec![],
                },
                builtin: true,
                installed: false,
                state: InstanceState::Off,
                version: None,
                signed_in_as: None,
                state_detail: None,
                sensitive_env_set: vec![],
                keyring_locked: false,
            },
            HarnessInstanceStatus {
                config: HarnessInstanceConfig {
                    id: "opencode-work".into(),
                    kind: HarnessKind::OpenCode,
                    name: "Work".into(),
                    accent: "#5EC287".into(),
                    enabled: true,
                    program: DEFAULT_OPENCODE_PROGRAM.into(),
                    config_dir: Some(format!("~/{}/harnesses/opencode-work", crowbar_fs::PERSON_CONFIG_DIR)),
                    args: vec!["acp".into()],
                    env: work_env,
                    sensitive_env: vec![],
                    free_hosted_models: false,
                    background_compaction: None,
                    prompt_suggestions: true,
                    models: InstanceModelsConfig::default(),
                    watch_paths: vec![],
                },
                builtin: false,
                installed: true,
                state: InstanceState::NotSignedIn,
                version: Some("2.1.4".into()),
                signed_in_as: None,
                state_detail: None,
                sensitive_env_set: vec![],
                keyring_locked: false,
            },
        ],
        new_thread: NewThreadStart {
            remembered_modes: Default::default(),
            instance: Some("opencode".into()),
            model: Some("anthropic/claude-sonnet-4".into()),
            effort: Some("high".into()),
            switches: Default::default(),
            mode: Some("ask-first".into()),
        },
        last_pick: LastPick {
            instance: Some("opencode".into()),
            model: Some("openai/gpt-5".into()),
            effort: Some("medium".into()),
        },
        titles: TitleModel::default(),
        delegation: DelegationSettings::default(),
        settings_path: Some(format!(
            "/home/crowbar/{}/{}",
            crowbar_fs::PERSON_CONFIG_DIR,
            crowbar_protocol::lever::SETTINGS_FILE_NAME
        )),
        settings_error: None,
    }
}

fn titles_snapshot() -> InstancesSnapshot {
    let mut snapshot = sample_snapshot();
    if let Some(claude) = snapshot.instances.iter_mut().find(|i| i.config.id == "claude-code") {
        claude.config.enabled = true;
        claude.installed = true;
        claude.state = InstanceState::SignedIn;
        claude.version = Some("2.1.4".into());
        claude.signed_in_as = Some("person@example.org".into());
    }
    snapshot.titles = TitleModel {
        instance: Some("claude-code".into()),
        model: Some("haiku".into()),
    };
    snapshot
}

fn claude_switches() -> Vec<SwitchInfo> {
    [
        (
            "fast",
            "Fast",
            "Faster replies that use credits at a higher rate, even when your plan has usage left.",
        ),
        (
            "ultracode",
            "Ultracode",
            "Can start many subagents on each task and use many more tokens.",
        ),
    ]
    .into_iter()
    .map(|(id, name, description)| SwitchInfo {
        id: id.into(),
        name: name.into(),
        description: description.into(),
    })
    .collect()
}

fn claude_code_offer(instance: &str) -> Offer {
    let model = |id: &str, name: &str| ModelInfo {
        auto_unavailable: false,
        id: id.into(),
        name: name.into(),
        provider: None,
        provider_name: None,
        starred: false,
        added: false,
        switches: Some(Vec::new()),
    };
    Offer {
        instance: Some(instance.into()),
        supported: true,
        models: vec![
            ModelInfo {
                switches: Some(claude_switches()),
                ..model("opus", "Opus")
            },
            model("sonnet", "Sonnet"),
            model("haiku", "Haiku"),
        ],
        default_model: Some("sonnet".into()),
        free_hosted_models: false,
        access_source: None,
        requires_mode: false,
        modes: vec![],
        steering: true,
    }
}

fn sample_offer(instance: &str) -> Offer {
    if instance == "claude-code" {
        return claude_code_offer(instance);
    }
    if instance == "example-acp" {
        return Offer {
            instance: Some(instance.into()),
            supported: false,
            ..Offer::default()
        };
    }
    Offer {
        instance: Some(instance.into()),
        supported: true,
        models: vec![
            ModelInfo {
                auto_unavailable: false,
                id: "anthropic/claude-sonnet-4".into(),
                name: "Claude Sonnet 4".into(),
                provider: Some("anthropic".into()),
                provider_name: Some("Anthropic".into()),
                starred: true,
                added: false,
                switches: Some(Vec::new()),
            },
            ModelInfo {
                auto_unavailable: false,
                id: "openai/gpt-5".into(),
                name: "GPT-5".into(),
                provider: Some("openai".into()),
                provider_name: Some("OpenAI".into()),
                starred: false,
                added: false,
                switches: Some(Vec::new()),
            },
            ModelInfo {
                auto_unavailable: false,
                id: "openai/gpt-4o-mini".into(),
                name: "GPT-4o mini".into(),
                provider: Some("openai".into()),
                provider_name: Some("OpenAI".into()),
                starred: false,
                added: false,
                switches: Some(Vec::new()),
            },
            ModelInfo {
                auto_unavailable: false,
                id: "local/qwen-coder".into(),
                name: "Qwen Coder (local)".into(),
                provider: Some("ollama".into()),
                provider_name: Some("Ollama".into()),
                starred: false,
                added: true,
                switches: Some(Vec::new()),
            },
        ],
        default_model: Some("anthropic/claude-sonnet-4".into()),
        free_hosted_models: false,
        access_source: None,
        requires_mode: false,
        modes: vec![],
        steering: true,
    }
}

fn sample_efforts() -> Vec<EffortInfo> {
    vec![
        EffortInfo {
            id: "low".into(),
            name: "Low".into(),
        },
        EffortInfo {
            id: "medium".into(),
            name: "Medium".into(),
        },
        EffortInfo {
            id: "high".into(),
            name: "High".into(),
        },
    ]
}

fn sample_provider_snapshot() -> CapabilityStatus {
    CapabilityStatus {
        project_capabilities: vec![],
        image_generation: ImageGenerationStatusWire {
            state: CapabilityAvailability::Ambiguous,
            configured: CapabilityTarget::Auto,
            resolved: None,
            reason: None,
            reason_code: None,
            providers: ProviderKind::ALL
                .into_iter()
                .map(|kind| ProviderStatusWire {
                    id: kind.as_str().into(),
                    kind,
                    name: kind.label().into(),
                    base_url: kind.default_base_url().into(),
                    default_model: kind.default_model().into(),
                    models: vec![kind.default_model().into()],
                    enabled: true,
                    key_status: match kind {
                        ProviderKind::OpenaiImages => ProviderKeyStatus::Set,
                        ProviderKind::GoogleGemini => ProviderKeyStatus::NotSet,
                    },
                    api_key_secret: Some(crowbar_protocol::lever::DEFAULT_PROVIDER_SECRET_NAME.into()),
                    allow_insecure_http: false,
                    insecure_http_warning: false,
                })
                .collect(),
            harnesses: vec![CapabilityHarnessWire {
                instance: "antigravity".into(),
                name: "Antigravity".into(),
                model: Some("gemini-4-neon".into()),
                capability_label: Some("image-generator".into()),
                ready: true,
            }],
        },
        settings_error: None,
    }
}

pub(crate) fn state_for_scene(scene: &str) -> Result<LeverSettingsState, String> {
    let (backend, _) = GalleryBackend::for_scene(scene);
    match scene {
        "connecting" => Ok(LeverSettingsState::new(PageId::Harnesses)),
        "codex-access" => {
            let mut state = LeverSettingsState::new(PageId::Harnesses);
            state.load_initial(&backend);
            let mut snapshot = sample_snapshot();
            let instance = &mut snapshot.instances[0];
            let kind = HarnessKind::from_word("codex").ok_or("Missing Codex")?;
            instance.config.kind = kind;
            instance.config.id = "codex".into();
            instance.config.name = kind.label().into();
            instance.config.program = kind.default_program().ok_or("Missing program")?.into();
            instance.config.args.clear();
            instance.version = Some("0.180.0".into());
            state.apply_snapshot(snapshot);
            state.select_instance_local("codex");
            Ok(state)
        }
        "harnesses" | "unsaved" | "many-models" | "settings-error" => {
            let mut s = LeverSettingsState::new(PageId::Harnesses);
            s.load_initial(&backend);
            match scene {
                "unsaved" => {
                    if let Some(draft) = s.draft.as_mut() {
                        draft.name = "OpenCode Personal".into();
                    }
                }
                "many-models" => {
                    let mut snapshot = sample_snapshot();
                    snapshot.instances[0].config.name = "OpenCode · Research and engineering".into();
                    s.apply_snapshot(snapshot);
                    let mut offer = sample_offer("opencode");
                    offer.models.extend((1..=12).map(|i| ModelInfo {
                        auto_unavailable: false,
                        id: format!("local/research/document-analysis-and-retrieval-{i:02}"),
                        name: format!("Research {i:02} · Document analysis and retrieval"),
                        provider: None,
                        provider_name: None,
                        starred: false,
                        added: false,
                        switches: Default::default(),
                    }));
                    s.apply_offer(offer);
                }
                "settings-error" => {
                    let mut snapshot = sample_snapshot();
                    snapshot.settings_error =
                        Some("Unknown harness type on line 17. Check the harness entry in lever.json.".into());
                    s.apply_snapshot(snapshot);
                }
                _ => {}
            }
            Ok(s)
        }
        "harness-default" => {
            let mut s = LeverSettingsState::new(PageId::Harnesses);
            s.load_initial(&backend);
            let mut snapshot = sample_snapshot();
            let instance = snapshot
                .instances
                .iter_mut()
                .find(|i| i.config.id == "opencode-work")
                .ok_or("Missing Work instance")?;
            instance.config.id = "example-acp".into();
            instance.config.kind = HarnessKind::Acp;
            instance.config.program = "example-acp".into();
            instance.config.config_dir = None;
            instance.config.args.clear();
            instance.config.env.clear();
            instance.state = InstanceState::Ready;
            s.apply_snapshot(snapshot);
            s.select_instance_local("example-acp");
            s.preload_selected_models(&backend);
            Ok(s)
        }
        "sensitive-set" => {
            let mut s = LeverSettingsState::new(PageId::Harnesses);
            s.load_initial(&backend);
            let mut snap = sample_snapshot();
            if let Some(work) = snap.instances.iter_mut().find(|i| i.config.id == "opencode-work") {
                work.config.sensitive_env = vec!["OPENAI_API_KEY".into(), "ANTHROPIC_API_KEY".into()];
                work.sensitive_env_set = vec!["OPENAI_API_KEY".into()];
                work.keyring_locked = false;
                work.state = InstanceState::SignedIn;
            }
            s.apply_snapshot(snap);
            s.select_instance_local("opencode-work");
            Ok(s)
        }
        "sensitive-locked" => {
            let mut s = LeverSettingsState::new(PageId::Harnesses);
            s.load_initial(&backend);
            let mut snap = sample_snapshot();
            if let Some(work) = snap.instances.iter_mut().find(|i| i.config.id == "opencode-work") {
                work.config.sensitive_env = vec!["OPENAI_API_KEY".into()];
                work.sensitive_env_set = vec![];
                work.keyring_locked = true;
                work.state = InstanceState::Locked;
                work.state_detail = Some("Keyring is locked. Unlock the desktop to use this harness.".into());
            }
            s.apply_snapshot(snap);
            s.select_instance_local("opencode-work");
            Ok(s)
        }
        "add-step-1" => {
            let mut s = LeverSettingsState::new(PageId::Harnesses);
            s.load_initial(&backend);
            let mut wizard = AddHarnessWizard::new();
            wizard.select_kind(HarnessKind::ClaudeCode);
            s.add_wizard = Some(wizard);
            Ok(s)
        }
        "add-step-2" => {
            let mut s = LeverSettingsState::new(PageId::Harnesses);
            s.load_initial(&backend);
            let mut w = AddHarnessWizard::new();
            w.select_kind(HarnessKind::ClaudeCode);
            w.step = AddStep::Identity;
            w.set_name("Claude Work".into());
            w.set_accent("#5EC287".into());
            s.add_wizard = Some(w);
            Ok(s)
        }
        "add-step-3" => {
            let mut s = LeverSettingsState::new(PageId::Harnesses);
            s.load_initial(&backend);
            let mut w = AddHarnessWizard::new();
            w.select_kind(HarnessKind::ClaudeCode);
            w.set_name("Claude Work".into());
            w.set_accent("#5EC287".into());
            w.step = AddStep::Settings;
            w.env
                .push(("ANTHROPIC_BASE_URL".into(), "https://models.example.org".into()));
            s.add_wizard = Some(w);
            Ok(s)
        }
        "project-instructions"
        | "project-instructions-empty"
        | "project-actions"
        | "project-actions-empty"
        | "project-capabilities"
        | "project-capabilities-off"
        | "project-capabilities-missing" => {
            let mut s = LeverSettingsState::new(PageId::Projects);
            s.load_initial(&backend);
            Ok(s)
        }
        "threads" => {
            let mut s = LeverSettingsState::new(PageId::Threads);
            s.load_initial(&backend);
            s.set_page(PageId::Threads, &backend);
            Ok(s)
        }
        "threads-titles" | "threads-switches" | "project-limits" => {
            let mut s = LeverSettingsState::new(PageId::Threads);
            s.load_initial(&backend);
            let mut snapshot = titles_snapshot();
            if scene == "threads-switches" {
                snapshot.new_thread = NewThreadStart {
                    remembered_modes: Default::default(),
                    instance: Some("claude-code".into()),
                    model: Some("opus".into()),
                    effort: Some("high".into()),
                    switches: [("ultracode".to_owned(), true)].into(),
                    mode: Some("ask-first".into()),
                };
            }
            if scene == "project-limits" {
                snapshot.project_delegation = vec![
                    ProjectDelegation {
                        folder: "/home/crowbar/Projects/tide".into(),
                        allowed: ["opencode".into(), "opencode-work".into()].into(),
                    },
                    ProjectDelegation {
                        folder: "/home/crowbar/Projects/tide/release".into(),
                        allowed: Default::default(),
                    },
                ];
            }
            s.apply_snapshot(snapshot);
            s.set_page(PageId::Threads, &backend);
            Ok(s)
        }
        "general" | "copy-recovery" => {
            let mut s = LeverSettingsState::new(PageId::General);
            s.load_initial(&backend);
            s.set_page(PageId::General, &backend);
            Ok(s)
        }
        scene if SCENES.contains(&scene) && (scene.starts_with("providers-") || scene.starts_with("capabilities-")) => {
            let mut s = LeverSettingsState::new(if scene.starts_with("providers-") {
                PageId::Providers
            } else {
                PageId::Capabilities
            });
            s.load_initial(&backend);
            Ok(s)
        }
        "stopped" => {
            let mut s = LeverSettingsState::new(PageId::Harnesses);
            s.apply_disconnected(crate::backend::RECONNECT_HINT.into());
            Ok(s)
        }
        "install-confirm" | "installing" | "install-failed" | "installed" => {
            let mut s = LeverSettingsState::new(PageId::Harnesses);
            s.load_initial(&backend);
            s.select_instance_local("claude-code");
            let recipe = s
                .request_install("claude-code")
                .ok_or("Claude Code has nothing to install")?;
            s.apply_install_details("claude-code", backend.vendor_app(&recipe));
            if scene == "install-confirm" {
                return Ok(s);
            }
            s.execute_confirm(&backend);
            s.apply_install_output("Fetching Claude Code 2.1.340 for linux-x64\n");
            match scene {
                "installing" => {}
                "install-failed" => {
                    let failed = Err(BackendError::Refused {
                        code: "unavailable".into(),
                        message: "https://downloads.claude.ai/claude-code-releases/2.1.340/linux-x64/claude.zst \
                                  answered with HTTP status 503"
                            .into(),
                    });
                    s.apply_install_result(failed, &backend);
                }
                _ => {
                    s.apply_install_result(Ok(()), &backend);
                    let mut looked = sample_snapshot();
                    if let Some(claude) = looked.instances.iter_mut().find(|i| i.config.id == "claude-code") {
                        claude.config.enabled = true;
                        claude.installed = true;
                        claude.state = InstanceState::NotSignedIn;
                        claude.version = Some("2.1.340".into());
                    }
                    s.apply_snapshot(looked);
                }
            }
            Ok(s)
        }
        other => Err(format!(
            "unknown gallery scene '{other}' (expected one of: {})",
            SCENES.join(", ")
        )),
    }
}
