// SPDX-License-Identifier: MIT
use super::{
    footage::{self, Kind, PLAIN},
    *,
};
use crate::media_worker::Source;
use crowbar_actions::ffmpeg::trim::Frame;
use save::Way;
use std::{fs, path::Path, sync::atomic::AtomicBool};

pub(super) const SMALL: (&str, u32, f64) = ("320x180", 60, 5.);

pub(super) fn frames(source: &Source) -> Vec<Frame> {
    source
        .frames_near(0, source.info.length() + 1_000_000, &AtomicBool::new(false))
        .unwrap()
}

/// Keeps frames `first` to `last` of the video at `path`.
pub(super) fn job(path: &Path, first: usize, last: usize, trash: Option<&Path>) -> Job {
    let source = Arc::new(Source::open(path, &AtomicBool::new(false)).unwrap());
    let frames = frames(&source);
    Job {
        source,
        first: frames[first],
        last: frames[last],
        replace: trash.map(Path::to_owned),
        writer: Writer::default(),
    }
}

pub(super) fn run(job: &Job) -> Result<Saved, String> {
    job.save(&Course::default())
}

pub(super) fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

/// Every kind of video keeps exactly the chosen frames, with its sound in step, and
/// the file holds nothing of the rest even for a program that ignores its edit lists.
fn cuts_exactly(kind: Kind, (first, last): (usize, usize), way: Way, turn: &str, shape: (&str, u32, f64)) {
    let dir = tempfile::tempdir().unwrap();
    let rate = f64::from(shape.1);
    let (from, to) = (first as f64 / rate, (last + 1) as f64 / rate);
    let path = footage::make(dir.path(), kind, shape, (from, to));
    let before = fs::read(&path).unwrap();
    let job = job(&path, first, last, None);
    let shown = footage::numbers(&path, &[], turn);
    let spans = frames(&job.source);
    assert_eq!(shown.len(), spans.len(), "{}: each frame is found", kind.name);

    let saved = run(&job).unwrap();
    assert_eq!((saved.way, &saved.original), (way, &Original::Kept), "{}", kind.name);
    let stem = path.file_stem().unwrap().to_str().unwrap();
    assert_eq!(saved.path, dir.path().join(format!("{stem}-trimmed.mp4")));
    assert_eq!(fs::read(&path).unwrap(), before, "the original is as it was");
    assert_eq!(names(dir.path()).len(), 2);

    for hidden in [&[][..], &["-ignore_editlist", "1"]] {
        assert_eq!(
            footage::numbers(&saved.path, hidden, turn),
            shown[first..=last],
            "{} {hidden:?}",
            kind.name
        );
    }
    let written = Source::open(&saved.path, &AtomicBool::new(false)).unwrap();
    let written_frames = frames(&written);
    assert_eq!(written_frames[0].start, 0);
    for (new, old) in written_frames.iter().zip(&spans[first..=last]) {
        assert!(
            new.start.abs_diff(old.start - spans[first].start) <= 1_500,
            "{}: {new:?} {old:?}",
            kind.name
        );
    }
    let length = (spans[last].end - spans[first].start) as f64 / 1_000_000.;
    for track in 0..job.source.info.audio_tracks().count() {
        for hidden in [&[][..], &["-ignore_editlist", "1"]] {
            let heard = footage::hear(&saved.path, hidden, track);
            assert!(heard.kept > 0.05, "{}: {}", kind.name, heard.kept);
            assert!(
                heard.cut < 0.02,
                "{} {hidden:?}: what was cut is heard at {}",
                kind.name,
                heard.cut
            );
        }
        let heard = footage::hear(&saved.path, &[], track);
        assert!(
            (heard.seconds - length).abs() < 0.04,
            "{}: {} s",
            kind.name,
            heard.seconds
        );
        let expected: Vec<f64> = (from.ceil() as u32..to.ceil() as u32)
            .map(|n| f64::from(n) - from)
            .collect();
        assert_eq!(heard.clicks.len(), expected.len(), "{}: {:?}", kind.name, heard.clicks);
        for (at, expected) in heard.clicks.iter().zip(expected) {
            assert!(
                (at - expected).abs() < 0.005,
                "{}: click at {at}, not {expected}",
                kind.name
            );
        }
    }
}

