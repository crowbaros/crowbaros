// SPDX-License-Identifier: MIT
//! The Threads page: quiet grouped lists with horizontal rows and select
//! menus. New threads: harness, Model, effort, and starting mode. Titles: the
//! harness and Model that write a thread's title.

use crate::state::{LeverSettingsState, PendingConfirm, STARTING_MODES};
use crate::view::widgets::{
    WidgetCtx, dropdown_box, dropdown_wrap, ghost_icon_action, page, page_title, select_option, select_trigger,
    settings_group, settings_row, subtle_button, switch,
};
use crate::view::{Dropdown, LeverSettingsView};
use crowbar_protocol::lever::{DelegationWhen, InstanceState};
use crowbar_ui::{TEXT_SECTION, TEXT_SUPPORTING, UiPalette};
use gpui::{Context, FontWeight, IntoElement, Window, div, prelude::*, px, rgb};

const TITLES_OWN_HARNESS: &str = "The thread's own harness";
const TITLES_SUPPORTING: &str =
    "Use these choices when a harness skips the first title or you choose Regenerate title.";

fn manage_limits(
    view: &LeverSettingsView,
    state: &LeverSettingsState,
    palette: UiPalette,
    window: &Window,
    cx: &mut Context<LeverSettingsView>,
) -> gpui::Div {
    let focus = view.focus_for("project-limits", cx);
    let summary = match state.snapshot().project_delegation.len() {
        0 => "Choose which harnesses can take tasks in a folder and its subfolders.".into(),
        1 => "One folder has a limit. It also applies to subfolders.".into(),
        n => format!("{n} folders have limits. All matching limits apply."),
    };
    settings_row(
        "Project limits",
        Some(&summary),
        subtle_button(
            "project-limits",
            "Manage",
            false,
            false,
            true,
            WidgetCtx::new(&focus, focus.is_focused(window), palette),
            view.action_cb(cx, |this, _, cx| {
                this.project_limits_open = true;
                this.open_dropdown = None;
                cx.notify();
            }),
        ),
        palette,
    )
}

fn project_limits(
    view: &LeverSettingsView,
    state: &LeverSettingsState,
    palette: UiPalette,
    window: &Window,
    cx: &mut Context<LeverSettingsView>,
) -> gpui::Div {
    let snapshot = state.snapshot();
    let rules = &snapshot.project_delegation;
    let enabled =
        !view.checking_folder && state.connected && snapshot.settings_error.is_none() && state.confirm.is_none();
    let focus = view.focus_for("project-limits", cx);
    let mut rows = page(state, palette).child(
        div()
            .w_full()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.))
            .child(page_title("Project limits", palette))
            .child(subtle_button(
                "project-limits",
                "Done",
                false,
                false,
                true,
                WidgetCtx::new(&focus, focus.is_focused(window), palette),
                view.action_cb(cx, |this, _, cx| {
                    this.project_limits_open = false;
                    if matches!(this.state.confirm, Some(PendingConfirm::RemoveProjectLimit(_))) {
                        this.state.cancel_confirm();
                    }
                    cx.notify();
                }),
            )),
    );
    let add = view.focus_for("limit-folder", cx);
    rows = rows.child(
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .text_size(px(TEXT_SUPPORTING))
                    .text_color(rgb(palette.muted))
                    .child(
                        "Limits apply to a folder and all its subfolders. Every matching limit must allow the harness.",
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        crate::view::widgets::input_field(view.project_folder_input.clone())
                            .flex_1()
                            .min_w_0(),
                    )
                    .child(subtle_button(
                        "limit-folder",
                        if view.checking_folder {
                            "Checking…"
                        } else {
                            "Limit folder"
                        },
                        true,
                        false,
                        enabled,
                        WidgetCtx::new(&add, add.is_focused(window), palette),
                        view.action_cb(cx, |this, _, cx| this.spawn_project_limit(cx)),
                    )),
            )
            .child(
                div()
                    .text_size(px(TEXT_SUPPORTING))
                    .text_color(rgb(palette.muted))
                    .child("Enter a full path. New limits block delegation until you choose a harness."),
            ),
    );
    for (i, project) in rules.iter().enumerate() {
        let remove_id = format!("remove-limit-{i}");
        let remove = view.focus_for(&remove_id, cx);
        let expected = project.clone();
        let hint = if project.allowed.is_empty() {
            "No delegation in this folder or its subfolders."
        } else {
            "Harness settings and limits on parent folders still apply."
        };
        let mut group = settings_group(palette).child(settings_row(
            project.folder.clone(),
            Some(hint),
            ghost_icon_action(
                remove_id,
                "Remove",
                format!("Remove delegation limit on {}", project.folder),
                true,
                enabled,
                WidgetCtx::new(&remove, remove.is_focused(window), palette),
                view.action_cb(cx, move |this, _, cx| {
                    this.state.confirm = Some(PendingConfirm::RemoveProjectLimit(expected.clone()));
                    cx.notify();
                }),
            ),
            palette,
        ));
        for instance in &snapshot.instances {
            let id = instance.config.id.clone();
            let folder = project.folder.clone();
            let allowed = project.allowed.contains(&id);
            let blocked = snapshot.delegation.disabled.contains(&id);
            let label = &instance.config.name;
            let key = format!("project-{i}-harness-{id}");
            let focus = view.focus_for(&key, cx);
            let detail = if blocked {
                "Delegation is off for this harness."
            } else if !instance.config.enabled {
                "Harness switched off."
            } else {
                &instance.config.id
            };
            group = group.child(
                settings_row(
                    label.clone(),
                    Some(detail),
                    switch(
                        key,
                        format!("Allow {label} ({id}) in {folder}"),
                        allowed,
                        enabled && (allowed || !blocked),
                        WidgetCtx::new(&focus, focus.is_focused(window), palette),
                        view.action_cb(cx, move |this, _, cx| {
                            this.state
                                .allow_in_project(&folder, &id, !allowed, this.backend.as_ref());
                            cx.notify();
                        }),
                    ),
                    palette,
                )
                .pl(px(32.0))
                .py(px(6.0)),
            );
        }
        rows = rows.child(group);
    }
    rows
}

