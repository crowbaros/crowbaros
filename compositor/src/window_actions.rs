//! The actions on windows and workspaces, for a caller that is not the shell
//! (CrowbarOS ADR 0049, ADR 0057).
//!
//! `crowbar_windows_v1` is offered on each thread's Wayland socket, where a
//! call is that thread's, and on the person's actions socket, where a call is
//! the person's own unless the caller's control group is a thread's. It lists
//! windows, shows a workspace, moves a window to one, gives a window the
//! keyboard, asks a window to close, and hears that a thread is starting an
//! app.
//!
//! - **Arranging needs no share.** It uses nothing a window holds.
//! - **The shell's surfaces are out of reach.** The shell's windows, the
//!   Agent's surface among them, are never listed, and a request that names
//!   one is refused `not_found`. The bar, an ask, and the lock screen are no
//!   windows at all.
//! - **Locked, every request is refused.**
//! - **A thread never moves the person's keyboard while the person types.**
//!   The person is typing while a key from their own keyboard that reached a
//!   window or a shell layer is down, and for [`TYPING_QUIET`] after the last
//!   such key went down or up. Keys Fulcrum keeps for itself (Super and its
//!   chords, the confirm chord, media keys) and the pointer do not count. A
//!   thread's request that would change where the person's keys go is then
//!   refused `typing`; one that leaves the keyboard where it is goes ahead.
//!   A close always may move it, since the app may answer with a window of
//!   its own.
//!   The person's own call is their own hand, and is never refused for it.
//! - **An app a thread starts never takes the person's keyboard while they
//!   type.** `starting_app`, which `crowbar apps start` sends before a thread
//!   starts an app, holds it for [`STARTING_APP_HOLD`]: a window of the
//!   person's apps that maps while they type opens beneath the window their
//!   keys go to and leaves the keyboard there (`windows.rs`).

use std::{
    borrow::Cow,
    time::{Duration, Instant},
};

use fulcrum_wire::{
    NewId,
    protocol::crowbar_windows_v1::{crowbar_windows_list_v1, crowbar_windows_op_v1, crowbar_windows_v1},
};

use crate::{
    State,
    client::{ClientId, ObjectKind, ProtocolError},
    control::{parse_window_id, window_id},
    identity::Identity,
    log,
    surface::SurfaceId,
    workspaces::WORKSPACES,
};

/// The version of `crowbar_windows_v1` Fulcrum speaks.
pub const WINDOWS_VERSION: u32 = 2;

/// How long after the person's last key they still count as typing.
pub const TYPING_QUIET: Duration = Duration::from_secs(5);

/// How long after a thread says it is starting an app a window of the
/// person's apps that maps while they type does not take their keyboard.
pub const STARTING_APP_HOLD: Duration = Duration::from_secs(20);

/// The most bytes of an app ID or a title a list gives.
const MAX_LABEL_BYTES: usize = 512;

/// What Fulcrum keeps for the actions on windows and workspaces.
pub(crate) struct WindowActionsState {
    /// The control group of Lever's threads, as `/proc/<pid>/cgroup` names
    /// it (on Base, `/crowbar-lever/threads`). A caller on the person's
    /// actions socket whose control group is under it is that thread.
    pub(crate) thread_cgroups: Option<String>,
    /// Keys from the person's own keyboard that went to a window or a shell
    /// layer and are still down.
    typing_keys: Vec<u32>,
    /// When the last of those keys went down or up.
    last_typed: Option<Instant>,
    /// How long the person counts as typing after their last key.
    typing_quiet: Duration,
    /// Until when a window of the person's apps that maps while they type
    /// does not take their keyboard, after a thread said it was starting an
    /// app.
    starting_app_until: Option<Instant>,
    /// How long a thread's `starting_app` holds.
    starting_app_hold: Duration,
}

impl Default for WindowActionsState {
    fn default() -> Self {
        Self {
            thread_cgroups: None,
            typing_keys: Vec::new(),
            last_typed: None,
            typing_quiet: TYPING_QUIET,
            starting_app_until: None,
            starting_app_hold: STARTING_APP_HOLD,
        }
    }
}

/// Why an action was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Refusal {
    Locked,
    Typing,
    NotFound,
    Invalid,
}

