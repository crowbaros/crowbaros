// SPDX-License-Identifier: MIT
//! The Threads page: quiet grouped lists with horizontal rows and select
//! menus. New threads: harness, Model, effort, and starting mode. Titles: the
//! harness and Model that write a thread's title.

use crate::state::{DelegateLimit, LeverSettingsState, PendingConfirm};
use crate::view::browse::{PathField, path_field, path_problem};
use crate::view::widgets::{
    Choice, WidgetCtx, dropdown_box, dropdown_wrap, named_action, page, page_title, section_title, select_option,
    select_trigger, settings_group, settings_row, subtle_button, switch,
};
use crate::view::{Dropdown, LeverSettingsView};
use crowbar_protocol::lever::{
    AUTO_START_HINT, DelegationWhen, HarnessInstanceStatus, InstanceState, STARTING_MODES, canonical_mode_name,
};
use crowbar_ui::{TEXT_SUPPORTING, UiPalette};
use gpui::{Context, FontWeight, IntoElement, Window, div, prelude::*, px, rgb};

const TITLES_OWN_HARNESS: &str = "The thread's own harness";
const TITLES_SUPPORTING: &str =
    "Use these choices when a harness skips the first title or you choose Regenerate title.";

fn harness_name(state: &LeverSettingsState, instance: &HarnessInstanceStatus) -> String {
    let config = &instance.config;
    let mut name = config.name.clone();
    if state
        .snapshot()
        .instances
        .iter()
        .any(|other| other.config.name == config.name && other.config.id != config.id)
    {
        name.push_str(" · ");
        name.push_str(&config.id);
    }
    name
}

pub(super) fn harness_choice(state: &LeverSettingsState, instance: &HarnessInstanceStatus) -> String {
    let mut name = harness_name(state, instance);
    if !instance.config.enabled || instance.state == InstanceState::Off {
        name.push_str(" · Off");
    }
    name
}

fn model_choices(state: &LeverSettingsState, instance: Option<&str>) -> Vec<(String, Choice)> {
    let Some(id) = instance.filter(|id| !state.chooses_own_model(id)) else {
        return Vec::new();
    };
    let mut models = state.resolved_models_for(id);
    models.retain(|model| !model.hidden);
    let mut counts = std::collections::BTreeMap::new();
    for model in &models {
        *counts.entry(model.name.as_str()).or_insert(0) += 1;
    }
    models
        .iter()
        .map(|model| {
            let label = if counts[model.name.as_str()] > 1 {
                format!("{} · {}", model.name, model.id)
            } else {
                model.name.clone()
            };
            (
                model.id.clone(),
                Choice {
                    label: label.into(),
                    starred: model.starred,
                },
            )
        })
        .collect()
}

fn model_choice(models: &[(String, Choice)], selection: Option<&str>, fallback: &'static str) -> Choice {
    let Some(id) = selection else { return fallback.into() };
    models
        .iter()
        .find(|(key, _)| key == id)
        .map_or_else(|| id.to_owned().into(), |(_, choice)| choice.clone())
}

fn last_pick_note(state: &LeverSettingsState) -> Option<String> {
    let snapshot = state.snapshot();
    let pinned = snapshot.new_thread.instance.as_deref();
    if let Some(id) = pinned
        && (state.chooses_own_model(id)
            || snapshot.new_thread.model.is_some()
            || state
                .instance(id)
                .is_none_or(|i| !i.config.enabled || i.state == InstanceState::Off))
    {
        return None;
    }
    let last = &snapshot.last_pick;
    if pinned.is_some() && pinned != last.instance.as_deref() {
        return Some("Your last Model choice applies only when it matches this harness.".into());
    }
    let instance = state.instance(last.instance.as_deref()?)?;
    if !instance.config.enabled || instance.state == InstanceState::Off {
        return Some("The last harness you picked is off. Choose another or switch it on in Harnesses.".into());
    }
    let name = harness_choice(state, instance);
    Some(match last.model.as_deref() {
        Some(model) => format!("Last picked uses {name} · {model}."),
        None => format!("Last picked uses {name}."),
    })
}

