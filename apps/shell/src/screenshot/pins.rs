// SPDX-License-Identifier: MIT
mod layout;
mod view;

use std::{sync::Arc, time::Duration};

use anyhow::{Context as _, Result, ensure};
use gpui::{
    layer_shell::{Anchor, KeyboardInteractivity, Layer},
    prelude::*,
    *,
};

use super::{Document, Frame, OutputStatus, Saved, Source, open_with_pin, overlay, quote};
use crate::{
    model::Model,
    quote_intake::PreparedQuote,
    theme::Palette,
    ui::{CAPTURE_PINS_LAYER, display_palette, layer, layer_display_size},
};
use crowbar_theme::typography::TextSize;
use layout::Placement;

const MAX_CARDS: usize = 255;

#[derive(Clone)]
pub(super) struct Reference {
    layer: WindowHandle<Pins>,
    id: usize,
    pub(super) version: Arc<Image>,
}

impl Reference {
    pub(super) fn keep_history(&self, document: &Document, cx: &mut App) -> bool {
        self.layer
            .update(cx, |pins, _, cx| {
                let Some(card) = pins.cards.iter_mut().find(|card| card.id == self.id) else {
                    return false;
                };
                if !Arc::ptr_eq(&card.saved.image, &self.version) || card.saved.document.picture != document.picture {
                    return false;
                }
                card.saved.document.clone_from(document);
                card.saved.remember_export(&pins.model, Some(self), cx);
                true
            })
            .unwrap_or(false)
    }

    pub(super) fn replace(&self, saved: &Saved, image: Arc<RenderImage>, cx: &mut App) -> bool {
        self.layer
            .update(cx, |pins, w, cx| {
                let Some(card) = pins.cards.iter_mut().find(|card| card.id == self.id) else {
                    return false;
                };
                if !Arc::ptr_eq(&saved.image, &card.saved.image) {
                    card.work = None;
                    let _ = w.drop_image(std::mem::replace(&mut card.image, image));
                    card.feedback(None, cx);
                }
                card.saved = saved.clone();
                cx.notify();
                true
            })
            .unwrap_or(false)
    }
}

struct Card {
    id: usize,
    saved: Saved,
    image: Arc<RenderImage>,
    placement: Placement,
    work: Option<Task<()>>,
    message: Option<&'static str>,
    expiry: Option<Task<()>>,
}

fn natural(saved: &Saved) -> Size<Pixels> {
    let crop = saved.document.picture.crop;
    size(px(crop.width as f32), px(crop.height as f32)) / saved.document.scale
}

fn available(model: &Model) -> bool {
    overlay(model).is_none() && model.pending_screenshot.is_none() && model.active_popover.is_none()
}

impl Card {
    fn open_editor(&self, model: &Entity<Model>, w: &Window, cx: &mut App) -> Result<()> {
        let layer = w.window_handle().downcast::<Pins>().context("Pin layer unavailable")?;
        let pin = Reference {
            layer,
            id: self.id,
            version: self.saved.image.clone(),
        };
        let frame = Frame {
            source: Source::Preview(Box::new(self.saved.clone())),
            preview: self.image.clone(),
        };
        open_with_pin(model, frame, Some(pin), cx)
    }

    fn bounds(&self) -> Bounds<Pixels> {
        self.placement.bounds(natural(&self.saved))
    }

    fn feedback(&mut self, message: Option<&'static str>, cx: &mut Context<Pins>) {
        self.message = message;
        let id = self.id;
        self.expiry = message.map(|_| {
            cx.spawn(async move |pins, cx| {
                cx.background_executor().timer(Duration::from_secs(3)).await;
                let _ = pins.update(cx, |pins, cx| {
                    if let Some(index) = pins.index(id) {
                        pins.cards[index].message = None;
                        cx.notify();
                    }
                });
            })
        });
    }
}

struct Drag {
    id: usize,
    offset: Point<Pixels>,
}

