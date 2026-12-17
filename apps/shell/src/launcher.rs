// SPDX-License-Identifier: MIT
//! Installed-application search and inline calculator launcher overlay.

mod view;

use crowbar_ui::{TextInput, TextInputStyle};
use gpui::{layer_shell::Anchor, layer_shell::*, prelude::*, *};

use crate::{
    catalog::{self, AppEntry},
    model::{ActivePopover, Model, Popover, clear_active_popover_if, close_active_popover, pin_app, unpin_app},
    ui::layer,
};

const PAGE_SIZE: usize = 6;
const ROW_HEIGHT: f32 = 44.;
const ROW_GAP: f32 = 2.;

#[derive(Clone, Copy, PartialEq, Eq)]
enum DockAction {
    Keep,
    Remove,
    Full,
    Unavailable,
}

impl DockAction {
    fn for_app(app: &AppEntry, model: &Model) -> Self {
        if model.dock.is_pinned(&app.id) {
            Self::Remove
        } else if model.dock.can_pin(&app.id) {
            Self::Keep
        } else {
            Self::Full
        }
    }
}

struct DockMenu {
    id: String,
    name: String,
    action: DockAction,
}

pub(crate) struct Launcher {
    model: Entity<Model>,
    input: Entity<TextInput>,
    apps: Vec<AppEntry>,
    matches: Vec<usize>,
    layout: view::Layout,
    query: String,
    selected: usize,
    scroll_rows: f32,
    results_revision: u64,
    pub(crate) error: Option<String>,
    pub(crate) busy: bool,
    menu: Option<DockMenu>,
    menu_focus: FocusHandle,
    _subscription: Subscription,
}

fn entries(mut apps: Vec<AppEntry>, model: &Model) -> Vec<AppEntry> {
    let projects = &model.agent.project().saved;
    apps.extend(projects.iter().map(|project| AppEntry {
        id: format!("{}{id}", catalog::PROJECT_PREFIX, id = project.id),
        name: crate::drawer::rows::project_name(project, projects),
        description: format!("Project · {}", project.primary),
        keywords: project.folders.join(" "),
        path: project.primary.clone().into(),
        wm_class: String::new(),
        icon_name: catalog::project_icon(&project.icon).name().into(),
    }));
    apps.push(AppEntry {
        id: "crowbaros:screenshot".into(),
        name: "Screenshot".into(),
        description: "Capture and edit a region, window, or display".into(),
        keywords: "print screen capture annotate redact".into(),
        path: Default::default(),
        wm_class: String::new(),
        icon_name: "display".into(),
    });
    apps
}

impl Popover for Launcher {
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        clear_active_popover_if(&self.model, ActivePopover::is::<Self>, cx);
        self.menu = None;
        self.busy = false;
        self.error = None;
        window.set_layer_mapped(false);
    }
}

impl Launcher {
    fn prepare_open(&mut self, apps: Vec<AppEntry>, window: &mut Window, cx: &mut Context<Self>) {
        self.apps = entries(apps, self.model.read(cx));
        self.query.clear();
        self.rank();
        self.selected = 0;
        self.scroll_rows = 0.;
        self.error = None;
        self.busy = false;
        self.menu = None;
        self.input.update(cx, TextInput::clear);
        window.focus(&self.input.focus_handle(cx), cx);
        window.set_layer_mapped(true);
        cx.notify();
    }

    fn rank(&mut self) {
        self.results_revision += 1;
        self.matches = if crowbar_calc::launcher_expression(&self.query) {
            Vec::new()
        } else {
            catalog::ranked(&self.apps, &self.query)
        };
    }

    fn can_choose(&self, cx: &App) -> bool {
        !self.busy && self.menu.is_none() && !self.input.read(cx).is_composing()
    }

    fn selected_app(&self) -> Option<&AppEntry> {
        self.matches.get(self.selected).map(|&index| &self.apps[index])
    }

    pub(crate) fn set_apps(&mut self, apps: Vec<AppEntry>, cx: &mut Context<Self>) {
        let apps = entries(apps, self.model.read(cx));
        if apps != self.apps {
            let selected = self.selected_app().map(|app| app.id.clone());
            self.apps = apps;
            self.rank();
            if let Some(id) = selected
                && let Some(index) = self.matches.iter().position(|&i| self.apps[i].id == id)
            {
                self.selected = index;
            }
            self.reveal();
            cx.notify();
        }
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
        self.selected = move_by_page(self.selected);
        self.scroll_rows = move_by_page(self.offset()) as f32;
        self.reveal();
        cx.notify();
    }

