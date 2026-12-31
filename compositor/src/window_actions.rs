//! The actions on windows and workspaces, for a caller that is not the shell.
//!
//! `crowbar_windows_v1` is offered on each thread's Wayland socket, where a
//! call is that thread's, and on the person's actions socket, where a call is
//! the person's own unless the caller is in Lever's control group. It lists
//! windows, shows a workspace, moves a window to one, gives a window the
//! keyboard, asks a window to close, and hears that a thread is starting an
//! app.
//!
//! - **A caller in Lever's control group is held to a thread's rules**, on
//!   the person's actions socket too: to those of the thread whose group it is
//!   in, or, in any other group there, as [`UNATTRIBUTED`]. The groups belong
//!   to the person's account, so a thread's process can move between them, but
//!   not out of them. It can still have a program outside them call for it, so
//!   this is no wall.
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
//!   its own. `activate_window` is never refused for it, since its token is
//!   the person's own launch.
//!   The person's own call is their own hand, and is never refused for it.
//! - **A close says what became of the window.** From version 3, Fulcrum
//!   answers a close once the window goes, once its app opens a window whose
//!   parent is it, or once
//!   [`CLOSE_WAIT`](crate::model::window_actions::CLOSE_WAIT) has passed,
//!   whichever comes first.
//! - **An app a thread starts never takes the person's keyboard while they
//!   type.** `starting_app`, which `crowbar apps start` sends before a thread
//!   starts an app, holds it for [`STARTING_APP_HOLD`]: a window of the
//!   person's apps that maps while they type opens beneath the window their
//!   keys go to and leaves the keyboard there (`mapping.rs`).

use std::{borrow::Cow, time::Instant};

use fulcrum_wire::{
    NewId,
    protocol::{
        crowbar_windows_v1::{crowbar_windows_list_v1, crowbar_windows_op_v1, crowbar_windows_v1},
        xdg_shell::xdg_toplevel,
    },
};

use crate::{
    State,
    client::{ObjectKind, ProtocolError},
    event_loop::TimerKey,
    identity::Identity,
    log,
    model::{
        ids::{ClientId, InhibitorId, SurfaceId, parse_window_id, window_id},
        modes::Mode,
        window_actions::PendingClose,
        window_placement::{Placement, outer_frame},
        workspaces::WORKSPACES,
        xdg::XdgRole,
    },
};

/// The version of `crowbar_windows_v1` Fulcrum speaks.
pub(crate) const WINDOWS_VERSION: u32 = crowbar_windows_v1::VERSION;

/// The version from which a close is answered with what became of the
/// window.
const CLOSE_ANSWER_VERSION: u32 = 3;
const MINIMIZE_VERSION: u32 = 4;
const OWNED_VERSION: u32 = 6;
const GEOMETRY_VERSION: u32 = 7;

/// The most bytes of an app ID or a title a list gives.
const MAX_LABEL_BYTES: usize = 512;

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
    BringHere(SurfaceId, u32),
    Focus(SurfaceId),
    Close(SurfaceId),
    Minimize(SurfaceId),
    Unminimize(SurfaceId),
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

/// The thread a `/proc/<pid>/cgroup` file names, when its process is under
/// `threads`: `0::/crowbar-lever/threads/t-1` under `/crowbar-lever/threads`
/// is `t-1`, and so is a subagent's group inside it.
pub fn thread_of_cgroup(cgroup_file: &str, threads: &str) -> Option<String> {
    thread_of_group(unified_group(cgroup_file.as_bytes())?, threads)
}

/// The thread whose control group a path is, or is inside.
fn thread_of_group(group: &[u8], threads: &str) -> Option<String> {
    let threads = threads.trim_end_matches('/');
    if threads.is_empty() {
        return None;
    }
    let rest = without_deleted(group)
        .strip_prefix(threads.as_bytes())?
        .strip_prefix(b"/")?;
    let mut parts = rest.split(|byte| *byte == b'/');
    let thread = match parts.next()? {
        b".projects" => {
            let valid = |id: &[u8]| {
                (1..=255).contains(&id.len())
                    && id
                        .iter()
                        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
            };
            let project = parts.next()?;
            let id = parts.next()?;
            if !valid(project) || !valid(id) {
                return None;
            }
            id
        }
        id => id,
    };
    let thread = std::str::from_utf8(thread).ok()?;
    (!thread.is_empty()).then(|| thread.to_string())
}

/// The thread a caller on the person's actions socket acts for, from its
/// `/proc/<pid>/cgroup` file, or `None` where it is the person's own. A caller
/// under Lever's control group that is in no thread's, or whose control group
/// cannot be read or understood, is held to a thread's rules as
/// [`UNATTRIBUTED`], so that neither a move nor a failed read gives a thread
/// the person's hand.
fn attribute(cgroup_file: Option<&[u8]>, threads: &str) -> Option<String> {
    cgroup_file
        .and_then(unified_group)
        .and_then(|group| thread_of_group(group, threads))
        .or_else(|| is_under_lever(cgroup_file, threads).then(|| UNATTRIBUTED.to_string()))
}

