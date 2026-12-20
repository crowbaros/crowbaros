// SPDX-License-Identifier: MIT

mod actions;
mod commands;
mod home;
mod items;
mod search;
mod settings;
mod view;

use crate::launcher_client::SearchLaunch;
use crate::launcher_client::usage::{self, Choice, History};
use actions::Sheet;
use commands::Command;
use crowbar_actions::power::PowerAct;
use items::{ItemKind, LauncherItem, entries};
use search::{Hit, Query};

use crowbar_ui::{TextInput, TextInputStyle};
use gpui::{layer_shell::Anchor, layer_shell::*, prelude::*, *};

use crate::{
    catalog::{self, AppEntry},
    model::{ActivePopover, Model, Popover, clear_active_popover_if, close_active_popover},
    ui::layer,
};

const PAGE_SIZE: usize = 8;
const ROW_HEIGHT: f32 = 44.;
const ROW_GAP: f32 = 2.;

pub(crate) struct Launcher {
    model: Entity<Model>,
    input: Entity<TextInput>,
    items: Vec<LauncherItem>,
    matches: Vec<Hit>,
    layout: view::Layout,
    query: String,
    selected: usize,
    navigated: bool,
    scroll_rows: f32,
    results_revision: u64,
    pub(crate) error: Option<String>,
    pub(crate) busy: bool,
    menu: Option<Sheet>,
    confirming: Option<PowerAct>,
    session: u64,
    devices_failed: bool,
    _activation: Subscription,
    menu_focus: FocusHandle,
    _subscription: Subscription,
}

impl Popover for Launcher {
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        clear_active_popover_if(&self.model, ActivePopover::is::<Self>, cx);
        self.menu = None;
        self.confirming = None;
        self.session += 1;
        self.busy = false;
        self.error = None;
        window.set_layer_mapped(false);
    }
}

impl Launcher {
    fn prepare_open(&mut self, apps: Vec<AppEntry>, window: &mut Window, cx: &mut Context<Self>) {
        self.session += 1;
        self.devices_failed = false;
        self.confirming = None;
        self.items = entries(apps, self.model.read(cx));
        self.query.clear();
        self.rank(cx);
        self.selected = 0;
        self.navigated = false;
        self.scroll_rows = 0.;
        self.error = None;
        self.busy = false;
        self.menu = None;
        self.input.update(cx, TextInput::clear);
        window.focus(&self.input.focus_handle(cx), cx);
        window.set_layer_mapped(true);
        self.read_devices(cx);
        cx.notify();
    }

    fn rank(&mut self, cx: &App) {
        let model = self.model.read(cx);
        let history = &model.launcher_history;
        self.results_revision += 1;
        self.matches = if crowbar_calc::launcher_expression(&self.query) {
            Vec::new()
        } else if self.query.trim().is_empty() {
            home::home(&history.usage, &self.items, &model.dock.pins, usage::now())
        } else {
            search::ranked(&self.items, &Query::parse(&self.query), &history.usage, usage::now())
        };
    }

    fn can_choose(&self, cx: &App) -> bool {
        !self.busy && self.menu.is_none() && !self.input.read(cx).is_composing()
    }

    fn selected_app(&self) -> Option<&AppEntry> {
        let item = self.selected_item()?;
        match &item.kind {
            ItemKind::Window { app: Some(id), .. } => self.items.iter().find(|i| i.id == *id)?.app(),
            _ => item.app(),
        }
    }

    fn selected_item(&self) -> Option<&LauncherItem> {
        self.matches.get(self.selected).map(|hit| &self.items[hit.index])
    }

    pub(crate) fn set_apps(&mut self, apps: Vec<AppEntry>, cx: &mut Context<Self>) {
        let mut items = entries(apps, self.model.read(cx));
        if self.devices_failed {
            items.retain(|item| !matches!(item.kind, ItemKind::Command(command) if command.is_control()));
        }
        if items != self.items {
            self.refresh_ranking(Some(items), cx);
        }
    }

