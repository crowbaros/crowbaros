// SPDX-License-Identifier: MIT
//! Fixed-fixture gallery scenes for capturing each Lever Settings page and
//! state without a live Lever service. Built only with `--features gallery`.

use crate::backend::{BackendError, LeverBackend};
use crate::drawer_place::DrawerPlace;
use crate::state::{AddHarnessWizard, AddStep, LeverSettingsState, PageId};
use crowbar_ipc::protocol::{
    AddedModel, EffortInfo, HarnessInstanceConfig, HarnessInstanceStatus, HarnessKind, InstanceModelsConfig,
    InstanceState, InstancesSnapshot, LastPick, ModelInfo, NewThreadStart, Offer, StatusInfo, TitleModel,
};
use std::collections::BTreeMap;

pub const SCENES: &[&str] = &[
    "harnesses",
    "add-step-1",
    "add-step-2",
    "add-step-3",
    "threads",
    "threads-titles",
    "general",
    "stopped",
];

pub struct GalleryBackend;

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

    fn add_instance(&self, instance: HarnessInstanceConfig) -> Result<HarnessInstanceStatus, BackendError> {
        Ok(HarnessInstanceStatus {
            config: instance,
            builtin: false,
            state: InstanceState::NotSignedIn,
            version: None,
            signed_in_as: None,
            state_detail: None,
        })
    }

    fn update_instance(&self, instance: HarnessInstanceConfig) -> Result<HarnessInstanceStatus, BackendError> {
        Ok(HarnessInstanceStatus {
            config: instance,
            builtin: false,
            state: InstanceState::SignedIn,
            version: Some("2.1.4".into()),
            signed_in_as: Some("person@example.org".into()),
            state_detail: None,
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

    fn set_free_models(&self, _instance: &str, _enabled: bool) -> Result<(), BackendError> {
        Ok(())
    }

    fn models(&self, instance: &str, _refresh: bool, _include_hidden: bool) -> Result<Offer, BackendError> {
        Ok(sample_offer(instance))
    }

    fn efforts(&self, _instance: &str, _model: &str) -> Result<Vec<EffortInfo>, BackendError> {
        Ok(sample_efforts())
    }

    fn set_new_thread(&self, new_thread: NewThreadStart) -> Result<NewThreadStart, BackendError> {
        Ok(new_thread)
    }

    fn set_title_model(&self, titles: TitleModel) -> Result<TitleModel, BackendError> {
        Ok(titles)
    }

    fn launch_sign_in(&self, _instance_id: &str) -> Result<(), BackendError> {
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

fn sample_snapshot() -> InstancesSnapshot {
    let mut work_env = BTreeMap::new();
    work_env.insert("OPENAI_BASE_URL".into(), "https://models.example.org/v1".into());
    InstancesSnapshot {
        instances: vec![
            HarnessInstanceStatus {
                config: HarnessInstanceConfig {
                    id: "opencode".into(),
                    kind: HarnessKind::OpenCode,
                    name: "OpenCode".into(),
                    accent: "#49D7E8".into(),
                    enabled: true,
                    program: "/usr/local/bin/opencode".into(),
                    config_dir: None,
                    args: vec!["acp".into()],
                    env: BTreeMap::new(),
                    sensitive_env: vec![],
                    free_hosted_models: false,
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
                state: InstanceState::SignedIn,
                version: Some("2.1.4".into()),
                signed_in_as: Some("person@example.org".into()),
                state_detail: None,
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
                    models: InstanceModelsConfig::default(),
                    watch_paths: vec![],
                },
                builtin: true,
                state: InstanceState::NotInstalled,
                version: None,
                signed_in_as: None,
                state_detail: None,
            },
            HarnessInstanceStatus {
                config: HarnessInstanceConfig {
                    id: "opencode-work".into(),
                    kind: HarnessKind::OpenCode,
                    name: "Work".into(),
                    accent: "#5EC287".into(),
                    enabled: true,
                    program: "/usr/local/bin/opencode".into(),
                    config_dir: Some("~/.config/crowbaros/harnesses/opencode-work".into()),
                    args: vec!["acp".into()],
                    env: work_env,
                    sensitive_env: vec![],
                    free_hosted_models: false,
                    models: InstanceModelsConfig::default(),
                    watch_paths: vec![],
                },
                builtin: false,
                state: InstanceState::NotSignedIn,
                version: Some("2.1.4".into()),
                signed_in_as: None,
                state_detail: None,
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
        settings_path: Some("/home/crowbar/.config/crowbaros/lever.json".into()),
        settings_error: None,
    }
}

/// The snapshot with Claude Code installed, signed in, and writing every
/// thread's title on Haiku.
fn titles_snapshot() -> InstancesSnapshot {
    let mut snapshot = sample_snapshot();
    if let Some(claude) = snapshot.instances.iter_mut().find(|i| i.config.id == "claude-code") {
        claude.config.enabled = true;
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

pub fn state_for_scene(scene: &str) -> Result<LeverSettingsState, String> {
    let backend = GalleryBackend;
    match scene {
        "harnesses" => {
            let mut s = LeverSettingsState::new(PageId::Harnesses);
            s.load_initial(&backend);
            Ok(s)
        }
        "add-step-1" => {
            let mut s = LeverSettingsState::new(PageId::Harnesses);
            s.load_initial(&backend);
            s.add_wizard = Some(AddHarnessWizard::new());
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
        "threads-titles" => {
            let mut s = LeverSettingsState::new(PageId::Threads);
            s.load_initial(&backend);
            s.apply_snapshot(titles_snapshot());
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
            s.apply_disconnected("Lever is not running. Changes are disabled until Lever starts.".into());
            Ok(s)
        }
        other => Err(format!(
            "unknown gallery scene '{other}' (expected one of: {})",
            SCENES.join(", ")
        )),
    }
}