fn compact(window: &Window) -> bool {
    window.viewport_size().height < px(680.)
}

fn thread_row(
    title: impl IntoElement,
    description: Option<&str>,
    control: impl IntoElement,
    palette: UiPalette,
    window: &Window,
) -> gpui::Div {
    settings_row(title, description, control, palette)
        .when(window.viewport_size().height < px(760.), |d| {
            d.py(px(6.)).line_height(palette.interface.line(19.))
        })
        .when(compact(window), |d| {
            d.py(px(5.)).line_height(palette.interface.line(17.))
        })
}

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
    thread_row(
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
        window,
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
            .gap(px(12.))
            .child(
                crate::view::widgets::ghost_icon_action(
                    "project-limits",
                    "‹ Threads",
                    "Back to Threads",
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
                )
                .text_color(rgb(palette.signal_fg())),
            )
            .child(page_title("Project limits", palette)),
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
                    .text_size(palette.interface.px(TEXT_SUPPORTING))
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
                        path_field(view, PathField::LimitFolder, enabled, palette, window, cx)
                            .flex_1()
                            .min_w_0(),
                    )
                    .child(subtle_button(
                        "limit-folder",
                        if view.checking_folder {
                            "Checking…"
                        } else {
                            "Add limit"
                        },
                        true,
                        false,
                        enabled && !view.project_folder_input.read(cx).text().trim().is_empty(),
                        WidgetCtx::new(&add, add.is_focused(window), palette),
                        view.action_cb(cx, |this, _, cx| this.spawn_project_limit(cx)),
                    )),
            )
            .children(path_problem(view, PathField::LimitFolder, palette, cx))
            .child(
                div()
                    .text_size(palette.interface.px(TEXT_SUPPORTING))
                    .text_color(rgb(palette.muted))
                    .child("Browse or enter a full path. New limits block delegation until you choose a harness."),
            ),
    );
    if rules.is_empty() && state.connected && snapshot.settings_error.is_none() {
        let detail = "All folders follow your delegation and harness settings.";
        rows = rows.child(
            settings_group(palette)
                .id("no-project-limits")
                .role(gpui::Role::Status)
                .aria_label(format!("No project limits. {detail}"))
                .child(settings_row("No project limits", Some(detail), div(), palette)),
        );
    }
    for (i, project) in rules.iter().enumerate() {
        let remove_id = format!("remove-limit-{i}");
        let remove = view.focus_for(&remove_id, cx);
        let expected = project.clone();
        let hint = if project.allowed.is_empty() {
            "No delegation in this folder or its subfolders."
        } else {
            "Harness settings and limits on parent folders still apply."
        };
        let heading = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .items_start()
            .gap(px(6.))
            .p(px(16.))
            .child(
                div()
                    .id(format!("limit-folder-{i}"))
                    .role(gpui::Role::Heading)
                    .aria_label(project.folder.clone())
                    .tooltip(crate::view::widgets::tip(project.folder.clone(), palette))
                    .w_full()
                    .child(
                        crate::view::widgets::mono_value(project.folder.clone(), palette)
                            .text_size(palette.mono.px(if window.viewport_size().width < px(920.) {
                                TEXT_SUPPORTING
                            } else {
                                crowbar_ui::TEXT_LABEL
                            }))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(palette.text))
                            .truncate()
                            .text_ellipsis_middle(),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .text_size(palette.interface.px(TEXT_SUPPORTING))
                    .text_color(rgb(palette.muted))
                    .child(hint),
            )
            .child(
                named_action(
                    remove_id,
                    "Remove limit",
                    format!("Remove delegation limit on {}", project.folder),
                    true,
                    enabled,
                    WidgetCtx::new(&remove, remove.is_focused(window), palette),
                    view.action_cb(cx, move |this, _, cx| {
                        this.state.confirm = Some(PendingConfirm::RemoveProjectLimit(expected.clone()));
                        cx.notify();
                    }),
                )
                .ml(px(-9.))
                .mt(px(6.)),
            );
        let mut list = div()
            .w(gpui::relative(0.50))
            .max_w(palette.grow(340.))
            .flex_none()
            .flex()
            .flex_col()
            .py(px(4.));
        for instance in &snapshot.instances {
            let id = instance.config.id.clone();
            let folder = project.folder.clone();
            let allowed = project.allowed.contains(&id);
            let blocked = snapshot.delegation.disabled.contains(&id);
            let label = &instance.config.name;
            let key = format!("project-{i}-harness-{id}");
            let focus = view.focus_for(&key, cx);
            let path = std::path::Path::new(&folder);
            let parent = rules
                .iter()
                .filter_map(|rule| {
                    let parent = std::path::Path::new(&rule.folder);
                    (!blocked && path != parent && path.starts_with(parent) && !rule.allowed.contains(&id))
                        .then_some(parent)
                })
                .max_by_key(|parent| parent.components().count());
            let mut action = format!("Allow {label} ({id}) in {folder}");
            let scope = "This switch changes only this limit.";
            let availability = if blocked {
                let reason = "Delegation off in Setup";
                action.push_str(". ");
                action.push_str(reason);
                None
            } else if let Some(path) = parent {
                action = format!("{action}. Blocked by {}. {scope}", path.display());
                None
            } else if !instance.config.enabled
                || !instance.installed
                || matches!(
                    instance.state,
                    InstanceState::CheckingSignIn
                        | InstanceState::SignInUnknown
                        | InstanceState::NotSignedIn
                        | InstanceState::Locked
                        | InstanceState::UnsupportedVersion
                )
            {
                Some(state.instance_label(&id))
            } else {
                None
            };
            let identity = div()
                .id(format!("{key}-label"))
                .w_full()
                .tooltip(crate::view::widgets::tip(format!("{label} · {id}"), palette))
                .child(harness_name(state, instance));
            let restriction = |label: &'static str| {
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .text_size(palette.interface.px(TEXT_SUPPORTING))
                    .font_weight(FontWeight::NORMAL)
                    .text_color(rgb(palette.warning))
                    .child(crate::view::icons::Icon::Lock.draw(12., palette.warning))
                    .child(label)
            };
            let identity = div()
                .flex()
                .flex_col()
                .pt(px(3.))
                .child(identity)
                .when_some(availability.as_ref(), |d, status| {
                    d.child(
                        div()
                            .mt(px(2.))
                            .text_size(palette.interface.px(TEXT_SUPPORTING))
                            .font_weight(FontWeight::NORMAL)
                            .text_color(rgb(crate::view::widgets::state_tone(instance.state, palette)))
                            .child(status.clone()),
                    )
                })
                .when(blocked, |d| d.child(restriction("Delegation off in Setup")))
                .when_some(parent, |d, path| {
                    let reason = format!("Blocked by {}", path.display());
                    let path = path
                        .file_name()
                        .and_then(|name| name.to_str())
                        .map_or_else(|| path.display().to_string(), |name| format!("…/{name}"));
                    d.child(
                        div()
                            .id(format!("{key}-parent"))
                            .role(gpui::Role::Label)
                            .aria_label(reason.clone())
                            .tooltip(crate::view::widgets::tip(reason, palette))
                            .text_size(palette.interface.px(TEXT_SUPPORTING))
                            .font_weight(FontWeight::NORMAL)
                            .text_color(rgb(palette.warning))
                            .w_full()
                            .flex()
                            .flex_wrap()
                            .gap_x(px(4.))
                            .items_center()
                            .child(restriction("Blocked by"))
                            .child(
                                crate::view::widgets::mono_value(path, palette)
                                    .min_w_0()
                                    .text_color(rgb(palette.warning))
                                    .truncate()
                                    .text_ellipsis_middle(),
                            ),
                    )
                });
            let toggle = switch(
                key,
                action,
                allowed,
                enabled && (allowed || !blocked),
                WidgetCtx::new(&focus, focus.is_focused(window), palette),
                view.action_cb(cx, move |this, _, cx| {
                    this.state
                        .allow_in_project(&folder, &id, !allowed, this.backend.as_ref());
                    cx.notify();
                }),
            )
            .when_some(availability, gpui::StatefulInteractiveElement::aria_description);
            list = list.child(
                div()
                    .id(format!("project-{i}-row-{}", instance.config.id))
                    .role(gpui::Role::ListItem)
                    .aria_label(label.clone())
                    .w_full()
                    .flex()
                    .items_start()
                    .pl(px(16.))
                    .child(
                        crate::view::widgets::harness_icon(
                            instance.config.kind,
                            &instance.config.accent,
                            crate::view::widgets::has_twin(instance, &snapshot.instances),
                            20.,
                            palette.surface,
                            palette,
                        )
                        .mt(px(12.)),
                    )
                    .child(
                        settings_row(identity, parent.map(|_| scope), toggle, palette)
                            .items_start()
                            .flex_1()
                            .min_w_0()
                            .pl(px(12.))
                            .gap(px(6.))
                            .py(px(8.)),
                    ),
            );
        }
        rows = rows.child(
            settings_group(palette)
                .flex_row()
                .items_start()
                .child(heading)
                .child(list),
        );
    }
    rows
}

