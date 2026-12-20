// SPDX-License-Identifier: MIT

use super::{Command, ItemKind, Launcher, LauncherItem, Model, SearchLaunch, pinnable};
use crate::{
    agent_workspaces, drawer,
    model::{Popover, close_window, pin_app, unpin_app},
};
use crowbar_protocol::launcher::{FolderApp, FolderLaunch};
use gpui::{App, Context, Focusable, KeyDownEvent, Window};

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Action {
    Primary(&'static str),
    CopyUri(&'static str),
    New,
    Desktop(String, String),
    Keep,
    Remove,
    Full,
    Focus,
    Close,
    Move(i32),
    Folder(Option<FolderLaunch>),
    Scale {
        output: String,
        scale_120: u32,
        label: String,
    },
}

impl Action {
    pub(super) fn label(&self) -> &str {
        match self {
            Self::Primary(label) => label,
            Self::CopyUri(_) => "Copy URI",
            Self::New => "Open new window",
            Self::Desktop(_, name) => name,
            Self::Keep => "Keep in Dock",
            Self::Remove => "Remove from Dock",
            Self::Full => "Dock is full",
            Self::Focus => "Focus window",
            Self::Close => "Close window",
            Self::Move(_) => "Move to current workspace",
            Self::Folder(_) => "Open folder in Files",
            Self::Scale { label, .. } => label,
        }
    }

    fn dock(item: &LauncherItem, m: &Model) -> Self {
        if m.dock.is_pinned(&item.id) {
            Self::Remove
        } else if m.dock.can_pin(&item.id) {
            Self::Keep
        } else {
            Self::Full
        }
    }

    fn list(item: &LauncherItem, m: &Model) -> Vec<Self> {
        match &item.kind {
            ItemKind::App(app) => {
                let primary = if m.recent_window(app).is_some() {
                    "Focus window"
                } else {
                    "Open"
                };
                let mut actions = vec![Self::Primary(primary), Self::New];
                actions.extend(
                    app.actions
                        .iter()
                        .filter(|a| a.id != "new-window")
                        .map(|a| Self::Desktop(a.id.clone(), a.name.clone())),
                );
                if pinnable(app) {
                    actions.push(Self::dock(item, m));
                }
                actions
            }
            ItemKind::Window { .. } => vec![Self::Focus, Self::Close, Self::Move(m.snapshot.workspace)],
            ItemKind::Project { primary, identity, .. } => vec![
                Self::Primary("Open project in Agent"),
                Self::Folder(identity.clone().map(|identity| FolderLaunch {
                    app: FolderApp::Files,
                    path: primary.clone(),
                    identity,
                })),
            ],
            ItemKind::Workspace(_) | ItemKind::AgentWorkspace(_) => vec![Self::Primary("Switch workspace")],
            ItemKind::Setting(page) => vec![Self::Primary("Open page"), Self::CopyUri(page.uri)],
            ItemKind::WaitingThread(_) => vec![Self::Primary("Open thread in Agent")],
            ItemKind::Command(command) => vec![Self::Primary(command.title())],
            ItemKind::DesktopAction { .. } => vec![Self::Primary("Run action")],
        }
    }
}

pub(super) struct Sheet {
    id: String,
    kind: ItemKind,
    pub(super) name: String,
    pub(super) filter: String,
    actions: Vec<Action>,
    pub(super) matches: Vec<usize>,
    pub(super) selected: usize,
}

impl Sheet {
    fn new(item: &LauncherItem, model: &Model) -> Self {
        let actions = Action::list(item, model);
        Self {
            id: item.id.clone(),
            kind: item.kind.clone(),
            name: item.title.clone(),
            filter: String::new(),
            matches: (0..actions.len()).collect(),
            actions,
            selected: 0,
        }
    }

    fn window<'a>(&self, items: &'a [LauncherItem]) -> Option<&'a LauncherItem> {
        items.iter().find(|item| item.id == self.id && item.kind == self.kind)
    }

    pub(super) fn refresh_window(&mut self, items: &[LauncherItem]) {
        if matches!(self.kind, ItemKind::Window { .. }) {
            self.name = self
                .window(items)
                .map_or_else(|| "Window closed".into(), |item| item.title.clone());
        }
    }

    fn scales(item: &LauncherItem, output: &crate::quick_status::OutputScale) -> Self {
        use crate::quick_status::{
            DISPLAY_SCALE_MAX_120, DISPLAY_SCALE_MIN_120, DISPLAY_SCALE_STEP_120, scale_120_to_percent,
        };
        let steps = (DISPLAY_SCALE_MIN_120..=DISPLAY_SCALE_MAX_120).step_by(DISPLAY_SCALE_STEP_120 as usize);
        let selected = steps.clone().position(|s| s == output.scale_120).unwrap_or_default();
        let actions: Vec<_> = steps
            .map(|scale_120| {
                let percent = scale_120_to_percent(scale_120);
                let label = if scale_120 == output.scale_120 {
                    format!("{percent}% · Current")
                } else {
                    format!("{percent}%")
                };
                Action::Scale {
                    output: output.name.clone(),
                    scale_120,
                    label,
                }
            })
            .collect();
        Self {
            id: item.id.clone(),
            kind: item.kind.clone(),
            name: item.title.clone(),
            filter: String::new(),
            matches: (0..actions.len()).collect(),
            actions,
            selected,
        }
    }

    pub(super) fn heading(&self) -> String {
        match self.actions.first() {
            Some(Action::Scale { output, .. }) => format!("Display Scale · {output}"),
            _ => self.name.clone(),
        }
    }

    pub(super) fn action(&self, index: usize) -> Option<&Action> {
        self.actions.get(*self.matches.get(index)?)
    }

    pub(super) fn offset(&self, rows: usize) -> usize {
        (self.selected / rows * rows).min(self.matches.len().saturating_sub(rows))
    }

    fn filter(&mut self) {
        let query = self.filter.to_lowercase();
        self.matches = self
            .actions
            .iter()
            .enumerate()
            .filter(|(_, action)| action.label().to_lowercase().contains(&query))
            .map(|(index, _)| index)
            .collect();
        self.selected = 0;
    }

    pub(super) fn enabled(&self, action: &Action, launcher: &Launcher, cx: &App) -> bool {
        let target = if matches!(self.kind, ItemKind::Window { .. }) {
            self.window(&launcher.items)
        } else {
            launcher.selected_item()
        };
        let Some(item) = target else {
            return false;
        };
        if item.id != self.id || item.title != self.name || item.kind != self.kind {
            return false;
        }
        let m = launcher.model.read(cx);
        match action {
            Action::Full | Action::Folder(None) => false,
            Action::Scale { output, .. } => m.quick_status.display_scale.scale_of(output).is_some(),
            Action::Keep | Action::Remove => *action == Action::dock(item, m),
            Action::Move(workspace) => {
                *workspace > 0
                    && *workspace == m.snapshot.workspace
                    && matches!(&item.kind, ItemKind::Window { address, .. }
                    if m.snapshot.clients.iter().any(|c| c.address == *address && c.workspace.id != *workspace))
            }
            Action::Folder(Some(folder)) => matches!(&item.kind, ItemKind::Project { id, .. }
                if m.agent.project().get(id).is_some_and(|p| p.primary == folder.path
                    && p.folder_identities.get(&p.primary) == Some(&folder.identity))),
            Action::Primary(label) if item.app().is_some() => {
                (*label == "Focus window") == item.app().and_then(|a| m.recent_window(a)).is_some()
            }
            _ => true,
        }
    }
}

