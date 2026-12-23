// SPDX-License-Identifier: MIT
use super::icons::Icon;
use super::widgets::{
    DISABLED_TEXT, PAGE_WIDTH, WidgetCtx, dropdown_box, dropdown_wrap, ghost_icon_action, input_field, message,
    mono_value, named_action, section_title, select_option, select_trigger, settings_group, settings_row,
    subtle_button, switch,
};
use super::{Dropdown, LeverSettingsView};
use crate::state::project_actions::{ActionForm, Change};
use crowbar_protocol::lever::{ProjectInfo, ProjectScript, ProjectSetupTrust};
use crowbar_ui::{FONT_MONO, SIDEBAR_WIDTH, TEXT_BODY, TEXT_SUPPORTING};
use gpui::{Context, Div, Focusable, FontWeight, Role, Window, div, prelude::*, px, rgb};
use std::sync::Arc;

const COPY_TRUST: &str = "Proposed when the Agent starts a thread in a new copy. The switch trusts nothing. You approve the exact command before it runs.";
const GONE: &str =
    "This project is no longer available, so this action can’t be saved. Copy any text you need, then choose Cancel.";

type Pressed = fn(&mut LeverSettingsView, &str, &str, &mut Window, &mut Context<LeverSettingsView>);

fn editable(view: &LeverSettingsView) -> bool {
    view.state.connected && !view.projects.actions.saving && view.projects.actions.form.is_none()
}

fn on_action(
    view: &LeverSettingsView,
    cx: &Context<LeverSettingsView>,
    project: &str,
    id: &str,
    pressed: Pressed,
) -> impl Fn(&mut Window, &mut gpui::App) + 'static {
    let (project, id) = (project.to_owned(), id.to_owned());
    view.action_cb(cx, move |this, window, cx| pressed(this, &project, &id, window, cx))
}

