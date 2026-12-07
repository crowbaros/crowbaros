// SPDX-License-Identifier: MIT
//! What the dock holds and in what order: the person's pins, then the apps
//! that run and are not pinned, each in a slot it keeps while it stays.
//! Which window a click brings forward. Where the pins are kept: with the
//! launcher service on Base, since the shell's account does not write the
//! person's home (ADR 0032), and in the shell's runtime directory in a
//! same-user session with no launcher service.

use std::path::PathBuf;

use crate::{
    catalog::AppEntry,
    compositor::{Client, Snapshot},
    launcher_client::LauncherClient,
};

/// Base's pins, which the dock keeps until the person changes them.
pub const BASE_PINS: [&str; 4] = [
    "com.crowbaros.Files.desktop",
    "chromium.desktop",
    "foot.desktop",
    "com.crowbaros.StudioSettings.desktop",
];

/// The most apps the dock keeps pinned, as the launcher service bounds it.
pub const MAX_PINS: usize = 32;
/// The longest request line the launcher service reads, its newline too.
const MAX_REQUEST: usize = 4096;

/// A launcher entry's ID the launcher service keeps as a pin: a `.desktop`
/// file name that does not start with a `.`, of at most 255 bytes, with no
/// `/` and no control character.
pub fn is_desktop_id(id: &str) -> bool {
    id.len() <= 255
        && id.len() > ".desktop".len()
        && id.ends_with(".desktop")
        && !id.starts_with('.')
        && !id.chars().any(|c| c == '/' || c.is_control())
}

/// Whether the launcher service takes these pins in one request.
fn fits(pins: &[String]) -> bool {
    pins.len() <= MAX_PINS
        && serde_json::json!({"op": "save_dock_pins", "pins": pins})
            .to_string()
            .len()
            < MAX_REQUEST
}

/// What the dock holds.
#[derive(Clone, Debug, PartialEq)]
pub struct Dock {
    /// The launcher entry IDs the person keeps in the dock, in order. A pin
    /// whose app is not installed is kept here but not shown.
    pub pins: Vec<String>,
    /// The apps the dock shows, by launcher entry ID, in their slots.
    pub slots: Vec<String>,
}

impl Default for Dock {
    fn default() -> Self {
        Dock::with_pins(BASE_PINS.iter().map(|id| id.to_string()).collect())
    }
}

impl Dock {
    pub fn with_pins(pins: Vec<String>) -> Self {
        Dock {
            pins,
            slots: Vec::new(),
        }
    }

    pub fn is_pinned(&self, id: &str) -> bool {
        self.pins.iter().any(|pin| pin == id)
    }

    /// Brings the slots up to date with what is installed and what runs.
    /// An app in a slot keeps it while it is pinned or runs. A pin with no
    /// slot goes after the pin before it, and an app that starts to run goes
    /// at the end. True if the slots changed.
    pub fn reconcile(&mut self, apps: &[AppEntry], clients: &[Client]) -> bool {
        let installed = |id: &str| apps.iter().any(|app| app.id == id);
        let running = running_apps(&self.pins, apps, clients);
        let mut slots: Vec<String> = self
            .slots
            .iter()
            .filter(|id| (self.is_pinned(id) && installed(id)) || running.contains(id))
            .cloned()
            .collect();
        for (at, pin) in self.pins.iter().enumerate() {
            if !installed(pin) || slots.contains(pin) {
                continue;
            }
            let after = self.pins[..at]
                .iter()
                .rev()
                .find_map(|before| slots.iter().position(|slot| slot == before));
            slots.insert(after.map_or(0, |at| at + 1), pin.clone());
        }
        for id in running {
            if !slots.contains(&id) {
                slots.push(id);
            }
        }
        let changed = slots != self.slots;
        self.slots = slots;
        changed
    }

    /// Whether the dock can keep one more app, as the launcher service
    /// would take it.
    pub fn can_pin(&self, id: &str) -> bool {
        is_desktop_id(id) && !self.is_pinned(id) && fits(&[self.pins.as_slice(), &[id.to_string()]].concat())
    }

