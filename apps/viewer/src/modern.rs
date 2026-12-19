// SPDX-License-Identifier: MIT

use std::ffi::OsString;
use std::io::{Seek, SeekFrom};
use std::path::Path;
use std::time::Duration;

use tempfile::NamedTempFile;

const FFMPEG: &str = "ffmpeg";
const DECODE_TIMEOUT: Duration = Duration::from_secs(20);
const MAX_PNG_BYTES: u64 = 192 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Format {
    Heic,
    Avif,
    JpegXl,
}

impl Format {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Format::Heic => "HEIC",
            Format::Avif => "AVIF",
            Format::JpegXl => "JPEG XL",
        }
    }
}

pub(crate) fn sniff(head: &[u8]) -> Option<Format> {
    if head.starts_with(&[0xff, 0x0a]) || head.starts_with(b"\0\0\0\x0cJXL \r\n\x87\n") {
        return Some(Format::JpegXl);
    }
    let size = u32::from_be_bytes(head.get(..4)?.try_into().ok()?) as usize;
    if head.get(4..8)? != b"ftyp" || size < 16 {
        return None;
    }
    let major = head.get(8..12)?.as_chunks::<4>().0;
    let compatible = head.get(16..size.min(head.len()))?.as_chunks::<4>().0;
    let mut format = None;
    for brand in major.iter().chain(compatible) {
        match brand {
            b"avif" | b"avis" => return Some(Format::Avif),
            b"heic" | b"heix" | b"heim" | b"heis" | b"hevc" | b"hevx" | b"mif1" | b"msf1" => {
                format.get_or_insert(Format::Heic);
            }
            _ => {}
        }
    }
    format
}

pub(crate) fn is_modern_extension(ext: &str) -> bool {
    matches!(ext, "heic" | "heif" | "avif" | "jxl")
}

fn arguments(input: &Path) -> Vec<OsString> {
    let mut args: Vec<OsString> = [
        "-nostdin",
        "-hide_banner",
        "-loglevel",
        "error",
        "-threads",
        "2",
        "-protocol_whitelist",
        "file",
        "-i",
    ]
    .into_iter()
    .map(OsString::from)
    .collect();
    args.push(input.as_os_str().to_owned());
    args.extend(
        [
            "-map",
            "0:v:0",
            "-frames:v",
            "1",
            "-an",
            "-sn",
            "-dn",
            "-map_metadata",
            "-1",
            "-pix_fmt",
            "rgba",
            "-f",
            "image2pipe",
            "-c:v",
            "png",
            "-",
        ]
        .into_iter()
        .map(OsString::from),
    );
    args
}

