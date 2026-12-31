use super::widgets::{
    WidgetCtx, dropdown_box, dropdown_wrap, section_title, select_option, select_trigger, settings_group, settings_row,
};
use super::{Dropdown, LeverSettingsView, Resource};
use gpui::{Context, Div, Window, div, prelude::*, px, rgb};

pub(super) fn limits(
    view: &LeverSettingsView,
    project: Option<&str>,
    window: &mut Window,
    cx: &mut Context<LeverSettingsView>,
) -> Div {
    let palette = view.palette;
    let heading = if project.is_some() {
        "Resource limits"
    } else {
        "Resource limits per project"
    };
    div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(section_title(heading, palette))
        .child(div()
            .text_size(palette.interface.px(crowbar_ui::TEXT_SUPPORTING))
            .text_color(rgb(palette.muted))
            .child("Threads, helpers and MCP servers share these limits where supported. Check their owners and usage in Activity (Ctrl+Shift+A in the drawer)."))
        .child(settings_group(palette)
            .child(limit(view, Resource::Cpu, project, window, cx))
            .child(limit(view, Resource::Memory, project, window, cx)))
}

fn limit(
    view: &LeverSettingsView,
    resource: Resource,
    project: Option<&str>,
    window: &mut Window,
    cx: &mut Context<LeverSettingsView>,
) -> Div {
    let palette = view.palette;
    let menu = Dropdown::Budget {
        resource,
        project: project.is_some(),
    };
    let trigger = menu.trigger();
    let snapshot = view.state.snapshot();
    let enabled = view.state.connected && snapshot.settings_error.is_none();
    let open = enabled && view.open_dropdown == Some(menu);
    let budgets = resource.limits(&snapshot.delegation.resources);
    let chosen = match project {
        None => Some(budgets.default),
        Some(id) => budgets.projects.get(id).copied(),
    };
    let current = chosen.unwrap_or(budgets.default);
    let values = open.then(|| {
        project
            .map(|_| None)
            .into_iter()
            .chain(resource.offer(current).into_iter().map(Some))
            .enumerate()
            .fold(dropdown_box(), |list, (i, value)| {
                let owner = project.map(str::to_owned);
                let name = format!("{trigger}-{i}");
                let label = value.map_or_else(
                    || format!("Use Lever Settings ({})", resource.label(budgets.default)),
                    |limit| resource.label(limit),
                );
                let focus = view.focus_for(&name, cx);
                list.child(select_option(
                    name,
                    label,
                    value == chosen,
                    WidgetCtx::new(&focus, focus.is_focused(window), palette),
                    view.action_cb(cx, move |this, window, cx| {
                        this.close_dropdown(window, cx);
                        if owner
                            .as_ref()
                            .is_none_or(|id| this.projects.current().is_some_and(|project| project.id == *id))
                        {
                            this.state
                                .set_resource_limit(owner.as_deref(), resource, value, this.backend.as_ref());
                        }
                        cx.notify();
                    }),
                ))
            })
    });
    let (name, info) = match resource {
        Resource::Cpu => ("CPU", "100% is one core. Work slows at the limit."),
        Resource::Memory => ("Memory", "Linux can end running work at the limit."),
    };
    let source = match (project, chosen) {
        (Some(_), None) => "Lever Settings",
        (Some(_), Some(_)) => "This project",
        (None, _) => "Default for each project",
    };
    let caption = format!("{source} · {info}");
    let focus = view.focus_for(&trigger, cx);
    let button = select_trigger(
        trigger,
        format!("{name} limit"),
        resource.label(current),
        open,
        enabled,
        WidgetCtx::new(&focus, focus.is_focused(window), palette),
        view.action_cb(cx, move |this, _, cx| {
            this.toggle_dropdown(menu);
            cx.notify();
        }),
    )
    .aria_description(caption.clone());
    settings_row(
        name,
        Some(&caption),
        dropdown_wrap(button, values, view, window, cx),
        palette,
    )
}
