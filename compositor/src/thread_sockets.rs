//! Per-thread Wayland sockets managed by Lever (`crowbar_agent_v1`, ADR 0047).
//!
//! Lever connects to Fulcrum's `--agent-wayland-socket` as [`Identity::Lever`]
//! (checked against `--apps-uid`), binds `crowbar_agent_manager_v1`, and asks
//! Fulcrum to create a dedicated listening Wayland socket for each thread.
//! Every client connecting to that socket is verified against `--apps-uid`,
//! checked against the shell's descriptor reserve, and given
//! [`Identity::Thread(socket_id)`].
//!
//! Destroying a `crowbar_thread_socket_v1`, or disconnecting Lever's manager
//! connection, closes the listening socket, unlinks its socket file, and
//! disconnects any clients connected through it.

use std::{borrow::Cow, fs, io, os::fd::AsFd, path::PathBuf, time::Instant};

use fulcrum_wire::protocol::crowbar_agent_v1::{crowbar_agent_manager_v1, crowbar_thread_socket_v1};

use crate::{
    State,
    client::{ObjectKind, ProtocolError},
    connections::{ACCEPT_RETRY, peer_cred},
    event_loop::{TimerKey, Token},
    identity::Identity,
    limits::MAX_THREAD_SOCKETS,
    log,
    model::ids::ClientId,
};

pub(crate) const AGENT_MANAGER_VERSION: u32 = 1;
const MAX_THREAD_ID_BYTES: usize = 128;

fn validate_thread_id(thread_id: &str) -> Result<(), &'static str> {
    if thread_id.is_empty() || thread_id.len() > MAX_THREAD_ID_BYTES {
        return Err("thread_id must be 1..=128 bytes");
    }
    if thread_id.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return Err("thread_id must not contain control characters");
    }
    Ok(())
}

impl State {
    /// Configures the directory where per-thread Wayland sockets are created
    /// and the user ID allowed to connect to them. Removes any stale `thread-*`
    /// sockets left behind by a previous compositor instance.
    pub(crate) fn configure_thread_sockets_dir(&mut self, dir: PathBuf, uid: u32) -> io::Result<()> {
        self.thread_sockets.configure_dir(dir, uid)
    }

    /// Whether a live Lever Wayland manager connection exists.
    pub(crate) fn has_lever_wayland_client(&self) -> bool {
        self.clients
            .values()
            .any(|client| !client.doomed && client.identity == Identity::Lever)
    }

    /// Returns the thread ID for a thread socket ID.
    pub(crate) fn thread_id_for_socket(&self, sock_id: u64) -> Option<&str> {
        self.thread_sockets.thread_id_for(sock_id)
    }

    /// Handles requests on `crowbar_agent_manager_v1`.
    pub(crate) fn agent_manager_request(
        &mut self,
        client_id: ClientId,
        object: u32,
        request: crowbar_agent_manager_v1::Request,
    ) -> Result<(), ProtocolError> {
        match request {
            crowbar_agent_manager_v1::Request::CreateThreadSocket { id, thread_id } => {
                let version = self
                    .clients
                    .get(&client_id)
                    .and_then(|c| c.objects.get(&object))
                    .map_or(1, |o| o.version);
                if let Some(client) = self.clients.get_mut(&client_id) {
                    client.create(
                        id,
                        Cow::Borrowed(crowbar_thread_socket_v1::NAME),
                        Some(&crowbar_thread_socket_v1::INFO),
                        version,
                        ObjectKind::ThreadSocket(None),
                    )?;
                }
                match self.create_thread_socket_inner(client_id, id.0, &thread_id) {
                    Ok((sock_id, path)) => {
                        if let Some(client) = self.clients.get_mut(&client_id) {
                            if let Some(obj) = client.objects.get_mut(&id.0) {
                                obj.kind = ObjectKind::ThreadSocket(Some(sock_id));
                            }
                            client.send(
                                id.0,
                                crowbar_thread_socket_v1::Event::Ready {
                                    path: path.to_string_lossy().into_owned(),
                                },
                            );
                        }
                    }
                    Err(reason) => {
                        log::warning!("refused thread socket for {thread_id:?}: {reason}");
                        if let Some(client) = self.clients.get_mut(&client_id) {
                            client.send(id.0, crowbar_thread_socket_v1::Event::Failed { reason });
                        }
                    }
                }
                Ok(())
            }
            crowbar_agent_manager_v1::Request::EndTurn { thread_id } => {
                if let Err(reason) = validate_thread_id(&thread_id) {
                    log::warning!("ignored end_turn for invalid thread_id {thread_id:?}: {reason}");
                } else {
                    self.end_turn_for_thread(&thread_id);
                }
                Ok(())
            }
            crowbar_agent_manager_v1::Request::RevokeThreadShares { thread_id } => {
                if let Err(reason) = validate_thread_id(&thread_id) {
                    log::warning!("ignored revoke_thread_shares for invalid thread_id {thread_id:?}: {reason}");
                } else {
                    self.revoke_thread_shares_for_thread(&thread_id);
                }
                Ok(())
            }
            crowbar_agent_manager_v1::Request::Destroy => Ok(()),
        }
    }

