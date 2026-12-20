// SPDX-License-Identifier: MIT
mod source;
#[cfg(test)]
mod tests;
mod view;

use super::*;
use crate::app::{Document, Raster};
use crowbar_ui::quote::{self, QuoteDestination, QuoteOffer, QuoteRequest};
use source::{Input, Position};
pub(crate) use source::{Item, Launch};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Side,
    Swipe,
    Onion,
    Grid,
}

#[derive(Clone, Copy)]
enum Command {
    Mode(Mode),
    Select(usize),
    Pick,
    Reject,
    Close,
    Zoom(f32),
    Fit,
    Pan(f32, f32),
    Adjust(f32),
    Blink,
    Ask,
    Redline(bool),
    Pin,
    Theme,
}

#[derive(Clone, Copy)]
enum Drag {
    Pan(Point<Pixels>),
    Slider { left: f32, width: f32 },
}

pub(crate) struct Lightbox {
    items: Vec<Item>,
    destination: Option<QuoteDestination>,
    mode: Mode,
    selected: usize,
    peer: usize,
    winner: Option<usize>,
    zoom: f32,
    pan: Point<Pixels>,
    curtain: f32,
    opacity: f32,
    blink: Option<usize>,
    drag: Option<Drag>,
}

impl Lightbox {
    fn new(items: Vec<Item>, mode: Mode, destination: Option<QuoteDestination>) -> Self {
        Self {
            items,
            destination,
            mode,
            selected: 0,
            peer: 1,
            winner: None,
            zoom: 1.,
            pan: Point::default(),
            curtain: 0.5,
            opacity: 0.5,
            blink: None,
            drag: None,
        }
    }

    pub(crate) fn selected(&self) -> &Item {
        &self.items[self.selected]
    }

    fn label(&self, index: usize) -> String {
        let item = &self.items[index];
        let mark = if self.winner == Some(index) {
            "Picked · "
        } else if item.rejected {
            "Rejected · "
        } else {
            ""
        };
        format!("{} · {mark}{}", index + 1, item.label())
    }

    pub(crate) fn request(&self) -> Result<QuoteRequest, String> {
        let action = if self.winner == Some(self.selected) {
            "Picked"
        } else if self.selected().rejected {
            "Rejected"
        } else {
            "Review"
        };
        self.selected().request(
            self.destination.clone(),
            format!("{action} variant {} of {}", self.selected + 1, self.items.len()),
        )
    }

    pub(crate) fn ask(&self, cx: &mut Context<Viewer>) {
        let item = self.selected();
        let kind = if matches!(item.position, Some(Position::Frame(_))) {
            QuoteOffer::Frame
        } else {
            QuoteOffer::VisibleImage
        };
        let raster = item.raster.clone();
        let failed = |s: &mut Viewer, e| s.status = e;
        match self.request() {
            Ok(request) => quote::offer(
                request,
                kind,
                move || quote::png(&raster.pixels()?, "Compared image"),
                cx,
                failed,
            ),
            Err(e) => quote::open(Err(e), cx, failed),
        }
    }

    fn select(&mut self, index: usize) {
        self.selected = index % self.items.len();
        if self.selected != 0 {
            self.peer = self.selected;
        }
        self.blink = None;
    }

    fn set_fraction(&mut self, value: f32) {
        let value = value.clamp(0., 1.);
        match self.mode {
            Mode::Swipe => self.curtain = value,
            Mode::Onion => {
                self.opacity = value;
                self.blink = None;
            }
            _ => {}
        }
    }

    fn fraction(&self) -> f32 {
        if self.mode == Mode::Swipe {
            self.curtain
        } else {
            self.opacity
        }
    }

    fn motion(&mut self, at: Point<Pixels>) {
        match self.drag {
            Some(Drag::Slider { left, width }) => self.set_fraction((f32::from(at.x) - left) / width.max(1.)),
            Some(Drag::Pan(start)) => {
                self.pan += at - start;
                self.drag = Some(Drag::Pan(at));
            }
            None => {}
        }
    }

