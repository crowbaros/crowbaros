// SPDX-License-Identifier: MIT
//! Installed-application search and inline calculator launcher overlay.

mod view;

use crowbar_ui::{TextInput, TextInputStyle};
use gpui::{layer_shell::Anchor, layer_shell::*, prelude::*, *};

use crate::{
    catalog::{self, AppEntry},
    icons::app_icon,
    model::{ActivePopover, Model, Popover, clear_active_popover_if, close_active_popover, pin_app, unpin_app},
    ui::{Close, Next, Open, Previous, icon, layer, palette_keycap},
};

const PAGE_SIZE: usize = 6;
const ROW_HEIGHT: f32 = 44.;
const ROW_GAP: f32 = 2.;

pub(crate) struct Launcher {
    model: Entity<Model>,
    input: Entity<TextInput>,
    apps: Vec<AppEntry>,
    query: String,
    selected: usize,
    scroll_rows: f32,
    results_revision: u64,
    pub(crate) error: Option<String>,
    pub(crate) busy: bool,
    /// The app whose menu is open, and where in the launcher it opened.
    menu: Option<(String, Point<Pixels>)>,
    _subscription: Subscription,
}

fn with_screenshot(mut apps: Vec<AppEntry>) -> Vec<AppEntry> {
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
        self.results_revision += 1;
        self.apps = with_screenshot(apps);
        self.query.clear();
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

    fn results(&self) -> Vec<AppEntry> {
        if crowbar_calc::launcher_expression(&self.query) {
            return Vec::new();
        }
        catalog::ranked(&self.apps, &self.query)
            .into_iter()
            .map(|i| self.apps[i].clone())
            .collect()
    }

    /// Lists the apps read again, keeping the selection in range.
    pub(crate) fn set_apps(&mut self, apps: Vec<AppEntry>, cx: &mut Context<Self>) {
        let apps = with_screenshot(apps);
        if apps != self.apps {
            self.results_revision += 1;
            self.apps = apps;
            let total = self.results().len();
            self.selected = self.selected.min(total.saturating_sub(1));
            self.scroll_rows = self.scroll_rows.min(total.saturating_sub(PAGE_SIZE) as f32);
            cx.notify();
        }
    }

    /// Closes the open app's menu, if one is. True if one was.
    fn close_menu(&mut self, cx: &mut Context<Self>) -> bool {
        let open = self.menu.take().is_some();
        if open {
            cx.notify();
        }
        open
    }

    fn offset(&self) -> usize {
        self.scroll_rows.round() as usize
    }

    fn scroll(&mut self, event: &ScrollEvent, total: usize, cx: &mut Context<Self>) {
        if self.menu.is_some() || total <= PAGE_SIZE {
            return;
        }
        let stride = px(ROW_HEIGHT + ROW_GAP);
        let delta = event.delta.pixel_delta(stride).y / stride;
        let previous = self.offset();
        self.scroll_rows = (self.scroll_rows - delta).clamp(0., (total - PAGE_SIZE) as f32);
        let offset = self.offset();
        if offset != previous {
            self.selected = offset + self.selected.saturating_sub(previous).min(PAGE_SIZE - 1);
            cx.notify();
        }
    }

    fn page(&mut self, forward: bool, total: usize, cx: &mut Context<Self>) {
        let offset = self.offset();
        let next = if forward {
            (offset + PAGE_SIZE).min(total.saturating_sub(PAGE_SIZE))
        } else {
            offset.saturating_sub(PAGE_SIZE)
        };
        self.selected = if forward {
            (self.selected + PAGE_SIZE).min(total - 1)
        } else {
            self.selected.saturating_sub(PAGE_SIZE)
        };
        self.scroll_rows = next as f32;
        cx.notify();
    }

    fn step(&mut self, delta: i32, cx: &mut Context<Self>) {
        let len = self.results().len();
        if len > 0 {
            self.selected = (self.selected as i32 + delta).rem_euclid(len as i32) as usize;
            let offset = self.offset();
            self.scroll_rows = offset.clamp(self.selected.saturating_sub(PAGE_SIZE - 1), self.selected) as f32;
        }
        cx.notify();
    }

    fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        if let Some(result) = crowbar_calc::launcher_result(&self.query) {
            if let Ok(value) = result {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(value.to_string()));
                self.close(window, cx);
            }
            return;
        }
        if let Some(app) = self.results().get(self.selected) {
            if app.id == "crowbaros:screenshot" {
                let tx = self.model.read(cx).tx.clone();
                self.close(window, cx);
                let _ = tx.send(crate::events::Event::Screenshot);
                return;
            }
            let m = self.model.read(cx);
            if let Some(client) = m.snapshot.clients.iter().find(|c| app.matches_class(&c.class)) {
                let address = client.address.clone();
                let compositor = m.compositor.clone();
                self.close(window, cx);
                compositor.focus_window(address);
            } else {
                let compositor = m.compositor.clone();
                let launcher_client = m.launcher_client.clone();
                let tx = m.tx.carrying();
                self.busy = true;
                self.error = None;
                launcher_client.launch(app.path.clone(), compositor, tx);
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

fn open_kept_window(model: Entity<Model>, mapped: bool, cx: &mut App) -> anyhow::Result<WindowHandle<Launcher>> {
    let apps = model.read(cx).apps.clone();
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
            let input = cx.new(|cx| {
                TextInput::new("Search applications…", 1024, cx)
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
                        this.results_revision += 1;
                        this.query = query;
                        this.selected = 0;
                        this.scroll_rows = 0.;
                        this.error = None;
                        cx.notify();
                    }
                });
                Launcher {
                    model: model_for_view,
                    input,
                    apps: with_screenshot(apps),
                    query: String::new(),
                    selected: 0,
                    scroll_rows: 0.,
                    results_revision: 0,
                    error: None,
                    busy: false,
                    menu: None,
                    _subscription: subscription,
                }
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