impl Refusal {
    fn code(self) -> u32 {
        use crowbar_windows_op_v1::reason;
        match self {
            Refusal::Locked => reason::LOCKED,
            Refusal::Typing => reason::TYPING,
            Refusal::NotFound => reason::NOT_FOUND,
            Refusal::Invalid => reason::INVALID_REQUEST,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Refusal::Locked => "locked",
            Refusal::Typing => "typing",
            Refusal::NotFound => "not_found",
            Refusal::Invalid => "invalid_request",
        }
    }
}

const LOCKED: (Refusal, &str) = (Refusal::Locked, "the desktop is locked");
const TYPING: (Refusal, &str) = (
    Refusal::Typing,
    "the person is typing, and this would move their keyboard",
);
const NO_WINDOW: (Refusal, &str) = (Refusal::NotFound, "no such window");

/// What one action asks.
#[derive(Clone, Debug)]
enum Action {
    Show(u32),
    Move(SurfaceId, u32),
    Focus(SurfaceId),
    Close(SurfaceId),
}

fn cap(text: &str) -> String {
    if text.len() <= MAX_LABEL_BYTES {
        return text.to_string();
    }
    let mut end = MAX_LABEL_BYTES;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_string()
}

/// The thread a control group line from `/proc/<pid>/cgroup` names, when it
/// is under `threads`: `0::/crowbar-lever/threads/t-1` under
/// `/crowbar-lever/threads` is `t-1`, and so is a subagent's group inside it.
pub fn thread_of_cgroup(cgroup_file: &str, threads: &str) -> Option<String> {
    let threads = threads.trim_end_matches('/');
    if threads.is_empty() {
        return None;
    }
    let path = cgroup_file.lines().find_map(|line| line.strip_prefix("0::"))?;
    let rest = path.trim().strip_prefix(threads)?.strip_prefix('/')?;
    let thread = rest.split('/').next()?;
    (!thread.is_empty()).then(|| thread.to_string())
}

/// The thread a caller on the person's actions socket acts for, from its
/// `/proc/<pid>/cgroup` file. A caller whose control group cannot be read is
/// held to a thread's rules, so that a failed read never gives a thread the
/// person's hand.
fn attribute(cgroup_file: Option<&str>, threads: &str) -> Option<String> {
    match cgroup_file {
        Some(file) => thread_of_cgroup(file, threads),
        None => Some(UNATTRIBUTED.to_string()),
    }
}

/// What a caller whose control group could not be read is called.
const UNATTRIBUTED: &str = "(unattributed)";

impl State {
    /// Says where Lever's threads' control groups are, as
    /// `/proc/<pid>/cgroup` names them, so that a thread's process on the
    /// person's actions socket is held to that thread's rules.
    pub fn set_thread_cgroups(&mut self, path: Option<String>) {
        self.window_actions.thread_cgroups = path;
    }

    /// For the tests: how long the person counts as typing after their last
    /// key.
    pub fn set_typing_quiet(&mut self, quiet: Duration) {
        self.window_actions.typing_quiet = quiet;
    }

    /// For the tests: how long a thread's `starting_app` holds.
    pub fn set_starting_app_hold(&mut self, hold: Duration) {
        self.window_actions.starting_app_hold = hold;
    }

    /// Whether the person is typing now.
    pub fn person_is_typing(&self) -> bool {
        let state = &self.window_actions;
        !state.typing_keys.is_empty() || state.last_typed.is_some_and(|at| at.elapsed() < state.typing_quiet)
    }

    /// The person's own key went down and was sent to `focus`.
    pub(crate) fn note_person_typed(&mut self, key: u32) {
        let state = &mut self.window_actions;
        if !state.typing_keys.contains(&key) {
            state.typing_keys.push(key);
        }
        state.last_typed = Some(Instant::now());
    }

    /// The person's own key went up. Only a key that counted going down
    /// counts going up.
    pub(crate) fn note_person_key_up(&mut self, key: u32) {
        let state = &mut self.window_actions;
        if let Some(at) = state.typing_keys.iter().position(|held| *held == key) {
            state.typing_keys.remove(at);
            state.last_typed = Some(Instant::now());
        }
    }

