// SPDX-License-Identifier: MIT

mod execute;

use super::{ItemKind, Launcher, LauncherItem, Mode, Model, SearchLaunch, items::Domain, pinnable};
use crate::{
    agent_workspaces, drawer,
    model::{Popover, close_window, pin_app, unpin_app},
};
use crowbar_actions::software::links::SoftwareLink;
use crowbar_protocol::launcher::{FolderApp, FolderLaunch};
use crowbar_theme::typography::TextSize;
use gpui::{App, Context, KeyDownEvent, Window};

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Action {
    Primary(&'static str),
    OpenThread(String),
    CopyUri(&'static str),
    Draft,
    About(String),
    ProjectThread(String),
    ProjectDetails,
    ProjectSettings,
    Detail(String),
    Run,
    New,
    Desktop(String, String),
    Keep,
    Remove,
    Full,
    RemoveApp,
    Focus,
    Placement {
        label: String,
        app_id: Option<String>,
    },
    Theme(super::themes::Command),
    ShowWindows(String),
    Close,
    Move(i32),
    Folder {
        label: String,
        target: Option<FolderLaunch>,
    },
    Scale {
        output: String,
        scale_120: u32,
        label: String,
    },
    TextSize {
        size: TextSize,
        label: String,
    },
}

impl Action {
    pub(super) fn label(&self) -> &str {
        match self {
            Self::Primary(label) => label,
            Self::OpenThread(_) => "Open thread in Agent",
            Self::CopyUri(_) => "Copy URI",
            Self::Draft => "Draft in Agent…",
            Self::About(label) | Self::ProjectThread(label) | Self::Detail(label) => label,
            Self::ProjectDetails => "Project details",
            Self::ProjectSettings => "Project settings",
            Self::Run => "Run action",
            Self::New => "Open new window",
            Self::Desktop(_, name) => name,
            Self::Keep => "Keep in Dock",
            Self::Remove => "Remove from Dock",
            Self::Full => "Dock is full",
            Self::RemoveApp => "Remove…",
            Self::Focus => "Focus window",
            Self::Placement { label, .. } => label,
            Self::Theme(command) => command.label(),
            Self::ShowWindows(_) => "Show windows",
            Self::Close => "Close window",
            Self::Move(_) => "Move to current workspace",
            Self::Folder { label, .. } | Self::Scale { label, .. } | Self::TextSize { label, .. } => label,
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

    fn folder(label: String, path: &str, identity: Option<&crowbar_protocol::lever::DirectoryIdentity>) -> Self {
        Self::Folder {
            label,
            target: identity.cloned().map(|identity| FolderLaunch {
                app: FolderApp::Files,
                path: path.to_owned(),
                identity,
            }),
        }
    }

    fn list(item: &LauncherItem, m: &Model, launcher: &Launcher) -> Vec<Self> {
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
                if m.software.removable.contains(&item.id) {
                    actions.push(Self::RemoveApp);
                }
                actions.push(Self::About(format!("Ask Agent about {}…", item.title)));
                actions
            }
            ItemKind::Window { address, app } => {
                let mut actions = vec![Self::Focus, Self::Close, Self::Move(m.snapshot.workspace)];
                if let Some(client) =
                    m.snapshot.clients.iter().find(|w| {
                        w.address == *address && w.placement != crate::compositor::PlacementTarget::Unavailable
                    })
                {
                    actions.push(Self::Placement {
                        label: super::Command::Placement.title().into(),
                        app_id: None,
                    });
                    if crowbar_actions::windows::placement::supports_override(&client.class) {
                        let name = app
                            .as_ref()
                            .and_then(|id| m.apps.iter().find(|entry| entry.id == *id))
                            .map_or_else(|| crate::catalog::unlisted_name(&client.class), |entry| &entry.name);
                        actions.push(Self::Placement {
                            label: format!("Set as default for {name}"),
                            app_id: Some(client.class.clone()),
                        });
                    }
                }
                actions.push(Self::About(format!("Ask Agent about {}…", item.title)));
                actions
            }
            ItemKind::Project { primary, identity, .. } => {
                let mut actions = vec![
                    Self::Primary("Open project conversation"),
                    Self::ProjectThread(format!("New thread in {}", item.title)),
                ];
                let folders = item.matched_folders(m, super::Query::parse(&launcher.query).text);
                let primary_label = if folders.is_empty() {
                    "Open folder in Files"
                } else {
                    "Open primary folder in Files"
                };
                actions.extend(folders.into_iter().map(|folder| {
                    Self::folder(format!("Open {} in Files", folder.name), folder.path, folder.identity)
                }));
                actions.push(Self::folder(primary_label.into(), primary, identity.as_ref()));
                actions.push(Self::ProjectDetails);
                actions.push(Self::ProjectSettings);
                actions
            }
            ItemKind::ProjectAction(_) => Vec::new(),
            ItemKind::Workspace(_) => vec![Self::Primary("Switch workspace")],
            ItemKind::AgentWorkspace(thread) => {
                vec![Self::Primary("Switch workspace"), Self::ShowWindows(thread.clone())]
            }
            ItemKind::Setting(page) => vec![
                Self::Primary("Open page"),
                Self::CopyUri(page.uri),
                Self::About(format!("Ask Agent about {}…", item.title)),
            ],
            ItemKind::Offer(_) => vec![Self::Primary("Open in Software")],
            ItemKind::MoreApps => vec![Self::Primary("Browse in Software")],
            ItemKind::Applications => vec![Self::Primary("Browse applications")],
            ItemKind::Themes => vec![Self::Primary("Browse themes")],
            ItemKind::Theme(_) | ItemKind::Tone(_) => {
                launcher.themes.commands(item).into_iter().map(Self::Theme).collect()
            }
            ItemKind::Ask { .. } if launcher.ask_sends => vec![Self::Primary("Ask Agent"), Self::Draft],
            ItemKind::Ask { .. } => vec![Self::Draft],
            ItemKind::Thread { id, .. } => vec![Self::OpenThread(id.clone())],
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
    review_rows_shown: usize,
}

impl Sheet {
    pub(super) fn new(item: &LauncherItem, model: &Model, launcher: &Launcher) -> Self {
        let actions = Action::list(item, model, launcher);
        Self {
            id: item.id.clone(),
            kind: item.kind.clone(),
            name: item.title.clone(),
            filter: String::new(),
            matches: (0..actions.len()).collect(),
            actions,
            selected: 0,
            review_rows_shown: 0,
        }
    }

    fn window<'a>(&self, items: &'a [LauncherItem]) -> Option<&'a LauncherItem> {
        items.iter().find(|item| item.id == self.id && item.kind == self.kind)
    }

    fn thread<'a>(&self, items: &'a [LauncherItem]) -> Option<&'a LauncherItem> {
        let ItemKind::Thread { id, .. } = &self.kind else {
            return None;
        };
        items
            .iter()
            .find(|item| matches!(&item.kind, ItemKind::Thread { id: other, .. } if id == other))
    }

    pub(super) fn refresh_target(&mut self, items: &[LauncherItem]) {
        if matches!(self.kind, ItemKind::Thread { .. }) {
            self.name = self
                .thread(items)
                .map_or("Thread unavailable", |item| item.title.as_str())
                .to_owned();
        } else if matches!(self.kind, ItemKind::Window { .. }) {
            let name = self.window(items).map_or("Window closed", |item| item.title.as_str());
            self.rename(name);
        }
    }

    pub(super) fn follow_app(&mut self, selected: Option<&LauncherItem>) {
        if let Some(item) = selected.filter(|item| item.id == self.id && item.kind.domain() == Domain::App) {
            self.kind = item.kind.clone();
            self.rename(&item.title);
        }
    }

    fn rename(&mut self, name: &str) {
        if name != self.name {
            name.clone_into(&mut self.name);
            if let Some(Action::About(label)) = self.actions.last_mut() {
                *label = format!("Ask Agent about {name}…");
                self.refilter();
            }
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
                Action::Scale {
                    output: output.name.clone(),
                    scale_120,
                    label: format!("{percent}%"),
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
            review_rows_shown: 0,
        }
    }

    fn text_sizes(item: &LauncherItem, current: TextSize) -> Self {
        let actions: Vec<_> = TextSize::STOPS
            .into_iter()
            .map(|size| Action::TextSize {
                size,
                label: size.to_string(),
            })
            .collect();
        Self {
            id: item.id.clone(),
            kind: item.kind.clone(),
            name: item.title.clone(),
            filter: String::new(),
            matches: (0..actions.len()).collect(),
            selected: TextSize::STOPS
                .iter()
                .position(|size| *size == current)
                .unwrap_or_default(),
            actions,
            review_rows_shown: 0,
        }
    }

    pub(super) fn is_scale(&self) -> bool {
        matches!(self.actions.first(), Some(Action::Scale { .. }))
    }

    pub(super) fn heading(&self, lost: Option<&'static str>) -> String {
        match self.actions.first() {
            Some(Action::Scale { output, .. }) => format!("Display Scale · {output}"),
            Some(Action::TextSize { .. }) => "Text Size".to_owned(),
            _ => match (&self.kind, lost) {
                (kind, Some(reason)) if kind.domain() == Domain::App => reason.to_owned(),
                _ => self.name.clone(),
            },
        }
    }

    pub(super) fn action(&self, index: usize) -> Option<&Action> {
        self.actions.get(*self.matches.get(index)?)
    }

    pub(super) fn offset(&self, rows: usize) -> usize {
        (self.selected / rows * rows).min(self.matches.len().saturating_sub(rows))
    }

    pub(super) fn refresh_theme(&mut self, item: &LauncherItem, themes: &super::themes::Themes) {
        if self.id != item.id || themes.index(item).is_none() {
            return;
        }
        let actions = themes.commands(item).map(Action::Theme);
        if self.actions != actions {
            self.actions = actions.into();
            self.refilter();
        }
    }

    pub(super) fn review(&self) -> Option<&crate::agent::types::SavedAction> {
        match &self.kind {
            ItemKind::ProjectAction(action) => Some(action),
            _ => None,
        }
    }

    pub(super) fn set_review(&mut self, lines: Vec<String>, rows: usize) {
        let mut actions: Vec<_> = lines.into_iter().map(Action::Detail).collect();
        if !actions.is_empty() {
            actions.push(Action::Run);
        }
        if actions != self.actions {
            self.matches = (0..actions.len()).collect();
            self.actions = actions;
            self.selected = 0;
            self.review_rows_shown = 0;
        }
        self.selected = self.selected.min(self.review_rows_shown);
        let end = (self.offset(rows) + rows).min(self.actions.len());
        self.review_rows_shown = self.review_rows_shown.max(end);
    }

    fn refilter(&mut self) {
        let selected = self.matches.get(self.selected).copied();
        self.filter();
        if let Some(index) = selected.and_then(|i| self.matches.iter().position(|&n| n == i)) {
            self.selected = index;
        }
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

    pub(super) fn target<'a>(&self, launcher: &'a Launcher) -> Option<&'a LauncherItem> {
        if matches!(self.kind, ItemKind::Thread { .. }) {
            return self.thread(&launcher.items);
        }
        if matches!(self.kind, ItemKind::Ask { .. }) {
            return launcher
                .selected_item()
                .filter(|item| matches!(item.kind, ItemKind::Ask { .. }));
        }
        let target = if matches!(self.kind, ItemKind::Window { .. }) {
            self.window(&launcher.items)
        } else {
            launcher.selected_item()
        };
        target.filter(|item| item.id == self.id && item.title == self.name && item.kind == self.kind)
    }

    pub(super) fn enabled(&self, action: &Action, launcher: &Launcher, cx: &App) -> bool {
        let Some(item) = self.target(launcher) else {
            return false;
        };
        let m = launcher.model.read(cx);
        match action {
            Action::Theme(command) => launcher.themes.enabled(item, *command, cx),
            Action::Full | Action::Folder { target: None, .. } => false,
            Action::Scale { output, .. } => m.quick_status.display_scale.scale_of(output).is_some(),
            Action::Run => {
                self.review_rows_shown == self.actions.len()
                    && self.review().is_some_and(|action| super::scripts::can_run(m, action))
            }
            Action::ProjectDetails | Action::ProjectSettings | Action::ProjectThread(_) => {
                matches!(&item.kind, ItemKind::Project {id,primary,..}
                if m.agent.project().get(id).is_some_and(|p| p.primary == *primary))
            }
            Action::Keep | Action::Remove => *action == Action::dock(item, m),
            Action::RemoveApp => m.software.removable.contains(&item.id),
            Action::Placement { app_id, .. } => matches!(&item.kind, ItemKind::Window { address, .. } if
                m.snapshot.clients.iter().any(|c| &c.address == address && c.placement != crate::compositor::PlacementTarget::Unavailable
                && app_id.as_ref().is_none_or(|app| app == &c.class))),
            Action::Move(workspace) => {
                *workspace > 0
                    && *workspace == m.snapshot.workspace
                    && matches!(&item.kind, ItemKind::Window { address, .. }
                    if m.snapshot.clients.iter().any(|c| c.address == *address && c.workspace.id != *workspace))
            }
            Action::Folder {
                target: Some(folder), ..
            } => matches!(&item.kind, ItemKind::Project { id, primary, .. }
                if m.agent.project().get(id).is_some_and(|p| p.primary == *primary
                    && (p.primary == folder.path || p.folders.contains(&folder.path))
                    && p.folder_identities.get(&folder.path) == Some(&folder.identity))),
            Action::Primary(label) if item.app().is_some() => {
                (*label == "Focus window") == item.app().and_then(|a| m.recent_window(a)).is_some()
            }
            Action::Primary(_) if matches!(item.kind, ItemKind::Ask { .. }) => launcher.ask_sends,
            Action::Desktop(id, name) => item
                .app()
                .is_some_and(|app| app.actions.iter().any(|a| a.id == *id && a.name == *name)),
            _ => true,
        }
    }
}

