//! Per-thread Wayland sockets managed by Lever (`crowbar_agent_v1`).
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

use std::{borrow::Cow, io, os::fd::AsFd, path::PathBuf, time::Instant};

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

pub(crate) const AGENT_MANAGER_VERSION: u32 = crowbar_agent_manager_v1::VERSION;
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
    pub(crate) fn tell_lever_of_asks(&mut self) {
        let Some(id) = self.lever_wayland_client() else {
            return;
        };
        let threads = self.ask_waiting_threads();
        let Some(client) = self.client_mut(id) else {
            return;
        };
        let mut changed = Vec::new();
        for (&id, obj) in &mut client.objects {
            if obj.version >= 2
                && let ObjectKind::AgentManager(told) = &mut obj.kind
                && *told != threads
            {
                told.clone_from(&threads);
                changed.push(id);
            }
        }
        for id in changed {
            client.send(
                id,
                crowbar_agent_manager_v1::Event::ThreadAsks {
                    threads: threads.join("\n"),
                },
            );
        }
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
                    .client(client_id)
                    .and_then(|c| c.objects.get(&object))
                    .map_or(1, |o| o.version);
                if let Some(client) = self.client_mut(client_id) {
                    client.create(
                        id,
                        Cow::Borrowed(crowbar_thread_socket_v1::NAME),
                        Some(&crowbar_thread_socket_v1::INFO),
                        version.min(crowbar_thread_socket_v1::VERSION),
                        ObjectKind::ThreadSocket(None),
                    )?;
                }
                match self.create_thread_socket_inner(client_id, id.0, &thread_id) {
                    Ok((sock_id, path)) => {
                        if let Some(client) = self.client_mut(client_id) {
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
                        if let Some(client) = self.client_mut(client_id) {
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
            crowbar_agent_manager_v1::Request::CloseUnseenWindows { thread_id, windows } => {
                if let Err(reason) = validate_thread_id(&thread_id) {
                    log::warning!("ignored close_unseen_windows for invalid thread_id {thread_id:?}: {reason}");
                } else {
                    self.close_unseen_windows(&thread_id, &windows);
                }
                Ok(())
            }
            crowbar_agent_manager_v1::Request::CloseWindows { thread_id, windows } => {
                if let Err(reason) = validate_thread_id(&thread_id) {
                    log::warning!("ignored close_windows for invalid thread_id {thread_id:?}: {reason}");
                } else {
                    self.close_windows_of_thread(&thread_id, &windows);
                }
                Ok(())
            }
            crowbar_agent_manager_v1::Request::CheckThreadAllowances {
                serial,
                caller,
                target,
                pending_alias,
            } => {
                let allowed = pending_alias
                    .as_deref()
                    .is_none_or(|alias| validate_thread_id(alias).is_ok())
                    && self.thread_allowances_covered(&caller, &target, pending_alias.as_deref());
                if let Some(client) = self.client_mut(client_id) {
                    client.send(
                        object,
                        crowbar_agent_manager_v1::Event::ThreadAllowances {
                            serial,
                            allowed: u32::from(allowed),
                        },
                    );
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