pub(super) struct Pins {
    model: Entity<Model>,
    _output: Subscription,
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
            let mut extent = w.viewport_size();
            if extent.width <= px(1.) || extent.height <= px(1.) {
                extent = layer_display_size(source, cx).unwrap_or_else(|| source.viewport_size());
            }
            pins.add(saved, image, extent, cx);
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
            let output = cx.subscribe(model, |pins: &mut Pins, _, status: &OutputStatus, cx| {
                for card in &mut pins.cards {
                    if status.apply(&mut card.saved) {
                        cx.notify();
                    }
                }
            });
            let mut pins = Pins {
                model: model.clone(),
                _output: output,
                display,
                cards: Vec::new(),
                next_id: 1,
                hover: None,
                focused: None,
                focus: cx.focus_handle(),
                drag: None,
                input: Vec::new(),
            };
            pins.add(saved, image, extent, cx);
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
                card.feedback(None, cx);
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
    Saved,
    Ask(Box<PreparedQuote>),
}

impl Pins {
    fn add(&mut self, saved: &Saved, image: Arc<RenderImage>, display: Size<Pixels>, cx: &App) {
        let occupied: Vec<_> = self.cards.iter().map(Card::bounds).collect();
        let bar = crate::ui::bar_strip(self.model.read(cx).palette(), display.width.into());
        let placement = Placement::new(natural(saved), display, bar, &occupied);
        self.cards.push(Card {
            id: self.next_id,
            saved: saved.clone(),
            image,
            placement,
            work: None,
            message: None,
            expiry: None,
        });
        self.next_id += 1;
    }

    fn index(&self, id: usize) -> Option<usize> {
        self.cards.iter().position(|card| card.id == id)
    }

    fn palette(&self, w: &Window, cx: &App) -> Palette {
        display_palette(self.model.read(cx).palette(), w.viewport_size().width.into())
    }

    fn toolbar(&self, display: Size<Pixels>, text: TextSize) -> Option<(&Card, Bounds<Pixels>)> {
        if self.drag.is_some() {
            return None;
        }
        let card = self.cards.get(self.index(self.hover?)?)?;
        Some((card, layout::controls(card.bounds(), display, text)))
    }

    fn update_input(&mut self, w: &Window, text: TextSize) {
        let display = w.viewport_size();
        let screen = Bounds::new(Point::default(), display);
        let input: Vec<_> = self
            .cards
            .iter()
            .map(|card| card.bounds().intersect(&screen))
            .chain(self.toolbar(display, text).map(|(_, bar)| bar))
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
        cx.notify();
    }

    fn focus_card(&mut self, id: usize, w: &mut Window, cx: &mut Context<Self>) {
        w.focus(&self.focus, cx);
        if self.focused != Some(id) {
            self.focused = Some(id);
            cx.notify();
        }
    }

    fn perform(&mut self, id: usize, action: Action, w: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.index(id) else { return };
        if self.model.read(cx).snapshot.locked || !w.is_layer_mapped() {
            return;
        }
        self.focus_card(id, w, cx);
        let card = &mut self.cards[index];
        if action != Action::Close && card.work.is_some() {
            return;
        }
        let model = self.model.read(cx);
        let work = match action {
            Action::Copy => {
                card.saved.copy(cx);
                card.saved.report_output(&self.model, cx);
                let message = if card.saved.copied == Some(true) {
                    "Copied"
                } else {
                    "Copy failed"
                };
                card.feedback(Some(message), cx);
                cx.notify();
                return;
            }
            Action::Save => {
                if card.saved.name.is_some() {
                    card.feedback(Some("Saved"), cx);
                    cx.notify();
                    return;
                }
                card.saved.save(&self.model, |_| Outcome::Saved, cx)
            }
            Action::Edit => {
                if !available(model) {
                    card.feedback(Some("Editor unavailable"), cx);
                    cx.notify();
                    return;
                }
                let compositor = model.compositor.clone();
                cx.background_executor().spawn(async move {
                    compositor.adapter()?.prepare_screenshot()?;
                    anyhow::Ok(Outcome::Edit)
                })
            }
            Action::Ask => {
                if !available(model) {
                    card.feedback(Some("Quote unavailable"), cx);
                    cx.notify();
                    return;
                }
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
        card.expiry = None;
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
        let available = available(model);
        let message = match result {
            Ok(Outcome::Edit) => {
                if available && card.open_editor(&self.model, w, cx).is_ok() {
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
            Ok(Outcome::Saved) => Some("Saved"),
            Err(err) => {
                log::warn!("Screenshot pin: {err}");
                Some(match action {
                    Action::Edit => "Editor unavailable",
                    Action::Ask => "Quote unavailable",
                    _ => "Save failed",
                })
            }
        };
        self.cards[index].feedback(message, cx);
        cx.notify();
    }
}
