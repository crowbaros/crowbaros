// SPDX-License-Identifier: MIT
mod layout;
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
    Zoom(f32, Point<Pixels>),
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

    pub(crate) fn visible_images(&self) -> Vec<gpui::ImageId> {
        if self.mode == Mode::Grid {
            self.items.iter().map(|item| item.raster.image.id).collect()
        } else {
            vec![self.items[0].raster.image.id, self.items[self.peer].raster.image.id]
        }
    }

    pub(crate) fn selected(&self) -> &Item {
        &self.items[self.selected]
    }

    pub(crate) fn contains_image(&self, image: &Arc<RenderImage>) -> bool {
        self.items.iter().any(|item| Arc::ptr_eq(&item.raster.image, image))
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

    pub(crate) fn offer_kind(&self) -> QuoteOffer {
        if matches!(self.selected().position, Some(Position::Frame(_))) {
            QuoteOffer::Frame
        } else {
            QuoteOffer::VisibleImage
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

    fn motion(&mut self, at: Point<Pixels>, viewport: Size<Pixels>) {
        match self.drag {
            Some(Drag::Slider { left, width }) => self.set_fraction((f32::from(at.x) - left) / width.max(1.)),
            Some(Drag::Pan(start)) => {
                self.pan += at - start;
                self.clamp_pan(viewport);
                self.drag = Some(Drag::Pan(at));
            }
            None => {}
        }
    }

    fn image_winner(&self) -> bool {
        self.winner == Some(self.selected) && self.selected().position.is_none()
    }

    fn apply(&mut self, command: Command, viewport: Size<Pixels>) {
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
            Command::Fit => self.zoom = 1.,
            Command::Zoom(factor, anchor) => {
                let next = (self.zoom * factor).clamp(1., 16.);
                self.pan = anchor + (self.pan - anchor) * (next / self.zoom);
                self.zoom = next;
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
        self.clamp_pan(viewport);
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
                        view.retire_image(item.raster.image);
                    }
                }
                view.focus.focus(w, cx);
            }
            Command::Ask => view.quote_visible(cx),
            Command::Redline(lasso) => view.begin_markup(lasso, w, cx),
            Command::Pin | Command::Theme if session.image_winner() => {
                let item = session.selected().clone();
                let shown = view.wallpaper_source;
                view.busy = true;
                view.status = "Preparing picture…".into();
                let task = cx.background_executor().spawn(async move {
                    let pixels = item.raster.pixels()?;
                    if matches!(command, Command::Theme) {
                        let fingerprint = fingerprint::Fingerprint::read(&item.path);
                        if fingerprint.is_none()
                            || item.revision == Some("Previous")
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
                            original: None,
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
            Command::Pin | Command::Theme => view.status = "Pick an image first.".into(),
            Command::Pick | Command::Reject => {
                session.apply(command, w.viewport_size());
                let action = if matches!(command, Command::Pick) {
                    if session.winner == Some(session.selected) {
                        "Picked"
                    } else {
                        "Unpicked"
                    }
                } else if session.selected().rejected {
                    "Rejected"
                } else {
                    "Restored"
                };
                view.status = format!("{action} variant {} of {}.", session.selected + 1, session.items.len());
            }
            _ => {
                session.apply(command, w.viewport_size());
                if matches!(command, Command::Mode(_)) {
                    view.focus.focus(w, cx);
                }
            }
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
                    s.lightbox = Some(session);
                    if let Some(held) = s.held.take() {
                        s.retire_image(held.raster.image);
                    }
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
        view.retire_image(held.raster.image);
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
    let current = match view.document.is_some().then(|| Input::current(view)).transpose() {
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
    let current = current.or_else(|| view.held.clone().map(Input::Ready));
    let limit = source::LIMIT - usize::from(current.is_some());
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
                Ok(Ok(Some(paths))) if paths.len() <= limit && paths.iter().all(|p| p.is_absolute()) => {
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
                _ => s.status = format!("Choose up to {limit} local files."),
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
    if let Some(mut prior) = view.previous.clone()
        && let Ok(Input::Ready(mut current)) = Input::current(view)
    {
        prior.revision = Some("Previous");
        current.revision = Some("Current");
        view.lightbox = Some(Lightbox::new(vec![prior, current], Mode::Swipe, None));
        view.status.clear();
        cx.notify();
    }
}
