// SPDX-License-Identifier: MIT
//! The Threads page: quiet grouped lists with horizontal rows and select
//! menus. New threads: harness, Model, effort, and starting mode. Titles: the
//! harness and Model that write a thread's title.

use crate::state::{LeverSettingsState, STARTING_MODES};
use crate::view::widgets::{
    disconnected_notice, dropdown_box, dropdown_wrap, hairline, select_option, select_trigger, settings_group,
    settings_row,
};
use crate::view::{Dropdown, LeverSettingsView};
use crowbar_ipc::protocol::{HarnessKind, InstanceState};
use crowbar_ui::{TEXT_SECTION, TEXT_SUPPORTING, UiPalette};
use gpui::{Context, FontWeight, IntoElement, Window, div, prelude::*, px, rgb};

/// The Titles harness picker's first choice: no instance is set.
const TITLES_OWN_HARNESS: &str = "The thread's own harness";
const TITLES_SUPPORTING: &str = "The harness and Model that write a thread's title: a new thread's first title where \
                                 its harness writes none, and any thread's when you pick Regenerate title.";

pub fn render_threads(
    view: &LeverSettingsView,
    state: &LeverSettingsState,
    palette: UiPalette,
    window: &mut Window,
    cx: &mut Context<LeverSettingsView>,
) -> impl IntoElement {
    let enabled = state.connected;
    let enabled_instances: Vec<_> = state.instances.iter().filter(|i| i.config.enabled).collect();
    let chosen_instance = state.new_thread.instance.clone();
    let chosen_model = state.new_thread.model.clone();
    let chosen_effort = state.new_thread.effort.clone();
    let chosen_mode = state.new_thread.mode.clone();

    let harness_label = chosen_instance
        .as_deref()
        .and_then(|id| state.instance(id).map(|i| i.config.name.clone()))
        .or_else(|| chosen_instance.clone())
        .unwrap_or_else(|| "Last picked".into());

    // Use live resolved Models and exclude hidden ones so external edits to
    // lever.json (order, starred, hidden, added) reflect here immediately.
    let models: Vec<_> = chosen_instance
        .as_deref()
        .map(|id| {
            state
                .resolved_models_for(id)
                .into_iter()
                .filter(|m| !m.hidden)
                .collect()
        })
        .unwrap_or_default();

    let model_label = chosen_model
        .as_deref()
        .map(|id| {
            models
                .iter()
                .find(|m| m.id == id)
                .map(|m| {
                    if m.starred {
                        format!("★ {}", m.name)
                    } else {
                        m.name.clone()
                    }
                })
                .unwrap_or_else(|| id.to_string())
        })
        .unwrap_or_else(|| "Last picked".into());

    let efforts = chosen_instance
        .as_ref()
        .zip(chosen_model.as_ref())
        .and_then(|(inst, model)| state.efforts.get(&(inst.clone(), model.clone())))
        .map(Vec::as_slice)
        .unwrap_or(&[]);

    let effort_label = chosen_effort
        .as_deref()
        .map(|id| {
            efforts
                .iter()
                .find(|e| e.id == id)
                .map(|e| e.name.clone())
                .unwrap_or_else(|| id.to_string())
        })
        .unwrap_or_else(|| "Default".into());

    let last_pick_inst_name = state
        .last_pick
        .instance
        .as_deref()
        .map(|id| state.instance(id).map(|i| i.config.name.as_str()).unwrap_or(id));
    let last_pick_note = match (last_pick_inst_name, state.last_pick.model.as_deref()) {
        (Some(inst), Some(model)) => {
            format!("When left on Last picked, new threads currently start on {inst} · {model}.")
        }
        (Some(inst), None) => format!("When left on Last picked, new threads currently start on {inst}."),
        _ => "When left on Last picked, a new thread starts on what you picked last.".into(),
    };

    let open = view.open_dropdown;
    let effective_mode = chosen_mode.as_deref().unwrap_or("ask-first");

    let harness_focus = view.focus_for("threads-harness-select", cx);
    let harness_focused = harness_focus.is_focused(window);
    let mut group = settings_group(palette)
        // Row 1: Harness
        .child(settings_row(
            "Harness",
            Some("Which harness a new thread starts on."),
            select_trigger(
                "threads-harness-select",
                "Default harness for new threads",
                harness_label,
                open == Some(Dropdown::ThreadsHarness),
                enabled,
                &harness_focus,
                harness_focused,
                palette,
                view.action_cb(cx, |this, _, cx| {
                    this.toggle_dropdown(Dropdown::ThreadsHarness);
                    cx.notify();
                }),
            ),
            palette,
        ));

    if open == Some(Dropdown::ThreadsHarness) && enabled {
        let last_focus = view.focus_for("threads-harness-opt-last", cx);
        let last_focused = last_focus.is_focused(window);
        let mut opts = dropdown_box(palette).child(select_option(
            "threads-harness-opt-last",
            "Last picked",
            chosen_instance.is_none(),
            &last_focus,
            last_focused,
            palette,
            view.action_cb(cx, |this, _, cx| {
                this.open_dropdown = None;
                this.state.set_new_thread_instance(None, this.backend.as_ref());
                cx.notify();
            }),
        ));
        for inst in &enabled_instances {
            let id = inst.config.id.clone();
            let active = chosen_instance.as_deref() == Some(id.as_str());
            let opt_id = format!("threads-harness-opt-{id}");
            let opt_focus = view.focus_for(&opt_id, cx);
            let opt_focused = opt_focus.is_focused(window);
            let id_click = id.clone();
            opts = opts.child(select_option(
                opt_id,
                inst.config.name.clone(),
                active,
                &opt_focus,
                opt_focused,
                palette,
                view.action_cb(cx, move |this, _, cx| {
                    this.open_dropdown = None;
                    if this
                        .state
                        .set_new_thread_instance(Some(id_click.clone()), this.backend.as_ref())
                    {
                        this.spawn_preload_threads_data(cx);
                    }
                    cx.notify();
                }),
            ));
        }
        group = group.child(dropdown_wrap(opts));
    }

    // Row 2: Model
    let model_enabled = enabled && chosen_instance.is_some();
    let model_focus = view.focus_for("threads-model-select", cx);
    let model_focused = model_focus.is_focused(window);
    group = group.child(hairline(palette)).child(settings_row(
        "Model",
        Some(if chosen_instance.is_none() {
            "Pick a harness above to pin a starting Model."
        } else {
            "Which Model a new thread starts with."
        }),
        select_trigger(
            "threads-model-select",
            "Default Model for new threads",
            model_label,
            open == Some(Dropdown::ThreadsModel),
            model_enabled,
            &model_focus,
            model_focused,
            palette,
            view.action_cb(cx, |this, _, cx| {
                this.toggle_dropdown(Dropdown::ThreadsModel);
                cx.notify();
            }),
        ),
        palette,
    ));

    if open == Some(Dropdown::ThreadsModel) && model_enabled {
        let last_focus = view.focus_for("threads-model-opt-last", cx);
        let last_focused = last_focus.is_focused(window);
        let mut opts = dropdown_box(palette).child(select_option(
            "threads-model-opt-last",
            "Last picked",
            chosen_model.is_none(),
            &last_focus,
            last_focused,
            palette,
            view.action_cb(cx, |this, _, cx| {
                this.open_dropdown = None;
                this.state.set_new_thread_model(None, this.backend.as_ref());
                cx.notify();
            }),
        ));
        for m in &models {
            let id = m.id.clone();
            let active = chosen_model.as_deref() == Some(id.as_str());
            let label = if m.starred {
                format!("★ {}", m.name)
            } else {
                m.name.clone()
            };
            let opt_id = format!("threads-model-opt-{id}");
            let opt_focus = view.focus_for(&opt_id, cx);
            let opt_focused = opt_focus.is_focused(window);
            let id_click = id.clone();
            opts = opts.child(select_option(
                opt_id,
                label,
                active,
                &opt_focus,
                opt_focused,
                palette,
                view.action_cb(cx, move |this, _, cx| {
                    this.open_dropdown = None;
                    if this
                        .state
                        .set_new_thread_model(Some(id_click.clone()), this.backend.as_ref())
                        && let Some(inst) = this.state.new_thread.instance.clone()
                    {
                        this.spawn_fetch_efforts(inst, id_click.clone(), cx);
                    }
                    cx.notify();
                }),
            ));
        }
        group = group.child(dropdown_wrap(opts));
    }

    // Row 3: Effort
    let effort_enabled = enabled && chosen_instance.is_some() && chosen_model.is_some() && !efforts.is_empty();
    let effort_focus = view.focus_for("threads-effort-select", cx);
    let effort_focused = effort_focus.is_focused(window);
    group = group.child(hairline(palette)).child(settings_row(
        "Effort",
        Some(if chosen_model.is_none() {
            "Pick a Model above to pin an effort level."
        } else if efforts.is_empty() {
            "This Model has one effort level."
        } else {
            "How hard the Model thinks on new threads."
        }),
        select_trigger(
            "threads-effort-select",
            "Default effort for new threads",
            effort_label,
            open == Some(Dropdown::ThreadsEffort),
            effort_enabled,
            &effort_focus,
            effort_focused,
            palette,
            view.action_cb(cx, |this, _, cx| {
                this.toggle_dropdown(Dropdown::ThreadsEffort);
                cx.notify();
            }),
        ),
        palette,
    ));

    if open == Some(Dropdown::ThreadsEffort) && effort_enabled {
        let def_focus = view.focus_for("threads-effort-opt-default", cx);
        let def_focused = def_focus.is_focused(window);
        let mut opts = dropdown_box(palette).child(select_option(
            "threads-effort-opt-default",
            "Default",
            chosen_effort.is_none(),
            &def_focus,
            def_focused,
            palette,
            view.action_cb(cx, |this, _, cx| {
                this.open_dropdown = None;
                this.state.set_new_thread_effort(None, this.backend.as_ref());
                cx.notify();
            }),
        ));
        for level in efforts {
            let id = level.id.clone();
            let active = chosen_effort.as_deref() == Some(id.as_str());
            let opt_id = format!("threads-effort-opt-{id}");
            let opt_focus = view.focus_for(&opt_id, cx);
            let opt_focused = opt_focus.is_focused(window);
            let id_click = id.clone();
            opts = opts.child(select_option(
                opt_id,
                level.name.clone(),
                active,
                &opt_focus,
                opt_focused,
                palette,
                view.action_cb(cx, move |this, _, cx| {
                    this.open_dropdown = None;
                    this.state
                        .set_new_thread_effort(Some(id_click.clone()), this.backend.as_ref());
                    cx.notify();
                }),
            ));
        }
        group = group.child(dropdown_wrap(opts));
    }

    // Row 4: Mode (clean Select dropdown)
    let mode_label = STARTING_MODES
        .iter()
        .find(|(id, _)| *id == effective_mode)
        .map(|(_, label)| *label)
        .unwrap_or("Ask first");

    let mode_focus = view.focus_for("threads-mode-select", cx);
    let mode_focused = mode_focus.is_focused(window);
    group = group.child(hairline(palette)).child(settings_row(
        "Mode",
        Some("How much the Agent asks before it acts."),
        select_trigger(
            "threads-mode-select",
            "Default mode for new threads",
            mode_label,
            open == Some(Dropdown::ThreadsMode),
            enabled,
            &mode_focus,
            mode_focused,
            palette,
            view.action_cb(cx, |this, _, cx| {
                this.toggle_dropdown(Dropdown::ThreadsMode);
                cx.notify();
            }),
        ),
        palette,
    ));

    if open == Some(Dropdown::ThreadsMode) && enabled {
        let mut opts = dropdown_box(palette);
        for (mode_id, label) in STARTING_MODES {
            let id_owned = (*mode_id).to_string();
            let opt_id = format!("threads-mode-opt-{mode_id}");
            let opt_focus = view.focus_for(&opt_id, cx);
            let opt_focused = opt_focus.is_focused(window);
            opts = opts.child(select_option(
                opt_id,
                *label,
                effective_mode == *mode_id,
                &opt_focus,
                opt_focused,
                palette,
                view.action_cb(cx, move |this, _, cx| {
                    this.open_dropdown = None;
                    this.state
                        .set_new_thread_mode(Some(id_owned.clone()), this.backend.as_ref());
                    cx.notify();
                }),
            ));
        }
        group = group.child(dropdown_wrap(opts));
    }

    // Titles: which harness instance and Model write a thread's title.
    let titles = state.effective_titles();
    let title_instance = titles.instance.as_deref().and_then(|id| state.instance(id));
    let title_instance_id = titles.instance.clone();
    let title_model = titles.model.clone();

    let title_harness_label = title_instance
        .map(|i| i.config.name.clone())
        .unwrap_or_else(|| TITLES_OWN_HARNESS.into());

    // The instance's own choice of Model: Lever knows a small Model for Claude
    // Code, and uses the harness's default Model for the others.
    let title_default_model_label = match title_instance.map(|i| i.config.kind) {
        Some(HarnessKind::ClaudeCode) => "Its small Model",
        _ => "Its default Model",
    };

    let title_models: Vec<_> = title_instance_id
        .as_deref()
        .map(|id| {
            state
                .resolved_models_for(id)
                .into_iter()
                .filter(|m| !m.hidden)
                .collect()
        })
        .unwrap_or_default();

    let title_model_label = title_model
        .as_deref()
        .map(|id| {
            title_models
                .iter()
                .find(|m| m.id == id)
                .map(|m| {
                    if m.starred {
                        format!("★ {}", m.name)
                    } else {
                        m.name.clone()
                    }
                })
                .unwrap_or_else(|| id.to_string())
        })
        .unwrap_or_else(|| title_default_model_label.into());

    // Lever falls back to the thread's own harness while the chosen one is off.
    let title_fallback_note = title_instance
        .filter(|i| !i.config.enabled || matches!(i.state, InstanceState::NotInstalled | InstanceState::Off))
        .map(|i| {
            format!(
                "{} is off or not installed, so each thread's own harness writes its title for now.",
                i.config.name
            )
        });

    let title_harness_focus = view.focus_for("titles-harness-select", cx);
    let title_harness_focused = title_harness_focus.is_focused(window);
    let mut titles_group = settings_group(palette).child(settings_row(
        "Harness",
        Some("Which harness writes thread titles."),
        select_trigger(
            "titles-harness-select",
            "Harness that writes thread titles",
            title_harness_label,
            open == Some(Dropdown::TitlesHarness),
            enabled,
            &title_harness_focus,
            title_harness_focused,
            palette,
            view.action_cb(cx, |this, _, cx| {
                this.toggle_dropdown(Dropdown::TitlesHarness);
                cx.notify();
            }),
        ),
        palette,
    ));

    if open == Some(Dropdown::TitlesHarness) && enabled {
        let own_focus = view.focus_for("titles-harness-opt-own", cx);
        let own_focused = own_focus.is_focused(window);
        let mut opts = dropdown_box(palette).child(select_option(
            "titles-harness-opt-own",
            TITLES_OWN_HARNESS,
            title_instance_id.is_none(),
            &own_focus,
            own_focused,
            palette,
            view.action_cb(cx, |this, _, cx| {
                this.open_dropdown = None;
                this.state.set_titles_instance(None, this.backend.as_ref());
                cx.notify();
            }),
        ));
        // The instances that are on, as for new threads, and the chosen one
        // even while it is off, so the list always shows what is picked.
        for inst in state
            .instances
            .iter()
            .filter(|i| i.config.enabled || title_instance_id.as_deref() == Some(i.config.id.as_str()))
        {
            let id = inst.config.id.clone();
            let active = title_instance_id.as_deref() == Some(id.as_str());
            let opt_id = format!("titles-harness-opt-{id}");
            let opt_focus = view.focus_for(&opt_id, cx);
            let opt_focused = opt_focus.is_focused(window);
            let id_click = id.clone();
            opts = opts.child(select_option(
                opt_id,
                inst.config.name.clone(),
                active,
                &opt_focus,
                opt_focused,
                palette,
                view.action_cb(cx, move |this, _, cx| {
                    this.open_dropdown = None;
                    if this
                        .state
                        .set_titles_instance(Some(id_click.clone()), this.backend.as_ref())
                    {
                        this.spawn_preload_title_models(cx);
                    }
                    cx.notify();
                }),
            ));
        }
        titles_group = titles_group.child(dropdown_wrap(opts));
    }

    let title_model_enabled = enabled && title_instance_id.is_some();
    let title_model_focus = view.focus_for("titles-model-select", cx);
    let title_model_focused = title_model_focus.is_focused(window);
    titles_group = titles_group.child(hairline(palette)).child(settings_row(
        "Model",
        Some(if title_instance_id.is_none() {
            "Pick a harness above to choose the Model that writes titles."
        } else {
            "Which Model writes thread titles."
        }),
        select_trigger(
            "titles-model-select",
            "Model that writes thread titles",
            title_model_label,
            open == Some(Dropdown::TitlesModel),
            title_model_enabled,
            &title_model_focus,
            title_model_focused,
            palette,
            view.action_cb(cx, |this, _, cx| {
                this.toggle_dropdown(Dropdown::TitlesModel);
                cx.notify();
            }),
        ),
        palette,
    ));

    if open == Some(Dropdown::TitlesModel) && title_model_enabled {
        let default_focus = view.focus_for("titles-model-opt-default", cx);
        let default_focused = default_focus.is_focused(window);
        let mut opts = dropdown_box(palette).child(select_option(
            "titles-model-opt-default",
            title_default_model_label,
            title_model.is_none(),
            &default_focus,
            default_focused,
            palette,
            view.action_cb(cx, |this, _, cx| {
                this.open_dropdown = None;
                this.state.set_titles_model(None, this.backend.as_ref());
                cx.notify();
            }),
        ));
        for m in &title_models {
            let id = m.id.clone();
            let active = title_model.as_deref() == Some(id.as_str());
            let label = if m.starred {
                format!("★ {}", m.name)
            } else {
                m.name.clone()
            };
            let opt_id = format!("titles-model-opt-{id}");
            let opt_focus = view.focus_for(&opt_id, cx);
            let opt_focused = opt_focus.is_focused(window);
            let id_click = id.clone();
            opts = opts.child(select_option(
                opt_id,
                label,
                active,
                &opt_focus,
                opt_focused,
                palette,
                view.action_cb(cx, move |this, _, cx| {
                    this.open_dropdown = None;
                    this.state
                        .set_titles_model(Some(id_click.clone()), this.backend.as_ref());
                    cx.notify();
                }),
            ));
        }
        titles_group = titles_group.child(dropdown_wrap(opts));
    }

    div()
        .w_full()
        .max_w(px(680.0))
        .flex()
        .flex_col()
        .gap(px(16.0))
        .when(!state.connected, |d| {
            d.child(disconnected_notice(
                state
                    .connection_error
                    .as_deref()
                    .unwrap_or("Lever is not running. Changes are disabled until Lever starts."),
                palette,
            ))
        })
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(
                    div()
                        .text_size(px(TEXT_SECTION))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(palette.text))
                        .child("New threads"),
                )
                .child(group)
                .child(
                    div()
                        .px(px(4.0))
                        .text_size(px(TEXT_SUPPORTING))
                        .text_color(rgb(palette.muted))
                        .child(last_pick_note),
                ),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            div()
                                .text_size(px(TEXT_SECTION))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(palette.text))
                                .child("Titles"),
                        )
                        .child(
                            div()
                                .text_size(px(TEXT_SUPPORTING))
                                .text_color(rgb(palette.muted))
                                .child(TITLES_SUPPORTING),
                        ),
                )
                .child(titles_group)
                .when_some(title_fallback_note, |d, note| {
                    d.child(
                        div()
                            .px(px(4.0))
                            .text_size(px(TEXT_SUPPORTING))
                            .text_color(rgb(palette.muted))
                            .child(note),
                    )
                }),
        )
}
