// SPDX-License-Identifier: MIT
//! The card that offers the updates, and what the person does with it.

use crowbar_actions::apps::{AppsStartArgs, StartFor};
use crowbar_actions::vendor_apps::PACKAGES_VENDOR_APPS_LINK;
use crowbar_protocol::notifications::{BUS_NAME as NAME, CloseReason, OBJECT_PATH as PATH};
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, PoisonError};
use zbus::MatchRule;
use zbus::blocking::{Connection, MessageIterator};
use zbus::zvariant::Value;

const PACKAGES: &str = "com.crowbaros.Software.desktop";
/// How long a call to the notification service may take before the link is dropped.
const CALL_TIME: std::time::Duration = std::time::Duration::from_secs(10);

/// The most closes kept while a card is being sent and its ID is not yet known.
const HELD_CLOSES: usize = 64;

/// The card showing and what became of the card before it. Each close is
/// matched to the card it names; a card is replaced under a new ID, and the
/// one it replaces stops counting first, so a late close of it is ignored.
/// The lock on it is never held across a bus call.
#[derive(Debug, Default)]
struct Card {
    /// The card showing, by its ID, or 0.
    shown: u32,
    /// Whether a card is being sent, so a close may name it before its ID is known.
    sending: bool,
    /// The closes that came while a card was being sent: each ID, reason and time.
    held: Vec<(u32, u32, u64)>,
    /// What became of the last card that went, and when.
    went: Option<(Went, u64)>,
}

impl Card {
    /// A close of the card `id` for `reason`, at `at`: what it says of the
    /// person, if it closed the card showing.
    fn closed(&mut self, id: u32, reason: u32, at: u64) -> Option<Went> {
        if id == 0 {
            return None;
        }
        if id != self.shown {
            if self.sending && self.held.len() < HELD_CLOSES {
                self.held.push((id, reason, at));
            }
            return None;
        }
        self.shown = 0;
        let went = went(reason);
        self.went = Some((went, at));
        Some(went)
    }

    /// A new card is about to be sent: the card showing, which it replaces
    /// and which stops counting now, and what became of the card before it.
    fn replace(&mut self) -> (u32, Option<(Went, u64)>) {
        self.sending = true;
        self.held.clear();
        (std::mem::take(&mut self.shown), self.went.take())
    }

    /// The card was sent as `id`, or not at all: a close of it that came
    /// while it was sent counts now, and what it says of the person is given.
    fn sent(&mut self, id: Option<u32>) -> Option<Went> {
        self.sending = false;
        let held = std::mem::take(&mut self.held);
        let id = id?;
        self.shown = id;
        let (_, reason, at) = held.into_iter().find(|(closed, ..)| *closed == id)?;
        self.closed(id, reason, at)
    }
}

/// The person's notification service, and what became of the last card.
pub(crate) struct Notices {
    bus: Mutex<Option<Connection>>,
    /// Held while a card is sent, so its close is matched only once its ID is known.
    card: Arc<Mutex<Card>>,
}

impl Notices {
    /// What became of the last card since this was last asked, and when, if it went.
    pub(crate) fn went(&self) -> Option<(Went, u64)> {
        self.card().went.take()
    }

