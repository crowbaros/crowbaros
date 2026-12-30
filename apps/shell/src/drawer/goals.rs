use super::{AgentSurface, ThreadAction};
use crate::agent::AgentIntent;
use crate::agent::controller::{
    GoalAction, GoalCopies, GoalPasteErrors, GoalPlace, GoalTarget, GoalWords, GoalsPanel, PairedGoalAction,
    PasteFailure,
};
use crate::composer::Composer;
use crate::theme::Palette;
use crowbar_protocol::lever::{GoalDestination, GoalLink, GoalState, MAX_GOAL_BYTES, MAX_PAIRED_BRIEF_BYTES};
use gpui::{prelude::*, *};
use std::{cell::Cell, rc::Rc};

const FIELDS: [(&str, &str); 3] = [
    ("Goal", "What do you want to accomplish?"),
    ("Done when", "Optional completion condition"),
    ("Stop when", "Optional stopping condition"),
];

pub(super) struct GoalForm {
    pub(super) fields: [Entity<Composer>; 3],
    pub(super) brief: Entity<Composer>,
    _brief_changed: Subscription,
    pub(super) restored: Cell<Option<u64>>,
    pub(super) placed: Rc<Cell<Option<(usize, Pixels)>>>,
    _changed: [Subscription; 3],
}

impl GoalForm {
    pub(super) fn new(palette: Palette, scroll: ScrollHandle, cx: &mut Context<AgentSurface>) -> Self {
        let fields = FIELDS.map(|(name, hint)| {
            cx.new(|cx| {
                let mut field = Composer::for_note(name, hint, MAX_GOAL_BYTES, scroll.clone(), cx);
                field.require_whole_paste();
                field.palette = palette;
                field
            })
        });
        let brief = cx.new(|cx| {
            let mut field = Composer::for_note(
                "Assignment brief",
                "What should this machine check?",
                MAX_PAIRED_BRIEF_BYTES,
                scroll,
                cx,
            );
            field.require_whole_paste();
            field.palette = palette;
            field
        });
        Self {
            _brief_changed: cx.observe(&brief, |this, _, cx| this.brief_changed(cx)),
            brief,
            _changed: fields
                .each_ref()
                .map(|field| cx.observe(field, |this, _, cx| this.goal_field_changed(cx))),
            fields,
            restored: Cell::default(),
            placed: Rc::default(),
        }
    }

    pub(super) fn set_palette(&self, palette: Palette, cx: &mut App) {
        for field in self.fields.iter().chain([&self.brief]) {
            field.update(cx, |field, _| field.palette = palette);
        }
    }

    pub(super) fn fill(&self, words: GoalWords, errors: GoalPasteErrors, cx: &mut App) {
        let fields = [words.text, words.done_when, words.stop_when];
        for ((field, text), failure) in self.fields.iter().zip(fields).zip(errors) {
            field.update(cx, |field, cx| field.resume_note(text, failure, cx));
        }
    }

    pub(super) fn clear(&self, cx: &mut App) {
        for field in &self.fields {
            let state = field.read(cx);
            if !state.text().is_empty() || state.comment_paste_status().is_some() || state.has_context_menu() {
                field.update(cx, Composer::take_comment);
            }
        }
    }

    fn paste_errors(&self, cx: &App) -> GoalPasteErrors {
        self.fields.each_ref().map(|field| field.read(cx).unresolved_paste())
    }

    pub(super) fn paste_status(&self, cx: &App) -> Option<(String, bool)> {
        if self.fields.iter().any(|field| field.read(cx).pasting_comment()) {
            return Some(("Pasting text…".into(), true));
        }
        FIELDS
            .into_iter()
            .zip(self.paste_errors(cx))
            .find_map(|((name, _), error)| {
                let message = match error? {
                    PasteFailure::Incomplete => format!("Paste failed in “{name}”. Try again or edit that field."),
                    PasteFailure::TooLong => format!("“{name}” would exceed 4 KB. Paste less or edit that field."),
                };
                Some((message, false))
            })
    }

    pub(super) fn can_save(&self, cx: &App) -> bool {
        self.fields.iter().all(|field| {
            let state = field.read(cx);
            state.unresolved_paste().is_none() && !state.is_composing()
        })
    }

