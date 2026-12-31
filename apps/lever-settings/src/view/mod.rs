// SPDX-License-Identifier: MIT
//! Root GPUI view for Lever Settings: quiet breadcrumb titlebar, flat sidebar,
//! single-surface pages, inline error band, and conditional confirm/status bar.

mod browse;
pub(crate) mod capabilities;
mod copies;
pub(crate) mod general;
pub(crate) mod harnesses;
mod icons;
mod inputs;
mod instructions;
mod paired_home;
mod project_actions;
mod project_images;
mod projects;
pub(crate) mod providers;
mod resources;
mod tasks;
pub(crate) mod threads;
pub(crate) mod widgets;

use crate::backend::{BackendError, LeverBackend, LiveEvent};
use crate::state::instructions::joined;
use crate::state::projects::{Field, Projects};
use crate::state::{AddStep, DelegateLimit, LeverSettingsState, PageId, PendingConfirm, ProviderDestination, Resource};
use crowbar_protocol::lever::{
    CapabilityStatus, DefinitionKind, MAX_BASE_URL_BYTES, MAX_MODEL_ID_CHARS, MAX_PROVIDER_NAME_CHARS,
    MAX_PROVIDER_SECRET_BYTES,
};
use crowbar_ui::{
    FONT_UI, FocusPool, SIDEBAR_WIDTH, TEXT_BODY, TextInput, TextInputEvent, UiPalette, sync_component_theme, titlebar,
    watch_user_palette, window_controls,
};
use gpui::{
    Context, Entity, FocusHandle, Focusable, FontWeight, IntoElement, Role, SharedString, Subscription, Window,
    actions, div, prelude::*, px, rgb,
};
use inputs::{Editing, Editor, make_input, make_masked_input};
pub(crate) use instructions::SaveInstructions;
use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::sync::Arc;
use widgets::{WidgetCtx, attach_activation_custom_border, ghost_action, subtle_button};

actions!(lever_settings, [Next, Previous, Escape, Quit]);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Dropdown {
    Project,
    ProjectStart(Field),
    ProjectLimit,
    Budget { resource: Resource, project: bool },
    ActionFolder,
    ProjectSwitch(usize),
    ImageFolder,
    ImageLimit,
    ThreadsHarness,
    ThreadsModel,
    ThreadsEffort,
    ThreadsMode,
    InstanceAccess,
    Delegation,
    DelegateLimit(DelegateLimit),
    TitlesHarness,
    TitlesModel,
    GeneralSurface,
    GeneralWidth,
    CopyRetention,
}

const ACTION_SAVING: &str = "Wait for the action to finish saving.";

impl Dropdown {
    fn trigger(self) -> SharedString {
        let key = match self {
            Self::ProjectSwitch(index) => return format!("project-switch-{index}-select").into(),
            Self::Project => "project-select",
            Self::ActionFolder => "action-folder-select",
            Self::ImageFolder => "image-folder-select",
            Self::ImageLimit => "image-limit-select",
            Self::ProjectStart(Field::Harness) => "project-harness-select",
            Self::ProjectStart(Field::Model) => "project-model-select",
            Self::ProjectStart(Field::Effort) => "project-effort-select",
            Self::ProjectStart(Field::Mode) => "project-mode-select",
            Self::ThreadsHarness => "threads-harness-select",
            Self::ThreadsModel => "threads-model-select",
            Self::ThreadsEffort => "threads-effort-select",
            Self::InstanceAccess => "instance-access",
            Self::ThreadsMode => "threads-mode-select",
            Self::Delegation => "threads-delegation",
            Self::DelegateLimit(DelegateLimit::Levels) => "threads-delegate-levels",
            Self::DelegateLimit(DelegateLimit::AtOnce) => "threads-delegates-at-once",
            Self::DelegateLimit(DelegateLimit::PerProject) => "threads-delegates-per-project",
            Self::ProjectLimit => "project-delegates-at-once",
            Self::Budget {
                resource: Resource::Cpu,
                project: false,
            } => "threads-cpu",
            Self::Budget {
                resource: Resource::Memory,
                project: false,
            } => "threads-memory",
            Self::Budget {
                resource: Resource::Cpu,
                project: true,
            } => "project-cpu",
            Self::Budget {
                resource: Resource::Memory,
                project: true,
            } => "project-memory",
            Self::TitlesHarness => "titles-harness-select",
            Self::TitlesModel => "titles-model-select",
            Self::GeneralSurface => "general-surface-select",
            Self::GeneralWidth => "general-width-select",
            Self::CopyRetention => "copy-retention-select",
        };
        key.into()
    }
}

