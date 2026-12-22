// SPDX-License-Identifier: MIT

use super::{
    LauncherClient,
    watch::{Wake, poll_sockets},
};
use anyhow::{Context, Result};
use crowbar_ipc::line::{read_buffered_bounded_bytes, write_json_line};
use crowbar_protocol::launcher::{Reply, Request};
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::{io::BufReader, os::unix::net::UnixStream, time::Duration};

pub(super) const RETRY: Duration = Duration::from_millis(200);
pub(super) const TIMEOUT: Duration = Duration::from_secs(2);

pub(super) struct Feed {
    pub(super) name: &'static str,
    pub(super) request: Request,
    pub(super) max_bytes: usize,
    pub(super) refusal_needs_a_reason: bool,
}

pub(super) fn subscribe<T: DeserializeOwned + 'static>(
    launcher: LauncherClient,
    feed: Feed,
    mut publish: impl FnMut(Option<T>) -> bool + Send + 'static,
) -> std::io::Result<UnixStream> {
    let (stop, worker) = UnixStream::pair()?;
    std::thread::Builder::new().name(feed.name.into()).spawn(move || {
        let mut delay = RETRY;
        while follow(&launcher, &feed, &worker, &mut publish, &mut delay).is_err() {
            if !publish(None) || !matches!(poll_sockets(&worker, None, Some(delay)), Ok(Wake::Retry)) {
                return;
            }
            delay = (delay * 2).min(Duration::from_secs(5));
        }
    })?;
    Ok(stop)
}

fn follow<T: DeserializeOwned>(
    launcher: &LauncherClient,
    feed: &Feed,
    stop: &UnixStream,
    publish: &mut impl FnMut(Option<T>) -> bool,
    delay: &mut Duration,
) -> Result<()> {
    let mut socket = UnixStream::connect(launcher.socket.as_deref().context("No launcher service")?)?;
    socket.set_write_timeout(Some(TIMEOUT))?;
    socket.set_read_timeout(Some(TIMEOUT))?;
    write_json_line(&mut socket, &feed.request)?;
    let mut reader = BufReader::new(socket);
    let mut initial = Some(TIMEOUT);
    loop {
        if reader.buffer().is_empty() {
            match poll_sockets(stop, Some(reader.get_ref()), initial)? {
                Wake::Stopped => return Ok(()),
                Wake::Retry => anyhow::bail!("No first snapshot"),
                Wake::Changed => {}
            }
        }
        let bytes = read_buffered_bounded_bytes(&mut reader, feed.max_bytes, true)?;
        let next = match serde_json::from_slice::<Reply<T>>(&bytes)? {
            Reply::Accepted(saved) => {
                *delay = RETRY;
                Some(saved)
            }
            Reply::Refused(Value::Null) if feed.refusal_needs_a_reason => anyhow::bail!("Not a reply"),
            Reply::Refused(_) => None,
        };
        if !publish(next) {
            return Ok(());
        }
        initial = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crowbar_protocol::launcher::{
        MAX_SHELL_REQUEST_BYTES, MAX_SPELLING_REPLY_BYTES, MAX_TIME_FORMAT_REPLY_BYTES, SpellingSnapshot,
        TimeFormatSnapshot,
    };
    use rustix::event::{PollFd, PollFlags, Timespec, poll};
    use serde_json::json;
    use std::os::unix::net::UnixListener;

    #[test]
    fn a_refused_watch_does_not_reset_the_retry_delay() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("socket");
        let listener = UnixListener::bind(&path).unwrap();
        let client = LauncherClient::with_socket(path);
        let (_stop, worker) = UnixStream::pair().unwrap();
        let serve = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream.set_read_timeout(Some(TIMEOUT)).unwrap();
            read_buffered_bounded_bytes(&mut BufReader::new(&stream), MAX_SHELL_REQUEST_BYTES, false).unwrap();
            write_json_line(&mut stream, &Reply::<SpellingSnapshot>::refused("Busy")).unwrap();
        });
        let feed = Feed {
            name: "test",
            request: Request::WatchSpelling {},
            max_bytes: MAX_SPELLING_REPLY_BYTES,
            refusal_needs_a_reason: false,
        };
        let mut heard = Vec::new();
        let mut publish = |next: Option<SpellingSnapshot>| {
            heard.push(next.is_some());
            true
        };
        let mut delay = Duration::from_secs(4);
        assert!(follow(&client, &feed, &worker, &mut publish, &mut delay).is_err());
        serve.join().unwrap();
        assert_eq!(heard, [false]);
        assert_eq!(delay, Duration::from_secs(4));
    }

    #[test]
    fn a_line_that_is_no_reply_reconnects_a_strict_feed_and_leaves_a_lenient_one_open() {
        for (line, strict, reconnects) in [
            (json!({}), true, true),
            (json!([1]), true, true),
            (json!({"ok":false}), true, true),
            (json!({"ok":false,"error":"Damaged"}), true, false),
            (json!({}), false, false),
        ] {
            let home = tempfile::tempdir().unwrap();
            let path = home.path().join("socket");
            let listener = UnixListener::bind(&path).unwrap();
            let feed = Feed {
                name: "test",
                request: Request::WatchTimeFormat {},
                max_bytes: MAX_TIME_FORMAT_REPLY_BYTES,
                refusal_needs_a_reason: strict,
            };
            let (heard, updates) = std::sync::mpsc::channel();
            let publish = move |next: Option<TimeFormatSnapshot>| heard.send(next).is_ok();
            let _stop = subscribe(LauncherClient::with_socket(path), feed, publish).unwrap();
            let (mut silent, _) = listener.accept().unwrap();
            write_json_line(&mut silent, &line).unwrap();
            assert_eq!(updates.recv_timeout(TIMEOUT).unwrap(), None, "{line}");
            let wait = Timespec::try_from(RETRY * 4).unwrap();
            let again = poll(&mut [PollFd::new(&listener, PollFlags::IN)], Some(&wait)).unwrap();
            assert_eq!(again == 1, reconnects, "{line}, strict {strict}");
        }
    }
}