    pub(super) fn words(&self, cx: &App) -> GoalWords {
        let [text, done_when, stop_when] = self.fields.each_ref().map(|field| field.read(cx).text());
        GoalWords {
            text,
            done_when,
            stop_when,
        }
    }

    pub(super) fn can_send_brief(&self, form: &crate::agent::controller::PairedForm, cx: &App) -> bool {
        let field = self.brief.read(cx);
        form.writing()
            && form.brief_ready()
            && form.brief == field.text()
            && !field.is_composing()
            && !field.has_context_menu()
            && field.unresolved_paste().is_none()
    }

    pub(super) fn focused(&self, window: &Window, cx: &App) -> Option<&Entity<Composer>> {
        self.fields
            .iter()
            .find(|field| field.focus_handle(cx).is_focused(window))
    }
}

fn list_key(panel: &GoalsPanel, key: &str) -> Option<GoalAction> {
    if matches!(key, "home" | "end") {
        let row = if key == "home" {
            panel.rows.first()?
        } else {
            panel.rows.last()?
        };
        return Some(GoalAction::Select(GoalTarget::from(row)));
    }
    if matches!(key, "up" | "down") {
        return Some(GoalAction::Step { up: key == "up" });
    }
    if panel.ready && panel.retry && key == "enter" {
        return Some(GoalAction::Retry);
    }
    if !panel.ready && !panel.reading() && key == "enter" {
        return Some(GoalAction::Reload);
    }
    if !(panel.can_change() || key == "s" && panel.can_stop()) {
        return None;
    }
    if key == "d" {
        return Some(GoalAction::Resume);
    }
    if key == "n" {
        return Some(GoalAction::Add(panel.latest.as_ref()?.turn));
    }
    let current = panel.current()?;
    let target = GoalTarget::from(current);
    match key {
        "enter" if current.state == GoalState::Open => Some(GoalAction::Edit(target)),
        "m" if current.state == GoalState::Open => Some(GoalAction::Message(target)),
        "a" if current.state == GoalState::Open => Some(GoalAction::Copies(
            target,
            GoalCopies::versions(panel.status.get(&current.goal)?.single_version_group()?),
        )),
        "p" if current.state == GoalState::Open => Some(GoalAction::Copies(target, GoalCopies::Project)),
        "l" if current.state == GoalState::Open => Some(GoalAction::Paired(PairedGoalAction::SendTo(target))),
        "v" => Some(GoalAction::Copies(
            target,
            GoalCopies::Result(panel.status.get(&current.goal)?.integration.as_ref()?.point.clone()),
        )),
        "c" if current.state == GoalState::Open => Some(GoalAction::Correct(target)),
        "h" => Some(GoalAction::History(target)),
        "s" if current.state == GoalState::Open => Some(GoalAction::Stop(target)),
        "r" if current.state == GoalState::Stopped => Some(GoalAction::ResumeWork(target)),
        "f" if panel.idle && current.state == GoalState::Open && current.scope.is_none() => {
            Some(GoalAction::Finish(target))
        }
        "r" if panel.idle && current.state == GoalState::Finished => Some(GoalAction::Reopen(target)),
        _ => None,
    }
}

fn read_link(panel: &GoalsPanel, key: &str, offset: Pixels) -> Option<GoalAction> {
    let row = panel.current()?;
    if !panel.ready || panel.retry || panel.saving() || !matches!(key, "o" | "i") {
        return None;
    }
    let status = panel.status.get(&row.goal).filter(|_| key == "o");
    let link = if let Some(request) = status.and_then(|s| s.requests.first()) {
        GoalLink::for_request(request)
    } else if let Some(ask) = status.and_then(|s| s.desktop_asks.first()) {
        GoalLink::for_desktop_ask(ask)
    } else if let Some(result) = status.and_then(|s| s.result.as_ref()) {
        GoalLink {
            thread: result.thread.clone(),
            turn: result.turn,
            target: GoalDestination::Result {
                reply: result.has_answer(),
            },
        }
    } else {
        GoalLink {
            thread: panel.thread.clone(),
            turn: row.turn,
            target: GoalDestination::Source,
        }
    };
    Some(GoalAction::Follow(Box::new(GoalPlace {
        target: row.into(),
        history: panel.history.is_some(),
        link,
        version_group: None,
        offset: f32::from(offset).round() as i32,
        selection: None,
    })))
}

