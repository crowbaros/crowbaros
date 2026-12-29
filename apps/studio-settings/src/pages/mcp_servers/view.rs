// SPDX-License-Identifier: MIT

use super::{McpPage, Row, Settings, SettingsPage, editor::Editor, import::Import};
use crate::{
    layout::{self, Layout},
    pages::{
        choices,
        common::{self, PageAction, toggled},
    },
    scroll,
    theme::Palette,
};
use crowbar_protocol::lever::{
    MAX_MCP_SERVERS, MAX_MCP_VARIABLES, McpChange, McpKeyStatus, McpServerStatus, McpTarget, SharedMcpServer,
};
use crowbar_ui::{TEXT_SECTION, TEXT_SUPPORTING, TextInput, compact::search_field, toggle_pill};
use gpui::{Context, Div, Entity, FocusHandle, Focusable, Role, Stateful, Window, div, prelude::*, rgb};

fn column() -> Div {
    div().flex().flex_col().min_w_0().gap_2()
}
fn line() -> Div {
    div().flex().flex_wrap().items_center().min_w_0().gap_2()
}

struct View<'a, 'b> {
    p: Palette,
    window: &'a Window,
    cx: &'a Context<'b, Settings>,
    enabled: bool,
}

impl View<'_, '_> {
    fn heading(&self, text: impl Into<String>) -> Div {
        div()
            .min_w_0()
            .text_size(self.p.interface.px(TEXT_SECTION))
            .font_weight(self.p.interface.emphasis())
            .child(text.into())
    }

    fn note(&self, text: impl Into<String>) -> Div {
        div()
            .min_w_0()
            .text_size(self.p.interface.px(TEXT_SUPPORTING))
            .text_color(rgb(self.p.muted))
            .child(text.into())
    }

    fn button(
        &self,
        focus: &FocusHandle,
        label: &'static str,
        primary: bool,
        act: impl Fn(&mut McpPage, &mut Window, &mut Context<Settings>) + 'static,
    ) -> Stateful<Div> {
        let handle = focus.clone();
        let spec = PageAction {
            id: focus.into(),
            focus,
            label: label.into(),
            p: self.p,
            primary,
            enabled: self.enabled,
        };
        common::page_action_button(spec, self.window, self.cx, move |this, window, cx| {
            window.focus(&handle, cx);
            this.navigation.browsing = false;
            this.navigation.reveal = true;
            act(&mut this.pages.mcp_servers, window, cx);
            cx.notify();
        })
        .map(common::fresh_click)
        .flex_none()
        .whitespace_nowrap()
        .when(Layout::fit(self.window) == Layout::Compact, |b| {
            layout::small(self.p, b)
        })
        .map(|b| scroll::target(b, focus.is_focused(self.window)))
    }

    fn switch(
        &self,
        focus: &FocusHandle,
        label: &str,
        on: bool,
        act: impl Fn(&mut McpPage, &mut Context<Settings>) + 'static,
    ) -> Stateful<Div> {
        let row = choices::control(focus, self.p, self.window, self.enabled)
            .role(Role::Switch)
            .aria_label(label.to_owned())
            .aria_toggled(toggled(on))
            .child(div().flex_1().min_w_0().child(label.to_owned()))
            .when(!Layout::tight(self.window), |row| {
                row.child(if on { "On" } else { "Off" })
            })
            .child(toggle_pill(on, self.p));
        let handle = focus.clone();
        choices::activate(row, self.enabled, self.cx, move |this, window, cx| {
            window.focus(&handle, cx);
            this.navigation.browsing = false;
            this.navigation.reveal = true;
            act(&mut this.pages.mcp_servers, cx);
            cx.notify();
        })
    }

    fn field(&self, input: &Entity<TextInput>, label: &str) -> Div {
        let focused = input.focus_handle(self.cx).is_focused(self.window);
        let field = search_field(input, None, self.p, self.window, self.cx)
            .pr_2()
            .map(|d| scroll::target(d, focused));
        common::reveal_group(
            column().gap_1().child(self.heading(label)).child(field),
            focused,
            self.cx,
        )
    }

    fn actions(
        &self,
        page: &McpPage,
        label: &'static str,
        apply: impl Fn(&mut McpPage, &mut Context<Settings>) + 'static,
    ) -> Div {
        line()
            .child(self.button(&page.cancel, "Cancel", false, |page, w, cx| {
                page.cancel_escape(w, cx);
            }))
            .child(self.button(&page.confirm, label, true, move |page, _, cx| apply(page, cx)))
    }

