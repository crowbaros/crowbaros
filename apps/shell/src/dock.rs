// SPDX-License-Identifier: MIT
//! What the dock holds and in what order: the person's pins, then the apps
//! that run and are not pinned, each in a slot it keeps while it stays.
//! Which window a click brings forward. Where the pins are kept: with
//! Base's launcher service, since the shell's account does not write the
//! person's home.

use crowbar_protocol::launcher::{MAX_DOCK_PINS, MAX_SHELL_REQUEST_BYTES, Request, is_dock_pin_id};

use crate::{
    catalog::{AGENT_CHROME, AppEntry, unlisted_name},
    compositor::{AGENT_WORKSPACE, Client, Snapshot, update_minimized_order},
    launcher_client::LauncherClient,
};

/// Base's pins, which the dock keeps until the person changes them.
pub(crate) const BASE_PINS: [&str; 4] = [
    "com.crowbaros.Files.desktop",
    "chromium.desktop",
    "foot.desktop",
    "com.crowbaros.StudioSettings.desktop",
];

/// The most apps the dock keeps pinned, as the launcher service bounds it.
pub(crate) const MAX_PINS: usize = MAX_DOCK_PINS;

/// Whether the launcher service takes these pins in one request.
fn fits(pins: &[String]) -> bool {
    pins.len() <= MAX_PINS
        && serde_json::to_string(&Request::SaveDockPins { pins: pins.to_vec() })
            .is_ok_and(|line| line.len() < MAX_SHELL_REQUEST_BYTES)
}

/// The most minimized window icons shown directly on the dock shelf before
/// additional windows collapse into a `+N` overflow pill.
pub(crate) const MAX_SHELF_ICONS: usize = 5;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Target {
    Applications,
    App(String),
    Window(String),
    Overflow,
}

/// What the dock holds.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Dock {
    /// The launcher entry IDs the person keeps in the dock, in order. A pin
    /// whose app is not installed is kept here but not shown.
    pub(crate) pins: Vec<String>,
    /// The apps the dock shows, by launcher entry ID, in their slots.
    pub(crate) slots: Vec<String>,
    /// Minimized window addresses in the order they were minimized.
    pub(crate) minimized_order: Vec<String>,
}

impl Default for Dock {
    fn default() -> Self {
        Dock::with_pins(BASE_PINS.iter().map(ToString::to_string).collect())
    }
}

impl Dock {
    pub(crate) fn with_pins(pins: Vec<String>) -> Self {
        Dock {
            pins,
            slots: Vec::new(),
            minimized_order: Vec::new(),
        }
    }

    pub(crate) fn is_pinned(&self, id: &str) -> bool {
        self.pins.iter().any(|pin| pin == id)
    }

    /// Brings the slots up to date with what is installed and what runs.
    /// An app in a slot keeps it while it is pinned or runs. A pin with no
    /// slot goes after the pin before it, and an app that starts to run goes
    /// at the end. True if the slots changed.
    pub(crate) fn reconcile(&mut self, apps: &[AppEntry], clients: &[Client]) -> bool {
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
        let order_changed = update_minimized_order(&mut self.minimized_order, clients);
        changed || order_changed
    }

    /// Whether the dock can keep one more app, as the launcher service
    /// would take it.
    pub(crate) fn can_pin(&self, id: &str) -> bool {
        is_dock_pin_id(id) && !self.is_pinned(id) && fits(&[self.pins.as_slice(), &[id.to_string()]].concat())
    }

