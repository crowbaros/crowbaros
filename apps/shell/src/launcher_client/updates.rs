// SPDX-License-Identifier: MIT

use super::{
    LauncherClient,
    feed::{self, Feed},
};
use crate::channel::Sender;
use crowbar_protocol::launcher::{MAX_UPDATES_REPLY_BYTES, Request, UpdatesSnapshot};
use gpui::{App, Global};
use std::os::unix::net::UnixStream;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Ready(pub(crate) u32);

struct Watch {
    _stop: UnixStream,
}

impl Global for Watch {}

pub(crate) fn follow(launcher: LauncherClient, tx: Sender<Ready>, cx: &mut App) {
    if !launcher.is_configured() {
        return;
    }
    match subscribe(launcher, tx) {
        Ok(stop) => cx.set_global(Watch { _stop: stop }),
        Err(error) => log::warn!("SHELL updates-watch error={error}"),
    }
}

fn subscribe(launcher: LauncherClient, tx: Sender<Ready>) -> std::io::Result<UnixStream> {
    let feed = Feed {
        name: "shell-updates",
        request: Request::WatchUpdates {},
        max_bytes: MAX_UPDATES_REPLY_BYTES,
    };
    feed::subscribe(launcher, feed, move |next: Option<UpdatesSnapshot>| {
        next.is_none_or(|updates| tx.send(Ready(updates.ready)).is_ok())
    })
}

#[cfg(test)]
mod tests {
    use super::{super::feed::PATIENCE, *};
    use crowbar_ipc::line::{read_buffered_bounded_bytes, write_json_line};
    use crowbar_protocol::launcher::{MAX_SHELL_REQUEST_BYTES, Reply};
    use std::{io::BufReader, os::unix::net::UnixListener, sync::mpsc};

    #[test]
    fn a_lost_connection_keeps_the_count_until_the_next_one_is_told() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("socket");
        let listener = UnixListener::bind(&path).unwrap();
        let (tx, updates) = crate::channel::channel();
        let _stop = subscribe(LauncherClient::with_socket(path), tx).unwrap();
        let (seen, heard) = mpsc::channel();
        std::thread::spawn(move || {
            while let Ok(Ready(ready)) = updates.recv_blocking() {
                seen.send(ready).unwrap();
            }
        });
        let connect = || {
            let (socket, _) = listener.accept().unwrap();
            socket.set_read_timeout(Some(PATIENCE)).unwrap();
            let line =
                read_buffered_bounded_bytes(&mut BufReader::new(&socket), MAX_SHELL_REQUEST_BYTES, false).unwrap();
            assert_eq!(
                serde_json::from_slice::<Request>(&line).unwrap(),
                Request::WatchUpdates {}
            );
            socket
        };
        let mut stream = connect();
        for ready in [0, 28, 1] {
            write_json_line(&mut stream, &Reply::Accepted(UpdatesSnapshot { ready })).unwrap();
            assert_eq!(heard.recv_timeout(PATIENCE).unwrap(), ready);
        }
        drop(stream);
        let mut stream = connect();
        assert!(heard.try_recv().is_err());
        write_json_line(&mut stream, &Reply::Accepted(UpdatesSnapshot { ready: 0 })).unwrap();
        assert_eq!(heard.recv_timeout(PATIENCE).unwrap(), 0);
    }
}
