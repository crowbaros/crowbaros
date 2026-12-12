// SPDX-License-Identifier: MIT
use super::*;

impl LeverSettingsState {
    pub(crate) fn execute_confirm(&mut self, backend: &dyn LeverBackend) -> bool {
        let Some(confirm) = self.confirm.take() else {
            return false;
        };
        match confirm {
            PendingConfirm::DiscardUnsavedClose => {
                self.discard_draft();
                true
            }
            PendingConfirm::StopInstallClose { .. } => true,
            PendingConfirm::DiscardUnsavedSwitch { target_id, .. } => {
                if self.instances.iter().any(|i| i.config.id == target_id) {
                    self.selected_id = Some(target_id);
                    self.reset_draft_from_selected();
                    self.add_wizard = None;
                    self.refusal_error = None;
                    true
                } else {
                    false
                }
            }
            PendingConfirm::DiscardUnsavedAdd => {
                self.discard_draft();
                self.start_add_wizard();
                true
            }
            PendingConfirm::RemoveInstance { id, name } => {
                if !self.require_connected() {
                    return false;
                }
                self.refusal_error = None;
                match backend.remove_instance(&id) {
                    Ok(()) => {
                        self.snapshot_seq = self.snapshot_seq.wrapping_add(1);
                        self.instances.retain(|i| i.config.id != id);
                        self.offers.remove(&id);
                        if self.new_thread.instance.as_deref() == Some(id.as_str()) {
                            self.new_thread.instance = None;
                            self.new_thread.model = None;
                            self.new_thread.effort = None;
                        }
                        if self.titles.instance.as_deref() == Some(id.as_str()) {
                            self.titles = TitleModel::default();
                        }
                        if self.selected_id.as_deref() == Some(id.as_str()) {
                            self.selected_id = self.instances.first().map(|i| i.config.id.clone());
                            self.reset_draft_from_selected();
                        }
                        self.notice = Some(format!("Removed harness '{name}'."));
                        true
                    }
                    Err(err) => {
                        self.handle_backend_error(err);
                        false
                    }
                }
            }
            PendingConfirm::Install {
                expected,
                recipe,
                revision,
                ..
            } => {
                if !self.require_connected() || self.install.is_some() {
                    return false;
                }
                let Some(current) = self.instance(&expected.id) else {
                    return false;
                };
                if current.config != *expected {
                    self.notice = Some("The harness settings changed. Review them before installing.".into());
                    return false;
                }
                if !can_install(current) {
                    self.notice = Some(format!("{} is already installed.", expected.name));
                    return false;
                }
                let instance_revision = match backend.instance_revision(&expected) {
                    Ok(revision) => revision,
                    Err(err) => {
                        self.handle_backend_error(err);
                        return false;
                    }
                };
                self.refusal_error = None;
                self.notice = None;
                self.install = Some(InstallRun {
                    expected,
                    instance_revision,
                    recipe,
                    revision,
                    latest: None,
                    partial: String::new(),
                });
                true
            }
            PendingConfirm::ResetInstance { id, name } => {
                if !self.require_connected() {
                    return false;
                }
                self.refusal_error = None;
                match backend.reset_instance(&id) {
                    Ok(reset) => {
                        self.offers.remove(&id);
                        self.upsert_status(reset, true);
                        self.notice = Some(format!("Reset '{name}' to its default settings."));
                        true
                    }
                    Err(err) => {
                        self.handle_backend_error(err);
                        false
                    }
                }
            }
        }
    }
}
