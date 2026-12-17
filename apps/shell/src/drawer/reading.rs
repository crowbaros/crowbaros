// SPDX-License-Identifier: MIT
use crate::agent::{AgentState, ReadingPlace};
use gpui::{prelude::*, *};
use std::{cell::RefCell, rc::Rc};

type TurnBounds = Vec<(u64, Bounds<Pixels>)>;

#[derive(Default)]
pub(super) struct ScrollState {
    pub(super) list: super::thread_list::Navigation,
    pub(super) active: Reading,
    pub(super) beside: Reading,
    pub(super) changes: ScrollHandle,
    pub(super) change_turn: Option<u64>,
    pub(super) composer_focused: bool,
}

#[derive(Default, Clone)]
pub(super) struct Reading {
    pub(super) handle: ScrollHandle,
    thread: Option<String>,
    first: u64,
    size: Size<Pixels>,
    turns: Rc<RefCell<TurnBounds>>,
}

impl Reading {
    pub(super) fn width(&self) -> Pixels {
        self.size.width
    }

    pub(super) fn track(&self, turn: u64, row: Div) -> Div {
        let turns = self.turns.clone();
        row.relative().child(
            canvas(
                move |bounds, _, _| turns.borrow_mut().push((turn, bounds)),
                |_, (), _, _| {},
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        )
    }

    pub(super) fn near_bottom(&self) -> bool {
        self.handle.max_offset().y + self.handle.offset().y <= px(2.)
    }

    pub(super) fn position(&self, composer: bool) -> Option<(String, ReadingPlace)> {
        let top = self.handle.bounds().top();
        let turns = self.turns.borrow();
        let &(turn, bounds) = turns.iter().find(|(_, b)| b.bottom() > top).or_else(|| turns.last())?;
        Some((
            self.thread.clone()?,
            ReadingPlace {
                offset: f32::from(self.handle.offset().y).round() as i32,
                turn,
                distance: f32::from(bounds.top() - top).round() as i32,
                height: f32::from(bounds.size.height).round() as i32,
                at_bottom: self.near_bottom(),
                composer,
            },
        ))
    }

    fn restore(&self, place: ReadingPlace) {
        let max = self.handle.max_offset().y;
        let turns = self.turns.borrow();
        let y = if place.at_bottom {
            -max
        } else if let Some((_, bounds)) = turns.iter().find(|(n, _)| *n == place.turn) {
            let mut distance = px(place.distance as f32);
            if place.distance < 0 && place.height > 0 {
                distance = bounds.size.height * (place.distance as f32 / place.height as f32);
            }
            self.handle.offset().y + self.handle.bounds().top() + distance - bounds.top()
        } else {
            px(place.offset as f32)
        }
        .clamp(-max, px(0.));
        self.handle.set_offset(point(px(0.), y));
    }

    pub(super) fn prepare(
        &mut self,
        state: Option<&AgentState>,
        width: f32,
        saved: Option<ReadingPlace>,
        bottom: bool,
        window: &mut Window,
    ) {
        let size = size(px(width), window.viewport_size().height);
        let thread = state.filter(|s| !s.turns().is_empty()).and_then(AgentState::thread);
        let first = state.and_then(|s| s.turns().first()).map_or(0, |t| t.turn);
        let changed = self.thread.as_deref() != thread;
        let restore = if changed {
            *self = Self {
                thread: thread.map(str::to_owned),
                ..Self::default()
            };
            thread.and(saved)
        } else if first < self.first && saved.is_some_and(|p| p.turn < self.first) {
            saved
        } else if size != self.size || first != self.first {
            self.position(false).map(|(_, p)| p)
        } else {
            None
        };
        self.first = first;
        self.size = size;
        self.turns.borrow_mut().clear();
        if let Some(place) = restore {
            let reading = self.clone();
            window.on_next_frame(move |window, _| {
                reading.restore(place);
                window.refresh();
            });
        } else if bottom || (changed && thread.is_some()) {
            self.handle.scroll_to_bottom();
        }
    }
}

pub(super) fn scroll_by_key(scroll: &ScrollHandle, key: &str, line: Pixels) -> bool {
    let offset = scroll.offset().y;
    let max = scroll.max_offset().y;
    let page = (scroll.bounds().size.height - line).max(line);
    let next = match key {
        "home" => px(0.),
        "end" => -max,
        "up" => offset + line,
        "down" => offset - line,
        "pageup" => offset + page,
        "pagedown" => offset - page,
        _ => return false,
    };
    scroll.set_offset(point(px(0.), next.clamp(-max, px(0.))));
    true
}
