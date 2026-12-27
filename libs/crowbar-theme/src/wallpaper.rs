// SPDX-License-Identifier: MIT
//! A bounded wallpaper image shared by Viewer, the launcher service, and the shell.
//!
//! Each committed image has an immutable file. Its header contains a fresh
//! revision for each replacement. The shell receives the header with the
//! appearance and requests pixels only on a revision change. Pixels are straight
//! (not premultiplied) RGBA8, in row-major order. No image decoder runs in the shell.
//!
//! A large picture is saved smaller than it is. The upper half of the width and of the height in
//! the header then holds the picture's own size, and is zero for a picture saved as it is.

mod setup;

use serde::{Deserialize, Serialize};
pub use setup::{Adjustments, Dim, Fit, Ground, Placement, Plain, PlainWallpaper, Setup, SetupEdits, Source, Veil};

pub const HEADER_LEN: usize = 32;
pub const MAX_EDGE: u32 = 4096;
pub const MAX_PIXELS: u64 = 4_194_304;
pub const MAX_FILE_BYTES: usize = HEADER_LEN + MAX_PIXELS as usize * 4;
const EDGE_BITS: u32 = 16;
const EDGE_MASK: u32 = (1 << EDGE_BITS) - 1;
const LEGACY: &[u8; 8] = b"CBWPRG01";
const BUNDLED: &[u8; 8] = b"CBWPBG02";
const PERSONAL: &[u8; 8] = b"CBWPPH02";

/// Who supplied the pixels. An unmarked image stays private until the person chooses.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Origin {
    Bundled,
    Personal,
    #[default]
    Ambiguous,
}

/// Saved wallpaper source and the revision a wallpaper control was shown for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Status {
    pub revision: u64,
    pub origin: Option<Origin>,
    pub plain: Option<Plain>,
    pub keep: bool,
    /// Who supplied the pixels of the lock screen's own wallpaper. None while it follows the
    /// desktop, or shows built-in artwork or a plain color.
    pub lock_origin: Option<Origin>,
}

impl Status {
    /// Whether the wallpaper stays when the theme changes.
    pub fn pinned(self) -> bool {
        self.keep
    }

    /// Whether the lock screen has a picture of its own that does not come from a theme.
    pub fn lock_is_personal(self) -> bool {
        self.lock_origin.is_some_and(|origin| origin != Origin::Bundled)
    }
}

impl Origin {
    fn is_ambiguous(&self) -> bool {
        *self == Self::Ambiguous
    }

    /// Encode the origin and a fresh random revision in the same header as the image.
    pub fn encode(self, width: u32, height: u32, revision: [u8; 16], rgba: &[u8]) -> Result<Vec<u8>, String> {
        self.encode_of((width, height), width, height, revision, rgba)
    }

