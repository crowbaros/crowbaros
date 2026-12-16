// SPDX-License-Identifier: MIT

use super::{
    LauncherClient,
    watch::{Wake, poll_sockets},
};
use anyhow::{Context, Result};
use crowbar_ipc::line::{read_buffered_bounded_bytes, write_json_line};
use crowbar_protocol::launcher::{MAX_SPELLING_REPLY_BYTES, Reply, Request, SpellingEdit, SpellingSnapshot};
use std::{io::BufReader, os::unix::net::UnixStream, time::Duration};

const RETRY: Duration = Duration::from_millis(200);
const TIMEOUT: Duration = Duration::from_secs(2);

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
    let (stop, worker) = UnixStream::pair()?;
    std::thread::Builder::new()
        .name("shell-spelling".into())
        .spawn(move || {
            let mut delay = RETRY;
            while follow(&launcher, &worker, &updates, &mut delay).is_err() {
                if updates.force_send(None).is_err()
                    || !matches!(poll_sockets(&worker, None, Some(delay)), Ok(Wake::Retry))
                {
                    return;
                }
                delay = (delay * 2).min(Duration::from_secs(5));
            }
        })?;
    Ok(stop)
}

fn follow(launcher: &LauncherClient, stop: &UnixStream, updates: &Updates, delay: &mut Duration) -> Result<()> {
    let mut socket = UnixStream::connect(launcher.socket.as_deref().context("No launcher service")?)?;
    socket.set_write_timeout(Some(TIMEOUT))?;
    socket.set_read_timeout(Some(TIMEOUT))?;
    write_json_line(&mut socket, &Request::WatchSpelling {})?;
    let mut reader = BufReader::new(socket);
    let mut initial = Some(TIMEOUT);
    loop {
        if reader.buffer().is_empty() {
            match poll_sockets(stop, Some(reader.get_ref()), initial)? {
                Wake::Stopped => return Ok(()),
                Wake::Retry => anyhow::bail!("No spelling snapshot"),
                Wake::Changed => {}
            }
        }
        let bytes = read_buffered_bounded_bytes(&mut reader, MAX_SPELLING_REPLY_BYTES, true)?;
        let next = match serde_json::from_slice::<Reply<SpellingSnapshot>>(&bytes)? {
            Reply::Accepted(saved) => {
                *delay = RETRY;
                Some(saved)
            }
            Reply::Refused(_) => None,
        };
        if updates.force_send(next).is_err() {
            return Ok(());
        }
        initial = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crowbar_protocol::launcher::MAX_SHELL_REQUEST_BYTES;
    use std::{io::Read, os::unix::net::UnixListener, sync::mpsc};

    #[test]
    fn a_refused_watch_does_not_reset_the_retry_delay() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("socket");
        let listener = UnixListener::bind(&path).unwrap();
        let client = LauncherClient::with_socket(path);
        let (_stop, worker) = UnixStream::pair().unwrap();
        let (sender, updates) = async_channel::bounded(1);
        let serve = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream.set_read_timeout(Some(TIMEOUT)).unwrap();
            read_buffered_bounded_bytes(&mut BufReader::new(&stream), MAX_SHELL_REQUEST_BYTES, false).unwrap();
            write_json_line(&mut stream, &Reply::<SpellingSnapshot>::refused("Busy")).unwrap();
        });
        let mut delay = Duration::from_secs(4);
        assert!(follow(&client, &worker, &sender, &mut delay).is_err());
        serve.join().unwrap();
        assert!(updates.try_recv().unwrap().is_none());
        assert_eq!(delay, Duration::from_secs(4));
    }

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