fn row(
    view: &LeverSettingsView,
    info: &ProjectInfo,
    index: usize,
    window: &Window,
    cx: &mut Context<LeverSettingsView>,
) -> Div {
    let palette = view.palette;
    let script = &info.scripts[index];
    let (project, id, name) = (info.id.as_str(), script.id.as_str(), script.name.as_str());
    let enabled = editable(view);
    let arrow = |key: &str, icon: Icon, label: String, enabled: bool, pressed: Pressed, cx: &mut Context<_>| {
        let key = format!("{key}-{id}");
        let focus = view.focus_for(&key, cx);
        let focused = focus.is_focused(window);
        ghost_icon_action(
            key,
            icon.draw(15., if focused { palette.text } else { palette.muted }),
            label,
            false,
            enabled,
            WidgetCtx::new(&focus, focused, palette),
            on_action(view, cx, project, id, pressed),
        )
        .size(palette.grow(28.))
        .px_0()
    };
    let up = arrow(
        "action-up",
        Icon::Earlier,
        format!("Move {name} up"),
        enabled && index > 0,
        |this, project, id, window, cx| shift_action(this, project, id, true, window, cx),
        cx,
    );
    let down = arrow(
        "action-down",
        Icon::Later,
        format!("Move {name} down"),
        enabled && index + 1 < info.scripts.len(),
        |this, project, id, window, cx| shift_action(this, project, id, false, window, cx),
        cx,
    );
    let word = |key: &str, text: &'static str, danger: bool, pressed: Pressed, cx: &mut Context<_>| {
        let key = format!("{key}-{id}");
        let focus = view.focus_for(&key, cx);
        named_action(
            key,
            text,
            format!("{text} {name}"),
            danger,
            enabled,
            WidgetCtx::new(&focus, focus.is_focused(window), palette),
            on_action(view, cx, project, id, pressed),
        )
    };
    let edit = word(
        "action-edit",
        "Edit",
        false,
        |this, project, id, window, cx| {
            if this.projects.actions.edit(project, id) {
                open_action_form(this, window, cx);
            }
        },
        cx,
    );
    let remove = word(
        "action-remove",
        "Remove",
        true,
        |this, project, id, window, cx| {
            let change = this.projects.actions.remove(project, id);
            save_action(this, change, "action-undo", window, cx);
        },
        cx,
    );
    let key = format!("action-copy-{id}");
    let focus = view.focus_for(&key, cx);
    let on = script.run_on_copy_create;
    let after_copy = switch(
        key,
        format!("Run {name} after creating a copy"),
        on,
        enabled,
        WidgetCtx::new(&focus, focus.is_focused(window), palette),
        on_action(view, cx, project, id, |this, project, id, window, cx| {
            let on = this
                .projects
                .actions
                .info(project)
                .and_then(|info| info.scripts.iter().find(|script| script.id == id))
                .is_some_and(|script| script.run_on_copy_create);
            let change = this.projects.actions.run_after_copy(project, id, !on);
            save_action(this, change, &format!("action-copy-{id}"), window, cx);
        }),
    );
    div()
        .w_full()
        .py(px(4.))
        .child(
            div()
                .w_full()
                .px(px(16.))
                .py(px(4.))
                .flex()
                .flex_wrap()
                .items_center()
                .gap_x(px(8.))
                .child(
                    div()
                        .id(format!("action-name-{id}"))
                        .role(Role::Label)
                        .aria_label(format!("{name}: {}", script.command))
                        .flex_1()
                        .min_w(palette.grow(120.))
                        .text_size(palette.interface.px(TEXT_BODY))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(name.to_owned()),
                )
                .child(div().flex().items_center().children([up, down, edit, remove])),
        )
        .child(
            div()
                .w_full()
                .px(px(16.))
                .pb(px(4.))
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(
                    mono_value(script.command.clone(), palette)
                        .w_full()
                        .text_color(rgb(palette.text)),
                )
                .when(!info.folders.is_empty(), |details| {
                    let folder = script.folder.as_ref().unwrap_or(&info.path);
                    details.child(mono_value(folder.clone(), palette).w_full())
                }),
        )
        .child(settings_row(
            div()
                .text_size(palette.interface.px(TEXT_SUPPORTING))
                .font_weight(FontWeight::NORMAL)
                .text_color(rgb(palette.muted))
                .child("Run after creating a copy"),
            None,
            after_copy,
            palette,
        ))
}

fn fits_field(command: &str, view: &LeverSettingsView, window: &Window) -> bool {
    let palette = view.palette;
    let face = palette.mono;
    let run = gpui::TextRun {
        len: command.len(),
        font: gpui::font(FONT_MONO),
        ..Default::default()
    };
    let line = window
        .text_system()
        .shape_line(command.to_owned().into(), face.px(TEXT_SUPPORTING), &[run], None);
    let page = (window.viewport_size().width - palette.grow(SIDEBAR_WIDTH) - px(40.)).min(px(PAGE_WIDTH));
    line.width() <= page - px(56.)
}

fn labelled(label: &'static str, field: impl IntoElement, view: &LeverSettingsView) -> Div {
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(
            div()
                .text_size(view.palette.interface.px(TEXT_SUPPORTING))
                .font_weight(FontWeight::SEMIBOLD)
                .child(label),
        )
        .child(field)
}

