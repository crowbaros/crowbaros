// SPDX-License-Identifier: MIT
use std::collections::{HashMap, HashSet};

#[derive(Debug)]
pub(super) struct Unfolded {
    pub(super) expanded_acts: HashSet<String>,
    pub(super) whole_acts: HashSet<String>,
    pub(super) expanded_context: HashSet<u64>,
    pub(super) opened_turns: HashSet<u64>,
    pub(super) expanded_subagents: HashSet<String>,
    pub(super) folded_subagent_groups: HashSet<u64>,
    pub(super) review_groups: HashMap<String, bool>,
    pub(super) waits_folded: bool,
    /// The thread's header shows its menu of further actions.
    pub(super) header_menu: bool,
}

impl Unfolded {
    pub(super) fn new() -> Self {
        Self {
            expanded_acts: HashSet::new(),
            whole_acts: HashSet::new(),
            expanded_context: HashSet::new(),
            opened_turns: HashSet::new(),
            expanded_subagents: HashSet::new(),
            folded_subagent_groups: HashSet::new(),
            review_groups: HashMap::new(),
            waits_folded: false,
            header_menu: false,
        }
    }

    pub(super) fn fold_all(&mut self) {
        self.expanded_acts.clear();
        self.whole_acts.clear();
        self.expanded_context.clear();
        self.opened_turns.clear();
        self.expanded_subagents.clear();
        self.folded_subagent_groups.clear();
        self.waits_folded = false;
        self.header_menu = false;
    }

    pub(super) fn toggle_act(&mut self, id: String) {
        if !self.expanded_acts.remove(&id) {
            self.expanded_acts.insert(id);
        }
    }

    pub(super) fn toggle_whole_act(&mut self, id: String) {
        if !self.whole_acts.remove(&id) {
            self.whole_acts.insert(id);
        }
    }

    pub(super) fn toggle_context(&mut self, turn: u64) {
        if !self.expanded_context.remove(&turn) {
            self.expanded_context.insert(turn);
        }
    }

    pub(super) fn toggle_acts(&mut self, turn: u64) {
        if !self.opened_turns.remove(&turn) {
            self.opened_turns.insert(turn);
        }
    }

    pub(super) fn toggle_subagent(&mut self, id: String) {
        if !self.expanded_subagents.remove(&id) {
            self.expanded_subagents.insert(id);
        }
    }

    pub(super) fn toggle_subagent_group(&mut self, turn: u64) {
        if !self.folded_subagent_groups.remove(&turn) {
            self.folded_subagent_groups.insert(turn);
        }
    }
}
