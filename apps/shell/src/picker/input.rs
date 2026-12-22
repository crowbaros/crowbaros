// SPDX-License-Identifier: MIT
use crowbar_theme::typography::TextSize;
use gpui::*;

use super::{Event, Host, Mode, Picker, Sheet};
use crate::{
    capture::{LastRegion, Selection},
    capture_ui::{asks_for_help, navigate, position, window_size},
    compositor::Target,
    ui::display_palette,
};

/// What a key press came to.
pub(super) enum Reply {
    /// The key is not the picker's.
    Ignored,
    Handled,
    Tell(Event),
}

impl From<Option<Event>> for Reply {
    fn from(event: Option<Event>) -> Self {
        event.map_or(Self::Handled, Self::Tell)
    }
}

pub(super) fn coords(target: &Target, at: Point<Pixels>, w: &Window) -> (f64, f64) {
    target.lasso_view(window_size(w)).logical(position(at))
}

/// Runs one act of a picker that takes input, then tells its host what came of it.
pub(super) fn act<H: Host>(
    host: &mut H,
    w: &mut Window,
    cx: &mut Context<H>,
    run: impl FnOnce(&mut Picker, &Window) -> Option<Event>,
) {
    if host.ready()
        && let Some(picker) = host.picker()
        && picker.sheet.is_none()
    {
        let event = run(picker, w);
        cx.notify();
        tell(host, event, w, cx);
    }
}

fn tell<H: Host>(host: &mut H, event: Option<Event>, w: &mut Window, cx: &mut Context<H>) {
    let Some(event) = event else { return };
    if let Event::Took(selection) = event
        && let Some(last) = host.picker().and_then(|picker| picker.last_region(selection))
    {
        host.model().update(cx, |m, _| {
            if !m.snapshot.locked {
                m.last_region = Some(last);
            }
        });
    }
    host.picked(event, w, cx);
}

pub(super) fn key<H: Host>(host: &mut H, event: &KeyDownEvent, w: &mut Window, cx: &mut Context<H>) {
    if !host.ready() {
        return;
    }
    let model = host.model().read(cx);
    let text = display_palette(model.palette(), w.viewport_size().width.into()).text_size();
    let last = model.last_region.clone();
    let Some(picker) = host.picker() else { return };
    let event = match picker.key(event, last.as_ref(), text) {
        Reply::Ignored => return,
        Reply::Handled => None,
        Reply::Tell(event) => Some(event),
    };
    cx.stop_propagation();
    cx.notify();
    tell(host, event, w, cx);
}

impl Picker {
    pub(super) fn choose_mode(&mut self, mode: Mode) {
        if matches!(self.sheet, Some(Sheet::Modes(_))) {
            self.aim.set_mode(mode);
            self.set_sheet(None);
        }
    }

    pub(super) fn show_modes(&mut self) {
        if !self.dragging() {
            self.set_sheet(Some(Sheet::Modes(self.aim.mode)));
        }
    }

    pub(super) fn press(&mut self, at: Point<Pixels>, w: &Window) -> Option<Event> {
        self.aim.press(coords(&self.aim.target, at, w));
        Some(Event::Began)
    }

    pub(super) fn press_guide(&mut self, at: Point<Pixels>, w: &Window) -> Option<Event> {
        self.aim.press_guide(coords(&self.aim.target, at, w));
        self.dragging().then_some(Event::Began)
    }

    pub(super) fn release(&mut self, at: Point<Pixels>, w: &Window) -> Option<Event> {
        let selection = self.aim.release(coords(&self.aim.target, at, w))?;
        self.take(selection)
    }

    pub(super) fn enter(&mut self) -> Option<Event> {
        self.aim
            .enter(&self.frozen)
            .and_then(|selection| self.take(selection))
            .or(Some(Event::Began))
    }

    pub(super) fn cycle_aspect(&mut self, reverse: bool) {
        self.aim.cycle_aspect(reverse, &self.frozen);
    }

    pub(super) fn switch(&mut self, index: usize) -> Option<Event> {
        if self.setup.switches[index].takes {
            if self.dragging() {
                return None;
            }
            if self.aim.mode != Mode::Smart
                && let Some(selection) = self.aim.selection()
            {
                self.turn(index, true);
                return self.take(selection);
            }
        }
        self.turn(index, !self.on[index]);
        None
    }

