// SPDX-License-Identifier: MIT
//! The launcher's keyboard-first companions: volatile history and characters.

mod view;

use crowbar_ui::{TextInput, TextInputStyle};
use gpui::{layer_shell::Anchor, layer_shell::*, *};

use crate::{
    compositor::Kind,
    model::{ActivePopover, Model, Popover, clear_active_popover_if, close_active_popover},
    picker_history::{History, Operation},
    symbols,
    ui::layer,
};

const MAX_ROWS: usize = 6;
const ROW_HEIGHT: f32 = 40.;
const ROW_GAP: f32 = 2.;

#[derive(Clone, Copy)]
enum Row {
    Copy(usize),
    Character(&'static symbols::Symbol),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Selection {
    Empty,
    Chosen(usize),
    Lost,
}

impl Selection {
    fn index(self) -> Option<usize> {
        match self {
            Self::Chosen(index) => Some(index),
            Self::Empty | Self::Lost => None,
        }
    }
}

pub(crate) struct Picker {
    model: Entity<Model>,
    kind: Kind,
    input: Entity<TextInput>,
    action_focus: FocusHandle,
    query: String,
    rows: Vec<Row>,
    selected: Selection,
    first: usize,
    layout: view::Layout,
    wheel_delta: f32,
    revision: u64,
    history: History,
    _subscription: Subscription,
}

impl Popover for Picker {
    fn close(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.model.read(cx).popover::<Self>().is_some() {
            log::info!("SHELL picker open=false");
        }
        self.rows.clear();
        self.selected = Selection::Empty;
        self.history.items.clear();
        clear_active_popover_if(&self.model, ActivePopover::is::<Self>, cx);
        w.remove_window();
    }
}

impl Picker {
    fn filter(&mut self) {
        self.rows = match self.kind {
            Kind::History => {
                let query = self.query.to_lowercase();
                self.history
                    .items
                    .iter()
                    .enumerate()
                    .filter(|(_, s)| query.is_empty() || s.to_lowercase().contains(&query))
                    .map(|(i, _)| Row::Copy(i))
                    .collect()
            }
            Kind::Characters => symbols::search(&self.query).into_iter().map(Row::Character).collect(),
        };
        self.selected = if self.rows.is_empty() {
            Selection::Empty
        } else {
            Selection::Chosen(0)
        };
        self.first = 0;
        self.wheel_delta = 0.;
        self.revision += 1;
    }

    fn text(&self, row: Row) -> &str {
        match row {
            Row::Copy(i) => &self.history.items[i],
            Row::Character(symbol) => symbol.glyph,
        }
    }

    fn reveal(&mut self) {
        let Some(index) = self.selected.index() else {
            self.first = self.first.min(self.rows.len().saturating_sub(self.layout.rows));
            return;
        };
        self.first = self
            .first
            .clamp(index.saturating_sub(self.layout.rows - 1), index)
            .min(self.rows.len().saturating_sub(self.layout.rows));
    }

    fn step(&mut self, delta: i32, w: &mut Window, cx: &mut Context<Self>) {
        let count = self.rows.len();
        if self.input.read(cx).is_composing() || !self.history.can_copy() || count == 0 {
            return;
        }
        w.focus(&self.input.focus_handle(cx), cx);
        self.wheel_delta = 0.;
        self.selected = Selection::Chosen(match self.selected.index() {
            Some(i) => (i as i32 + delta).rem_euclid(count as i32) as usize,
            None if delta < 0 => (self.first + self.layout.rows).min(count) - 1,
            None => self.first,
        });
        self.reveal();
        cx.notify();
    }