/// Lever's control group, which holds the group of its threads: every group
/// under it belongs to the person's account, so a thread's process can move
/// itself to any of them.
fn levers_group(threads: &str) -> &str {
    let threads = threads.trim_end_matches('/');
    match threads.rsplit_once('/') {
        Some((lever, _)) if !lever.is_empty() => lever,
        _ => threads,
    }
}

/// The path on the one `0::` line of a `/proc/<pid>/cgroup` file, or `None`
/// where the file is not what the kernel writes.
fn unified_group(cgroup_file: &[u8]) -> Option<&[u8]> {
    let mut unified = None;
    for line in cgroup_file
        .strip_suffix(b"\n")
        .unwrap_or(cgroup_file)
        .split(|byte| *byte == b'\n')
    {
        let mut fields = line.splitn(3, |byte| *byte == b':');
        let (id, controllers, path) = (fields.next()?, fields.next()?, fields.next()?);
        if id.is_empty() || !id.iter().all(u8::is_ascii_digit) || !path.starts_with(b"/") {
            return None;
        }
        if id == b"0" && (!controllers.is_empty() || unified.replace(path).is_some()) {
            return None;
        }
    }
    unified
}

/// A control group's path without the mark the kernel puts on one that has
/// been removed.
fn without_deleted(group: &[u8]) -> &[u8] {
    group.strip_suffix(b" (deleted)").unwrap_or(group)
}

/// Whether a `/proc/<pid>/cgroup` file puts its process in Lever's control
/// group or anywhere under it, given the group of Lever's threads. A file
/// that could not be read or understood counts as under it.
fn is_under_lever(cgroup_file: Option<&[u8]>, threads: &str) -> bool {
    let Some(group) = cgroup_file.and_then(unified_group) else {
        return true;
    };
    without_deleted(group)
        .strip_prefix(levers_group(threads).as_bytes())
        .is_some_and(|rest| rest.is_empty() || rest.starts_with(b"/"))
}

/// Whether a `/proc/<pid>/cgroup` file puts its process in the group Lever
/// itself runs in, beside its threads' groups.
fn is_levers_own(cgroup_file: Option<&[u8]>, threads: &str) -> bool {
    cgroup_file
        .and_then(unified_group)
        .and_then(|group| group.strip_prefix(levers_group(threads).as_bytes()))
        .is_some_and(|rest| rest == b"/lever")
}

/// What a caller held to a thread's rules is called where its control group
/// names no thread.
const UNATTRIBUTED: &str = "(unattributed)";

impl State {
    /// Says where Lever's threads' control groups are, as
    /// `/proc/<pid>/cgroup` names them, so that a caller from Lever's
    /// control group on the person's actions socket is held to a thread's
    /// rules.
    pub fn set_thread_cgroups(&mut self, path: Option<String>) {
        self.window_actions.set_thread_cgroups(path);
    }

    /// For the tests: how long the person counts as typing after their last
    /// key.
    #[cfg(any(test, feature = "test-support"))]
    pub fn set_typing_quiet(&mut self, quiet: std::time::Duration) {
        self.window_actions.set_typing_quiet(quiet);
    }

    /// For the tests: how long a thread's `starting_app` holds.
    #[cfg(any(test, feature = "test-support"))]
    pub fn set_starting_app_hold(&mut self, hold: std::time::Duration) {
        self.window_actions.set_starting_app_hold(hold);
    }

    /// For the tests: how long a close waits on its window.
    #[cfg(any(test, feature = "test-support"))]
    pub fn set_close_wait(&mut self, wait: std::time::Duration) {
        self.window_actions.set_close_wait(wait);
    }

    /// The person's own key went down and was sent to `focus`.
    pub(crate) fn note_person_typed(&mut self, key: u32) {
        self.window_actions.note_typed(key);
    }

    /// The person's own key went up. Only a key that counted going down
    /// counts going up.
    pub(crate) fn note_person_key_up(&mut self, key: u32) {
        self.window_actions.note_key_up(key);
    }

    /// The thread a client acts for: the thread of its socket, or, on the
    /// person's actions socket, what its control group says ([`attribute`]).
    pub(crate) fn window_actions_thread(&self, client_id: ClientId) -> Option<String> {
        let client = self.client(client_id)?;
        match client.identity {
            Identity::Thread(sock) => Some(
                self.thread_id_for_socket(sock)
                    .map_or_else(|| format!("socket-{sock}"), str::to_string),
            ),
            Identity::Person => client.acting_thread.clone(),
            _ => None,
        }
    }

