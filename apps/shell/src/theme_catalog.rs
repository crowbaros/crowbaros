// SPDX-License-Identifier: MIT

use crate::launcher_client::{AppearanceStream, LauncherClient};
use crate::theme::Appearance;
use crate::wallpaper::{self, RenderedWallpaper};
use crowbar_theme::ThemeColors;
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::Errno;
use std::{io, os::unix::net::UnixStream, time::Duration};

#[derive(Clone)]
pub(crate) struct Update {
    pub(crate) saved: Appearance,
    pub(crate) image: Option<RenderedWallpaper>,
}

pub(crate) struct Watch {
    updates: async_channel::Receiver<Update>,
    _stop: UnixStream,
}

impl Watch {
    pub(crate) fn initial(&self) -> Option<Update> {
        self.updates.try_recv().ok()
    }

    pub(crate) async fn next(&self) -> Option<Update> {
        self.updates.recv().await.ok()
    }
}

pub(crate) fn watch(
    launcher: LauncherClient,
    set_theme: impl FnMut(&ThemeColors) -> anyhow::Result<()> + Send + 'static,
) -> io::Result<Option<Watch>> {
    if !launcher.is_configured() {
        return Ok(None);
    }
    let (stop, worker) = UnixStream::pair()?;
    let (sender, updates) = async_channel::bounded(1);
    std::thread::Builder::new()
        .name("shell-appearance".into())
        .spawn(move || {
            let mut delivery = Delivery {
                sender,
                set_theme,
                sent: None,
                retry_frame: false,
                retry_picture: false,
            };
            let mut delay = Duration::from_millis(200);
            while let Err(error) = delivery.follow(&launcher, &worker, &mut delay) {
                log::warn!("Following the saved appearance: {error}");
                if !matches!(wait(&worker, None, Some(delay)), Ok(Wake::Retry)) {
                    break;
                }
                delay = (delay * 2).min(Duration::from_secs(5));
            }
        })?;
    Ok(Some(Watch { updates, _stop: stop }))
}

enum Wake {
    Changed,
    Retry,
    Stopped,
}

fn wait(stop: &UnixStream, stream: Option<&AppearanceStream>, retry: Option<Duration>) -> io::Result<Wake> {
    if stream.is_some_and(AppearanceStream::buffered) {
        return Ok(Wake::Changed);
    }
    let mut fds = vec![PollFd::new(stop, PollFlags::IN)];
    if let Some(stream) = stream {
        fds.push(PollFd::new(stream.socket(), PollFlags::IN));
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

struct Delivery<F> {
    sender: async_channel::Sender<Update>,
    set_theme: F,
    sent: Option<Update>,
    retry_frame: bool,
    retry_picture: bool,
}

impl<F: FnMut(&ThemeColors) -> anyhow::Result<()>> Delivery<F> {
    fn follow(&mut self, launcher: &LauncherClient, stop: &UnixStream, delay: &mut Duration) -> anyhow::Result<()> {
        let mut stream = launcher.watch_appearance()?;
        let mut sequence = 0;
        let mut wake = Wake::Changed;
        loop {
            match wake {
                Wake::Stopped => return Ok(()),
                Wake::Retry => self.retry(launcher)?,
                Wake::Changed => {
                    let event = stream.next()?;
                    if event.sequence > sequence
                        && let Some(revision) = event.revision
                        && (sequence == 0 || !self.older(revision))
                    {
                        let saved = launcher.appearance()?;
                        if saved.revision >= revision && !self.older(saved.revision) {
                            self.update(launcher, saved)?;
                        }
                    }
                    sequence = sequence.max(event.sequence);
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

    fn update(&mut self, launcher: &LauncherClient, saved: Appearance) -> anyhow::Result<()> {
        let previous = self.sent.as_ref();
        let frame = previous.is_none_or(|last| last.saved.catalog.active.colors != saved.catalog.active.colors);
        let image = wallpaper::load(
            launcher,
            saved.wallpaper.as_ref(),
            previous.and_then(|last| last.image.as_ref()),
        );
        self.retry_picture = image.is_err();
        let image = image.unwrap_or_else(|error| {
            log::warn!("Loading the wallpaper: {error}");
            None
        });
        if let Some(last) = &mut self.sent
            && last.saved.catalog == saved.catalog
            && last.saved.preferences == saved.preferences
            && last.saved.wallpaper == saved.wallpaper
            && last.image.is_some() == image.is_some()
        {
            last.saved.revision = saved.revision;
            return Ok(());
        }
        self.send(Update { saved, image })?;
        if frame || self.retry_frame {
            self.frame();
        }
        Ok(())
    }

    fn send(&mut self, update: Update) -> anyhow::Result<()> {
        self.sender
            .force_send(update.clone())
            .map_err(|_| anyhow::anyhow!("Shell closed"))?;
        self.sent = Some(update);
        Ok(())
    }

    fn retry(&mut self, launcher: &LauncherClient) -> anyhow::Result<()> {
        if self.retry_frame {
            self.frame();
        }
        if std::mem::take(&mut self.retry_picture)
            && let Some(last) = &self.sent
            && let Ok(Some(image)) = wallpaper::load(launcher, last.saved.wallpaper.as_ref(), None)
        {
            self.send(Update {
                saved: last.saved.clone(),
                image: Some(image),
            })?;
        }
        Ok(())
    }

    fn frame(&mut self) {
        if let Some(last) = &self.sent {
            self.retry_frame = (self.set_theme)(&last.saved.catalog.active.colors)
                .inspect_err(|error| log::warn!("Applying compositor theme: {error}"))
                .is_err();
        }
    }
}

#[cfg(test)]
mod tests;
