// SPDX-License-Identifier: MIT
//! Root GPUI view for Lever Settings: quiet breadcrumb titlebar, flat sidebar,
//! single-surface pages, inline error band, and conditional confirm/status bar.

pub mod general;
pub mod harnesses;
pub mod threads;
pub mod widgets;

use crate::backend::{BackendError, LeverBackend, LiveEvent};
use crate::state::{LeverSettingsState, PageId, PendingConfirm, format_shell_args, parse_shell_args};
use crowbar_ui::{
    FONT_UI, FocusPool, SIDEBAR_WIDTH, TEXT_BODY, TEXT_SUPPORTING, TextInput, TextInputEvent, UiPalette,
    watch_user_palette,
};
use gpui::{
    Context, Entity, FocusHandle, FontWeight, IntoElement, Role, Subscription, Window, actions, div, prelude::*, px,
    rgb,
};
use std::cell::RefCell;
use std::sync::Arc;
use widgets::{attach_activation_custom_border, ghost_action, ghost_icon_action, subtle_button};

actions!(lever_settings, [Next, Previous, Escape, Quit]);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dropdown {
    ThreadsHarness,
    ThreadsModel,
    ThreadsEffort,
    ThreadsMode,
    TitlesHarness,
    TitlesModel,
    GeneralSurface,
    GeneralWidth,
}

pub struct LeverSettingsView {
    pub state: LeverSettingsState,
    pub backend: Arc<dyn LeverBackend>,
    pub palette: UiPalette,
    pub open_dropdown: Option<Dropdown>,
    pub color_picker_open: bool,
    pub adding_env: bool,
    pub new_env_sensitive: bool,
    pub editing_secret_var: Option<(String, String)>,
    pub adding_model: bool,
    pub wiz_new_env_sensitive: bool,
    root_focus: FocusHandle,
    sidebar_focus: [FocusHandle; PageId::ALL.len()],
    focus_pool: RefCell<FocusPool<String>>,
    // Detail inputs
    pub name_input: Entity<TextInput>,
    pub accent_input: Entity<TextInput>,
    pub program_input: Entity<TextInput>,
    pub config_dir_input: Entity<TextInput>,
    pub args_input: Entity<TextInput>,
    pub new_env_key_input: Entity<TextInput>,
    pub new_env_val_input: Entity<TextInput>,
    pub new_env_secret_input: Entity<TextInput>,
    pub edit_secret_input: Entity<TextInput>,
    pub new_model_id_input: Entity<TextInput>,
    pub new_model_name_input: Entity<TextInput>,
    // Add-wizard inputs
    pub wiz_name_input: Entity<TextInput>,
    pub wiz_id_input: Entity<TextInput>,
    pub wiz_accent_input: Entity<TextInput>,
    pub wiz_program_input: Entity<TextInput>,
    pub wiz_config_dir_input: Entity<TextInput>,
    pub wiz_args_input: Entity<TextInput>,
    pub wiz_new_env_key_input: Entity<TextInput>,
    pub wiz_new_env_val_input: Entity<TextInput>,
    pub wiz_new_env_secret_input: Entity<TextInput>,
    did_initial_probe: bool,
    _subscriptions: Vec<Subscription>,
}

fn make_input(
    placeholder: &str,
    max_len: usize,
    mono: bool,
    palette: UiPalette,
    cx: &mut Context<LeverSettingsView>,
) -> Entity<TextInput> {
    cx.new(|cx| {
        let mut input = TextInput::new(placeholder, max_len, cx)
            .with_submit_cancel_keys(false)
            .with_inner_height(30.0)
            .with_inner_padding(8.0);
        input.set_monospace(mono);
        input.set_palette(palette);
        input
    })
}

fn make_masked_input(
    placeholder: &str,
    max_len: usize,
    palette: UiPalette,
    cx: &mut Context<LeverSettingsView>,
) -> Entity<TextInput> {
    cx.new(|cx| {
        let mut input = TextInput::new_masked(placeholder, max_len, cx)
            .with_submit_cancel_keys(false)
            .with_inner_height(30.0)
            .with_inner_padding(8.0);
        input.set_palette(palette);
        input
    })
}

fn format_args(args: &[String]) -> String {
    format_shell_args(args)
}

fn parse_args(raw: &str) -> Vec<String> {
    parse_shell_args(raw)
}

