// SPDX-License-Identifier: MIT
//! Choosing a display, a window or a region of a captured display.
//!
//! A view that captures hosts a [`Picker`]. It brings a [`Setup`] with its modes, switches and
//! words, draws the picker with [`Picker::view`] and hears what the person chose as an [`Event`].
mod aim;
mod input;
mod view;

#[cfg(test)]
mod tests;

use std::sync::Arc;

use gpui::{Context, Entity, Keystroke, SharedString, Window};

use crate::{
    capture::{FrozenOutput, LastRegion, PixelRect, Selection},
    capture_ui::{FreshPress, Repeat, Shortcut, Shortcuts},
    compositor::Target,
    model::Model,
};
use aim::Aim;
pub(crate) use aim::Mode;
pub(crate) use view::{Around, Aside, taller_tools};

/// What one use of the picker offers.
pub(crate) struct Setup {
    /// The accessible name of the controls.
    pub(crate) name: &'static str,
    /// What the choice of a mode is called.
    pub(crate) mode_name: &'static str,
    /// The mode the picker opens in.
    pub(crate) opens_in: Mode,
    pub(crate) modes: &'static [Mode],
    pub(crate) switches: &'static [Switch],
    /// Whether turning one switch on turns the others off.
    pub(crate) one_switch: bool,
    /// The caller's words for what to do next, where the picker's own do not serve.
    pub(crate) prompt: fn(&Picker, small: bool, large_text: bool) -> Option<&'static str>,
    pub(crate) confirm: fn(&Picker) -> Confirm,
    pub(crate) shortcuts: fn(narrow: bool) -> &'static [Shortcut],
}

/// A choice the caller adds beside the mode.
pub(crate) struct Switch {
    pub(crate) id: &'static str,
    pub(crate) name: &'static str,
    pub(crate) label: &'static str,
    /// The label on a small display.
    pub(crate) short: &'static str,
    pub(crate) hint: &'static str,
    pub(crate) keys: &'static str,
    pub(crate) pressed: fn(&Keystroke) -> bool,
    pub(crate) look: Look,
    pub(crate) starts_on: bool,
    /// Whether choosing it takes the selection when one is already made.
    pub(crate) takes: bool,
    /// What there is to choose of it, where the host offers more than one.
    pub(crate) choice: Option<&'static Choice>,
}

/// A menu beside a switch, for what it turns on.
pub(crate) struct Choice {
    pub(crate) name: &'static str,
    pub(crate) hint: &'static str,
    pub(crate) keys: &'static str,
    pub(crate) pressed: fn(&Keystroke) -> bool,
}

/// What a switch offers on this machine.
#[derive(Default)]
struct Offer {
    names: Vec<SharedString>,
    chosen: usize,
}

#[derive(Clone, Copy)]
pub(crate) enum Look {
    /// A checkbox of this width, and of this one on a small display.
    Check {
        width: f32,
        small: f32,
    },
    Button,
}

/// The button that takes the selection.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Confirm {
    pub(crate) id: &'static str,
    /// The accessible name.
    pub(crate) name: &'static str,
    pub(crate) label: &'static str,
    pub(crate) description: &'static str,
}

/// What the person did that the host answers.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Event {
    /// They aimed or set a corner, so what the host last said is stale.
    Began,
    /// They took this part of [`Picker::target`].
    Took(Selection),
    /// They asked for the color under the pointer.
    Sampled(u32),
    Cancelled,
}

/// A view that shows a picker.
pub(crate) trait Host: Sized + 'static {
    fn model(&self) -> &Entity<Model>;
    fn picker(&mut self) -> Option<&mut Picker>;
    /// Whether the picker takes input, so not while the host works or covers it.
    fn ready(&self) -> bool;
    fn picked(&mut self, event: Event, w: &mut Window, cx: &mut Context<Self>);
}

enum Sheet {
    Shortcuts(Shortcuts),
    Modes(Mode),
    /// The choice of the switch at one index, and the one of its names that is highlighted.
    Choice(usize, usize),
}

pub(crate) struct Picker {
    setup: &'static Setup,
    aim: Aim,
    frozen: Arc<FrozenOutput>,
    on: Vec<bool>,
    /// What each switch offers, or nothing for one that is not there to be turned on.
    offers: Vec<Option<Offer>>,
    sheet: Option<Sheet>,
    repeat: Repeat,
    fresh: FreshPress,
}

impl Picker {
    pub(crate) fn new(setup: &'static Setup, target: Target, frozen: Arc<FrozenOutput>, w: &Window) -> Self {
        let pointer = target
            .pointer
            .unwrap_or_else(|| input::coords(&target, w.mouse_position(), w));
        Self::at(setup, target, frozen, pointer)
    }

    fn at(setup: &'static Setup, target: Target, frozen: Arc<FrozenOutput>, pointer: (f64, f64)) -> Self {
        Self {
            setup,
            aim: Aim::new(target, setup.opens_in, pointer),
            frozen,
            on: setup.switches.iter().map(|switch| switch.starts_on).collect(),
            offers: setup.switches.iter().map(|_| Some(Offer::default())).collect(),
            sheet: None,
            repeat: Repeat::default(),
            fresh: FreshPress::default(),
        }
    }

