// SPDX-License-Identifier: MIT
use crate::agent::slash::{self, Menu, MenuKind};
use crate::agent::state::AgentState;
use crate::agent::types::{DelegateTargetsKey, ListSnapshot};
use std::collections::HashMap;
use std::ops::Range;

#[derive(Debug)]
struct InlineChoice {
    before: String,
    command: String,
    after: String,
}

impl InlineChoice {
    fn range(&self, draft: &str, caret: usize) -> Option<Range<usize>> {
        let inner = draft.strip_prefix(&self.before)?.strip_suffix(&self.after)?;
        let start = self.before.len();
        let end = start + inner.len();
        (inner.starts_with(&self.command) && (start + self.command.len()..=end).contains(&caret)).then_some(start..end)
    }
}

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
struct ListedChoices {
    draft: String,
    thread: Option<String>,
    instance: Option<String>,
    provider: Option<String>,
    displayed_provider: Option<String>,
    rows: Vec<slash::Item>,
}

impl ListedChoices {
    fn applies(&self, draft: &str, state: &AgentState, provider: Option<&str>) -> bool {
        self.draft == draft
            && self.thread.as_deref() == state.thread()
            && self.instance.as_deref() == state.active_instance()
            && self.provider.as_deref() == provider
    }

    fn keep_order(&self, menu: &mut Menu) {
        if self.rows.len() <= menu.items.len() && self.rows.iter().zip(&menu.items).all(|(old, new)| old.id == new.id) {
            return;
        }
        let mut slots: HashMap<_, _> = self.rows.iter().map(|row| (row.id.as_str(), None)).collect();
        let mut additions = Vec::new();
        for item in menu.items.drain(..) {
            if let Some(slot) = slots.get_mut(item.id.as_str()) {
                *slot = Some(item);
            } else {
                additions.push(item);
            }
        }
        let reason = match menu.kind {
            MenuKind::Targets => None,
            MenuKind::Commands => {
                menu.note = None;
                None
            }
            _ => menu.note.take(),
        };
        for row in &self.rows {
            let current = slots.remove(row.id.as_str()).flatten();
            menu.items.push(current.unwrap_or_else(|| slash::Item {
                current: false,
                refusal: Some(reason.as_deref().unwrap_or("No longer available").into()),
                take: slash::Take::Unavailable,
                ..row.clone()
            }));
        }
        menu.items.extend(additions);
    }
}

#[derive(Debug)]
struct TeamPicker {
    key: DelegateTargetsKey,
    draft: String,
    prefix: String,
    steps: Vec<(slash::TeamStep, usize)>,
}

#[derive(Debug)]
pub(super) struct SlashMenu {
    team: Option<TeamPicker>,
    back_to: Option<usize>,
    pub(super) highlight: usize,
    pub(super) navigated: bool,
    caret_only: bool,
    list_for: String,
    dismissed: Option<String>,
    stop: Option<ListedStop>,
    choices: Option<ListedChoices>,
    inline_choice: Option<InlineChoice>,
    pub(super) provider: Option<String>,
    pub(super) effort_after: Option<String>,
    pub(super) last_menu_kind: Option<MenuKind>,
}

impl SlashMenu {
    pub(super) fn new() -> Self {
        Self {
            highlight: 0,
            team: None,
            back_to: None,
            navigated: false,
            caret_only: false,
            list_for: String::new(),
            dismissed: None,
            stop: None,
            choices: None,
            inline_choice: None,
            provider: None,
            effort_after: None,
            last_menu_kind: None,
        }
    }

    pub(super) fn drawer_reset(&mut self) {
        self.highlight = 0;
        self.team = None;
        self.back_to = None;
        self.navigated = false;
        self.caret_only = false;
        self.list_for.clear();
        self.dismissed = None;
        self.stop = None;
        self.choices = None;
        self.inline_choice = None;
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

    pub(super) fn moved_caret(&mut self) {
        self.input_changed();
        self.caret_only = true;
    }

    pub(super) fn input_changed(&mut self) {
        self.team = None;
        self.back_to = None;
        self.caret_only = false;
        self.dismissed = None;
        self.choices = None;
        self.list_for.clear();
        self.navigated = false;
    }

    pub(super) fn team_step(&mut self, step: slash::TeamStep, draft: &str, state: &AgentState) {
        let picker = self.team.get_or_insert_with(|| TeamPicker {
            key: state.delegate_targets_key(),
            draft: draft.into(),
            prefix: if matches!(step, slash::TeamStep::Manage { .. }) {
                draft.into()
            } else {
                slash::mention(draft).map_or(draft, |(prefix, _)| prefix).into()
            },
            steps: Vec::new(),
        });
        picker.steps.push((step, self.highlight));
        self.dismissed = None;
        self.choices = None;
        self.list_for.clear();
        self.navigated = false;
    }

    pub(super) fn team_back(&mut self) -> bool {
        let Some(picker) = &mut self.team else { return false };
        self.back_to = picker.steps.pop().map(|(_, index)| index);
        if picker.steps.is_empty() {
            self.team = None;
        }
        self.choices = None;
        self.list_for.clear();
        true
    }

    pub(super) fn start_choice(&mut self, draft: &str, range: Range<usize>, command: &str) {
        self.inline_choice = Some(InlineChoice {
            before: draft[..range.start].into(),
            command: command.into(),
            after: draft[range.end..].into(),
        });
    }

    pub(super) fn stale_stop(&self, draft: &str, state: &AgentState) -> Option<&'static str> {
        let stop = self.stop.as_ref().filter(|stop| stop.applies(draft, state))?;
        if !state.connected() {
            Some("Agent disconnected.")
        } else if !state.can_stop() {
            Some("Turn ended.")
        } else if stop.turn != state.current_turn() || stop.attached != state.attached_work() {
            Some("Work changed. Retype /stop.")
        } else {
            None
        }
    }

