// SPDX-License-Identifier: MIT

use super::{
    LauncherClient,
    feed::{self, Feed},
};
use crowbar_protocol::launcher::{MAX_TIME_FORMAT_REPLY_BYTES, Request, TimeFormat, TimeFormatSnapshot};
use std::os::unix::net::UnixStream;

/// Follow the person's choice, which only Base's launcher service can read.
pub(crate) fn install(launcher: &LauncherClient, cx: &mut gpui::App) {
    if !launcher.is_configured() {
        return;
    }
    let (sender, updates) = async_channel::bounded(1);
    if let Ok(stop) = subscribe(launcher.clone(), sender) {
        crowbar_ui::time_format::install(stop, updates, cx);
    }
}

fn subscribe(launcher: LauncherClient, updates: async_channel::Sender<TimeFormat>) -> std::io::Result<UnixStream> {
    let feed = Feed {
        name: "shell-time-format",
        request: Request::WatchTimeFormat {},
        max_bytes: MAX_TIME_FORMAT_REPLY_BYTES,
    };
    feed::subscribe(launcher, feed, move |next: Option<TimeFormatSnapshot>| {
        next.map_or_else(
            || !updates.is_closed(),
            |saved| updates.force_send(saved.format).is_ok(),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::{super::feed::TIMEOUT, *};
    use crowbar_ipc::line::{read_buffered_bounded_bytes, write_json_line};
    use crowbar_protocol::launcher::{MAX_SHELL_REQUEST_BYTES, Reply};
    use std::{io::BufReader, os::unix::net::UnixListener, sync::mpsc, time::Duration};

    #[test]
    fn a_refusal_or_a_lost_connection_keeps_the_choice_until_the_next_snapshot() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("socket");
        let listener = UnixListener::bind(&path).unwrap();
        let (sender, updates) = async_channel::bounded(1);
        let _stop = subscribe(LauncherClient::with_socket(path), sender).unwrap();
        let (seen, heard) = mpsc::channel();
        std::thread::spawn(move || {
            while let Ok(next) = updates.recv_blocking() {
                seen.send(next).unwrap();
            }
        });
        let next = || heard.recv_timeout(Duration::from_secs(4)).unwrap();
        let connect = || {
            let (socket, _) = listener.accept().unwrap();
            socket.set_read_timeout(Some(TIMEOUT)).unwrap();
            let line =
                read_buffered_bounded_bytes(&mut BufReader::new(&socket), MAX_SHELL_REQUEST_BYTES, false).unwrap();
            assert_eq!(
                serde_json::from_slice::<Request>(&line).unwrap(),
                Request::WatchTimeFormat {}
            );
            socket
        };
        let send = |mut stream: &UnixStream, format| {
            write_json_line(&mut stream, &Reply::Accepted(TimeFormatSnapshot { format })).unwrap();
        };
        let mut stream = connect();
        send(&stream, TimeFormat::TwentyFourHour);
        assert_eq!(next(), TimeFormat::TwentyFourHour);
        write_json_line(&mut stream, &Reply::<TimeFormatSnapshot>::refused("Damaged")).unwrap();
        send(&stream, TimeFormat::TwelveHour);
        assert_eq!(next(), TimeFormat::TwelveHour);
        drop(stream);
        let stream = connect();
        assert!(heard.try_recv().is_err());
        send(&stream, TimeFormat::TwentyFourHour);
        assert_eq!(next(), TimeFormat::TwentyFourHour);
    }
}
