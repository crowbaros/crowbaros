//! `crowbar-notify`: the person's notification service.
//!
//! The person's session bus starts it the first time an app asks for
//! `org.freedesktop.Notifications`, as the person, in the apps' environment.
//! It takes each notification, makes it plain bounded text, holds a flood
//! back, and passes it to the shell, which draws it with up to two buttons. It
//! offers no markup, no links, no icons, and keeps nothing.

#![forbid(unsafe_code)]

mod limits;
mod link;
mod text;

use crowbar_protocol::notifications::{CloseReason, SOCKET_ENV, ToShell, Urgency, card_actions, timeout_for};
use limits::Limits;
use link::Link;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, sync_channel};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use zbus::blocking::Connection;
use zvariant::{OwnedValue, Value};

use crowbar_protocol::notifications::{BUS_NAME as NAME, OBJECT_PATH as PATH};
/// Where the shell listens, unless `CROWBAR_NOTIFY_SOCKET` says otherwise.
const SHELL_SOCKET: &str = "/run/crowbar-notify/socket";
/// The most `ActionInvoked` and `NotificationClosed` signals waiting to be sent.
const SIGNALS: usize = 256;

/// What the service tells an app it can do: show a body. Buttons are left
/// out, so a browser that would add its own to every notification does not.
const CAPABILITIES: &[&str] = &["body"];

/// How often the log says the service held a flood back.
const HELD_LOG_EVERY: Duration = Duration::from_secs(5);

/// The service's state: the next ID it gives, who sent each open card with
/// buttons, the flood limits, and when the log last said it held some back.
struct State {
    next_id: u32,
    buttoned: Vec<(u32, String)>,
    limits: Limits,
    held_logged: Option<Instant>,
}

impl State {
    fn new(now: Instant) -> Self {
        Self {
            next_id: 1,
            buttoned: Vec::new(),
            limits: Limits::new(now),
            held_logged: None,
        }
    }

    /// Whether to log a notification held back now: once every
    /// [`HELD_LOG_EVERY`] at most, so a flood does not fill the log.
    fn log_held(&mut self, now: Instant) -> bool {
        if self
            .held_logged
            .is_some_and(|at| now.saturating_duration_since(at) < HELD_LOG_EVERY)
        {
            return false;
        }
        self.held_logged = Some(now);
        true
    }

    /// The ID for a notification: the one it replaces, if this service gave
    /// it, or a new one, never 0. A card with buttons is replaced by its own
    /// sender alone. IDs start again with the service, so another app may hold
    /// the same one from before, and a press on its card would reach the first.
    fn id_for(&mut self, replaces_id: u32, sender: &str) -> u32 {
        let anothers = self
            .buttoned
            .iter()
            .any(|(id, owner)| *id == replaces_id && owner != sender);
        if replaces_id != 0 && replaces_id < self.next_id && !anothers {
            return replaces_id;
        }
        let id = self.next_id;
        self.next_id = self.next_id.checked_add(1).unwrap_or(1);
        id
    }

    /// Notes who sent a card the shell was passed, if it has buttons, for as
    /// long as the card is open.
    fn passed_on(&mut self, id: u32, sender: &str, buttons: bool, is_open: impl Fn(u32) -> bool) {
        self.buttoned.retain(|(held, _)| *held != id && is_open(*held));
        if buttons {
            self.buttoned.push((id, sender.to_owned()));
        }
    }
}

struct Notifications {
    state: Mutex<State>,
    link: Link,
    closed: link::OnClosed,
}

/// What a notification becomes on its way to the shell: plain, bounded text,
/// how long it stays, and its buttons. `actions` is as the notification spec
/// has it: a key, then its label, for each.
fn card(
    id: u32,
    app_name: &str,
    summary: &str,
    body: &str,
    urgency: Urgency,
    expire_timeout: i32,
    actions: &[String],
) -> ToShell {
    let app = text::app_name(app_name);
    let labels: Vec<(&str, String)> = actions
        .as_chunks()
        .0
        .iter()
        .map(|[key, label]| (key.as_str(), text::summary(label)))
        .collect();
    ToShell::Show {
        id,
        app: if app.is_empty() { "An app".into() } else { app },
        summary: text::summary(summary),
        body: text::body(body),
        urgency,
        timeout_ms: timeout_for(urgency, i64::from(expire_timeout)).map(|d| d.as_millis() as u64),
        actions: card_actions(labels.iter().map(|(key, label)| (*key, label.as_str()))),
    }
}

