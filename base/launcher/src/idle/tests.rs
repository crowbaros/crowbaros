// SPDX-License-Identifier: MIT

use super::*;
use crowbar_actions::idle_art::PLAYER;
use rustix::net::{SendAncillaryBuffer, SendAncillaryMessage, SendFlags, sendmsg};
use sha2::{Digest, Sha256};
use std::{
    io::IoSlice,
    os::{
        fd::AsFd,
        unix::fs::{PermissionsExt, symlink},
    },
    thread,
};

const INVITE: &[u8] = include_bytes!("../../../../compositor/tests/fixtures/idle-art/invite");
const MANUAL: &[u8] = include_bytes!("../../../../compositor/tests/fixtures/idle-art/manual");
const KEYBOARD_ONLY: &[u8] = include_bytes!("../../../../compositor/tests/fixtures/idle-art/keyboard-only");
const START: &[u8] = b"murmuration/1 start eco fixed=1 gentle=0 dim=1 natural=1\n";
const WAIT: Duration = Duration::from_secs(30);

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

fn withdraw(host: UnixStream) {
    host.shutdown(Shutdown::Both).unwrap();
}

#[test]
fn only_the_compositor_may_give_exactly_one_display_on_a_live_invitation() {
    for count in 0..=4 {
        for tag in [INVITE, MANUAL, b"2", b"11", b"1\n", b"MM", b"M1", KEYBOARD_ONLY] {
            for trusted in [false, true] {
                for cancelled in [false, true] {
                    let (host, permission, _screen) = offer(tag, count);
                    if cancelled {
                        withdraw(host);
                    }
                    let uid = if trusted {
                        sys::uid()
                    } else {
                        sys::uid().wrapping_add(1)
                    };
                    assert_eq!(
                        invitation(&permission, uid).map(|offer| offer.manual),
                        (trusted && !cancelled && count == 1 && (tag == INVITE || tag == MANUAL))
                            .then_some(tag == MANUAL)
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
                let settings = preferences(&IdleArtPaths::in_home(root.path()), false).unwrap();
                assert_eq!(
                    super::start(&settings, root.path()),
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
    let paths = IdleArtPaths::in_home(root.path());
    assert!(preferences(&paths, false).is_none());
    assert_eq!(preferences(&paths, true), Some(IdleArtSettings::manual()));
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
        assert!(preferences(&paths, false).is_none());
        assert!(preferences(&paths, true).is_none());
    }
    fs::write(&file, valid).unwrap();
    assert_eq!(
        super::start(&preferences(&paths, false).unwrap(), root.path()).as_bytes(),
        START
    );
    fs::rename(&file, folder.join("target")).unwrap();
    symlink("target", &file).unwrap();
    assert!(preferences(&paths, false).is_none());
    assert!(preferences(&paths, true).is_none());
    fs::remove_file(&file).unwrap();
    fs::rename(folder.join("target"), &file).unwrap();
    fs::rename(root.path().join(".config"), root.path().join("elsewhere")).unwrap();
    symlink("elsewhere", root.path().join(".config")).unwrap();
    assert!(preferences(&paths, false).is_none());
}

fn person(dir: &Path) -> sys::Account {
    sys::Account {
        name: "alex".into(),
        uid: sys::uid(),
        gid: 0,
        dir: dir.into(),
        shell: "/bin/sh".into(),
    }
}

#[test]
fn desktop_v1_has_only_the_private_display_and_no_desktop_audio_or_bus_routes() {
    let home = tempfile::tempdir().unwrap();
    let root = Path::new(EDITION);
    let mut command = player(&person(home.path()));
    let (_host, display) = UnixStream::pair().unwrap();
    sys::idle_display(&mut command, display.into()).unwrap();
    assert_eq!(command.get_program(), root.join(PLAYER));
    let args: Vec<_> = command.get_args().collect();
    assert_eq!(
        args,
        [
            Path::new("watch"),
            Path::new("--desktop-v1"),
            Path::new("--pack"),
            &root.join(PACK),
            Path::new("--state"),
            &home.path().join(".local/state/murmuration/idle"),
        ]
    );
    let env: std::collections::HashMap<_, _> = command
        .get_envs()
        .filter_map(|(key, value)| Some((key.to_str()?, value?.to_str()?)))
        .collect();
    assert_eq!(env["PIPEWIRE_REMOTE"], "/dev/null");
    assert_eq!(env["PULSE_SERVER"], "unix:/dev/null");
    assert_eq!(env["WAYLAND_DISPLAY"], "/dev/null");
    assert!(env["WAYLAND_SOCKET"].parse::<u32>().unwrap() >= 3);
    for key in [
        "DBUS_SESSION_BUS_ADDRESS",
        "CROWBAR_DISPLAY_SOCKET",
        "XDG_RUNTIME_DIR",
        "ACCESSIBILITY_ENABLED",
        "QT_LINUX_ACCESSIBILITY_ALWAYS_ON",
    ] {
        assert!(!env.contains_key(key), "{key}");
    }
}

fn pair(edition: &Path, script: &str) {
    let player = format!("#!/usr/bin/python3\nimport os,sys\nfd=int(os.environ['WAYLAND_SOCKET'])\n{script}");
    fs::write(edition.join(PLAYER), &player).unwrap();
    fs::set_permissions(edition.join(PLAYER), fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(edition.join(PACK), b"pack").unwrap();
    fs::write(
        edition.join("pair.sha256"),
        format!(
            "{:x}  fjord\n{:x}  Fjord.pack\n",
            Sha256::digest(player),
            Sha256::digest(b"pack")
        ),
    )
    .unwrap();
    for name in [PACK, "pair.sha256"] {
        fs::set_permissions(edition.join(name), fs::Permissions::from_mode(0o644)).unwrap();
    }
    fs::set_permissions(edition, fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn the_live_invitation_and_preferences_are_checked_again_after_ready() {
    for change in ["disable", "edit", "untrusted", "cancel"] {
        let home = tempfile::tempdir().unwrap();
        let edition = tempfile::tempdir().unwrap();
        pair(
            edition.path(),
            r#"
os.write(fd, b'?')
os.read(fd, 1)
os.write(1, b'murmuration/1 ready\n')
os.write(fd, sys.stdin.buffer.readline() + b'end')
"#,
        );
        let paths = IdleArtPaths::in_home(home.path());
        idle_art::set(&paths, &IdleArtSettings::default()).unwrap();
        let (host, permission, mut screen) = offer(INVITE, 1);
        let display = invitation(&permission, sys::uid()).unwrap();
        thread::scope(|scope| {
            let worker = scope.spawn(|| {
                play(&permission, display, &paths, edition.path(), sys::uid(), WAIT, || {
                    desktop_player(
                        Command::new(edition.path().join(PLAYER)),
                        &person(home.path()),
                        edition.path(),
                    )
                })
                .unwrap();
            });
            let mut marker = [0];
            screen.read_exact(&mut marker).unwrap();
            assert_eq!(marker, *b"?");
            let _copy_in_a_starting_program = host.try_clone().unwrap();
            match change {
                "disable" => idle_art::disable(&paths).unwrap(),
                "untrusted" => fs::write(edition.path().join(PACK), b"fake").unwrap(),
                "cancel" => withdraw(host),
                _ => {
                    let settings = IdleArtSettings {
                        profile: idle_art::Profile::Eco,
                        fixed: true,
                        dim: true,
                        natural: true,
                        ..Default::default()
                    };
                    idle_art::set(&paths, &settings).unwrap();
                }
            }
            screen.write_all(b"!").unwrap();
            let mut seen = Vec::new();
            screen.read_to_end(&mut seen).unwrap();
            let expected = if change == "edit" {
                [START, b"end"].concat()
            } else {
                b"end".to_vec()
            };
            assert_eq!(seen, expected, "{change}");
            worker.join().unwrap();
        });
    }
}

#[test]
fn manual_playback_uses_saved_choices_without_enabling_the_timer_or_giving_input_to_the_player() {
    let home = tempfile::tempdir().unwrap();
    let edition = tempfile::tempdir().unwrap();
    pair(
        edition.path(),
        r#"
os.write(1, b'murmuration/1 ready\n')
os.write(fd, sys.stdin.buffer.readline())
"#,
    );
    let paths = IdleArtPaths::in_home(home.path());
    let settings = IdleArtSettings {
        profile: idle_art::Profile::Eco,
        fixed: true,
        dim: true,
        natural: true,
        wake_on_mouse: false,
        ..IdleArtSettings::manual()
    };
    idle_art::set(&paths, &settings).unwrap();
    for tag in [INVITE, MANUAL] {
        let (mut host, permission, mut screen) = offer(tag, 1);
        let invitation = invitation(&permission, sys::uid()).unwrap();
        play(
            &permission,
            invitation,
            &paths,
            edition.path(),
            sys::uid(),
            WAIT,
            || {
                assert_eq!(tag, MANUAL);
                desktop_player(
                    Command::new(edition.path().join(PLAYER)),
                    &person(home.path()),
                    edition.path(),
                )
            },
        )
        .unwrap();
        drop(permission);
        let mut record = Vec::new();
        screen.read_to_end(&mut record).unwrap();
        assert_eq!(record, if tag == MANUAL { START } else { b"" });
        let mut policy = Vec::new();
        host.read_to_end(&mut policy).unwrap();
        assert_eq!(policy, if tag == MANUAL { KEYBOARD_ONLY } else { b"" });
        assert_eq!(idle_art::load_saved(&paths).unwrap(), Some(settings.clone()));
    }
}

#[test]
fn a_bad_pair_cannot_spawn_even_with_valid_settings() {
    let home = tempfile::tempdir().unwrap();
    let paths = IdleArtPaths::in_home(home.path());
    idle_art::set(&paths, &IdleArtSettings::default()).unwrap();
    let (_host, permission, _screen) = offer(INVITE, 1);
    let display = invitation(&permission, sys::uid()).unwrap();
    assert!(
        play(&permission, display, &paths, home.path(), sys::uid(), WAIT, || panic!(
            "unverified player"
        ))
        .is_err()
    );
}

fn start(script: &str, timeout: Duration) -> (UnixStream, UnixStream, thread::JoinHandle<()>) {
    let (host, permission, screen) = offer(INVITE, 1);
    let display = invitation(&permission, sys::uid()).unwrap().display;
    let mut command = Command::new("python3");
    command.args([
        "-I",
        "-c",
        &format!(
            "import os,sys,time\nfd = int(os.environ['WAYLAND_SOCKET'])\ndef show(data): os.write(fd, data)\n{script}"
        ),
    ]);
    let worker = thread::spawn(move || {
        visit(
            &permission,
            display,
            command,
            || Some(String::from_utf8(START.to_vec()).unwrap()),
            timeout,
        )
        .unwrap();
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
os.write(1, b'diagnostic' * 20000)
show(b'drained')
show(sys.stdin.buffer.read() + b'end')
"#,
        GREETING_TIMEOUT,
    );
    let mut record = [0; START.len()];
    screen.read_exact(&mut record).unwrap();
    assert_eq!(&record, START);
    let mut drained = [0; 7];
    screen.read_exact(&mut drained).unwrap();
    assert_eq!(&drained, b"drained");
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
            withdraw(host);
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
        withdraw(host);
        assert_eq!(screen.read(&mut marker).unwrap(), 0);
        worker.join().unwrap();
    }
}

#[test]
fn cancelled_before_launch_never_spawns() {
    let (host, permission, _screen) = offer(INVITE, 1);
    let display = invitation(&permission, sys::uid()).unwrap().display;
    let _copy_in_a_starting_program = host.try_clone().unwrap();
    withdraw(host);
    visit(
        &permission,
        display,
        Command::new("/missing-idle-player"),
        || panic!("cancelled"),
        GREETING_TIMEOUT,
    )
    .unwrap();
}

#[test]
#[ignore = "peer for the private nested compositor with a local Murmuration pair"]
fn nested_idle_visit() {
    let directory =
        std::env::var_os("CROWBAR_IDLE_TRIAL").expect("set CROWBAR_IDLE_TRIAL to a private trial directory");
    let root = Path::new(&directory);
    let edition = root.join("edition");
    assert!(root.is_absolute());
    let listener = UnixListener::bind(root.join("idle")).unwrap();
    let (permission, _) = listener.accept().unwrap();
    let display = invitation(&permission, sys::uid()).unwrap();
    let paths = IdleArtPaths::in_home(root);
    assert!(preferences(&paths, false).is_some());
    let mut command = desktop_player(Command::new(edition.join(PLAYER)), &person(root), &edition);
    command
        .arg("--stats")
        .stderr(fs::File::create(root.join("player.log")).unwrap());
    play(&permission, display, &paths, &edition, sys::uid(), WAIT, || command).unwrap();
}
