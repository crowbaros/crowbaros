// SPDX-License-Identifier: MIT
use super::*;
use crowbar_protocol::lever::{ANTIGRAVITY_INSTANCE_ID, CopyStorage, LastPick, ModelInfo, expand_tilde};
use std::sync::Mutex;

struct FakeBackend {
    inner: Mutex<FakeInner>,
}

fn look(slot: &mut HarnessInstanceStatus) {
    slot.state = if !slot.config.enabled {
        InstanceState::Off
    } else if !slot.installed {
        InstanceState::NotInstalled
    } else if !slot.config.kind.tracks_signin() {
        InstanceState::Ready
    } else if matches!(slot.state, InstanceState::Off | InstanceState::NotInstalled) {
        InstanceState::NotSignedIn
    } else {
        slot.state
    };
}

fn missing_builtin(kind: HarnessKind, id: &str) -> HarnessInstanceStatus {
    HarnessInstanceStatus {
        config: HarnessInstanceConfig {
            id: id.into(),
            kind,
            name: kind.label().into(),
            accent: kind.default_accent().into(),
            enabled: false,
            program: kind.default_program().unwrap().into(),
            config_dir: None,
            args: kind.default_args().iter().map(|arg| (*arg).into()).collect(),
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
    }
}

fn recipe_details(recipe: &str) -> VendorAppDetails {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join(format!("../../libs/crowbar-actions/recipes/{recipe}.toml"));
    let toml = std::fs::read_to_string(path).unwrap();
    let entry = crowbar_actions::vendor_apps::recipe::Entry::parse(recipe, &toml).unwrap();
    let shipped = entry.download().unwrap().clone();
    VendorAppDetails {
        name: recipe.to_string(),
        title: entry.app.name,
        description: entry.description,
        kind: entry.source.kind(),
        address: None,
        taken_from: None,
        commands: Vec::new(),
        commands_added: Vec::new(),
        held: None,
        group: entry.app.group,
        maker: entry.app.maker,
        about: entry.app.about,
        notes: entry.app.notes,
        homepage: entry.app.homepage,
        format: Some(shipped.format.as_str().into()),
        updates_itself: Some(shipped.updates_itself),
        needs_root: shipped.needs_root(),
        source: "shipped".into(),
        replaces_shipped: false,
        recipe_path: Some(format!("/usr/share/crowbaros/recipes/{recipe}.toml")),
        recipe_error: None,
        toml: Some(toml),
        origin: Some(shipped.origin_summary()),
        entry: None,
        installed: false,
        version: None,
        version_error: None,
        running: Vec::new(),
        installed_path: None,
        links: shipped.links,
        creates: shipped.install.map_or_default(|step| step.creates),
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

struct FakeInner {
    connected: bool,
    lever_version: String,
    snapshot: InstancesSnapshot,
    offers: BTreeMap<String, Offer>,
    efforts: BTreeMap<(String, String), Vec<EffortInfo>>,
    drawer: DrawerPlace,
    sign_ins: Vec<String>,
    checks: usize,
    writes: usize,
    revisions: BTreeMap<String, u64>,
    titles_sent: Vec<TitleModel>,
    next_refusal: Option<(String, String)>,
    details_asked: Vec<String>,
    installs: Vec<String>,
    install_output: Vec<String>,
    keyring_locked: bool,
    secrets: BTreeMap<(String, String), String>,
    install_failure: Option<String>,
}

impl FakeBackend {
    fn with_defaults() -> Self {
        let mut offers = BTreeMap::new();
        offers.insert(
            "opencode".into(),
            Offer {
                instance: Some("opencode".into()),
                supported: true,
                models: vec![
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
                        id: "anthropic/claude-sonnet".into(),
                        name: "Claude Sonnet".into(),
                        provider: Some("anthropic".into()),
                        provider_name: Some("Anthropic".into()),
                        starred: false,
                        added: false,
                        switches: Some(Vec::new()),
                    },
                ],
                default_model: Some("openai/gpt-5".into()),
                free_hosted_models: false,
                access_source: None,
                requires_mode: false,
                modes: vec![],
                steering: true,
            },
        );
        let mut efforts = BTreeMap::new();
        efforts.insert(
            ("opencode".into(), "openai/gpt-5".into()),
            vec![
                EffortInfo {
                    id: "low".into(),
                    name: "Low".into(),
                },
                EffortInfo {
                    id: "high".into(),
                    name: "High".into(),
                },
            ],
        );
        Self {
            inner: Mutex::new(FakeInner {
                connected: true,
                lever_version: "0.4.2".into(),
                snapshot: InstancesSnapshot {
                    project_delegation: vec![],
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
                                background_compaction: None,
                                prompt_suggestions: true,
                                models: InstanceModelsConfig::default(),
                                watch_paths: vec![],
                            },
                            builtin: true,
                            installed: true,
                            state: InstanceState::SignedIn,
                            version: Some("2.1.0".into()),
                            signed_in_as: Some("person@example.org".into()),
                            state_detail: None,
                            sensitive_env_set: vec![],
                            keyring_locked: false,
                        },
                        missing_builtin(HarnessKind::ClaudeCode, "claude-code"),
                    ],
                    new_thread: NewThreadStart::default(),
                    last_pick: LastPick::default(),
                    titles: TitleModel::default(),
                    delegation: DelegationSettings::default(),
                    settings_path: Some("/home/person/.config/crowbaros/lever.json".into()),
                    settings_error: None,
                },
                offers,
                efforts,
                drawer: DrawerPlace::default(),
                sign_ins: vec![],
                checks: 0,
                writes: 0,
                revisions: BTreeMap::new(),
                titles_sent: vec![],
                next_refusal: None,
                details_asked: vec![],
                installs: vec![],
                install_output: vec![],
                keyring_locked: false,
                secrets: BTreeMap::new(),
                install_failure: None,
            }),
        }
    }

    fn refuse_next(&self, code: &str, message: &str) {
        self.inner.lock().unwrap().next_refusal = Some((code.into(), message.into()));
    }

    fn set_connected(&self, connected: bool) {
        self.inner.lock().unwrap().connected = connected;
    }

    fn take_refusal(inner: &mut FakeInner) -> Result<(), BackendError> {
        if !inner.connected {
            return Err(BackendError::Disconnected("Lever is not running.".into()));
        }
        if let Some((code, message)) = inner.next_refusal.take() {
            return Err(BackendError::Refused { code, message });
        }
        Ok(())
    }
}

impl LeverBackend for FakeBackend {
    fn instance_access(
        &self,
        _: &str,
        _: Option<crowbar_protocol::lever::AccessChange>,
    ) -> Result<crowbar_protocol::lever::InstanceAccess, BackendError> {
        unreachable!()
    }

    fn paired_home(&self, _: crate::backend::home::Query) -> Result<crate::backend::home::Answer, BackendError> {
        unreachable!()
    }

    fn agent_home(
        &self,
        _: crowbar_protocol::lever::AgentHomeRequest,
    ) -> Result<crowbar_protocol::lever::AgentHomeReply, BackendError> {
        unreachable!()
    }

    fn project_guidance(&self, _: &str) -> Result<crowbar_protocol::lever::Guidance, BackendError> {
        unreachable!()
    }

    fn open_file(&self, _: &str) -> Result<(), BackendError> {
        unreachable!()
    }

    fn project_info(&self, _: &str) -> Result<crowbar_protocol::lever::ProjectInfo, BackendError> {
        unreachable!()
    }

    fn update_project(&self, _: crowbar_protocol::lever::UpdateProject) -> Result<String, BackendError> {
        unreachable!()
    }

    fn project_capability_status(
        &self,
        _: &str,
    ) -> Result<crowbar_protocol::lever::ProjectCapabilityStatus, BackendError> {
        unreachable!()
    }

    fn capability_request(
        &self,
        _: crowbar_protocol::lever::ClientRequest,
    ) -> Result<crowbar_protocol::lever::CapabilityStatus, BackendError> {
        unreachable!()
    }

    fn status(&self) -> Result<StatusInfo, BackendError> {
        let mut inner = self.inner.lock().unwrap();
        Self::take_refusal(&mut inner)?;
        Ok(StatusInfo {
            lever_version: inner.lever_version.clone(),
            harness_started: false,
            harnesses: vec![],
            free_hosted_models: false,
            models_chosen: true,
            default_mode: Some("ask-first".into()),
            new_thread: inner.snapshot.new_thread.clone(),
            last_pick: inner.snapshot.last_pick.clone(),
            settings_path: None,
            settings_error: inner.snapshot.settings_error.clone(),
        })
    }

    fn instances(&self) -> Result<InstancesSnapshot, BackendError> {
        let mut inner = self.inner.lock().unwrap();
        Self::take_refusal(&mut inner)?;
        Ok(inner.snapshot.clone())
    }

    fn check_instances(&self, _id: Option<&str>) -> Result<InstancesSnapshot, BackendError> {
        let mut inner = self.inner.lock().unwrap();
        Self::take_refusal(&mut inner)?;
        inner.checks += 1;
        for slot in &mut inner.snapshot.instances {
            look(slot);
        }
        Ok(inner.snapshot.clone())
    }

    fn add_instance(
        &self,
        instance: HarnessInstanceConfig,
        secrets: BTreeMap<String, SecretValue>,
    ) -> Result<HarnessInstanceStatus, BackendError> {
        let mut inner = self.inner.lock().unwrap();
        Self::take_refusal(&mut inner)?;
        if !secrets.is_empty() && inner.keyring_locked {
            return Err(BackendError::Refused {
                code: "locked".into(),
                message: "Keyring is locked. Unlock the desktop to use this harness.".into(),
            });
        }
        if inner.snapshot.instances.iter().any(|i| i.config.id == instance.id) {
            return Err(BackendError::Refused {
                code: "already-exists".into(),
                message: format!("A harness instance with ID '{}' already exists.", instance.id),
            });
        }
        inner.writes += 1;
        let mut sensitive_env_set = Vec::new();
        for (k, v) in secrets {
            inner
                .secrets
                .insert((instance.id.clone(), k.clone()), v.as_str().to_string());
            sensitive_env_set.push(k);
        }
        let status = HarnessInstanceStatus {
            state: if instance.kind.tracks_signin() {
                InstanceState::NotSignedIn
            } else {
                InstanceState::Ready
            },
            config: instance,
            builtin: false,
            installed: true,
            version: None,
            signed_in_as: None,
            state_detail: None,
            sensitive_env_set,
            keyring_locked: false,
        };
        inner.snapshot.instances.push(status.clone());
        Ok(status)
    }

    fn instance_revision(&self, instance: &HarnessInstanceConfig) -> Result<String, BackendError> {
        let inner = self.inner.lock().unwrap();
        if !inner.snapshot.instances.iter().any(|i| &i.config == instance) {
            return Err(BackendError::Refused {
                code: "refused".into(),
                message: "Harness settings changed.".into(),
            });
        }
        Ok(inner
            .revisions
            .get(&instance.id)
            .copied()
            .unwrap_or_default()
            .to_string())
    }

    fn save_instance(
        &self,
        instance: HarnessInstanceConfig,
        revision: Option<String>,
    ) -> Result<HarnessInstanceStatus, BackendError> {
        let mut inner = self.inner.lock().unwrap();
        Self::take_refusal(&mut inner)?;
        let current = inner.revisions.get(&instance.id).copied().unwrap_or_default();
        if revision.is_some_and(|revision| revision != current.to_string()) {
            return Err(BackendError::Refused {
                code: "refused".into(),
                message: "Harness settings changed.".into(),
            });
        }
        let Some(slot) = inner.snapshot.instances.iter_mut().find(|i| i.config.id == instance.id) else {
            return Err(BackendError::Refused {
                code: "no-instance".into(),
                message: format!("There is no harness instance '{}'.", instance.id),
            });
        };
        slot.config = instance;
        look(slot);
        let status = slot.clone();
        inner.revisions.insert(status.config.id.clone(), current + 1);
        inner.writes += 1;
        Ok(status)
    }

    fn remove_instance(&self, id: &str) -> Result<(), BackendError> {
        let mut inner = self.inner.lock().unwrap();
        Self::take_refusal(&mut inner)?;
        let Some(pos) = inner.snapshot.instances.iter().position(|i| i.config.id == id) else {
            return Err(BackendError::Refused {
                code: "no-instance".into(),
                message: format!("There is no harness instance '{id}'."),
            });
        };
        if inner.snapshot.instances[pos].builtin {
            return Err(BackendError::Refused {
                code: "refused".into(),
                message: "Built-in harness instances cannot be removed. Switch it off or reset it instead.".into(),
            });
        }
        if !inner.snapshot.instances[pos].config.sensitive_env.is_empty() && inner.keyring_locked {
            return Err(BackendError::Refused {
                code: "locked".into(),
                message: "Keyring is locked. Unlock the desktop to use this harness.".into(),
            });
        }
        inner.writes += 1;
        inner.secrets.retain(|(inst, _), _| inst != id);
        inner.snapshot.instances.remove(pos);
        for rule in &mut inner.snapshot.project_delegation {
            rule.allowed.remove(id);
        }
        Ok(())
    }

    fn reset_instance(&self, id: &str) -> Result<HarnessInstanceStatus, BackendError> {
        let mut inner = self.inner.lock().unwrap();
        Self::take_refusal(&mut inner)?;
        inner.writes += 1;
        let slot = inner
            .snapshot
            .instances
            .iter_mut()
            .find(|i| i.config.id == id)
            .ok_or_else(|| BackendError::Refused {
                code: "no-instance".into(),
                message: format!("There is no harness instance '{id}'."),
            })?;
        slot.config.name = if id == "opencode" {
            "OpenCode".into()
        } else {
            "Claude Code".into()
        };
        slot.config.sensitive_env.clear();
        slot.sensitive_env_set.clear();
        slot.keyring_locked = false;
        let out = slot.clone();
        inner.secrets.retain(|(inst, _), _| inst != id);
        Ok(out)
    }

    fn set_instance_secret(
        &self,
        instance: &str,
        name: &str,
        value: SecretValue,
    ) -> Result<HarnessInstanceStatus, BackendError> {
        let mut inner = self.inner.lock().unwrap();
        Self::take_refusal(&mut inner)?;
        if inner.keyring_locked {
            return Err(BackendError::Refused {
                code: "locked".into(),
                message: "Keyring is locked. Unlock the desktop to use this harness.".into(),
            });
        }
        let Some(pos) = inner.snapshot.instances.iter().position(|i| i.config.id == instance) else {
            return Err(BackendError::Refused {
                code: "no-instance".into(),
                message: format!("There is no harness instance '{instance}'."),
            });
        };
        inner.writes += 1;
        inner
            .secrets
            .insert((instance.to_string(), name.to_string()), value.as_str().to_string());
        let slot = &mut inner.snapshot.instances[pos];
        slot.config.env.remove(name);
        if !slot.config.sensitive_env.iter().any(|k| k == name) {
            slot.config.sensitive_env.push(name.to_string());
        }
        if !slot.sensitive_env_set.iter().any(|k| k == name) {
            slot.sensitive_env_set.push(name.to_string());
        }
        slot.keyring_locked = false;
        Ok(slot.clone())
    }

    fn remove_instance_secret(&self, instance: &str, name: &str) -> Result<HarnessInstanceStatus, BackendError> {
        let mut inner = self.inner.lock().unwrap();
        Self::take_refusal(&mut inner)?;
        if inner.keyring_locked {
            return Err(BackendError::Refused {
                code: "locked".into(),
                message: "Keyring is locked. Unlock the desktop to use this harness.".into(),
            });
        }
        let Some(pos) = inner.snapshot.instances.iter().position(|i| i.config.id == instance) else {
            return Err(BackendError::Refused {
                code: "no-instance".into(),
                message: format!("There is no harness instance '{instance}'."),
            });
        };
        inner.writes += 1;
        inner.secrets.remove(&(instance.to_string(), name.to_string()));
        let slot = &mut inner.snapshot.instances[pos];
        slot.config.sensitive_env.retain(|k| k != name);
        slot.sensitive_env_set.retain(|k| k != name);
        Ok(slot.clone())
    }

    fn set_free_models(&self, instance: &str, enabled: bool) -> Result<(), BackendError> {
        let mut inner = self.inner.lock().unwrap();
        Self::take_refusal(&mut inner)?;
        let slot = inner
            .snapshot
            .instances
            .iter_mut()
            .find(|i| i.config.id == instance)
            .ok_or_else(|| BackendError::Refused {
                code: "no-instance".into(),
                message: format!("There is no harness instance '{instance}'."),
            })?;
        if slot.config.kind != HarnessKind::OpenCode {
            return Err(BackendError::Refused {
                code: "unsupported".into(),
                message: format!(
                    "Harness '{}' does not have OpenCode free hosted Models.",
                    slot.config.name
                ),
            });
        }
        slot.config.free_hosted_models = enabled;
        inner.writes += 1;
        Ok(())
    }

    fn models_in(
        &self,
        _cwd: Option<&str>,
        instance: &str,
        _refresh: bool,
        include_hidden: bool,
    ) -> Result<Offer, BackendError> {
        let mut inner = self.inner.lock().unwrap();
        Self::take_refusal(&mut inner)?;
        let mut offer = inner.offers.get(instance).cloned().unwrap_or(Offer {
            instance: Some(instance.into()),
            supported: true,
            models: vec![],
            default_model: None,
            free_hosted_models: false,
            access_source: None,
            requires_mode: false,
            modes: vec![],
            steering: false,
        });
        if !include_hidden && let Some(inst) = inner.snapshot.instances.iter().find(|i| i.config.id == instance) {
            offer
                .models
                .retain(|m| !inst.config.models.hidden.iter().any(|h| h == &m.id));
        }
        Ok(offer)
    }