    /// Whether a process of the person's is on the Agent's side: anywhere in
    /// Lever's control group, or where that cannot be told. Never where
    /// nothing says where threads' groups are.
    pub(crate) fn is_agents_process(&self, pid: Option<u32>) -> bool {
        self.window_actions.thread_cgroups().is_some_and(|threads| {
            let file = pid.and_then(|pid| std::fs::read(format!("/proc/{pid}/cgroup")).ok());
            is_under_lever(file.as_deref(), &threads)
        })
    }

    /// Whether a process is Lever itself, and none that a thread runs. True of
    /// any where nothing says where threads' groups are.
    pub(crate) fn is_levers_process(&self, pid: Option<u32>) -> bool {
        self.window_actions.thread_cgroups().is_none_or(|threads| {
            let file = pid.and_then(|pid| std::fs::read(format!("/proc/{pid}/cgroup")).ok());
            is_levers_own(file.as_deref(), &threads)
        })
    }

    /// The thread a process of the person's acts for ([`attribute`]). `None`
    /// where the process is the person's own, or nothing says where threads'
    /// groups are.
    fn thread_of_process(&self, pid: Option<u32>) -> Option<String> {
        let threads = self.window_actions.thread_cgroups()?;
        let file = pid.and_then(|pid| std::fs::read(format!("/proc/{pid}/cgroup")).ok());
        attribute(file.as_deref(), &threads)
    }

    /// Reads the control group of a new client on the person's actions
    /// socket, and holds it to a thread's rules where it is not the person's
    /// own.
    pub(crate) fn attribute_person_client(&mut self, client_id: ClientId) {
        let thread = self
            .client(client_id)
            .and_then(|client| self.thread_of_process(client.pid));
        let Some(client) = self.client_mut(client_id) else {
            return;
        };
        client.acting_thread = thread;
        if let Some(thread) = &client.acting_thread {
            let pid = client.pid.map_or_else(|| "unknown".to_string(), |pid| pid.to_string());
            log::info!("person's actions socket: pid {pid} acts for thread {thread}");
        }
    }

    /// The window that has the person's keyboard, or whose popup has it.
    fn keyboard_window(&self) -> Option<SurfaceId> {
        self.window_of_focus(self.keyboard_focus_surface()?)
    }

    /// The windows the person's keys go to: the one that has the keyboard
    /// now, and the one they go back to when the launcher, the Agent's
    /// surface, or an ask lets go of it. The Agent's drawer keeps the window
    /// before it apart, for `unfocus_agent`, which may come after the drawer
    /// has gone; Fulcrum forgets it once the keyboard goes anywhere else.
    fn keyboard_windows(&self) -> Vec<SurfaceId> {
        [
            self.keyboard_focus_surface(),
            self.desktop_keyboard_focus(),
            self.agent_keyboard_before(),
        ]
        .into_iter()
        .flatten()
        .filter_map(|focus| self.window_of_focus(focus))
        .collect()
    }

    /// Whether a window may be reached by an action: an app's window,
    /// mapped, and none of the shell's.
    pub(crate) fn reachable_window(&self, surface: SurfaceId) -> bool {
        self.window_stack().iter().any(|window| window.surface == surface)
            && !self.is_agent_window(surface)
            && self
                .surface(surface)
                .and_then(|surface| self.client(surface.client))
                .is_some_and(|client| !client.identity.is_shell())
    }

