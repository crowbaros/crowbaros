// SPDX-License-Identifier: MIT
//! The service's cards, through the person's notification service, and what
//! the person does with the one that offers a time zone.

use crate::plan::{Choice, Event};
use crate::words::Words;
use crowbar_protocol::notifications::{BUS_NAME, CloseReason, MAX_TIMEOUT, OBJECT_PATH};
use std::collections::HashMap;
use std::sync::mpsc::Sender;
use std::time::Duration;
use zbus::blocking::connection::Builder;
use zbus::blocking::fdo::DBusProxy;
use zbus::blocking::{Connection, MessageIterator};
use zbus::zvariant::Value;
use zbus::{MatchRule, Message};

const CALL_TIME: Duration = Duration::from_secs(10);
const BUS: &str = "org.freedesktop.DBus";
const APP: &str = "Date & Time";
const SWITCH: &str = "switch";
const KEEP: &str = "keep";

/// What came over one connection to the session bus.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Heard {
    connection: u64,
    said: Said,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Said {
    Pressed { owner: String, id: u32, key: String },
    Closed { owner: String, id: u32, reason: u32 },
    OwnerGone(String),
    BusGone,
}

/// A card by the connection it was shown over, the program that owned the
/// notification service's name, and the ID that program gave it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Card {
    connection: u64,
    owner: String,
    id: u32,
}

impl Card {
    fn hear(&self, heard: &Heard) -> Option<Event> {
        if heard.connection != self.connection {
            return None;
        }
        match &heard.said {
            Said::Pressed { owner, id, key } if self.is(owner, *id) => match key.as_str() {
                SWITCH => Some(Event::Pressed(Choice::Switch)),
                KEEP => Some(Event::Pressed(Choice::Keep)),
                _ => None,
            },
            Said::Closed { owner, id, reason } if self.is(owner, *id) => Some(Event::Gone {
                seen: *reason != CloseReason::Undefined.code(),
            }),
            Said::OwnerGone(owner) if *owner == self.owner => Some(Event::Gone { seen: false }),
            Said::BusGone => Some(Event::Gone { seen: false }),
            Said::Pressed { .. } | Said::Closed { .. } | Said::OwnerGone(_) => None,
        }
    }

    fn is(&self, owner: &str, id: u32) -> bool {
        self.owner == owner && self.id == id
    }
}

/// The link to the notification service, made when the first card is shown.
/// What it hears goes to `heard` as it comes.
pub(crate) struct Notices<T> {
    bus: Option<Connection>,
    connections: u64,
    card: Option<Card>,
    heard: Sender<T>,
}

impl<T: From<Heard> + Send + 'static> Notices<T> {
    pub(crate) fn new(heard: Sender<T>) -> Self {
        Self {
            bus: None,
            connections: 0,
            card: None,
            heard,
        }
    }

    /// What was heard means for the offer. A button's word comes before the
    /// close of its card, which then says nothing more.
    pub(crate) fn hear(&mut self, heard: &Heard) -> Option<Event> {
        let event = self.card.as_ref()?.hear(heard)?;
        self.card = None;
        Some(event)
    }

    /// Shows the offer, which stays as long as a card may and has the two
    /// buttons.
    pub(crate) fn offer(&mut self, words: &Words) -> Result<(), String> {
        self.card = Some(self.show(words, &[SWITCH, "Switch", KEEP, "Keep"])?);
        Ok(())
    }

    pub(crate) fn tell(&mut self, words: &Words) -> Result<(), String> {
        self.show(words, &[]).map(|_| ())
    }

    pub(crate) fn withdraw(&mut self) {
        if let (Some(card), Some(bus)) = (self.card.take(), &self.bus)
            && card.connection == self.connections
        {
            let _ = bus.call_method(
                Some(card.owner.as_str()),
                OBJECT_PATH,
                Some(BUS_NAME),
                "CloseNotification",
                &(card.id,),
            );
        }
    }

    fn show(&mut self, words: &Words, actions: &[&str]) -> Result<Card, String> {
        if self.bus.as_ref().is_some_and(|bus| bus.inner().is_closed()) {
            self.bus = None;
        }
        if self.bus.is_none() {
            Builder::session()
                .and_then(|session| self.connect(session))
                .map_err(|error| format!("no session bus: {error}"))?;
        }
        let bus = self.bus.as_ref().ok_or("no session bus")?;
        let reply = bus
            .call_method(
                Some(BUS_NAME),
                OBJECT_PATH,
                Some(BUS_NAME),
                "Notify",
                &(
                    APP,
                    0u32,
                    "",
                    words.summary.as_str(),
                    words.body.as_str(),
                    actions,
                    HashMap::<&str, Value<'_>>::new(),
                    MAX_TIMEOUT.as_millis() as i32,
                ),
            )
            .map_err(|error| error.to_string())?;
        let id = reply.body().deserialize().map_err(|error| error.to_string())?;
        let owner = sender(&reply).ok_or("the notification service gave no name")?;
        Ok(Card {
            connection: self.connections,
            owner,
            id,
        })
    }

    fn connect(&mut self, bus: Builder<'_>) -> zbus::Result<()> {
        let bus = bus.method_timeout(CALL_TIME).build()?;
        let messages = MessageIterator::from(&bus);
        let cards = MatchRule::builder()
            .msg_type(zbus::message::Type::Signal)
            .sender(BUS_NAME)?
            .path(OBJECT_PATH)?
            .interface(BUS_NAME)?
            .build();
        let owners = MatchRule::builder()
            .msg_type(zbus::message::Type::Signal)
            .sender(BUS)?
            .interface(BUS)?
            .member("NameOwnerChanged")?
            .arg(0, BUS_NAME)?
            .build();
        let daemon = DBusProxy::new(&bus)?;
        daemon.add_match_rule(cards)?;
        daemon.add_match_rule(owners)?;
        self.connections += 1;
        let (connection, heard) = (self.connections, self.heard.clone());
        std::thread::Builder::new().name("notices".into()).spawn(move || {
            let said = messages
                .map_while(Result::ok)
                .filter_map(|message| read(&message))
                .chain([Said::BusGone]);
            for said in said {
                if heard.send(Heard { connection, said }.into()).is_err() {
                    return;
                }
            }
        })?;
        self.bus = Some(bus);
        Ok(())
    }
}

fn sender(message: &Message) -> Option<String> {
    message.header().sender().map(ToString::to_string)
}

fn read(message: &Message) -> Option<Said> {
    let (header, body) = (message.header(), message.body());
    if header.message_type() != zbus::message::Type::Signal {
        return None;
    }
    let owner = sender(message)?;
    match (header.interface()?.as_str(), header.member()?.as_str()) {
        (BUS_NAME, "ActionInvoked") => {
            let (id, key) = body.deserialize().ok()?;
            Some(Said::Pressed { owner, id, key })
        }
        (BUS_NAME, "NotificationClosed") => {
            let (id, reason) = body.deserialize().ok()?;
            Some(Said::Closed { owner, id, reason })
        }
        (BUS, "NameOwnerChanged") if owner == BUS => {
            let (name, before, _): (String, String, String) = body.deserialize().ok()?;
            (name == BUS_NAME && !before.is_empty()).then_some(Said::OwnerGone(before))
        }
        _ => None,
    }
}

#[cfg(test)]
impl Heard {
    pub(crate) fn of_another_app() -> Self {
        Self {
            connection: 1,
            said: Said::Closed {
                owner: ":1.2".into(),
                id: 3,
                reason: 1,
            },
        }
    }
}

#[cfg(test)]
mod tests;
