use super::{AssignmentCheck, PendingProject, ProjectCheck, Service};
use crate::log::{Event, Log};
use crate::observation::Observation;
use crate::project::ProjectError;
use crate::project::actions::CopySetup;
use crate::service::decode::MainCaller;
use crate::service::journal::UNSAVED_RETRY;
use crate::service::wire::{Broadcast, PeerReply, error_reply, mcp_result, note_wire};
use crate::store::{DelegateGroup, NoteRecord};
use crowbar_protocol::lever::{ErrorCode, Event as WireEvent, ProjectCopy};
use std::collections::BTreeMap;
use std::time::Duration;

const STOPPED: &str = "The work was stopped before it began. No task was given and the project was left as it is.";

#[derive(Clone, PartialEq, Eq)]
pub(in crate::service) struct RequestKey {
    thread: String,
    turn: u64,
    key: String,
}

impl RequestKey {
    pub(in crate::service) fn of(group: &DelegateGroup) -> Self {
        Self {
            thread: group.thread.clone(),
            turn: group.turn,
            key: group.key.clone(),
        }
    }

    fn is(&self, group: &DelegateGroup) -> bool {
        self.thread == group.thread && self.turn == group.turn && self.key == group.key
    }
}

#[derive(Clone)]
pub(in crate::service) enum Slot {
    Ordered(String),
    Made(Box<ProjectCopy>, Option<Observation>),
    Updated(std::sync::Arc<crate::project::copies::Review>),
    Failed(ProjectError),
}

pub(in crate::service) struct Preparing {
    request: RequestKey,
    goal: Option<String>,
    digest: String,
    peer: u64,
    peer_gone: bool,
    caller: Option<Box<MainCaller>>,
    places: usize,
    shared: Vec<String>,
    slots: BTreeMap<usize, Slot>,
    check: Option<Box<AssignmentCheck>>,
    note: Option<NoteRecord>,
}

pub(in crate::service) struct StartCopy {
    pub(in crate::service) task: String,
    pub(in crate::service) folder: String,
    pub(in crate::service) others_wrote: bool,
    pub(in crate::service) for_free_parent: bool,
    pub(in crate::service) slot: Slot,
}

impl StartCopy {
    pub(in crate::service) fn made(&self) -> Option<&ProjectCopy> {
        match &self.slot {
            Slot::Made(copy, _) => Some(copy),
            _ => None,
        }
    }
}

impl Preparing {
    pub(in crate::service) fn new(
        peer: u64,
        check: AssignmentCheck,
        digest: String,
        (places, shared): (usize, Vec<String>),
        slots: BTreeMap<usize, Slot>,
    ) -> Self {
        Self {
            request: RequestKey::of(&check.request),
            goal: check.request.goal.as_ref().map(|target| target.goal.clone()),
            digest,
            peer,
            peer_gone: false,
            caller: check.caller.clone(),
            places,
            shared,
            slots,
            check: Some(Box::new(check)),
            note: None,
        }
    }

    pub(in crate::service) fn tell(&mut self, text: String) -> Broadcast {
        let note = NoteRecord {
            id: format!("note-{}", crate::sys::random_hex(6)),
            text,
            told: None,
            progress: true,
        };
        let told = note_wire(&note);
        self.note = Some(note);
        let RequestKey { thread, turn, .. } = self.request.clone();
        Broadcast {
            thread_id: thread.clone(),
            message: WireEvent::Note {
                thread,
                turn,
                note: told,
            }
            .into(),
        }
    }

    fn over(self) -> (Option<Broadcast>, impl Iterator<Item = Slot>) {
        let RequestKey { thread, turn, .. } = self.request;
        let gone = self.note.map(|note| Broadcast {
            thread_id: thread.clone(),
            message: WireEvent::NoteGone {
                thread,
                turn,
                note: note.id,
            }
            .into(),
        });
        (gone, self.slots.into_values())
    }

