mod decisions;
mod links;
mod paired;
mod search;

use super::super::turns::ThreadRead;
use super::super::wire::{Broadcast, request_event, store_failed};
use super::{ReadScope, Recorded, Recorder};
use crate::log::Log;
use crate::project::ProjectError;
use crate::store::{NoteReplay, RequestRecord, ThreadPlace, WaitedTurn};
use crate::thread_read::UNAVAILABLE;
use crowbar_protocol::lever::{ThreadChoice, ThreadRequest, ThreadState, thread_link};

fn chosen(choice: ThreadChoice) -> ThreadRequest {
    ThreadRequest {
        chosen: Some(choice),
        ..ThreadRequest::default()
    }
}

impl Recorded<'_> {
    pub(in crate::service) fn place_of(&self, thread: &str) -> Option<(String, Option<String>, ThreadPlace)> {
        self.store.thread_place(thread).ok().flatten()
    }

    pub(in crate::service) fn ordinary_thread(&self, thread: &str) -> bool {
        self.agent_history_access(thread, thread).is_some()
            && self
                .side_origin(thread)
                .is_ok_and(|side| side.is_none_or(|side| side.independent))
    }

    pub(in crate::service) fn copy_choices(
        &self,
        project: &str,
        points: &[String],
    ) -> Result<Vec<crowbar_protocol::lever::RecoveryChoice>, ProjectError> {
        let mut choices = self.store.copy_choices(project, points)?;
        choices.retain(|choice| choice.point.valid() && self.ordinary_thread(&choice.point.thread));
        for choice in &mut choices {
            let title = crate::fulcrum::strip_share_fences(&choice.title);
            choice.title = crowbar_protocol::lever::MessageSender::title_line(&title);
        }
        Ok(choices)
    }

    pub(in crate::service) fn may_ask_the_person(&self, thread: &str, turn: u64) -> bool {
        self.turns
            .working_turn(thread)
            .is_some_and(|active| active.turn == turn && active.from_person && active.stop_asked.is_none())
            && self.ordinary_thread(thread)
    }

    fn thread_choice(&self, thread: &str) -> Option<(ThreadChoice, ThreadPlace)> {
        if !self.ordinary_thread(thread) {
            return None;
        }
        let (title, project, place) = self.place_of(thread)?;
        let choice = ThreadChoice::new(thread.to_owned(), &crate::fulcrum::strip_share_fences(&title), project);
        Some((choice, place))
    }

    pub(in crate::service) fn choosable_thread(
        &self,
        asking: &str,
        target: &str,
        request: &str,
    ) -> Option<(ThreadChoice, ThreadRead)> {
        if asking == target {
            return None;
        }
        let (choice, to) = self.thread_choice(target)?;
        let read = ThreadRead {
            searched: false,
            request: request.to_owned(),
            asking: asking.to_owned(),
            target: target.to_owned(),
            from: self.place_of(asking)?.2,
            to,
        };
        Some((choice, read))
    }

    fn places_now(&self, read: &ThreadRead) -> Option<[ThreadPlace; 2]> {
        let active = self.turns.working_turn(&read.asking)?;
        if active.stop_asked.is_some() {
            return None;
        }
        let now = |thread: &str, before: &ThreadPlace| {
            let (_, _, now) = self.place_of(thread).filter(|_| self.ordinary_thread(thread))?;
            before.still_holds(&now).then_some(now)
        };
        Some([now(&read.asking, &read.from)?, now(&read.target, &read.to)?])
    }

    fn chose_to_read(&self, asking: &str, turn: u64, target: &str) -> bool {
        self.turns
            .working_turn(asking)
            .filter(|active| active.turn == turn)
            .is_some_and(|active| {
                active
                    .reads
                    .iter()
                    .any(|read| !read.searched && read.target == target && self.places_now(read).is_some())
            })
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
            .filter(|read| self.places_now(read).is_none())
            .map(|read| (read.asking.clone(), read.target.clone()))
            .collect()
    }

    fn newly_placed_reads(&self) -> Vec<(String, String, [ThreadPlace; 2])> {
        self.turns
            .working_turns()
            .flat_map(|(_, active)| &active.reads)
            .filter_map(|read| {
                let now = self.places_now(read)?;
                let changed = now[0] != read.from || now[1] != read.to;
                changed.then(|| (read.asking.clone(), read.request.clone(), now))
            })
            .collect()
    }
}

