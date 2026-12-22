// SPDX-License-Identifier: MIT

use super::{
    LauncherClient,
    feed::{self, Feed},
};
use crowbar_protocol::launcher::{MAX_SPELLING_REPLY_BYTES, Request, SpellingEdit, SpellingSnapshot};
use std::os::unix::net::UnixStream;

type Updates = async_channel::Sender<Option<SpellingSnapshot>>;

pub(crate) fn install(launcher: &LauncherClient, cx: &mut gpui::App) {
    if !launcher.is_configured() {
        return;
    }
    let (sender, updates) = async_channel::bounded(1);
    let Ok(stop) = subscribe(launcher.clone(), sender) else {
        return;
    };
    let writer = launcher.clone();
    crowbar_ui::spelling::install(stop, updates, move |edit| change(&writer, edit), cx);
}

pub(crate) fn change(launcher: &LauncherClient, edit: SpellingEdit) -> Result<(), crowbar_ui::spelling::SaveError> {
    launcher
        .done(&Request::ChangeSpelling { edit })
        .map_err(|_| crowbar_ui::spelling::SaveError::Failed)
}

pub(crate) fn subscribe(launcher: LauncherClient, updates: Updates) -> std::io::Result<UnixStream> {
    let feed = Feed {
        name: "shell-spelling",
        request: Request::WatchSpelling {},
        max_bytes: MAX_SPELLING_REPLY_BYTES,
        refusal_needs_a_reason: false,
    };
    feed::subscribe(launcher, feed, move |next| updates.force_send(next).is_ok())
}

#[cfg(test)]
mod tests {
    use super::{super::feed::TIMEOUT, *};
    use crowbar_ipc::line::{read_buffered_bounded_bytes, write_json_line};
    use crowbar_protocol::launcher::{MAX_SHELL_REQUEST_BYTES, Reply};
    use std::{
        io::{BufReader, Read},
        os::unix::net::UnixListener,
        sync::mpsc,
        time::Duration,
    };

    #[test]
    fn a_lost_connection_clears_the_dictionary_until_a_fresh_snapshot_arrives() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("socket");
        let listener = UnixListener::bind(&path).unwrap();
        let client = LauncherClient::with_socket(path);
        let (sender, updates) = async_channel::bounded(1);
        let stop = subscribe(client, sender).unwrap();
        let (seen, received) = mpsc::channel();
        let relay = std::thread::spawn(move || {
            while let Ok(next) = updates.recv_blocking() {
                seen.send(next).unwrap();
            }
        });
        let next = || received.recv_timeout(Duration::from_secs(4)).unwrap();
        let connect = || {
            use rustix::event::{PollFd, PollFlags, Timespec, poll};
            let timeout = Timespec::try_from(Duration::from_secs(4)).unwrap();
            assert_eq!(
                poll(&mut [PollFd::new(&listener, PollFlags::IN)], Some(&timeout)).unwrap(),
                1
            );
            let (socket, _) = listener.accept().unwrap();
            socket.set_read_timeout(Some(TIMEOUT)).unwrap();
            let line =
                read_buffered_bounded_bytes(&mut BufReader::new(&socket), MAX_SHELL_REQUEST_BYTES, false).unwrap();
            assert_eq!(
                serde_json::from_slice::<Request>(&line).unwrap(),
                Request::WatchSpelling {}
            );
            socket
        };
        let send = |stream: &mut UnixStream, enabled, words| {
            write_json_line(stream, &Reply::Accepted(SpellingSnapshot { enabled, words })).unwrap();
        };
        let mut stream = connect();
        send(&mut stream, true, vec![]);
        assert!(next().unwrap().enabled);
        send(&mut stream, false, vec![]);
        assert!(!next().unwrap().enabled);
        drop(stream);
        assert!(next().is_none());
        let mut stream = connect();
        send(&mut stream, true, vec!["Northwind".into()]);
        assert_eq!(next().unwrap().words, ["Northwind"]);
        drop(stop);
        assert_eq!(stream.read(&mut [0]).unwrap(), 0);
        relay.join().unwrap();
    }
}