    fn ordered(&self, key: &str) -> bool {
        self.slots
            .values()
            .any(|slot| matches!(slot, Slot::Ordered(ordered) if ordered == key))
    }

    fn settled(&self) -> bool {
        !self.slots.values().any(|slot| matches!(slot, Slot::Ordered(_)))
    }

    fn made(&self) -> impl Iterator<Item = &ProjectCopy> {
        self.slots.values().filter_map(|slot| match slot {
            Slot::Made(copy, _) => Some(&**copy),
            _ => None,
        })
    }

    pub(in crate::service::instances) fn forget(&mut self, peer: u64) {
        self.peer_gone |= self.peer == peer;
    }

    fn answer(&self, refusal: &str) -> Option<PeerReply> {
        let message = if self.caller.is_some() {
            mcp_result(false, refusal.into(), None)
        } else {
            error_reply(ErrorCode::Refused, refusal)
        };
        (!self.peer_gone).then_some(PeerReply {
            peer_id: self.peer,
            message,
            subscribe: None,
        })
    }
}

impl Service {
    pub(in crate::service) fn prepare(&mut self, entry: Preparing) {
        self.instances.preparing.push(entry);
    }

    pub(in crate::service) fn prepare_more(
        &mut self,
        peer: u64,
        check: AssignmentCheck,
        digest: &str,
        slots: BTreeMap<usize, Slot>,
    ) -> bool {
        let current = self.instances.preparing.iter_mut().find(|entry| {
            !entry.peer_gone
                && entry.peer == peer
                && entry.request.is(&check.request)
                && entry.digest == digest
                && entry.check.is_none()
                && slots.keys().all(|member| !entry.slots.contains_key(member))
        });
        let Some(entry) = current else {
            self.drop_copies(slots.into_values());
            return false;
        };
        entry.slots.extend(slots);
        entry.check = Some(Box::new(check));
        true
    }

    fn listened_to(&self) -> impl Iterator<Item = &Preparing> {
        self.instances.preparing.iter().filter(|entry| !entry.peer_gone)
    }

    fn preparing(&self, group: &DelegateGroup) -> Option<&Preparing> {
        self.listened_to().find(|entry| entry.request.is(group))
    }

    pub(in crate::service) fn is_preparing(&self, group: &DelegateGroup) -> bool {
        self.preparing(group).is_some()
    }

    pub(in crate::service) fn prepares_the_same(&self, group: &DelegateGroup) -> Result<Option<bool>, String> {
        self.preparing(group)
            .map(|entry| Ok(entry.digest == group.digest()?))
            .transpose()
    }

    pub(in crate::service) fn slot(&self, group: &DelegateGroup, member: usize) -> Option<&Slot> {
        self.preparing(group)?.slots.get(&member)
    }

    pub(in crate::service) fn places_held(&self, except: Option<&DelegateGroup>) -> Vec<(&str, usize)> {
        self.listened_to()
            .filter(|entry| !except.is_some_and(|group| entry.request.is(group)))
            .map(|entry| (entry.request.thread.as_str(), entry.places))
            .collect()
    }

    pub(in crate::service) fn files_of_work_being_prepared(&self) -> impl Iterator<Item = &str> {
        self.listened_to().flat_map(|entry| &entry.shared).map(String::as_str)
    }

    pub(super) fn preparing_groups(&self) -> impl Iterator<Item = &DelegateGroup> {
        self.listened_to()
            .filter_map(|entry| entry.check.as_ref().map(|check| check.request.as_ref()))
    }

    pub(in crate::service) fn prepares_another(&self, thread: &str, turn: u64, key: &str) -> bool {
        self.listened_to()
            .any(|Preparing { request, .. }| request.thread == thread && request.turn == turn && request.key != key)
    }

    pub(super) fn update_is_wanted(&self, key: &str) -> bool {
        self.instances
            .preparing
            .iter()
            .any(|entry| entry.ordered(key) && !self.preparing_is_over(entry))
    }