    fn efforts_in(&self, _cwd: Option<&str>, instance: &str, model: &str) -> Result<Vec<EffortInfo>, BackendError> {
        let mut inner = self.inner.lock().unwrap();
        Self::take_refusal(&mut inner)?;
        Ok(inner
            .efforts
            .get(&(instance.into(), model.into()))
            .cloned()
            .unwrap_or_default())
    }

    fn set_project_start(&self, _change: crowbar_protocol::lever::SetProjectStart) -> Result<(), BackendError> {
        let mut inner = self.inner.lock().unwrap();
        Self::take_refusal(&mut inner)?;
        inner.writes += 1;
        Ok(())
    }

    fn set_new_thread(&self, new_thread: NewThreadStart) -> Result<NewThreadStart, BackendError> {
        let mut inner = self.inner.lock().unwrap();
        Self::take_refusal(&mut inner)?;
        if new_thread.mode.as_deref() == Some("plan") {
            return Err(BackendError::Refused {
                code: "invalid-request".into(),
                message: "New threads can start in ask-first or full-access.".into(),
            });
        }
        inner.writes += 1;
        inner.snapshot.new_thread = new_thread.clone();
        Ok(new_thread)
    }

    fn copy_storage(&self) -> Result<CopyStorage, BackendError> {
        Ok(CopyStorage::default())
    }

    fn set_delegation(&self, expected: DelegationSettings, delegation: DelegationSettings) -> Result<(), BackendError> {
        let mut inner = self.inner.lock().unwrap();
        Self::take_refusal(&mut inner)?;
        if inner.snapshot.delegation != expected {
            return Err(BackendError::Refused {
                code: "refused".into(),
                message: "Settings changed.".into(),
            });
        }
        inner.writes += 1;
        inner.snapshot.delegation = delegation;
        Ok(())
    }

    fn set_project_delegation(
        &self,
        expected: Vec<ProjectDelegation>,
        projects: Vec<ProjectDelegation>,
    ) -> Result<(), BackendError> {
        let mut inner = self.inner.lock().unwrap();
        Self::take_refusal(&mut inner)?;
        if inner.snapshot.project_delegation != expected {
            return Err(BackendError::Refused {
                code: "refused".into(),
                message: "Settings changed.".into(),
            });
        }
        inner.writes += 1;
        inner.snapshot.project_delegation = projects;
        Ok(())
    }

    fn set_title_model(&self, titles: TitleModel) -> Result<TitleModel, BackendError> {
        let mut inner = self.inner.lock().unwrap();
        Self::take_refusal(&mut inner)?;
        inner.titles_sent.push(titles.clone());
        match titles.instance.as_deref() {
            None if titles.model.is_some() => {
                return Err(BackendError::Refused {
                    code: "invalid-request".into(),
                    message: "A Model for titles needs a harness instance.".into(),
                });
            }
            Some(id) if !inner.snapshot.instances.iter().any(|i| i.config.id == id) => {
                return Err(BackendError::Refused {
                    code: "no-instance".into(),
                    message: format!("There is no harness instance '{id}'."),
                });
            }
            _ => {}
        }
        inner.writes += 1;
        inner.snapshot.titles = titles.clone();
        Ok(titles)
    }

    fn launch_sign_in(&self, instance_id: &str) -> Result<(), BackendError> {
        let mut inner = self.inner.lock().unwrap();
        Self::take_refusal(&mut inner)?;
        inner.sign_ins.push(instance_id.to_string());
        Ok(())
    }

    fn vendor_app(&self, recipe: &str) -> Result<VendorAppDetails, BackendError> {
        let mut inner = self.inner.lock().unwrap();
        inner.details_asked.push(recipe.to_string());
        if let Some((code, message)) = inner.next_refusal.take() {
            return Err(BackendError::Refused { code, message });
        }
        Ok(recipe_details(recipe))
    }

    fn install_vendor_app(
        &self,
        recipe: &str,
        revision: RecipeRevision,
        on_output: &mut (dyn FnMut(&str) + Send),
    ) -> Result<(), BackendError> {
        let mut inner = self.inner.lock().unwrap();
        let details = recipe_details(recipe);
        assert_eq!(revision, RecipeRevision::of(details.toml.as_deref().unwrap()));
        inner.installs.push(recipe.to_string());
        for chunk in &inner.install_output {
            on_output(chunk);
        }
        if let Some(message) = inner.install_failure.take() {
            return Err(BackendError::Refused {
                code: "unavailable".into(),
                message,
            });
        }
        for slot in inner
            .snapshot
            .instances
            .iter_mut()
            .filter(|i| can_install(i) && i.config.kind.install_recipe() == Some(recipe))
        {
            slot.installed = true;
        }
        Ok(())
    }

    fn read_drawer_place(&self) -> DrawerPlace {
        self.inner.lock().unwrap().drawer
    }

    fn write_drawer_place(&self, place: DrawerPlace) -> Result<(), BackendError> {
        let mut inner = self.inner.lock().unwrap();
        Self::take_refusal(&mut inner)?;
        inner.writes += 1;
        inner.drawer = place;
        Ok(())
    }
}

fn install_failing(backend: &FakeBackend, message: &str) {
    let mut inner = backend.inner.lock().unwrap();
    inner.install_output = vec!["Fetching the latest release\n".into()];
    inner.install_failure = Some(message.into());
}

fn run_install(state: &mut LeverSettingsState, backend: &FakeBackend) -> bool {
    let run = state.install.running().expect("an install is running");
    let mut chunks = Vec::new();
    let res = backend.install_vendor_app(&run.recipe, run.revision, &mut |chunk| chunks.push(chunk.to_string()));
    for chunk in chunks {
        state.apply_install_output(&chunk);
    }
    state.apply_install_result(res, backend)
}

#[test]
fn install_shows_where_the_download_comes_from_and_a_refused_confirm_installs_nothing() {
    let backend = FakeBackend::with_defaults();
    let mut state = LeverSettingsState::new(PageId::Harnesses);
    state.load_initial(&backend);
    assert!(state.select_instance_local("claude-code"));

    assert!(can_install(state.instance("claude-code").unwrap()));
    assert_eq!(
        state_label(state.instance("claude-code").unwrap()),
        "Off, not installed"
    );
    assert!(
        !can_install(state.instance("opencode").unwrap()),
        "OpenCode comes with Base"
    );

    let recipe = state
        .request_install("claude-code")
        .expect("Install asks for the recipe");
    assert_eq!(recipe, "claude-code");
    let details = backend.vendor_app(&recipe);
    state.apply_install_details("claude-code", details);
    assert_eq!(
        state.confirm,
        Some(PendingConfirm::Install {
            expected: Box::new(state.instance("claude-code").unwrap().config.clone()),
            recipe: "claude-code".into(),
            revision: RecipeRevision::of(recipe_details("claude-code").toml.as_deref().unwrap()),
            origin: "https://downloads.claude.ai/claude-code-releases".into(),
            needs_root: false,
        })
    );

    state.cancel_confirm();
    assert_eq!(state.confirm, None);
    assert!(state.install.running().is_none());

    let recipe = state.request_install("claude-code").unwrap();
    state.apply_install_details("claude-code", backend.vendor_app(&recipe));
    assert!(!state.handle_escape(), "Escape closes the confirm, not the window");
    assert_eq!(state.confirm, None);

    let inner = backend.inner.lock().unwrap();
    assert!(inner.installs.is_empty(), "nothing was installed");
    assert_eq!(inner.writes, 0, "nothing was switched on");
    drop(inner);
    assert!(!state.instance("claude-code").unwrap().config.enabled);
}

#[test]
fn a_failed_download_says_what_went_wrong_and_switches_nothing_on() {
    let backend = FakeBackend::with_defaults();
    let mut state = LeverSettingsState::new(PageId::Harnesses);
    state.load_initial(&backend);
    assert!(state.select_instance_local("claude-code"));
    install_failing(
        &backend,
        "https://downloads.claude.ai/claude-code-releases/latest answered with HTTP status 503",
    );

    let recipe = state.request_install("claude-code").unwrap();
    state.apply_install_details("claude-code", backend.vendor_app(&recipe));
    assert!(state.execute_confirm(&backend));
    let running = state.install.running().cloned().expect("the install shows as going on");
    assert_eq!(running.expected.id, "claude-code");
    assert!(state.request_install("claude-code").is_none(), "one install at a time");
    state.install.dismiss_failure();
    state.apply_install_details("claude-code", backend.vendor_app(&recipe));
    assert_eq!(state.install.running(), Some(&running));

    assert!(
        run_install(&mut state, &backend),
        "Lever looks again: a rolled-back install may have taken the program away"
    );
    assert!(state.install.running().is_none());
    let seq = state.begin_look(true).unwrap();
    state.apply_check_result(seq, backend.check_instances(None), true);
    assert!(!state.apply_install_result(Ok(()), &backend));
    let error = state
        .selected_install_failure()
        .expect("the window says what went wrong");
    assert_eq!(error.name, "Claude Code");
    assert_eq!(error.instance, "claude-code");
    assert!(error.detail.contains("HTTP status 503"), "{error:?}");

    let inner = backend.inner.lock().unwrap();
    assert_eq!(inner.installs, vec!["claude-code"]);
    assert_eq!(inner.writes, 0, "a failed install switches nothing on");
    drop(inner);
    let cc = state.instance("claude-code").unwrap();
    assert!(!cc.config.enabled);
    assert!(can_install(cc), "Install is offered again");
}

#[test]
fn an_install_failure_expires_when_a_new_check_finds_the_program() {
    let backend = FakeBackend::with_defaults();
    let mut state = LeverSettingsState::new(PageId::Harnesses);
    state.load_initial(&backend);
    start_install(&mut state, &backend);
    install_failing(&backend, "Download failed.");
    assert!(run_install(&mut state, &backend));
    assert!(state.selected_install_failure().is_some());
    let mut snapshot = state.snapshot().clone();
    let instance = snapshot
        .instances
        .iter_mut()
        .find(|i| i.config.id == "claude-code")
        .unwrap();
    instance.installed = true;
    look(instance);
    state.apply_snapshot(snapshot);
    assert!(state.install.failure().is_none());
}

#[test]
fn removing_an_instance_retires_its_install_error_even_if_the_download_finishes_late() {
    for late in [false, true] {
        let backend = FakeBackend::with_defaults();
        let mut instance = missing_builtin(HarnessKind::ClaudeCode, "work");
        instance.builtin = false;
        backend.inner.lock().unwrap().snapshot.instances.push(instance);
        let mut state = LeverSettingsState::new(PageId::Harnesses);
        state.load_initial(&backend);
        assert!(state.select_instance_local("work"));
        let recipe = state.request_install("work").unwrap();
        state.apply_install_details("work", backend.vendor_app(&recipe));
        assert!(state.execute_confirm(&backend));
        install_failing(&backend, "Download failed.");
        if !late {
            assert!(run_install(&mut state, &backend));
            assert!(state.selected_install_failure().is_some());
        }
        state.request_remove_selected();
        assert!(state.execute_confirm(&backend));
        if late {
            assert!(run_install(&mut state, &backend));
        }
        assert!(state.install.failure().is_none(), "late result: {late}");
    }
}

#[test]
fn a_replacement_harness_does_not_inherit_unsaved_fields_or_a_removal_decision() {
    let backend = FakeBackend::with_defaults();
    let mut work = missing_builtin(HarnessKind::ClaudeCode, "work");
    work.builtin = false;
    backend.inner.lock().unwrap().snapshot.instances.push(work);
    let mut state = LeverSettingsState::new(PageId::Harnesses);
    state.load_initial(&backend);
    assert!(state.select_instance_local("work"));
    state.draft.as_mut().unwrap().program = "claude-custom".into();
    state.request_remove_selected();
    assert!(matches!(state.confirm, Some(PendingConfirm::RemoveInstance { .. })));
    let mut replacement = state.snapshot().clone();
    let slot = replacement
        .instances
        .iter_mut()
        .find(|i| i.config.id == "work")
        .unwrap();
    *slot = missing_builtin(HarnessKind::Codex, "work");
    slot.builtin = false;
    let program = slot.config.program.clone();
    let diff = state.apply_snapshot(replacement);
    assert!(state.confirm.is_none());
    assert!(!state.execute_confirm(&backend));
    assert_eq!(state.selected_id.as_deref(), Some("work"));
    assert!(diff.draft_changed && !state.draft_is_dirty());
    assert_eq!(state.draft.as_ref().unwrap().program, program);
    assert!(
        state
            .notice
            .as_deref()
            .unwrap()
            .contains("Unsaved fields were discarded")
    );
    assert_eq!(backend.inner.lock().unwrap().writes, 0);
}

#[test]
fn discarding_a_draft_is_no_longer_a_choice_after_its_harness_is_replaced() {
    let backend = FakeBackend::with_defaults();
    let mut state = LeverSettingsState::new(PageId::Harnesses);
    state.load_initial(&backend);
    state.draft.as_mut().unwrap().name = "Unsaved".into();
    let mut closing = state.clone();
    let mut switching = state.clone();
    assert!(!closing.request_close());
    assert!(!switching.select_instance_local("claude-code"));
    assert!(!state.request_start_add_wizard());
    for mut pending in [closing, switching, state] {
        let mut snapshot = backend.instances().unwrap();
        pending.apply_snapshot(snapshot.clone());
        assert!(pending.confirm.is_some());
        let mut removed = pending.clone();
        let mut without = snapshot.clone();
        without.instances.remove(0);
        removed.apply_snapshot(without);
        assert!(removed.confirm.is_none());
        assert!(removed.harness_notice().unwrap().contains("removed"));
        snapshot.instances[0] = missing_builtin(HarnessKind::Codex, "opencode");
        pending.apply_snapshot(snapshot);
        assert!(pending.confirm.is_none());
        assert!(pending.harness_notice().is_some());
        assert!(!pending.execute_confirm(&backend));
        assert!(pending.add_wizard.is_none());
        assert_eq!(pending.selected_id.as_deref(), Some("opencode"));
    }
}

#[test]
fn a_reset_decision_survives_a_status_update_but_not_a_change_of_settings() {
    let backend = FakeBackend::with_defaults();
    let mut state = LeverSettingsState::new(PageId::Harnesses);
    state.load_initial(&backend);
    state.request_reset_selected();
    let mut snapshot = state.snapshot().clone();
    snapshot.instances[0].version = Some("2.3.4".into());
    state.apply_snapshot(snapshot.clone());
    assert!(matches!(state.confirm, Some(PendingConfirm::ResetInstance { .. })));
    snapshot.instances[0].config.program = "other-opencode".into();
    state.apply_snapshot(snapshot);
    assert!(!state.execute_confirm(&backend));
    assert_eq!(backend.inner.lock().unwrap().writes, 0);
}

#[test]
fn a_replacement_harness_does_not_inherit_an_install_or_its_failure() {
    for late in [false, true] {
        let backend = FakeBackend::with_defaults();
        let mut state = LeverSettingsState::new(PageId::Harnesses);
        state.load_initial(&backend);
        start_install(&mut state, &backend);
        install_failing(&backend, "Download failed.");
        if !late {
            assert!(run_install(&mut state, &backend));
            assert!(state.selected_install_failure().is_some());
        }
        let mut snapshot = state.snapshot().clone();
        let id = "claude-code";
        let slot = snapshot.instances.iter_mut().find(|i| i.config.id == id).unwrap();
        *slot = missing_builtin(HarnessKind::Codex, id);
        state.apply_snapshot(snapshot);
        assert_eq!(state.instance_label(id), "Off, not installed");
        if late {
            assert!(state.install.busy());
            assert!(run_install(&mut state, &backend));
        }
        assert!(state.install.failure().is_none(), "late result: {late}");
        assert_eq!(state.request_install(id).as_deref(), Some("codex"));
    }
}

#[test]
fn a_finished_install_switches_the_instance_on_and_looks_again_so_it_offers_sign_in() {
    let backend = FakeBackend::with_defaults();
    let mut state = LeverSettingsState::new(PageId::Harnesses);
    state.load_initial(&backend);
    assert!(state.select_instance_local("claude-code"));
    backend.inner.lock().unwrap().install_output = vec![
        "Fetching Claude Code 2.1.340\n".into(),
        "Checked its SHA-256\nInstalled".into(),
    ];

    let recipe = state.request_install("claude-code").unwrap();
    state.apply_install_details("claude-code", backend.vendor_app(&recipe));
    assert!(state.execute_confirm(&backend));
    assert!(
        run_install(&mut state, &backend),
        "a finished install asks Lever to look again"
    );
    assert!(state.install.running().is_none());
    assert_eq!(state.refusal_error, None);

    let seq = state.begin_look(true).unwrap();
    let looked = backend.check_instances(None);
    state.apply_check_result(seq, looked, true);

    let cc = state.instance("claude-code").unwrap();
    assert!(cc.config.enabled, "installing it switches it on");
    assert!(cc.installed);
    assert_eq!(cc.state, InstanceState::NotSignedIn);
    assert!(!can_install(cc));
    assert!(can_sign_in(cc), "the row shows Sign in");
    assert_eq!(backend.inner.lock().unwrap().checks, 1);
    assert_eq!(
        state.notice.as_deref(),
        Some("Installed Claude Code and switched it on.")
    );

    let mut broken = state.snapshot().clone();
    broken.settings_error = Some("Invalid settings".into());
    state.apply_snapshot(broken);
    let mut repaired = state.snapshot().clone();
    repaired.settings_error = None;
    let claude = repaired
        .instances
        .iter_mut()
        .find(|i| i.config.id == "claude-code")
        .unwrap();
    claude.config.enabled = false;
    claude.state = InstanceState::Off;
    state.apply_snapshot(repaired);
    assert!(!state.instance("claude-code").unwrap().config.enabled);
    assert!(state.notice.is_none(), "{:?}", state.notice);
}