fn folder_choice(
    view: &LeverSettingsView,
    info: &ProjectInfo,
    form: &ActionForm,
    window: &mut Window,
    cx: &mut Context<LeverSettingsView>,
) -> Div {
    let menu = Dropdown::ActionFolder;
    let key = menu.trigger();
    let palette = view.palette;
    let enabled = view.state.connected && !view.projects.actions.saving;
    let open = enabled && view.open_dropdown == Some(menu);
    let chosen = form.script.folder.as_ref().unwrap_or(&info.path);
    let options = open.then(|| {
        let mut list = dropdown_box();
        for (index, path) in std::iter::once(&info.path).chain(&info.folders).enumerate() {
            let key = format!("action-folder-{index}");
            let focus = view.focus_for(&key, cx);
            let folder = (index > 0).then(|| path.clone());
            list = list.child(select_option(
                key,
                path.clone(),
                path == chosen,
                WidgetCtx::new(&focus, focus.is_focused(window), palette),
                view.action_cb(cx, move |this, window, cx| {
                    this.close_dropdown(window, cx);
                    if let Some(form) = &mut this.projects.actions.form {
                        form.script.folder.clone_from(&folder);
                    }
                    cx.notify();
                }),
            ));
        }
        list
    });
    let focus = view.focus_for(key, cx);
    let trigger = select_trigger(
        key,
        "Folder",
        chosen.clone(),
        open,
        enabled,
        WidgetCtx::new(&focus, focus.is_focused(window), palette),
        view.action_cb(cx, move |this, _, cx| {
            this.toggle_dropdown(menu);
            cx.notify();
        }),
    );
    settings_row(
        "Folder",
        None,
        dropdown_wrap(trigger, options, view, window, cx),
        palette,
    )
    .px_0()
}

fn form(
    view: &LeverSettingsView,
    info: &ProjectInfo,
    form: &ActionForm,
    window: &mut Window,
    cx: &mut Context<LeverSettingsView>,
) -> gpui::Stateful<Div> {
    let palette = view.palette;
    let actions = &view.projects.actions;
    let gone = view.projects.current().is_none_or(|project| project.id != form.project);
    let ready = view.state.connected && !actions.saving && !gone;
    let title = if form.adding() { "New action" } else { "Edit action" };
    let command = form.script.command.trim();
    let copy = view.focus_for("action-form-copy", cx);
    let cancel = view.focus_for("action-cancel", cx);
    let save = view.focus_for("action-save", cx);
    let after_copy = switch(
        "action-form-copy",
        "Run this action after creating a copy",
        form.script.run_on_copy_create,
        ready,
        WidgetCtx::new(&copy, copy.is_focused(window), palette),
        view.action_cb(cx, |this, _, cx| {
            if let Some(form) = &mut this.projects.actions.form {
                form.script.run_on_copy_create ^= true;
            }
            cx.notify();
        }),
    );
    div()
        .id("action-form")
        .role(Role::Group)
        .aria_label(title)
        .w_full()
        .px(px(16.))
        .py(px(10.))
        .flex()
        .flex_col()
        .gap(px(10.))
        .child(
            div()
                .text_size(palette.interface.px(TEXT_BODY))
                .font_weight(FontWeight::SEMIBOLD)
                .child(title),
        )
        .child(
            labelled("Name", input_field(view.action_name_input.clone()), view).children(
                form.name_problem()
                    .map(|says| message("action-name-problem", says.into(), palette.danger, palette)),
            ),
        )
        .child(
            labelled("Command", input_field(view.action_command_input.clone()), view)
                .when(
                    !fits_field(command, view, window) && form.command_problem().is_none(),
                    |field| {
                        field.child(
                            div()
                                .id("action-whole-command")
                                .role(Role::Label)
                                .aria_label(format!("Whole command: {command}"))
                                .max_h(palette.grow(120.))
                                .overflow_y_scroll()
                                .child(
                                    mono_value(command.to_owned(), palette)
                                        .w_full()
                                        .text_color(rgb(palette.text)),
                                ),
                        )
                    },
                )
                .child(match form.command_problem() {
                    Some(says) => message("action-command-problem", says.into(), palette.danger, palette),
                    None => message(
                        "action-command-help",
                        "One line of shell. Join steps with && and keep passwords and keys out of it.".into(),
                        palette.muted,
                        palette,
                    ),
                }),
        )
        .when(!info.folders.is_empty() && !gone, |fields| {
            fields.child(folder_choice(view, info, form, window, cx))
        })
        .child(
            div()
                .child(settings_row("Run after creating a copy", None, after_copy, palette).px_0())
                .child(message("action-form-trust", COPY_TRUST.into(), palette.muted, palette)),
        )
        .children(gone.then(|| message("action-gone", GONE.into(), palette.warning, palette)))
        .children(actions.conflict().filter(|_| !gone).map(|(says, now)| {
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(message("action-conflict", says.into(), palette.warning, palette))
                .children(now.map(|now| {
                    let folder = now.folder.as_ref().unwrap_or(&info.path);
                    div()
                        .id("action-saved-now")
                        .role(Role::Label)
                        .aria_label(format!("Saved now: {}: {} in {folder}", now.name, now.command))
                        .max_h(palette.grow(120.))
                        .overflow_y_scroll()
                        .child(
                            mono_value(format!("{} · {}", now.name, now.command), palette)
                                .text_color(rgb(palette.text)),
                        )
                        .when(!info.folders.is_empty(), |saved| {
                            saved.child(mono_value(folder.clone(), palette))
                        })
                }))
        }))
        .children(
            actions
                .error
                .clone()
                .map(|says| message("action-form-error", says, palette.danger, palette)),
        )
        .child(
            div()
                .flex()
                .justify_end()
                .gap(px(8.))
                .child(subtle_button(
                    "action-cancel",
                    "Cancel",
                    false,
                    false,
                    !actions.saving,
                    WidgetCtx::new(&cancel, cancel.is_focused(window), palette),
                    view.action_cb(cx, close_action_form),
                ))
                .child(subtle_button(
                    "action-save",
                    if actions.saving {
                        "Saving…"
                    } else if form.changed {
                        "Save again"
                    } else {
                        "Save action"
                    },
                    true,
                    false,
                    ready && form.complete() && (form.dirty() || form.changed),
                    WidgetCtx::new(&save, save.is_focused(window), palette),
                    view.action_cb(cx, |this, window, cx| {
                        let change = this.projects.actions.save_form();
                        save_action(this, change, "action-add", window, cx);
                    }),
                )),
        )
}