    pub(super) fn saved_copy_is_wanted(&self, parent: &str, key: &str) -> bool {
        self.instances
            .preparing
            .iter()
            .any(|entry| entry.request.thread == parent && entry.ordered(key) && !self.preparing_is_over(entry))
            || self.instances.start_copies.iter().any(|start| {
                matches!(&start.slot, Slot::Ordered(ordered) if ordered == key)
                    && matches!(self.recorded().due_task(&start.task), Ok(Some(task)) if task.parent == parent)
            })
    }

    pub(super) fn made_for_tasks(&self) -> impl Iterator<Item = &ProjectCopy> {
        self.instances
            .preparing
            .iter()
            .flat_map(Preparing::made)
            .chain(self.instances.start_copies.iter().filter_map(StartCopy::made))
            .chain(self.instances.unused_copies.iter())
    }

    pub(in crate::service) fn task_copy_ended(&mut self, key: &str, result: Result<Slot, ProjectError>, log: &mut Log) {
        let starts = self.instances.start_copies.iter_mut().map(|copy| &mut copy.slot);
        let requests = self.instances.preparing.iter_mut();
        let mut slots = requests.flat_map(|entry| entry.slots.values_mut()).chain(starts);
        let slot = slots.find(|slot| matches!(slot, Slot::Ordered(ordered) if ordered == key));
        match (slot, result) {
            (Some(slot), Ok(done)) => *slot = done,
            (Some(slot), Err(error)) => {
                *slot = Slot::Failed(error);
                let _ = log.write(Event::Error, &format!("copy {key} for a delegate was not made"));
            }
            (None, Ok(Slot::Made(copy, _))) => self.instances.unused_copies.push(copy),
            (None, _) => {}
        }
    }

    pub(in crate::service) fn end_prepared(&mut self, request: &RequestKey) {
        let ended = self
            .instances
            .preparing
            .extract_if(.., |entry| !entry.peer_gone && entry.request == *request);
        let ended: Vec<_> = ended.collect();
        for entry in ended {
            self.let_go(entry);
        }
    }

    pub(in crate::service) fn prepare_start(&mut self, copy: StartCopy) {
        self.instances.start_copies.push(copy);
    }

    pub(in crate::service) fn start_copy_of(&self, task: &str) -> Option<&StartCopy> {
        self.instances.start_copies.iter().find(|copy| copy.task == task)
    }

    pub(in crate::service) fn end_start_copies(&mut self, over: impl Fn(&str) -> bool) {
        let ended = self.instances.start_copies.extract_if(.., |copy| over(&copy.task));
        let ended: Vec<_> = ended.collect();
        if ended.is_empty() {
            return;
        }
        for pending in &mut self.instances.projects {
            pending.request.take_if(|(_, check)| {
                matches!(check, ProjectCheck::StartTask(start) if start.copy.is_some() && over(&start.task))
            });
        }
        self.drop_copies(ended.into_iter().map(|copy| copy.slot));
    }

    pub(in crate::service) fn notes_of_copies(&self, thread: &str, turn: u64) -> impl Iterator<Item = NoteRecord> {
        self.listened_to()
            .filter(move |entry| entry.request.thread == thread && entry.request.turn == turn)
            .filter_map(|entry| entry.note.clone())
    }

    fn let_go(&mut self, entry: Preparing) {
        let (gone, slots) = entry.over();
        self.defer_broadcasts(gone);
        self.drop_copies(slots);
    }

    fn drop_copies(&mut self, slots: impl IntoIterator<Item = Slot>) {
        for slot in slots {
            match slot {
                Slot::Ordered(key) => self.cancel_task_copy(&key),
                Slot::Made(copy, _) if !matches!(self.recorded().copy_setup(&copy), Ok(Some(CopySetup::Used))) => {
                    self.instances.unused_copies.push(copy);
                }
                Slot::Made(..) | Slot::Failed(_) | Slot::Updated(_) => {}
            }
        }
    }