fn delegation_group(
    view: &LeverSettingsView,
    state: &LeverSettingsState,
    palette: UiPalette,
    window: &mut Window,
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
    let menu = if open {
        let mut options = dropdown_box();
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
        Some(options)
    } else {
        None
    };
    let group = settings_group(palette).child(thread_row(
        "When to delegate",
        Some(detail),
        dropdown_wrap(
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
            menu,
            view,
            window,
            cx,
        ),
        palette,
        window,
    ));
    div()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(section_title("Delegation", palette))
        .child(
            group
                .child(manage_limits(view, state, palette, window, cx))
                .child(delegate_limit(view, state, DelegateLimit::Levels, palette, window, cx))
                .child(delegate_limit(view, state, DelegateLimit::AtOnce, palette, window, cx))
                .child(delegate_limit(
                    view,
                    state,
                    DelegateLimit::PerProject,
                    palette,
                    window,
                    cx,
                )),
        )
}

fn delegate_limit(
    view: &LeverSettingsView,
    state: &LeverSettingsState,
    limit: DelegateLimit,
    palette: UiPalette,
    window: &mut Window,
    cx: &mut Context<LeverSettingsView>,
) -> gpui::Div {
    let dropdown = Dropdown::DelegateLimit(limit);
    let enabled = state.connected && state.snapshot().settings_error.is_none();
    let open = enabled && view.open_dropdown == Some(dropdown);
    let focus = view.focus_for(dropdown.trigger(), cx);
    let current = limit.of(&state.snapshot().delegation);
    let menu = open.then(|| {
        limit
            .choices(current)
            .into_iter()
            .fold(dropdown_box(), |options, value| {
                let id = format!("{}-{value}", dropdown.trigger());
                let focus = view.focus_for(&id, cx);
                options.child(select_option(
                    id,
                    limit.label(value),
                    value == current,
                    WidgetCtx::new(&focus, focus.is_focused(window), palette),
                    view.action_cb(cx, move |this, window, cx| {
                        this.close_dropdown(window, cx);
                        this.state.set_delegate_limit(limit, value, this.backend.as_ref());
                        cx.notify();
                    }),
                ))
            })
    });
    thread_row(
        limit.title(),
        Some(&limit.detail(current)),
        dropdown_wrap(
            select_trigger(
                dropdown.trigger(),
                limit.title(),
                limit.label(current),
                open,
                enabled,
                WidgetCtx::new(&focus, focus.is_focused(window), palette),
                view.action_cb(cx, move |this, _, cx| {
                    this.toggle_dropdown(dropdown);
                    cx.notify();
                }),
            ),
            menu,
            view,
            window,
            cx,
        ),
        palette,
        window,
    )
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

    let pinned = chosen_instance.as_deref().and_then(|id| state.instance(id));
    let harness_label = match (pinned, &chosen_instance) {
        (Some(instance), _) => harness_choice(state, instance),
        (None, Some(id)) => format!("{id} · Unavailable"),
        (None, None) => "Last picked".into(),
    };
    let harness_hint = match pinned {
        Some(i) if !i.config.enabled || i.state == InstanceState::Off => {
            "Choose another harness or switch this one on in Harnesses."
        }
        None if chosen_instance.is_some() => "Choose a different harness. This one is unavailable.",
        _ => "Starts each new thread.",
    };

    let models = model_choices(state, chosen_instance.as_deref());
    let automatic = chosen_instance.as_deref().is_some_and(|id| state.chooses_own_model(id));
    let default_model = if automatic { "Harness default" } else { "Last picked" };
    let model_label = model_choice(&models, chosen_model.as_deref(), default_model);

    let efforts = chosen_instance
        .as_ref()
        .zip(chosen_model.as_ref())
        .and_then(|(inst, model)| state.offers.get(inst)?.efforts.get(model))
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

    let open = view.open_dropdown;
    let kind = pinned.map(|i| i.config.kind);
    let configured_access = kind.is_some_and(crowbar_protocol::lever::HarnessKind::configured_access);
    let effective_mode = chosen_mode.as_deref().unwrap_or_default();

    let harness_focus = view.focus_for(Dropdown::ThreadsHarness.trigger(), cx);
    let harness_focused = harness_focus.is_focused(window);
    let menu = if open == Some(Dropdown::ThreadsHarness) && enabled {
        let last_focus = view.focus_for("threads-harness-opt-last", cx);
        let last_focused = last_focus.is_focused(window);
        let mut opts = dropdown_box().child(select_option(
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
                harness_choice(state, inst),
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
        Some(opts)
    } else {
        None
    };
    let mut group = settings_group(palette).child(thread_row(
        "Harness",
        Some(harness_hint),
        dropdown_wrap(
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
            menu,
            view,
            window,
            cx,
        ),
        palette,
        window,
    ));

    let model_enabled = enabled && chosen_instance.is_some() && (!automatic || chosen_model.is_some());
    let model_focus = view.focus_for(Dropdown::ThreadsModel.trigger(), cx);
    let model_focused = model_focus.is_focused(window);
    let menu = if open == Some(Dropdown::ThreadsModel) && model_enabled {
        let last_focus = view.focus_for("threads-model-opt-last", cx);
        let last_focused = last_focus.is_focused(window);
        let mut opts = dropdown_box().child(select_option(
            "threads-model-opt-last",
            default_model,
            chosen_model.is_none(),
            WidgetCtx::new(&last_focus, last_focused, palette),
            view.action_cb(cx, |this, window, cx| {
                this.close_dropdown(window, cx);
                this.state.set_new_thread_model(None, this.backend.as_ref());
                cx.notify();
            }),
        ));
        for (id, label) in models {
            let active = chosen_model.as_deref() == Some(id.as_str());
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
        Some(opts)
    } else {
        None
    };
    group = group.child(thread_row(
        "Model",
        Some(if chosen_instance.is_none() {
            "Pick a harness above to pin a starting Model."
        } else if automatic {
            "This harness chooses its own Model."
        } else {
            "Used for the first message."
        }),
        dropdown_wrap(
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
            menu,
            view,
            window,
            cx,
        ),
        palette,
        window,
    ));

    let effort_enabled =
        enabled && !automatic && chosen_instance.is_some() && chosen_model.is_some() && !efforts.is_empty();
    let effort_focus = view.focus_for(Dropdown::ThreadsEffort.trigger(), cx);
    let effort_focused = effort_focus.is_focused(window);
    let menu = if open == Some(Dropdown::ThreadsEffort) && effort_enabled {
        let def_focus = view.focus_for("threads-effort-opt-default", cx);
        let def_focused = def_focus.is_focused(window);
        let mut opts = dropdown_box().child(select_option(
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
        Some(opts)
    } else {
        None
    };
    group = group.child(thread_row(
        "Effort",
        Some(if !automatic && chosen_model.is_none() {
            "Pick a Model above to pin an effort level."
        } else if automatic || efforts.is_empty() {
            "No effort choices available."
        } else {
            "How hard the Model thinks."
        }),
        dropdown_wrap(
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
            menu,
            view,
            window,
            cx,
        ),
        palette,
        window,
    ));

    for (offered, on) in state.new_thread_switches() {
        let key = format!("threads-switch-{}", offered.id);
        let focus = view.focus_for(&key, cx);
        let label = offered.label().to_string();
        let description = offered.description.clone();
        group = group.child(thread_row(
            label.clone(),
            Some(&description),
            switch(
                key,
                format!("{label} for new threads"),
                on,
                enabled,
                WidgetCtx::new(&focus, focus.is_focused(window), palette),
                view.action_cb(cx, move |this, _, cx| {
                    this.state
                        .set_new_thread_switch(offered.id.clone(), !on, this.backend.as_ref());
                    cx.notify();
                }),
            )
            .aria_description(description.clone()),
            palette,
            window,
        ));
    }

    let mut options = vec![("", "Auto (default)".to_owned())];
    options.extend(STARTING_MODES.map(|id| (id, canonical_mode_name(id).unwrap_or(id).to_owned())));
    if configured_access && let Some(instance) = pinned {
        let scoped = |name: &str| format!("{name} ({} only)", instance.config.name);
        if let Some(mode) = crowbar_protocol::lever::AccessMode::parse(effective_mode) {
            options.push((effective_mode, scoped(&mode.display_name())));
        }
        if let Some(offer) = state.model_offer(&instance.config.id) {
            options.extend(
                offer
                    .modes
                    .iter()
                    .filter(|mode| {
                        mode.id != effective_mode
                            && !STARTING_MODES
                                .iter()
                                .any(|id| instance.config.kind.starting_mode(id) == mode.id)
                    })
                    .map(|mode| (mode.id.as_str(), scoped(&mode.name))),
            );
        }
    }
    let description = match effective_mode {
        "" => chosen_instance
            .as_deref()
            .and_then(|id| state.access_from_harness(id))
            .unwrap_or_else(|| format!("Codex uses its own access settings when set. {AUTO_START_HINT} Other ACP programs start in Ask first.")),
        "auto" => format!("Overrides Codex access settings. {AUTO_START_HINT}"),
        "ask-first" => "Asks before commands and edits unless already allowed. Codex starts in Read only.".into(),
        other => crowbar_protocol::lever::mode_description(other),
    };
    let mode_label = options
        .iter()
        .find(|(id, _)| *id == effective_mode)
        .map_or("Choose mode", |(_, label)| label.as_str())
        .to_owned();

    let mode_focus = view.focus_for(Dropdown::ThreadsMode.trigger(), cx);
    let mode_focused = mode_focus.is_focused(window);
    let menu = if open == Some(Dropdown::ThreadsMode) && enabled {
        let mut opts = dropdown_box();
        for (mode_id, label) in options {
            let id_owned = (!mode_id.is_empty()).then(|| mode_id.to_string());
            let opt_id = format!("threads-mode-opt-{mode_id}");
            let opt_focus = view.focus_for(&opt_id, cx);
            let opt_focused = opt_focus.is_focused(window);
            opts = opts.child(select_option(
                opt_id,
                label,
                effective_mode == mode_id,
                WidgetCtx::new(&opt_focus, opt_focused, palette),
                view.action_cb(cx, move |this, window, cx| {
                    this.close_dropdown(window, cx);
                    this.state.set_new_thread_mode(id_owned.clone(), this.backend.as_ref());
                    cx.notify();
                }),
            ));
        }
        Some(opts)
    } else {
        None
    };
    group = group.child(thread_row(
        "Mode",
        Some(&description),
        dropdown_wrap(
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
            menu,
            view,
            window,
            cx,
        ),
        palette,
        window,
    ));

    let titles = state.effective_titles();
    let title_instance = titles.instance.as_deref().and_then(|id| state.instance(id));
    let title_instance_id = titles.instance.clone();
    let title_model = titles.model.clone();

    let title_harness_label = title_instance.map_or_else(|| TITLES_OWN_HARNESS.into(), |i| harness_choice(state, i));

    let automatic_title = title_instance_id
        .as_deref()
        .is_some_and(|id| state.chooses_own_model(id));
    let title_default_model_label = if automatic_title {
        "Harness default"
    } else if title_instance.is_some_and(|i| i.config.kind.has_small_title_model()) {
        "Its small Model"
    } else {
        "Its default Model"
    };

    let title_models = model_choices(state, title_instance_id.as_deref());
    let title_model_label = model_choice(&title_models, title_model.as_deref(), title_default_model_label);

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
    let menu = if open == Some(Dropdown::TitlesHarness) && enabled {
        let own_focus = view.focus_for("titles-harness-opt-own", cx);
        let own_focused = own_focus.is_focused(window);
        let mut opts = dropdown_box().child(select_option(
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
                harness_choice(state, inst),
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
        Some(opts)
    } else {
        None
    };
    let mut titles_group = settings_group(palette).child(thread_row(
        "Harness",
        Some("Chooses who writes the title."),
        dropdown_wrap(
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
            menu,
            view,
            window,
            cx,
        ),
        palette,
        window,
    ));

    let title_model_enabled = enabled && title_instance_id.is_some() && (!automatic_title || title_model.is_some());
    let title_model_focus = view.focus_for(Dropdown::TitlesModel.trigger(), cx);
    let title_model_focused = title_model_focus.is_focused(window);
    let menu = if open == Some(Dropdown::TitlesModel) && title_model_enabled {
        let default_focus = view.focus_for("titles-model-opt-default", cx);
        let default_focused = default_focus.is_focused(window);
        let mut opts = dropdown_box().child(select_option(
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
        for (id, label) in title_models {
            let active = title_model.as_deref() == Some(id.as_str());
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
        Some(opts)
    } else {
        None
    };
    titles_group = titles_group.child(thread_row(
        "Model",
        Some(if title_instance_id.is_none() {
            "Choose a specific harness to override its default Model."
        } else if automatic_title {
            "This harness chooses its own Model."
        } else {
            "Used to write the title."
        }),
        dropdown_wrap(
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
            menu,
            view,
            window,
            cx,
        ),
        palette,
        window,
    ));

    page(state, palette)
        .when(compact(window), |d| d.gap(px(10.)))
        .child(page_title("Threads", palette))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(section_title("New threads", palette))
                .child(group)
                .when_some(last_pick_note(state), |d, note| {
                    d.child(
                        div()
                            .px(px(4.))
                            .text_size(palette.interface.px(TEXT_SUPPORTING))
                            .text_color(rgb(palette.muted))
                            .child(note),
                    )
                }),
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
                        .child(section_title("Titles", palette))
                        .child(
                            div()
                                .text_size(palette.interface.px(TEXT_SUPPORTING))
                                .text_color(rgb(palette.muted))
                                .child(TITLES_SUPPORTING),
                        ),
                )
                .child(titles_group)
                .when_some(title_fallback_note, |d, note| {
                    d.child(
                        div()
                            .px(px(4.0))
                            .text_size(palette.interface.px(TEXT_SUPPORTING))
                            .text_color(rgb(palette.muted))
                            .child(note),
                    )
                }),
        )
        .child(delegation_group(view, state, palette, window, cx))
        .child(view.saved_delegates.clone())
        .child(super::resources::limits(view, None, window, cx))
}

#[cfg(all(test, feature = "gallery"))]
#[test]
fn last_picked_only_names_a_model_for_the_same_harness() {
    let mut state = crate::gallery::state_for_scene("threads").unwrap();
    assert!(last_pick_note(&state).is_none());
    let mut saved = state.snapshot().clone();
    saved.new_thread.model = None;
    state.apply_snapshot(saved.clone());
    assert!(last_pick_note(&state).unwrap().contains("openai/gpt-5"));
    saved.new_thread.instance = Some("opencode-work".into());
    state.apply_snapshot(saved.clone());
    assert!(!last_pick_note(&state).unwrap().contains("openai/gpt-5"));
    saved.new_thread.instance = None;
    state.apply_snapshot(saved);
    assert!(last_pick_note(&state).unwrap().contains("openai/gpt-5"));
}