    fn card(&self) -> std::sync::MutexGuard<'_, Card> {
        self.card.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Shows one card naming each app and its release, in place of the last,
    /// and gives what became of the card before it, if that was not yet asked.
    pub(crate) fn show(&self, available: &BTreeMap<String, String>) -> Result<Option<(Went, u64)>, String> {
        let (summary, body) = words(available);
        let mut bus = self
            .bus
            .lock()
            .map_err(|_| "the notification link was poisoned".to_string())?;
        if bus.as_ref().is_some_and(|connection| connection.inner().is_closed()) {
            *bus = None;
        }
        if bus.is_none() {
            self.card().shown = 0;
            *bus = Some(self.connect()?);
        }
        let Some(connection) = bus.as_ref() else {
            return Err("no session bus".into());
        };
        let (replaced, before) = self.card().replace();
        if replaced != 0 {
            let _ = connection.call_method(Some(NAME), PATH, Some(NAME), "CloseNotification", &(replaced,));
        }
        let actions: [&str; 0] = [];
        let hints = HashMap::<&str, Value<'_>>::new();
        let reply = connection.call_method(
            Some(NAME),
            PATH,
            Some(NAME),
            "Notify",
            &(
                "Packages",
                0u32,
                "",
                summary.as_str(),
                body.as_str(),
                actions.as_slice(),
                hints,
                -1i32,
            ),
        );
        let id: u32 = match reply.and_then(|message| message.body().deserialize()) {
            Ok(id) => id,
            Err(error) => {
                {
                    let mut card = self.card();
                    card.sent(None);
                    card.went = before;
                }
                if let Some(connection) = bus.take() {
                    let _ = zbus::block_on(connection.inner().clone().close());
                }
                return Err(error.to_string());
            }
        };
        if self.card().sent(Some(id)) == Some(Went::Clicked) {
            open_packages();
        }
        eprintln!(
            "offered updates for {}",
            available.keys().cloned().collect::<Vec<_>>().join(", ")
        );
        Ok(before)
    }

