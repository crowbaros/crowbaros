// SPDX-License-Identifier: MIT

mod locks;
mod previews;
mod recovery;
pub(crate) use locks::LockReporter;
pub(crate) use previews::Preview;
pub(crate) use recovery::{Recovery, SavedLook, reset};
#[cfg(test)]
pub(crate) use recovery::{fallback, showing};

use crate::launcher_client::watch::{PictureReader, Wake, poll_sockets};
use crate::launcher_client::{AppearanceStream, LauncherClient};
use crate::theme::Appearance;
use crate::wallpaper::{self, RenderedWallpaper};
use crowbar_protocol::launcher::AppearanceChanged;
use crowbar_theme::{ActiveTheme, wallpaper::Info};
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
    pub(crate) lock_image: Option<RenderedWallpaper>,
}

type Picture = anyhow::Result<Option<RenderedWallpaper>>;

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
            .filter(|update| self.recovery.accepts_snapshot(&update.saved))
    }

    pub(crate) async fn next(&self) -> Option<Update> {
        while let Ok(update) = self.updates.recv().await {
            if self.recovery.accepts_snapshot(&update.saved) {
                return Some(update);
            }
        }
        None
    }
}

pub(crate) fn watch(
    launcher: LauncherClient,
    set_frames: impl FnMut(&ActiveTheme) -> anyhow::Result<()> + Send + 'static,
    hear: impl FnMut(News) + Send + 'static,
) -> io::Result<Option<Watch>> {
    if !launcher.is_configured() {
        return Ok(None);
    }
    let locks = LockReporter::start()?;
    let recovery = Recovery::new(locks.clone(), set_frames);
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
                locks: lock_writer,
                recovery: guard,
                retry_frame: false,
                retry_picture: false,
                installed: Installed {
                    seen: None,
                    hear: Box::new(hear),
                },
            };
            let mut delay = Duration::from_millis(200);
            while let Err(error) = delivery.follow(&launcher, &worker, &mut delay) {
                delivery.recovery.detach();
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
    fn picture<'a>(
        &'a self,
        launcher: &LauncherClient,
        stop: &'a UnixStream,
        recovery: &Recovery,
        saved: &Appearance,
        revision: &str,
    ) -> anyhow::Result<PictureReader<'a>> {
        anyhow::ensure!(
            matches!(wait(stop, Some(self), Some(Duration::ZERO))?, Wake::Retry),
            "Wallpaper request superseded"
        );
        anyhow::ensure!(recovery.accepts_snapshot(saved), "Preview ended");
        let socket = Arc::new(launcher.wallpaper_pixels(revision)?);
        if let Some(sequence) = saved.trial_sequence {
            anyhow::ensure!(recovery.track_picture(sequence, &socket), "Preview ended");
        }
        Ok(PictureReader {
            socket,
            stop,
            changes: &self.socket,
        })
    }

    fn buffered(&self) -> bool {
        self.reader.lock().unwrap_or_else(PoisonError::into_inner).buffered()
    }

    fn next(&self, stop: &UnixStream) -> anyhow::Result<Option<AppearanceChanged>> {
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

fn wait(stop: &UnixStream, stream: Option<&Subscription>, retry: Option<Duration>) -> io::Result<Wake> {
    if stream.is_some_and(Subscription::buffered) {
        return Ok(Wake::Changed);
    }
    poll_sockets(stop, stream.map(|watch| watch.socket.as_ref()), retry)
}

struct Delivery {
    sender: async_channel::Sender<Update>,
    sent: Option<Update>,
    locks: LockReporter,
    recovery: Recovery,
    retry_frame: bool,
    retry_picture: bool,
    installed: Installed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum News {
    IconPacks,
    Fonts,
    Saved,
}

struct Installed {
    seen: Option<(u64, u64)>,
    hear: Box<dyn FnMut(News) + Send>,
}

impl Installed {
    fn observe(&mut self, event: &AppearanceChanged) {
        let Some((icon_packs, fonts)) = self.seen.replace((event.icon_packs, event.fonts)) else {
            return;
        };
        if icon_packs != event.icon_packs {
            (self.hear)(News::IconPacks);
        }
        if fonts != event.fonts {
            (self.hear)(News::Fonts);
        }
    }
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
            self.installed.observe(&event);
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
            if self.recovery.learn(&saved) {
                (self.installed.hear)(News::Saved);
            }
            if !self.recovery.published(&saved) {
                return Ok(());
            }
            let load = |info: Option<&Info>, other: Option<&Picture>| {
                let other = other.and_then(|picture| picture.as_ref().ok()?.as_ref());
                let sent = self.sent.iter().flat_map(|last| [&last.image, &last.lock_image]);
                wallpaper::load(
                    |revision| stream.picture(launcher, stop, &self.recovery, &saved, revision),
                    info,
                    other.into_iter().chain(sent.flatten()),
                )
            };
            let mut image = load(saved.wallpaper.as_ref(), None);
            let mut lock_image = load(saved.lock_wallpaper.as_ref(), Some(&image));
            loop {
                match wait(stop, Some(stream), Some(Duration::ZERO))? {
                    Wake::Stopped => return Ok(()),
                    Wake::Retry => return self.update(saved, image, lock_image),
                    Wake::Changed => {
                        let Some(next) = stream.next(stop)? else { return Ok(()) };
                        event = next;
                        if event.sequence > *sequence {
                            if event.revision.is_none_or(|n| n == 0 || n >= saved.revision) {
                                continue 'read;
                            }
                            *sequence = event.sequence;
                            self.installed.observe(&event);
                            if saved.trial_sequence.is_some() {
                                self.clear_trial();
                                return Ok(());
                            }
                        }
                        if image.is_err() && self.recovery.accepts_snapshot(&saved) {
                            image = load(saved.wallpaper.as_ref(), None);
                        }
                        if lock_image.is_err() && self.recovery.accepts_snapshot(&saved) {
                            lock_image = load(saved.lock_wallpaper.as_ref(), Some(&image));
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
            .recovery
            .committed(last.saved.revision, &last.saved.preferences, Some(&last.saved.catalog));
        self.retry_picture = false;
        if self.send(restored).is_ok() {
            self.frame();
        }
    }

    fn update(&mut self, saved: Appearance, image: Picture, lock_image: Picture) -> anyhow::Result<()> {
        if !self.recovery.accepts_snapshot(&saved) {
            return Ok(());
        }
        let previous = self
            .sent
            .as_ref()
            .filter(|last| self.recovery.accepts_snapshot(&last.saved));
        let frame = previous.is_none_or(|last| {
            let active = &last.saved.catalog.active;
            let next = &saved.catalog.active;
            active.colors != next.colors
                || active.contrast != next.contrast
                || active.visuals != next.visuals
                || active.cursor != next.cursor
                || active.icons.treatment != next.icons.treatment
        });
        self.retry_picture = image.is_err() || lock_image.is_err();
        let [image, lock_image] =
            [("wallpaper", image), ("lock screen's wallpaper", lock_image)].map(|(name, picture)| {
                picture.unwrap_or_else(|error| {
                    log::warn!("Loading the {name}: {error}");
                    None
                })
            });
        if previous.is_some_and(|last| {
            last.saved == saved
                && last.image.is_some() == image.is_some()
                && last.lock_image.is_some() == lock_image.is_some()
        }) {
            return Ok(());
        }
        self.send(Update {
            saved,
            image,
            lock_image,
        })?;
        if frame || self.retry_frame {
            self.frame();
        }
        Ok(())
    }

    fn send(&mut self, update: Update) -> anyhow::Result<()> {
        if !self.recovery.accepts_snapshot(&update.saved) {
            return Ok(());
        }
        self.recovery.remember(&update);
        self.sender
            .force_send(update.clone())
            .map_err(|_| anyhow::anyhow!("Shell closed"))?;
        self.sent = Some(update);
        Ok(())
    }

    fn retry(&mut self, launcher: &LauncherClient, stop: &UnixStream, stream: &Subscription) -> anyhow::Result<()> {
        if self.retry_frame {
            self.frame();
        }
        if std::mem::take(&mut self.retry_picture)
            && let Some(last) = &self.sent
            && self.recovery.accepts_snapshot(&last.saved)
        {
            let load = |info: Option<&Info>, have: &Option<RenderedWallpaper>| {
                wallpaper::load(
                    |revision| stream.picture(launcher, stop, &self.recovery, &last.saved, revision),
                    info,
                    have,
                )
            };
            let saved = &last.saved;
            let image = load(saved.wallpaper.as_ref(), &last.image).unwrap_or_default();
            let lock_image = load(saved.lock_wallpaper.as_ref(), &last.lock_image).unwrap_or_default();
            let found = image.is_some() != last.image.is_some() || lock_image.is_some() != last.lock_image.is_some();
            match wait(stop, Some(stream), Some(Duration::ZERO))? {
                Wake::Changed => self.retry_picture = true,
                Wake::Stopped => {}
                Wake::Retry => {
                    if found {
                        self.send(Update {
                            saved: last.saved.clone(),
                            image,
                            lock_image,
                        })?;
                    }
                }
            }
        }
        Ok(())
    }

    fn frame(&mut self) {
        self.retry_frame = false;
        if let Some(last) = &self.sent {
            self.retry_frame = self
                .recovery
                .frame(Some(&last.saved), &last.saved.catalog.active)
                .inspect_err(|error| log::warn!("Applying compositor theme: {error}"))
                .is_err();
        }
    }
}

#[cfg(test)]
mod tests;
