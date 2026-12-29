// SPDX-License-Identifier: MIT
use super::models::render_models_section;
use super::{ColorStripSpec, Detail, render_inline_color_strip};
use crate::state::{LeverSettingsState, SensitiveVarState, sensitive_var_state};
use crate::view::browse::{PathField, path_field, path_problem};
use crate::view::icons::Icon;
use crate::view::widgets::{
    HarnessStatus, WidgetCtx, accent_u32, attach_activation_custom_border, ghost_action, ghost_icon_action,
    harness_icon, has_twin, settings_row, subtle_button, switch,
};
use crate::view::{Editor, LeverSettingsView};
use crowbar_protocol::lever::{HarnessInstanceStatus, InstanceState, SecretValue};
use crowbar_ui::{FONT_MONO, TEXT_BODY, TEXT_SECTION, TEXT_SUPPORTING, TEXT_TECHNICAL, UiPalette};
use gpui::{Context, Div, FontWeight, Role, Window, div, prelude::*, px, rgb};

pub(super) fn render_instance_detail(
    view: &LeverSettingsView,
    state: &LeverSettingsState,
    inst: &HarnessInstanceStatus,
    palette: UiPalette,
    window: &mut Window,
    cx: &mut Context<LeverSettingsView>,
) -> Div {
    let connected = state.connected;
    let id = inst.config.id.clone();
    let draft = state.draft.as_ref();
    let dirty = state.draft_is_dirty();
    let accent = draft.map_or(inst.config.accent.as_str(), |d| d.accent.as_str());
    let can_sign_in = connected && crate::state::can_sign_in(inst);
    let installing = state.install.running_for(&inst.config);
    let offer_install = installing.is_some() || crate::state::can_install(inst);
    let failure = state.selected_install_failure();
    let prompt = super::install::confirmation(view, palette, window, cx);
    let roomy = window.viewport_size().height
        >= px(if prompt.is_some() || failure.is_some() {
            800.
        } else {
            700.
        });
    let install_enabled = connected && !state.install.busy() && state.confirm.is_none();

    let id_sign_in = id.clone();

    let status = HarnessStatus::new(state, inst, palette);
    let title = div()
        .flex_none()
        .w_full()
        .px(px(16.))
        .flex()
        .items_center()
        .gap(px(8.))
        .child(
            harness_icon(
                inst.config.kind,
                accent,
                has_twin(inst, &state.snapshot().instances),
                28.,
                palette.surface,
                palette,
            )
            .mb_auto(),
        )
        .child(
            div()
                .id("instance-heading")
                .role(Role::Status)
                .aria_label(status.accessible.clone())
                .tooltip(crate::view::widgets::tip(status.accessible.clone(), palette))
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(
                    div()
                        .w_full()
                        .line_clamp(2)
                        .overflow_hidden()
                        .text_size(palette.interface.px(16.))
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(palette.text))
                        .child(inst.config.name.clone()),
                )
                .child(
                    status
                        .line(false, palette)
                        .gap(px(4.))
                        .when_some(inst.version.as_ref(), |d, v| {
                            d.child(
                                div()
                                    .flex_none()
                                    .max_w(palette.grow(96.))
                                    .truncate()
                                    .font_family(FONT_MONO)
                                    .text_size(palette.mono.px(TEXT_TECHNICAL))
                                    .text_color(rgb(palette.muted))
                                    .child(format!("· v{v}")),
                            )
                        }),
                ),
        )
        .when(installing.is_some(), |d| {
            d.child(Icon::progress(20., palette.signal_fg()))
        })
        .when(offer_install && installing.is_none() && prompt.is_none(), |d| {
            let install_id = format!("harness-install-{id}");
            let install_focus = view.focus_for(&install_id, cx);
            let install_focused = install_focus.is_focused(window);
            let id_install = id.clone();
            d.child(subtle_button(
                install_id,
                if failure.is_some() { "Retry install" } else { "Install" },
                !dirty,
                false,
                install_enabled,
                WidgetCtx::new(&install_focus, install_focused, palette),
                view.action_cb(cx, move |this, _, cx| {
                    this.spawn_request_install(id_install.clone(), cx);
                }),
            ))
        })
        .when(inst.config.kind.offers_signin() && !offer_install, |d| {
            let sign_id = format!("harness-sign-in-{id}");
            let sign_focus = view.focus_for(&sign_id, cx);
            let sign_focused = sign_focus.is_focused(window);
            d.child(
                subtle_button(
                    sign_id,
                    match inst.state {
                        InstanceState::SignedIn => "Sign in again",
                        InstanceState::Locked => "Account sign-in",
                        _ => "Sign in",
                    },
                    inst.state == crowbar_protocol::lever::InstanceState::NotSignedIn,
                    false,
                    can_sign_in,
                    WidgetCtx::new(&sign_focus, sign_focused, palette),
                    view.action_cb(cx, move |this, _, cx| {
                        this.spawn_sign_in(id_sign_in.clone(), cx);
                    }),
                )
                .px(px(6.)),
            )
        });
    let mut tabs = div()
        .id("harness-settings")
        .role(Role::TabList)
        .aria_label("Harness settings")
        .flex_none()
        .mx(px(16.))
        .mt(px(8.))
        .mb(px(4.))
        .flex()
        .items_center()
        .p(px(4.))
        .gap(px(4.))
        .rounded(px(10.))
        .bg(rgb(palette.canvas));
    for detail in [Detail::Setup, Detail::Models, Detail::Environment] {
        let label = detail.label();
        let active = view.detail == detail;
        let key = detail.tab_key();
        let focus = view.focus_for(&key, cx);
        let focused = focus.is_focused(window);
        let button = div()
            .id(key)
            .role(Role::Tab)
            .aria_label(label)
            .aria_selected(active)
            .h(palette.grow(30.))
            .flex_1()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(7.))
            .text_size(palette.interface.px(TEXT_BODY))
            .font_weight(if active {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::NORMAL
            })
            .text_color(rgb(if active { palette.text } else { palette.muted }))
            .cursor_pointer()
            .when(active, |d| d.bg(gpui::rgba(palette.selection_bg())))
            .when(!active, |d| d.hover(move |s| s.bg(rgb(palette.surface))))
            .when(detail == Detail::Models && status.models_need_attention, |d| {
                d.gap(px(6.))
                    .child(div().flex_none().size(px(6.)).rounded_full().bg(rgb(palette.warning)))
            })
            .child(label);
        tabs = tabs.child(crate::view::widgets::attach_activation(
            button,
            &focus,
            focused,
            true,
            false,
            palette,
            view.action_cb(cx, move |this, _, cx| {
                if this.detail != detail {
                    this.detail = detail;
                    this.discard_editor(cx);
                    cx.notify();
                }
            }),
        ));
    }

    let (toolbar, body) = match view.detail {
        Detail::Setup => (None, render_setup(view, state, inst, palette, roomy, window, cx)),
        Detail::Environment => (None, render_environment(view, state, inst, palette, window, cx)),
        Detail::Models => {
            let (header, list) = render_models_section(view, state, inst, palette, window, cx);
            (Some(header), list)
        }
    };
    let note = if let Some(run) = installing {
        run.latest.as_deref()
    } else {
        inst.state_detail.as_deref()
    };
    div()
        .w_full()
        .max_h(gpui::relative(1.))
        .rounded(px(crowbar_ui::RADIUS_CARD))
        .bg(rgb(palette.surface))
        .overflow_hidden()
        .pt(px(if roomy { 16. } else { 12. }))
        .pb(px(if view.detail == Detail::Models { 24. } else { 12. }))
        .flex()
        .flex_col()
        .child(title)
        .when_some(prompt, gpui::ParentElement::child)
        .when_some(failure, |d, f| {
            d.child(super::install::failure(view, f, palette, window, cx))
        })
        .when_some(note, |d, text| {
            let locked = installing.is_none() && inst.state == InstanceState::Locked;
            d.child(
                div()
                    .flex_none()
                    .mx(px(16.))
                    .mt(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .when(locked, |d| {
                        d.rounded(px(crowbar_ui::RADIUS_CONTROL))
                            .p(px(8.))
                            .bg(rgb(palette.warning).opacity(0.08))
                            .child(Icon::Warning.draw(16., palette.warning))
                    })
                    .child(
                        crate::view::widgets::message(
                            "instance-details",
                            text.to_string(),
                            if locked { palette.text } else { palette.muted },
                            palette,
                        )
                        .flex_1(),
                    ),
            )
        })
        .child(tabs)
        .children(toolbar)
        .child(crate::view::widgets::detail_scroll(
            palette,
            format!("instance-{}-{:?}", id, view.detail),
            body,
            view.reveal_moved_model.take(),
            window,
            cx,
        ))
        .when(view.detail == Detail::Setup || (dirty && connected), |panel| {
            panel.child(
                div()
                    .flex_none()
                    .flex()
                    .flex_wrap()
                    .w_full()
                    .items_center()
                    .gap(px(8.))
                    .px(px(16.))
                    .pt(px(if roomy { 20. } else { 8. }))
                    .when(view.detail == Detail::Setup, |footer| {
                        footer.child(setup_action(view, inst, palette, window, cx).ml(px(-9.)))
                    })
                    .when(dirty && connected, |footer| {
                        footer.child(
                            div()
                                .flex_1()
                                .min_w(palette.grow(40.))
                                .text_size(palette.interface.px(TEXT_SUPPORTING))
                                .text_color(rgb(palette.muted))
                                .flex()
                                .items_center()
                                .justify_end()
                                .id("unsaved-fields")
                                .role(Role::Status)
                                .aria_label("Unsaved fields")
                                .gap(px(6.))
                                .child(div().flex_none().size(px(6.)).rounded_full().bg(rgb(palette.warning)))
                                .child(div().min_w_0().truncate().child("Unsaved fields")),
                        )
                    })
                    .justify_between()
                    .when(connected, |footer| {
                        let discard_focus = view.focus_for("detail-discard", cx);
                        let save_focus = view.focus_for("detail-save", cx);
                        footer.child(
                            div()
                                .flex_none()
                                .ml_auto()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .when(dirty, |actions| {
                                    actions.child(ghost_action(
                                        "detail-discard",
                                        "Discard",
                                        false,
                                        true,
                                        WidgetCtx::new(&discard_focus, discard_focus.is_focused(window), palette),
                                        view.action_cb(cx, |this, window, cx| {
                                            this.state.discard_draft();
                                            this.sync_detail_inputs(cx);
                                            this.focus_detail(window, cx);
                                            cx.notify();
                                        }),
                                    ))
                                })
                                .child(subtle_button(
                                    "detail-save",
                                    "Save",
                                    true,
                                    false,
                                    dirty,
                                    WidgetCtx::new(&save_focus, save_focus.is_focused(window), palette),
                                    view.action_cb(cx, |this, window, cx| {
                                        this.pull_detail_inputs(cx);
                                        if this.state.save_draft(this.backend.as_ref()) {
                                            this.focus_detail(window, cx);
                                        }
                                        this.sync_detail_inputs(cx);
                                        cx.notify();
                                    }),
                                )),
                        )
                    }),
            )
        })
}

