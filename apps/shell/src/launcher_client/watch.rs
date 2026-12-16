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

pub(crate) struct PictureReader<'a> {
    pub(crate) socket: std::sync::Arc<UnixStream>,
    pub(crate) stop: &'a UnixStream,
    pub(crate) changes: &'a UnixStream,
}

impl io::Read for PictureReader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let mut fds = [
            PollFd::new(self.stop, PollFlags::IN),
            PollFd::new(self.changes, PollFlags::IN),
            PollFd::new(self.socket.as_ref(), PollFlags::IN),
        ];
        let timeout = Timespec::try_from(Duration::from_secs(10)).map_err(io::Error::other)?;
        loop {
            match poll(&mut fds, Some(&timeout)) {
                Err(Errno::INTR) => continue,
                Err(error) => return Err(error.into()),
                Ok(0) => return Err(io::ErrorKind::TimedOut.into()),
                Ok(_) if !fds[0].revents().is_empty() || !fds[1].revents().is_empty() => {
                    return Err(io::Error::other("Wallpaper request superseded"));
                }
                Ok(_) => return self.socket.as_ref().read(buf),
            }
        }
    }
}