    pub(crate) fn target(&self) -> &Target {
        &self.aim.target
    }

    pub(crate) fn frozen(&self) -> &Arc<FrozenOutput> {
        &self.frozen
    }

    pub(crate) fn mode(&self) -> Mode {
        self.aim.mode
    }

    pub(crate) fn is_on(&self, id: &str) -> bool {
        self.setup
            .switches
            .iter()
            .zip(&self.on)
            .any(|(switch, on)| switch.id == id && *on)
    }

    /// Says what a switch turns on: one of these names, or nothing at all, which hides it.
    pub(crate) fn offer(&mut self, id: &str, names: Vec<SharedString>, chosen: usize) {
        for ((switch, on), offer) in self.setup.switches.iter().zip(&mut self.on).zip(&mut self.offers) {
            if switch.id == id {
                *on &= !names.is_empty();
                *offer = (!names.is_empty()).then(|| Offer {
                    chosen: chosen.min(names.len() - 1),
                    names: names.clone(),
                });
            }
        }
    }

    /// Which of its names a switch that is on turns on.
    pub(crate) fn chosen(&self, id: &str) -> Option<usize> {
        let mut switches = self.setup.switches.iter().zip(&self.on).zip(&self.offers);
        let ((_, on), offer) = switches.find(|((switch, _), _)| switch.id == id)?;
        offer.as_ref().filter(|_| *on).map(|offer| offer.chosen)
    }

    /// The switches there are, by their index.
    fn offered(&self) -> impl Iterator<Item = (usize, &'static Switch, &Offer)> {
        let switches = self.setup.switches.iter().zip(&self.offers).enumerate();
        switches.filter_map(|(index, (switch, offer))| Some((index, switch, offer.as_ref()?)))
    }

    /// The first switch there is that `is` takes, by its index.
    fn offered_where(&self, is: impl Fn(&Switch, &Offer) -> bool) -> Option<usize> {
        let mut offered = self.offered();
        offered.find_map(|(index, switch, offer)| is(switch, offer).then_some(index))
    }

    /// The menu beside a switch, where there is more than one thing to choose.
    fn choice(switch: &Switch, offer: &Offer) -> Option<&'static Choice> {
        switch.choice.filter(|_| offer.names.len() > 1)
    }

    fn choose(&mut self, index: usize, chosen: usize) {
        if let Some(Some(offer)) = self.offers.get_mut(index) {
            offer.chosen = chosen;
            self.turn(index, true);
        }
        self.close_sheet();
    }

    pub(crate) fn dragging(&self) -> bool {
        self.aim.dragging()
    }

    pub(crate) fn tools_at_top(&self) -> bool {
        self.aim.tools_at_top
    }

    /// The native pixels the selection covers now.
    pub(crate) fn pixels(&self) -> Option<PixelRect> {
        self.aim.selection().and_then(|s| self.frozen.pixel_rect(s))
    }

    /// Whether the picker's own sheet is open, which holds back the host's controls beside it.
    pub(crate) fn has_sheet(&self) -> bool {
        self.sheet.is_some()
    }

    /// Whether the next press must start afresh, for a host that puts another view in its place.
    pub(crate) fn wants_fresh_press(&self) -> bool {
        self.fresh.is_required()
    }

    pub(crate) fn toggle_shortcuts(&mut self) {
        if !self.dragging() {
            self.set_sheet(if matches!(self.sheet, Some(Sheet::Shortcuts(_))) {
                None
            } else {
                Some(Sheet::Shortcuts(Shortcuts::default()))
            });
        }
    }

    /// Closes the picker's own sheet and forgets the held key. A host calls it whenever it covers
    /// the picker or takes the cover off.
    pub(crate) fn close_sheet(&mut self) {
        self.set_sheet(None);
    }

    /// Shows the loupe while Alt is held. A host that covers the picker passes on each change of
    /// Alt, which the picker cannot see from under the cover.
    pub(crate) fn hold_loupe(&mut self, held: bool) {
        self.aim.loupe.hold(held);
    }

    fn set_sheet(&mut self, sheet: Option<Sheet>) {
        self.repeat.reset();
        self.sheet = sheet;
        if self.sheet.is_some() {
            self.fresh.require();
        }
    }

    fn take(&self, selection: Selection) -> Option<Event> {
        self.frozen.pixel_rect(selection).map(|_| Event::Took(selection))
    }

    fn turn(&mut self, index: usize, on: bool) {
        if self.setup.one_switch {
            self.on.fill(false);
        }
        self.on[index] = on;
    }

    fn last_region(&self, selection: Selection) -> Option<LastRegion> {
        matches!(selection, Selection::Region { .. }).then(|| LastRegion {
            output: self.aim.target.output.clone(),
            size: (self.aim.target.width, self.aim.target.height),
            selection,
        })
    }
}
