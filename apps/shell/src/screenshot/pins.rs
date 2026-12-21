// SPDX-License-Identifier: MIT
mod layout;
mod view;

use std::sync::Arc;

use anyhow::{Context as _, Result, ensure};
use gpui::{
    layer_shell::{Anchor, KeyboardInteractivity, Layer},
    prelude::*,
    *,
};

use super::{Frame, Saved, Source, open_with_pin, overlay, quote};
use crate::{
    model::Model,
    quote_intake::PreparedQuote,
    ui::{CAPTURE_PINS_LAYER, layer, layer_display_size},
};
use layout::Placement;

const MAX_CARDS: usize = 255;

#[derive(Clone, Copy)]
pub(super) struct Reference {
    layer: WindowHandle<Pins>,
    id: usize,
}

impl Reference {
    pub(super) fn replace(self, saved: &Saved, image: Arc<RenderImage>, cx: &mut App) -> Result<()> {
        self.layer.update(cx, |pins, w, cx| {
            let card = pins
                .cards
                .iter_mut()
                .find(|card| card.id == self.id)
                .context("Pin closed")?;
            pins.model
                .update(cx, |m, _| m.screenshots.replace_version(&card.saved.image, saved));
            card.saved = saved.clone();
            let _ = w.drop_image(std::mem::replace(&mut card.image, image));
            card.message = None;
            cx.notify();
            Ok(())
        })?
    }
}

struct Card {
    id: usize,
    saved: Saved,
    image: Arc<RenderImage>,
    placement: Placement,
    work: Option<Task<()>>,
    message: Option<&'static str>,
}

fn natural(saved: &Saved) -> Size<Pixels> {
    let crop = saved.document.picture.crop;
    size(px(crop.width as f32), px(crop.height as f32)) / saved.document.scale
}

impl Card {
    fn bounds(&self) -> Bounds<Pixels> {
        self.placement.bounds(natural(&self.saved))
    }
}

struct Drag {
    id: usize,
    offset: Point<Pixels>,
}

pub(super) struct Pins {
    model: Entity<Model>,
    display: Option<DisplayId>,
    cards: Vec<Card>,
    next_id: usize,
    hover: Option<usize>,
    focused: Option<usize>,
    focus: FocusHandle,
    drag: Option<Drag>,
    input: Vec<Bounds<Pixels>>,
}

fn layers(cx: &App) -> impl Iterator<Item = WindowHandle<Pins>> {
    cx.windows().into_iter().filter_map(|handle| handle.downcast::<Pins>())
}

pub(super) fn show(
    model: &Entity<Model>,
    saved: &Saved,
    image: Arc<RenderImage>,
    source: &Window,
    cx: &mut App,
) -> Result<()> {
    ensure!(!model.read(cx).snapshot.locked, "Desktop locked");
    let display = source.display(cx).map(|display| display.id());
    let existing = layers(cx).find(|window| {
        window
            .read(cx)
            .is_ok_and(|pins| pins.display == display && pins.model == *model)
    });
    if let Some(window) = existing {
        return window.update(cx, |pins, w, cx| {
            ensure!(pins.cards.len() < MAX_CARDS, "Too many pinned screenshots");
            pins.add(saved, image, w.viewport_size());
            cx.notify();
            Ok(())
        })?;
    }
    let mut options = layer(
        CAPTURE_PINS_LAYER,
        Layer::Overlay,
        Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT,
        0.,
        0.,
        Some(-1.),
        KeyboardInteractivity::OnDemand,
    );
    options.focus = false;
    options.display_id = display;
    let extent = layer_display_size(source, cx).unwrap_or_else(|| source.viewport_size());
    cx.open_window(options, |w, cx| {
        w.set_input_region(Some(&[]));
        cx.new(|cx| {
            let mut pins = Pins {
                model: model.clone(),
                display,
                cards: Vec::new(),
                next_id: 1,
                hover: None,
                focused: None,
                focus: cx.focus_handle(),
                drag: None,
                input: Vec::new(),
            };
            pins.add(saved, image, extent);
            pins
        })
    })?;
    Ok(())
}