#[test]
fn install_is_offered_only_where_the_recipe_puts_the_program() {
    let backend = FakeBackend::with_defaults();
    let mut state = LeverSettingsState::new(PageId::Harnesses);
    state.load_initial(&backend);
    let builtin = state.instance("claude-code").unwrap().clone();

    let mut work = builtin.clone();
    work.config.id = "claude-work".into();
    work.builtin = false;
    assert!(
        can_install(&work),
        "a second Claude Code on the recipe's program can install it"
    );

    work.config.program = "/opt/claude/bin/claude".into();
    assert!(
        !can_install(&work),
        "the recipe installs to ~/.local/bin/claude, so it cannot fill another path"
    );
}

fn missing_antigravity() -> (FakeBackend, LeverSettingsState) {
    let backend = FakeBackend::with_defaults();
    let mut agy = missing_builtin(HarnessKind::Antigravity, ANTIGRAVITY_INSTANCE_ID);
    agy.config.env.insert("PATH".into(), "/usr/bin".into());
    backend.inner.lock().unwrap().snapshot.instances.push(agy);
    let mut state = LeverSettingsState::new(PageId::Harnesses);
    state.load_initial(&backend);
    assert!(state.select_instance_local(ANTIGRAVITY_INSTANCE_ID));
    (backend, state)
}

#[test]
fn antigravity_installs_the_shipped_cli_and_offers_sign_in_after_refresh() {
    let (backend, mut state) = missing_antigravity();
    let id = ANTIGRAVITY_INSTANCE_ID;
    assert_eq!(state.instance_label(id), "Off, not installed");
    let recipe = state.request_install(id).unwrap();
    assert_eq!(recipe, "antigravity-cli");
    let details = backend.vendor_app(&recipe).unwrap();
    assert_eq!(details.links["agy"], "antigravity");
    let origin = details.origin.clone().unwrap();
    state.apply_install_details(id, Ok(details));
    assert_eq!(
        state.confirm,
        Some(PendingConfirm::Install {
            expected: Box::new(state.instance(id).unwrap().config.clone()),
            revision: RecipeRevision::of(recipe_details(&recipe).toml.as_deref().unwrap()),
            recipe,
            origin,
            needs_root: false,
        })
    );
    assert!(backend.inner.lock().unwrap().installs.is_empty());
    assert!(state.execute_confirm(&backend));
    assert_eq!(state.instance_label(id), "Installing…");
    assert!(run_install(&mut state, &backend));
    let seq = state.begin_look(true).unwrap();
    state.apply_check_result(seq, backend.check_instances(None), true);

    let agy = state.instance(id).unwrap();
    assert!(agy.config.enabled && agy.installed);
    assert_eq!(agy.config.program, "~/.local/bin/agy");
    assert_eq!(agy.config.env["PATH"], "/usr/bin");
    assert_eq!(agy.config.args, ["acp"]);
    assert_eq!(state.draft.as_ref().unwrap().program, agy.config.program);
    assert_eq!(state.instance_label(id), "Installed");
    assert!(can_sign_in(agy));
    assert!(!can_install(agy));
    let inner = backend.inner.lock().unwrap();
    assert_eq!(inner.installs, ["antigravity-cli"]);
    assert!(inner.sign_ins.is_empty());
    assert!(!state.instance("claude-code").unwrap().config.enabled);
}

#[test]
fn antigravity_install_respects_existing_programs_and_custom_paths() {
    let (_, state) = missing_antigravity();
    let mut agy = state.instance(ANTIGRAVITY_INSTANCE_ID).unwrap().clone();
    agy.installed = true;
    assert!(!can_install(&agy));
    agy.installed = false;
    agy.builtin = false;
    agy.config.id = "work".into();
    agy.config.enabled = true;
    agy.state = InstanceState::NotInstalled;
    for path in [
        "agy",
        "~/.local/bin/agy",
        &expand_tilde("~/.local/bin/agy").to_string_lossy(),
    ] {
        agy.config.program = path.into();
        assert!(can_install(&agy));
    }
    for path in [
        "/opt/bin/agy",
        "~/bin/agy",
        "./agy",
        "custom-agy",
        "~/.local/bin/agy/",
        "~/.local/bin/agy/.",
    ] {
        agy.config.program = path.into();
        assert!(!can_install(&agy));
    }
}

#[test]
fn a_personal_recipe_that_does_not_supply_agy_cannot_install_the_harness() {
    let (backend, mut state) = missing_antigravity();
    let id = ANTIGRAVITY_INSTANCE_ID;
    let recipe = state.request_install(id).unwrap();
    let mut details = backend.vendor_app(&recipe).unwrap();
    details.source = "person".into();
    details.replaces_shipped = true;
    details.links.clear();
    state.apply_install_details(id, Ok(details));
    assert!(state.confirm.is_none());
    assert!(state.refusal_error.as_deref().unwrap().contains("agy"));
    assert!(backend.inner.lock().unwrap().installs.is_empty());
}

#[test]
fn antigravity_install_failure_preserves_the_program_and_can_be_retried() {
    let (backend, mut state) = missing_antigravity();
    let id = ANTIGRAVITY_INSTANCE_ID;
    let before = state.instance(id).unwrap().config.clone();
    let recipe = state.request_install(id).unwrap();
    state.apply_install_details(id, backend.vendor_app(&recipe));
    assert!(state.execute_confirm(&backend));
    install_failing(&backend, "Checksum mismatch");
    assert!(run_install(&mut state, &backend));
    let failure = state.install.failure().unwrap();
    assert_eq!(failure.instance, id);
    assert!(failure.detail.contains("Checksum mismatch"));
    assert_eq!(state.instance(id).unwrap().config, before);
    assert_eq!(backend.inner.lock().unwrap().writes, 0);
    assert!(state.toggle_instance_enabled(id, true, &backend));
    let retry = state.request_install(id).unwrap();
    assert_eq!(retry, recipe);
    state.apply_install_details(id, backend.vendor_app(&retry));
    assert!(state.execute_confirm(&backend));
    assert!(run_install(&mut state, &backend));
    assert_eq!(state.instance(id).unwrap().config.program, "~/.local/bin/agy");
    assert_eq!(state.notice.as_deref(), Some("Installed Antigravity."));
}

#[test]
fn an_antigravity_download_does_not_enable_a_program_chosen_during_the_install() {
    let (backend, mut state) = missing_antigravity();
    let id = ANTIGRAVITY_INSTANCE_ID;
    let recipe = state.request_install(id).unwrap();
    state.apply_install_details(id, backend.vendor_app(&recipe));
    assert!(state.execute_confirm(&backend));
    let mut config = state.instance(id).unwrap().config.clone();
    config.program = "/opt/tools/agy".into();
    backend.update_instance(config.clone()).unwrap();
    state.apply_snapshot(backend.instances().unwrap());
    assert!(run_install(&mut state, &backend));
    assert_eq!(state.instance(id).unwrap().config, config);
    assert_eq!(backend.inner.lock().unwrap().writes, 1);
}

#[test]
fn confirmation_checks_the_saved_instance_before_downloading_even_with_a_late_watch() {
    let (backend, mut state) = missing_antigravity();
    let id = ANTIGRAVITY_INSTANCE_ID;
    let recipe = state.request_install(id).unwrap();
    state.apply_install_details(id, backend.vendor_app(&recipe));
    let mut config = state.instance(id).unwrap().config.clone();
    config.program = "/opt/tools/agy".into();
    backend.update_instance(config).unwrap();
    assert!(!state.execute_confirm(&backend));
    assert!(state.install.running().is_none());
    assert!(state.refusal_error.as_deref().unwrap().contains("settings changed"));
    assert!(backend.inner.lock().unwrap().installs.is_empty());
}

#[test]
fn a_late_watch_does_not_let_installation_overwrite_a_new_program() {
    let (backend, mut state) = missing_antigravity();
    let id = ANTIGRAVITY_INSTANCE_ID;
    let recipe = state.request_install(id).unwrap();
    state.apply_install_details(id, backend.vendor_app(&recipe));
    assert!(state.execute_confirm(&backend));
    let mut config = state.instance(id).unwrap().config.clone();
    config.program = "/opt/tools/agy".into();
    backend.update_instance(config.clone()).unwrap();
    assert!(run_install(&mut state, &backend));
    state.apply_snapshot(backend.instances().unwrap());
    assert_eq!(state.instance(id).unwrap().config, config);
    assert!(!state.instance(id).unwrap().installed);
    assert_eq!(backend.inner.lock().unwrap().writes, 1);
}

#[test]
fn switching_an_instance_on_and_off_elsewhere_cancels_activation_even_before_watch() {
    let (backend, mut state) = missing_antigravity();
    let id = ANTIGRAVITY_INSTANCE_ID;
    let recipe = state.request_install(id).unwrap();
    state.apply_install_details(id, backend.vendor_app(&recipe));
    assert!(state.execute_confirm(&backend));
    let original = state.instance(id).unwrap().config.clone();
    let mut enabled = original.clone();
    enabled.enabled = true;
    backend.update_instance(enabled).unwrap();
    backend.update_instance(original.clone()).unwrap();
    assert!(run_install(&mut state, &backend));
    state.apply_snapshot(backend.instances().unwrap());
    assert_eq!(state.instance(id).unwrap().config, original);
    assert_eq!(backend.inner.lock().unwrap().writes, 2);
}

#[test]
fn switching_a_harness_off_during_the_download_keeps_it_off() {
    let (backend, mut state) = missing_antigravity();
    let id = ANTIGRAVITY_INSTANCE_ID;
    assert!(state.toggle_instance_enabled(id, true, &backend));
    let recipe = state.request_install(id).unwrap();
    state.apply_install_details(id, backend.vendor_app(&recipe));
    assert!(state.execute_confirm(&backend));
    assert!(state.toggle_instance_enabled(id, false, &backend));
    assert!(run_install(&mut state, &backend));
    state.apply_snapshot(backend.instances().unwrap());
    assert!(!state.instance(id).unwrap().config.enabled);
    assert_eq!(backend.inner.lock().unwrap().writes, 2);
}

#[test]
fn an_install_requires_the_recipe_that_supplied_the_download_address() {
    let (backend, mut state) = missing_antigravity();
    let id = ANTIGRAVITY_INSTANCE_ID;
    let recipe = state.request_install(id).unwrap();
    let mut details = backend.vendor_app(&recipe).unwrap();
    details.toml = None;
    state.apply_install_details(id, Ok(details));
    assert!(state.confirm.is_none());
    assert!(state.refusal_error.as_deref().unwrap().contains("recipe"));
}

#[test]
fn a_refused_recipe_stops_the_install_and_says_why() {
    let (backend, mut state) = missing_antigravity();
    let id = ANTIGRAVITY_INSTANCE_ID;
    let recipe = state.request_install(id).unwrap();
    let mut details = backend.vendor_app(&recipe).unwrap();
    details.toml = None;
    details.source = "refused".into();
    details.recipe_error = Some("the recipe is refused: unknown variant `tarbal`".into());
    state.apply_install_details(id, Ok(details));
    assert!(state.confirm.is_none());
    let said = state.refusal_error.as_deref().unwrap();
    assert!(
        said.ends_with(": the recipe is refused: unknown variant `tarbal`"),
        "{said}"
    );
    assert!(!said.contains("missing"), "{said}");
}

#[test]
fn installing_updates_the_unedited_program_in_a_dirty_draft() {
    let (backend, mut state) = missing_antigravity();
    let id = ANTIGRAVITY_INSTANCE_ID;
    let recipe = state.request_install(id).unwrap();
    state.apply_install_details(id, backend.vendor_app(&recipe));
    assert!(state.execute_confirm(&backend));
    state.draft.as_mut().unwrap().name = "Personal".into();
    assert!(run_install(&mut state, &backend));
    assert!(state.draft_is_dirty());
    let draft = state.draft.as_ref().unwrap();
    assert_eq!(draft.name, "Personal");
    assert_eq!(draft.program, "~/.local/bin/agy");
    assert_eq!(state.draft_base.as_ref().unwrap().program, draft.program);
    state.draft.as_mut().unwrap().name = "Antigravity".into();
    assert!(!state.draft_is_dirty());
    assert_eq!(
        state.draft.as_ref().unwrap().program,
        state.instance(id).unwrap().config.program
    );
}

#[test]
fn installing_preserves_an_unsaved_program_edit() {
    let (backend, mut state) = missing_antigravity();
    let id = ANTIGRAVITY_INSTANCE_ID;
    let recipe = state.request_install(id).unwrap();
    state.apply_install_details(id, backend.vendor_app(&recipe));
    assert!(state.execute_confirm(&backend));
    state.draft.as_mut().unwrap().program = "/opt/tools/agy".into();
    assert!(run_install(&mut state, &backend));
    assert_eq!(state.draft.as_ref().unwrap().program, "/opt/tools/agy");
    assert_eq!(state.draft_base.as_ref().unwrap().program, "~/.local/bin/agy");
    assert!(state.draft_is_dirty());
    assert!(state.save_draft(&backend));
    assert_eq!(state.instance(id).unwrap().config.program, "/opt/tools/agy");
}

#[test]
fn saving_a_different_program_dismisses_the_pending_install_immediately() {
    let (backend, mut state) = missing_antigravity();
    let id = ANTIGRAVITY_INSTANCE_ID;
    let recipe = state.request_install(id).unwrap();
    state.apply_install_details(id, backend.vendor_app(&recipe));
    assert!(state.confirm.is_some());
    state.draft.as_mut().unwrap().program = "/opt/tools/agy".into();
    assert!(state.save_draft(&backend));
    assert!(state.confirm.is_none());
    assert!(!state.execute_confirm(&backend));
    assert!(
        !state
            .notice
            .as_deref()
            .unwrap_or_default()
            .contains("already installed")
    );
    assert!(backend.inner.lock().unwrap().installs.is_empty());
}

#[test]
fn a_failed_recipe_lookup_is_not_reported_against_a_replacement_instance() {
    let (backend, mut state) = missing_antigravity();
    let id = ANTIGRAVITY_INSTANCE_ID;
    let _ = state.request_install(id).unwrap();
    let mut replacement = backend.instances().unwrap();
    let slot = replacement.instances.iter_mut().find(|i| i.config.id == id).unwrap();
    *slot = missing_builtin(HarnessKind::Codex, id);
    state.apply_snapshot(replacement);
    state.apply_install_details(id, Err(BackendError::Transport("Missing Antigravity recipe".into())));
    assert!(!state.install_lookup_pending());
    assert!(state.refusal_error.is_none());
    assert!(state.confirm.is_none());
}

#[test]
fn an_install_confirmation_is_bound_to_the_instances_recipe() {
    let (backend, mut state) = missing_antigravity();
    let id = ANTIGRAVITY_INSTANCE_ID;
    let recipe = state.request_install(id).unwrap();
    state.apply_install_details(id, backend.vendor_app(&recipe));
    assert!(state.confirm.is_some());
    let mut replacement = backend.instances().unwrap();
    let slot = replacement.instances.iter_mut().find(|i| i.config.id == id).unwrap();
    *slot = missing_builtin(HarnessKind::Codex, id);
    state.apply_snapshot(replacement);
    assert!(state.confirm.is_none());
    assert!(!state.execute_confirm(&backend));
    assert!(state.install.running().is_none());
    let recipe = state.request_install(id).unwrap();
    assert_eq!(recipe, "codex");
    state.apply_install_details(id, backend.vendor_app(&recipe));
    assert!(matches!(state.confirm, Some(PendingConfirm::Install { recipe, .. }) if recipe == "codex"));
}

#[test]
fn closing_while_an_install_runs_asks_first() {
    let backend = FakeBackend::with_defaults();
    let mut state = LeverSettingsState::new(PageId::Harnesses);
    state.load_initial(&backend);
    assert!(state.select_instance_local("claude-code"));
    let recipe = state.request_install("claude-code").unwrap();
    state.apply_install_details("claude-code", backend.vendor_app(&recipe));
    assert!(state.execute_confirm(&backend));

    assert!(!state.request_close(), "the window stays while the install runs");
    assert_eq!(
        state.confirm,
        Some(PendingConfirm::StopInstallClose {
            name: "Claude Code".into()
        })
    );
    assert!(!state.handle_escape(), "Escape keeps installing");
    assert_eq!(state.confirm, None);
    assert!(state.install.running().is_some());

    assert!(!state.handle_escape(), "Escape asks too");
    assert!(state.execute_confirm(&backend), "Stop & close closes the window");
}

#[test]
fn the_confirm_says_when_a_recipe_asks_for_root() {
    let backend = FakeBackend::with_defaults();
    let mut state = LeverSettingsState::new(PageId::Harnesses);
    state.load_initial(&backend);
    assert!(state.select_instance_local("claude-code"));
    let recipe = state.request_install("claude-code").unwrap();

    let mut details = backend.vendor_app(&recipe).unwrap();
    assert!(!details.needs_root, "the shipped recipe raises no ask");
    details.needs_root = true;
    details.root_remove = vec![serde_json::from_value(serde_json::json!({"argv": ["true"]})).unwrap()];
    state.apply_install_details("claude-code", Ok(details.clone()));
    assert!(matches!(
        state.confirm,
        Some(PendingConfirm::Install { needs_root: false, .. })
    ));
    state.cancel_confirm();
    let recipe = state.request_install("claude-code").unwrap();
    assert_eq!(recipe, "claude-code");
    details.root_packages = vec!["git".into()];
    details.origin = None;
    state.apply_install_details("claude-code", Ok(details));
    assert_eq!(
        state.confirm,
        Some(PendingConfirm::Install {
            expected: Box::new(state.instance("claude-code").unwrap().config.clone()),
            recipe: "claude-code".into(),
            revision: RecipeRevision::of(recipe_details("claude-code").toml.as_deref().unwrap()),
            origin: "the address in /usr/share/crowbaros/recipes/claude-code.toml".into(),
            needs_root: true,
        })
    );
}

