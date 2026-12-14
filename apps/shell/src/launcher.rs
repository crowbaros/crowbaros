// SPDX-License-Identifier: MIT
//! Installed-application search and inline calculator launcher overlay.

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

impl Render for Launcher {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.model.read(cx).palette();
        let icons = self.model.read(cx).icons.clone();
        let calculation = crowbar_calc::launcher_result(&self.query);
        let is_math = calculation.is_some();
        let math_ready = matches!(calculation, Some(Ok(_)));
        let results = self.results();
        let total = results.len();
        let revision = self.results_revision;
        let selected = self.selected;
        let offset = self.offset();
        let end = (offset + PAGE_SIZE).min(total);
        let busy = self.busy;
        let menu = self.menu.clone();
        let pinned_menu = menu
            .as_ref()
            .is_some_and(|(id, _)| self.model.read(cx).dock.is_pinned(id));
        let can_pin = menu
            .as_ref()
            .is_some_and(|(id, _)| self.model.read(cx).dock.can_pin(id));
        self.input.update(cx, |input, _| input.set_palette(p.to_ui_palette()));
        div()
            .id("launcher-backdrop")
            .size_full()
            .relative()
            .flex()
            .items_start()
            .justify_center()
            .pt(px(56.))
            .bg(rgba(0x080d1280))
            .font_family("Manrope")
            .text_color(rgb(p.text))
            .text_size(px(13.))
            .key_context("Launcher")
            .on_action(cx.listener(|this, _: &Next, _, cx| this.step(1, cx)))
            .on_action(cx.listener(|this, _: &Previous, _, cx| this.step(-1, cx)))
            .on_action(cx.listener(|this, _: &Open, w, cx| this.open(w, cx)))
            .on_action(cx.listener(|this, _: &Close, w, cx| {
                if !this.close_menu(cx) {
                    this.close(w, cx);
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, w, cx| {
                    if !this.close_menu(cx) {
                        this.close(w, cx);
                    }
                }),
            )
            .child(
                div()
                    .id("launcher-panel")
                    .on_scroll(cx.listener(move |this, event, _, cx| {
                        if this.results_revision == revision {
                            this.scroll(event, total, cx);
                        }
                    }))
                    .w(px(520.))
                    .mx(px(24.))
                    .flex()
                    .flex_col()
                    .rounded(px(12.))
                    .bg(rgb(p.canvas))
                    .border_1()
                    .border_color(rgb(p.line))
                    .overflow_hidden()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.close_menu(cx);
                            cx.stop_propagation();
                        }),
                    )
                    .child(
                        div()
                            .h(px(46.))
                            .px(px(16.))
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .border_b_1()
                            .border_color(rgb(p.line))
                            .child(icon("search", p.muted, 18.))
                            .child(div().flex_1().min_w_0().child(self.input.clone()))
                            .child(
                                div()
                                    .id("close-launcher")
                                    .size(px(26.))
                                    .rounded(px(6.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(rgb(p.surface)))
                                    .child(icon("close", p.muted, 14.))
                                    .on_click(cx.listener(|this, _, w, cx| this.close(w, cx))),
                            ),
                    )
                    .child(
                        div()
                            .py(px(6.))
                            .px(px(8.))
                            .flex()
                            .flex_col()
                            .gap(px(ROW_GAP))
                            .when_some(calculation, |d, result| {
                                let valid = result.is_ok();
                                let text = result.map_or_else(|e| e.to_string(), |v| v.to_string());
                                d.child(
                                    div()
                                        .id("math-result")
                                        .px(px(12.))
                                        .py(px(16.))
                                        .rounded(px(7.))
                                        .bg(rgb(p.surface))
                                        .border_1()
                                        .border_color(rgb(p.focus))
                                        .child(
                                            div()
                                                .font_family("IBM Plex Mono")
                                                .text_size(px(if valid { 24. } else { 13. }))
                                                .text_ellipsis()
                                                .child(text),
                                        )
                                        .child(div().mt(px(6.)).text_size(px(12.)).text_color(rgb(p.muted)).child(
                                            if valid {
                                                "Enter to copy result"
                                            } else {
                                                "Edit the expression to try again"
                                            },
                                        ))
                                        .when(valid, |d| {
                                            d.cursor_pointer()
                                                .on_click(cx.listener(|this, _, w, cx| this.open(w, cx)))
                                        }),
                                )
                            })
                            .when(total == 0 && !is_math, |d| {
                                d.child(
                                    div()
                                        .px(px(12.))
                                        .py(px(20.))
                                        .child(
                                            div()
                                                .text_size(px(14.))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .child("No applications found"),
                                        )
                                        .child(
                                            div()
                                                .mt(px(4.))
                                                .text_size(px(12.))
                                                .text_color(rgb(p.muted))
                                                .child("Try a shorter name or clear your search."),
                                        ),
                                )
                            })
                            .children(
                                results
                                    .into_iter()
                                    .enumerate()
                                    .take(end)
                                    .skip(offset)
                                    .map(|(index, app)| {
                                        let is_selected = index == selected;
                                        let menu_id = pinnable(&app).then(|| app.id.clone());
                                        div()
                                            .id(("result", index))
                                            .relative()
                                            .h(px(ROW_HEIGHT))
                                            .pl(px(10.))
                                            .pr(px(12.))
                                            .flex()
                                            .items_center()
                                            .gap(px(10.))
                                            .rounded(px(7.))
                                            .overflow_hidden()
                                            .bg(rgb(if is_selected { p.surface } else { p.canvas }))
                                            .cursor_pointer()
                                            .hover(move |s| s.bg(rgb(p.surface)))
                                            .when(is_selected, |d| {
                                                d.child(
                                                    div()
                                                        .absolute()
                                                        .left_0()
                                                        .top(px(6.))
                                                        .bottom(px(6.))
                                                        .w(px(2.))
                                                        .rounded_full()
                                                        .bg(rgb(p.focus)),
                                                )
                                            })
                                            .child(div().size(px(28.)).flex().items_center().justify_center().child(
                                                app_icon(
                                                    &app,
                                                    &icons,
                                                    if is_selected { p.focus } else { p.muted },
                                                    20.,
                                                ),
                                            ))
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .flex()
                                                    .flex_col()
                                                    .justify_center()
                                                    .child(
                                                        div()
                                                            .text_size(px(13.))
                                                            .line_height(px(17.))
                                                            .font_weight(FontWeight::SEMIBOLD)
                                                            .text_color(rgb(p.text))
                                                            .text_ellipsis()
                                                            .child(app.name),
                                                    )
                                                    .when(!app.description.is_empty(), |d| {
                                                        d.child(
                                                            div()
                                                                .text_size(px(11.5))
                                                                .line_height(px(15.))
                                                                .text_color(rgb(p.muted))
                                                                .text_ellipsis()
                                                                .child(app.description),
                                                        )
                                                    }),
                                            )
                                            .when(is_selected, |d| d.child(icon("arrow", p.focus, 15.)))
                                            .on_mouse_move(cx.listener(move |this, _, _, cx| {
                                                if this.results_revision == revision
                                                    && this.offset() == offset
                                                    && this.selected != index
                                                {
                                                    this.selected = index;
                                                    cx.notify();
                                                }
                                            }))
                                            .on_click(cx.listener(move |this, _, w, cx| {
                                                if this.results_revision == revision && this.offset() == offset {
                                                    this.selected = index;
                                                    this.open(w, cx);
                                                }
                                            }))
                                            .when_some(menu_id, |d, id| {
                                                d.on_aux_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                                                    if this.results_revision == revision
                                                        && this.offset() == offset
                                                        && event.is_right_click()
                                                    {
                                                        this.selected = index;
                                                        this.menu = Some((id.clone(), event.position()));
                                                        cx.notify();
                                                    }
                                                }))
                                            })
                                    }),
                            ),
                    )
                    .when(self.error.is_some(), |d| {
                        d.child(
                            div()
                                .px(px(16.))
                                .py(px(6.))
                                .text_size(px(11.5))
                                .text_color(rgb(p.text))
                                .child(self.error.clone().unwrap_or_default()),
                        )
                    })
                    .child(
                        div()
                            .h(px(34.))
                            .px(px(16.))
                            .flex()
                            .items_center()
                            .justify_between()
                            .border_t_1()
                            .border_color(rgb(p.line))
                            .text_size(px(11.))
                            .text_color(rgb(p.muted))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(10.))
                                    .child(if busy {
                                        "Opening application…".into()
                                    } else if is_math {
                                        "Calculator".into()
                                    } else if total > PAGE_SIZE {
                                        format!("{}–{} of {total}", offset + 1, end)
                                    } else if total == 1 {
                                        "1 application".into()
                                    } else {
                                        format!("{total} applications")
                                    })
                                    .when(total > PAGE_SIZE, |d| {
                                        d.child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(6.))
                                                .child(
                                                    div()
                                                        .id("previous-page")
                                                        .cursor_pointer()
                                                        .px(px(4.))
                                                        .py(px(2.))
                                                        .rounded(px(4.))
                                                        .hover(move |s| s.bg(rgb(p.surface)))
                                                        .child("Prev")
                                                        .on_click(cx.listener(move |this, _, _, cx| {
                                                            if this.results_revision == revision {
                                                                this.page(false, total, cx);
                                                            }
                                                        })),
                                                )
                                                .child(
                                                    div()
                                                        .id("next-page")
                                                        .cursor_pointer()
                                                        .px(px(4.))
                                                        .py(px(2.))
                                                        .rounded(px(4.))
                                                        .hover(move |s| s.bg(rgb(p.surface)))
                                                        .child("Next")
                                                        .on_click(cx.listener(move |this, _, _, cx| {
                                                            if this.results_revision == revision {
                                                                this.page(true, total, cx);
                                                            }
                                                        })),
                                                ),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(10.))
                                    .when(!is_math, |d| {
                                        d.child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(4.))
                                                .child(palette_keycap("↑ ↓", p))
                                                .child("choose"),
                                        )
                                    })
                                    .when(!is_math || math_ready, |d| {
                                        d.child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(4.))
                                                .child(palette_keycap("Enter", p))
                                                .child(if is_math { "copy" } else { "open" }),
                                        )
                                    })
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(4.))
                                            .child(palette_keycap("Esc", p))
                                            .child("close"),
                                    ),
                            ),
                    ),
            )
            .when_some(menu, |d, (id, at)| {
                d.child(self.render_menu(id, at, pinned_menu, can_pin, p, cx))
            })
    }
}

