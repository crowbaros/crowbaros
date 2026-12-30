// SPDX-License-Identifier: MIT
use std::collections::{HashMap, HashSet};

use super::types::{AgentEffect, FocusTarget, ReadingPlace, ThreadAction, UnsentThreadDraft};
use crate::agent::state::AgentState;
use crate::agent::types::{
    AgentCommand, AgentEvent, Attachments, DISCONNECTED, ErrorCode, FinishedTurn, Mark, ThreadSummary,
};
use crowbar_protocol::lever::{DecisionLink, RequestLink};

#[derive(Debug, Default, PartialEq, Eq)]
struct ActiveTurn {
    turn: Option<u64>,
    reported: Option<Mark>,
    listed: Option<Mark>,
    requests: HashSet<RequestLink>,
}

impl ActiveTurn {
    fn continues(&self, earlier: &Self) -> bool {
        let waiting = |work: &Self| {
            work.reported == Some(Mark::Waiting) || work.listed == Some(Mark::Waiting) || !work.requests.is_empty()
        };
        (!waiting(self) || waiting(earlier))
            && self.turn.zip(earlier.turn).is_none_or(|(a, b)| a == b)
            && self.requests.is_subset(&earlier.requests)
    }
}

fn active_turns(state: &AgentState, asks: &super::Asks) -> HashMap<String, ActiveTurn> {
    let mut active = HashMap::<String, ActiveTurn>::new();
    let watched = state.watched_threads();
    if let Some((working, waiting)) = watched {
        for thread in working {
            active.entry(thread.clone()).or_default().reported = Some(Mark::Working);
        }
        for thread in waiting {
            active.entry(thread.clone()).or_default().reported = Some(Mark::Waiting);
        }
    }
    for t in state
        .threads()
        .iter()
        .filter(|t| !t.archived && (t.working || t.waiting))
    {
        let entry = active.entry(t.thread.clone()).or_default();
        entry.turn = Some(t.turns);
        entry.listed = Some(if t.waiting { Mark::Waiting } else { Mark::Working });
        if watched.is_none() {
            entry.reported = entry.listed;
        }
        if t.waiting {
            entry.requests = t.pending.iter().map(|r| r.link.clone()).collect();
        }
    }
    if let Some(thread) = state.thread()
        && (state.current_turn().is_some() || state.waiting())
    {
        let work = active.entry(thread.to_owned()).or_default();
        let latest = state.turns().last().map(|turn| turn.turn);
        if work.turn <= latest {
            work.turn = state.current_turn().or(latest);
        }
        work.requests
            .extend(asks.thread_queue(state).iter().map(|ask| ask.link(state)));
    }
    active
}

#[derive(Clone, Debug)]
pub(super) struct Origin {
    pub(super) destination: ThreadAction,
    pub(super) place: Option<ReadingPlace>,
    pub(super) input: Option<Box<UnsentThreadDraft>>,
}

impl Origin {
    pub(super) fn target(destination: ThreadAction) -> Self {
        Self {
            destination,
            place: None,
            input: None,
        }
    }
}

#[derive(Debug)]
pub(super) enum Visit {
    Activity(Origin),
    Decision {
        origin: Origin,
        link: DecisionLink,
    },
    Goals {
        origin: Origin,
        previous: Option<Box<Visit>>,
        place: Box<super::GoalPlace>,
        request: Option<super::asks::RequestPlace>,
        returning: Option<u64>,
        detail: bool,
    },
    Search {
        origin: Origin,
        previous: Option<Box<Visit>>,
        request: Option<super::asks::RequestPlace>,
        returning: Option<u64>,
    },
}

impl Visit {
    pub(super) fn draft_mut(&mut self) -> Option<&mut UnsentThreadDraft> {
        let mut visit = self;
        loop {
            let (origin, previous) = match visit {
                Self::Search { origin, previous, .. } | Self::Goals { origin, previous, .. } => (origin, previous),
                Self::Decision { origin, .. } | Self::Activity(origin) => return origin.input.as_deref_mut(),
            };
            if origin.input.is_some() {
                return origin.input.as_deref_mut();
            }
            visit = previous.as_deref_mut()?;
        }
    }