#[test]
fn a_look_asked_for_while_one_runs_follows_it() {
    let backend = FakeBackend::with_defaults();
    let mut state = LeverSettingsState::new(PageId::Harnesses);
    state.load_initial(&backend);
    assert!(state.select_instance_local("claude-code"));
    let first = state.begin_check_again().unwrap();
    assert_eq!(state.begin_look(true), None, "one look at a time");
    state.apply_check_result(first, backend.check_instances(None), true);
    assert!(state.take_queued_look(), "the look asked for meanwhile runs next");
    assert!(!state.take_queued_look());
}

fn start_install(state: &mut LeverSettingsState, backend: &FakeBackend) {
    state.select_instance_local("claude-code");
    let recipe = state.request_install("claude-code").unwrap();
    state.apply_install_details("claude-code", backend.vendor_app(&recipe));
    assert!(state.execute_confirm(backend));
}

#[test]
fn stop_and_close_names_unsaved_edits_it_would_discard() {
    let backend = FakeBackend::with_defaults();
    let mut state = LeverSettingsState::new(PageId::Harnesses);
    state.load_initial(&backend);
    start_install(&mut state, &backend);
    state.draft.as_mut().unwrap().name = "Renamed OpenCode".into();

    assert!(!state.request_close());
    assert_eq!(
        state.confirm,
        Some(PendingConfirm::StopInstallClose {
            name: "Claude Code".into()
        })
    );
    assert!(state.close_discards_edits());
}

#[test]
fn the_close_confirm_goes_when_the_install_ends() {
    let backend = FakeBackend::with_defaults();
    let mut state = LeverSettingsState::new(PageId::Harnesses);
    state.load_initial(&backend);
    start_install(&mut state, &backend);
    assert!(!state.request_close());
    assert!(matches!(state.confirm, Some(PendingConfirm::StopInstallClose { .. })));

    assert!(run_install(&mut state, &backend));
    assert_eq!(state.confirm, None, "nothing is left to stop");
}

#[test]
fn a_late_recipe_lookup_replaces_no_other_confirm() {
    let backend = FakeBackend::with_defaults();
    let mut state = LeverSettingsState::new(PageId::Harnesses);
    state.load_initial(&backend);
    assert!(state.select_instance_local("claude-code"));
    let recipe = state.request_install("claude-code").unwrap();
    assert!(state.install_lookup_pending(), "Install waits for the lookup");
    assert_eq!(
        state.request_install("claude-code"),
        None,
        "a second press asks nothing"
    );

    state.draft.as_mut().unwrap().name = "Renamed OpenCode".into();
    assert!(!state.request_close());
    state.apply_install_details("claude-code", backend.vendor_app(&recipe));
    assert_eq!(state.confirm, Some(PendingConfirm::DiscardUnsavedClose));
    assert!(!state.install_lookup_pending());

    state.cancel_confirm();
    let recipe = state.request_install("claude-code").unwrap();
    state.instance_mut("claude-code").unwrap().installed = true;
    state.apply_install_details("claude-code", backend.vendor_app(&recipe));
    assert_eq!(state.confirm, None);
}

#[test]
fn install_output_splits_carriage_returns_into_lines() {
    let mut state = LeverSettingsState::new(PageId::Harnesses);
    state.install = Installation::Running(InstallRun {
        instance_revision: "0".into(),
        expected: Box::new(missing_builtin(HarnessKind::ClaudeCode, "claude-code").config),
        recipe: "claude-code".into(),
        revision: RecipeRevision::of(recipe_details("claude-code").toml.as_deref().unwrap()),
        latest: None,
        partial: String::new(),
    });
    state.apply_install_output("Downloading 10%\rDownloading 50%\rDownloading 100%\r");
    assert_eq!(
        state.install.running().unwrap().latest.as_deref(),
        Some("Downloading 100%")
    );
}

#[test]
fn an_instance_already_on_is_not_said_to_be_switched_on() {
    let backend = FakeBackend::with_defaults();
    let mut state = LeverSettingsState::new(PageId::Harnesses);
    state.load_initial(&backend);
    assert!(state.toggle_instance_enabled("claude-code", true, &backend));
    assert_eq!(
        state.instance("claude-code").unwrap().state,
        InstanceState::NotInstalled
    );
    let writes = backend.inner.lock().unwrap().writes;

    start_install(&mut state, &backend);
    assert!(run_install(&mut state, &backend));
    assert_eq!(state.notice.as_deref(), Some("Installed Claude Code."));
    assert_eq!(backend.inner.lock().unwrap().writes, writes, "nothing to switch on");
    let mut broken = state.snapshot().clone();
    broken.settings_error = Some("Invalid settings".into());
    state.apply_snapshot(broken);
    assert_eq!(state.notice.as_deref(), Some("Installed Claude Code."));
}

#[test]
fn the_list_row_says_an_install_is_going_on() {
    let backend = FakeBackend::with_defaults();
    let mut state = LeverSettingsState::new(PageId::Harnesses);
    state.load_initial(&backend);
    assert_eq!(state.instance_label("claude-code"), "Off, not installed");
    start_install(&mut state, &backend);
    assert_eq!(state.instance_label("claude-code"), "Installing…");
    assert_eq!(state.instance_label("opencode"), "Signed in as person@example.org");
}

#[test]
fn a_failed_switch_on_keeps_its_reason_through_the_look_after() {
    let backend = FakeBackend::with_defaults();
    let mut state = LeverSettingsState::new(PageId::Harnesses);
    state.load_initial(&backend);
    start_install(&mut state, &backend);
    backend.refuse_next("storage-error", "Could not write lever.json: disk full");

    assert!(
        run_install(&mut state, &backend),
        "Lever still looks at what was installed"
    );
    let seq = state.begin_look(true).unwrap();
    state.apply_check_result(seq, backend.check_instances(None), true);
    assert_eq!(
        state.refusal_error.as_deref(),
        Some("Could not write lever.json: disk full"),
        "the silent look keeps why it was not switched on"
    );
    assert_eq!(
        state.notice.as_deref(),
        Some("Installed Claude Code, but could not switch it on.")
    );
}

#[test]
fn an_open_install_confirm_runs_nothing_once_there_is_nothing_to_install() {
    let backend = FakeBackend::with_defaults();
    let mut state = LeverSettingsState::new(PageId::Harnesses);
    state.load_initial(&backend);
    assert!(state.select_instance_local("claude-code"));
    let recipe = state.request_install("claude-code").unwrap();
    state.apply_install_details("claude-code", backend.vendor_app(&recipe));
    assert!(matches!(state.confirm, Some(PendingConfirm::Install { .. })));

    state.instance_mut("claude-code").unwrap().installed = true;
    assert!(!state.execute_confirm(&backend));
    assert!(state.install.running().is_none());
    assert_eq!(state.notice.as_deref(), Some("Claude Code is already installed."));
    assert!(backend.inner.lock().unwrap().installs.is_empty());
}

#[test]
fn stop_and_close_names_edits_made_after_it_asked() {
    let backend = FakeBackend::with_defaults();
    let mut state = LeverSettingsState::new(PageId::Harnesses);
    state.load_initial(&backend);
    start_install(&mut state, &backend);
    assert!(!state.request_close());
    assert!(!state.close_discards_edits());
    state.draft.as_mut().unwrap().name = "Renamed OpenCode".into();
    assert!(state.close_discards_edits());
}

#[test]
fn a_recipe_lookup_that_returns_after_the_person_moved_on_asks_nothing() {
    let backend = FakeBackend::with_defaults();
    let mut state = LeverSettingsState::new(PageId::Harnesses);
    state.load_initial(&backend);
    assert!(state.select_instance_local("claude-code"));
    let recipe = state.request_install("claude-code").unwrap();
    state.set_page_local(PageId::Threads, &backend);
    state.apply_install_details("claude-code", backend.vendor_app(&recipe));
    assert_eq!(state.confirm, None);
}

#[test]
fn a_disconnect_drops_a_queued_look() {
    let backend = FakeBackend::with_defaults();
    let mut state = LeverSettingsState::new(PageId::Harnesses);
    state.load_initial(&backend);
    state.begin_check_again().unwrap();
    assert_eq!(state.begin_look(true), None);
    state.apply_disconnected("Lever stopped.".into());
    assert!(!state.take_queued_look());
}

#[test]
fn a_recipe_lookup_that_returns_after_another_harness_was_picked_asks_nothing() {
    let backend = FakeBackend::with_defaults();
    let mut state = LeverSettingsState::new(PageId::Harnesses);
    state.load_initial(&backend);
    assert!(state.select_instance_local("claude-code"));
    let recipe = state.request_install("claude-code").unwrap();
    assert!(state.select_instance_local("opencode"));
    state.apply_install_details("claude-code", backend.vendor_app(&recipe));
    assert_eq!(state.confirm, None);
}

#[test]
fn an_install_confirm_goes_once_lever_sees_the_program() {
    let backend = FakeBackend::with_defaults();
    let mut state = LeverSettingsState::new(PageId::Harnesses);
    state.load_initial(&backend);
    assert!(state.select_instance_local("claude-code"));
    let recipe = state.request_install("claude-code").unwrap();
    state.apply_install_details("claude-code", backend.vendor_app(&recipe));
    assert!(matches!(state.confirm, Some(PendingConfirm::Install { .. })));
    assert_eq!(
        state.request_install("claude-code"),
        None,
        "no second lookup under a confirm"
    );

    let mut looked = backend.instances().unwrap();
    looked
        .instances
        .iter_mut()
        .find(|i| i.config.id == "claude-code")
        .unwrap()
        .installed = true;
    state.apply_snapshot(looked);
    assert_eq!(state.confirm, None);
}

#[test]
fn install_output_shows_its_latest_line_while_it_runs() {
    let mut state = LeverSettingsState::new(PageId::Harnesses);
    state.install = Installation::Running(InstallRun {
        instance_revision: "0".into(),
        expected: Box::new(missing_builtin(HarnessKind::ClaudeCode, "claude-code").config),
        recipe: "claude-code".into(),
        revision: RecipeRevision::of(recipe_details("claude-code").toml.as_deref().unwrap()),
        latest: None,
        partial: String::new(),
    });
    state.apply_install_output("Fetching Claude Code 2.1.340\nChecked ");
    assert_eq!(
        state.install.running().unwrap().latest.as_deref(),
        Some("Fetching Claude Code 2.1.340")
    );
    state.apply_install_output("its SHA-256\n\n");
    assert_eq!(
        state.install.running().unwrap().latest.as_deref(),
        Some("Checked its SHA-256")
    );
}

#[test]
fn antigravity_offers_terminal_sign_in_without_claiming_an_account() {
    let backend = FakeBackend::with_defaults();
    let mut state = LeverSettingsState::new(PageId::Harnesses);
    state.load_initial(&backend);
    state.start_add_wizard();
    let wizard = state.add_wizard.as_mut().unwrap();
    wizard.select_kind(HarnessKind::Antigravity);
    wizard.next_step().unwrap();
    wizard.set_name("Work".into());
    wizard.next_step().unwrap();
    assert_eq!(wizard.program, "agy");
    assert_eq!(wizard.args, ["acp"]);
    assert_eq!(wizard.config_dir, "~/.config/crowbaros/harnesses/work");
    assert_eq!(
        config_folder_hint(wizard.kind),
        "Separate folders can still share a sign-in."
    );
    assert!(state.finish_add_wizard(&backend));
    let added = state.instance("work").unwrap();
    assert_eq!(added.state, InstanceState::Ready);
    assert_eq!(state_label(added), "Installed");
    assert_eq!(
        state.empty_models_hint(added).text,
        "Sign in if needed, then choose Refresh."
    );
    assert!(can_sign_in(added));
    assert!(!can_install(added));
    assert!(state.sign_in("work", &backend));
    assert_eq!(backend.inner.lock().unwrap().sign_ins, ["work"]);
    assert!(state.set_new_thread_instance(Some("opencode".into()), &backend));
    assert!(state.set_new_thread_mode(Some("full-access".into()), &backend));
    assert!(state.set_new_thread_instance(Some("work".into()), &backend));
    assert_eq!(state.snapshot().new_thread.mode.as_deref(), Some("full-access"));
}

#[test]
fn an_empty_model_list_only_suggests_choices_this_harness_offers() {
    let (backend, mut state) = missing_antigravity();
    let off = state.instance(ANTIGRAVITY_INSTANCE_ID).unwrap();
    assert!(state.empty_models_hint(off).text.contains("Install"));
    let mut inst = state.instance("opencode").unwrap().clone();
    assert_eq!(
        state.empty_models_hint(&inst).text,
        "Add a Model or enable free hosted Models in Setup."
    );
    let query = state.model_query("opencode").unwrap();
    state.apply_models_result(&query, Err(BackendError::Transport("Stopped.".into())), false);
    assert_eq!(state.empty_models_hint(&inst).text, "Choose Refresh to try again.");
    inst.state = InstanceState::NotSignedIn;
    assert!(state.empty_models_hint(&inst).text.contains("free hosted Models"));
    inst.config.free_hosted_models = true;
    assert!(!state.empty_models_hint(&inst).text.contains("free hosted Models"));
    inst.config.free_hosted_models = false;
    inst.config.kind = HarnessKind::Acp;
    inst.state = InstanceState::Ready;
    assert_eq!(state.empty_models_hint(&inst).text, "Choose Refresh or add a Model.");
    inst.state = InstanceState::Locked;
    assert!(state.empty_models_hint(&inst).text.contains("Unlock"));
    assert!(state.toggle_instance_enabled(ANTIGRAVITY_INSTANCE_ID, true, &backend));
    assert_eq!(
        state
            .empty_models_hint(state.instance(ANTIGRAVITY_INSTANCE_ID).unwrap())
            .text,
        "Choose Install or enter the program path in Setup, then check again."
    );
}

#[test]
fn an_empty_models_heading_waits_for_an_answer_before_it_says_none_are_listed() {
    let backend = FakeBackend::with_defaults();
    let mut state = LeverSettingsState::new(PageId::Harnesses);
    assert_eq!(state.empty_models_heading("opencode"), "Models");
    state.load_initial(&backend);
    let snapshot = state.snapshot().clone();
    state.offers.clear();
    state.apply_snapshot(snapshot);
    assert_eq!(state.empty_models_heading("opencode"), "Models");
    let query = state.model_query("opencode").unwrap();
    let mut offer = backend.models("opencode", false, true).unwrap();
    state.apply_models_result(&query, Err(BackendError::Transport("Stopped.".into())), false);
    assert_eq!(state.empty_models_heading("opencode"), "Models didn’t load");
    offer.models.clear();
    state.apply_models_result(&query, Ok(offer), false);
    assert_eq!(state.empty_models_heading("opencode"), "No Models listed");
}

#[test]
fn compaction_saves_independently_of_launch_edits() {
    let backend = FakeBackend::with_defaults();
    let mut state = LeverSettingsState::new(PageId::Harnesses);
    state.load_initial(&backend);
    let id = "opencode";
    state.draft.as_mut().unwrap().name = "Draft".into();
    assert!(state.set_compaction(id, Some(true), &backend));
    assert!(state.draft_is_dirty());
    assert_eq!(state.instance(id).unwrap().config.name, "OpenCode");
    assert!(state.save_draft(&backend));
    assert_eq!(state.instance(id).unwrap().config.name, "Draft");
    assert_eq!(state.instance(id).unwrap().config.background_compaction, Some(true));
    assert!(state.set_compaction(id, None, &backend));
    assert_eq!(state.instance(id).unwrap().config.background_compaction, None);
}

#[test]
fn harnesses_page_edits_models_toggles_sign_in_and_check_again() {
    let backend = FakeBackend::with_defaults();
    let mut state = LeverSettingsState::new(PageId::Harnesses);
    state.load_initial(&backend);

    assert!(state.connected);
    assert_eq!(state.selected_id.as_deref(), Some("opencode"));
    assert_eq!(state.lever_version.as_deref(), Some("0.4.2"));
    assert_eq!(
        state.snapshot().settings_path.as_deref(),
        Some("/home/person/.config/crowbaros/lever.json")
    );

    assert!(state.toggle_free_hosted_models("opencode", true, &backend));
    assert!(state.instance("opencode").unwrap().config.free_hosted_models);

    {
        let d = state.draft.as_mut().unwrap();
        d.name = "Personal OpenCode".into();
        d.env.push(("CUSTOM_ENDPOINT".into(), "https://example.org".into()));
        d.args.push("--verbose".into());
    }
    assert!(state.draft_is_dirty());
    assert!(state.save_draft(&backend));
    assert!(!state.draft_is_dirty());
    assert_eq!(state.instance("opencode").unwrap().config.name, "Personal OpenCode");
    state.preload_selected_models(&backend);

    assert!(state.toggle_model_starred("opencode", "openai/gpt-5", &backend));
    assert_eq!(
        state.instance("opencode").unwrap().config.models.starred,
        vec!["openai/gpt-5"]
    );
    assert!(state.toggle_model_hidden("opencode", "anthropic/claude-sonnet", &backend));
    assert_eq!(
        state.instance("opencode").unwrap().config.models.hidden,
        vec!["anthropic/claude-sonnet"]
    );
    assert!(state.move_model("opencode", "anthropic/claude-sonnet", -1, &backend));
    assert_eq!(
        state.instance("opencode").unwrap().config.models.order[0],
        "anthropic/claude-sonnet"
    );
    assert!(state.add_custom_model("opencode", "local/qwen", "Local Qwen", &backend));
    assert_eq!(state.instance("opencode").unwrap().config.models.added.len(), 1);
    assert!(state.remove_custom_model("opencode", "local/qwen", &backend));
    assert!(state.instance("opencode").unwrap().config.models.added.is_empty());

    assert!(state.sign_in("opencode", &backend));
    assert_eq!(backend.inner.lock().unwrap().sign_ins, vec!["opencode"]);
    assert!(state.check_again(&backend));
    assert_eq!(backend.inner.lock().unwrap().checks, 1);

    assert!(state.toggle_instance_enabled("opencode", false, &backend));
    assert!(!state.instance("opencode").unwrap().config.enabled);
}