impl Launcher {
    pub(super) fn step(&mut self, delta: i32, cx: &mut Context<Self>) {
        if self.menu.is_some() {
            return self.step_menu(delta, cx);
        }
        let (columns, _) = self.layout.shape();
        self.move_selection(cx, |selected, len| {
            let rows = len.div_ceil(columns) as i32;
            let row = ((selected / columns) as i32 + delta).rem_euclid(rows) as usize;
            (row * columns + selected % columns).min(len - 1)
        });
    }

    pub(super) fn step_across(&mut self, delta: i32, cx: &mut Context<Self>) {
        self.move_selection(cx, |selected, len| {
            (selected as i32 + delta).rem_euclid(len as i32) as usize
        });
    }

    fn move_selection(&mut self, cx: &mut Context<Self>, next: impl FnOnce(usize, usize) -> usize) {
        let len = self.matches.len();
        if self.can_choose(cx) && len > 0 {
            self.confirming = None;
            let index = if self.lost_selection().is_some() {
                self.selected
            } else {
                next(self.selected, len)
            };
            self.select_result(index);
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
        let key = &event.keystroke;
        if self.input.read(cx).is_composing() {
            if matches!(key.key.as_str(), "enter" | "tab") {
                cx.stop_propagation();
            }
            return;
        }
        let mods = key.modifiers;
        if key.key == "enter" && mods.control && !mods.alt && !mods.platform && !mods.function {
            if self.mode == Mode::Search && !event.is_held && !super::Query::parse(&self.query).text.is_empty() {
                self.close_menu(w, cx);
                self.ask_agent(!mods.shift, w, cx);
            }
            cx.stop_propagation();
            return;
        }
        if self.menu.is_some() {
            self.menu_key(event, w, cx);
            cx.stop_propagation();
            return;
        }
        if mods.alt || mods.platform || mods.control || mods.function {
            return;
        }
        match (key.key.as_str(), mods.shift) {
            ("tab", false)
                if !event.is_held
                    && self.can_choose(cx)
                    && self.selected_item().is_some_and(|item| item.kind.opens_list()) =>
            {
                self.open(w, cx);
            }
            ("tab" | "menu", false) | ("f10", true) if !event.is_held => self.show_menu(w, cx),
            ("pagedown", false) => self.page(true, cx),
            ("pageup", false) => self.page(false, cx),
            ("enter", true)
                if !event.is_held
                    && self
                        .selected_item()
                        .is_some_and(|item| matches!(item.kind, ItemKind::Ask { .. })) =>
            {
                self.ask_agent(false, w, cx);
            }
            ("enter", true) if !event.is_held => self.launch_new(cx),
            ("enter", false) if !event.is_held => self.open(w, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    pub(super) fn step_menu(&mut self, delta: i32, cx: &mut Context<Self>) {
        if let Some(menu) = &mut self.menu
            && !menu.matches.is_empty()
        {
            let next = (menu.selected as i32 + delta).rem_euclid(menu.matches.len() as i32) as usize;
            if menu.review().is_none() || next <= menu.review_rows_shown {
                menu.selected = next;
                cx.notify();
            }
        }
    }

    fn menu_key(&mut self, event: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        let Some(menu) = &mut self.menu else { return };
        let key = &event.keystroke;
        let mods = key.modifiers;
        if mods.alt || mods.platform || mods.function || mods.control {
            return;
        }
        if menu.review().is_some() && !matches!(key.key.as_str(), "enter" | "backspace" | "pageup" | "pagedown") {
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
        if let Action::Detail(_) = action {
            if let Some(menu) = &mut self.menu {
                menu.selected = (index + 1).min(menu.matches.len().saturating_sub(1));
                cx.notify();
            }
            return;
        }
        let name = match &menu.kind {
            ItemKind::Setting(page) => page.breadcrumb.to_owned(),
            _ => menu.name.clone(),
        };
        let id = menu.id.clone();
        let window = match &menu.kind {
            ItemKind::Window { address, .. } => Some(address.clone()),
            _ => None,
        };
        self.close_menu(w, cx);
        match action {
            Action::Primary(_) => self.open(w, cx),
            Action::OpenThread(id) => self.open_thread(id, w, cx),
            Action::CopyUri(uri) => {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(uri.to_owned()));
                self.close(w, cx);
            }
            Action::Theme(command) => self.theme_action(command, w, cx),
            Action::Draft => self.ask_agent(false, w, cx),
            Action::About(_) => {
                let text = format!("Tell me about {name}");
                self.open_agent_action(crate::agent::ThreadAction::LauncherPrompt { text, send: false }, w, cx);
            }
            Action::ProjectThread(_) => {
                let Some(ItemKind::Project { id, .. }) = self.selected_item().map(|item| &item.kind) else {
                    return;
                };
                self.open_agent_action(crate::agent::ThreadAction::NewInProject(id.clone()), w, cx);
            }
            Action::ProjectDetails => {
                if let Some(ItemKind::Project { id, .. }) = self.selected_item().map(|i| &i.kind) {
                    self.open_agent_action(crate::agent::ThreadAction::InspectProject(id.clone()), w, cx);
                }
            }
            Action::ProjectSettings => {
                if let Some(ItemKind::Project { id, .. }) = self.selected_item().map(|i| &i.kind) {
                    self.launch(SearchLaunch::ProjectSettings(id.clone()), cx);
                }
            }
            Action::Run => super::scripts::run(self, cx),
            Action::Detail(_) => {}
            Action::Keep => pin_app(&self.model, &id, cx),
            Action::Remove => unpin_app(&self.model, &id, cx),
            Action::RemoveApp => self.open_software(SoftwareLink::RemoveEntry(id), cx),
            Action::New => self.launch_new(cx),
            Action::Desktop(action, _) => self.launch_action(id, action, cx),
            Action::Placement { app_id, .. } => {
                let Some(address) = window else { return };
                let choice = super::Choice::new(&id, super::Query::parse(&self.query).text);
                self.capture_placement(address, app_id, choice, w, cx);
            }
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
            Action::ShowWindows(thread) => {
                self.close(w, cx);
                agent_workspaces::toggle_menu(self.model.clone(), thread, 0., cx);
            }
            Action::Scale { output, scale_120, .. } => self.set_scale(output, scale_120, w, cx),
            Action::TextSize { size, .. } => self.set_text_size(size, w, cx),
            Action::Folder {
                target: Some(folder), ..
            } => self.launch(SearchLaunch::Folder(folder), cx),
            Action::Folder { target: None, .. } | Action::Full => {}
        }
    }
}