/// Whether an entry is an app the dock can keep: not one of the launcher's
/// own actions, and named as the launcher service keeps a pin.
fn pinnable(app: &AppEntry) -> bool {
    crowbar_protocol::launcher::is_dock_pin_id(&app.id)
}

impl Launcher {
    fn render_menu(
        &self,
        id: String,
        at: Point<Pixels>,
        pinned: bool,
        can_pin: bool,
        p: crate::theme::Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let label = if pinned { "Remove from Dock" } else { "Keep in Dock" };
        let enabled = pinned || can_pin;
        div()
            .id("launcher-menu")
            .absolute()
            .left(at.x)
            .top(at.y)
            .w(px(184.))
            .p(px(5.))
            .rounded(px(10.))
            .bg(rgb(p.canvas))
            .border_1()
            .border_color(rgb(p.line))
            .text_size(px(12.5))
            .text_color(rgb(p.text))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .id("launcher-menu-pin")
                    .px(px(8.))
                    .py(px(5.))
                    .rounded(px(6.))
                    .when(enabled, |d| d.cursor_pointer().hover(move |s| s.bg(rgb(p.surface))))
                    .when(!enabled, |d| d.text_color(rgb(p.muted)))
                    .child(if enabled { label } else { "The dock is full" })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !enabled {
                            return;
                        }
                        log::info!("SHELL launcher {label} app={id}");
                        this.menu = None;
                        if pinned {
                            unpin_app(&this.model, &id, cx);
                        } else {
                            pin_app(&this.model, &id, cx);
                        }
                        cx.notify();
                    })),
            )
    }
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
mod tests {
    use std::sync::{Arc, Mutex};

