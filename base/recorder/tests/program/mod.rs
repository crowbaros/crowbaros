// SPDX-License-Identifier: MIT
//! The recorder run as a program, and what is asked of it.

use super::fulcrum::{DISPLAY, Fulcrum, Refuses, Scene, WINDOW};
use super::tools::{installed, listens};
use crowbar_ipc::line::{line_exchange_with_timeouts, read_buffered_bounded_bytes, write_json_line};
use crowbar_protocol::recorder::{Ending, Event, MAX_LINE, Refusal, Reply, Request, SOCKET_ENV, Saved, State, Target};
use nix::sys::signal::{Signal, kill};
use nix::unistd::Pid;
use std::io::BufReader;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

pub(crate) const WAIT: Duration = Duration::from_secs(40);
pub(crate) const SCENE: Scene = Scene {
    size: (320, 240),
    changes: Some(Duration::from_millis(20)),
    locked: false,
    turned_away: 0,
    gpu: None,
    refuses: Refuses::Nothing,
};
/// An encoder that keeps what it is given beside it, and writes one fragment.
pub(crate) const STUB: &str = r#"here=$(dirname "$0")
case "$*" in
*"-c:v copy"*) exit 1 ;;
*h264_nvenc*|*h264_vaapi*) echo tried >> "$here/gpu"; exit 1 ;;
esac
printf '\000\000\000\010ftyp\000\000\000\010moov'
cat > "$here/frames"
printf '\000\000\000\010moof\000\000\000\010mdat'
"#;
/// An encoder that writes a fragment, reads its first frame of 1280x960 and
/// stops in the middle of the next.
pub(crate) const STUCK: &str = r#"case "$*" in
*"-c:v copy"*) exit 1 ;;
*h264_nvenc*|*h264_vaapi*) exit 1 ;;
esac
printf '\000\000\000\010ftyp\000\000\000\010moov\000\000\000\010moof\000\000\000\010mdat'
head -c 2500000 > /dev/null
exec sleep 60
"#;

pub(crate) struct Recorder {
    pub(crate) folder: tempfile::TempDir,
    pub(crate) fulcrum: Fulcrum,
    pub(crate) child: Child,
}

/// A stand-in for PipeWire's recorder, which plays a tone. It ends at once
/// unless a file named for its source is there.
const PW_RECORD: &str = r#"here=$(dirname "$0")
case "$*" in *recorder-microphone*) name=microphone tone=2000 ;; *) name=desktop tone=500 ;; esac
echo "$*" >> "$here/heard-$name"
[ -e "$here/$name" ] || exit 1
echo $$ > "$here/$name.pid"
PATH="${PATH#*:}" exec ffmpeg -v quiet -re -f lavfi -i "sine=frequency=$tone:sample_rate=48000,volume=4" \
  -metadata title="$here/$name" -ac 2 -f f32le -
"#;

/// A stand-in that names the default microphone, which a file may change.
const PW_METADATA: &str = r#"name=$(cat "$(dirname "$0")/default" 2>/dev/null || echo first)
echo "update: id:0 key:'default.audio.source' value:'{\"name\":\"$name\"}' type:'Spa:String:JSON'"
"#;

/// A stand-in that lists the microphones in a file, one to a line, each by its
/// serial, its name and its description.
const PW_DUMP: &str = r#"list=$(dirname "$0")/microphones
[ -e "$list" ] || printf '58 first First Microphone\n89 second Second Microphone\n' > "$list"
printf '['
separator=
while read -r serial name description; do
  printf '%s{"id":%s,"info":{"props":{"object.serial":%s,"media.class":"Audio/Source","node.name":"%s","node.description":"%s"}}}' \
    "$separator" "$serial" "$serial" "$name" "$description"
  separator=,
done < "$list"
printf ']'
"#;