impl LeverSettingsView {
    pub fn new(
        initial_state: LeverSettingsState,
        backend: Arc<dyn LeverBackend>,
        live_rx: Option<async_channel::Receiver<LiveEvent>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        window.set_window_title("Lever Settings");
        let palette = watch_user_palette(cx, |this: &mut Self, next_palette, cx| {
            this.palette = next_palette;
            this.sync_input_palettes(cx);
            cx.notify();
        });
        let root_focus = cx.focus_handle();
        let sidebar_focus = [
            cx.focus_handle().tab_stop(true),
            cx.focus_handle().tab_stop(true),
            cx.focus_handle().tab_stop(true),
        ];

        let name_input = make_input("Harness name", 80, false, palette, cx);
        let accent_input = make_input("#49D7E8", 16, true, palette, cx);
        let program_input = make_input("/usr/local/bin/opencode", 512, true, palette, cx);
        let config_dir_input = make_input("Default folder", 512, true, palette, cx);
        let args_input = make_input("e.g. acp", 512, true, palette, cx);
        let new_env_key_input = make_input("VARIABLE_NAME", 128, true, palette, cx);
        let new_env_val_input = make_input("Value", 512, true, palette, cx);
        let new_env_secret_input = make_masked_input("Secret value", 512, palette, cx);
        let edit_secret_input = make_masked_input("New secret value", 512, palette, cx);
        let new_model_id_input = make_input("provider/model-id", 160, true, palette, cx);
        let new_model_name_input = make_input("Display name", 120, false, palette, cx);

        let wiz_name_input = make_input("e.g. Claude Work", 80, false, palette, cx);
        let wiz_id_input = make_input("e.g. claude-work", 64, true, palette, cx);
        let wiz_accent_input = make_input("#49D7E8", 16, true, palette, cx);
        let wiz_program_input = make_input("/usr/local/bin/opencode", 512, true, palette, cx);
        let wiz_config_dir_input = make_input("~/.config/crowbaros/harnesses/work", 512, true, palette, cx);
        let wiz_args_input = make_input("e.g. acp", 512, true, palette, cx);
        let wiz_new_env_key_input = make_input("VARIABLE_NAME", 128, true, palette, cx);
        let wiz_new_env_val_input = make_input("Value", 512, true, palette, cx);
        let wiz_new_env_secret_input = make_masked_input("Secret value", 512, palette, cx);

        let mut subs = Vec::new();
        for entity in [
            name_input.clone(),
            accent_input.clone(),
            program_input.clone(),
            config_dir_input.clone(),
            args_input.clone(),
        ] {
            subs.push(cx.subscribe(&entity, |this, _, ev: &TextInputEvent, cx| {
                if matches!(ev, TextInputEvent::Changed) {
                    this.pull_detail_inputs(cx);
                    cx.notify();
                }
            }));
        }
        subs.push(cx.subscribe(&wiz_name_input, |this, entity, ev: &TextInputEvent, cx| {
            if matches!(ev, TextInputEvent::Changed) {
                let text = entity.read(cx).text().to_string();
                let sync_id = if let Some(w) = this.state.add_wizard.as_mut() {
                    if w.name == text {
                        None
                    } else {
                        w.set_name(text);
                        (!w.id_edited).then(|| (w.id.clone(), w.config_dir.clone()))
                    }
                } else {
                    None
                };
                if let Some((id, cfg)) = sync_id {
                    this.wiz_id_input.update(cx, |i, cx| {
                        if i.text() != id {
                            i.set_text(id, cx);
                        }
                    });
                    this.wiz_config_dir_input.update(cx, |i, cx| {
                        if i.text() != cfg {
                            i.set_text(cfg, cx);
                        }
                    });
                }
                cx.notify();
            }
        }));
        subs.push(cx.subscribe(&wiz_id_input, |this, entity, ev: &TextInputEvent, cx| {
            if matches!(ev, TextInputEvent::Changed) {
                let text = entity.read(cx).text().to_string();
                let cfg = if let Some(w) = this.state.add_wizard.as_mut() {
                    // Ignore queued Changed events emitted by programmatic `set_text`
                    // when `wiz_name_input` or `sync_wizard_inputs` synced `w.id`.
                    if w.id == text {
                        None
                    } else {
                        w.set_id(text);
                        Some(w.config_dir.clone())
                    }
                } else {
                    None
                };
                if let Some(cfg) = cfg {
                    this.wiz_config_dir_input.update(cx, |i, cx| {
                        if i.text() != cfg {
                            i.set_text(cfg, cx);
                        }
                    });
                }
                cx.notify();
            }
        }));
        for entity in [
            wiz_accent_input.clone(),
            wiz_program_input.clone(),
            wiz_config_dir_input.clone(),
            wiz_args_input.clone(),
        ] {
            subs.push(cx.subscribe(&entity, |this, _, ev: &TextInputEvent, cx| {
                if matches!(ev, TextInputEvent::Changed) {
                    this.pull_wizard_inputs(cx);
                    cx.notify();
                }
            }));
        }

        if let Some(rx) = live_rx {
            cx.spawn(async move |this, cx| {
                while let Ok(event) = rx.recv().await {
                    let ok = this.update(cx, |this, cx| {
                        match event {
                            LiveEvent::Connected { status, snapshot } => {
                                let diff = this.state.apply_connected(*status, *snapshot);
                                if diff.selected_offer_stale {
                                    this.spawn_preload_selected_models(cx);
                                }
                                if this.state.page == PageId::Threads {
                                    this.spawn_preload_threads_page(cx);
                                }
                                if !this.did_initial_probe {
                                    this.did_initial_probe = true;
                                    this.spawn_check_again(true, cx);
                                }
                                if diff.draft_changed {
                                    this.sync_detail_inputs(cx);
                                }
                                this.sync_input_disabled(cx);
                            }
                            LiveEvent::Disconnected(msg) => {
                                this.state.apply_disconnected(msg);
                                this.open_dropdown = None;
                                this.sync_input_disabled(cx);
                            }
                            LiveEvent::Instances(snapshot) => {
                                let prev_selected = this.state.selected_id.clone();
                                let diff = this.state.apply_snapshot(*snapshot);
                                if this.state.selected_id != prev_selected {
                                    this.adding_env = false;
                                    this.new_env_sensitive = false;
                                    this.clear_secret_inputs(cx);
                                }
                                if diff.selected_offer_stale {
                                    this.spawn_preload_selected_models(cx);
                                }
                                if this.state.page == PageId::Threads {
                                    this.spawn_preload_threads_page(cx);
                                }
                                if diff.draft_changed {
                                    this.sync_detail_inputs(cx);
                                }
                                this.sync_input_disabled(cx);
                            }
                            LiveEvent::Models(offer) => {
                                this.state.apply_offer(*offer);
                            }
                            LiveEvent::DrawerPlace(place) => {
                                this.state.apply_drawer_place(place);
                            }
                        }
                        cx.notify();
                    });
                    if ok.is_err() {
                        break;
                    }
                }
            })
            .detach();
        }

        let view = Self {
            state: initial_state,
            backend,
            palette,
            open_dropdown: None,
            color_picker_open: false,
            adding_env: false,
            new_env_sensitive: false,
            editing_secret_var: None,
            adding_model: false,
            wiz_new_env_sensitive: false,
            root_focus,
            sidebar_focus,
            focus_pool: RefCell::new(FocusPool::new()),
            name_input,
            accent_input,
            program_input,
            config_dir_input,
            args_input,
            new_env_key_input,
            new_env_val_input,
            new_env_secret_input,
            edit_secret_input,
            new_model_id_input,
            new_model_name_input,
            wiz_name_input,
            wiz_id_input,
            wiz_accent_input,
            wiz_program_input,
            wiz_config_dir_input,
            wiz_args_input,
            wiz_new_env_key_input,
            wiz_new_env_val_input,
            wiz_new_env_secret_input,
            did_initial_probe: false,
            _subscriptions: subs,
        };
        view.sync_detail_inputs(cx);
        view.sync_wizard_inputs(cx);
        view.sync_input_disabled(cx);
        window.focus(&view.root_focus, cx);
        view
    }