    /// Whether an action would change where the person's keys go.
    fn moves_keyboard(&self, action: &Action) -> bool {
        let keyboard = self.keyboard_windows();
        match *action {
            Action::Show(workspace) => {
                // Showing a workspace ends any agent-workspace visit and takes keyboard focus from windows there.
                let ends_visit = self.agent_workspaces.visited_workspace().is_some_and(|visited| {
                    keyboard
                        .iter()
                        .any(|window| self.workspace_of(*window) == Some(visited))
                });
                ends_visit
                    || (workspace != self.workspace()
                        && keyboard.iter().any(|window| self.workspace_of(*window).is_some()))
            }
            Action::Move(window, workspace) => self
                .moving_with(window, workspace)
                .iter()
                .any(|member| keyboard.contains(member) && self.workspace_of(*member) != Some(workspace)),
            Action::BringHere(window, workspace) => {
                self.moves_keyboard(&Action::Move(window, workspace)) || self.moves_keyboard(&Action::Show(workspace))
            }
            Action::Focus(window) => self.keyboard_focus_surface().map(|focus| self.root_of(focus)) != Some(window),
            Action::Close(_) => true,
            Action::Minimize(window) => {
                let family = self.window_family(window);
                keyboard.iter().any(|held| family.contains(held))
            }
            Action::Unminimize(_) => false,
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

    fn checked_arrangement(
        &self,
        action: u32,
        thread: &str,
        window: Option<&str>,
        workspace: u32,
        visiting: Option<&str>,
    ) -> Result<Action, (Refusal, &'static str)> {
        use crowbar_windows_v1::workspace_action::{BRING_HERE, RETURN, VISIT};
        let changed = (Refusal::Invalid, "the workspace or visit changed");
        if thread.is_empty()
            || self.workspace() != Self::workspace_argument(workspace)?
            || self.visiting_thread() != visiting
            || self.output_for_new_window().is_none()
        {
            return Err(changed);
        }
        if action == RETURN {
            return (visiting == Some(thread) && window.is_none())
                .then_some(Action::Show(workspace))
                .ok_or(changed);
        }
        let surface = self.window_argument(window.ok_or(NO_WINDOW)?)?;
        if self.window_thread(surface) != Some(thread)
            || self
                .agent_workspace_of(thread)
                .is_none_or(|id| self.workspace_of(surface) != Some(id))
        {
            return Err(NO_WINDOW);
        }
        match action {
            VISIT if visiting != Some(thread) => Ok(Action::Focus(surface)),
            BRING_HERE => Ok(Action::BringHere(surface, workspace)),
            _ => Err(changed),
        }
    }

    pub(crate) fn arrange_from_drawer(
        &mut self,
        action: &str,
        thread: &str,
        window: Option<&str>,
        workspace: u32,
        visiting: Option<&str>,
    ) -> Result<(), &'static str> {
        use crowbar_windows_v1::workspace_action::{BRING_HERE, RETURN, VISIT};
        let action = match action {
            "visit" => VISIT,
            "return" => RETURN,
            "bring_here" => BRING_HERE,
            _ => return Err("unknown workspace action"),
        };
        let checked = self
            .checked_arrangement(action, thread, window, workspace, visiting)
            .map_err(|(_, reason)| reason)?;
        if let Action::Focus(surface) = checked {
            self.show_agent_workspace(thread)?;
            self.unminimize_window(surface);
            return Ok(());
        }
        self.carry_out(None, checked).map_err(|(_, reason)| reason)
    }

    fn carry_out(&mut self, thread: Option<&str>, action: Action) -> Result<(), (Refusal, &'static str)> {
        if self.locked() {
            return Err(LOCKED);
        }
        if thread.is_some() && self.person_is_typing() && self.moves_keyboard(&action) {
            return Err(TYPING);
        }
        let who = thread.unwrap_or("the person");
        match action {
            Action::Show(workspace) => {
                log::info!("windows: {who} shows workspace {workspace}");
                self.show_workspace(workspace);
            }
            Action::Move(window, workspace) => {
                log::info!("windows: {who} moves {} to workspace {workspace}", window_id(window));
                self.move_to_workspace(window, workspace);
            }
            Action::BringHere(window, workspace) => {
                log::info!("windows: {who} brings {} to workspace {workspace}", window_id(window));
                self.move_to_workspace(window, workspace);
                self.unminimize_window(window);
                self.show_workspace(workspace);
            }
            Action::Focus(window) => {
                log::info!("windows: {who} gives {} the keyboard", window_id(window));
                self.focus_window(window);
            }
            Action::Close(window) => {
                log::info!("windows: {who} asks {} to close", window_id(window));
                self.close_toplevel(window);
            }
            Action::Minimize(window) => {
                log::info!("windows: {who} minimizes {}", window_id(window));
                self.minimize_window(window);
            }
            Action::Unminimize(window) => {
                log::info!("windows: {who} unminimizes {}", window_id(window));
                self.unminimize_window(window);
            }
        }
        Ok(())
    }

    fn make_windows_op(
        &mut self,
        client_id: ClientId,
        version: u32,
        id: NewId,
        inhibitor: Option<InhibitorId>,
    ) -> Result<u32, ProtocolError> {
        if let Some(client) = self.client_mut(client_id) {
            client.create(
                id,
                Cow::Borrowed(crowbar_windows_op_v1::NAME),
                Some(&crowbar_windows_op_v1::INFO),
                version,
                ObjectKind::WindowsOp(inhibitor),
            )?;
        }
        Ok(id.0)
    }

    /// Asks a toplevel to close via `xdg_toplevel.close`.
    pub(crate) fn close_toplevel(&mut self, surface: SurfaceId) {
        let Some(xdg) = self.xdg_surface(surface) else {
            return;
        };
        let XdgRole::Toplevel { object } = xdg.role else {
            return;
        };
        let client_id = xdg.client;
        log::debug!("window close requested surface={surface}");
        if let Some(client) = self.client_mut(client_id) {
            client.send(object, xdg_toplevel::Event::Close);
        }
    }

    /// Lever says a thread has long been idle: each of the `named` windows
    /// still in its Agent's workspace is asked to close, unless the person is
    /// there. A dialog goes with the window it belongs to.
    pub(crate) fn close_unseen_windows(&mut self, thread: &str, named: &str) {
        let Some(workspace) = self.agent_workspace_of(thread) else {
            return;
        };
        if self.workspace_is_showing(workspace) {
            return;
        }
        let unseen: Vec<SurfaceId> = self
            .window_stack()
            .iter()
            .filter(|window| window.workspace == workspace && window.thread.as_deref() == Some(thread))
            .map(|window| window.surface)
            .filter(|surface| self.lineage(*surface).nth(1).is_none())
            .filter(|surface| named.lines().any(|id| id == window_id(*surface)))
            .collect();
        for window in unseen {
            log::info!(
                "windows: idle thread {thread} leaves {}, asked to close",
                window_id(window)
            );
            self.close_toplevel(window);
        }
    }

    pub(crate) fn close_windows_of_thread(&mut self, thread: &str, named: &str) {
        let windows: Vec<SurfaceId> = self
            .window_stack()
            .iter()
            .filter(|window| window.thread.as_deref() == Some(thread))
            .map(|window| window.surface)
            .filter(|surface| named.lines().any(|id| id == window_id(*surface)))
            .collect();
        for &window in &windows {
            if self.lineage(window).skip(1).any(|parent| windows.contains(&parent)) {
                continue;
            }
            log::info!(
                "windows: thread {thread} is to end, {} asked to close",
                window_id(window)
            );
            self.press_close(window);
        }
    }

    pub(crate) fn press_close(&mut self, window: SurfaceId) {
        let minimized = self.is_minimized(window);
        self.close_toplevel(window);
        if minimized {
            self.wait_on_close(None, window);
        }
    }

    fn wait_on_close(&mut self, reply: Option<(ClientId, u32)>, window: SurfaceId) {
        let number = self.window_actions.next_close();
        let deadline = Instant::now() + self.window_actions.close_wait();
        let timer = self.set_timer(deadline, TimerKey::CloseWait(number));
        self.window_actions
            .wait_on_close(number, PendingClose { reply, window, timer });
    }

    fn answer_close(&mut self, close: PendingClose, event: crowbar_windows_op_v1::Event) {
        self.cancel_timer(close.timer);
        let Some((client_id, object)) = close.reply else {
            return;
        };
        let Some(client) = self.client_mut(client_id) else {
            return;
        };
        if client
            .objects
            .get(&object)
            .is_some_and(|object| matches!(object.kind, ObjectKind::WindowsOp(_)))
        {
            client.send(object, event);
        }
    }

    /// A client destroyed an action's answer object: a close waiting to be
    /// answered on it is dropped, so that no later object with its ID hears
    /// the answer.
    pub(crate) fn windows_op_destroyed(&mut self, client: ClientId, object: u32) {
        for close in self.window_actions.take_closes_answered_on(client, object) {
            self.cancel_timer(close.timer);
        }
    }

    fn sole_owned_window(&self, client_id: ClientId) -> Option<SurfaceId> {
        let caller = self.client(client_id)?.pid.filter(|pid| *pid > 0)?;
        let thread = self.window_actions_thread(client_id);
        let mut owned = self.window_stack().iter().filter(|window| {
            window.thread == thread
                && self
                    .surface(window.surface)
                    .and_then(|surface| self.client(surface.client))
                    .and_then(|client| client.pid)
                    == Some(caller)
                && self.reachable_window(window.surface)
        });
        let surface = owned.next()?.surface;
        owned.next().is_none().then_some(surface)
    }

    fn inhibit_idle(&mut self, client_id: ClientId, version: u32, id: NewId) -> Result<(), ProtocolError> {
        let target = if self.locked() {
            Err(LOCKED)
        } else {
            self.sole_owned_window(client_id).ok_or(NO_WINDOW)
        };
        let grant = target.map(|surface| (self.next_resource(), surface));
        let object = self.make_windows_op(client_id, version, id, grant.ok().map(|(inhibitor, _)| inhibitor))?;
        let answer = grant.map(|(inhibitor, surface)| self.inhibit_surface(inhibitor, surface));
        self.answer_windows_op(client_id, object, answer);
        Ok(())
    }

    /// A close's time ran out with its window still open and no dialog.
    pub(crate) fn close_wait_over(&mut self, number: u64) {
        let Some(close) = self.window_actions.take_close(number) else {
            return;
        };
        log::info!("windows: {} is still open", window_id(close.window));
        self.auto_restore_for_prompt(close.window);
        self.answer_close(close, crowbar_windows_op_v1::Event::StillOpen { dialog: None });
    }

    /// A window went: each close waiting on it is answered closed.
    pub(crate) fn closing_window_went(&mut self, window: SurfaceId) {
        for close in self.window_actions.take_closes_of(window) {
            log::info!("windows: {} closed", window_id(window));
            self.answer_close(close, crowbar_windows_op_v1::Event::Closed);
        }
    }

    /// A window mapped with `parent` as its parent: each close waiting on
    /// the parent is answered still open, with this dialog.
    pub(crate) fn closing_window_opened(&mut self, parent: SurfaceId, dialog: SurfaceId) {
        for close in self.window_actions.take_closes_of(parent) {
            log::info!(
                "windows: {} is still open, with dialog {}",
                window_id(parent),
                window_id(dialog)
            );
            self.answer_close(
                close,
                crowbar_windows_op_v1::Event::StillOpen {
                    dialog: Some(window_id(dialog)),
                },
            );
        }
    }

    fn answer_windows_op(&mut self, client_id: ClientId, object: u32, result: Result<(), (Refusal, &str)>) {
        if let Err((refusal, message)) = result {
            log::info!("windows: refused {}: {message}", refusal.name());
        }
        let Some(client) = self.client_mut(client_id) else {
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

    fn list_windows(&mut self, client_id: ClientId, version: u32, id: NewId) -> Result<(), ProtocolError> {
        if let Some(client) = self.client_mut(client_id) {
            client.create(
                id,
                Cow::Borrowed(crowbar_windows_list_v1::NAME),
                Some(&crowbar_windows_list_v1::INFO),
                version,
                ObjectKind::WindowsList,
            )?;
        }
        if self.locked() {
            let (refusal, message) = LOCKED;
            if let Some(client) = self.client_mut(client_id) {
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
        let caller = self
            .client(client_id)
            .and_then(|client| client.pid)
            .filter(|pid| *pid != 0);
        let thread = self.window_actions_thread(client_id);
        let mut events = Vec::new();
        for window in self
            .window_stack()
            .iter()
            .filter(|window| self.reachable_window(window.surface))
        {
            let requests = self.xdg_surface(window.surface).map(|xdg| &xdg.toplevel);
            let display = self
                .display_of_window(window.surface)
                .and_then(|number| self.outputs().iter().find(|output| output.number == number))
                .map(|output| cap(&output.name));
            let win_id = window_id(window.surface);
            events.push(crowbar_windows_list_v1::Event::Window {
                id: win_id.clone(),
                app_id: cap(requests.map_or("", |requests| requests.app_id.as_str())),
                title: cap(requests.map_or("", |requests| requests.title.as_str())),
                workspace: crate::agent_workspaces::wire_workspace(window.workspace),
                display,
                focused: u32::from(keyboard == Some(window.surface)),
            });
            if version >= OWNED_VERSION
                && caller.is_some()
                && thread == window.thread
                && self
                    .surface(window.surface)
                    .and_then(|s| self.client(s.client))
                    .and_then(|c| c.pid)
                    == caller
            {
                events.push(crowbar_windows_list_v1::Event::WindowOwned { id: win_id.clone() });
            }
            if version >= MINIMIZE_VERSION {
                events.push(crowbar_windows_list_v1::Event::WindowMinimized {
                    id: win_id.clone(),
                    minimized: u32::from(window.minimized),
                });
            }
            if version >= GEOMETRY_VERSION
                && (1..=WORKSPACES).contains(&window.workspace)
                && let Some(output) = self.display_of_window(window.surface)
            {
                use crowbar_windows_list_v1::placement_state as state;
                let area = self.usable_area(output);
                let content = window.tile().unwrap_or_else(|| self.window_rect(window));
                let mut outer = if window.mode == Mode::Fullscreen {
                    content
                } else {
                    outer_frame(content, self.bar_height(window.surface))
                };
                outer.x = outer.x.saturating_sub(area.x);
                outer.y = outer.y.saturating_sub(area.y);
                let basis = Placement::capture(outer, area);
                let state = if window.minimized {
                    state::MINIMIZED
                } else {
                    match window.mode {
                        Mode::Floating => state::FLOATING,
                        Mode::Left | Mode::Right => state::SNAPPED,
                        Mode::Maximized => state::MAXIMIZED,
                        Mode::Fullscreen => state::FULLSCREEN,
                    }
                };
                events.push(crowbar_windows_list_v1::Event::WindowGeometry {
                    id: win_id,
                    state,
                    x: outer.x,
                    y: outer.y,
                    width: outer.width,
                    height: outer.height,
                    usable_width: area.width,
                    usable_height: area.height,
                    x_bp: u32::from(basis.x_bp),
                    y_bp: u32::from(basis.y_bp),
                    width_bp: u32::from(basis.width_bp),
                    height_bp: u32::from(basis.height_bp),
                });
            }
        }
        let workspace = self.workspace();
        if let Some(client) = self.client_mut(client_id) {
            for event in events {
                client.send(id.0, event);
            }
            client.send(id.0, crowbar_windows_list_v1::Event::Done { workspace });
        }
        Ok(())
    }

    /// A thread is about to start an app: for a while, a window of the
    /// person's apps that maps while they type does not take their keyboard
    /// (`mapping.rs`). Answered done, locked or not: it changes no window.
    fn starting_app(&mut self, client_id: ClientId, version: u32, id: NewId) -> Result<(), ProtocolError> {
        let object = self.make_windows_op(client_id, version, id, None)?;
        let who = self
            .window_actions_thread(client_id)
            .unwrap_or_else(|| "the person".to_string());
        log::info!("windows: {who} is starting an app");
        self.window_actions.app_is_starting();
        self.answer_windows_op(client_id, object, Ok(()));
        Ok(())
    }

    /// The person's launch is answered by a window of an app whose running
    /// copy cannot present the launch's token itself (`activation.rs`).
    fn activate_window(
        &mut self,
        client_id: ClientId,
        version: u32,
        id: NewId,
        window: &str,
        token: &str,
    ) -> Result<(), ProtocolError> {
        let object = self.make_windows_op(client_id, version, id, None)?;
        let result = if self.locked() {
            Err(LOCKED)
        } else {
            self.window_argument(window).and_then(|window| {
                self.answer_launch(token, window)
                    .then_some(())
                    .ok_or((Refusal::Invalid, "no launch is waiting with that token"))
            })
        };
        self.answer_windows_op(client_id, object, result);
        Ok(())
    }

    /// Handles a request on `crowbar_windows_v1`.
    pub(crate) fn windows_request(
        &mut self,
        client_id: ClientId,
        version: u32,
        request: crowbar_windows_v1::Request,
    ) -> Result<(), ProtocolError> {
        use crowbar_windows_v1::Request;
        let (id, action) = match request {
            Request::Destroy => return Ok(()),
            Request::ActivateWindow { id, window, token } => {
                return self.activate_window(client_id, version, id, &window, &token);
            }
            Request::List { id } => return self.list_windows(client_id, version, id),
            Request::StartingApp { id } => return self.starting_app(client_id, version, id),
            Request::InhibitIdle { id } => {
                return self.inhibit_idle(client_id, version, id);
            }
            Request::ArrangeAgentWorkspace {
                id,
                action,
                thread,
                window,
                workspace,
                visiting,
            } => (
                id,
                self.checked_arrangement(action, &thread, window.as_deref(), workspace, visiting.as_deref()),
            ),
            Request::ShowWorkspace { id, workspace } => (id, Self::workspace_argument(workspace).map(Action::Show)),
            Request::MoveWindow { id, window, workspace } => (
                id,
                self.window_argument(&window).and_then(|window| {
                    Self::workspace_argument(workspace).map(|workspace| Action::Move(window, workspace))
                }),
            ),
            Request::FocusWindow { id, window } => (id, self.window_argument(&window).map(Action::Focus)),
            Request::CloseWindow { id, window } => (id, self.window_argument(&window).map(Action::Close)),
            Request::MinimizeWindow { id, window } => (id, self.window_argument(&window).map(Action::Minimize)),
            Request::UnminimizeWindow { id, window } => (id, self.window_argument(&window).map(Action::Unminimize)),
        };
        let object = self.make_windows_op(client_id, version, id, None)?;
        let closing = match action {
            Ok(Action::Close(window)) => Some((window, version >= CLOSE_ANSWER_VERSION)),
            _ => None,
        };
        let result = if self.locked() {
            Err(LOCKED)
        } else {
            let thread = self.window_actions_thread(client_id);
            action.and_then(|action| self.carry_out(thread.as_deref(), action))
        };
        if let (Ok(()), Some((window, wait_answer))) = (result, closing) {
            if wait_answer {
                self.wait_on_close(Some((client_id, object)), window);
                return Ok(());
            }
            if self.is_minimized(window) {
                self.wait_on_close(None, window);
            }
        }
        self.answer_windows_op(client_id, object, result);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_project_group_alone_grants_no_thread_its_authority() {
        let threads = "/crowbar-lever/threads";
        for suffix in [
            ".projects",
            ".projects/p",
            ".projects//t",
            ".projects/../t",
            ".projects/p/.probe",
        ] {
            let contents = format!("0::{threads}/{suffix}\n");
            assert_eq!(
                attribute(Some(contents.as_bytes()), threads).as_deref(),
                Some(UNATTRIBUTED)
            );
        }
    }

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

    struct Layout {
        threads: &'static str,
        threads_segments: &'static [&'static str],
        lever_segments: &'static [&'static str],
    }

    const LAYOUTS: [Layout; 4] = [
        Layout {
            threads: "/crowbar-lever/threads",
            threads_segments: &["crowbar-lever", "threads"],
            lever_segments: &["crowbar-lever"],
        },
        Layout {
            threads: "/crowbar-lever/threads/",
            threads_segments: &["crowbar-lever", "threads"],
            lever_segments: &["crowbar-lever"],
        },
        Layout {
            threads: "/x/crowbar-lever/threads",
            threads_segments: &["x", "crowbar-lever", "threads"],
            lever_segments: &["x", "crowbar-lever"],
        },
        Layout {
            threads: "/threads",
            threads_segments: &["threads"],
            lever_segments: &["threads"],
        },
    ];

    fn for_each_path_and_file(mut check: impl FnMut(&Layout, &[&str], &str)) {
        const SEGMENTS: [&str; 6] = ["crowbar-lever", "crowbar-lever-other", "threads", "lever", "t-1", "x"];
        let mut paths = vec![Vec::new()];
        for depth in 0..4 {
            let longer: Vec<Vec<&str>> = paths
                .iter()
                .filter(|path| path.len() == depth)
                .flat_map(|path| SEGMENTS.map(|segment| [&path[..], &[segment]].concat()))
                .collect();
            paths.extend(longer);
        }
        for layout in &LAYOUTS {
            for path in &paths {
                let written = format!("/{}", path.join("/"));
                for file in [
                    format!("0::{written}\n"),
                    format!("0::{written} (deleted)\n"),
                    format!("12:cpu,cpuacct:/crowbar-lever\n1:name=systemd:/\n0::{written}\n"),
                ] {
                    check(layout, path, &file);
                }
            }
        }
    }

    #[test]
    fn a_process_is_under_lever_exactly_where_its_path_begins_with_levers_segments() {
        for_each_path_and_file(|layout, path, file| {
            assert_eq!(
                is_under_lever(Some(file.as_bytes()), layout.threads),
                path.starts_with(layout.lever_segments),
                "{file:?} beside {}",
                layout.threads
            );
        });
    }

    #[test]
    fn a_caller_is_a_thread_unattributed_or_the_person_exactly_by_its_paths_segments() {
        for_each_path_and_file(|layout, path, file| {
            let expected = match path.strip_prefix(layout.threads_segments) {
                Some([thread, ..]) => Some(*thread),
                _ if path.starts_with(layout.lever_segments) => Some(UNATTRIBUTED),
                _ => None,
            };
            assert_eq!(
                attribute(Some(file.as_bytes()), layout.threads).as_deref(),
                expected,
                "{file:?} beside {}",
                layout.threads
            );
        });
    }

    #[test]
    fn a_control_group_that_cannot_be_read_or_understood_counts_as_under_lever() {
        let threads = "/crowbar-lever/threads";
        assert!(is_under_lever(None, threads));
        for file in [
            &b""[..],
            b"\n",
            b"0::\n",
            b"0::user.slice\n",
            b"0::/user.slice\n0::/user.slice\n",
            b"0:cpu:/user.slice\n",
            b"1:cpu:/user.slice\n",
            b"0::/user.slice\nnot a line\n",
            b"0::/crowbar-lever/\xff\n",
        ] {
            assert!(
                is_under_lever(Some(file), threads),
                "{:?}",
                String::from_utf8_lossy(file)
            );
            assert_eq!(
                attribute(Some(file), threads).as_deref(),
                Some(UNATTRIBUTED),
                "{:?}",
                String::from_utf8_lossy(file)
            );
        }
        assert!(!is_under_lever(Some(b"0::/user.slice/\xff\n"), threads));
    }

    #[test]
    fn a_caller_whose_control_group_cannot_be_read_is_held_to_a_threads_rules() {
        assert_eq!(attribute(None, "/crowbar-lever/threads").as_deref(), Some(UNATTRIBUTED));
    }

    #[test]
    fn a_control_group_that_is_not_utf_8_counts_by_where_it_is() {
        for (file, expected) in [
            (&b"0::/crowbar-lever/threads/\xff\n"[..], Some(UNATTRIBUTED)),
            (b"0::/crowbar-lever/threads/t-1/\xff\n", Some("t-1")),
            (b"0::/user.slice/\xff\n", None),
        ] {
            assert_eq!(
                attribute(Some(file), "/crowbar-lever/threads").as_deref(),
                expected,
                "{:?}",
                String::from_utf8_lossy(file)
            );
        }
    }

    #[test]
    fn a_label_is_cut_on_a_character_boundary() {
        let long = "é".repeat(MAX_LABEL_BYTES);
        let cut = cap(&long);
        assert!(cut.len() <= MAX_LABEL_BYTES);
        assert!(cut.chars().all(|c| c == 'é'));
    }
}