    fn editor(&self, page: &McpPage, editor: &Editor) -> Div {
        let mut form = column()
            .gap_3()
            .child(self.field(&editor.name, "Server name"))
            .child(self.field(&editor.target, "Command or address"))
            .child(self.note("Enter a program with its arguments or an HTTPS address. Only run commands you trust."))
            .child(self.heading("Variables and HTTP headers"))
            .child(self.note(
                "Keep credentials here. Lever saves values in your keyring. Leave a saved value blank to keep it. \
                 Enter it again if you change the command or address.",
            ));
        for (index, var) in editor.variables.iter().enumerate() {
            let number = index + 1;
            let fields = div()
                .flex()
                .min_w_0()
                .gap_2()
                .when(choices::stacked(self.window), Styled::flex_col)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(self.field(&var.name, &format!("Variable or header {number}"))),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(self.field(&var.value, &format!("Private value {number}"))),
                );
            form = form.child(fields).child(
                line().child(
                    self.button(&var.remove, "Drop field", false, move |page, window, cx| {
                        if let Some(editor) = &mut page.editor {
                            editor.remove_variable(index, window, cx);
                        }
                    })
                    .aria_label(format!("Drop field {number}")),
                ),
            );
        }
        if editor.variables.len() < MAX_MCP_VARIABLES {
            form = form.child(
                line().child(self.button(&editor.add, "Add field", false, |page, w, cx| {
                    if let Some(editor) = &mut page.editor {
                        editor.add_variable("", w, cx);
                    }
                })),
            );
        }
        form = form
            .child(self.heading("Startup"))
            .child(self.switch(
                &editor.startup,
                "Start with each session",
                editor.start_with_session,
                |page, _| {
                    if let Some(editor) = &mut page.editor {
                        editor.start_with_session = !editor.start_with_session;
                    }
                },
            ))
            .child(self.note(
                "Leave this off to start the server when the Agent first calls a tool. Lever connects separately to list tools when you save an enabled server and to keep the list up to date.",
            ))
            .child(self.heading("Where to share"))
            .child(
                self.switch(&editor.power, "Share this server", editor.enabled, |page, _| {
                    if let Some(editor) = &mut page.editor {
                        editor.enabled = !editor.enabled;
                    }
                }),
            )
            .child(self.note(
                "Turn off any harness that should leave this server out. Read-only delegates never get shared servers.",
            ));
        if editor.harnesses.is_empty() {
            form = form.child(self.note("No harnesses yet. Add one in Lever Settings to use this server."));
        }
        for instance in &editor.harnesses {
            let id = instance.id.clone();
            let on = !editor.excluded.contains(&id);
            let label = if instance.name == id {
                id.clone()
            } else {
                format!("{} · {id}", instance.name)
            };
            form = form.child(self.switch(&instance.focus, &label, on, move |page, _| {
                if let Some(editor) = &mut page.editor
                    && !editor.excluded.remove(&id)
                {
                    editor.excluded.insert(id.clone());
                }
            }));
        }
        form.child(self.actions(page, "Save server", McpPage::save))
    }

    fn server(&self, row: &Row, item: &McpServerStatus) -> Div {
        let server = &item.server;
        let setup = &server.setup;
        let power = server.clone();
        let switch = self.switch(&row.power, &setup.name, setup.enabled, move |page, cx| {
            let mut setup = power.setup.clone();
            setup.enabled = !setup.enabled;
            page.apply(
                McpChange::Save {
                    expected: Some(power.clone()),
                    setup,
                    values: Default::default(),
                },
                cx,
            );
        });
        let kind = match setup.target {
            McpTarget::Command { .. } => "Command",
            McpTarget::Http { .. } => "HTTP",
        };
        let startup = if setup.start_with_session {
            "Starts with each session"
        } else {
            "Starts on first use"
        };
        let keys = match item.key {
            McpKeyStatus::Locked => " · Keyring locked. Unlock the desktop to use this server.",
            McpKeyStatus::Missing => " · Missing values. Edit the server to enter them.",
            McpKeyStatus::Set => " · Values in keyring",
            McpKeyStatus::NotNeeded => "",
        };
        let check = server.clone();
        let edit = server.clone();
        let remove = server.clone();
        let edit_handle = row.edit.clone();
        let remove_handle = row.remove.clone();
        let actions = line()
            .child(
                self.button(&row.check, "Check", false, move |page, _, cx| {
                    page.check(check.clone(), cx);
                })
                .aria_label(format!("Check {}", setup.name)),
            )
            .child(
                self.button(&row.edit, "Edit", false, move |page, w, cx| {
                    page.origin = Some(edit_handle.clone());
                    page.edit(Some(edit.clone()), w, cx);
                })
                .aria_label(format!("Edit {}", setup.name)),
            )
            .child(
                self.button(&row.remove, "Remove", false, move |page, w, cx| {
                    page.origin = Some(remove_handle.clone());
                    page.removing = Some(remove.clone());
                    page.state.error = None;
                    page.state.status.clear();
                    w.focus(&page.cancel, cx);
                })
                .aria_label(format!("Remove {}", setup.name)),
            );
        let group = column()
            .child(switch.aria_description(format!("{kind} · {startup}{keys}")))
            .child(self.note(format!("{kind} · {startup}{keys}")))
            .child(self.note(format!("Name for permission rules · {}", server.registered_name())))
            .child(actions);
        common::reveal_group(group, row.focused(self.window), self.cx)
    }

    fn removal(&self, page: &McpPage, server: &SharedMcpServer) -> Div {
        column()
            .child(self.heading(format!("Remove {}?", server.setup.name)))
            .child(self.note(
                "This removes the shared server and its keyring values. Harness settings and running threads stay as they are.",
            ))
            .child(self.actions(page, "Remove server", |page, cx| {
                if let Some(server) = &page.removing {
                    page.apply(McpChange::Remove { expected: server.clone() }, cx);
                }
            }))
    }

    fn import(&self, page: &McpPage, preview: &Import) -> Div {
        let mut form = column()
            .gap_3()
            .child(self.heading("Import from harnesses"))
            .child(self.note(
                "Check the full command or address in the original before sharing. This preview hides some details. \
                 Lever saves commands and addresses in settings and keeps variable and header values in your keyring.",
            ))
            .child(self.note(
                "Lever connects to enabled servers after import to list their tools. Each original can still start. \
                 Import leaves the original files intact. To recover memory, turn off the original in its harness.",
            ));
        if preview.rows.is_empty() {
            form = form.child(common::message_card(
                self.p,
                "No servers found in your harness settings.",
            ));
        }
        for (index, row) in preview.rows.iter().enumerate() {
            let entry = &row.entry;
            let sources = entry.sources.join(", ");
            let mut group = column();
            if entry.selectable {
                let select = self.switch(&row.focus, &entry.name, row.selected, move |page, cx| {
                    if let Some(row) = page.preview.as_mut().and_then(|preview| preview.rows.get_mut(index)) {
                        row.selected = !row.selected;
                        page.state.error = None;
                        cx.notify();
                    }
                });
                group = group.child(select.aria_label(format!("Import {} from {sources}", entry.name)));
            } else {
                group = group.child(self.heading(&entry.name));
            }
            group = group.child(self.note(sources)).child(self.note(&entry.detail));
            if entry.conflict {
                group = group.child(
                    self.note("Different settings share this name. Choose one or give each a different shared name."),
                );
            }
            if row.selected
                && let Some(name) = &row.name
            {
                group = group.child(self.field(name, &row.name_label(index)));
            }
            form = form.child(common::reveal_group(group, row.focus.is_focused(self.window), self.cx));
        }
        let selected = preview.rows.iter().any(|row| row.selected);
        if selected {
            form = form
                .child(self.heading("Stopping the original"))
                .child(self.note(
                    "After checking the shared copy, use the original name in the same harness instance. \
                     In Codex or OpenCode, set enabled to false in the original entry.",
                ))
                .child(self.note("Claude Code · claude mcp remove --scope user NAME"))
                .child(self.note("Antigravity · agy mcp disable NAME"));
        }
        let confirm = View {
            enabled: self.enabled && selected,
            ..*self
        };
        form.child(
            line()
                .child(self.button(&page.cancel, "Cancel", false, |page, w, cx| {
                    page.cancel_escape(w, cx);
                }))
                .child(confirm.button(&page.confirm, "Import selected", true, |page, _, cx| {
                    page.apply_selected(cx);
                })),
        )
    }
}