impl Recorder<'_> {
    pub(in crate::service) fn receive_waited_turn(
        &self,
        caller: &str,
        turn: u64,
        target: &str,
        observed: Option<u64>,
    ) -> Option<(WaitedTurn, String)> {
        self.store
            .replay_notes(caller, turn, || {
                let mut result = self.store.waited_turn(target, observed).map_err(|_| UNAVAILABLE)?;
                let link =
                    thread_link(target, &crate::fulcrum::strip_share_fences(&result.title)).ok_or(UNAVAILABLE)?;
                if let Some(state) = result.turn.and_then(|n| self.journal.turn_ending(target, n)) {
                    result.state = state.into();
                }
                result.preview = result
                    .preview
                    .filter(|_| result.state == ThreadState::Done)
                    .map(|s| crate::fulcrum::strip_share_fences(&s))
                    .filter(|s| !s.is_empty());
                let mut input = None;
                if let Some(number) = result.turn.filter(|_| result.preview.is_some()) {
                    match self
                        .store
                        .history_replay(target, number, caller, &self.turns.unavailable_history())?
                    {
                        NoteReplay::Withheld => result.preview = None,
                        NoteReplay::Current(source) => input = Some(source),
                        NoteReplay::Ordinary => {}
                    }
                }
                Ok(((result, link), input))
            })
            .ok()
    }

    pub(in crate::service) fn read_thread_mcp(
        &mut self,
        caller: &str,
        turn: u64,
        arguments: &serde_json::Value,
        scope: ReadScope,
    ) -> Result<(String, Vec<Broadcast>), String> {
        let record = Recorded::new(self.store, self.journal, self.turns);
        let access = self
            .turns
            .working_turn(caller)
            .filter(|active| matches!(scope, ReadScope::Searched) && active.turn == turn)
            .and_then(|active| active.search.as_deref());
        let mut receipt = None;
        let text = crate::thread_read::read_thread(
            self.store,
            caller,
            turn,
            &self.turns.unavailable_history(),
            arguments,
            crate::thread_read::MAX_THREAD_READ_BYTES,
            |from, to| {
                let ordinary = record.agent_history_access(from, to).is_some();
                if let Some(access) = access
                    && let Some((choice, place)) = record.thread_choice(to)
                    && access.found(to, &place)
                {
                    let recorded = if ordinary {
                        access.opened(to)
                    } else {
                        self.turns.working_turn(caller).is_some_and(|active| {
                            active
                                .reads
                                .iter()
                                .any(|read| read.searched && read.target == to && record.places_now(read).is_some())
                        })
                    };
                    if !recorded {
                        receipt = Some((choice, place, ordinary));
                    }
                    return true;
                }
                ordinary || !matches!(scope, ReadScope::Ordinary) && record.chose_to_read(from, turn, to)
            },
        )?;
        let mut broadcasts = Vec::new();
        if let Some((choice, to, ordinary)) = receipt {
            let from = record.place_of(caller).ok_or(UNAVAILABLE)?.2;
            let mut record = self
                .store
                .record_search_read(caller, turn, &choice)
                .map_err(|_| UNAVAILABLE)?;
            let search = self
                .turns
                .working_turn_mut(caller)
                .and_then(|active| active.search.as_mut())
                .ok_or(UNAVAILABLE)?;
            search.record_read(&choice.thread);
            if !ordinary {
                self.allow_read(ThreadRead {
                    searched: true,
                    request: record.id.clone(),
                    asking: caller.to_owned(),
                    target: choice.thread,
                    from,
                    to,
                });
                self.mark_readable(caller, turn, &mut record);
            }
            broadcasts.push(Broadcast {
                thread_id: caller.to_owned(),
                message: request_event(caller, turn, &record),
            });
        }
        Ok((text, broadcasts))
    }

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

    pub(in crate::service) fn remember_places(&mut self) {
        let placed = Recorded::new(self.store, self.journal, self.turns).newly_placed_reads();
        for (asking, request, [from, to]) in placed {
            let reads = self.turns.working_turn_mut(&asking).map(|active| &mut active.reads);
            if let Some(read) = reads.and_then(|reads| reads.iter_mut().find(|read| read.request == request)) {
                (read.from, read.to) = (from, to);
            }
        }
    }

    pub(in crate::service) fn take_back(&mut self, thread: &str, request: &str) -> Vec<Broadcast> {
        let target = self.turns.working_turn_mut(thread).and_then(|active| {
            let read = active.reads.iter().find(|read| read.request == request)?;
            if let Some(search) = &mut active.search {
                search.revoke(&read.target);
            }
            Some(read.target.clone())
        });
        target.map_or_else(Vec::new, |target| {
            self.end_matching_reads(thread, |read| read.target == target)
        })
    }

    pub(in crate::service) fn end_reads(&mut self, thread: &str, target: &str) -> Vec<Broadcast> {
        if let Some(search) = self
            .turns
            .working_turn_mut(thread)
            .and_then(|turn| turn.search.as_mut())
        {
            search.forget(target);
        }
        self.end_matching_reads(thread, |read| read.target == target)
    }

    pub(in crate::service) fn end_search(&mut self, thread: &str) -> Vec<Broadcast> {
        if let Some(search) = self
            .turns
            .working_turn_mut(thread)
            .and_then(|turn| turn.search.as_mut())
        {
            search.end();
        }
        self.end_matching_reads(thread, |read| read.searched)
    }

    fn end_matching_reads(&mut self, thread: &str, matches: impl Fn(&ThreadRead) -> bool) -> Vec<Broadcast> {
        let Some(active) = self.turns.working_turn_mut(thread) else {
            return Vec::new();
        };
        let ended: Vec<_> = active.reads.extract_if(.., |read| matches(read)).collect();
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
