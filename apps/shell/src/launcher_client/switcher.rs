// SPDX-License-Identifier: MIT

use super::{LauncherClient, activation_token};
use crate::compositor::CompositorClient;
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use crowbar_actions::appearance::{ConnectedTrial, FavoriteResult, ThemePreviewArgs};
use crowbar_protocol::launcher::{
    MAX_APPEARANCE_REPLY_BYTES, Request, STUDIO_SETTINGS_DESKTOP, ThemeApplied, ThemeGuide, ThemeHint, ThemePicture,
    TrialReview,
};
use gpui::RenderImage;
use std::{
    net::Shutdown,
    os::unix::net::UnixStream,
    sync::{Arc, Mutex},
};

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct PictureKey {
    pub id: String,
    pub design: [u8; 32],
    pub background: String,
}

pub(crate) struct Thumbnail {
    pub image: Arc<RenderImage>,
    pub digest: [u8; 32],
}

#[derive(Default)]
struct Connection {
    canceled: bool,
    socket: Option<UnixStream>,
}

#[derive(Default)]
pub(crate) struct PendingPreview(Arc<Mutex<Connection>>);

impl PendingPreview {
    pub(crate) fn start(
        &self,
        client: LauncherClient,
        choice: ThemePreviewArgs,
        review: TrialReview,
    ) -> impl FnOnce(&dyn Fn() -> bool) -> Result<ConnectedTrial> + Send + 'static + use<> {
        let state = Arc::downgrade(&self.0);
        move |current| {
            ensure!(current(), "Preview ended");
            let state = state.upgrade().context("Canceled preview")?;
            let socket = client.connect_switcher()?;
            {
                let mut connection = state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                ensure!(!connection.canceled && current(), "Canceled preview");
                connection.socket = Some(socket.try_clone()?);
            }
            ConnectedTrial::browse_on(socket, &choice, review).map_err(Into::into)
        }
    }

    pub(crate) fn cancel(&self) -> bool {
        let mut connection = self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        connection.canceled = true;
        if let Some(socket) = connection.socket.take() {
            let _ = socket.shutdown(Shutdown::Both);
            return true;
        }
        false
    }

    pub(crate) fn finish(self) {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .socket
            .take();
    }
}

impl Drop for PendingPreview {
    fn drop(&mut self) {
        self.cancel();
    }
}

impl LauncherClient {
    fn connect_switcher(&self) -> Result<UnixStream> {
        Ok(UnixStream::connect(
            self.socket.as_deref().context("No launcher service")?,
        )?)
    }

    pub(crate) fn browse_themes(&self) -> Result<ThemeGuide> {
        let guide: ThemeGuide = self.request_bounded(&Request::BrowseThemes {}, MAX_APPEARANCE_REPLY_BYTES)?;
        let mut seen = std::collections::HashSet::new();
        ensure!(
            guide.choices.len() <= 128
                && guide.choices.iter().all(|entry| {
                    crowbar_theme::validate_slug(&entry.id).is_ok()
                        && seen.insert(&entry.id)
                        && entry
                            .background
                            .as_deref()
                            .is_none_or(|name| crowbar_theme::validate_filename(name).is_ok())
                        && entry.recent_rank.is_none_or(|rank| (1..=30).contains(&rank))
                }),
            "Invalid theme list"
        );
        Ok(guide)
    }

    pub(crate) fn theme_thumbnail(&self, key: &PictureKey) -> Result<Thumbnail> {
        let picture: ThemePicture = self.request_bounded(
            &Request::ThemeThumbnail {
                id: key.id.clone(),
                design: key.design,
                background: key.background.clone(),
            },
            MAX_APPEARANCE_REPLY_BYTES,
        )?;
        ensure!(
            picture.design == key.design
                && picture.background == key.background
                && picture.width <= 384
                && picture.height <= 216,
            "Unrecognized theme picture"
        );
        let image = crowbar_ui::render_image_from_rgba(picture.width, picture.height, STANDARD.decode(picture.rgba)?)
            .context("Invalid theme picture")?;
        Ok(Thumbnail {
            image,
            digest: picture.digest,
        })
    }