#[test]
fn a_recording_encoded_on_the_cpu_is_joined_at_its_next_key_frame() {
    cuts_exactly(PLAIN, (85, 230), Way::Joined, "", SMALL);
}

#[test]
fn a_recording_encoded_in_haste_is_joined_too() {
    let hasty = Kind {
        options: &["-preset", "ultrafast"],
        ..PLAIN
    };
    cuts_exactly(hasty, (120, 299), Way::Joined, "", SMALL);
}

/// Such a file would hold two sets if it were joined, as one from a GPU's encoder would.
#[test]
fn a_recording_whose_parameters_the_encoder_does_not_repeat_is_encoded() {
    let other = Kind {
        options: &["-preset", "veryfast", "-crf", "28"],
        ..PLAIN
    };
    cuts_exactly(other, (85, 230), Way::Encoded, "", SMALL);
}

#[test]
fn a_cut_between_two_key_frames_is_encoded() {
    cuts_exactly(PLAIN, (125, 200), Way::Encoded, "", SMALL);
}

#[test]
fn frames_out_of_order_are_cut_exactly() {
    let kind = Kind {
        name: "reordered.mp4",
        options: &["-preset", "medium", "-bf", "3"],
        again: None,
    };
    cuts_exactly(kind, (85, 230), Way::Encoded, "", SMALL);
}

#[test]
fn a_changing_frame_rate_is_kept() {
    let kind = Kind {
        name: "uneven.mkv",
        options: &["-preset", "veryfast"],
        again: Some((
            &[],
            &[
                "-vf",
                "select='if(lt(t,2),1,not(mod(n,4)))'",
                "-fps_mode",
                "passthrough",
                "-preset",
                "veryfast",
                "-c:a",
                "flac",
            ],
        )),
    };
    let dir = tempfile::tempdir().unwrap();
    let path = footage::make(dir.path(), kind, SMALL, (1., 3.));
    let job = job(&path, 100, 140, None);
    let (all, shown) = (frames(&job.source), footage::numbers(&path, &[], ""));
    assert!(all[101].start - all[100].start < 20_000 && all[140].start - all[139].start > 60_000);
    let saved = run(&job).unwrap();
    assert_eq!(
        footage::numbers(&saved.path, &["-ignore_editlist", "1"], ""),
        shown[100..=140]
    );
    let written = frames(&Source::open(&saved.path, &AtomicBool::new(false)).unwrap());
    for (new, old) in written.iter().zip(&all[100..=140]) {
        assert!(new.start.abs_diff(old.start - all[100].start) <= 1_500);
    }
    let heard = footage::hear(&saved.path, &[], 0);
    let from = all[100].start as f64 / 1_000_000.;
    let expected: Vec<f64> = (2..)
        .map(f64::from)
        .take_while(|n| *n < all[140].end as f64 / 1_000_000.)
        .collect();
    assert_eq!(heard.clicks.len(), expected.len());
    for (at, second) in heard.clicks.iter().zip(expected) {
        assert!((at - (second - from)).abs() < 0.005, "{at}");
    }
}

#[test]
fn a_turned_video_is_saved_the_way_it_is_shown() {
    let kind = Kind {
        name: "turned.mp4",
        options: &["-preset", "veryfast"],
        again: Some((&["-display_rotation", "90"], &["-c", "copy"])),
    };
    cuts_exactly(kind, (85, 230), Way::Encoded, "transpose=1,", SMALL);
}

