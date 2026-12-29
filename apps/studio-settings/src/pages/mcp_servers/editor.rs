// SPDX-License-Identifier: MIT

use super::{McpPage, Settings, SettingsPage, tab_focus};
use crowbar_protocol::lever::{
    MAX_MCP_VARIABLES, McpChange, McpSetup, McpSnapshot, McpTarget, SecretValue, SharedMcpServer,
};
use crowbar_ui::{TextInput, TextInputEvent, TextInputStyle};
use gpui::{Context, Entity, FocusHandle, Focusable, Window, prelude::*};
use std::collections::{BTreeMap, BTreeSet};

pub(super) struct Variable {
    pub name: Entity<TextInput>,
    pub value: Entity<TextInput>,
    pub remove: FocusHandle,
}

pub(super) struct Harness {
    pub id: String,
    pub name: String,
    pub focus: FocusHandle,
}

pub(super) struct Editor {
    pub original: Option<SharedMcpServer>,
    pub name: Entity<TextInput>,
    pub target: Entity<TextInput>,
    pub variables: Vec<Variable>,
    pub harnesses: Vec<Harness>,
    pub excluded: BTreeSet<String>,
    pub enabled: bool,
    pub start_with_session: bool,
    pub add: FocusHandle,
    pub power: FocusHandle,
    pub startup: FocusHandle,
}

pub(super) fn input(
    label: &str,
    initial: &str,
    max: usize,
    private: bool,
    window: &mut Window,
    cx: &mut Context<Settings>,
) -> Entity<TextInput> {
    let input = cx.new(|cx| {
        let mut field = TextInput::new(label, max, cx)
            .with_style(TextInputStyle::Bare)
            .with_text_size(13.)
            .with_line_height(20.)
            .with_aria_label(label.to_owned());
        field.set_masked(private, cx);
        field.set_text(initial, cx);
        field
    });
    cx.subscribe_in(&input, window, |this, _, event, window, cx| {
        let page = &mut this.pages.mcp_servers;
        match event {
            TextInputEvent::Submit => page.save(cx),
            TextInputEvent::Cancel => {
                page.cancel_escape(window, cx);
            }
            TextInputEvent::Changed => cx.notify(),
        }
    })
    .detach();
    input
}

fn target_text(target: &McpTarget) -> String {
    match target {
        McpTarget::Http { address } => address.clone(),
        McpTarget::Command { program, args } => {
            shlex::try_join(std::iter::once(program).chain(args).map(String::as_str)).unwrap_or_default()
        }
    }
}

fn parse_target(raw: &str) -> Result<McpTarget, &'static str> {
    let raw = raw.trim();
    if let Some((scheme, rest)) = raw.split_once("://")
        && (scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http"))
    {
        return Ok(McpTarget::Http {
            address: format!("{}://{rest}", scheme.to_ascii_lowercase()),
        });
    }
    let mut words = shlex::split(raw).ok_or("Check the quotes in the command.")?.into_iter();
    let program = words.next().ok_or("Enter a command or an HTTPS address.")?;
    Ok(McpTarget::Command {
        program,
        args: words.collect(),
    })
}

impl Editor {
    pub(super) fn new(
        original: Option<SharedMcpServer>,
        snapshot: &McpSnapshot,
        window: &mut Window,
        cx: &mut Context<Settings>,
    ) -> Self {
        let setup = original.as_ref().map(|s| &s.setup);
        let name = input("Server name", setup.map_or("", |s| &s.name), 64, false, window, cx);
        let target = input(
            "Command or address",
            &setup.map_or_else(String::new, |s| target_text(&s.target)),
            16 * 1024,
            false,
            window,
            cx,
        );
        let harnesses = snapshot
            .harnesses
            .iter()
            .map(|(id, name)| Harness {
                id: id.clone(),
                name: name.clone(),
                focus: tab_focus(cx),
            })
            .collect();
        let mut editor = Self {
            name,
            target,
            harnesses,
            variables: Vec::new(),
            excluded: setup.map_or_else(BTreeSet::new, |s| s.excluded.iter().cloned().collect()),
            enabled: setup.is_none_or(|s| s.enabled),
            start_with_session: setup.is_some_and(|s| s.start_with_session),
            add: tab_focus(cx),
            power: tab_focus(cx),
            startup: tab_focus(cx),
            original: None,
        };
        if let Some(setup) = setup {
            for key in &setup.variables {
                editor.add_variable(key, window, cx);
            }
        }
        editor.original = original;
        window.focus(&editor.name.focus_handle(cx), cx);
        editor
    }

