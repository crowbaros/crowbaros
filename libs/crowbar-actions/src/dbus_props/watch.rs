// SPDX-License-Identifier: MIT
//! Tells a program that a system service's objects changed.

use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread::{self, JoinHandle};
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
        Self::through(Builder::system, service, changed).map(|(watcher, _)| watcher)
    }

    /// Watches over the connection `connector` opens, and gives the threads
    /// that read and settle the changes too.
    fn through(
        connector: impl FnOnce() -> zbus::Result<Builder<'static>>,
        service: &str,
        changed: impl FnMut() -> bool + Send + 'static,
    ) -> zbus::Result<(Self, [JoinHandle<()>; 2])> {
        let connection = connector()?.method_timeout(CALL_LIMIT).build()?;
        let messages = MessageIterator::from(&connection);
        let settled = connection.clone();
        let watcher = Self { connection };
        let (ping, pings) = mpsc::channel();
        let reader = thread::Builder::new()
            .name("crowbar-object-watch".into())
            .spawn(move || {
                for message in messages {
                    let Ok(message) = message else { break };
                    if is_change(&message) && ping.send(()).is_err() {
                        break;
                    }
                }
            })?;
        let settler = thread::Builder::new()
            .name("crowbar-object-settle".into())
            .spawn(move || {
                coalesce(&pings, SETTLE, MAX_WAIT, changed);
                let _ = settled.close();
            })?;
        let bus = DBusProxy::new(&watcher.connection)?;
        for rule in rules(service)? {
            bus.add_match_rule(rule)?;
        }
        Ok((watcher, [reader, settler]))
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
    use std::os::unix::net::UnixListener;
    use std::path::PathBuf;

    const SERVICE: &str = "org.example.Service";
    const LIMIT: Duration = Duration::from_secs(20);

    /// A stand-in bus on a private socket. It sends `burst` changes before it
    /// answers each rule, and one more for each word on `more`.
    fn bus(path: PathBuf, burst: usize) -> mpsc::Sender<()> {
        let listener = UnixListener::bind(path).unwrap();
        let (more, asked) = mpsc::channel();
        thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let calls = Builder::async_io_unix_stream(stream)
                .server("0123456789abcdef0123456789abcdef")
                .unwrap()
                .p2p()
                .build_message_iterator()
                .unwrap();
            let connection = Connection::from(&calls);
            let change = |connection: &Connection| {
                connection.emit_signal(None::<&str>, "/", PROPERTIES, "PropertiesChanged", &())
            };
            let telling = connection.clone();
            thread::spawn(move || {
                while asked.recv().is_ok() {
                    let _ = change(&telling);
                }
            });
            for call in calls {
                let Ok(call) = call else { break };
                let header = call.header();
                match header.member().map_or("", |member| member.as_str()) {
                    "Hello" => connection.reply(&header, &":1.7").unwrap(),
                    "AddMatch" => {
                        for _ in 0..burst {
                            change(&connection).unwrap();
                        }
                        connection.reply(&header, &()).unwrap();
                    }
                    _ => {}
                }
            }
        });
        more
    }

    fn follow(
        path: &std::path::Path,
        changed: impl FnMut() -> bool + Send + 'static,
    ) -> (ObjectWatcher, [JoinHandle<()>; 2]) {
        let address = format!("unix:path={}", path.display());
        ObjectWatcher::through(|| Builder::address(address.as_str()), SERVICE, changed).unwrap()
    }

    fn end(threads: &[JoinHandle<()>; 2]) -> bool {
        let until = Instant::now() + LIMIT;
        while Instant::now() < until {
            if threads.iter().all(JoinHandle::is_finished) {
                return true;
            }
            thread::sleep(Duration::from_millis(5));
        }
        false
    }

    #[test]
    fn a_change_sent_while_the_rules_are_added_is_neither_lost_nor_in_the_way() {
        let dir = tempfile::tempdir().unwrap();
        for burst in [1, 500] {
            let path = dir.path().join(format!("bus-{burst}"));
            let _more = bus(path.clone(), burst);
            let (tell, told) = mpsc::channel();
            let (_watcher, _) = follow(&path, move || tell.send(()).is_ok());
            assert_eq!(told.recv_timeout(LIMIT), Ok(()), "{burst}");
        }
    }

    #[test]
    fn dropping_the_watcher_ends_both_threads() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bus");
        let _more = bus(path.clone(), 0);
        let (watcher, threads) = follow(&path, || true);
        assert!(!threads.iter().any(JoinHandle::is_finished));
        drop(watcher);
        assert!(end(&threads));
    }

    #[test]
    fn a_no_ends_both_threads_with_the_watcher_still_held() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bus");
        let more = bus(path.clone(), 0);
        let (_watcher, threads) = follow(&path, || false);
        assert!(!threads.iter().any(JoinHandle::is_finished));
        more.send(()).unwrap();
        assert!(end(&threads));
    }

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
