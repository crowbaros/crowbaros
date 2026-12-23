use super::super::turns::ThreadRead;
use super::super::wire::{Broadcast, request_event, store_failed};
use super::{Recorded, Recorder};
use crate::log::Log;
use crate::store::{HistoryAccess, RequestRecord, ThreadPlace};
use crowbar_protocol::lever::{ThreadChoice, ThreadRequest};

fn chosen(choice: ThreadChoice) -> ThreadRequest {
    ThreadRequest {
        chosen: Some(choice),
        ..ThreadRequest::default()
    }
}

impl Recorded<'_> {
    fn place_of(&self, thread: &str) -> Option<(String, Option<String>, ThreadPlace)> {
        self.store.thread_place(thread).ok().flatten()
    }

    fn ordinary_thread(&self, thread: &str) -> bool {
        self.agent_history_access(thread, thread).is_some()
            && self
                .side_origin(thread)
                .is_ok_and(|side| side.is_none_or(|side| side.independent))
    }

    pub(in crate::service) fn may_ask_for_threads(&self, thread: &str, turn: u64) -> bool {
        self.turns
            .working_turn(thread)
            .is_some_and(|active| active.turn == turn && active.from_person && active.stop_asked.is_none())
            && self.ordinary_thread(thread)
    }

    pub(in crate::service) fn choosable_thread(
        &self,
        asking: &str,
        target: &str,
        request: &str,
    ) -> Option<(ThreadChoice, ThreadRead)> {
        if asking == target || !self.ordinary_thread(target) {
            return None;
        }
        let (title, project, to) = self.place_of(target)?;
        let choice = ThreadChoice {
            thread: target.to_owned(),
            title: crate::fulcrum::strip_share_fences(&title),
            project,
        };
        let read = ThreadRead {
            request: request.to_owned(),
            asking: asking.to_owned(),
            target: target.to_owned(),
            from: self.place_of(asking)?.2,
            to,
        };
        Some((choice, read))
    }

    fn read_stands(&self, read: &ThreadRead) -> bool {
        self.turns
            .working_turn(&read.asking)
            .is_some_and(|active| active.stop_asked.is_none())
            && [(&read.asking, &read.from), (&read.target, &read.to)]
                .into_iter()
                .all(|(thread, place)| {
                    self.ordinary_thread(thread)
                        && self.place_of(thread).is_some_and(|(_, _, now)| place.still_holds(&now))
                })
    }

    fn chose_to_read(&self, asking: &str, turn: u64, target: &str) -> bool {
        self.turns
            .working_turn(asking)
            .filter(|active| active.turn == turn)
            .is_some_and(|active| {
                active
                    .reads
                    .iter()
                    .any(|read| read.target == target && self.read_stands(read))
            })
    }

    pub(in crate::service) fn read_thread_mcp(
        &self,
        caller: &str,
        turn: u64,
        arguments: &serde_json::Value,
    ) -> Result<String, String> {
        crate::thread_read::read_thread(
            self.store,
            caller,
            arguments,
            crate::thread_read::MAX_THREAD_READ_BYTES,
            |from, to| {
                self.agent_history_access(from, to)
                    .or_else(|| self.chose_to_read(from, turn, to).then_some(HistoryAccess::Chosen))
            },
        )
    }

    pub(in crate::service) fn request_readable(&self, thread: &str, turn: u64, request: &str) -> bool {
        self.turns
            .working_turn(thread)
            .is_some_and(|active| active.turn == turn && active.reads.iter().any(|read| read.request == request))
    }

    pub(in crate::service) fn lost_reads(&self) -> Vec<(String, String)> {
        self.turns
            .working_turns()
            .flat_map(|(_, active)| &active.reads)
            .filter(|read| !self.read_stands(read))
            .map(|read| (read.asking.clone(), read.target.clone()))
            .collect()
    }
}

impl Recorder<'_> {
    pub(in crate::service) fn choose_thread(&mut self, request: &str, choice: ThreadChoice, log: &mut Log) -> bool {
        if let Err(err) = self.store.set_thread_choice(request, &choice) {
            store_failed(log, &err);
            return false;
        }
        if let Some(waiting) = self.turns.waiting_request_mut(request) {
            waiting.record.choice = Some(chosen(choice));
        }
        true
    }

    pub(super) fn mark_readable(&self, thread: &str, turn: u64, record: &mut RequestRecord) {
        let readable = Recorded::new(self.store, self.journal, self.turns).request_readable(thread, turn, &record.id);
        if let Some(choice) = &mut record.choice {
            choice.readable = readable;
        }
    }

    pub(in crate::service) fn allow_read(&mut self, read: ThreadRead) {
        if let Some(active) = self.turns.working_turn_mut(&read.asking) {
            active.reads.push(read);
        }
    }

    pub(in crate::service) fn take_back(&mut self, thread: &str, request: &str) -> Vec<Broadcast> {
        let target = self.turns.working_turn_mut(thread).and_then(|active| {
            let read = active.reads.iter().find(|read| read.request == request)?;
            Some(read.target.clone())
        });
        target.map_or_else(Vec::new, |target| self.end_reads(thread, &target))
    }

    pub(in crate::service) fn end_reads(&mut self, thread: &str, target: &str) -> Vec<Broadcast> {
        let Some(active) = self.turns.working_turn_mut(thread) else {
            return Vec::new();
        };
        let ended: Vec<_> = active.reads.extract_if(.., |read| read.target == target).collect();
        ended
            .iter()
            .filter_map(|read| {
                let found = self.store.requests_of(thread, Some(&read.request)).ok()?;
                let (turn, record) = found.into_iter().next()?;
                Some(Broadcast {
                    thread_id: thread.to_owned(),
                    message: request_event(thread, turn, &record),
                })
            })
            .collect()
    }
}
