// SPDX-License-Identifier: MIT
use super::providers::Change;
use super::*;
use crowbar_protocol::lever::{ProjectCapabilityPolicy, ProjectCapabilityRule as Rule, ProjectCapabilityStatus};
use gpui::Task;
use std::path::Path;

pub(super) struct ImageEditor {
    pub(super) folder: String,
    pub(super) preview: Option<Result<ProjectCapabilityStatus, String>>,
    check: Option<Task<()>>,
}

impl LeverSettingsView {
    pub(crate) fn open_project_images(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let folder = self
            .projects
            .current()
            .map(|project| project.primary.clone())
            .or_else(|| {
                self.providers
                    .status
                    .project_capabilities
                    .first()
                    .map(|p| p.folder.clone())
            })
            .unwrap_or_default();
        self.choose_image_folder(folder, window, cx);
    }

    pub(super) fn close_project_images(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.project_images = None;
        self.open_dropdown = None;
        window.focus(&self.focus_for("manage-project-images", cx), cx);
        cx.notify();
    }

    pub(super) fn choose_image_folder(&mut self, folder: String, window: &mut Window, cx: &mut Context<Self>) {
        self.open_dropdown = None;
        let focus = if folder.is_empty() {
            self.image_folder_input.focus_handle(cx)
        } else {
            self.focus_for(Dropdown::ImageFolder.trigger(), cx)
        };
        self.project_images = Some(ImageEditor {
            folder,
            preview: None,
            check: None,
        });
        self.refresh_project_images(cx);
        window.focus(&focus, cx);
        cx.notify();
    }

    pub(super) fn refresh_project_images(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self.project_images.as_mut().filter(|editor| !editor.folder.is_empty()) else {
            return;
        };
        let folder = editor.folder.clone();
        let backend = self.backend.clone();
        editor.preview = None;
        editor.check = Some(cx.spawn(async move |this, cx| {
            let (folder, result) = cx
                .background_executor()
                .spawn(async move {
                    let result = backend
                        .project_capability_status(&folder)
                        .map_err(|err| err.to_string());
                    (folder, result)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if let Some(editor) = &mut this.project_images
                    && editor.folder == folder
                {
                    editor.preview = Some(result);
                    cx.notify();
                }
            });
        }));
    }

    pub(super) fn set_image_limit(&mut self, rule: Option<Rule>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = &self.project_images else { return };
        let folder = editor.folder.clone();
        let expected = self.providers.status.project_capabilities.clone();
        let mut projects = expected.clone();
        let index = projects.iter().position(|p| Path::new(&p.folder) == Path::new(&folder));
        match (index, rule) {
            (Some(index), Some(rule)) => projects[index].image_generation = rule,
            (Some(index), None) => {
                projects.remove(index);
            }
            (None, Some(image_generation)) => projects.push(ProjectCapabilityPolicy {
                folder,
                image_generation,
            }),
            (None, None) => return,
        }
        if projects != expected {
            providers::change_provider(self, window, cx, Change::Project, move |backend, _| {
                backend.set_project_capabilities(expected, projects)
            });
        }
    }