    pub fn toggle_dropdown(&mut self, which: Dropdown) {
        if self.open_dropdown == Some(which) {
            self.open_dropdown = None;
        } else {
            self.open_dropdown = Some(which);
        }
    }

    pub fn clear_edit_secret_input(&mut self, cx: &mut Context<Self>) {
        self.edit_secret_input.update(cx, |i, cx| {
            drop(crowbar_ipc::protocol::SecretValue::new(i.take_text(cx)));
        });
    }

    pub fn clear_secret_inputs(&mut self, cx: &mut Context<Self>) {
        self.new_env_secret_input.update(cx, |i, cx| {
            drop(crowbar_ipc::protocol::SecretValue::new(i.take_text(cx)));
        });
        self.clear_edit_secret_input(cx);
        self.wiz_new_env_secret_input.update(cx, |i, cx| {
            drop(crowbar_ipc::protocol::SecretValue::new(i.take_text(cx)));
        });
        self.editing_secret_var = None;
    }

    pub fn open_add_wizard(&mut self, cx: &mut Context<Self>) {
        if self.state.request_start_add_wizard() {
            self.open_dropdown = None;
            self.color_picker_open = false;
            self.adding_env = false;
            self.new_env_sensitive = false;
            self.adding_model = false;
            self.wiz_new_env_sensitive = false;
            self.clear_secret_inputs(cx);
            self.sync_wizard_inputs(cx);
        }
    }

