//! Every way a client can connect.
//!
//! - **The shell's socket.** Base puts it in a directory that only the
//!   compositor and the shell can enter.
//! - **The apps' socket.** Every app connects here, as the person's account.
//!   Base links it into the person's runtime directory, where
//!   `WAYLAND_DISPLAY` names it.
//! - **The recorder's socket.** The person's screen recorder connects here, as
//!   the person's account. It takes one connection at a time, and refuses a
//!   process anywhere in Lever's control group.
//!
//! On each, the compositor checks the peer's user ID as the kernel reports
//! it, and refuses any other.
//!
//! A socket that cannot accept, as when the compositor has no descriptor
//! left, is left alone for [`ACCEPT_RETRY`] and then tried again. It does not
//! end the compositor.

use std::{
    fs, io,
    os::{
        fd::AsFd,
        unix::{
            fs::PermissionsExt,
            net::{UnixListener, UnixStream},
        },
    },
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use fulcrum_wire::protocol::crowbar_agent_v1::crowbar_thread_socket_v1;
use rustix::event::{PollFd, PollFlags, Timespec, poll};

use crate::{
    State,
    client::ObjectKind,
    event_loop::{TimerKey, Token},
    identity::Identity,
    log,
    model::{connections::PathListener, ids::ClientId},
};

/// How long a socket is left alone after it could not accept. The
/// connection it could not take stays ready, so without the wait the
/// compositor would try again at once, for as long as the cause lasts.
pub const ACCEPT_RETRY: Duration = Duration::from_secs(1);

/// Where one part connects, and the only user ID accepted there.
#[derive(Clone, Debug)]
pub struct TrustedPart {
    /// The path socket. Base makes its directory and decides who can enter.
    pub socket: PathBuf,
    /// The only user ID the compositor accepts on that socket.
    pub uid: u32,
}

/// The two sockets Wayland clients connect to.
#[derive(Clone, Debug)]
pub struct TrustedParts {
    /// The shell's socket, and the shell's user ID.
    pub shell: TrustedPart,
    /// The apps' socket, and the person's user ID.
    pub apps: TrustedPart,
}

impl State {
    pub(crate) fn invite_idle_player(&mut self, path: &Path, manual: bool) -> Option<crate::model::lock::IdleVisit> {
        let (server, display) = UnixStream::pair().ok()?;
        let permission = crate::idle_art::invite(path, &display, manual)
            .inspect_err(|error| log::warning!("could not invite the idle player: {error}"))
            .ok()?;
        self.add_client(server, Identity::IdleArt, None);
        let client = self.next_client;
        self.client(client)?;
        if self
            .watch_as(permission.as_fd(), Token::IdlePermission(client), false)
            .is_err()
        {
            self.disconnect(client);
            return None;
        }
        Some(crate::model::lock::IdleVisit {
            client,
            permission,
            manual,
            keyboard_only: false,
        })
    }

    /// Starts listening for the shell and for the person's apps.
    pub fn listen(&mut self, parts: &TrustedParts) -> io::Result<()> {
        self.listen_for(&parts.shell, Identity::Shell)?;
        self.listen_for(&parts.apps, Identity::App)?;
        Ok(())
    }

    /// Starts listening on Lever's own Wayland socket, checked against `uid`
    /// (`--apps-uid`), and prepares `<socket_dir>/threads/` for per-thread
    /// Wayland sockets.
    pub fn listen_for_agent_wayland(&mut self, socket: &Path, uid: u32) -> io::Result<()> {
        let threads_dir = socket
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."))
            .join("threads");
        self.thread_sockets.configure_dir(threads_dir, uid)?;
        self.listen_for(
            &TrustedPart {
                socket: socket.to_path_buf(),
                uid,
            },
            Identity::Lever,
        )
    }

    /// Starts listening on the person's actions socket, checked against
    /// `uid` (`--apps-uid`), where the person's `crowbar` command reaches the
    /// actions on windows and workspaces.
    pub fn listen_for_person_actions(&mut self, socket: &Path, uid: u32) -> io::Result<()> {
        self.listen_for(
            &TrustedPart {
                socket: socket.to_path_buf(),
                uid,
            },
            Identity::Person,
        )
    }

    /// Starts listening on the recorder's socket, checked against `uid`
    /// (`--apps-uid`), where the person's screen recorder captures displays,
    /// regions, and windows.
    pub fn listen_for_recorder(&mut self, socket: &Path, uid: u32) -> io::Result<()> {
        self.listen_for(
            &TrustedPart {
                socket: socket.to_path_buf(),
                uid,
            },
            Identity::Recorder,
        )
    }

    /// Whether the process `pid` may be the recorder: none on the Agent's side
    /// may, nor may a second one while the first is still connected.
    fn admit_recorder(&mut self, pid: Option<u32>) -> Result<(), String> {
        if self.is_agents_process(pid) {
            return Err("the process is in Lever's control group, or its group cannot be told".into());
        }
        let connected = self
            .clients
            .iter()
            .find(|(_, client)| client.identity == Identity::Recorder)
            .map(|(id, client)| (*id, client.doomed || hung_up(client.conn.stream())));
        match connected {
            Some((_, false)) => Err("a recorder is connected already".into()),
            Some((gone, true)) => {
                self.disconnect(gone);
                Ok(())
            }
            None => Ok(()),
        }
    }

    fn listen_for(&mut self, part: &TrustedPart, identity: Identity) -> io::Result<()> {
        match fs::remove_file(&part.socket) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        let listener = UnixListener::bind(&part.socket)?;
        // Allow socket directory owner and group to connect; peer UID checks below enforce identity.
        fs::set_permissions(&part.socket, fs::Permissions::from_mode(0o660))?;
        listener.set_nonblocking(true)?;
        let index = self.listeners.len();
        self.watch_as(listener.as_fd(), Token::Listener(index), false)?;
        self.listeners.push(PathListener {
            listener,
            uid: part.uid,
            identity,
        });
        Ok(())
    }

    pub(crate) fn accept(&mut self, index: usize) {
        loop {
            let Some(part) = self.listeners.get(index) else {
                return;
            };
            match part.listener.accept() {
                Ok((stream, _)) => {
                    let (uid, identity) = (part.uid, part.identity);
                    match peer_cred(&stream) {
                        Ok((peer, pid)) if peer == uid => {
                            if let Err(over) = self.may_connect(identity) {
                                log::warning!("refused a connection ({identity:?}): {over}");
                                continue;
                            }
                            if identity == Identity::Recorder
                                && let Err(why) = self.admit_recorder(pid)
                            {
                                log::warning!("refused a connection ({identity:?}): {why}");
                                continue;
                            }
                            if identity == Identity::Lever {
                                // Lever holds a single manager connection; a reconnect replaces the previous one and closes its thread sockets.
                                let previous: Vec<crate::model::ids::ClientId> = self
                                    .clients
                                    .iter()
                                    .filter(|(_, client)| client.identity == Identity::Lever)
                                    .map(|(id, _)| *id)
                                    .collect();
                                for old in previous {
                                    self.disconnect(old);
                                }
                            }
                            self.add_client(stream, identity, pid);
                            if identity == Identity::Person {
                                let id = self.next_client;
                                self.attribute_person_client(id);
                            }
                        }
                        Ok((peer, _)) => log::warning!("refused a peer with the wrong user ID {peer} ({identity:?})"),
                        Err(error) => {
                            log::warning!(
                                "refused a peer whose user ID the kernel did not report ({identity:?}): {error}"
                            );
                        }
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => return,
                Err(error) => {
                    log::warning!("could not accept a connection ({:?}): {error}", part.identity);
                    self.failed_accepts += 1;
                    self.unwatch(part.listener.as_fd());
                    self.set_timer(Instant::now() + ACCEPT_RETRY, TimerKey::RetryListener(index));
                    return;
                }
            }
        }
    }

    pub(crate) fn retry_listener(&mut self, index: usize) {
        if let Some(part) = self.listeners.get(index)
            && let Err(error) = self.watch_as(part.listener.as_fd(), Token::Listener(index), false)
        {
            log::warning!("could not listen again: {error}");
        }
    }

    pub(crate) fn add_client(&mut self, stream: UnixStream, identity: Identity, pid: Option<u32>) {
        self.next_client += 1;
        let id = self.next_client;
        let mut client = match crate::client::Client::new(id, stream, identity) {
            Ok(client) => client,
            Err(error) => {
                log::warning!("could not add a client: {error}");
                return;
            }
        };
        client.pid = pid;
        if let Err(error) = self.watch_as(client.conn.stream().as_fd(), Token::Client(id), false) {
            log::warning!("could not watch a client: {error}");
            return;
        }
        log::debug!("client {id} connected as {:?}", client.identity);
        self.clients.insert(id, client);
        if matches!(identity, Identity::App | Identity::Thread(_)) {
            self.ask_program_of_new_client(id);
        }
    }

    pub(crate) fn disconnect(&mut self, id: ClientId) {
        self.forget_client_gesture(id);
        self.idle_art_ended(id);
        self.agent_input_client_disconnected(id);
        self.forget_client_agent_ops(id);
        self.forget_client_captures(id);
        self.forget_client_trees(id);
        self.forget_program(id);
        if let Some(client) = self.clients.remove(&id) {
            let identity = client.identity;
            self.unwatch(client.conn.stream().as_fd());
            for object in client.objects.values() {
                self.forget(&object.kind);
            }
            if identity == crate::identity::Identity::Lever {
                self.close_thread_sockets_for_owner(id);
                if self.shares_lever_wayland_disconnected() {
                    // A root allowance ends when Lever restarts.
                    self.root_allowances_lever_gone();
                    self.agent_input_all_disconnected();
                    self.reconcile_capture_state();
                }
            }
            log::debug!("client {id} disconnected");
        }
    }

    /// Lets go of what an object held in the compositor, when its client is
    /// gone.
    pub(crate) fn forget(&mut self, kind: &ObjectKind) {
        match kind {
            ObjectKind::Surface(surface) => self.destroy_surface(*surface, false),
            ObjectKind::Region(region) => {
                self.regions.remove(region);
            }
            ObjectKind::Pool(pool) => self.forget_pool(*pool),
            ObjectKind::Buffer(buffer) => self.forget_buffer(*buffer),
            ObjectKind::Positioner(positioner) => {
                self.positioners.remove(positioner);
            }
            ObjectKind::XdgSurface(surface) => self.forget_xdg(*surface),
            ObjectKind::Layer(surface) => self.forget_layer(*surface),
            ObjectKind::DataSource(source) => self.forget_source(*source),
            ObjectKind::DataOffer(offer) => self.forget_offer(*offer),
            ObjectKind::PrimarySource(source) => self.forget_primary_source(*source),
            ObjectKind::PrimaryOffer(offer) => self.forget_primary_offer(*offer),
            ObjectKind::BufferParams(params) => {
                self.dmabufs.params.remove(params);
            }
            ObjectKind::SyncobjTimeline(timeline) => self.forget_timeline(*timeline),
            ObjectKind::IdleInhibitor(inhibitor) | ObjectKind::WindowsOp(Some(inhibitor)) => {
                self.forget_inhibitor(*inhibitor);
            }
            ObjectKind::Exported(export) => self.forget_export(*export),
            ObjectKind::Imported(import) => self.forget_import(*import),
            ObjectKind::ThreadSocket(Some(sock_id)) => self.close_thread_socket(*sock_id, false),
            ObjectKind::ForeignToplevelList(list_id) => {
                self.captures.forget_toplevel_list(*list_id);
            }
            ObjectKind::ForeignToplevelHandle(handle_id) => self.forget_toplevel_handle(*handle_id),
            ObjectKind::VirtualKeyboard(device) => self.forget_virtual_keyboard(*device),
            ObjectKind::VirtualPointer(device) => self.forget_virtual_pointer(*device),
            ObjectKind::WlrToplevelManager(manager) => self.forget_wlr_toplevel_manager(*manager),
            ObjectKind::WlrToplevelHandle(handle) => self.forget_wlr_toplevel_handle(*handle),
            ObjectKind::CaptureSource(source_id) => {
                self.captures.forget_source(*source_id);
            }
            ObjectKind::CaptureSession(session_id) => self.forget_capture_session_object(*session_id),
            ObjectKind::CaptureFrame(frame_id) => self.forget_capture_frame(*frame_id),
            ObjectKind::CaptureCursorSession(cursor_id) => {
                self.captures.forget_cursor_session(*cursor_id);
            }
            _ => {}
        }
    }

    /// Closes a per-thread socket, unlinks its path, and disconnects every
    /// client connected through it.
    pub(crate) fn close_thread_socket(&mut self, sock_id: u64, notify_owner: bool) {
        if !self.thread_sockets.contains(sock_id) {
            return;
        }
        self.virtual_input_socket_closing(sock_id);
        let Some(sock) = self.thread_sockets.take(sock_id) else {
            return;
        };
        self.unwatch(sock.listener.as_fd());
        drop(sock.listener);
        let _ = fs::remove_file(&sock.path);
        log::info!("thread socket closed id={} thread={}", sock.id, sock.thread_id);
        if notify_owner
            && let Some(owner) = self.client_mut(sock.owner_client)
            && owner.objects.contains_key(&sock.owner_object)
        {
            owner.send(sock.owner_object, crowbar_thread_socket_v1::Event::Closed);
            if let Some(obj) = owner.objects.get_mut(&sock.owner_object) {
                obj.kind = ObjectKind::ThreadSocket(None);
            }
        }
        let attached: Vec<ClientId> = self
            .clients
            .iter()
            .filter(|(_, client)| client.identity == Identity::Thread(sock_id))
            .map(|(id, _)| *id)
            .collect();
        for client_id in attached {
            self.disconnect(client_id);
        }
    }

    /// Closes every per-thread socket created by `owner_client` (called when
    /// Lever's manager connection disconnects or is replaced).
    pub(crate) fn close_thread_sockets_for_owner(&mut self, owner_client: ClientId) {
        for sock_id in self.thread_sockets.owned_by(owner_client) {
            self.close_thread_socket(sock_id, false);
        }
    }
}

/// Whether the process at the other end has closed the connection.
fn hung_up(stream: &UnixStream) -> bool {
    let mut peer = [PollFd::new(stream, PollFlags::RDHUP)];
    poll(&mut peer, Some(&Timespec::default())).is_ok_and(|ready| ready > 0)
}

/// The user ID and process ID of the process at the other end, as the kernel reports them.
pub(crate) fn peer_cred(stream: &UnixStream) -> io::Result<(u32, Option<u32>)> {
    let cred = rustix::net::sockopt::socket_peercred(stream)?;
    let pid = u32::try_from(cred.pid.as_raw_nonzero().get()).ok();
    Ok((cred.uid.as_raw(), pid))
}

/// The user ID of the process at the other end, as the kernel reports it.
pub(crate) fn peer_uid(stream: &UnixStream) -> io::Result<u32> {
    Ok(peer_cred(stream)?.0)
}
