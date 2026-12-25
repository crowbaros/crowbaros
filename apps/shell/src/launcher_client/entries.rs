// SPDX-License-Identifier: MIT

use super::{
    LauncherClient,
    feed::{self, Feed},
};
use crowbar_protocol::launcher::{Done, MAX_ENTRIES_CHANGED_BYTES, Request};
use std::os::unix::net::UnixStream;

pub(crate) fn subscribe(
    launcher: LauncherClient,
    mut changed: impl FnMut() + Send + 'static,
) -> std::io::Result<UnixStream> {
    let feed = Feed {
        name: "shell-entries",
        request: Request::WatchLauncherEntries {},
        max_bytes: MAX_ENTRIES_CHANGED_BYTES,
    };
    feed::subscribe(launcher, feed, move |next: Option<Done>| {
        if next.is_some() {
            changed();
        }
        true
    })
}

#[cfg(test)]
mod tests {
    use super::{super::feed::PATIENCE, *};
    use crowbar_ipc::line::{read_buffered_bounded_bytes, write_json_line};
    use crowbar_protocol::launcher::{MAX_SHELL_REQUEST_BYTES, Reply};
    use std::{io::BufReader, os::unix::net::UnixListener, sync::mpsc};

    #[test]
    fn each_line_is_one_change_and_a_lost_connection_is_none_until_the_watch_is_back() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("socket");
        let listener = UnixListener::bind(&path).unwrap();
        let (heard, changes) = mpsc::channel();
        let _stop = subscribe(LauncherClient::with_socket(path), move || heard.send(()).unwrap()).unwrap();
        let connect = || {
            let (socket, _) = listener.accept().unwrap();
            socket.set_read_timeout(Some(PATIENCE)).unwrap();
            let line =
                read_buffered_bounded_bytes(&mut BufReader::new(&socket), MAX_SHELL_REQUEST_BYTES, false).unwrap();
            assert_eq!(
                serde_json::from_slice::<Request>(&line).unwrap(),
                Request::WatchLauncherEntries {}
            );
            socket
        };
        for _ in 0..2 {
            let mut stream = connect();
            for _ in 0..3 {
                write_json_line(&mut stream, &Reply::Accepted(Done {})).unwrap();
                changes.recv_timeout(PATIENCE).unwrap();
            }
            drop(stream);
        }
        let _stream = connect();
        assert!(changes.try_recv().is_err());
    }
}
