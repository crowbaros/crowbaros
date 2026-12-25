// SPDX-License-Identifier: MIT
//! The camera, with a stand-in for the FFmpeg that reads it. Whatever happens,
//! it is let go of before that is answered.

use super::fulcrum::Do;
use super::program::{Recorder, SCENE, STUB, WAIT, display, probe, refusal, saved, window};
use super::threads::{THREAD, TICKET, allowed};
use super::tools::{films, installed};
use crowbar_ipc::line::{read_buffered_bounded_bytes, write_json_line};
use crowbar_protocol::recorder::{
    Bubble, Camera, Ending, MAX_LINE, Refusal, Reply, Request, Seen, Shown, Source, Stage, State, Target, Told,
};
use nix::sys::signal::{Signal, kill};
use nix::unistd::Pid;
use std::io::{BufReader, Read};
use std::net::Shutdown;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::Command;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const CAMERA: &str = "usb-0:1:1.0-0";
/// Where the bubble is on the display of [`SCENE`], which is 320 by 240.
const PLACE: Shown = Shown {
    bubble: Bubble {
        x: 20,
        y: 100,
        side: 120,
        of: [320, 240],
    },
    pixels: 64,
};

/// How long Fulcrum holds its lock screen back for a session to end.
const LOCK_SCREEN_HELD_WITHIN: Duration = Duration::from_millis(300);

/// Goes before a stand-in for FFmpeg, and answers for the camera: orange on
/// the left and violet on the right. It does `INSTEAD` first.
const READS: &str = r#"case "$*" in *"-f v4l2"*)
here=$(dirname "$0")
echo "$*" >> "$here/heard-camera"
echo $$ >> "$here/camera.pids"
INSTEAD
PATH="${PATH#*:}" exec ffmpeg -v quiet -re -f lavfi -i "color=c=0xff8000:s=720x720:r=30,drawbox=x=360:w=360:h=720:c=0x8000ff:t=fill" \
  -metadata title="$here/camera" -pix_fmt bgra -f rawvideo - ;;
esac
"#;

/// The connection that shows the person themselves. It says that its sign is
/// up as soon as it hears that the camera opens, unless it draws nothing.
struct Mirror {
    stream: BufReader<UnixStream>,
    draws: bool,
}

impl Mirror {
    fn next(&mut self) -> Option<(Seen, Vec<u8>)> {
        let line = read_buffered_bounded_bytes(&mut self.stream, MAX_LINE, false).ok()?;
        let seen: Seen = serde_json::from_slice(&line).ok()?;
        if let (Seen::Opening { opening }, true) = (&seen, self.draws) {
            let _ = write_json_line(&mut self.stream.get_ref(), &Told::Signed { opening: *opening });
        }
        let mut pixels = Vec::new();
        if let Seen::Frame { side } = seen {
            pixels.resize((side * side * 4) as usize, 0);
            self.stream.read_exact(&mut pixels).ok()?;
        }
        Some((seen, pixels))
    }

    fn until(&mut self, there: impl Fn(&Seen) -> bool) -> Vec<u8> {
        let until = Instant::now() + WAIT;
        loop {
            assert!(Instant::now() < until, "it is never said");
            let (seen, pixels) = self.next().expect("the recorder hung up");
            if there(&seen) {
                return pixels;
            }
        }
    }

    fn frame(&mut self) -> Vec<u8> {
        self.until(|seen| matches!(seen, Seen::Frame { .. }))
    }

    fn moves(&self, shown: &Shown) {
        write_json_line(&mut self.stream.get_ref(), &Told::Shows(*shown)).unwrap();
    }

    /// Hears the recorder until it hangs up. Returns whether it said that the
    /// camera is lost.
    fn drain(&mut self) -> bool {
        let until = Instant::now() + WAIT;
        let mut lost = false;
        while let Some((seen, _)) = self.next() {
            assert!(Instant::now() < until, "it is never let go of");
            lost |= seen == Seen::Lost;
        }
        assert!(Instant::now() < until, "it is never let go of");
        lost
    }

    /// Hears the recorder on a thread of its own until it hangs up. Returns what
    /// hangs up.
    fn hears_on(mut self) -> Heard {
        let stream = self.stream.get_ref().try_clone().unwrap();
        let hears = std::thread::spawn(move || {
            self.drain();
        });
        Heard { stream, hears }
    }

    /// Turns the camera off, and waits until the recorder says that it is.
    fn off(mut self) {
        self.stream.get_ref().shutdown(Shutdown::Write).unwrap();
        self.drain();
    }
}

/// A connection that somebody hears and answers.
struct Heard {
    stream: UnixStream,
    hears: std::thread::JoinHandle<()>,
}

impl Heard {
    /// Turns the camera off, and waits until the recorder says that it is.
    fn off(self) {
        let _ = self.stream.shutdown(Shutdown::Write);
        self.hears.join().unwrap();
    }
}

/// Says that a test is over, also when it panics.
struct Over<'a>(&'a AtomicBool);

impl Drop for Over<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

fn is_opening(seen: &Seen) -> bool {
    matches!(seen, Seen::Opening { .. })
}

fn write_program(program: &Path, script: &str) {
    let fresh = program.with_extension("new");
    std::fs::write(&fresh, format!("#!/bin/sh\n{script}")).unwrap();
    std::fs::set_permissions(&fresh, PermissionsExt::from_mode(0o755)).unwrap();
    std::fs::rename(fresh, program).unwrap();
}

/// Plugs a camera in at the USB port `place`, as `/dev/video` and `number`.
fn plugs_in(recorder: &Recorder, number: u32, name: &str, place: &str) {
    let folder = recorder.folder.path();
    let about = folder.join(format!("sys/class/video4linux/video{number}"));
    std::fs::create_dir_all(&about).unwrap();
    std::fs::create_dir_all(folder.join("udev/data")).unwrap();
    for (file, words) in [("name", name), ("index", "0"), ("dev", &format!("81:{number}"))] {
        std::fs::write(about.join(file), words).unwrap();
    }
    let told = format!("E:ID_PATH=usb-0:{place}:1.0\nE:ID_V4L_CAPABILITIES=:capture:\n");
    std::fs::write(folder.join(format!("udev/data/c81:{number}")), told).unwrap();
}

/// How a recorder's camera behaves, in words of the shell.
fn sees(recorder: &Recorder, instead: &str) {
    let folder = recorder.folder.path();
    plugs_in(recorder, 0, "Lab Camera: Lab Camera", "1");
    plugs_in(recorder, 2, "Second Camera", "2");
    let program = folder.join("tools/ffmpeg");
    let encodes = std::fs::read_to_string(&program).unwrap();
    let encodes = encodes.split_once("\n#encodes\n").map_or_else(
        || encodes.trim_start_matches("#!/bin/sh\n").to_owned(),
        |(_, encodes)| encodes.to_owned(),
    );
    write_program(
        &program,
        &format!("{}\n#encodes\n{encodes}", READS.replace("INSTEAD", instead)),
    );
}

