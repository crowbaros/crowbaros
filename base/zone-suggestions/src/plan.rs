// SPDX-License-Identifier: MIT
//! When to look a network up, when to offer its time zone, and whether a
//! press of Switch still counts. [`Plan::step`] takes what happened and the
//! machine as it is now, read afresh each time, and says what to do. It reads
//! and does nothing itself.

use crate::memory::{Memory, NetworkId, Standing, backoff};
use std::time::Duration;

/// How long the routes must hold still before a network counts as joined.
pub(crate) const SETTLE: Duration = Duration::from_secs(5);
/// The longest a run of changes puts that off.
pub(crate) const SETTLE_AT_MOST: Duration = Duration::from_secs(60);
/// How long after a card went unseen it is shown again, as while the desktop
/// is locked. Each further one waits twice as long, up to [`LAST_RESEND`].
pub(crate) const FIRST_RESEND: Duration = Duration::from_secs(60);
const LAST_RESEND: Duration = Duration::from_secs(15 * 60);
const FIRST_REREAD: Duration = Duration::from_secs(5);
const LAST_REREAD: Duration = Duration::from_secs(5 * 60);

fn doubled(first: Duration, most: Duration, count: u32) -> Duration {
    Duration::from_secs(backoff(first.as_secs(), most.as_secs(), count))
}

/// Where the machine's traffic goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Network {
    Absent,
    /// Through a VPN or another tunnel, whose far end is no place of the
    /// machine's.
    Tunnel,
    /// Through a gateway whose link address is not known yet, or the kernel
    /// did not say.
    Unknown,
    Joined(NetworkId),
}

/// The machine as it is at one step.
pub(crate) struct Now<'a> {
    /// The wall clock, in seconds since the Unix epoch.
    pub(crate) at: u64,
    /// How long the service has run.
    pub(crate) up: Duration,
    /// Whether the setting says to suggest.
    pub(crate) on: bool,
    pub(crate) network: Network,
    /// The machine's time zone.
    pub(crate) zone: Option<String>,
    /// Minutes a time zone is ahead of UTC now.
    pub(crate) offset: &'a dyn Fn(&str) -> Option<i32>,
}

