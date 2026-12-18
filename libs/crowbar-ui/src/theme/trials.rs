// SPDX-License-Identifier: MIT

use crowbar_ipc::{
    line::{read_buffered_bounded_bytes, write_json_line},
    peer::{current_euid, peer_uid},
};
use crowbar_protocol::launcher::{MAX_TRIAL_PALETTE_BYTES, PersonRequest, Reply, TrialPalette};
use crowbar_theme::{
    ActiveTheme, ThemeStore,
    applications::{AppChoice, Application},
    store::SavedAppearance,
};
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
    pub(super) follows_desktop: bool,
}

impl Saved {
    pub(super) fn resolve(store: &ThemeStore, saved: Option<&SavedAppearance>, app: Option<Application>) -> Self {
        let revision = saved.map(SavedAppearance::revision);
        if let (Some(saved), Some(app)) = (saved, app)
            && *saved.personalization().app(app) != AppChoice::FollowDesktop
            && let Some(active) = saved.app_theme(app, &store.list_themes())
        {
            return Self {
                active,
                revision,
                follows_desktop: false,
            };
        }
        Self {
            active: saved.map_or_else(ActiveTheme::fallback, |saved| saved.active(store)),
            revision,
            follows_desktop: true,
        }
    }
}

struct Palette {
    app: Option<Application>,
    follows_desktop: bool,
    revision: u64,
    saved: ActiveTheme,
    trial: Option<ActiveTheme>,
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
        self.follows_desktop = saved.follows_desktop;
        self.saved = saved.active;
    }

    fn publish(&mut self) -> bool {
        let mut next = self
            .trial
            .as_ref()
            .filter(|_| self.follows_desktop)
            .unwrap_or(&self.saved)
            .clone();
        next.follow_saved(&self.saved);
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
    pub(super) fn new(app: Option<Application>, saved: Saved, tx: async_channel::Sender<ActiveTheme>) -> Self {
        Self(Arc::new(Mutex::new(Palette {
            app,
            follows_desktop: saved.follows_desktop,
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

    fn trial(&self, store: &ThemeStore, active: Option<ActiveTheme>) -> bool {
        let mut palette = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if palette.trial == active {
            return !palette.tx.is_closed();
        }
        palette.trial = active;
        if let Ok(saved) = store.display_appearance() {
            let app = palette.app;
            palette.observe(Saved::resolve(store, Some(&saved), app));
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
            if let Some(active) = &change.active
                && (change.sequence == 0 || !valid(active))
            {
                return Err(io::ErrorKind::InvalidData.into());
            }
            if !self.trial(store, change.active) {
                break;
            }
            *delay = Duration::from_millis(200);
            sequence = Some(change.sequence);
        }
        Ok(())
    }
}

fn valid(active: &ActiveTheme) -> bool {
    active.schema_version == crowbar_theme::SCHEMA_VERSION
        && !active.studio
        && active.contrast != crowbar_theme::accessibility::ContrastMode::High
        && active.background_path.is_none()
        && crowbar_theme::validate_slug(&active.theme_id).is_ok()
        && !active.theme_name.trim().is_empty()
        && active.theme_name.len() <= 128
        && active
            .background
            .as_ref()
            .is_none_or(|name| crowbar_theme::validate_filename(name).is_ok())
        && active
            .background_revision
            .as_ref()
            .is_none_or(|revision| crowbar_theme::wallpaper::valid_revision(revision))
        && crowbar_theme::preferences::AppearancePreferences::default()
            .display_colors(active.appearance, &active.colors, Default::default())
            .colors
            == active.colors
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
