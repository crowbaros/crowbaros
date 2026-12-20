// SPDX-License-Identifier: MIT

use crate::{app, disconnected, sys};
use crowbar_actions::idle_art::IdleArtSettings;
use crowbar_fs::{open_regular_beneath_nofollow, read_regular_bounded};
use rustix::{
    event::{PollFd, PollFlags, poll},
    io::Errno,
    net::{RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags, ReturnFlags, SocketType, recvmsg, sockopt},
};
use sha2::{Digest, Sha256};
use std::{
    fmt::Write as _,
    fs,
    io::{self, IoSliceMut, Read, Write},
    mem::MaybeUninit,
    net::Shutdown,
    os::{
        fd::OwnedFd,
        unix::{
            fs::MetadataExt,
            net::{UnixListener, UnixStream},
        },
    },
    path::Path,
    process::{Child, ChildStdout, Command, Stdio},
    time::{Duration, Instant},
};

const SOCKET: &str = "/run/crowbar-idle/socket";
const EDITION: &str = "/usr/local/lib/murmuration";
const PLAYER: &str = "/usr/local/lib/murmuration/fjord";
const PACK: &str = "/usr/local/lib/murmuration/Fjord.pack";
const READY: &[u8] = b"murmuration/1 ready\n";
const GREETING_TIMEOUT: Duration = Duration::from_secs(2);
const EXIT_GRACE: Duration = Duration::from_secs(1);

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
        let _ = std::thread::Builder::new().name("idle-art".into()).spawn(move || {
            for stream in self.listener.incoming() {
                let permission = match stream {
                    Ok(stream) => stream,
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                    Err(_) => break,
                };
                let Some(display) = invitation(&permission, self.compositor) else {
                    continue;
                };
                let Some(settings) = preferences(&person.dir) else {
                    continue;
                };
                if disconnected(&permission) || !verified(Path::new(EDITION), 0) {
                    continue;
                }
                let start = start(&settings, Path::new("/sys/class/power_supply"));
                let command = player(&person);
                let _ = visit(&permission, display, command, start.as_bytes(), GREETING_TIMEOUT);
            }
        });
    }
}

fn invitation(permission: &UnixStream, compositor: u32) -> Option<OwnedFd> {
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
    if message.bytes != 1 || tag[0] != b'1' || message.flags.intersects(ReturnFlags::CTRUNC | ReturnFlags::TRUNC) {
        return None;
    }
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
    Some(display)
}

fn preferences(home: &Path) -> Option<IdleArtSettings> {
    let (input, _) =
        open_regular_beneath_nofollow(home, Path::new(".config/murmuration/idle.json"), Some(1024)).ok()?;
    let mut bytes = Vec::new();
    input.take(1025).read_to_end(&mut bytes).ok()?;
    if bytes.len() > 1024 {
        return None;
    }
    let settings: IdleArtSettings = serde_json::from_slice(&bytes).ok()?;
    settings.validate().ok()?;
    Some(settings)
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

#[cfg(test)]
trait StartRecord {
    fn start(&self, supplies: &Path) -> String;
}

#[cfg(test)]
impl StartRecord for IdleArtSettings {
    fn start(&self, supplies: &Path) -> String {
        start(self, supplies)
    }
}

fn verified(edition: &Path, owner: u32) -> bool {
    let trusted = |meta: &fs::Metadata| meta.uid() == owner && meta.mode() & 0o022 == 0;
    if !edition
        .symlink_metadata()
        .is_ok_and(|meta| meta.is_dir() && trusted(&meta))
    {
        return false;
    }
    let pins = edition.join("pair.sha256");
    if !pins
        .symlink_metadata()
        .is_ok_and(|meta| meta.is_file() && trusted(&meta))
    {
        return false;
    }
    let Ok(expected) = read_regular_bounded(&pins, 256) else {
        return false;
    };
    let mut actual = String::new();
    for name in ["fjord", "Fjord.pack"] {
        let Ok((mut file, meta)) = open_regular_beneath_nofollow(edition, Path::new(name), Some(512 * 1024 * 1024))
        else {
            return false;
        };
        let mut digest = Sha256::new();
        if !trusted(&meta) || meta.len() == 0 || io::copy(&mut file, &mut digest).is_err() {
            return false;
        }
        let _ = writeln!(actual, "{:x}  {name}", digest.finalize());
    }
    actual.as_bytes() == expected
}

fn player(person: &sys::Account) -> Command {
    let mut command = app::app_command(PLAYER, person, &app::system_locale(Path::new(app::LOCALE)));
    command
        .args(["watch", "--desktop-v1", "--pack", PACK, "--state"])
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

fn converse(permission: &UnixStream, child: &mut Child, start: &[u8], deadline: Instant) -> io::Result<()> {
    let (Some(reply), Some(pipe)) = (&mut child.stdout, &mut child.stdin) else {
        return Err(io::Error::other("missing idle player pipes"));
    };
    let mut greeting = [0; READY.len() + 1];
    let mut used = 0;
    while used < READY.len() {
        if !reply_ready(permission, reply, Some(deadline))? || Instant::now() >= deadline {
            return Ok(());
        }
        let n = match reply.read(&mut greeting[used..]) {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            other => other?,
        };
        used += n;
        if n == 0 || !READY.starts_with(&greeting[..used]) {
            return Ok(());
        }
    }
    if disconnected(permission) || disconnected(reply) || Instant::now() >= deadline {
        return Ok(());
    }
    pipe.write_all(start)?;
    reply_ready(permission, reply, None)?;
    Ok(())
}

fn visit(
    permission: &UnixStream,
    display: OwnedFd,
    mut command: Command,
    start: &[u8],
    timeout: Duration,
) -> io::Result<()> {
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