    fn refresh_ranking(&mut self, items: Option<Vec<LauncherItem>>, cx: &mut Context<Self>) {
        let selected = self
            .selected_item()
            .filter(|_| self.navigated || self.menu.is_some() || self.busy)
            .map(|item| item.id.clone());
        if let Some(items) = items {
            self.items = items;
            if let Some(menu) = &mut self.menu {
                menu.refresh_window(&self.items);
            }
        }
        self.rank(cx);
        if let Some(id) = selected
            && let Some(index) = self.matches.iter().position(|hit| self.items[hit.index].id == id)
        {
            self.selected = index;
        }
        self.reveal();
        if let Some(act) = self.confirming
            && !matches!(self.selected_item().map(|item| &item.kind), Some(ItemKind::Command(Command::Power(current))) if *current == act)
        {
            self.confirming = None;
        }
        cx.notify();
    }

    pub(crate) fn history_loaded(&mut self, cx: &mut Context<Self>) {
        self.refresh_ranking(None, cx);
    }

    fn offset(&self) -> usize {
        self.scroll_rows.round() as usize
    }

    fn reveal(&mut self) {
        self.selected = self.selected.min(self.matches.len().saturating_sub(1));
        let first = self.selected.saturating_sub(self.layout.rows - 1);
        let last = self.selected.min(self.matches.len().saturating_sub(self.layout.rows));
        self.scroll_rows = self.offset().clamp(first, last) as f32;
    }

    fn scroll(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) {
        if let Some(menu) = &mut self.menu {
            if !event.modifiers.modified() && menu.matches.len() > self.layout.rows {
                let stride = px(self.layout.stride());
                let delta = event.delta.pixel_delta(stride).y / stride;
                menu.selected = (menu.selected as f32 - delta)
                    .round()
                    .clamp(0., (menu.matches.len() - 1) as f32) as usize;
                cx.notify();
            }
            return;
        }
        let total = self.matches.len();
        if !self.can_choose(cx) || event.modifiers.modified() || total <= self.layout.rows {
            self.scroll_rows = self.offset() as f32;
            return;
        }
        let stride = px(self.layout.stride());
        let delta = event.delta.pixel_delta(stride).y / stride;
        let previous = self.offset();
        self.scroll_rows = (self.scroll_rows - delta).clamp(0., (total - self.layout.rows) as f32);
        let offset = self.offset();
        if offset != previous {
            self.confirming = None;
            self.navigated = true;
            self.selected = offset + self.selected.saturating_sub(previous).min(self.layout.rows - 1);
            cx.notify();
        }
    }

    fn page(&mut self, forward: bool, cx: &mut Context<Self>) {
        if !self.can_choose(cx) || self.matches.is_empty() {
            return;
        }
        let move_by_page = |i: usize| {
            if forward {
                i + self.layout.rows
            } else {
                i.saturating_sub(self.layout.rows)
            }
        };
        self.confirming = None;
        self.navigated = true;
        self.selected = move_by_page(self.selected);
        self.scroll_rows = move_by_page(self.offset()) as f32;
        self.reveal();
        cx.notify();
    }

    fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_choose(cx) {
            return;
        }
        if let Some(result) = crowbar_calc::launcher_result(&self.query) {
            if let Ok(value) = result {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(value.to_string()));
                self.close(window, cx);
            }
            return;
        }
        let Some(item) = self.selected_item() else { return };
        let choice = || Choice::new(&item.id, Query::parse(&self.query).text);
        let m = self.model.read(cx);
        match &item.kind {
            ItemKind::Command(command) => self.run_command(*command, choice(), window, cx),
            ItemKind::Setting(entry) => {
                let compositor = m.compositor.clone();
                let launcher_client = m.launcher_client.clone();
                let tx = m.tx.carrying();
                let entry = *entry;
                let choice = choice();
                self.busy = true;
                self.error = None;
                launcher_client.launch_settings_from_search(entry, compositor, tx, choice);
                cx.notify();
            }
            ItemKind::WaitingThread(id) => {
                if !m.agent.can_open_desktop_target() || !m.agent.state().connected() {
                    self.error = Some("Threads are unavailable. Check the Agent’s surface.".into());
                    cx.notify();
                    return;
                }
                let id = id.clone();
                let output = m.displays.first().cloned().unwrap_or_default();
                let width = window.viewport_size().width.into();
                self.close(window, cx);
                crate::drawer::open_to_target(&self.model, Some(id), output, width, cx);
            }
            ItemKind::Project { id, primary, .. } => {
                if !m.agent.project().get(id).is_some_and(|p| p.primary == *primary) {
                    self.error = Some("This project changed. Choose it again.".into());
                    cx.notify();
                    return;
                }
                if !m.agent.can_open_project_panel() || !m.agent.can_open_desktop_target() {
                    self.error = Some("Projects are unavailable. Check the Agent’s surface.".into());
                    cx.notify();
                    return;
                }
                let id = id.clone();
                let output = m.displays.first().cloned().unwrap_or_default();
                let width = window.viewport_size().width.into();
                self.model.update(cx, |m, _| m.launcher_history.record(choice()));
                self.close(window, cx);
                crate::drawer::open_project(&self.model, id, output, width, cx);
            }
            ItemKind::Window { address, .. } => {
                let address = address.clone();
                let compositor = m.compositor.clone();
                self.close(window, cx);
                compositor.focus_window(address);
            }
            ItemKind::Workspace(id) => {
                let id = *id;
                let compositor = m.compositor.clone();
                self.model.update(cx, |m, _| m.launcher_history.record(choice()));
                self.close(window, cx);
                compositor.focus_workspace(id);
            }
            ItemKind::AgentWorkspace(thread) => {
                let thread = thread.clone();
                let compositor = m.compositor.clone();
                self.close(window, cx);
                compositor.show_agent_workspace(thread);
            }
            ItemKind::DesktopAction { app, action } => self.launch_action(app.clone(), action.clone(), cx),
            ItemKind::App(app) => {
                if let Some(client) = m.recent_window(app) {
                    let address = client.address.clone();
                    let compositor = m.compositor.clone();
                    self.model.update(cx, |m, _| m.launcher_history.record(choice()));
                    self.close(window, cx);
                    compositor.focus_window(address);
                } else {
                    self.launch(SearchLaunch::App(app.path.clone()), cx);
                }
            }
        }
    }

    fn launch_new(&mut self, cx: &mut Context<Self>) {
        if self.can_choose(cx)
            && let Some(app) = self.selected_app()
        {
            let target = match app.actions.iter().find(|action| action.id == "new-window") {
                Some(action) => SearchLaunch::Action(app.path.clone(), action.id.clone()),
                None => SearchLaunch::App(app.path.clone()),
            };
            self.launch(target, cx);
        }
    }

    fn launch_action(&mut self, app: String, action: String, cx: &mut Context<Self>) {
        let Some(entry) = self
            .model
            .read(cx)
            .apps
            .iter()
            .find(|entry| entry.id == app && entry.actions.iter().any(|a| a.id == action))
        else {
            self.error = Some("This action is unavailable. Choose another app.".into());
            cx.notify();
            return;
        };
        self.launch(SearchLaunch::Action(entry.path.clone(), action), cx);
    }

    fn launch(&mut self, target: SearchLaunch, cx: &mut Context<Self>) {
        let Some(item) = self.selected_item() else { return };
        let m = self.model.read(cx);
        let choice = match &item.kind {
            ItemKind::Window { app: Some(id), .. } => Choice::new(id, ""),
            _ => Choice::new(&item.id, Query::parse(&self.query).text),
        };
        self.busy = true;
        self.error = None;
        m.launcher_client
            .launch_from_search(target, m.compositor.clone(), m.tx.carrying(), choice);
        cx.notify();
    }
}

/// Whether an entry is an app the dock can keep: not one of the launcher's
/// own actions, and named as the launcher service keeps a pin.
fn pinnable(app: &AppEntry) -> bool {
    crowbar_protocol::launcher::is_dock_pin_id(&app.id)
}

pub(crate) fn refresh_entries(model: &Entity<Model>, cx: &mut App) {
    if let Some(w) = model.read(cx).popover::<Launcher>() {
        let apps = model.read(cx).apps.clone();
        let _ = w.update(cx, |v, _, cx| v.set_apps(apps, cx));
    }
}

