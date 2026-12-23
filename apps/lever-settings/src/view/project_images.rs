// SPDX-License-Identifier: MIT

use super::browse::{PathField, path_field, path_problem};
use super::tasks::ImageEditor;
use super::widgets::{
    WidgetCtx, dropdown_box, dropdown_wrap, ghost_icon_action, message, page, page_title, select_option,
    select_trigger, settings_group, settings_row, subtle_button, switch,
};
use super::{Dropdown, LeverSettingsView, capabilities};
use crowbar_protocol::lever::{
    CapabilityAvailability, CapabilityBackend, CapabilityResolvedTarget, CapabilityTarget, ImageGenerationStatusWire,
    ProjectCapabilityRule as Rule, ProjectCapabilityStatus,
};
use gpui::{Context, Div, Window, div, prelude::*, px};
use std::collections::BTreeSet;
use std::path::Path;

fn editable(view: &LeverSettingsView) -> bool {
    view.state.connected
        && view.providers.connected
        && view.providers.error.is_none()
        && !view.providers.saving
        && view.state.snapshot().settings_error.is_none()
}

pub(super) fn manage(view: &LeverSettingsView, window: &Window, cx: &mut Context<LeverSettingsView>) -> Div {
    let focus = view.focus_for("manage-project-images", cx);
    settings_group(view.palette).child(settings_row(
        "Image generation",
        Some("Limit Providers and Harnesses for a folder and its subfolders."),
        subtle_button(
            "manage-project-images",
            "Manage",
            false,
            false,
            editable(view),
            WidgetCtx::new(&focus, focus.is_focused(window), view.palette),
            view.action_cb(cx, LeverSettingsView::open_project_images),
        )
        .aria_label("Manage image generation"),
        view.palette,
    ))
}

fn name(image: &ImageGenerationStatusWire, backend: CapabilityBackend, id: &str) -> String {
    match backend {
        CapabilityBackend::Provider => image.providers.iter().find(|p| p.id == id).map_or_else(
            || format!("Provider · {id} (missing)"),
            |p| format!("Provider · {}", p.name),
        ),
        CapabilityBackend::Harness => image.harnesses.iter().find(|h| h.instance == id).map_or_else(
            || format!("Harness · {id} (unavailable)"),
            |h| capabilities::harness_label(image, id, &h.name),
        ),
    }
}

fn label(image: &ImageGenerationStatusWire, rule: &Rule) -> String {
    match rule {
        Rule::Off {} => "Off".into(),
        Rule::Provider { provider, model } => {
            let backend = name(image, CapabilityBackend::Provider, provider);
            model
                .as_ref()
                .map_or_else(|| backend.clone(), |id| format!("{backend} / {id}"))
        }
        Rule::Harness { instance } => name(image, CapabilityBackend::Harness, instance),
        Rule::Allow { providers, harnesses } => {
            let names = providers
                .iter()
                .map(|id| name(image, CapabilityBackend::Provider, id))
                .chain(harnesses.iter().map(|id| name(image, CapabilityBackend::Harness, id)))
                .collect::<Vec<_>>();
            if names.is_empty() {
                "Off".into()
            } else {
                format!("Only {}", names.join(", "))
            }
        }
    }
}

fn summary(image: &ImageGenerationStatusWire, status: &ProjectCapabilityStatus) -> (String, String) {
    let inherited = if status.inherited.is_empty() {
        "Inherited · No enclosing folder limits".into()
    } else {
        status
            .inherited
            .iter()
            .map(|p| format!("Inherited from {} · {}", p.folder, label(image, &p.image_generation)))
            .collect::<Vec<_>>()
            .join("\n")
    };
    let effective = if matches!(image.configured, CapabilityTarget::Off) {
        "Off in Capabilities".into()
    } else {
        status
            .effective
            .as_ref()
            .map_or_else(|| "Use Capabilities".into(), |rule| label(image, rule))
    };
    let target = match &status.resolved {
        Some(CapabilityResolvedTarget::Provider {
            provider_name, model, ..
        }) => format!("Provider · {provider_name} / {model}"),
        Some(CapabilityResolvedTarget::Harness {
            instance, name, model, ..
        }) => capabilities::resolved_harness_label(image, instance, name, model.as_deref()),
        None if status.state == CapabilityAvailability::Off => String::new(),
        None => status.reason.clone().unwrap_or_else(|| match status.state {
            CapabilityAvailability::Ambiguous => "More than one target is ready.".into(),
            _ => "No allowed target is ready.".into(),
        }),
    };
    let effective = if status.resolved.is_some()
        && matches!(status.effective, Some(Rule::Harness { .. } | Rule::Provider { .. }))
    {
        format!("Effective · {target}")
    } else if target.is_empty() {
        format!("Effective · {effective}")
    } else {
        format!("Effective · {effective}\n{target}")
    };
    (inherited, effective)
}

enum Selection {
    Folder(String),
    Limit(Option<Rule>),
}