fn trusted(
    view: &LeverSettingsView,
    info: &ProjectInfo,
    trust: &[ProjectSetupTrust],
    window: &Window,
    cx: &mut Context<LeverSettingsView>,
) -> Div {
    let palette = view.palette;
    let mut rows = settings_group(palette);
    for (index, entry) in trust.iter().enumerate() {
        let name = info
            .scripts
            .iter()
            .find(|script| script.id == entry.script_id)
            .map_or("Action", |script| script.name.as_str());
        let key = format!("action-revoke-{index}");
        let focus = view.focus_for(&key, cx);
        let (project, entry_id) = (info.id.clone(), entry.clone());
        rows = rows
            .child(settings_row(
                name.to_owned(),
                None,
                named_action(
                    key,
                    "Revoke",
                    format!("Revoke {name} in {}", entry.copy_path),
                    true,
                    editable(view),
                    WidgetCtx::new(&focus, focus.is_focused(window), palette),
                    view.action_cb(cx, move |this, window, cx| {
                        let change = this.projects.actions.revoke(&project, &entry_id);
                        save_action(this, change, "action-add", window, cx);
                    }),
                ),
                palette,
            ))
            .child(
                mono_value(entry.copy_path.clone(), palette)
                    .w_full()
                    .px(px(16.))
                    .pb(px(6.)),
            );
    }
    rows
}

pub(super) fn stranded(
    view: &LeverSettingsView,
    window: &mut Window,
    cx: &mut Context<LeverSettingsView>,
) -> Option<Div> {
    let actions = &view.projects.actions;
    let open = actions.form.as_ref()?;
    let info = actions.info(&open.project)?;
    Some(settings_group(view.palette).child(form(view, info, open, window, cx)))
}

