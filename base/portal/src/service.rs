//! The backend on the person's session bus: `org.freedesktop.impl.portal.Settings`
//! at the portal's object path, under the name `crowbar.portal` gives the
//! portal, and the signal that tells apps the colour scheme changed.

use crate::appearance::Watcher;
use crate::settings::{self, APPEARANCE, COLOR_SCHEME};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;
use zbus::blocking::{Connection, MessageIterator};
use zbus::fdo::{RequestNameFlags, RequestNameReply};
use zbus::names::BusName;
use zvariant::{OwnedValue, Value};

/// The name `crowbar.portal` gives the portal, and the object path every
/// portal backend serves.
pub const NAME: &str = "org.freedesktop.impl.portal.desktop.crowbar";
pub const PATH: &str = "/org/freedesktop/portal/desktop";
pub const INTERFACE: &str = "org.freedesktop.impl.portal.Settings";

/// How often the saved appearance is looked at, as the desktop's own apps
/// look at it.
pub const INTERVAL: Duration = Duration::from_millis(600);

#[derive(zbus::DBusError, Debug)]
#[zbus(prefix = "org.freedesktop.portal.Error")]
pub enum PortalError {
    #[zbus(error)]
    ZBus(zbus::Error),
    NotFound(String),
}

struct Settings {
    scheme: Arc<AtomicU32>,
}

#[zbus::interface(name = "org.freedesktop.impl.portal.Settings")]
impl Settings {
    fn read_all(&self, namespaces: Vec<String>) -> HashMap<String, HashMap<String, OwnedValue>> {
        settings::read_all(&namespaces, self.scheme.load(Ordering::Relaxed))
    }

    fn read(&self, namespace: &str, key: &str) -> Result<OwnedValue, PortalError> {
        settings::read(namespace, key, self.scheme.load(Ordering::Relaxed))
            .ok_or_else(|| PortalError::NotFound(format!("No setting {namespace} {key}")))
    }

    #[zbus(signal)]
    async fn setting_changed(
        emitter: &zbus::object_server::SignalEmitter<'_>,
        namespace: &str,
        key: &str,
        value: Value<'_>,
    ) -> zbus::Result<()>;

    // Portal interfaces name it in lower case; zbus would say `Version`.
    #[zbus(property, name = "version")]
    fn version(&self) -> u32 {
        1
    }
}