    fn page(&mut self, forward: bool, w: &mut Window, cx: &mut Context<Self>) {
        if self.rows.is_empty() || !self.history.can_copy() || self.input.read(cx).is_composing() {
            return;
        }
        let shift = |i: usize| {
            if forward {
                (i + self.layout.rows).min(self.rows.len() - 1)
            } else {
                i.saturating_sub(self.layout.rows)
            }
        };
        self.selected = Selection::Chosen(shift(self.selected.index().unwrap_or(self.first)));
        self.first = shift(self.first);
        self.reveal();
        self.wheel_delta = 0.;
        w.focus(&self.input.focus_handle(cx), cx);
        cx.notify();
    }

    fn scroll(&mut self, event: &ScrollEvent, w: &mut Window, cx: &mut Context<Self>) {
        if event.modifiers.modified() || !self.history.can_copy() || self.input.read(cx).is_composing() {
            self.wheel_delta = 0.;
            return;
        }
        let stride = px(self.layout.row + ROW_GAP);
        let delta = -event.delta.pixel_delta(stride).y / stride;
        let last = self.rows.len().saturating_sub(self.layout.rows);
        let position = (self.first as f32 + self.wheel_delta + delta).clamp(0., last as f32);
        let first = position.round() as usize;
        self.wheel_delta = position - first as f32;
        if first != self.first {
            if let Selection::Chosen(index) = self.selected {
                self.selected = Selection::Chosen(first + (index - self.first));
            }
            self.first = first;
            w.focus(&self.input.focus_handle(cx), cx);
            cx.notify();
        }
    }

    fn copy(&mut self, index: usize, w: &mut Window, cx: &mut Context<Self>) {
        if self.input.read(cx).is_composing() || !self.history.can_copy() || self.model.read(cx).snapshot.locked {
            return;
        }
        if let Some(&row) = self.rows.get(index) {
            cx.write_to_clipboard(ClipboardItem::new_string(self.text(row).to_owned()));
            self.close(w, cx);
        }
    }

    fn action(&self) -> Option<Operation> {
        if self.history.failed.is_some() {
            Some(Operation::Read)
        } else if !self.history.items.is_empty() {
            Some(Operation::Clear)
        } else {
            None
        }
    }

    fn activate(&mut self, op: Operation, w: &mut Window, cx: &mut Context<Self>) {
        if self.action() == Some(op) && self.history.pending.is_none() && !self.input.read(cx).is_composing() {
            self.load(op == Operation::Clear, w, cx);
        }
    }

