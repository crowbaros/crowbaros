// SPDX-License-Identifier: MIT

mod handoff;
mod service;
pub(crate) use service::{Trials, Wake};

#[cfg(test)]
mod connections;
#[cfg(test)]
mod tests;

use crowbar_actions::{ActionError, appearance::ThemeTrial};
use crowbar_ipc::process::Invocation;
use crowbar_protocol::launcher::{CONNECTED_TRIAL, ONE_SHOT_TRIAL, TrialInfo};
use std::io::Read;
use std::sync::Arc;
use std::time::Instant;

#[derive(Clone, PartialEq, Eq)]
enum Client {
    Shell,
    Agent(String),
    Person { invocation: Invocation, pid: u32 },
}

impl Client {
    fn unattended(&self, connected: bool) -> bool {
        match self {
            Self::Agent(_) => true,
            Self::Person {
                invocation: Invocation::Parent { .. },
                ..
            } => !connected,
            _ => false,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    OneShot,
    Connected,
    Edit,
}

impl Mode {
    fn trial(connected: bool) -> Self {
        if connected { Self::Connected } else { Self::OneShot }
    }
}

#[derive(Clone)]
struct Ticket {
    id: String,
    sequence: u64,
    client: Client,
    mode: Mode,
    until: Instant,
}

impl Ticket {
    fn connected(&self) -> bool {
        self.mode != Mode::OneShot
    }

    fn owned_by(&self, client: &Client) -> bool {
        match (&self.client, client) {
            (Client::Person { invocation: a, .. }, Client::Person { invocation: b, .. }) if !self.connected() => a == b,
            (a, b) => a == b,
        }
    }

    fn replaceable_by(&self, client: &Client, connected: bool) -> bool {
        self.owned_by(client) || (self.client.unattended(self.connected()) && !client.unattended(connected))
    }
}

#[derive(Clone)]
struct Visible {
    ticket: Ticket,
    choice: Arc<ThemeTrial>,
    invitation: Option<handoff::Invitation>,
}

impl Visible {
    fn info(&self, now: Instant) -> TrialInfo {
        let remaining = self.ticket.until.saturating_duration_since(now);
        TrialInfo {
            trial_id: self.ticket.id.clone(),
            sequence: self.ticket.sequence,
            base_revision: self.choice.base_revision(),
            theme_id: self.choice.design().id.clone(),
            draft: self.choice.draft().cloned(),
            background: self.choice.active(false).background,
            keeps_photo: self.choice.keeps_photo(),
            expires_in_seconds: remaining.as_secs() + u64::from(remaining.subsec_nanos() != 0),
        }
    }
}

#[derive(Default)]
struct Session {
    unlocked: bool,
    next: u64,
    last_reset: u64,
    last_saved: u64,
    applying: bool,
    pending: Option<Ticket>,
    visible: Option<Visible>,
}

fn stale() -> ActionError {
    ActionError::conflict("This preview is no longer current. Review the selection again.")
}

fn busy() -> ActionError {
    ActionError::conflict("Another client is trying an appearance. Finish that preview first.")
}

fn trial_id() -> Result<String, ActionError> {
    let mut bytes = [0; 16];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut source| source.read_exact(&mut bytes))
        .map_err(|_| ActionError::unavailable("Cannot start a desktop preview."))?;
    Ok(format!("{:032x}", u128::from_le_bytes(bytes)))
}

impl Session {
    fn set_locked(&mut self, locked: bool) {
        self.unlocked = !locked;
        if locked {
            self.discard();
        }
    }

    fn discard(&mut self) {
        self.pending = None;
        self.visible = None;
    }

    fn observe_reset(&mut self, revision: u64) {
        if revision > self.last_reset {
            self.last_reset = revision;
            self.discard();
        }
    }

    fn observe_saved(&mut self, saved: &crowbar_theme::store::SavedAppearance) {
        self.observe_reset(saved.last_reset());
        if saved.revision() > self.last_saved {
            self.last_saved = saved.revision();
            self.pending.take_if(|ticket| ticket.mode == Mode::Edit);
            self.visible.take_if(|shown| !shown.choice.applies_to(saved));
        }
    }