impl Recorder {
    /// Starts the service with `script` as its FFmpeg and devices that make it
    /// try NVENC and VA-API, or with the real FFmpeg and devices.
    pub(crate) fn start(scene: Scene, script: Option<&str>) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let fulcrum = Fulcrum::start(folder.path(), scene);
        if let Some(script) = script {
            let tools = folder.path().join("tools");
            std::fs::create_dir(&tools).unwrap();
            let ffmpeg = tools.join("ffmpeg");
            std::fs::write(&ffmpeg, format!("#!/bin/sh\n{script}")).unwrap();
            std::fs::set_permissions(&ffmpeg, PermissionsExt::from_mode(0o755)).unwrap();
        }
        if script.is_some() {
            let devices = folder.path().join("dev/dri");
            std::fs::create_dir_all(&devices).unwrap();
            std::fs::write(devices.join("renderD128"), "").unwrap();
            std::fs::write(folder.path().join("dev/nvidiactl"), "").unwrap();
        }
        let child = Self::spawn(folder.path(), &fulcrum);
        Self { folder, fulcrum, child }
    }

    /// Starts the service with an FFmpeg that has no GPU to encode with.
    pub(crate) fn on_the_cpu(scene: Scene) -> Option<Self> {
        if !installed(&["ffmpeg", "ffprobe"]) {
            return None;
        }
        let script =
            "case \"$*\" in *h264_nvenc*|*h264_vaapi*) exit 1 ;; esac\nPATH=\"${PATH#*:}\" exec ffmpeg \"$@\"\n";
        Some(Self::start(scene, Some(script)))
    }

    pub(crate) fn spawn(folder: &Path, fulcrum: &Fulcrum) -> Child {
        let path = std::env::join_paths(
            [folder.join("tools")]
                .into_iter()
                .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
        )
        .unwrap();
        let devices = folder.join("dev");
        let child = Command::new(env!("CARGO_BIN_EXE_crowbar-recorder"))
            .arg("--surface-socket")
            .arg(folder.join("surface"))
            .args(["--shell-uid", &crowbar_ipc::current_euid().to_string()])
            .arg("--fulcrum-wayland-socket")
            .arg(&fulcrum.socket)
            .arg("--devices")
            .arg(if devices.exists() { &devices } else { Path::new("/dev") })
            .arg("--system")
            .arg(folder.join("sys"))
            .arg("--udev")
            .arg(folder.join("udev"))
            .arg("--home")
            .arg(folder)
            .arg("--thread-files")
            .arg(folder.join("threads"))
            .env("HOME", "/nonexistent")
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

    /// Asks as the shell does.
    pub(crate) fn ask_as_shell(&self, request: &Request) -> Reply {
        line_exchange_with_timeouts(&self.folder.path().join("surface"), request, MAX_LINE, WAIT, WAIT).unwrap()
    }

    pub(crate) fn ask(&self, request: &Request) -> Reply {
        let socket = self.folder.path().join("person/socket");
        line_exchange_with_timeouts(&socket, request, MAX_LINE, WAIT, WAIT).unwrap()
    }

    /// Puts a stand-in for PipeWire's recorder in the way, with these sources.
    pub(crate) fn hears(&self, sources: &[&str]) {
        let tools = self.folder.path().join("tools");
        for source in sources {
            std::fs::write(tools.join(source), "").unwrap();
        }
        for (name, script) in [
            ("pw-record", PW_RECORD),
            ("pw-metadata", PW_METADATA),
            ("pw-dump", PW_DUMP),
        ] {
            let program = tools.join(name);
            if !program.exists() {
                std::fs::write(&program, format!("#!/bin/sh\n{script}")).unwrap();
                std::fs::set_permissions(&program, PermissionsExt::from_mode(0o755)).unwrap();
            }
        }
    }

    /// Makes another microphone the default.
    pub(crate) fn defaults_to(&self, name: &str) {
        std::fs::write(self.folder.path().join("tools/default"), name).unwrap();
    }

    /// Has PipeWire take its time to say which microphone is the default.
    pub(crate) fn takes_to_name_the_microphone(&self, seconds: &str) {
        self.names_the_microphone_after(&format!("sleep {seconds}; touch \"$here/answered\""));
    }

    /// Has PipeWire say which microphone is the default only once the file `answer` is there.
    pub(crate) fn names_the_microphone_once_told(&self) {
        self.names_the_microphone_after("until [ -e \"$here/answer\" ]; do sleep 0.01; done");
    }

    fn names_the_microphone_after(&self, wait: &str) {
        let program = self.folder.path().join("tools/pw-metadata");
        let script = std::fs::read_to_string(&program).unwrap();
        let wait = format!("\nhere=$(dirname \"$0\"); touch \"$here/asked\"; {wait}\n");
        std::fs::write(program, script.replacen('\n', &wait, 1)).unwrap();
    }

    /// Has PipeWire name no default microphone the next `times` it is asked, as it does while it
    /// chooses its defaults again.
    pub(crate) fn names_no_microphone(&self, times: usize) {
        let tools = self.folder.path().join("tools");
        for time in 0..times {
            std::fs::write(tools.join(format!("unnamed-{time}")), "").unwrap();
        }
        let program = tools.join("pw-metadata");
        let script = std::fs::read_to_string(&program).unwrap();
        let unnamed =
            "\nfor left in \"$(dirname \"$0\")\"/unnamed-*; do [ -e \"$left\" ] && rm \"$left\" && exit; done\n";
        std::fs::write(program, script.replacen('\n', unnamed, 1)).unwrap();
    }

    /// Takes a source away.
    pub(crate) fn loses(&self, source: &str) {
        let tools = self.folder.path().join("tools");
        std::fs::remove_file(tools.join(source)).unwrap();
        let listener = std::fs::read_to_string(tools.join(format!("{source}.pid"))).unwrap();
        kill(Pid::from_raw(listener.trim().parse().unwrap()), Signal::SIGKILL).unwrap();
    }

    /// Whether a source is being listened to.
    pub(crate) fn listens_to(&self, source: &str) -> bool {
        listens(self.folder.path(), source)
    }

    pub(crate) fn begin_with_sound(&self, target: Target, desktop_sound: bool, microphone: bool) -> Reply {
        self.ask(&Request::Start {
            target,
            pointer: true,
            desktop_sound,
            microphone,
        })
    }

    pub(crate) fn status(&self) -> State {
        match self.ask(&Request::Status) {
            Reply::Status { status } => status,
            other => panic!("{other:?}"),
        }
    }

    /// Waits until the recorder is in a state that `there` takes.
    pub(crate) fn until(&self, there: impl Fn(&State) -> bool) -> State {
        let until = Instant::now() + WAIT;
        loop {
            let state = self.status();
            if there(&state) {
                return state;
            }
            assert!(Instant::now() < until, "{state:?}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    pub(crate) fn begin(&self, target: Target) -> Reply {
        self.ask(&Request::Start {
            target,
            pointer: true,
            desktop_sound: false,
            microphone: false,
        })
    }

    pub(crate) fn follow(&self) -> Follower {
        let stream = UnixStream::connect(self.folder.path().join("surface")).unwrap();
        stream.set_read_timeout(Some(WAIT)).unwrap();
        write_json_line(&mut &stream, &Request::Subscribe).unwrap();
        let mut follower = Follower(BufReader::new(stream));
        assert_eq!(follower.next(), Event::State { status: State::Idle });
        follower
    }

    pub(crate) fn videos(&self) -> PathBuf {
        self.folder.path().join("Videos/Recordings")
    }

    pub(crate) fn files(&self) -> Vec<String> {
        let mut names: Vec<_> = std::fs::read_dir(self.videos())
            .into_iter()
            .flatten()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    pub(crate) fn signal(&mut self, signal: Signal) {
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

pub(crate) struct Follower(BufReader<UnixStream>);

impl Follower {
    pub(crate) fn next(&mut self) -> Event {
        serde_json::from_slice(&read_buffered_bounded_bytes(&mut self.0, MAX_LINE, false).unwrap()).unwrap()
    }

    pub(crate) fn until_saved(&mut self) -> Saved {
        loop {
            match self.next() {
                Event::Saved(saved) => return saved,
                Event::Lost { message } => panic!("{message}"),
                Event::State { .. } => {}
            }
        }
    }
}

pub(crate) fn display() -> Target {
    Target::Display { output: DISPLAY.into() }
}

pub(crate) fn window() -> Target {
    Target::Window { id: WINDOW.into() }
}

pub(crate) fn refusal(reply: Reply) -> Refusal {
    match reply {
        Reply::Refused { refusal, message } => {
            assert!(message.ends_with('.'), "{message}");
            refusal
        }
        other => panic!("{other:?}"),
    }
}

pub(crate) fn saved(reply: Reply) -> Saved {
    match reply {
        Reply::Saved(saved) => saved,
        other => panic!("{other:?}"),
    }
}

/// What FFprobe says of the video at `path`, by name.
pub(crate) fn probe(path: &str) -> std::collections::HashMap<String, String> {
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

pub(crate) fn index_is_first(path: &str) -> bool {
    let bytes = std::fs::read(path).unwrap();
    let at = |kind: &[u8]| bytes.windows(4).position(|word| word == kind);
    at(b"moov") < at(b"mdat") && at(b"moof").is_none()
}

/// The head of a video, with nothing in it to play.
pub(crate) const HEAD: &str = r"printf '\000\000\000\010ftyp\000\000\000\010moov'";

/// A fragment of a video, which plays after a head.
pub(crate) const FRAGMENT: &str = r"printf '\000\000\000\010moof\000\000\000\010mdat'";

/// Records with a stand-in whose encoders on the GPU do `instead`, stops
/// after `length`, and gives how often each start was told and each was tried.
pub(crate) fn starts_and_tries(instead: &str, length: Duration) -> (usize, usize) {
    let stub = STUB.replace("exit 1 ;;\nesac", &format!("{instead} ;;\nesac"));
    let recorder = Recorder::start(SCENE, Some(&stub));
    let mut follower = recorder.follow();
    assert_eq!(recorder.begin(display()), Reply::Started);
    std::thread::sleep(length);
    let file = saved(recorder.ask(&Request::Stop { id: None }));
    assert_eq!(file.ending, Ending::Stopped);
    assert_eq!(recorder.files().len(), 1);
    let mut starts = 0;
    loop {
        match follower.next() {
            Event::State {
                status: State::Recording { .. },
            } => starts += 1,
            Event::State { .. } => {}
            Event::Saved(_) => break,
            Event::Lost { message } => panic!("{message}"),
        }
    }
    let tried = std::fs::read_to_string(recorder.folder.path().join("tools/gpu")).unwrap();
    (starts, tried.lines().count())
}