    fn step(&mut self, delta: i32, cx: &mut Context<Self>) {
        let len = self.matches.len();
        if self.can_choose(cx) && len > 0 {
            self.selected = (self.selected as i32 + delta).rem_euclid(len as i32) as usize;
            self.reveal();
            cx.notify();
        }
    }

    fn show_menu(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.can_choose(cx) {
            return;
        }
        if let Some(app) = self.selected_app().filter(|app| pinnable(app)) {
            self.menu = Some(DockMenu {
                id: app.id.clone(),
                name: app.name.clone(),
                action: DockAction::for_app(app, self.model.read(cx)),
            });
            w.focus(&self.menu_focus, cx);
            cx.notify();
        }
    }

    fn close_menu(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.menu.take().is_none() {
            return false;
        }
        w.focus(&self.input.focus_handle(cx), cx);
        cx.notify();
        true
    }

    fn dismiss(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.close_menu(w, cx) {
            self.close(w, cx);
        }
    }

    fn menu_action(&self, menu: &DockMenu, cx: &App) -> DockAction {
        if let Some(app) = self.selected_app()
            && app.id == menu.id
            && app.name == menu.name
            && menu.action == DockAction::for_app(app, self.model.read(cx))
        {
            menu.action
        } else {
            DockAction::Unavailable
        }
    }

    fn activate_menu(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(menu) = &self.menu else { return };
        match self.menu_action(menu, cx) {
            DockAction::Keep => pin_app(&self.model, &menu.id, cx),
            DockAction::Remove => unpin_app(&self.model, &menu.id, cx),
            _ => return,
        }
        self.close_menu(w, cx);
    }

    fn key(&mut self, event: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        if self.menu.is_some() {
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
            ("f10", true) | ("menu", false) if !event.is_held => self.show_menu(w, cx),
            ("pagedown", false) => self.page(true, cx),
            ("pageup", false) => self.page(false, cx),
            ("enter", false) if !event.is_held => self.open(w, cx),
            _ => return,
        }
        cx.stop_propagation();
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
        if let Some(app) = self.selected_app() {
            if app.id == "crowbaros:screenshot" {
                let tx = self.model.read(cx).tx.clone();
                self.close(window, cx);
                let _ = tx.send(crate::events::Event::Screenshot);
                return;
            }
            let m = self.model.read(cx);
            if let Some(id) = app.id.strip_prefix(catalog::PROJECT_PREFIX) {
                if !m
                    .agent
                    .project()
                    .get(id)
                    .is_some_and(|p| std::path::Path::new(&p.primary) == app.path)
                {
                    self.error = Some("This project changed. Choose it again.".into());
                    cx.notify();
                    return;
                }
                if !m.agent.can_open_project_panel() || !m.agent.can_open_desktop_target() {
                    self.error = Some("Projects are unavailable. Check the Agent drawer.".into());
                    cx.notify();
                    return;
                }
                let id = id.to_owned();
                let output = m.displays.first().cloned().unwrap_or_default();
                let width = window.viewport_size().width.into();
                self.close(window, cx);
                crate::drawer::open_project(&self.model, id, output, width, cx);
                return;
            }
            if let Some(client) = m.snapshot.clients.iter().find(|c| app.matches_class(&c.class)) {
                let address = client.address.clone();
                let compositor = m.compositor.clone();
                self.close(window, cx);
                compositor.focus_window(address);
            } else {
                let compositor = m.compositor.clone();
                let launcher_client = m.launcher_client.clone();
                let tx = m.tx.carrying();
                let path = app.path.clone();
                self.busy = true;
                self.error = None;
                launcher_client.launch(path, compositor, tx);
                cx.notify();
            }
        }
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
    let apps = entries(model.read(cx).apps.clone(), model.read(cx));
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
            let layout = view::Layout::fit(w.viewport_size());
            let input = cx.new(|cx| {
                TextInput::new(layout.placeholder(), 1024, cx)
                    .with_aria_label("Search apps and projects")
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
                        this.query = query;
                        this.rank();
                        this.selected = 0;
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
                    apps,
                    query: String::new(),
                    selected: 0,
                    scroll_rows: 0.,
                    results_revision: 0,
                    error: None,
                    busy: false,
                    menu: None,
                    _subscription: subscription,
                };
                launcher.rank();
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
