// SPDX-License-Identifier: MIT
//! The recorder as a program, with a stand-in for Fulcrum and with FFmpeg or
//! a stand-in for it.

#![expect(clippy::unwrap_used, reason = "integration test helpers")]

mod fulcrum;

use crowbar_ipc::line::{line_exchange_with_timeouts, read_buffered_bounded_bytes, write_json_line};
use crowbar_protocol::recorder::{Ending, Event, MAX_LINE, Refusal, Reply, Request, SOCKET_ENV, Saved, State, Target};
use fulcrum::{DISPLAY, Do, Fulcrum, Scene, Seen, WINDOW};
use nix::sys::signal::{Signal, kill};
use nix::unistd::Pid;
use std::io::BufReader;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const WAIT: Duration = Duration::from_secs(40);
const SCENE: Scene = Scene {
    size: (320, 240),
    changes: Some(Duration::from_millis(20)),
    locked: false,
    turned_away: 0,
    gpu: None,
};
/// An encoder that keeps what it is given beside it, and writes one fragment.
const STUB: &str = r#"here=$(dirname "$0")
case "$*" in
*"-c copy"*) exit 1 ;;
*h264_nvenc*|*h264_vaapi*) echo tried >> "$here/gpu"; exit 1 ;;
esac
printf '\000\000\000\010ftyp\000\000\000\010moov'
cat > "$here/frames"
printf '\000\000\000\010moof\000\000\000\010mdat'
"#;

fn on_path(name: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|folder| folder.join(name))
        .find(|path| path.is_file())
}

fn real_ffmpeg() -> Option<PathBuf> {
    let found = on_path("ffmpeg").filter(|_| on_path("ffprobe").is_some());
    if found.is_none() {
        eprintln!("skipped: ffmpeg and ffprobe are not installed");
    }
    found
}

struct Recorder {
    folder: tempfile::TempDir,
    fulcrum: Fulcrum,
    child: Child,
}