    fn image_winner(&self) -> bool {
        self.winner == Some(self.selected) && self.selected().position.is_none()
    }

    fn apply(&mut self, command: Command) {
        match command {
            Command::Mode(mode) => {
                self.mode = mode;
                self.blink = None;
                self.drag = None;
            }
            Command::Select(i) => self.select(i),
            Command::Pick => {
                self.items[self.selected].rejected = false;
                self.winner = (self.winner != Some(self.selected)).then_some(self.selected);
            }
            Command::Reject => {
                self.items[self.selected].rejected ^= true;
                if self.winner == Some(self.selected) {
                    self.winner = None;
                }
            }
            Command::Fit => {
                self.zoom = 1.;
                self.pan = Point::default();
            }
            Command::Zoom(factor) => {
                let next = (self.zoom * factor).clamp(1., 16.);
                self.pan *= next / self.zoom;
                self.zoom = next;
                if next <= 1. {
                    self.pan = Point::default();
                }
            }
            Command::Pan(x, y) => self.pan += gpui::point(px(x), px(y)),
            Command::Adjust(step) => self.set_fraction(self.fraction() + step),
            Command::Blink if self.mode == Mode::Onion => {
                let index = if self.blink.unwrap_or(self.selected) == 0 {
                    self.peer
                } else {
                    0
                };
                self.select(index);
                self.blink = Some(index);
            }
            _ => {}
        }
    }

