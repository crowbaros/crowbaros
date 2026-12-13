// SPDX-License-Identifier: MIT
//! A custom wallpaper is already-decoded, bounded pixels, never a file path to
//! open or an image format to decode in the shell's account.

use anyhow::{Result, bail};
use base64::{Engine, engine::general_purpose::STANDARD};
use crowbar_protocol::launcher::OriginalArtwork;
use crowbar_theme::wallpaper::{self, Info};

use crate::launcher_client::LauncherClient;

pub(crate) mod native;

#[derive(Clone, Debug)]
pub(crate) struct CustomWallpaper {
    pub(crate) info: Info,
    pub(crate) original: Option<OriginalArtwork>,
    pub(crate) rgba: Vec<u8>,
}

#[derive(Clone)]
pub(crate) struct RenderedWallpaper {
    pub(crate) info: Info,
    pub(crate) original: Option<OriginalArtwork>,
    pub(crate) image: std::sync::Arc<gpui::RenderImage>,
    pub(crate) opaque: bool,
}

impl CustomWallpaper {
    /// Converts validated RGBA pixels into a GPUI `RenderImage` (BGRA byte order).
    pub(crate) fn into_render_image(self) -> Option<RenderedWallpaper> {
        let opaque = self.rgba.as_chunks::<4>().0.iter().all(|pixel| pixel[3] == u8::MAX);
        let image = crowbar_ui::render_image_from_rgba(self.info.width, self.info.height, self.rgba)?;
        Some(RenderedWallpaper {
            info: self.info,
            original: self.original,
            image,
            opaque,
        })
    }
}

fn fetch(
    info: &Info,
    get_data: impl FnOnce(&str) -> Result<(String, Option<OriginalArtwork>)>,
) -> Result<CustomWallpaper> {
    if !wallpaper::valid_revision(&info.revision) {
        bail!("Invalid wallpaper revision");
    }
    let (encoded, original) = get_data(&info.revision)?;
    if encoded.len() > wallpaper::MAX_BASE64_BYTES {
        bail!("Wallpaper exceeds the transfer limit");
    }
    let bytes = STANDARD.decode(encoded)?;
    let (actual, pixels) = wallpaper::decode(&bytes).map_err(anyhow::Error::msg)?;
    if &actual != info {
        bail!("Wallpaper changed during transfer");
    }
    let original = original.filter(|art| {
        actual.origin == wallpaper::Origin::Bundled
            && art.theme_id.len() <= 64
            && crowbar_theme::validate_slug(&art.theme_id).is_ok()
            && crowbar_theme::procedural::supports(&art.family, &art.file)
    });
    Ok(CustomWallpaper {
        info: actual,
        original,
        rgba: pixels.to_owned(),
    })
}

pub(crate) fn load(
    launcher: &LauncherClient,
    info: Option<&Info>,
    current: Option<&RenderedWallpaper>,
) -> Result<Option<RenderedWallpaper>> {
    let Some(info) = info else {
        return Ok(None);
    };
    if current.is_some_and(|picture| picture.info == *info) {
        return Ok(current.cloned());
    }
    fetch(info, |revision| launcher.wallpaper_data(revision))?
        .into_render_image()
        .map(Some)
        .ok_or_else(|| anyhow::anyhow!("Invalid wallpaper pixels"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> (Info, Vec<u8>) {
        let bytes = wallpaper::encode(1, 1, [7; 16], &[12, 34, 56, 255]).unwrap();
        (wallpaper::decode(&bytes).unwrap().0, bytes)
    }

    #[test]
    fn only_fetches_pixels_when_revision_changes() {
        let (info, bytes) = fixture();
        let picture = fetch(&info, |_| Ok((STANDARD.encode(bytes), None))).unwrap();
        assert_eq!(picture.rgba, [12, 34, 56, 255]);
        let current = picture.into_render_image().unwrap();
        let loaded = load(&LauncherClient::default(), Some(&info), Some(&current))
            .unwrap()
            .unwrap();
        assert!(std::sync::Arc::ptr_eq(&current.image, &loaded.image));
    }

    #[test]
    fn the_displayed_pixels_keep_their_origin_and_refuse_a_mismatched_header() {
        for case in crowbar_theme::saved_appearance_fixtures::cases() {
            let Some(bytes) = case.pixels else { continue };
            let (info, _) = wallpaper::decode(&bytes).unwrap();
            let load = |header: &Info| fetch(header, |_| Ok((STANDARD.encode(&bytes), None)));
            let loaded = load(&info).unwrap();
            assert_eq!(loaded.into_render_image().unwrap().info, info);
            let mut mismatched = info;
            mismatched.origin = match mismatched.origin {
                wallpaper::Origin::Bundled => wallpaper::Origin::Personal,
                wallpaper::Origin::Personal | wallpaper::Origin::Ambiguous => wallpaper::Origin::Bundled,
            };
            assert!(load(&mismatched).is_err(), "{}", case.name);
        }
    }

    #[test]
    fn an_unusable_original_hint_never_displaces_the_bounded_picture() {
        let art = OriginalArtwork {
            family: "ember".into(),
            theme_id: "ember".into(),
            file: "open-vein.webp".into(),
        };
        for (origin, hint, expected) in [
            (wallpaper::Origin::Bundled, art.clone(), Some(art.clone())),
            (wallpaper::Origin::Personal, art.clone(), None),
            (wallpaper::Origin::Ambiguous, art.clone(), None),
            (
                wallpaper::Origin::Bundled,
                OriginalArtwork {
                    theme_id: "a".repeat(65),
                    ..art.clone()
                },
                None,
            ),
            (
                wallpaper::Origin::Bundled,
                OriginalArtwork {
                    file: "unknown.webp".into(),
                    ..art
                },
                None,
            ),
        ] {
            let bytes = origin.encode(1, 1, [7; 16], &[12, 34, 56, 255]).unwrap();
            let (info, _) = wallpaper::decode(&bytes).unwrap();
            let loaded = fetch(&info, |_| Ok((STANDARD.encode(bytes), Some(hint)))).unwrap();
            assert_eq!(loaded.original, expected);
            assert_eq!(loaded.rgba, [12, 34, 56, 255]);
        }
    }

    #[test]
    fn rejects_stale_or_malformed_transfers() {
        let (info, _) = fixture();
        let changed = wallpaper::encode(1, 1, [8; 16], &[0; 4]).unwrap();
        for encoded in [STANDARD.encode(changed), STANDARD.encode(b"not pixels")] {
            assert!(fetch(&info, |_| Ok((encoded, None))).is_err());
        }
    }

    #[test]
    fn with_no_launcher_service_no_custom_wallpaper_is_read() {
        let launcher = LauncherClient::default();
        let (info, _) = fixture();
        let error = load(&launcher, Some(&info), None).err().map(|error| error.to_string());
        assert_eq!(error.as_deref(), Some("No launcher service"));
    }

    #[test]
    fn deleting_override_restores_builtin_without_a_pixel_request() {
        let (info, bytes) = fixture();
        let picture = fetch(&info, |_| Ok((STANDARD.encode(bytes), None))).unwrap();
        let current = picture.into_render_image().unwrap();
        let launcher = LauncherClient::default();
        assert!(load(&launcher, None, Some(&current)).unwrap().is_none());
        assert!(load(&launcher, None, None).unwrap().is_none());
    }
}