    /// Keeps an app in the dock, after the last pinned app it shows. False
    /// when it is pinned already or the dock can keep no more.
    pub(crate) fn pin(&mut self, id: &str) -> bool {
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
    pub(crate) fn unpin(&mut self, id: &str) -> bool {
        let before = self.pins.len();
        self.pins.retain(|pin| pin != id);
        self.pins.len() != before
    }

    /// Moves an app to another slot and pins it there. The pins take the
    /// order of the slots; a pin that is not shown keeps its place after
    /// them. False when nothing changed.
    pub(crate) fn move_to(&mut self, id: &str, to: usize) -> bool {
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
/// window in its Agent's workspace is none of the person's apps.
pub(crate) fn app_for<'a>(pins: &[String], apps: &'a [AppEntry], client: &Client) -> Option<&'a AppEntry> {
    if client.thread.is_some() && client.workspace.id == AGENT_WORKSPACE {
        return None;
    }
    pins.iter()
        .filter_map(|pin| apps.iter().find(|app| app.id == *pin))
        .find(|app| app.matches_class(&client.class))
        .or_else(|| apps.iter().find(|app| app.matches_class(&client.class)))
}

/// The apps with a window, by launcher entry ID, in the order the windows
/// are listed.
pub(crate) fn running_apps(pins: &[String], apps: &[AppEntry], clients: &[Client]) -> Vec<String> {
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
pub(crate) fn windows_of<'a>(pins: &[String], apps: &[AppEntry], id: &str, snapshot: &'a Snapshot) -> Vec<&'a Client> {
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

/// The window a click on an app brings forward: cycles visible windows first
/// (current workspace before others), or restores a minimized window when none
/// is visible. Clicking an already-focused window does not minimize it. None
/// when the app has no window, so the click starts it.
pub(crate) fn window_to_focus(pins: &[String], apps: &[AppEntry], id: &str, snapshot: &Snapshot) -> Option<String> {
    let windows = windows_of(pins, apps, id, snapshot);
    let visible: Vec<&Client> = windows.iter().copied().filter(|client| !client.minimized).collect();
    if !visible.is_empty() {
        let focused = visible
            .iter()
            .position(|client| !snapshot.active.address.is_empty() && client.address == snapshot.active.address);
        let next = focused.map_or(0, |at| (at + 1) % visible.len());
        return visible.get(next).map(|client| client.address.clone());
    }
    windows.first().map(|client| client.address.clone())
}

/// A window's name for assistive technology: its title, that it is the
/// Agent's where Fulcrum frames it so and the title does not, and then
/// `detail`.
pub(crate) fn spoken(title: &str, agent: bool, detail: Option<&str>) -> String {
    let agent = agent && title != unlisted_name(AGENT_CHROME);
    let parts = [Some(title), agent.then_some("Agent"), detail];
    parts.into_iter().flatten().collect::<Vec<_>>().join(" · ")
}

/// Which icon a minimized shelf entry draws.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ShelfIcon {
    App(String),
    AgentMark,
    Generic,
}

/// One minimized window entry shown on the dock's right-hand minimized shelf
/// or in its `+N` overflow popover.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ShelfEntry {
    pub(crate) address: String,
    pub(crate) title: String,
    pub(crate) workspace: i32,
    pub(crate) icon: ShelfIcon,
    pub(crate) attention: bool,
    /// Fulcrum frames the window as the Agent's.
    pub(crate) agent: bool,
}

impl ShelfEntry {
    pub(crate) fn place(&self) -> String {
        format!("Workspace {}", self.workspace)
    }

    /// The window's whole name for assistive technology.
    pub(crate) fn spoken(&self) -> String {
        spoken(&self.title, self.agent, Some(&self.place()))
    }
}

/// Every minimized window on person workspaces (`workspace > 0`, including
/// thread windows on person workspaces and the popped-out Agent window) in
/// minimize order, prepared for the dock shelf and overflow popover.
/// Agent-workspace-only thread windows (`workspace == 0`) stay in the bar's
/// Agent thread chip menu.
pub(crate) fn minimized_shelf_entries(
    pins: &[String],
    apps: &[AppEntry],
    minimized_order: &[String],
    snapshot: &Snapshot,
) -> Vec<ShelfEntry> {
    let on_shelf = |c: &Client| c.minimized && c.workspace.id > 0;
    let mut ordered: Vec<&Client> = Vec::new();
    for address in minimized_order {
        if let Some(client) = snapshot.clients.iter().find(|c| on_shelf(c) && c.address == *address) {
            ordered.push(client);
        }
    }
    for client in &snapshot.clients {
        if on_shelf(client) && !ordered.iter().any(|c| c.address == client.address) {
            ordered.push(client);
        }
    }
    ordered
        .into_iter()
        .map(|client| {
            let matched_app = app_for(pins, apps, client);
            let agents = [crate::agent::WINDOW_APP_ID, AGENT_CHROME].contains(&client.class.as_str());
            let icon = if client.thread.is_some() || agents {
                ShelfIcon::AgentMark
            } else if let Some(app) = matched_app {
                ShelfIcon::App(app.id.clone())
            } else {
                ShelfIcon::Generic
            };
            let title = {
                let trimmed = client.title.trim();
                if !trimmed.is_empty() {
                    trimmed.to_string()
                } else if let Some(app) = matched_app {
                    app.name.clone()
                } else if !client.class.trim().is_empty() {
                    unlisted_name(&client.class).to_string()
                } else {
                    "Window".to_string()
                }
            };
            ShelfEntry {
                address: client.address.clone(),
                title,
                workspace: client.workspace.id,
                icon,
                attention: client.attention,
                agent: client.agent,
            }
        })
        .collect()
}

