// SPDX-License-Identifier: MIT
use crate::agent::{
    Turn,
    types::{Act, TurnState},
};
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

pub(super) const NAME_AFTER: Duration = Duration::from_millis(300);

#[derive(Default)]
pub(super) struct LiveRows {
    turns: HashMap<u64, TurnRows>,
}

#[derive(Default)]
struct TurnRows {
    acts: HashMap<String, LiveAct>,
    most: usize,
}

struct LiveAct {
    held_until: Option<Instant>,
    preparing: bool,
}

impl LiveRows {
    pub(super) fn follow(&mut self, turns: &[Turn], now: Instant) -> bool {
        let working = |turn: &&Turn| turn.state == TurnState::Working;
        self.turns
            .retain(|number, _| turns.iter().filter(working).any(|turn| turn.turn == *number));
        let mut held = false;
        for turn in turns.iter().filter(working) {
            let until = self.turns.contains_key(&turn.turn).then(|| now + NAME_AFTER);
            held |= self.turns.entry(turn.turn).or_default().follow(turn, until);
        }
        held
    }

    pub(super) fn reveal(&mut self, now: Instant) {
        for act in self.turns.values_mut().flat_map(|turn| turn.acts.values_mut()) {
            act.held_until = act.held_until.filter(|until| *until > now);
        }
    }

    pub(super) fn holds(&self, turn: &Turn, act: &Act) -> bool {
        self.turns
            .get(&turn.turn)
            .and_then(|rows| rows.acts.get(&act.id))
            .is_some_and(|act| act.held_until.is_some())
            && turn.approval_label(act).is_none()
    }

    pub(super) fn room(&mut self, turn: u64, shown: usize, replying: bool) -> usize {
        let most = &mut self.turns.entry(turn).or_default().most;
        *most = if replying { shown } else { shown.max(*most) };
        *most
    }

    pub(super) fn clear(&mut self) {
        self.turns.clear();
    }
}

impl TurnRows {
    fn follow(&mut self, turn: &Turn, until: Option<Instant>) -> bool {
        let mut live = 0;
        let mut held = false;
        let mut earlier = None;
        for act in &turn.acts {
            let run = earlier.take();
            if !act.unfinished() {
                continue;
            }
            live += 1;
            let preparing = turn.preparing_command(act);
            let known = self.acts.get_mut(&act.id);
            let held_until = known
                .as_ref()
                .filter(|known| preparing || !known.preparing)
                .map(|known| known.held_until)
                .or(run.filter(|_| preparing))
                .unwrap_or_else(|| {
                    held |= until.is_some();
                    until
                });
            earlier = preparing.then_some(held_until);
            let next = LiveAct { held_until, preparing };
            match known {
                Some(known) => *known = next,
                None => {
                    self.acts.insert(act.id.clone(), next);
                }
            }
        }
        if self.acts.len() > live {
            self.acts
                .retain(|id, _| turn.acts.iter().any(|act| act.unfinished() && act.id == *id));
        }
        held
    }
}
