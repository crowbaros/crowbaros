//! `crowbar-compositor`: the CrowbarOS Wayland compositor.
//!
//! It serves clients on its own wire code, and shows them on a virtual
//! terminal. A build with `--features nested` can instead show them in a
//! window on a host session, for development; Base never builds that.

#![forbid(unsafe_code)]

use std::path::PathBuf;

use crowbar_compositor::{
    State,
    connections::{TrustedPart, TrustedParts},
    log::{self, Level},
};

const USAGE: &str = "\
crowbar-compositor: the CrowbarOS Wayland compositor.

It has two kinds of client, the shell and the person's apps, and each
connects to a path socket of its own. The compositor accepts a peer only if
the kernel reports the user ID given for that socket. All four of these are
required:

  --shell-socket PATH    Where the shell connects.
  --shell-uid UID        The user ID the shell runs as.
  --apps-socket PATH     Where every app connects. Base links it into the
                         person's runtime directory for their apps to find.
  --apps-uid UID         The person's user ID, which every app runs as.

  --shell-control-socket PATH
                         Where the shell's control channel connects, from
                         the shell's user ID. Without it there is none.

  --agent-wayland-socket PATH
                         Where Lever's own Wayland connection connects, from
                         the person's user ID (--apps-uid), for desktop
                         context and per-thread Wayland sockets.
                         Without it there is none.

  --person-actions-socket PATH
                         Where the person's `crowbar` command connects, from
                         the person's user ID (--apps-uid), for the actions
                         on windows and workspaces. Without it
                         there is none.

  --recorder-socket PATH Where the person's screen recorder connects, from
                         the person's user ID (--apps-uid), to capture
                         displays, regions, and windows. It takes one
                         connection at a time, and none from Lever's
                         control group. Without it there is none.

  --thread-cgroups PATH  The control group of Lever's threads, as
                         /proc/PID/cgroup names it. A caller on the person's
                         actions socket in a thread's group under it is held
                         to that thread's rules. One anywhere else in the
                         group this one is in, which is Lever's, or whose
                         group cannot be read, is held to a thread's rules
                         under no thread's name. The recorder's socket
                         refuses them all. Without it, every caller on
                         either socket is the person.

  --lock-after SECONDS   Locks the session after this long without input,
                         unless a shown surface inhibits idle. Without it,
                         the shell and idle timer lock it.

  --idle-art-socket PATH Offer an idle display to the launcher when eligible.
                         Without it no art is requested.
  --idle-art-after SECONDS
                         Time to wait before the offer (default 120).

  --unlock-socket PATH   Where the unlock authority connects, from
  --unlock-uid UID       --unlock-uid alone. With it, only the authority
                         unlocks the session: the shell's word is not
                         enough. Without it, the shell's request unlocks.

  --root-helper-socket PATH
  --root-helper-uid UID  Where Base's root helper connects for asks, from
                         --root-helper-uid alone (0 in Base).
                         The two come together, and neither has a default.
                         Without them there is no root helper ask socket.

  --start-locked         Starts with the session locked. It needs the unlock
                         authority.

  --layout PATH          Where the layout of displays is kept: each
                         monitor's mode, place, and scale. Without it, the
                         layout lasts until the compositor stops.

  --ctrl-alt-del-socket PATH
                         Where the TTY backend says `ctrl-alt-del` when the
                         chord is pressed, even locked. The compositor reads
                         the keyboard itself, so the kernel never sees the
                         chord. Without it, clients hear it as any other keys.

  --backend tty          Where frames go: a virtual terminal, with the seat
                         from seatd. The default.
  --backend nested       A window on the host session, for development. Only
                         in a build with the nested feature.

Base makes the directory of each socket, and decides who can enter it.
FULCRUM_LOG sets the log level: error, warn, info, or debug.
";

/// Where frames go.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BackendKind {
    Tty,
    #[cfg(feature = "nested")]
    Nested,
}

