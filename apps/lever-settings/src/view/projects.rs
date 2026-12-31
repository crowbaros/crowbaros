use super::threads::harness_choice;
use super::widgets::{
    Choice, WidgetCtx, dropdown_box, dropdown_wrap, message, page, page_title, section_title, select_option,
    select_trigger, settings_group, settings_row, subtle_button,
};
use super::{Dropdown, LeverSettingsView};
use crate::state::DelegateLimit;
use crate::state::projects::{Field, defaults, limits, permits_mode, resolved};
use crowbar_protocol::lever::{InstanceState, ProjectSummary, STARTING_MODES, StartSource, SwitchInfo, mode_name};
use gpui::{Context, Window, div, prelude::*, px};

fn project_picker(view: &LeverSettingsView, window: &mut Window, cx: &mut Context<LeverSettingsView>) -> gpui::Div {
    let menu = Dropdown::Project;
    let projects = &view.projects;
    let selected = projects.current();
    let key = menu.trigger();
    let focus = view.focus_for(&key, cx);
    let enabled = view.state.connected && projects.loaded && !projects.items.is_empty();
    let open = enabled && view.open_dropdown == Some(menu);
    let options = open.then(|| {
        let mut list = dropdown_box();
        for item in &projects.items {
            let key = format!("project-option-{}", item.id);
            let id = item.id.clone();
            let focus = view.focus_for(&key, cx);
            list = list.child(select_option(
                key,
                item.primary.clone(),
                selected.is_some_and(|p| p.id == item.id),
                WidgetCtx::new(&focus, focus.is_focused(window), view.palette),
                view.action_cb(cx, move |this, window, cx| {
                    this.close_dropdown(window, cx);
                    this.open_project(id.clone());
                    cx.notify();
                }),
            ));
        }
        list
    });
    let trigger = select_trigger(
        key,
        "Project",
        selected.map_or_else(|| "Choose a project".to_string(), |p| p.name.clone()),
        open,
        enabled,
        WidgetCtx::new(&focus, focus.is_focused(window), view.palette),
        view.action_cb(cx, move |this, _, cx| {
            this.toggle_dropdown(menu);
            cx.notify();
        }),
    );
    let path = selected.map_or("Choose an available project.", |p| p.primary.as_str());
    settings_group(view.palette).child(settings_row(
        "Project folder",
        Some(path),
        dropdown_wrap(trigger.aria_description(path.to_string()), options, view, window, cx),
        view.palette,
    ))
}

fn options(view: &LeverSettingsView, project: &ProjectSummary, field: Field) -> Vec<(String, Choice)> {
    let state = &view.state;
    let snapshot = state.snapshot();
    if field == Field::Harness {
        return snapshot
            .instances
            .iter()
            .filter(|inst| inst.config.enabled && inst.state != InstanceState::Off)
            .map(|inst| (inst.config.id.clone(), harness_choice(state, inst).into()))
            .collect();
    }
    let Some((id, _)) = defaults(&project.start, snapshot).instance(&snapshot.instances) else {
        return vec![];
    };
    let Some(instance) = state.instance(id) else {
        return vec![];
    };
    let choices = view.projects.choices.as_ref();
    let offer = choices.map(|c| &c.offer);
    match field {
        Field::Model => {
            let Some(offer) = offer.filter(|o| o.supported) else {
                return vec![];
            };
            offer
                .models
                .iter()
                .filter(|m| !instance.config.models.hidden.contains(&m.id))
                .map(|m| {
                    let name = if offer
                        .models
                        .iter()
                        .any(|other| other.id != m.id && other.label() == m.label())
                    {
                        format!("{} · {}", m.label(), m.id)
                    } else {
                        m.label().to_string()
                    };
                    (
                        m.id.clone(),
                        Choice {
                            label: name.into(),
                            starred: m.starred,
                        },
                    )
                })
                .collect()
        }
        Field::Effort => choices
            .and_then(|c| c.efforts.as_ref())
            .into_iter()
            .flatten()
            .map(|e| (e.id.clone(), e.label().to_string().into()))
            .collect(),
        Field::Mode => {
            let modes = offer.map_or(&[][..], |o| o.modes.as_slice());
            let mut ids = if modes.is_empty() && !instance.config.kind.configured_access() {
                STARTING_MODES.to_vec()
            } else {
                modes.iter().map(|m| m.id.as_str()).collect()
            };
            if instance.config.kind.starting_mode("auto") == "full-access" && !ids.contains(&"auto") {
                let at = ids.iter().position(|id| *id == "full-access").unwrap_or(ids.len());
                ids.insert(at, "auto");
            }
            ids.into_iter()
                .filter(|mode| permits_mode(snapshot, instance, offer, mode))
                .map(|mode| {
                    let label = if mode == "read-only" && instance.config.kind.configured_access() {
                        "Ask first (Read only)".to_string()
                    } else if mode == "auto" && instance.config.kind.starting_mode("auto") == "full-access" {
                        "Auto (Full access)".to_string()
                    } else {
                        mode_name(mode, modes)
                    };
                    (mode.to_string(), label.into())
                })
                .collect()
        }
        Field::Harness => Vec::new(),
    }
}