pub(super) fn render(
    view: &LeverSettingsView,
    project: &str,
    window: &mut Window,
    cx: &mut Context<LeverSettingsView>,
) -> Div {
    let palette = view.palette;
    let actions = &view.projects.actions;
    let info = actions.info(project);
    let focus = view.focus_for("action-add", cx);
    let owner = project.to_owned();
    let add = subtle_button(
        "action-add",
        "Add action",
        false,
        false,
        editable(view) && info.is_some() && !actions.full(project),
        WidgetCtx::new(&focus, focus.is_focused(window), palette),
        view.action_cb(cx, move |this, window, cx| {
            if this.projects.actions.add(&owner) {
                open_action_form(this, window, cx);
            }
        }),
    );
    let mut body = div().w_full().flex().flex_col().gap(px(12.)).child(
        div()
            .flex()
            .items_center()
            .justify_between()
            .child(section_title("Actions", palette))
            .child(add),
    );
    let Some(info) = info else {
        let says = actions.error.clone().unwrap_or_else(|| "Looking for actions…".into());
        let retry = view.focus_for("action-retry", cx);
        return body
            .child(message("actions-loading", says, palette.muted, palette))
            .when(actions.error.is_some(), |body| {
                body.child(div().flex().child(subtle_button(
                    "action-retry",
                    "Try again",
                    false,
                    false,
                    view.state.connected,
                    WidgetCtx::new(&retry, retry.is_focused(window), palette),
                    view.action_cb(cx, |this, _, cx| {
                        this.projects.actions.refresh();
                        cx.notify();
                    }),
                )))
            });
    };
    let open = actions.form.as_ref().filter(|form| form.project == project);
    if info.scripts.is_empty() && open.is_none() {
        body = body.child(message(
            "actions-empty",
            "Name a command such as Build PDF or Run tests to run it from the drawer. You can also ask the Agent to prepare one.".into(),
            palette.muted,
            palette,
        ));
    } else {
        let mut rows = settings_group(palette);
        for (index, script) in info.scripts.iter().enumerate() {
            rows = match open.filter(|open| !open.adding() && open.script.id == script.id) {
                Some(open) => rows.child(form(view, info, open, window, cx)),
                None => {
                    rows.child(row(view, info, index, window, cx).when(open.is_some(), |r| r.opacity(DISABLED_TEXT)))
                }
            };
        }
        let detached = open.filter(|open| {
            !info
                .scripts
                .iter()
                .any(|script| !open.adding() && script.id == open.script.id)
        });
        if let Some(open) = detached {
            rows = rows.child(form(view, info, open, window, cx));
        }
        body = body.child(rows);
    }
    if open.is_none() {
        if let Some(error) = &actions.error {
            body = body.child(message("actions-error", error.clone(), palette.danger, palette));
        } else if actions.full(project) {
            body = body.child(message(
                "actions-full",
                "A project can have 16 actions. Remove one to add another.".into(),
                palette.muted,
                palette,
            ));
        }
        body = body.children(
            actions
                .removed(project)
                .map(|script| removed(view, project, script, window, cx)),
        );
    }
    if open.is_none() && info.scripts.iter().any(|script| script.run_on_copy_create) {
        body = body.child(message("actions-trust", COPY_TRUST.into(), palette.muted, palette));
    }
    if let Some(trust) = info.trusted_setup.as_deref().filter(|trust| !trust.is_empty()) {
        body = body
            .child(section_title("Trusted copies", palette))
            .child(trusted(view, info, trust, window, cx));
    }
    body
}

fn removed(
    view: &LeverSettingsView,
    project: &str,
    script: &ProjectScript,
    window: &Window,
    cx: &mut Context<LeverSettingsView>,
) -> Div {
    let palette = view.palette;
    let focus = view.focus_for("action-undo", cx);
    let project = project.to_owned();
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .child(message(
            "action-removed",
            format!("Removed {}.", script.name),
            palette.muted,
            palette,
        ))
        .child(subtle_button(
            "action-undo",
            "Undo",
            false,
            false,
            editable(view),
            WidgetCtx::new(&focus, focus.is_focused(window), palette),
            view.action_cb(cx, move |this, window, cx| {
                let change = this.projects.actions.restore(&project);
                save_action(this, change, "action-add", window, cx);
            }),
        ))
}

