// SPDX-License-Identifier: MIT

use crate::{app, disconnected, sys};
use crowbar_actions::idle_art::{self, EDITION, IdleArtPaths, IdleArtSettings, PACK};
use crowbar_fs::{ReadError, open_regular_beneath_nofollow};
use rustix::{
    event::{PollFd, PollFlags, poll},
    io::Errno,
    net::{RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags, ReturnFlags, SocketType, recvmsg, sockopt},
};
use std::{
    fs,
    io::{self, IoSliceMut, Read, Write},
    mem::MaybeUninit,
    net::Shutdown,
    os::{
        fd::OwnedFd,
        unix::net::{UnixListener, UnixStream},
    },
    path::Path,
    process::{Child, ChildStdout, Command, Stdio},
    time::{Duration, Instant},
};

const SOCKET: &str = "/run/crowbar-idle/socket";
const READY: &[u8] = b"murmuration/1 ready\n";
const GREETING_TIMEOUT: Duration = Duration::from_secs(2);
const EXIT_GRACE: Duration = Duration::from_secs(1);

struct Invitation {
    display: OwnedFd,
    manual: bool,
}

pub(super) struct Host {
    listener: UnixListener,
    compositor: u32,
}

impl Host {
    pub(super) fn bind() -> Option<Self> {
        if !Path::new(SOCKET).parent()?.is_dir() {
            return None;
        }
        let owner = sys::account_by_name("crowbar-compositor").ok()??;
        let listener = sys::listen_as(Path::new(SOCKET), 0, owner.gid).ok()?;
        Some(Self {
            listener,
            compositor: owner.uid,
        })
    }

    pub(super) fn serve(self, person: sys::Account) {
        let worker = std::thread::Builder::new().name("idle-art".into()).spawn(move || {
            let paths = IdleArtPaths::in_home(&person.dir);
            for stream in self.listener.incoming() {
                let permission = match stream {
                    Ok(stream) => stream,
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                    Err(error) => {
                        eprintln!("crowbar-launcher: idle invitation failed: {error}");
                        std::thread::sleep(Duration::from_secs(1));
                        continue;
                    }
                };
                let Some(visit) = invitation(&permission, self.compositor) else {
                    continue;
                };
                let edition = Path::new(EDITION);
                if let Err(error) = play(&permission, visit, &paths, edition, 0, GREETING_TIMEOUT, || {
                    player(&person)
                }) {
                    eprintln!("crowbar-launcher: idle playback failed: {error}");
                }
            }
        });
        if let Err(error) = worker {
            eprintln!("crowbar-launcher: could not start idle-art thread: {error}");
        }
    }
}

fn play(
    mut permission: &UnixStream,
    invitation: Invitation,
    paths: &IdleArtPaths,
    edition: &Path,
    owner: u32,
    timeout: Duration,
    command: impl FnOnce() -> Command,
) -> io::Result<()> {
    let Invitation { display, manual } = invitation;
    if preferences(paths, manual).is_none() || disconnected(permission) {
        return Ok(());
    }
    if !idle_art::verify_pair(edition, owner) {
        return Err(io::Error::other("the Fjord player and pack did not verify"));
    }
    visit(
        permission,
        display,
        command(),
        || {
            let settings = preferences(paths, manual)?;
            if !idle_art::verify_pair(edition, owner) {
                eprintln!("crowbar-launcher: Fjord verification failed during startup");
                return None;
            }
            if !settings.wake_on_mouse {
                permission.write_all(b"K").ok()?;
            }
            Some(start(&settings, Path::new("/sys/class/power_supply")))
        },
        timeout,
    )
}

fn invitation(permission: &UnixStream, compositor: u32) -> Option<Invitation> {
    if sys::peer_uid(permission).ok()? != compositor {
        return None;
    }
    permission.set_read_timeout(Some(GREETING_TIMEOUT)).ok()?;
    let mut tag = [0; 2];
    let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
    let mut control = RecvAncillaryBuffer::new(&mut space);
    let message = recvmsg(
        permission,
        &mut [IoSliceMut::new(&mut tag)],
        &mut control,
        RecvFlags::CMSG_CLOEXEC,
    )
    .ok()?;
    if message.bytes != 1 || message.flags.intersects(ReturnFlags::CTRUNC | ReturnFlags::TRUNC) {
        return None;
    }
    let manual = match tag[0] {
        b'1' => false,
        b'M' => true,
        _ => return None,
    };
    let mut descriptors = Vec::new();
    for item in control.drain() {
        if let RecvAncillaryMessage::ScmRights(rights) = item {
            descriptors.extend(rights);
        }
    }
    let [display]: [OwnedFd; 1] = descriptors.try_into().ok()?;
    if sockopt::socket_type(&display).ok()? != SocketType::STREAM
        || sockopt::socket_domain(&display).ok()? != rustix::net::AddressFamily::UNIX
        || sockopt::socket_peercred(&display).ok()?.uid.as_raw() != compositor
        || disconnected(permission)
    {
        return None;
    }
    Some(Invitation { display, manual })
}

fn preferences(paths: &IdleArtPaths, manual: bool) -> Option<IdleArtSettings> {
    let path = paths.idle_path();
    let relative = path.strip_prefix("/").ok()?;
    let settings = match open_regular_beneath_nofollow(Path::new("/"), relative, Some(1024)) {
        Err(ReadError::NotFound(_)) => return manual.then(IdleArtSettings::manual),
        Ok((input, _)) => {
            let mut bytes = Vec::new();
            input.take(1025).read_to_end(&mut bytes).ok()?;
            serde_json::from_slice::<IdleArtSettings>(&bytes)
                .ok()
                .filter(|settings| bytes.len() <= 1024 && settings.validate().is_ok())
        }
        Err(_) => None,
    };
    if settings.is_none() {
        eprintln!("crowbar-launcher: invalid or unreadable idle art preferences");
    }
    settings.filter(|choice| manual || choice.enabled)
}