    use gpui::{AppContext, Entity, WindowHandle};

    use super::{Launcher, preload, toggle};
    use crate::{
        agent::{AgentController, AgentViewSnapshot},
        catalog::AppEntry,
        compositor::CompositorClient,
        events,
        launcher_client::LauncherClient,
        model::{Model, ModelInit},
        theme,
        unlock::UnlockClient,
    };

    fn test_model(apps: Vec<AppEntry>, cx: &mut gpui::TestAppContext) -> Entity<Model> {
        let (tx, _rx) = events::channel();
        let controller = AgentController::new(false);
        let agent_view = Arc::new(Mutex::new(AgentViewSnapshot {
            state: controller.state().clone(),
            ..Default::default()
        }));
        cx.new(|_| {
            let mut model = Model::new(ModelInit {
                preferences: theme::before_any_is_read(),
                agent: controller,
                agent_tx: None,
                agent_view,
                tx,
                compositor: CompositorClient::disconnected(),
                launcher_client: LauncherClient::default(),
                unlock_client: UnlockClient::default(),
                notify_link: None,
                agent_surface_moved: |_, _| {},
                person: "crowbar".into(),
            });
            model.apps = apps;
            model
        })
    }

    fn app_entry(id: &str, name: &str) -> AppEntry {
        AppEntry {
            id: id.into(),
            name: name.into(),
            description: String::new(),
            keywords: String::new(),
            path: Default::default(),
            wm_class: String::new(),
            icon_name: String::new(),
        }
    }