    /// Handles requests on `crowbar_thread_socket_v1`.
    pub(crate) fn thread_socket_request(&mut self, sock_id: Option<u64>, request: crowbar_thread_socket_v1::Request) {
        match request {
            crowbar_thread_socket_v1::Request::Destroy => {
                if let Some(id) = sock_id {
                    self.close_thread_socket(id, false);
                }
            }
        }
    }

    fn create_thread_socket_inner(
        &mut self,
        owner_client: ClientId,
        owner_object: u32,
        thread_id: &str,
    ) -> Result<(u64, PathBuf), String> {
        validate_thread_id(thread_id).map_err(str::to_string)?;
        self.may_make_thread_socket().map_err(|over| over.to_string())?;
        self.thread_sockets
            .create(&mut self.event_loop, owner_client, owner_object, thread_id)
    }

    /// Accepts incoming clients on a per-thread Wayland socket.
    pub(crate) fn accept_thread_socket(&mut self, sock_id: u64) {
        let uid = self.thread_sockets.uid();
        loop {
            let accept_result = {
                let Some(listener) = self.thread_sockets.listener(sock_id) else {
                    return;
                };
                listener.accept()
            };
            match accept_result {
                Ok((stream, _)) => match peer_cred(&stream) {
                    Ok((peer, pid)) if peer == uid => {
                        let identity = Identity::Thread(sock_id);
                        if let Err(over) = self.may_connect(identity) {
                            log::warning!("refused a thread socket connection ({identity:?}): {over}");
                            continue;
                        }
                        self.add_client(stream, identity, pid);
                    }
                    Ok((peer, _)) => {
                        log::warning!("refused a peer with the wrong user ID {peer} (Thread({sock_id}))");
                    }
                    Err(error) => {
                        log::warning!(
                            "refused a peer whose user ID the kernel did not report (Thread({sock_id})): {error}"
                        );
                    }
                },
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => return,
                Err(error) => {
                    log::warning!("could not accept a connection on thread socket {sock_id}: {error}");
                    self.failed_accepts += 1;
                    if let Some(listener) = self.thread_sockets.listener(sock_id) {
                        self.event_loop.remove(listener.as_fd());
                    }
                    self.event_loop
                        .set_timer(Instant::now() + ACCEPT_RETRY, TimerKey::RetryThreadListener(sock_id));
                    return;
                }
            }
        }
    }

    pub(crate) fn retry_thread_listener(&mut self, sock_id: u64) {
        if let Some(listener) = self.thread_sockets.listener(sock_id)
            && let Err(error) = self
                .event_loop
                .add(listener.as_fd(), Token::ThreadListener(sock_id), false)
        {
            log::warning!("could not listen again on thread socket {sock_id}: {error}");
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
        self.event_loop.remove(sock.listener.as_fd());
        drop(sock.listener);
        let _ = fs::remove_file(&sock.path);
        log::info!("thread socket closed id={} thread={}", sock.id, sock.thread_id);
        if notify_owner
            && let Some(owner) = self.clients.get_mut(&sock.owner_client)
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

    /// Removes all thread socket files on compositor shutdown.
    pub(crate) fn cleanup_all_thread_sockets(&mut self) {
        self.thread_sockets.unlink_all();
    }

    /// Returns the number of active per-thread Wayland sockets (for limits/tests).
    pub(crate) fn thread_socket_count(&self) -> usize {
        self.thread_sockets.count()
    }

    /// Whether one more per-thread socket may be created without exceeding
    /// [`MAX_THREAD_SOCKETS`] or touching the shell's descriptor reserve.
    pub(crate) fn may_make_thread_socket(&self) -> Result<(), crate::limits::OverBudget> {
        if self.thread_sockets.count() >= MAX_THREAD_SOCKETS {
            return Err(crate::limits::OverBudget::ThreadSockets);
        }
        if self.descriptors_left() <= crate::limits::RESERVE {
            return Err(crate::limits::OverBudget::Reserve);
        }
        Ok(())
    }
}
