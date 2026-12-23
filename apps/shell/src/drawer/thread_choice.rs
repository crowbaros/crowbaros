// SPDX-License-Identifier: MIT
use super::{AgentSurface, rows};
use crate::agent::{AgentController, AgentIntent, PendingAskSnapshot};
use crowbar_protocol::lever::{ThreadOffer, ThreadRequest, thread_offers};
use crowbar_ui::{TextInput, TextInputEvent, UiPalette};
use gpui::{prelude::*, *};
use std::cell::Cell;

pub(super) const THREADS_SHOWN: usize = 50;
const MAX_SEARCH_BYTES: usize = 256;

pub(super) struct ThreadForm {
    pub(super) search: Entity<TextInput>,
    pub(super) chosen: Option<String>,
    pub(super) reveal: Cell<bool>,
    search_revealed: Cell<bool>,
    pub(super) reason: FocusHandle,
    pub(super) reason_scroll: ScrollHandle,
    _subscription: Subscription,
}

pub(super) struct Offers {
    pub(super) list: Vec<ThreadOffer>,
    pub(super) reader: String,
}

impl Offers {
    pub(super) fn of(agent: &AgentController) -> Self {
        let (state, projects) = (agent.state(), agent.project());
        let name = |id: &str| {
            let project = projects.recoverable(id).or_else(|| projects.archived(id))?;
            Some(rows::project_name(project, &projects.saved))
        };
        let asking = state.thread().unwrap_or_default();
        let reader = state.threads().iter().find(|thread| thread.thread == asking);
        let model = reader.and_then(|thread| thread.model.as_deref());
        let names: Vec<_> = [
            reader.and_then(|thread| thread.harness_name.clone()),
            model.map(|id| state.model_label(id)),
        ]
        .into_iter()
        .flatten()
        .collect();
        Self {
            list: thread_offers(state.threads(), asking, name),
            reader: if names.is_empty() {
                "this thread’s Model".into()
            } else {
                names.join(" · ")
            },
        }
    }
}

impl ThreadForm {
    pub(super) fn new(
        request: &ThreadRequest,
        offers: &[ThreadOffer],
        palette: UiPalette,
        cx: &mut Context<AgentSurface>,
    ) -> Self {
        let words = request.first_search(offers).to_owned();
        let search = cx.new(|cx| {
            let mut input = TextInput::new("Search titles and projects", MAX_SEARCH_BYTES, cx)
                .with_aria_label("Search your threads")
                .with_submit_cancel_keys(false);
            input.set_palette(palette);
            input.set_text(words, cx);
            input
        });
        let subscription = cx.subscribe(&search, |this, _, event, cx| {
            if *event == TextInputEvent::Changed {
                this.keep_matching_thread(cx);
                if let Some(form) = this.thread_form_mut() {
                    form.search_revealed.set(false);
                }
                cx.notify();
            }
        });
        Self {
            search,
            chosen: None,
            reveal: Cell::new(false),
            search_revealed: Cell::new(false),
            reason: cx.focus_handle().tab_stop(true),
            reason_scroll: ScrollHandle::new(),
            _subscription: subscription,
        }
    }

    pub(super) fn reveals_search(&self, window: &Window, cx: &App) -> bool {
        let searching = self.search.focus_handle(cx).is_focused(window);
        !self.search_revealed.replace(searching) && searching
    }
}

impl AgentSurface {
    fn matching_threads(&self, cx: &App) -> Vec<String> {
        let Some(form) = self.decision_focus().and_then(|focus| focus.threads.as_ref()) else {
            return Vec::new();
        };
        let words = form.search.read(cx).text();
        self.thread_offers(cx)
            .list
            .into_iter()
            .filter(|offer| offer.matches(words))
            .map(|offer| offer.choice.thread)
            .collect()
    }

    fn keep_matching_thread(&mut self, cx: &App) {
        let matching = self.matching_threads(cx);
        if let Some(form) = self.thread_form_mut() {
            form.chosen.take_if(|chosen| !matching.contains(chosen));
        }
    }

    pub(crate) fn choose_thread(&mut self, thread: String, cx: &mut Context<Self>) {
        if let Some(form) = self.thread_form_mut() {
            form.chosen = Some(thread);
            form.reveal.set(true);
            cx.notify();
        }
    }

    fn step_thread(&mut self, forward: bool, cx: &mut Context<Self>) {
        let mut matching = self.matching_threads(cx);
        matching.truncate(THREADS_SHOWN);
        let chosen = self.thread_form_mut().and_then(|form| form.chosen.clone());
        let at = matching.iter().position(|thread| Some(thread) == chosen.as_ref());
        let next = match at {
            Some(at) if forward => (at + 1).min(matching.len() - 1),
            Some(at) => at.saturating_sub(1),
            None => 0,
        };
        if next < matching.len() {
            self.choose_thread(matching.swap_remove(next), cx);
        }
    }

    pub(super) fn answer_thread_choice(
        &mut self,
        shown: &PendingAskSnapshot,
        allow: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(focus) = self.decision_focus() else { return };
        if !focus.ready()
            || !focus.shown.same_request(shown)
            || !self
                .answering_ask(&shown.link.thread, cx)
                .is_some_and(|live| !live.collapsed && shown.same_request(&live))
        {
            return;
        }
        let Some(form) = &focus.threads else { return };
        let chosen = form.chosen.clone().filter(|_| allow);
        if allow && !chosen.as_ref().is_some_and(|id| self.matching_threads(cx).contains(id)) {
            return;
        }
        let request = shown.link.request.clone();
        self.dispatch_intent(AgentIntent::AnswerThread { request, chosen }, window, cx);
        self.focus_composer(window, cx);
    }

    pub(super) fn thread_choice_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(focus) = self.decision_focus() else {
            return false;
        };
        let Some(form) = focus.threads.as_ref().filter(|_| !focus.shown.collapsed) else {
            return false;
        };
        let key = &event.keystroke;
        let input = form.search.read(cx);
        let searching = input.focus_handle(cx).is_focused(window);
        if !focus.panel.contains_focused(window, cx) || key.modifiers.modified() || searching && input.is_composing() {
            return false;
        }
        match key.key.as_str() {
            "up" | "down" if searching => self.step_thread(key.key == "down", cx),
            "enter" if searching && !event.is_held => {
                self.answer_thread_choice(&focus.shown.clone(), true, window, cx);
            }
            "escape" if !event.is_held => self.answer_thread_choice(&focus.shown.clone(), false, window, cx),
            "enter" if searching => {}
            _ => return false,
        }
        true
    }
}