struct Args {
    parts: TrustedParts,
    backend: BackendKind,
    shell_control: Option<PathBuf>,
    agent_wayland: Option<PathBuf>,
    person_actions: Option<PathBuf>,
    recorder: Option<PathBuf>,
    thread_cgroups: Option<String>,
    layout: Option<PathBuf>,
    lock_after: Option<std::time::Duration>,
    idle_art_socket: Option<PathBuf>,
    idle_art_after: std::time::Duration,
    unlock: Option<TrustedPart>,
    root_helper: Option<TrustedPart>,
    start_locked: bool,
    ctrl_alt_del: Option<PathBuf>,
}

fn parse_args(args: impl Iterator<Item = String>) -> Result<Args, String> {
    let (mut shell_socket, mut shell_uid, mut apps_socket, mut apps_uid) = (None, None, None, None);
    let mut backend = BackendKind::Tty;
    let mut shell_control = None;
    let mut agent_wayland = None;
    let mut person_actions = None;
    let mut recorder = None;
    let mut thread_cgroups = None;
    let mut layout = None;
    let mut lock_after = None;
    let mut idle_art_socket = None;
    let mut idle_art_after = std::time::Duration::from_secs(120);
    let (mut unlock_socket, mut unlock_uid) = (None, None);
    let (mut root_helper_socket, mut root_helper_uid) = (None, None);
    let mut start_locked = false;
    let mut ctrl_alt_del = None;
    let mut rest = args;
    while let Some(flag) = rest.next() {
        let mut value = || rest.next().ok_or(format!("{flag} needs a value"));
        let uid = |text: String| text.parse::<u32>().map_err(|_| format!("{text} is not a user ID"));
        match flag.as_str() {
            "--shell-socket" => shell_socket = Some(PathBuf::from(value()?)),
            "--shell-uid" => shell_uid = Some(uid(value()?)?),
            "--apps-socket" => apps_socket = Some(PathBuf::from(value()?)),
            "--apps-uid" => apps_uid = Some(uid(value()?)?),
            "--shell-control-socket" => shell_control = Some(PathBuf::from(value()?)),
            "--agent-wayland-socket" => agent_wayland = Some(PathBuf::from(value()?)),
            "--person-actions-socket" => person_actions = Some(PathBuf::from(value()?)),
            "--recorder-socket" => recorder = Some(PathBuf::from(value()?)),
            "--thread-cgroups" => {
                let path = value()?;
                if !path.starts_with('/') {
                    return Err(format!(
                        "--thread-cgroups takes a control group path from /, not {path}"
                    ));
                }
                thread_cgroups = Some(path);
            }
            "--layout" => layout = Some(PathBuf::from(value()?)),
            "--unlock-socket" => unlock_socket = Some(PathBuf::from(value()?)),
            "--unlock-uid" => unlock_uid = Some(uid(value()?)?),
            "--root-helper-socket" => root_helper_socket = Some(PathBuf::from(value()?)),
            "--root-helper-uid" => root_helper_uid = Some(uid(value()?)?),
            "--start-locked" => start_locked = true,
            "--ctrl-alt-del-socket" => ctrl_alt_del = Some(PathBuf::from(value()?)),
            "--idle-art-socket" => idle_art_socket = Some(PathBuf::from(value()?)),
            "--idle-art-after" => {
                let seconds = value()?
                    .parse::<std::num::NonZeroU32>()
                    .map_err(|_| "idle art needs a positive delay")?;
                idle_art_after = std::time::Duration::from_secs(seconds.get().into());
            }
            "--lock-after" => {
                let text = value()?;
                let seconds = text
                    .parse::<u64>()
                    .ok()
                    .filter(|seconds| *seconds > 0)
                    .ok_or(format!("{text} is not a number of seconds"))?;
                lock_after = Some(std::time::Duration::from_secs(seconds));
            }
            "--backend" => match value()?.as_str() {
                "tty" => backend = BackendKind::Tty,
                #[cfg(feature = "nested")]
                "nested" => backend = BackendKind::Nested,
                other => return Err(format!("this build has no backend {other}\n\n{USAGE}")),
            },
            "--help" | "-h" => return Err(USAGE.into()),
            other => return Err(format!("unknown argument {other}\n\n{USAGE}")),
        }
    }
    let part = |socket: Option<PathBuf>, uid: Option<u32>, name: &str| match (socket, uid) {
        (Some(socket), Some(uid)) => Ok(TrustedPart { socket, uid }),
        _ => Err(format!("--{name}-socket and --{name}-uid are required\n\n{USAGE}")),
    };
    let unlock = match (unlock_socket, unlock_uid) {
        (Some(socket), Some(uid)) => Some(TrustedPart { socket, uid }),
        (None, None) => None,
        _ => return Err(format!("--unlock-socket and --unlock-uid come together\n\n{USAGE}")),
    };
    let root_helper = match (root_helper_socket, root_helper_uid) {
        (Some(socket), Some(uid)) => Some(TrustedPart { socket, uid }),
        (None, None) => None,
        _ => {
            return Err(format!(
                "--root-helper-socket and --root-helper-uid come together\n\n{USAGE}"
            ));
        }
    };
    if start_locked && unlock.is_none() {
        return Err(format!("--start-locked needs the unlock authority\n\n{USAGE}"));
    }
    Ok(Args {
        parts: TrustedParts {
            shell: part(shell_socket, shell_uid, "shell")?,
            apps: part(apps_socket, apps_uid, "apps")?,
        },
        backend,
        shell_control,
        agent_wayland,
        person_actions,
        recorder,
        thread_cgroups,
        layout,
        lock_after,
        idle_art_socket,
        idle_art_after,
        unlock,
        root_helper,
        start_locked,
        ctrl_alt_del,
    })
}

