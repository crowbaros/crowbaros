// SPDX-License-Identifier: MIT

use crowbar_ipc::{
    line::{read_buffered_bounded_bytes, write_json_line},
    peer::{current_euid, peer_uid},
};
use crowbar_protocol::launcher::{EditSettings, MAX_TRIAL_PALETTE_BYTES, PersonRequest, Reply, TrialPalette};
use crowbar_theme::{ActiveTheme, ThemeStore, store::SavedAppearance};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::Errno;
use std::{
    io::{self, BufReader},
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

pub(super) struct Saved {
    pub(super) active: ActiveTheme,
    pub(super) revision: Option<u64>,
}

impl Saved {
    pub(super) fn resolve(store: &ThemeStore, saved: Option<&SavedAppearance>) -> Self {
        Self {
            active: saved.map_or_else(ActiveTheme::fallback, |saved| saved.active(store)),
            revision: saved.map(SavedAppearance::revision),
        }
    }
}

struct Palette {
    revision: u64,
    saved: ActiveTheme,
    trial: Option<TrialPalette<ActiveTheme>>,
    displayed: ActiveTheme,
    tx: async_channel::Sender<ActiveTheme>,
}

impl Palette {
    fn observe(&mut self, saved: Saved) {
        let Some(number) = saved.revision else { return };
        if number != 0 && number < self.revision {
            return;
        }
        self.revision = number;
        self.saved = saved.active;
    }

    fn preview(&self) -> Option<&ActiveTheme> {
        let trial = self.trial.as_ref()?;
        let stale = |edit: &EditSettings| edit.base_revision != self.revision;
        if trial.edit.as_ref().is_some_and(stale) {
            return None;
        }
        trial.active.as_ref()
    }

    fn publish(&mut self) -> bool {
        let mut next = self.preview().unwrap_or(&self.saved).clone();
        if self.trial.as_ref().is_some_and(|trial| trial.edit.is_none()) {
            next.follow_saved(&self.saved);
        }
        next.wallpaper.clone_from(&self.displayed.wallpaper);
        if next == self.displayed {
            return !self.tx.is_closed();
        }
        self.displayed = next.clone();
        self.tx.force_send(next).is_ok()
    }
}

#[derive(Clone)]
pub(super) struct Shared(Arc<Mutex<Palette>>);

impl Shared {
    pub(super) fn new(saved: Saved, tx: async_channel::Sender<ActiveTheme>) -> Self {
        Self(Arc::new(Mutex::new(Palette {
            revision: saved.revision.unwrap_or_default(),
            displayed: saved.active.clone(),
            saved: saved.active,
            trial: None,
            tx,
        })))
    }

    pub(super) fn saved(&self, saved: Saved) -> bool {
        let mut palette = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        palette.observe(saved);
        palette.publish()
    }

    fn trial(&self, store: &ThemeStore, change: Option<TrialPalette<ActiveTheme>>) -> bool {
        let mut palette = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if palette.trial == change {
            return !palette.tx.is_closed();
        }
        let continuing = change
            .as_ref()
            .and_then(|event| event.edit.as_ref())
            .is_some_and(|edit| edit.base_revision == palette.revision && palette.trial.is_some());
        palette.trial = change;
        if !continuing && let Ok(saved) = store.display_appearance() {
            palette.observe(Saved::resolve(store, Some(&saved)));
        }
        palette.publish()
    }

    pub(super) fn follow(self, store: ThemeStore, path: PathBuf) -> io::Result<UnixStream> {
        let (stop, worker) = UnixStream::pair()?;
        std::thread::Builder::new()
            .name("crowbar-trial-watch".into())
            .spawn(move || {
                let mut delay = Duration::from_millis(200);
                loop {
                    if self.subscribe(&worker, &store, &path, &mut delay).is_ok()
                        || !self.trial(&store, None)
                        || !matches!(wait(&worker, None, Some(delay)), Ok(true))
                    {
                        break;
                    }
                    delay = (delay * 2).min(Duration::from_secs(5));
                }
            })?;
        Ok(stop)
    }

    fn subscribe(&self, stop: &UnixStream, store: &ThemeStore, path: &Path, delay: &mut Duration) -> io::Result<()> {
        let mut socket = UnixStream::connect(path)?;
        if peer_uid(&socket)? != current_euid() {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        socket.set_read_timeout(Some(Duration::from_secs(2)))?;
        socket.set_write_timeout(Some(Duration::from_secs(2)))?;
        write_json_line(&mut socket, &PersonRequest::WatchThemeTrial {}).map_err(io::Error::other)?;
        let mut reader = BufReader::new(socket);
        let mut sequence = None;
        while !reader.buffer().is_empty() || wait(stop, Some(reader.get_ref()), None)? {
            let line =
                read_buffered_bounded_bytes(&mut reader, MAX_TRIAL_PALETTE_BYTES, false).map_err(io::Error::other)?;
            let Reply::Accepted(change) = serde_json::from_slice::<Reply<TrialPalette<ActiveTheme>>>(&line)? else {
                return Err(io::ErrorKind::ConnectionRefused.into());
            };
            if sequence.is_some_and(|last| change.sequence <= last) {
                continue;
            }
            if !valid(&change) {
                return Err(io::ErrorKind::InvalidData.into());
            }
            sequence = Some(change.sequence);
            let change = change.active.is_some().then_some(change);
            if !self.trial(store, change) {
                break;
            }
            *delay = Duration::from_millis(200);
        }
        Ok(())
    }
}

fn valid(change: &TrialPalette<ActiveTheme>) -> bool {
    match &change.active {
        Some(active) => change.sequence != 0 && active.valid_preview(),
        None => change.edit.is_none(),
    }
}

fn wait(stop: &UnixStream, socket: Option<&UnixStream>, delay: Option<Duration>) -> io::Result<bool> {
    let mut fds = vec![PollFd::new(stop, PollFlags::IN)];
    if let Some(socket) = socket {
        fds.push(PollFd::new(socket, PollFlags::IN));
    }
    let timeout = delay.map(Timespec::try_from).transpose().map_err(io::Error::other)?;
    loop {
        match poll(&mut fds, timeout.as_ref()) {
            Err(Errno::INTR) => continue,
            Err(error) => return Err(error.into()),
            Ok(_) => return Ok(fds[0].revents().is_empty()),
        }
    }
}
