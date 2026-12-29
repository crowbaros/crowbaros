// SPDX-License-Identifier: MIT

use super::{Palette, Settings, editor::input, tab_focus};
use crowbar_protocol::lever::{MAX_MCP_SERVERS, McpChoice, McpPreview, McpPreviewEntry, McpSelection, McpSnapshot};
use crowbar_ui::TextInput;
use gpui::{Context, Entity, FocusHandle, Window};
use std::collections::HashSet;

pub(super) struct Row {
    pub entry: McpPreviewEntry,
    pub focus: FocusHandle,
    pub selected: bool,
    pub name: Option<Entity<TextInput>>,
}

impl Row {
    pub(super) fn name_label(&self, index: usize) -> String {
        format!("Shared name {} · {}", index + 1, self.entry.name)
    }
}

pub(super) struct Import {
    id: String,
    focus_first: bool,
    pub rows: Vec<Row>,
}

impl Import {
    pub(super) fn new(preview: McpPreview, cx: &mut Context<Settings>) -> Self {
        let rows = preview
            .entries
            .into_iter()
            .map(|entry| Row {
                entry,
                focus: tab_focus(cx),
                selected: false,
                name: None,
            })
            .collect();
        Self {
            id: preview.id,
            rows,
            focus_first: true,
        }
    }

    pub(super) fn prepare(
        &mut self,
        palette: Palette,
        busy: bool,
        cancel: &FocusHandle,
        window: &mut Window,
        cx: &mut Context<Settings>,
    ) {
        if std::mem::take(&mut self.focus_first) {
            let first = self.rows.iter().find(|row| row.entry.selectable);
            window.focus(first.map_or(cancel, |row| &row.focus), cx);
        }
        for (index, row) in self.rows.iter_mut().enumerate().filter(|(_, row)| row.selected) {
            if row.name.is_none() {
                row.name = Some(input(&row.name_label(index), &row.entry.name, 64, false, window, cx));
            }
            if let Some(name) = &row.name {
                name.update(cx, |field, _| {
                    field.set_disabled(busy);
                    field.set_palette(palette);
                });
            }
        }
    }

    pub(super) fn selection(
        &self,
        snapshot: &McpSnapshot,
        cx: &Context<Settings>,
    ) -> Result<McpSelection, &'static str> {
        let mut names: HashSet<_> = snapshot
            .servers
            .iter()
            .map(|item| item.server.setup.name.to_ascii_lowercase())
            .collect();
        let mut selected = Vec::new();
        for (index, row) in self.rows.iter().enumerate().filter(|(_, row)| row.selected) {
            let name = row.name.as_ref().map_or("", |field| field.read(cx).text().trim());
            if name.is_empty() {
                return Err("Enter a shared name for each selected server.");
            }
            if !names.insert(name.to_ascii_lowercase()) {
                return Err("This name is taken. Rename a selected server or choose only one copy.");
            }
            selected.push(McpChoice {
                index,
                name: name.into(),
            });
        }
        if selected.is_empty() {
            return Err("Choose a server to import.");
        }
        if names.len() > MAX_MCP_SERVERS {
            return Err("Choose fewer servers. Lever holds up to 64 shared servers.");
        }
        Ok(McpSelection {
            preview: self.id.clone(),
            selected,
        })
    }
}
