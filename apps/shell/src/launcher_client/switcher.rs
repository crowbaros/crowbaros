// SPDX-License-Identifier: MIT

use super::LauncherClient;
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use crowbar_actions::appearance::{ConnectedTrial, FavoriteResult, ThemePreviewArgs};
use crowbar_protocol::launcher::{
    MAX_APPEARANCE_REPLY_BYTES, Request, STUDIO_SETTINGS_DESKTOP, ThemeGuide, ThemeHint, ThemePicture, TrialReview,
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
    ) -> impl FnOnce() -> Result<ConnectedTrial> + Send + 'static + use<> {
        let state = self.0.clone();
        move || {
            let socket = client.connect_switcher()?;
            {
                let mut connection = state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                ensure!(!connection.canceled, "Canceled preview");
                connection.socket = Some(socket.try_clone()?);
            }
            ConnectedTrial::browse_on(socket, &choice, review).map_err(|error| anyhow::anyhow!(error.message))
        }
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
        let mut connection = self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        connection.canceled = true;
        if let Some(socket) = connection.socket.take() {
            let _ = socket.shutdown(Shutdown::Both);
        }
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

    pub(crate) fn keep_preview(&self, owner: &ConnectedTrial) -> Result<Option<String>> {
        let kept = owner
            .apply_on(self.connect_switcher()?)
            .map_err(|error| anyhow::anyhow!(error.message))?;
        ensure!(
            kept.appearance.revision > owner.info().base_revision,
            "Unconfirmed theme save"
        );
        Ok(kept.applications.warning())
    }

    pub(crate) fn customize(&self, trial_id: Option<String>) -> Result<()> {
        if let Some(trial_id) = trial_id {
            return self.done(&Request::CustomizeTheme { trial_id });
        }
        self.launch_desktop_sync(STUDIO_SETTINGS_DESKTOP)
    }
}