    /// Keeps an app in the dock, after the last pinned app it shows. False
    /// when it is pinned already or the dock can keep no more.
    pub fn pin(&mut self, id: &str) -> bool {
        if !self.can_pin(id) {
            return false;
        }
        self.slots.retain(|slot| slot != id);
        let after = self.slots.iter().rposition(|slot| self.is_pinned(slot));
        self.slots.insert(after.map_or(0, |at| at + 1), id.to_string());
        self.pins.push(id.to_string());
        true
    }

    /// No longer keeps an app in the dock. One that runs stays in its slot
    /// until its last window closes, at the next [`Dock::reconcile`].
    pub fn unpin(&mut self, id: &str) -> bool {
        let before = self.pins.len();
        self.pins.retain(|pin| pin != id);
        self.pins.len() != before
    }

    /// Moves an app to another slot and pins it there. The pins take the
    /// order of the slots; a pin that is not shown keeps its place after
    /// them. False when nothing changed.
    pub fn move_to(&mut self, id: &str, to: usize) -> bool {
        let Some(from) = self.slots.iter().position(|slot| slot == id) else {
            return false;
        };
        if !self.is_pinned(id) && !self.can_pin(id) {
            return false;
        }
        let to = to.min(self.slots.len() - 1);
        let moved = from != to;
        let slot = self.slots.remove(from);
        self.slots.insert(to, slot);
        let pinned = !self.is_pinned(id);
        if pinned {
            self.pins.push(id.to_string());
        }
        let hidden: Vec<String> = self
            .pins
            .iter()
            .filter(|pin| !self.slots.contains(pin))
            .cloned()
            .collect();
        let mut pins: Vec<String> = self.slots.iter().filter(|slot| self.is_pinned(slot)).cloned().collect();
        pins.extend(hidden);
        let reordered = pins != self.pins;
        self.pins = pins;
        moved || pinned || reordered
    }
}

/// The app a window belongs to: a pinned one first, in pin order, and then
/// the first in the launcher's list whose entry names its class. A thread's
/// window is the thread's, and none of the person's apps.
pub fn app_for<'a>(pins: &[String], apps: &'a [AppEntry], client: &Client) -> Option<&'a AppEntry> {
    if client.thread.is_some() {
        return None;
    }
    pins.iter()
        .filter_map(|pin| apps.iter().find(|app| app.id == *pin))
        .find(|app| app.matches_class(&client.class))
        .or_else(|| apps.iter().find(|app| app.matches_class(&client.class)))
}

/// The apps with a window, by launcher entry ID, in the order the windows
/// are listed.
pub fn running_apps(pins: &[String], apps: &[AppEntry], clients: &[Client]) -> Vec<String> {
    let mut running = Vec::new();
    for client in clients {
        if let Some(app) = app_for(pins, apps, client)
            && !running.contains(&app.id)
        {
            running.push(app.id.clone());
        }
    }
    running
}

/// An app's windows: those on the workspace in front of the person first,
/// then the others, each group in the order the windows are listed.
pub fn windows_of<'a>(pins: &[String], apps: &[AppEntry], id: &str, snapshot: &'a Snapshot) -> Vec<&'a Client> {
    let mine = |client: &&Client| app_for(pins, apps, client).is_some_and(|app| app.id == id);
    let in_front = snapshot.visiting.is_none();
    let (mut front, back): (Vec<&Client>, Vec<&Client>) = snapshot
        .clients
        .iter()
        .filter(mine)
        .partition(|client| in_front && client.workspace.id == snapshot.workspace);
    front.extend(back);
    front
}

/// The window a click on an app brings forward: the first of its windows,
/// or the one after the window that has the keyboard, if that is one of
/// them. None when it has no window, and the click starts it.
pub fn window_to_focus(pins: &[String], apps: &[AppEntry], id: &str, snapshot: &Snapshot) -> Option<String> {
    let windows = windows_of(pins, apps, id, snapshot);
    let focused = windows
        .iter()
        .position(|client| !snapshot.active.address.is_empty() && client.address == snapshot.active.address);
    let next = focused.map_or(0, |at| (at + 1) % windows.len());
    windows.get(next).map(|client| client.address.clone())
}

/// The pins a saved value names, or none when it names no list of them.
pub fn pins_from(value: &serde_json::Value) -> Option<Vec<String>> {
    let list = value.get("pins")?.as_array()?;
    let mut pins: Vec<String> = Vec::new();
    for pin in list.iter().filter_map(serde_json::Value::as_str) {
        if is_desktop_id(pin) && !pins.iter().any(|p| p == pin) {
            pins.push(pin.to_string());
        }
    }
    pins.truncate(MAX_PINS);
    Some(pins)
}

