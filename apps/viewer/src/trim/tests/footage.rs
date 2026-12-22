// SPDX-License-Identifier: MIT
//! Videos whose frames show their own number and whose sound says where it is from.

use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

const RATE: usize = 48_000;
const BLOCKS: usize = 10;

/// What a test video is made with, after its picture and sound.
#[derive(Clone, Copy, Debug)]
pub(super) struct Kind {
    pub(super) name: &'static str,
    pub(super) options: &'static [&'static str],
    /// A second pass over the file, before and after its input.
    pub(super) again: Option<(&'static [&'static str], &'static [&'static str])>,
}

const RECORDER: [&str; 20] = [
    "-vf",
    "setparams=range=tv:color_primaries=bt709:color_trc=bt709:colorspace=bt709,format=yuv420p",
    "-c:v",
    "libx264",
    "-crf",
    "23",
    "-x264-params",
    "8x8dct=1",
    "-profile:v",
    "high",
    "-bf",
    "0",
    "-g",
    "120",
    "-c:a",
    "aac",
    "-b:a",
    "192k",
    "-movflags",
    "+faststart",
];

pub(super) fn ffmpeg<S: AsRef<OsStr>>(args: impl IntoIterator<Item = S>) -> Vec<u8> {
    let made = Command::new("/usr/bin/ffmpeg")
        .args(["-nostdin", "-v", "error", "-y"])
        .args(args)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));
    made.stdout
}

pub(super) fn probe(path: &Path, args: &[&str]) -> String {
    let found = Command::new("/usr/bin/ffprobe")
        .args(["-v", "error", "-of", "csv=p=0"])
        .args(args)
        .arg(path)
        .output()
        .unwrap();
    assert!(found.status.success(), "{}", String::from_utf8_lossy(&found.stderr));
    String::from_utf8(found.stdout).unwrap()
}

fn picture(size: &str, rate: u32, seconds: f64) -> String {
    format!(
        "color=black:s={size}:r={rate}:d={seconds},geq=lum='if(lt(Y,H/2),if(mod(floor(N/pow(2,floor(X*{BLOCKS}/W))),2),235,16),\
         mod(X+Y+N*3,200)+16)':cb=128:cr=128"
    )
}

/// A quiet tone, high from 0 to `from` seconds and after `to` and low between them,
/// with a click at each whole second.
fn sound(from: f64, to: f64, seconds: f64) -> String {
    format!(
        "aevalsrc='if(lt(mod(t,1),0.004),0.8*sin(2*PI*1500*t),0.1*sin(2*PI*if(between(t,{from},{to}),600,6000)*t))':s={RATE}:d={seconds}"
    )
}

pub(super) const PLAIN: Kind = Kind {
    name: "recording.mp4",
    options: &["-preset", "veryfast"],
    again: None,
};

/// Makes a video of `seconds`, of which `from` to `to` is to be kept.
pub(super) fn make(dir: &Path, kind: Kind, (size, rate, seconds): (&str, u32, f64), (from, to): (f64, f64)) -> PathBuf {
    let path = dir.join(kind.name);
    let whole = dir.join("whole.mp4");
    let first = if kind.again.is_some() { &whole } else { &path };
    let (picture, sound) = (picture(size, rate, seconds), sound(from, to, seconds));
    let mut args: Vec<&OsStr> = ["-f", "lavfi", "-i", &picture, "-f", "lavfi", "-i", &sound]
        .into_iter()
        .chain(RECORDER)
        .chain(kind.options.iter().copied())
        .map(OsStr::new)
        .collect();
    args.push(first.as_ref());
    ffmpeg(args);
    if let Some((before, after)) = kind.again {
        let mut args: Vec<&OsStr> = before.iter().map(OsStr::new).collect();
        args.extend([OsStr::new("-i"), whole.as_ref()]);
        args.extend(after.iter().map(OsStr::new));
        args.push(path.as_ref());
        ffmpeg(args);
        std::fs::remove_file(whole).unwrap();
    }
    path
}

/// The numbers of the frames that `ffmpeg` gives for a file, and how bright each half is.
pub(super) fn numbers(path: &Path, before: &[&str], turn: &str) -> Vec<u32> {
    let filter = format!("{turn}crop=iw:ih/4:0:ih/8,scale={BLOCKS}:1:flags=area,format=gray");
    let mut args: Vec<&OsStr> = before.iter().map(OsStr::new).collect();
    args.extend([OsStr::new("-i"), path.as_ref()]);
    args.extend(
        [
            "-map",
            "0:v:0",
            "-vf",
            &filter,
            "-fps_mode",
            "passthrough",
            "-f",
            "rawvideo",
            "-",
        ]
        .map(OsStr::new),
    );
    ffmpeg(args)
        .as_chunks::<BLOCKS>()
        .0
        .iter()
        .map(|blocks| {
            (0..)
                .zip(blocks)
                .map(|(bit, light)| u32::from(*light > 110) << bit)
                .sum()
        })
        .collect()
}

pub(super) struct Heard {
    pub(super) clicks: Vec<f64>,
    pub(super) seconds: f64,
    /// How loud the tone of the cut parts is at its loudest, beside the kept one's.
    pub(super) cut: f64,
    pub(super) kept: f64,
}

fn tone(samples: &[f32], frequency: f64) -> f64 {
    let step = std::f64::consts::TAU * frequency / RATE as f64;
    let (a, b) = samples.iter().enumerate().fold((0., 0.), |(a, b), (n, sample)| {
        let (sin, cos) = (n as f64 * step).sin_cos();
        (a + f64::from(*sample) * cos, b + f64::from(*sample) * sin)
    });
    2. * f64::hypot(a, b) / samples.len() as f64
}

pub(super) fn hear(path: &Path, before: &[&str], track: usize) -> Heard {
    let map = format!("0:a:{track}");
    let rate = RATE.to_string();
    let mut args: Vec<&OsStr> = before.iter().map(OsStr::new).collect();
    args.extend([OsStr::new("-i"), path.as_ref()]);
    args.extend(
        [
            "-map",
            &map,
            "-af",
            "aresample=async=1:first_pts=0",
            "-ac",
            "1",
            "-ar",
            &rate,
            "-f",
            "f32le",
            "-",
        ]
        .map(OsStr::new),
    );
    let samples: Vec<f32> = ffmpeg(args)
        .as_chunks::<4>()
        .0
        .iter()
        .map(|sample| f32::from_le_bytes(*sample))
        .collect();
    let mut clicks: Vec<usize> = Vec::new();
    for (n, _) in samples.iter().enumerate().filter(|(_, sample)| sample.abs() > 0.3) {
        if clicks.last().is_none_or(|last| n - last > RATE / 2) {
            clicks.push(n);
        }
    }
    let spans = samples.as_chunks::<{ RATE / 100 }>().0;
    let quiet = |span: &&[f32; RATE / 100]| span.iter().all(|sample| sample.abs() < 0.3);
    let loudest = |frequency| {
        spans
            .iter()
            .filter(quiet)
            .map(|span| tone(span, frequency))
            .fold(0., f64::max)
    };
    Heard {
        clicks: clicks.iter().map(|n| *n as f64 / RATE as f64).collect(),
        seconds: samples.len() as f64 / RATE as f64,
        cut: loudest(6000.),
        kept: loudest(600.),
    }
}