fn preference(
    view: &LeverSettingsView,
    project: &ProjectSummary,
    field: Field,
    window: &mut Window,
    cx: &mut Context<LeverSettingsView>,
) -> gpui::Div {
    let projects = &view.projects;
    let palette = view.palette;
    let menu = Dropdown::ProjectStart(field);
    let key = menu.trigger();
    let focus = view.focus_for(&key, cx);
    let snapshot = view.state.snapshot();
    let enabled = view.state.connected && snapshot.settings_error.is_none();
    let open = enabled && view.open_dropdown == Some(menu);
    let entries = options(view, project, field);
    let current = field.value(&project.start);
    let value = resolved(field, project, snapshot, projects.choices.as_ref());
    let id = current.or_else(|| value.map(|(id, _)| id));
    let source = if current.is_some() {
        StartSource::Project
    } else {
        value.map_or(StartSource::Harness, |(_, source)| source)
    };
    let caption = match (source, field) {
        (StartSource::Project, _) => "This project · Reset in the menu",
        (StartSource::Harness, Field::Harness) => "Lever Settings",
        (StartSource::Harness, Field::Mode) => projects
            .choices
            .as_ref()
            .and_then(|c| c.offer.access_source)
            .map_or_else(|| source.label(), |s| s.label()),
        _ => source.label(),
    };
    let value_label = match id {
        Some(id) => entries.iter().find(|(key, _)| key == id).map_or_else(
            || {
                if field == Field::Mode {
                    let instance = defaults(&project.start, snapshot)
                        .instance(&snapshot.instances)
                        .and_then(|(key, _)| view.state.instance(key));
                    if id == "auto" && instance.is_some_and(|i| i.config.kind.starting_mode("auto") == "full-access") {
                        "Auto (Full access)".into()
                    } else {
                        mode_name(id, &[]).into()
                    }
                } else {
                    id.to_string().into()
                }
            },
            |(_, name)| name.clone(),
        ),
        None if field == Field::Harness => "None available".into(),
        None if field == Field::Mode => "Folder access".into(),
        None => "Harness default".into(),
    };
    let choices = open.then(|| {
        let reset_id = format!("{key}-inherit");
        let focus = view.focus_for(&reset_id, cx);
        let mut list = dropdown_box().child(select_option(
            reset_id,
            "Use Lever Settings",
            current.is_none(),
            WidgetCtx::new(&focus, focus.is_focused(window), palette),
            view.action_cb(cx, move |this, window, cx| {
                this.close_dropdown(window, cx);
                this.save_project(field, None, cx);
                cx.notify();
            }),
        ));
        for (index, (id, label)) in entries.into_iter().enumerate() {
            let option = format!("{key}-choice-{index}");
            let focus = view.focus_for(&option, cx);
            list = list.child(select_option(
                option,
                label,
                current == Some(id.as_str()),
                WidgetCtx::new(&focus, focus.is_focused(window), palette),
                view.action_cb(cx, move |this, window, cx| {
                    this.close_dropdown(window, cx);
                    this.save_project(field, Some(id.clone()), cx);
                    cx.notify();
                }),
            ));
        }
        list
    });
    let trigger = select_trigger(
        key,
        format!("Project {}", field.label()),
        value_label,
        open,
        enabled,
        WidgetCtx::new(&focus, focus.is_focused(window), palette),
        view.action_cb(cx, move |this, _, cx| {
            if this.projects.saving {
                return;
            }
            this.toggle_dropdown(menu);
            if this.open_dropdown == Some(menu) && field != Field::Harness && this.projects.choices.is_none() {
                this.inspect_project(false, cx);
            }
            cx.notify();
        }),
    )
    .aria_description(caption);
    settings_row(
        field.label(),
        Some(caption),
        dropdown_wrap(trigger, choices, view, window, cx),
        palette,
    )
}