/// Where the pins are kept between one start of the shell and the next.
#[derive(Clone, Default)]
pub enum Keeper {
    /// Nowhere: each start has Base's pins.
    #[default]
    Nowhere,
    /// A file of the shell's own.
    File(PathBuf),
    /// The launcher service, with the person's other preferences. Saves go
    /// out one at a time, off the thread that draws, the newest of those
    /// waiting each time.
    Launcher(LauncherClient, std::sync::mpsc::Sender<Vec<String>>),
}

impl Keeper {
    pub fn for_shell(launcher: &LauncherClient) -> Self {
        if launcher.is_configured() {
            let (pins, waiting) = std::sync::mpsc::channel::<Vec<String>>();
            let saving = launcher.clone();
            std::thread::spawn(move || {
                while let Ok(mut next) = waiting.recv() {
                    while let Ok(newer) = waiting.try_recv() {
                        next = newer;
                    }
                    if let Err(error) = saving.save_dock_pins(&next) {
                        log::warn!("SHELL dock pins not kept: {error}");
                    }
                }
            });
            Keeper::Launcher(launcher.clone(), pins)
        } else {
            std::env::var_os("XDG_RUNTIME_DIR")
                .filter(|v| !v.is_empty())
                .map(|dir| PathBuf::from(dir).join("crowbaros-shell").join("dock-pins"))
                .map_or(Keeper::Nowhere, Keeper::File)
        }
    }

    /// The pins as they were last kept, or Base's.
    pub fn read(&self) -> Vec<String> {
        let saved = match self {
            Keeper::Nowhere => None,
            Keeper::File(path) => crowbar_fs::read_regular_bounded(path, 64 << 10)
                .ok()
                .and_then(|raw| serde_json::from_slice::<serde_json::Value>(&raw).ok()),
            Keeper::Launcher(launcher, _) => launcher.dock_pins().ok().flatten(),
        };
        saved
            .as_ref()
            .and_then(pins_from)
            .unwrap_or_else(|| Dock::default().pins)
    }