#[test]
fn add_harness_three_steps_and_confirmed_removal() {
    let backend = FakeBackend::with_defaults();
    let mut state = LeverSettingsState::new(PageId::Harnesses);
    state.load_initial(&backend);

    state.start_add_wizard();
    {
        let w = state.add_wizard.as_mut().unwrap();
        assert_eq!(w.step, AddStep::Kind);
        w.select_kind(HarnessKind::ClaudeCode);
        assert!(w.next_step().is_ok());
        assert_eq!(w.step, AddStep::Identity);
        w.set_name("Claude Work".into());
        assert_eq!(w.id, "claude-work");
        assert_eq!(w.config_dir, "~/.config/crowbaros/harnesses/claude-work");
        w.set_accent("#5EC287".into());
        assert!(w.next_step().is_ok());
        assert_eq!(w.step, AddStep::Settings);
        w.env.push(("ANTHROPIC_BASE_URL".into(), "https://example.org".into()));
    }
    assert!(state.finish_add_wizard(&backend));
    assert!(state.add_wizard.is_none());
    assert_eq!(state.selected_id.as_deref(), Some("claude-work"));
    assert!(!state.selected_instance().unwrap().builtin);

    state.request_remove_selected();
    assert!(matches!(state.confirm, Some(PendingConfirm::RemoveInstance { .. })));
    assert!(!state.handle_escape());
    assert!(state.confirm.is_none());
    assert!(state.instance("claude-work").is_some());

    state.request_remove_selected();
    assert!(state.execute_confirm(&backend));
    assert!(state.instance("claude-work").is_none());
    assert_eq!(state.selected_id.as_deref(), Some("opencode"));

    state.request_remove_selected();
    assert!(state.confirm.is_none());
    state.request_reset_selected();
    assert!(matches!(state.confirm, Some(PendingConfirm::ResetInstance { .. })));
    assert!(state.execute_confirm(&backend));
}

#[test]
fn threads_and_general_pages_update_state_and_persist() {
    let backend = FakeBackend::with_defaults();
    let mut state = LeverSettingsState::new(PageId::Threads);
    state.load_initial(&backend);
    state.set_page(PageId::Threads, &backend);

    assert!(state.set_new_thread_instance(Some("opencode".into()), &backend));
    assert!(state.set_new_thread_model(Some("openai/gpt-5".into()), &backend));
    assert!(
        !state.offers["opencode"].efforts.contains_key("openai/gpt-5"),
        "efforts must load asynchronously, not during model selection"
    );
    state.preload_threads_data(&backend);
    assert!(state.set_new_thread_effort(Some("high".into()), &backend));
    assert!(state.set_new_thread_mode(Some("full-access".into()), &backend));
    assert_eq!(state.snapshot().new_thread.instance.as_deref(), Some("opencode"));
    assert_eq!(state.snapshot().new_thread.model.as_deref(), Some("openai/gpt-5"));
    assert_eq!(state.snapshot().new_thread.effort.as_deref(), Some("high"));
    assert_eq!(state.snapshot().new_thread.mode.as_deref(), Some("full-access"));
    assert_eq!(
        state.offers["opencode"].efforts.get("openai/gpt-5").map(Vec::len),
        Some(2)
    );

    state.set_page(PageId::General, &backend);
    assert!(state.set_drawer_popped(true, &backend));
    assert!(state.set_drawer_fraction(Some(0.48), &backend));
    assert_eq!(
        backend.read_drawer_place(),
        DrawerPlace {
            popped: true,
            fraction: Some(0.48),
        }
    );
}

#[test]
fn snapshot_titles_reach_the_state() {
    let backend = FakeBackend::with_defaults();
    backend.inner.lock().unwrap().snapshot.titles = TitleModel {
        instance: Some("opencode".into()),
        model: Some("openai/gpt-5".into()),
    };
    let mut state = LeverSettingsState::new(PageId::Threads);
    state.load_initial(&backend);
    assert_eq!(state.snapshot().titles.instance.as_deref(), Some("opencode"));
    assert_eq!(state.snapshot().titles.model.as_deref(), Some("openai/gpt-5"));
    assert_eq!(state.effective_titles(), state.snapshot().titles);
    assert!(state.model_offer("opencode").is_some());

    let mut snap = backend.instances().unwrap();
    snap.titles = TitleModel {
        instance: Some("claude-code".into()),
        model: None,
    };
    state.apply_snapshot(snap);
    assert_eq!(state.snapshot().titles.instance.as_deref(), Some("claude-code"));
    assert_eq!(state.snapshot().titles.model, None);
}

#[test]
fn a_late_folder_reply_preserves_newer_project_limits() {
    let backend = FakeBackend::with_defaults();
    let mut state = LeverSettingsState::new(PageId::Threads);
    state.load_initial(&backend);
    let change = state.begin_project_limit("/tmp/work").unwrap();
    let saved = change.save(&backend);
    let mut newer = backend.instances().unwrap();
    newer.project_delegation[0].allowed.insert("opencode".into());
    state.apply_snapshot(newer.clone());
    assert!(!state.finish_project_change(change, saved));
    assert_eq!(state.snapshot().project_delegation, newer.project_delegation);
}

#[test]
fn project_limits_start_empty_and_never_discard_a_newer_choice() {
    let backend = FakeBackend::with_defaults();
    let mut state = LeverSettingsState::new(PageId::Threads);
    state.load_initial(&backend);
    let folder = "/tmp/work";
    let change = state.begin_project_limit(folder).unwrap();
    let saved = change.save(&backend);
    assert!(state.finish_project_change(change, saved));
    assert!(state.begin_project_limit(folder).is_none());
    assert!(state.begin_project_limit("/tmp/work/").is_none());
    let empty = state.snapshot().project_delegation[0].clone();
    assert!(empty.allowed.is_empty());
    assert!(state.allow_in_project(folder, "opencode", true, &backend));
    assert!(state.snapshot().project_delegation[0].allowed.contains("opencode"));
    assert!(state.allow_delegation("opencode", false, &backend));
    assert!(state.allow_in_project(folder, "opencode", false, &backend));
    assert!(!state.allow_in_project(folder, "opencode", true, &backend));
    assert!(!state.allow_in_project(folder, "removed", true, &backend));
    state.confirm = Some(PendingConfirm::RemoveProjectLimit(empty));
    backend.inner.lock().unwrap().snapshot.project_delegation[0]
        .allowed
        .insert("opencode".into());
    let stale = state.begin_project_limit("/tmp/other").unwrap();
    let refused = stale.save(&backend);
    assert!(!state.finish_project_change(stale, refused));
    state.apply_snapshot(backend.instances().unwrap());
    assert!(!state.execute_confirm(&backend));
    let latest = state.snapshot().project_delegation[0].clone();
    assert!(latest.allowed.contains("opencode"));
    state.confirm = Some(PendingConfirm::RemoveProjectLimit(latest));
    assert!(state.execute_confirm(&backend));
    assert!(backend.instances().unwrap().project_delegation.is_empty());
    assert!(state.snapshot().delegation.disabled.contains("opencode"));
    state.apply_disconnected("Stopped".into());
    assert!(state.begin_project_limit(folder).is_none());
}

#[test]
fn every_limit_on_delegates_lever_takes_is_a_choice_or_shows_as_the_current_one() {
    use crowbar_protocol::lever::DelegationSettings;
    for (limit, range) in [
        (DelegateLimit::Levels, DelegationSettings::LEVELS),
        (DelegateLimit::AtOnce, DelegationSettings::ACTIVE),
        (DelegateLimit::PerProject, DelegationSettings::ACTIVE),
    ] {
        for value in range.clone() {
            let choices = limit.choices(value);
            assert!(
                choices.contains(&value) && choices.is_sorted_by(|a, b| a < b),
                "{choices:?}"
            );
            assert!(choices.iter().all(|choice| range.contains(choice)), "{choices:?}");
        }
        let default = limit.of(&DelegationSettings::default());
        let usual = limit.choices(default);
        assert_eq!((usual.first(), usual.last()), (Some(range.start()), Some(range.end())));
    }
    assert_eq!(DelegateLimit::AtOnce.choices(7), [1, 2, 3, 4, 6, 7, 8, 12, 16]);
}

#[test]
fn project_budgets_change_one_limit_at_a_time_and_preserve_concurrent_choices() {
    use crowbar_protocol::lever::ResourceLimit::{Maximum, Unlimited};
    let backend = FakeBackend::with_defaults();
    let mut state = LeverSettingsState::new(PageId::Threads);
    state.load_initial(&backend);
    assert!(state.set_resource_limit(None, Resource::Cpu, Some(Maximum(100)), &backend));
    assert!(state.set_resource_limit(None, Resource::Memory, Some(Maximum(1024)), &backend));
    assert!(state.set_resource_limit(Some("p-book"), Resource::Cpu, Some(Unlimited), &backend));
    assert!(state.set_resource_limit(Some("p-trip"), Resource::Memory, Some(Maximum(512)), &backend));
    let saved = backend.instances().unwrap().delegation.resources;
    assert_eq!(saved.for_project("p-book").cpu_percent, Unlimited);
    assert_eq!(saved.for_project("p-book").memory_mib, Maximum(1024));
    assert_eq!(saved.for_project("p-trip").cpu_percent, Maximum(100));
    assert_eq!(saved.for_project("p-trip").memory_mib, Maximum(512));
    backend
        .inner
        .lock()
        .unwrap()
        .snapshot
        .delegation
        .resources
        .cpu_percent
        .default = Maximum(75);
    assert!(!state.set_resource_limit(Some("p-book"), Resource::Cpu, None, &backend));
    assert_eq!(state.snapshot().delegation.resources, saved);
    state.apply_snapshot(backend.instances().unwrap());
    assert!(state.set_resource_limit(Some("p-book"), Resource::Cpu, None, &backend));
    assert_eq!(
        backend
            .instances()
            .unwrap()
            .delegation
            .resources
            .for_project("p-book")
            .cpu_percent,
        Maximum(75)
    );
    assert!(Resource::Cpu.offer(Maximum(75)).contains(&Maximum(75)));
    assert!(Resource::Memory.offer(Maximum(1536)).contains(&Maximum(1536)));
    state.apply_disconnected("Offline".into());
    assert!(!state.set_resource_limit(None, Resource::Memory, Some(Unlimited), &backend));
}

#[test]
fn project_places_follow_the_default_unless_set_and_keep_a_concurrent_edit() {
    let backend = FakeBackend::with_defaults();
    let mut state = LeverSettingsState::new(PageId::Threads);
    state.load_initial(&backend);
    assert!(state.set_project_limit("p-book", Some(1), &backend));
    assert!(state.set_delegate_limit(DelegateLimit::PerProject, 4, &backend));
    let saved = backend.instances().unwrap().delegation;
    assert_eq!(saved.project_limit("p-book"), 1);
    assert_eq!(saved.project_limit("p-other"), 4);
    backend.inner.lock().unwrap().snapshot.delegation.per_project = 6;
    assert!(!state.set_project_limit("p-book", None, &backend));
    assert_eq!(state.snapshot().delegation, saved);
    state.apply_snapshot(backend.instances().unwrap());
    assert!(state.set_project_limit("p-book", None, &backend));
    let saved = backend.instances().unwrap().delegation;
    assert!(saved.project_limits.is_empty());
    assert_eq!(saved.project_limit("p-book"), 6);
    state.apply_disconnected("Stopped".into());
    assert!(!state.set_project_limit("p-book", Some(2), &backend));
}

#[test]
fn delegation_settings_keep_the_two_choices_independent_and_follow_live_changes() {
    let backend = FakeBackend::with_defaults();
    let mut state = LeverSettingsState::new(PageId::Threads);
    state.load_initial(&backend);
    assert!(state.snapshot().delegation.is_default());
    assert!(state.set_delegation_when(DelegationWhen::AskBeforeDelegating, &backend));
    assert!(state.allow_delegation("opencode", false, &backend));
    assert!(state.instance("opencode").unwrap().config.enabled);
    assert!(state.snapshot().delegation.disabled.contains("opencode"));
    assert_eq!(state.snapshot().delegation.when, DelegationWhen::AskBeforeDelegating);
    assert_eq!(backend.instances().unwrap().delegation, state.snapshot().delegation);
    backend.inner.lock().unwrap().snapshot.delegation.when = DelegationWhen::OnlyWhenIAsk;
    assert!(!state.allow_delegation("opencode", true, &backend));
    assert!(state.snapshot().delegation.disabled.contains("opencode"));
    assert_eq!(state.refusal_error.as_deref(), Some("Settings changed."));
    state.apply_snapshot(backend.instances().unwrap());
    assert_eq!(state.snapshot().delegation.when, DelegationWhen::OnlyWhenIAsk);
    assert!(state.allow_delegation("opencode", true, &backend));
    assert!(!state.allow_delegation("removed", true, &backend));
    assert!(state.set_delegate_limit(DelegateLimit::Levels, 1, &backend));
    assert!(state.set_delegate_limit(DelegateLimit::AtOnce, 12, &backend));
    let saved = backend.instances().unwrap().delegation;
    assert!(saved.disabled.is_empty());
    assert_eq!(
        (saved.levels, saved.active, saved.when),
        (1, 12, DelegationWhen::OnlyWhenIAsk)
    );
    let mut broken = backend.instances().unwrap();
    broken.settings_error = Some("Invalid settings".into());
    state.apply_snapshot(broken);
    assert!(!state.set_delegation_when(DelegationWhen::WheneverUseful, &backend));
    assert!(!state.allow_delegation("opencode", false, &backend));
    assert!(!state.set_delegate_limit(DelegateLimit::Levels, 2, &backend));
    assert_eq!(state.snapshot().delegation, saved);
    state.apply_disconnected("Stopped".into());
    assert!(!state.set_delegation_when(DelegationWhen::WheneverUseful, &backend));
    assert!(!state.set_delegate_limit(DelegateLimit::AtOnce, 2, &backend));
    assert_eq!(state.snapshot().delegation, saved);
    assert_eq!(backend.instances().unwrap().delegation, saved);
}

#[test]
fn titles_pickers_send_set_title_model() {
    let backend = FakeBackend::with_defaults();
    let mut state = LeverSettingsState::new(PageId::Threads);
    state.load_initial(&backend);
    assert!(state.effective_titles().is_empty());

    assert!(state.set_titles_instance(Some("opencode".into()), &backend));
    assert!(state.set_titles_model(Some("openai/gpt-5".into()), &backend));
    assert_eq!(state.snapshot().titles.instance.as_deref(), Some("opencode"));
    assert_eq!(state.snapshot().titles.model.as_deref(), Some("openai/gpt-5"));
    assert!(state.set_titles_instance(Some("claude-code".into()), &backend));
    assert_eq!(state.snapshot().titles.model, None);
    assert!(state.set_titles_model(Some("haiku".into()), &backend));
    assert!(state.set_titles_instance(None, &backend));
    assert!(state.snapshot().titles.is_empty());

    let title = |instance: Option<&str>, model: Option<&str>| TitleModel {
        instance: instance.map(str::to_string),
        model: model.map(str::to_string),
    };
    assert_eq!(
        backend.inner.lock().unwrap().titles_sent,
        vec![
            title(Some("opencode"), None),
            title(Some("opencode"), Some("openai/gpt-5")),
            title(Some("claude-code"), None),
            title(Some("claude-code"), Some("haiku")),
            title(None, None),
        ]
    );

    assert!(!state.set_titles_model(Some("haiku".into()), &backend));
    assert_eq!(backend.inner.lock().unwrap().titles_sent.len(), 5);
}

#[test]
fn removed_title_instance_reads_as_the_threads_own_harness() {
    let backend = FakeBackend::with_defaults();
    backend.inner.lock().unwrap().snapshot.titles = TitleModel {
        instance: Some("gone".into()),
        model: Some("some/model".into()),
    };
    let mut state = LeverSettingsState::new(PageId::Threads);
    state.load_initial(&backend);
    assert_eq!(state.snapshot().titles.instance.as_deref(), Some("gone"));
    assert!(state.effective_titles().is_empty());
    assert_eq!(state.titles_fetch_target(), None);

    assert!(state.set_titles_instance(Some("opencode".into()), &backend));
    assert_eq!(
        backend.inner.lock().unwrap().titles_sent,
        vec![TitleModel {
            instance: Some("opencode".into()),
            model: None,
        }]
    );
}

#[test]
fn title_refusals_and_a_stopped_lever_change_nothing() {
    let backend = FakeBackend::with_defaults();
    let mut state = LeverSettingsState::new(PageId::Threads);
    state.load_initial(&backend);

    backend.refuse_next("no-instance", "There is no harness instance 'opencode'.");
    assert!(!state.set_titles_instance(Some("opencode".into()), &backend));
    assert_eq!(
        state.refusal_error.as_deref(),
        Some("There is no harness instance 'opencode'.")
    );
    assert!(state.snapshot().titles.is_empty());

    backend.set_connected(false);
    state.apply_disconnected("Lever is not running.".into());
    assert!(!state.set_titles_instance(Some("opencode".into()), &backend));
    assert!(!state.set_titles_model(Some("openai/gpt-5".into()), &backend));
    assert!(backend.inner.lock().unwrap().titles_sent.is_empty());
    assert_eq!(backend.inner.lock().unwrap().writes, 0);
}