    fn end_preparing(&mut self, over: impl Fn(&Self, &Preparing) -> bool) {
        let (over, kept) = std::mem::take(&mut self.instances.preparing)
            .into_iter()
            .partition::<Vec<_>, _>(|entry| over(self, entry));
        self.instances.preparing = kept;
        for entry in over {
            for pending in &mut self.instances.projects {
                pending.request.take_if(|(peer, check)| {
                    *peer == Some(entry.peer)
                        && matches!(check, ProjectCheck::Assign(check) if check.prepared && entry.request.is(&check.request))
                });
            }
            self.reply_later_all(entry.answer(STOPPED));
            self.let_go(entry);
        }
    }

    pub(super) fn cancel_preparing(&mut self, thread: Option<&str>, turn: Option<u64>) {
        self.end_preparing(|_, Preparing { request, .. }| {
            thread.is_none_or(|id| id == request.thread) && turn.is_none_or(|n| n == request.turn)
        });
    }

    pub(in crate::service) fn cancel_goal_checks(&mut self, thread: &str, goal: &str) {
        self.end_preparing(|_, entry| entry.request.thread == thread && entry.goal.as_deref() == Some(goal));
        let mut replies = Vec::new();
        for pending in &mut self.instances.projects {
            if let Some((Some(peer), ProjectCheck::Assign(check))) = &pending.request
                && check.request.thread == thread
                && check.request.goal.as_ref().is_some_and(|work| work.goal == goal)
            {
                replies.push(PeerReply {
                    peer_id: *peer,
                    message: mcp_result(false, STOPPED.into(), None),
                    subscribe: None,
                });
                pending.request = None;
            }
        }
        self.reply_later_all(replies);
    }

    fn preparing_is_over(&self, entry: &Preparing) -> bool {
        let thread = entry.request.thread.as_str();
        entry.peer_gone
            || match &entry.caller {
                Some(caller) => !caller.valid(self, thread),
                None => {
                    let record = self.recorded();
                    record.being_deleted(thread)
                        || record.stop_pending(Some(thread))
                        || !matches!(record.archived(thread), Ok(false))
                }
            }
    }

    pub(in crate::service) fn next_preparing(&self) -> Option<Duration> {
        let entries = &self.instances.preparing;
        if self.instances.unused_copies.ready() || entries.iter().any(|entry| entry.peer_gone) {
            return Some(Duration::ZERO);
        }
        let waits = |entry: &Preparing| entry.check.is_some() && entry.settled();
        entries.iter().any(waits).then_some(UNSAVED_RETRY)
    }

    pub(in crate::service) fn advance_preparing(&mut self, log: &mut Log) {
        self.end_preparing(Self::preparing_is_over);
        let mut unchecked = Vec::new();
        for at in 0..self.instances.preparing.len() {
            let entry = &self.instances.preparing[at];
            let peer = entry.peer;
            if !entry.settled() || !PendingProject::has_room(&self.instances.projects, Some(peer), false) {
                continue;
            }
            let entry = &mut self.instances.preparing[at];
            let Some(mut check) = entry.check.take() else {
                continue;
            };
            check.prepared = true;
            for copy in entry.made() {
                if !check.copies.iter().any(|known| known.id == copy.id) {
                    check.copies.push(copy.clone());
                }
            }
            check.folders = self.folder_rules(check.folders.cwd);
            let outcome = self.check_project_folders(peer, ProjectCheck::Assign(*check));
            if let Some(refusal) = outcome.reply {
                unchecked.push((at, refusal));
            }
        }
        for (at, refusal) in unchecked.into_iter().rev() {
            let entry = self.instances.preparing.remove(at);
            self.reply_later_all(entry.answer(refusal.refusal_message().unwrap_or(STOPPED)));
            self.let_go(entry);
        }
        self.advance_unused_copies(log);
    }
}