fn delegation_requirement(inst: &HarnessInstanceStatus) -> Option<&'static str> {
    let off = !inst.config.enabled || inst.state == InstanceState::Off;
    if !inst.installed || inst.state == InstanceState::NotInstalled {
        Some(if off {
            "Applies once installed and enabled."
        } else {
            "Applies after installation."
        })
    } else if off {
        Some("On when this harness is enabled.")
    } else {
        match inst.state {
            InstanceState::Locked => Some("On when the keyring is unlocked."),
            InstanceState::UnsupportedVersion => Some("On after a supported version is installed."),
            _ => None,
        }
    }
}

fn render_setup(
    view: &LeverSettingsView,
    state: &LeverSettingsState,
    inst: &HarnessInstanceStatus,
    palette: UiPalette,
    roomy: bool,
    window: &mut Window,
    cx: &mut Context<LeverSettingsView>,
) -> Div {
    let id = inst.config.id.clone();
    let connected = state.connected;
    let accent = state
        .draft
        .as_ref()
        .map_or(inst.config.accent.as_str(), |d| d.accent.as_str());
    let accent_color = accent_u32(accent, inst.config.kind);
    let mut pane = div()
        .w_full()
        .flex()
        .flex_col()
        .line_height(palette.interface.line(if roomy { 18. } else { 16. }));
    if let Some(text) = state.access_from_harness(&id) {
        pane = pane.child(
            crate::view::widgets::message("harness-access", text, palette.text, palette)
                .mx(px(16.))
                .mt(px(8.)),
        );
    }
    if let Some(editor) = &view.access {
        pane = pane.child(editor.render(view, window, cx));
    }
    let delegation_id = format!("harness-delegation-{id}");
    let delegation_focus = view.focus_for(&delegation_id, cx);
    let target = id.clone();
    let allowed = !state.snapshot().delegation.disabled.contains(&id);
    let requirement = if !allowed {
        None
    } else if state.install.running_for(&inst.config).is_some() {
        Some("Applies after installation.")
    } else {
        delegation_requirement(inst)
    };
    let delegation_enabled = connected && state.snapshot().settings_error.is_none();
    let has_hosted = inst.config.kind.supports_free_hosted_models();
    if delegation_enabled || (connected && has_hosted) {
        let caption = if delegation_enabled && has_hosted {
            "Switches save immediately. Use Save for text."
        } else {
            "This switch saves immediately. Use Save for text."
        };
        pane = pane.child(
            crate::view::widgets::message("switch-saving", caption.into(), palette.muted, palette)
                .mx(px(16.))
                .my(px(if roomy { 8. } else { 0. })),
        );
    }
    pane = pane.child(
        settings_row(
            "Allow delegation",
            Some(requirement.unwrap_or("Let other threads assign tasks here.")),
            switch(
                delegation_id,
                match requirement {
                    Some(note) => format!("Allow delegation to {}. {note}", inst.config.name),
                    None => format!("Allow delegation to {}", inst.config.name),
                },
                allowed,
                delegation_enabled,
                WidgetCtx::new(&delegation_focus, delegation_focus.is_focused(window), palette),
                view.action_cb(cx, move |this, _, cx| {
                    this.state.allow_delegation(&target, !allowed, this.backend.as_ref());
                    cx.notify();
                }),
            ),
            palette,
        )
        .py(px(4.0)),
    );

    if let Some(mode) = state.snapshot().new_thread.remembered_modes.get(&id) {
        let clear = format!("clear-access-{id}");
        let focus = view.focus_for(&clear, cx);
        let instance = id.clone();
        pane = pane.child(settings_row(
            "Access for new threads",
            Some(&crowbar_protocol::lever::full_mode_name(mode)),
            subtle_button(
                clear,
                "Clear",
                false,
                false,
                delegation_enabled,
                WidgetCtx::new(&focus, focus.is_focused(window), palette),
                view.action_cb(cx, move |this, _, cx| {
                    this.state.clear_remembered_mode(&instance, this.backend.as_ref());
                    cx.notify();
                }),
            ),
            palette,
        ));
    }
    if has_hosted {
        let id_free = id.clone();
        let free_on = inst.config.free_hosted_models;
        let free_id = format!("harness-free-models-{id}");
        let free_focus = view.focus_for(&free_id, cx);
        let free_focused = free_focus.is_focused(window);
        pane = pane.child(
            settings_row(
                "Free hosted Models",
                Some("Requests go to OpenCode’s makers."),
                switch(
                    free_id,
                    "OpenCode free hosted Models",
                    free_on,
                    connected,
                    WidgetCtx::new(&free_focus, free_focused, palette),
                    view.action_cb(cx, move |this, _, cx| {
                        if this
                            .state
                            .toggle_free_hosted_models(&id_free, !free_on, this.backend.as_ref())
                        {
                            this.spawn_refresh_models(id_free.clone(), false, cx);
                        }
                        cx.notify();
                    }),
                ),
                palette,
            )
            .py(px(4.)),
        );
    }

    let accent_trig_focus = view.focus_for("detail-accent-trigger", cx);
    let accent_trig_focused = accent_trig_focus.is_focused(window);
    let accent_trigger = attach_activation_custom_border(
        div()
            .id("detail-accent-trigger")
            .role(Role::Button)
            .aria_label("Choose accent colour")
            .tooltip(crate::view::widgets::tip("Choose accent colour", palette))
            .flex_none()
            .h(palette.grow(38.))
            .px(px(9.))
            .flex()
            .items_center()
            .gap(px(6.))
            .rounded(px(8.))
            .bg(rgb(palette.canvas))
            .child(
                div()
                    .size(px(18.))
                    .rounded_full()
                    .bg(rgb(accent_color))
                    .border_1()
                    .border_color(rgb(palette.line)),
            )
            .child(Icon::Expand(view.editor() == Some(&Editor::Accent)).draw(14., palette.muted))
            .border_1()
            .border_color(gpui::transparent_black())
            .when(view.editor() == Some(&Editor::Accent), |d| {
                d.border_color(rgb(palette.focus))
            })
            .focus_visible(move |s| crowbar_ui::compact::focus_ring(s, palette))
            .when(connected, |d| d.cursor_pointer().hover(|s| s.opacity(0.85))),
        &accent_trig_focus,
        accent_trig_focused,
        connected,
        false,
        view.action_cb(cx, |this, window, cx| {
            this.toggle_editor(Editor::Accent, window, cx);
            cx.notify();
        }),
    );
    pane = pane
        .child(
            div()
                .w_full()
                .px(px(16.0))
                .pt(px(if roomy { 20. } else { 8. }))
                .pb(px(if roomy { 8. } else { 0. }))
                .flex()
                .flex_col()
                .gap(px(if roomy { 6. } else { 2. }))
                .child(
                    div()
                        .text_size(palette.interface.px(TEXT_BODY))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(palette.text))
                        .child("Display name and colour"),
                )
                .child(
                    div().flex().items_center().gap(px(8.)).child(accent_trigger).child(
                        crate::view::widgets::input_field(view.name_input.clone())
                            .flex_1()
                            .min_w_0(),
                    ),
                ),
        )
        .when(view.editor() == Some(&Editor::Accent), |d| {
            d.child(
                render_inline_color_strip(
                    view,
                    ColorStripSpec {
                        id_prefix: "detail-accent",
                        current_hex: accent,
                        input: view.accent_input.clone(),
                        enabled: connected,
                    },
                    palette,
                    window,
                    cx,
                    |this, hex, window, cx| {
                        if this.state.set_draft_accent_and_save(hex, this.backend.as_ref()) {
                            this.accent_input.update(cx, |i, cx| {
                                if i.text() != hex {
                                    i.set_text(hex.to_string(), cx);
                                }
                            });
                            this.finish_editor(window, cx);
                        }
                        cx.notify();
                    },
                )
                .px(px(16.)),
            )
        });

    pane.child(
        runtime_fields(
            view,
            inst.config.kind,
            [PathField::Program, PathField::ConfigFolder],
            &view.args_input,
            palette,
            window,
            cx,
        )
        .px(px(16.))
        .when(roomy, |d| d.gap(px(8.))),
    )
}

