// SPDX-License-Identifier: MIT
use crate::state::{LeverSettingsState, MODELS_FAILED, NO_MODELS};
use crate::view::icons::Icon;
use crate::view::widgets::{
    DISABLED_TEXT, WidgetCtx, attach_activation, ghost_action, ghost_icon_action, settings_row, subtle_button, switch,
};
use crate::view::{Editor, LeverSettingsView};
use crowbar_protocol::lever::HarnessInstanceStatus;
use crowbar_ui::{FONT_MONO, TEXT_BODY, TEXT_SECTION, TEXT_SUPPORTING, UiPalette};
use gpui::{Context, Div, FontWeight, Role, Window, div, prelude::*, px, rgb};

pub(super) fn render_models_section(
    view: &LeverSettingsView,
    state: &LeverSettingsState,
    inst: &HarnessInstanceStatus,
    palette: UiPalette,
    window: &mut Window,
    cx: &mut Context<LeverSettingsView>,
) -> (Div, Div) {
    let connected = state.connected;
    let id = inst.config.id.clone();
    let rows = state.resolved_models_for(&id);
    let automatic = state.chooses_own_model(&id);
    let can_choose = connected && !automatic;

    let hidden_count = rows.iter().filter(|r| r.hidden).count();
    let total = rows.len();
    let refreshing = state.offers.get(&id).is_some_and(|o| o.refreshing);
    let can_refresh = !refreshing && state.offers.contains_key(&id);
    let id_refresh = id.clone();
    let id_add = id.clone();
    let refresh_id = format!("models-refresh-{id}");
    let refresh_focus = view.focus_for(&refresh_id, cx);
    let refresh_focused = refresh_focus.is_focused(window);
    let toggle_add_focus = view.focus_for("models-toggle-add", cx);
    let toggle_add_focused = toggle_add_focus.is_focused(window);

    let adding = view.editor() == Some(&Editor::Model);
    let edit_action = |cx: &mut Context<LeverSettingsView>| {
        subtle_button(
            "models-toggle-add",
            if adding { "Cancel" } else { "Add Model" },
            total == 0 && !adding && !state.draft_is_dirty(),
            false,
            connected,
            WidgetCtx::new(&toggle_add_focus, toggle_add_focused, palette),
            view.action_cb(cx, |this, window, cx| {
                this.toggle_editor(Editor::Model, window, cx);
                cx.notify();
            }),
        )
    };

    let actions = div()
        .w_full()
        .pt(px(4.))
        .px(px(16.))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(palette.interface.px(TEXT_SECTION))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(palette.text))
                .child(if automatic {
                    "Harness default".into()
                } else if total == 0 && state.models_failed(&id) {
                    MODELS_FAILED.into()
                } else if total == 0 {
                    NO_MODELS.into()
                } else if hidden_count > 0 {
                    format!("{} shown · {hidden_count} hidden", total - hidden_count)
                } else {
                    format!("{total} shown")
                }),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(4.0))
                .child(ghost_action(
                    refresh_id,
                    if refreshing { "Refreshing…" } else { "Refresh" },
                    false,
                    can_refresh,
                    WidgetCtx::new(&refresh_focus, refresh_focused, palette),
                    view.action_cb(cx, move |this, _, cx| {
                        this.spawn_refresh_models(id_refresh.clone(), true, cx);
                    }),
                ))
                .when(!adding && !automatic, |row| row.child(edit_action(cx))),
        );

    let mut toolbar = div()
        .w_full()
        .flex_none()
        .flex()
        .flex_col()
        .child(actions)
        .when(!adding, |d| d.pb(px(8.)));
    if adding {
        let submit_focus = view.focus_for("models-add-submit", cx);
        let submit_focused = submit_focus.is_focused(window);
        toolbar = toolbar.child(
            div()
                .w_full()
                .px(px(16.))
                .py(px(8.0))
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(crate::view::widgets::input_field(view.new_model_id_input.clone()).flex_1())
                .child(crate::view::widgets::input_field(view.new_model_name_input.clone()).w(gpui::relative(0.28)))
                .child(edit_action(cx))
                .child(subtle_button(
                    "models-add-submit",
                    "Add",
                    true,
                    false,
                    connected && !view.new_model_id_input.read(cx).text().trim().is_empty(),
                    WidgetCtx::new(&submit_focus, submit_focused, palette),
                    view.action_cb(cx, move |this, window, cx| {
                        let mid = this.new_model_id_input.read(cx).text().to_string();
                        let name = this.new_model_name_input.read(cx).text().to_string();
                        if this.state.add_custom_model(&id_add, &mid, &name, this.backend.as_ref()) {
                            this.finish_editor(window, cx);
                        }
                        cx.notify();
                    }),
                )),
        );
    }

    let mut section = div()
        .w_full()
        .pt(px(4.))
        .flex()
        .flex_col()
        .child(model_preferences(view, state, inst, palette, window, cx));
    if total == 0 {
        let hint = state.empty_models_hint(inst);
        let setup = view.focus_for("models-open-setup", cx);
        let empty = section.child(
            div()
                .mx(px(16.))
                .mt(px(8.))
                .p(px(16.))
                .rounded(px(8.))
                .bg(rgb(palette.canvas))
                .flex()
                .flex_col()
                .items_start()
                .gap(px(12.))
                .text_size(palette.interface.px(TEXT_SUPPORTING))
                .text_color(rgb(palette.muted))
                .child(hint.text)
                .when(!adding && hint.open_setup, |d| {
                    d.child(ghost_action(
                        "models-open-setup",
                        "Open Setup",
                        false,
                        true,
                        WidgetCtx::new(&setup, setup.is_focused(window), palette),
                        view.action_cb(cx, |this, window, cx| {
                            this.detail = super::Detail::Setup;
                            this.focus_detail(window, cx);
                            cx.notify();
                        }),
                    ))
                }),
        );
        return (toolbar, empty);
    }

    section = section.child(
        div()
            .w_full()
            .px(px(16.))
            .pb(px(4.))
            .text_size(palette.interface.px(TEXT_SUPPORTING))
            .text_color(rgb(palette.muted))
            .child(if automatic {
                "This harness chooses its own Model. You can remove saved entries here."
            } else {
                "Point or Tab to the arrows. Click or press Space to reorder."
            }),
    );
    for (idx, row) in rows.into_iter().enumerate() {
        let mid = row.id.clone();
        let inst_star = id.clone();
        let inst_hide = id.clone();
        let inst_up = id.clone();
        let inst_down = id.clone();
        let inst_rm = id.clone();
        let mid_star = mid.clone();
        let mid_hide = mid.clone();
        let mid_up = mid.clone();
        let mid_down = mid.clone();
        let mid_rm = mid.clone();

        let star_id = format!("model-star-{mid}");
        let star_focus = view.focus_for(&star_id, cx);
        let star_focused = star_focus.is_focused(window);
        let up_id = format!("model-up-{mid}");
        let up_focus = view.focus_for(&up_id, cx);
        let up_focused = up_focus.is_focused(window);
        let down_id = format!("model-down-{mid}");
        let down_focus = view.focus_for(&down_id, cx);
        let down_focused = down_focus.is_focused(window);
        let vis_id = format!("model-vis-{mid}");
        let vis_focus = view.focus_for(&vis_id, cx);
        let vis_focused = vis_focus.is_focused(window);

        let star_btn = attach_activation(
            div()
                .id(star_id)
                .role(Role::Button)
                .aria_label(if row.starred {
                    format!("Unstar Model {mid}")
                } else {
                    format!("Star Model {mid}")
                })
                .tooltip(crate::view::widgets::tip(
                    if row.starred { "Unstar Model" } else { "Star Model" },
                    palette,
                ))
                .aria_toggled(if row.starred {
                    gpui::Toggled::True
                } else {
                    gpui::Toggled::False
                })
                .flex_none()
                .size(px(28.))
                .rounded(px(6.))
                .flex()
                .items_center()
                .justify_center()
                .when(can_choose, |d| {
                    d.cursor_pointer().hover(move |s| s.bg(rgb(palette.canvas)))
                })
                .child(Icon::Star(row.starred).draw(17., if row.starred { palette.accent } else { palette.muted })),
            &star_focus,
            star_focused,
            can_choose,
            false,
            palette,
            view.action_cb(cx, move |this, _, cx| {
                this.state
                    .toggle_model_starred(&inst_star, &mid_star, this.backend.as_ref());
                cx.notify();
            }),
        );

        let remove = row.added.then(|| {
            let key = format!("model-rm-{mid}");
            let focus = view.focus_for(&key, cx);
            (key, focus)
        });
        let focused = star_focused
            || up_focused
            || down_focused
            || vis_focused
            || remove.as_ref().is_some_and(|(_, focus)| focus.is_focused(window));
        let tools = div()
            .flex()
            .items_center()
            .gap(px(10.))
            .when(!focused && !automatic, |d| {
                d.opacity(0.).group_hover("model-row", |s| s.opacity(1.))
            })
            .when_some(remove, |d, (rm_id, rm_focus)| {
                let after_removal = if !automatic {
                    toggle_add_focus.clone()
                } else if can_refresh {
                    refresh_focus.clone()
                } else {
                    view.focus_for(&view.detail.tab_key(), cx)
                };
                let rm_focused = rm_focus.is_focused(window);
                d.child(
                    ghost_icon_action(
                        rm_id,
                        Icon::Close
                            .draw(16., if rm_focused { palette.danger } else { palette.muted })
                            .when(connected, |icon| {
                                icon.group_hover("remove-model", |s| s.text_color(rgb(palette.danger)))
                            }),
                        format!("Remove added Model {mid}"),
                        true,
                        connected,
                        WidgetCtx::new(&rm_focus, rm_focused, palette),
                        view.action_cb(cx, move |this, window, cx| {
                            if this.state.remove_custom_model(&inst_rm, &mid_rm, this.backend.as_ref()) {
                                window.focus(&after_removal, cx);
                            }
                            cx.notify();
                        }),
                    )
                    .size(px(28.))
                    .px_0()
                    .mr(px(2.))
                    .group("remove-model"),
                )
            })
            .child(
                div()
                    .flex()
                    .gap(px(2.))
                    .child(
                        ghost_icon_action(
                            up_id,
                            Icon::Earlier
                                .draw(15., if up_focused { palette.text } else { palette.muted })
                                .when(can_choose && idx > 0, |icon| {
                                    icon.group_hover("earlier", |s| s.text_color(rgb(palette.text)))
                                }),
                            format!("Move Model {mid} up"),
                            false,
                            can_choose && idx > 0,
                            WidgetCtx::new(&up_focus, up_focused, palette),
                            view.action_cb(cx, move |this, window, cx| {
                                if this.state.move_model(&inst_up, &mid_up, -1, this.backend.as_ref()) {
                                    this.reveal_moved_model.set(true);
                                    if idx == 1 {
                                        window.focus(&this.focus_for(&format!("model-down-{mid_up}"), cx), cx);
                                    }
                                }
                                cx.notify();
                            }),
                        )
                        .size(px(28.))
                        .px_0()
                        .group("earlier"),
                    )
                    .child(
                        ghost_icon_action(
                            down_id,
                            Icon::Later
                                .draw(15., if down_focused { palette.text } else { palette.muted })
                                .when(can_choose && idx + 1 < total, |icon| {
                                    icon.group_hover("later", |s| s.text_color(rgb(palette.text)))
                                }),
                            format!("Move Model {mid} down"),
                            false,
                            can_choose && idx + 1 < total,
                            WidgetCtx::new(&down_focus, down_focused, palette),
                            view.action_cb(cx, move |this, window, cx| {
                                if this.state.move_model(&inst_down, &mid_down, 1, this.backend.as_ref()) {
                                    this.reveal_moved_model.set(true);
                                    if idx + 2 == total {
                                        window.focus(&this.focus_for(&format!("model-up-{mid_down}"), cx), cx);
                                    }
                                }
                                cx.notify();
                            }),
                        )
                        .size(px(28.))
                        .px_0()
                        .group("later"),
                    ),
            );

        section = section.child(
            div()
                .w_full()
                .px(px(16.))
                .py(px(if window.viewport_size().height < px(700.) {
                    5.
                } else {
                    8.
                }))
                .group("model-row")
                .when(focused, |d| {
                    d.on_children_prepainted(|children, window, _| {
                        if let Some(name) = children.first() {
                            crate::view::widgets::reveal_on_focus(*name, window);
                        }
                    })
                })
                .line_height(palette.interface.line(18.))
                .rounded(px(8.))
                .hover(move |s| s.bg(rgb(palette.surface_elevated)))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(star_btn)
                        .child(
                            div()
                                .id(format!("model-name-{mid}"))
                                .tooltip(crate::view::widgets::tip(format!("{}\n{}", row.name, row.id), palette))
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(2.))
                                .child(
                                    div()
                                        .w_full()
                                        .text_size(palette.interface.px(TEXT_BODY))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(if row.hidden { palette.muted } else { palette.text }))
                                        .line_clamp(2)
                                        .text_ellipsis()
                                        .child(row.name),
                                )
                                .child(
                                    div()
                                        .w_full()
                                        .id(format!("model-id-{mid}"))
                                        .role(Role::Label)
                                        .aria_label(row.id.clone())
                                        .line_clamp(2)
                                        .text_ellipsis()
                                        .line_height(palette.mono.line(16.))
                                        .font_family(FONT_MONO)
                                        .text_size(palette.mono.px(TEXT_SUPPORTING))
                                        .text_color(rgb(palette.muted))
                                        .child(row.id),
                                ),
                        ),
                )
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .child(tools)
                        .child(switch(
                            vis_id,
                            format!("Show Model {mid_hide}"),
                            !row.hidden,
                            can_choose,
                            WidgetCtx::new(&vis_focus, vis_focused, palette),
                            view.action_cb(cx, move |this, _, cx| {
                                this.state
                                    .toggle_model_hidden(&inst_hide, &mid_hide, this.backend.as_ref());
                                cx.notify();
                            }),
                        )),
                ),
        );
    }

    (toolbar, section.pb(px(12.)))
}

