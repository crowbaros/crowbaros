// SPDX-License-Identifier: MIT
use super::*;
use crowbar_protocol::lever::DEFAULT_CLAUDE_CODE_PROGRAM;

/// A harness install going on: the `vendor-apps install` action for its
/// recipe, and the latest line of its output.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct InstallRun {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) recipe: String,
    pub(crate) latest: Option<String>,
    /// Output after the last line break, kept until its line ends.
    pub(crate) partial: String,
}

/// The vendor-app recipe that installs an instance's program, where
/// CrowbarOS ships one and it puts the program where the instance looks.
/// OpenCode comes with Base, and an Agent Client Protocol command is the
/// person's own.
pub(crate) fn install_recipe_for(config: &HarnessInstanceConfig) -> Option<&'static str> {
    match config.kind {
        HarnessKind::ClaudeCode if is_program(&config.program, DEFAULT_CLAUDE_CODE_PROGRAM) => Some("claude-code"),
        HarnessKind::ClaudeCode | HarnessKind::OpenCode | HarnessKind::Acp => None,
    }
}

fn is_program(program: &str, home_path: &str) -> bool {
    let program = program.trim();
    if program == home_path {
        return true;
    }
    let Some(rest) = home_path.strip_prefix("~/") else {
        return false;
    };
    std::env::var_os("HOME")
        .filter(|home| !home.is_empty())
        .is_some_and(|home| std::path::Path::new(program) == std::path::Path::new(&home).join(rest))
}

/// Whether the window offers Install: a recipe installs the instance's
/// program and the program was not found at Lever's last look.
pub(crate) fn can_install(inst: &HarnessInstanceStatus) -> bool {
    install_recipe_for(&inst.config).is_some() && (!inst.installed || inst.state == InstanceState::NotInstalled)
}

/// Whether the instance has a sign-in to offer: it is on, installed, and
/// not an Agent Client Protocol command.
pub(crate) fn can_sign_in(inst: &HarnessInstanceStatus) -> bool {
    inst.config.kind != HarnessKind::Acp
        && inst.config.enabled
        && !matches!(inst.state, InstanceState::NotInstalled | InstanceState::Off)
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
            self.refusal_error = None;
        }
        Some(self.snapshot_seq)
    }

    /// Starts a look at every instance. While another runs, the look is
    /// queued to follow it, and None is returned. Only silent looks are
    /// queued: Check again is disabled while a look runs.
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
                if self.snapshot_seq != start_seq {
                    if !silent {
                        self.notice = Some("Checked all harnesses.".into());
                    }
                    return None;
                }
                let diff = self.apply_snapshot(snapshot);
                if !silent {
                    self.notice = Some("Checked all harnesses.".into());
                }
                Some(diff)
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
        if kind == HarnessKind::Acp {
            self.refusal_error = Some("Agent Client Protocol commands have no sign-in flow.".into());
            return None;
        }
        self.refusal_error = None;
        Some((instance_id.to_string(), name))
    }

    pub(crate) fn apply_sign_in_result(&mut self, name: &str, res: Result<(), BackendError>) -> bool {
        match res {
            Ok(()) => {
                self.notice = Some(format!(
                    "Opened sign-in terminal for {name}. Lever will re-check when it closes."
                ));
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
        if !self.require_connected() || self.install.is_some() || self.install_lookup || self.confirm.is_some() {
            return None;
        }
        let inst = self.instance(instance_id)?;
        if !can_install(inst) {
            return None;
        }
        let recipe = install_recipe_for(&inst.config)?;
        self.refusal_error = None;
        self.install_lookup = true;
        Some(recipe.to_string())
    }

    /// Whether Install waits on `vendor-apps show`.
    pub(crate) fn install_lookup_pending(&self) -> bool {
        self.install_lookup
    }

    /// What an instance's row says of it: its state, or that it installs.
    pub(crate) fn instance_label(&self, instance_id: &str) -> String {
        if self.install.as_ref().is_some_and(|run| run.id == instance_id) {
            return "Installing…".into();
        }
        self.instance(instance_id).map(state_label).unwrap_or_default()
    }

    /// Asks the person to confirm an install, naming where it downloads
    /// from, once `vendor-apps show` has said.
    pub(crate) fn apply_install_details(&mut self, instance_id: &str, res: Result<VendorAppDetails, BackendError>) {
        self.install_lookup = false;
        let shown = self.page == PageId::Harnesses
            && self.add_wizard.is_none()
            && self.selected_id.as_deref() == Some(instance_id);
        if self.confirm.is_some() || self.install.is_some() || !self.connected || !shown {
            return;
        }
        let Some(inst) = self.instance(instance_id).filter(|inst| can_install(inst)) else {
            return;
        };
        let name = inst.config.name.clone();
        match res {
            Ok(details) => {
                let origin = details.origin.unwrap_or_else(|| match details.recipe_path.as_deref() {
                    Some(path) => format!("the address in {path}"),
                    None => format!("the address in the {} recipe", details.name),
                });
                self.confirm = Some(PendingConfirm::Install {
                    id: instance_id.to_string(),
                    name,
                    recipe: details.name,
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
        let Some(run) = self.install.as_mut() else {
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

    /// Ends the install. A failure says what went wrong and switches
    /// nothing on. A finished install switches the instance on. Returns
    /// whether Lever is then to look at every instance again.
    pub(crate) fn apply_install_result(&mut self, res: Result<(), BackendError>, backend: &dyn LeverBackend) -> bool {
        let Some(run) = self.install.take() else {
            return false;
        };
        if matches!(self.confirm, Some(PendingConfirm::StopInstallClose { .. })) {
            self.confirm = None;
        }
        let name = run.name;
        if let Err(err) = res {
            self.refusal_error = Some(format!("{name} was not installed: {}", err.message()));
            // Re-check after failure because rollback may have removed the binary.
            return self.connected;
        }
        if !self.connected {
            self.notice = Some(format!(
                "Installed {name}. Lever is not running, so it was not switched on."
            ));
            return false;
        }
        let Some(current) = self.instance(&run.id).cloned() else {
            // Removed meanwhile: another instance may still run the program.
            self.notice = Some(format!("Installed {name}."));
            return true;
        };
        if current.config.enabled {
            self.notice = Some(format!("Installed {name}."));
            return true;
        }
        let mut next = current.config;
        next.enabled = true;
        match backend.update_instance(next) {
            Ok(status) => self.upsert_status(status, false),
            Err(err) => {
                self.handle_backend_error(err);
                self.notice = Some(format!("Installed {name}, but could not switch it on."));
                return self.connected;
            }
        }
        self.notice = Some(format!("Installed {name} and switched it on."));
        true
    }
}