pub(super) fn runtime_fields(
    view: &LeverSettingsView,
    kind: crowbar_protocol::lever::HarnessKind,
    [program, config]: [PathField; 2],
    args: &gpui::Entity<crowbar_ui::TextInput>,
    palette: UiPalette,
    window: &Window,
    cx: &mut Context<LeverSettingsView>,
) -> Div {
    let connected = view.state.connected;
    let mut path_row = |title, description, field| {
        flat_row(
            title,
            description,
            path_field(view, field, connected, palette, window, cx),
            palette,
        )
        .children(path_problem(view, field, palette, cx))
    };
    div()
        .flex()
        .flex_col()
        .w_full()
        .child(path_row("Program path", "Path or command.", program))
        .child(path_row(
            "Config folder",
            crate::state::config_folder_hint(kind),
            config,
        ))
        .child(flat_input_row(
            "Launch arguments",
            "Space-separated.",
            args.clone(),
            palette,
        ))
}

fn setup_action(
    view: &LeverSettingsView,
    inst: &HarnessInstanceStatus,
    palette: UiPalette,
    window: &Window,
    cx: &mut Context<LeverSettingsView>,
) -> gpui::Stateful<Div> {
    let id = &inst.config.id;
    let connected = view.state.connected;
    if inst.builtin {
        let reset_id = format!("harness-reset-{id}");
        let reset_focus = view.focus_for(&reset_id, cx);
        let reset_focused = reset_focus.is_focused(window);
        crate::view::widgets::named_action(
            reset_id,
            "Reset to defaults",
            format!("Reset {} to defaults", inst.config.name),
            false,
            connected,
            WidgetCtx::new(&reset_focus, reset_focused, palette),
            view.action_cb(cx, |this, _, cx| {
                this.state.request_reset_selected();
                cx.notify();
            }),
        )
    } else {
        let rm_id = format!("harness-remove-{id}");
        let rm_focus = view.focus_for(&rm_id, cx);
        let rm_focused = rm_focus.is_focused(window);
        ghost_action(
            rm_id,
            "Remove",
            true,
            connected,
            WidgetCtx::new(&rm_focus, rm_focused, palette),
            view.action_cb(cx, |this, _, cx| {
                this.state.request_remove_selected();
                cx.notify();
            }),
        )
    }
}