fn model_preferences(
    view: &LeverSettingsView,
    state: &LeverSettingsState,
    inst: &HarnessInstanceStatus,
    palette: UiPalette,
    window: &mut Window,
    cx: &mut Context<LeverSettingsView>,
) -> Div {
    let config = &inst.config;
    let id = &config.id;
    let has_compaction = config.kind.native_background_compaction() || config.kind.idle_compaction();
    let label = if has_compaction {
        "Suggestions and compaction"
    } else {
        "Suggestions"
    };
    let on_off = |on| if on { "on" } else { "off" };
    let mut summary = format!("Suggestions {}", on_off(config.prompt_suggestions));
    if has_compaction {
        let mode = compaction_setting(inst).map_or("default", on_off);
        summary = format!("{summary} · Compaction {mode}");
    }
    let key = format!("model-preferences-{id}");
    let expanded = view.expanded_model_preferences.contains(id);
    let instance = id.clone();
    let focus = view.focus_for(&key, cx);
    let button = attach_activation(
        div()
            .id(key)
            .role(Role::Button)
            .aria_label(label)
            .aria_value(summary.clone())
            .aria_expanded(expanded)
            .h(palette.grow(28.))
            .min_w_0()
            .px(px(6.))
            .ml(px(10.))
            .rounded(px(6.))
            .flex()
            .items_center()
            .gap(px(6.))
            .text_size(palette.interface.px(TEXT_SUPPORTING))
            .text_color(rgb(palette.muted))
            .cursor_pointer()
            .hover(move |s| s.bg(rgb(palette.surface_elevated)).text_color(rgb(palette.text)))
            .child(Icon::Disclosure(expanded).draw(12., palette.muted))
            .child(div().min_w_0().truncate().child(summary)),
        &focus,
        focus.is_focused(window),
        true,
        false,
        palette,
        view.action_cb(cx, move |this, _, cx| {
            if !this.expanded_model_preferences.remove(&instance) {
                this.expanded_model_preferences.insert(instance.clone());
            }
            cx.notify();
        }),
    );
    let header = div()
        .w_full()
        .pr(px(16.))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.))
        .child(button)
        .when_some(toggle_all_models(view, state, id, palette, window, cx), Div::child);
    let mut section = div().w_full().flex().flex_col().mb(px(4.)).child(header);
    if !expanded {
        return section;
    }
    let enabled = state.connected && state.snapshot().settings_error.is_none();
    let suggestion_id = id.clone();
    let key = format!("harness-suggestions-{id}");
    let focus = view.focus_for(&key, cx);
    section = section.child(
        settings_row(
            "Suggest next message",
            Some("Show a prediction after a reply when supported. May use extra tokens."),
            switch(
                key,
                "Suggest next message",
                inst.config.prompt_suggestions,
                enabled,
                WidgetCtx::new(&focus, focus.is_focused(window), palette),
                view.action_cb(cx, move |this, _, cx| {
                    this.state.toggle_suggestions(&suggestion_id, this.backend.as_ref());
                    cx.notify();
                }),
            ),
            palette,
        )
        .pb(px(12.)),
    );
    if has_compaction {
        section = section.child(compaction_row(view, inst, enabled, palette, window, cx));
    }
    section
}