    fn run(view: &mut Viewer, command: Command, w: &mut Window, cx: &mut Context<Viewer>) {
        if view.busy {
            return;
        }
        let Some(session) = view.lightbox.as_mut() else { return };
        view.status.clear();
        match command {
            Command::Close => {
                if let Some(session) = view.lightbox.take() {
                    for item in session.items {
                        if !view
                            .visible_raster()
                            .is_some_and(|r| Arc::ptr_eq(&r.image, &item.raster.image))
                            && !view
                                .previous
                                .as_ref()
                                .is_some_and(|r| Arc::ptr_eq(&r.image, &item.raster.image))
                        {
                            view.retired.push(item.raster.image);
                        }
                    }
                }
                view.focus.focus(w, cx);
            }
            Command::Ask => session.ask(cx),
            Command::Redline(lasso) => view.begin_markup(lasso, w, cx),
            Command::Pin | Command::Theme if session.image_winner() => {
                let item = session.selected().clone();
                let shown = view.wallpaper_source;
                view.busy = true;
                view.status = "Preparing picture…".into();
                let task = cx.background_executor().spawn(async move {
                    let pixels = item.raster.pixels()?;
                    if matches!(command, Command::Theme) {
                        let fingerprint = handoff::Fingerprint::read(&item.path);
                        if item.revision == Some("Previous")
                            || !image_document::load_image(&item.path).is_ok_and(|original| {
                                handoff::accepts_original(&item.path, &original)
                                    && (original.width, original.height) == pixels.dimensions()
                                    && original.rgba == *pixels.as_raw()
                            })
                        {
                            return Ok(None);
                        }
                        handoff::open_in_theme_studio(&item.path, fingerprint)?;
                        Ok(Some("Opened in Theme Studio."))
                    } else {
                        let image = LoadedImage {
                            width: pixels.width(),
                            height: pixels.height(),
                            rgba: pixels.into_raw(),
                            metadata: Vec::new(),
                            animation: None,
                            native_format: None,
                        };
                        wallpaper::change(shown.ok_or("Wallpaper settings unavailable.")?, Some((&image, 0, 0)))?;
                        Ok(Some("Picture pinned across themes."))
                    }
                });
                cx.spawn_in(w, async move |this, cx| {
                    let result = task.await;
                    let _ = this.update_in(cx, |view, w, cx| {
                        view.busy = false;
                        match result {
                            Ok(Some(message)) => view.status = message.into(),
                            Ok(None) => {
                                view.status = "Save this version to open it in Theme Studio.".into();
                                view.save_picture(true, w, cx);
                            }
                            Err(error) => view.status = error,
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
            _ => session.apply(command),
        }
        cx.notify();
    }
}

pub(crate) fn open(view: &mut Viewer, launch: Launch, cx: &mut Context<Viewer>) {
    if view.busy || view.lightbox.is_some() {
        return;
    }
    view.busy = true;
    view.status = "Preparing comparison…".into();
    let task = cx.background_executor().spawn(async move { launch.load() });
    cx.spawn(async move |this, cx| {
        let result = task.await;
        let _ = this.update(cx, |s, cx| {
            s.busy = false;
            match result {
                Ok(session) => {
                    s.held = None;
                    s.lightbox = Some(session);
                    s.status.clear();
                }
                Err(e) => s.status = e,
            }
            cx.notify();
        });
    })
    .detach();
    cx.notify();
}

pub(crate) fn hold(view: &mut Viewer, cx: &mut Context<Viewer>) {
    if !view.can_change_file() {
        return;
    }
    if let Some(held) = view.held.take() {
        view.retired.push(held.raster.image);
        view.status.clear();
        cx.notify();
        return;
    }
    let input = Input::current(view);
    view.busy = true;
    let task = cx.background_executor().spawn(async move { input?.load() });
    cx.spawn(async move |this, cx| {
        let result = task.await;
        let _ = this.update(cx, |s, cx| {
            s.busy = false;
            match result {
                Ok(item) => {
                    s.status = "Choose another view and press Compare.".into();
                    s.held = Some(item);
                }
                Err(e) => s.status = e,
            }
            cx.notify();
        });
    })
    .detach();
    cx.notify();
}

pub(crate) fn choose(view: &mut Viewer, w: &mut Window, cx: &mut Context<Viewer>) {
    if !view.can_change_file() {
        return;
    }
    let current = match view.document.as_ref().map(|_| Input::current(view)).transpose() {
        Ok(input) => input,
        Err(e) => {
            view.status = e;
            cx.notify();
            return;
        }
    };
    view.focus.focus(w, cx);
    if let Some(held) = &view.held
        && current.is_some()
    {
        let inputs = std::iter::once(Input::Ready(held.clone())).chain(current).collect();
        open(
            view,
            Launch {
                inputs,
                mode: Mode::Side,
                destination: None,
            },
            cx,
        );
        return;
    }
    let request = cx.prompt_for_paths(gpui::PathPromptOptions {
        files: true,
        directories: false,
        multiple: true,
        prompt: Some("Compare".into()),
    });
    view.busy = true;
    cx.notify();
    cx.spawn_in(w, async move |this, cx| {
        let result = request.await;
        let _ = this.update_in(cx, |s, w, cx| {
            s.busy = false;
            s.focus.focus(w, cx);
            match result {
                Ok(Ok(Some(paths))) if paths.len() <= source::LIMIT && paths.iter().all(|p| p.is_absolute()) => {
                    let inputs = current
                        .into_iter()
                        .chain(paths.into_iter().map(|p| Input::File(p, None)))
                        .collect::<Vec<_>>();
                    let mode = if inputs.len() > 2 { Mode::Grid } else { Mode::Side };
                    open(
                        s,
                        Launch {
                            inputs,
                            mode,
                            destination: None,
                        },
                        cx,
                    );
                }
                Ok(Ok(None)) => {}
                _ => s.status = "Choose up to 12 local files.".into(),
            }
            cx.notify();
        });
    })
    .detach();
}

pub(crate) fn previous(view: &mut Viewer, cx: &mut Context<Viewer>) {
    if !view.can_change_file() {
        return;
    }
    if let Some(raster) = &view.previous
        && let Ok(Input::Ready(mut current)) = Input::current(view)
    {
        let mut prior = current.clone();
        prior.raster = raster.clone();
        prior.revision = Some("Previous");
        current.revision = Some("Current");
        view.lightbox = Some(Lightbox::new(vec![prior, current], Mode::Swipe, None));
        view.status.clear();
        cx.notify();
    }
}