    pub(crate) fn favorite_theme(&self, choice: &ThemeHint, favorite: bool) -> Result<()> {
        let reply: FavoriteResult = self.request(&Request::FavoriteTheme {
            id: choice.id.clone(),
            design: choice.design,
            favorite,
        })?;
        ensure!(
            reply.id == choice.id && reply.personal_theme == choice.personal_theme && reply.favorite == favorite,
            "Unrecognized favorite"
        );
        Ok(())
    }

    pub(crate) fn keep_preview(&self, owner: &ConnectedTrial) -> Result<ThemeApplied> {
        let kept = owner
            .apply_on(self.connect_switcher()?)
            .map_err(|error| anyhow::anyhow!(error.message))?;
        ensure!(
            kept.appearance.revision > owner.info().base_revision,
            "Unconfirmed theme save"
        );
        Ok(ThemeApplied {
            revision: kept.appearance.revision,
            theme_id: kept.appearance.theme_id,
            notice: kept.applications.warning(),
        })
    }

    pub(crate) fn customize(&self, trial_id: Option<String>, compositor: &CompositorClient) -> Result<()> {
        if let Some(trial_id) = trial_id {
            return self.done(&Request::CustomizeTheme {
                trial_id,
                activation_token: activation_token(compositor),
            });
        }
        self.launch_desktop_sync(STUDIO_SETTINGS_DESKTOP, compositor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{io::Read, os::unix::net::UnixListener, time::Duration};

    #[test]
    fn a_watch_change_while_opening_the_switcher_socket_sends_no_request_to_the_new_launcher() {
        use std::sync::mpsc;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("launcher");
        let pending = PendingPreview::default();
        let start = pending.start(
            LauncherClient::with_socket(path.clone()),
            ThemePreviewArgs {
                draft: None,
                id: "nord".into(),
                background: None,
            },
            TrialReview {
                base_revision: 3,
                design: [1; 32],
                digest: None,
                wallpaper_only: false,
            },
        );
        let (ready, paused) = mpsc::channel();
        let (restart, resume) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            let same_watch = std::cell::Cell::new(true);
            start(&|| {
                let active = same_watch.replace(false);
                if active {
                    ready.send(()).unwrap();
                    resume.recv_timeout(Duration::from_secs(3)).unwrap();
                }
                active
            })
        });
        paused.recv_timeout(Duration::from_secs(3)).unwrap();
        let service = UnixListener::bind(&path).unwrap();
        restart.send(()).unwrap();
        let (mut socket, _) = service.accept().unwrap();
        socket.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        assert_eq!(socket.read(&mut [0]).unwrap(), 0);
        assert!(worker.join().unwrap().is_err());
    }

    #[test]
    fn dismissal_before_or_during_staging_retires_the_connection_without_a_reply() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("launcher");
        let service = UnixListener::bind(&path).unwrap();
        let start = |pending: &PendingPreview| {
            pending.start(
                LauncherClient::with_socket(path.clone()),
                ThemePreviewArgs {
                    draft: None,
                    id: "nord".into(),
                    background: None,
                },
                TrialReview {
                    base_revision: 0,
                    design: [1; 32],
                    digest: None,
                    wallpaper_only: false,
                },
            )
        };
        let pending = PendingPreview::default();
        let work = start(&pending);
        drop(pending);
        assert!(work(&|| true).is_err());
        service.set_nonblocking(true).unwrap();
        assert_eq!(service.accept().unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
        service.set_nonblocking(false).unwrap();

        let pending = PendingPreview::default();
        let work = start(&pending);
        let work = std::thread::spawn(move || work(&|| true));
        let (mut socket, _) = service.accept().unwrap();
        socket.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let line =
            crowbar_ipc::line::read_request_line(&mut socket, crowbar_protocol::launcher::MAX_SHELL_REQUEST_BYTES)
                .unwrap();
        let request: serde_json::Value = serde_json::from_slice(&line).unwrap();
        assert_eq!(request["command"]["action"], "browse");
        drop(pending);
        assert_eq!(socket.read(&mut [0]).unwrap(), 0);
        assert!(work.join().unwrap().is_err());
    }
}