pub(super) fn load_actions(view: &mut LeverSettingsView, cx: &mut Context<LeverSettingsView>) {
    if !view.state.connected || view.state.page != crate::state::PageId::Projects {
        return;
    }
    let Some(project) = view.projects.current().map(|project| project.id.clone()) else {
        return;
    };
    let Some(load) = view.projects.actions.load(&project) else {
        return;
    };
    let backend = Arc::clone(&view.backend);
    cx.spawn(async move |this, cx| {
        let (load, result) = cx
            .background_executor()
            .spawn(async move {
                let result = load.run(backend.as_ref());
                (load, result)
            })
            .await;
        let _ = this.update(cx, |this, cx| {
            this.projects.actions.loaded(&load, result);
            cx.notify();
        });
    })
    .detach();
}

fn open_action_form(view: &mut LeverSettingsView, window: &mut Window, cx: &mut Context<LeverSettingsView>) {
    let Some(form) = &view.projects.actions.form else {
        return;
    };
    let (name, command) = (form.script.name.clone(), form.script.command.clone());
    view.action_name_input.update(cx, |input, cx| input.set_text(name, cx));
    view.action_command_input
        .update(cx, |input, cx| input.set_text(command, cx));
    window.focus(&view.action_name_input.focus_handle(cx), cx);
    cx.notify();
}

pub(super) fn pull_action_inputs(view: &mut LeverSettingsView, cx: &mut Context<LeverSettingsView>) {
    if let Some(form) = &mut view.projects.actions.form {
        view.action_name_input.read(cx).text().clone_into(&mut form.script.name);
        view.action_command_input
            .read(cx)
            .text()
            .clone_into(&mut form.script.command);
        cx.notify();
    }
}

pub(super) fn close_action_form(
    view: &mut LeverSettingsView,
    window: &mut Window,
    cx: &mut Context<LeverSettingsView>,
) {
    let Some(form) = view.projects.actions.form.take() else {
        return;
    };
    view.open_dropdown = None;
    view.projects.actions.error = None;
    let key = if form.adding() {
        "action-add".to_owned()
    } else {
        format!("action-edit-{}", form.script.id)
    };
    window.focus(&view.focus_for(&key, cx), cx);
    cx.notify();
}

fn shift_action(
    view: &mut LeverSettingsView,
    project: &str,
    id: &str,
    up: bool,
    window: &mut Window,
    cx: &mut Context<LeverSettingsView>,
) {
    let scripts = view
        .projects
        .actions
        .info(project)
        .map_or(&[][..], |info| &info.scripts);
    let at_edge = match scripts.iter().position(|script| script.id == id) {
        Some(index) if up => index == 1,
        Some(index) => index + 2 == scripts.len(),
        None => return,
    };
    let focus = if up != at_edge { "action-up" } else { "action-down" };
    let change = view.projects.actions.shift(project, id, up);
    save_action(view, change, &format!("{focus}-{id}"), window, cx);
}

fn save_action(
    view: &mut LeverSettingsView,
    change: Option<Change>,
    focus: &str,
    window: &mut Window,
    cx: &mut Context<LeverSettingsView>,
) {
    cx.notify();
    let Some(change) = change else { return };
    view.sync_action_disabled(cx);
    let backend = Arc::clone(&view.backend);
    let focus = focus.to_owned();
    let from = window.focused(cx);
    cx.spawn_in(window, async move |this, cx| {
        let (change, result) = cx
            .background_executor()
            .spawn(async move {
                let result = change.run(backend.as_ref());
                (change, result)
            })
            .await;
        let _ = this.update_in(cx, |this, window, cx| {
            let done = this.projects.actions.saved(change, result);
            this.sync_action_disabled(cx);
            if window.focused(cx).is_none() || window.focused(cx) == from {
                match from {
                    Some(from) if !done => window.focus(&from, cx),
                    _ => window.focus(&this.focus_for(&focus, cx), cx),
                }
            }
            cx.notify();
        });
    })
    .detach();
}