    pub fn keep(&self, pins: &[String]) {
        match self {
            Keeper::Nowhere => {}
            Keeper::File(path) => {
                let body = serde_json::json!({ "pins": pins }).to_string();
                if let Some(parent) = path.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                let _ = crowbar_fs::write_private_atomic(path, body.as_bytes());
            }
            Keeper::Launcher(_, saver) => {
                let _ = saver.send(pins.to_vec());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compositor::Workspace;

    fn app(id: &str, class: &str) -> AppEntry {
        AppEntry {
            id: id.into(),
            name: id.trim_end_matches(".desktop").into(),
            description: String::new(),
            path: format!("/usr/share/applications/{id}").into(),
            wm_class: class.into(),
            keywords: String::new(),
            icon_name: String::new(),
        }
    }

    fn window(address: &str, class: &str, workspace: i32) -> Client {
        Client {
            address: address.into(),
            class: class.into(),
            workspace: Workspace { id: workspace },
            ..Default::default()
        }
    }

    fn apps() -> Vec<AppEntry> {
        vec![
            app("files.desktop", "files"),
            app("foot.desktop", "foot"),
            app("footclient.desktop", "foot"),
            app("editor.desktop", "editor"),
            app("player.desktop", "player"),
        ]
    }

    fn ids(list: &[&str]) -> Vec<String> {
        list.iter().map(|id| id.to_string()).collect()
    }

    #[test]
    fn the_dock_shows_its_pins_then_the_running_apps_in_the_order_they_came() {
        let apps = apps();
        let mut dock = Dock::with_pins(ids(&["foot.desktop", "gone.desktop", "files.desktop"]));
        assert!(dock.reconcile(&apps, &[]));
        // A pin with no app installed is kept but not shown.
        assert_eq!(dock.slots, ids(&["foot.desktop", "files.desktop"]));
        assert_eq!(dock.pins.len(), 3);

        let clients = vec![
            window("0x1", "player", 1),
            window("0x2", "foot", 1),
            window("0x3", "editor", 2),
        ];
        dock.reconcile(&apps, &clients);
        assert_eq!(
            dock.slots,
            ids(&["foot.desktop", "files.desktop", "player.desktop", "editor.desktop"])
        );

        // An app keeps its slot while it runs: one that starts later goes after it.
        let clients = vec![
            window("0x3", "editor", 2),
            window("0x4", "unknown", 1),
            window("0x1", "player", 1),
        ];
        assert!(!dock.reconcile(&apps, &clients));
        // The last window closing takes it out.
        dock.reconcile(&apps, &[window("0x1", "player", 1)]);
        assert_eq!(dock.slots, ids(&["foot.desktop", "files.desktop", "player.desktop"]));
    }

    #[test]
    fn a_window_with_no_entry_or_a_threads_window_is_not_in_the_dock() {
        let apps = apps();
        let mut dock = Dock::with_pins(Vec::new());
        let mut thread_window = window("0x2", "editor", 0);
        thread_window.thread = Some("t-1".into());
        dock.reconcile(&apps, &[window("0x1", "helper", 1), thread_window]);
        assert!(dock.slots.is_empty());
    }

    #[test]
    fn a_window_belongs_to_the_pinned_entry_of_its_class_first() {
        let apps = apps();
        let foot = window("0x1", "foot", 1);
        assert_eq!(app_for(&[], &apps, &foot).unwrap().id, "foot.desktop");
        let pins = ids(&["footclient.desktop"]);
        assert_eq!(app_for(&pins, &apps, &foot).unwrap().id, "footclient.desktop");
        let mut dock = Dock::with_pins(pins);
        dock.reconcile(&apps, &[foot]);
        assert_eq!(dock.slots, ids(&["footclient.desktop"]));
    }

    #[test]
    fn keep_in_dock_pins_after_the_last_pin_and_remove_keeps_a_running_app_until_it_closes() {
        let apps = apps();
        let mut dock = Dock::with_pins(ids(&["files.desktop"]));
        let clients = vec![window("0x1", "player", 1), window("0x2", "editor", 1)];
        dock.reconcile(&apps, &clients);
        assert_eq!(dock.slots, ids(&["files.desktop", "player.desktop", "editor.desktop"]));

        assert!(dock.pin("editor.desktop"));
        assert!(!dock.pin("editor.desktop"), "pinned once");
        assert_eq!(dock.pins, ids(&["files.desktop", "editor.desktop"]));
        assert_eq!(dock.slots, ids(&["files.desktop", "editor.desktop", "player.desktop"]));

        // Pinning an app that does not run, from the launcher, shows it.
        assert!(dock.pin("foot.desktop"));
        dock.reconcile(&apps, &clients);
        assert_eq!(
            dock.slots,
            ids(&["files.desktop", "editor.desktop", "foot.desktop", "player.desktop"])
        );

        // Unpinned while it runs, it stays in its slot.
        assert!(dock.unpin("editor.desktop"));
        assert!(!dock.unpin("editor.desktop"));
        dock.reconcile(&apps, &clients);
        assert_eq!(
            dock.slots,
            ids(&["files.desktop", "editor.desktop", "foot.desktop", "player.desktop"])
        );
        // Its last window closed, it goes. An unpinned app that does not run goes at once.
        dock.reconcile(&apps, &[window("0x1", "player", 1)]);
        assert_eq!(dock.slots, ids(&["files.desktop", "foot.desktop", "player.desktop"]));
        dock.unpin("foot.desktop");
        dock.reconcile(&apps, &[window("0x1", "player", 1)]);
        assert_eq!(dock.slots, ids(&["files.desktop", "player.desktop"]));
        assert_eq!(dock.pins, ids(&["files.desktop"]));
    }

    #[test]
    fn dragging_moves_an_app_and_pins_it_where_it_lands() {
        let apps = apps();
        let mut dock = Dock::with_pins(ids(&["files.desktop", "gone.desktop", "foot.desktop"]));
        dock.reconcile(&apps, &[window("0x1", "player", 1)]);
        assert_eq!(dock.slots, ids(&["files.desktop", "foot.desktop", "player.desktop"]));

        assert!(dock.move_to("player.desktop", 0));
        assert_eq!(dock.slots, ids(&["player.desktop", "files.desktop", "foot.desktop"]));
        // The pins take the slots' order; the hidden pin is kept after them.
        assert_eq!(
            dock.pins,
            ids(&["player.desktop", "files.desktop", "foot.desktop", "gone.desktop"])
        );

        assert!(dock.move_to("player.desktop", 99));
        assert_eq!(dock.slots, ids(&["files.desktop", "foot.desktop", "player.desktop"]));
        assert!(!dock.move_to("player.desktop", 2), "nothing changed");
        assert!(!dock.move_to("editor.desktop", 0), "not in the dock");

        // It stays pinned after its window closes, and its place survives a restart.
        let mut restarted = Dock::with_pins(dock.pins.clone());
        restarted.reconcile(&apps, &[]);
        assert_eq!(
            restarted.slots,
            ids(&["files.desktop", "foot.desktop", "player.desktop"])
        );
    }

    #[test]
    fn the_dock_keeps_no_more_than_the_launcher_service_takes() {
        let mut dock = Dock::with_pins((0..MAX_PINS).map(|n| format!("a{n}.desktop")).collect());
        assert!(!dock.pin("editor.desktop"));
        dock.slots.push("editor.desktop".into());
        assert!(!dock.move_to("editor.desktop", 0));
        assert_eq!(dock.pins.len(), MAX_PINS);
    }

    #[test]
    fn the_dock_pins_only_what_the_launcher_service_keeps() {
        let mut dock = Dock::with_pins(Vec::new());
        for id in ["My App.desktop", "Café.desktop"] {
            assert!(dock.pin(id), "{id}");
        }
        for id in ["crowbaros:screenshot", ".hidden.desktop", "a/b.desktop", "a\nb.desktop"] {
            assert!(!dock.pin(id), "{id}");
        }
        // Pins long enough to fill a request are refused before the launcher
        // service would refuse them all.
        let mut dock = Dock::with_pins(Vec::new());
        let long = |n: usize| format!("{n:02}{}.desktop", "a".repeat(200));
        let kept = (0..MAX_PINS).take_while(|n| dock.pin(&long(*n))).count();
        assert!(kept < MAX_PINS && kept > 10, "{kept}");
        assert!(fits(&dock.pins));
    }

    #[test]
    fn a_click_brings_the_window_in_front_first_and_a_repeated_click_moves_on() {
        let apps = apps();
        let mut snapshot = Snapshot {
            workspace: 2,
            clients: vec![
                window("0x1", "foot", 1),
                window("0x2", "editor", 2),
                window("0x3", "foot", 2),
                window("0x4", "foot", 3),
            ],
            ..Default::default()
        };
        let pins: Vec<String> = Vec::new();
        assert_eq!(
            window_to_focus(&pins, &apps, "foot.desktop", &snapshot).as_deref(),
            Some("0x3")
        );
        snapshot.active = window("0x3", "foot", 2);
        assert_eq!(
            window_to_focus(&pins, &apps, "foot.desktop", &snapshot).as_deref(),
            Some("0x1")
        );
        snapshot.active = window("0x1", "foot", 1);
        assert_eq!(
            window_to_focus(&pins, &apps, "foot.desktop", &snapshot).as_deref(),
            Some("0x4")
        );
        snapshot.active = window("0x4", "foot", 3);
        assert_eq!(
            window_to_focus(&pins, &apps, "foot.desktop", &snapshot).as_deref(),
            Some("0x3")
        );
        // Another app's window has the keyboard: the one in front comes first.
        snapshot.active = window("0x2", "editor", 2);
        assert_eq!(
            window_to_focus(&pins, &apps, "foot.desktop", &snapshot).as_deref(),
            Some("0x3")
        );
        // No window: the click starts the app.
        assert_eq!(window_to_focus(&pins, &apps, "player.desktop", &snapshot), None);
    }

    #[test]
    fn saved_pins_are_read_with_anything_wrong_left_out() {
        let value = serde_json::json!({"pins": ["a.desktop", "a.desktop", "../b.desktop", 3, "c", "d.desktop"]});
        assert_eq!(pins_from(&value), Some(ids(&["a.desktop", "d.desktop"])));
        assert_eq!(pins_from(&serde_json::json!({"pins": []})), Some(Vec::new()));
        assert_eq!(pins_from(&serde_json::json!({"pins": "a.desktop"})), None);
        assert_eq!(pins_from(&serde_json::json!(null)), None);
        assert_eq!(Dock::default().pins, ids(&BASE_PINS));
    }
}
