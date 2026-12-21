//! The backend on the person's session bus: Settings and FileChooser
//! at the portal's object path, under the name `crowbar.portal` gives the
//! portal, and the signal that tells apps when a setting changes.

use crate::appearance::{Appearance, Watcher};
use crate::settings;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use zbus::blocking::{Connection, MessageIterator};
use zbus::fdo::{RequestNameFlags, RequestNameReply};
use zbus::names::BusName;
use zvariant::{OwnedValue, Value};

/// The name `crowbar.portal` gives the portal, and the object path every
/// portal backend serves.
pub(crate) const NAME: &str = "org.freedesktop.impl.portal.desktop.crowbar";
const PATH: &str = "/org/freedesktop/portal/desktop";
const INTERFACE: &str = "org.freedesktop.impl.portal.Settings";

#[derive(zbus::DBusError, Debug)]
#[zbus(prefix = "org.freedesktop.portal.Error")]
enum PortalError {
    #[zbus(error)]
    ZBus(zbus::Error),
    NotFound(String),
}

struct Settings {
    appearance: Arc<Mutex<Appearance>>,
}

impl Settings {
    fn current(&self) -> Appearance {
        *self.appearance.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[zbus::interface(name = "org.freedesktop.impl.portal.Settings")]
impl Settings {
    fn read_all(&self, namespaces: Vec<String>) -> HashMap<String, HashMap<String, OwnedValue>> {
        settings::read_all(&namespaces, self.current())
    }

    fn read(&self, namespace: &str, key: &str) -> Result<OwnedValue, PortalError> {
        settings::read(namespace, key, self.current())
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
pub(crate) fn serve(connection: Connection, name: &str, watcher: Watcher) -> Result<(), String> {
    let appearance = Arc::new(Mutex::new(watcher.current()));
    connection
        .object_server()
        .at(
            PATH,
            Settings {
                appearance: appearance.clone(),
            },
        )
        .map_err(|e| format!("The backend could not serve {PATH}: {e}"))?;
    connection
        .object_server()
        .at(PATH, crate::chooser::FileChooser::default())
        .map_err(|e| e.to_string())?;
    let lost = MessageIterator::for_match_rule(
        format!("type='signal',sender='org.freedesktop.DBus',member='NameLost',arg0='{name}'").as_str(),
        &connection,
        Some(4),
    )
    .map_err(|e| format!("The backend could not watch its name: {e}"))?;
    // Use DoNotQueue so a duplicate backend fails immediately instead of queuing.
    let reply = connection
        .request_name_with_flags(name, RequestNameFlags::DoNotQueue.into())
        .map_err(|e| format!("The backend could not take the name {name}: {e}"))?;
    if !matches!(reply, RequestNameReply::PrimaryOwner | RequestNameReply::AlreadyOwner) {
        return Err(format!("The backend could not take the name {name}: {reply:?}"));
    }
    eprintln!("crowbar-portal: serving {name}, {:?}", watcher.current());

    let emitter = connection.clone();
    let _watch = watcher.follow(move |new| {
        let previous = std::mem::replace(&mut *appearance.lock().unwrap_or_else(PoisonError::into_inner), new);
        for (namespace, key, value) in new.changes_since(previous) {
            let body = (namespace, key, Value::from(OwnedValue::from(value)));
            if let Err(error) = emitter.emit_signal(None::<BusName<'_>>, PATH, INTERFACE, "SettingChanged", &body) {
                eprintln!("crowbar-portal: {key} could not be sent: {error}");
            }
        }
    })?;

    // Block until NameLost or the bus closes the connection, which ends the iterator.
    let _ = lost.into_iter().next();
    eprintln!("crowbar-portal: the session bus is gone, or took {name}; stopping");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::APPEARANCE;
    use crowbar_theme::ThemeStore;
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command, Stdio};
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

    const COLOR_SCHEME: &str = "color-scheme";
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
            // Fail loudly when opted in so missing dbus-daemon never causes a silent false pass.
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

    fn number_from(reply: zbus::Message) -> u32 {
        let value: OwnedValue = reply.body().deserialize().unwrap();
        u32::try_from(value).unwrap()
    }

    #[test]
    fn specific_file_and_nonmodal_dialogs_keep_the_parent_and_return_gtks_response() {
        use zvariant::{ObjectPath, OwnedObjectPath};
        struct Gtk;

        #[zbus::interface(name = "org.freedesktop.impl.portal.FileChooser")]
        impl Gtk {
            fn open_file(
                &self,
                handle: OwnedObjectPath,
                app: &str,
                parent: &str,
                title: &str,
                options: HashMap<String, OwnedValue>,
            ) -> (u32, HashMap<String, OwnedValue>) {
                let valid = handle.as_str() == "/request/open"
                    && app == "editor"
                    && parent == "wayland:example"
                    && title == "Open"
                    && options.get("modal").and_then(|v| bool::try_from(v).ok()) == Some(false);
                (if valid { 1 } else { 2 }, HashMap::new())
            }

            fn save_file(
                &self,
                handle: OwnedObjectPath,
                app: &str,
                parent: &str,
                title: &str,
                options: HashMap<String, OwnedValue>,
            ) -> (u32, HashMap<String, OwnedValue>) {
                let valid = handle.as_str() == "/request/save"
                    && app == "editor"
                    && parent == "wayland:example"
                    && title == "Save"
                    && options.contains_key("current_file")
                    && options.get("current_name").and_then(|v| <&str>::try_from(v).ok()) == Some("note.txt");
                (if valid { 1 } else { 2 }, HashMap::new())
            }
        }

        let Some(bus) = Bus::start() else { return };
        let gtk = bus.connect();
        gtk.object_server().at(PATH, Gtk).unwrap();
        gtk.request_name("org.freedesktop.impl.portal.desktop.gtk").unwrap();
        let served = bus.connect();
        served
            .object_server()
            .at(PATH, crate::chooser::FileChooser::default())
            .unwrap();
        served.request_name(NAME).unwrap();
        let reply = bus
            .connect()
            .call_method(
                Some(NAME),
                PATH,
                Some("org.freedesktop.impl.portal.FileChooser"),
                "OpenFile",
                &(
                    ObjectPath::try_from("/request/open").unwrap(),
                    "editor",
                    "wayland:example",
                    "Open",
                    HashMap::from([("modal", Value::from(false))]),
                ),
            )
            .unwrap();
        assert_eq!(
            reply
                .body()
                .deserialize::<(u32, HashMap<String, OwnedValue>)>()
                .unwrap(),
            (1, HashMap::new())
        );
        let handle = ObjectPath::try_from("/request/save").unwrap();
        let options = HashMap::from([
            ("current_name", Value::from("note.txt")),
            ("current_file", Value::from(b"/tmp/note.txt\0".to_vec())),
        ]);
        let reply = bus
            .connect()
            .call_method(
                Some(NAME),
                PATH,
                Some("org.freedesktop.impl.portal.FileChooser"),
                "SaveFile",
                &(handle, "editor", "wayland:example", "Save", options),
            )
            .unwrap();
        assert_eq!(
            reply
                .body()
                .deserialize::<(u32, HashMap<String, OwnedValue>)>()
                .unwrap(),
            (1, HashMap::new())
        );
    }

    #[test]
    fn ordinary_open_and_save_use_files_and_close_cancels_only_its_request() {
        use std::os::unix::fs::PermissionsExt;
        use zvariant::ObjectPath;
        let Some(bus) = Bus::start() else { return };
        let program = bus.dir.join("picker");
        std::fs::write(
            &program,
            r#"#!/bin/sh
test "$1" = --pick || exit 1
cat > "$0.input"
if grep -q wait "$0.input"; then echo $$ > "$0.pid"; exec sleep 15; fi
if grep -q save_name "$0.input"; then printf '%s' '{"uris":["file:///tmp/a%20b"]}'; exit; fi
printf '%s' '{"uris":["file:///tmp/a%20b","file:///tmp/c"]}'
"#,
        )
        .unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
        let served = bus.connect();
        served
            .object_server()
            .at(
                PATH,
                crate::chooser::FileChooser(Box::new(move || async_process::Command::new(&program))),
            )
            .unwrap();
        served.request_name(NAME).unwrap();
        let client = bus.connect();
        let handle = ObjectPath::try_from("/org/freedesktop/portal/desktop/request/test/pick").unwrap();
        let open = |client: Connection, parent: &str, title: &str| {
            let options = HashMap::from([("multiple", Value::from(true)), ("accept_label", Value::from("Attach"))]);
            let reply = client
                .call_method(
                    Some(NAME),
                    PATH,
                    Some("org.freedesktop.impl.portal.FileChooser"),
                    "OpenFile",
                    &(&handle, "app", parent, title, options),
                )
                .unwrap();
            reply
                .body()
                .deserialize::<(u32, HashMap<String, OwnedValue>)>()
                .unwrap()
        };
        let (code, mut result) = open(client.clone(), "", "Attach files");
        assert_eq!(code, 0);
        assert_eq!(
            Vec::<String>::try_from(result.remove("uris").unwrap()).unwrap(),
            ["file:///tmp/a%20b", "file:///tmp/c"]
        );
        let input = bus.dir.join("picker.input");
        let spec: crowbar_protocol::picker::Picker = serde_json::from_slice(&std::fs::read(&input).unwrap()).unwrap();
        assert!(spec.multiple && !spec.directory);
        assert_eq!(spec.accept, "Attach");
        assert_eq!(spec.title, "Attach files");
        assert!(spec.wayland_parent.is_none());
        assert_eq!(open(client.clone(), "wayland:test-parent", "Open File").0, 0);
        let spec: crowbar_protocol::picker::Picker = serde_json::from_slice(&std::fs::read(&input).unwrap()).unwrap();
        assert_eq!(spec.wayland_parent.as_deref(), Some("test-parent"));
        let options = HashMap::from([
            ("current_name", Value::from("a b")),
            ("current_folder", Value::from(b"/tmp\0".to_vec())),
            ("modal", Value::from(true)),
        ]);
        let reply = client
            .call_method(
                Some(NAME),
                PATH,
                Some("org.freedesktop.impl.portal.FileChooser"),
                "SaveFile",
                &(&handle, "editor", "wayland:test-parent", "Save File", options),
            )
            .unwrap();
        let (code, mut output): (u32, HashMap<String, OwnedValue>) = reply.body().deserialize().unwrap();
        assert_eq!(code, 0);
        assert_eq!(
            Vec::<String>::try_from(output.remove("uris").unwrap()).unwrap(),
            ["file:///tmp/a%20b"]
        );
        let save: crowbar_protocol::picker::Picker = serde_json::from_slice(&std::fs::read(&input).unwrap()).unwrap();
        assert_eq!(save.save_name.as_deref(), Some("a b"));
        assert_eq!(save.accept, "Save");
        assert_eq!(save.wayland_parent.as_deref(), Some("test-parent"));
        assert_eq!(save.folder.unwrap(), b"/tmp");
        std::thread::scope(|scope| {
            let pending = scope.spawn(|| open(client.clone(), "wayland:test-parent", "wait"));
            let deadline = Instant::now() + PATIENCE;
            let pid = loop {
                if let Some(pid) = std::fs::read_to_string(bus.dir.join("picker.pid"))
                    .ok()
                    .and_then(|value| value.trim().parse::<u32>().ok())
                {
                    break pid;
                }
                assert!(Instant::now() < deadline);
                std::thread::sleep(QUICK);
            };
            let process = PathBuf::from(format!("/proc/{pid}"));
            assert!(process.exists());
            client
                .call_method(
                    Some(NAME),
                    &handle,
                    Some("org.freedesktop.impl.portal.Request"),
                    "Close",
                    &(),
                )
                .unwrap();
            assert_eq!(pending.join().unwrap(), (1, HashMap::new()));
            while process.exists() {
                assert!(Instant::now() < deadline, "cancelled picker still running");
                std::thread::sleep(QUICK);
            }
        });
    }

    #[test]
    fn the_backend_answers_on_a_real_bus_and_signals_a_change_once() {
        let Some(bus) = Bus::start() else { return };
        let served = bus.connect();
        let watcher = Watcher::new(bus.store()).unwrap();
        let serving = std::thread::spawn(move || serve(served, NAME, watcher));
        let client = bus.connect();
        wait_for_name(&client);

        let read = |namespace: &str, key: &str| {
            client.call_method(Some(NAME), PATH, Some(INTERFACE), "Read", &(namespace, key))
        };
        assert_eq!(number_from(read(APPEARANCE, COLOR_SCHEME).unwrap()), 1);
        assert_eq!(number_from(read(APPEARANCE, "contrast").unwrap()), 0);
        let unknown = read(APPEARANCE, "not-a-key").unwrap_err();
        assert!(
            unknown.to_string().contains("org.freedesktop.portal.Error.NotFound"),
            "{unknown}"
        );
        let all = client
            .call_method(Some(NAME), PATH, Some(INTERFACE), "ReadAll", &(vec![""],))
            .unwrap();
        let all: HashMap<String, HashMap<String, OwnedValue>> = all.body().deserialize().unwrap();
        assert_eq!(u32::try_from(&all[APPEARANCE][COLOR_SCHEME]).unwrap(), 1);
        assert_eq!(u32::try_from(&all[APPEARANCE]["contrast"]).unwrap(), 0);
        let version = client
            .call_method(
                Some(NAME),
                PATH,
                Some("org.freedesktop.DBus.Properties"),
                "Get",
                &(INTERFACE, "version"),
            )
            .unwrap();
        assert_eq!(number_from(version), 1, "the interface's version");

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
                let number = u32::try_from(&body.2)
                    .map(f64::from)
                    .or_else(|_| f64::try_from(&body.2))
                    .unwrap();
                if sender.send((body.0, body.1, number)).is_err() {
                    break;
                }
            }
        });
        let next = || signals.recv_timeout(PATIENCE).expect("no SettingChanged signal came");
        bus.store().apply_theme("nullkeel-light", None, Some(false)).unwrap();
        assert_eq!(next(), (APPEARANCE.to_string(), COLOR_SCHEME.to_string(), 2.));
        assert_eq!(number_from(read(APPEARANCE, COLOR_SCHEME).unwrap()), 2);

        bus.store().apply_theme("warm-paper", None, Some(false)).unwrap();
        std::thread::sleep(QUICK * 10);
        bus.store().apply_theme("nullkeel-dark", None, Some(false)).unwrap();
        assert_eq!(next(), (APPEARANCE.to_string(), COLOR_SCHEME.to_string(), 1.));
        let save = |theme, high_contrast| {
            let prefs = crowbar_theme::preferences::AppearancePreferences {
                theme,
                high_contrast,
                ..Default::default()
            };
            bus.store()
                .lock_appearance()
                .unwrap()
                .commit_builtin(&prefs, crowbar_theme::store::WallpaperEdit::Restore)
                .unwrap();
        };
        use crowbar_theme::preferences::Theme;
        save(Theme::Dark, true);
        assert_eq!(next(), (APPEARANCE.to_string(), "contrast".to_string(), 1.));
        assert_eq!(number_from(read(APPEARANCE, "contrast").unwrap()), 1);
        assert_eq!(number_from(read(APPEARANCE, COLOR_SCHEME).unwrap()), 1);
        save(Theme::Light, false);
        assert_eq!(next(), (APPEARANCE.to_string(), COLOR_SCHEME.to_string(), 2.));
        let both = client
            .call_method(Some(NAME), PATH, Some(INTERFACE), "ReadAll", &(vec![APPEARANCE],))
            .unwrap();
        let both: HashMap<String, HashMap<String, OwnedValue>> = both.body().deserialize().unwrap();
        assert_eq!(u32::try_from(&both[APPEARANCE][COLOR_SCHEME]).unwrap(), 2);
        assert_eq!(u32::try_from(&both[APPEARANCE]["contrast"]).unwrap(), 0);
        assert_eq!(next(), (APPEARANCE.to_string(), "contrast".to_string(), 0.));
        let larger = crowbar_theme::typography::TextSize::new(18).unwrap();
        let prefs = crowbar_theme::preferences::AppearancePreferences {
            theme: Theme::Light,
            text_size: larger,
            ..Default::default()
        };
        let mut writer = bus.store().lock_appearance().unwrap();
        writer
            .commit(&prefs, None, crowbar_theme::store::WallpaperEdit::Keep)
            .unwrap();
        drop(writer);
        let factor = settings::text_scaling_factor(larger);
        assert_eq!(
            next(),
            (
                settings::DESKTOP_INTERFACE.to_string(),
                settings::TEXT_SCALING_FACTOR.to_string(),
                factor
            )
        );
        let scaling = read(settings::DESKTOP_INTERFACE, settings::TEXT_SCALING_FACTOR).unwrap();
        let scaling: OwnedValue = scaling.body().deserialize().unwrap();
        assert_eq!(f64::try_from(scaling).unwrap(), factor);
        assert!(
            signals.recv_timeout(QUICK * 10).is_err(),
            "more than one signal for one change"
        );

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
        let error = serve(second, NAME, Watcher::new(bus.store()).unwrap()).unwrap_err();
        assert!(error.contains("could not take the name"), "{error}");
    }
}