pub(crate) struct LeverSettingsView {
    pub(crate) state: LeverSettingsState,
    pub(crate) projects: Projects,
    pub(crate) copies: copies::Copies,
    access: Option<harnesses::AccessEditor>,
    project_images: Option<tasks::ImageEditor>,
    instructions: Entity<instructions::Instructions>,
    saved_delegates: Entity<instructions::Instructions>,
    paired_home: Option<paired_home::Session>,
    home_address: Entity<TextInput>,
    image_folder_input: Entity<TextInput>,
    action_name_input: Entity<TextInput>,
    action_command_input: Entity<TextInput>,
    browse: browse::Browse,
    pub(crate) providers: crate::state::ProviderSettingsState,
    pub(crate) backend: Arc<dyn LeverBackend>,
    pub(crate) palette: UiPalette,
    pub(crate) open_dropdown: Option<Dropdown>,
    pub(crate) detail: harnesses::Detail,
    editing: Option<Editing>,
    new_env_sensitive: bool,
    pub(crate) wiz_new_env_sensitive: bool,
    root_focus: FocusHandle,
    menu_focus: FocusHandle,
    before_confirm: Option<FocusHandle>,
    sidebar_focus: [FocusHandle; PageId::ALL.len()],
    focus_pool: RefCell<FocusPool<String>>,
    reveal_moved_model: Cell<bool>,
    expanded_model_preferences: BTreeSet<String>,
    pub(crate) name_input: Entity<TextInput>,
    pub(crate) accent_input: Entity<TextInput>,
    pub(crate) program_input: Entity<TextInput>,
    pub(crate) config_dir_input: Entity<TextInput>,
    pub(crate) args_input: Entity<TextInput>,
    pub(crate) new_env_key_input: Entity<TextInput>,
    pub(crate) new_env_val_input: Entity<TextInput>,
    pub(crate) new_env_secret_input: Entity<TextInput>,
    pub(crate) edit_secret_input: Entity<TextInput>,
    pub(crate) project_folder_input: Entity<TextInput>,
    pub(crate) project_limits_open: bool,
    pub(crate) checking_folder: bool,
    pub(crate) new_model_id_input: Entity<TextInput>,
    pub(crate) new_model_name_input: Entity<TextInput>,
    pub(crate) wiz_name_input: Entity<TextInput>,
    pub(crate) wiz_id_input: Entity<TextInput>,
    pub(crate) wiz_accent_input: Entity<TextInput>,
    pub(crate) wiz_program_input: Entity<TextInput>,
    pub(crate) wiz_config_dir_input: Entity<TextInput>,
    pub(crate) wiz_args_input: Entity<TextInput>,
    pub(crate) wiz_new_env_key_input: Entity<TextInput>,
    pub(crate) wiz_new_env_val_input: Entity<TextInput>,
    pub(crate) wiz_new_env_secret_input: Entity<TextInput>,
    pub(crate) provider_name_input: Entity<TextInput>,
    pub(crate) provider_base_url_input: Entity<TextInput>,
    pub(crate) provider_model_id_input: Entity<TextInput>,
    pub(crate) provider_secret_input: Entity<TextInput>,
    did_initial_probe: bool,
    _subscriptions: Vec<Subscription>,
}

