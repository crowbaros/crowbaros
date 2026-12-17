// SPDX-License-Identifier: MIT
use std::collections::HashSet;

use super::types::{AgentEffect, FocusTarget, ReadingPlace, ThreadAction};
use crate::agent::state::AgentState;
use crate::agent::types::{AgentCommand, AgentEvent, ThreadSummary};
use crowbar_protocol::lever::RequestLink;

#[derive(Debug)]
pub(super) struct ThreadsInHand {
    pub(super) review: super::review::Review,
    pub(super) forks: super::forks::Forks,
    pub(super) history: super::types::DrawerHistory,
    pub(super) opening_request: Option<RequestLink>,
    pub(super) before_request: Option<(ThreadAction, Option<ReadingPlace>)>,
    pub(super) before_list: Option<ThreadAction>,
    confirm_delete: bool,
    /// The thread the delete question is about, when it was asked from a
    /// row of the list and not of the thread in front.
    delete_target: Option<String>,
    /// The threads the person asked to copy, whose Markdown has yet to come.
    copying: HashSet<String>,
    /// The thread in front that the person marked unread: it stays so while
    /// it stays in front.
    kept_unread: Option<String>,
    /// The thread in front that Lever has given the shell: one the person
    /// picked is not looked at until it has opened, and never if it could
    /// not be.
    opened: Option<String>,
    /// The thread Lever was last told the person looked at, until its list
    /// says so too.
    seen_sent: Option<String>,
}

impl ThreadsInHand {
    pub(super) fn new() -> Self {
        Self {
            review: Default::default(),
            forks: Default::default(),
            history: Default::default(),
            opening_request: None,
            before_request: None,
            before_list: None,
            confirm_delete: false,
            delete_target: None,
            copying: HashSet::new(),
            kept_unread: None,
            opened: None,
            seen_sent: None,
        }
    }

    pub(super) fn remember(&mut self, thread: String, place: ReadingPlace) {
        self.forget_place(&thread);
        self.history.places.push_front((thread, place));
        self.history.places.truncate(128);
    }

    pub(super) fn forget_place(&mut self, thread: &str) {
        self.history.places.retain(|(key, _)| key != thread);
    }

    pub(super) fn place(&self, state: &AgentState) -> Option<ReadingPlace> {
        let id = state.thread()?;
        self.history
            .places
            .iter()
            .find(|(key, _)| key == id)
            .map(|(_, place)| *place)
    }

    pub(super) fn restore_history(&self, state: &AgentState, effects: &mut Vec<AgentEffect>) {
        if let Some(place) = self.place(state)
            && !place.at_bottom
            && let Some(before) = state.earlier_before()
            && place.turn < before
            && let Some(thread) = state.thread()
        {
            effects.push(AgentEffect::SendLeverCommand(AgentCommand::EarlierTurns {
                thread: thread.to_owned(),
                before,
            }));
        }
    }

    pub(super) fn focus(&self, state: &AgentState) -> FocusTarget {
        if self.place(state).is_some_and(|p| !p.composer) {
            FocusTarget::Surface
        } else {
            FocusTarget::Composer
        }
    }

    pub(super) fn confirm_delete(&self) -> bool {
        self.confirm_delete
    }

    pub(super) fn delete_target(&self) -> Option<&String> {
        self.delete_target.as_ref()
    }

    pub(super) fn on_event(&mut self, event: &AgentEvent, effects: &mut Vec<AgentEffect>) {
        self.forks.on_event(event, effects);
        // Re-announce seen state across reconnects in case the prior command was lost.
        if matches!(event, AgentEvent::Connected { .. } | AgentEvent::Disconnected) {
            self.seen_sent = None;
        }
        // Clear `opened` offline so turns finishing while disconnected wait until Lever re-delivers the thread.
        if matches!(event, AgentEvent::Disconnected) {
            self.opened = None;
        }
        // Mark `opened` on thread delivery or `Sent` (new threads skip `Resumed`).
        match event {
            AgentEvent::Resumed(thread) | AgentEvent::Recovered(thread) => self.opened = Some(thread.thread.clone()),
            AgentEvent::Connected {
                resumed: Some(thread), ..
            } => self.opened = Some(thread.thread.clone()),
            AgentEvent::Sent { thread, .. } => self.opened = Some(thread.clone()),
            _ => {}
        }
        if let AgentEvent::Transcript { thread, markdown } = event
            && self.copying.remove(thread)
        {
            effects.push(AgentEffect::Copy(markdown.clone()));
        }
    }

    /// Tells Lever the person has looked at the thread in front, once, when
    /// the drawer shows it and it is unread. A thread the person marked
    /// unread while it was in front stays so until they leave it.
    pub(super) fn mark_thread_in_front_seen(
        &mut self,
        state: &AgentState,
        drawer_up: bool,
        effects: &mut Vec<AgentEffect>,
    ) {
        let unread = |id: &str, threads: &[ThreadSummary]| threads.iter().any(|t| t.thread == id && t.unread);
        if let Some(sent) = self.seen_sent.as_deref()
            && !unread(sent, state.threads())
        {
            self.seen_sent = None;
        }
        if !drawer_up || !state.configured() || !state.connected() {
            return;
        }
        let Some(thread) = self.looked_at(state).map(str::to_string) else {
            return;
        };
        if !unread(&thread, state.threads()) || self.seen_sent.as_deref() == Some(thread.as_str()) {
            return;
        }
        self.seen_sent = Some(thread.clone());
        effects.push(AgentEffect::SendLeverCommand(AgentCommand::MarkUnread {
            thread,
            unread: false,
        }));
    }

    /// The thread the person is looking at: the one in front, once Lever
    /// has given it. A thread still being opened has not been shown, one
    /// that could not be opened never is, and one the person marked unread
    /// while it was in front stays unread until they leave it.
    pub(super) fn looked_at<'a>(&self, state: &'a AgentState) -> Option<&'a str> {
        let thread = state.thread()?;
        // The question before a delete takes the thread's place on screen.
        (!state.list_view()
            && !self.confirm_delete
            && self.opened.as_deref() == Some(thread)
            && self.kept_unread.as_deref() != Some(thread))
        .then_some(thread)
    }

    pub(super) fn cancel_delete(&mut self) {
        self.confirm_delete = false;
        self.delete_target = None;
    }

    pub(super) fn leave_thread(&mut self) {
        self.before_request = None;
        self.before_list = None;
        self.opening_request = None;
        self.review.clear();
        self.kept_unread = None;
        self.confirm_delete = false;
        self.delete_target = None;
    }

    pub(super) fn wait_until_opened(&mut self) {
        self.opened = None;
    }

    pub(super) fn ask_delete(&mut self, target: Option<String>) {
        self.confirm_delete = true;
        self.delete_target = target;
    }

    pub(super) fn stop_asking_delete(&mut self) {
        self.confirm_delete = false;
    }

    pub(super) fn take_delete_target(&mut self) -> Option<String> {
        self.delete_target.take()
    }

    pub(super) fn keep_unread(&mut self, thread: String) {
        self.kept_unread = Some(thread);
    }

    pub(super) fn copy_asked(&mut self, thread: String) {
        self.copying.insert(thread);
    }
}