#[test]
fn a_fast_video_and_one_of_an_odd_size_are_cut_exactly() {
    cuts_exactly(PLAIN, (170, 700), Way::Joined, "", ("320x180", 240, 3.));
    let odd = Kind {
        name: "odd.mkv",
        options: &["-preset", "veryfast"],
        again: Some((
            &[],
            &["-vf", "scale=321:181,format=yuv444p", "-c:v", "ffv1", "-c:a", "flac"],
        )),
    };
    cuts_exactly(odd, (30, 80), Way::Encoded, "", ("320x180", 30, 3.));
}

/// Has the sound tracks `which` of an MP4 be of a kind that nothing knows.
pub(super) fn unknown_sound(path: &Path, which: &[usize]) {
    let mut bytes = fs::read(path).unwrap();
    for (kind, other) in [(b"mp4a", b"apac"), (b"esds", b"dapa")] {
        let at: Vec<_> = (0..bytes.len() - 4).filter(|at| &bytes[*at..at + 4] == kind).collect();
        for track in which {
            bytes[at[*track]..at[*track] + 4].copy_from_slice(other);
        }
    }
    fs::write(path, bytes).unwrap();
}

#[test]
fn sound_that_cannot_be_read_is_left_out_and_the_rest_is_saved() {
    for (unknown, left) in [(&[1][..], 1), (&[0], 1), (&[0, 1], 0)] {
        let dir = tempfile::tempdir().unwrap();
        let whole = footage::make(dir.path(), PLAIN, SMALL, (1., 4.));
        let path = dir.path().join("phone.mp4");
        let [from, to] = [&whole, &path].map(|path| path.to_str().unwrap());
        footage::ffmpeg([
            "-i",
            from,
            "-map",
            "0:v",
            "-map",
            "0:a",
            "-map",
            "0:a",
            "-c",
            "copy",
            "-movflags",
            "+faststart",
            to,
        ]);
        unknown_sound(&path, unknown);
        for (first, last) in [(60, 239), (125, 200)] {
            let saved = run(&job(&path, first, last, None)).unwrap();
            assert_eq!(
                footage::numbers(&saved.path, &[], ""),
                (first as u32..=last as u32).collect::<Vec<_>>()
            );
            let tracks = footage::probe(
                &saved.path,
                &["-select_streams", "a", "-show_entries", "stream=codec_name"],
            );
            assert_eq!(
                tracks.lines().filter(|line| line.contains("aac")).count(),
                left,
                "{unknown:?}: {tracks}"
            );
        }
    }
}

#[test]
fn colors_of_red_green_and_blue_are_saved_as_an_hd_player_reads_them() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("screen.mkv");
    let picture = "color=0xC81E28:s=1280x720:r=30:d=1,format=gbrp";
    footage::ffmpeg(["-f", "lavfi", "-i", picture, "-c:v", "ffv1", path.to_str().unwrap()]);
    let saved = run(&job(&path, 5, 20, None)).unwrap();
    let raw = footage::ffmpeg([
        "-i",
        saved.path.to_str().unwrap(),
        "-frames:v",
        "1",
        "-f",
        "rawvideo",
        "-",
    ]);
    let (luma, chroma) = (1280 * 720, 640 * 360);
    let middle = 640 * 180 + 320;
    let color = [raw[luma / 2 + 640], raw[luma + middle], raw[luma + chroma + middle]];
    for (got, wanted) in color.iter().zip([73_u8, 115, 202]) {
        assert!(got.abs_diff(wanted) <= 2, "{color:?}");
    }
    let tags = footage::probe(
        &saved.path,
        &[
            "-show_entries",
            "stream=color_range,color_space,color_transfer,color_primaries",
        ],
    );
    assert_eq!(tags.trim(), "tv,bt709,bt709,bt709");
}