/// A recorder with a camera and an FFmpeg that encodes, or with a stand-in
/// for that.
fn with_a_camera(encodes: Option<&str>) -> Option<Recorder> {
    if !installed(&["ffmpeg", "ffprobe"]) {
        return None;
    }
    let recorder = match encodes {
        Some(script) => Recorder::start(SCENE, Some(script)),
        None => Recorder::on_the_cpu(SCENE)?,
    };
    sees(&recorder, "");
    Some(recorder)
}

fn asks(recorder: &Recorder, stage: Stage) -> Result<Mirror, Reply> {
    let stream = UnixStream::connect(recorder.folder.path().join("surface")).unwrap();
    stream.set_read_timeout(Some(WAIT)).unwrap();
    let request = Request::Camera {
        camera: CAMERA.into(),
        stage,
        shown: PLACE,
    };
    write_json_line(&mut &stream, &request).unwrap();
    let mut stream = BufReader::new(stream);
    let line = read_buffered_bounded_bytes(&mut stream, MAX_LINE, false).unwrap();
    match serde_json::from_slice(&line).unwrap() {
        Reply::Changed => Ok(Mirror { stream, draws: true }),
        other => Err(other),
    }
}

fn before(target: Target) -> Stage {
    Stage::Before { target, pointer: true }
}

fn is_open(recorder: &Recorder) -> bool {
    films(recorder.folder.path())
}

/// Locks, and waits until the camera is told to close, which is to wait for
/// nothing else that the recorder does. How long the kernel then takes to end a
/// program that holds much memory is not the recorder's. Returns how long the
/// recorder took.
fn lock_closes_the_camera(recorder: &Recorder) -> Duration {
    let started = std::fs::read_to_string(recorder.folder.path().join("tools/camera.pids")).unwrap();
    let status = format!("/proc/{}/status", started.lines().last().unwrap());
    let locked = Instant::now();
    recorder.fulcrum.tell(Do::Lock);
    wait_for("the camera is left open", || {
        !std::fs::read_to_string(&status).is_ok_and(|status| status.contains("VmRSS"))
    });
    locked.elapsed()
}

