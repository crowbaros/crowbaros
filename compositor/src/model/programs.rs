use std::collections::{HashSet, VecDeque};

use crate::model::ids::ClientId;

#[derive(Default)]
pub(crate) struct Programs {
    teller: Option<u64>,
    waiting: VecDeque<ClientId>,
    asked: Option<ClientId>,
    person_only: HashSet<ClientId>,
}

impl Programs {
    pub(crate) fn is_person_only(&self, client: ClientId) -> bool {
        self.person_only.contains(&client)
    }

    pub(crate) fn keep_for_the_person(&mut self, client: ClientId) {
        self.person_only.insert(client);
        self.waiting.retain(|waiting| *waiting != client);
    }

    pub(crate) fn ask_about(&mut self, client: ClientId) {
        if !self.is_waiting(client) {
            self.waiting.push_back(client);
        }
    }

    fn is_waiting(&self, client: ClientId) -> bool {
        self.waiting.contains(&client)
    }

    pub(crate) fn has_teller(&mut self, connection: u64) {
        self.ask_again();
        self.teller = Some(connection);
    }

    pub(crate) fn teller_gone(&mut self, connection: u64) {
        if self.teller == Some(connection) {
            self.ask_again();
            self.teller = None;
        }
    }

    fn ask_again(&mut self) {
        if let Some(unanswered) = self.asked.take()
            && !self.is_waiting(unanswered)
        {
            self.waiting.push_front(unanswered);
        }
    }

    pub(crate) fn next_question(&mut self) -> Option<(u64, ClientId)> {
        let teller = self.teller.filter(|_| self.asked.is_none())?;
        self.asked = self.waiting.pop_front();
        Some((teller, self.asked?))
    }

    pub(crate) fn take_asked(&mut self, connection: u64) -> Option<ClientId> {
        self.asked.take_if(|_| self.teller == Some(connection))
    }

    pub(crate) fn forget(&mut self, client: ClientId) {
        self.waiting.retain(|waiting| *waiting != client);
        self.person_only.remove(&client);
    }
}
