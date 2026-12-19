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

/// The person's notification service, and what became of the last card.
pub(crate) struct Notices {
    bus: Mutex<Option<Connection>>,
    /// The card showing, by its ID, or 0. Held while a card is sent, so its
    /// close is matched only once its ID is known.
    shown: Arc<Mutex<u32>>,
    /// What became of the last card, and when, in seconds since the epoch.
    went: Arc<Mutex<Option<(Went, u64)>>>,
}

impl Notices {
    /// What became of the last card since this was last asked, and when, if it went.
    pub(crate) fn went(&self) -> Option<(Went, u64)> {
        self.went.lock().unwrap_or_else(PoisonError::into_inner).take()
    }

    /// Shows one card naming each app and its release, in place of the last.
    pub(crate) fn show(&self, available: &BTreeMap<String, String>) -> Result<(), String> {
        let (summary, body) = words(available);
        let mut bus = self
            .bus
            .lock()
            .map_err(|_| "the notification link was poisoned".to_string())?;
        if bus.as_ref().is_some_and(|connection| connection.inner().is_closed()) {
            *bus = None;
            *self.shown.lock().unwrap_or_else(PoisonError::into_inner) = 0;
        }
        if bus.is_none() {
            *bus = Some(self.connect()?);
        }
        let Some(connection) = bus.as_ref() else {
            return Err("no session bus".into());
        };
        let actions: [&str; 0] = [];
        let hints = HashMap::<&str, Value<'_>>::new();
        let mut shown = self.shown.lock().unwrap_or_else(PoisonError::into_inner);
        let reply = connection.call_method(
            Some(NAME),
            PATH,
            Some(NAME),
            "Notify",
            &(
                "Packages",
                *shown,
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
                *shown = 0;
                drop(shown);
                if let Some(connection) = bus.take() {
                    let _ = zbus::block_on(connection.inner().clone().close());
                }
                return Err(error.to_string());
            }
        };
        *shown = id;
        drop(shown);
        eprintln!(
            "offered updates for {}",
            available.keys().cloned().collect::<Vec<_>>().join(", ")
        );
        Ok(())
    }

    /// Connects to the session bus and listens there for each card going away.
    fn connect(&self) -> Result<Connection, String> {
        let connection = Connection::session().map_err(|e| format!("no session bus: {e}"))?;
        let rule = MatchRule::builder()
            .msg_type(zbus::message::Type::Signal)
            .sender(NAME)
            .and_then(|rule| rule.path(PATH))
            .and_then(|rule| rule.interface(NAME))
            .and_then(|rule| rule.member("NotificationClosed"))
            .map_err(|e| e.to_string())?
            .build();
        let closes = MessageIterator::for_match_rule(rule, &connection, Some(16)).map_err(|e| e.to_string())?;
        let (shown, went_to) = (Arc::clone(&self.shown), Arc::clone(&self.went));
        std::thread::Builder::new()
            .name("vendor-updates-closes".into())
            .spawn(move || {
                for message in closes.flatten() {
                    let Ok((id, reason)) = message.body().deserialize::<(u32, u32)>() else {
                        continue;
                    };
                    {
                        let mut shown = shown.lock().unwrap_or_else(PoisonError::into_inner);
                        if id == 0 || *shown != id {
                            continue;
                        }
                        *shown = 0;
                    }
                    let went = went(reason);
                    if went == Went::Clicked {
                        open_packages();
                    }
                    *went_to.lock().unwrap_or_else(PoisonError::into_inner) = Some((went, crate::now()));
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
        shown: Arc::default(),
        went: Arc::default(),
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
    fn a_click_opens_packages_and_a_card_never_drawn_is_unseen() {
        assert_eq!(went(CloseReason::Dismissed.code()), Went::Clicked);
        assert_eq!(went(CloseReason::Expired.code()), Went::Seen);
        assert_eq!(went(CloseReason::Closed.code()), Went::Seen);
        assert_eq!(went(CloseReason::Undefined.code()), Went::Unseen);
        assert_eq!(went(99), Went::Unseen);
    }
}
