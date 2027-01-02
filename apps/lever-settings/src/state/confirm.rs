// SPDX-License-Identifier: MIT
use super::*;

impl LeverSettingsState {
    pub(crate) fn execute_confirm(&mut self, backend: &dyn LeverBackend) -> bool {
        let Some(confirm) = self.confirm.take() else {
            return false;
        };
        match confirm {
            PendingConfirm::RemoveProjectLimit(project) => self.remove_project_limit(&project, backend),
            PendingConfirm::DiscardUnsavedClose => {
                self.discard_draft();
                true
            }
            PendingConfirm::StopInstallClose { .. } => true,
            PendingConfirm::DiscardUnsavedSwitch { target_id, .. } => {
                if self.instance(&target_id).is_some() {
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
            PendingConfirm::DiscardUnsavedProvider { .. } | PendingConfirm::RemoveProvider { .. } => false,
            PendingConfirm::RemoveInstance { id, name } => {
                if !self.require_connected() {
                    return false;
                }
                self.refusal_error = None;
                match backend.remove_instance(&id) {
                    Ok(()) => {
                        self.snapshot_seq = self.snapshot_seq.wrapping_add(1);
                        self.forget_instance(&id);
                        self.settings_saved(format!("Removed harness '{name}'."));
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
                if !self.require_connected() || self.install.busy() {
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
                    self.notice = Some(Notice::Message(format!("{} is already installed.", expected.name)));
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
                self.install = Installation::Running(InstallRun {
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
                        self.settings_saved(format!("Reset '{name}' to its default settings."));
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