    /// Connects to the session bus and listens there for each card going away.
    fn connect(&self) -> Result<Connection, String> {
        let connection = zbus::blocking::connection::Builder::session()
            .map(|builder| builder.method_timeout(CALL_TIME))
            .and_then(zbus::blocking::connection::Builder::build)
            .map_err(|e| format!("no session bus: {e}"))?;
        let rule = MatchRule::builder()
            .msg_type(zbus::message::Type::Signal)
            .sender(NAME)
            .and_then(|rule| rule.path(PATH))
            .and_then(|rule| rule.interface(NAME))
            .and_then(|rule| rule.member("NotificationClosed"))
            .map_err(|e| e.to_string())?
            .build();
        let closes = MessageIterator::for_match_rule(rule, &connection, Some(16)).map_err(|e| e.to_string())?;
        let card = Arc::clone(&self.card);
        std::thread::Builder::new()
            .name("vendor-updates-closes".into())
            .spawn(move || {
                for message in closes.flatten() {
                    let Ok((id, reason)) = message.body().deserialize::<(u32, u32)>() else {
                        continue;
                    };
                    let went = card
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .closed(id, reason, crate::now());
                    if went == Some(Went::Clicked) {
                        open_packages();
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(connection)
    }
}

/// The link to the notification service, which connects on the first card.
pub(crate) fn start() -> Notices {
    Notices {
        bus: Mutex::new(None),
        card: Arc::default(),
    }
}

/// What a card's going away says of the person.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Went {
    Clicked,
    Seen,
    Unseen,
}

fn went(reason: u32) -> Went {
    if reason == CloseReason::Dismissed.code() {
        Went::Clicked
    } else if reason == CloseReason::Expired.code() || reason == CloseReason::Closed.code() {
        Went::Seen
    } else {
        Went::Unseen
    }
}

fn open_packages() {
    if let Err(error) = crowbar_actions::apps::start(&packages_on_vendor_apps()) {
        eprintln!("could not open Packages on Vendor apps: {}", error.message);
    }
}

/// What starts Packages on Vendor apps.
fn packages_on_vendor_apps() -> AppsStartArgs {
    AppsStartArgs {
        id: PACKAGES.into(),
        files: Vec::new(),
        link: Some(PACKAGES_VENDOR_APPS_LINK.into()),
        start_for: Some(StartFor::Person),
    }
}

/// The card's summary and body for these apps and releases.
fn words(available: &BTreeMap<String, String>) -> (String, String) {
    let names: Vec<&str> = available.keys().map(String::as_str).collect();
    let summary = match names.as_slice() {
        [one] => format!("An update for {one}"),
        [rest @ .., last] => format!("Updates for {} and {last}", rest.join(", ")),
        [] => "Vendor app updates".to_string(),
    };
    let mut body: Vec<String> = available
        .iter()
        .map(|(name, release)| format!("{name} {release}"))
        .collect();
    body.push("Click to update in Packages.".into());
    (summary, body.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn available(apps: &[(&str, &str)]) -> BTreeMap<String, String> {
        apps.iter()
            .map(|(name, release)| (name.to_string(), release.to_string()))
            .collect()
    }

    #[test]
    fn the_card_names_each_app_and_its_release() {
        assert_eq!(
            words(&available(&[("codex", "rust-v0.2.0")])),
            (
                "An update for codex".into(),
                "codex rust-v0.2.0\nClick to update in Packages.".into()
            )
        );
        assert_eq!(
            words(&available(&[("ghostty", "1.2"), ("codex", "rust-v0.2.0")])).0,
            "Updates for codex and ghostty"
        );
        assert_eq!(
            words(&available(&[("ghostty", "1"), ("codex", "2"), ("cursor", "3")])).0,
            "Updates for codex, cursor and ghostty"
        );
    }

    #[test]
    fn a_click_starts_packages_by_its_launcher_entry_with_the_vendor_apps_link() {
        let args = packages_on_vendor_apps();
        let entry = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../apps/software/packaging")
            .join(&args.id);
        let text = std::fs::read_to_string(&entry).unwrap();
        assert!(text.lines().any(|line| line == "Exec=crowbaros-software %u"), "{text}");
        assert!(crowbar_actions::apps::is_valid_uri(args.link.as_deref().unwrap()));
        assert_eq!(args.start_for, Some(StartFor::Person));
    }

    #[test]
    fn a_close_counts_only_for_the_card_showing_and_a_replaced_card_s_close_is_ignored() {
        let unseen = CloseReason::Undefined.code();
        let mut card = Card::default();
        assert_eq!(card.closed(7, unseen, 1), None, "no card showing");

        card.shown = 7;
        assert_eq!(card.closed(7, unseen, 2), Some(Went::Unseen));
        assert_eq!(card.closed(7, unseen, 3), None, "a card closes once");
        assert_eq!(
            card.replace(),
            (0, Some((Went::Unseen, 2))),
            "the next card is sent knowing it"
        );
        card.shown = 8;

        assert_eq!(card.replace(), (8, None), "a card still showing is replaced");
        assert_eq!(
            card.closed(8, unseen, 4),
            None,
            "the replaced card's late close is ignored"
        );
        card.shown = 9;
        assert_eq!(card.closed(9, CloseReason::Dismissed.code(), 5), Some(Went::Clicked));
        assert_eq!(card.went.take(), Some((Went::Clicked, 5)));
    }

    #[test]
    fn a_close_that_comes_before_its_card_s_id_is_known_counts_once_the_id_is() {
        let unseen = CloseReason::Undefined.code();
        let mut card = Card {
            shown: 3,
            ..Card::default()
        };
        assert_eq!(card.replace(), (3, None));
        assert_eq!(card.closed(3, unseen, 1), None, "the card replaced stopped counting");
        assert_eq!(card.closed(4, unseen, 2), None, "the new card's ID is not known yet");
        assert_eq!(card.closed(5, CloseReason::Dismissed.code(), 3), None);
        assert_eq!(
            card.sent(Some(5)),
            Some(Went::Clicked),
            "the close of the card sent counts"
        );
        assert_eq!(card.went.take(), Some((Went::Clicked, 3)));
        assert_eq!(card.shown, 0);
        assert!(card.held.is_empty());

        card.replace();
        for id in 100..100 + 2 * HELD_CLOSES as u32 {
            card.closed(id, unseen, 4);
        }
        assert_eq!(card.held.len(), HELD_CLOSES, "held closes are bounded");
        assert_eq!(card.sent(None), None, "a card never sent takes no close");
        assert!(!card.sending && card.held.is_empty());
        assert_eq!(card.closed(7, unseen, 5), None, "no card sending keeps no close");
        assert!(card.held.is_empty());
    }

    #[test]
    fn a_click_opens_packages_and_a_card_never_drawn_is_unseen() {
        assert_eq!(went(CloseReason::Dismissed.code()), Went::Clicked);
        assert_eq!(went(CloseReason::Expired.code()), Went::Seen);
        assert_eq!(went(CloseReason::Closed.code()), Went::Seen);
        assert_eq!(went(CloseReason::Undefined.code()), Went::Unseen);
        assert_eq!(went(99), Went::Unseen);
    }
}