impl Launcher {
    pub(super) fn step(&mut self, delta: i32, cx: &mut Context<Self>) {
        if self.menu.is_some() {
            return self.step_menu(delta, cx);
        }
        let len = self.matches.len();
        if self.can_choose(cx) && len > 0 {
            self.confirming = None;
            self.navigated = true;
            self.selected = (self.selected as i32 + delta).rem_euclid(len as i32) as usize;
            self.reveal();
            cx.notify();
        }
    }

    pub(super) fn dismiss(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.confirming.take().is_some() {
            cx.notify();
        } else if !self.close_menu(w, cx) {
            self.close(w, cx);
        }
    }

    pub(super) fn key(&mut self, event: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        if self.menu.is_some() {
            self.menu_key(event, w, cx);
            cx.stop_propagation();
            return;
        }
        let key = &event.keystroke;
        if self.input.read(cx).is_composing() {
            if matches!(key.key.as_str(), "enter" | "tab") {
                cx.stop_propagation();
            }
            return;
        }
        let mods = key.modifiers;
        if mods.alt || mods.platform || mods.control || mods.function {
            return;
        }
        match (key.key.as_str(), mods.shift) {
            ("tab" | "menu", false) | ("f10", true) if !event.is_held => self.show_menu(w, cx),
            ("pagedown", false) => self.page(true, cx),
            ("pageup", false) => self.page(false, cx),
            ("enter", true) if !event.is_held => self.launch_new(cx),
            ("enter", false) if !event.is_held => self.open(w, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    pub(super) fn show_menu(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.can_choose(cx) {
            return;
        }
        if let Some(ItemKind::Command(command)) = self.selected_item().map(|item| &item.kind)
            && let Some(reason) = self.command_unavailable(*command, cx)
        {
            self.error = Some(reason.into());
            cx.notify();
            return;
        }
        if let Some(item) = self.selected_item() {
            let model = self.model.read(cx);
            self.menu = Some(if matches!(item.kind, ItemKind::Command(Command::Scale)) {
                let Some(output) = crate::quick_settings::target_output(&model.quick_status, None, w, cx) else {
                    self.error = Some("Display unavailable.".into());
                    cx.notify();
                    return;
                };
                Sheet::scales(item, output)
            } else {
                Sheet::new(item, model)
            });
            self.confirming = None;
            self.navigated = true;
            self.results_revision += 1;
            w.focus(&self.menu_focus, cx);
            cx.notify();
        }
    }

    pub(super) fn close_menu(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.menu.take().is_none() {
            return false;
        }
        self.results_revision += 1;
        w.focus(&self.input.focus_handle(cx), cx);
        cx.notify();
        true
    }

    pub(super) fn step_menu(&mut self, delta: i32, cx: &mut Context<Self>) {
        if let Some(menu) = &mut self.menu
            && !menu.matches.is_empty()
        {
            menu.selected = (menu.selected as i32 + delta).rem_euclid(menu.matches.len() as i32) as usize;
            cx.notify();
        }
    }

    fn menu_key(&mut self, event: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        let Some(menu) = &mut self.menu else { return };
        let key = &event.keystroke;
        let mods = key.modifiers;
        if mods.alt || mods.platform || mods.function || mods.control {
            return;
        }
        match key.key.as_str() {
            "enter" if mods.shift && !event.is_held => {
                if let Some(index) = menu
                    .matches
                    .iter()
                    .position(|&index| menu.actions[index] == Action::New)
                {
                    self.activate_menu(index, w, cx);
                }
                return;
            }
            "space" if !menu.filter.is_empty() => {
                if menu.filter.len() == 256 {
                    return;
                }
                menu.filter.push(' ');
            }
            "enter" | "space" if !event.is_held && !mods.shift => {
                let index = menu.selected;
                self.activate_menu(index, w, cx);
                return;
            }
            "enter" | "space" => return,
            "backspace" if menu.filter.is_empty() => {
                if !event.is_held {
                    self.close_menu(w, cx);
                }
                return;
            }
            "backspace" => {
                menu.filter.pop();
            }
            "pageup" | "pagedown" => {
                let rows = self.layout.rows;
                menu.selected = if key.key == "pageup" {
                    menu.selected.saturating_sub(rows)
                } else {
                    (menu.selected + rows).min(menu.matches.len().saturating_sub(1))
                };
                cx.notify();
                return;
            }
            _ => {
                let Some(text) = key
                    .key_char
                    .as_deref()
                    .or_else(|| (key.key.chars().count() == 1).then_some(&key.key))
                else {
                    return;
                };
                if menu.filter.len() + text.len() > 256 || text.chars().any(char::is_control) {
                    return;
                }
                menu.filter.push_str(text);
            }
        }
        menu.filter();
        self.results_revision += 1;
        cx.notify();
    }

    pub(super) fn activate_menu(&mut self, index: usize, w: &mut Window, cx: &mut Context<Self>) {
        let Some(menu) = &self.menu else { return };
        if let Some(Action::Scale { output, .. }) = menu.action(index)
            && !crate::quick_settings::target_output(&self.model.read(cx).quick_status, None, w, cx)
                .is_some_and(|current| current.name == *output)
        {
            self.close_menu(w, cx);
            self.error = Some("Display changed. Choose the scale again.".into());
            cx.notify();
            return;
        }
        let Some(action) = menu
            .action(index)
            .filter(|action| menu.enabled(action, self, cx))
            .cloned()
        else {
            cx.notify();
            return;
        };
        let id = menu.id.clone();
        let window = match &menu.kind {
            ItemKind::Window { address, .. } => Some(address.clone()),
            _ => None,
        };
        self.close_menu(w, cx);
        match action {
            Action::Primary(_) => self.open(w, cx),
            Action::CopyUri(uri) => {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(uri.to_owned()));
                self.close(w, cx);
            }
            Action::Keep => pin_app(&self.model, &id, cx),
            Action::Remove => unpin_app(&self.model, &id, cx),
            Action::New => self.launch_new(cx),
            Action::Desktop(action, _) => self.launch_action(id, action, cx),
            Action::Focus | Action::Close | Action::Move(_) => {
                let Some(address) = window else { return };
                self.close(w, cx);
                if action == Action::Focus {
                    self.model.read(cx).compositor.focus_window(address);
                } else if matches!(action, Action::Move(_)) {
                    let model = self.model.read(cx);
                    model
                        .compositor
                        .agent_workspace_requests(agent_workspaces::bring_here(address, &model.snapshot));
                } else {
                    close_window(&self.model, &address, drawer::put_agent_surface_away, cx);
                }
            }
            Action::Scale { output, scale_120, .. } => self.set_scale(output, scale_120, w, cx),
            Action::Folder(Some(folder)) => self.launch(SearchLaunch::Folder(folder), cx),
            Action::Folder(None) | Action::Full => {}
        }
    }
}