impl Now<'_> {
    fn is_on(&self, id: &NetworkId) -> bool {
        matches!(&self.network, Network::Joined(joined) if joined == id)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Choice {
    Switch,
    Keep,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Event {
    /// Time passed, or something [`Now`] holds may have changed.
    Woke,
    RoutesChanged,
    /// The lookup of a network ended, with its time zone if it gave one.
    Answered(NetworkId, Option<String>),
    /// The person pressed a button on the card.
    Pressed(Choice),
    /// The card went with no button pressed, and whether the person had seen it.
    Gone {
        seen: bool,
    },
}

/// A time zone to offer in place of the machine's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Offer {
    pub(crate) network: NetworkId,
    pub(crate) from: String,
    pub(crate) to: String,
}

/// Why a press of Switch changed nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Stale {
    Network,
    Zone,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Act {
    LookUp(NetworkId),
    StopLookup,
    Offer(Offer),
    /// Takes the card down.
    Withdraw,
    Switch(String),
    Explain(Stale),
}

#[derive(Debug, Default)]
struct Settling {
    run: Option<(Duration, Duration)>,
}

impl Settling {
    fn changed(&mut self, up: Duration) {
        let first = self
            .run
            .filter(|(_, last)| up < *last + SETTLE)
            .map_or(up, |(first, _)| first);
        self.run = Some((first, up));
    }

    fn wait(&mut self, up: Duration) -> Option<Duration> {
        let (first, last) = self.run?;
        let until = (last + SETTLE).min(first + SETTLE_AT_MOST);
        let wait = until.checked_sub(up).filter(|wait| !wait.is_zero());
        if wait.is_none() {
            self.run = None;
        }
        wait
    }
}

#[derive(Debug)]
struct Unseen {
    network: NetworkId,
    count: u32,
    again: Duration,
}

/// What the service remembers, on disk ([`Memory`]) and while it runs.
#[derive(Debug)]
pub(crate) struct Plan {
    memory: Memory,
    settling: Settling,
    looking: Option<NetworkId>,
    card: Option<Offer>,
    offered: Option<NetworkId>,
    unseen: Option<Unseen>,
    rereads: u32,
    wake: Option<Duration>,
}

impl Plan {
    pub(crate) fn new(memory: Memory) -> Self {
        Self {
            memory,
            settling: Settling::default(),
            looking: None,
            card: None,
            offered: None,
            unseen: None,
            rereads: 0,
            wake: None,
        }
    }

    pub(crate) fn memory(&self) -> &Memory {
        &self.memory
    }

    /// How long after the last step the next is due if nothing happens.
    pub(crate) fn wake(&self) -> Option<Duration> {
        self.wake
    }

    pub(crate) fn step(&mut self, event: Event, now: &Now<'_>) -> Vec<Act> {
        let mut acts = Vec::new();
        self.wake = None;
        match event {
            Event::Woke => {}
            Event::RoutesChanged => {
                self.settling.changed(now.up);
                self.rereads = 0;
                self.stop_lookup(&mut acts);
            }
            Event::Answered(id, zone) => {
                if now.on && now.is_on(&id) && self.looking.as_ref() == Some(&id) {
                    self.looking = None;
                    if let Some(zone) = zone {
                        self.memory.found(&id, zone);
                    }
                }
            }
            Event::Pressed(choice) => {
                if let Some(offer) = self.card.take() {
                    self.unseen = None;
                    self.pressed(choice, offer, now, &mut acts);
                }
            }
            Event::Gone { seen } => {
                if let Some(offer) = self.card.take() {
                    let before = self.unseen.take();
                    if !seen {
                        let count = before.map_or(1, |unseen| unseen.count.saturating_add(1));
                        self.unseen = Some(Unseen {
                            network: offer.network,
                            count,
                            again: now.up + doubled(FIRST_RESEND, LAST_RESEND, count),
                        });
                        self.offered = None;
                    }
                }
            }
        }
        self.withdraw_stale(now, &mut acts);
        if now.on {
            self.look(now, &mut acts);
        }
        acts
    }

    fn pressed(&mut self, choice: Choice, offer: Offer, now: &Now<'_>, acts: &mut Vec<Act>) {
        match choice {
            Choice::Keep => self.memory.keep(&offer.network, &offer.from),
            Choice::Switch if !now.on => {}
            Choice::Switch if !now.is_on(&offer.network) => acts.push(Act::Explain(Stale::Network)),
            Choice::Switch if now.zone.as_ref() == Some(&offer.from) => acts.push(Act::Switch(offer.to)),
            Choice::Switch if now.zone.as_ref() == Some(&offer.to) => {}
            Choice::Switch => acts.push(Act::Explain(Stale::Zone)),
        }
    }

    fn stop_lookup(&mut self, acts: &mut Vec<Act>) {
        if self.looking.take().is_some() {
            acts.push(Act::StopLookup);
        }
    }

    fn withdraw_stale(&mut self, now: &Now<'_>, acts: &mut Vec<Act>) {
        if self.looking.as_ref().is_some_and(|id| !now.on || !now.is_on(id)) {
            self.stop_lookup(acts);
        }
        let stale = |offer: &Offer| !now.on || !now.is_on(&offer.network) || now.zone.as_ref() != Some(&offer.from);
        if self.card.as_ref().is_some_and(stale) {
            self.card = None;
            self.offered = None;
            acts.push(Act::Withdraw);
        }
        if !now.on {
            self.offered = None;
            self.unseen = None;
        }
    }

    fn look(&mut self, now: &Now<'_>, acts: &mut Vec<Act>) {
        if let Some(wait) = self.settling.wait(now.up) {
            self.wake = Some(wait);
            return;
        }
        let id = match &now.network {
            Network::Absent | Network::Tunnel => return,
            Network::Unknown => {
                self.rereads = self.rereads.saturating_add(1);
                self.wake = Some(doubled(FIRST_REREAD, LAST_REREAD, self.rereads));
                return;
            }
            Network::Joined(id) => id.clone(),
        };
        self.rereads = 0;
        self.memory.joined(&id);
        if self.offered.as_ref().is_some_and(|offered| *offered != id) {
            self.offered = None;
        }
        if self.unseen.as_ref().is_some_and(|unseen| unseen.network != id) {
            self.unseen = None;
        }
        if self.looking.is_some() || self.card.is_some() {
            return;
        }
        match self.memory.standing(&id, now.at) {
            Standing::Zone(zone) => self.offer(id, zone, now, acts),
            Standing::Later(wait) => self.wake = Some(Duration::from_secs(wait)),
            Standing::Due => {
                self.memory.asking(&id, now.at);
                self.looking = Some(id.clone());
                acts.push(Act::LookUp(id));
            }
        }
    }

    fn offer(&mut self, network: NetworkId, to: String, now: &Now<'_>, acts: &mut Vec<Act>) {
        let Some(from) = now.zone.clone() else {
            return;
        };
        let (Some(here), Some(there)) = ((now.offset)(&from), (now.offset)(&to)) else {
            return;
        };
        if here == there || self.offered.is_some() || self.memory.is_kept(&network, &from) {
            return;
        }
        if let Some(wait) = self.unseen.as_ref().and_then(|unseen| unseen.again.checked_sub(now.up))
            && !wait.is_zero()
        {
            self.wake = Some(wait);
            return;
        }
        self.offered = Some(network.clone());
        let offer = Offer { network, from, to };
        self.card = Some(offer.clone());
        acts.push(Act::Offer(offer));
    }
}

#[cfg(test)]
mod tests;