fn wait_for(what: &str, there: impl Fn() -> bool) {
    let until = Instant::now() + WAIT;
    while !there() {
        assert!(Instant::now() < until, "{what}");
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn starts(recorder: &Recorder, target: Target) -> Reply {
    recorder.ask_as_shell(&Request::Start {
        target,
        pointer: true,
        desktop_sound: false,
        microphone: false,
    })
}

fn camera(state: &State) -> Source {
    match state {
        State::Recording { camera, .. } => *camera,
        other => panic!("{other:?}"),
    }
}

fn id(recorder: &Recorder) -> u64 {
    match recorder.status() {
        State::Recording { id, .. } => id,
        other => panic!("{other:?}"),
    }
}

/// A recording that runs, with the camera on.
fn recording(recorder: &Recorder) -> Mirror {
    let mut mirror = asks(recorder, before(display())).unwrap_or_else(|reply| panic!("{reply:?}"));
    mirror.frame();
    assert_eq!(starts(recorder, display()), Reply::Started);
    recorder.until(|state| camera(state) == Source::On);
    mirror.frame();
    assert!(is_open(recorder));
    mirror
}

/// One frame of a video as red, green and blue, from this many seconds in.
fn picture(path: &str, at: f64) -> Vec<[u8; 3]> {
    let output = Command::new("ffmpeg")
        .args(["-v", "error", "-ss", &at.to_string(), "-i", path, "-frames:v", "1"])
        .args(["-f", "rawvideo", "-pix_fmt", "rgb24", "-"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    output.stdout.as_chunks::<3>().0.to_vec()
}

fn near(seen: [u8; 3], wanted: [u8; 3]) -> bool {
    seen.iter().zip(wanted).all(|(seen, wanted)| seen.abs_diff(wanted) < 30)
}

const ORANGE: [u8; 3] = [255, 128, 0];
const VIOLET: [u8; 3] = [128, 0, 255];

/// The bounds of the bubble in a frame 320 pixels wide: its left, top, right
/// and bottom, by the columns and rows that hold its colors.
fn bounds(picture: &[[u8; 3]]) -> Option<[usize; 4]> {
    let spots: Vec<_> = picture
        .iter()
        .enumerate()
        .filter(|(_, pixel)| near(**pixel, ORANGE) || near(**pixel, VIOLET))
        .map(|(at, _)| (at % 320, at / 320))
        .collect();
    Some([
        spots.iter().map(|spot| spot.0).min()?,
        spots.iter().map(|spot| spot.1).min()?,
        spots.iter().map(|spot| spot.0).max()? + 1,
        spots.iter().map(|spot| spot.1).max()? + 1,
    ])
}

#[test]
fn the_person_is_in_the_video_where_the_shell_shows_them_and_mirrored_only_there() {
    let Some(recorder) = with_a_camera(None) else { return };
    let mut mirror = recording(&recorder);
    let shown = mirror.frame();
    let row = &shown[64 * 32 * 4..][..64 * 4];
    let pixel = |at: usize| [row[at * 4 + 2], row[at * 4 + 1], row[at * 4]];
    assert!(near(pixel(8), VIOLET) && near(pixel(56), ORANGE), "it is not mirrored");
    let moved = Shown {
        bubble: Bubble {
            x: 180,
            y: 10,
            side: 80,
            of: [320, 240],
        },
        pixels: 32,
    };
    std::thread::scope(|scope| {
        scope.spawn(|| {
            std::thread::sleep(Duration::from_millis(1500));
            mirror.moves(&moved);
            mirror.until(|seen| *seen == Seen::Frame { side: 32 });
            mirror.drain();
        });
        std::thread::sleep(Duration::from_millis(3500));
        let file = saved(recorder.ask_as_shell(&Request::Stop { id: None }));
        assert!(!is_open(&recorder));
        let long = probe(&file.path)["nb_read_frames"].parse::<f64>().unwrap() / 60.0;
        let mut places = Vec::new();
        for part in 1..=8 {
            let picture = picture(&file.path, long * f64::from(part) / 9.0);
            let found = bounds(&picture).expect("there is no bubble");
            let is_at = |bubble: &Bubble| {
                let Bubble { x, y, side, .. } = *bubble;
                let wanted = [x, y, x + side, y + side].map(|edge| edge as usize);
                found
                    .iter()
                    .zip(wanted)
                    .all(|(found, wanted)| found.abs_diff(wanted) <= 4)
            };
            let place = [PLACE.bubble, moved.bubble].iter().position(is_at);
            let place = place.unwrap_or_else(|| panic!("{found:?} is where nobody put it, in part {part}"));
            places.push(place);
            let [left, top, right, bottom] = found;
            let (middle, side) = (usize::midpoint(top, bottom) * 320 + left, right - left);
            assert!(near(picture[middle + side / 4], ORANGE), "the video is mirrored");
            assert!(near(picture[middle + side / 4 * 3], VIOLET));
            assert!(!near(picture[top * 320 + left + 2], ORANGE), "it is not round");
        }
        assert!(places.is_sorted() && places[0] == 0 && places[7] == 1, "{places:?}");
    });
}

#[test]
fn a_countdown_that_is_cancelled_or_whose_shell_dies_lets_go_of_the_camera() {
    let Some(recorder) = with_a_camera(Some(STUB)) else {
        return;
    };
    let mut mirror = asks(&recorder, before(window())).unwrap_or_else(|reply| panic!("{reply:?}"));
    mirror.frame();
    assert!(is_open(&recorder));
    assert_eq!(recorder.status(), State::Idle);
    mirror.off();
    assert!(!is_open(&recorder));
    let ended = || recorder.fulcrum.seen().session_ended;
    wait_for("the session of a cancelled countdown goes on", ended);
    let mut mirror = asks(&recorder, before(display())).unwrap_or_else(|reply| panic!("{reply:?}"));
    mirror.frame();
    assert!(!ended());
    drop(mirror);
    wait_for("it stays open for a shell that is gone", || !is_open(&recorder));
    wait_for("the session goes on for a shell that is gone", ended);
    assert_eq!(starts(&recorder, display()), Reply::Started);
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(camera(&recorder.status()), Source::Off);
    assert!(!is_open(&recorder));
    saved(recorder.ask(&Request::Stop { id: None }));
}

/// A camera that gives one frame, and is long to close: the kernel frees the
/// memory of a program that is killed before it closes its files.
const SLOW_TO_CLOSE: &str = r#"mkfifo "$here/never" 2>/dev/null
exec env LC_ALL=C awk 'BEGIN {
    held = "................"; while (length(held) < 200000000) held = held held
    for (row = 0; row < 720; row++) printf "%s", substr(held, 1, 2880)
    fflush(); getline line < ARGV[1]
}' "$here/never""#;

#[test]
fn a_lock_in_the_countdown_lets_go_of_the_camera_before_the_lock_screen_shows() {
    let Some(recorder) = with_a_camera(Some(STUB)) else {
        return;
    };
    sees(&recorder, SLOW_TO_CLOSE);
    let mut took = Vec::new();
    for sessions in 1..=3 {
        let mut mirror = asks(&recorder, before(display())).unwrap_or_else(|reply| panic!("{reply:?}"));
        mirror.frame();
        assert!(is_open(&recorder));
        assert_eq!(recorder.fulcrum.seen().sessions, sessions);
        took.push(lock_closes_the_camera(&recorder));
        mirror.drain();
        assert!(!is_open(&recorder));
        wait_for("the session goes on", || recorder.fulcrum.seen().session_ended);
        assert!(
            !recorder.fulcrum.seen().heard_to_the_end,
            "it is open behind the lock screen"
        );
        recorder.fulcrum.tell(Do::Unlock);
    }
    assert!(took.iter().any(|took| *took < LOCK_SCREEN_HELD_WITHIN), "{took:?}");
}

#[test]
fn a_lock_in_a_recording_lets_go_of_the_camera_before_the_lock_screen_shows() {
    let Some(recorder) = with_a_camera(None) else { return };
    let mut follower = recorder.follow();
    let mut mirror = recording(&recorder);
    recorder.fulcrum.tell(Do::Lock);
    wait_for("the session goes on", || recorder.fulcrum.seen().session_ended);
    assert!(!recorder.fulcrum.seen().heard_to_the_end && !is_open(&recorder));
    mirror.drain();
    assert_eq!(follower.until_saved().ending, Ending::Locked);
}

#[test]
fn a_countdown_that_is_skipped_at_once_still_has_the_camera() {
    let Some(recorder) = with_a_camera(Some(STUB)) else {
        return;
    };
    for wait in [0, 1, 3, 8, 20, 60] {
        std::thread::scope(|scope| {
            let mirror = scope.spawn(|| {
                let asked = Instant::now();
                let mirror = asks(&recorder, before(display()));
                assert!(
                    asked.elapsed() < Duration::from_millis(1_900),
                    "{:?} after {wait} ms",
                    asked.elapsed()
                );
                mirror
            });
            std::thread::sleep(Duration::from_millis(wait));
            assert_eq!(starts(&recorder, display()), Reply::Started, "after {wait} ms");
            let mut mirror = mirror
                .join()
                .unwrap()
                .unwrap_or_else(|reply| panic!("{reply:?} after {wait} ms"));
            mirror.frame();
            recorder.until(|state| camera(state) == Source::On);
            saved(recorder.ask_as_shell(&Request::Stop { id: None }));
            assert!(!is_open(&recorder), "after {wait} ms");
            mirror.drain();
        });
        wait_for("a session outlives its recording", || {
            recorder.fulcrum.seen().session_ended
        });
    }
}

#[test]
fn a_camera_asked_for_once_its_recording_runs_waits_for_nothing() {
    let Some(recorder) = with_a_camera(Some(STUB)) else {
        return;
    };
    assert_eq!(starts(&recorder, display()), Reply::Started);
    let sessions = recorder.fulcrum.seen().sessions;
    let asked = Instant::now();
    let mut mirror = asks(&recorder, before(display())).unwrap_or_else(|reply| panic!("{reply:?}"));
    assert!(asked.elapsed() < Duration::from_millis(1_900), "{:?}", asked.elapsed());
    mirror.frame();
    saved(recorder.ask_as_shell(&Request::Stop { id: None }));
    mirror.drain();
    assert_eq!(recorder.fulcrum.seen().sessions, sessions);
}

#[test]
fn a_lock_while_the_microphone_is_looked_for_lets_go_of_the_camera_first() {
    let Some(recorder) = with_a_camera(Some(STUB)) else {
        return;
    };
    recorder.hears(&["microphone"]);
    recorder.takes_to_name_the_microphone("1.5");
    sees(&recorder, SLOW_TO_CLOSE);
    let mut mirror = asks(&recorder, before(display())).unwrap_or_else(|reply| panic!("{reply:?}"));
    mirror.frame();
    std::thread::scope(|scope| {
        let start = scope.spawn(|| {
            recorder.ask_as_shell(&Request::Start {
                target: display(),
                pointer: true,
                desktop_sound: false,
                microphone: true,
            })
        });
        let tools = recorder.folder.path().join("tools");
        wait_for("nobody asks which microphone it is", || tools.join("asked").exists());
        lock_closes_the_camera(&recorder);
        assert!(!tools.join("answered").exists(), "the camera waits for it");
        wait_for("the session goes on", || recorder.fulcrum.seen().session_ended);
        assert!(!recorder.fulcrum.seen().heard_to_the_end && !is_open(&recorder));
        mirror.drain();
        assert_eq!(refusal(start.join().unwrap()), Refusal::Locked);
        assert_eq!(recorder.status(), State::Idle);
        assert!(!is_open(&recorder), "it is on again behind the lock screen");
    });
}

#[test]
fn a_pause_lets_go_of_the_camera_and_a_resume_opens_it_again() {
    let Some(recorder) = with_a_camera(Some(STUB)) else {
        return;
    };
    let mut mirror = recording(&recorder);
    for _ in 0..3 {
        assert_eq!(recorder.ask(&Request::Pause { id: None }), Reply::Changed);
        assert!(!is_open(&recorder));
        mirror.until(|seen| *seen == Seen::Resting);
        std::thread::sleep(Duration::from_millis(150));
        assert!(!is_open(&recorder), "it opens in a pause");
        assert_eq!(camera(&recorder.status()), Source::On);
        assert_eq!(recorder.ask(&Request::Resume { id: None }), Reply::Changed);
        mirror.frame();
        assert!(is_open(&recorder));
    }
    saved(recorder.ask(&Request::Stop { id: None }));
    assert!(!is_open(&recorder));
}

#[test]
fn the_switch_opens_the_camera_in_a_recording_and_lets_go_of_it() {
    let Some(recorder) = with_a_camera(Some(STUB)) else {
        return;
    };
    assert_eq!(recorder.begin(display()), Reply::Started);
    let during = Stage::During { id: id(&recorder) };
    for _ in 0..3 {
        let mut mirror = asks(&recorder, during.clone()).unwrap_or_else(|reply| panic!("{reply:?}"));
        mirror.frame();
        recorder.until(|state| camera(state) == Source::On);
        mirror.off();
        assert!(!is_open(&recorder));
        recorder.until(|state| camera(state) == Source::Off);
    }
    assert_eq!(recorder.ask(&Request::Pause { id: None }), Reply::Changed);
    let mut mirror = asks(&recorder, during).unwrap_or_else(|reply| panic!("{reply:?}"));
    mirror.until(|seen| *seen == Seen::Resting);
    assert!(!is_open(&recorder), "it opens in a pause");
    assert_eq!(recorder.ask(&Request::Resume { id: None }), Reply::Changed);
    mirror.frame();
    assert_eq!(recorder.ask_as_shell(&Request::Discard { id: None }), Reply::Discarded);
    assert!(!is_open(&recorder));
    let gone = asks(&recorder, Stage::During { id: 1 }).err().unwrap();
    assert_eq!(refusal(gone), Refusal::NotRecording);
}

#[test]
fn a_camera_that_goes_is_lost_until_it_is_turned_on_again_and_the_recording_goes_on() {
    let Some(recorder) = with_a_camera(Some(STUB)) else {
        return;
    };
    let mut mirror = recording(&recorder);
    for ends in ["exit 0", "exit 1"] {
        sees(&recorder, ends);
        assert!(
            Command::new("pkill")
                .args([
                    "-KILL",
                    "-f",
                    &format!("title={}", recorder.folder.path().join("tools/camera").display())
                ])
                .status()
                .unwrap()
                .success()
        );
        mirror.until(|seen| *seen == Seen::Lost);
        recorder.until(|state| camera(state) == Source::Lost);
        assert!(!is_open(&recorder));
        let tries = || std::fs::read_to_string(recorder.folder.path().join("tools/heard-camera")).unwrap();
        let before = tries();
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(tries(), before, "it is tried again by itself");
        sees(&recorder, "");
        mirror.off();
        mirror = asks(&recorder, Stage::During { id: id(&recorder) }).unwrap_or_else(|reply| panic!("{reply:?}"));
        mirror.frame();
        recorder.until(|state| camera(state) == Source::On);
    }
    assert_eq!(
        saved(recorder.ask_as_shell(&Request::Stop { id: None })).ending,
        Ending::Stopped
    );
}

#[test]
fn a_camera_with_no_compressed_frames_is_asked_for_plain_ones_and_one_in_use_is_not() {
    let Some(recorder) = with_a_camera(Some(STUB)) else {
        return;
    };
    let tries = || std::fs::read_to_string(recorder.folder.path().join("tools/heard-camera")).unwrap_or_default();
    sees(&recorder, "case \"$*\" in *mjpeg*) exit 1 ;; esac");
    let mut mirror = recording(&recorder);
    assert_eq!(tries().lines().count(), 2, "{}", tries());
    assert_eq!(recorder.ask(&Request::Pause { id: None }), Reply::Changed);
    mirror.until(|seen| *seen == Seen::Resting);
    assert_eq!(recorder.ask(&Request::Resume { id: None }), Reply::Changed);
    mirror.frame();
    assert_eq!(tries().lines().count(), 3, "it forgets what works: {}", tries());
    saved(recorder.ask(&Request::Stop { id: None }));
    sees(
        &recorder,
        "echo 'Error opening input: Device or resource busy' >&2; exit 240",
    );
    let mut mirror = asks(&recorder, before(display())).unwrap_or_else(|reply| panic!("{reply:?}"));
    mirror.until(|seen| *seen == Seen::Lost);
    assert_eq!(tries().lines().count(), 4, "{}", tries());
    assert_eq!(starts(&recorder, display()), Reply::Started);
    recorder.until(|state| camera(state) == Source::Lost);
    saved(recorder.ask(&Request::Stop { id: None }));
}

/// Records for a second with a camera that gives one frame at the most. Returns
/// how long the start and the stop took, and whether the recorder ever said that
/// the camera is lost.
fn records_beside_a_camera(recorder: &Recorder, gives: bool) -> (Duration, Duration, bool) {
    let mut mirror = asks(recorder, before(display())).unwrap_or_else(|reply| panic!("{reply:?}"));
    if gives {
        mirror.frame();
    }
    let before = Instant::now();
    assert_eq!(starts(recorder, display()), Reply::Started);
    let start = before.elapsed();
    let started = Instant::now();
    std::thread::sleep(Duration::from_secs(1));
    let ran = started.elapsed().as_secs_f64();
    let asked = Instant::now();
    saved(recorder.ask_as_shell(&Request::Stop { id: None }));
    let stop = asked.elapsed();
    let most = before.elapsed().as_secs_f64();
    let bytes = std::fs::metadata(recorder.folder.path().join("tools/frames"))
        .unwrap()
        .len();
    let frames = bytes as f64 / f64::from(320 * 240 * 3 / 2);
    assert!(
        frames >= ran * 60.0 - 25.0 && frames <= most * 60.0 + 2.0,
        "{frames} frames in {ran} to {most} s"
    );
    (start, stop, mirror.drain())
}

#[test]
fn a_camera_that_stalls_or_breaks_off_or_never_comes_holds_up_neither_the_video_nor_the_stop() {
    const IN_TIME: Duration = Duration::from_millis(2_500);
    let one = "head -c 2073600 /dev/zero;";
    for (instead, gives, stays) in [
        (format!("{one} exec sleep 60"), true, true),
        (format!("{one} head -c 1000 /dev/zero; exec sleep 60"), true, true),
        ("exec sleep 60".to_owned(), false, true),
        ("head -c 1000 /dev/zero; exit 0".to_owned(), false, false),
    ] {
        let Some(recorder) = with_a_camera(Some(STUB)) else {
            return;
        };
        sees(&recorder, &instead);
        let mut held_up = Vec::new();
        loop {
            let run = records_beside_a_camera(&recorder, gives);
            let (start, stop, lost) = run;
            if start < IN_TIME && stop < IN_TIME && !(stays && lost) {
                break;
            }
            held_up.push(run);
            assert!(held_up.len() < 3, "{instead}: {held_up:?}");
        }
    }
}

#[test]
fn a_camera_that_gives_nothing_more_is_lost_and_closed() {
    let Some(recorder) = with_a_camera(Some(STUB)) else {
        return;
    };
    let holder = recorder.folder.path().join("tools/holder");
    sees(
        &recorder,
        &format!(
            "head -c 2073600 /dev/zero; echo $$ > {}; exec sleep 60",
            holder.display()
        ),
    );
    let asked = Instant::now();
    let mut mirror = recording_that_stalls(&recorder);
    mirror.until(|seen| *seen == Seen::Lost);
    assert!(asked.elapsed() >= Duration::from_secs(2), "{:?}", asked.elapsed());
    let process = std::fs::read_to_string(holder).unwrap();
    assert!(!Path::new("/proc").join(process.trim()).exists(), "it is still open");
    saved(recorder.ask(&Request::Stop { id: None }));
}

fn recording_that_stalls(recorder: &Recorder) -> Mirror {
    let mut mirror = asks(recorder, before(display())).unwrap_or_else(|reply| panic!("{reply:?}"));
    mirror.frame();
    assert_eq!(starts(recorder, display()), Reply::Started);
    mirror
}

#[test]
fn a_shell_that_takes_no_frames_loses_the_camera() {
    let Some(recorder) = with_a_camera(Some(STUB)) else {
        return;
    };
    let mut mirror = recording(&recorder);
    mirror.moves(&Shown { pixels: 720, ..PLACE });
    wait_for("it stays open with nothing shown", || !is_open(&recorder));
    recorder.until(|state| camera(state) == Source::Lost);
    mirror.until(|seen| *seen == Seen::Lost);
    mirror.off();
    recorder.until(|state| camera(state) == Source::Off);
    saved(recorder.ask(&Request::Stop { id: None }));
}

#[test]
fn an_encoder_that_dies_leaves_no_camera_open_while_the_file_is_finished() {
    let script = "case \"$*\" in *\"-c:v copy\"*) exec sleep 3 ;; *h264_nvenc*|*h264_vaapi*) exit 1 ;; esac\n\
        printf '\\000\\000\\000\\010ftyp\\000\\000\\000\\010moov\\000\\000\\000\\010moof\\000\\000\\000\\010mdat'\n\
        head -c 15000000 > /dev/null; exit 1\n";
    let Some(recorder) = with_a_camera(Some(script)) else {
        return;
    };
    let _mirror = recording(&recorder);
    recorder.until(|state| *state == State::Saving);
    assert!(!is_open(&recorder) && !recorder.fulcrum.seen().heard_to_the_end);
    recorder.until(|state| *state == State::Idle);
}

#[test]
fn another_way_to_encode_keeps_the_camera() {
    let head = "printf '\\000\\000\\000\\010ftyp\\000\\000\\000\\010moov'";
    let script = STUB.replace(
        "exit 1 ;;\nesac",
        &format!("{head}; head -c 9000000 > /dev/null; exit 1 ;;\nesac"),
    );
    let Some(recorder) = with_a_camera(Some(&script)) else {
        return;
    };
    let mut mirror = recording(&recorder);
    mirror.until(is_opening);
    mirror.frame();
    std::thread::scope(|scope| {
        scope.spawn(|| mirror.drain());
        let encodes = recorder.folder.path().join("tools/frames");
        wait_for("no encoder is left", || {
            encodes.metadata().is_ok_and(|file| file.len() > 1 << 20)
        });
        assert_eq!(camera(&recorder.status()), Source::On);
        assert!(is_open(&recorder) && !recorder.fulcrum.seen().heard_to_the_end);
        saved(recorder.ask_as_shell(&Request::Stop { id: None }));
        assert!(!is_open(&recorder));
    });
}

#[test]
fn a_camera_goes_with_a_recorder_that_is_killed_or_told_to_end() {
    for signal in [Signal::SIGKILL, Signal::SIGTERM] {
        for runs in [false, true] {
            let Some(mut recorder) = with_a_camera(Some(STUB)) else {
                return;
            };
            let mirror = if runs {
                recording(&recorder)
            } else {
                let mut mirror = asks(&recorder, before(display())).unwrap_or_else(|reply| panic!("{reply:?}"));
                mirror.frame();
                mirror
            };
            assert!(is_open(&recorder));
            if signal == Signal::SIGKILL {
                recorder.signal(signal);
                wait_for("it stays open", || !is_open(&recorder));
            } else {
                kill(Pid::from_raw(recorder.child.id() as i32), signal).unwrap();
                recorder.child.wait().unwrap();
                assert!(!is_open(&recorder), "{runs}");
            }
            drop(mirror);
        }
    }
}

#[test]
fn a_camera_that_gives_nothing_goes_with_a_killed_recorder() {
    let Some(mut recorder) = with_a_camera(Some(STUB)) else {
        return;
    };
    sees(&recorder, "exec sleep 60");
    let mut mirror = asks(&recorder, before(display())).unwrap_or_else(|reply| panic!("{reply:?}"));
    mirror.until(is_opening);
    wait_for("it never opens", || is_open(&recorder));
    recorder.signal(Signal::SIGKILL);
    wait_for("it stays open", || !is_open(&recorder));
}

#[test]
fn only_the_shell_can_turn_the_camera_on_or_have_it_in_a_recording() {
    let Some(recorder) = with_a_camera(Some(STUB)) else {
        return;
    };
    let request = |stage| Request::Camera {
        camera: CAMERA.into(),
        stage,
        shown: PLACE,
    };
    for request in [Request::Cameras, request(before(display()))] {
        assert_eq!(refusal(recorder.ask(&request)), Refusal::BadRequest);
    }
    sees(&recorder, SLOW_TO_CLOSE);
    let mut mirror = asks(&recorder, before(display())).unwrap_or_else(|reply| panic!("{reply:?}"));
    mirror.frame();
    assert_eq!(recorder.begin(window()), Reply::Started);
    assert!(
        !recorder.fulcrum.seen().heard_to_the_end,
        "a lock would not wait for it"
    );
    assert!(!is_open(&recorder), "another's recording takes the shell's camera");
    mirror.drain();
    assert_eq!(camera(&recorder.status()), Source::Off);
    let during = request(Stage::During { id: id(&recorder) });
    assert_eq!(refusal(recorder.ask(&during)), Refusal::BadRequest);
    let count = asks(&recorder, before(window())).err().unwrap();
    assert_eq!(refusal(count), Refusal::AlreadyRecording);
    saved(recorder.ask(&Request::Stop { id: None }));
    assert!(!is_open(&recorder));
}

#[test]
fn a_threads_recording_never_has_the_camera_and_the_persons_has_it_again_after() {
    let Some(recorder) = with_a_camera(None) else { return };
    let mut begun = recorder.begins_for_thread(allowed());
    let during = Stage::During { id: id(&recorder) };
    for stage in [during, before(display()), before(window())] {
        let refused = asks(&recorder, stage.clone()).err();
        assert_eq!(refused.map(refusal), Some(Refusal::ForThread), "{stage:?}");
        assert!(!is_open(&recorder), "{stage:?}");
    }
    assert_eq!(camera(&recorder.status()), Source::Off);
    std::thread::sleep(Duration::from_millis(500));

    assert_eq!(starts(&recorder, display()), Reply::Started);
    let made = begun.made();
    assert_eq!(made.ending, Ending::PersonStopped);
    assert_eq!(bounds(&picture(&made.path, 0.3)), None, "the person is in it");
    let during = Stage::During { id: id(&recorder) };
    let mut mirror = asks(&recorder, during).unwrap_or_else(|reply| panic!("{reply:?}"));
    mirror.frame();
    recorder.until(|state| camera(state) == Source::On);
    let mirror = mirror.hears_on();
    saved(recorder.ask(&Request::Stop { id: None }));
    mirror.off();
}

#[test]
fn no_threads_recording_begins_while_the_person_sees_themselves_before_theirs() {
    let Some(recorder) = with_a_camera(Some(STUB)) else {
        return;
    };
    recorder.has_thread(THREAD);
    recorder.fulcrum.allows(TICKET, allowed());
    let mut mirror = asks(&recorder, before(display())).unwrap_or_else(|reply| panic!("{reply:?}"));
    mirror.frame();
    let asked = recorder.ask(&Request::Prepare { microphone: false });
    assert_eq!(refusal(asked), Refusal::AlreadyRecording);
    let refused = recorder.start_for_thread(TICKET).next();
    assert_eq!(refusal(refused), Refusal::AlreadyRecording);
    mirror.frame();
    assert!(is_open(&recorder), "it takes the person's camera");
    mirror.off();
    wait_for("the session goes on", || recorder.fulcrum.seen().session_ended);
    let mut begun = recorder.start_for_thread(TICKET);
    assert!(matches!(begun.next(), Reply::Began { .. }), "the ticket is used up");
    recorder.stop_for_thread(TICKET);
    begun.made();
}

#[test]
fn in_every_order_a_camera_and_a_threads_recording_never_begin_together() {
    let Some(recorder) = with_a_camera(Some(STUB)) else {
        return;
    };
    recorder.has_thread(THREAD);
    let (seen, recorded) = (AtomicBool::new(false), AtomicBool::new(false));
    for step in 0..24 {
        recorder.fulcrum.allows(TICKET, allowed());
        let wait = Duration::from_millis(step % 12 * 6);
        let camera_first = step % 2 == 0;
        let (mirror, mut begun) = std::thread::scope(|scope| {
            let camera = scope.spawn(|| {
                std::thread::sleep(if camera_first { Duration::ZERO } else { wait });
                asks(&recorder, before(display()))
            });
            std::thread::sleep(if camera_first { wait } else { Duration::ZERO });
            let mut begun = recorder.start_for_thread(TICKET);
            let first = begun.next();
            (
                camera.join().unwrap(),
                matches!(first, Reply::Began { .. }).then_some(begun),
            )
        });
        assert!(mirror.is_err() || begun.is_none(), "both began, step {step}");
        if let Some(begun) = &mut begun {
            assert!(!is_open(&recorder), "step {step}");
            recorded.store(true, Ordering::Relaxed);
            recorder.stop_for_thread(TICKET);
            begun.made();
        }
        if let Ok(mirror) = mirror {
            seen.store(true, Ordering::Relaxed);
            mirror.off();
        }
    }
    assert!(seen.into_inner() && recorded.into_inner(), "one of them never began");
}

#[test]
fn the_shell_is_told_which_cameras_there_are_and_none_is_opened_for_it() {
    let Some(recorder) = with_a_camera(Some(STUB)) else {
        return;
    };
    let listed = |id: &str, name: &str| Camera {
        id: id.into(),
        name: name.into(),
    };
    assert_eq!(
        recorder.ask_as_shell(&Request::Cameras),
        Reply::Cameras {
            cameras: vec![listed(CAMERA, "Lab Camera"), listed("usb-0:2:1.0-0", "Second Camera")]
        }
    );
    assert!(!recorder.folder.path().join("tools/heard-camera").exists());
    std::fs::remove_dir_all(recorder.folder.path().join("sys")).unwrap();
    assert_eq!(
        recorder.ask_as_shell(&Request::Cameras),
        Reply::Cameras { cameras: Vec::new() }
    );
    let gone = asks(&recorder, before(display())).err().unwrap();
    assert_eq!(refusal(gone), Refusal::NoTarget);
}

#[test]
fn whoever_asks_second_for_the_camera_to_close_is_answered_no_sooner() {
    let Some(recorder) = with_a_camera(Some(STUB)) else {
        return;
    };
    assert_eq!(recorder.begin(display()), Reply::Started);
    let during = Stage::During { id: id(&recorder) };
    sees(&recorder, SLOW_TO_CLOSE);
    for round in 0..12_u32 {
        let mut mirror = asks(&recorder, during.clone()).unwrap_or_else(|reply| panic!("{reply:?}"));
        mirror.frame();
        std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(Duration::from_micros(u64::from(round) * 2000));
                mirror.off();
                assert!(!is_open(&recorder), "it is off and open in round {round}");
            });
            assert_eq!(recorder.ask(&Request::Pause { id: None }), Reply::Changed);
            assert!(!is_open(&recorder), "it is paused and open in round {round}");
        });
        assert_eq!(recorder.ask(&Request::Resume { id: None }), Reply::Changed);
    }
    saved(recorder.ask(&Request::Stop { id: None }));
}

