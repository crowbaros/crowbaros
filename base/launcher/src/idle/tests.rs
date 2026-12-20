// SPDX-License-Identifier: MIT

use super::*;
use rustix::net::{SendAncillaryBuffer, SendAncillaryMessage, SendFlags, sendmsg};
use std::{
    io::IoSlice,
    os::{
        fd::AsFd,
        unix::fs::{PermissionsExt, symlink},
    },
    thread,
};

const INVITE: &[u8] = include_bytes!("../../../../compositor/tests/fixtures/idle-art/invite");
const START: &[u8] = b"murmuration/1 start eco fixed=1 gentle=0 dim=1 natural=1\n";
const WAIT: Duration = Duration::from_secs(5);

fn offer(tag: &[u8], count: usize) -> (UnixStream, UnixStream, UnixStream) {
    let (host, permission) = UnixStream::pair().unwrap();
    let (screen, client) = UnixStream::pair().unwrap();
    let rights = vec![client.as_fd(); count];
    let mut storage = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(4))];
    let mut ancillary = SendAncillaryBuffer::new(&mut storage);
    if count != 0 {
        assert!(ancillary.push(SendAncillaryMessage::ScmRights(&rights)));
    }
    assert_eq!(
        sendmsg(&host, &[IoSlice::new(tag)], &mut ancillary, SendFlags::NOSIGNAL).unwrap(),
        tag.len()
    );
    screen.set_read_timeout(Some(WAIT)).unwrap();
    (host, permission, screen)
}

#[test]
fn only_the_compositor_may_give_exactly_one_display_on_a_live_invitation() {
    for count in 0..=4 {
        for tag in [INVITE, b"2", b"11", b"1\n"] {
            for trusted in [false, true] {
                for cancelled in [false, true] {
                    let (host, permission, _screen) = offer(tag, count);
                    if cancelled {
                        drop(host);
                    }
                    let uid = if trusted {
                        sys::uid()
                    } else {
                        sys::uid().wrapping_add(1)
                    };
                    assert_eq!(
                        invitation(&permission, uid).is_some(),
                        trusted && !cancelled && count == 1 && tag == b"1"
                    );
                }
            }
        }
    }
}

#[test]
fn every_profile_and_combination_of_comfort_settings_has_one_bounded_record() {
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join(".config/murmuration");
    fs::create_dir_all(&config).unwrap();
    let file = config.join("idle.json");
    let battery = root.path().join("BAT0");
    fs::create_dir(&battery).unwrap();
    fs::write(battery.join("type"), "Battery\n").unwrap();
    for (state, scope) in [
        ("Charging", "System"),
        ("Discharging", "Device"),
        ("Discharging", "System"),
    ] {
        fs::write(battery.join("status"), state).unwrap();
        fs::write(battery.join("scope"), scope).unwrap();
        let automatic = if state == "Discharging" && scope == "System" {
            "eco"
        } else {
            "balanced"
        };
        for (profile, chosen) in [("automatic", automatic), ("balanced", "balanced"), ("eco", "eco")] {
            for bits in 0..16 {
                let config = serde_json::json!({"profile":profile, "fixed":bits&1!=0, "gentle":bits&2!=0,
                    "dim":bits&4!=0, "natural":bits&8!=0});
                fs::write(&file, config.to_string()).unwrap();
                let settings = preferences(root.path()).unwrap();
                assert_eq!(
                    settings.start(root.path()),
                    format!(
                        "murmuration/1 start {chosen} fixed={} gentle={} dim={} natural={}\n",
                        bits & 1,
                        (bits >> 1) & 1,
                        (bits >> 2) & 1,
                        (bits >> 3) & 1
                    )
                );
            }
        }
    }
}

#[test]
fn missing_malformed_oversized_or_linked_preferences_leave_the_feature_off() {
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join(".config/murmuration");
    let file = folder.join("idle.json");
    assert!(preferences(root.path()).is_none());
    fs::create_dir_all(&folder).unwrap();
    let valid = r#"{"profile":"eco","fixed":true,"gentle":false,"dim":true,"natural":true}"#;
    for contents in [
        "{}".into(),
        format!("{valid}{}", " ".repeat(1024)),
        valid.replace("eco", "unknown"),
        valid.replace("true", "1"),
        valid.replace("}", r#","audio":true}"#),
    ] {
        fs::write(&file, contents).unwrap();
        assert!(preferences(root.path()).is_none());
    }
    fs::write(&file, valid).unwrap();
    assert_eq!(preferences(root.path()).unwrap().start(root.path()).as_bytes(), START);
    fs::rename(&file, folder.join("target")).unwrap();
    symlink("target", &file).unwrap();
    assert!(preferences(root.path()).is_none());
}

#[test]
fn both_pins_and_immutable_installed_files_are_required() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let uid = sys::uid();
    let pins = root.join("pair.sha256");
    let expected = format!(
        "{:x}  fjord\n{:x}  Fjord.pack\n",
        Sha256::digest(b"exe"),
        Sha256::digest(b"pack")
    );
    fs::write(&pins, &expected).unwrap();
    assert!(!verified(root, uid));
    for (name, data) in [("fjord", "exe"), ("Fjord.pack", "pack")] {
        fs::write(root.join(name), data).unwrap();
        fs::set_permissions(root.join(name), fs::Permissions::from_mode(0o644)).unwrap();
    }
    fs::set_permissions(&pins, fs::Permissions::from_mode(0o644)).unwrap();
    fs::set_permissions(root, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(verified(root, uid));
    assert!(!verified(root, uid.wrapping_add(1)));
    for (name, good) in [
        ("fjord", "exe"),
        ("Fjord.pack", "pack"),
        ("pair.sha256", expected.as_str()),
    ] {
        let file = root.join(name);
        fs::write(&file, "wrong").unwrap();
        assert!(!verified(root, uid));
        fs::write(&file, good).unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o664)).unwrap();
        assert!(!verified(root, uid));
        fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
        fs::rename(&file, root.join("other")).unwrap();
        symlink("other", &file).unwrap();
        assert!(!verified(root, uid));
        fs::remove_file(&file).unwrap();
        fs::rename(root.join("other"), &file).unwrap();
        assert!(verified(root, uid));
    }
}

