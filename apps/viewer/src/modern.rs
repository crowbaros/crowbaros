// SPDX-License-Identifier: MIT

use std::ffi::OsString;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crate::child::{Failure, Limits, Output, run_bounded_in};

const FFMPEG: &str = "ffmpeg";
const HEIF_DEC: &str = "heif-dec";
const HEIF_CONVERT: &str = "heif-convert";
const DJXL: &str = "djxl";
const DECODE_TIMEOUT: Duration = Duration::from_secs(20);
const MAX_PNG_BYTES: u64 = 192 << 20;
const DECODED: &str = "decoded.png";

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

    fn extension(self) -> &'static str {
        match self {
            Format::Heic => "heic",
            Format::Avif => "avif",
            Format::JpegXl => "jxl",
        }
    }

    pub(crate) fn decoders(self) -> &'static [Decoder] {
        match self {
            Format::Heic | Format::Avif => &[Decoder::HeifDec, Decoder::HeifConvert, Decoder::Ffmpeg],
            Format::JpegXl => &[Decoder::Ffmpeg, Decoder::Djxl],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Decoder {
    Ffmpeg,
    HeifDec,
    HeifConvert,
    Djxl,
}

pub(crate) fn sniff(head: &[u8]) -> Option<Format> {
    file_type_brand(head).or_else(|| {
        (head.starts_with(&[0xff, 0x0a]) || head.starts_with(b"\0\0\0\x0cJXL \r\n\x87\n")).then_some(Format::JpegXl)
    })
}

fn file_type_brand(head: &[u8]) -> Option<Format> {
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

fn ffmpeg_arguments(input: &Path, output: &Path) -> Vec<OsString> {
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
            "image2",
            "-update",
            "1",
            "-c:v",
            "png",
            "-y",
        ]
        .into_iter()
        .map(OsString::from),
    );
    args.push(output.as_os_str().to_owned());
    args
}

fn heif_arguments(decoder: Decoder, input: &Path, output: &Path) -> Vec<OsString> {
    let mut args = vec!["--quiet".into()];
    if decoder == Decoder::HeifDec {
        args.extend(["--codec-threads", "2", "--tile-threads", "2"].map(OsString::from));
    }
    args.extend([input.into(), output.into()]);
    args
}

fn djxl_arguments(input: &Path, output: &Path) -> Vec<OsString> {
    vec![input.into(), output.into(), "--quiet".into(), "--num_threads=2".into()]
}

fn attempt(decoder: Decoder, bytes: &[u8], format: Format, cancelled: &AtomicBool) -> Result<Vec<u8>, Failure> {
    let scratch = tempfile::tempdir().map_err(Failure::Io)?;
    attempt_in(scratch.path(), decoder, bytes, format, cancelled)
}

fn attempt_in(
    dir: &Path,
    decoder: Decoder,
    bytes: &[u8],
    format: Format,
    cancelled: &AtomicBool,
) -> Result<Vec<u8>, Failure> {
    let input = dir.join(format!("picture.{}", format.extension()));
    let pictures = dir.join("pictures");
    std::fs::create_dir(&pictures).map_err(Failure::Io)?;
    let output = pictures.join(DECODED);
    std::fs::write(&input, bytes).map_err(Failure::Io)?;
    let limits = Limits {
        memory: 2 << 30,
        cpu_seconds: 15,
        output: MAX_PNG_BYTES,
        wall: DECODE_TIMEOUT,
    };
    let heif = matches!(decoder, Decoder::HeifDec | Decoder::HeifConvert);
    if heif {
        std::fs::File::create_new(&output).map_err(Failure::Io)?;
        std::fs::hard_link(&output, pictures.join("decoded-1.png")).map_err(Failure::Io)?;
        std::fs::set_permissions(&pictures, std::fs::Permissions::from_mode(0o500)).map_err(Failure::Io)?;
    }
    let into = Output::File(&output);
    let result = match decoder {
        Decoder::Ffmpeg => run_bounded_in(dir, FFMPEG, &ffmpeg_arguments(&input, &output), limits, into, cancelled),
        Decoder::HeifDec => run_bounded_in(
            dir,
            HEIF_DEC,
            &heif_arguments(decoder, &input, &output),
            limits,
            into,
            cancelled,
        ),
        Decoder::HeifConvert => run_bounded_in(
            dir,
            HEIF_CONVERT,
            &heif_arguments(decoder, &input, &output),
            limits,
            into,
            cancelled,
        ),
        Decoder::Djxl => run_bounded_in(dir, DJXL, &djxl_arguments(&input, &output), limits, into, cancelled),
    };
    if heif {
        std::fs::set_permissions(&pictures, std::fs::Permissions::from_mode(0o700)).map_err(Failure::Io)?;
    }
    result
}

