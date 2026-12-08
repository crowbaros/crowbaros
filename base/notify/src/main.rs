//! `crowbar-notify`: the person's notification service (ADR 0041).
//!
//! The person's session bus starts it the first time an app asks for
//! `org.freedesktop.Notifications`, as the person, in the apps' environment.
//! It takes each notification, makes it plain bounded text, holds a flood
//! back, and passes it to the shell, which draws it. It offers no actions,
//! no markup, no links, no icons, and keeps nothing.

#![forbid(unsafe_code)]

mod limits;
mod link;
mod text;

use crowbar_protocol::notifications::{CloseReason, ToShell, Urgency, timeout_for};
use limits::Limits;
use link::Link;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, sync_channel};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use zbus::blocking::Connection;
use zvariant::{OwnedValue, Value};

const NAME: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";
/// Where the shell listens, unless `CROWBAR_NOTIFY_SOCKET` says otherwise.
const SHELL_SOCKET: &str = "/run/crowbar-notify/socket";
/// The most `NotificationClosed` signals waiting to be sent.
const SIGNALS: usize = 256;

/// What the service tells an app it can do: show a body, and nothing more.
const CAPABILITIES: &[&str] = &["body"];

/// How often the log says the service held a flood back.
const HELD_LOG_EVERY: Duration = Duration::from_secs(5);

/// The service's state: the next ID it gives, the flood limits, and when
/// the log last said it held some back.
struct State {
    next_id: u32,
    limits: Limits,
    held_logged: Option<Instant>,
}

impl State {
    fn new(now: Instant) -> Self {
        Self {
            next_id: 1,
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
    /// it, or a new one, never 0.
    fn id_for(&mut self, replaces_id: u32) -> u32 {
        if replaces_id != 0 && replaces_id < self.next_id {
            return replaces_id;
        }
        let id = self.next_id;
        self.next_id = self.next_id.checked_add(1).unwrap_or(1);
        id
    }
}

struct Notifications {
    state: Mutex<State>,
    link: Link,
    closed: link::OnClosed,
}

/// What a notification becomes on its way to the shell: plain, bounded text,
/// and how long it stays.
fn card(id: u32, app_name: &str, summary: &str, body: &str, urgency: Urgency, expire_timeout: i32) -> ToShell {
    let app = text::app_name(app_name);
    ToShell::Show {
        id,
        app: if app.is_empty() { "An app".into() } else { app },
        summary: text::summary(summary),
        body: text::body(body),
        urgency,
        timeout_ms: timeout_for(urgency, i64::from(expire_timeout)).map(|d| d.as_millis() as u64),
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
    ) -> u32 {
        let _ = (app_icon, actions);
        let urgency = Urgency::from_hint(urgency_hint(&hints));
        // The flood limits count by the name the card would show.
        let app = text::app_name(&app_name);
        let now = Instant::now();
        let (id, allowed, log_held) = {
            let mut state = self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            let allowed = state.limits.allow(&app, now);
            let log_held = !allowed && state.log_held(now);
            (state.id_for(replaces_id), allowed, log_held)
        };
        if !allowed {
            if log_held {
                log::warn!("NOTIFY held back id={id} app={app:?}: too many came at once");
            }
            // Close only a held-back new notification; a held-back update leaves its card open.
            if id != replaces_id {
                (self.closed)(id, CloseReason::Undefined);
            }
            return id;
        }
        self.link
            .send(card(id, &app_name, &summary, &body, urgency, expire_timeout));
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

/// How long a `NotificationClosed` waits, so an app that is told at once
/// that its notification was not drawn hears it after `Notify` answered.
const SIGNAL_DELAY: Duration = Duration::from_millis(50);

/// A notification that went away, and when it may be told.
type Closed = (u32, CloseReason, Instant);

/// Sends `NotificationClosed` for each notification that went away, on a
/// thread of its own, each [`SIGNAL_DELAY`] after it went.
fn send_closed(connection: &'static OnceLock<Connection>, waiting: Receiver<Closed>) {
    std::thread::spawn(move || {
        for (id, reason, at) in waiting {
            std::thread::sleep(at.saturating_duration_since(Instant::now()));
            let Some(connection) = connection.get() else {
                continue;
            };
            if let Err(error) =
                connection.emit_signal(None::<&str>, PATH, NAME, "NotificationClosed", &(id, reason.code()))
            {
                log::warn!("NOTIFY could not send NotificationClosed id={id}: {error}");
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
    let (closed, waiting) = sync_channel(SIGNALS);
    send_closed(&CONNECTION, waiting);
    let socket = std::env::var_os("CROWBAR_NOTIFY_SOCKET")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(SHELL_SOCKET));
    let closed: link::OnClosed = Arc::new(move |id, reason| {
        let _ = closed.try_send((id, reason, Instant::now() + SIGNAL_DELAY));
    });
    let link = Link::start(socket, closed.clone())?;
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

    #[test]
    fn an_id_is_new_unless_it_replaces_one_this_service_gave() {
        let mut state = State::new(Instant::now());
        assert_eq!(state.id_for(0), 1);
        assert_eq!(state.id_for(0), 2);
        assert_eq!(state.id_for(1), 1);
        assert_eq!(state.id_for(99), 3);
        state.next_id = u32::MAX;
        assert_eq!(state.id_for(0), u32::MAX);
        assert_eq!(state.id_for(0), 1);
    }

    type Seen = Arc<Mutex<Vec<(u32, CloseReason)>>>;

    /// The service with no shell to reach, and what it closed.
    fn service() -> (Notifications, Seen) {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let record = seen.clone();
        let closed: link::OnClosed = Arc::new(move |id, reason| record.lock().unwrap().push((id, reason)));
        let path = std::env::temp_dir().join(format!("crowbar-notify-absent-{}.sock", std::process::id()));
        let service = Notifications {
            state: Mutex::new(State::new(Instant::now())),
            link: Link::start(path, closed.clone()).unwrap(),
            closed,
        };
        (service, seen)
    }

    fn send(service: &Notifications, replaces_id: u32) -> u32 {
        service.notify(
            "Flood".into(),
            replaces_id,
            String::new(),
            "s".into(),
            String::new(),
            vec![],
            HashMap::new(),
            -1,
        )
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
            }
        );
        let ToShell::Show { app, timeout_ms, .. } = card(5, "  ", "s", "", Urgency::Critical, 3000) else {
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
    fn the_service_offers_a_body_and_nothing_more() {
        assert_eq!(CAPABILITIES, ["body"]);
    }
}