    fn key(&mut self, event: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        if self.input.read(cx).is_composing() {
            if matches!(key.key.as_str(), "enter" | "tab") {
                cx.stop_propagation();
            }
            return;
        }
        let mods = key.modifiers;
        if mods.alt || mods.platform || mods.function || mods.control || (mods.shift && key.key != "tab") {
            return;
        }
        let action_focused = self.action_focus.is_focused(w);
        match key.key.as_str() {
            "tab" if !event.is_held => {
                if self.action().is_some() && self.history.pending.is_none() && !action_focused {
                    w.focus(&self.action_focus, cx);
                } else {
                    w.focus(&self.input.focus_handle(cx), cx);
                }
                cx.notify();
            }
            "pagedown" => self.page(true, w, cx),
            "pageup" => self.page(false, w, cx),
            "enter" | "space" if action_focused && !event.is_held => {
                if let Some(op) = self.action() {
                    self.activate(op, w, cx);
                }
            }
            "enter" if !event.is_held => {
                if let Some(index) = self.selected.index() {
                    self.copy(index, w, cx);
                }
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    fn finish(&mut self, result: Result<Vec<String>, ()>, w: &mut Window, cx: &mut Context<Self>) {
        let preserve = self.history.pending == Some(Operation::Read) && self.selected != Selection::Empty;
        let prior = self.selected.index().map(|i| self.text(self.rows[i]).to_owned());
        let slot = self.selected.index().filter(|_| self.first > 0).map(|i| i - self.first);
        let reload = self.history.finish(result);
        log::info!(
            "SHELL picker history loaded={} error={}",
            self.history.items.len(),
            self.history.failed.is_some()
        );
        if self.history.failed.is_none() {
            self.filter();
            if preserve {
                self.selected = prior
                    .and_then(|text| self.rows.iter().position(|&row| self.text(row) == text))
                    .map_or(Selection::Lost, Selection::Chosen);
                if let (Some(slot), Selection::Chosen(i)) = (slot, self.selected) {
                    self.first = i.saturating_sub(slot);
                }
                self.reveal();
            }
        }
        if self.action_focus.is_focused(w) && self.action() != Some(Operation::Clear) {
            w.focus(&self.input.focus_handle(cx), cx);
        }
        if reload {
            self.load(false, w, cx);
        }
        cx.notify();
    }

    pub(crate) fn load(&mut self, clear: bool, w: &mut Window, cx: &mut Context<Self>) {
        if self.kind != Kind::History || self.model.read(cx).snapshot.locked {
            return;
        }
        let operation = if clear { Operation::Clear } else { Operation::Read };
        let retry = self.history.failed.is_some();
        if !self.history.begin(operation) {
            return;
        }
        if (clear || retry) && self.action_focus.is_focused(w) {
            w.focus(&self.input.focus_handle(cx), cx);
        }
        self.revision += 1;
        let compositor = self.model.read(cx).compositor.clone();
        let task = cx
            .background_executor()
            .spawn(async move { compositor.clipboard_history(clear) });
        cx.spawn_in(w, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, w, cx| this.finish(result.map_err(|_| ()), w, cx));
        })
        .detach();
        cx.notify();
    }
}

pub(crate) fn toggle(model: Entity<Model>, kind: Kind, cx: &mut App) {
    if model.read(cx).snapshot.locked {
        return;
    }
    if let Some(w) = model.read(cx).popover::<Picker>() {
        let same = w.read(cx).is_ok_and(|view| view.kind == kind);
        close_active_popover(&model, cx);
        if same {
            return;
        }
    } else {
        close_active_popover(&model, cx);
    }
    let view_model = model.clone();
    let opened = cx.open_window(
        layer(
            "picker",
            Layer::Overlay,
            Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT,
            0.,
            0.,
            Some(-1.),
            KeyboardInteractivity::Exclusive,
        ),
        move |w, cx| {
            let text = view_model.read(cx).palette().text_size();
            let layout = view::Layout::fit(w.viewport_size(), kind, text);
            let input = cx.new(|cx| {
                TextInput::new(layout.placeholder(kind), 256, cx)
                    .with_aria_label(if kind == Kind::History {
                        "Search copied text"
                    } else {
                        "Search names or keywords"
                    })
                    .with_style(TextInputStyle::Bare)
                    .with_text_size(15.)
                    .with_line_height(22.)
                    .with_inner_height(30.)
                    .with_inner_padding(4.)
                    .with_tab_stop(false)
                    .with_submit_cancel_keys(false)
            });
            w.focus(&input.focus_handle(cx), cx);
            cx.new(|cx| {
                let subscription = cx.observe(&input, |this: &mut Picker, input, cx| {
                    let query = input.read(cx).text().to_string();
                    if this.query != query {
                        this.query = query;
                        this.filter();
                        cx.notify();
                    }
                });
                let mut picker = Picker {
                    model: view_model,
                    kind,
                    input,
                    action_focus: cx.focus_handle(),
                    query: String::new(),
                    selected: Selection::Empty,
                    rows: Vec::new(),
                    first: 0,
                    wheel_delta: 0.,
                    revision: 0,
                    layout,
                    history: Default::default(),
                    _subscription: subscription,
                };
                picker.filter();
                picker.load(false, w, cx);
                picker
            })
        },
    );
    match opened {
        Ok(w) => {
            model.update(cx, |m, _| {
                m.active_popover = Some(ActivePopover::new(w));
            });
            log::info!("SHELL picker open=true kind={kind:?}");
        }
        Err(error) => log::error!("Opening picker: {error}"),
    }
}

#[cfg(test)]
mod tests;