fn render_environment(
    view: &LeverSettingsView,
    state: &LeverSettingsState,
    inst: &HarnessInstanceStatus,
    palette: UiPalette,
    window: &Window,
    cx: &mut Context<LeverSettingsView>,
) -> Div {
    let connected = state.connected;
    let draft = state.draft.as_ref();
    let mut pane = div().w_full().flex().flex_col();
    let draft_env: Vec<(String, String)> = draft.map_or_else(
        || inst.config.env.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
        |d| d.env.clone(),
    );
    let sensitive_env = &inst.config.sensitive_env;

    pane = pane
        .child(
            div()
                .px(px(16.0))
                .pt(px(4.0))
                .pb(px(6.0))
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(palette.interface.px(TEXT_SECTION))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(palette.text))
                        .child("Variables"),
                )
                .child({
                    let toggle_env_focus = view.focus_for("detail-toggle-add-env", cx);
                    let toggle_env_focused = toggle_env_focus.is_focused(window);
                    ghost_action(
                        "detail-toggle-add-env",
                        if view.editor() == Some(&Editor::Variable) {
                            "Cancel"
                        } else {
                            "Add variable"
                        },
                        false,
                        connected,
                        WidgetCtx::new(&toggle_env_focus, toggle_env_focused, palette),
                        view.action_cb(cx, |this, window, cx| {
                            this.toggle_editor(Editor::Variable, window, cx);
                            cx.notify();
                        }),
                    )
                }),
        )
        .when(
            draft_env.is_empty() && sensitive_env.is_empty() && view.editor() != Some(&Editor::Variable),
            |d| {
                d.child(
                    div()
                        .px(px(16.0))
                        .py(px(6.0))
                        .text_size(palette.interface.px(TEXT_SUPPORTING))
                        .text_color(rgb(palette.muted))
                        .child("No environment variables set."),
                )
            },
        );

    if view.editor() == Some(&Editor::Variable) {
        pane = pane.child(super::variables::entry(
            view,
            super::variables::Target::Instance,
            palette,
            window,
            cx,
        ));
    }

    for (idx, (k, v)) in draft_env.iter().enumerate() {
        let rm_env_id = format!("detail-rm-env-{idx}");
        let rm_env_focus = view.focus_for(&rm_env_id, cx);
        let rm_env_focused = rm_env_focus.is_focused(window);
        let key_to_remove = k.clone();
        pane = pane.child(
            div()
                .w_full()
                .px(px(16.0))
                .py(px(6.0))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(super::variables::plain(k, v, palette))
                .child(ghost_icon_action(
                    rm_env_id,
                    Icon::Close.draw(16., palette.muted),
                    format!("Remove environment variable {k}"),
                    false,
                    connected,
                    WidgetCtx::new(&rm_env_focus, rm_env_focused, palette),
                    view.action_cb(cx, move |this, window, cx| {
                        if this.state.remove_env_var(&key_to_remove, this.backend.as_ref()) {
                            window.focus(&this.focus_for("detail-toggle-add-env", cx), cx);
                        }
                        cx.notify();
                    }),
                )),
        );
    }

    for (idx, key) in sensitive_env.iter().enumerate() {
        let var_state = sensitive_var_state(inst, key);
        let is_locked = var_state == SensitiveVarState::Locked;
        let is_editing = matches!(view.editor(),Some(Editor::Replace(k)) if k==key);
        let dot_color = match var_state {
            SensitiveVarState::Set => palette.success,
            SensitiveVarState::NotSet => palette.muted,
            SensitiveVarState::Locked => palette.warning,
        };
        let label_color = match var_state {
            SensitiveVarState::Set | SensitiveVarState::NotSet => palette.muted,
            SensitiveVarState::Locked => palette.warning,
        };
        let edit_btn_id = format!("detail-edit-secret-{idx}");
        let edit_btn_focus = view.focus_for(&edit_btn_id, cx);
        let edit_btn_focused = edit_btn_focus.is_focused(window);
        let rm_sec_id = format!("detail-rm-secret-{idx}");
        let rm_sec_focus = view.focus_for(&rm_sec_id, cx);
        let rm_sec_focused = rm_sec_focus.is_focused(window);
        let key_for_edit = key.clone();
        let key_for_remove = key.clone();
        let (label, name) = if is_editing {
            ("Cancel", format!("Cancel editing {key}"))
        } else if var_state == SensitiveVarState::Set {
            ("Replace", format!("Replace {key}"))
        } else {
            ("Set", format!("Set {key}"))
        };
        let edit = crate::view::widgets::named_action(
            edit_btn_id,
            label,
            name,
            false,
            connected,
            WidgetCtx::new(&edit_btn_focus, edit_btn_focused, palette),
            view.action_cb(cx, move |this, window, cx| {
                this.toggle_editor(Editor::Replace(key_for_edit.clone()), window, cx);
                cx.notify();
            }),
        );
        let (action, cancel) = if is_editing {
            (None, Some(edit))
        } else {
            (Some(edit), None)
        };

        pane = pane.child(
            div()
                .w_full()
                .px(px(16.0))
                .py(px(6.0))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(
                    super::variables::variable(key, palette).child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(div().size(px(6.)).rounded_full().bg(rgb(dot_color)))
                            .child(
                                div()
                                    .text_size(palette.interface.px(TEXT_SUPPORTING))
                                    .text_color(rgb(label_color))
                                    .child(var_state.label()),
                            ),
                    ),
                )
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .when(!is_locked, |d| d.children(action))
                        .when(!is_editing, |d| {
                            d.child(ghost_icon_action(
                                rm_sec_id,
                                Icon::Close.draw(16., palette.muted),
                                format!("Remove sensitive variable {key}"),
                                false,
                                connected && !is_locked,
                                WidgetCtx::new(&rm_sec_focus, rm_sec_focused, palette),
                                view.action_cb(cx, move |this, window, cx| {
                                    if this.state.remove_sensitive_env(&key_for_remove, this.backend.as_ref()) {
                                        window.focus(&this.focus_for("detail-toggle-add-env", cx), cx);
                                    }
                                    cx.notify();
                                }),
                            ))
                        }),
                ),
        );

        if let Some(cancel) = cancel {
            let save_sec_id = format!("detail-save-secret-{idx}");
            let save_sec_focus = view.focus_for(&save_sec_id, cx);
            let save_sec_focused = save_sec_focus.is_focused(window);
            let key_for_save = key.clone();
            pane = pane.child(
                div()
                    .w_full()
                    .px(px(16.0))
                    .pb(px(8.0))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        crate::view::widgets::input_field(view.edit_secret_input.clone())
                            .flex_1()
                            .min_w_0(),
                    )
                    .child(cancel)
                    .child(subtle_button(
                        save_sec_id,
                        "Save secret",
                        true,
                        false,
                        connected && !view.edit_secret_input.read(cx).is_empty(),
                        WidgetCtx::new(&save_sec_focus, save_sec_focused, palette),
                        view.action_cb(cx, move |this, window, cx| {
                            let val = SecretValue::new(this.edit_secret_input.read(cx).text().to_string());
                            if this.state.set_sensitive_env(&key_for_save, val, this.backend.as_ref()) {
                                this.finish_editor(window, cx);
                            }
                            cx.notify();
                        }),
                    )),
            );
        }
    }

    pane
}

pub(super) fn flat_input_row(
    title: &str,
    description: &str,
    input: gpui::Entity<crowbar_ui::TextInput>,
    palette: UiPalette,
) -> Div {
    flat_row(title, description, crate::view::widgets::input_field(input), palette)
}

fn flat_row(title: &str, description: &str, control: Div, palette: UiPalette) -> Div {
    div()
        .w_full()
        .pt(px(8.))
        .flex()
        .flex_col()
        .gap(px(2.))
        .child(
            div()
                .min_w_0()
                .flex()
                .flex_wrap()
                .items_baseline()
                .gap(px(8.))
                .child(
                    div()
                        .text_size(palette.interface.px(TEXT_BODY))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(palette.text))
                        .child(title.to_string()),
                )
                .child(
                    div()
                        .text_size(palette.interface.px(TEXT_SUPPORTING))
                        .text_color(rgb(palette.muted))
                        .child(description.to_string()),
                ),
        )
        .child(control.w_full())
}