fn toggle_all_models(
    view: &LeverSettingsView,
    state: &LeverSettingsState,
    id: &str,
    palette: UiPalette,
    window: &Window,
    cx: &mut Context<LeverSettingsView>,
) -> Option<gpui::Stateful<Div>> {
    if state.chooses_own_model(id) {
        return None;
    }
    let hide = !state.all_listed_models_hidden(id)?;
    let (label, name) = if hide {
        ("Disable all", "Disable all listed Models")
    } else {
        ("Enable all", "Enable all listed Models")
    };
    let enabled = state.connected && state.snapshot().settings_error.is_none();
    let key = format!("models-toggle-all-{id}");
    let focus = view.focus_for(&key, cx);
    let instance = id.to_owned();
    Some(attach_activation(
        toggle_all_button(key, label, name, enabled, palette),
        &focus,
        focus.is_focused(window),
        enabled,
        false,
        palette,
        view.action_cb(cx, move |this, _, cx| {
            this.state
                .set_listed_models_hidden(&instance, hide, this.backend.as_ref());
            cx.notify();
        }),
    ))
}

fn toggle_all_button(
    key: String,
    label: &'static str,
    name: &'static str,
    enabled: bool,
    palette: UiPalette,
) -> gpui::Stateful<Div> {
    div()
        .id(key)
        .role(Role::Button)
        .aria_label(name)
        .flex_none()
        .h(palette.grow(28.))
        .px(px(8.))
        .rounded(px(6.))
        .flex()
        .items_center()
        .text_size(palette.interface.px(TEXT_SUPPORTING))
        .text_color(rgb(if enabled { palette.text } else { palette.muted }))
        .when(enabled, |d| {
            d.cursor_pointer().hover(move |s| s.bg(rgb(palette.surface_elevated)))
        })
        .when(!enabled, |d| d.opacity(DISABLED_TEXT))
        .child(label)
}