fn select(
    view: &LeverSettingsView,
    menu: Dropdown,
    title: &'static str,
    value: String,
    entries: Vec<(String, bool, Selection)>,
    window: &mut Window,
    cx: &mut Context<LeverSettingsView>,
) -> Div {
    let key = menu.trigger();
    let focus = view.focus_for(&key, cx);
    let open = editable(view) && view.open_dropdown == Some(menu);
    let options = open.then(|| {
        let mut list = dropdown_box();
        for (i, (text, selected, choice)) in entries.into_iter().enumerate() {
            let option = format!("{key}-{i}");
            let focus = view.focus_for(&option, cx);
            list = list.child(select_option(
                option,
                text,
                selected,
                WidgetCtx::new(&focus, focus.is_focused(window), view.palette),
                view.action_cb(cx, move |this, window, cx| {
                    this.close_dropdown(window, cx);
                    match &choice {
                        Selection::Folder(folder) => this.choose_image_folder(folder.clone(), window, cx),
                        Selection::Limit(rule) if !selected => this.set_image_limit(rule.clone(), window, cx),
                        Selection::Limit(_) => {}
                    }
                    cx.notify();
                }),
            ));
        }
        list
    });
    let trigger = select_trigger(
        key,
        title,
        value,
        open,
        editable(view),
        WidgetCtx::new(&focus, focus.is_focused(window), view.palette),
        view.action_cb(cx, move |this, _, cx| {
            this.toggle_dropdown(menu);
            cx.notify();
        }),
    )
    .when(view.providers.saving && focus.is_focused(window), |control| {
        control.track_focus(&focus)
    });
    settings_row(
        title,
        None,
        dropdown_wrap(trigger, options, view, window, cx),
        view.palette,
    )
}

fn folder_picker(
    view: &LeverSettingsView,
    editor: &ImageEditor,
    window: &mut Window,
    cx: &mut Context<LeverSettingsView>,
) -> Div {
    let mut folders = BTreeSet::new();
    if let Some(project) = view.projects.current() {
        folders.insert(project.primary.clone());
        folders.extend(project.folders.iter().cloned());
    }
    folders.extend(
        view.providers
            .status
            .project_capabilities
            .iter()
            .map(|p| p.folder.clone()),
    );
    if !editor.folder.is_empty() {
        folders.insert(editor.folder.clone());
    }
    let mut entries = folders
        .into_iter()
        .map(|path| (path.clone(), path == editor.folder, Selection::Folder(path)))
        .collect::<Vec<_>>();
    let another = "Another folder…";
    entries.push((
        another.into(),
        editor.folder.is_empty(),
        Selection::Folder(String::new()),
    ));
    let selected = if editor.folder.is_empty() {
        another.to_owned()
    } else {
        editor.folder.clone()
    };
    select(view, Dropdown::ImageFolder, "Folder", selected, entries, window, cx)
}

fn limit_picker(
    view: &LeverSettingsView,
    rule: Option<&Rule>,
    window: &mut Window,
    cx: &mut Context<LeverSettingsView>,
) -> Div {
    let image = &view.providers.status.image_generation;
    let allow = Rule::Allow {
        providers: BTreeSet::new(),
        harnesses: BTreeSet::new(),
    };
    let mut choices = vec![
        ("Inherit".into(), rule.is_none(), Selection::Limit(None)),
        (
            "Off".into(),
            matches!(rule, Some(Rule::Off {})),
            Selection::Limit(Some(Rule::Off {})),
        ),
        (
            "Choose allowed targets".into(),
            matches!(rule, Some(Rule::Allow { .. })),
            Selection::Limit(Some(allow)),
        ),
    ];
    for (text, target, selectable) in capabilities::choices(view, &image.configured) {
        if !selectable {
            continue;
        }
        let choice = match target {
            CapabilityTarget::Harness { instance } => Rule::Harness { instance },
            CapabilityTarget::Provider { provider, model } => Rule::Provider { provider, model },
            _ => continue,
        };
        choices.push((text, rule == Some(&choice), Selection::Limit(Some(choice))));
    }
    let value = choices
        .iter()
        .find(|(_, selected, _)| *selected)
        .map(|(label, _, _)| label.clone())
        .or_else(|| rule.map(|rule| label(image, rule)))
        .unwrap_or_default();
    select(view, Dropdown::ImageLimit, "This folder", value, choices, window, cx)
}

fn folder_rule(view: &LeverSettingsView) -> Option<&Rule> {
    let folder = &view.project_images.as_ref()?.folder;
    view.providers
        .status
        .project_capabilities
        .iter()
        .find(|p| Path::new(&p.folder) == Path::new(folder))
        .map(|p| &p.image_generation)
}

