// SPDX-License-Identifier: MIT
//! Videos as phones, cameras and old programs write them: frames at any time, an
//! opening that is hidden, a last frame that stays, and containers that give no times.

use super::{
    footage::{ffmpeg, numbers, probe},
    saving::{frames, job, run},
    *,
};
use crate::media_worker::Source;
use proptest::prelude::*;
use std::{
    fmt::Write,
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
};

/// A picture that shows each frame's number, at `rate`.
fn picture(rate: &str, frames: usize) -> String {
    format!(
        "color=black:s=160x90:r={rate},geq=lum='if(lt(Y,H/2),if(mod(floor(N/pow(2,floor(X*10/W))),2),235,16),\
         mod(X+Y+N*3,200)+16)':cb=128:cr=128,trim=end_frame={frames}"
    )
}

#[derive(Clone, Debug)]
struct Made {
    /// When each frame begins, in tenths of a millisecond.
    begins: Vec<u32>,
    last_stays: u32,
    between_keys: u32,
    /// How much of the opening the file hides.
    hides: u32,
    sound: bool,
}

impl Made {
    fn write(&self, dir: &Path) -> PathBuf {
        let (whole, path) = (dir.join("whole.mp4"), dir.join("made.mp4"));
        let times = self.begins.iter().enumerate().fold(String::new(), |mut sum, (n, at)| {
            let _ = write!(sum, "{}eq(N,{n})*{at}", if n == 0 { "" } else { "+" });
            sum
        });
        let (last, end) = (
            self.begins.last().unwrap(),
            self.begins.last().unwrap() + self.last_stays,
        );
        let video = format!("{},settb=1/10000,setpts='{times}'", picture("30", self.begins.len()));
        let sound = format!("sine=f=440:r=48000:d={}", f64::from(end) / 10_000.);
        let stays = format!(
            "setts=duration=if(gte(PTS*TB\\,{})\\,{}/TB\\,DURATION)",
            f64::from(*last) / 10_000. - 0.000_05,
            f64::from(self.last_stays) / 10_000.
        );
        let keys = self.between_keys.to_string();
        let mut args = vec!["-f", "lavfi", "-i", &video];
        if self.sound {
            args.extend(["-f", "lavfi", "-i", &sound, "-c:a", "aac"]);
        }
        args.extend([
            "-fps_mode",
            "passthrough",
            "-enc_time_base:v",
            "1/10000",
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-bf",
            "0",
            "-g",
            &keys,
            "-pix_fmt",
            "yuv420p",
            "-bsf:v",
            &stays,
            whole.to_str().unwrap(),
        ]);
        ffmpeg(args);
        let from = format!("{}", f64::from(self.hides) / 10_000.);
        let mut args = vec![];
        if self.hides > 0 {
            args.extend(["-ss", &from]);
        }
        args.extend(["-i", whole.to_str().unwrap(), "-c", "copy", path.to_str().unwrap()]);
        ffmpeg(args);
        path
    }
}

/// When each frame that is shown begins, in microseconds, as a decoder finds it.
fn shown_at(path: &Path) -> Vec<u64> {
    let start: f64 = probe(path, &["-show_entries", "format=start_time"])
        .trim()
        .parse()
        .unwrap();
    let listed = probe(
        path,
        &[
            "-select_streams",
            "v:0",
            "-show_entries",
            "frame=best_effort_timestamp_time",
        ],
    );
    let mut times: Vec<u64> = Vec::new();
    for line in listed
        .lines()
        .map(|line| line.trim_end_matches(','))
        .filter(|line| !line.is_empty())
    {
        times.push(match line.parse::<f64>() {
            Ok(at) => ((at - start).max(0.) * 1_000_000.).round() as u64,
            Err(_) => times.last().unwrap() + 33_333,
        });
    }
    times.sort_unstable();
    times
}