    fn all_inputs(&self) -> [&Entity<TextInput>; 20] {
        [
            &self.name_input,
            &self.accent_input,
            &self.program_input,
            &self.config_dir_input,
            &self.args_input,
            &self.new_env_key_input,
            &self.new_env_val_input,
            &self.new_env_secret_input,
            &self.edit_secret_input,
            &self.new_model_id_input,
            &self.new_model_name_input,
            &self.wiz_name_input,
            &self.wiz_id_input,
            &self.wiz_accent_input,
            &self.wiz_program_input,
            &self.wiz_config_dir_input,
            &self.wiz_args_input,
            &self.wiz_new_env_key_input,
            &self.wiz_new_env_val_input,
            &self.wiz_new_env_secret_input,
        ]
    }

    fn sync_input_palettes(&self, cx: &mut Context<Self>) {
        let p = self.palette;
        for input in self.all_inputs() {
            input.update(cx, |i, cx| {
                i.set_palette(p);
                cx.notify();
            });
        }
    }

    fn sync_input_disabled(&self, cx: &mut Context<Self>) {
        let disabled = !self.state.connected;
        for input in self.all_inputs() {
            input.update(cx, |i, cx| {
                i.set_disabled(disabled);
                cx.notify();
            });
        }
    }

    pub fn focus_for(&self, key: &str, cx: &mut Context<Self>) -> FocusHandle {
        self.focus_pool.borrow_mut().handle(key.to_string(), cx)
    }

    pub fn action_cb<F>(&self, cx: &Context<Self>, f: F) -> impl Fn(&mut Window, &mut gpui::App) + 'static
    where
        F: Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    {
        let entity = cx.entity().downgrade();
        move |w, cx| {
            let _ = entity.update(cx, |this, cx| f(this, w, cx));
        }
    }

