// SPDX-License-Identifier: MIT
use crate::agent::{
    Subagent, Turn,
    types::{Act, TurnState},
};
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

pub(super) const NAME_AFTER: Duration = Duration::from_millis(300);

type Owner = (u64, Option<String>);

fn owner(turn: &Turn, subagent: Option<&str>) -> Owner {
    (turn.turn, subagent.map(str::to_owned))
}

#[derive(Default)]
pub(super) struct LiveRows {
    turns: HashMap<Owner, TurnRows>,
}

#[derive(Default)]
struct TurnRows {
    acts: HashMap<String, LiveAct>,
    shown: usize,
    most: usize,
    answer: usize,
}

struct LiveAct {
    held_until: Option<Instant>,
    preparing: bool,
    asking: bool,
}

impl LiveRows {
    pub(super) fn follow(&mut self, turns: &[Turn], open_subagent: Option<&str>, now: Instant) -> bool {
        let working = turns
            .iter()
            .filter(|turn| turn.state == TurnState::Working)
            .map(|turn| (turn, None, turn.acts.as_slice()));
        let subagent = turns.iter().flat_map(|turn| {
            turn.subagents
                .iter()
                .filter(|sub| open_subagent == Some(sub.id.as_str()) && sub.state.is_working())
                .map(move |sub| (turn, Some(sub.id.as_str()), sub.acts.as_slice()))
        });
        let mut earlier = std::mem::take(&mut self.turns);
        let mut held = false;
        for (turn, subagent, acts) in working.chain(subagent) {
            let owner = owner(turn, subagent);
            let known = earlier.remove(&owner);
            let until = known.is_some().then(|| now + NAME_AFTER);
            let mut rows = known.unwrap_or_default();
            held |= rows.follow(turn, subagent, acts, until);
            self.turns.insert(owner, rows);
        }
        held
    }

    pub(super) fn reveal(&mut self, now: Instant) -> bool {
        let mut revealed = false;
        for act in self.turns.values_mut().flat_map(|turn| turn.acts.values_mut()) {
            if act.held_until.is_some_and(|until| until <= now) {
                act.held_until = None;
                revealed = true;
            }
        }
        revealed
    }

    pub(super) fn holds(&self, turn: &Turn, subagent: Option<&str>, act: &Act) -> bool {
        self.turns
            .get(&owner(turn, subagent))
            .and_then(|rows| rows.acts.get(&act.id))
            .is_some_and(|act| act.held_until.is_some())
            && turn.approval_label(act, subagent).is_none()
    }

    pub(super) fn room(&mut self, turn: &Turn, subagent: Option<&Subagent>, shown: usize, replying: bool) -> usize {
        let rows = self
            .turns
            .entry(owner(turn, subagent.map(|sub| sub.id.as_str())))
            .or_default();
        let answer = subagent.map_or_else(|| turn.answer_bytes(), Subagent::answered_len);
        if replying && answer > rows.answer {
            rows.most = shown;
        }
        rows.most = rows.most.max(shown);
        if shown > rows.shown {
            rows.answer = answer;
        }
        rows.shown = shown;
        rows.most
    }

    pub(super) fn clear(&mut self) {
        self.turns.clear();
    }
}

impl TurnRows {
    fn follow(&mut self, turn: &Turn, subagent: Option<&str>, acts: &[Act], until: Option<Instant>) -> bool {
        let mut live = 0;
        let mut held = false;
        let mut earlier = None;
        for act in acts {
            let run = earlier.take();
            if !act.unfinished() {
                continue;
            }
            live += 1;
            let preparing = turn.preparing_command(act, subagent);
            let asking = turn.approval_label(act, subagent).is_some();
            let known = self.acts.get_mut(&act.id);
            let held_until = known
                .as_ref()
                .filter(|known| (preparing || !known.preparing) && (asking || !known.asking))
                .map(|known| known.held_until)
                .or(run.filter(|_| preparing))
                .unwrap_or_else(|| {
                    held |= until.is_some();
                    until
                });
            earlier = preparing.then_some(held_until);
            let next = LiveAct {
                held_until,
                preparing,
                asking,
            };
            match known {
                Some(known) => *known = next,
                None => {
                    self.acts.insert(act.id.clone(), next);
                }
            }
        }
        if self.acts.len() > live {
            self.acts
                .retain(|id, _| acts.iter().any(|act| act.unfinished() && act.id == *id));
        }
        held
    }
}