    fn kept_handle(model: &Entity<Model>, cx: &mut gpui::TestAppContext) -> WindowHandle<Launcher> {
        model
            .read_with(cx, |m, _| m.launcher_window.and_then(|w| w.downcast::<Launcher>()))
            .expect("kept launcher window")
    }

    #[gpui::test]
    fn wheel_ignores_open_menus_and_a_stale_results_list(cx: &mut gpui::TestAppContext) {
        use gpui::{ScrollDelta, ScrollEvent, VisualTestContext, point, px};

        let apps = (0..10)
            .map(|i| app_entry(&format!("{i}.desktop"), &format!("App {i}")))
            .collect();
        let model = test_model(apps, cx);
        cx.update(|cx| toggle(model.clone(), cx));
        let handle = kept_handle(&model, cx);
        let mut window = VisualTestContext::from_window(*handle, cx);
        window.simulate_resize(gpui::size(px(800.), px(600.)));
        window.run_until_parked();
        let position = point(px(400.), px(130.));
        let wheel = ScrollEvent {
            position,
            delta: ScrollDelta::Lines(point(0., -3.)),
            ..Default::default()
        };
        window.update(|w, cx| {
            let view = w.root::<Launcher>().unwrap().unwrap();
            view.update(cx, |view, _| view.menu = Some(("0.desktop".into(), position)));
            w.dispatch_event(gpui::PlatformInput::Scroll(wheel.clone()), cx);
            view.update(cx, |view, cx| {
                assert_eq!((view.offset(), view.selected), (0, 0));
                view.close_menu(cx);
                view.set_apps(Vec::new(), cx);
            });
            w.dispatch_event(gpui::PlatformInput::Scroll(wheel), cx);
            assert_eq!(view.read(cx).offset(), 0);
        });
    }

    #[gpui::test]
    fn launcher_ignores_old_rows_until_redraw_and_pages_to_the_last_app(cx: &mut gpui::TestAppContext) {
        use gpui::{MouseMoveEvent, PlatformInput, ScrollDelta, ScrollEvent, VisualTestContext, point, px};

        let apps = (0..6)
            .map(|i| app_entry(&format!("{i}.desktop"), &format!("App {i}")))
            .collect();
        let model = test_model(apps, cx);
        cx.update(|cx| toggle(model.clone(), cx));
        let handle = kept_handle(&model, cx);
        let mut window = VisualTestContext::from_window(*handle, cx);
        window.simulate_resize(gpui::size(px(800.), px(600.)));
        window.run_until_parked();
        let position = point(px(400.), px(130.));
        window.simulate_mouse_move(position, None, Default::default());
        window.update(|w, cx| {
            w.dispatch_event(
                PlatformInput::Scroll(ScrollEvent {
                    position,
                    delta: ScrollDelta::Lines(point(0., -3.)),
                    ..Default::default()
                }),
                cx,
            );
            w.dispatch_event(
                PlatformInput::MouseMove(MouseMoveEvent {
                    position: point(px(401.), px(130.)),
                    ..Default::default()
                }),
                cx,
            );
        });
        cx.update(|cx| {
            handle
                .update(cx, |view, _, cx| {
                    assert_eq!((view.offset(), view.selected), (1, 1));
                    view.page(false, 7, cx);
                    assert_eq!((view.offset(), view.selected), (0, 0));
                    view.page(true, 7, cx);
                    assert_eq!((view.offset(), view.selected), (1, 6));
                })
                .unwrap();
        });
    }