fn switch_preference(
    view: &LeverSettingsView,
    project: &ProjectSummary,
    index: usize,
    (offered, on, source): (SwitchInfo, bool, StartSource),
    window: &mut Window,
    cx: &mut Context<LeverSettingsView>,
) -> gpui::Div {
    let palette = view.palette;
    let menu = Dropdown::ProjectSwitch(index);
    let key = menu.trigger();
    let focus = view.focus_for(&key, cx);
    let enabled = view.state.connected && view.state.snapshot().settings_error.is_none();
    let open = enabled && view.open_dropdown == Some(menu);
    let saved = project.start.switches.get(&offered.id).copied();
    let word = |on: bool| if on { "On" } else { "Off" };
    let label = offered.label().to_string();
    let source = if source == StartSource::Project {
        "This project · Reset in the menu"
    } else {
        source.label()
    };
    let description = format!("{source}. {}", offered.description);
    let choices = open.then(|| {
        let mut list = dropdown_box();
        for (option, name, value) in [
            ("inherit", "Use Lever Settings", None),
            ("on", "On", Some(true)),
            ("off", "Off", Some(false)),
        ] {
            let id = offered.id.clone();
            let option = format!("{key}-{option}");
            let focus = view.focus_for(&option, cx);
            list = list.child(select_option(
                option,
                name,
                saved == value,
                WidgetCtx::new(&focus, focus.is_focused(window), palette),
                view.action_cb(cx, move |this, window, cx| {
                    this.close_dropdown(window, cx);
                    this.save_project_switch(id.clone(), value, cx);
                    cx.notify();
                }),
            ));
        }
        list
    });
    let trigger = select_trigger(
        key,
        format!("Project {label}"),
        word(on),
        open,
        enabled,
        WidgetCtx::new(&focus, focus.is_focused(window), palette),
        view.action_cb(cx, move |this, _, cx| {
            if !this.projects.saving {
                this.toggle_dropdown(menu);
                cx.notify();
            }
        }),
    )
    .aria_description(description.clone());
    settings_row(
        label,
        Some(&description),
        dropdown_wrap(trigger, choices, view, window, cx),
        palette,
    )
}

pub(super) fn render(view: &LeverSettingsView, window: &mut Window, cx: &mut Context<LeverSettingsView>) -> gpui::Div {
    if let Some(editor) = &view.project_images {
        return super::project_images::render(view, editor, window, cx);
    }
    let instructed = view.state.connected && view.projects.loaded && view.projects.current().is_some();
    project_settings(view, window, cx)
        .when(instructed, |body| {
            body.child(view.instructions.clone())
                .child(settings_group(view.palette).child(super::paired_home::entry(view, window, cx)))
        })
        .when(view.state.connected, |body| {
            body.child(super::project_images::manage(view, window, cx))
        })
}

fn project_limit(
    view: &LeverSettingsView,
    project: &ProjectSummary,
    window: &mut Window,
    cx: &mut Context<LeverSettingsView>,
) -> gpui::Div {
    let palette = view.palette;
    let menu = Dropdown::ProjectLimit;
    let key = menu.trigger();
    let focus = view.focus_for(&key, cx);
    let snapshot = view.state.snapshot();
    let enabled = view.state.connected && snapshot.settings_error.is_none();
    let open = enabled && view.open_dropdown == Some(menu);
    let current = snapshot.delegation.project_limits.get(&project.id).copied();
    let limit = snapshot.delegation.project_limit(&project.id);
    let caption = if current.is_some() {
        "This project · Reset in the menu"
    } else {
        "Lever Settings · Shared across threads in this project"
    };
    let choices = open.then(|| {
        let values = DelegateLimit::PerProject.choices(limit).into_iter().map(Some);
        std::iter::once(None).chain(values).fold(dropdown_box(), |list, value| {
            let id = project.id.clone();
            let option = format!("{key}-{}", value.map_or_else(|| "inherit".into(), |n| n.to_string()));
            let focus = view.focus_for(&option, cx);
            list.child(select_option(
                option,
                value.map_or_else(
                    || format!("Use Lever Settings ({})", snapshot.delegation.per_project),
                    |n| n.to_string(),
                ),
                current == value,
                WidgetCtx::new(&focus, focus.is_focused(window), palette),
                view.action_cb(cx, move |this, window, cx| {
                    this.close_dropdown(window, cx);
                    if this.projects.current().is_some_and(|project| project.id == id) {
                        this.state.set_project_limit(&id, value, this.backend.as_ref());
                    }
                    cx.notify();
                }),
            ))
        })
    });
    let trigger = select_trigger(
        key,
        "Delegates at once in this project",
        limit.to_string(),
        open,
        enabled,
        WidgetCtx::new(&focus, focus.is_focused(window), palette),
        view.action_cb(cx, move |this, _, cx| {
            this.toggle_dropdown(menu);
            cx.notify();
        }),
    )
    .aria_description(caption);
    settings_row(
        "Delegates at once",
        Some(caption),
        dropdown_wrap(trigger, choices, view, window, cx),
        palette,
    )
}

