// SPDX-License-Identifier: MIT
use crate::agent::slash::{self, Menu, MenuKind};
use crate::agent::state::AgentState;
use crate::agent::types::ListSnapshot;

#[derive(Debug)]
struct ListedStop {
    draft: String,
    thread: String,
    turn: Option<u64>,
    attached: bool,
}

impl ListedStop {
    fn applies(&self, draft: &str, state: &AgentState) -> bool {
        self.draft == draft && state.thread() == Some(&self.thread)
    }
}

#[derive(Debug)]
pub(super) struct SlashMenu {
    pub(super) highlight: usize,
    pub(super) navigated: bool,
    list_for: String,
    dismissed: Option<String>,
    stop: Option<ListedStop>,
    pub(super) inserted_prefix: bool,
    pub(super) provider: Option<String>,
    pub(super) effort_after: Option<String>,
    pub(super) last_menu_kind: Option<MenuKind>,
}

impl SlashMenu {
    pub(super) fn new() -> Self {
        Self {
            highlight: 0,
            navigated: false,
            list_for: String::new(),
            dismissed: None,
            stop: None,
            inserted_prefix: false,
            provider: None,
            effort_after: None,
            last_menu_kind: None,
        }
    }

    pub(super) fn drawer_reset(&mut self) {
        self.highlight = 0;
        self.navigated = false;
        self.list_for.clear();
        self.dismissed = None;
        self.stop = None;
        self.inserted_prefix = false;
        self.provider = None;
        self.effort_after = None;
        self.last_menu_kind = None;
    }

    /// Snapshot of the open slash list for the control socket.
    pub(super) fn list_snapshot(&self, menu: Option<&Menu>) -> Option<ListSnapshot> {
        menu.map(|menu| ListSnapshot {
            kind: format!("{:?}", menu.kind).to_lowercase(),
            items: menu.items.iter().map(|item| item.id.clone()).collect(),
            highlighted: menu
                .items
                .get(self.highlight.min(menu.items.len().saturating_sub(1)))
                .map(|item| item.id.clone()),
            provider: menu.provider.clone(),
            note: menu.note.clone(),
        })
    }

    pub(super) fn open_for(&self, draft: &str, state: &AgentState) -> Option<Menu> {
        if self.dismissed.as_deref() == Some(draft) {
            return None;
        }
        if let Some(stop) = self.stop.as_ref().filter(|stop| stop.applies(draft, state))
            && let slash::Typed::Name(query) = slash::typed(draft)
        {
            let stale = if !state.connected() {
                Some("Agent disconnected.")
            } else if !state.can_stop() {
                Some("Turn ended.")
            } else if stop.turn != state.current_turn() || stop.attached != state.attached_work() {
                Some("Work changed. Retype /stop.")
            } else {
                None
            };
            return Some(slash::commands(query, state, stale));
        }
        slash::menu(draft, state, self.provider.as_deref())
    }

    pub(super) fn forget_dismissal_unless_for(&mut self, draft: &str) {
        self.inserted_prefix &= draft == "/";
        if self.dismissed.as_deref().is_some_and(|closed| closed != draft) {
            self.dismissed = None;
        }
    }

    pub(super) fn forget_dismissal(&mut self) {
        self.dismissed = None;
    }

    pub(super) fn dismiss_for(&mut self, draft: String) {
        self.dismissed = Some(draft);
    }

    pub(super) fn reconcile(&mut self, menu: Option<&Menu>, draft: &str, state: &AgentState) {
        if menu.is_none() || self.stop.as_ref().is_some_and(|stop| !stop.applies(draft, state)) {
            self.stop = None;
        }
        if self.stop.is_none()
            && let Some(thread) = state.thread()
            && menu.is_some_and(|m| {
                m.items
                    .iter()
                    .any(|item| item.take == slash::Take::Run(slash::Run::Stop))
            })
        {
            self.stop = Some(ListedStop {
                draft: draft.to_owned(),
                thread: thread.to_owned(),
                turn: state.current_turn(),
                attached: state.attached_work(),
            });
        }
        let list_for = menu.map_or_default(|menu| list_for_key(menu, draft));
        if list_for != self.list_for {
            self.highlight = menu.map_or(0, Menu::start);
            self.navigated = false;
            self.list_for = list_for;
        }
    }
}

/// Identity key for the open slash menu used to reset highlight to `menu.start()`.
pub(crate) fn list_for_key(menu: &Menu, draft: &str) -> String {
    let named = match slash::typed(draft) {
        slash::Typed::Name(query) => query.to_string(),
        slash::Typed::Command { arg, .. } => arg.to_string(),
        slash::Typed::Words => slash::mention(draft).map_or_else(String::new, |(_, q)| q.to_string()),
    };
    format!("{:?}|{named}|{:?}|{}", menu.kind, menu.provider, menu.items.is_empty())
}
