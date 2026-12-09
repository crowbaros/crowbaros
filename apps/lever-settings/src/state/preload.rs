// SPDX-License-Identifier: MIT
use super::*;

impl LeverSettingsState {
    pub(crate) fn load_initial(&mut self, backend: &dyn LeverBackend) {
        self.drawer_place = backend.read_drawer_place();
        match (backend.status(), backend.instances()) {
            (Ok(status), Ok(snapshot)) => {
                self.apply_connected(status, snapshot);
                self.preload_selected_models(backend);
                if self.page == PageId::Threads {
                    self.preload_threads_data(backend);
                    self.preload_title_models(backend);
                }
            }
            (Err(err), _) | (_, Err(err)) => {
                self.apply_disconnected(err.to_string());
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn select_instance(&mut self, id: &str, backend: &dyn LeverBackend) {
        if self.instances.iter().any(|i| i.config.id == id) {
            self.selected_id = Some(id.to_string());
            self.reset_draft_from_selected();
            self.add_wizard = None;
            self.confirm = None;
            self.refusal_error = None;
            self.preload_selected_models(backend);
        }
    }

    pub(crate) fn set_page(&mut self, page: PageId, backend: &dyn LeverBackend) {
        self.set_page_local(page, backend);
        if page == PageId::Threads && self.connected {
            self.preload_threads_data(backend);
            self.preload_title_models(backend);
        } else if page == PageId::Harnesses && self.connected {
            self.preload_selected_models(backend);
        }
    }
}