    pub(super) fn first_origin(&self) -> &Origin {
        let mut visit = self;
        while let Self::Search {
            previous: Some(previous),
            ..
        }
        | Self::Goals {
            previous: Some(previous),
            ..
        } = visit
        {
            visit = previous;
        }
        visit.origin()
    }

    pub(super) fn origin(&self) -> &Origin {
        match self {
            Self::Activity(origin)
            | Self::Decision { origin, .. }
            | Self::Goals { origin, .. }
            | Self::Search { origin, .. } => origin,
        }
    }
}

#[derive(Debug)]
pub(super) struct ThreadsInHand {
    pub(super) conversation: Option<(String, String)>,
    pub(super) organization: super::organization::Organization,
    pub(super) child: super::child::OpenChild,
    pub(super) forks: super::forks::Forks,
    pub(super) launch: super::launch::Launch,
    pub(super) history: super::types::DrawerHistory,
    pub(super) opening_request: Option<DecisionLink>,
    pub(super) before_visit: Option<Visit>,
    pub(super) before_list: Option<Origin>,
    pub(super) covered: bool,
    delete_target: Option<(String, bool)>,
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
    drawer_thread: Option<String>,
    finished_away: HashMap<String, FinishedTurn>,
    pub(super) result_revision: u64,
    active: HashMap<String, ActiveTurn>,
    task_decisions: HashSet<DecisionLink>,
    pub(super) live_revision: u64,
    pub(super) stopping: HashSet<String>,
    awaiting_summary: bool,
}