#[test]
fn a_video_of_an_odd_size_loses_no_row_or_column() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("odd.mkv");
    let edges = "color=black:s=33x21:r=30:d=1,geq=lum='if(eq(X,W-1)+eq(Y,H-1),235,16)':cb=128:cr=128,format=yuv444p";
    footage::ffmpeg(["-f", "lavfi", "-i", edges, "-c:v", "ffv1", path.to_str().unwrap()]);
    let saved = run(&job(&path, 5, 20, None)).unwrap();
    let raw = footage::ffmpeg([
        "-i",
        saved.path.to_str().unwrap(),
        "-frames:v",
        "1",
        "-pix_fmt",
        "gray",
        "-f",
        "rawvideo",
        "-",
    ]);
    assert_eq!(raw.len(), 34 * 22);
    let light = |x: usize, y: usize| raw[y * 34 + x];
    assert!((0..20).all(|y| light(32, y) > 150), "the last column is there");
    assert!((0..32).all(|x| light(x, 20) > 150), "the last row is there");
}

#[test]
fn deep_color_stays_deep_and_keeps_its_transfer() {
    let kind = Kind {
        name: "deep.mkv",
        options: &["-preset", "veryfast"],
        again: Some((
            &[],
            &[
                "-vf",
                "format=yuv420p10le,setparams=color_primaries=bt2020:color_trc=smpte2084:colorspace=bt2020nc",
                "-c:v",
                "libx265",
                "-preset",
                "ultrafast",
                "-x265-params",
                "log-level=none:pools=4",
                "-c:a",
                "flac",
            ],
        )),
    };
    let dir = tempfile::tempdir().unwrap();
    let path = footage::make(dir.path(), kind, SMALL, (1., 2.));
    let job = job(&path, 60, 119, None);
    let shown = footage::numbers(&path, &[], "");
    let saved = run(&job).unwrap();
    assert_eq!(footage::numbers(&saved.path, &[], ""), shown[60..=119]);
    let stream = footage::probe(
        &saved.path,
        &[
            "-select_streams",
            "v",
            "-show_entries",
            "stream=codec_name,codec_tag_string,pix_fmt,color_transfer",
        ],
    );
    assert_eq!(stream.trim(), "hevc,hvc1,yuv420p10le,smpte2084");
}

#[test]
fn each_track_of_sound_stays_with_its_language_and_other_tracks_are_left_out() {
    let dir = tempfile::tempdir().unwrap();
    let whole = footage::make(dir.path(), PLAIN, SMALL, (1., 3.));
    let words = dir.path().join("words.srt");
    fs::write(&words, "1\n00:00:01,000 --> 00:00:03,000\nHello\n").unwrap();
    let notes = dir.path().join("chapters");
    fs::write(
        &notes,
        ";FFMETADATA1\ntitle=Secret\n[CHAPTER]\nTIMEBASE=1/1000\nSTART=0\nEND=2000\ntitle=One\n",
    )
    .unwrap();
    let path = dir.path().join("tracks.mkv");
    let [whole, words, notes, out] = [&whole, &words, &notes, &path].map(|path| path.to_str().unwrap());
    footage::ffmpeg([
        "-i",
        whole,
        "-i",
        words,
        "-i",
        notes,
        "-map",
        "0:v",
        "-map",
        "0:a",
        "-map",
        "0:a",
        "-map",
        "1",
        "-map_metadata",
        "2",
        "-map_chapters",
        "2",
        "-c:v",
        "copy",
        "-c:a",
        "flac",
        "-metadata:s:a:0",
        "language=eng",
        "-metadata:s:a:1",
        "language=deu",
        "-disposition:a:0",
        "0",
        "-disposition:a:1",
        "default",
        out,
    ]);
    let saved = run(&job(&path, 60, 179, None)).unwrap();
    let tracks = footage::probe(
        &saved.path,
        &[
            "-show_entries",
            "stream=codec_type:stream_disposition=default:stream_tags=language",
        ],
    );
    assert_eq!(
        tracks.lines().skip(1).collect::<Vec<_>>(),
        ["audio,0,eng", "audio,1,deu"],
        "{tracks}"
    );
    assert_eq!(tracks.lines().count(), 3);
    assert_eq!(
        footage::probe(&saved.path, &["-show_entries", "chapter=id:format_tags=title"]).trim(),
        ""
    );
    for track in [0, 1] {
        assert!(footage::hear(&saved.path, &[], track).cut < 0.02);
    }
}