fn main() -> std::process::ExitCode {
    let args = match parse_args(std::env::args().skip(1)) {
        Ok(args) => args,
        Err(message) => {
            eprintln!("{message}");
            return std::process::ExitCode::from(2);
        }
    };
    log::init_from_env();
    let run = || -> std::io::Result<()> {
        crowbar_compositor::limits::raise_descriptor_limit();
        let mut state = State::new()?;
        state.use_cursor_theme_from_environment();
        // Load the display layout before opening a backend so newly lit monitors adopt it.
        if let Some(layout) = &args.layout {
            state.keep_layout_in(layout);
        }
        state.lock_after_idle(args.lock_after);
        if let Some(path) = args.idle_art_socket {
            state.offer_idle_art(path, args.idle_art_after);
        }
        if args.start_locked {
            state.lock("start");
        }
        // Clients are accepted only once there is something to show them on.
        let name = match args.backend {
            BackendKind::Tty => {
                crowbar_compositor::backend::tty::init(&mut state, args.ctrl_alt_del.clone())?;
                "tty"
            }
            #[cfg(feature = "nested")]
            BackendKind::Nested => {
                crowbar_compositor::backend::nested::init(&mut state)?;
                "nested"
            }
        };
        state.listen(&args.parts)?;
        if let Some(socket) = &args.shell_control {
            state.listen_for_control(socket, args.parts.shell.uid)?;
        }
        if let Some(socket) = &args.agent_wayland {
            state.listen_for_agent_wayland(socket, args.parts.apps.uid)?;
        }
        state.set_thread_cgroups(args.thread_cgroups.clone());
        if let Some(socket) = &args.person_actions {
            state.listen_for_person_actions(socket, args.parts.apps.uid)?;
        }
        if let Some(socket) = &args.recorder {
            state.listen_for_recorder(socket, args.parts.apps.uid)?;
        }
        if let Some(authority) = &args.unlock {
            state.listen_for_unlock_authority(&authority.socket, authority.uid)?;
        }
        if let Some(root_helper) = &args.root_helper {
            state.listen_for_root_helper(&root_helper.socket, root_helper.uid)?;
        }
        log::write(Level::Info, format_args!("compositor is up backend={name}"));
        state.run()
    };
    if let Err(error) = run() {
        log::write(Level::Error, format_args!("{error}"));
        return std::process::ExitCode::FAILURE;
    }
    std::process::ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Args, String> {
        parse_args(args.iter().map(ToString::to_string))
    }

    const PARTS: [&str; 8] = [
        "--shell-socket",
        "/run/crowbar/shell/wayland",
        "--shell-uid",
        "901",
        "--apps-socket",
        "/run/crowbar-apps/wayland-0",
        "--apps-uid",
        "1003",
    ];

    #[test]
    fn both_sockets_are_read_from_the_command_line() {
        let args = parse(&PARTS).unwrap();
        assert_eq!(args.parts.shell.socket, PathBuf::from("/run/crowbar/shell/wayland"));
        assert_eq!(args.parts.shell.uid, 901);
        assert_eq!(args.parts.apps.socket, PathBuf::from("/run/crowbar-apps/wayland-0"));
        assert_eq!(args.parts.apps.uid, 1003);
    }

    #[test]
    fn idle_art_needs_a_socket_and_a_positive_delay_and_does_not_set_the_lock_clock() {
        let parse_with = |flags: &[&str]| parse(&[&PARTS[..], flags].concat());
        let off = parse_with(&[]).unwrap();
        assert!(off.idle_art_socket.is_none());
        let socket = ["--idle-art-socket", "/run/idle/socket"];
        let defaults = parse_with(&socket).unwrap();
        assert_eq!(defaults.idle_art_socket, Some(PathBuf::from(socket[1])));
        assert_eq!(defaults.idle_art_after.as_secs(), 120);
        assert!(defaults.lock_after.is_none());
        for delay in ["0", "-1", "4294967296", "abc"] {
            assert!(parse_with(&[socket[0], socket[1], "--idle-art-after", delay]).is_err());
        }
        let clocks = parse_with(&[socket[0], socket[1], "--lock-after", "10", "--idle-art-after", "20"]).unwrap();
        assert_eq!(clocks.idle_art_after.as_secs(), 20);
        assert_eq!(clocks.lock_after.unwrap().as_secs(), 10);
    }

    #[test]
    fn the_compositor_does_not_start_without_both_sockets() {
        for missing in 0..4 {
            let mut args = PARTS.to_vec();
            args.drain(missing * 2..missing * 2 + 2);
            assert!(parse(&args).is_err(), "started without {}", PARTS[missing * 2]);
        }
    }

    /// Each would open another way in: a program the compositor starts, a
    /// socket with no user ID checked, or a backend that is not a TTY.
    #[test]
    fn no_flag_starts_a_client_opens_a_socket_or_picks_another_backend() {
        for flag in ["--spawn", "--shell", "--shell-service", "--socket", "--public-socket"] {
            let mut args = PARTS.to_vec();
            args.extend([flag, "value"]);
            assert!(parse(&args).is_err(), "{flag} was accepted");
        }
        for backend in ["winit", "x11", "headless", "wayland"] {
            let mut args = PARTS.to_vec();
            args.extend(["--backend", backend]);
            assert!(parse(&args).is_err(), "--backend {backend} was accepted");
        }
        let mut args = PARTS.to_vec();
        args.extend(["--backend", "tty"]);
        assert_eq!(parse(&args).map(|args| args.backend), Ok(BackendKind::Tty));
    }

    /// The unlock authority is a socket and a user ID together, and starting
    /// locked needs it: otherwise nothing could unlock but the shell's word.
    #[test]
    fn starting_locked_needs_the_whole_unlock_authority() {
        let with = |extra: &[&'static str]| {
            let mut args = PARTS.to_vec();
            args.extend_from_slice(extra);
            parse(&args)
        };
        assert!(with(&["--start-locked"]).is_err());
        assert!(with(&["--unlock-socket", "/run/unlock"]).is_err());
        assert!(with(&["--unlock-uid", "0"]).is_err());
        let args = with(&["--unlock-socket", "/run/unlock", "--unlock-uid", "0", "--start-locked"]).unwrap();
        assert!(args.start_locked);
        let authority = args.unlock.unwrap();
        assert_eq!((authority.socket, authority.uid), (PathBuf::from("/run/unlock"), 0));
    }

    #[test]
    fn the_agent_wayland_socket_is_read_from_the_command_line_and_agent_socket_is_rejected() {
        assert_eq!(parse(&PARTS).unwrap().agent_wayland, None);
        let mut rejected = PARTS.to_vec();
        rejected.extend(["--agent-socket", "/run/crowbar-trusted/agent/compositor"]);
        assert!(parse(&rejected).is_err(), "--agent-socket must no longer be accepted");
        let mut args = PARTS.to_vec();
        args.extend(["--agent-wayland-socket", "/run/crowbar-trusted/agent/wayland"]);
        let parsed = parse(&args).unwrap();
        assert_eq!(
            parsed.agent_wayland,
            Some(PathBuf::from("/run/crowbar-trusted/agent/wayland"))
        );
    }

    #[test]
    fn the_persons_actions_socket_and_thread_cgroups_are_read_from_the_command_line() {
        let parsed = parse(&PARTS).unwrap();
        assert_eq!((parsed.person_actions, parsed.thread_cgroups), (None, None));
        let mut args = PARTS.to_vec();
        args.extend([
            "--person-actions-socket",
            "/run/crowbar-apps/actions",
            "--thread-cgroups",
            "/crowbar-lever/threads",
        ]);
        let parsed = parse(&args).unwrap();
        assert_eq!(parsed.person_actions, Some(PathBuf::from("/run/crowbar-apps/actions")));
        assert_eq!(parsed.thread_cgroups.as_deref(), Some("/crowbar-lever/threads"));
        let mut relative = PARTS.to_vec();
        relative.extend(["--thread-cgroups", "crowbar-lever/threads"]);
        assert!(parse(&relative).is_err());
    }

    #[test]
    fn the_recorders_socket_is_read_from_the_command_line() {
        assert_eq!(parse(&PARTS).unwrap().recorder, None);
        let mut args = PARTS.to_vec();
        args.extend(["--recorder-socket", "/run/crowbar-trusted/recorder/wayland"]);
        assert_eq!(
            parse(&args).unwrap().recorder,
            Some(PathBuf::from("/run/crowbar-trusted/recorder/wayland"))
        );
        assert!(parse(&[&PARTS[..], &["--recorder-socket"]].concat()).is_err());
    }

    #[test]
    fn ctrl_alt_del_is_said_where_the_flag_names() {
        assert_eq!(parse(&PARTS).unwrap().ctrl_alt_del, None);
        let mut args = PARTS.to_vec();
        args.extend(["--ctrl-alt-del-socket", "/run/crowbar-ctrl-alt-del/socket"]);
        assert_eq!(
            parse(&args).unwrap().ctrl_alt_del,
            Some(PathBuf::from("/run/crowbar-ctrl-alt-del/socket"))
        );
    }

    #[test]
    fn root_helper_socket_and_uid_come_together() {
        let with = |extra: &[&'static str]| {
            let mut args = PARTS.to_vec();
            args.extend_from_slice(extra);
            parse(&args)
        };
        assert!(with(&["--root-helper-socket", "/run/rh"]).is_err());
        assert!(with(&["--root-helper-uid", "0"]).is_err());
        let args = with(&["--root-helper-socket", "/run/rh", "--root-helper-uid", "0"]).unwrap();
        let rh = args.root_helper.unwrap();
        assert_eq!((rh.socket, rh.uid), (PathBuf::from("/run/rh"), 0));
    }

    /// The nested backend makes the compositor a client of another display.
    /// Base's build has no such backend.
    #[cfg(not(feature = "nested"))]
    #[test]
    fn a_build_without_the_nested_feature_has_no_nested_backend() {
        let mut args = PARTS.to_vec();
        args.extend(["--backend", "nested"]);
        assert!(parse(&args).is_err());
    }
}