    fn reserve(&mut self, client: &Client, mode: Mode, now: Instant, id: String) -> Result<Ticket, ActionError> {
        let connected = mode != Mode::OneShot;
        self.expire(now);
        if self.applying {
            return Err(busy());
        }
        if !self.unlocked {
            return Err(ActionError::unavailable("Unlock the desktop before trying a theme."));
        }
        if self
            .pending
            .as_ref()
            .is_some_and(|item| !item.replaceable_by(client, connected))
            || self
                .visible
                .as_ref()
                .is_some_and(|shown| !shown.ticket.replaceable_by(client, connected))
        {
            return Err(busy());
        }
        self.next = self.next.checked_add(1).ok_or_else(stale)?;
        let ticket = Ticket {
            sequence: self.next,
            id,
            client: client.clone(),
            mode,
            until: now + if connected { CONNECTED_TRIAL } else { ONE_SHOT_TRIAL },
        };
        self.pending = Some(ticket.clone());
        Ok(ticket)
    }

    fn preparing(&self, ticket: &Ticket) -> bool {
        self.pending.as_ref().is_some_and(|item| item.id == ticket.id)
    }

    fn publish(&mut self, ticket: &Ticket, choice: ThemeTrial, now: Instant) -> Result<TrialInfo, ActionError> {
        self.expire(now);
        if !self.preparing(ticket) {
            return Err(stale());
        }
        self.pending = None;
        if choice.base_revision() < self.last_reset
            || choice.edit().is_some_and(|edit| edit.base_revision != self.last_saved)
        {
            return Err(stale());
        }
        let shown = Visible {
            ticket: ticket.clone(),
            choice: Arc::new(choice),
            invitation: None,
        };
        let info = shown.info(now);
        self.visible = Some(shown);
        Ok(info)
    }

    fn abort(&mut self, ticket: &Ticket) {
        if self.preparing(ticket) {
            self.pending = None;
        }
    }

    fn disconnect(&mut self, ticket: &Ticket) {
        self.abort(ticket);
        if self.visible.as_ref().is_some_and(|shown| shown.ticket.id == ticket.id) {
            self.visible = None;
        }
    }

    fn expire(&mut self, now: Instant) {
        if self.pending.as_ref().is_some_and(|item| item.until <= now) {
            self.pending = None;
        }
        if self.visible.as_ref().is_some_and(|shown| shown.ticket.until <= now) {
            self.visible = None;
        }
    }

    fn visible(&self) -> Option<&Visible> {
        self.visible.as_ref()
    }

    fn status(&self, client: &Client, now: Instant) -> Option<TrialInfo> {
        self.visible()
            .filter(|shown| shown.ticket.owned_by(client))
            .map(|shown| shown.info(now))
    }

    fn cancel(&mut self, client: &Client, id: &str) -> Result<(), ActionError> {
        if self.applying {
            return Err(busy());
        }
        let shown = self.visible().ok_or_else(stale)?;
        if !shown.ticket.owned_by(client) || shown.ticket.id != id {
            return Err(stale());
        }
        if self.pending.as_ref().is_some_and(|item| item.owned_by(client)) {
            self.pending = None;
        }
        self.visible = None;
        Ok(())
    }

    fn begin_apply(
        &mut self,
        client: &Client,
        id: &str,
        background: Option<&str>,
        trial_id: Option<&str>,
    ) -> Result<Option<Visible>, ActionError> {
        let shown = self.matches(client, id, background, trial_id)?;
        self.pending = None;
        self.applying = true;
        Ok(shown)
    }

    fn matches(
        &self,
        client: &Client,
        id: &str,
        background: Option<&str>,
        trial_id: Option<&str>,
    ) -> Result<Option<Visible>, ActionError> {
        if self.applying
            || self
                .pending
                .as_ref()
                .is_some_and(|t| trial_id.is_some() || client.unattended(false) || !t.client.unattended(t.connected()))
        {
            return Err(busy());
        }
        let Some(shown) = self.visible() else {
            return if trial_id.is_some() { Err(stale()) } else { Ok(None) };
        };
        if !shown.ticket.owned_by(client) {
            if trial_id.is_none() && shown.ticket.replaceable_by(client, false) {
                return Ok(None);
            }
            return Err(busy());
        }
        if shown.choice.draft().is_some() || shown.choice.edit().is_some() {
            return Err(ActionError::conflict(
                "Cancel the draft preview before applying a theme.",
            ));
        }
        let selection = shown.choice.active(false);
        if selection.theme_id != id
            || background
                .is_some_and(|name| shown.choice.keeps_photo() || selection.background.as_deref() != Some(name))
        {
            return if trial_id.is_some() { Err(stale()) } else { Ok(None) };
        }
        if trial_id.is_some_and(|token| token != shown.ticket.id) {
            return Err(stale());
        }
        Ok(Some(shown.clone()))
    }
}