#[test]
fn model_offers_and_efforts_expire_on_launch_changes_but_survive_a_rename() {
    let backend = FakeBackend::with_defaults();
    let mut state = LeverSettingsState::new(PageId::Threads);
    state.load_initial(&backend);
    let id = "opencode";
    let model = "openai/gpt-5";
    let query = state.model_query(id).unwrap();
    state.apply_efforts_result(&query, model, backend.efforts(id, model));
    let mut snapshot = state.snapshot().clone();
    snapshot.instances[0].config.name = "Personal".into();
    assert!(!state.apply_snapshot(snapshot.clone()).selected_offer_stale);
    assert!(!state.resolved_models_for(id).is_empty());
    assert!(state.offers[id].efforts.contains_key(model));
    snapshot.instances[0].config.sensitive_env.push("EXAMPLE".into());
    assert!(state.apply_snapshot(snapshot).selected_offer_stale);
    assert!(state.resolved_models_for(id).is_empty());
    state.apply_efforts_result(&query, model, backend.efforts(id, model));
    assert!(!state.offers[id].efforts.contains_key(model));
    state.preload_selected_models(&backend);
    assert!(!state.resolved_models_for(id).is_empty());
    assert!(state.toggle_free_hosted_models(id, true, &backend));
    assert!(state.resolved_models_for(id).is_empty());
    state.preload_selected_models(&backend);
    state.draft.as_mut().unwrap().program = "opencode-work".into();
    assert!(state.save_draft(&backend));
    assert!(state.resolved_models_for(id).is_empty());
}

#[test]
fn a_removed_instance_cannot_regain_offers_from_an_old_broadcast_or_reply() {
    let backend = FakeBackend::with_defaults();
    let mut state = LeverSettingsState::new(PageId::Harnesses);
    state.load_initial(&backend);
    let id = "opencode";
    let query = state.begin_model_refresh(id, true).unwrap();
    let original = state.snapshot().clone();
    let mut without = original.clone();
    without.instances.retain(|i| i.config.id != id);
    state.apply_snapshot(without);
    state.apply_offer(backend.models(id, false, true).unwrap());
    state.apply_snapshot(original);
    assert!(state.resolved_models_for(id).is_empty());
    let current = state.begin_model_refresh(id, true).unwrap();
    assert!(!state.apply_models_result(&query, backend.models(id, true, true), true));
    assert!(!state.apply_models_result(&query, Err(BackendError::Transport("Old failure".into())), true));
    assert!(state.notice.is_none() && state.refusal_error.is_none());
    assert!(state.offers[id].refreshing);
    assert!(state.resolved_models_for(id).is_empty());
    assert!(state.apply_models_result(&current, backend.models(id, true, true), true));
    assert!(!state.offers[id].refreshing);
    assert!(!state.resolved_models_for(id).is_empty());
}

#[test]
fn external_model_config_changes_and_filtered_broadcasts_sync_live() {
    let backend = FakeBackend::with_defaults();
    let mut state = LeverSettingsState::new(PageId::Harnesses);
    state.load_initial(&backend);
    assert!(state.toggle_model_starred("opencode", "openai/gpt-5", &backend));
    assert!(state.toggle_model_hidden("opencode", "anthropic/claude-sonnet", &backend));
    assert!(state.add_custom_model("opencode", "local/qwen", "Local Qwen", &backend));

    let mut filtered = backend.models("opencode", false, false).unwrap();
    filtered.models.retain(|m| m.id != "anthropic/claude-sonnet");
    state.apply_offer(filtered);
    let rows = state.resolved_models_for("opencode");
    assert!(
        rows.iter().any(|r| r.id == "anthropic/claude-sonnet" && r.hidden),
        "hidden Model must remain visible in Lever Settings after broadcast: {rows:?}"
    );

    let mut snap = backend.instances().unwrap();
    let oc = snap.instances.iter_mut().find(|i| i.config.id == "opencode").unwrap();
    oc.config.models.starred.clear();
    oc.config.models.added.clear();
    oc.config.models.order = vec!["anthropic/claude-sonnet".into(), "openai/gpt-5".into()];
    state.apply_snapshot(snap);

    let updated = state.resolved_models_for("opencode");
    assert_eq!(updated[0].id, "anthropic/claude-sonnet");
    assert_eq!(updated[1].id, "openai/gpt-5");
    assert!(updated.iter().all(|r| !r.starred), "external unstar must reflect live");
    assert!(
        !updated.iter().any(|r| r.id == "local/qwen"),
        "externally removed added Model must disappear live"
    );
}

#[test]
fn with_lever_stopped_window_says_so_and_changes_nothing() {
    let backend = FakeBackend::with_defaults();
    backend.set_connected(false);
    let mut state = LeverSettingsState::new(PageId::Harnesses);
    state.load_initial(&backend);

    assert!(!state.connected);
    assert!(state.connection_error.is_some());
    assert!(!state.toggle_instance_enabled("opencode", false, &backend));
    assert!(!state.toggle_free_hosted_models("opencode", true, &backend));
    assert!(!state.check_again(&backend));
    assert!(!state.set_new_thread_mode(Some("full-access".into()), &backend));
    assert!(!state.set_drawer_popped(true, &backend));
    assert!(!state.set_drawer_fraction(Some(0.48), &backend));
    state.start_add_wizard();
    assert!(state.add_wizard.is_none());
    assert_eq!(backend.inner.lock().unwrap().writes, 0);
}

#[test]
fn every_lever_refusal_is_surfaced_without_corrupting_state() {
    let backend = FakeBackend::with_defaults();
    let mut state = LeverSettingsState::new(PageId::Harnesses);
    state.load_initial(&backend);

    for (code, msg) in [
        (
            "settings-error",
            "Fix Lever's settings file before changing settings: bad json",
        ),
        ("already-exists", "A harness instance with ID 'work' already exists."),
        ("no-instance", "There is no harness instance 'ghost'."),
        ("refused", "Built-in harness instances cannot be removed."),
        ("invalid-request", "Invalid accent colour 'blue'."),
        (
            "unsupported",
            "Harness 'Claude Code' does not have OpenCode free hosted Models.",
        ),
        ("storage-error", "Could not write settings file: disk full"),
    ] {
        backend.refuse_next(code, msg);
        assert!(!state.toggle_instance_enabled("opencode", false, &backend));
        assert_eq!(state.refusal_error.as_deref(), Some(msg));
        assert!(state.instance("opencode").unwrap().config.enabled);
    }

    state.start_add_wizard();
    {
        let w = state.add_wizard.as_mut().unwrap();
        w.select_kind(HarnessKind::Acp);
        w.next_step().unwrap();
        w.set_name("Custom ACP".into());
        w.next_step().unwrap();
        w.program = "/usr/local/bin/my-acp".into();
    }
    assert!(state.finish_add_wizard(&backend));
    assert!(!state.sign_in("custom-acp", &backend));
    assert!(state.refusal_error.as_deref().unwrap().contains("no sign-in"));

    state.start_add_wizard();
    {
        let w = state.add_wizard.as_mut().unwrap();
        w.select_kind(HarnessKind::OpenCode);
        w.next_step().unwrap();
        w.set_name("OpenCode".into());
        w.next_step().unwrap();
    }
    assert!(!state.finish_add_wizard(&backend));
    assert!(
        state
            .add_wizard
            .as_ref()
            .and_then(|w| w.error.as_deref())
            .is_some_and(|e| e.contains("already exists"))
    );
    assert!(state.refusal_error.is_none());
    state.cancel_add_wizard();

    state.select_instance("custom-acp", &backend);
    backend.refuse_next("refused", "Cannot remove while a thread is working.");
    state.request_remove_selected();
    assert!(!state.execute_confirm(&backend));
    assert_eq!(
        state.refusal_error.as_deref(),
        Some("Cannot remove while a thread is working.")
    );
    assert!(state.instance("custom-acp").is_some());

    state.select_instance("opencode", &backend);
    backend.refuse_next("settings-error", "Fix Lever's settings file first.");
    state.request_reset_selected();
    assert!(!state.execute_confirm(&backend));
    assert_eq!(state.refusal_error.as_deref(), Some("Fix Lever's settings file first."));

    backend.refuse_next("invalid-request", "New threads cannot start in plan mode.");
    assert!(!state.set_new_thread_mode(Some("plan".into()), &backend));
    assert_eq!(
        state.refusal_error.as_deref(),
        Some("New threads cannot start in plan mode.")
    );

    backend.refuse_next("unsupported", "Not an OpenCode instance.");
    assert!(!state.toggle_free_hosted_models("custom-acp", true, &backend));
    assert_eq!(state.refusal_error.as_deref(), Some("Not an OpenCode instance."));

    backend.refuse_next("locked", "Desktop is locked.");
    assert!(!state.refresh_models_for("opencode", &backend));
    assert_eq!(state.refusal_error.as_deref(), Some("Desktop is locked."));

    backend.refuse_next("transport", "Launcher socket unavailable.");
    assert!(!state.sign_in("opencode", &backend));
    assert_eq!(state.refusal_error.as_deref(), Some("Launcher socket unavailable."));

    backend.refuse_next("storage-error", "Could not save drawer settings: read-only fs");
    assert!(!state.set_drawer_popped(true, &backend));
    assert_eq!(
        state.refusal_error.as_deref(),
        Some("Could not save drawer settings: read-only fs")
    );
}

#[test]
fn shell_args_roundtrip_preserves_spaces_quotes_and_empty_args() {
    let original = vec![
        "acp".to_string(),
        "--config".to_string(),
        "/path with spaces/cfg.json".to_string(),
        "a\"b\\c".to_string(),
        String::new(),
    ];
    let formatted = format_shell_args(&original);
    assert_eq!(parse_shell_args(&formatted), original);
    assert_eq!(
        parse_shell_args("acp '--dir' '/my path'"),
        vec!["acp", "--dir", "/my path"]
    );
}

#[test]
fn save_draft_merges_only_edited_fields_and_toggles_preserve_unsaved_edits() {
    let backend = FakeBackend::with_defaults();
    let mut state = LeverSettingsState::new(PageId::Harnesses);
    state.load_initial(&backend);

    state.draft.as_mut().unwrap().name = "My OpenCode".into();
    assert!(state.draft_is_dirty());

    assert!(!state.handle_escape());
    assert_eq!(state.confirm, Some(PendingConfirm::DiscardUnsavedClose));
    assert!(!state.handle_escape());
    assert!(state.confirm.is_none());
    assert!(state.draft_is_dirty());

    assert!(state.toggle_instance_enabled("opencode", false, &backend));
    assert_eq!(state.draft.as_ref().unwrap().name, "My OpenCode");
    assert!(state.toggle_model_starred("opencode", "openai/gpt-5", &backend));
    assert_eq!(state.draft.as_ref().unwrap().name, "My OpenCode");

    assert!(state.set_draft_accent_and_save("#5EC287", &backend));
    assert_eq!(state.instance("opencode").unwrap().config.accent, "#5EC287");
    assert_eq!(state.instance("opencode").unwrap().config.name, "OpenCode");
    assert_eq!(state.draft.as_ref().unwrap().name, "My OpenCode");

    assert!(state.add_env_var("FOO", "bar".into(), &backend));
    assert_eq!(
        state
            .instance("opencode")
            .unwrap()
            .config
            .env
            .get("FOO")
            .map(String::as_str),
        Some("bar")
    );
    assert_eq!(state.instance("opencode").unwrap().config.name, "OpenCode");
    assert_eq!(state.draft.as_ref().unwrap().name, "My OpenCode");

    let mut external = backend.instances().unwrap();
    external.instances[0].config.program = "/opt/opencode/bin/opencode".into();
    state.apply_snapshot(external);

    assert!(state.save_draft(&backend));
    let saved = &state.instance("opencode").unwrap().config;
    assert_eq!(saved.name, "My OpenCode");
    assert_eq!(saved.program, "/opt/opencode/bin/opencode");
    assert!(!state.draft_is_dirty());
}

#[test]
fn reordering_added_models_while_off_keeps_the_positions_of_discovered_models() {
    let backend = FakeBackend::with_defaults();
    let mut state = LeverSettingsState::new(PageId::Harnesses);
    let id = "opencode";
    let saved = ["openai/gpt-5", "local/one", "anthropic/claude-sonnet", "local/two"];
    backend.inner.lock().unwrap().snapshot.instances[0].config.models.order = saved.map(String::from).into();
    state.load_initial(&backend);
    assert!(state.add_custom_model(id, "local/one", "One", &backend));
    assert!(state.add_custom_model(id, "local/two", "Two", &backend));
    let listed = |state: &LeverSettingsState| {
        state
            .resolved_models_for(id)
            .into_iter()
            .map(|r| r.id)
            .collect::<Vec<_>>()
    };
    assert_eq!(listed(&state), saved);
    assert!(state.toggle_instance_enabled(id, false, &backend));
    assert_eq!(listed(&state), ["local/one", "local/two"]);
    assert!(state.move_model(id, "local/two", -1, &backend));
    assert_eq!(listed(&state), ["local/two", "local/one"]);
    assert!(state.toggle_instance_enabled(id, true, &backend));
    state.preload_selected_models(&backend);
    let expected = ["openai/gpt-5", "local/two", "anthropic/claude-sonnet", "local/one"];
    assert_eq!(listed(&state), expected);
    assert_eq!(backend.instances().unwrap().instances[0].config.models.order, expected);
}

#[test]
fn a_local_launch_change_rejects_queued_model_events_until_the_watch_catches_up() {
    let backend = FakeBackend::with_defaults();
    let id = "example-acp";
    let mut instance = missing_builtin(HarnessKind::ClaudeCode, id);
    instance.builtin = false;
    instance.installed = true;
    instance.config.kind = HarnessKind::Acp;
    instance.config.enabled = true;
    instance.config.program = "example-acp".into();
    look(&mut instance);
    backend.inner.lock().unwrap().snapshot.instances.push(instance);
    let mut state = LeverSettingsState::new(PageId::Harnesses);
    state.load_initial(&backend);
    assert!(state.select_instance_local(id));
    let previous = Offer {
        instance: Some(id.into()),
        supported: false,
        ..Offer::default()
    };
    state.apply_offer(previous.clone());
    assert!(state.chooses_own_model(id));
    state.draft.as_mut().unwrap().program = "other-acp".into();
    assert!(state.save_draft(&backend));
    state.apply_offer(previous.clone());
    assert!(state.model_offer(id).is_none());
    let seq = state.begin_check_again().unwrap();
    state.apply_check_result(seq, backend.instances(), false).unwrap();
    state.apply_offer(previous);
    assert!(state.model_offer(id).is_none());
    assert!(state.apply_snapshot(backend.instances().unwrap()).selected_offer_stale);
    state.preload_selected_models(&backend);
    assert!(state.model_offer(id).unwrap().supported);
    let mut current = backend.models(id, false, true).unwrap();
    current.default_model = Some("provider/new".into());
    state.apply_offer(current.clone());
    assert_eq!(state.model_offer(id), Some(&current));
}

#[test]
fn move_model_ignores_stale_hidden_ids_and_threads_preload_keeps_hidden_models() {
    let backend = FakeBackend::with_defaults();
    let mut state = LeverSettingsState::new(PageId::Harnesses);
    state.load_initial(&backend);

    let mut snap = backend.instances().unwrap();
    snap.instances[0].config.models.hidden.push("stale/gone".into());
    snap.instances[0].config.models.hidden.push("openai/gpt-5".into());
    state.apply_snapshot(snap);

    state.set_page(PageId::Threads, &backend);
    let rows = state.resolved_models_for("opencode");
    assert!(rows.iter().any(|r| r.id == "openai/gpt-5" && r.hidden));
    assert!(!rows.iter().any(|r| r.id == "stale/gone"));

    let second_id = rows[1].id.clone();
    assert!(state.move_model("opencode", &second_id, -1, &backend));
    assert_eq!(state.resolved_models_for("opencode")[0].id, second_id);
}

#[test]
fn a_settings_file_error_clears_the_confirmation_for_a_harness_switch() {
    let backend = FakeBackend::with_defaults();
    let mut state = LeverSettingsState::new(PageId::Harnesses);
    state.load_initial(&backend);
    assert!(state.toggle_instance_enabled("opencode", false, &backend));
    assert!(state.harness_notice().is_some());
    let mut broken = backend.instances().unwrap();
    broken.settings_error = Some("Invalid settings".into());
    state.apply_snapshot(broken);
    assert!(state.harness_notice().is_none());
    assert!(!state.instance("opencode").unwrap().config.enabled);
}

#[test]
fn a_settings_file_error_leaves_the_drawers_separate_save_confirmation_alone() {
    let backend = FakeBackend::with_defaults();
    let mut state = LeverSettingsState::new(PageId::General);
    state.load_initial(&backend);
    assert!(state.set_drawer_popped(true, &backend));
    let saved = state.notice.as_deref().unwrap().to_owned();
    let mut broken = backend.instances().unwrap();
    broken.settings_error = Some("Invalid settings".into());
    state.apply_snapshot(broken);
    assert_eq!(state.notice.as_deref(), Some(saved.as_str()));
}

#[test]
fn external_snapshot_updates_window_live_without_restart() {
    let backend = FakeBackend::with_defaults();
    let mut state = LeverSettingsState::new(PageId::Harnesses);
    state.load_initial(&backend);

    let mut external = backend.instances().unwrap();
    external.instances[0].config.name = "Edited On Disk".into();
    external.settings_error = Some("invalid JSON at line 4".into());
    state.apply_snapshot(external);

    assert_eq!(state.instance("opencode").unwrap().config.name, "Edited On Disk");
    assert_eq!(state.draft.as_ref().unwrap().name, "Edited On Disk");
    assert_eq!(
        state.snapshot().settings_error.as_deref(),
        Some("invalid JSON at line 4")
    );
}

#[test]
fn page_arg_parses_plain_and_uri_forms() {
    assert_eq!(PageId::from_arg("harnesses"), Some(PageId::Harnesses));
    assert_eq!(
        PageId::from_arg("crowbar-lever-settings://harnesses"),
        Some(PageId::Harnesses)
    );
    assert_eq!(
        PageId::from_arg("crowbar-lever-settings://threads/"),
        Some(PageId::Threads)
    );
    assert_eq!(PageId::from_arg("general"), Some(PageId::General));
    assert_eq!(PageId::from_arg("unknown"), None);
}