/// Serves the backend on `connection` under `name`, and follows the saved
/// appearance, until the bus closes the connection or the name is lost.
/// A name another backend holds is an error.
pub fn serve(connection: Connection, name: &str, mut watcher: Watcher, interval: Duration) -> Result<(), String> {
    let scheme = Arc::new(AtomicU32::new(watcher.scheme()));
    connection
        .object_server()
        .at(PATH, Settings { scheme: scheme.clone() })
        .map_err(|e| format!("The backend could not serve {PATH}: {e}"))?;
    let lost = MessageIterator::for_match_rule(
        format!("type='signal',sender='org.freedesktop.DBus',member='NameLost',arg0='{name}'").as_str(),
        &connection,
        Some(4),
    )
    .map_err(|e| format!("The backend could not watch its name: {e}"))?;
    // The first backend keeps the name: a second one started by mistake
    // gives up rather than waiting behind it.
    let reply = connection
        .request_name_with_flags(name, RequestNameFlags::DoNotQueue.into())
        .map_err(|e| format!("The backend could not take the name {name}: {e}"))?;
    if !matches!(reply, RequestNameReply::PrimaryOwner | RequestNameReply::AlreadyOwner) {
        return Err(format!("The backend could not take the name {name}: {reply:?}"));
    }
    eprintln!("crowbar-portal: serving {name}, colour scheme {}", watcher.scheme());

    let emitter = connection.clone();
    std::thread::spawn(move || {
        loop {
            std::thread::sleep(interval);
            let Some(new) = watcher.poll() else { continue };
            scheme.store(new, Ordering::Relaxed);
            eprintln!("crowbar-portal: colour scheme {new}");
            let body = (APPEARANCE, COLOR_SCHEME, Value::from(new));
            if let Err(error) = emitter.emit_signal(None::<BusName<'_>>, PATH, INTERFACE, "SettingChanged", &body) {
                eprintln!("crowbar-portal: the change could not be sent: {error}");
            }
        }
    });

    // Waits until the name is lost, as it is when the bus ends, or the bus
    // closes the connection, which ends the iterator.
    let _ = lost.into_iter().next();
    eprintln!("crowbar-portal: the session bus is gone, or took {name}; stopping");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crowbar_theme::ThemeStore;
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command, Stdio};
    use std::time::{Instant, SystemTime, UNIX_EPOCH};

    const DAEMON: &str = "/usr/bin/dbus-daemon";
    /// Set to 1 where a test may start a bus of its own, as CI does. A
    /// person's desktop runs these tests without it, and starts no bus.
    const OPT_IN: &str = "CROWBAR_HOST_BUS_TESTS";
    /// Long enough for anything the tests wait for; a test that waits longer
    /// fails rather than hangs.
    const PATIENCE: Duration = Duration::from_secs(10);

    struct Bus {
        dir: PathBuf,
        daemon: Child,
    }

    impl Bus {
        /// A private bus from the host's daemon, or None unless `OPT_IN` is
        /// 1 and the host has one. It is cut off from the host: its own
        /// configuration, which activates nothing, and an environment of
        /// its own, all in a temporary directory.
        fn start() -> Option<Self> {
            Self::start_if(std::env::var(OPT_IN).as_deref() == Ok("1"))
        }

        fn start_if(opted_in: bool) -> Option<Self> {
            if !opted_in {
                eprintln!("skipped: this test starts a dbus-daemon; set {OPT_IN}=1 to run it");
                return None;
            }
            // Asked for, a bus test that cannot start its bus fails, so it
            // never passes without running.
            assert!(Path::new(DAEMON).exists(), "{OPT_IN}=1, and there is no {DAEMON} here");
            let unique = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
            let dir = std::env::temp_dir().join(format!("crowbar-portal-bus-{}-{unique}", std::process::id()));
            std::fs::create_dir_all(dir.join("crowbaros")).unwrap();
            let config = dir.join("bus.conf");
            std::fs::write(
                &config,
                format!(
                    "<busconfig><type>session</type><listen>unix:path={}</listen><auth>EXTERNAL</auth>\
                     <policy context=\"default\"><allow send_destination=\"*\"/><allow eavesdrop=\"true\"/><allow own=\"*\"/></policy>\
                     </busconfig>",
                    dir.join("bus").display()
                ),
            )
            .unwrap();
            let daemon = Command::new(DAEMON)
                .arg(format!("--config-file={}", config.display()))
                .args(["--nofork", "--nopidfile"])
                .env_clear()
                .env("PATH", "/usr/bin:/bin")
                .env("HOME", &dir)
                .env("XDG_RUNTIME_DIR", &dir)
                .env("XDG_CONFIG_HOME", dir.join("config"))
                .env("XDG_DATA_HOME", dir.join("data"))
                .stdout(Stdio::null())
                .spawn()
                .unwrap();
            let bus = Self { dir, daemon };
            let deadline = Instant::now() + PATIENCE;
            while std::os::unix::net::UnixStream::connect(bus.dir.join("bus")).is_err() {
                assert!(Instant::now() < deadline, "the test bus did not answer");
                std::thread::sleep(Duration::from_millis(20));
            }
            Some(bus)
        }

        fn connect(&self) -> Connection {
            zbus::blocking::connection::Builder::address(
                format!("unix:path={}", self.dir.join("bus").display()).as_str(),
            )
            .unwrap()
            .build()
            .unwrap()
        }

        fn store(&self) -> ThemeStore {
            ThemeStore::new(self.dir.join("crowbaros"), self.dir.join("system"))
        }

        fn save(&self, theme: &str) {
            std::thread::sleep(Duration::from_millis(20));
            let text = format!(
                r#"{{"schema_version":1,"theme":"{theme}","wallpaper":"signal-feather","studio":false,"reduced_motion":true}}"#
            );
            std::fs::write(self.dir.join("crowbaros/appearance.json"), text).unwrap();
        }
    }

    impl Drop for Bus {
        fn drop(&mut self) {
            let _ = self.daemon.kill();
            let _ = self.daemon.wait();
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    const QUICK: Duration = Duration::from_millis(20);

    fn wait_for_name(client: &Connection) {
        let dbus = zbus::blocking::fdo::DBusProxy::new(client).unwrap();
        let deadline = Instant::now() + PATIENCE;
        while !dbus.name_has_owner(NAME.try_into().unwrap()).unwrap() {
            assert!(Instant::now() < deadline, "the backend did not take its name");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn scheme_from(reply: zbus::Message) -> u32 {
        let value: OwnedValue = reply.body().deserialize().unwrap();
        u32::try_from(value).unwrap()
    }

    #[test]
    fn the_backend_answers_on_a_real_bus_and_signals_a_change_once() {
        let Some(bus) = Bus::start() else { return };
        bus.save("dark");
        let served = bus.connect();
        let watcher = Watcher::new(bus.store());
        let serving = std::thread::spawn(move || serve(served, NAME, watcher, QUICK));
        let client = bus.connect();
        wait_for_name(&client);

        let read = |namespace: &str, key: &str| {
            client.call_method(Some(NAME), PATH, Some(INTERFACE), "Read", &(namespace, key))
        };
        assert_eq!(scheme_from(read(APPEARANCE, COLOR_SCHEME).unwrap()), 1);
        let unknown = read(APPEARANCE, "contrast").unwrap_err();
        assert!(
            unknown.to_string().contains("org.freedesktop.portal.Error.NotFound"),
            "{unknown}"
        );
        let all = client
            .call_method(Some(NAME), PATH, Some(INTERFACE), "ReadAll", &(vec![""],))
            .unwrap();
        let all: HashMap<String, HashMap<String, OwnedValue>> = all.body().deserialize().unwrap();
        assert_eq!(u32::try_from(&all[APPEARANCE][COLOR_SCHEME]).unwrap(), 1);
        let version = client
            .call_method(
                Some(NAME),
                PATH,
                Some("org.freedesktop.DBus.Properties"),
                "Get",
                &(INTERFACE, "version"),
            )
            .unwrap();
        assert_eq!(scheme_from(version), 1, "the interface's version");

        let changes = MessageIterator::for_match_rule(
            format!("type='signal',interface='{INTERFACE}',member='SettingChanged'").as_str(),
            &client,
            None,
        )
        .unwrap();
        let (sender, signals) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for message in changes {
                let Ok(message) = message else { break };
                let body: (String, String, OwnedValue) = message.body().deserialize().unwrap();
                if sender.send((body.0, body.1, u32::try_from(body.2).unwrap())).is_err() {
                    break;
                }
            }
        });
        let next = || signals.recv_timeout(PATIENCE).expect("no SettingChanged signal came");
        bus.save("light");
        assert_eq!(next(), (APPEARANCE.to_string(), COLOR_SCHEME.to_string(), 2));
        assert_eq!(scheme_from(read(APPEARANCE, COLOR_SCHEME).unwrap()), 2);

        // Warm Paper is light too: no signal. Dark again is one.
        bus.save("warm-paper");
        std::thread::sleep(QUICK * 10);
        bus.save("dark");
        assert_eq!(next().2, 1);
        assert!(
            signals.recv_timeout(QUICK * 10).is_err(),
            "more than one signal for one change"
        );

        // The backend ends when its bus does.
        drop(client);
        drop(bus);
        let deadline = Instant::now() + PATIENCE;
        while !serving.is_finished() {
            assert!(Instant::now() < deadline, "the backend outlived its bus");
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(serving.join().unwrap(), Ok(()));
    }

    #[test]
    fn no_bus_starts_unless_asked_for() {
        assert!(Bus::start_if(false).is_none());
    }

    #[test]
    fn a_name_already_taken_is_refused() {
        let Some(bus) = Bus::start() else { return };
        let first = bus.connect();
        first.request_name(NAME).unwrap();
        let second = bus.connect();
        let error = serve(second, NAME, Watcher::new(bus.store()), QUICK).unwrap_err();
        assert!(error.contains("could not take the name"), "{error}");
    }
}
