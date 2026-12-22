// SPDX-License-Identifier: MIT
//! The service's cards, through the person's notification service, and what
//! the person does with the one that offers a time zone.

use crate::plan::{Choice, Event};
use crate::words::Words;
use crowbar_protocol::notifications::{BUS_NAME, CloseReason, MAX_TIMEOUT, OBJECT_PATH};
use std::collections::HashMap;
use std::sync::mpsc::Sender;
use std::time::Duration;
use zbus::MatchRule;
use zbus::blocking::{Connection, MessageIterator};
use zbus::zvariant::Value;

const CALL_TIME: Duration = Duration::from_secs(10);
const APP: &str = "Date & Time";
const SWITCH: &str = "switch";
const KEEP: &str = "keep";

/// What the notification service said of one card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Heard {
    Pressed(u32, String),
    Closed(u32, u32),
    /// The session bus went, and every card's fate with it.
    Lost,
}

#[derive(Debug, Default)]
struct Card(Option<u32>);

impl Card {
    fn hear(&mut self, heard: &Heard) -> Option<Event> {
        let shown = self.0?;
        let event = match heard {
            Heard::Pressed(id, key) if *id == shown => match key.as_str() {
                SWITCH => Event::Pressed(Choice::Switch),
                KEEP => Event::Pressed(Choice::Keep),
                _ => return None,
            },
            Heard::Closed(id, reason) if *id == shown => Event::Gone {
                seen: *reason != CloseReason::Undefined.code(),
            },
            Heard::Lost => Event::Gone { seen: false },
            Heard::Pressed(..) | Heard::Closed(..) => return None,
        };
        self.0 = None;
        Some(event)
    }
}

/// The link to the notification service, made when the first card is shown.
/// What it hears goes to `heard` as it comes.
pub(crate) struct Notices<T> {
    bus: Option<Connection>,
    card: Card,
    heard: Sender<T>,
}

impl<T: From<Heard> + Send + 'static> Notices<T> {
    pub(crate) fn new(heard: Sender<T>) -> Self {
        Self {
            bus: None,
            card: Card::default(),
            heard,
        }
    }

    pub(crate) fn hear(&mut self, heard: &Heard) -> Option<Event> {
        self.card.hear(heard)
    }

    /// Shows the offer, which stays as long as a card may and has the two
    /// buttons.
    pub(crate) fn offer(&mut self, words: &Words) -> Result<(), String> {
        self.card.0 = Some(self.show(words, &[SWITCH, "Switch", KEEP, "Keep"])?);
        Ok(())
    }

    pub(crate) fn tell(&mut self, words: &Words) -> Result<(), String> {
        self.show(words, &[]).map(|_| ())
    }

    pub(crate) fn withdraw(&mut self) {
        if let (Some(id), Some(bus)) = (self.card.0.take(), &self.bus) {
            let _ = bus.call_method(Some(BUS_NAME), OBJECT_PATH, Some(BUS_NAME), "CloseNotification", &(id,));
        }
    }

    fn show(&mut self, words: &Words, actions: &[&str]) -> Result<u32, String> {
        if self.bus.as_ref().is_some_and(|bus| bus.inner().is_closed()) {
            self.bus = None;
        }
        let bus = match self.bus.take() {
            Some(bus) => bus,
            None => self.connect()?,
        };
        let shown = bus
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
            .and_then(|reply| reply.body().deserialize())
            .map_err(|error| error.to_string());
        self.bus = Some(bus);
        shown
    }

    fn connect(&self) -> Result<Connection, String> {
        let bus = zbus::blocking::connection::Builder::session()
            .map(|builder| builder.method_timeout(CALL_TIME))
            .and_then(zbus::blocking::connection::Builder::build)
            .map_err(|error| format!("no session bus: {error}"))?;
        let rule = MatchRule::builder()
            .msg_type(zbus::message::Type::Signal)
            .sender(BUS_NAME)
            .and_then(|rule| rule.path(OBJECT_PATH))
            .and_then(|rule| rule.interface(BUS_NAME))
            .map_err(|error| error.to_string())?
            .build();
        let signals = MessageIterator::for_match_rule(rule, &bus, Some(16)).map_err(|error| error.to_string())?;
        let heard = self.heard.clone();
        std::thread::Builder::new()
            .name("notices".into())
            .spawn(move || {
                for message in signals.flatten() {
                    let (header, body) = (message.header(), message.body());
                    let said = match header.member().map(zbus::names::MemberName::as_str) {
                        Some("ActionInvoked") => body.deserialize().map(|(id, key)| Heard::Pressed(id, key)),
                        Some("NotificationClosed") => body.deserialize().map(|(id, reason)| Heard::Closed(id, reason)),
                        _ => continue,
                    };
                    if let Ok(said) = said
                        && heard.send(said.into()).is_err()
                    {
                        return;
                    }
                }
                let _ = heard.send(Heard::Lost.into());
            })
            .map_err(|error| error.to_string())?;
        Ok(bus)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_offers_own_card_and_its_two_buttons_count_and_once() {
        let mut card = Card(None);
        assert_eq!(card.hear(&Heard::Pressed(7, SWITCH.into())), None, "no card is up");
        for (heard, event) in [
            (Heard::Pressed(7, SWITCH.into()), Event::Pressed(Choice::Switch)),
            (Heard::Pressed(7, KEEP.into()), Event::Pressed(Choice::Keep)),
            (
                Heard::Closed(7, CloseReason::Dismissed.code()),
                Event::Gone { seen: true },
            ),
            (
                Heard::Closed(7, CloseReason::Expired.code()),
                Event::Gone { seen: true },
            ),
            (
                Heard::Closed(7, CloseReason::Undefined.code()),
                Event::Gone { seen: false },
            ),
            (Heard::Lost, Event::Gone { seen: false }),
        ] {
            let mut card = Card(Some(7));
            assert_eq!(card.hear(&Heard::Pressed(8, SWITCH.into())), None);
            assert_eq!(card.hear(&Heard::Closed(8, 2)), None);
            assert_eq!(card.hear(&Heard::Pressed(7, "default".into())), None);
            assert_eq!(card.hear(&heard), Some(event));
            assert_eq!(card.hear(&Heard::Closed(7, 2)), None, "the close after {heard:?}");
        }
    }
}