    pub(super) fn fields(&self) -> impl Iterator<Item = &Entity<TextInput>> {
        [&self.name, &self.target]
            .into_iter()
            .chain(self.variables.iter().flat_map(|v| [&v.name, &v.value]))
    }

    pub(super) fn add_variable(&mut self, key: &str, window: &mut Window, cx: &mut Context<Settings>) {
        if self.variables.len() >= MAX_MCP_VARIABLES {
            return;
        }
        let number = self.variables.len() + 1;
        let name = input(&format!("Variable or header {number}"), key, 128, false, window, cx);
        let value = input(&format!("Private value {number}"), "", 8192, true, window, cx);
        if key.is_empty() {
            window.focus(&name.focus_handle(cx), cx);
        }
        self.variables.push(Variable {
            name,
            value,
            remove: tab_focus(cx),
        });
    }

    pub(super) fn remove_variable(&mut self, index: usize, window: &mut Window, cx: &mut Context<Settings>) {
        if index >= self.variables.len() {
            return;
        }
        self.variables.remove(index);
        for (index, var) in self.variables.iter().enumerate() {
            let number = index + 1;
            var.name.update(cx, |field, _| {
                field.set_aria_label(format!("Variable or header {number}"));
            });
            var.value
                .update(cx, |field, _| field.set_aria_label(format!("Private value {number}")));
        }
        window.focus(&self.add, cx);
    }

    fn change(&self, cx: &Context<Settings>) -> Result<McpChange, &'static str> {
        let name = self.name.read(cx).text().trim().to_string();
        if name.is_empty() {
            return Err("Enter a name for this server.");
        }
        let target = parse_target(self.target.read(cx).text())?;
        let mut variables = BTreeSet::new();
        let mut values = BTreeMap::new();
        for var in &self.variables {
            let key = var.name.read(cx).text().trim().to_string();
            if key.is_empty() || !variables.insert(key.clone()) {
                return Err("Give each variable or header a different name.");
            }
            let value = var.value.read(cx).text();
            if !value.is_empty() {
                values.insert(key, SecretValue::new(value.to_owned()));
            } else if !self.original.as_ref().is_some_and(|s| s.setup.variables.contains(&key)) {
                return Err("Enter a value for each new variable or header.");
            }
        }
        Ok(McpChange::Save {
            expected: self.original.clone(),
            setup: McpSetup {
                name,
                target,
                enabled: self.enabled,
                start_with_session: self.start_with_session,
                variables: variables.into_iter().collect(),
                excluded: self.excluded.iter().cloned().collect(),
            },
            values,
        })
    }
}

impl McpPage {
    pub(super) fn edit(&mut self, server: Option<SharedMcpServer>, window: &mut Window, cx: &mut Context<Settings>) {
        if let Some(snapshot) = self.state.value() {
            self.editor = Some(Editor::new(server, snapshot, window, cx));
            self.state.error = None;
            self.state.status.clear();
        }
    }

    pub(super) fn save(&mut self, cx: &mut Context<Settings>) {
        if self.state.is_in_flight() {
            return;
        }
        if self.preview.is_some() {
            self.apply_selected(cx);
            return;
        }
        let Some(editor) = &self.editor else {
            return;
        };
        match editor.change(cx) {
            Ok(edit) => self.apply(edit, cx),
            Err(reason) => {
                self.state.error = Some(reason.into());
                cx.notify();
            }
        }
    }
}

#[test]
fn shared_mcp_review_addresses_accept_mixed_case_schemes_without_changing_paths() {
    for (input, canonical) in [
        ("HTTPS://example.org/mcp-Auth", "https://example.org/mcp-Auth"),
        ("HttP://localhost:8899/Mcp", "http://localhost:8899/Mcp"),
    ] {
        assert_eq!(
            parse_target(input),
            Ok(McpTarget::Http {
                address: canonical.into()
            })
        );
    }
    assert!(matches!(
        parse_target("runner 'two words'"),
        Ok(McpTarget::Command { .. })
    ));
}