fn delegation_group(
    view: &LeverSettingsView,
    state: &LeverSettingsState,
    palette: UiPalette,
    window: &Window,
    cx: &mut Context<LeverSettingsView>,
) -> gpui::Div {
    let enabled = state.connected && state.snapshot().settings_error.is_none();
    let open = enabled && view.open_dropdown == Some(Dropdown::Delegation);
    let focus = view.focus_for(Dropdown::Delegation.trigger(), cx);
    let when = state.snapshot().delegation.when;
    let detail = match when {
        DelegationWhen::WheneverUseful => {
            "The Agent can assign tasks to other threads. Each harness still checks permissions."
        }
        DelegationWhen::AskBeforeDelegating => "The Agent asks before assigning a task to another thread.",
        DelegationWhen::OnlyWhenIAsk => {
            "The Agent delegates only when you ask it to. If your intent is unclear, it asks you to confirm."
        }
    };
    let mut group = settings_group(palette).child(settings_row(
        "When to delegate",
        Some(detail),
        select_trigger(
            Dropdown::Delegation.trigger(),
            "When the Agent may delegate",
            when.label(),
            open,
            enabled,
            WidgetCtx::new(&focus, focus.is_focused(window), palette),
            view.action_cb(cx, |this, _, cx| {
                this.toggle_dropdown(Dropdown::Delegation);
                cx.notify();
            }),
        ),
        palette,
    ));
    if open {
        let mut options = dropdown_box(palette);
        for choice in [
            DelegationWhen::WheneverUseful,
            DelegationWhen::AskBeforeDelegating,
            DelegationWhen::OnlyWhenIAsk,
        ] {
            let id = format!("threads-delegation-{choice:?}");
            let opt = view.focus_for(&id, cx);
            options = options.child(select_option(
                id,
                choice.label(),
                when == choice,
                WidgetCtx::new(&opt, opt.is_focused(window), palette),
                view.action_cb(cx, move |this, window, cx| {
                    this.close_dropdown(window, cx);
                    this.state.set_delegation_when(choice, this.backend.as_ref());
                    cx.notify();
                }),
            ));
        }
        group = group.child(dropdown_wrap(options));
    }
    div()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(
            div()
                .text_size(px(TEXT_SECTION))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(palette.text))
                .child("Delegation"),
        )
        .child(group.child(manage_limits(view, state, palette, window, cx)))
}

