use super::{Broadcast, TurnTracker};
use crate::store::ThreadPlace;
use crowbar_protocol::lever::{HistoryCursor, HistoryMatch};
use std::collections::{HashMap, HashSet, VecDeque};

pub(in crate::service) type SearchHits = Vec<(HistoryCursor, HistoryMatch)>;

pub(in crate::service) enum SearchPage {
    More(HistoryCursor, SearchHits),
    Ready(String, Vec<Broadcast>),
}

#[derive(Clone, PartialEq, Eq)]
pub(in crate::service) struct SearchRecipient {
    pub(in crate::service) session: String,
    pub(in crate::service) full: bool,
    pub(in crate::service) mode: String,
    pub(in crate::service) harness: String,
    pub(in crate::service) selected_model: Option<String>,
    pub(in crate::service) reported_model: Option<String>,
    pub(in crate::service) place: ThreadPlace,
}

pub(in crate::service) struct SearchAccess {
    recipient: SearchRecipient,
    allowed: bool,
    found: HashMap<String, ThreadPlace>,
    opened: HashSet<String>,
    withdrawn: HashSet<String>,
    cursors: VecDeque<(String, String, HistoryCursor)>,
}

impl TurnTracker {
    pub(in crate::service) fn search_access(&self, thread: &str, turn: u64) -> Option<&SearchAccess> {
        self.working_turn(thread)
            .filter(|active| active.turn == turn && active.stop_asked.is_none())?
            .search
            .as_deref()
    }

    pub(in crate::service) fn start_search(
        &mut self,
        thread: &str,
        turn: u64,
        recipient: &SearchRecipient,
        allowed: bool,
    ) -> Option<Vec<String>> {
        let active = self
            .working_turn_mut(thread)
            .filter(|active| active.turn == turn && active.stop_asked.is_none())?;
        let access = active
            .search
            .get_or_insert_with(|| SearchAccess::decision(recipient.clone(), allowed));
        if !allowed || !access.allows(recipient) {
            return None;
        }
        let mut excluded = access.withdrawn.iter().cloned().collect::<Vec<_>>();
        excluded.extend(self.unavailable_history().into_iter().map(str::to_owned));
        Some(excluded)
    }
}

impl SearchAccess {
    fn decision(recipient: SearchRecipient, allowed: bool) -> Box<Self> {
        Box::new(Self {
            recipient,
            allowed,
            found: HashMap::new(),
            opened: HashSet::new(),
            withdrawn: HashSet::new(),
            cursors: VecDeque::new(),
        })
    }

    pub(in crate::service) fn allows(&self, recipient: &SearchRecipient) -> bool {
        self.allowed && self.recipient == *recipient
    }

    pub(in crate::service) fn cursor(&self, text: &str, token: &str) -> Option<HistoryCursor> {
        self.cursors
            .iter()
            .find_map(|(id, query, at)| (id == token && query == text).then_some(*at))
    }

    pub(in crate::service) fn delivered(
        &mut self,
        found: Vec<(String, ThreadPlace)>,
        next: Option<(String, String, HistoryCursor)>,
    ) {
        self.found.extend(found);
        if let Some(next) = next {
            self.cursors.push_front(next);
            self.cursors.truncate(32);
        }
    }

    pub(in crate::service) fn withheld(&self, thread: &str) -> bool {
        self.withdrawn.contains(thread)
    }

    pub(in crate::service) fn found(&self, thread: &str, place: &ThreadPlace) -> bool {
        self.found.get(thread).is_some_and(|found| found.still_holds(place))
    }

    pub(in crate::service) fn opened(&self, thread: &str) -> bool {
        self.opened.contains(thread)
    }

    pub(in crate::service) fn record_read(&mut self, thread: &str) {
        self.opened.insert(thread.to_owned());
    }

    pub(in crate::service) fn revoke(&mut self, thread: &str) {
        self.found.remove(thread);
        self.withdrawn.insert(thread.to_owned());
    }
}