    pub(super) fn inspect_project(&mut self, refresh: bool, cx: &mut Context<Self>) {
        let Some(query) = self.projects.inspect(self.state.snapshot(), refresh) else {
            return;
        };
        let backend = Arc::clone(&self.backend);
        cx.spawn(async move |this, cx| {
            let (query, result) = cx
                .background_executor()
                .spawn(async move {
                    let result = query.run(backend.as_ref());
                    (query, result)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.projects.inspected(query, result);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn save_project(&mut self, field: Field, value: Option<String>, cx: &mut Context<Self>) {
        let save = self.projects.edit(self.state.snapshot(), field, value);
        self.run_project_save(save, cx);
    }

    pub(super) fn save_project_switch(&mut self, id: String, on: Option<bool>, cx: &mut Context<Self>) {
        let save = self.projects.set_switch(self.state.snapshot(), id, on);
        self.run_project_save(save, cx);
    }

    fn run_project_save(&mut self, save: Option<crate::state::projects::Save>, cx: &mut Context<Self>) {
        let Some(save) = save else { return };
        let backend = Arc::clone(&self.backend);
        cx.spawn(async move |this, cx| {
            let (save, result) = cx
                .background_executor()
                .spawn(async move {
                    let result = save.run(backend.as_ref());
                    (save, result)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.projects.saved(save, result);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn spawn_project_limit(&mut self, cx: &mut Context<Self>) {
        if self.checking_folder {
            return;
        }
        let folder = self.project_folder_input.read(cx).text().to_string();
        let Some(change) = self.state.begin_project_limit(&folder) else {
            cx.notify();
            return;
        };
        self.checking_folder = true;
        cx.notify();
        let backend = Arc::clone(&self.backend);
        cx.spawn(async move |this, cx| {
            let (change, result) = cx
                .background_executor()
                .spawn(async move {
                    let result = change.save(backend.as_ref());
                    (change, result)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.checking_folder = false;
                if this.state.finish_project_change(change, result)
                    && this.project_folder_input.read(cx).text() == folder
                {
                    this.project_folder_input
                        .update(cx, |i, cx| i.set_text(String::new(), cx));
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn spawn_preload_selected_models(&self, cx: &mut Context<Self>) {
        let Some(query) = self.state.selected_models_fetch_target() else {
            return;
        };
        let backend = Arc::clone(&self.backend);
        cx.spawn(async move |this, cx| {
            let id_bg = query.instance.clone();
            let res = cx
                .background_executor()
                .spawn(async move { backend.models(&id_bg, false, true) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.state.apply_models_result(&query, res, false);
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn spawn_preload_threads_data(&self, cx: &mut Context<Self>) {
        let Some((query, model)) = self.state.threads_fetch_target() else {
            return;
        };
        let backend = Arc::clone(&self.backend);
        cx.spawn(async move |this, cx| {
            let id_bg = query.instance.clone();
            let model_bg = model.clone();
            let (offer_res, efforts_res) = cx
                .background_executor()
                .spawn(async move {
                    let offer = backend.models(&id_bg, false, true);
                    let efforts = model_bg.as_deref().map(|m| backend.efforts(&id_bg, m));
                    (offer, efforts)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.state.apply_models_result(&query, offer_res, false);
                if let (Some(m), Some(eff)) = (model, efforts_res) {
                    this.state.apply_efforts_result(&query, &m, eff);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Loads the Models the Titles group lists for its chosen instance.
    pub(crate) fn spawn_preload_title_models(&self, cx: &mut Context<Self>) {
        let Some(query) = self.state.titles_fetch_target() else {
            return;
        };
        let backend = Arc::clone(&self.backend);
        cx.spawn(async move |this, cx| {
            let id_bg = query.instance.clone();
            let res = cx
                .background_executor()
                .spawn(async move { backend.models(&id_bg, false, true) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.state.apply_models_result(&query, res, false);
                cx.notify();
            });
        })
        .detach();
    }

    /// Loads everything the Threads page lists: the new-thread instance's
    /// Models and efforts, and the title instance's Models when it is another
    /// instance.
    pub(crate) fn spawn_preload_threads_page(&self, cx: &mut Context<Self>) {
        self.spawn_preload_threads_data(cx);
        let threads_target = self.state.threads_fetch_target().map(|(query, _)| query);
        if self.state.titles_fetch_target() != threads_target {
            self.spawn_preload_title_models(cx);
        }
    }

    pub(crate) fn spawn_fetch_efforts(&self, inst: String, model: String, cx: &mut Context<Self>) {
        let Some(query) = self.state.model_query(&inst) else {
            return;
        };
        let backend = Arc::clone(&self.backend);
        cx.spawn(async move |this, cx| {
            let model_bg = model.clone();
            let res = cx
                .background_executor()
                .spawn(async move { backend.efforts(&inst, &model_bg) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.state.apply_efforts_result(&query, &model, res);
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn spawn_refresh_models(&mut self, id: String, notify_on_ok: bool, cx: &mut Context<Self>) {
        let Some(query) = self.state.begin_model_refresh(&id, notify_on_ok) else {
            return;
        };
        cx.notify();
        let backend = Arc::clone(&self.backend);
        cx.spawn(async move |this, cx| {
            let id_bg = query.instance.clone();
            let res = cx
                .background_executor()
                .spawn(async move { backend.models(&id_bg, true, true) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.state.apply_models_result(&query, res, notify_on_ok);
                cx.notify();
            });
        })
        .detach();
    }

    /// Asks Lever to look again at every instance.
    pub(crate) fn spawn_check_again(&mut self, silent: bool, cx: &mut Context<Self>) {
        let Some(start_seq) = self.state.begin_look(silent) else {
            return;
        };
        cx.notify();
        let backend = Arc::clone(&self.backend);
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { backend.check_instances(None) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if let Some(diff) = this.state.apply_check_result(start_seq, res, silent) {
                    if diff.selected_offer_stale && this.state.page != PageId::Projects {
                        this.spawn_preload_selected_models(cx);
                    }
                    if diff.draft_changed {
                        this.sync_detail_inputs(cx);
                    }
                }
                if this.state.take_queued_look() {
                    this.spawn_check_again(true, cx);
                }
                this.sync_input_disabled(cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn spawn_sign_in(&mut self, id: String, cx: &mut Context<Self>) {
        let Some((inst_id, name)) = self.state.prepare_sign_in(&id) else {
            cx.notify();
            return;
        };
        let backend = Arc::clone(&self.backend);
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { backend.launch_sign_in(&inst_id) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.state.apply_sign_in_result(&name, res);
                cx.notify();
            });
        })
        .detach();
    }

    /// Install: asks `vendor-apps show` where the recipe downloads from, so
    /// that the confirm can say.
    pub(crate) fn spawn_request_install(&mut self, id: String, cx: &mut Context<Self>) {
        let Some(recipe) = self.state.request_install(&id) else {
            cx.notify();
            return;
        };
        cx.notify();
        let backend = Arc::clone(&self.backend);
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { backend.vendor_app(&recipe) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.state.apply_install_details(&id, res);
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn spawn_install(&mut self, cx: &mut Context<Self>) {
        let Some(run) = self.state.install.running().cloned() else {
            return;
        };
        enum Progress {
            Output(String),
            Done(Result<(), BackendError>),
        }
        let (tx, rx) = async_channel::unbounded();
        let backend = Arc::clone(&self.backend);
        let recipe = run.recipe;
        let spawned = std::thread::Builder::new()
            .name("lever-settings-install".into())
            .spawn(move || {
                let res = backend.install_vendor_app(&recipe, run.revision, &mut |chunk| {
                    let _ = tx.send_blocking(Progress::Output(chunk.to_string()));
                });
                let _ = tx.send_blocking(Progress::Done(res));
            });
        if let Err(err) = spawned {
            let res = Err(BackendError::Transport(format!("Could not start the install: {err}")));
            self.state.apply_install_result(res, self.backend.as_ref());
            cx.notify();
            return;
        }
        cx.spawn(async move |this, cx| {
            let mut ended = None;
            while let Ok(progress) = rx.recv().await {
                match progress {
                    Progress::Output(chunk) => {
                        let _ = this.update(cx, |this, cx| {
                            this.state.apply_install_output(&chunk);
                            cx.notify();
                        });
                    }
                    Progress::Done(res) => {
                        ended = Some(res);
                        break;
                    }
                }
            }
            let res = ended.unwrap_or_else(|| {
                Err(BackendError::Transport(
                    "The install stopped without saying how it ended.".into(),
                ))
            });
            let _ = this.update(cx, |this, cx| {
                // Re-check all instances because another may point to the newly installed binary.
                if this.state.apply_install_result(res, this.backend.as_ref()) {
                    this.spawn_check_again(true, cx);
                }
                this.sync_program_input(cx);
                this.sync_input_disabled(cx);
                cx.notify();
            });
        })
        .detach();
    }
}
