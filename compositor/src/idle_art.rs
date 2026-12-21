// SPDX-License-Identifier: MIT

use std::{
    io::{self, IoSlice, Read},
    mem::MaybeUninit,
    os::{fd::AsFd, unix::net::UnixStream},
    path::Path,
    time::{Duration, Instant},
};

use rustix::net::{
    AddressFamily, SendAncillaryBuffer, SendAncillaryMessage, SendFlags, SocketAddrUnix, SocketFlags, SocketType,
    connect, sendmsg, socket_with,
};

use crate::{State, event_loop::TimerKey, model::ids::ClientId};

pub(crate) fn invite(path: &Path, display: &UnixStream, manual: bool) -> io::Result<UnixStream> {
    let tag = if manual { b"M" } else { b"1" };
    let socket = socket_with(
        AddressFamily::UNIX,
        SocketType::STREAM,
        SocketFlags::CLOEXEC | SocketFlags::NONBLOCK,
        None,
    )?;
    connect(&socket, &SocketAddrUnix::new(path)?)?;
    let descriptors = [display.as_fd()];
    let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
    let mut ancillary = SendAncillaryBuffer::new(&mut space);
    if !ancillary.push(SendAncillaryMessage::ScmRights(&descriptors))
        || sendmsg(&socket, &[IoSlice::new(tag)], &mut ancillary, SendFlags::NOSIGNAL)? != tag.len()
    {
        return Err(io::Error::other("incomplete idle invitation"));
    }
    Ok(socket.into())
}

impl State {
    pub(crate) fn idle_permission_ready(&mut self, client: ClientId) {
        let Some(visit) = self.idle_visit_mut().as_mut().filter(|visit| visit.client == client) else {
            return;
        };
        let mut message = [0; 2];
        match visit.permission.read(&mut message) {
            Ok(1) if message[0] == b'K' && !visit.keyboard_only => visit.keyboard_only = true,
            Err(error) if matches!(error.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted) => {}
            _ => self.end_idle_art(),
        }
    }

    pub(crate) fn idle_art_ended(&mut self, client: ClientId) {
        if self
            .idle_visit_mut()
            .as_ref()
            .is_some_and(|visit| visit.client == client)
        {
            self.end_idle_art();
        }
    }

    pub(crate) fn end_idle_art(&mut self) {
        if let Some(visit) = self.idle_visit_mut().take() {
            self.unwatch(visit.permission.as_fd());
            drop(visit.permission);
            self.queue_redraw_all();
            self.set_timer(
                Instant::now() + Duration::from_secs(2),
                TimerKey::IdleArtGone(visit.client),
            );
        }
    }
}