impl McpPage {
    pub(super) fn content(&self, p: Palette, window: &Window, cx: &Context<Settings>) -> Div {
        let view = View {
            p,
            window,
            cx,
            enabled: self.state.can_refresh(),
        };
        let root = column().gap_4().children(common::page_header(
            "MCP Servers",
            "Share tools across harnesses with Lever.",
            None,
            p,
            window,
        ));
        let Some(snapshot) = self.state.value() else {
            let message = if self.state.is_loading() {
                "Reading MCP servers…"
            } else {
                "Choose Refresh to try again."
            };
            return root.child(common::message_card(p, message));
        };
        if let Some(editor) = &self.editor {
            return root.child(view.editor(self, editor));
        }
        if let Some(preview) = &self.preview {
            return root.child(view.import(self, preview));
        }
        if let Some(server) = &self.removing {
            return root.child(view.removal(self, server));
        }
        let mut actions = line();
        if snapshot.servers.len() < MAX_MCP_SERVERS {
            actions = actions
                .child(view.button(&self.add, "Add server", true, |page, w, cx| {
                    page.origin = None;
                    page.edit(None, w, cx);
                }))
                .child(view.button(&self.import, "Import", false, |page, _, cx| {
                    page.preview(cx);
                }));
        }
        let mut page = root.child(actions);
        if snapshot.servers.len() < MAX_MCP_SERVERS {
            page = page
                .child(view.note("Import reads your harness settings to preview servers. You choose which to copy."));
        } else {
            page = page.child(view.note("You have 64 shared servers. Remove one to add another."));
        }
        if snapshot.servers.is_empty() {
            return page.child(common::message_card(
                p,
                "No shared servers yet. Add a command or an address to make its tools available when a thread starts.",
            ));
        }
        page = page.child(view.note(
            "Harnesses keep their own servers. If a name matches, both can run. \
             The shared copy uses the name shown below. Check connects to the server and refreshes its tool list.",
        ));
        for (row, item) in self.rows.iter().zip(&snapshot.servers) {
            page = page.child(view.server(row, item));
        }
        page
    }
}