    #[gpui::test]
    fn wheel_scrolls_the_results_and_stops_at_both_ends(cx: &mut gpui::TestAppContext) {
        use gpui::{ScrollDelta, ScrollEvent, VisualTestContext, point, px};

        let apps = (0..14)
            .map(|i| app_entry(&format!("{i}.desktop"), &format!("App {i}")))
            .collect();
        let model = test_model(apps, cx);
        cx.update(|cx| toggle(model.clone(), cx));
        let handle = kept_handle(&model, cx);
        let mut window = VisualTestContext::from_window(*handle, cx);
        window.simulate_resize(gpui::size(px(800.), px(600.)));
        window.run_until_parked();
        let position = window.update(|w, _| point(w.viewport_size().width / 2., px(130.)));
        window.simulate_mouse_move(position, None, Default::default());
        let state = || handle.read_with(cx, |view, _| (view.offset(), view.selected)).unwrap();
        window.dispatch_action(crate::ui::Previous);
        assert_eq!(state(), (9, 14));
        window.dispatch_action(crate::ui::Next);
        assert_eq!(state(), (0, 0));
        let mut scroll = |delta| {
            window.simulate_event(ScrollEvent {
                position,
                delta,
                ..Default::default()
            });
            state()
        };
        let lines = |y| ScrollDelta::Lines(point(0., y));
        let pixels = |y| ScrollDelta::Pixels(point(px(0.), px(y)));
        assert_eq!(scroll(lines(-1.)), (1, 1));
        assert_eq!(scroll(lines(-100.)), (9, 9));
        assert_eq!(scroll(lines(100.)), (0, 0));
        assert_eq!(scroll(pixels(-15.)), (0, 0));
        assert_eq!(scroll(pixels(-15.)), (1, 1));
        assert_eq!(scroll(lines(-2.)), (3, 3));
        window.dispatch_action(crate::ui::Previous);
        assert_eq!(state(), (2, 2));
        window.dispatch_action(crate::ui::Next);
        assert_eq!(state(), (2, 3));
        cx.update(|cx| {
            handle
                .update(cx, |view, _, cx| {
                    view.input.update(cx, |input, cx| input.set_text("App 1", cx));
                })
                .unwrap();
        });
        assert_eq!(
            handle.read_with(cx, |view, _| (view.offset(), view.selected)).unwrap(),
            (0, 0)
        );
    }

    #[gpui::test]
    fn preload_creates_an_unmapped_kept_launcher_window(cx: &mut gpui::TestAppContext) {
        let model = test_model(vec![app_entry("foot.desktop", "Foot")], cx);

        cx.update(|cx| preload(model.clone(), cx));

        let handle = kept_handle(&model, cx);
        assert!(model.read_with(cx, |m, _| m.popover::<Launcher>().is_none()));
        let mapped = cx.update(|cx| handle.update(cx, |_, w, _| w.is_layer_mapped()).unwrap());
        assert!(!mapped);
    }