    /// Encode pixels that were made from a picture of the size `own`, which may be larger.
    pub fn encode_of(
        self,
        own: (u32, u32),
        width: u32,
        height: u32,
        revision: [u8; 16],
        rgba: &[u8],
    ) -> Result<Vec<u8>, String> {
        let bytes = pixel_bytes(width, height)?;
        let own = own_edges(own, (width, height));
        if rgba.len() != bytes {
            return Err("Wallpaper pixel length does not match its dimensions".into());
        }
        let mut result = Vec::with_capacity(HEADER_LEN + bytes);
        result.extend_from_slice(match self {
            Self::Bundled => BUNDLED,
            Self::Personal => PERSONAL,
            Self::Ambiguous => LEGACY,
        });
        result.extend_from_slice(&(own.0 << EDGE_BITS | width).to_le_bytes());
        result.extend_from_slice(&(own.1 << EDGE_BITS | height).to_le_bytes());
        result.extend_from_slice(&revision);
        result.extend_from_slice(rgba);
        Ok(result)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Info {
    pub revision: String,
    pub width: u32,
    pub height: u32,
    #[serde(default, skip_serializing_if = "Origin::is_ambiguous")]
    pub origin: Origin,
    /// The width and height of the picture itself, if these pixels are a smaller copy of it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reduced_from: Option<(u32, u32)>,
}

impl Info {
    /// The width and height of the picture itself.
    pub fn own_size(&self) -> (u32, u32) {
        self.reduced_from.unwrap_or((self.width, self.height))
    }

    pub(crate) fn validate(&self) -> Result<(), String> {
        if !valid_revision(&self.revision) {
            return Err("Wallpaper has an invalid revision".into());
        }
        sized_bytes(self.width, self.height, self.reduced_from).map(drop)
    }
}

fn own_edges(own: (u32, u32), pixels: (u32, u32)) -> (u32, u32) {
    let longest = own.0.max(own.1).max(EDGE_MASK);
    let edge = |own: u32, least: u32| {
        let own = u64::from(own) * u64::from(EDGE_MASK) / u64::from(longest);
        (own as u32).max(least)
    };
    let own = (edge(own.0, pixels.0), edge(own.1, pixels.1));
    if own == pixels { (0, 0) } else { own }
}

/// Whether a revision uses the one wire spelling: 16 bytes as lowercase hex.
pub fn valid_revision(revision: &str) -> bool {
    revision.len() == 32
        && revision
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn pixel_bytes(width: u32, height: u32) -> Result<usize, String> {
    if width == 0 || height == 0 || width > MAX_EDGE || height > MAX_EDGE {
        return Err("Wallpaper dimensions must be 1..=4096 pixels".into());
    }
    let pixels = u64::from(width) * u64::from(height);
    if pixels > MAX_PIXELS {
        return Err("Wallpaper exceeds 4,194,304 pixels".into());
    }
    Ok(pixels as usize * 4)
}

fn sized_bytes(width: u32, height: u32, reduced_from: Option<(u32, u32)>) -> Result<usize, String> {
    let bytes = pixel_bytes(width, height)?;
    if reduced_from
        .is_some_and(|own| own.0 < width || own.1 < height || own == (width, height) || own.0.max(own.1) > EDGE_MASK)
    {
        return Err("Wallpaper is larger than the picture it was made from".into());
    }
    Ok(bytes)
}

/// Validates exactly one header against the complete file length. This allows
/// checking a snapshot without reading or allocating the pixel payload.
pub fn read_header(header: &[u8], file_len: u64) -> Result<Info, String> {
    if header.len() != HEADER_LEN {
        return Err("Wallpaper has an invalid header".into());
    }
    let origin = match header.first_chunk() {
        Some(LEGACY) => Origin::Ambiguous,
        Some(BUNDLED) => Origin::Bundled,
        Some(PERSONAL) => Origin::Personal,
        _ => return Err("Wallpaper has an invalid header".into()),
    };
    let edge = |at: usize| {
        let edges = u32::from_le_bytes([header[at], header[at + 1], header[at + 2], header[at + 3]]);
        (edges >> EDGE_BITS, edges & EDGE_MASK)
    };
    let ((own_width, width), (own_height, height)) = (edge(8), edge(12));
    let own = (own_width, own_height);
    let reduced_from = (own != (0, 0)).then_some(own);
    let bytes = sized_bytes(width, height, reduced_from)?;
    if file_len != (HEADER_LEN + bytes) as u64 {
        return Err("Wallpaper pixel length does not match its dimensions".into());
    }
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut revision = String::with_capacity(32);
    for &byte in &header[16..32] {
        revision.push(HEX[(byte >> 4) as usize] as char);
        revision.push(HEX[(byte & 0x0f) as usize] as char);
    }
    Ok(Info {
        revision,
        width,
        height,
        origin,
        reduced_from,
    })
}

/// Validates the complete file and borrows its straight RGBA8 pixels.
pub fn decode(bytes: &[u8]) -> Result<(Info, &[u8]), String> {
    let header = bytes.get(..HEADER_LEN).ok_or("Wallpaper has an incomplete header")?;
    let info = read_header(header, bytes.len() as u64)?;
    Ok((info, &bytes[HEADER_LEN..]))
}

/// Encode a legacy image of unknown origin. Use [`Origin::encode`] for a known source.
pub fn encode(width: u32, height: u32, revision: [u8; 16], rgba: &[u8]) -> Result<Vec<u8>, String> {
    Origin::Ambiguous.encode(width, height, revision, rgba)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn header(width: u32, height: u32) -> [u8; HEADER_LEN] {
        let mut header = [0; HEADER_LEN];
        header[..8].copy_from_slice(LEGACY);
        header[8..12].copy_from_slice(&width.to_le_bytes());
        header[12..16].copy_from_slice(&height.to_le_bytes());
        header
    }

    #[test]
    fn the_header_binds_the_origin_to_the_revision_without_changing_the_payload() {
        for (origin, magic, label) in [
            (Origin::Bundled, b"CBWPBG02", Some("bundled")),
            (Origin::Personal, b"CBWPPH02", Some("personal")),
            (Origin::Ambiguous, b"CBWPRG01", None),
        ] {
            let pixels = [11, 22, 33, 44];
            let bytes = origin.encode(1, 1, [0xcd; 16], &pixels).unwrap();
            assert_eq!(&bytes[..8], magic);
            assert_eq!(bytes.len(), HEADER_LEN + pixels.len());
            let (info, decoded) = decode(&bytes).unwrap();
            assert_eq!(decoded, pixels);
            assert_eq!(info.origin, origin);
            let mut expected = serde_json::json!({"revision": "cd".repeat(16), "width": 1, "height": 1});
            if let Some(label) = label {
                expected["origin"] = label.into();
            }
            assert_eq!(serde_json::to_value(&info).unwrap(), expected);
            assert_eq!(serde_json::from_value::<Info>(expected).unwrap(), info);
        }
    }

    #[test]
    fn pixels_and_revision_round_trip_without_changing_alpha() {
        let pixels = [1, 2, 3, 4, 254, 253, 252, 251];
        let mut revision = [0; 16];
        revision[0] = 0xab;
        revision[15] = 0xef;
        let data = encode(2, 1, revision, &pixels).unwrap();
        let (info, decoded) = decode(&data).unwrap();
        assert_eq!(decoded, pixels);
        assert_eq!(info.width, 2);
        assert_eq!(info.height, 1);
        assert_eq!(info.revision, format!("ab{}ef", "00".repeat(14)));
        assert!(valid_revision(&info.revision));
    }

    #[test]
    fn only_canonical_revisions_are_accepted() {
        for invalid in [
            "",
            "ab",
            "AB000000000000000000000000000000ef",
            "zz00000000000000000000000000000000",
        ] {
            assert!(!valid_revision(invalid));
        }
        assert!(valid_revision("0123456789abcdef0123456789abcdef"));
    }

    proptest! {
        #[test]
        fn a_reduced_picture_keeps_its_own_size_and_shape(
            own in (1_u32..200_000, 1_u32..200_000),
            pixels in (1_u32..40, 1_u32..40),
        ) {
            let own = (own.0.max(pixels.0), own.1.max(pixels.1));
            let rgba = vec![7; (pixels.0 * pixels.1 * 4) as usize];
            let bytes = Origin::Bundled.encode_of(own, pixels.0, pixels.1, [3; 16], &rgba).unwrap();
            let (info, decoded) = decode(&bytes).unwrap();
            prop_assert_eq!(decoded, &rgba[..]);
            prop_assert_eq!((info.width, info.height), pixels);
            prop_assert_eq!(info.reduced_from.is_none(), info.own_size() == pixels);
            let read = info.own_size();
            if own.0.max(own.1) <= EDGE_MASK {
                prop_assert_eq!(read, own);
            } else {
                prop_assert_eq!(read.0.max(read.1), EDGE_MASK);
                prop_assert!(read.0 >= pixels.0 && read.1 >= pixels.1);
            }
            let sent = serde_json::to_string(&info).unwrap();
            prop_assert_eq!(serde_json::from_str::<Info>(&sent).unwrap(), info);
        }
    }

    #[test]
    fn a_header_that_claims_a_picture_smaller_than_its_pixels_is_refused() {
        for (own_width, own_height) in [(1, 9), (9, 1), (0, 9), (2, 2)] {
            let header = header(own_width << 16 | 2, own_height << 16 | 2);
            assert!(
                read_header(&header, (HEADER_LEN + 16) as u64).is_err(),
                "{own_width} x {own_height}"
            );
        }
        assert!(read_header(&header(3 << 16 | 2, 2 << 16 | 2), (HEADER_LEN + 16) as u64).is_ok());
    }

    #[test]
    fn dimensions_bound_both_edges_and_total_pixels() {
        assert!(read_header(&header(4096, 1024), MAX_FILE_BYTES as u64).is_ok());
        assert!(read_header(&header(2048, 2048), MAX_FILE_BYTES as u64).is_ok());
        for (width, height) in [(0, 1), (1, 0), (4097, 1), (1, 4097), (4096, 1025), (u32::MAX, u32::MAX)] {
            assert!(read_header(&header(width, height), MAX_FILE_BYTES as u64).is_err());
            assert!(encode(width, height, [0; 16], &[]).is_err());
        }
    }

    #[test]
    fn malformed_headers_and_lengths_are_rejected() {
        let data = encode(1, 1, [0; 16], &[1, 2, 3, 4]).unwrap();
        for len in 0..data.len() {
            assert!(decode(&data[..len]).is_err());
        }
        let mut trailing = data.clone();
        trailing.push(0);
        assert!(decode(&trailing).is_err());
        let mut bad_magic = data;
        bad_magic[0] ^= 1;
        assert!(decode(&bad_magic).is_err());
        assert!(encode(1, 1, [0; 16], &[1, 2, 3]).is_err());
        assert!(encode(1, 1, [0; 16], &[1, 2, 3, 4, 5]).is_err());
        assert!(read_header(&header(1, 1), u64::MAX).is_err());
    }
}