pub(crate) fn render_threads(
    view: &LeverSettingsView,
    state: &LeverSettingsState,
    palette: UiPalette,
    window: &mut Window,
    cx: &mut Context<LeverSettingsView>,
) -> impl IntoElement {
    if view.project_limits_open {
        return project_limits(view, state, palette, window, cx);
    }
    let enabled = state.connected;
    let snapshot = state.snapshot();
    let enabled_instances: Vec<_> = snapshot.instances.iter().filter(|i| i.config.enabled).collect();
    let chosen_instance = snapshot.new_thread.instance.clone();
    let chosen_model = snapshot.new_thread.model.clone();
    let chosen_effort = snapshot.new_thread.effort.clone();
    let chosen_mode = snapshot.new_thread.mode.clone();

    let harness_label = chosen_instance
        .as_deref()
        .and_then(|id| state.instance(id).map(|i| i.config.name.clone()))
        .or_else(|| chosen_instance.clone())
        .unwrap_or_else(|| "Last picked".into());

    let models: Vec<_> = chosen_instance.as_deref().map_or_default(|id| {
        state
            .resolved_models_for(id)
            .into_iter()
            .filter(|m| !m.hidden)
            .collect()
    });

    let model_label = chosen_model.as_deref().map_or_else(
        || "Last picked".into(),
        |id| {
            models.iter().find(|m| m.id == id).map_or_else(
                || id.to_string(),
                |m| {
                    if m.starred {
                        format!("★ {}", m.name)
                    } else {
                        m.name.clone()
                    }
                },
            )
        },
    );

    let efforts = chosen_instance
        .as_ref()
        .zip(chosen_model.as_ref())
        .and_then(|(inst, model)| state.efforts.get(&(inst.clone(), model.clone())))
        .map_or_default(Vec::as_slice);

    let effort_label = chosen_effort.as_deref().map_or_else(
        || "Default".into(),
        |id| {
            efforts
                .iter()
                .find(|e| e.id == id)
                .map_or_else(|| id.to_string(), |e| e.name.clone())
        },
    );

    let last_pick_inst_name = snapshot
        .last_pick
        .instance
        .as_deref()
        .map(|id| state.instance(id).map_or(id, |i| i.config.name.as_str()));
    let last_pick_note = match (last_pick_inst_name, snapshot.last_pick.model.as_deref()) {
        (Some(inst), Some(model)) => {
            format!("Last picked uses {inst} · {model}.")
        }
        (Some(inst), None) => format!("Last picked uses {inst}."),
        _ => "Last picked follows your most recent choice.".into(),
    };

    let open = view.open_dropdown;
    let kind = chosen_instance
        .as_deref()
        .and_then(|id| state.instance(id))
        .map(|i| i.config.kind);
    let configured_access = kind.is_some_and(crowbar_protocol::lever::HarnessKind::configured_access);
    let permits_mode = |mode: &str| kind.is_none_or(|k| k.permits_mode(mode));
    let effective_mode = chosen_mode
        .as_deref()
        .filter(|id| crowbar_protocol::lever::AccessMode::parse(id).is_some() == configured_access)
        .filter(|id| permits_mode(id))
        .unwrap_or(if configured_access { "" } else { "ask-first" });

    let harness_focus = view.focus_for(Dropdown::ThreadsHarness.trigger(), cx);
    let harness_focused = harness_focus.is_focused(window);
    let mut group = settings_group(palette).child(settings_row(
        "Harness",
        Some("Starts each new thread."),
        select_trigger(
            Dropdown::ThreadsHarness.trigger(),
            "Default harness for new threads",
            harness_label,
            open == Some(Dropdown::ThreadsHarness),
            enabled,
            WidgetCtx::new(&harness_focus, harness_focused, palette),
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
            WidgetCtx::new(&last_focus, last_focused, palette),
            view.action_cb(cx, |this, window, cx| {
                this.close_dropdown(window, cx);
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
                WidgetCtx::new(&opt_focus, opt_focused, palette),
                view.action_cb(cx, move |this, window, cx| {
                    this.close_dropdown(window, cx);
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

    let model_enabled = enabled && chosen_instance.is_some();
    let model_focus = view.focus_for(Dropdown::ThreadsModel.trigger(), cx);
    let model_focused = model_focus.is_focused(window);
    group = group.child(settings_row(
        "Model",
        Some(if chosen_instance.is_none() {
            "Pick a harness above to pin a starting Model."
        } else {
            "Used for the first message."
        }),
        select_trigger(
            Dropdown::ThreadsModel.trigger(),
            "Default Model for new threads",
            model_label,
            open == Some(Dropdown::ThreadsModel),
            model_enabled,
            WidgetCtx::new(&model_focus, model_focused, palette),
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
            WidgetCtx::new(&last_focus, last_focused, palette),
            view.action_cb(cx, |this, window, cx| {
                this.close_dropdown(window, cx);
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
                WidgetCtx::new(&opt_focus, opt_focused, palette),
                view.action_cb(cx, move |this, window, cx| {
                    this.close_dropdown(window, cx);
                    if this
                        .state
                        .set_new_thread_model(Some(id_click.clone()), this.backend.as_ref())
                        && let Some(inst) = this.state.snapshot().new_thread.instance.clone()
                    {
                        this.spawn_fetch_efforts(inst, id_click.clone(), cx);
                    }
                    cx.notify();
                }),
            ));
        }
        group = group.child(dropdown_wrap(opts));
    }

    let effort_enabled = enabled && chosen_instance.is_some() && chosen_model.is_some() && !efforts.is_empty();
    let effort_focus = view.focus_for(Dropdown::ThreadsEffort.trigger(), cx);
    let effort_focused = effort_focus.is_focused(window);
    group = group.child(settings_row(
        "Effort",
        Some(if chosen_model.is_none() {
            "Pick a Model above to pin an effort level."
        } else if efforts.is_empty() {
            "This Model has one effort level."
        } else {
            "How hard the Model thinks."
        }),
        select_trigger(
            Dropdown::ThreadsEffort.trigger(),
            "Default effort for new threads",
            effort_label,
            open == Some(Dropdown::ThreadsEffort),
            effort_enabled,
            WidgetCtx::new(&effort_focus, effort_focused, palette),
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
            WidgetCtx::new(&def_focus, def_focused, palette),
            view.action_cb(cx, |this, window, cx| {
                this.close_dropdown(window, cx);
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
                WidgetCtx::new(&opt_focus, opt_focused, palette),
                view.action_cb(cx, move |this, window, cx| {
                    this.close_dropdown(window, cx);
                    this.state
                        .set_new_thread_effort(Some(id_click.clone()), this.backend.as_ref());
                    cx.notify();
                }),
            ));
        }
        group = group.child(dropdown_wrap(opts));
    }

    let mut options = Vec::new();
    let description = if configured_access {
        options.push(("", "Use harness settings"));
        if let Some(offer) = chosen_instance.as_ref().and_then(|id| state.offers.get(id)) {
            options.extend(offer.modes.iter().map(|mode| (mode.id.as_str(), mode.name.as_str())));
        }
        if effective_mode.is_empty() {
            "Uses the harness settings for the working folder, including Full access when configured.".into()
        } else {
            crowbar_protocol::lever::mode_description(effective_mode)
        }
    } else {
        options.extend(STARTING_MODES.iter().copied().filter(|(id, _)| permits_mode(id)));
        "How much the Agent asks before it acts.".to_string()
    };
    let mode_label = options
        .iter()
        .find(|(id, _)| *id == effective_mode)
        .map_or("Choose mode", |(_, label)| *label)
        .to_owned();

    let mode_focus = view.focus_for(Dropdown::ThreadsMode.trigger(), cx);
    let mode_focused = mode_focus.is_focused(window);
    group = group.child(settings_row(
        "Mode",
        Some(&description),
        select_trigger(
            Dropdown::ThreadsMode.trigger(),
            "Default mode for new threads",
            mode_label,
            open == Some(Dropdown::ThreadsMode),
            enabled,
            WidgetCtx::new(&mode_focus, mode_focused, palette),
            view.action_cb(cx, |this, _, cx| {
                this.toggle_dropdown(Dropdown::ThreadsMode);
                cx.notify();
            }),
        ),
        palette,
    ));

    if open == Some(Dropdown::ThreadsMode) && enabled {
        let mut opts = dropdown_box(palette);
        for (mode_id, label) in options {
            let id_owned = (!mode_id.is_empty()).then(|| mode_id.to_string());
            let opt_id = format!("threads-mode-opt-{mode_id}");
            let opt_focus = view.focus_for(&opt_id, cx);
            let opt_focused = opt_focus.is_focused(window);
            opts = opts.child(select_option(
                opt_id,
                label.to_owned(),
                effective_mode == mode_id,
                WidgetCtx::new(&opt_focus, opt_focused, palette),
                view.action_cb(cx, move |this, window, cx| {
                    this.close_dropdown(window, cx);
                    this.state.set_new_thread_mode(id_owned.clone(), this.backend.as_ref());
                    cx.notify();
                }),
            ));
        }
        group = group.child(dropdown_wrap(opts));
    }

    let titles = state.effective_titles();
    let title_instance = titles.instance.as_deref().and_then(|id| state.instance(id));
    let title_instance_id = titles.instance.clone();
    let title_model = titles.model.clone();

    let title_harness_label = title_instance.map_or_else(|| TITLES_OWN_HARNESS.into(), |i| i.config.name.clone());

    let title_default_model_label = if title_instance.is_some_and(|i| i.config.kind.has_small_title_model()) {
        "Its small Model"
    } else {
        "Its default Model"
    };

    let title_models: Vec<_> = title_instance_id.as_deref().map_or_default(|id| {
        state
            .resolved_models_for(id)
            .into_iter()
            .filter(|m| !m.hidden)
            .collect()
    });

    let title_model_label = title_model.as_deref().map_or_else(
        || title_default_model_label.into(),
        |id| {
            title_models.iter().find(|m| m.id == id).map_or_else(
                || id.to_string(),
                |m| {
                    if m.starred {
                        format!("★ {}", m.name)
                    } else {
                        m.name.clone()
                    }
                },
            )
        },
    );

    let title_fallback_note = title_instance
        .filter(|i| !i.config.enabled || matches!(i.state, InstanceState::NotInstalled | InstanceState::Off))
        .map(|i| {
            format!(
                "{} is off or not installed, so each thread's own harness writes its title for now.",
                i.config.name
            )
        });

    let title_harness_focus = view.focus_for(Dropdown::TitlesHarness.trigger(), cx);
    let title_harness_focused = title_harness_focus.is_focused(window);
    let mut titles_group = settings_group(palette).child(settings_row(
        "Harness",
        Some("Chooses who writes the title."),
        select_trigger(
            Dropdown::TitlesHarness.trigger(),
            "Harness that writes thread titles",
            title_harness_label,
            open == Some(Dropdown::TitlesHarness),
            enabled,
            WidgetCtx::new(&title_harness_focus, title_harness_focused, palette),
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
            WidgetCtx::new(&own_focus, own_focused, palette),
            view.action_cb(cx, |this, window, cx| {
                this.close_dropdown(window, cx);
                this.state.set_titles_instance(None, this.backend.as_ref());
                cx.notify();
            }),
        ));
        // Include the chosen instance even when off so the dropdown always shows the active pick.
        for inst in state
            .snapshot()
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
                WidgetCtx::new(&opt_focus, opt_focused, palette),
                view.action_cb(cx, move |this, window, cx| {
                    this.close_dropdown(window, cx);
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
    let title_model_focus = view.focus_for(Dropdown::TitlesModel.trigger(), cx);
    let title_model_focused = title_model_focus.is_focused(window);
    titles_group = titles_group.child(settings_row(
        "Model",
        Some(if title_instance_id.is_none() {
            "Pick a harness above to choose the Model that writes titles."
        } else {
            "Used to write the title."
        }),
        select_trigger(
            Dropdown::TitlesModel.trigger(),
            "Model that writes thread titles",
            title_model_label,
            open == Some(Dropdown::TitlesModel),
            title_model_enabled,
            WidgetCtx::new(&title_model_focus, title_model_focused, palette),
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
            WidgetCtx::new(&default_focus, default_focused, palette),
            view.action_cb(cx, |this, window, cx| {
                this.close_dropdown(window, cx);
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
                WidgetCtx::new(&opt_focus, opt_focused, palette),
                view.action_cb(cx, move |this, window, cx| {
                    this.close_dropdown(window, cx);
                    this.state
                        .set_titles_model(Some(id_click.clone()), this.backend.as_ref());
                    cx.notify();
                }),
            ));
        }
        titles_group = titles_group.child(dropdown_wrap(opts));
    }

    page(state, palette)
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(page_title("New threads", palette))
                .child(group)
                .when(chosen_instance.is_none() || chosen_model.is_none(), |d| {
                    d.child(
                        div()
                            .px(px(4.))
                            .text_size(px(TEXT_SUPPORTING))
                            .text_color(rgb(palette.muted))
                            .child(last_pick_note),
                    )
                }),
        )
        .child(delegation_group(view, state, palette, window, cx))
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