fn made() -> impl Strategy<Value = Made> {
    let gaps = proptest::collection::vec(
        prop_oneof![4 => 300..400_u32, 2 => 1..20_u32, 2 => 20..300_u32, 1 => 400..15_000_u32],
        6..40,
    );
    let stays = prop_oneof![Just(333_u32), 1..2000_u32, 10_000..60_000_u32];
    (
        gaps,
        stays,
        2..30_u32,
        prop_oneof![Just(0.), 0.05..0.5_f64],
        any::<bool>(),
    )
        .prop_map(|(gaps, last_stays, between_keys, hides, sound)| {
            let mut at = 0;
            let mut begins = vec![0];
            begins.extend(gaps.iter().map(|gap| {
                at += gap;
                at
            }));
            Made {
                hides: (f64::from(at) * hides) as u32,
                begins,
                last_stays,
                between_keys,
                sound,
            }
        })
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 16, max_shrink_iters: 12, ..ProptestConfig::default() })]
    /// The frames that are chosen, each at its time, and nothing else.
    #[test]
    fn any_video_keeps_the_chosen_frames_at_their_times(made in made(), from in 0..1000_usize, to in 0..1000_usize) {
        let dir = tempfile::tempdir().unwrap();
        let path = made.write(dir.path());
        let (shown, at) = (numbers(&path, &[], ""), shown_at(&path));
        prop_assume!(shown.len() > 2);
        prop_assert_eq!(shown.len(), at.len());
        let source = Source::open(&path, &AtomicBool::new(false)).unwrap();
        let listed = frames(&source);
        prop_assert_eq!(listed.iter().map(|frame| frame.start).collect::<Vec<_>>(), at.clone());

        let (from, to) = (from % shown.len(), to % shown.len());
        let (first, last) = (from.min(to), from.max(to));
        let saved = run(&job(&path, first, last, None));
        prop_assert!(saved.is_ok(), "{first} to {last}: {saved:?}");
        let saved = saved.unwrap().path;
        for before in [&[][..], &["-ignore_editlist", "1"]] {
            prop_assert_eq!(numbers(&saved, before, ""), &shown[first..=last]);
        }
        let written = shown_at(&saved);
        for (new, old) in written.iter().zip(&at[first..=last]) {
            prop_assert!(new.abs_diff(old - at[first]) <= 100, "{new} for {}", old - at[first]);
        }
        let length: f64 = probe(&saved, &["-select_streams", "v:0", "-show_entries", "stream=duration"]).trim().trim_end_matches(',').parse().unwrap();
        let kept = (listed[last].end - listed[first].start) as f64 / 1_000_000.;
        prop_assert!((length - kept).abs() < 0.002, "{length} s for {kept} s");
        let tracks = probe(&saved, &["-show_entries", "stream=codec_type"]);
        prop_assert_eq!(tracks.lines().count(), 1 + usize::from(made.sound));
    }
}

/// A video in each container that gives some frames no time or cannot be entered exactly.
pub(super) fn others(dir: &Path) -> Vec<PathBuf> {
    let picture = picture("30", 240);
    [
        (
            "plain.avi",
            &["-c:v", "mpeg4", "-q:v", "2", "-g", "90", "-c:a", "mp3"][..],
        ),
        (
            "timeless.avi",
            &[
                "-c:v", "libx264", "-preset", "veryfast", "-bf", "0", "-g", "90", "-c:a", "mp3",
            ],
        ),
        (
            "disc.mpg",
            &[
                "-c:v",
                "mpeg2video",
                "-q:v",
                "2",
                "-bf",
                "2",
                "-g",
                "90",
                "-c:a",
                "mp2",
                "-f",
                "vob",
            ],
        ),
        (
            "camera.ts",
            &["-c:v", "libx264", "-preset", "veryfast", "-g", "90", "-c:a", "aac"],
        ),
        (
            "broadcast.ts",
            &["-c:v", "mpeg2video", "-q:v", "2", "-bf", "2", "-g", "90", "-c:a", "mp2"],
        ),
        ("old.wmv", &["-c:v", "wmv2", "-q:v", "2", "-g", "90", "-c:a", "wmav2"]),
    ]
    .into_iter()
    .map(|(name, options)| {
        let path = dir.join(name);
        let mut args = vec![
            "-f",
            "lavfi",
            "-i",
            &picture,
            "-f",
            "lavfi",
            "-i",
            "sine=f=440:r=48000:d=8",
            "-pix_fmt",
            "yuv420p",
        ];
        args.extend(options);
        args.push(path.to_str().unwrap());
        ffmpeg(args);
        path
    })
    .collect()
}

