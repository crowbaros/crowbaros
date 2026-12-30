use std::{
    collections::HashMap,
    io::{self, Write},
    os::{
        fd::AsFd,
        unix::net::{UnixListener, UnixStream},
    },
};

use crate::{
    event_loop::{EventLoop, TimerId, Token},
    frames::{self, Unread},
    geometry::Rect,
    log,
    model::{ids::SurfaceId, programs::Programs},
};

/// The most reply bytes that may wait for a connection that does not read.
pub const MAX_PENDING: usize = 4 * 1024 * 1024;

pub(crate) struct ControlListener {
    pub(crate) listener: UnixListener,
    pub(crate) uid: u32,
}

/// Which of Fulcrum's own framed channels a connection belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ChannelKind {
    Shell,
    Authority,
}

impl ChannelKind {
    pub(crate) fn label(self) -> &'static str {
        match self {
            ChannelKind::Shell => "shell control",
            ChannelKind::Authority => "unlock authority",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum PreviewStatus {
    Visible,
    Paused,
    Ended,
    Unavailable,
}

pub(crate) struct WorkspacePreview {
    pub(crate) status: PreviewStatus,
    pub(crate) area: Option<Rect>,
    pub(crate) number: u64,
    pub(crate) session: u64,
    pub(crate) drawer: SurfaceId,
    pub(crate) thread: String,
    pub(crate) workspace: u32,
    pub(crate) window: SurfaceId,
}

pub(crate) struct ControlConnection {
    pub(crate) previews: Vec<WorkspacePreview>,
    /// Which channel this peer connected on.
    pub(crate) kind: ChannelKind,
    /// It stated the version. Until it has, it is sent nothing.
    pub(crate) versioned: bool,
    pub(crate) stream: UnixStream,
    pub(crate) input: Unread,
    pub(crate) output: Vec<u8>,
    /// The socket is watched for room to write.
    pub(crate) writing: bool,
    /// The snapshot it was last sent as an event.
    pub(crate) told: Option<String>,
    /// The active allowances, turn uses, active uses, active capture streams JSON,
    /// and global stop flag last sent as a `shares_changed` event.
    pub(crate) told_shares: (String, String, String, String, bool),
    /// The threads whose asks wait, last sent as an `asks` event.
    pub(crate) told_asks: Option<Vec<String>>,
    /// YOLO mode and the threads' root allowances, last sent as a `root`
    /// event.
    pub(crate) told_root: crate::model::ask::RootState,
    /// The window it follows, and the `window_bounds` event it was last sent of
    /// it.
    pub(crate) follows: Option<(SurfaceId, Option<String>)>,
    /// What it is sent while its `lock` waits for the displays to show the
    /// session locked, from that `lock`'s reply on, and the timer that ends
    /// the wait (see `lock.rs`).
    pub(crate) held: Option<(Vec<u8>, TimerId)>,
}

impl ControlConnection {
    pub(crate) fn close_preview(&mut self, number: u64) {
        self.previews.retain(|preview| preview.number != number);
    }

    /// Whether it is sent events: the shell's, once it has stated the
    /// version.
    pub(crate) fn hears_events(&self) -> bool {
        self.versioned && self.kind == ChannelKind::Shell
    }
}

#[derive(Default)]
pub(crate) struct Controls {
    listener: Option<ControlListener>,
    /// The unlock authority's listener, where one is named.
    authority: Option<ControlListener>,
    connections: HashMap<u64, ControlConnection>,
    next: u64,
    programs: Programs,
}

impl Controls {
    /// Takes the listener of one channel.
    pub(crate) fn listen(&mut self, kind: ChannelKind, listener: ControlListener) {
        match kind {
            ChannelKind::Shell => self.listener = Some(listener),
            ChannelKind::Authority => self.authority = Some(listener),
        }
    }

    pub(crate) fn listener(&self, kind: ChannelKind) -> Option<&ControlListener> {
        match kind {
            ChannelKind::Shell => self.listener.as_ref(),
            ChannelKind::Authority => self.authority.as_ref(),
        }
    }

    /// Whether an unlock authority's socket is listened on.
    pub(crate) fn has_authority(&self) -> bool {
        self.authority.is_some()
    }

    pub(crate) fn programs(&self) -> &Programs {
        &self.programs
    }

    pub(crate) fn programs_mut(&mut self) -> &mut Programs {
        &mut self.programs
    }

    /// How many connections one channel holds.
    pub(crate) fn held_by(&self, kind: ChannelKind) -> usize {
        self.connections
            .values()
            .filter(|connection| connection.kind == kind)
            .count()
    }

    /// The number of the next connection.
    pub(crate) fn next_id(&mut self) -> u64 {
        self.next += 1;
        self.next
    }

    pub(crate) fn insert(&mut self, id: u64, connection: ControlConnection) {
        self.connections.insert(id, connection);
    }

    pub(crate) fn connection(&self, id: u64) -> Option<&ControlConnection> {
        self.connections.get(&id)
    }

    pub(crate) fn connection_mut(&mut self, id: u64) -> Option<&mut ControlConnection> {
        self.connections.get_mut(&id)
    }

    pub(crate) fn previews(&self) -> impl Iterator<Item = (u64, &WorkspacePreview)> {
        self.connections
            .iter()
            .flat_map(|(&id, connection)| connection.previews.iter().map(move |preview| (id, preview)))
    }

    /// Whether any connection is sent events.
    pub(crate) fn anyone_hears_events(&self) -> bool {
        self.connections.values().any(ControlConnection::hears_events)
    }

    /// The connections `wanted` picks.
    pub(crate) fn ids_where(&self, wanted: impl Fn(&ControlConnection) -> bool) -> Vec<u64> {
        self.connections
            .iter()
            .filter(|(_, connection)| wanted(connection))
            .map(|(id, _)| *id)
            .collect()
    }

    /// Queues a message for a connection, as one frame: behind its held
    /// `lock` reply, if one waits, so that what it hears keeps its order.
    pub(crate) fn queue(&mut self, id: u64, message: &str) {
        if let Some(connection) = self.connections.get_mut(&id) {
            let frame = frames::frame(message);
            match &mut connection.held {
                Some((held, _)) => held.extend_from_slice(&frame),
                None => connection.output.extend_from_slice(&frame),
            }
        }
    }

    pub(crate) fn send_secret(&mut self, id: u64, message: &[u8]) -> bool {
        let Some(connection) = self.connections.get_mut(&id) else {
            return true;
        };
        connection.output.is_empty()
            && connection.held.is_none()
            && connection.stream.write_all(&frames::length(message)).is_ok()
            && connection.stream.write_all(message).is_ok()
    }

    /// Writes what waits for a connection. False if it must be closed.
    pub(crate) fn flush(&mut self, event_loop: &mut EventLoop, id: u64) -> bool {
        let Some(connection) = self.connections.get_mut(&id) else {
            return true;
        };
        while !connection.output.is_empty() {
            match connection.stream.write(&connection.output) {
                Ok(0) => return false,
                Ok(written) => {
                    connection.output.drain(..written);
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => return false,
            }
        }
        let held = connection.held.as_ref().map_or(0, |(held, _)| held.len());
        if connection.output.len() + held > MAX_PENDING {
            log::warning!("closed a control connection that reads no replies");
            return false;
        }
        let waiting = !connection.output.is_empty();
        if waiting != connection.writing {
            connection.writing = waiting;
            let _ = event_loop.set_writable(connection.stream.as_fd(), Token::Control(id), waiting);
        }
        true
    }

    /// Queues what a connection was held while its `lock` waited, and ends
    /// the wait. False if it was held nothing.
    pub(crate) fn release(&mut self, event_loop: &mut EventLoop, id: u64) -> bool {
        let Some(connection) = self.connections.get_mut(&id) else {
            return false;
        };
        let Some((held, timer)) = connection.held.take() else {
            return false;
        };
        connection.output.extend_from_slice(&held);
        event_loop.cancel_timer(timer);
        true
    }

    /// Lets go of a connection.
    pub(crate) fn close(&mut self, event_loop: &mut EventLoop, id: u64) {
        if let Some(connection) = self.connections.remove(&id) {
            event_loop.remove(connection.stream.as_fd());
            if let Some((_, timer)) = connection.held {
                event_loop.cancel_timer(timer);
            }
            log::info!("{} disconnected id={id}", connection.kind.label());
        }
    }
}