#[test]
fn unsaved_edits_guard_window_close_harness_switch_and_add_wizard() {
    let backend = FakeBackend::with_defaults();
    let mut state = LeverSettingsState::new(PageId::Harnesses);
    state.load_initial(&backend);

    state.draft.as_mut().unwrap().name = "Unsaved OpenCode".into();
    assert!(state.draft_is_dirty());

    assert!(!state.request_close());
    assert_eq!(state.confirm, Some(PendingConfirm::DiscardUnsavedClose));
    state.cancel_confirm();

    assert!(!state.select_instance_local("opencode"));
    assert!(state.confirm.is_none());
    assert_eq!(state.draft.as_ref().unwrap().name, "Unsaved OpenCode");

    assert!(!state.select_instance_local("claude-code"));
    assert_eq!(
        state.confirm,
        Some(PendingConfirm::DiscardUnsavedSwitch {
            target_id: "claude-code".into(),
            target_name: "Claude Code".into(),
        })
    );
    assert_eq!(state.selected_id.as_deref(), Some("opencode"));
    assert_eq!(state.draft.as_ref().unwrap().name, "Unsaved OpenCode");

    state.cancel_confirm();
    assert_eq!(state.draft.as_ref().unwrap().name, "Unsaved OpenCode");
    assert!(!state.select_instance_local("claude-code"));
    assert!(state.execute_confirm(&backend));
    assert_eq!(state.selected_id.as_deref(), Some("claude-code"));
    assert!(!state.draft_is_dirty());

    state.draft.as_mut().unwrap().name = "Unsaved Claude".into();
    assert!(!state.request_start_add_wizard());
    assert_eq!(state.confirm, Some(PendingConfirm::DiscardUnsavedAdd));
    assert!(state.add_wizard.is_none());
    assert!(state.execute_confirm(&backend));
    assert!(state.add_wizard.is_some());
    assert!(!state.draft_is_dirty());
}

#[test]
fn a_manual_check_keeps_the_discard_notice_in_either_reply_order() {
    for watch_first in [false, true] {
        let backend = FakeBackend::with_defaults();
        let mut state = LeverSettingsState::new(PageId::Harnesses);
        state.load_initial(&backend);
        state.draft.as_mut().unwrap().name = "Unsaved".into();
        let seq = state.begin_check_again().unwrap();
        let mut snapshot = backend.instances().unwrap();
        snapshot.instances.remove(0);
        if watch_first {
            state.apply_snapshot(snapshot.clone());
        }
        let result = state.apply_check_result(seq, Ok(snapshot.clone()), false);
        assert_eq!(result.is_some(), !watch_first);
        if !watch_first {
            state.apply_snapshot(snapshot.clone());
        }
        assert_eq!(
            state.harness_notice(),
            Some("Harness removed. Unsaved fields were discarded."),
            "watch first: {watch_first}"
        );
        let seq = state.begin_check_again().unwrap();
        state.apply_check_result(seq, Ok(snapshot), false).unwrap();
        assert_eq!(state.harness_notice(), Some("Checked all harnesses."));
    }
}

#[test]
fn stale_or_timed_out_check_again_does_not_roll_back_or_mark_lever_offline() {
    let backend = FakeBackend::with_defaults();
    let mut state = LeverSettingsState::new(PageId::Harnesses);
    state.load_initial(&backend);

    let seq = state.begin_check_again().unwrap();
    assert!(
        state
            .apply_check_result(seq, Err(BackendError::Disconnected("timed out".into())), false)
            .is_none()
    );
    assert!(state.connected);
    assert!(!state.checking);
    assert_eq!(state.refusal_error.as_deref(), Some("timed out"));

    let seq = state.begin_check_again().unwrap();
    let stale_snap = backend.instances().unwrap();
    let mut newer_snap = stale_snap.clone();
    newer_snap.instances[0].config.name = "Newer From Watch".into();
    let diff = state.apply_snapshot(newer_snap);
    assert!(diff.draft_changed);
    assert!(state.apply_check_result(seq, Ok(stale_snap), true).is_none());
    assert_eq!(state.instance("opencode").unwrap().config.name, "Newer From Watch");
    assert!(state.notice.is_none());

    let seq = state.begin_check_again().unwrap();
    state.apply_disconnected("Lever stopped".into());
    assert!(!state.connected);
    let snap = backend.instances().unwrap();
    assert!(state.apply_check_result(seq, Ok(snap), false).is_none());
    assert!(!state.connected);
}

#[test]
fn model_refresh_timeout_keeps_connected_and_launch_edits_mark_offer_stale() {
    let backend = FakeBackend::with_defaults();
    let mut state = LeverSettingsState::new(PageId::Harnesses);
    state.load_initial(&backend);

    let query = state.begin_model_refresh("opencode", true).unwrap();
    assert!(!state.apply_models_result(&query, Err(BackendError::Disconnected("timed out".into())), true));
    assert!(state.connected);
    assert_eq!(state.refusal_error.as_deref(), Some("timed out"));

    let mut edited = backend.instances().unwrap();
    edited.instances[0].config.args = vec!["acp".into(), "--profile".into(), "work".into()];
    let diff = state.apply_snapshot(edited);
    assert!(diff.selected_offer_stale);

    state.request_reset_selected();
    assert!(state.execute_confirm(&backend));
    assert!(state.model_offer("opencode").is_none());
}

#[test]
fn sensitive_env_vars_show_set_not_set_and_locked_and_never_echo_values() {
    let backend = FakeBackend::with_defaults();
    let mut state = LeverSettingsState::new(PageId::Harnesses);
    state.load_initial(&backend);

    let secret = "sk-never-shown-in-ui-999111";
    assert!(state.set_sensitive_env("OPENAI_API_KEY", SecretValue::new(secret), &backend));
    assert!(
        state.notice.as_deref().is_some_and(|n| !n.contains(secret)),
        "notice must never echo the secret value"
    );
    let oc = state.instance("opencode").unwrap();
    assert_eq!(sensitive_var_state(oc, "OPENAI_API_KEY"), SensitiveVarState::Set);
    assert_eq!(sensitive_var_state(oc, "UNSET_VAR"), SensitiveVarState::NotSet);

    backend.inner.lock().unwrap().keyring_locked = true;
    let mut locked_snap = backend.instances().unwrap();
    locked_snap.instances[0].keyring_locked = true;
    locked_snap.instances[0].state = InstanceState::Locked;
    locked_snap.instances[0].sensitive_env_set.clear();
    state.apply_snapshot(locked_snap);
    assert_eq!(
        sensitive_var_state(state.instance("opencode").unwrap(), "OPENAI_API_KEY"),
        SensitiveVarState::Locked
    );
    assert_eq!(state.selected_models_fetch_target(), None);
    state.instances.titles.instance = Some("opencode".into());
    assert_eq!(state.titles_fetch_target(), None);
    state.instances.titles.instance = None;
    assert!(!state.set_sensitive_env("OPENAI_API_KEY", SecretValue::new("new"), &backend));
    assert!(
        state
            .refusal_error
            .as_deref()
            .is_some_and(|e| e.contains("locked") || e.contains("Locked"))
    );
    assert!(!state.remove_sensitive_env("OPENAI_API_KEY", &backend));

    backend.inner.lock().unwrap().keyring_locked = false;
    assert!(state.remove_sensitive_env("OPENAI_API_KEY", &backend));
    assert!(state.instance("opencode").unwrap().config.sensitive_env.is_empty());
    assert!(
        !backend
            .inner
            .lock()
            .unwrap()
            .secrets
            .contains_key(&("opencode".into(), "OPENAI_API_KEY".into()))
    );

    assert!(state.request_start_add_wizard());
    let w = state.add_wizard.as_mut().unwrap();
    w.select_kind(HarnessKind::Acp);
    w.set_name("Secret Tool".into());
    w.next_step().unwrap();
    w.next_step().unwrap();
    w.program = "/usr/bin/env".into();
    w.sensitive_env.push(("API_KEY".into(), SecretValue::new(secret)));
    assert!(state.finish_add_wizard(&backend));
    assert!(state.add_wizard.is_none());
    let created = state.instance("secret-tool").unwrap();
    assert_eq!(sensitive_var_state(created, "API_KEY"), SensitiveVarState::Set);
    assert_eq!(
        backend
            .inner
            .lock()
            .unwrap()
            .secrets
            .get(&("secret-tool".into(), "API_KEY".into()))
            .map(String::as_str),
        Some(secret)
    );
}

#[test]
fn models_queries_preserve_hidden_models() {
    let backend = FakeBackend::with_defaults();
    let mut state = LeverSettingsState::new(PageId::Harnesses);
    state.load_initial(&backend);
    assert!(state.toggle_model_hidden("opencode", "openai/gpt-5", &backend));

    let filtered = backend.models("opencode", false, false).unwrap();
    assert!(
        !filtered.models.iter().any(|m| m.id == "openai/gpt-5"),
        "FakeBackend must omit hidden models when include_hidden=false"
    );

    assert!(state.set_new_thread_instance(Some("opencode".into()), &backend));
    assert!(state.set_titles_instance(Some("opencode".into()), &backend));

    for (name, action) in [
        (
            "preload_selected_models",
            LeverSettingsState::preload_selected_models as fn(&mut LeverSettingsState, &dyn LeverBackend),
        ),
        ("preload_threads_data", LeverSettingsState::preload_threads_data),
        ("preload_title_models", LeverSettingsState::preload_title_models),
    ] {
        state.offers.get_mut("opencode").unwrap().models = None;
        action(&mut state, &backend);
        assert!(
            state
                .resolved_models_for("opencode")
                .iter()
                .any(|r| r.id == "openai/gpt-5" && r.hidden),
            "{name} must pass include_hidden=true so hidden models remain unhideable"
        );
    }

    state.offers.get_mut("opencode").unwrap().models = None;
    assert!(state.refresh_models_for("opencode", &backend));
    assert!(
        state
            .resolved_models_for("opencode")
            .iter()
            .any(|r| r.id == "openai/gpt-5" && r.hidden),
        "refresh_models_for must pass include_hidden=true"
    );

    let src_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut checked_calls = 0usize;
    for rel in ["state/models.rs", "view/tasks.rs"] {
        let full = std::fs::read_to_string(src_dir.join(rel)).unwrap();
        let prod = full.split("\n#[cfg(test)]\nmod tests").next().unwrap();
        let mut rest = prod;
        while let Some(pos) = rest.find(".models(") {
            let args_start = pos + ".models(".len();
            let mut depth = 1usize;
            let mut end = None;
            for (i, ch) in rest[args_start..].char_indices() {
                match ch {
                    '(' => depth += 1,
                    ')' => {
                        depth -= 1;
                        if depth == 0 {
                            end = Some(i);
                            break;
                        }
                    }
                    _ => {}
                }
            }
            let end = end.expect("balanced parentheses in .models(...) call");
            let args: Vec<&str> = rest[args_start..args_start + end].split(',').collect();
            assert_eq!(args.len(), 3, "unexpected .models() arity in {rel}: {args:?}");
            assert_eq!(
                args[2].trim(),
                "true",
                "every production backend.models(...) call in {rel} must pass include_hidden=true"
            );
            checked_calls += 1;
            rest = &rest[args_start + end + 1..];
        }
    }
    assert!(
        checked_calls >= 8,
        "expected at least 8 production .models() calls, found {checked_calls}"
    );
}

#[test]
fn add_wizard_defaults_and_accent_match_each_harness_kind() {
    let mut wizard = AddHarnessWizard::new();
    assert_eq!(wizard.kind, HarnessKind::OpenCode);
    assert_eq!(wizard.accent, "#49D7E8");
    assert_eq!(wizard.program, "/usr/local/bin/opencode");
    assert_eq!(wizard.args, vec!["acp".to_string()]);
    assert_eq!(wizard.config_dir, "");

    wizard.set_name("Work OpenCode".into());
    assert_eq!(wizard.id, "work-opencode");
    assert_eq!(wizard.config_dir, "~/.config/crowbaros/harnesses/work-opencode");
    assert_eq!(config_folder_hint(wizard.kind), "Blank uses the default folder.");

    wizard.select_kind(HarnessKind::ClaudeCode);
    assert_eq!(wizard.accent, "#D97757");
    assert_eq!(wizard.program, "~/.local/bin/claude");
    assert!(wizard.args.is_empty());
    assert_eq!(wizard.config_dir, "~/.config/crowbaros/harnesses/work-opencode");

    wizard.select_kind(HarnessKind::Acp);
    assert_eq!(wizard.accent, "#6D8191");
    assert_eq!(wizard.program, "");
    assert!(wizard.args.is_empty());
    assert_eq!(wizard.config_dir, "");

    wizard.select_kind(HarnessKind::OpenCode);
    assert_eq!(wizard.accent, "#49D7E8");
    assert_eq!(wizard.program, "/usr/local/bin/opencode");
    assert_eq!(wizard.args, vec!["acp".to_string()]);
    assert_eq!(wizard.config_dir, "~/.config/crowbaros/harnesses/work-opencode");

    assert_eq!(default_accent_for(HarnessKind::OpenCode), "#49D7E8");
    assert_eq!(default_accent_for(HarnessKind::ClaudeCode), "#D97757");
    assert_eq!(default_accent_for(HarnessKind::Acp), "#6D8191");
}

fn book(id: &str) -> crowbar_protocol::lever::ProjectSummary {
    crowbar_protocol::lever::ProjectSummary {
        archive: None,
        id: id.into(),
        name: "Book".into(),
        primary: format!("/work/{id}/Book"),
        folders: Vec::new(),
        folder_identities: Default::default(),
        start: Default::default(),
        pinned: false,
        icon: Default::default(),
    }
}

#[test]
fn a_project_link_never_falls_through_to_a_namesake_or_a_late_folder_reply() {
    use projects::{Field, Projects};
    let backend = FakeBackend::with_defaults();
    let snapshot = backend.instances().unwrap();
    let mut page = Projects::new(Some("second".into()));
    page.replace(Ok(vec![book("first")]));
    assert!(page.current().is_none());
    assert!(page.inspect(&snapshot, false).is_none());
    page.replace(Ok(vec![book("first"), book("second")]));
    assert_eq!(page.current().unwrap().primary, "/work/second/Book");
    let old = page.inspect(&snapshot, false).unwrap();
    page.select("first".into());
    let current = page.inspect(&snapshot, false).unwrap();
    let result = old.run(&backend);
    page.inspected(old, result);
    assert!(page.choices.is_none() && page.checking);
    let result = current.run(&backend);
    page.inspected(current, result);
    assert!(page.choices.is_some() && !page.checking);
    let save = page.edit(&snapshot, Field::Model, Some("openai/gpt-5".into())).unwrap();
    let mut newer = book("first");
    newer.start.model = Some("changed".into());
    page.replace(Ok(vec![newer, book("second")]));
    page.saved(save, Ok(()));
    assert!(page.choices.is_none());
    assert_eq!(page.current().unwrap().start.model.as_deref(), Some("changed"));
    let check = page.inspect(&snapshot, false).unwrap();
    let result = check.run(&backend);
    page.inspected(check, result);
    assert!(
        page.problem(&snapshot)
            .unwrap()
            .contains("Model changed is unavailable")
    );
    page.replace(Ok(vec![book("second")]));
    assert!(page.current().is_none());
}

#[test]
fn a_saved_switch_is_said_to_stay_off_only_once_the_model_is_known_to_lack_it() {
    use crowbar_protocol::lever::{ModelInfo, Offer};
    let said = |offer: Option<&Offer>| {
        let shown = models::switches_to_show(offer, Some("writer"), &[("deep".to_owned(), true)].into());
        assert_eq!(shown.len(), 1);
        shown[0].description.clone()
    };
    let mut offer = Offer {
        supported: true,
        ..Default::default()
    };
    for unread in [None, Some(&offer)] {
        assert!(said(unread).contains("has not read"), "{}", said(unread));
    }
    offer.models.push(ModelInfo {
        id: "writer".into(),
        ..Default::default()
    });
    assert!(said(Some(&offer)).contains("has not read"));
    offer.models[0].switches = Some(Vec::new());
    assert!(said(Some(&offer)).contains("stays off"));
}

#[test]
fn a_projects_switches_go_before_lever_settings_and_leave_with_their_model() {
    use crowbar_protocol::lever::{StartSource, SwitchInfo};
    use projects::{Field, Projects};
    let backend = FakeBackend::with_defaults();
    let mut snapshot = backend.instances().unwrap();
    let mut page = Projects::default();
    page.replace(Ok(vec![book("draft")]));
    let query = page.inspect(&snapshot, false).unwrap();
    let mut choices = query.run(&backend).unwrap();
    for model in &mut choices.offer.models {
        let offered = ["fast", "deep"].map(|id| SwitchInfo {
            id: id.into(),
            ..Default::default()
        });
        model.switches = Some(offered.into());
    }
    snapshot.new_thread.switches = [("deep".to_owned(), false), ("fast".to_owned(), true)].into();
    let unread = page.switches(&snapshot);
    assert_eq!(unread.len(), 1);
    assert_eq!(
        (unread[0].0.id.as_str(), unread[0].1, unread[0].2),
        ("fast", true, StartSource::Settings)
    );
    page.inspected(query, Ok(choices));
    let shown = |page: &Projects| {
        page.switches(&snapshot)
            .into_iter()
            .map(|(_, on, source)| (on, source))
            .collect::<Vec<_>>()
    };
    let inherited = [(true, StartSource::Settings), (false, StartSource::Settings)];
    assert_eq!(shown(&page), inherited);
    for (value, expected) in [
        (Some(false), (false, StartSource::Project)),
        (Some(true), (true, StartSource::Project)),
        (None, inherited[0]),
        (Some(false), (false, StartSource::Project)),
    ] {
        let save = page.set_switch(&snapshot, "fast".into(), value).unwrap();
        page.saved(save, Ok(()));
        assert_eq!(shown(&page), [expected, inherited[1]]);
    }
    assert!(page.current().unwrap().start.instance.is_some());
    let save = page.edit(&snapshot, Field::Effort, Some("high".into())).unwrap();
    page.saved(save, Ok(()));
    assert_eq!(
        page.current().unwrap().start.switches,
        [("fast".to_owned(), false)].into()
    );
    let save = page.edit(&snapshot, Field::Model, Some("openai/gpt-5".into())).unwrap();
    page.saved(save, Ok(()));
    assert!(page.current().unwrap().start.switches.is_empty());
}