fn open_kept_window(model: Entity<Model>, mapped: bool, cx: &mut App) -> anyhow::Result<WindowHandle<Launcher>> {
    let items = entries(model.read(cx).apps.clone(), model.read(cx));
    let model_for_view = model.clone();
    let window = cx.open_window(
        layer(
            "launcher",
            Layer::Overlay,
            Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT,
            0.,
            0.,
            Some(-1.),
            KeyboardInteractivity::Exclusive,
        ),
        move |w, cx| {
            let layout = view::Layout::fit(w.viewport_size(), 0);
            let input = cx.new(|cx| {
                TextInput::new(layout.placeholder(), 1024, cx)
                    .with_aria_label("Search apps, commands and projects")
                    .with_style(TextInputStyle::Bare)
                    .with_text_size(15.)
                    .with_line_height(22.)
                    .with_inner_height(30.)
                    .with_inner_padding(4.)
                    .with_tab_stop(false)
                    .with_submit_cancel_keys(false)
            });
            w.focus(&input.focus_handle(cx), cx);
            if !mapped {
                w.set_layer_mapped(false);
            }
            cx.new(|cx| {
                let subscription = cx.observe(&input, |this: &mut Launcher, input, cx| {
                    let query = input.read(cx).text().to_string();
                    if query != this.query {
                        this.confirming = None;
                        this.query = query;
                        this.rank(cx);
                        this.selected = 0;
                        this.navigated = false;
                        this.scroll_rows = 0.;
                        this.error = None;
                        cx.notify();
                    }
                });
                let mut launcher = Launcher {
                    matches: Vec::new(),
                    layout,
                    menu_focus: cx.focus_handle(),
                    model: model_for_view,
                    input,
                    items,
                    query: String::new(),
                    selected: 0,
                    navigated: false,
                    scroll_rows: 0.,
                    results_revision: 0,
                    error: None,
                    busy: false,
                    menu: None,
                    session: 0,
                    devices_failed: false,
                    confirming: None,
                    _activation: cx.observe_window_activation(w, |this: &mut Launcher, w, cx| {
                        if !w.is_window_active() && this.confirming.take().is_some() {
                            cx.notify();
                        }
                    }),
                    _subscription: subscription,
                };
                launcher.rank(cx);
                if mapped {
                    launcher.read_devices(cx);
                }
                launcher
            })
        },
    )?;
    model.update(cx, |m, _| {
        m.launcher_window = Some(window.into());
    });
    Ok(window)
}

/// Creates the launcher's layer window at startup, unmapped, so opening it maps
/// the kept surface instead of creating a new window and GPU swapchain.
pub(crate) fn preload(model: Entity<Model>, cx: &mut App) {
    model.update(cx, |m, _| {
        m.launcher_history = History::start(m.launcher_client.clone(), m.tx.carrying());
    });
    if let Err(e) = open_kept_window(model, false, cx) {
        log::error!("Preloading launcher: {e}");
    }
}

pub(crate) fn toggle(model: Entity<Model>, cx: &mut App) {
    if model.read(cx).popover::<Launcher>().is_some() {
        log::info!("SHELL launcher open=false");
        close_active_popover(&model, cx);
        return;
    }
    close_active_popover(&model, cx);
    log::info!("SHELL launcher open=true");
    let (apps, client, tx, kept) = {
        let m = model.read(cx);
        (
            m.apps.clone(),
            m.launcher_client.clone(),
            m.tx.carrying(),
            m.launcher_window.and_then(|w| w.downcast::<Launcher>()),
        )
    };
    catalog::refresh(client, tx);
    if let Some(window) = kept
        && window.update(cx, |view, w, cx| view.prepare_open(apps, w, cx)).is_ok()
    {
        model.update(cx, |m, _| {
            m.active_popover = Some(ActivePopover::new(window));
        });
        return;
    }
    match open_kept_window(model.clone(), true, cx) {
        Ok(w) => model.update(cx, |m, _| {
            m.active_popover = Some(ActivePopover::new(w));
        }),
        Err(e) => log::error!("Opening launcher: {e}"),
    }
}

#[cfg(test)]
mod tests;