impl ThreadsInHand {
    pub(super) fn new() -> Self {
        Self {
            conversation: None,
            organization: Default::default(),
            child: Default::default(),
            forks: Default::default(),
            launch: Default::default(),
            history: Default::default(),
            opening_request: None,
            before_visit: None,
            before_list: None,
            covered: false,
            delete_target: None,
            copying: HashSet::new(),
            kept_unread: None,
            opened: None,
            seen_sent: None,
            drawer_thread: None,
            finished_away: HashMap::new(),
            result_revision: 0,
            active: HashMap::new(),
            task_decisions: HashSet::new(),
            live_revision: 0,
            stopping: HashSet::new(),
            awaiting_summary: false,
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
        self.delete_target.is_some()
    }

    pub(super) fn delete_target(&self) -> Option<&String> {
        self.delete_target.as_ref().map(|(id, _)| id)
    }

    pub(super) fn deleting_moved_archive(&self) -> bool {
        self.delete_target.as_ref().is_some_and(|(_, moved)| *moved)
    }

    pub(super) fn on_event(&mut self, event: &AgentEvent, effects: &mut Vec<AgentEffect>) {
        self.forks.on_event(event, effects);
        self.launch.on_event(event);
        let left = |target: &String| match event {
            AgentEvent::Disconnected | AgentEvent::Connected { .. } => true,
            AgentEvent::Lifecycle { thread, .. } => thread == target,
            AgentEvent::Threads { threads, .. } => !threads.iter().any(|t| t.thread == *target && !t.archived),
            AgentEvent::ThreadChanges { threads, removed, .. } => {
                removed.contains(target) || threads.iter().any(|t| t.thread == *target && t.archived)
            }
            _ => false,
        };
        if self.delete_target().is_some_and(left) {
            self.cancel_delete();
        }
        self.copying.retain(|thread| !left(thread));
        if let AgentEvent::RowRefused { thread, .. } = event {
            self.copying.remove(thread);
        }
        match event {
            AgentEvent::Error {
                code, request: None, ..
            } if matches!(
                code,
                ErrorCode::StorageError | ErrorCode::NoThread | ErrorCode::Refused | ErrorCode::Error
            ) || code.as_str() == DISCONNECTED =>
            {
                self.stopping.clear();
            }
            AgentEvent::Sent { thread, .. } => {
                self.stopping.remove(thread);
            }
            _ => {}
        }
        // Re-announce seen state across reconnects in case the prior command was lost.
        if matches!(event, AgentEvent::Connected { .. } | AgentEvent::Disconnected) {
            self.seen_sent = None;
            self.drawer_thread = None;
            self.clear_results();
            self.stopping.clear();
            self.active.clear();
            self.live_revision += 1;
            self.awaiting_summary = false;
        }
        if let AgentEvent::Lifecycle { thread, .. } = event
            && self.finished_away.remove(thread).is_some()
        {
            self.result_revision += 1;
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

    pub(super) fn stop_all(&mut self) {
        self.stopping.extend(self.active.keys().cloned());
        self.live_revision += 1;
    }

    pub(super) fn stop<'a>(
        &mut self,
        state: &'a AgentState,
        thread: &'a str,
        turn: Option<u64>,
        include_children: bool,
    ) -> Vec<&'a str> {
        let mut owners = vec![thread];
        if self
            .active
            .get(thread)
            .is_some_and(|work| turn.zip(work.turn).is_none_or(|(a, b)| a == b))
        {
            self.stopping.insert(thread.to_owned());
        }
        if include_children {
            let attachments = Attachments::of(state.threads());
            for child in state.threads() {
                if self.active.contains_key(&child.thread) && attachments.is_under(child, thread) {
                    self.stopping.insert(child.thread.clone());
                    owners.push(child.thread.as_str());
                }
            }
        }
        self.live_revision += 1;
        owners
    }

    pub(super) fn all_stopping(&self) -> bool {
        let mut reported = self
            .active
            .iter()
            .filter(|(_, work)| work.reported.is_some())
            .peekable();
        reported.peek().is_some() && reported.all(|(id, _)| self.stopping.contains(id))
    }

    fn marked(&self, id: &str, work: &ActiveTurn, mark: Mark) -> bool {
        work.reported == Some(mark)
            && work.listed == Some(mark)
            && (mark == Mark::Waiting || !self.stopping.contains(id))
    }

    pub(super) fn has_marked_threads(&self, mark: Mark) -> bool {
        self.active.iter().any(|(id, work)| self.marked(id, work, mark))
    }

    pub(super) fn marked_threads<'a>(&'a self, state: &'a AgentState) -> impl Iterator<Item = &'a ThreadSummary> {
        state.threads().iter().filter(move |t| {
            let mark = if t.waiting { Mark::Waiting } else { Mark::Working };
            self.active
                .get(&t.thread)
                .is_some_and(|work| self.marked(&t.thread, work, mark))
        })
    }

    pub(super) fn update_activity(&mut self, state: &AgentState, asks: &super::Asks) {
        let active = active_turns(state, asks);
        let decisions = state
            .threads()
            .iter()
            .filter(|t| !t.archived && (t.waiting || t.result_on_hold))
            .flat_map(|t| &t.decisions)
            .filter(|d| d.link.target.group().is_some())
            .map(|d| d.link.clone())
            .collect::<HashSet<_>>();
        if active == self.active && decisions == self.task_decisions {
            return;
        }
        self.task_decisions = decisions;
        let awaiting = active.values().any(|t| t.listed.is_some());
        if self.awaiting_summary != awaiting {
            self.awaiting_summary = awaiting;
            self.result_revision += 1;
        }
        self.stopping.retain(|id| {
            active
                .get(id)
                .zip(self.active.get(id))
                .is_some_and(|(current, old)| current.continues(old))
        });
        self.active = active;
        self.live_revision += 1;
    }

    pub(super) fn clear_results(&mut self) {
        if !self.finished_away.is_empty() {
            self.finished_away.clear();
            self.result_revision += 1;
        }
    }

    pub(super) fn finished_away<'a>(&'a self, state: &'a AgentState) -> impl Iterator<Item = &'a ThreadSummary> {
        state
            .threads()
            .iter()
            .filter(move |t| !self.awaiting_summary && self.finished_away.contains_key(&t.thread))
    }

    pub(super) fn results_empty(&self) -> bool {
        self.finished_away.is_empty()
    }

    pub(super) fn update_results(&mut self, state: &AgentState, event: &AgentEvent) {
        let (rows, removed, finished) = match event {
            AgentEvent::Threads { threads, finished } => (threads, None, *finished),
            AgentEvent::ThreadChanges {
                threads,
                removed,
                finished,
            } => (threads, Some(removed), *finished),
            _ => return,
        };
        let mut updates: HashMap<_, _> = rows.iter().map(|t| (t.thread.as_str(), t)).collect();
        let before = self.finished_away.len();
        let mut changed = false;
        self.finished_away.retain(|id, result| {
            let Some(t) = updates.get(id.as_str()) else {
                return removed.is_some_and(|ids| !ids.contains(id));
            };
            let Some(next) = FinishedTurn::of(t).filter(|next| next.turn == result.turn) else {
                return false;
            };
            changed |= next != *result;
            *result = next;
            true
        });
        changed |= self.finished_away.len() != before;
        for old in state.threads() {
            let Some(t) = updates.remove(old.thread.as_str()) else {
                continue;
            };
            if t.turns >= old.turns
                && (old.working || old.waiting || finished && t.turns > old.turns)
                && let Some(result) = FinishedTurn::of(t)
            {
                self.finished_away.insert(t.thread.clone(), result);
                changed = true;
            }
        }
        if finished && removed.is_some() {
            for t in updates.values() {
                if t.unread
                    && let Some(result) = FinishedTurn::of(t)
                {
                    self.finished_away.insert(t.thread.clone(), result);
                    changed = true;
                }
            }
        }
        if changed {
            self.result_revision += 1;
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
        if !state.configured() || !state.connected() {
            return;
        }
        let shown = drawer_up.then(|| self.visible_thread(state)).flatten();
        if self.drawer_thread.as_deref() != shown {
            self.drawer_thread = shown.map(str::to_owned);
            effects.push(AgentEffect::SendLeverCommand(AgentCommand::DrawerThread(
                self.drawer_thread.clone(),
            )));
        }
        let Some(thread) = shown.filter(|&t| self.kept_unread.as_deref() != Some(t)) else {
            return;
        };
        if !unread(thread, state.threads()) || self.seen_sent.as_deref() == Some(thread) {
            return;
        }
        self.seen_sent = Some(thread.to_owned());
        effects.push(AgentEffect::SendLeverCommand(AgentCommand::MarkUnread {
            thread: thread.to_owned(),
            unread: false,
        }));
    }

    /// The thread the person is looking at: the one in front, once Lever
    /// has given it. A thread still being opened has not been shown, one
    /// that could not be opened never is, and one the person marked unread
    /// while it was in front stays unread until they leave it.
    pub(super) fn looked_at<'a>(&self, state: &'a AgentState) -> Option<&'a str> {
        self.visible_thread(state)
            .filter(|&t| self.kept_unread.as_deref() != Some(t))
    }