    pub(super) fn open_for(&self, draft: &str, caret: usize, state: &AgentState) -> Option<Menu> {
        if self.dismissed.as_deref() == Some(draft) {
            return None;
        }
        let choices = self.listed_choices(draft, state);
        let provider = self
            .provider
            .as_deref()
            .or_else(|| choices.and_then(|list| list.displayed_provider.as_deref()));
        let mut menu = if let Some(picker) = self
            .team
            .as_ref()
            .filter(|picker| picker.draft == draft && picker.key == state.delegate_targets_key())
            && let Some((step, _)) = picker.steps.last()
        {
            step.menu(&picker.prefix, state)
        } else if let Some(range) = self
            .inline_choice
            .as_ref()
            .and_then(|choice| choice.range(draft, caret))
        {
            let mut menu = slash::command_choices(&draft[range.clone()], state, provider)?;
            menu.inline = Some(range);
            menu
        } else {
            let stale = self.stale_stop(draft, state);
            slash::menu_for_draft(draft, caret, state, provider, choices.is_some(), stale)?
        };
        menu.caret_only = self.caret_only && menu.kind == MenuKind::Commands;
        if let Some(choices) = choices {
            choices.keep_order(&mut menu);
        }
        menu.enter_sends &= !self.navigated && (menu.inline.is_some() || menu.items.is_empty());
        Some(menu)
    }

    fn listed_choices(&self, draft: &str, state: &AgentState) -> Option<&ListedChoices> {
        self.choices
            .as_ref()
            .filter(|choices| choices.applies(draft, state, self.provider.as_deref()))
    }

    pub(super) fn forget_dismissal_unless_for(&mut self, draft: &str) {
        self.caret_only = false;
        if self.team.as_ref().is_some_and(|picker| picker.draft != draft) {
            self.team = None;
        }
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

    pub(super) fn reconcile(&mut self, menu: Option<Menu>, draft: &str, state: &AgentState) {
        if menu
            .as_ref()
            .is_none_or(|m| m.inline.is_none() || m.kind == MenuKind::Commands)
        {
            self.inline_choice = None;
        }
        if self.stop.as_ref().is_some_and(|stop| !stop.applies(draft, state)) {
            self.stop = None;
        }
        if self.stop.is_none()
            && let Some(thread) = state.thread()
            && menu.as_ref().is_some_and(|m| {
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
        let list_for = menu.as_ref().map_or_default(|menu| list_for_key(menu, draft));
        if list_for != self.list_for {
            if menu.is_none() || self.listed_choices(draft, state).is_none() {
                self.highlight = menu.as_ref().map_or(0, Menu::start);
                self.navigated = false;
            }
            self.list_for = list_for;
        }
        if let Some(index) = self.back_to.take()
            && let Some(menu) = &menu
        {
            self.highlight = index.min(menu.items.len().saturating_sub(1));
            self.navigated = true;
        }
        if self
            .team
            .as_ref()
            .is_some_and(|picker| picker.draft != draft || picker.key != state.delegate_targets_key())
        {
            self.team = None;
        }
        self.choices = menu.filter(|m| !m.items.is_empty()).map(|m| ListedChoices {
            draft: draft.into(),
            thread: state.thread().map(str::to_owned),
            instance: state.active_instance().map(str::to_owned),
            provider: self.provider.clone(),
            displayed_provider: m.provider,
            rows: m.items,
        });
    }
}

/// Identity key for the open slash menu used to reset highlight to `menu.start()`.
pub(crate) fn list_for_key(menu: &Menu, draft: &str) -> String {
    let draft = menu.inline.clone().and_then(|range| draft.get(range)).unwrap_or(draft);
    let named = match slash::leading(draft) {
        slash::Typed::Name(query) => query.to_string(),
        slash::Typed::Command { arg, .. } => arg.to_string(),
        slash::Typed::Words => slash::mention(draft)
            .or_else(|| slash::skill_query(draft))
            .map_or_else(String::new, |(_, q)| q.to_string()),
    };
    format!("{:?}|{named}|{:?}|{}", menu.kind, menu.provider, menu.items.is_empty())
}