impl LeverSettingsView {
    pub(crate) fn new(
        initial_state: LeverSettingsState,
        providers: crate::state::ProviderSettingsState,
        backend: Arc<dyn LeverBackend>,
        live_rx: Option<async_channel::Receiver<LiveEvent>>,
        project: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        window.set_window_title("Lever Settings");
        let palette = watch_user_palette(cx, |this: &mut Self, next_palette, cx| {
            this.set_palette(next_palette, cx);
        });
        sync_component_theme(palette, cx);
        let root_focus = cx.focus_handle();
        let sidebar_focus = std::array::from_fn(|_| cx.focus_handle().tab_stop(true));

        let name_input = make_input("Display name", "Harness name", 80, false, palette, cx);
        let accent_input = make_input("Accent colour", "#49D7E8", 16, true, palette, cx);
        let program_input = make_input("Program path", "Executable or command", 512, true, palette, cx);
        let config_dir_input = make_input("Config folder", "Default folder", 512, true, palette, cx);
        let args_input = make_input("Launch arguments", "No arguments", 512, true, palette, cx);
        let new_env_key_input = make_input("Variable name", "VARIABLE_NAME", 128, true, palette, cx);
        let new_env_val_input = make_input("Variable value", "Value", 512, true, palette, cx);
        let new_env_secret_input = make_masked_input("Secret value", 512, palette, cx);
        let edit_secret_input = make_masked_input("New secret value", 512, palette, cx);
        let home_address = make_input("Sharing address", "IP address and port", 128, true, palette, cx);
        let image_folder_input = make_input("Image folder path", "Absolute folder path", 4096, true, palette, cx);
        let action_name_input = make_input("Action name", "Build PDF", 1024, false, palette, cx);
        let action_command_input = make_input("Command", "make pdf", 64 * 1024, true, palette, cx);
        let project_folder_input = make_input("Project folder", "Absolute project folder", 4096, true, palette, cx);
        let new_model_id_input = make_input("Model ID", "provider/model-id", 160, true, palette, cx);
        let new_model_name_input = make_input("Model name", "Display name", 120, false, palette, cx);

        let wiz_name_input = make_input("Name", "e.g. Claude Work", 80, false, palette, cx);
        let wiz_id_input = make_input("ID", "e.g. claude-work", 64, true, palette, cx);
        let wiz_accent_input = make_input("Accent colour", "#49D7E8", 16, true, palette, cx);
        let wiz_program_input = make_input("Program path", "Executable or command", 512, true, palette, cx);
        let wiz_config_dir_input = make_input(
            "Config folder",
            &format!("~/{}/harnesses/work", crowbar_fs::PERSON_CONFIG_DIR),
            512,
            true,
            palette,
            cx,
        );
        let wiz_args_input = make_input("Launch arguments", "No arguments", 512, true, palette, cx);
        let wiz_new_env_key_input = make_input("Variable name", "VARIABLE_NAME", 128, true, palette, cx);
        let wiz_new_env_val_input = make_input("Variable value", "Value", 512, true, palette, cx);
        let wiz_new_env_secret_input = make_masked_input("Secret value", 512, palette, cx);
        let provider_name_input = make_input(
            "Provider name",
            "Display name",
            MAX_PROVIDER_NAME_CHARS * char::MAX.len_utf8(),
            false,
            palette,
            cx,
        );
        let provider_base_url_input = make_input("Base URL", "https://…", MAX_BASE_URL_BYTES, true, palette, cx);
        let provider_model_id_input = make_input(
            "Model ID",
            "Default Model",
            MAX_MODEL_ID_CHARS * char::MAX.len_utf8(),
            true,
            palette,
            cx,
        );
        let provider_secret_input = make_masked_input("Provider API key", MAX_PROVIDER_SECRET_BYTES, palette, cx);

        let mut subs = vec![cx.on_focus_lost(window, Self::restore_focus)];
        for entity in [
            name_input.clone(),
            accent_input.clone(),
            program_input.clone(),
            config_dir_input.clone(),
            args_input.clone(),
        ] {
            subs.push(cx.subscribe(&entity, |this, _, ev: &TextInputEvent, cx| {
                if matches!(ev, TextInputEvent::Changed) {
                    if this.pull_detail_inputs(cx) {
                        this.state.notice = None;
                    }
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
                    // Skip queued Changed events from programmatic set_text when w.id already matches.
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

        for input in [
            &new_env_key_input,
            &new_env_secret_input,
            &edit_secret_input,
            &project_folder_input,
            &image_folder_input,
            &new_model_id_input,
        ] {
            subs.push(cx.subscribe(input, |this, input, ev: &TextInputEvent, cx| {
                if matches!(ev, TextInputEvent::Changed) {
                    if !input.read(cx).is_empty() {
                        this.state.notice = None;
                    }
                    cx.notify();
                }
            }));
        }

        for input in [
            &provider_name_input,
            &provider_base_url_input,
            &provider_model_id_input,
            &provider_secret_input,
        ] {
            subs.push(cx.subscribe(input, |this, _, event: &TextInputEvent, cx| {
                if matches!(event, TextInputEvent::Changed) {
                    this.pull_provider_inputs(cx);
                }
            }));
        }

        for input in [
            &wiz_new_env_key_input,
            &wiz_new_env_val_input,
            &wiz_new_env_secret_input,
        ] {
            subs.push(cx.subscribe(input, |this, _, ev: &TextInputEvent, cx| {
                if matches!(ev, TextInputEvent::Changed)
                    && let Some(wizard) = this.state.add_wizard.as_mut()
                {
                    wizard.error = None;
                    cx.notify();
                }
            }));
        }

        for input in [&action_name_input, &action_command_input] {
            subs.push(cx.subscribe(input, |this, _, event: &TextInputEvent, cx| {
                if matches!(event, TextInputEvent::Changed) {
                    project_actions::pull_action_inputs(this, cx);
                }
            }));
        }

        if let Some(rx) = live_rx {
            cx.spawn(async move |this, cx| {
                while let Ok(event) = rx.recv().await {
                    let ok = this.update(cx, |this, cx| {
                        match event {
                            LiveEvent::Connected { status, snapshot } => {
                                this.instructions.update(cx, instructions::Instructions::reload);
                                this.saved_delegates.update(cx, instructions::Instructions::reload);
                                let diff = this.state.apply_connected(*status, *snapshot);
                                copies::refresh(this, cx);
                                if diff.selected_offer_stale && this.state.page != PageId::Projects {
                                    this.spawn_preload_selected_models(cx);
                                }
                                if this.state.page == PageId::Threads {
                                    this.spawn_preload_threads_page(cx);
                                }
                                if !this.did_initial_probe && this.state.page != PageId::Projects {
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
                                this.copies = copies::Copies::default();
                                this.providers.connected = false;
                                this.providers.secret_pending = false;
                                this.providers.secret_clear = false;
                                inputs::clear_entry(&this.provider_secret_input, cx);
                                this.projects.invalidate();
                                this.projects.actions.disconnected();
                                this.project_images = None;
                                this.open_dropdown = None;
                                this.sync_input_disabled(cx);
                            }
                            LiveEvent::Projects(result) => {
                                this.projects.replace(result);
                                this.projects.actions.refresh();
                            }
                            LiveEvent::Instances(snapshot) => {
                                if this.state.snapshot() != snapshot.as_ref() {
                                    this.projects.invalidate();
                                }
                                if this.open_dropdown == Some(Dropdown::CopyRetention)
                                    && (snapshot.settings_error.is_some()
                                        || snapshot.copy_retention != this.state.snapshot().copy_retention)
                                {
                                    this.open_dropdown = None;
                                }
                                let diff = this.state.apply_snapshot(*snapshot);
                                if diff.selected_offer_stale && this.state.page != PageId::Projects {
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
                            LiveEvent::Providers(snapshot) => {
                                this.apply_provider_update(*snapshot, cx);
                            }
                            LiveEvent::ProviderError(message) => {
                                this.providers.connected = false;
                                this.providers.error = Some(message);
                                this.providers.secret_pending = false;
                                inputs::clear_entry(&this.provider_secret_input, cx);
                                this.sync_provider_disabled(cx);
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

        let instructions = cx.new(|cx| instructions::Instructions::new(Arc::clone(&backend), palette, window, cx));
        let saved_delegates =
            cx.new(|cx| instructions::Instructions::library(Arc::clone(&backend), palette, window, cx));
        let mut view = Self {
            saved_delegates,
            state: initial_state,
            copies: copies::Copies::default(),
            providers,
            projects: Projects::new(project),
            access: None,
            project_images: None,
            instructions,
            paired_home: None,
            home_address,
            image_folder_input,
            action_name_input,
            action_command_input,
            browse: browse::Browse::default(),
            backend,
            palette,
            open_dropdown: None,
            detail: harnesses::Detail::Setup,
            editing: None,
            new_env_sensitive: false,
            wiz_new_env_sensitive: false,
            root_focus,
            menu_focus: cx.focus_handle(),
            before_confirm: None,
            sidebar_focus,
            focus_pool: RefCell::new(FocusPool::new()),
            reveal_moved_model: Cell::new(false),
            expanded_model_preferences: BTreeSet::new(),
            name_input,
            accent_input,
            program_input,
            config_dir_input,
            args_input,
            new_env_key_input,
            new_env_val_input,
            new_env_secret_input,
            edit_secret_input,
            project_limits_open: false,
            checking_folder: false,
            project_folder_input,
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
            provider_name_input,
            provider_base_url_input,
            provider_model_id_input,
            provider_secret_input,
            did_initial_probe: false,
            _subscriptions: subs,
        };
        copies::refresh(&mut view, cx);
        view.sync_provider_inputs(cx);
        view.sync_detail_inputs(cx);
        view.sync_wizard_inputs(cx);
        view.sync_input_disabled(cx);
        window.focus(&view.root_focus, cx);
        view
    }

    pub(crate) fn set_palette(&mut self, palette: UiPalette, cx: &mut Context<Self>) {
        self.palette = palette;
        sync_component_theme(palette, cx);
        self.sync_input_palettes(cx);
        self.instructions.update(cx, |page, cx| page.set_palette(palette, cx));
        self.saved_delegates
            .update(cx, |page, cx| page.set_palette(palette, cx));
        cx.notify();
    }

    fn follow_project(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.state.page == PageId::Projects && self.state.connected && self.projects.loaded {
            let project = self.projects.current();
            let harnesses = instructions::enabled_harnesses(self.state.snapshot());
            self.instructions
                .update(cx, |page, cx| page.show(project, harnesses, window, cx));
        }
    }

    pub(crate) fn toggle_dropdown(&mut self, which: Dropdown) {
        if self.open_dropdown == Some(which) {
            self.open_dropdown = None;
        } else {
            self.open_dropdown = Some(which);
        }
    }

    fn close_dropdown(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(menu) = self.open_dropdown.take() else {
            return false;
        };
        window.focus(&self.focus_for(menu.trigger(), cx), cx);
        true
    }

    fn restore_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.state.confirm.is_some() {
            window.focus(&self.focus_for("confirm-cancel", cx), cx);
            return;
        }
        match self.state.page {
            PageId::Threads if self.project_limits_open && self.state.connected => {
                window.focus(&self.project_folder_input.focus_handle(cx), cx);
            }
            PageId::Projects if self.projects.actions.saving => {}
            PageId::Harnesses if self.state.add_wizard.is_some() => self.focus_wizard(window, cx),
            PageId::Harnesses if self.state.selected_instance().is_some() => self.focus_detail(window, cx),
            page => {
                let index = PageId::ALL.iter().position(|p| *p == page).unwrap_or_default();
                window.focus(&self.sidebar_focus[index], cx);
            }
        }
    }

    fn focus_confirmation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(confirm) = self.state.confirm.as_ref() {
            if self.before_confirm.is_none() {
                self.before_confirm = Some(match (confirm, self.open_dropdown.take()) {
                    (_, Some(menu)) => self.focus_for(menu.trigger(), cx),
                    (PendingConfirm::Install { expected, .. }, None) => {
                        self.focus_for(format!("harness-install-{}", expected.id), cx)
                    }
                    _ => window.focused(cx).unwrap_or_else(|| self.root_focus.clone()),
                });
                window.focus(&self.focus_for("confirm-cancel", cx), cx);
            }
        } else if let Some(prior) = self.before_confirm.take()
            && (self.focus_for("confirm-cancel", cx).is_focused(window)
                || self.focus_for("confirm-accept", cx).is_focused(window))
        {
            window.focus(&prior, cx);
        }
    }

    fn focus_wizard(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(wizard) = self.state.add_wizard.as_ref() else {
            return;
        };
        let focus = match wizard.step {
            AddStep::Kind => self.focus_for(format!("add-kind-{}", wizard.kind.as_str()), cx),
            AddStep::Identity => self.wiz_name_input.focus_handle(cx),
            AddStep::Settings => self.wiz_program_input.focus_handle(cx),
        };
        window.focus(&focus, cx);
    }

    fn focus_harness(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.state.selected_id.as_deref() {
            window.focus(&self.focus_for(format!("harness-row-{id}"), cx), cx);
        } else {
            window.focus(&self.focus_for("harnesses-add-top", cx), cx);
        }
    }

    fn open_add_wizard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.state.request_start_add_wizard() {
            self.open_dropdown = None;
            self.discard_editor(cx);
            self.clear_wizard_entry(cx);
            self.sync_wizard_inputs(cx);
            self.focus_wizard(window, cx);
        }
    }

    fn cancel_wizard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.state.cancel_add_wizard();
        if self.state.page == PageId::Harnesses {
            if self.state.connected {
                window.focus(&self.focus_for("harnesses-add-top", cx), cx);
            } else {
                window.focus(&self.sidebar_focus[0], cx);
            }
        }
        self.clear_wizard_entry(cx);
        cx.notify();
    }

    pub(crate) fn action_cb<F>(&self, cx: &Context<Self>, f: F) -> impl Fn(&mut Window, &mut gpui::App) + 'static
    where
        F: Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    {
        let entity = cx.entity().downgrade();
        move |w, cx| {
            let _ = entity.update(cx, |this, cx| {
                if this.state.notice.take().is_some() {
                    cx.notify();
                }
                f(this, w, cx);
            });
        }
    }

    pub(crate) fn apply_provider_update(&mut self, status: CapabilityStatus, cx: &mut Context<Self>) {
        let previous = self.providers.draft_base.clone();
        self.providers.apply_status(status);
        self.refresh_project_images(cx);
        self.sync_provider_disabled(cx);
        if matches!(self.state.confirm, Some(PendingConfirm::RemoveProvider { .. }))
            && (previous != self.providers.draft_base || self.providers.locked())
        {
            self.state.confirm = None;
        }
        if !self.providers.draft_is_dirty() {
            self.sync_provider_inputs(cx);
        } else if !self.providers.secret_pending {
            inputs::clear_entry(&self.provider_secret_input, cx);
        }
    }

    fn open_provider(&mut self, target: ProviderDestination, window: &mut Window, cx: &mut Context<Self>) {
        if self.providers.draft_is_dirty() {
            self.state.confirm = Some(PendingConfirm::DiscardUnsavedProvider { target });
        } else {
            self.providers.navigate(target);
            self.sync_provider_inputs(cx);
            self.focus_provider(window, cx);
        }
        cx.notify();
    }

    pub(crate) fn request_close(&mut self, cx: &gpui::App) -> bool {
        self.state.request_close() && self.guard_provider_close() && self.guard_instructions_close(cx)
    }

    fn guard_instructions_close(&mut self, cx: &gpui::App) -> bool {
        let unsaved = self.instructions.read(cx).has_unsaved(cx) || self.saved_delegates.read(cx).has_unsaved(cx);
        if unsaved {
            self.state.confirm = Some(PendingConfirm::DiscardUnsavedClose);
        }
        !unsaved
    }

    pub(crate) fn handle_external_navigation(
        &mut self,
        request: crowbar_protocol::settings::ControlRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> crowbar_protocol::settings::ControlReply {
        use crowbar_protocol::settings::{ControlReply, ControlRequest, NavigateOutcome, parse_lever_settings_arg};

        let ControlRequest::Navigate { target, .. } = request;
        let parsed = match target.as_deref() {
            Some(raw) => match parse_lever_settings_arg(raw) {
                Some(destination) => Some(destination),
                None => {
                    return ControlReply::Error {
                        message: format!("Unknown Lever Settings page '{raw}'"),
                    };
                }
            },
            None => None,
        };

        window.activate_window();
        cx.activate(true);

        let Some(destination) = parsed else {
            cx.notify();
            return ControlReply::Ok {
                outcome: NavigateOutcome::Navigated,
            };
        };
        let next = PageId::from_protocol(destination.page);

        if self.paired_home.as_ref().is_some_and(paired_home::Session::saving) {
            return self.navigation_blocked("Wait for the definition to finish saving.", cx);
        }
        if next != self.state.page {
            if self.state.confirm.is_some() {
                self.restore_focus(window, cx);
                return ControlReply::Ok {
                    outcome: NavigateOutcome::BlockedByDraft,
                };
            }
            if self.providers.saving
                || self.projects.saving
                || self.projects.actions.saving
                || self.state.install.busy()
            {
                return self.navigation_blocked("Wait for the current operation to finish.", cx);
            }
            if self.providers.draft_is_dirty() {
                self.state.confirm = Some(PendingConfirm::DiscardUnsavedProvider {
                    target: destination
                        .project_id
                        .map_or(ProviderDestination::Page(next), ProviderDestination::Project),
                });
                cx.notify();
                return ControlReply::Ok {
                    outcome: NavigateOutcome::BlockedByDraft,
                };
            }
            if self.state.add_wizard.is_some() {
                return self.navigation_blocked("Finish adding the harness or cancel first.", cx);
            }
            if self.project_images.is_some() {
                return self.navigation_blocked("Finish editing project images first.", cx);
            }
            if self.editing.is_some() {
                return self.navigation_blocked("Finish editing the harness field first.", cx);
            }
            if self.state.page == PageId::Harnesses && self.state.draft_is_dirty() {
                if !self.state.connected {
                    return self.navigation_blocked("Reconnect to Lever to save your harness changes.", cx);
                }
                window.focus(&self.focus_for("detail-save", cx), cx);
                return self.navigation_blocked("Save or discard your harness changes first.", cx);
            }
            self.state.notice = None;
            self.state.set_page_local(next, self.backend.as_ref());
            if next == PageId::Projects
                && let Some(project_id) = destination.project_id
            {
                self.open_project(project_id);
            }
            self.finish_page_change(cx);
            self.restore_focus(window, cx);
            return ControlReply::Ok {
                outcome: NavigateOutcome::Navigated,
            };
        }

        if next == PageId::Projects
            && let Some(project_id) = destination.project_id
        {
            if self.projects.saving || self.project_images.is_some() {
                return self.navigation_blocked("Finish editing this project first.", cx);
            }
            if !self.open_project(project_id) {
                cx.notify();
                return ControlReply::Ok {
                    outcome: NavigateOutcome::BlockedByDraft,
                };
            }
            self.open_dropdown = None;
            self.paired_home = None;
        }
        cx.notify();
        ControlReply::Ok {
            outcome: NavigateOutcome::Navigated,
        }
    }

    fn navigation_blocked(
        &mut self,
        message: &str,
        cx: &mut Context<Self>,
    ) -> crowbar_protocol::settings::ControlReply {
        use crowbar_protocol::settings::{ControlReply, NavigateOutcome};
        self.state.notice = Some(message.into());
        cx.notify();
        ControlReply::Ok {
            outcome: NavigateOutcome::BlockedByDraft,
        }
    }

    fn guard_provider_close(&mut self) -> bool {
        if self.providers.saving || self.paired_home.as_ref().is_some_and(paired_home::Session::saving) {
            return false;
        }
        if self.projects.actions.saving {
            self.state.notice = Some(ACTION_SAVING.into());
            return false;
        }
        if self.providers.draft_is_dirty() || self.projects.actions.dirty() {
            self.state.confirm = Some(PendingConfirm::DiscardUnsavedClose);
            return false;
        }
        true
    }

    fn open_project(&mut self, id: String) -> bool {
        let opens = self.projects.selected.as_ref() == Some(&id) || !self.keeps_action_draft();
        if opens {
            self.projects.select(id);
        }
        opens
    }

    fn keeps_action_draft(&mut self) -> bool {
        if self.projects.actions.saving {
            self.state.notice = Some(ACTION_SAVING.into());
            return true;
        }
        if self.projects.actions.dirty() {
            self.state.notice = Some("Save or cancel the open action first.".into());
            return true;
        }
        false
    }

    fn accept_confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        match self.state.confirm.as_ref() {
            Some(PendingConfirm::DiscardUnsavedProvider { target }) => {
                let target = target.clone();
                self.state.confirm = None;
                match &target {
                    ProviderDestination::Page(page) => self.state.set_page_local(*page, self.backend.as_ref()),
                    ProviderDestination::Project(id) => {
                        self.state.set_page_local(PageId::Projects, self.backend.as_ref());
                        self.open_project(id.clone());
                    }
                    _ => {}
                }
                self.providers.navigate(target);
                true
            }
            Some(PendingConfirm::RemoveProvider { id, .. }) => {
                let id = id.clone();
                self.state.confirm = None;
                if !self.state.connected
                    || !self.providers.connected
                    || self.providers.locked()
                    || self.providers.selected_id.as_ref() != Some(&id)
                    || self.providers.draft_is_dirty()
                {
                    return false;
                }
                if let Some(expected) = self.providers.selected() {
                    providers::change_provider(self, window, cx, providers::Change::Remove, move |backend, _| {
                        backend.remove_provider(&expected)
                    });
                }
                false
            }
            _ => self.state.execute_confirm(self.backend.as_ref()),
        }
    }

    fn finish_page_change(&mut self, cx: &mut Context<Self>) {
        copies::refresh(self, cx);
        self.paired_home = None;
        self.project_images = None;
        self.open_dropdown = None;
        self.discard_editor(cx);
        inputs::clear_entry(&self.wiz_new_env_secret_input, cx);
        if self.state.page == PageId::Threads {
            self.spawn_preload_threads_page(cx);
        } else if self.state.page == PageId::Harnesses {
            self.spawn_preload_selected_models(cx);
            if !self.did_initial_probe {
                self.did_initial_probe = true;
                self.spawn_check_again(true, cx);
            }
        }
        self.sync_detail_inputs(cx);
        cx.notify();
    }

    fn on_next(&mut self, _: &Next, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(menu) = self.open_dropdown {
            if self.focus_for(menu.trigger(), cx).is_focused(window) {
                window.focus(&self.menu_focus, cx);
            }
            window.focus_next(cx);
            if self.menu_focus.contains_focused(window, cx) {
                return;
            }
            self.close_dropdown(window, cx);
        }
        window.focus_next(cx);
    }

    fn on_previous(&mut self, _: &Previous, window: &mut Window, cx: &mut Context<Self>) {
        if self.menu_focus.contains_focused(window, cx) {
            window.focus_prev(cx);
            if !self.menu_focus.contains_focused(window, cx) {
                self.close_dropdown(window, cx);
            }
            return;
        }
        self.open_dropdown = None;
        window.focus_prev(cx);
    }

    fn on_escape(&mut self, _: &Escape, window: &mut Window, cx: &mut Context<Self>) {
        if self.state.confirm.is_some() {
            self.state.cancel_confirm();
            cx.notify();
            return;
        }
        if self.close_dropdown(window, cx) {
            cx.notify();
            return;
        }
        if self.editing.is_some() {
            self.finish_editor(window, cx);
            cx.notify();
            return;
        }
        if self.paired_home.is_some() {
            self.back_from_home(window, cx);
            return;
        }
        if self.project_images.is_some() {
            self.close_project_images(window, cx);
            return;
        }
        let projects_shown = self.state.page == PageId::Projects && self.state.connected && self.projects.loaded;
        if projects_shown && self.projects.actions.form.is_some() {
            if self.keeps_action_draft() {
                cx.notify();
            } else {
                project_actions::close_action_form(self, window, cx);
            }
            return;
        }
        if self.state.page == PageId::Threads && std::mem::take(&mut self.project_limits_open) {
            self.state.notice = None;
            window.focus(&self.focus_for("project-limits", cx), cx);
            cx.notify();
            return;
        }
        if self.state.add_wizard.is_some() {
            self.cancel_wizard(window, cx);
            return;
        }
        if self.state.handle_escape() && self.guard_provider_close() && self.guard_instructions_close(cx) {
            self.clear_wizard_entry(cx);
            window.remove_window();
            cx.quit();
        } else {
            cx.notify();
        }
    }

    fn on_quit(&mut self, _: &Quit, window: &mut Window, cx: &mut Context<Self>) {
        if self.request_close(cx) {
            window.remove_window();
            cx.quit();
        } else {
            cx.notify();
        }
    }

    fn render_sidebar(&self, palette: UiPalette, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut nav = div()
            .id("settings-pages")
            .role(Role::TabList)
            .aria_label("Settings pages")
            .w((window.viewport_size().width * 0.17).clamp(palette.grow(136.), palette.grow(SIDEBAR_WIDTH)))
            .flex_none()
            .h_full()
            .bg(rgb(palette.surface))
            .px(px(12.0))
            .py(px(20.0))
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
                .h(palette.grow(36.))
                .px(px(8.0))
                .gap(px(8.))
                .rounded(px(8.0))
                .border_1()
                .border_color(gpui::transparent_black())
                .focus_visible(move |s| crowbar_ui::compact::focus_ring(s, palette))
                .when(active, |d| d.bg(gpui::rgba(palette.selection_bg())))
                .when(!active, |d| {
                    d.hover(move |s| s.bg(rgb(palette.surface_elevated)).text_color(rgb(palette.text)))
                })
                .flex()
                .items_center()
                .text_size(palette.interface.px(TEXT_BODY))
                .font_weight(if active {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::NORMAL
                })
                .text_color(rgb(if active { palette.text } else { palette.muted }))
                .cursor_pointer()
                .child(
                    match page {
                        PageId::Harnesses => icons::Icon::Harnesses,
                        PageId::Threads => icons::Icon::Threads,
                        PageId::Projects => icons::Icon::Projects,
                        PageId::General => icons::Icon::General,
                        PageId::Providers => icons::Icon::Providers,
                        PageId::Capabilities => icons::Icon::Capabilities,
                    }
                    .draw(16., if active { palette.signal_fg() } else { palette.muted }),
                )
                .child(div().min_w_0().truncate().child(label));
            nav = nav.child(attach_activation_custom_border(
                item,
                &focus,
                focused,
                true,
                false,
                self.action_cb(cx, move |this, _, cx| {
                    if this.state.page == page
                        || this.providers.saving
                        || this.paired_home.as_ref().is_some_and(paired_home::Session::saving)
                    {
                        return;
                    }
                    if this.providers.draft_is_dirty() {
                        this.state.confirm = Some(PendingConfirm::DiscardUnsavedProvider {
                            target: ProviderDestination::Page(page),
                        });
                        cx.notify();
                        return;
                    }
                    this.state.set_page_local(page, this.backend.as_ref());
                    this.finish_page_change(cx);
                }),
            ));
        }
        nav
    }

    fn render_error_band(&self, palette: UiPalette, window: &Window, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let (label, dismissible) = if let Some(err) = self.state.snapshot().settings_error.as_deref() {
            (format!("Settings file error: {err}"), false)
        } else if matches!(
            self.state.page,
            PageId::Providers | PageId::Capabilities | PageId::Projects
        ) && let Some(err) = &self.providers.error
        {
            (err.clone(), false)
        } else if let Some(err) = &self.state.refusal_error {
            (err.clone(), true)
        } else {
            let failure = self
                .state
                .install
                .failure()
                .filter(|_| self.state.selected_install_failure().is_none())?;
            (format!("{} was not installed.\n{}", failure.name, failure.detail), true)
        };
        let dismiss_focus = self.focus_for("error-band-dismiss", cx);
        let dismiss_focused = dismiss_focus.is_focused(window);

        Some(
            div()
                .w_full()
                .flex_none()
                .px(px(20.0))
                .py(px(8.0))
                .bg(rgb(palette.danger).opacity(0.1))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(icons::Icon::Warning.draw(18., palette.danger))
                .child(widgets::message("error-detail", label, palette.text, palette).flex_1())
                .when(dismissible, |d| {
                    d.child(ghost_action(
                        "error-band-dismiss",
                        "Dismiss",
                        false,
                        true,
                        WidgetCtx::new(&dismiss_focus, dismiss_focused, palette),
                        self.action_cb(cx, |this, _, cx| {
                            if this.state.refusal_error.take().is_none() {
                                this.state.install.dismiss_failure();
                            }
                            cx.notify();
                        }),
                    ))
                }),
        )
    }

    fn render_bottom_bar(
        &self,
        palette: UiPalette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Stateful<gpui::Div>> {
        if let Some(confirm) = self.state.confirm.as_ref() {
            let is_unsaved_close = matches!(
                confirm,
                PendingConfirm::DiscardUnsavedClose | PendingConfirm::StopInstallClose { .. }
            );
            let is_unsaved_switch = matches!(confirm, PendingConfirm::DiscardUnsavedSwitch { .. });
            let is_unsaved_add = matches!(confirm, PendingConfirm::DiscardUnsavedAdd);
            let is_unsaved_provider = matches!(confirm, PendingConfirm::DiscardUnsavedProvider { .. });
            let is_project_limit = matches!(confirm, PendingConfirm::RemoveProjectLimit(_));
            let is_local_discard = is_unsaved_close || is_unsaved_switch || is_unsaved_add || is_unsaved_provider;
            let (message, cancel_label, action_label, danger) = match confirm {
                PendingConfirm::RemoveProjectLimit(project) => (
                    format!(
                        "Remove the delegation limit on {}? Other limits still apply.",
                        project.folder
                    ),
                    "Cancel",
                    "Remove limit",
                    true,
                ),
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
                    {
                        let unsaved = [
                            (self.state.draft_is_dirty(), "harness"),
                            (self.providers.draft_is_dirty(), "Provider"),
                            (
                                self.instructions.read(cx).unsaved(DefinitionKind::Instruction, cx),
                                "instruction",
                            ),
                            (self.instructions.read(cx).unsaved(DefinitionKind::Skill, cx), "skill"),
                            (self.saved_delegates.read(cx).unsaved(DefinitionKind::Role, cx), "role"),
                            (self.saved_delegates.read(cx).unsaved(DefinitionKind::Team, cx), "team"),
                            (self.projects.actions.dirty(), "project action"),
                        ];
                        let names: Vec<_> = unsaved
                            .iter()
                            .filter(|(dirty, _)| *dirty)
                            .map(|(_, name)| *name)
                            .collect();
                        format!("You have unsaved {} edits.", joined(&names))
                    },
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
                PendingConfirm::DiscardUnsavedProvider { target } => (
                    match target {
                        ProviderDestination::Page(page) => format!("Discard Provider edits and open {}?", page.label()),
                        ProviderDestination::Project(_) => "Discard Provider edits and open the project?".into(),
                        ProviderDestination::New(kind) => format!("Discard Provider edits and add {}?", kind.label()),
                        ProviderDestination::Existing(_) => "Discard edits and open another Provider?".into(),
                        ProviderDestination::Discard => "Discard unsaved Provider edits?".into(),
                    },
                    "Keep editing",
                    "Discard edits",
                    true,
                ),
                PendingConfirm::RemoveProvider { name, .. } => {
                    (format!("Remove '{name}' and its API key?"), "Cancel", "Remove", true)
                }
                PendingConfirm::Install { .. } => return None,
                PendingConfirm::StopInstallClose { name } => (
                    if self.state.close_discards_edits()
                        || self.providers.draft_is_dirty()
                        || self.projects.actions.dirty()
                        || self.instructions.read(cx).has_unsaved(cx)
                        || self.saved_delegates.read(cx).has_unsaved(cx)
                    {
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
                    .id("confirm-settings")
                    .role(Role::AlertDialog)
                    .aria_label(message.clone())
                    .w_full()
                    .flex_none()
                    .px(px(20.0))
                    .py(px(10.0))
                    .bg(rgb(palette.surface))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .child(widgets::message("confirm-detail", message, palette.text, palette).flex_1())
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(ghost_action(
                                "confirm-cancel",
                                cancel_label,
                                false,
                                true,
                                WidgetCtx::new(&cancel_focus, cancel_focused, palette),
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
                                WidgetCtx::new(&accept_focus, accept_focused, palette),
                                self.action_cb(cx, move |this, w, cx| {
                                    if this.accept_confirm(w, cx) {
                                        if is_unsaved_close {
                                            w.remove_window();
                                            cx.quit();
                                            return;
                                        }
                                        this.open_dropdown = None;
                                        this.discard_editor(cx);
                                        if is_project_limit {
                                            w.focus(&this.focus_for("project-limits", cx), cx);
                                        } else if is_unsaved_add {
                                            this.sync_detail_inputs(cx);
                                            this.sync_wizard_inputs(cx);
                                            this.focus_wizard(w, cx);
                                        } else if is_unsaved_provider {
                                            this.sync_provider_inputs(cx);
                                            if this.state.page == PageId::Providers {
                                                this.focus_provider(w, cx);
                                            } else {
                                                this.finish_page_change(cx);
                                                this.restore_focus(w, cx);
                                            }
                                        } else {
                                            this.sync_detail_inputs(cx);
                                            this.focus_harness(w, cx);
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

        None
    }

    fn page_notice(&self, palette: UiPalette) -> Option<gpui::Div> {
        if self.state.confirm.is_some() || self.state.harness_notice().is_some() {
            return None;
        }
        let notice = self.state.notice.as_ref()?;
        Some(
            div()
                .w_full()
                .flex_none()
                .px(px(20.))
                .pb(px(12.))
                .flex()
                .justify_end()
                .items_center()
                .gap(px(6.))
                .when(notice.starts_with("Saved "), |row| {
                    row.child(icons::Icon::Check.draw(14., palette.success))
                })
                .child(widgets::message(
                    "notice-detail",
                    notice.clone(),
                    palette.muted,
                    palette,
                )),
        )
    }
}

impl Render for LeverSettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette;
        self.reconcile_editor(window, cx);
        harnesses::AccessEditor::load_instance_access(self, cx);
        project_actions::load_actions(self, window, cx);
        browse::leave(self);
        if self.paired_home.as_ref().is_some_and(|session| !session.current(self)) {
            self.paired_home = None;
        }
        self.follow_project(window, cx);
        self.focus_confirmation(window, cx);
        if self.state.page == PageId::Projects
            && self.state.connected
            && self.projects.current().is_some()
            && self.project_images.is_none()
            && self.paired_home.is_none()
            && self.root_focus.is_focused(window)
        {
            window.focus(&self.focus_for(Dropdown::Project.trigger(), cx), cx);
        }
        let page_title = self.state.page.label();
        let min_focus = self.focus_for("titlebar-minimize", cx);
        let max_focus = self.focus_for("titlebar-maximize", cx);
        let close_focus = self.focus_for("titlebar-close", cx);
        let on_close = self.action_cb(cx, |this, w, cx| this.on_quit(&Quit, w, cx));

        let breadcrumb = div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(
                div()
                    .text_size(palette.interface.px(TEXT_BODY))
                    .font_weight(FontWeight::NORMAL)
                    .text_color(rgb(palette.muted))
                    .child("Lever Settings"),
            )
            .child(
                div()
                    .text_size(palette.interface.px(TEXT_BODY))
                    .font_weight(FontWeight::NORMAL)
                    .text_color(rgb(palette.line))
                    .child("/"),
            )
            .child(
                div()
                    .text_size(palette.interface.px(TEXT_BODY))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(palette.text))
                    .child(page_title),
            );

        let topbar = titlebar(
            "",
            window_controls(palette, window, move |w, cx| on_close(w, cx)).focus_handles(
                Some(min_focus),
                Some(max_focus),
                Some(close_focus),
            ),
            palette,
        )
        .title_content(breadcrumb);

        let is_harnesses = self.state.page == PageId::Harnesses;
        let page_content: gpui::AnyElement = if let Some(session) = &self.paired_home {
            paired_home::render(self, session, window, cx).into_any_element()
        } else {
            match self.state.page {
                PageId::Harnesses => {
                    harnesses::render_harnesses(self, &self.state, palette, window, cx).into_any_element()
                }
                PageId::Threads => threads::render_threads(self, &self.state, palette, window, cx).into_any_element(),
                PageId::Projects => projects::render(self, window, cx).into_any_element(),
                PageId::General => general::render_general(self, &self.state, palette, window, cx).into_any_element(),
                PageId::Providers => providers::render(self, palette, window, cx).into_any_element(),
                PageId::Capabilities => capabilities::render(self, palette, window, cx).into_any_element(),
            }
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
            .text_size(palette.interface.px(16.))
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
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .flex()
                            .flex_col()
                            .child(if is_harnesses {
                                div()
                                    .id("lever-settings-harnesses-host")
                                    .flex()
                                    .justify_center()
                                    .flex_1()
                                    .min_w_0()
                                    .min_h_0()
                                    .w_full()
                                    .p(px(20.0))
                                    .child(page_content)
                            } else {
                                let region = if self.paired_home.as_ref().is_some_and(paired_home::Session::reading) {
                                    widgets::reading_region(palette, window, cx)
                                } else {
                                    widgets::scrollable(
                                        palette,
                                        format!(
                                            "lever-settings-{page_title}-{}",
                                            self.project_limits_open
                                                || self.project_images.is_some()
                                                || self.paired_home.is_some()
                                        ),
                                        window,
                                        cx,
                                    )
                                };
                                region
                                    .flex_1()
                                    .min_w_0()
                                    .min_h_0()
                                    .w_full()
                                    .flex()
                                    .flex_col()
                                    .items_center()
                                    .p(px(20.0))
                                    .child(page_content)
                            })
                            .children(self.page_notice(palette)),
                    ),
            )
            .when_some(self.render_error_band(palette, window, cx), gpui::ParentElement::child)
            .when_some(self.render_bottom_bar(palette, window, cx), gpui::ParentElement::child)
    }
}