pub(crate) fn decode_to_png(bytes: &[u8], format: Format) -> Result<Vec<u8>, String> {
    let mut snapshot = NamedTempFile::new().map_err(|e| format!("Cannot prepare this picture: {e}"))?;
    std::io::Write::write_all(&mut snapshot, bytes).map_err(|e| format!("Cannot prepare this picture: {e}"))?;
    snapshot
        .seek(SeekFrom::Start(0))
        .map_err(|e| format!("Cannot prepare this picture: {e}"))?;
    let limits = crate::child::Limits {
        memory: 2 << 30,
        cpu_seconds: 15,
        output: MAX_PNG_BYTES,
        wall: DECODE_TIMEOUT,
    };
    let name = format.name();
    crate::child::run_bounded(FFMPEG, &arguments(snapshot.path()), limits).map_err(|failure| match failure {
        crate::child::Failure::Start(_) => format!("Viewer opens {name} pictures with ffmpeg, which is not installed."),
        crate::child::Failure::Exit => {
            format!("Cannot decode this {name} picture. It may be damaged or use a feature ffmpeg cannot read.")
        }
        crate::child::Failure::Timeout => format!("Decoding this {name} picture took too long."),
        crate::child::Failure::TooLarge => format!("This {name} picture exceeds the decode limit."),
        crate::child::Failure::Wait(error) | crate::child::Failure::Io(error) => {
            format!("Cannot decode this {name} picture: {error}")
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn ftyp(major: &[u8; 4], compatible: &[&[u8; 4]]) -> Vec<u8> {
        let size = 16 + 4 * compatible.len();
        let mut box_ = (size as u32).to_be_bytes().to_vec();
        box_.extend_from_slice(b"ftyp");
        box_.extend_from_slice(major);
        box_.extend_from_slice(&[0; 4]);
        for brand in compatible {
            box_.extend_from_slice(*brand);
        }
        box_.extend_from_slice(b"\0\0\0\x08meta");
        box_
    }

    #[test]
    fn formats_are_known_by_their_contents() {
        assert_eq!(sniff(&ftyp(b"heic", &[b"mif1", b"heic"])), Some(Format::Heic));
        assert_eq!(sniff(&ftyp(b"mif1", &[b"mif1", b"miaf"])), Some(Format::Heic));
        assert_eq!(sniff(&ftyp(b"avif", &[b"mif1", b"miaf"])), Some(Format::Avif));
        assert_eq!(sniff(&ftyp(b"mif1", &[b"avif", b"miaf"])), Some(Format::Avif));
        assert_eq!(sniff(b"\xff\x0a\xfa\x7f"), Some(Format::JpegXl));
        assert_eq!(
            sniff(b"\0\0\0\x0cJXL \r\n\x87\n\0\0\0\x14ftypjxl "),
            Some(Format::JpegXl)
        );
        assert_eq!(sniff(&ftyp(b"isom", &[b"mp41"])), None, "a video is not a picture");
        assert_eq!(sniff(b"\x89PNG\r\n\x1a\n"), None);
        assert_eq!(sniff(b""), None);
        assert_eq!(sniff(b"\0\0\0\x08ftyp"), None, "a box too short for a brand");
    }

    proptest! {
        #[test]
        fn sniffing_any_bytes_never_panics(head in proptest::collection::vec(any::<u8>(), 0..64)) {
            let _ = sniff(&head);
        }

        #[test]
        fn a_box_size_beyond_the_header_reads_only_what_is_there(size in 16u32..u32::MAX, extra in 0usize..12) {
            let mut head = size.to_be_bytes().to_vec();
            head.extend_from_slice(b"ftypmif1\0\0\0\0");
            head.extend(std::iter::repeat_n(b'x', extra));
            prop_assert_eq!(sniff(&head), Some(Format::Heic));
        }
    }

    #[test]
    fn the_file_only_ever_follows_the_input_flag() {
        let path = Path::new("-f lavfi -i /tmp/evil");
        let args = arguments(path);
        let at = args.iter().position(|arg| arg == "-i").unwrap();
        assert_eq!(args[at + 1], path.as_os_str());
        assert_eq!(args.iter().filter(|arg| *arg == "-i").count(), 1);
        assert_eq!(args.last().unwrap(), "-");
        let whitelist = args.iter().position(|arg| arg == "-protocol_whitelist").unwrap();
        assert_eq!(args[whitelist + 1], "file");
        assert!(whitelist < at, "the whitelist must apply to the input");
    }

    #[test]
    fn ffmpeg_turns_an_encoded_picture_into_a_bounded_png() {
        let Ok(probe) = std::process::Command::new(FFMPEG).arg("-version").output() else {
            eprintln!("ffmpeg is not installed; the decode path was not exercised");
            return;
        };
        assert!(probe.status.success());
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source.png");
        image::RgbaImage::from_pixel(8, 6, image::Rgba([200, 30, 40, 255]))
            .save(&source)
            .unwrap();
        let encoded = dir.path().join("picture.jxl");
        let made = std::process::Command::new(FFMPEG)
            .args(["-nostdin", "-loglevel", "error", "-i"])
            .arg(&source)
            .args(["-c:v", "libjxl", "-distance", "0"])
            .arg(&encoded)
            .status();
        if !made.is_ok_and(|status| status.success()) {
            eprintln!("this ffmpeg cannot encode JPEG XL; the decode path was not exercised");
            return;
        }
        let bytes = std::fs::read(&encoded).unwrap();
        assert_eq!(sniff(&bytes), Some(Format::JpegXl));
        let png = decode_to_png(&bytes, Format::JpegXl).unwrap();
        let decoded = image::load_from_memory_with_format(&png, image::ImageFormat::Png)
            .unwrap()
            .into_rgba8();
        assert_eq!(decoded.dimensions(), (8, 6));
        assert_eq!(decoded.get_pixel(3, 3).0, [200, 30, 40, 255]);
        assert!(
            decode_to_png(&bytes[..2], Format::JpegXl).is_err(),
            "a bare signature is no picture"
        );
        assert!(decode_to_png(b"\xff\x0anot really", Format::JpegXl).is_err());
    }
}
