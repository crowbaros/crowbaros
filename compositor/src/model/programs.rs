use std::collections::{HashSet, VecDeque};

use crate::model::ids::{ClientId, SurfaceId};

#[derive(Default)]
pub(crate) struct Programs {
    teller: Option<u64>,
    waiting: VecDeque<ClientId>,
    asked: Option<ClientId>,
    person_only: HashSet<ClientId>,
    just_told: Option<(String, SurfaceId)>,
}

impl Programs {
    pub(crate) fn is_person_only(&self, client: ClientId) -> bool {
        self.person_only.contains(&client)
    }

    pub(crate) fn ask_last(&mut self, client: ClientId) {
        self.waiting.push_back(client);
    }

    pub(crate) fn ask_first(&mut self, client: ClientId) {
        self.waiting.retain(|waiting| *waiting != client);
        self.waiting.push_front(client);
    }

    pub(crate) fn is_waiting(&self, client: ClientId) -> bool {
        self.waiting.contains(&client)
    }

    pub(crate) fn take_teller(&mut self, connection: u64) {
        self.teller = Some(connection);
        if let Some(unanswered) = self.asked.take() {
            self.ask_first(unanswered);
        }
    }

    pub(crate) fn next_question(&mut self) -> Option<(u64, ClientId)> {
        let teller = self.teller.filter(|_| self.asked.is_none())?;
        let client = self.waiting.pop_front()?;
        self.asked = Some(client);
        Some((teller, client))
    }

    pub(crate) fn take_asked(&mut self, connection: u64) -> Option<ClientId> {
        self.asked.take_if(|_| self.teller == Some(connection))
    }

    pub(crate) fn keep_for_the_person(&mut self, client: ClientId) {
        self.person_only.insert(client);
    }

    pub(crate) fn forget(&mut self, client: ClientId) {
        self.waiting.retain(|waiting| *waiting != client);
        self.person_only.remove(&client);
    }

    pub(crate) fn set_just_told(&mut self, told: Option<(String, SurfaceId)>) {
        self.just_told = told;
    }

    pub(crate) fn is_just_told(&self, thread: &str, window: SurfaceId) -> bool {
        self.just_told
            .as_ref()
            .is_some_and(|(asker, told)| asker == thread && *told == window)
    }
}