#[test]
fn old_and_broadcast_containers_are_cut_exactly() {
    let dir = tempfile::tempdir().unwrap();
    for path in others(dir.path()) {
        let shown = numbers(&path, &[], "");
        let source = Source::open(&path, &AtomicBool::new(false)).unwrap();
        assert_eq!(
            frames(&source).iter().map(|frame| frame.start).collect::<Vec<_>>(),
            shown_at(&path),
            "{path:?}"
        );
        for (first, last) in [(0, 60), (160, 220), (95, 239)] {
            let saved = run(&job(&path, first, last, None)).unwrap_or_else(|error| panic!("{path:?} {first}: {error}"));
            assert_eq!(
                numbers(&saved.path, &["-ignore_editlist", "1"], ""),
                shown[first..=last],
                "{path:?} {first}"
            );
            std::fs::remove_file(saved.path).unwrap();
        }
    }
}

/// Uneven, fast and hidden, for a window to show.
pub(super) fn uneven(dir: &Path) -> Vec<PathBuf> {
    let made = Made {
        begins: vec![
            0, 330, 360, 390, 420, 750, 770, 1100, 6000, 6030, 6400, 7000, 7030, 7500, 12_000,
        ],
        last_stays: 9000,
        between_keys: 5,
        hides: 0,
        sound: true,
    };
    let mut paths = Vec::new();
    for (name, hides) in [("uneven.mp4", 0), ("hidden.mp4", 1000)] {
        let path = dir.join(name);
        std::fs::rename(Made { hides, ..made.clone() }.write(dir), &path).unwrap();
        paths.push(path);
    }
    for (name, rate) in [("film.mp4", "30000/1001"), ("fast.mp4", "480")] {
        let path = dir.join(name);
        let picture = picture(rate, 200);
        ffmpeg([
            "-f",
            "lavfi",
            "-i",
            &picture,
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-pix_fmt",
            "yuv420p",
            path.to_str().unwrap(),
        ]);
        paths.push(path);
    }
    paths
}

/// The file says that it is a day long, and holds two frames and a second of sound.
#[test]
fn a_day_that_holds_next_to_nothing_is_soon_done_and_small() {
    let dir = tempfile::tempdir().unwrap();
    let made = Made {
        begins: vec![0, 864_000_000],
        last_stays: 10_000,
        between_keys: 1,
        hides: 0,
        sound: false,
    };
    let picture = made.write(dir.path());
    let path = dir.path().join("day.mp4");
    let (picture, day) = (picture.to_str().unwrap(), path.to_str().unwrap());
    ffmpeg([
        "-i",
        picture,
        "-f",
        "lavfi",
        "-i",
        "sine=f=440:r=48000:d=1",
        "-map",
        "0:v",
        "-map",
        "1:a",
        "-c:v",
        "copy",
        "-c:a",
        "aac",
        day,
    ]);
    let began = Instant::now();
    let source = Source::open(&path, &AtomicBool::new(false)).unwrap();
    let job = Job {
        first: source.frames_near(0, 1_000_000, &AtomicBool::new(false)).unwrap()[0],
        last: *source
            .frames_near(source.info.length(), 2_500_000, &AtomicBool::new(false))
            .unwrap()
            .last()
            .unwrap(),
        source: Arc::new(source),
        replace: None,
        writer: Writer::default(),
    };
    assert_eq!((job.first.start, job.last.start), (0, 86_400_000_000));
    let saved = run(&job).unwrap();
    assert!(began.elapsed() < Duration::from_secs(30), "{:?}", began.elapsed());
    assert!(std::fs::metadata(saved.path).unwrap().len() < 1 << 20);
}

#[test]
fn a_decoder_is_never_far_from_a_key_frame_in_what_is_written() {
    let dir = tempfile::tempdir().unwrap();
    for (name, format) in [("eight.mkv", "yuv420p"), ("ten.mkv", "yuv420p10le")] {
        let path = dir.path().join(name);
        let picture = format!("{},format={format}", picture("60", 400));
        ffmpeg(["-f", "lavfi", "-i", &picture, "-c:v", "ffv1", path.to_str().unwrap()]);
        let saved = run(&job(&path, 10, 389, None)).unwrap();
        let written = frames(&Source::open(&saved.path, &AtomicBool::new(false)).unwrap());
        let keys: Vec<_> = (0..written.len())
            .filter(|n| written[*n].key)
            .chain([written.len()])
            .collect();
        assert!(keys.windows(2).all(|pair| pair[1] - pair[0] <= 120), "{name}: {keys:?}");
    }
}