/// Splits minimized shelf entries into the icons shown directly on the dock
/// (at most [`MAX_SHELF_ICONS`]) and the remaining entries collapsed into `+N`.
pub(crate) fn shelf_split(entries: &[ShelfEntry]) -> (&[ShelfEntry], &[ShelfEntry]) {
    if entries.len() > MAX_SHELF_ICONS {
        entries.split_at(MAX_SHELF_ICONS)
    } else {
        (entries, &[])
    }
}

/// How many shelf slots the dock renders (icons plus optional `+N` pill).
pub(crate) fn shelf_slot_count(minimized_count: usize) -> usize {
    if minimized_count == 0 {
        0
    } else if minimized_count <= MAX_SHELF_ICONS {
        minimized_count
    } else {
        MAX_SHELF_ICONS + 1
    }
}

/// The pins a saved value names, or none when it names no list of them.
pub(crate) fn pins_from(value: &serde_json::Value) -> Option<Vec<String>> {
    let list = value.get("pins")?.as_array()?;
    let mut pins: Vec<String> = Vec::new();
    for pin in list.iter().filter_map(serde_json::Value::as_str) {
        if is_dock_pin_id(pin) && !pins.iter().any(|p| p == pin) {
            pins.push(pin.to_string());
        }
    }
    pins.truncate(MAX_PINS);
    Some(pins)
}

/// Where the pins are kept between one start of the shell and the next.
#[derive(Clone, Default)]
pub(crate) enum Keeper {
    /// Nowhere: each start has Base's pins.
    #[default]
    Nowhere,
    /// The launcher service, with the person's other preferences. Saves go
    /// out one at a time, off the thread that draws, the newest of those
    /// waiting each time.
    Launcher(LauncherClient, std::sync::mpsc::Sender<Vec<String>>),
}

impl Keeper {
    pub(crate) fn for_shell(launcher: &LauncherClient) -> Self {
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
    }

    /// The pins as they were last kept, or Base's.
    pub(crate) fn read(&self) -> Vec<String> {
        let saved = match self {
            Keeper::Nowhere => None,
            Keeper::Launcher(launcher, _) => launcher.dock_pins().ok().flatten(),
        };
        saved
            .as_ref()
            .and_then(pins_from)
            .unwrap_or_else(|| Dock::default().pins)
    }

