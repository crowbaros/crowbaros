// SPDX-License-Identifier: MIT

use super::*;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::Instant;

const SERVICE: &str = ":1.7";

fn up() -> Card {
    Card {
        connection: 2,
        owner: SERVICE.into(),
        id: 7,
    }
}

fn notices(card: Card) -> Notices<Heard> {
    let mut notices = Notices::new(channel().0);
    notices.card = Some(card);
    notices
}

fn pressed(owner: &str, id: u32, key: &str) -> Said {
    Said::Pressed {
        owner: owner.into(),
        id,
        key: key.into(),
    }
}

fn closed(owner: &str, id: u32, reason: CloseReason) -> Said {
    Said::Closed {
        owner: owner.into(),
        id,
        reason: reason.code(),
    }
}

#[test]
fn only_the_offers_own_card_and_its_two_buttons_count_and_once() {
    for (said, event) in [
        (pressed(SERVICE, 7, SWITCH), Event::Pressed(Choice::Switch)),
        (pressed(SERVICE, 7, KEEP), Event::Pressed(Choice::Keep)),
        (closed(SERVICE, 7, CloseReason::Dismissed), Event::Gone { seen: true }),
        (closed(SERVICE, 7, CloseReason::Expired), Event::Gone { seen: true }),
        (closed(SERVICE, 7, CloseReason::Undefined), Event::Gone { seen: false }),
        (Said::OwnerGone(SERVICE.into()), Event::Gone { seen: false }),
        (Said::BusGone, Event::Gone { seen: false }),
    ] {
        let mut notices = notices(up());
        let mut hear = |connection, said| notices.hear(&Heard { connection, said });
        for other in [
            pressed(SERVICE, 8, SWITCH),
            closed(SERVICE, 8, CloseReason::Dismissed),
            pressed(SERVICE, 7, "default"),
        ] {
            assert_eq!(hear(2, other), None);
        }
        assert_eq!(hear(2, said.clone()), Some(event));
        assert_eq!(
            hear(2, closed(SERVICE, 7, CloseReason::Dismissed)),
            None,
            "after {said:?}"
        );
    }
}

#[test]
fn a_word_from_an_older_connection_or_an_earlier_service_leaves_the_card_up() {
    let mut notices = notices(up());
    for (connection, said) in [
        (1, Said::BusGone),
        (1, Said::OwnerGone(SERVICE.into())),
        (1, pressed(SERVICE, 7, SWITCH)),
        (1, closed(SERVICE, 7, CloseReason::Dismissed)),
        (2, Said::OwnerGone(":1.3".into())),
        (2, pressed(":1.3", 7, SWITCH)),
        (2, closed(":1.3", 7, CloseReason::Undefined)),
    ] {
        let heard = Heard { connection, said };
        assert_eq!(notices.hear(&heard), None, "{heard:?}");
    }
    assert_eq!(notices.card, Some(up()));
}

struct Bus {
    dir: tempfile::TempDir,
    daemon: Child,
}

impl Bus {
    fn start() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("bus.conf");
        let address = format!("unix:path={}", dir.path().join("bus").display());
        std::fs::write(
            &config,
            format!(
                "<busconfig><type>session</type><listen>{address}</listen><auth>EXTERNAL</auth>\
                 <policy context=\"default\"><allow send_destination=\"*\"/><allow eavesdrop=\"true\"/>\
                 <allow own=\"*\"/></policy></busconfig>"
            ),
        )
        .unwrap();
        let daemon = Command::new("/usr/bin/dbus-daemon")
            .arg(format!("--config-file={}", config.display()))
            .args(["--nofork", "--nopidfile"])
            .env_clear()
            .env("HOME", dir.path())
            .env("XDG_RUNTIME_DIR", dir.path())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let bus = Self { dir, daemon };
        let deadline = Instant::now() + CALL_TIME;
        while std::os::unix::net::UnixStream::connect(bus.dir.path().join("bus")).is_err() {
            assert!(Instant::now() < deadline, "the test bus did not answer");
            std::thread::sleep(Duration::from_millis(20));
        }
        bus
    }

    fn builder(&self) -> Builder<'static> {
        Builder::address(format!("unix:path={}", self.dir.path().join("bus").display()).as_str()).unwrap()
    }

    fn service(&self) -> Connection {
        let service = self.builder().build().unwrap();
        answer_calls(&service);
        service.request_name(BUS_NAME).unwrap();
        service
    }

    fn stop(&mut self) {
        let _ = self.daemon.kill();
        let _ = self.daemon.wait();
    }
}

impl Drop for Bus {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Answers each `Notify` on `bus` with the same ID, as a notification service
/// that starts again does.
fn answer_calls(bus: &Connection) {
    type Notify = (
        String,
        u32,
        String,
        String,
        String,
        Vec<String>,
        HashMap<String, zbus::zvariant::OwnedValue>,
        i32,
    );
    let (calls, bus) = (MessageIterator::from(bus), bus.clone());
    std::thread::spawn(move || {
        for call in calls.flatten() {
            let header = call.header();
            if header.member().is_some_and(|member| member == "Notify") {
                let asked: Notify = call.body().deserialize().unwrap();
                assert_eq!(asked.5, ["switch", "Switch", "keep", "Keep"]);
                bus.reply(&header, &1u32).unwrap();
            }
        }
    });
}

fn next(notices: &mut Notices<Heard>, waiting: &Receiver<Heard>) -> Event {
    loop {
        let heard = waiting.recv_timeout(CALL_TIME).expect("nothing more was heard");
        if let Some(event) = notices.hear(&heard) {
            return event;
        }
    }
}

/// It starts a bus of its own and never reaches the person's, and runs only
/// where `CROWBAR_HOST_BUS_TESTS=1` asks for it, as CI does.
#[test]
fn over_a_real_bus_a_press_is_heard_and_a_service_or_bus_that_goes_takes_its_card() {
    if std::env::var("CROWBAR_HOST_BUS_TESTS").as_deref() != Ok("1") {
        eprintln!("skipped: CROWBAR_HOST_BUS_TESTS=1 runs it on a bus of its own");
        return;
    }
    assert!(Path::new("/usr/bin/dbus-daemon").exists());
    let mut bus = Bus::start();
    let (heard, waiting) = channel();
    let mut notices = Notices::new(heard);
    notices.connect(bus.builder()).unwrap();
    let words = Words {
        summary: "Switch to Paris time?".into(),
        body: String::new(),
    };

    let first = bus.service();
    notices.offer(&words).unwrap();
    first
        .emit_signal(None::<&str>, OBJECT_PATH, BUS_NAME, "ActionInvoked", &(1u32, SWITCH))
        .unwrap();
    assert_eq!(next(&mut notices, &waiting), Event::Pressed(Choice::Switch));

    notices.offer(&words).unwrap();
    first.close().unwrap();
    assert_eq!(
        next(&mut notices, &waiting),
        Event::Gone { seen: false },
        "the service went"
    );

    let second = bus.service();
    notices.offer(&words).unwrap();
    assert!(
        waiting.recv_timeout(Duration::from_millis(300)).is_err(),
        "the new service's start"
    );
    second
        .emit_signal(None::<&str>, OBJECT_PATH, BUS_NAME, "NotificationClosed", &(1u32, 2u32))
        .unwrap();
    assert_eq!(next(&mut notices, &waiting), Event::Gone { seen: true });

    notices.offer(&words).unwrap();
    bus.stop();
    assert_eq!(
        next(&mut notices, &waiting),
        Event::Gone { seen: false },
        "the bus went"
    );
}