pub(crate) fn decode_to_png(bytes: &[u8], format: Format, cancelled: &AtomicBool) -> Result<Vec<u8>, String> {
    decode_with(format.decoders(), bytes, format, cancelled)
}

fn decode_with(decoders: &[Decoder], bytes: &[u8], format: Format, cancelled: &AtomicBool) -> Result<Vec<u8>, String> {
    let name = format.name();
    let mut decoded_by_none = None;
    for &decoder in decoders {
        if cancelled.load(Ordering::Acquire) {
            return Err("Image reading was cancelled.".into());
        }
        match attempt(decoder, bytes, format, cancelled) {
            _ if cancelled.load(Ordering::Acquire) => return Err("Image reading was cancelled.".into()),
            Ok(png) if png.starts_with(b"\x89PNG\r\n\x1a\n") => return Ok(png),
            Ok(_) | Err(Failure::Exit) => decoded_by_none = Some(()),
            Err(Failure::Start(_)) => {}
            Err(Failure::Timeout) => return Err(format!("Decoding this {name} picture took too long.")),
            Err(Failure::TooLarge) => return Err(format!("This {name} picture exceeds the decode limit.")),
            Err(Failure::Wait(error) | Failure::Io(error)) => {
                return Err(format!("Cannot decode this {name} picture: {error}"));
            }
        }
    }
    Err(match decoded_by_none {
        Some(()) => {
            format!("Cannot decode this {name} picture. It may be damaged or use a feature no installed decoder reads.")
        }
        None => format!("Viewer opens {name} pictures with ffmpeg, libheif or libjxl, and none is installed."),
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
    fn a_recognized_file_type_outweighs_a_box_size_that_looks_like_jpeg_xl() {
        let mut head = ftyp(b"mif1", &[]);
        head[..4].copy_from_slice(&0xff0a_0000u32.to_be_bytes());
        assert_eq!(sniff(&head), Some(Format::Heic));
        head[8..12].copy_from_slice(b"avif");
        assert_eq!(sniff(&head), Some(Format::Avif));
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
        let input = Path::new("-f lavfi -i /tmp/evil");
        let output = Path::new("/scratch/decoded.png");
        let args = ffmpeg_arguments(input, output);
        let at = args.iter().position(|arg| arg == "-i").unwrap();
        assert_eq!(args[at + 1], input.as_os_str());
        assert_eq!(args.iter().filter(|arg| *arg == "-i").count(), 1);
        assert_eq!(args.last().unwrap(), output.as_os_str());
        let whitelist = args.iter().position(|arg| arg == "-protocol_whitelist").unwrap();
        assert_eq!(args[whitelist + 1], "file");
        assert!(whitelist < at, "the whitelist must apply to the input");
        assert_eq!(
            heif_arguments(Decoder::HeifDec, input, output),
            ["--quiet", "--codec-threads", "2", "--tile-threads", "2"]
                .map(OsString::from)
                .into_iter()
                .chain([input.into(), output.into()])
                .collect::<Vec<_>>()
        );
        assert_eq!(
            heif_arguments(Decoder::HeifConvert, input, output),
            [OsString::from("--quiet"), input.into(), output.into()]
        );
        assert_eq!(
            djxl_arguments(input, output),
            [
                input.into(),
                output.into(),
                OsString::from("--quiet"),
                "--num_threads=2".into()
            ]
        );
    }

    #[test]
    fn every_format_has_a_fallback_and_heic_and_avif_start_with_libheif() {
        for format in [Format::Heic, Format::Avif, Format::JpegXl] {
            assert!(format.decoders().len() >= 2, "{format:?}");
        }
        for format in [Format::Heic, Format::Avif] {
            assert_eq!(format.decoders()[0], Decoder::HeifDec);
        }
        assert_eq!(Format::JpegXl.decoders(), [Decoder::Ffmpeg, Decoder::Djxl]);
    }

    fn reference(fixture: &[u8], format: Format, decoders: &[Decoder]) -> image::RgbaImage {
        let png = decode_with(decoders, fixture, format, &AtomicBool::new(false))
            .unwrap_or_else(|e| panic!("{format:?} with {decoders:?}: {e}"));
        image::load_from_memory_with_format(&png, image::ImageFormat::Png)
            .unwrap()
            .into_rgba8()
    }

    fn close(pixel: image::Rgba<u8>, expected: [u8; 3]) -> bool {
        pixel.0[..3].iter().zip(expected).all(|(a, b)| a.abs_diff(b) <= 12) && pixel.0[3] == 255
    }

    const TINY_HEIC: &[u8] = include_bytes!("testdata/tiny.heic");
    const TINY_AVIF: &[u8] = include_bytes!("testdata/tiny.avif");
    const TINY_JXL: &[u8] = include_bytes!("testdata/tiny.jxl");

    #[test]
    fn each_installed_decoder_reads_the_synthetic_pictures() {
        for (fixture, format) in [
            (TINY_HEIC, Format::Heic),
            (TINY_AVIF, Format::Avif),
            (TINY_JXL, Format::JpegXl),
        ] {
            assert_eq!(sniff(fixture), Some(format));
            let picture = reference(fixture, format, format.decoders());
            assert_eq!(picture.dimensions(), (16, 12), "{format:?}");
            assert!(
                close(*picture.get_pixel(0, 0), [0, 0, 96]),
                "{format:?} {:?}",
                picture.get_pixel(0, 0)
            );
            assert!(
                close(*picture.get_pixel(15, 11), [255, 255, 96]),
                "{format:?} {:?}",
                picture.get_pixel(15, 11)
            );
        }
    }

    #[test]
    fn a_heic_collection_shows_the_first_picture() {
        let pair = include_bytes!("testdata/pair.heic");
        let picture = reference(pair, Format::Heic, &[Decoder::HeifDec, Decoder::HeifConvert]);
        assert_eq!(picture.dimensions(), (32, 24));
        assert!(close(picture[(0, 0)], [255, 0, 0]));
    }

    #[test]
    fn a_heic_collection_can_write_only_one_output_picture() {
        let pair = include_bytes!("testdata/pair.heic");
        for decoder in [Decoder::HeifDec, Decoder::HeifConvert] {
            let scratch = tempfile::tempdir().unwrap();
            let result = attempt_in(scratch.path(), decoder, pair, Format::Heic, &AtomicBool::new(false));
            if matches!(result, Err(Failure::Start(_))) {
                continue;
            }
            let output = scratch.path().join("pictures");
            assert!(!output.join("decoded-2.png").exists());
            if let Ok(png) = result {
                assert_eq!(std::fs::read(output.join(DECODED)).unwrap(), png);
            }
        }
    }

    #[test]
    fn the_fallback_decoders_read_what_ffmpeg_may_not() {
        let heif = |fixture, format| {
            let only_heif = [Decoder::HeifDec, Decoder::HeifConvert];
            assert_eq!(reference(fixture, format, &only_heif).dimensions(), (16, 12));
        };
        heif(TINY_HEIC, Format::Heic);
        heif(TINY_AVIF, Format::Avif);
        assert_eq!(
            reference(TINY_JXL, Format::JpegXl, &[Decoder::Djxl]).dimensions(),
            (16, 12)
        );
    }

    #[test]
    fn damaged_or_missing_decoders_are_refused_without_a_partial_picture() {
        assert!(
            decode_with(&[], TINY_HEIC, Format::Heic, &AtomicBool::new(false))
                .unwrap_err()
                .contains("none is installed")
        );
        for (fixture, format) in [
            (TINY_HEIC, Format::Heic),
            (TINY_AVIF, Format::Avif),
            (TINY_JXL, Format::JpegXl),
        ] {
            let damaged = decode_with(
                format.decoders(),
                &fixture[..fixture.len() / 2],
                format,
                &AtomicBool::new(false),
            );
            assert!(damaged.unwrap_err().contains("Cannot decode"), "{format:?}");
        }
        assert!(decode_to_png(b"\xff\x0anot really", Format::JpegXl, &AtomicBool::new(false)).is_err());
    }
}