#[test]
fn a_hidden_global_model_gives_way_to_the_folder_default_but_a_saved_project_model_does_not() {
    use crowbar_protocol::lever::StartSource;
    use projects::{Field, Projects, resolved};
    let backend = FakeBackend::with_defaults();
    let hidden = "anthropic/claude-sonnet";
    {
        let mut inner = backend.inner.lock().unwrap();
        inner.snapshot.instances[0].config.models.hidden.push(hidden.into());
        inner.snapshot.new_thread.model = Some(hidden.into());
    }
    let snapshot = backend.instances().unwrap();
    for explicit in [false, true] {
        let mut page = Projects::default();
        let mut row = book("draft");
        row.start.model = explicit.then(|| hidden.to_owned());
        page.replace(Ok(vec![row]));
        let query = page.inspect(&snapshot, false).unwrap();
        let result = query.run(&backend);
        page.inspected(query, result);
        let choice = resolved(Field::Model, page.current().unwrap(), &snapshot, page.choices.as_ref());
        if explicit {
            assert_eq!(choice, Some((hidden, StartSource::Project)));
            assert!(page.problem(&snapshot).is_none());
        } else {
            assert_eq!(choice, Some(("openai/gpt-5", StartSource::Harness)));
            assert_eq!(page.choices.as_ref().unwrap().efforts.as_ref().unwrap().len(), 2);
        }
    }
}

#[test]
fn saving_a_project_choice_keeps_its_harness_when_the_last_pick_changes() {
    use projects::{Field, Projects, resolved};
    let backend = FakeBackend::with_defaults();
    for (field, choice) in [
        (Field::Model, "openai/gpt-5"),
        (Field::Effort, "high"),
        (Field::Mode, "ask-first"),
    ] {
        let mut snapshot = backend.instances().unwrap();
        let mut other = snapshot.instances[0].clone();
        other.config.id = "other".into();
        snapshot.instances.push(other);
        let mut page = Projects::default();
        page.replace(Ok(vec![book("draft")]));
        let save = page.edit(&snapshot, field, Some(choice.into())).unwrap();
        page.saved(save, Ok(()));
        snapshot.last_pick.instance = Some("other".into());
        assert_eq!(snapshot.default_instance(), Some("other"));
        let row = page.current().unwrap();
        assert_eq!(row.start.instance.as_deref(), Some("opencode"));
        assert_eq!(resolved(field, row, &snapshot, None).unwrap().0, choice);
    }
}

#[test]
fn changing_a_project_harness_with_dependent_choices_requires_an_explicit_reset() {
    use projects::{Field, Projects};
    let backend = FakeBackend::with_defaults();
    let snapshot = backend.instances().unwrap();
    let mut row = book("draft");
    row.start.instance = Some("other".into());
    row.start.mode = Some("ask-first".into());
    let mut page = Projects::default();
    page.replace(Ok(vec![row.clone()]));
    for target in [Some("opencode".into()), None] {
        assert!(page.edit(&snapshot, Field::Harness, target.clone()).is_none());
        assert!(
            page.problem(&snapshot)
                .is_some_and(|e| e.contains("Reset") && e.contains("Mode"))
        );
        assert_eq!(page.current(), Some(&row));
        let reset = page.edit(&snapshot, Field::Mode, None).unwrap();
        page.saved(reset, Ok(()));
        let change = page.edit(&snapshot, Field::Harness, target.clone()).unwrap();
        page.saved(change, Ok(()));
        assert_eq!(page.current().unwrap().start.instance, target);
        assert!(page.current().unwrap().start.mode.is_none());
        page.replace(Ok(vec![row.clone()]));
    }
}

#[test]
fn a_project_reset_affects_one_choice_and_restores_its_source_only_after_confirmation() {
    use crowbar_protocol::lever::StartSource;
    use projects::{Field, Projects, resolved};
    let backend = FakeBackend::with_defaults();
    let mut snapshot = backend.instances().unwrap();
    snapshot.last_pick.instance = Some("opencode".into());
    snapshot.last_pick.model = Some("openai/gpt-5".into());
    snapshot.last_pick.effort = Some("low".into());
    let mut row = book("draft");
    row.start.effort = Some("high".into());
    row.start.mode = Some("ask-first".into());
    let mut page = Projects::default();
    page.replace(Ok(vec![row.clone()]));
    let source =
        |page: &Projects| resolved(Field::Effort, page.current().unwrap(), &snapshot, None).map(|(_, source)| source);
    assert_eq!(source(&page), Some(StartSource::Project));
    backend.refuse_next("project-error", "Folder changed. Try again.");
    let save = page.edit(&snapshot, Field::Effort, None).unwrap();
    let result = save.run(&backend);
    page.saved(save, result);
    assert_eq!(page.current(), Some(&row));
    assert_eq!(page.problem(&snapshot).as_deref(), Some("Folder changed. Try again."));
    let save = page.edit(&snapshot, Field::Effort, None).unwrap();
    let result = save.run(&backend);
    page.saved(save, result);
    assert_eq!(source(&page), Some(StartSource::LastPick));
    assert!(page.problem(&snapshot).is_none());
    assert_eq!(page.current().unwrap().start.mode.as_deref(), Some("ask-first"));
    assert_eq!(backend.inner.lock().unwrap().writes, 1);
}

#[test]
fn saving_effort_or_mode_keeps_the_checked_choices_only_for_the_same_folder_harness_and_model() {
    use projects::{Field, Projects};
    let backend = FakeBackend::with_defaults();
    let snapshot = backend.instances().unwrap();
    for changed in ["folder", "identity", "harness", "model"] {
        let mut page = Projects::default();
        let mut project = book("draft");
        project.start.model = Some("openai/gpt-5".into());
        project.folder_identities.insert(
            project.primary.clone(),
            crowbar_protocol::lever::DirectoryIdentity("41:257:1797534084000000001".into()),
        );
        page.replace(Ok(vec![project.clone()]));
        let query = page.inspect(&snapshot, false).unwrap();
        let result = query.run(&backend);
        page.inspected(query, result);
        let save = page.edit(&snapshot, Field::Effort, Some("high".into())).unwrap();
        let result = save.run(&backend);
        page.saved(save, result);
        assert!(page.choices.is_some());
        project.start.instance = Some("opencode".into());
        project.start.effort = Some("high".into());
        project.start.mode = Some("ask-first".into());
        page.replace(Ok(vec![project.clone()]));
        assert!(page.choices.is_some());
        match changed {
            "folder" => project.primary = "/another/Book".into(),
            "identity" => {
                project.folder_identities.insert(
                    project.primary.clone(),
                    crowbar_protocol::lever::DirectoryIdentity("1:2".into()),
                );
            }
            "harness" => project.start.instance = Some("other".into()),
            _ => project.start.model = Some("anthropic/claude-sonnet".into()),
        }
        page.replace(Ok(vec![project]));
        assert!(page.choices.is_none(), "{changed}");
    }
}

#[test]
fn project_limits_use_every_enclosing_folder_and_compare_access_in_the_selected_folder() {
    use crowbar_protocol::lever::ModeInfo;
    use projects::{limits, permits_mode};
    let backend = FakeBackend::with_defaults();
    let mut snapshot = backend.instances().unwrap();
    let row = book("draft");
    snapshot.project_delegation = ["/work", "/work/draft", "/work/dra", "/work/draft/Book/inside"]
        .into_iter()
        .map(|folder| ProjectDelegation {
            folder: folder.into(),
            allowed: Default::default(),
        })
        .collect();
    assert_eq!(
        limits(&snapshot, &row),
        "Delegation to opencode is blocked by /work · /work/draft. You can still start your own thread."
    );
    let mut linked = row.clone();
    linked.folders = vec!["/linked/Notes/Part".into()];
    snapshot.project_delegation.push(ProjectDelegation {
        folder: "/linked/Notes".into(),
        allowed: Default::default(),
    });
    let note = limits(&snapshot, &linked);
    assert!(
        note.contains("blocked under /work · /work/draft · /linked/Notes"),
        "{note}"
    );
    assert!(!note.contains("/work/draft/Book/inside"));
    assert!(permits_mode(&snapshot, &snapshot.instances[0], None, "full-access"));
    snapshot.new_thread.mode = Some("ask-first".into());
    assert!(!permits_mode(&snapshot, &snapshot.instances[0], None, "full-access"));
    snapshot.instances[0].config.kind = HarnessKind::Codex;
    snapshot.new_thread.instance = Some("opencode".into());
    snapshot.new_thread.mode = Some("unrestricted".into());
    let offer = Offer {
        modes: ["workspace-write", "unrestricted", "read-only"]
            .into_iter()
            .map(|id| ModeInfo {
                id: id.into(),
                name: id.into(),
            })
            .collect(),
        ..Default::default()
    };
    assert!(permits_mode(
        &snapshot,
        &snapshot.instances[0],
        Some(&offer),
        "read-only"
    ));
    assert!(!permits_mode(
        &snapshot,
        &snapshot.instances[0],
        Some(&offer),
        "unrestricted"
    ));
    assert!(!permits_mode(&snapshot, &snapshot.instances[0], None, "unrestricted"));
}

#[test]
fn a_delayed_provider_reply_cannot_replace_a_live_update_or_reconnect_the_form() {
    let mut state = ProviderSettingsState::default();
    let mut current = state.status.clone();
    state.apply_status(current.clone());
    state.begin_change();
    let stale = current.clone();
    current.settings_error = Some("Another edit changed the settings.".into());
    state.apply_status(current.clone());
    state.finish_change(Some(stale.clone()));
    assert_eq!(state.status, current);
    assert_eq!(state.error, current.settings_error);
    assert!(!state.saving);

    state.apply_status(stale.clone());
    state.begin_change();
    state.connected = false;
    state.error = Some("Connection lost.".into());
    state.finish_change(Some(stale.clone()));
    assert!(!state.connected);
    assert_eq!(state.error.as_deref(), Some("Connection lost."));
    assert!(!state.saving);

    state.apply_status(stale);
    state.begin_change();
    state.finish_change(Some(current.clone()));
    assert_eq!(state.status, current);
    assert!(!state.saving);
}

#[test]
fn page_ids_have_one_to_one_parity_with_shared_settings_registry() {
    use crowbar_protocol::settings::{
        LEVER_SETTINGS_PAGES, LeverSettingsPage, LeverSettingsTarget, lever_project_uri, parse_lever_settings_arg,
        parse_lever_settings_uri,
    };

    assert_eq!(PageId::ALL.len(), LEVER_SETTINGS_PAGES.len());
    assert_eq!(PageId::ALL.len(), LeverSettingsPage::ALL.len());
    for ((page, proto), entry) in PageId::ALL
        .iter()
        .zip(&LeverSettingsPage::ALL)
        .zip(&LEVER_SETTINGS_PAGES)
    {
        assert_eq!(page.to_protocol(), *proto);
        assert_eq!(PageId::from_protocol(*proto), *page);
        assert_eq!(page.label(), entry.title);
        assert_eq!(PageId::from_arg(entry.uri), Some(*page));
        assert_eq!(PageId::from_arg(entry.slug), Some(*page));
        let expected = LeverSettingsTarget {
            page: *proto,
            project_id: None,
        };
        assert_eq!(parse_lever_settings_uri(entry.uri), Some(expected.clone()));
        assert_eq!(parse_lever_settings_arg(entry.slug), Some(expected));
    }

    let uri = lever_project_uri("p-42").unwrap();
    assert_eq!(uri, "crowbar-lever-settings://projects/p-42");
    assert_eq!(
        parse_lever_settings_uri(&uri),
        Some(LeverSettingsTarget {
            page: LeverSettingsPage::Projects,
            project_id: Some("p-42".into()),
        })
    );
}

#[test]
fn setting_every_listed_model_hidden_or_shown_keeps_other_choices() {
    let listed = ["openai/gpt-5", "anthropic/claude-sonnet"];
    for (mask, hide) in (0..1u8 << (listed.len() + 1)).flat_map(|mask| [(mask, true), (mask, false)]) {
        let backend = FakeBackend::with_defaults();
        let mut state = LeverSettingsState::new(PageId::Harnesses);
        state.load_initial(&backend);
        state.preload_selected_models(&backend);
        assert!(state.add_custom_model("opencode", "local/qwen", "Local Qwen", &backend));
        let added_hidden = mask & 1 != 0;
        let mut snap = backend.instances().unwrap();
        let models = &mut snap.instances[0].config.models;
        models.hidden = std::iter::once("stale/gone")
            .chain(added_hidden.then_some("local/qwen"))
            .chain(
                listed
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| mask & 2 << i != 0)
                    .map(|(_, id)| *id),
            )
            .map(String::from)
            .collect();
        models.starred = vec!["openai/gpt-5".into()];
        models.order = vec![
            "local/qwen".into(),
            "anthropic/claude-sonnet".into(),
            "openai/gpt-5".into(),
        ];
        let before = models.clone();
        backend.inner.lock().unwrap().snapshot = snap.clone();
        state.apply_snapshot(snap);

        let all_hidden = listed.iter().all(|id| before.hidden.iter().any(|h| h == id));
        let case = format!("mask {mask} hide {hide}");
        assert_eq!(state.all_listed_models_hidden("opencode"), Some(all_hidden), "{case}");
        assert!(state.set_listed_models_hidden("opencode", hide, &backend), "{case}");

        let after = state.instance("opencode").unwrap().config.models.clone();
        for row in state.resolved_models_for("opencode") {
            let expected = if row.added { added_hidden } else { hide };
            assert_eq!(row.hidden, expected, "{case} {}", row.id);
        }
        let mut unique = after.hidden.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), after.hidden.len(), "{case} {:?}", after.hidden);
        assert!(after.hidden.iter().any(|h| h == "stale/gone"), "{case}");
        assert_eq!(after.starred, before.starred, "{case}");
        assert_eq!(after.order, before.order, "{case}");
        assert_eq!(after.added, before.added, "{case}");
        assert_eq!(state.all_listed_models_hidden("opencode"), Some(hide), "{case}");
    }
}

#[test]
fn hidden_listed_models_survive_a_filtered_broadcast_and_new_models_arrive_shown() {
    let backend = FakeBackend::with_defaults();
    let mut state = LeverSettingsState::new(PageId::Harnesses);
    state.load_initial(&backend);
    state.preload_selected_models(&backend);
    let snap = backend.instances().unwrap();
    state.apply_snapshot(snap);
    assert!(state.set_listed_models_hidden("opencode", true, &backend));

    state.apply_offer(backend.models("opencode", false, false).unwrap());
    assert_eq!(state.all_listed_models_hidden("opencode"), Some(true));

    let mut offer = backend.models("opencode", false, false).unwrap();
    offer.models.push(ModelInfo {
        id: "openai/gpt-6".into(),
        name: "GPT 6".into(),
        ..ModelInfo::default()
    });
    state.apply_offer(offer);
    assert_eq!(state.all_listed_models_hidden("opencode"), Some(false));
    assert!(state.set_listed_models_hidden("opencode", false, &backend));
    assert!(state.resolved_models_for("opencode").iter().all(|row| !row.hidden));
}

#[test]
fn setting_listed_models_hidden_writes_nothing_without_listed_models_or_a_connection() {
    let backend = FakeBackend::with_defaults();
    let mut state = LeverSettingsState::new(PageId::Harnesses);
    state.load_initial(&backend);
    backend.inner.lock().unwrap().offers.clear();
    state.preload_selected_models(&backend);
    assert!(state.add_custom_model("opencode", "local/qwen", "Local Qwen", &backend));
    assert_eq!(state.all_listed_models_hidden("opencode"), None);
    assert!(!state.set_listed_models_hidden("opencode", true, &backend));
    assert!(state.instance("opencode").unwrap().config.models.hidden.is_empty());

    let backend = FakeBackend::with_defaults();
    let mut state = LeverSettingsState::new(PageId::Harnesses);
    state.load_initial(&backend);
    state.preload_selected_models(&backend);
    state.connected = false;
    assert!(!state.set_listed_models_hidden("opencode", true, &backend));
    assert!(
        backend.instances().unwrap().instances[0]
            .config
            .models
            .hidden
            .is_empty()
    );
}

#[test]
fn clearing_remembered_access_preserves_the_other_instance_and_all_other_defaults() {
    let backend = FakeBackend::with_defaults();
    let mut next = backend.instances().unwrap().new_thread;
    next.mode = Some("full-access".into());
    next.remembered_modes.insert("opencode".into(), "ask-first".into());
    next.remembered_modes.insert("work".into(), "plan".into());
    backend.set_new_thread(next.clone()).unwrap();
    let mut state = LeverSettingsState::new(PageId::Threads);
    state.load_initial(&backend);
    assert!(state.clear_remembered_mode("opencode", &backend));
    next.remembered_modes.remove("opencode");
    assert_eq!(state.snapshot().new_thread, next);
    assert_eq!(backend.instances().unwrap().new_thread, next);
    assert!(!state.clear_remembered_mode("opencode", &backend));
}