    pub(crate) fn keep(&self, pins: &[String]) {
        match self {
            Keeper::Nowhere => {}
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
            actions: Vec::new(),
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
        list.iter().map(ToString::to_string).collect()
    }

    #[test]
    fn the_dock_shows_its_pins_then_the_running_apps_in_the_order_they_came() {
        let apps = apps();
        let mut dock = Dock::with_pins(ids(&["foot.desktop", "gone.desktop", "files.desktop"]));
        assert!(dock.reconcile(&apps, &[]));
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

        let clients = vec![
            window("0x3", "editor", 2),
            window("0x4", "unknown", 1),
            window("0x1", "player", 1),
        ];
        assert!(!dock.reconcile(&apps, &clients));
        dock.reconcile(&apps, &[window("0x1", "player", 1)]);
        assert_eq!(dock.slots, ids(&["foot.desktop", "files.desktop", "player.desktop"]));
    }

    #[test]
    fn the_agents_google_chrome_is_never_taken_for_the_persons() {
        let apps = vec![app("google-chrome.desktop", "")];
        let pins = ids(&["google-chrome.desktop"]);
        let mut signing_in = window("0x1", AGENT_CHROME, 1);
        let mut threads = window("0x2", AGENT_CHROME, 1);
        threads.thread = Some("t-1".into());
        let mut snapshot = Snapshot {
            workspace: 1,
            clients: vec![signing_in.clone(), threads.clone()],
            active: signing_in.clone(),
            ..Default::default()
        };
        assert_eq!(window_to_focus(&pins, &apps, "google-chrome.desktop", &snapshot), None);
        assert!(running_apps(&pins, &apps, &snapshot.clients).is_empty());
        snapshot.clients.push(window("0x3", "google-chrome", 1));
        assert_eq!(
            window_to_focus(&pins, &apps, "google-chrome.desktop", &snapshot).as_deref(),
            Some("0x3")
        );

        signing_in.minimized = true;
        snapshot.clients = vec![signing_in];
        let shelf = minimized_shelf_entries(&pins, &apps, &[], &snapshot);
        assert_eq!(shelf[0].title, "Google Chrome for the Agent");
        threads.minimized = true;
        threads.agent = true;
        for (title, name) in [
            ("", "Google Chrome for the Agent · Workspace 1"),
            ("Example", "Example · Agent · Workspace 1"),
        ] {
            threads.title = title.into();
            snapshot.clients = vec![threads.clone()];
            assert_eq!(minimized_shelf_entries(&pins, &apps, &[], &snapshot)[0].spoken(), name);
        }
        assert_eq!(shelf[0].icon, ShelfIcon::AgentMark);
        assert_eq!(
            crate::catalog::icon_entry(&apps, AGENT_CHROME).unwrap().id,
            "google-chrome.desktop"
        );
        assert!(crate::catalog::icon_entry(&apps, "unknown").is_none());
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
    fn a_threads_window_counts_as_its_apps_only_on_the_persons_workspaces() {
        let apps = apps();
        let owned = |address: &str, workspace: i32| Client {
            thread: Some("t-1".into()),
            ..window(address, "editor", workspace)
        };
        let mut snapshot = Snapshot {
            workspace: 1,
            clients: vec![owned("0x1", AGENT_WORKSPACE)],
            ..Default::default()
        };
        for visiting in [None, Some("t-1".to_string())] {
            snapshot.visiting = visiting;
            assert!(windows_of(&[], &apps, "editor.desktop", &snapshot).is_empty());
            assert_eq!(window_to_focus(&[], &apps, "editor.desktop", &snapshot), None);
        }
        snapshot.visiting = None;
        for workspace in 1..=9 {
            snapshot.clients = vec![
                owned("0x1", AGENT_WORKSPACE),
                owned("0x2", workspace),
                window("0x3", "editor", workspace),
            ];
            let addresses: Vec<&str> = windows_of(&[], &apps, "editor.desktop", &snapshot)
                .iter()
                .map(|client| client.address.as_str())
                .collect();
            assert_eq!(addresses, ["0x2", "0x3"]);
            assert_eq!(running_apps(&[], &apps, &snapshot.clients), ids(&["editor.desktop"]));
            snapshot.active = owned("0x2", workspace);
            assert_eq!(
                window_to_focus(&[], &apps, "editor.desktop", &snapshot).as_deref(),
                Some("0x3")
            );
        }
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

        assert!(dock.pin("foot.desktop"));
        dock.reconcile(&apps, &clients);
        assert_eq!(
            dock.slots,
            ids(&["files.desktop", "editor.desktop", "foot.desktop", "player.desktop"])
        );

        assert!(dock.unpin("editor.desktop"));
        assert!(!dock.unpin("editor.desktop"));
        dock.reconcile(&apps, &clients);
        assert_eq!(
            dock.slots,
            ids(&["files.desktop", "editor.desktop", "foot.desktop", "player.desktop"])
        );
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
        assert_eq!(
            dock.pins,
            ids(&["player.desktop", "files.desktop", "foot.desktop", "gone.desktop"])
        );

        assert!(dock.move_to("player.desktop", 99));
        assert_eq!(dock.slots, ids(&["files.desktop", "foot.desktop", "player.desktop"]));
        assert!(!dock.move_to("player.desktop", 2), "nothing changed");
        assert!(!dock.move_to("editor.desktop", 0), "not in the dock");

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
        snapshot.active = window("0x2", "editor", 2);
        assert_eq!(
            window_to_focus(&pins, &apps, "foot.desktop", &snapshot).as_deref(),
            Some("0x3")
        );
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

    #[test]
    fn with_no_launcher_service_the_dock_has_bases_pins_and_keeps_no_others() {
        let keeper = Keeper::for_shell(&LauncherClient::default());
        assert!(matches!(keeper, Keeper::Launcher(..)));
        assert_eq!(keeper.read(), ids(&BASE_PINS));
        keeper.keep(&ids(&["foot.desktop"]));
        assert_eq!(keeper.read(), ids(&BASE_PINS));
    }

    #[test]
    fn left_click_cycles_visible_windows_first_and_restores_minimized_when_none_visible() {
        let apps = apps();
        let mut hidden_ws2 = window("0x2", "foot", 2);
        hidden_ws2.minimized = true;
        let visible_ws2 = window("0x1", "foot", 2);
        let visible_ws3 = window("0x3", "foot", 3);
        let mut snapshot = Snapshot {
            workspace: 2,
            clients: vec![visible_ws2.clone(), hidden_ws2.clone(), visible_ws3.clone()],
            active: visible_ws2.clone(),
            ..Default::default()
        };
        assert_eq!(
            window_to_focus(&[], &apps, "foot.desktop", &snapshot).as_deref(),
            Some("0x3")
        );
        snapshot.active = visible_ws3;
        assert_eq!(
            window_to_focus(&[], &apps, "foot.desktop", &snapshot).as_deref(),
            Some("0x1")
        );

        let single_visible = Snapshot {
            workspace: 2,
            clients: vec![visible_ws2.clone(), hidden_ws2.clone()],
            active: visible_ws2,
            ..Default::default()
        };
        assert_eq!(
            window_to_focus(&[], &apps, "foot.desktop", &single_visible).as_deref(),
            Some("0x1")
        );

        let mut hidden_ws1 = window("0x4", "foot", 1);
        hidden_ws1.minimized = true;
        let all_hidden = Snapshot {
            workspace: 2,
            clients: vec![hidden_ws1, hidden_ws2],
            active: Client::default(),
            ..Default::default()
        };
        assert_eq!(
            window_to_focus(&[], &apps, "foot.desktop", &all_hidden).as_deref(),
            Some("0x2")
        );
    }

    #[test]
    fn minimized_shelf_orders_entries_handles_special_icons_and_overflows_past_five() {
        use crate::compositor::AGENT_WORKSPACE;
        let apps = apps();
        let mut dock = Dock::with_pins(ids(&["files.desktop"]));
        let make = |addr: &str, class: &str, title: &str, ws: i32, minimized: bool, thread: Option<&str>| Client {
            address: addr.into(),
            class: class.into(),
            title: title.into(),
            workspace: Workspace { id: ws },
            minimized,
            thread: thread.map(str::to_string),
            agent: thread.is_some(),
            ..Default::default()
        };

        let step1 = vec![
            make("0x1", "files", "Docs", 2, true, None),
            make("0x2", "custom-tool", "Scratch", 1, false, None),
            make("0x3", "foot", "make check", 2, true, Some("t-build")),
        ];
        assert!(dock.reconcile(&apps, &step1));
        assert_eq!(dock.minimized_order, ids(&["0x1", "0x3"]));

        let step2 = vec![
            make("0x1", "files", "Docs", 2, true, None),
            make("0x2", "custom-tool", "Scratch", 1, true, None),
            make("0x3", "foot", "make check", 2, true, Some("t-build")),
            make("0x4", "foot", "~/build", AGENT_WORKSPACE, true, Some("t-build")),
            make("0x5", "editor", "a.rs", 3, true, None),
            make("0x6", "editor", "b.rs", 3, true, None),
            make("0x7", crate::agent::WINDOW_APP_ID, "Agent", 1, true, None),
            make("0x8", "foot", "logs", 4, true, None),
        ];
        assert!(dock.reconcile(&apps, &step2));
        assert_eq!(
            dock.minimized_order,
            ids(&["0x1", "0x3", "0x2", "0x4", "0x5", "0x6", "0x7", "0x8"])
        );

        let snap = Snapshot {
            workspace: 1,
            clients: step2,
            connected: true,
            ..Default::default()
        };
        let entries = minimized_shelf_entries(&dock.pins, &apps, &dock.minimized_order, &snap);
        assert_eq!(entries.len(), 7);
        assert!(!entries.iter().any(|e| e.address == "0x4"));
        assert_eq!(entries[0].icon, ShelfIcon::App("files.desktop".into()));
        assert_eq!(entries[0].title, "Docs");
        assert_eq!(entries[0].place(), "Workspace 2");
        assert_eq!(entries[1].icon, ShelfIcon::AgentMark);
        assert_eq!(entries[1].title, "make check");
        assert_eq!(entries[1].place(), "Workspace 2");
        assert_eq!(entries[1].spoken(), "make check · Agent · Workspace 2");
        assert_eq!(entries[2].spoken(), "Scratch · Workspace 1");
        assert_eq!(entries[2].icon, ShelfIcon::Generic);
        assert_eq!(entries[2].title, "Scratch");
        assert_eq!(entries[2].place(), "Workspace 1");
        assert_eq!(entries[5].icon, ShelfIcon::AgentMark);
        assert_eq!(entries[5].title, "Agent");
        assert_eq!(entries[5].place(), "Workspace 1");

        let (shown, overflow) = shelf_split(&entries);
        assert_eq!(shown.len(), MAX_SHELF_ICONS);
        assert_eq!(overflow.len(), 2);
        assert_eq!(overflow[0].address, "0x7");
        assert_eq!(overflow[1].address, "0x8");
        assert_eq!(shelf_slot_count(0), 0);
        assert_eq!(shelf_slot_count(3), 3);
        assert_eq!(shelf_slot_count(5), 5);
        assert_eq!(shelf_slot_count(7), 6);
    }
}
