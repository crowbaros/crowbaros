// SPDX-License-Identifier: MIT
use super::*;
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

/// How long an act runs before its row names it.
pub(super) const NAME_AFTER: Duration = Duration::from_millis(300);

const ROW_GAP: f32 = 4.;
const ROW_INSET: f32 = 3.;
const TOP_INSET: f32 = 6.;

/// The rows under a working turn's status, as this window has shown them.
pub(super) struct LiveRows {
    name_at: HashMap<String, Instant>,
    most: usize,
}

impl LiveRows {
    pub(super) fn of(
        thread: &str,
        turn: &agent::Turn,
        window: &mut Window,
        cx: &mut Context<AgentSurface>,
    ) -> Entity<Self> {
        let now = cx.background_executor().now();
        let mut first = false;
        let rows = window.use_keyed_state(format!("live-rows:{thread}:{}", turn.turn), cx, |_, _| {
            first = true;
            Self {
                name_at: HashMap::new(),
                most: 0,
            }
        });
        let wait = if first { Duration::ZERO } else { NAME_AFTER };
        let arrived = rows.update(cx, |rows, _| rows.follow(turn, now + wait));
        if arrived && !first {
            cx.spawn(async move |surface, cx| {
                cx.background_executor().timer(NAME_AFTER).await;
                let _ = surface.update(cx, |surface, cx| {
                    surface.stay_at_end();
                    cx.notify();
                });
            })
            .detach();
        }
        rows
    }

    fn follow(&mut self, turn: &agent::Turn, name_at: Instant) -> bool {
        let mut known = std::mem::take(&mut self.name_at);
        let mut arrived = false;
        let mut preparing_at = None;
        for act in &turn.acts {
            let preparing = turn.preparing_command(act);
            let earlier = preparing_at.take().filter(|_| preparing);
            if !act.unfinished() {
                continue;
            }
            let at = known.remove(&act.id).or(earlier).unwrap_or_else(|| {
                arrived = true;
                name_at
            });
            preparing_at = preparing.then_some(at);
            self.name_at.insert(act.id.clone(), at);
        }
        arrived
    }

    pub(super) fn holds(&self, turn: &agent::Turn, act: &agent::Act, now: Instant) -> bool {
        self.name_at.get(&act.id).is_some_and(|at| *at > now)
            && !turn.has_waiting_ask()
            && turn.approval_label(act).is_none()
    }

    /// The rows to keep room for: the most shown since the last reply began.
    pub(super) fn room(&mut self, shown: usize, replying: bool) -> usize {
        self.most = if replying { shown } else { self.most.max(shown) };
        self.most
    }
}

/// Holds the live rows, with room for `room` closed ones. The rule above
/// them shows only while there is a row under it.
pub(super) fn live_rows(room: usize, shown: usize, p: Palette) -> Div {
    let rows = room as f32;
    let row = p.interface.line(18.) + px(ROW_INSET * 2.);
    div()
        .w_full()
        .min_h(row * rows + px(ROW_GAP * (rows - 1.).max(0.) + TOP_INSET + 1.))
        .pt(px(TOP_INSET))
        .border_t_1()
        .border_color(if shown == 0 {
            transparent_black()
        } else {
            rgb(style::mix(p.canvas, p.line, 0.22)).into()
        })
        .flex()
        .flex_col()
        .gap(px(ROW_GAP))
}