/// Everything that can be done to a camera while a recording runs, in an
/// order that a number gives.
#[test]
fn in_every_order_the_camera_is_closed_once_what_closes_it_is_answered() {
    let Some(recorder) = with_a_camera(Some(STUB)) else {
        return;
    };
    let mut seed = 0x2545_f491_u32;
    let mut next = |below: u32| {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed % below
    };
    let mut opened = 0;
    for round in 0..4 {
        assert_eq!(recorder.begin(display()), Reply::Started);
        let during = Stage::During { id: id(&recorder) };
        let (mut mirror, mut paused) = (None, false);
        let mut done = Vec::new();
        for _ in 0..25 {
            let act = next(4);
            done.push(act);
            match act {
                0 => {
                    assert_eq!(recorder.ask(&Request::Pause { id: None }), Reply::Changed);
                    paused = true;
                }
                1 => {
                    assert_eq!(recorder.ask(&Request::Resume { id: None }), Reply::Changed);
                    paused = false;
                }
                2 => {
                    let asked = asks(&recorder, during.clone()).unwrap_or_else(|reply| panic!("{reply:?}"));
                    mirror = Some(asked.hears_on());
                }
                _ => {
                    if let Some(mirror) = mirror.take() {
                        mirror.off();
                    }
                }
            }
            if paused || mirror.is_none() {
                assert!(!is_open(&recorder), "round {round}: {done:?}");
            }
            std::thread::sleep(Duration::from_millis(u64::from(next(80))));
            if paused || mirror.is_none() {
                assert!(!is_open(&recorder), "later in round {round}: {done:?}");
            }
            opened += usize::from(is_open(&recorder));
        }
        let end = if round % 2 == 0 {
            Request::Stop { id: None }
        } else {
            Request::Discard { id: None }
        };
        recorder.ask(&end);
        assert!(!is_open(&recorder), "the end of round {round}: {done:?}");
    }
    assert!(opened >= 5, "a camera was open {opened} times");
}