fn compaction_setting(inst: &HarnessInstanceStatus) -> Option<bool> {
    let config = &inst.config;
    config
        .background_compaction
        .or(config.kind.idle_compaction().then_some(false))
}

fn compaction_row(
    view: &LeverSettingsView,
    inst: &HarnessInstanceStatus,
    enabled: bool,
    palette: UiPalette,
    window: &Window,
    cx: &mut Context<LeverSettingsView>,
) -> Div {
    let config = &inst.config;
    let idle = config.kind.idle_compaction();
    let mut choices = div()
        .flex()
        .flex_none()
        .gap(px(2.))
        .p(px(2.))
        .rounded(px(8.))
        .bg(rgb(palette.canvas));
    for (label, value) in [("Default", None), ("On", Some(true)), ("Off", Some(false))] {
        if idle && value.is_none() {
            continue;
        }
        let selected = compaction_setting(inst) == value;
        let id = config.id.clone();
        let key = format!("harness-compaction-{id}-{label}");
        let focus = view.focus_for(&key, cx);
        choices = choices.child(attach_activation(
            compaction_choice(key, label, selected, enabled, palette),
            &focus,
            focus.is_focused(window),
            enabled,
            false,
            palette,
            view.action_cb(cx, move |this, _, cx| {
                this.state.set_compaction(&id, value, this.backend.as_ref());
                cx.notify();
            }),
        ));
    }
    settings_row(
        "Background compaction",
        config.kind.background_compaction_hint(),
        choices,
        palette,
    )
    .pt(px(4.))
    .pb(px(12.))
}