fn project_settings(view: &LeverSettingsView, window: &mut Window, cx: &mut Context<LeverSettingsView>) -> gpui::Div {
    let projects = &view.projects;
    let palette = view.palette;
    let snapshot = view.state.snapshot();
    let mut body = page(&view.state, palette)
        .gap(px(12.))
        .child(page_title("Projects", palette));
    if !view.state.connected {
        return body;
    }
    if !projects.loaded {
        return body.child(message(
            "projects-loading",
            projects.error.clone().unwrap_or_else(|| "Looking for projects…".into()),
            palette.muted,
            palette,
        ));
    }
    let empty = projects.items.is_empty();
    if !empty {
        body = body.child(project_picker(view, window, cx));
    }
    let Some(project) = projects.current() else {
        let (id, says, color) = if empty {
            (
                "projects-empty",
                "Open a folder from the Agent drawer to set its starting choices.",
                palette.muted,
            )
        } else {
            (
                "project-gone",
                "This project is no longer available. Choose a project above.",
                palette.warning,
            )
        };
        return body.child(
            super::project_actions::stranded(view, window, cx)
                .unwrap_or_else(|| div().child(message(id, says.into(), color, palette))),
        );
    };
    let focus = view.focus_for("project-check", cx);
    let check = subtle_button(
        "project-check",
        if projects.checking {
            "Checking…"
        } else {
            "Check choices"
        },
        false,
        false,
        snapshot.settings_error.is_none()
            && defaults(&project.start, snapshot)
                .instance(&snapshot.instances)
                .and_then(|(id, _)| view.state.instance(id))
                .is_some_and(|i| i.config.enabled && i.state != InstanceState::Off),
        WidgetCtx::new(&focus, focus.is_focused(window), palette),
        view.action_cb(cx, |this, _, cx| {
            this.inspect_project(true, cx);
        }),
    );
    body = body.child(
        div()
            .flex()
            .items_center()
            .justify_between()
            .child(section_title("New threads", palette))
            .child(check),
    );
    let mut rows = settings_group(palette);
    for field in Field::ALL {
        rows = rows.child(preference(view, project, field, window, cx));
        if field == Field::Effort {
            for (index, offered) in projects.switches(snapshot).into_iter().enumerate() {
                rows = rows.child(switch_preference(view, project, index, offered, window, cx));
            }
        }
    }
    body = body.child(rows);
    if let Some(error) = projects.problem(snapshot) {
        body = body.child(message("project-problem", error, palette.warning, palette));
    } else {
        let note = if projects.saving {
            "Saving project choices…"
        } else if projects.checking {
            "Checking choices in this folder…"
        } else {
            "Saving a Model, Effort or Mode also saves the harness. A choice in the drawer takes priority. Existing threads keep their settings."
        };
        body = body.child(message("project-priority", note.into(), palette.muted, palette));
    }
    let note = limits(snapshot, project);
    let id = project.id.clone();
    body.when(!note.is_empty(), |d| {
        d.child(message("project-limits-note", note, palette.muted, palette))
    })
    .child(section_title("Delegation", palette))
    .child(settings_group(palette).child(project_limit(view, project, window, cx)))
    .child(super::resources::limits(view, Some(&id), window, cx))
    .child(super::project_actions::render(view, &id, window, cx))
}