#[test]
fn a_video_without_sound_and_one_whose_sound_ends_early_are_saved() {
    for (name, again) in [
        ("silent.mp4", &["-an", "-c", "copy"][..]),
        (
            "short-sound.mp4",
            &["-c:v", "copy", "-af", "atrim=end=1.5", "-c:a", "aac"],
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let kind = Kind {
            name,
            options: &["-preset", "veryfast"],
            again: Some((&[], again)),
        };
        let path = footage::make(dir.path(), kind, SMALL, (1., 4.));
        for (first, last) in [(60, 239), (130, 270)] {
            let saved = run(&job(&path, first, last, None)).unwrap_or_else(|error| panic!("{name} {first}: {error}"));
            assert_eq!(
                footage::numbers(&saved.path, &[], ""),
                (first as u32..=last as u32).collect::<Vec<_>>()
            );
        }
    }
}

/// A player that takes the parameters from the head of the file alone, as some do,
/// decodes the joined file frame for frame like the recording.
#[test]
fn a_joined_file_decodes_by_the_parameters_at_its_head_alone() {
    let dir = tempfile::tempdir().unwrap();
    let path = footage::make(dir.path(), PLAIN, SMALL, (1., 4.));
    let saved = run(&job(&path, 85, 270, None)).unwrap();
    assert_eq!(saved.way, Way::Joined);
    let bare = dir.path().join("bare.mp4");
    let [new, bare_name, old] = [&saved.path, &bare, &path].map(|path| path.to_str().unwrap());
    footage::ffmpeg([
        "-i",
        new,
        "-an",
        "-c",
        "copy",
        "-bsf:v",
        "filter_units=remove_types=6|7|8",
        bare_name,
    ]);
    let units = |file| {
        let raw = dir.path().join("raw.h264");
        footage::ffmpeg([
            "-i",
            file,
            "-map",
            "0:v",
            "-c",
            "copy",
            "-f",
            "data",
            raw.to_str().unwrap(),
        ]);
        let bytes = fs::read(raw).unwrap();
        let mut kinds = std::collections::BTreeSet::new();
        let mut rest = bytes.as_slice();
        while let Some((size, unit)) = rest.split_first_chunk::<4>() {
            kinds.insert(unit[0] & 31);
            rest = &unit[u32::from_be_bytes(*size) as usize..];
        }
        kinds
    };
    assert_eq!(
        units(bare_name).into_iter().collect::<Vec<_>>(),
        [1, 5],
        "no parameters in the stream"
    );
    let gray = |file: &str, filter: &str| {
        footage::ffmpeg([
            "-i",
            file,
            "-an",
            "-vf",
            filter,
            "-fps_mode",
            "passthrough",
            "-pix_fmt",
            "gray",
            "-f",
            "rawvideo",
            "-",
        ])
    };
    let decoded = gray(bare_name, "null");
    let source = gray(old, "select='between(n,85,270)'");
    let frame = 320 * 180;
    assert_eq!(decoded.len(), source.len());
    for (n, (new, old)) in decoded.chunks(frame).zip(source.chunks(frame)).enumerate() {
        if n + 85 >= 120 {
            assert!(new == old, "frame {n} was copied and is the same");
        } else {
            let off: u64 = new.iter().zip(old).map(|(a, b)| u64::from(a.abs_diff(*b))).sum();
            assert!(off / (frame as u64) < 4, "frame {n} is off by {}", off / frame as u64);
        }
    }
}