fn compaction_choice(
    key: String,
    label: &'static str,
    selected: bool,
    enabled: bool,
    palette: UiPalette,
) -> gpui::Stateful<Div> {
    div()
        .id(key)
        .role(Role::Button)
        .aria_label(format!("Background compaction {label}"))
        .aria_selected(selected)
        .h(palette.grow(28.))
        .px(px(8.))
        .rounded(px(6.))
        .flex()
        .items_center()
        .text_size(palette.interface.px(TEXT_SUPPORTING))
        .text_color(rgb(if selected { palette.text } else { palette.muted }))
        .when(selected, |d| {
            d.bg(gpui::rgba(palette.selection_bg()))
                .font_weight(FontWeight::SEMIBOLD)
        })
        .when(enabled, gpui::Styled::cursor_pointer)
        .when(enabled && !selected, |d| d.hover(move |s| s.bg(rgb(palette.surface))))
        .when(!enabled, |d| d.opacity(DISABLED_TEXT))
        .child(label)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabled_compaction_choices_remain_readable_on_the_segment_track() {
        use crowbar_ui::crowbar_theme::{builtin::builtin_themes, contrast_ratio};
        for theme in builtin_themes() {
            let p = UiPalette::from_theme(&theme);
            let mut button = compaction_choice("compaction-off".into(), "Off", false, false, p);
            let opacity = button.style().opacity.unwrap_or(1.);
            let text = u32::from(rgb(p.canvas).blend(rgb(p.muted).opacity(opacity))) >> 8;
            let ratio = contrast_ratio(text, p.canvas);
            assert!(ratio >= 4., "{} {ratio}", theme.id);
        }
    }

    #[test]
    fn disable_all_reads_differently_when_unavailable_and_stays_readable() {
        use crowbar_ui::crowbar_theme::{builtin::builtin_themes, contrast_ratio};
        for theme in builtin_themes() {
            let p = UiPalette::from_theme(&theme);
            let ink = |enabled| {
                let mut button = toggle_all_button("toggle".into(), "Disable all", "Disable all", enabled, p);
                let style = button.style();
                let color = gpui::Rgba::from(style.text.color.unwrap());
                u32::from(rgb(p.surface).blend(color.opacity(style.opacity.unwrap_or(1.)))) >> 8
            };
            let (on, off) = (ink(true), ink(false));
            assert_ne!(on, off, "{}", theme.id);
            let ratio = contrast_ratio(off, p.surface);
            assert!(ratio >= 4., "{} {ratio}", theme.id);
        }
    }
}
