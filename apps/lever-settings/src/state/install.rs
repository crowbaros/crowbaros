// SPDX-License-Identifier: MIT
use super::*;
use crowbar_actions::apps::PERSONAL_BIN;
use crowbar_actions::vendor_apps::recipe::makes_program;
use crowbar_protocol::lever::expand_tilde;

/// A harness install going on: the `vendor-apps install` action for its
/// recipe, and the latest line of its output.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct InstallRun {
    pub(crate) expected: Box<HarnessInstanceConfig>,
    pub(crate) instance_revision: String,
    pub(crate) recipe: String,
    pub(crate) revision: RecipeRevision,
    pub(crate) latest: Option<String>,
    /// Output after the last line break, kept until its line ends.
    pub(crate) partial: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct InstallFailure {
    pub(crate) instance: String,
    pub(super) recipe: String,
    pub(crate) name: String,
    pub(crate) detail: String,
}

fn install_detail(message: &str) -> String {
    if let Some((url, code)) = message.rsplit_once(" answered with HTTP status ")
        && url.starts_with("https://")
        && !url.contains(char::is_whitespace)
        && let Ok(status @ 400..=599) = code.parse::<u16>()
    {
        let summary = if status == 503 {
            "Download service unavailable (HTTP status 503). Try again later.".to_string()
        } else {
            format!("Download failed with HTTP status {status}.")
        };
        return format!("{summary}\n{url}");
    }
    message.to_owned()
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum Installation {
    #[default]
    Idle,
    Checking(Box<HarnessInstanceConfig>),
    Running(InstallRun),
    Failed(InstallFailure),
}

impl Installation {
    pub(crate) fn busy(&self) -> bool {
        matches!(self, Self::Checking(_) | Self::Running(_))
    }

    pub(crate) fn running(&self) -> Option<&InstallRun> {
        match self {
            Self::Running(run) => Some(run),
            _ => None,
        }
    }

    pub(crate) fn running_for(&self, config: &HarnessInstanceConfig) -> Option<&InstallRun> {
        self.running().filter(|run| {
            run.expected.id == config.id && run.expected.kind == config.kind && run.expected.program == config.program
        })
    }

    pub(crate) fn failure(&self) -> Option<&InstallFailure> {
        match self {
            Self::Failed(failure) => Some(failure),
            _ => None,
        }
    }

    pub(crate) fn dismiss_failure(&mut self) {
        if self.failure().is_some() {
            *self = Self::Idle;
        }
    }
}

struct InstallTarget {
    recipe: &'static str,
    command: &'static str,
    program: String,
}

fn install_target(config: &HarnessInstanceConfig) -> Option<InstallTarget> {
    let recipe = config.kind.install_recipe()?;
    let default = config.kind.default_program()?;
    let command = default.rsplit('/').next()?;
    let path = if default.contains('/') {
        default.to_string()
    } else {
        format!("~/{PERSONAL_BIN}/{default}")
    };
    let configured = config.program.trim();
    let program = if configured == default {
        path
    } else if configured.rsplit('/').next() == Some(command) && expand_tilde(configured) == expand_tilde(&path) {
        configured.to_string()
    } else {
        return None;
    };
    Some(InstallTarget {
        recipe,
        command,
        program,
    })
}

fn missing_target(inst: &HarnessInstanceStatus) -> Option<InstallTarget> {
    if inst.installed && inst.state != InstanceState::NotInstalled {
        return None;
    }
    install_target(&inst.config)
}

/// Whether the window offers Install: a recipe installs the instance's
/// program and the program was not found at Lever's last look.
pub(crate) fn can_install(inst: &HarnessInstanceStatus) -> bool {
    missing_target(inst).is_some()
}

/// Whether the instance has a sign-in to offer: it is on, installed, and
/// not an Agent Client Protocol command.
pub(crate) fn can_sign_in(inst: &HarnessInstanceStatus) -> bool {
    inst.config.kind.offers_signin()
        && inst.config.enabled
        && !matches!(
            inst.state,
            InstanceState::NotInstalled
                | InstanceState::Off
                | InstanceState::CheckingSignIn
                | InstanceState::SignInUnknown
        )
}

impl LeverSettingsState {
    #[cfg(test)]
    pub(crate) fn begin_check_again(&mut self) -> Option<u64> {
        self.begin_check(false)
    }

    /// Silent checks keep `refusal_error` so a prior action failure stays visible.
    fn begin_check(&mut self, silent: bool) -> Option<u64> {
        if !self.require_connected() || self.checking {
            return None;
        }
        self.checking = true;
        if !silent {
            self.notice = None;
            self.refusal_error = None;
        }
        Some(self.snapshot_seq)
    }

    /// Starts a look at every instance. While another runs, the look is
    /// queued to follow it, and None is returned. Only silent looks are
    /// queued: Check harnesses is disabled while a look runs.
    pub(crate) fn begin_look(&mut self, silent: bool) -> Option<u64> {
        if self.connected && self.checking {
            self.queued_look = true;
            return None;
        }
        self.begin_check(silent)
    }

    /// Whether a look was queued while another ran, once that one has ended.
    pub(crate) fn take_queued_look(&mut self) -> bool {
        !self.checking && std::mem::take(&mut self.queued_look)
    }

    pub(crate) fn apply_check_result(
        &mut self,
        start_seq: u64,
        res: Result<InstancesSnapshot, BackendError>,
        silent: bool,
    ) -> Option<SnapshotDiff> {
        self.checking = false;
        // Guard against apply_snapshot flipping `connected` back on after a Watch disconnect.
        if !self.connected {
            return None;
        }
        match res {
            Ok(snapshot) => {
                // Keep newer Watch/local state if `snapshot_seq` changed while the probe ran.
                let diff = (self.snapshot_seq == start_seq).then(|| self.replace_instances(snapshot));
                if !silent && self.notice.is_none() {
                    self.notice = Some("Checked all harnesses.".into());
                }
                diff
            }
            Err(BackendError::Disconnected(msg)) => {
                // Watch stream owns liveness; a probe timeout must not mark Lever disconnected.
                if !silent {
                    self.refusal_error = Some(msg);
                }
                None
            }
            Err(err) => {
                if !silent {
                    self.handle_backend_error(err);
                }
                None
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn check_again(&mut self, backend: &dyn LeverBackend) -> bool {
        let Some(seq) = self.begin_check_again() else {
            return false;
        };
        let res = backend.check_instances(None);
        let applied = self.apply_check_result(seq, res, false).is_some();
        if applied {
            self.preload_selected_models(backend);
        }
        applied
    }

    pub(crate) fn prepare_sign_in(&mut self, instance_id: &str) -> Option<(String, String)> {
        if !self.require_connected() {
            return None;
        }
        let inst = self.instance(instance_id)?;
        let kind = inst.config.kind;
        let name = inst.config.name.clone();
        if !kind.offers_signin() {
            self.refusal_error = Some("Agent Client Protocol commands have no sign-in flow.".into());
            return None;
        }
        self.refusal_error = None;
        Some((instance_id.to_string(), name))
    }

    pub(crate) fn apply_sign_in_result(&mut self, name: &str, res: Result<(), BackendError>) -> bool {
        match res {
            Ok(()) => {
                self.notice = Some(Notice::Message(format!(
                    "Opened sign-in terminal for {name}. Lever will re-check when it closes."
                )));
                true
            }
            Err(err) => {
                self.handle_backend_error(err);
                false
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn sign_in(&mut self, instance_id: &str, backend: &dyn LeverBackend) -> bool {
        let Some((id, name)) = self.prepare_sign_in(instance_id) else {
            return false;
        };
        let res = backend.launch_sign_in(&id);
        self.apply_sign_in_result(&name, res)
    }

    /// Starts an Install: returns the recipe whose `vendor-apps show` gives
    /// the origin the confirm names. None while another install runs, or
    /// when the instance has nothing to install.
    pub(crate) fn request_install(&mut self, instance_id: &str) -> Option<String> {
        if !self.require_connected() || self.install.busy() || self.confirm.is_some() {
            return None;
        }
        let inst = self.instance(instance_id)?;
        let target = missing_target(inst)?;
        self.install = Installation::Checking(Box::new(inst.config.clone()));
        self.refusal_error = None;
        Some(target.recipe.to_string())
    }

    /// Whether Install waits on `vendor-apps show`.
    #[cfg(test)]
    pub(crate) fn install_lookup_pending(&self) -> bool {
        matches!(self.install, Installation::Checking(_))
    }

    /// What an instance's row says of it: its state, or that it installs.
    pub(crate) fn instance_label(&self, instance_id: &str) -> String {
        self.instance(instance_id).map_or_default(|inst| {
            if self.install.running_for(&inst.config).is_some() {
                "Installing…".into()
            } else {
                state_label(inst)
            }
        })
    }

    /// Asks the person to confirm an install, naming where it downloads
    /// from, once `vendor-apps show` has said.
    pub(crate) fn apply_install_details(&mut self, instance_id: &str, res: Result<VendorAppDetails, BackendError>) {
        let expected = match std::mem::take(&mut self.install) {
            Installation::Checking(cfg) => cfg,
            other => {
                self.install = other;
                return;
            }
        };
        let shown = self.page == PageId::Harnesses
            && self.add_wizard.is_none()
            && self.selected_id.as_deref() == Some(instance_id);
        if self.confirm.is_some() || !self.connected || !shown {
            return;
        }
        let Some(inst) = self.instance(instance_id) else {
            return;
        };
        let Some(target) = missing_target(inst).filter(|_| inst.config == *expected) else {
            return;
        };
        let recipe = target.recipe;
        let name = &expected.name;
        match res {
            Ok(details) => {
                if details.name != recipe {
                    self.refusal_error = Some(format!("Could not confirm the {recipe} recipe. Choose Install again."));
                    return;
                }
                if let Some(error) = &details.recipe_error {
                    self.refusal_error = Some(format!("Could not read the recipe for {name}: {error}"));
                    return;
                }
                let Some(toml) = details.toml.as_deref() else {
                    self.refusal_error = Some(format!("The {recipe} recipe is missing. Check it before installing."));
                    return;
                };
                let command = target.command;
                if !details.links.contains_key(command) && !makes_program(&details.creates, command) {
                    self.refusal_error = Some(format!(
                        "The {recipe} recipe does not install {command} in ~/{PERSONAL_BIN}."
                    ));
                    return;
                }
                let origin = details.origin.unwrap_or_else(|| match details.recipe_path.as_deref() {
                    Some(path) => format!("the address in {path}"),
                    None => format!("the address in the {} recipe", details.name),
                });
                self.confirm = Some(PendingConfirm::Install {
                    expected,
                    recipe: details.name,
                    revision: RecipeRevision::of(toml),
                    origin,
                    // Root acts for removing ask nothing at install.
                    needs_root: !details.root_packages.is_empty() || !details.root_install.is_empty(),
                });
            }
            Err(err) => {
                self.refusal_error = Some(format!("Could not read the recipe for {name}: {}", err.message()));
            }
        }
    }

    /// Takes a chunk of the install's output, keeping its latest whole line.
    pub(crate) fn apply_install_output(&mut self, chunk: &str) {
        let Installation::Running(run) = &mut self.install else {
            return;
        };
        run.partial.push_str(chunk);
        let Some(end) = run.partial.rfind(['\n', '\r']) else {
            return;
        };
        let rest = run.partial.split_off(end + 1);
        if let Some(line) = run.partial.split(['\n', '\r']).map(str::trim).rfind(|l| !l.is_empty()) {
            run.latest = Some(line.to_string());
        }
        run.partial = rest;
    }

    pub(crate) fn selected_install_failure(&self) -> Option<&InstallFailure> {
        self.install.failure().filter(|failure| {
            self.page == PageId::Harnesses
                && self.add_wizard.is_none()
                && self
                    .selected_instance()
                    .is_some_and(|i| i.config.id == failure.instance)
        })
    }

    pub(crate) fn apply_install_result(&mut self, res: Result<(), BackendError>, backend: &dyn LeverBackend) -> bool {
        let run = match std::mem::take(&mut self.install) {
            Installation::Running(run) => run,
            other => {
                self.install = other;
                return false;
            }
        };
        if matches!(self.confirm, Some(PendingConfirm::StopInstallClose { .. })) {
            self.confirm = None;
        }
        let name = run.expected.name.clone();
        if let Err(err) = res {
            self.install = Installation::Failed(InstallFailure {
                instance: run.expected.id,
                recipe: run.recipe,
                name,
                detail: install_detail(err.message()),
            });
            self.dismiss_stale_install();
            // Re-check after failure because rollback may have removed the binary.
            return self.connected;
        }
        if !self.connected {
            self.notice = Some(Notice::Message(format!(
                "Installed {name}. Lever is not running, so it was not switched on."
            )));
            return false;
        }
        let Some(current) = self.instance(&run.expected.id) else {
            self.notice = Some(Notice::Message(format!("Installed {name}.")));
            return true;
        };
        let Some(target) = install_target(&current.config).filter(|_| current.config == *run.expected) else {
            self.notice = Some(Notice::Message(format!(
                "Installed {name}. The instance changed during installation."
            )));
            return true;
        };
        let was_enabled = current.config.enabled;
        if was_enabled && current.config.program == target.program {
            self.notice = Some(Notice::Message(format!("Installed {name}.")));
            return true;
        }
        let mut next = current.config.clone();
        next.program = target.program;
        next.enabled = true;
        match backend.save_instance(next, Some(run.instance_revision)) {
            Ok(status) => self.upsert_status(status, false),
            Err(err) => {
                self.handle_backend_error(err);
                self.notice = Some(Notice::Message(if was_enabled {
                    format!("Installed {name}, but could not save the program path.")
                } else {
                    format!("Installed {name}, but could not switch it on.")
                }));
                return self.connected;
            }
        }
        if was_enabled {
            self.notice = Some(Notice::Message(format!("Installed {name}.")));
        } else {
            self.settings_saved(format!("Installed {name} and switched it on."));
        }
        true
    }
}