#[test]
fn a_resume_says_that_the_camera_opens_before_it_gives_anything() {
    let Some(recorder) = with_a_camera(Some(STUB)) else {
        return;
    };
    let mut mirror = recording(&recorder);
    assert_eq!(recorder.ask(&Request::Pause { id: None }), Reply::Changed);
    mirror.until(|seen| *seen == Seen::Resting);
    sees(&recorder, "exec sleep 60");
    assert_eq!(recorder.ask(&Request::Resume { id: None }), Reply::Changed);
    assert!(mirror.next().is_some_and(|(seen, _)| is_opening(&seen)));
    wait_for("it never opens", || is_open(&recorder));
    saved(recorder.ask(&Request::Stop { id: None }));
}

#[test]
fn a_camera_that_is_slow_to_close_rests_only_once_it_is_closed() {
    let Some(recorder) = with_a_camera(Some(STUB)) else {
        return;
    };
    sees(&recorder, SLOW_TO_CLOSE);
    let mut mirror = recording_that_stalls(&recorder);
    for round in 0..4 {
        std::thread::scope(|scope| {
            scope.spawn(|| assert_eq!(recorder.ask(&Request::Pause { id: None }), Reply::Changed));
            mirror.until(|seen| *seen == Seen::Resting);
            assert!(!is_open(&recorder), "it rests and is open in round {round}");
        });
        assert_eq!(recorder.ask(&Request::Resume { id: None }), Reply::Changed);
        mirror.frame();
    }
    saved(recorder.ask(&Request::Stop { id: None }));
}