fn start(script: &str, timeout: Duration) -> (UnixStream, UnixStream, thread::JoinHandle<()>) {
    let (host, permission, screen) = offer(INVITE, 1);
    let display = invitation(&permission, sys::uid()).unwrap();
    let mut command = Command::new("python3");
    command.args([
        "-I",
        "-c",
        &format!(
            "import os,sys,time\nfd = int(os.environ['WAYLAND_SOCKET'])\ndef show(data): os.write(fd, data)\n{script}"
        ),
    ]);
    let worker = thread::spawn(move || {
        visit(&permission, display, command, START, timeout).unwrap();
    });
    (host, screen, worker)
}

#[test]
fn the_player_inherits_the_display_and_only_one_start_then_eof_on_dismissal() {
    let (mut host, mut screen, worker) = start(
        r#"
os.write(1, b'murmuration/')
time.sleep(0.02)
os.write(1, b'1 ready\n')
show(sys.stdin.buffer.readline())
show(sys.stdin.buffer.read() + b'end')
"#,
        GREETING_TIMEOUT,
    );
    let mut record = [0; START.len()];
    screen.read_exact(&mut record).unwrap();
    assert_eq!(&record, START);
    host.write_all(b"x").unwrap();
    let mut after = Vec::new();
    screen.read_to_end(&mut after).unwrap();
    assert_eq!(after, b"end");
    worker.join().unwrap();
}

#[test]
fn a_bad_or_late_greeting_or_withdrawn_invitation_never_gets_a_start() {
    for (greeting, cancel, timeout) in [
        ("murmuration/2 ready\\n", false, GREETING_TIMEOUT),
        ("murmuration/1 ready\\nmore", false, GREETING_TIMEOUT),
        ("murmuration/1 ", false, Duration::from_millis(75)),
        ("murmuration/1 ", true, GREETING_TIMEOUT),
    ] {
        let (host, mut screen, worker) = start(
            &format!("os.write(1, b'{greeting}')\nshow(b'?')\nshow(sys.stdin.buffer.read() + b'end')"),
            timeout,
        );
        let mut marker = [0];
        screen.read_exact(&mut marker).unwrap();
        assert_eq!(marker, *b"?");
        if cancel {
            drop(host);
        }
        let mut seen = Vec::new();
        screen.read_to_end(&mut seen).unwrap();
        assert_eq!(seen, b"end");
        worker.join().unwrap();
    }
}

#[test]
fn a_stalled_or_crashed_player_leaves_no_child_or_display_behind() {
    for end in ["os._exit(3)", "time.sleep(60)"] {
        let (host, mut screen, worker) = start(
            &format!("os.write(1, b'murmuration/1 ready\\n')\nsys.stdin.buffer.readline()\nshow(b'!')\n{end}"),
            GREETING_TIMEOUT,
        );
        let mut marker = [0];
        screen.read_exact(&mut marker).unwrap();
        assert_eq!(marker, *b"!");
        drop(host);
        assert_eq!(screen.read(&mut marker).unwrap(), 0);
        worker.join().unwrap();
    }
}

#[test]
fn cancelled_before_launch_never_spawns() {
    let (host, permission, _screen) = offer(INVITE, 1);
    let display = invitation(&permission, sys::uid()).unwrap();
    drop(host);
    visit(
        &permission,
        display,
        Command::new("/missing-idle-player"),
        START,
        GREETING_TIMEOUT,
    )
    .unwrap();
}

#[test]
#[ignore = "peer for the private nested compositor with a local Murmuration pair"]
fn nested_idle_visit() {
    let Some(directory) = std::env::var_os("CROWBAR_IDLE_TRIAL") else {
        return;
    };
    let root = Path::new(&directory);
    let edition = root.join("edition");
    assert!(root.is_absolute());
    assert!(verified(&edition, sys::uid()));
    let listener = UnixListener::bind(root.join("idle")).unwrap();
    let (permission, _) = listener.accept().unwrap();
    let display = invitation(&permission, sys::uid()).unwrap();
    let settings = preferences(root).unwrap();
    let mut command = Command::new(edition.join("fjord"));
    command
        .args(["watch", "--desktop-v1", "--pack"])
        .arg(edition.join("Fjord.pack"))
        .arg("--state")
        .arg(root.join("weather"))
        .arg("--stats")
        .stderr(fs::File::create(root.join("player.log")).unwrap());
    let start = settings.start(&root.join("supplies"));
    visit(&permission, display, command, start.as_bytes(), GREETING_TIMEOUT).unwrap();
}
