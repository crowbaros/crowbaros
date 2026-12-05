// SPDX-License-Identifier: MIT
//! Root GPUI view for Lever Settings: fixed titlebar, 3-page sidebar,
//! scrolling page body, inline error band, status footer / inline confirm bar,
//! live Lever watcher, theme watcher, and keyboard / Escape handling.

pub mod general;
pub mod harnesses;
pub mod threads;
pub mod widgets;

use crate::backend::{LeverBackend, LiveEvent};
use crate::state::{LeverSettingsState, PageId, PendingConfirm};
use crowbar_ui::{
    ButtonVariant, FONT_UI, RADIUS_CONTROL, SIDEBAR_WIDTH, TEXT_BODY, TEXT_SUPPORTING, TextInput, TextInputEvent,
    UiPalette, confirm_bar, sidebar, status_footer, titlebar, watch_user_palette,
};
use gpui::{
    Context, Entity, FocusHandle, FontWeight, IntoElement, Role, Subscription, Window, actions, div, prelude::*, px,
    rgb,
};
use std::sync::Arc;
use widgets::page_button;

actions!(lever_settings, [Next, Previous, Escape, Quit]);

pub struct LeverSettingsView {
    pub state: LeverSettingsState,
    pub backend: Arc<dyn LeverBackend>,
    pub palette: UiPalette,
    root_focus: FocusHandle,
    close_focus: FocusHandle,
    sidebar_focus: [FocusHandle; PageId::ALL.len()],
    confirm_cancel_focus: FocusHandle,
    confirm_ok_focus: FocusHandle,
    // Detail inputs
    pub name_input: Entity<TextInput>,
    pub accent_input: Entity<TextInput>,
    pub program_input: Entity<TextInput>,
    pub config_dir_input: Entity<TextInput>,
    pub new_arg_input: Entity<TextInput>,
    pub new_env_key_input: Entity<TextInput>,
    pub new_env_val_input: Entity<TextInput>,
    pub new_model_id_input: Entity<TextInput>,
    pub new_model_name_input: Entity<TextInput>,
    pub new_model_provider_input: Entity<TextInput>,
    // Add-wizard inputs
    pub wiz_name_input: Entity<TextInput>,
    pub wiz_id_input: Entity<TextInput>,
    pub wiz_accent_input: Entity<TextInput>,
    pub wiz_program_input: Entity<TextInput>,
    pub wiz_config_dir_input: Entity<TextInput>,
    pub wiz_new_arg_input: Entity<TextInput>,
    pub wiz_new_env_key_input: Entity<TextInput>,
    pub wiz_new_env_val_input: Entity<TextInput>,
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
        let mut input = TextInput::new(placeholder, max_len, cx).with_submit_cancel_keys(false);
        input.set_monospace(mono);
        input.set_palette(palette);
        input
    })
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
        let close_focus = cx.focus_handle().tab_stop(true);
        let sidebar_focus = [
            cx.focus_handle().tab_stop(true),
            cx.focus_handle().tab_stop(true),
            cx.focus_handle().tab_stop(true),
        ];
        let confirm_cancel_focus = cx.focus_handle().tab_stop(true);
        let confirm_ok_focus = cx.focus_handle().tab_stop(true);

        let name_input = make_input("Harness name", 80, false, palette, cx);
        let accent_input = make_input("#49D7E8", 16, true, palette, cx);
        let program_input = make_input("/usr/local/bin/opencode", 512, true, palette, cx);
        let config_dir_input = make_input("Default config folder", 512, true, palette, cx);
        let new_arg_input = make_input("Argument (e.g. acp)", 256, true, palette, cx);
        let new_env_key_input = make_input("KEY", 128, true, palette, cx);
        let new_env_val_input = make_input("Value", 512, true, palette, cx);
        let new_model_id_input = make_input("provider/model-id", 160, true, palette, cx);
        let new_model_name_input = make_input("Display name", 120, false, palette, cx);
        let new_model_provider_input = make_input("Provider", 80, false, palette, cx);

        let wiz_name_input = make_input("e.g. Claude Work", 80, false, palette, cx);
        let wiz_id_input = make_input("e.g. claude-work", 64, true, palette, cx);
        let wiz_accent_input = make_input("#49D7E8", 16, true, palette, cx);
        let wiz_program_input = make_input("/usr/local/bin/opencode", 512, true, palette, cx);
        let wiz_config_dir_input = make_input("~/.config/crowbaros/harnesses/work", 512, true, palette, cx);
        let wiz_new_arg_input = make_input("Argument", 256, true, palette, cx);
        let wiz_new_env_key_input = make_input("KEY", 128, true, palette, cx);
        let wiz_new_env_val_input = make_input("Value", 512, true, palette, cx);

        let mut subs = Vec::new();
        for entity in [
            name_input.clone(),
            accent_input.clone(),
            program_input.clone(),
            config_dir_input.clone(),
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
                    w.set_name(text);
                    (!w.id_edited).then(|| (w.id.clone(), w.config_dir.clone()))
                } else {
                    None
                };
                if let Some((id, cfg)) = sync_id {
                    this.wiz_id_input.update(cx, |i, cx| i.set_text(id, cx));
                    this.wiz_config_dir_input.update(cx, |i, cx| i.set_text(cfg, cx));
                }
                cx.notify();
            }
        }));
        subs.push(cx.subscribe(&wiz_id_input, |this, entity, ev: &TextInputEvent, cx| {
            if matches!(ev, TextInputEvent::Changed) {
                let text = entity.read(cx).text().to_string();
                let cfg = if let Some(w) = this.state.add_wizard.as_mut() {
                    w.set_id(text);
                    Some(w.config_dir.clone())
                } else {
                    None
                };
                if let Some(cfg) = cfg {
                    this.wiz_config_dir_input.update(cx, |i, cx| i.set_text(cfg, cx));
                }
                cx.notify();
            }
        }));
        for entity in [
            wiz_accent_input.clone(),
            wiz_program_input.clone(),
            wiz_config_dir_input.clone(),
        ] {
            subs.push(cx.subscribe(&entity, |this, _, ev: &TextInputEvent, cx| {
                if matches!(ev, TextInputEvent::Changed) {
                    this.pull_wizard_inputs(cx);
                    cx.notify();
                }
            }));
        }

        // Watch Lever live events & drawer.json changes.
        if let Some(rx) = live_rx {
            cx.spawn(async move |this, cx| {
                while let Ok(event) = rx.recv().await {
                    let ok = this.update(cx, |this, cx| {
                        match event {
                            LiveEvent::Connected { status, snapshot } => {
                                this.state.apply_connected(*status, *snapshot);
                                this.state.preload_selected_models(this.backend.as_ref());
                                if this.state.page == PageId::Threads {
                                    this.state.preload_threads_data(this.backend.as_ref());
                                }
                                this.sync_detail_inputs(cx);
                                this.sync_input_disabled(cx);
                            }
                            LiveEvent::Disconnected(msg) => {
                                this.state.apply_disconnected(msg);
                                this.sync_input_disabled(cx);
                            }
                            LiveEvent::Instances(snapshot) => {
                                this.state.apply_snapshot(*snapshot);
                                this.sync_detail_inputs(cx);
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
            root_focus,
            close_focus,
            sidebar_focus,
            confirm_cancel_focus,
            confirm_ok_focus,
            name_input,
            accent_input,
            program_input,
            config_dir_input,
            new_arg_input,
            new_env_key_input,
            new_env_val_input,
            new_model_id_input,
            new_model_name_input,
            new_model_provider_input,
            wiz_name_input,
            wiz_id_input,
            wiz_accent_input,
            wiz_program_input,
            wiz_config_dir_input,
            wiz_new_arg_input,
            wiz_new_env_key_input,
            wiz_new_env_val_input,
            _subscriptions: subs,
        };
        view.sync_detail_inputs(cx);
        view.sync_wizard_inputs(cx);
        view.sync_input_disabled(cx);
        window.focus(&view.root_focus, cx);
        view
    }

    fn all_inputs(&self) -> [&Entity<TextInput>; 18] {
        [
            &self.name_input,
            &self.accent_input,
            &self.program_input,
            &self.config_dir_input,
            &self.new_arg_input,
            &self.new_env_key_input,
            &self.new_env_val_input,
            &self.new_model_id_input,
            &self.new_model_name_input,
            &self.new_model_provider_input,
            &self.wiz_name_input,
            &self.wiz_id_input,
            &self.wiz_accent_input,
            &self.wiz_program_input,
            &self.wiz_config_dir_input,
            &self.wiz_new_arg_input,
            &self.wiz_new_env_key_input,
            &self.wiz_new_env_val_input,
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

    pub fn sync_detail_inputs(&self, cx: &mut Context<Self>) {
        if let Some(d) = self.state.draft.as_ref() {
            let name = d.name.clone();
            let accent = d.accent.clone();
            let program = d.program.clone();
            let config_dir = d.config_dir.clone();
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
        }
    }

    pub fn pull_detail_inputs(&mut self, cx: &mut Context<Self>) {
        let name = self.name_input.read(cx).text().to_string();
        let accent = self.accent_input.read(cx).text().to_string();
        let program = self.program_input.read(cx).text().to_string();
        let config_dir = self.config_dir_input.read(cx).text().to_string();
        if let Some(d) = self.state.draft.as_mut() {
            d.name = name;
            d.accent = accent;
            d.program = program;
            d.config_dir = config_dir;
        }
    }

    pub fn sync_wizard_inputs(&self, cx: &mut Context<Self>) {
        if let Some(w) = self.state.add_wizard.as_ref() {
            let name = w.name.clone();
            let id = w.id.clone();
            let accent = w.accent.clone();
            let program = w.program.clone();
            let config_dir = w.config_dir.clone();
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
        }
    }

    pub fn pull_wizard_inputs(&mut self, cx: &mut Context<Self>) {
        let accent = self.wiz_accent_input.read(cx).text().to_string();
        let program = self.wiz_program_input.read(cx).text().to_string();
        let config_dir = self.wiz_config_dir_input.read(cx).text().to_string();
        if let Some(w) = self.state.add_wizard.as_mut() {
            w.accent = accent;
            w.program = program;
            w.config_dir = config_dir;
        }
    }

    fn on_next(&mut self, _: &Next, window: &mut Window, cx: &mut Context<Self>) {
        window.focus_next(cx);
    }

    fn on_previous(&mut self, _: &Previous, window: &mut Window, cx: &mut Context<Self>) {
        window.focus_prev(cx);
    }

    fn on_escape(&mut self, _: &Escape, window: &mut Window, cx: &mut Context<Self>) {
        if self.state.handle_escape() {
            window.remove_window();
            cx.quit();
        } else {
            cx.notify();
        }
    }

    fn on_quit(&mut self, _: &Quit, window: &mut Window, cx: &mut Context<Self>) {
        window.remove_window();
        cx.quit();
    }

    fn render_sidebar(&self, palette: UiPalette, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut nav = sidebar(SIDEBAR_WIDTH, palette);
        for (idx, page) in PageId::ALL.iter().copied().enumerate() {
            let active = self.state.page == page;
            let focus = self.sidebar_focus[idx].clone();
            let focused = focus.is_focused(window);
            let label = page.label();
            nav = nav.child(
                div()
                    .id(format!("sidebar-page-{label}"))
                    .track_focus(&focus)
                    .role(Role::Tab)
                    .aria_label(label)
                    .aria_selected(active)
                    .w_full()
                    .h(px(36.0))
                    .px(px(12.0))
                    .rounded(px(RADIUS_CONTROL))
                    .bg(rgb(if active {
                        palette.surface_elevated
                    } else {
                        palette.surface
                    }))
                    .border_2()
                    .border_color(rgb(if focused {
                        palette.focus
                    } else if active {
                        palette.line
                    } else {
                        palette.surface
                    }))
                    .when(focused, |d| d.border_dashed())
                    .flex()
                    .items_center()
                    .text_size(px(TEXT_BODY))
                    .font_weight(if active {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::NORMAL
                    })
                    .text_color(rgb(if active { palette.text } else { palette.muted }))
                    .cursor_pointer()
                    .hover(|s| s.opacity(0.88))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.state.set_page(page, this.backend.as_ref());
                        this.sync_detail_inputs(cx);
                        cx.notify();
                    }))
                    .child(label),
            );
        }
        nav
    }

    fn render_error_band(&self, palette: UiPalette, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let (label, dismissible) = if let Some(err) = self.state.settings_error.as_deref() {
            (format!("Settings file error: {err}"), false)
        } else {
            let err = self.state.refusal_error.as_deref()?;
            (err.to_string(), true)
        };

        Some(
            div()
                .w_full()
                .px(px(24.0))
                .py(px(10.0))
                .bg(rgb(palette.surface_elevated))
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
                    d.child(widgets::compact_button(
                        "error-band-dismiss",
                        "Dismiss",
                        palette,
                        ButtonVariant::Ghost,
                        true,
                        cx.listener(|this, _, _, cx| {
                            this.state.refusal_error = None;
                            cx.notify();
                        }),
                    ))
                }),
        )
    }

    fn render_footer(&self, palette: UiPalette, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(confirm) = self.state.confirm.as_ref() {
            let (message, action_label, variant) = match confirm {
                PendingConfirm::RemoveInstance { name, .. } => (
                    format!("Remove harness '{name}'? Existing threads stay readable."),
                    "Remove",
                    ButtonVariant::Danger,
                ),
                PendingConfirm::ResetInstance { name, .. } => (
                    format!("Reset '{name}' back to its default settings?"),
                    "Reset",
                    ButtonVariant::Primary,
                ),
            };
            let cancel_view = cx.entity().downgrade();
            let ok_view = cx.entity().downgrade();
            return confirm_bar(
                message,
                palette,
                page_button(
                    "confirm-cancel",
                    self.confirm_cancel_focus.clone(),
                    "Cancel",
                    palette,
                    window,
                    ButtonVariant::Secondary,
                    true,
                    move |_, cx| {
                        let _ = cancel_view.update(cx, |this, cx| {
                            this.state.cancel_confirm();
                            cx.notify();
                        });
                    },
                ),
                page_button(
                    "confirm-accept",
                    self.confirm_ok_focus.clone(),
                    action_label,
                    palette,
                    window,
                    variant,
                    self.state.connected,
                    move |_, cx| {
                        let _ = ok_view.update(cx, |this, cx| {
                            if this.state.execute_confirm(this.backend.as_ref()) {
                                this.sync_detail_inputs(cx);
                            }
                            cx.notify();
                        });
                    },
                ),
            );
        }

        let status_text = if !self.state.connected {
            "Lever stopped · read-only".to_string()
        } else if let Some(notice) = self.state.notice.as_deref() {
            notice.to_string()
        } else {
            "Changes save to Lever and apply without a restart. Press Esc to close.".to_string()
        };

        status_footer(status_text, palette)
    }
}

impl Render for LeverSettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette;
        let close_view = cx.entity().downgrade();
        let close_btn = page_button(
            "titlebar-close",
            self.close_focus.clone(),
            "Close",
            palette,
            window,
            ButtonVariant::Secondary,
            true,
            move |w, cx| {
                let _ = close_view.update(cx, |this, cx| this.on_quit(&Quit, w, cx));
            },
        )
        .h(px(30.0))
        .px(px(12.0));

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
            .child(titlebar("Lever Settings", close_btn, palette))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .child(self.render_sidebar(palette, window, cx))
                    .child(
                        div()
                            .id("lever-settings-scroll")
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .overflow_y_scroll()
                            .p(px(24.0))
                            .child(page_content),
                    ),
            )
            .when_some(self.render_error_band(palette, cx), |d, band| d.child(band))
            .child(self.render_footer(palette, window, cx))
    }
}
