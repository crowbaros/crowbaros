// SPDX-License-Identifier: MIT
//! Tells a program that a system service's objects changed.

use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};
use zbus::blocking::{Connection, MessageIterator, connection::Builder, fdo::DBusProxy};
use zbus::message::Type;
use zbus::{MatchRule, Message};

const DBUS: &str = "org.freedesktop.DBus";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
const OBJECT_MANAGER: &str = "org.freedesktop.DBus.ObjectManager";
const CALL_LIMIT: Duration = Duration::from_secs(5);
const SETTLE: Duration = Duration::from_millis(100);
const MAX_WAIT: Duration = Duration::from_millis(500);

/// Follows one service until it is dropped.
#[derive(Debug)]
pub struct ObjectWatcher {
    connection: Connection,
}

impl ObjectWatcher {
    /// Calls `changed` once after each burst of changes to the objects of
    /// `service`, and when the service starts or stops, until it returns
    /// false. A change made after this returns is never missed, so start it
    /// before the first read.
    pub fn spawn(service: &str, changed: impl FnMut() -> bool + Send + 'static) -> zbus::Result<Self> {
        let connection = Builder::system()?.method_timeout(CALL_LIMIT).build()?;
        let messages = MessageIterator::from(&connection);
        let watcher = Self { connection };
        let (ping, pings) = mpsc::channel();
        thread::Builder::new()
            .name("crowbar-object-watch".into())
            .spawn(move || {
                for message in messages {
                    let Ok(message) = message else { break };
                    if is_change(&message) && ping.send(()).is_err() {
                        break;
                    }
                }
            })?;
        thread::Builder::new()
            .name("crowbar-object-settle".into())
            .spawn(move || coalesce(&pings, SETTLE, MAX_WAIT, changed))?;
        let bus = DBusProxy::new(&watcher.connection)?;
        for rule in rules(service)? {
            bus.add_match_rule(rule)?;
        }
        Ok(watcher)
    }
}

impl Drop for ObjectWatcher {
    fn drop(&mut self) {
        let _ = self.connection.clone().close();
    }
}

fn rules(service: &str) -> zbus::Result<[MatchRule<'_>; 3]> {
    let signal = || MatchRule::builder().msg_type(Type::Signal);
    Ok([
        signal()
            .sender(service)?
            .interface(PROPERTIES)?
            .member("PropertiesChanged")?
            .build(),
        signal().sender(service)?.interface(OBJECT_MANAGER)?.build(),
        signal()
            .sender(DBUS)?
            .interface(DBUS)?
            .member("NameOwnerChanged")?
            .arg(0, service)?
            .build(),
    ])
}

fn is_change(message: &Message) -> bool {
    let header = message.header();
    let named = |interface: &str| header.interface().is_some_and(|name| name.as_str() == interface);
    header.message_type() == Type::Signal
        && (named(PROPERTIES)
            || named(OBJECT_MANAGER)
            || named(DBUS)
                && header
                    .member()
                    .is_some_and(|member| member.as_str() == "NameOwnerChanged"))
}

/// Answers a burst once it has been quiet for `settle`, or after `max_wait`
/// when it does not stop. A ping that comes during `changed` starts the next.
/// Once the watch has ended, a burst still settling is left unanswered.
fn coalesce(pings: &Receiver<()>, settle: Duration, max_wait: Duration, mut changed: impl FnMut() -> bool) {
    while pings.recv().is_ok() {
        let start = Instant::now();
        loop {
            let left = max_wait.saturating_sub(start.elapsed());
            if left.is_zero() {
                break;
            }
            match pings.recv_timeout(settle.min(left)) {
                Ok(()) => {}
                Err(RecvTimeoutError::Timeout) => break,
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
        if !changed() {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rules_ask_for_the_services_objects_and_its_coming_and_going() {
        let rules = rules("org.example.Service").unwrap().map(|rule| rule.to_string());
        for rule in &rules[..2] {
            assert!(rule.contains("sender='org.example.Service'"), "{rule}");
        }
        assert!(rules[2].contains("arg0='org.example.Service'"), "{}", rules[2]);
        assert!(rules.iter().all(|rule| rule.contains("type='signal'")));
    }

    #[test]
    fn only_a_change_to_the_objects_or_to_the_services_owner_counts() {
        let signal =
            |interface: &str, member: &str| Message::signal("/", interface, member).unwrap().build(&()).unwrap();
        for (interface, member, counts) in [
            (PROPERTIES, "PropertiesChanged", true),
            (OBJECT_MANAGER, "InterfacesAdded", true),
            (OBJECT_MANAGER, "InterfacesRemoved", true),
            (DBUS, "NameOwnerChanged", true),
            (DBUS, "NameAcquired", false),
            ("org.example.Other", "PropertiesChanged", false),
        ] {
            assert_eq!(is_change(&signal(interface, member)), counts, "{interface} {member}");
        }
        let call = Message::method_call("/", "GetAll")
            .unwrap()
            .interface(PROPERTIES)
            .unwrap()
            .build(&())
            .unwrap();
        assert!(!is_change(&call));
    }

    #[test]
    fn a_burst_is_answered_once_and_a_change_during_the_answer_is_answered_again() {
        let (ping, pings) = mpsc::channel();
        ping.send(()).unwrap();
        ping.send(()).unwrap();
        let mut answers = 0;
        coalesce(&pings, Duration::ZERO, Duration::MAX, || {
            answers += 1;
            ping.send(()).unwrap();
            answers < 2
        });
        assert_eq!(answers, 2);
    }

    #[test]
    fn a_burst_cut_short_by_the_end_of_the_watch_is_not_answered() {
        let (ping, pings) = mpsc::channel();
        ping.send(()).unwrap();
        drop(ping);
        coalesce(&pings, Duration::MAX, Duration::MAX, || {
            panic!("answered after the watch ended")
        });
    }

    #[test]
    fn a_burst_that_never_stops_is_still_answered_and_a_no_ends_it() {
        let (ping, pings) = mpsc::channel();
        ping.send(()).unwrap();
        ping.send(()).unwrap();
        let mut answers = 0;
        coalesce(&pings, Duration::MAX, Duration::ZERO, || {
            answers += 1;
            false
        });
        assert_eq!(answers, 1);
        assert!(pings.try_recv().is_ok());
    }
}