fn allowlist(
    view: &LeverSettingsView,
    mut rows: Div,
    rule: &Rule,
    window: &Window,
    cx: &mut Context<LeverSettingsView>,
) -> Div {
    let Rule::Allow { providers, harnesses } = rule else {
        return rows;
    };
    let image = &view.providers.status.image_generation;
    let mut ids = providers.clone();
    ids.extend(image.providers.iter().map(|p| p.id.clone()));
    let mut instances = harnesses.clone();
    instances.extend(image.harnesses.iter().map(|h| h.instance.clone()));
    for (backend, keys) in [
        (CapabilityBackend::Provider, ids),
        (CapabilityBackend::Harness, instances),
    ] {
        for id in keys {
            let key = format!("allowed-{backend:?}-{id}");
            let focus = view.focus_for(&key, cx);
            let on = rule.permits(backend, &id);
            let text = name(image, backend, &id);
            let blocked = on
                && view
                    .project_images
                    .as_ref()
                    .and_then(|editor| editor.preview.as_ref()?.as_ref().ok())
                    .is_some_and(|status| {
                        status
                            .inherited
                            .iter()
                            .any(|p| !p.image_generation.permits(backend, &id))
                    });
            let hint = blocked.then_some("Blocked by an enclosing folder");
            let label = match hint {
                Some(reason) => format!("Allow {text}. {reason}"),
                None => format!("Allow {text}"),
            };
            let toggle = switch(
                key,
                label,
                on,
                editable(view),
                WidgetCtx::new(&focus, focus.is_focused(window), view.palette),
                view.action_cb(cx, move |this, window, cx| {
                    let Some(Rule::Allow {
                        mut providers,
                        mut harnesses,
                    }) = folder_rule(this).cloned()
                    else {
                        return;
                    };
                    let selected = match backend {
                        CapabilityBackend::Provider => &mut providers,
                        CapabilityBackend::Harness => &mut harnesses,
                    };
                    if on {
                        selected.remove(&id);
                    } else {
                        selected.insert(id.clone());
                    }
                    this.set_image_limit(Some(Rule::Allow { providers, harnesses }), window, cx);
                }),
            )
            .when(view.providers.saving && focus.is_focused(window), |control| {
                control.track_focus(&focus)
            });
            rows = rows.child(settings_row(div().truncate().child(text), hint, toggle, view.palette));
        }
    }
    rows
}

pub(super) fn render(
    view: &LeverSettingsView,
    editor: &ImageEditor,
    window: &mut Window,
    cx: &mut Context<LeverSettingsView>,
) -> Div {
    let palette = view.palette;
    let back = view.focus_for("back-to-projects", cx);
    let mut body = page(&view.state, palette)
        .gap(px(12.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(12.))
                .child(ghost_icon_action(
                    "back-to-projects",
                    "‹ Projects",
                    "Back to Projects",
                    false,
                    true,
                    WidgetCtx::new(&back, back.is_focused(window), palette),
                    view.action_cb(cx, LeverSettingsView::close_project_images),
                ))
                .child(page_title("Image generation", palette)),
        )
        .child(settings_group(palette).child(folder_picker(view, editor, window, cx)));
    if editor.folder.is_empty() {
        let focus = view.focus_for("check-image-folder", cx);
        let row = body.child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    path_field(view, PathField::ImageFolder, editable(view), palette, window, cx)
                        .flex_1()
                        .min_w_0(),
                )
                .child(subtle_button(
                    "check-image-folder",
                    "Check folder",
                    true,
                    false,
                    editable(view) && !view.image_folder_input.read(cx).is_empty(),
                    WidgetCtx::new(&focus, focus.is_focused(window), palette),
                    view.action_cb(cx, |this, window, cx| {
                        let folder = this.image_folder_input.read(cx).text().to_string();
                        this.choose_image_folder(folder, window, cx);
                    }),
                )),
        );
        return row.children(path_problem(view, PathField::ImageFolder, palette, cx));
    }
    let rule = folder_rule(view);
    let mut rows = settings_group(palette).child(limit_picker(view, rule, window, cx));
    if let Some(rule) = rule {
        rows = allowlist(view, rows, rule, window, cx);
    }
    body = body.child(message(
        "image-folder-scope",
        "Enclosing limits apply to this folder and its subfolders. Inherit removes only this folder’s limit.".into(),
        palette.muted,
        palette,
    ));
    match &editor.preview {
        Some(Ok(status)) => {
            let (inherited, effective) = summary(&view.providers.status.image_generation, status);
            body = body
                .child(message("inherited-image-limit", inherited, palette.muted, palette))
                .child(message("effective-image-limit", effective, palette.text, palette));
        }
        Some(Err(error)) => {
            let focus = view.focus_for("retry-image-folder", cx);
            body = body
                .child(message("image-folder-problem", error.clone(), palette.warning, palette))
                .child(subtle_button(
                    "retry-image-folder",
                    "Check again",
                    false,
                    false,
                    editable(view),
                    WidgetCtx::new(&focus, focus.is_focused(window), palette),
                    view.action_cb(cx, |this, _, cx| {
                        this.refresh_project_images(cx);
                        cx.notify();
                    }),
                ));
        }
        None => {
            body = body.child(message(
                "image-folder-check",
                "Checking folder limits…".into(),
                palette.muted,
                palette,
            ));
        }
    }
    body.child(rows)
}
