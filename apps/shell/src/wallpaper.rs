// SPDX-License-Identifier: MIT
//! A custom wallpaper is already-decoded, bounded pixels, never a file path to
//! open or an image format to decode in the shell's account.

use anyhow::{Result, bail};
use base64::{Engine, engine::general_purpose::STANDARD};
use crowbar_protocol::launcher::OriginalArtwork;
use crowbar_theme::wallpaper::{self, Info};
use std::time::Duration;

use crate::channel::Sender;
use crate::launcher_client::LauncherClient;

pub(crate) mod native;

#[derive(Clone, Debug)]
pub(crate) struct CustomWallpaper {
    pub(crate) info: Info,
    pub(crate) original: Option<OriginalArtwork>,
    pub(crate) rgba: Vec<u8>,
}

pub(crate) struct RenderedWallpaper {
    pub(crate) info: Info,
    pub(crate) original: Option<OriginalArtwork>,
    pub(crate) image: std::sync::Arc<gpui::RenderImage>,
}

impl CustomWallpaper {
    /// Converts validated RGBA pixels into a GPUI `RenderImage` (BGRA byte order).
    pub(crate) fn into_render_image(self) -> Option<RenderedWallpaper> {
        let image = crowbar_ui::render_image_from_rgba(self.info.width, self.info.height, self.rgba)?;
        Some(RenderedWallpaper {
            info: self.info,
            original: self.original,
            image,
        })
    }
}

enum Update {
    Unchanged,
    Changed(Option<CustomWallpaper>),
}

fn fetch(
    current: Option<&str>,
    mut get_info: impl FnMut() -> Result<Option<Info>>,
    mut get_data: impl FnMut(&str) -> Result<(String, Option<OriginalArtwork>)>,
) -> Result<Update> {
    let Some(info) = get_info()? else {
        return Ok(if current.is_none() {
            Update::Unchanged
        } else {
            Update::Changed(None)
        });
    };
    if !wallpaper::valid_revision(&info.revision) {
        bail!("Invalid wallpaper revision");
    }
    if current == Some(info.revision.as_str()) {
        return Ok(Update::Unchanged);
    }
    let (encoded, original) = get_data(&info.revision)?;
    if encoded.len() > wallpaper::MAX_BASE64_BYTES {
        bail!("Wallpaper exceeds the transfer limit");
    }
    let bytes = STANDARD.decode(encoded)?;
    let (actual, pixels) = wallpaper::decode(&bytes).map_err(anyhow::Error::msg)?;
    if actual != info {
        bail!("Wallpaper changed during transfer");
    }
    let original = original.filter(|art| {
        actual.origin == wallpaper::Origin::Bundled
            && art.theme_id.len() <= 64
            && crowbar_theme::validate_slug(&art.theme_id).is_ok()
            && crowbar_theme::procedural::supports(&art.family, &art.file)
    });
    Ok(Update::Changed(Some(CustomWallpaper {
        info: actual,
        original,
        rgba: pixels.to_owned(),
    })))
}

pub(crate) fn watch(sender: Sender<Option<CustomWallpaper>>, launcher: LauncherClient) {
    std::thread::spawn(move || {
        let mut revision = None;
        let mut failed = false;
        loop {
            match fetch(
                revision.as_deref(),
                || launcher.wallpaper_info(),
                |rev| launcher.wallpaper_data(rev),
            ) {
                Ok(Update::Changed(wallpaper)) => {
                    revision = wallpaper.as_ref().map(|w| w.info.revision.clone());
                    if sender.send(wallpaper).is_err() {
                        break;
                    }
                    failed = false;
                }
                Ok(Update::Unchanged) => failed = false,
                Err(error) => {
                    if !failed {
                        log::warn!("Wallpaper could not be loaded: {error}");
                    }
                    failed = true;
                }
            }
            std::thread::sleep(Duration::from_secs(1));
        }
    });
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
        let mut info_calls = 0;
        let mut data_calls = 0;
        let loaded = fetch(
            None,
            || {
                info_calls += 1;
                Ok(Some(info.clone()))
            },
            |_| {
                data_calls += 1;
                Ok((STANDARD.encode(&bytes), None))
            },
        )
        .unwrap();
        assert_eq!((info_calls, data_calls), (1, 1));
        let Update::Changed(Some(loaded)) = loaded else {
            panic!("Expected pixels")
        };
        assert_eq!(loaded.rgba, [12, 34, 56, 255]);
        let mut info_calls = 0;
        let mut data_calls = 0;
        assert!(matches!(
            fetch(
                Some(&info.revision),
                || {
                    info_calls += 1;
                    Ok(Some(info.clone()))
                },
                |_| {
                    data_calls += 1;
                    Ok((String::new(), None))
                },
            )
            .unwrap(),
            Update::Unchanged
        ));
        assert_eq!((info_calls, data_calls), (1, 0));
    }

    #[test]
    fn the_displayed_pixels_keep_their_origin_and_refuse_a_mismatched_header() {
        for case in crowbar_theme::saved_appearance_fixtures::cases() {
            let Some(bytes) = case.pixels else { continue };
            let (info, _) = wallpaper::decode(&bytes).unwrap();
            let load = |header: Info| {
                fetch(
                    None,
                    || Ok(Some(header.clone())),
                    |_| Ok((STANDARD.encode(&bytes), None)),
                )
            };
            let Update::Changed(Some(loaded)) = load(info.clone()).unwrap() else {
                panic!("Missing {}", case.name);
            };
            assert_eq!(loaded.into_render_image().unwrap().info, info);
            let mut mismatched = info;
            mismatched.origin = match mismatched.origin {
                wallpaper::Origin::Bundled => wallpaper::Origin::Personal,
                wallpaper::Origin::Personal | wallpaper::Origin::Ambiguous => wallpaper::Origin::Bundled,
            };
            assert!(load(mismatched).is_err(), "{}", case.name);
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
            let Update::Changed(Some(loaded)) = fetch(
                None,
                || Ok(Some(info.clone())),
                |_| Ok((STANDARD.encode(&bytes), Some(hint.clone()))),
            )
            .unwrap() else {
                panic!("Missing picture")
            };
            assert_eq!(loaded.original, expected);
            assert_eq!(loaded.rgba, [12, 34, 56, 255]);
        }
    }

    #[test]
    fn rejects_stale_or_malformed_transfers() {
        let (info, _) = fixture();
        let changed = wallpaper::encode(1, 1, [8; 16], &[0; 4]).unwrap();
        for encoded in [STANDARD.encode(changed), STANDARD.encode(b"not pixels")] {
            assert!(fetch(None, || Ok(Some(info.clone())), |_| Ok((encoded.clone(), None)),).is_err());
        }
    }

    #[test]
    fn with_no_launcher_service_no_custom_wallpaper_is_read() {
        let launcher = LauncherClient::default();
        let error = fetch(None, || launcher.wallpaper_info(), |_| unreachable!())
            .err()
            .map(|error| error.to_string());
        assert_eq!(error.as_deref(), Some("No launcher service"));
    }

    #[test]
    fn deleting_override_restores_builtin_once() {
        assert!(matches!(
            fetch(Some("old"), || Ok(None), |_| unreachable!()).unwrap(),
            Update::Changed(None)
        ));
        assert!(matches!(
            fetch(None, || Ok(None), |_| unreachable!()).unwrap(),
            Update::Unchanged
        ));
    }
}