fn on_battery(supplies: &Path) -> bool {
    fs::read_dir(supplies).into_iter().flatten().flatten().any(|entry| {
        let read = |name| fs::read_to_string(entry.path().join(name)).unwrap_or_default();
        read("type").trim() == "Battery" && read("scope").trim() != "Device" && read("status").trim() == "Discharging"
    })
}

fn start(settings: &IdleArtSettings, supplies: &Path) -> String {
    let profile = match settings.profile {
        crowbar_actions::idle_art::Profile::Automatic if on_battery(supplies) => "eco",
        crowbar_actions::idle_art::Profile::Eco => "eco",
        crowbar_actions::idle_art::Profile::Automatic | crowbar_actions::idle_art::Profile::Balanced => "balanced",
    };
    format!(
        "murmuration/1 start {profile} fixed={} gentle={} dim={} natural={}\n",
        u8::from(settings.fixed),
        u8::from(settings.gentle),
        u8::from(settings.dim),
        u8::from(settings.natural)
    )
}

fn player(person: &sys::Account) -> Command {
    desktop_player(Command::new(idle_art::PLAYER_PATH), person, Path::new(EDITION))
}

fn desktop_player(mut command: Command, person: &sys::Account, edition: &Path) -> Command {
    command
        .env_clear()
        .current_dir(&person.dir)
        .env("HOME", &person.dir)
        .env("LANG", app::system_locale(Path::new(app::LOCALE)))
        .envs(crowbar_person::graphics_drivers::driver_environment())
        .env("PIPEWIRE_REMOTE", "/dev/null")
        .env("PULSE_SERVER", "unix:/dev/null")
        .args(["watch", "--desktop-v1", "--pack"])
        .arg(edition.join(PACK))
        .arg("--state")
        .arg(person.dir.join(".local/state/murmuration/idle"))
        .stderr(Stdio::null());
    command
}

fn reply_ready(permission: &UnixStream, reply: &ChildStdout, deadline: Option<Instant>) -> io::Result<bool> {
    let mut fds = [
        PollFd::new(permission, PollFlags::IN),
        PollFd::new(reply, PollFlags::IN),
    ];
    loop {
        let timeout = deadline
            .map(|end| end.saturating_duration_since(Instant::now()))
            .map(TryInto::try_into)
            .transpose()
            .map_err(|_| io::Error::other("invalid idle deadline"))?;
        match poll(&mut fds, timeout.as_ref()) {
            Err(Errno::INTR) => continue,
            Err(error) => return Err(error.into()),
            Ok(count) => return Ok(count != 0 && fds[0].revents().is_empty() && fds[1].revents() == PollFlags::IN),
        }
    }
}

fn converse<F>(permission: &UnixStream, child: &mut Child, start: F, deadline: Instant) -> io::Result<()>
where
    F: FnOnce() -> Option<String>,
{
    let (Some(reply), Some(pipe)) = (&mut child.stdout, &mut child.stdin) else {
        return Err(io::Error::other("missing idle player pipes"));
    };
    let mut greeting = [0; READY.len() + 1];
    let mut used = 0;
    while used < READY.len() {
        if !reply_ready(permission, reply, Some(deadline))? || Instant::now() >= deadline {
            if !disconnected(permission) {
                eprintln!("crowbar-launcher: idle player closed or missed its greeting deadline");
            }
            return Ok(());
        }
        let n = match reply.read(&mut greeting[used..]) {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            other => other?,
        };
        used += n;
        if n == 0 || !READY.starts_with(&greeting[..used]) {
            eprintln!("crowbar-launcher: invalid idle player greeting");
            return Ok(());
        }
    }
    if disconnected(permission) || disconnected(reply) || Instant::now() >= deadline {
        return Ok(());
    }
    let Some(start) = start() else {
        return Ok(());
    };
    if disconnected(permission) || disconnected(reply) || Instant::now() >= deadline {
        return Ok(());
    }
    pipe.write_all(start.as_bytes())?;
    loop {
        if !reply_ready(permission, reply, None)? {
            return Ok(());
        }
        let mut output = [0; 4096];
        match reply.read(&mut output) {
            Ok(0) => return Ok(()),
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
}

fn visit<F>(
    permission: &UnixStream,
    display: OwnedFd,
    mut command: Command,
    start: F,
    timeout: Duration,
) -> io::Result<()>
where
    F: FnOnce() -> Option<String>,
{
    command.stdin(Stdio::piped()).stdout(Stdio::piped());
    sys::new_session(&mut command);
    sys::end_with_parent(&mut command);
    sys::idle_display(&mut command, display)?;
    if disconnected(permission) {
        return Ok(());
    }
    let mut child = command.spawn()?;
    drop(command);
    let result = converse(permission, &mut child, start, Instant::now() + timeout);
    drop(child.stdin.take());
    let _ = permission.shutdown(Shutdown::Both);
    let until = Instant::now() + EXIT_GRACE;
    while Instant::now() < until {
        match child.try_wait() {
            Ok(Some(_)) => return result,
            Ok(None) => std::thread::sleep(Duration::from_millis(10)),
            Err(_) => break,
        }
    }
    let _ = child.kill();
    child.wait()?;
    result
}

#[cfg(test)]
mod tests;