    fn visible_thread<'a>(&self, state: &'a AgentState) -> Option<&'a str> {
        let thread = state.thread()?;
        // The question before a delete takes the thread's place on screen.
        (!state.list_view()
            && !self.covered
            && self.opening_request.is_none()
            && !self.confirm_delete()
            && self.has_opened(thread))
        .then_some(thread)
    }

    pub(super) fn has_opened(&self, thread: &str) -> bool {
        self.opened.as_deref() == Some(thread)
    }

    pub(super) fn cancel_delete(&mut self) {
        self.delete_target = None;
    }

    pub(super) fn conversation_for(&self, id: &str) -> Option<String> {
        self.conversation
            .as_ref()
            .filter(|(target, _)| target == id)
            .map(|(_, project)| project.clone())
    }

    pub(super) fn leave_thread(&mut self) {
        self.conversation = None;
        self.covered = false;
        self.before_visit = None;
        self.before_list = None;
        self.opening_request = None;
        self.child.clear();
        self.kept_unread = None;
        self.cancel_delete();
    }

    pub(super) fn wait_until_opened(&mut self) {
        self.opened = None;
    }

    pub(super) fn ask_delete(&mut self, target: String, moved_archive: bool) {
        self.delete_target = Some((target, moved_archive));
    }

    pub(super) fn keep_unread(&mut self, thread: String) {
        self.kept_unread = Some(thread);
    }

    pub(super) fn copy_asked(&mut self, thread: String) {
        self.copying.insert(thread);
    }
}