    /// The thread a client acts for: the thread of its socket, or, on the
    /// person's actions socket, the thread its control group says.
    pub(crate) fn window_actions_thread(&self, client_id: ClientId) -> Option<String> {
        let client = self.clients.get(&client_id)?;
        match client.identity {
            Identity::Thread(sock) => Some(
                self.thread_id_for_socket(sock)
                    .map_or_else(|| format!("socket-{sock}"), str::to_string),
            ),
            Identity::Person => client.acting_thread.clone(),
            _ => None,
        }
    }

    /// Reads the control group of a new client on the person's actions
    /// socket, and holds it to a thread's rules where it is a thread's.
    pub(crate) fn attribute_person_client(&mut self, client_id: ClientId) {
        let Some(threads) = self.window_actions.thread_cgroups.clone() else {
            return;
        };
        let Some(client) = self.clients.get_mut(&client_id) else {
            return;
        };
        let file = client
            .pid
            .and_then(|pid| std::fs::read_to_string(format!("/proc/{pid}/cgroup")).ok());
        client.acting_thread = attribute(file.as_deref(), &threads);
        if let Some(thread) = &client.acting_thread {
            let pid = client.pid.map_or_else(|| "unknown".to_string(), |pid| pid.to_string());
            log::info!("person's actions socket: pid {pid} acts for thread {thread}");
        }
    }

    /// The window that has the person's keyboard, or whose popup has it.
    fn keyboard_window(&self) -> Option<SurfaceId> {
        self.window_of_focus(self.seat.keyboard_focus?)
    }

    /// The window a keyboard focus is in, itself or through a popup.
    pub(crate) fn window_of_focus(&self, focus: SurfaceId) -> Option<SurfaceId> {
        let root = self.root_of(focus);
        if self.windows.iter().any(|window| window.surface == root) {
            return Some(root);
        }
        self.toplevel_of(root)
            .filter(|toplevel| self.windows.iter().any(|window| window.surface == *toplevel))
    }

    /// The windows the person's keys go to: the one that has the keyboard
    /// now, and the one they go back to when the launcher, the Agent's
    /// surface, or an ask lets go of it. The Agent's drawer keeps the window
    /// before it apart, for `unfocus_agent`, which may come after the drawer
    /// has gone; Fulcrum forgets it once the keyboard goes anywhere else.
    fn keyboard_windows(&self) -> Vec<SurfaceId> {
        [
            self.seat.keyboard_focus,
            self.seat.desktop_keyboard_focus,
            self.agent_keyboard_before(),
        ]
        .into_iter()
        .flatten()
        .filter_map(|focus| self.window_of_focus(focus))
        .collect()
    }

    /// Whether a window may be reached by an action: an app's window,
    /// mapped, and none of the shell's.
    fn reachable_window(&self, surface: SurfaceId) -> bool {
        self.windows.iter().any(|window| window.surface == surface)
            && !self.is_agent_window(surface)
            && self
                .surfaces
                .get(&surface)
                .and_then(|surface| self.clients.get(&surface.client))
                .is_some_and(|client| !client.identity.is_shell())
    }

    /// Whether an action would change where the person's keys go.
    fn moves_keyboard(&self, action: &Action) -> bool {
        let keyboard = self.keyboard_windows();
        match *action {
            Action::Show(workspace) => {
                // Showing any of the nine ends the person's visit to an
                // Agent's workspace, which takes the keyboard from a window
                // there.
                let ends_visit = self.agent_workspaces.visit.is_some_and(|visit| {
                    keyboard
                        .iter()
                        .any(|window| self.workspace_of(*window) == Some(visit.workspace))
                });
                ends_visit
                    || (workspace != self.workspace
                        && keyboard.iter().any(|window| self.workspace_of(*window).is_some()))
            }
            Action::Move(window, workspace) => {
                keyboard.contains(&window) && self.workspace_of(window) != Some(workspace)
            }
            Action::Focus(window) => self.seat.keyboard_focus.map(|focus| self.root_of(focus)) != Some(window),
            // A close is the app's to answer, and its answer may be a window
            // of its own that takes the keyboard, as "Save changes?" does.
            Action::Close(_) => true,
        }
    }

    fn window_argument(&self, text: &str) -> Result<SurfaceId, (Refusal, &'static str)> {
        parse_window_id(text)
            .filter(|surface| self.reachable_window(*surface))
            .ok_or(NO_WINDOW)
    }