    fn sheet_key(&mut self, event: &KeyDownEvent, text: TextSize) {
        let mods = event.keystroke.modifiers;
        if mods.control || mods.alt || mods.function || mods.platform {
            return;
        }
        let key = event.keystroke.key.as_str();
        match &mut self.sheet {
            Some(Sheet::Shortcuts(shortcuts)) => {
                shortcuts.key(key, text);
            }
            Some(Sheet::Modes(mode)) => {
                let chosen = *mode;
                if crowbar_ui::is_activate_key(event) {
                    self.choose_mode(chosen);
                } else if let Some(next) = navigate(&mode_rows(self.setup.modes), Some(chosen), key, mods.shift) {
                    *mode = next;
                }
            }
            Some(Sheet::Choice(index, highlighted)) => {
                let (index, chosen) = (*index, *highlighted);
                let names = self.offers.get(index).and_then(Option::as_ref);
                let rows: Vec<Vec<usize>> = (0..names.map_or(0, |offer| offer.names.len()))
                    .map(|at| vec![at])
                    .collect();
                if crowbar_ui::is_activate_key(event) {
                    self.choose(index, chosen);
                } else if let Some(next) = navigate(&rows, Some(chosen), key, mods.shift) {
                    *highlighted = next;
                }
            }
            None => {}
        }
    }

    pub(super) fn show_choice(&mut self, index: usize) {
        if let Some(Some(offer)) = self.offers.get(index)
            && !self.dragging()
        {
            let chosen = offer.chosen;
            self.set_sheet(Some(Sheet::Choice(index, chosen)));
        }
    }

    pub(super) fn key(&mut self, event: &KeyDownEvent, last: Option<&LastRegion>, text: TextSize) -> Reply {
        if !self.repeat.allows(event) {
            return if self.has_sheet() {
                Reply::Handled
            } else {
                Reply::Ignored
            };
        }
        let stroke = &event.keystroke;
        let mods = stroke.modifiers;
        let key = stroke.key.as_str();
        let plain = !mods.modified() && !event.is_held;
        if key == "escape" && plain {
            if self.sheet.is_some() {
                self.close_sheet();
            } else if !self.aim.cancel_drag() {
                return Reply::Tell(Event::Cancelled);
            }
            return Reply::Handled;
        }
        if asks_for_help(event) {
            self.toggle_shortcuts();
            return Reply::Handled;
        }
        if self.sheet.is_some() {
            self.sheet_key(event, text);
            return Reply::Handled;
        }
        if !event.is_held
            && let Some(index) = self.offered_where(|switch, _| (switch.pressed)(stroke))
        {
            return self.switch(index).into();
        }
        let menu = self
            .offered_where(|switch, offer| Self::choice(switch, offer).is_some_and(|choice| (choice.pressed)(stroke)));
        if let Some(index) = menu.filter(|_| !event.is_held) {
            self.show_choice(index);
            return Reply::Handled;
        }
        if key == "enter" && plain {
            return self.enter().into();
        }
        if mods.control && !mods.shift && key == "a" && !event.is_held && self.setup.modes.contains(&Mode::Display) {
            return self.take(Selection::Display).into();
        }
        if mods.control || mods.platform || mods.function {
            return Reply::Ignored;
        }
        let step = if mods.shift { 10 } else { 1 };
        let modes = self.setup.modes;
        let (aim, frozen) = (&mut self.aim, &self.frozen);
        match key {
            "left" | "up" if aim.mode == Mode::Window => aim.step_window(true),
            "right" | "down" if aim.mode == Mode::Window => aim.step_window(false),
            "left" => aim.nudge((-step, 0), frozen),
            "right" => aim.nudge((step, 0), frozen),
            "up" => aim.nudge((0, -step), frozen),
            "down" => aim.nudge((0, step), frozen),
            _ if event.is_held => return Reply::Ignored,
            "space" => aim.space(true, frozen),
            "z" => aim.loupe.toggle(),
            "c" => return frozen.rgb(frozen.pixel_at(aim.crosshair())).map(Event::Sampled).into(),
            _ if mods.alt => return Reply::Ignored,
            "m" => self.show_modes(),
            "tab" => self.cycle_aspect(mods.shift),
            "r" if modes.contains(&Mode::Region) => aim.restore(last),
            "d" if modes.contains(&Mode::Display) => aim.set_mode(Mode::Display),
            "w" if modes.contains(&Mode::Window) => aim.set_mode(Mode::Window),
            _ => return Reply::Ignored,
        }
        Reply::Handled
    }
}

pub(super) fn mode_rows(modes: &[Mode]) -> Vec<Vec<Mode>> {
    modes.chunks(2).map(<[Mode]>::to_vec).collect()
}
