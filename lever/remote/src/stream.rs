// SPDX-License-Identifier: MIT

use async_channel::{Receiver, Sender};
use crowbar_protocol::remote::{
    Cursor, Features, Frame, decode,
    lever::{Event, QueuedState, Row, Snapshot, State, SubagentItem, Turn},
};
use std::{
    collections::VecDeque,
    io,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

pub(crate) const EVENTS: usize = 512;
const BYTES: usize = 8 * 1024 * 1024;

type Encoded = (Cursor, Arc<str>);

struct History {
    online: bool,
    cursor: Cursor,
    snapshot: Arc<Snapshot>,
    events: VecDeque<Encoded>,
    bytes: usize,
    listeners: Vec<Sender<()>>,
}

#[derive(Clone)]
pub(crate) struct Feed(Arc<Mutex<History>>);

impl Feed {
    fn history(&self) -> MutexGuard<'_, History> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn subscribe(&self) -> Receiver<()> {
        let (sender, receiver) = async_channel::bounded(1);
        let mut history = self.history();
        history.listeners.retain(|listener| !listener.is_closed());
        history.listeners.push(sender);
        receiver
    }

    pub(crate) fn next(&self, after: Option<&Cursor>, features: Features) -> Option<Encoded> {
        let history = self.history();
        if !history.online || after == Some(&history.cursor) {
            return None;
        }
        if let Some(previous) = after
            && let Some(entry) = history.events.iter().find(|(cursor, _)| cursor.follows(previous))
        {
            let entry = entry.clone();
            drop(history);
            return readable(entry, features);
        }
        let cursor = history.cursor.clone();
        let snapshot = Arc::clone(&history.snapshot);
        drop(history);
        let mut frame = Frame::Resync {
            cursor: cursor.clone(),
            snapshot: Arc::unwrap_or_clone(snapshot),
        };
        frame.keep(features);
        Some((cursor, serde_json::to_string(&frame).ok()?.into()))
    }
}

fn readable((cursor, json): Encoded, features: Features) -> Option<Encoded> {
    if features == Features::ALL {
        return Some((cursor, json));
    }
    let mut frame: Frame = decode(json.as_bytes()).ok()?;
    frame.keep(features);
    Some((cursor, serde_json::to_string(&frame).ok()?.into()))
}

impl History {
    fn wake(&mut self) {
        self.listeners
            .retain(|listener| !matches!(listener.try_send(()), Err(async_channel::TrySendError::Closed(()))));
    }

    fn restart(&mut self) -> io::Result<()> {
        self.cursor = epoch()?;
        self.events.clear();
        self.bytes = 0;
        Ok(())
    }

    fn push(&mut self, json: String) {
        self.bytes += json.len();
        self.events.push_back((self.cursor.clone(), json.into()));
        while self.events.len() > EVENTS || self.bytes > BYTES {
            if let Some((_, frame)) = self.events.pop_front() {
                self.bytes -= frame.len();
            }
        }
    }
}

fn epoch() -> io::Result<Cursor> {
    Cursor::start().map_err(|_| io::Error::other("Cannot start a remote stream."))
}

pub(crate) struct Stream(Feed);

impl Stream {
    pub(crate) fn new() -> io::Result<Self> {
        Ok(Self(Feed(Arc::new(Mutex::new(History {
            online: false,
            cursor: epoch()?,
            snapshot: Arc::new(Snapshot::default()),
            events: VecDeque::new(),
            bytes: 0,
            listeners: Vec::new(),
        })))))
    }

    pub(crate) fn feed(&self) -> Feed {
        self.0.clone()
    }

    pub(crate) fn cursor(&self) -> Cursor {
        self.0.history().cursor.clone()
    }

    pub(crate) fn snapshot(&self) -> Arc<Snapshot> {
        Arc::clone(&self.0.history().snapshot)
    }

    pub(crate) fn offline(&mut self) {
        self.0.history().online = false;
    }

    pub(crate) fn reset(&mut self, snapshot: Snapshot) -> io::Result<()> {
        let mut history = self.0.history();
        history.restart()?;
        history.snapshot = Arc::new(snapshot);
        history.online = true;
        history.wake();
        Ok(())
    }

    pub(crate) fn publish(&mut self, event: Event) -> io::Result<()> {
        let mut history = self.0.history();
        if let Some(cursor) = history.cursor.next() {
            let frame = Frame::Event {
                cursor: cursor.clone(),
                event,
            };
            let json = serde_json::to_string(&frame)?;
            if let Frame::Event { event, .. } = &frame {
                apply(Arc::make_mut(&mut history.snapshot), event)?;
            }
            history.cursor = cursor;
            history.push(json);
        } else {
            history.restart()?;
            apply(Arc::make_mut(&mut history.snapshot), &event)?;
        }
        history.wake();
        Ok(())
    }
}

pub(crate) fn live(turn: &Turn) -> bool {
    turn.state == State::Running
        || turn.details.as_ref().is_some_and(|details| details.retry.is_some())
        || turn.queued.iter().any(|item| {
            matches!(
                item.state,
                QueuedState::Queued | QueuedState::Steering | QueuedState::Confirming | QueuedState::Going
            )
        })
        || turn.rows.iter().any(|row| match row {
            Row::Work { work, .. } => work.state == State::Running,
            Row::Subagent { state, items, .. } => {
                *state == State::Running
                    || items
                        .iter()
                        .any(|item| matches!(item, SubagentItem::Work {work} if work.state == State::Running))
            }
            Row::Compaction { state, .. } => *state == State::Running,
            Row::Thought { .. } | Row::Steer { .. } => false,
        })
}

pub(crate) fn apply(snapshot: &mut Snapshot, event: &Event) -> io::Result<()> {
    match event {
        Event::Projects { projects } => snapshot.projects.clone_from(projects),
        Event::NotesChanged { .. } | Event::ProjectRun { .. } => {}
        Event::Threads { threads, removed } => {
            snapshot.threads.retain(|t| !removed.contains(&t.id));
            snapshot.turns.retain(|t| !removed.contains(&t.thread));
            for thread in threads {
                if let Some(old) = snapshot.threads.iter_mut().find(|t| t.id == thread.id) {
                    old.clone_from(thread);
                } else {
                    snapshot.threads.push(thread.clone());
                }
            }
        }
        Event::Turn { turn } => {
            let latest = snapshot
                .turns
                .iter()
                .filter(|t| t.thread == turn.thread)
                .map(|t| t.turn.0)
                .fold(turn.turn.0, u64::max);
            snapshot
                .turns
                .retain(|t| t.thread != turn.thread || (t.turn != turn.turn && (live(t) || t.turn.0 == latest)));
            if live(turn) || turn.turn.0 == latest {
                snapshot.turns.push((**turn).clone());
            }
        }
        Event::AnswerDelta { thread, turn, text } => {
            let target = snapshot
                .turns
                .iter_mut()
                .find(|t| t.thread == *thread && t.turn == *turn)
                .ok_or_else(|| io::Error::other("Missing turn for answer."))?;
            target.answer.push_str(text);
        }
        Event::TurnChanges { thread, turn, summary } => {
            if let Some(target) = snapshot
                .turns
                .iter_mut()
                .find(|t| t.thread == *thread && t.turn == *turn)
            {
                target.changes = Some(*summary);
            }
        }
        Event::CommandsChanged { .. } => {}
        Event::Waits { waits, removed } => {
            let known = snapshot.waits.get_or_insert_default();
            known.retain(|old| !removed.contains(&old.id) && !waits.iter().any(|wait| wait.id == old.id));
            known.extend(waits.iter().cloned());
        }
        Event::Task { .. } => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests;
