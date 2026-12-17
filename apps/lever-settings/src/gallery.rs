// SPDX-License-Identifier: MIT
//! Fixed-fixture gallery scenes for capturing each Lever Settings page and
//! state without a live Lever service. Built only with `--features gallery`.

use crate::backend::{BackendError, LeverBackend};
use crate::drawer_place::DrawerPlace;
use crate::state::{AddHarnessWizard, AddStep, LeverSettingsState, PageId};
use crowbar_actions::vendor_apps::VendorAppDetails;
use crowbar_protocol::lever::{
    AddedModel, DEFAULT_OPENCODE_PROGRAM, DelegationSettings, EffortInfo, HarnessInstanceConfig, HarnessInstanceStatus,
    HarnessKind, InstanceModelsConfig, InstanceState, InstancesSnapshot, LastPick, ModelInfo, NewThreadStart, Offer,
    ProjectDelegation, SecretValue, StatusInfo, TitleModel,
};
use crowbar_vendor_apps::RecipeRevision;
use std::collections::BTreeMap;

pub(crate) const SCENES: &[&str] = &[
    "harnesses",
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
    "project-limits",
    "general",
    "stopped",
    "install-confirm",
    "installing",
    "install-failed",
    "installed",
];

pub(crate) struct GalleryBackend;

impl LeverBackend for GalleryBackend {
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
        Ok(sample_snapshot())
    }

    fn check_instances(&self, _id: Option<&str>) -> Result<InstancesSnapshot, BackendError> {
        Ok(sample_snapshot())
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

    fn set_new_thread(&self, new_thread: NewThreadStart) -> Result<NewThreadStart, BackendError> {
        Ok(new_thread)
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
        on_output: &mut dyn FnMut(&str),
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
}

/// What `vendor-apps show` says of the Claude Code recipe CrowbarOS ships.
pub(crate) fn sample_vendor_app(recipe: &str) -> VendorAppDetails {
    VendorAppDetails {
        name: recipe.to_string(),
        description: "Claude Code, Anthropic's coding agent for the terminal".into(),
        format: Some("binary".into()),
        updates_itself: Some(true),
        needs_root: false,
        source: "shipped".into(),
        replaces_shipped: false,
        recipe_path: Some(format!(
            "{}/{recipe}.toml",
            crowbar_actions::vendor_apps::recipe::SHIPPED_RECIPES_DIR
        )),
        toml: Some(include_str!("../../../libs/crowbar-actions/recipes/claude-code.toml").into()),
        origin: Some("https://downloads.claude.ai/claude-code-releases".into()),
        installed: false,
        version: None,
        version_error: None,
        installed_path: None,
        links: BTreeMap::new(),
        creates: vec![format!("{}/claude", crowbar_actions::apps::PERSONAL_BIN)],
        root_packages: vec![],
        root_install: vec![],
        root_remove: vec![],
    }
}

fn sample_snapshot() -> InstancesSnapshot {
    let mut work_env = BTreeMap::new();
    work_env.insert("OPENAI_BASE_URL".into(), "https://models.example.org/v1".into());
    InstancesSnapshot {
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
            instance: Some("opencode".into()),
            model: Some("anthropic/claude-sonnet-4".into()),
            effort: Some("high".into()),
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

fn claude_code_offer(instance: &str) -> Offer {
    let model = |id: &str, name: &str| ModelInfo {
        id: id.into(),
        name: name.into(),
        provider: None,
        provider_name: None,
        starred: false,
        added: false,
    };
    Offer {
        instance: Some(instance.into()),
        supported: true,
        models: vec![
            model("opus", "Opus"),
            model("sonnet", "Sonnet"),
            model("haiku", "Haiku"),
        ],
        default_model: Some("sonnet".into()),
        free_hosted_models: false,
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
                id: "anthropic/claude-sonnet-4".into(),
                name: "Claude Sonnet 4".into(),
                provider: Some("anthropic".into()),
                provider_name: Some("Anthropic".into()),
                starred: true,
                added: false,
            },
            ModelInfo {
                id: "openai/gpt-5".into(),
                name: "GPT-5".into(),
                provider: Some("openai".into()),
                provider_name: Some("OpenAI".into()),
                starred: false,
                added: false,
            },
            ModelInfo {
                id: "openai/gpt-4o-mini".into(),
                name: "GPT-4o mini".into(),
                provider: Some("openai".into()),
                provider_name: Some("OpenAI".into()),
                starred: false,
                added: false,
            },
            ModelInfo {
                id: "local/qwen-coder".into(),
                name: "Qwen Coder (local)".into(),
                provider: Some("ollama".into()),
                provider_name: Some("Ollama".into()),
                starred: false,
                added: true,
            },
        ],
        default_model: Some("anthropic/claude-sonnet-4".into()),
        free_hosted_models: false,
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

pub(crate) fn state_for_scene(scene: &str) -> Result<LeverSettingsState, String> {
    let backend = GalleryBackend;
    match scene {
        "connecting" => Ok(LeverSettingsState::new(PageId::Harnesses)),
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
                        id: format!("local/research/document-analysis-and-retrieval-{i:02}"),
                        name: format!("Research {i:02} · Document analysis and retrieval"),
                        provider: None,
                        provider_name: None,
                        starred: false,
                        added: false,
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
        "threads" => {
            let mut s = LeverSettingsState::new(PageId::Threads);
            s.load_initial(&backend);
            s.set_page(PageId::Threads, &backend);
            Ok(s)
        }
        "threads-titles" | "project-limits" => {
            let mut s = LeverSettingsState::new(PageId::Threads);
            s.load_initial(&backend);
            let mut snapshot = titles_snapshot();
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
        "general" => {
            let mut s = LeverSettingsState::new(PageId::General);
            s.load_initial(&backend);
            s.set_page(PageId::General, &backend);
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