pub(crate) fn lock_pins(locked: bool, cx: &mut App) {
    for layer in layers(cx).collect::<Vec<_>>() {
        let _ = layer.update(cx, |pins, w, cx| {
            pins.focused = None;
            pins.drag = None;
            pins.hover = None;
            pins.input.clear();
            for card in &mut pins.cards {
                card.work = None;
                card.message = None;
            }
            w.set_layer_mapped(!locked);
            cx.notify();
        });
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Action {
    Edit,
    Copy,
    Save,
    Ask,
    Close,
}

enum Outcome {
    Edit,
    Saved(String),
    Ask(Box<PreparedQuote>),
}

impl Pins {
    fn add(&mut self, saved: &Saved, image: Arc<RenderImage>, display: Size<Pixels>) {
        let occupied: Vec<_> = self.cards.iter().map(Card::bounds).collect();
        let placement = Placement::new(natural(saved), display, &occupied);
        self.cards.push(Card {
            id: self.next_id,
            saved: saved.clone(),
            image,
            placement,
            work: None,
            message: None,
        });
        self.next_id += 1;
    }

    fn index(&self, id: usize) -> Option<usize> {
        self.cards.iter().position(|card| card.id == id)
    }

    fn toolbar(&self, display: Size<Pixels>) -> Option<(&Card, Bounds<Pixels>)> {
        if self.drag.is_some() {
            return None;
        }
        let card = self.cards.get(self.index(self.hover?)?)?;
        Some((card, layout::controls(card.bounds(), display)))
    }

    fn update_input(&mut self, w: &Window) {
        let display = w.viewport_size();
        let screen = Bounds::new(Point::default(), display);
        let input: Vec<_> = self
            .cards
            .iter()
            .map(|card| card.bounds().intersect(&screen))
            .chain(self.toolbar(display).map(|(_, bar)| bar))
            .collect();
        if self.input != input {
            w.set_input_region(Some(&input));
            self.input = input;
        }
    }

    fn remove(&mut self, id: usize, w: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.index(id) else { return };
        let _ = w.drop_image(self.cards.remove(index).image);
        if self.cards.is_empty() {
            w.remove_window();
            return;
        }
        self.hover = None;
        self.focused = None;
        self.drag = None;
        w.blur(cx);
        w.set_input_region(Some(&[]));
        self.input.clear();
        self.update_input(w);
        cx.notify();
    }

    fn perform(&mut self, id: usize, action: Action, w: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.index(id) else { return };
        if self.model.read(cx).snapshot.locked || !w.is_layer_mapped() {
            return;
        }
        w.focus(&self.focus, cx);
        self.focused = Some(id);
        let card = &mut self.cards[index];
        if action != Action::Close && card.work.is_some() {
            return;
        }
        let model = self.model.read(cx);
        let work = match action {
            Action::Copy => {
                card.saved.copy(cx);
                self.model.update(cx, |m, _| m.screenshots.update_output(&card.saved));
                card.message = Some(if card.saved.copied == Some(true) {
                    "Copied"
                } else {
                    "Copy failed"
                });
                cx.notify();
                return;
            }
            Action::Save => {
                if card.saved.name.is_some() {
                    return;
                }
                let image = card.saved.image.clone();
                let launcher = model.launcher_client.clone();
                cx.background_executor()
                    .spawn(async move { launcher.save_screenshot(&image.bytes).map(Outcome::Saved) })
            }
            Action::Edit => {
                let compositor = model.compositor.clone();
                cx.background_executor().spawn(async move {
                    compositor.adapter()?.prepare_screenshot()?;
                    anyhow::Ok(Outcome::Edit)
                })
            }
            Action::Ask => {
                let document = card.saved.document.clone();
                let origin = card.saved.origin;
                cx.background_executor().spawn(async move {
                    quote::prepare(document, origin)
                        .map(|quote| Outcome::Ask(Box::new(quote)))
                        .context("Could not prepare Quote")
                })
            }
            Action::Close => return self.remove(id, w, cx),
        };
        card.message = Some(if action == Action::Save {
            "Saving…"
        } else {
            "Opening…"
        });
        card.work = Some(cx.spawn_in(w, async move |pins, cx| {
            let result = work.await;
            let _ = pins.update_in(cx, |pins, w, cx| pins.complete(id, action, result, w, cx));
        }));
        cx.notify();
    }

    fn complete(&mut self, id: usize, action: Action, result: Result<Outcome>, w: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.index(id) else { return };
        let card = &mut self.cards[index];
        let model = self.model.read(cx);
        if card.work.take().is_none() || model.snapshot.locked || !w.is_layer_mapped() {
            return;
        }
        let available =
            overlay(model).is_none() && model.pending_screenshot.is_none() && model.active_popover.is_none();
        card.message = match result {
            Ok(Outcome::Edit) => {
                let frame = Frame {
                    source: Source::Preview(Box::new(card.saved.clone())),
                    preview: card.image.clone(),
                };
                if available
                    && let Some(layer) = w.window_handle().downcast::<Pins>()
                    && open_with_pin(&self.model, frame, Some(Reference { layer, id }), cx).is_ok()
                {
                    None
                } else {
                    Some("Editor unavailable")
                }
            }
            Ok(Outcome::Ask(quote)) => {
                if available && crate::global_quote::show_prepared(&self.model, &quote, None, cx).is_ok() {
                    None
                } else {
                    Some("Quote unavailable")
                }
            }
            Ok(Outcome::Saved(name)) => {
                card.saved.name = Some(name);
                self.model.update(cx, |m, _| m.screenshots.update_output(&card.saved));
                Some("Saved")
            }
            Err(err) => {
                log::warn!("Screenshot pin: {err}");
                Some(match action {
                    Action::Edit => "Editor unavailable",
                    Action::Ask => "Quote unavailable",
                    _ => "Save failed",
                })
            }
        };
        cx.notify();
    }
}
