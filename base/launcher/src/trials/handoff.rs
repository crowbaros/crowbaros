// SPDX-License-Identifier: MIT

use super::{Client, Session, Ticket, Visible, busy, stale};
use crowbar_actions::ActionError;
use crowbar_protocol::launcher::LAUNCH_TIMEOUT;
use std::{sync::mpsc, time::Instant};

#[derive(Clone)]
pub(super) struct Invitation {
    key: String,
    until: Instant,
    accepted: mpsc::Sender<()>,
}

impl Session {
    pub(super) fn invite(&mut self, id: &str, key: String, now: Instant) -> Result<mpsc::Receiver<()>, ActionError> {
        self.expire(now);
        if self.applying || self.pending.is_some() {
            return Err(busy());
        }
        let shown = self
            .visible
            .as_mut()
            .filter(|shown| shown.ticket.client == Client::Shell && shown.ticket.connected() && shown.ticket.id == id)
            .ok_or_else(stale)?;
        if shown.invitation.as_ref().is_some_and(|offer| offer.until > now) {
            return Err(busy());
        }
        let (accepted, receipt) = mpsc::channel();
        shown.invitation = Some(Invitation {
            key,
            until: shown.ticket.until.min(now + LAUNCH_TIMEOUT),
            accepted,
        });
        Ok(receipt)
    }

    pub(super) fn withdraw(&mut self, key: &str) {
        if let Some(shown) = &mut self.visible
            && shown.invitation.as_ref().is_some_and(|offer| offer.key == key)
        {
            shown.invitation = None;
        }
    }

    pub(super) fn accept(
        &mut self,
        client: &Client,
        key: &str,
        now: Instant,
        id: String,
    ) -> Result<Visible, ActionError> {
        self.expire(now);
        if !matches!(client, Client::Person { .. }) || self.applying || self.pending.is_some() {
            return Err(stale());
        }
        let shown = self.visible.as_mut().ok_or_else(stale)?;
        let offer = shown
            .invitation
            .as_ref()
            .filter(|offer| offer.key == key && offer.until > now)
            .ok_or_else(stale)?;
        let sequence = self.next.checked_add(1).ok_or_else(stale)?;
        offer.accepted.send(()).map_err(|_| stale())?;
        self.next = sequence;
        shown.invitation = None;
        shown.ticket = Ticket {
            id,
            sequence,
            client: client.clone(),
            mode: super::Mode::Connected,
            until: shown.ticket.until,
        };
        Ok(shown.clone())
    }
}

impl super::Trials {
    pub(crate) fn customize(&self, id: &str, launch: impl FnOnce(&str) -> Result<(), String>) -> Result<(), String> {
        let key = super::trial_id().map_err(|error| error.message)?;
        let until = Instant::now() + LAUNCH_TIMEOUT;
        let accepted = self
            .with(|session, now| session.invite(id, key.clone(), now))
            .map_err(|error| error.message)?;
        let launched = launch(&key);
        if launched.is_ok()
            && accepted
                .recv_timeout(until.saturating_duration_since(Instant::now()))
                .is_ok()
        {
            return Ok(());
        }
        self.with(|session, _| session.withdraw(&key));
        if accepted.try_recv().is_ok() {
            return Ok(());
        }
        launched?;
        Err("Studio Settings did not take the preview. Check the active theme and try again.".into())
    }
}