#[test]
fn a_camera_unplugged_in_a_pause_is_lost_and_whatever_got_its_node_is_not_opened() {
    let Some(recorder) = with_a_camera(Some(STUB)) else {
        return;
    };
    let heard = recorder.folder.path().join("tools/heard-camera");
    let tries = || std::fs::read_to_string(&heard).unwrap();
    for gone in [false, true] {
        let mut mirror = recording(&recorder);
        assert_eq!(recorder.ask(&Request::Pause { id: None }), Reply::Changed);
        mirror.until(|seen| *seen == Seen::Resting);
        let before = tries().lines().count();
        plugs_in(&recorder, 0, "Hall Camera", "3");
        if !gone {
            plugs_in(&recorder, 5, "Lab Camera", "1");
        }
        assert_eq!(recorder.ask(&Request::Resume { id: None }), Reply::Changed);
        if gone {
            mirror.until(|seen| *seen == Seen::Lost);
            recorder.until(|state| camera(state) == Source::Lost);
            assert_eq!(tries().lines().count(), before, "another camera was opened");
        } else {
            mirror.frame();
            let last = tries().lines().last().unwrap().to_owned();
            assert!(last.contains("/dev/video5 "), "{last}");
        }
        saved(recorder.ask(&Request::Stop { id: None }));
        std::fs::remove_dir_all(recorder.folder.path().join("sys/class/video4linux/video5"))
            .unwrap_or_else(|error| assert!(gone, "{error}"));
        plugs_in(&recorder, 0, "Lab Camera", "1");
    }
}

