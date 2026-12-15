// SPDX-License-Identifier: MIT

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::Errno;
use std::{io, os::unix::net::UnixStream, time::Duration};

pub(crate) enum Wake {
    Changed,
    Retry,
    Stopped,
}

pub(crate) fn poll_sockets(
    stop: &UnixStream,
    stream: Option<&UnixStream>,
    retry: Option<Duration>,
) -> io::Result<Wake> {
    let mut fds = vec![PollFd::new(stop, PollFlags::IN)];
    if let Some(stream) = stream {
        fds.push(PollFd::new(stream, PollFlags::IN));
    }
    let timeout = retry.map(Timespec::try_from).transpose().map_err(io::Error::other)?;
    loop {
        match poll(&mut fds, timeout.as_ref()) {
            Err(Errno::INTR) => continue,
            Err(error) => return Err(error.into()),
            Ok(0) => return Ok(Wake::Retry),
            Ok(_) if !fds[0].revents().is_empty() => return Ok(Wake::Stopped),
            Ok(_) => return Ok(Wake::Changed),
        }
    }
}