    #[gpui::test]
    fn toggle_reuses_the_kept_window_resets_state_and_unmaps_on_close(cx: &mut gpui::TestAppContext) {
        let model = test_model(
            vec![app_entry("foot.desktop", "Foot"), app_entry("editor.desktop", "Editor")],
            cx,
        );
        cx.update(|cx| preload(model.clone(), cx));
        let first_handle = kept_handle(&model, cx);

        cx.update(|cx| toggle(model.clone(), cx));
        assert_eq!(model.read_with(cx, |m, _| m.popover::<Launcher>()), Some(first_handle));
        let mapped_after_open = cx.update(|cx| {
            first_handle
                .update(cx, |view, w, cx| {
                    view.input.update(cx, |input, cx| input.set_text("ed", cx));
                    view.selected = 1;
                    view.busy = true;
                    view.error = Some("launch failed".into());
                    view.menu = Some(("foot.desktop".into(), gpui::point(gpui::px(10.), gpui::px(10.))));
                    w.is_layer_mapped()
                })
                .unwrap()
        });
        assert!(mapped_after_open);

        cx.update(|cx| toggle(model.clone(), cx));
        assert!(model.read_with(cx, |m, _| m.popover::<Launcher>().is_none()));
        assert_eq!(kept_handle(&model, cx), first_handle);
        let (mapped_after_close, busy, error, menu_open) = cx.update(|cx| {
            first_handle
                .update(cx, |view, w, _| {
                    (w.is_layer_mapped(), view.busy, view.error.clone(), view.menu.is_some())
                })
                .unwrap()
        });
        assert!(!mapped_after_close);
        assert!(!busy);
        assert_eq!(error, None);
        assert!(!menu_open);

        model.update(cx, |m, _| {
            m.apps.push(app_entry("files.desktop", "Files"));
        });
        cx.update(|cx| toggle(model.clone(), cx));
        assert_eq!(kept_handle(&model, cx), first_handle);
        assert_eq!(model.read_with(cx, |m, _| m.popover::<Launcher>()), Some(first_handle));
        let (mapped_again, query, input_text, selected, app_count) = cx.update(|cx| {
            first_handle
                .update(cx, |view, w, cx| {
                    (
                        w.is_layer_mapped(),
                        view.query.clone(),
                        view.input.read(cx).text().to_string(),
                        view.selected,
                        view.apps.len(),
                    )
                })
                .unwrap()
        });
        assert!(mapped_again);
        assert_eq!(query, "");
        assert_eq!(input_text, "");
        assert_eq!(selected, 0);
        assert_eq!(app_count, 4);
    }

    #[gpui::test]
    fn toggle_recreates_the_kept_window_if_the_compositor_closed_it(cx: &mut gpui::TestAppContext) {
        let model = test_model(vec![app_entry("foot.desktop", "Foot")], cx);
        cx.update(|cx| preload(model.clone(), cx));
        let first_handle = kept_handle(&model, cx);

        cx.update(|cx| {
            first_handle.update(cx, |_, w, _| w.remove_window()).unwrap();
        });

        cx.update(|cx| toggle(model.clone(), cx));
        let second_handle = kept_handle(&model, cx);
        assert_ne!(second_handle, first_handle);
        assert_eq!(model.read_with(cx, |m, _| m.popover::<Launcher>()), Some(second_handle));
        let mapped = cx.update(|cx| second_handle.update(cx, |_, w, _| w.is_layer_mapped()).unwrap());
        assert!(mapped);
    }

    fn opened(cx: &mut gpui::TestAppContext) -> (Entity<Model>, WindowHandle<Launcher>, gpui::VisualTestContext) {
        cx.update(|cx| {
            crowbar_ui::bind_text_input_keys(cx);
            crate::ui::bind_keys(cx);
        });
        let apps = (0..12)
            .map(|i| app_entry(&format!("{i}.desktop"), &format!("App {i:02}")))
            .collect();
        let model = test_model(apps, cx);
        cx.update(|cx| toggle(model.clone(), cx));
        let handle = kept_handle(&model, cx);
        let win = gpui::VisualTestContext::from_window(*handle, cx);
        win.simulate_resize(gpui::size(gpui::px(800.), gpui::px(600.)));
        win.run_until_parked();
        (model, handle, win)
    }

    fn context_menu(win: &mut gpui::VisualTestContext) {
        let at = gpui::point(gpui::px(400.), gpui::px(130.));
        win.simulate_mouse_move(at, None, Default::default());
        win.simulate_mouse_down(at, gpui::MouseButton::Right, Default::default());
        win.simulate_mouse_up(at, gpui::MouseButton::Right, Default::default());
        win.run_until_parked();
    }