impl Recorder {
    /// Starts the service with `script` as its FFmpeg, or with the real one.
    fn start(scene: Scene, script: Option<&str>) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let fulcrum = Fulcrum::start(folder.path(), scene);
        if let Some(script) = script {
            let tools = folder.path().join("tools");
            std::fs::create_dir(&tools).unwrap();
            let ffmpeg = tools.join("ffmpeg");
            std::fs::write(&ffmpeg, format!("#!/bin/sh\n{script}")).unwrap();
            std::fs::set_permissions(&ffmpeg, PermissionsExt::from_mode(0o755)).unwrap();
        }
        let child = Self::spawn(folder.path(), &fulcrum);
        Self { folder, fulcrum, child }
    }

    /// Starts the service with an FFmpeg that has no GPU to encode with.
    fn on_the_cpu(scene: Scene) -> Option<Self> {
        let ffmpeg = real_ffmpeg()?;
        let script = format!(
            "case \"$*\" in *h264_nvenc*|*h264_vaapi*) exit 1 ;; esac\nexec '{}' \"$@\"\n",
            ffmpeg.display()
        );
        Some(Self::start(scene, Some(&script)))
    }

    fn spawn(folder: &Path, fulcrum: &Fulcrum) -> Child {
        let path = std::env::join_paths(
            [folder.join("tools")]
                .into_iter()
                .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
        )
        .unwrap();
        let child = Command::new(env!("CARGO_BIN_EXE_crowbar-recorder"))
            .arg("--surface-socket")
            .arg(folder.join("surface"))
            .args(["--shell-uid", &crowbar_ipc::current_euid().to_string()])
            .arg("--fulcrum-wayland-socket")
            .arg(&fulcrum.socket)
            .env("HOME", folder)
            .env("PATH", path)
            .env(SOCKET_ENV, folder.join("person/socket"))
            .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent/bus")
            .stdin(Stdio::null())
            .spawn()
            .unwrap();
        let until = Instant::now() + WAIT;
        while UnixStream::connect(folder.join("surface")).is_err() {
            assert!(Instant::now() < until, "the recorder is not listening");
            std::thread::sleep(Duration::from_millis(5));
        }
        child
    }

    fn ask(&self, request: &Request) -> Reply {
        let socket = self.folder.path().join("person/socket");
        line_exchange_with_timeouts(&socket, request, MAX_LINE, WAIT, WAIT).unwrap()
    }

    fn begin(&self, target: Target) -> Reply {
        self.ask(&Request::Start { target, pointer: true })
    }

    fn follow(&self) -> Follower {
        let stream = UnixStream::connect(self.folder.path().join("surface")).unwrap();
        stream.set_read_timeout(Some(WAIT)).unwrap();
        write_json_line(&mut &stream, &Request::Subscribe).unwrap();
        Follower(BufReader::new(stream))
    }

    fn videos(&self) -> PathBuf {
        self.folder.path().join("Videos/Recordings")
    }

    fn files(&self) -> Vec<String> {
        let mut names: Vec<_> = std::fs::read_dir(self.videos())
            .into_iter()
            .flatten()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    fn signal(&mut self, signal: Signal) {
        kill(Pid::from_raw(self.child.id() as i32), signal).unwrap();
        self.child.wait().unwrap();
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct Follower(BufReader<UnixStream>);

impl Follower {
    fn next(&mut self) -> Event {
        serde_json::from_slice(&read_buffered_bounded_bytes(&mut self.0, MAX_LINE, false).unwrap()).unwrap()
    }

    fn until_saved(&mut self) -> Saved {
        loop {
            match self.next() {
                Event::Saved(saved) => return saved,
                Event::Lost { message } => panic!("{message}"),
                Event::State { .. } => {}
            }
        }
    }
}

fn display() -> Target {
    Target::Display { output: DISPLAY.into() }
}

fn window() -> Target {
    Target::Window { id: WINDOW.into() }
}

fn refusal(reply: Reply) -> Refusal {
    match reply {
        Reply::Refused { refusal, message } => {
            assert!(message.ends_with('.'), "{message}");
            refusal
        }
        other => panic!("{other:?}"),
    }
}

fn saved(reply: Reply) -> Saved {
    match reply {
        Reply::Saved(saved) => saved,
        other => panic!("{other:?}"),
    }
}

/// What FFprobe says of the video at `path`, by name.
fn probe(path: &str) -> std::collections::HashMap<String, String> {
    let output = Command::new("ffprobe")
        .args(["-v", "error", "-count_frames", "-select_streams", "v:0"])
        .args([
            "-show_entries",
            "stream:format=duration",
            "-of",
            "default=noprint_wrappers=1",
        ])
        .arg(path)
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .filter_map(|line| line.split_once('='))
        .map(|(name, value)| (name.to_owned(), value.to_owned()))
        .collect()
}

fn index_is_first(path: &str) -> bool {
    let bytes = std::fs::read(path).unwrap();
    let at = |kind: &[u8]| bytes.windows(4).position(|word| word == kind);
    at(b"moov") < at(b"mdat") && at(b"moof").is_none()
}

#[test]
fn a_recording_is_one_at_a_time_and_followed_from_start_to_file() {
    let recorder = Recorder::start(SCENE, Some(STUB));
    let mut follower = recorder.follow();
    assert_eq!(follower.next(), Event::State { status: State::Idle });
    assert_eq!(refusal(recorder.ask(&Request::Stop)), Refusal::NotRecording);
    let region = Target::Region {
        output: DISPLAY.into(),
        x: 1,
        y: 2,
        width: 30,
        height: 40,
    };
    let began = Instant::now();
    let reply = recorder.ask(&Request::Start {
        target: region.clone(),
        pointer: false,
    });
    assert_eq!(reply, Reply::Started);
    assert_eq!(refusal(recorder.begin(display())), Refusal::AlreadyRecording);
    std::thread::sleep(Duration::from_millis(400));
    let Reply::Status {
        status: State::Recording { target, elapsed_ms },
    } = recorder.ask(&Request::Status)
    else {
        panic!("not recording");
    };
    assert_eq!(target, region);
    assert!(
        (400..=began.elapsed().as_millis() as u64).contains(&elapsed_ms),
        "{elapsed_ms}"
    );
    let file = saved(recorder.ask(&Request::Stop));
    assert_eq!(file.ending, Ending::Stopped);
    let states: Vec<_> = std::iter::from_fn(|| match follower.next() {
        Event::State { status: State::Idle } => None,
        event => Some(event),
    })
    .collect();
    let [
        Event::State {
            status: State::Starting { .. },
        },
        Event::State {
            status: State::Recording { .. },
        },
        Event::State { status: State::Saving },
        Event::Saved(told),
    ] = states.as_slice()
    else {
        panic!("{states:?}");
    };
    assert_eq!(*told, file);
    let Seen {
        pointer,
        region,
        window,
        ..
    } = recorder.fulcrum.seen();
    assert_eq!((pointer, region, window), (false, Some([1, 2, 30, 40]), false));
    assert_eq!(recorder.files().len(), 1);
    assert_eq!(recorder.ask(&Request::Status), Reply::Status { status: State::Idle });
}

#[test]
fn a_recording_can_follow_the_last_though_fulcrum_still_holds_its_connection() {
    let recorder = Recorder::start(
        Scene {
            turned_away: 3,
            ..SCENE
        },
        Some(STUB),
    );
    for _ in 0..3 {
        assert_eq!(recorder.begin(display()), Reply::Started);
        saved(recorder.ask(&Request::Stop));
    }
    assert_eq!(recorder.files().len(), 3);
}

#[test]
fn a_still_screen_is_recorded_for_as_long_as_it_stays() {
    let still = Scene { changes: None, ..SCENE };
    let recorder = Recorder::start(still, Some(STUB));
    let before = Instant::now();
    assert_eq!(recorder.begin(display()), Reply::Started);
    let started = Instant::now();
    std::thread::sleep(Duration::from_secs(1));
    let least = started.elapsed();
    saved(recorder.ask(&Request::Stop));
    let most = before.elapsed();
    let bytes = std::fs::metadata(recorder.folder.path().join("tools/frames"))
        .unwrap()
        .len();
    let frame = 320 * 240 * 3 / 2;
    assert_eq!(bytes % frame, 0);
    let frames = (bytes / frame) as f64;
    assert!(
        frames >= least.as_secs_f64() * 60.0 - 2.0 && frames <= most.as_secs_f64() * 60.0 + 1.0,
        "{frames}"
    );
    assert_eq!(recorder.fulcrum.seen().pictures, 1);
}

#[test]
fn what_ends_a_recording_is_told_and_the_file_is_saved() {
    std::thread::scope(|scope| {
        for (target, order, ending) in [
            (display(), Do::Lock, Ending::Locked),
            (window(), Do::Lock, Ending::Locked),
            (window(), Do::CloseWindow, Ending::WindowClosed),
            (display(), Do::RemoveDisplay, Ending::DisplayRemoved),
            (display(), Do::HangUp, Ending::Failed),
        ] {
            scope.spawn(move || {
                let recorder = Recorder::start(SCENE, Some(STUB));
                let mut follower = recorder.follow();
                assert_eq!(recorder.begin(target), Reply::Started);
                recorder.fulcrum.tell(order);
                let file = follower.until_saved();
                assert_eq!(file.ending, ending, "{order:?}");
                assert!(Path::new(&file.path).is_file());
                assert_eq!(recorder.files().len(), 1);
            });
        }
    });
}

#[test]
fn what_cannot_be_recorded_is_refused_and_leaves_no_file() {
    let recorder = Recorder::start(SCENE, Some(STUB));
    for target in [
        Target::Display {
            output: "TEST-2".into(),
        },
        Target::Window { id: "0x2b".into() },
        Target::Region {
            output: DISPLAY.into(),
            x: -1,
            y: 0,
            width: 10,
            height: 10,
        },
    ] {
        assert_eq!(refusal(recorder.begin(target)), Refusal::NoTarget);
    }
    let locked = Recorder::start(Scene { locked: true, ..SCENE }, Some(STUB));
    assert_eq!(refusal(locked.begin(display())), Refusal::Locked);
    let broken = Recorder::start(SCENE, Some("exit 1\n"));
    assert_eq!(refusal(broken.begin(display())), Refusal::Unavailable);
    for recorder in [recorder, locked, broken] {
        assert_eq!(recorder.ask(&Request::Status), Reply::Status { status: State::Idle });
        assert!(recorder.files().is_empty(), "{:?}", recorder.files());
    }
}

#[test]
fn a_request_it_cannot_read_is_refused() {
    let recorder = Recorder::start(SCENE, Some(STUB));
    let socket = recorder.folder.path().join("person/socket");
    let long = "x".repeat(MAX_LINE + 1);
    for request in [serde_json::json!({"op": "pause"}), serde_json::json!(long)] {
        let reply = line_exchange_with_timeouts(&socket, &request, MAX_LINE, WAIT, WAIT).unwrap();
        assert_eq!(refusal(reply), Refusal::BadRequest);
    }
}

#[test]
fn a_finished_recording_is_ordinary_h264_at_sixty_frames_a_second() {
    if real_ffmpeg().is_none() {
        return;
    }
    let recorder = Recorder::start(SCENE, None);
    assert_eq!(recorder.begin(window()), Reply::Started);
    let started = Instant::now();
    std::thread::sleep(Duration::from_millis(700));
    recorder.fulcrum.tell(Do::Resize(200, 400));
    std::thread::sleep(Duration::from_millis(800));
    let least = started.elapsed().as_secs_f64();
    let file = saved(recorder.ask(&Request::Stop));
    let video = probe(&file.path);
    for (name, value) in [
        ("codec_name", "h264"),
        ("profile", "High"),
        ("pix_fmt", "yuv420p"),
        ("width", "320"),
        ("height", "240"),
        ("avg_frame_rate", "60/1"),
        ("color_space", "bt709"),
        ("color_transfer", "bt709"),
        ("color_primaries", "bt709"),
        ("color_range", "tv"),
    ] {
        assert_eq!(video[name], value, "{name}");
    }
    let duration: f64 = video["duration"].parse().unwrap();
    let frames: f64 = video["nb_read_frames"].parse().unwrap();
    assert!(
        (duration - frames / 60.0).abs() < 0.001,
        "{frames} frames in {duration} s"
    );
    assert!(
        duration >= least - 0.05 && duration <= least + 0.5,
        "{duration} of {least}"
    );
    assert!(index_is_first(&file.path));
    assert!(recorder.fulcrum.seen().window && recorder.fulcrum.seen().pointer);
    assert_eq!(recorder.files().len(), 1);
}

#[test]
fn a_killed_recorder_leaves_footage_that_its_next_run_saves() {
    let Some(mut recorder) = Recorder::on_the_cpu(SCENE) else {
        return;
    };
    assert_eq!(recorder.begin(display()), Reply::Started);
    std::thread::sleep(Duration::from_millis(1500));
    recorder.signal(Signal::SIGKILL);
    let [draft] = recorder.files().try_into().unwrap();
    let draft = recorder.videos().join(draft);
    let until = Instant::now() + WAIT;
    while std::fs::read(&draft)
        .unwrap()
        .windows(4)
        .filter(|word| word == b"moof")
        .count()
        < 2
    {
        assert!(Instant::now() < until, "the encoder never finished");
        std::thread::sleep(Duration::from_millis(10));
    }
    let left = probe(draft.to_str().unwrap());
    assert!(left["nb_read_frames"].parse::<u32>().unwrap() >= 60, "{left:?}");
    recorder.child = Recorder::spawn(recorder.folder.path(), &recorder.fulcrum);
    while recorder.files().iter().any(|name| name.starts_with('.')) || recorder.files().is_empty() {
        assert!(Instant::now() < until, "nothing was saved");
        std::thread::sleep(Duration::from_millis(10));
    }
    let [name] = recorder.files().try_into().unwrap();
    let path = recorder.videos().join(name);
    let video = probe(path.to_str().unwrap());
    assert!(video["duration"].parse::<f64>().unwrap() >= 1.0, "{video:?}");
    assert!(index_is_first(path.to_str().unwrap()));
}

#[test]
fn a_recorder_told_to_end_saves_first_and_in_time() {
    let Some(mut recorder) = Recorder::on_the_cpu(SCENE) else {
        return;
    };
    let mut follower = recorder.follow();
    assert_eq!(recorder.begin(display()), Reply::Started);
    std::thread::sleep(Duration::from_millis(500));
    let asked = Instant::now();
    recorder.signal(Signal::SIGTERM);
    assert!(asked.elapsed() < Duration::from_secs(7), "{:?}", asked.elapsed());
    let file = follower.until_saved();
    assert_eq!(file.ending, Ending::Interrupted);
    assert!(probe(&file.path)["duration"].parse::<f64>().unwrap() >= 0.4);
    assert_eq!(recorder.files().len(), 1);
    assert!(!recorder.folder.path().join("surface").exists());
}

#[test]
fn an_encoder_that_cannot_open_and_stays_does_not_hold_up_the_next() {
    let stays = STUB.replace(
        "echo tried >> \"$here/gpu\"; exit 1",
        "echo cannot open >&2; exec sleep 60",
    );
    let recorder = Recorder::start(SCENE, Some(&stays));
    let asked = Instant::now();
    assert_eq!(recorder.begin(display()), Reply::Started);
    let took = asked.elapsed();
    assert!(took < Duration::from_secs(4), "{took:?}");
    saved(recorder.ask(&Request::Stop));
}

#[test]
fn an_encoder_that_dies_leaves_what_it_wrote() {
    let dies = STUB.replace("cat > \"$here/frames\"", "head -c 2000000 > \"$here/frames\"");
    let recorder = Recorder::start(SCENE, Some(&dies));
    let mut follower = recorder.follow();
    assert_eq!(recorder.begin(display()), Reply::Started);
    assert_eq!(follower.until_saved().ending, Ending::Failed);
    let nothing = STUB.replace("cat > \"$here/frames\"", "head -c 2000000 > \"$here/frames\"; exit 1");
    let recorder = Recorder::start(SCENE, Some(&nothing));
    let mut follower = recorder.follow();
    assert_eq!(recorder.begin(display()), Reply::Started);
    loop {
        match follower.next() {
            Event::Lost { .. } => break,
            Event::Saved(saved) => panic!("{saved:?}"),
            Event::State { .. } => {}
        }
    }
    assert!(recorder.files().is_empty());
}