    fn workspace_argument(workspace: u32) -> Result<u32, (Refusal, &'static str)> {
        if (1..=WORKSPACES).contains(&workspace) {
            Ok(workspace)
        } else {
            Err((Refusal::Invalid, "a workspace is a number from 1 to 9"))
        }
    }

    /// Carries out one action for a client, or says why not.
    fn carry_out(&mut self, client_id: ClientId, action: Action) -> Result<(), (Refusal, &'static str)> {
        if self.locked() {
            return Err(LOCKED);
        }
        let thread = self.window_actions_thread(client_id);
        if thread.is_some() && self.person_is_typing() && self.moves_keyboard(&action) {
            return Err(TYPING);
        }
        let who = thread.as_deref().unwrap_or("the person");
        match action {
            Action::Show(workspace) => {
                log::info!("windows: {who} shows workspace {workspace}");
                self.show_workspace(workspace);
            }
            Action::Move(window, workspace) => {
                log::info!("windows: {who} moves {} to workspace {workspace}", window_id(window));
                self.move_to_workspace(window, workspace);
            }
            Action::Focus(window) => {
                log::info!("windows: {who} gives {} the keyboard", window_id(window));
                self.focus_window(window);
            }
            Action::Close(window) => {
                log::info!("windows: {who} asks {} to close", window_id(window));
                self.close_toplevel(window);
            }
        }
        Ok(())
    }

    fn make_windows_op(&mut self, client_id: ClientId, id: NewId) -> Result<u32, ProtocolError> {
        if let Some(client) = self.clients.get_mut(&client_id) {
            client.create(
                id,
                Cow::Borrowed(crowbar_windows_op_v1::NAME),
                Some(&crowbar_windows_op_v1::INFO),
                WINDOWS_VERSION,
                ObjectKind::WindowsOp,
            )?;
        }
        Ok(id.0)
    }

    fn answer_windows_op(&mut self, client_id: ClientId, object: u32, result: Result<(), (Refusal, &str)>) {
        if let Err((refusal, message)) = result {
            log::info!("windows: refused {}: {message}", refusal.name());
        }
        let Some(client) = self.clients.get_mut(&client_id) else {
            return;
        };
        match result {
            Ok(()) => client.send(object, crowbar_windows_op_v1::Event::Done),
            Err((refusal, message)) => client.send(
                object,
                crowbar_windows_op_v1::Event::Refused {
                    reason: refusal.code(),
                    message: message.to_string(),
                },
            ),
        }
    }

    fn list_windows(&mut self, client_id: ClientId, id: NewId) -> Result<(), ProtocolError> {
        if let Some(client) = self.clients.get_mut(&client_id) {
            client.create(
                id,
                Cow::Borrowed(crowbar_windows_list_v1::NAME),
                Some(&crowbar_windows_list_v1::INFO),
                WINDOWS_VERSION,
                ObjectKind::WindowsList,
            )?;
        }
        if self.locked() {
            let (refusal, message) = LOCKED;
            if let Some(client) = self.clients.get_mut(&client_id) {
                client.send(
                    id.0,
                    crowbar_windows_list_v1::Event::Refused {
                        reason: refusal.code(),
                        message: message.to_string(),
                    },
                );
            }
            return Ok(());
        }
        let keyboard = self.keyboard_window();
        let events: Vec<crowbar_windows_list_v1::Event> = self
            .windows
            .iter()
            .filter(|window| self.reachable_window(window.surface))
            .map(|window| {
                let requests = self.xdg.get(&window.surface).map(|xdg| &xdg.toplevel);
                let display = self
                    .display_of_window(window.surface)
                    .and_then(|number| self.outputs.iter().find(|output| output.number == number))
                    .map(|output| cap(&output.name));
                crowbar_windows_list_v1::Event::Window {
                    id: window_id(window.surface),
                    app_id: cap(requests.map_or("", |requests| requests.app_id.as_str())),
                    title: cap(requests.map_or("", |requests| requests.title.as_str())),
                    workspace: crate::agent_workspaces::wire_workspace(window.workspace),
                    display,
                    focused: u32::from(keyboard == Some(window.surface)),
                }
            })
            .collect();
        let workspace = self.workspace;
        if let Some(client) = self.clients.get_mut(&client_id) {
            for event in events {
                client.send(id.0, event);
            }
            client.send(id.0, crowbar_windows_list_v1::Event::Done { workspace });
        }
        Ok(())
    }

