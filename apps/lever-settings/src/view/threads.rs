// SPDX-License-Identifier: MIT
//! The Threads page: harness instance, Model, effort, and mode that every new
//! thread starts on.

use crate::state::{LeverSettingsState, STARTING_MODES};
use crate::view::LeverSettingsView;
use crate::view::widgets::{choice_chip, disconnected_banner};
use crowbar_ui::{TEXT_SUPPORTING, TEXT_TITLE, UiPalette, card, section_header};
use gpui::{Context, FontWeight, IntoElement, Window, div, prelude::*, px, rgb};

pub fn render_threads(
    view: &LeverSettingsView,
    state: &LeverSettingsState,
    palette: UiPalette,
    _window: &mut Window,
    cx: &mut Context<LeverSettingsView>,
) -> impl IntoElement {
    let enabled = state.connected;
    let enabled_instances: Vec<_> = state.instances.iter().filter(|i| i.config.enabled).collect();
    let chosen_instance = state.new_thread.instance.clone();
    let chosen_model = state.new_thread.model.clone();
    let chosen_effort = state.new_thread.effort.clone();
    let chosen_mode = state.new_thread.mode.clone();

    // Models for the chosen harness (or first enabled harness when "Last picked" is active).
    let model_source_id = chosen_instance.as_deref();
    let models = model_source_id
        .and_then(|id| state.offers.get(id))
        .map(|o| o.models.as_slice())
        .unwrap_or(&[]);

    let efforts = chosen_instance
        .as_ref()
        .zip(chosen_model.as_ref())
        .and_then(|(inst, model)| state.efforts.get(&(inst.clone(), model.clone())))
        .map(Vec::as_slice)
        .unwrap_or(&[]);

    let last_pick_summary = match (state.last_pick.instance.as_deref(), state.last_pick.model.as_deref()) {
        (Some(inst), Some(model)) => format!("Last picked: {inst} · {model}"),
        (Some(inst), None) => format!("Last picked harness: {inst}"),
        (None, Some(model)) => format!("Last picked Model: {model}"),
        (None, None) => "With none set, a new thread starts on what you picked last.".into(),
    };

    let _ = view;

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(14.0))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(
                    div()
                        .text_size(px(TEXT_TITLE))
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(palette.text))
                        .child("Threads"),
                )
                .child(
                    div()
                        .text_size(px(TEXT_SUPPORTING))
                        .text_color(rgb(palette.muted))
                        .child(last_pick_summary),
                ),
        )
        .when(!state.connected, |d| {
            d.child(disconnected_banner(
                state
                    .connection_error
                    .as_deref()
                    .unwrap_or("Lever is not running. Changes are disabled until Lever starts."),
                palette,
            ))
        })
        // 1. Harness instance
        .child(
            card(palette)
                .child(section_header(
                    "Harness",
                    Some("Which harness a new thread starts on."),
                    palette,
                ))
                .child({
                    let mut row = div().flex().flex_wrap().gap(px(8.0)).child(choice_chip(
                        "threads-harness-last",
                        "Last picked",
                        palette,
                        chosen_instance.is_none(),
                        enabled,
                        cx.listener(|this, _, _, cx| {
                            this.state.set_new_thread_instance(None, this.backend.as_ref());
                            cx.notify();
                        }),
                    ));
                    for inst in &enabled_instances {
                        let id = inst.config.id.clone();
                        let active = chosen_instance.as_deref() == Some(id.as_str());
                        let chip_id = format!("threads-harness-{id}");
                        let label = inst.config.name.clone();
                        let id_click = id.clone();
                        row = row.child(choice_chip(
                            chip_id,
                            label,
                            palette,
                            active,
                            enabled,
                            cx.listener(move |this, _, _, cx| {
                                this.state
                                    .set_new_thread_instance(Some(id_click.clone()), this.backend.as_ref());
                                cx.notify();
                            }),
                        ));
                    }
                    row
                })
                .when(enabled_instances.is_empty() && state.connected, |c| {
                    c.child(
                        div()
                            .text_size(px(TEXT_SUPPORTING))
                            .text_color(rgb(palette.muted))
                            .child("No harness is switched on. Switch one on in Harnesses."),
                    )
                }),
        )
        // 2. Model
        .child(
            card(palette)
                .child(section_header(
                    "Model",
                    Some("Which Model a new thread starts with on that harness."),
                    palette,
                ))
                .child(if chosen_instance.is_none() {
                    div()
                        .text_size(px(TEXT_SUPPORTING))
                        .text_color(rgb(palette.muted))
                        .child("Choose a harness above to pin a starting Model, or leave both on Last picked.")
                } else {
                    let mut row = div().flex().flex_wrap().gap(px(8.0)).child(choice_chip(
                        "threads-model-last",
                        "Last picked",
                        palette,
                        chosen_model.is_none(),
                        enabled,
                        cx.listener(|this, _, _, cx| {
                            this.state.set_new_thread_model(None, this.backend.as_ref());
                            cx.notify();
                        }),
                    ));
                    for m in models {
                        let id = m.id.clone();
                        let active = chosen_model.as_deref() == Some(id.as_str());
                        let label = if m.starred {
                            format!("★ {}", m.name)
                        } else {
                            m.name.clone()
                        };
                        let chip_id = format!("threads-model-{}", id);
                        let id_click = id.clone();
                        row = row.child(choice_chip(
                            chip_id,
                            label,
                            palette,
                            active,
                            enabled,
                            cx.listener(move |this, _, _, cx| {
                                this.state
                                    .set_new_thread_model(Some(id_click.clone()), this.backend.as_ref());
                                cx.notify();
                            }),
                        ));
                    }
                    if models.is_empty() {
                        row = row.child(
                            div()
                                .text_size(px(TEXT_SUPPORTING))
                                .text_color(rgb(palette.muted))
                                .child("No Models reported yet for this harness."),
                        );
                    }
                    row
                }),
        )
        // 3. Effort
        .child(
            card(palette)
                .child(section_header(
                    "Effort",
                    Some("How hard the starting Model thinks, where it has levels."),
                    palette,
                ))
                .child(if chosen_instance.is_none() || chosen_model.is_none() {
                    div()
                        .text_size(px(TEXT_SUPPORTING))
                        .text_color(rgb(palette.muted))
                        .child("Choose a harness and Model above to pin an effort level.")
                } else {
                    let mut row = div().flex().flex_wrap().gap(px(8.0)).child(choice_chip(
                        "threads-effort-default",
                        "Default",
                        palette,
                        chosen_effort.is_none(),
                        enabled,
                        cx.listener(|this, _, _, cx| {
                            this.state.set_new_thread_effort(None, this.backend.as_ref());
                            cx.notify();
                        }),
                    ));
                    for level in efforts {
                        let id = level.id.clone();
                        let active = chosen_effort.as_deref() == Some(id.as_str());
                        let chip_id = format!("threads-effort-{id}");
                        let id_click = id.clone();
                        row = row.child(choice_chip(
                            chip_id,
                            level.name.clone(),
                            palette,
                            active,
                            enabled,
                            cx.listener(move |this, _, _, cx| {
                                this.state
                                    .set_new_thread_effort(Some(id_click.clone()), this.backend.as_ref());
                                cx.notify();
                            }),
                        ));
                    }
                    if efforts.is_empty() {
                        row = row.child(
                            div()
                                .text_size(px(TEXT_SUPPORTING))
                                .text_color(rgb(palette.muted))
                                .child("This Model has one effort level."),
                        );
                    }
                    row
                }),
        )
        // 4. Mode
        .child(
            card(palette)
                .child(section_header(
                    "Mode",
                    Some("How much the Agent asks before it acts in a new thread."),
                    palette,
                ))
                .child({
                    let mut row = div().flex().flex_wrap().gap(px(8.0));
                    let effective_mode = chosen_mode.as_deref().unwrap_or("ask-first");
                    for (mode_id, mode_label) in STARTING_MODES {
                        let active = effective_mode == *mode_id;
                        let id_owned = (*mode_id).to_string();
                        row = row.child(choice_chip(
                            format!("threads-mode-{mode_id}"),
                            *mode_label,
                            palette,
                            active,
                            enabled,
                            cx.listener(move |this, _, _, cx| {
                                this.state
                                    .set_new_thread_mode(Some(id_owned.clone()), this.backend.as_ref());
                                cx.notify();
                            }),
                        ));
                    }
                    row
                }),
        )
}