    pub fn spawn_preload_selected_models(&self, cx: &mut Context<Self>) {
        let Some(id) = self.state.selected_models_fetch_target() else {
            return;
        };
        let backend = Arc::clone(&self.backend);
        cx.spawn(async move |this, cx| {
            let id_bg = id.clone();
            let res = cx
                .background_executor()
                .spawn(async move { backend.models(&id_bg, false, true) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.state.apply_models_result(&id, res, false);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn spawn_preload_threads_data(&self, cx: &mut Context<Self>) {
        let Some((id, model)) = self.state.threads_fetch_target() else {
            return;
        };
        let backend = Arc::clone(&self.backend);
        cx.spawn(async move |this, cx| {
            let id_bg = id.clone();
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
                this.state.apply_models_result(&id, offer_res, false);
                if let (Some(m), Some(eff)) = (model, efforts_res) {
                    this.state.apply_efforts_result(&id, &m, eff);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Loads the Models the Titles group lists for its chosen instance.
    pub fn spawn_preload_title_models(&self, cx: &mut Context<Self>) {
        let Some(id) = self.state.titles_fetch_target() else {
            return;
        };
        let backend = Arc::clone(&self.backend);
        cx.spawn(async move |this, cx| {
            let id_bg = id.clone();
            let res = cx
                .background_executor()
                .spawn(async move { backend.models(&id_bg, false, true) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.state.apply_models_result(&id, res, false);
                cx.notify();
            });
        })
        .detach();
    }

    /// Loads everything the Threads page lists: the new-thread instance's
    /// Models and efforts, and the title instance's Models when it is another
    /// instance.
    pub fn spawn_preload_threads_page(&self, cx: &mut Context<Self>) {
        self.spawn_preload_threads_data(cx);
        let threads_target = self.state.threads_fetch_target().map(|(id, _)| id);
        if self.state.titles_fetch_target() != threads_target {
            self.spawn_preload_title_models(cx);
        }
    }

    pub fn spawn_fetch_efforts(&self, inst: String, model: String, cx: &mut Context<Self>) {
        let backend = Arc::clone(&self.backend);
        cx.spawn(async move |this, cx| {
            let inst_bg = inst.clone();
            let model_bg = model.clone();
            let res = cx
                .background_executor()
                .spawn(async move { backend.efforts(&inst_bg, &model_bg) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.state.apply_efforts_result(&inst, &model, res);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn spawn_refresh_models(&mut self, id: String, notify_on_ok: bool, cx: &mut Context<Self>) {
        if !self.state.connected {
            return;
        }
        self.state.refusal_error = None;
        let backend = Arc::clone(&self.backend);
        cx.spawn(async move |this, cx| {
            let id_bg = id.clone();
            let res = cx
                .background_executor()
                .spawn(async move { backend.models(&id_bg, true, true) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.state.apply_models_result(&id, res, notify_on_ok);
                cx.notify();
            });
        })
        .detach();
    }

    /// Asks Lever to look again at every instance.
    pub fn spawn_check_again(&mut self, silent: bool, cx: &mut Context<Self>) {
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
                    if diff.selected_offer_stale {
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

    pub fn spawn_sign_in(&mut self, id: String, cx: &mut Context<Self>) {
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
    pub fn spawn_request_install(&mut self, id: String, cx: &mut Context<Self>) {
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

    /// Runs the confirmed install on a thread of its own, since a download
    /// takes minutes, and shows its output as it comes. A finished install
    /// switches the instance on and asks Lever to look at it again.
    pub fn spawn_install(&mut self, cx: &mut Context<Self>) {
        let Some(run) = self.state.install.clone() else {
            return;
        };
        enum Progress {
            Output(String),
            Done(Result<(), BackendError>),
        }
        let (tx, rx) = async_channel::unbounded();
        let backend = Arc::clone(&self.backend);
        let recipe = run.recipe.clone();
        let spawned = std::thread::Builder::new()
            .name("lever-settings-install".into())
            .spawn(move || {
                let res = backend.install_vendor_app(&recipe, &mut |chunk| {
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
            // A thread that ended without saying how still ends the install.
            let res = ended.unwrap_or_else(|| {
                Err(BackendError::Transport(
                    "The install stopped without saying how it ended.".into(),
                ))
            });
            let _ = this.update(cx, |this, cx| {
                // Look at every instance: another may run the program the
                // recipe just put in place.
                if this.state.apply_install_result(res, this.backend.as_ref()) {
                    this.spawn_check_again(true, cx);
                }
                this.sync_input_disabled(cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn sync_detail_inputs(&self, cx: &mut Context<Self>) {
        if let Some(d) = self.state.draft.as_ref() {
            let name = d.name.clone();
            let accent = d.accent.clone();
            let program = d.program.clone();
            let config_dir = d.config_dir.clone();
            let args = format_args(&d.args);
            self.name_input.update(cx, |i, cx| {
                if i.text() != name {
                    i.set_text(name, cx);
                }
            });
            self.accent_input.update(cx, |i, cx| {
                if i.text() != accent {
                    i.set_text(accent, cx);
                }
            });
            self.program_input.update(cx, |i, cx| {
                if i.text() != program {
                    i.set_text(program, cx);
                }
            });
            self.config_dir_input.update(cx, |i, cx| {
                if i.text() != config_dir {
                    i.set_text(config_dir, cx);
                }
            });
            self.args_input.update(cx, |i, cx| {
                if i.text() != args {
                    i.set_text(args, cx);
                }
            });
        }
    }

    pub fn pull_detail_inputs(&mut self, cx: &mut Context<Self>) {
        let name = self.name_input.read(cx).text().to_string();
        let accent = self.accent_input.read(cx).text().to_string();
        let program = self.program_input.read(cx).text().to_string();
        let config_dir = self.config_dir_input.read(cx).text().to_string();
        let args = parse_args(self.args_input.read(cx).text());
        if let Some(d) = self.state.draft.as_mut() {
            d.name = name;
            d.accent = accent;
            d.program = program;
            d.config_dir = config_dir;
            d.args = args;
        }
    }

    pub fn sync_wizard_inputs(&self, cx: &mut Context<Self>) {
        if let Some(w) = self.state.add_wizard.as_ref() {
            let name = w.name.clone();
            let id = w.id.clone();
            let accent = w.accent.clone();
            let program = w.program.clone();
            let config_dir = w.config_dir.clone();
            let args = format_args(&w.args);
            self.wiz_name_input.update(cx, |i, cx| {
                if i.text() != name {
                    i.set_text(name, cx);
                }
            });
            self.wiz_id_input.update(cx, |i, cx| {
                if i.text() != id {
                    i.set_text(id, cx);
                }
            });
            self.wiz_accent_input.update(cx, |i, cx| {
                if i.text() != accent {
                    i.set_text(accent, cx);
                }
            });
            self.wiz_program_input.update(cx, |i, cx| {
                if i.text() != program {
                    i.set_text(program, cx);
                }
            });
            self.wiz_config_dir_input.update(cx, |i, cx| {
                if i.text() != config_dir {
                    i.set_text(config_dir, cx);
                }
            });
            self.wiz_args_input.update(cx, |i, cx| {
                if i.text() != args {
                    i.set_text(args, cx);
                }
            });
        }
    }

    pub fn pull_wizard_inputs(&mut self, cx: &mut Context<Self>) {
        let accent = self.wiz_accent_input.read(cx).text().to_string();
        let program = self.wiz_program_input.read(cx).text().to_string();
        let config_dir = self.wiz_config_dir_input.read(cx).text().to_string();
        let args = parse_args(self.wiz_args_input.read(cx).text());
        if let Some(w) = self.state.add_wizard.as_mut() {
            w.accent = accent;
            w.program = program;
            w.config_dir = config_dir;
            w.args = args;
        }
    }

    fn on_next(&mut self, _: &Next, window: &mut Window, cx: &mut Context<Self>) {
        window.focus_next(cx);
    }

    fn on_previous(&mut self, _: &Previous, window: &mut Window, cx: &mut Context<Self>) {
        window.focus_prev(cx);
    }

    fn on_escape(&mut self, _: &Escape, window: &mut Window, cx: &mut Context<Self>) {
        if self.open_dropdown.take().is_some() {
            cx.notify();
            return;
        }
        if self.editing_secret_var.take().is_some() {
            self.clear_edit_secret_input(cx);
            cx.notify();
            return;
        }
        if std::mem::take(&mut self.adding_env) {
            self.new_env_sensitive = false;
            self.clear_secret_inputs(cx);
            cx.notify();
            return;
        }
        if std::mem::take(&mut self.color_picker_open) || std::mem::take(&mut self.adding_model) {
            cx.notify();
            return;
        }
        let had_wizard = self.state.add_wizard.is_some();
        if self.state.handle_escape() {
            self.clear_secret_inputs(cx);
            window.remove_window();
            cx.quit();
        } else {
            if had_wizard && self.state.add_wizard.is_none() {
                self.wiz_new_env_sensitive = false;
                self.clear_secret_inputs(cx);
            }
            cx.notify();
        }
    }

    fn on_quit(&mut self, _: &Quit, window: &mut Window, cx: &mut Context<Self>) {
        if self.state.request_close() {
            window.remove_window();
            cx.quit();
        } else {
            cx.notify();
        }
    }

    fn render_sidebar(&self, palette: UiPalette, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut nav = div()
            .w(px(SIDEBAR_WIDTH))
            .flex_none()
            .h_full()
            .bg(rgb(palette.surface))
            .border_r_1()
            .border_color(rgb(palette.line))
            .p(px(12.0))
            .flex()
            .flex_col()
            .gap(px(2.0));

        for (idx, page) in PageId::ALL.iter().copied().enumerate() {
            let active = self.state.page == page;
            let focus = self.sidebar_focus[idx].clone();
            let focused = focus.is_focused(window);
            let label = page.label();
            let item = div()
                .id(format!("sidebar-page-{label}"))
                .role(Role::Tab)
                .aria_label(label)
                .aria_selected(active)
                .w_full()
                .h(px(34.0))
                .px(px(10.0))
                .rounded(px(8.0))
                .border_1()
                .border_color(if focused {
                    rgb(palette.focus)
                } else {
                    gpui::transparent_black().into()
                })
                .when(active, |d| d.bg(rgb(palette.surface_elevated)))
                .when(!active, |d| {
                    d.hover(move |s| s.bg(rgb(palette.surface_elevated)).opacity(0.7))
                })
                .flex()
                .items_center()
                .text_size(px(TEXT_BODY))
                .font_weight(if active { FontWeight::MEDIUM } else { FontWeight::NORMAL })
                .text_color(rgb(if active { palette.text } else { palette.muted }))
                .cursor_pointer()
                .child(label);
            nav = nav.child(attach_activation_custom_border(
                item,
                &focus,
                true,
                false,
                self.action_cb(cx, move |this, _, cx| {
                    this.open_dropdown = None;
                    this.color_picker_open = false;
                    this.adding_env = false;
                    this.new_env_sensitive = false;
                    this.clear_secret_inputs(cx);
                    this.state.set_page_local(page, this.backend.as_ref());
                    if page == PageId::Threads {
                        this.spawn_preload_threads_page(cx);
                    } else if page == PageId::Harnesses {
                        this.spawn_preload_selected_models(cx);
                    }
                    this.sync_detail_inputs(cx);
                    cx.notify();
                }),
            ));
        }
        nav
    }

    fn render_error_band(&self, palette: UiPalette, window: &Window, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let (label, dismissible) = if let Some(err) = self.state.settings_error.as_deref() {
            (format!("Settings file error: {err}"), false)
        } else {
            let err = self.state.refusal_error.as_deref()?;
            (err.to_string(), true)
        };
        let dismiss_focus = self.focus_for("error-band-dismiss", cx);
        let dismiss_focused = dismiss_focus.is_focused(window);

        Some(
            div()
                .w_full()
                .px(px(20.0))
                .py(px(8.0))
                .bg(rgb(palette.surface))
                .border_t_1()
                .border_color(rgb(palette.danger))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(TEXT_SUPPORTING))
                        .text_color(rgb(palette.text))
                        .child(label),
                )
                .when(dismissible, |d| {
                    d.child(ghost_action(
                        "error-band-dismiss",
                        "Dismiss",
                        false,
                        true,
                        &dismiss_focus,
                        dismiss_focused,
                        palette,
                        self.action_cb(cx, |this, _, cx| {
                            this.state.refusal_error = None;
                            cx.notify();
                        }),
                    ))
                }),
        )
    }

    fn render_bottom_bar(&self, palette: UiPalette, window: &Window, cx: &mut Context<Self>) -> Option<gpui::Div> {
        if let Some(confirm) = self.state.confirm.as_ref() {
            let is_unsaved_close = matches!(
                confirm,
                PendingConfirm::DiscardUnsavedClose | PendingConfirm::StopInstallClose { .. }
            );
            let is_unsaved_switch = matches!(confirm, PendingConfirm::DiscardUnsavedSwitch { .. });
            let is_unsaved_add = matches!(confirm, PendingConfirm::DiscardUnsavedAdd);
            let is_install = matches!(confirm, PendingConfirm::Install { .. });
            let is_local_discard = is_unsaved_close || is_unsaved_switch || is_unsaved_add;
            let (message, cancel_label, action_label, danger) = match confirm {
                PendingConfirm::RemoveInstance { name, .. } => (
                    format!("Remove harness '{name}'? Existing threads stay readable."),
                    "Cancel",
                    "Remove",
                    true,
                ),
                PendingConfirm::ResetInstance { name, .. } => (
                    format!("Reset '{name}' back to its default settings?"),
                    "Cancel",
                    "Reset",
                    false,
                ),
                PendingConfirm::DiscardUnsavedClose => (
                    "You have unsaved harness edits.".into(),
                    "Keep editing",
                    "Discard & close",
                    true,
                ),
                PendingConfirm::DiscardUnsavedSwitch { target_name, .. } => (
                    format!("Discard unsaved edits and switch to '{target_name}'?"),
                    "Keep editing",
                    "Discard & switch",
                    true,
                ),
                PendingConfirm::DiscardUnsavedAdd => (
                    "Discard unsaved edits and add a new harness?".into(),
                    "Keep editing",
                    "Discard & add",
                    true,
                ),
                PendingConfirm::Install {
                    name,
                    origin,
                    needs_root,
                    ..
                } => (
                    if *needs_root {
                        format!("Install {name}? It downloads from {origin}, and asks before it acts as root.")
                    } else {
                        format!("Install {name}? It downloads from {origin}.")
                    },
                    "Cancel",
                    "Install",
                    false,
                ),
                PendingConfirm::StopInstallClose { name } => (
                    if self.state.close_discards_edits() {
                        format!("{name} is still installing. Closing stops it and discards your unsaved edits.")
                    } else {
                        format!("{name} is still installing. Closing stops it.")
                    },
                    "Keep installing",
                    "Stop & close",
                    true,
                ),
            };
            let cancel_focus = self.focus_for("confirm-cancel", cx);
            let cancel_focused = cancel_focus.is_focused(window);
            let accept_focus = self.focus_for("confirm-accept", cx);
            let accept_focused = accept_focus.is_focused(window);
            return Some(
                div()
                    .w_full()
                    .px(px(20.0))
                    .py(px(10.0))
                    .bg(rgb(palette.surface))
                    .border_t_1()
                    .border_color(rgb(palette.line))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(TEXT_SUPPORTING))
                            .text_color(rgb(palette.text))
                            .child(message),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(ghost_action(
                                "confirm-cancel",
                                cancel_label,
                                false,
                                true,
                                &cancel_focus,
                                cancel_focused,
                                palette,
                                self.action_cb(cx, |this, _, cx| {
                                    this.state.cancel_confirm();
                                    cx.notify();
                                }),
                            ))
                            .child(subtle_button(
                                "confirm-accept",
                                action_label,
                                !danger,
                                danger,
                                is_local_discard || self.state.connected,
                                &accept_focus,
                                accept_focused,
                                palette,
                                self.action_cb(cx, move |this, w, cx| {
                                    if this.state.execute_confirm(this.backend.as_ref()) {
                                        if is_unsaved_close {
                                            w.remove_window();
                                            cx.quit();
                                            return;
                                        }
                                        this.open_dropdown = None;
                                        this.color_picker_open = false;
                                        this.adding_env = false;
                                        this.new_env_sensitive = false;
                                        this.wiz_new_env_sensitive = false;
                                        this.adding_model = false;
                                        this.clear_secret_inputs(cx);
                                        if is_install {
                                            this.spawn_install(cx);
                                        } else if is_unsaved_add {
                                            this.sync_detail_inputs(cx);
                                            this.sync_wizard_inputs(cx);
                                        } else {
                                            this.sync_detail_inputs(cx);
                                            if is_unsaved_switch {
                                                this.spawn_preload_selected_models(cx);
                                            }
                                        }
                                    }
                                    cx.notify();
                                }),
                            )),
                    ),
            );
        }

        self.state.notice.as_deref().map(|notice| {
            div()
                .w_full()
                .px(px(20.0))
                .py(px(8.0))
                .bg(rgb(palette.canvas))
                .border_t_1()
                .border_color(rgb(palette.line))
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(px(TEXT_SUPPORTING))
                        .text_color(rgb(palette.muted))
                        .child(notice.to_string()),
                )
        })
    }
}

impl Render for LeverSettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette;
        let page_title = self.state.page.label();
        let close_focus = self.focus_for("titlebar-close", cx);
        let close_focused = close_focus.is_focused(window);

        // Quiet breadcrumb titlebar ("Lever Settings / <Page>" + close button)
        let topbar = div()
            .w_full()
            .h(px(44.0))
            .flex_none()
            .px(px(16.0))
            .bg(rgb(palette.canvas))
            .border_b_1()
            .border_color(rgb(palette.line))
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .flex_1()
                    .h_full()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .on_mouse_down(gpui::MouseButton::Left, |_, w, _| w.start_window_move())
                    .child(
                        div()
                            .text_size(px(TEXT_BODY))
                            .text_color(rgb(palette.muted))
                            .child("Lever Settings"),
                    )
                    .child(div().text_size(px(TEXT_BODY)).text_color(rgb(palette.line)).child("/"))
                    .child(
                        div()
                            .text_size(px(TEXT_BODY))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(palette.text))
                            .child(page_title),
                    ),
            )
            .child(ghost_icon_action(
                "titlebar-close",
                "×",
                "Close Lever Settings",
                false,
                true,
                &close_focus,
                close_focused,
                palette,
                self.action_cb(cx, |this, w, cx| this.on_quit(&Quit, w, cx)),
            ));

        let is_harnesses = self.state.page == PageId::Harnesses;
        let page_content: gpui::AnyElement = match self.state.page {
            PageId::Harnesses => harnesses::render_harnesses(self, &self.state, palette, window, cx).into_any_element(),
            PageId::Threads => threads::render_threads(self, &self.state, palette, window, cx).into_any_element(),
            PageId::General => general::render_general(self, &self.state, palette, window, cx).into_any_element(),
        };

        div()
            .id("lever-settings-root")
            .key_context("LeverSettings")
            .track_focus(&self.root_focus)
            .on_action(cx.listener(Self::on_next))
            .on_action(cx.listener(Self::on_previous))
            .on_action(cx.listener(Self::on_escape))
            .on_action(cx.listener(Self::on_quit))
            .size_full()
            .bg(rgb(palette.canvas))
            .text_color(rgb(palette.text))
            .font_family(FONT_UI)
            .flex()
            .flex_col()
            .child(topbar)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .child(self.render_sidebar(palette, window, cx))
                    .child(if is_harnesses {
                        div()
                            .id("lever-settings-harnesses-host")
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .p(px(20.0))
                            .child(page_content)
                    } else {
                        div()
                            .id("lever-settings-scroll")
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .overflow_y_scroll()
                            .p(px(24.0))
                            .child(page_content)
                    }),
            )
            .when_some(self.render_error_band(palette, window, cx), |d, band| d.child(band))
            .when_some(self.render_bottom_bar(palette, window, cx), |d, bar| d.child(bar))
    }
}