/// The `urgency` hint as a number, whatever integer type the app sent.
fn urgency_hint(hints: &HashMap<String, OwnedValue>) -> Option<i64> {
    match &**hints.get("urgency")? {
        Value::U8(n) => Some(i64::from(*n)),
        Value::I16(n) => Some(i64::from(*n)),
        Value::U16(n) => Some(i64::from(*n)),
        Value::I32(n) => Some(i64::from(*n)),
        Value::U32(n) => Some(i64::from(*n)),
        Value::I64(n) => Some(*n),
        Value::U64(n) => i64::try_from(*n).ok(),
        _ => None,
    }
}

#[zbus::interface(name = "org.freedesktop.Notifications")]
impl Notifications {
    #[expect(
        clippy::too_many_arguments,
        reason = "org.freedesktop.Notifications.Notify D-Bus method signature"
    )]
    fn notify(
        &self,
        app_name: String,
        replaces_id: u32,
        app_icon: String,
        summary: String,
        body: String,
        actions: Vec<String>,
        hints: HashMap<String, OwnedValue>,
        expire_timeout: i32,
        #[zbus(header)] call: zbus::message::Header<'_>,
    ) -> u32 {
        let _ = app_icon;
        let sender = call.sender().map_or("", |name| name.as_str());
        let urgency = Urgency::from_hint(urgency_hint(&hints));
        // The flood limits count by the name the card would show.
        let app = text::app_name(&app_name);
        let now = Instant::now();
        let mut state = self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let id = state.id_for(replaces_id, sender);
        if !state.limits.allow(&app, now) {
            let log_held = state.log_held(now);
            drop(state);
            if log_held {
                log::warn!("NOTIFY held back id={id} app={app:?}: too many came at once");
            }
            // Close only a held-back new notification; a held-back update leaves its card open.
            if id != replaces_id {
                (self.closed)(id, CloseReason::Undefined);
            }
            return id;
        }
        let card = card(id, &app_name, &summary, &body, urgency, expire_timeout, &actions);
        let buttons = matches!(&card, ToShell::Show { actions, .. } if !actions.is_empty());
        if self.link.send(card) {
            state.passed_on(id, sender, buttons, |id| self.link.is_open(id));
        }
        id
    }

    fn close_notification(&self, id: u32) {
        self.link.send(ToShell::Close { id });
    }

    fn get_capabilities(&self) -> Vec<String> {
        CAPABILITIES.iter().map(ToString::to_string).collect()
    }

    #[zbus(out_args("name", "vendor", "version", "spec_version"))]
    fn get_server_information(&self) -> (String, String, String, String) {
        (
            "CrowbarOS".into(),
            "CrowbarOS".into(),
            env!("CARGO_PKG_VERSION").into(),
            "1.2".into(),
        )
    }
}

/// How long a signal waits, so an app that is told at once
/// that its notification was not drawn hears it after `Notify` answered.
const SIGNAL_DELAY: Duration = Duration::from_millis(50);

/// What became of a notification.
enum Told {
    Pressed(String),
    Closed(CloseReason),
}

/// Tells the apps what became of each notification, in order, on a thread of
/// its own, each [`SIGNAL_DELAY`] after it happened.
fn send_told(connection: &'static OnceLock<Connection>, waiting: Receiver<(u32, Told, Instant)>) {
    std::thread::spawn(move || {
        for (id, told, at) in waiting {
            std::thread::sleep(at.saturating_duration_since(Instant::now()));
            let Some(connection) = connection.get() else {
                continue;
            };
            let sent = match &told {
                Told::Pressed(key) => connection.emit_signal(None::<&str>, PATH, NAME, "ActionInvoked", &(id, key)),
                Told::Closed(reason) => {
                    connection.emit_signal(None::<&str>, PATH, NAME, "NotificationClosed", &(id, reason.code()))
                }
            };
            if let Err(error) = sent {
                log::warn!("NOTIFY could not tell what became of id={id}: {error}");
            }
        }
    });
}

/// How long the service waits for the shell before it takes its name.
const FIRST_SHELL: Duration = Duration::from_secs(2);
/// How often the service looks whether its bus went.
const BUS_POLL: Duration = Duration::from_millis(500);

