// SPDX-License-Identifier: MIT
use super::{AgentSurface, rows};
use crate::agent::{AgentController, AgentIntent, PendingAskSnapshot};
use crowbar_protocol::lever::{ThreadOffer, ThreadRequest, thread_offers};
use crowbar_ui::{TextInput, TextInputEvent, UiPalette};
use gpui::{prelude::*, *};
use std::{cell::Cell, rc::Rc};

const THREADS_SHOWN: usize = 50;
const MAX_SEARCH_BYTES: usize = 256;

pub(super) struct ThreadForm {
    pub(super) search: Entity<TextInput>,
    pub(super) chosen: Option<String>,
    pub(super) placed: Rc<Cell<Option<(usize, Pixels)>>>,
    pub(super) reason: FocusHandle,
    pub(super) reason_scroll: ScrollHandle,
    _subscription: Subscription,
}

pub(super) struct ShownThreads<'a> {
    pub(super) rows: Vec<&'a ThreadOffer>,
    pub(super) more: usize,
    pub(super) marked: Option<usize>,
}

impl<'a> ShownThreads<'a> {
    fn of(offers: &'a [ThreadOffer], words: &str, chosen: Option<&str>) -> Self {
        let mut shown = Self {
            rows: Vec::new(),
            more: 0,
            marked: None,
        };
        for (place, offer) in offers.iter().filter(|offer| offer.matches(words)).enumerate() {
            let marked = chosen == Some(offer.choice.thread.as_str());
            if marked {
                shown.marked = Some(shown.rows.len());
            }
            if marked || place < THREADS_SHOWN {
                shown.rows.push(offer);
            } else {
                shown.more += 1;
            }
        }
        shown
    }

    pub(super) fn chosen(&self) -> Option<&'a ThreadOffer> {
        self.marked.map(|row| self.rows[row])
    }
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
        let subscription = cx.subscribe(&search, |_, _, event, cx| {
            if *event == TextInputEvent::Changed {
                cx.notify();
            }
        });
        Self {
            search,
            chosen: None,
            placed: Rc::default(),
            reason: cx.focus_handle().tab_stop(true),
            reason_scroll: ScrollHandle::new(),
            _subscription: subscription,
        }
    }

    pub(super) fn shown<'a>(&self, offers: &'a [ThreadOffer], cx: &App) -> ShownThreads<'a> {
        let shown = ShownThreads::of(offers, self.search.read(cx).text(), self.chosen.as_deref());
        if shown.marked.is_none() {
            self.placed.set(None);
        }
        shown
    }
}

impl AgentSurface {
    pub(crate) fn choose_thread(&mut self, thread: String, cx: &mut Context<Self>) {
        if let Some(form) = self.thread_form_mut() {
            form.chosen = Some(thread);
            form.placed.set(None);
            cx.notify();
        }
    }

    fn step_thread(&mut self, forward: bool, cx: &mut Context<Self>) {
        let Some(form) = self.decision_focus().and_then(|focus| focus.threads.as_ref()) else {
            return;
        };
        let offers = self.thread_offers(cx).list;
        let shown = form.shown(&offers, cx);
        let next = match shown.marked {
            Some(at) if forward => (at + 1).min(shown.rows.len() - 1),
            Some(at) => at.saturating_sub(1),
            None => 0,
        };
        if let Some(offer) = shown.rows.get(next) {
            self.choose_thread(offer.choice.thread.clone(), cx);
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
        let offers = self.thread_offers(cx).list;
        let chosen = form.shown(&offers, cx).chosen().filter(|_| allow);
        if allow && chosen.is_none() {
            return;
        }
        let chosen = chosen.map(|offer| offer.choice.thread.clone());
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

#[cfg(test)]
mod tests {
    use super::{ShownThreads, THREADS_SHOWN};
    use crowbar_protocol::lever::{ThreadChoice, ThreadOffer};
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn only_a_marked_row_can_be_allowed_and_every_match_is_a_row_or_counted(
            titles in proptest::collection::vec("[ab]{0,2}", 0..120),
            words in "[ab]{0,2}",
            chosen in proptest::option::of(0usize..130),
        ) {
            let offers: Vec<_> = titles
                .iter()
                .enumerate()
                .map(|(n, title)| ThreadOffer {
                    choice: ThreadChoice::new(n.to_string(), title, None),
                    updated: 0,
                    new_recipient: false,
                })
                .collect();
            let chosen = chosen.map(|n| n.to_string());
            let shown = ShownThreads::of(&offers, &words, chosen.as_deref());
            let matching: Vec<_> = offers.iter().filter(|offer| offer.matches(&words)).collect();
            let wanted = matching.iter().find(|offer| Some(&offer.choice.thread) == chosen.as_ref());
            prop_assert_eq!(shown.chosen(), wanted.copied());
            prop_assert_eq!(shown.rows.len() + shown.more, matching.len());
            prop_assert!(shown.rows.len() <= THREADS_SHOWN + 1);
            prop_assert!(shown.rows.iter().is_sorted_by_key(|offer| offer.choice.thread.parse::<usize>().unwrap()));
            let first = matching.len().min(THREADS_SHOWN);
            prop_assert_eq!(&shown.rows[..first], &matching[..first]);
        }
    }
}