    #[gpui::test]
    fn enter_on_the_dock_menu_pins_without_launching(cx: &mut gpui::TestAppContext) {
        let (model, handle, mut win) = opened(cx);
        context_menu(&mut win);
        assert!(handle.read_with(cx, |v, _| v.menu.is_some()).unwrap());
        win.simulate_keystrokes("down enter");
        assert!(model.read_with(cx, |m, _| m.dock.is_pinned("0.desktop")));
        assert!(
            handle
                .read_with(cx, |v, _| v.menu.is_none() && !v.busy && v.selected == 0)
                .unwrap()
        );
        win.simulate_keystrokes("shift-f10");
        let tree = crowbar_ui::capture_window_tree(&mut win).unwrap();
        let report = crowbar_ui::audit_tree(Some(&tree)).unwrap();
        assert_eq!(
            tree.focus,
            report.find(gpui::Role::MenuItem, "Remove App 00 from Dock").unwrap().id
        );
        win.simulate_keystrokes("space");
        assert!(!model.read_with(cx, |m, _| m.dock.is_pinned("0.desktop")));
        win.simulate_input("App 02");
        assert_eq!(handle.read_with(cx, |v, _| v.query.clone()).unwrap(), "App 02");
    }

    #[gpui::test]
    fn a_menu_takes_input_and_an_outside_click_only_dismisses_it(cx: &mut gpui::TestAppContext) {
        let (model, handle, mut win) = opened(cx);
        context_menu(&mut win);
        win.simulate_keystrokes("a p p down tab");
        assert!(
            handle
                .read_with(cx, |v, _| v.query.is_empty() && v.selected == 0 && v.menu.is_some())
                .unwrap()
        );
        win.simulate_click(gpui::point(gpui::px(196.), gpui::px(180.)), Default::default());
        win.run_until_parked();
        assert!(
            handle
                .read_with(cx, |v, _| v.menu.is_none() && !v.busy && v.selected == 0)
                .unwrap()
        );
        assert!(model.read_with(cx, |m, _| m.popover::<Launcher>().is_some()));
        win.simulate_keystrokes("shift-f10 escape");
        assert!(model.read_with(cx, |m, _| m.popover::<Launcher>().is_some()));
        win.simulate_keystrokes("escape");
        assert!(model.read_with(cx, |m, _| m.active_popover.is_none()));
    }

    #[gpui::test]
    fn selection_follows_the_app_when_the_catalog_refreshes(cx: &mut gpui::TestAppContext) {
        let (model, handle, mut win) = opened(cx);
        win.simulate_keystrokes("down down");
        let mut apps = model.read_with(cx, |m, _| m.apps.clone());
        apps.insert(0, app_entry("new.desktop", "A new app"));
        handle.update(cx, |v, _, cx| v.set_apps(apps, cx)).unwrap();
        let selected = handle.read_with(cx, |v, _| v.results()[v.selected].id.clone()).unwrap();
        assert_eq!(selected, "2.desktop");
        win.simulate_keystrokes("shift-f10");
        handle
            .update(cx, |v, _, cx| {
                v.set_apps(vec![app_entry("alt.desktop", "Different")], cx)
            })
            .unwrap();
        win.run_until_parked();
        win.simulate_keystrokes("enter");
        assert!(!model.read_with(cx, |m, _| m.dock.is_pinned("2.desktop")
            || m.dock.is_pinned("alt.desktop")));
        assert!(!handle.read_with(cx, |v, _| v.busy).unwrap());
    }

    #[gpui::test]
    fn paging_and_resizing_keep_the_keyboard_choice_visible(cx: &mut gpui::TestAppContext) {
        let (_, handle, mut win) = opened(cx);
        win.simulate_keystrokes("pagedown");
        assert_eq!(handle.read_with(cx, |v, _| v.selected).unwrap(), 6);
        win.simulate_keystrokes("pagedown");
        assert_eq!(handle.read_with(cx, |v, _| v.selected).unwrap(), 12);
        win.simulate_resize(gpui::size(gpui::px(384.), gpui::px(244.)));
        win.run_until_parked();
        let tree = crowbar_ui::assert_window_tree(&mut win);
        let selected = tree.find(gpui::Role::ListBoxOption, "Screenshot").unwrap();
        assert_eq!(selected.selected, Some(true));
        assert!(!selected.hidden && selected.bounds.is_some());
        win.simulate_keystrokes("pageup");
        assert!(handle.read_with(cx, |v, _| v.selected < 12 && v.selected > 6).unwrap());
    }
}