#[test]
fn nobody_can_open_what_the_camera_gives_through_the_program_that_reads_it() {
    let Some(recorder) = with_a_camera(Some(STUB)) else {
        return;
    };
    let mut mirror = asks(&recorder, before(display())).unwrap_or_else(|reply| panic!("{reply:?}"));
    mirror.frame();
    let started = std::fs::read_to_string(recorder.folder.path().join("tools/camera.pids")).unwrap();
    let process = started.lines().last().unwrap();
    let error = std::fs::File::open(format!("/proc/{process}/fd/1")).unwrap_err();
    assert_eq!(error.raw_os_error(), Some(nix::libc::ENXIO), "{error}");
    mirror.off();
}

/// Whether the sign is up that a shell shows for its cameras: from when it asks
/// for one, and from when one opens, until it rests, is lost, or its connection
/// ends.
#[derive(Default)]
struct Sign(Vec<Asked>);

struct Asked {
    stream: UnixStream,
    said: Vec<u8>,
    up: bool,
}

impl Asked {
    /// Take in what the recorder said. False once it hung up.
    fn hear(&mut self, opens: &mut bool) -> bool {
        let mut bytes = [0; 4096];
        let runs = loop {
            match (&self.stream).read(&mut bytes) {
                Ok(0) => break false,
                Ok(some) => self.said.extend_from_slice(&bytes[..some]),
                Err(error) => break error.kind() == std::io::ErrorKind::WouldBlock,
            }
        };
        while let Some(end) = self.said.iter().position(|byte| *byte == b'\n') {
            let seen = serde_json::from_slice::<Seen>(&self.said[..end]).ok();
            let pixels = match seen {
                Some(Seen::Frame { side }) => (side * side * 4) as usize,
                _ => 0,
            };
            if self.said.len() < end + 1 + pixels {
                break;
            }
            self.said.drain(..=end + pixels);
            match seen {
                Some(Seen::Opening { opening }) => {
                    (self.up, *opens) = (true, true);
                    let _ = write_json_line(&mut &self.stream, &Told::Signed { opening });
                }
                Some(Seen::Resting | Seen::Lost) => self.up = false,
                Some(Seen::Frame { .. }) => assert!(self.up, "a frame comes with no sign"),
                None => {}
            }
        }
        runs
    }
}