    /// A thread is about to start an app: for a while, a window of the
    /// person's apps that maps while they type does not take their keyboard
    /// (`windows.rs`). Answered done, locked or not: it changes no window.
    fn starting_app(&mut self, client_id: ClientId, id: NewId) -> Result<(), ProtocolError> {
        let object = self.make_windows_op(client_id, id)?;
        let who = self
            .window_actions_thread(client_id)
            .unwrap_or_else(|| "the person".to_string());
        log::info!("windows: {who} is starting an app");
        self.window_actions.starting_app_until = Some(Instant::now() + self.window_actions.starting_app_hold);
        self.answer_windows_op(client_id, object, Ok(()));
        Ok(())
    }

    /// Whether a new window of the person's apps that maps now must leave
    /// their keyboard where it is: they are typing, and a thread said a
    /// little while ago that it was starting an app.
    pub(crate) fn holds_keyboard_for_a_starting_app(&self) -> bool {
        self.window_actions
            .starting_app_until
            .is_some_and(|until| Instant::now() < until)
            && self.person_is_typing()
    }

    /// Handles a request on `crowbar_windows_v1`.
    pub(crate) fn windows_request(
        &mut self,
        client_id: ClientId,
        request: crowbar_windows_v1::Request,
    ) -> Result<(), ProtocolError> {
        use crowbar_windows_v1::Request;
        let (id, action) = match request {
            Request::Destroy => return Ok(()),
            Request::List { id } => return self.list_windows(client_id, id),
            Request::StartingApp { id } => return self.starting_app(client_id, id),
            Request::ShowWorkspace { id, workspace } => (id, Self::workspace_argument(workspace).map(Action::Show)),
            Request::MoveWindow { id, window, workspace } => (
                id,
                self.window_argument(&window).and_then(|window| {
                    Self::workspace_argument(workspace).map(|workspace| Action::Move(window, workspace))
                }),
            ),
            Request::FocusWindow { id, window } => (id, self.window_argument(&window).map(Action::Focus)),
            Request::CloseWindow { id, window } => (id, self.window_argument(&window).map(Action::Close)),
        };
        let object = self.make_windows_op(client_id, id)?;
        // Locked comes first: a locked desktop says nothing of its windows.
        let result = if self.locked() {
            Err(LOCKED)
        } else {
            action.and_then(|action| self.carry_out(client_id, action))
        };
        self.answer_windows_op(client_id, object, result);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_threads_control_group_names_it() {
        let threads = "/crowbar-lever/threads";
        assert_eq!(
            thread_of_cgroup("0::/crowbar-lever/threads/t-1\n", threads).as_deref(),
            Some("t-1")
        );
        assert_eq!(
            thread_of_cgroup("0::/crowbar-lever/threads/t-1/sub\n", "/crowbar-lever/threads/").as_deref(),
            Some("t-1")
        );
        assert_eq!(thread_of_cgroup("0::/crowbar-lever/lever\n", threads), None);
        assert_eq!(thread_of_cgroup("0::/crowbar-lever/threadsx/t-1\n", threads), None);
        assert_eq!(thread_of_cgroup("0::/crowbar-lever/threads\n", threads), None);
        assert_eq!(thread_of_cgroup("0::/user.slice\n", threads), None);
        assert_eq!(thread_of_cgroup("1:name=x:/crowbar-lever/threads/t-1\n", threads), None);
        assert_eq!(thread_of_cgroup("0::/crowbar-lever/threads/t-1\n", ""), None);
    }

    #[test]
    fn a_caller_whose_control_group_cannot_be_read_is_held_to_a_threads_rules() {
        let threads = "/crowbar-lever/threads";
        assert_eq!(attribute(None, threads).as_deref(), Some(UNATTRIBUTED));
        assert_eq!(attribute(Some("0::/user.slice\n"), threads), None);
        assert_eq!(
            attribute(Some("0::/crowbar-lever/threads/t-1\n"), threads).as_deref(),
            Some("t-1")
        );
    }

    #[test]
    fn a_label_is_cut_on_a_character_boundary() {
        let long = "é".repeat(MAX_LABEL_BYTES);
        let cut = cap(&long);
        assert!(cut.len() <= MAX_LABEL_BYTES);
        assert!(cut.chars().all(|c| c == 'é'));
    }
}
