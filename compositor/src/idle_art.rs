// SPDX-License-Identifier: MIT

use std::{
    io::{self, IoSlice},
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

const INVITE: &[u8] = b"1";

pub(crate) fn invite(path: &Path, display: &UnixStream) -> io::Result<UnixStream> {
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
        || sendmsg(&socket, &[IoSlice::new(INVITE)], &mut ancillary, SendFlags::NOSIGNAL)? != INVITE.len()
    {
        return Err(io::Error::other("incomplete idle invitation"));
    }
    Ok(socket.into())
}

impl State {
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