fn main() -> Result<(), Box<dyn std::error::Error>> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    if std::env::args().nth(1).as_deref() == Some("--version") {
        println!("crowbar-notify {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    static CONNECTION: OnceLock<Connection> = OnceLock::new();
    let (told, waiting) = sync_channel(SIGNALS);
    send_told(&CONNECTION, waiting);
    let socket = std::env::var_os(SOCKET_ENV).map_or_else(|| PathBuf::from(SHELL_SOCKET), PathBuf::from);
    let pressing = told.clone();
    let pressed: link::OnPressed = Arc::new(move |id, key| {
        let _ = pressing.try_send((id, Told::Pressed(key), Instant::now() + SIGNAL_DELAY));
    });
    let closed: link::OnClosed = Arc::new(move |id, reason| {
        let _ = told.try_send((id, Told::Closed(reason), Instant::now() + SIGNAL_DELAY));
    });
    let link = Link::start(socket, closed.clone(), pressed)?;
    // Wait briefly for the shell before owning the bus name so D-Bus activation holds the first Notify.
    if !link.wait_connected(FIRST_SHELL) {
        log::info!("NOTIFY the shell is not there yet: serving, and dropping until it is");
    }
    let service = Notifications {
        state: Mutex::new(State::new(Instant::now())),
        link,
        closed,
    };
    let connection = zbus::blocking::connection::Builder::session()?
        .serve_at(PATH, service)?
        .name(NAME)?
        .build()?;
    log::info!("NOTIFY serving name={NAME}");
    let connection = CONNECTION.get_or_init(|| connection);
    // Exit when the session bus closes so an orphaned instance cannot hold the shell socket.
    while !connection.is_closed() {
        std::thread::park_timeout(BUS_POLL);
    }
    log::info!("NOTIFY the session bus went: stopping");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crowbar_protocol::notifications::CardAction;

    #[test]
    fn a_card_with_buttons_is_replaced_by_its_own_sender_alone_while_it_is_open() {
        let mut state = State::new(Instant::now());
        let pass_on = |state: &mut State, id, sender, buttons| state.passed_on(id, sender, buttons, |_| true);
        let offer = state.id_for(0, ":1.7");
        pass_on(&mut state, offer, ":1.7", true);
        for _ in 0..1000 {
            let newer = state.id_for(0, ":1.9");
            pass_on(&mut state, newer, ":1.9", true);
        }
        assert_ne!(state.id_for(offer, ":1.9"), offer);
        assert_eq!(state.id_for(offer, ":1.7"), offer);
        let plain = state.id_for(0, ":1.7");
        pass_on(&mut state, plain, ":1.7", false);
        assert_eq!(state.id_for(plain, ":1.9"), plain, "as notify-send replaces its own");
        pass_on(&mut state, offer, ":1.7", false);
        assert_eq!(state.id_for(offer, ":1.9"), offer, "it has no buttons now");
        state.passed_on(plain, ":1.7", true, |_| false);
        assert_eq!(
            state.buttoned,
            [(plain, ":1.7".to_owned())],
            "the closed cards are forgotten"
        );
    }

    #[test]
    fn a_flood_held_back_leaves_an_open_card_its_owner() {
        let (link, _shell, seen) = link::tests::connected_link(16);
        let service = serve(link, &seen);
        let buttons = ["switch", "Switch"];
        let offer = send_as(&service, ":1.7", "Time zone", 0, &buttons);
        for _ in 0..100 {
            send_as(&service, ":1.9", "Flood", 0, &buttons);
        }
        assert!(seen.lock().unwrap().len() >= 90, "the flood was held back");
        assert_ne!(send_as(&service, ":1.9", "Stranger", offer, &buttons), offer);
        assert_eq!(send_as(&service, ":1.7", "Time zone", offer, &buttons), offer);
    }

    #[test]
    fn an_update_held_back_or_not_sent_leaves_its_card_its_owner() {
        let (link, shell, seen) = link::tests::connected_link(1);
        let service = serve(link, &seen);
        let offer = send_as(&service, ":1.7", "Time zone", 0, &["switch", "Switch"]);
        for _ in 0..10 {
            assert_eq!(send_as(&service, ":1.7", "Time zone", offer, &[]), offer);
        }
        assert_eq!(shell.try_iter().count(), 1, "no update went");
        assert_ne!(send_as(&service, ":1.9", "Stranger", offer, &[]), offer);
    }

    #[test]
    fn an_id_is_new_unless_it_replaces_one_this_service_gave() {
        let mut state = State::new(Instant::now());
        assert_eq!(state.id_for(0, ":1.5"), 1);
        assert_eq!(state.id_for(0, ":1.5"), 2);
        assert_eq!(state.id_for(1, ":1.5"), 1);
        assert_eq!(state.id_for(99, ":1.5"), 3);
        state.next_id = u32::MAX;
        assert_eq!(state.id_for(0, ":1.5"), u32::MAX);
        assert_eq!(state.id_for(0, ":1.5"), 1);
    }

    fn serve(link: Link, seen: &link::tests::Seen) -> Notifications {
        let record = seen.clone();
        Notifications {
            state: Mutex::new(State::new(Instant::now())),
            link,
            closed: Arc::new(move |id, reason| record.lock().unwrap().push((id, reason))),
        }
    }

    /// The service with no shell to reach, and what it closed.
    fn service() -> (Notifications, link::tests::Seen) {
        let seen = link::tests::Seen::default();
        let record = seen.clone();
        let closed: link::OnClosed = Arc::new(move |id, reason| record.lock().unwrap().push((id, reason)));
        let path = std::env::temp_dir().join(format!("crowbar-notify-absent-{}.sock", std::process::id()));
        let link = Link::start(path, closed, Arc::new(|_, _| {})).unwrap();
        (serve(link, &seen), seen)
    }

    fn send_as(service: &Notifications, sender: &str, app: &str, replaces_id: u32, actions: &[&str]) -> u32 {
        let call = zbus::message::Message::method_call(PATH, "Notify")
            .unwrap()
            .sender(sender)
            .unwrap()
            .build(&())
            .unwrap();
        service.notify(
            app.into(),
            replaces_id,
            String::new(),
            "s".into(),
            String::new(),
            actions.iter().map(ToString::to_string).collect(),
            HashMap::new(),
            -1,
            call.header(),
        )
    }

    fn send(service: &Notifications, replaces_id: u32) -> u32 {
        send_as(service, ":1.5", "Flood", replaces_id, &[])
    }

    #[test]
    fn a_held_back_update_leaves_its_card_and_a_held_back_new_one_is_closed() {
        let (service, seen) = service();
        let ids: Vec<u32> = (0..limits::APP_BURST).map(|_| send(&service, 0)).collect();
        assert_eq!(ids, [1, 2, 3, 4, 5]);
        assert_eq!(seen.lock().unwrap().len(), 5);
        assert_eq!(send(&service, 3), 3);
        assert_eq!(seen.lock().unwrap().len(), 5, "an update held back closed its card");
        assert_eq!(send(&service, 0), 6);
        assert_eq!(seen.lock().unwrap().last(), Some(&(6, CloseReason::Undefined)));
    }

    #[test]
    fn a_flood_held_back_is_logged_once_every_five_seconds() {
        let start = Instant::now();
        let mut state = State::new(start);
        let logged = (0..1000)
            .filter(|ms| state.log_held(start + Duration::from_millis(*ms * 10)))
            .count();
        assert_eq!(logged, 2);
    }

    #[test]
    fn a_card_is_plain_bounded_text_with_its_time() {
        let shown = card(
            4,
            "<b>Mail</b>",
            "New <a href=\"https://example.org\">message</a>",
            "Hi &amp; bye\u{7}",
            Urgency::Low,
            -1,
            &["default", "Open", "reply", "<b>Reply</b>", "odd"].map(String::from),
        );
        assert_eq!(
            shown,
            ToShell::Show {
                id: 4,
                app: "Mail".into(),
                summary: "New message".into(),
                body: "Hi & bye".into(),
                urgency: Urgency::Low,
                timeout_ms: Some(5000),
                actions: vec![CardAction {
                    key: "reply".into(),
                    label: "Reply".into()
                }],
            }
        );
        let ToShell::Show { app, timeout_ms, .. } = card(5, "  ", "s", "", Urgency::Critical, 3000, &[]) else {
            unreachable!();
        };
        assert_eq!(app, "An app");
        assert_eq!(timeout_ms, None);
    }

    #[test]
    fn urgency_is_read_from_any_integer_hint() {
        let hints =
            |value: Value<'static>| HashMap::from([("urgency".to_string(), OwnedValue::try_from(value).unwrap())]);
        assert_eq!(urgency_hint(&hints(Value::U8(2))), Some(2));
        assert_eq!(urgency_hint(&hints(Value::I32(0))), Some(0));
        assert_eq!(urgency_hint(&hints(Value::from("high"))), None);
        assert_eq!(urgency_hint(&HashMap::new()), None);
    }

    #[test]
    fn the_service_says_it_shows_a_body_and_nothing_more() {
        assert_eq!(CAPABILITIES, ["body"]);
    }
}