impl AgentSurface {
    fn brief_changed(&mut self, cx: &mut Context<Self>) {
        if let Some(form) = self
            .goals_panel(cx)
            .and_then(|g| g.paired.as_ref())
            .filter(|f| f.writing())
        {
            let field = self.goal_form().brief.read(cx);
            let text = field.text();
            let error = field.unresolved_paste();
            if form.brief != text || form.paste_error != error {
                let update = ThreadAction::Goal(GoalAction::Paired(PairedGoalAction::Brief(text, error)));
                self.update_project_field(AgentIntent::Action(update), cx);
            }
            cx.notify();
        }
    }

    fn goal_field_changed(&mut self, cx: &mut Context<Self>) {
        if let Some(panel) = self.goals_panel(cx).filter(|panel| panel.editing()) {
            let words = self.goal_form().words(cx);
            let errors = self.goal_form().paste_errors(cx);
            if panel
                .edit
                .as_ref()
                .is_some_and(|edit| edit.words != words || edit.paste_errors != errors)
            {
                let update = ThreadAction::Goal(GoalAction::Typed(words, errors));
                self.update_project_field(AgentIntent::Action(update), cx);
            }
        }
        cx.notify();
    }

    pub(super) fn goal_menu(&self, window: &Window, cx: &App) -> Option<Deferred> {
        if self
            .goals_panel(cx)
            .and_then(|g| g.paired.as_ref())
            .is_some_and(|f| f.writing())
        {
            return Composer::context_menu_overlay(&self.goal_form().brief, window, cx);
        }
        let _ = self.goals_panel(cx).filter(|panel| panel.editing())?;
        Composer::context_menu_overlay(self.goal_form().focused(window, cx)?, window, cx)
    }

    pub(super) fn goals_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(panel) = self.goals_panel(cx) else {
            return false;
        };
        let key = event.keystroke.key.as_str();
        let modifiers = event.keystroke.modifiers;
        let plain = !modifiers.modified();
        if plain && matches!(key, "pageup" | "pagedown") {
            return self.scroll_project_review(key, cx);
        }
        let action = if let Some(form) = &panel.paired {
            let field = &self.goal_form().brief;
            let writing = field.focus_handle(cx).is_focused(window);
            if key != "enter" || form.pending.is_some() {
                return false;
            }
            if form.addressing() && plain && self.project_search_focused(window, cx) {
                if self.composing_search(cx) {
                    return true;
                }
                GoalAction::Paired(PairedGoalAction::Check)
            } else if form.writing() && writing && !field.read(cx).is_composing() && !field.read(cx).has_context_menu()
            {
                if plain {
                    if !event.is_held {
                        field.update(cx, Composer::insert_newline);
                    }
                    return true;
                }
                if modifiers != Modifiers::control() {
                    return false;
                }
                GoalAction::Paired(PairedGoalAction::Send)
            } else {
                return false;
            }
        } else if panel.editing() {
            let form = self.goal_form();
            if key == "c" && modifiers == Modifiers::alt() {
                GoalAction::Cancel
            } else if key != "enter" || form.fields.iter().any(|f| f.read(cx).is_composing()) {
                return false;
            } else if modifiers == Modifiers::control() {
                if !form.can_save(cx) {
                    return true;
                }
                GoalAction::Save(form.words(cx))
            } else if plain && let Some(field) = form.focused(window, cx) {
                if !event.is_held {
                    field.update(cx, Composer::insert_newline);
                }
                return true;
            } else {
                return false;
            }
        } else if plain
            && let Some(action) =
                read_link(panel, key, self.project_review_scroll().offset().y).or_else(|| list_key(panel, key))
        {
            action
        } else {
            return false;
        };
        if !event.is_held || matches!(action, GoalAction::Step { .. }) {
            self.action(ThreadAction::Goal(action), window, cx);
        }
        true
    }
}