impl Sign {
    /// Take in what was said. True if a camera was said to open meanwhile.
    fn hear(&mut self) -> bool {
        let mut opens = false;
        self.0.retain_mut(|asked| asked.hear(&mut opens));
        opens
    }

    fn is_up(&self) -> bool {
        self.0.iter().any(|asked| asked.up)
    }
}

/// The one rule: the sign is up from before the camera is opened until after it
/// is closed, whatever is done in which order, and however slow the camera is.
#[test]
fn in_every_order_the_sign_is_up_for_all_the_time_a_slow_camera_is_open() {
    std::thread::scope(|scope| {
        for seed in [0x2545_f491_u32, 0x9e37_79b9, 0x1234_5678, 0x0bad_cafe] {
            scope.spawn(move || keeps_the_sign_up(seed));
        }
    });
}

fn keeps_the_sign_up(mut seed: u32) {
    let Some(recorder) = with_a_camera(Some(STUB)) else {
        return;
    };
    let mut next = |below: u32| {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed % below
    };
    let sign = Mutex::new(Sign::default());
    let over = AtomicBool::new(false);
    let hold = |stage: Stage| {
        let stream = UnixStream::connect(recorder.folder.path().join("surface")).unwrap();
        stream.set_nonblocking(true).unwrap();
        let (request, mut ours) = (
            Request::Camera {
                camera: CAMERA.into(),
                stage,
                shown: Shown { pixels: 8, ..PLACE },
            },
            stream.try_clone().unwrap(),
        );
        sign.lock().unwrap().0.push(Asked {
            stream,
            said: Vec::new(),
            up: true,
        });
        write_json_line(&mut ours, &request).unwrap();
        ours
    };
    let is_down = |what: &str| wait_for(what, || !sign.lock().unwrap().is_up());
    std::thread::scope(|scope| {
        let ends = Over(&over);
        let watch = scope.spawn(|| {
            while !over.load(Ordering::Relaxed) {
                let mut sign = sign.lock().unwrap();
                sign.hear();
                if !sign.is_up() && is_open(&recorder) {
                    assert!(sign.hear(), "the camera is open with no sign of it");
                }
                drop(sign);
                std::thread::sleep(Duration::from_micros(300));
            }
        });
        let mut done = Vec::new();
        for _ in 0..3 {
            let slow = ["0", "0.05", "0.2"].map(|wait| format!("sleep {wait}\n{SLOW_TO_CLOSE}"));
            sees(&recorder, &slow[next(3) as usize]);
            let mut held = (next(2) == 0).then(|| hold(before(display())));
            std::thread::sleep(Duration::from_millis(u64::from(next(300))));
            assert_eq!(starts(&recorder, display()), Reply::Started);
            let during = Stage::During { id: id(&recorder) };
            for _ in 0..10 {
                let act = next(5);
                done.push(act);
                match act {
                    0 => assert_eq!(recorder.ask(&Request::Pause { id: None }), Reply::Changed),
                    1 | 2 => assert_eq!(recorder.ask(&Request::Resume { id: None }), Reply::Changed),
                    3 => {
                        if let Some(before) = held.replace(hold(during.clone())) {
                            let _ = before.shutdown(Shutdown::Write);
                        }
                    }
                    _ => {
                        if let Some(held) = held.take() {
                            held.shutdown(Shutdown::Write).unwrap();
                        }
                    }
                }
                if act == 0 || held.is_none() {
                    is_down("the sign stays up for a camera that is closed");
                }
                std::thread::sleep(Duration::from_millis(u64::from(next(150))));
            }
            assert!(!watch.is_finished(), "after {done:?}");
            recorder.ask(&Request::Stop { id: None });
            is_down("the sign outlives the recording");
        }
        drop(ends);
        assert!(watch.join().is_ok(), "after {done:?}");
    });
}

#[test]
fn a_camera_whose_sign_nobody_draws_is_lost_and_never_opened() {
    let Some(recorder) = with_a_camera(Some(STUB)) else {
        return;
    };
    let tries = || std::fs::read_to_string(recorder.folder.path().join("tools/heard-camera")).unwrap_or_default();
    let mut mirror = recording(&recorder);
    let before = tries();
    assert_eq!(recorder.ask(&Request::Pause { id: None }), Reply::Changed);
    mirror.until(|seen| *seen == Seen::Resting);
    mirror.draws = false;
    let resumed = Instant::now();
    assert_eq!(recorder.ask(&Request::Resume { id: None }), Reply::Changed);
    mirror.until(is_opening);
    mirror.moves(&PLACE);
    mirror.until(|seen| *seen == Seen::Lost);
    assert!(resumed.elapsed() >= Duration::from_secs(1), "{:?}", resumed.elapsed());
    recorder.until(|state| camera(state) == Source::Lost);
    assert_eq!(tries(), before, "it was opened");
    saved(recorder.ask(&Request::Stop { id: None }));
}

#[test]
fn who_asks_is_answered_while_a_start_waits_for_a_camera_to_close() {
    let Some(recorder) = with_a_camera(Some(STUB)) else {
        return;
    };
    sees(&recorder, SLOW_TO_CLOSE);
    let answered = (0..5).any(|_| {
        let mut mirror = asks(&recorder, before(display())).unwrap_or_else(|reply| panic!("{reply:?}"));
        mirror.frame();
        let answered = std::thread::scope(|scope| {
            let start = scope.spawn(|| recorder.begin(window()));
            let mut answered = false;
            while !start.is_finished() {
                let starts = matches!(recorder.status(), State::Starting { .. });
                answered |= starts && is_open(&recorder);
            }
            assert_eq!(start.join().unwrap(), Reply::Started);
            answered
        });
        mirror.drain();
        saved(recorder.ask(&Request::Stop { id: None }));
        answered
    });
    assert!(answered, "nobody is answered until the camera is closed");
}
