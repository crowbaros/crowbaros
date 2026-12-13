// SPDX-License-Identifier: MIT

mod locks;
mod recovery;
pub(crate) use locks::LockReporter;
pub(crate) use recovery::{Recovery, fallback};

use crate::launcher_client::{AppearanceStream, LauncherClient};
use crate::theme::Appearance;
use crate::wallpaper::{self, RenderedWallpaper};
use crowbar_theme::ThemeColors;
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::Errno;
use std::{
    io,
    os::unix::net::UnixStream,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

#[derive(Clone)]
pub(crate) struct Update {
    pub(crate) saved: Appearance,
    pub(crate) image: Option<RenderedWallpaper>,
}

pub(crate) struct Watch {
    pub(crate) locks: LockReporter,
    pub(crate) recovery: Recovery,
    updates: async_channel::Receiver<Update>,
    _stop: UnixStream,
}

impl Watch {
    pub(crate) fn initial(&self) -> Option<Update> {
        self.updates
            .try_recv()
            .ok()
            .filter(|update| self.recovery.accepts(update.saved.revision))
    }

    pub(crate) async fn next(&self) -> Option<Update> {
        while let Ok(update) = self.updates.recv().await {
            if self.recovery.accepts(update.saved.revision) {
                return Some(update);
            }
        }
        None
    }
}

pub(crate) fn watch(
    launcher: LauncherClient,
    set_theme: impl FnMut(&ThemeColors) -> anyhow::Result<()> + Send + 'static,
) -> io::Result<Option<Watch>> {
    if !launcher.is_configured() {
        return Ok(None);
    }
    let locks = LockReporter::start()?;
    let recovery = Recovery::new(set_theme);
    let guard = recovery.clone();
    let lock_writer = locks.clone();
    let (stop, worker) = UnixStream::pair()?;
    let (sender, updates) = async_channel::bounded(1);
    std::thread::Builder::new()
        .name("shell-appearance".into())
        .spawn(move || {
            let mut delivery = Delivery {
                sender,
                sent: None,
                committed: None,
                locks: lock_writer,
                recovery: guard,
                retry_frame: false,
                retry_picture: false,
            };
            let mut delay = Duration::from_millis(200);
            while let Err(error) = delivery.follow(&launcher, &worker, &mut delay) {
                delivery.clear_trial();
                log::warn!("Following the saved appearance: {error}");
                if !matches!(wait(&worker, None, Some(delay)), Ok(Wake::Retry)) {
                    break;
                }
                delay = (delay * 2).min(Duration::from_secs(5));
            }
        })?;
    Ok(Some(Watch {
        locks,
        recovery,
        updates,
        _stop: stop,
    }))
}

struct Subscription {
    socket: Arc<UnixStream>,
    reader: Mutex<AppearanceStream>,
}

impl Subscription {
    fn buffered(&self) -> bool {
        self.reader.lock().unwrap_or_else(PoisonError::into_inner).buffered()
    }

    fn next(&self, stop: &UnixStream) -> anyhow::Result<Option<crowbar_protocol::launcher::AppearanceChanged>> {
        let mut stream = self.reader.lock().unwrap_or_else(PoisonError::into_inner);
        if stream.buffered()
            || matches!(
                poll_sockets(stop, Some(&self.socket), Some(Duration::ZERO))?,
                Wake::Changed
            )
        {
            return stream.next().map(Some);
        }
        Ok(None)
    }
}

enum Wake {
    Changed,
    Retry,
    Stopped,
}

fn wait(stop: &UnixStream, stream: Option<&Subscription>, retry: Option<Duration>) -> io::Result<Wake> {
    if stream.is_some_and(Subscription::buffered) {
        return Ok(Wake::Changed);
    }
    poll_sockets(stop, stream.map(|watch| watch.socket.as_ref()), retry)
}

fn poll_sockets(stop: &UnixStream, stream: Option<&UnixStream>, retry: Option<Duration>) -> io::Result<Wake> {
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

struct Delivery {
    sender: async_channel::Sender<Update>,
    sent: Option<Update>,
    committed: Option<Update>,
    locks: LockReporter,
    recovery: Recovery,
    retry_frame: bool,
    retry_picture: bool,
}

impl Delivery {
    fn follow(&mut self, launcher: &LauncherClient, stop: &UnixStream, delay: &mut Duration) -> anyhow::Result<()> {
        let reader = launcher.watch_appearance()?;
        let stream = Arc::new(Subscription {
            socket: self.locks.attach(reader.socket())?,
            reader: Mutex::new(reader),
        });
        self.recovery.attach(&stream);
        let mut sequence = 0;
        let mut wake = wait(stop, Some(&stream), Some(Duration::from_secs(2)))?;
        if matches!(wake, Wake::Retry) {
            anyhow::bail!("No initial appearance notification");
        }
        loop {
            match wake {
                Wake::Stopped => return Ok(()),
                Wake::Retry => self.retry(launcher, stop, &stream)?,
                Wake::Changed => {
                    self.refresh(launcher, stop, &stream, &mut sequence)?;
                    *delay = Duration::from_millis(200);
                }
            }
            let retry = self.retry_frame || self.retry_picture;
            wake = wait(stop, Some(&stream), retry.then_some(Duration::from_secs(1)))?;
        }
    }

    fn older(&self, revision: u64) -> bool {
        revision != 0 && self.sent.as_ref().is_some_and(|last| revision < last.saved.revision)
    }

    fn refresh(
        &mut self,
        launcher: &LauncherClient,
        stop: &UnixStream,
        stream: &Subscription,
        sequence: &mut u64,
    ) -> anyhow::Result<()> {
        let Some(mut event) = stream.next(stop)? else {
            return Ok(());
        };
        'read: loop {
            if event.sequence <= *sequence {
                return Ok(());
            }
            let first = *sequence == 0;
            *sequence = event.sequence;
            let Some(revision) = event.revision else {
                self.clear_trial();
                return Ok(());
            };
            if !first && self.older(revision) {
                self.clear_trial();
                return Ok(());
            }
            let Some(generation) = self.recovery.start_read(revision) else {
                return Ok(());
            };
            let saved = launcher.appearance()?;
            if !self.recovery.start_transfer(generation, saved.revision) {
                return Ok(());
            }
            if saved.revision < revision || self.older(saved.revision) {
                self.clear_trial();
                return Ok(());
            }
            let image = wallpaper::load(
                launcher,
                saved.wallpaper.as_ref(),
                self.sent.as_ref().and_then(|last| last.image.as_ref()),
            );
            loop {
                match wait(stop, Some(stream), Some(Duration::ZERO))? {
                    Wake::Stopped => return Ok(()),
                    Wake::Retry => return self.update(saved, image),
                    Wake::Changed => {
                        let Some(next) = stream.next(stop)? else { return Ok(()) };
                        event = next;
                        if event.sequence <= *sequence {
                            continue;
                        }
                        if event.revision.is_none_or(|n| n == 0 || n >= saved.revision) {
                            continue 'read;
                        }
                        *sequence = event.sequence;
                        if saved.trial_sequence.is_some() {
                            self.clear_trial();
                            return Ok(());
                        }
                    }
                }
            }
        }
    }

    fn clear_trial(&mut self) {
        let Some(last) = self.sent.as_ref().filter(|last| last.saved.trial_sequence.is_some()) else {
            return;
        };
        let restored = self
            .committed
            .take()
            .filter(|cache| cache.saved.revision == last.saved.revision)
            .unwrap_or_else(|| {
                let mut saved = last.saved.clone();
                let studio = saved.preferences.studio;
                let motion = saved.preferences.reduced_motion;
                saved.trial_sequence = None;
                saved.preferences = crate::theme::before_any_is_read();
                saved.preferences.studio = studio;
                saved.preferences.reduced_motion = motion;
                saved.catalog.active =
                    crowbar_theme::ActiveTheme::from_theme(saved.preferences.theme.builtin(), studio, None);
                saved.catalog.active_in_catalog = false;
                saved.catalog.original_family = None;
                saved.catalog.shipped_backgrounds.clear();
                saved.wallpaper = None;
                Update { saved, image: None }
            });
        self.retry_picture = false;
        if self.send(restored).is_ok() {
            self.frame();
        }
    }

    fn update(&mut self, saved: Appearance, image: anyhow::Result<Option<RenderedWallpaper>>) -> anyhow::Result<()> {
        if !self.recovery.accepts(saved.revision) {
            return Ok(());
        }
        let previous = self
            .sent
            .as_ref()
            .filter(|last| self.recovery.accepts(last.saved.revision));
        let frame = previous.is_none_or(|last| last.saved.catalog.active.colors != saved.catalog.active.colors);
        self.retry_picture = image.is_err();
        let image = image.unwrap_or_else(|error| {
            log::warn!("Loading the wallpaper: {error}");
            None
        });
        if let Some(last) = &mut self.sent
            && self.recovery.accepts(last.saved.revision)
            && last.saved.trial_sequence == saved.trial_sequence
            && last.saved.catalog == saved.catalog
            && last.saved.preferences == saved.preferences
            && last.saved.wallpaper == saved.wallpaper
            && last.image.is_some() == image.is_some()
        {
            last.saved.revision = saved.revision;
            if let Some(committed) = self.committed.as_mut().filter(|_| saved.trial_sequence.is_none()) {
                committed.saved.revision = saved.revision;
            }
            return Ok(());
        }
        self.send(Update { saved, image })?;
        if frame || self.retry_frame {
            self.frame();
        }
        Ok(())
    }

    fn send(&mut self, update: Update) -> anyhow::Result<()> {
        if !self.recovery.accepts(update.saved.revision) {
            return Ok(());
        }
        self.sender
            .force_send(update.clone())
            .map_err(|_| anyhow::anyhow!("Shell closed"))?;
        if update.saved.trial_sequence.is_none() {
            self.committed = Some(update.clone());
        }
        self.sent = Some(update);
        Ok(())
    }

    fn retry(&mut self, launcher: &LauncherClient, stop: &UnixStream, stream: &Subscription) -> anyhow::Result<()> {
        if self.retry_frame {
            self.frame();
        }
        if std::mem::take(&mut self.retry_picture)
            && let Some(last) = &self.sent
            && let Ok(Some(image)) = wallpaper::load(launcher, last.saved.wallpaper.as_ref(), None)
            && matches!(wait(stop, Some(stream), Some(Duration::ZERO))?, Wake::Retry)
        {
            self.send(Update {
                saved: last.saved.clone(),
                image: Some(image),
            })?;
        }
        Ok(())
    }

    fn frame(&mut self) {
        self.retry_frame = false;
        if let Some(last) = &self.sent {
            self.retry_frame = self
                .recovery
                .frame(Some(last.saved.revision), &last.saved.catalog.active.colors)
                .inspect_err(|error| log::warn!("Applying compositor theme: {error}"))
                .is_err();
        }
    }
}

#[cfg(test)]
mod tests;
