// SPDX-License-Identifier: MIT

use super::{
    ClientRequest, Reply, STATUS_INTERVAL, ServerMessage, Session, delegation, io, lever, project, stream, wire,
};
use crowbar_protocol::remote::Cursor;
use lever::Event;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use wire::{Event as Update, TurnId};

const REFRESH_DELAY: Duration = Duration::from_millis(250);

impl Session<'_> {
    pub(super) fn next_refresh(&mut self, now: Instant) -> Option<String> {
        self.deferred.retain(|thread, due| {
            if *due > now {
                return true;
            }
            self.refresh.insert(thread.clone());
            false
        });
        self.refresh.pop_first()
    }

    fn archive_update(&mut self, reply: &Reply) -> bool {
        if let Some(late) = self.projects.archive_update(reply) {
            return late;
        }
        match reply {
            Reply::Closing { thread, .. } => !self.closing.insert(thread.clone()),
            Reply::Kept { thread, .. }
            | Reply::Archived { thread, .. }
            | Reply::Error {
                thread: Some(thread), ..
            } => self.closing.remove(thread),
            _ => false,
        }
    }

    fn read(&mut self) -> io::Result<ServerMessage> {
        Ok(self.reader.read_frame_before(self.deadline)?)
    }

    pub(super) fn receive(&mut self) -> io::Result<()> {
        match self.read()?.into_event() {
            Ok(event) => self.event(event),
            Err(reply) if self.archive_update(&reply) => Ok(()),
            Err(_) => Err(super::disconnected()),
        }
    }

    pub(super) fn ask(&mut self, request: ClientRequest) -> io::Result<Reply> {
        let remaining = self.deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() || self.reader.is_peer_closed() {
            return Err(super::disconnected());
        }
        self.writer.set_write_timeout(Some(remaining))?;
        request.write_to(&mut self.writer)?;
        drop(request);
        loop {
            let reply = lever::read_reply(self, Self::read, Self::event)?;
            if !self.archive_update(&reply) {
                return Ok(reply);
            }
        }
    }

    fn shown(&self) -> Arc<wire::Snapshot> {
        self.initial
            .as_ref()
            .map_or_else(|| self.stream.snapshot(), |initial| Arc::new(initial.clone()))
    }

    /// Read every wait and hear of each change after. A refusal comes back.
    pub(super) fn refresh_waits(&mut self) -> io::Result<Option<Reply>> {
        let request = ClientRequest::Waits {
            thread: None,
            watch: true,
        };
        let waits = match self.ask(request)? {
            Reply::Waits { waits } => waits,
            refused => return Ok(Some(refused)),
        };
        if let Some(news) = delegation::waits_listed(self.shown().waits.as_deref(), &waits) {
            self.publish(news)?;
        }
        Ok(None)
    }

    fn publish(&mut self, event: Update) -> io::Result<()> {
        match &mut self.initial {
            Some(snapshot) => stream::apply(snapshot, &event),
            None => self.stream.publish(event),
        }
    }

    pub(super) fn projects(
        &mut self,
        projects: Vec<lever::ProjectSummary>,
        hidden: Vec<lever::ProjectSummary>,
    ) -> io::Result<()> {
        let projects = self.projects.listed(projects, hidden);
        self.publish(Update::Projects { projects })
    }

    pub(super) fn threads(&mut self, summaries: Vec<lever::ThreadSummary>, removed: Vec<String>) -> io::Result<()> {
        for id in &removed {
            self.threads.remove(id);
            self.refresh.remove(id);
            self.deferred.remove(id);
            self.offered.forget(id);
            self.delegation.forget(id);
        }
        let mut threads = Vec::new();
        for summary in summaries {
            let old = self.threads.get(&summary.thread);
            if old == Some(&summary) {
                continue;
            }
            let active = summary.working || summary.waiting || summary.queued;
            if active && old.is_none_or(|t| !t.working)
                || old.is_some_and(|t| summary.turns != t.turns || t.working != summary.working)
            {
                self.refresh.insert(summary.thread.clone());
            }
            if old.is_some_and(|t| t.waiting != summary.waiting) {
                self.next_status = Instant::now();
            }
            threads.push(project::thread(&summary, &self.status));
            self.threads.insert(summary.thread.clone(), summary);
        }
        if threads.is_empty() && removed.is_empty() {
            return Ok(());
        }
        self.publish(Update::Threads { threads, removed })
    }

    pub(super) fn check_status(&mut self) -> io::Result<()> {
        let Reply::RemoteStatus(status) = self.ask(ClientRequest::RemoteStatus)? else {
            return Err(super::disconnected());
        };
        self.next_status = Instant::now() + STATUS_INTERVAL;
        if status != self.status {
            let mut threads = Vec::new();
            for summary in self.threads.values() {
                let updated = project::thread(summary, &status);
                if updated != project::thread(summary, &self.status) {
                    threads.push(updated);
                }
            }
            self.status = status;
            if !threads.is_empty() {
                self.publish(Update::Threads {
                    threads,
                    removed: Vec::new(),
                })?;
            }
        }
        Ok(())
    }

    pub(super) fn resume(&mut self, id: &str) -> io::Result<()> {
        if !self.threads.contains_key(id) {
            return Ok(());
        }
        let reply = self.ask(ClientRequest::Resume {
            thread: id.to_owned(),
            conversation: None,
        })?;
        match reply {
            Reply::Resumed(record) if record.thread == id => self.recent(id, &record.turns, record.more).map(drop),
            Reply::Error {
                code: lever::ErrorCode::NoThread,
                ..
            } => self.threads(vec![], vec![id.to_owned()]),
            _ => Err(super::disconnected()),
        }
    }

    pub(super) fn recent(&mut self, id: &str, turns: &[lever::TurnWire], more: bool) -> io::Result<Cursor> {
        self.refresh.remove(id);
        self.deferred.remove(id);
        if !self.threads.contains_key(id) {
            return Ok(self.stream.cursor());
        }
        let previous = self.stream.snapshot();
        let cached = self.initial.as_ref().unwrap_or(&previous);
        let latest = turns.last().map(|turn| turn.turn);
        let missing: Vec<_> = cached
            .turns
            .iter()
            .filter(|t| {
                more && t.thread == id && turns.first().is_some_and(|first| t.turn.0 < first.turn) && stream::live(t)
            })
            .map(|t| t.turn.0)
            .collect();
        let mut updates = Vec::new();
        for record in turns {
            let old = cached.turns.iter().find(|t| t.thread == id && t.turn.0 == record.turn);
            let turn = project::turn(id, record);
            if old != Some(&turn)
                && (Some(record.turn) == latest || stream::live(&turn) || old.is_some_and(stream::live))
            {
                updates.push(turn);
            }
        }
        drop(previous);
        for turn in updates {
            self.publish(Update::Turn { turn: Box::new(turn) })?;
        }
        let cursor = self.stream.cursor();
        for turn in missing {
            if !self.threads.contains_key(id) {
                break;
            }
            self.refresh_older(id, turn)?;
        }
        Ok(cursor)
    }

    fn refresh_older(&mut self, id: &str, number: u64) -> io::Result<()> {
        let reply = self.ask(ClientRequest::ReadTurns {
            thread: id.to_owned(),
            before: number + 1,
        })?;
        if !self.threads.contains_key(id) {
            return Ok(());
        }
        let page = match reply {
            Reply::Turns(page) => page,
            Reply::Error {
                code: lever::ErrorCode::NoThread,
                ..
            } => return self.threads(vec![], vec![id.to_owned()]),
            _ => return Err(super::disconnected()),
        };
        let record = page
            .turns
            .last()
            .filter(|t| page.thread == id && t.turn == number)
            .ok_or_else(super::disconnected)?;
        let turn = project::turn(id, record);
        if self.stream.snapshot().turns.contains(&turn) {
            return Ok(());
        }
        self.publish(Update::Turn { turn: Box::new(turn) })
    }

    fn event(&mut self, event: Event) -> io::Result<()> {
        match event {
            Event::Closed { .. } => return Err(super::disconnected()),
            Event::Projects { projects, hidden } => self.projects(projects, hidden)?,
            Event::NotesChanged { project } => self.publish(Update::NotesChanged { project })?,
            Event::ProjectScript(run) => {
                if let Some(run) = self.projects.run(&run) {
                    self.publish(Update::ProjectRun { run })?;
                }
            }
            Event::Threads { threads, .. } => {
                let removed = self
                    .threads
                    .keys()
                    .filter(|id| !threads.iter().any(|t| t.thread == **id))
                    .cloned()
                    .collect();
                self.threads(threads, removed)?;
            }
            Event::ThreadChanges { threads, removed, .. } => self.threads(threads, removed)?,
            Event::ThreadUpdated {
                thread,
                title,
                instance,
                model,
                effort,
                mode,
                unread,
                titling,
                ..
            } => {
                if let Some(t) = self.threads.get_mut(&thread) {
                    if let Some(title) = title {
                        t.title = title;
                    }
                    if instance.is_some() {
                        t.instance = instance;
                    }
                    if model.is_some() {
                        t.model = model;
                    }
                    if let Some(effort) = effort {
                        t.effort = effort;
                    }
                    if mode.is_some() {
                        t.mode = mode;
                    }
                    if let Some(unread) = unread {
                        t.unread = unread;
                    }
                    if let Some(titling) = titling {
                        t.titling = titling;
                    }
                    let updated = project::thread(t, &self.status);
                    self.publish(Update::Threads {
                        threads: vec![updated],
                        removed: vec![],
                    })?;
                }
            }
            Event::Text { thread, turn, text } => {
                let known = |s: &wire::Snapshot| s.turns.iter().any(|t| t.thread == thread && t.turn.0 == turn);
                if self
                    .initial
                    .as_ref()
                    .map_or_else(|| known(&self.stream.snapshot()), known)
                {
                    self.publish(Update::AnswerDelta {
                        thread,
                        turn: TurnId(turn),
                        text,
                    })?;
                } else {
                    self.refresh.insert(thread);
                }
            }
            Event::TurnChanges { thread, turn, changes } => {
                self.publish(Update::TurnChanges {
                    thread,
                    turn: TurnId(turn),
                    summary: project::changes(changes),
                })?;
            }
            Event::Commands {
                thread: Some(thread),
                commands,
                ..
            } => {
                if self.threads.contains_key(&thread) && self.offered.changed(&thread, &commands) {
                    self.publish(Update::CommandsChanged { thread })?;
                }
            }
            Event::Wait { state, wait, .. } => {
                if let Some(news) = delegation::wait_changed(self.shown().waits.as_deref(), &state, &wait) {
                    self.publish(news)?;
                }
            }
            Event::Task { thread, task } if self.threads.contains_key(&thread) => {
                if let Some(news) = self.delegation.task(thread, &task) {
                    self.publish(news)?;
                }
            }
            Event::Request { .. } | Event::ShareRequest { .. } => self.next_status = Instant::now(),
            Event::ActOutput { thread, .. } | Event::Thought { thread, .. } | Event::SubagentText { thread, .. } => {
                self.deferred
                    .entry(thread)
                    .or_insert_with(|| Instant::now() + REFRESH_DELAY);
            }
            Event::Message { thread, .. }
            | Event::Queued { thread, .. }
            | Event::Steered { thread, .. }
            | Event::Act { thread, .. }
            | Event::Subagent { thread, .. }
            | Event::SubagentAct { thread, .. }
            | Event::Done { thread, .. }
            | Event::Failed { thread, .. }
            | Event::Stopped { thread, .. }
            | Event::Interrupted { thread, .. } => {
                self.refresh.insert(thread);
            }
            _ => {}
        }
        Ok(())
    }
}
