// SPDX-License-Identifier: MIT
//! A custom wallpaper is already-decoded, bounded pixels, never a file path to
//! open or an image format to decode in the shell's account.

use anyhow::{Result, bail};
use crowbar_protocol::launcher::{MAX_WALLPAPER_HEADER_BYTES, OriginalArtwork, Reply, WallpaperPixels};
use crowbar_theme::wallpaper::{self, Info};
use std::io::{BufReader, Read};

pub(crate) mod faces;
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
        let image = crowbar_ui::render_wallpaper(self.info.width, self.info.height, self.rgba)?;
        Some(RenderedWallpaper {
            info: self.info,
            original: self.original,
            image,
            opaque,
        })
    }
}

fn fetch(info: &Info, source: impl Read) -> Result<CustomWallpaper> {
    let mut reader = BufReader::new(source);
    let line = crowbar_ipc::line::read_buffered_bounded_bytes(&mut reader, MAX_WALLPAPER_HEADER_BYTES, false)?;
    let reply = match serde_json::from_slice::<Reply<WallpaperPixels>>(&line)? {
        Reply::Accepted(header) => header,
        Reply::Refused(error) => bail!("Launcher service: {error}"),
    };
    if !(wallpaper::HEADER_LEN..=wallpaper::MAX_FILE_BYTES).contains(&reply.bytes) {
        bail!("Invalid wallpaper length");
    }
    let mut header = [0; wallpaper::HEADER_LEN];
    reader.read_exact(&mut header)?;
    let actual = wallpaper::read_header(&header, reply.bytes as u64).map_err(anyhow::Error::msg)?;
    if &actual != info {
        bail!("Wallpaper changed during transfer");
    }
    let mut rgba = vec![0; reply.bytes - wallpaper::HEADER_LEN];
    reader.read_exact(&mut rgba)?;
    if reader.read(&mut [0])? != 0 {
        bail!("Trailing wallpaper data");
    }
    let original = reply.original.filter(|art| {
        actual.origin == wallpaper::Origin::Bundled
            && art.theme_id.len() <= 64
            && crowbar_theme::validate_slug(&art.theme_id).is_ok()
            && crowbar_theme::procedural::supports(&art.family, &art.file)
    });
    Ok(CustomWallpaper {
        info: actual,
        original,
        rgba,
    })
}

pub(crate) fn load<'a, R: Read>(
    open: impl FnOnce(&str) -> Result<R>,
    info: Option<&Info>,
    current: impl IntoIterator<Item = &'a RenderedWallpaper>,
) -> Result<Option<RenderedWallpaper>> {
    let Some(info) = info else {
        return Ok(None);
    };
    if let Some(picture) = current.into_iter().find(|picture| picture.info == *info) {
        return Ok(Some(picture.clone()));
    }
    if !wallpaper::valid_revision(&info.revision) {
        bail!("Invalid wallpaper revision");
    }
    fetch(info, open(&info.revision)?)?
        .into_render_image()
        .map(Some)
        .ok_or_else(|| anyhow::anyhow!("Invalid wallpaper pixels"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::launcher_client::LauncherClient;

    fn record(bytes: &[u8], original: Option<OriginalArtwork>) -> Vec<u8> {
        let mut body = Vec::new();
        crowbar_ipc::line::write_json_line(
            &mut body,
            &Reply::Accepted(WallpaperPixels {
                bytes: bytes.len(),
                original,
            }),
        )
        .unwrap();
        body.extend_from_slice(bytes);
        body
    }

    fn fixture() -> (Info, Vec<u8>) {
        let bytes = wallpaper::encode(1, 1, [7; 16], &[12, 34, 56, 255]).unwrap();
        (wallpaper::decode(&bytes).unwrap().0, bytes)
    }

    #[test]
    fn only_fetches_pixels_when_revision_changes() {
        let (info, bytes) = fixture();
        let picture = fetch(&info, record(&bytes, None).as_slice()).unwrap();
        assert_eq!(picture.rgba, [12, 34, 56, 255]);
        let current = picture.into_render_image().unwrap();
        let loaded = load(
            |r| LauncherClient::default().wallpaper_pixels(r),
            Some(&info),
            Some(&current),
        )
        .unwrap()
        .unwrap();
        assert!(std::sync::Arc::ptr_eq(&current.image, &loaded.image));
    }

    #[test]
    fn the_displayed_pixels_keep_their_origin_and_refuse_a_mismatched_header() {
        for case in crowbar_theme::saved_appearance_fixtures::cases() {
            let Some(bytes) = case.pixels else { continue };
            let (info, _) = wallpaper::decode(&bytes).unwrap();
            let load = |header: &Info| fetch(header, record(&bytes, None).as_slice());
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
            let loaded = fetch(&info, record(&bytes, Some(hint)).as_slice()).unwrap();
            assert_eq!(loaded.original, expected);
            assert_eq!(loaded.rgba, [12, 34, 56, 255]);
        }
    }

    #[test]
    fn rejects_stale_or_malformed_transfers() {
        let (info, _) = fixture();
        let changed = wallpaper::encode(1, 1, [8; 16], &[0; 4]).unwrap();
        for encoded in [changed, b"not pixels".to_vec()] {
            assert!(fetch(&info, record(&encoded, None).as_slice()).is_err());
        }
    }

    #[test]
    fn binary_records_require_a_bounded_line_and_exactly_the_declared_pixels() {
        let (info, bytes) = fixture();
        let mut body = record(&bytes, None);
        assert!(fetch(&info, &body[..body.len() - 1]).is_err());
        body.push(0);
        assert!(fetch(&info, body.as_slice()).is_err());
        for length in [0, wallpaper::HEADER_LEN, wallpaper::MAX_FILE_BYTES + 1, usize::MAX] {
            let mut body = Vec::new();
            crowbar_ipc::line::write_json_line(
                &mut body,
                &Reply::Accepted(WallpaperPixels {
                    bytes: length,
                    original: None,
                }),
            )
            .unwrap();
            body.extend_from_slice(&bytes);
            assert!(fetch(&info, body.as_slice()).is_err());
        }
        let mut long = vec![b' '; MAX_WALLPAPER_HEADER_BYTES];
        long.extend(record(&bytes, None));
        assert!(fetch(&info, long.as_slice()).is_err());
    }

    #[test]
    fn with_no_launcher_service_no_custom_wallpaper_is_read() {
        let launcher = LauncherClient::default();
        let (info, _) = fixture();
        let error = load(|r| launcher.wallpaper_pixels(r), Some(&info), None)
            .err()
            .map(|error| error.to_string());
        assert_eq!(error.as_deref(), Some("No launcher service"));
    }

    #[test]
    fn deleting_override_restores_builtin_without_a_pixel_request() {
        let (info, bytes) = fixture();
        let picture = fetch(&info, record(&bytes, None).as_slice()).unwrap();
        let current = picture.into_render_image().unwrap();
        let launcher = LauncherClient::default();
        assert!(
            load(|r| launcher.wallpaper_pixels(r), None, Some(&current))
                .unwrap()
                .is_none()
        );
        assert!(load(|r| launcher.wallpaper_pixels(r), None, None).unwrap().is_none());
    }
}
