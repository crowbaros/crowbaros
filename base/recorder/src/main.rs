// SPDX-License-Identifier: MIT
//! The person's screen recorder: one recording at a time, from Fulcrum's
//! socket for it to a video in the person's folder.

mod bubble;
mod camera;
mod capture;
mod clock;
mod desktop;
mod encode;
mod ffmpeg;
mod footage;
#[cfg_attr(
    all(feature = "test-support", not(test)),
    expect(dead_code, reason = "only the program that measures the GPU paints pictures")
)]
mod gpu;
mod graphics;
mod pace;
mod picture;
mod recording;
mod service;
mod shm;
mod sound;

#[cfg(test)]
mod tests;

use crowbar_ipc::cgroup::DEFAULT_LEVER_CGROUP_PATH;
use crowbar_protocol::recorder::{START_LIMIT, SURFACE_SOCKET, socket_for_caller};
use nix::sys::signal::{SigSet, Signal};
use recording::{HURRIED_LIMIT, Options};
use service::{Door, Service};
use std::ffi::OsString;
use std::fs::{self, DirBuilder, Permissions};
use std::io;
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

const USAGE: &str = "Usage: crowbar-recorder [--surface-socket <path>] --shell-uid <uid> --fulcrum-wayland-socket <path> --home <folder> --devices <folder> [--thread-files <folder>] [--system <folder>] [--udev <folder>]";
/// runit kills a service that has not ended after seven seconds.
const LEAVE_TIMEOUT: Duration = Duration::from_millis(5500);
const _: () = assert!(HURRIED_LIMIT.as_millis() < LEAVE_TIMEOUT.as_millis());
const LAST_NOTICE_TIMEOUT: Duration = Duration::from_millis(500);

struct Arguments {
    surface: PathBuf,
    shell_uid: u32,
    fulcrum: PathBuf,
    home: PathBuf,
    devices: PathBuf,
    thread_files: Option<PathBuf>,
    system: PathBuf,
    udev: PathBuf,
}

impl Arguments {
    fn read(mut words: impl Iterator<Item = OsString>) -> Option<Self> {
        let mut surface = PathBuf::from(SURFACE_SOCKET);
        let (mut shell_uid, mut fulcrum) = (None, None);
        let (mut home, mut devices, mut thread_files) = (None, None, None);
        let (mut system, mut udev) = (PathBuf::from("/sys"), PathBuf::from("/run/udev"));
        while let Some(option) = words.next() {
            let value = words.next()?;
            match option.to_str()? {
                "--surface-socket" => surface = value.into(),
                "--home" => home = Some(PathBuf::from(value)).filter(|home| home.is_absolute()),
                "--devices" => devices = Some(value.into()),
                "--thread-files" => thread_files = Some(PathBuf::from(value)).filter(|folder| folder.is_absolute()),
                "--system" => system = value.into(),
                "--udev" => udev = value.into(),
                "--shell-uid" => shell_uid = Some(value.to_str()?.parse().ok()?),
                "--fulcrum-wayland-socket" => fulcrum = Some(value.into()),
                _ => return None,
            }
        }
        Some(Self {
            surface,
            shell_uid: shell_uid?,
            fulcrum: fulcrum?,
            home: home?,
            devices: devices?,
            thread_files,
            system,
            udev,
        })
    }
}

/// Listen at `socket`, in place of one a recorder left behind.
fn bind(socket: &Path, uid: u32, mode: u32) -> io::Result<UnixListener> {
    if let Ok(existing) = socket.symlink_metadata() {
        if !existing.file_type().is_socket() || existing.uid() != uid {
            return Err(io::Error::other(format!("{} is in use.", socket.display())));
        }
        match UnixStream::connect(socket) {
            Err(error) if error.kind() == io::ErrorKind::ConnectionRefused => fs::remove_file(socket)?,
            _ => return Err(io::Error::other("The recorder is already running.")),
        }
    }
    let listener = UnixListener::bind(socket)?;
    fs::set_permissions(socket, Permissions::from_mode(mode))?;
    Ok(listener)
}

fn private_folder(folder: &Path, uid: u32) -> io::Result<()> {
    DirBuilder::new().recursive(true).mode(0o700).create(folder)?;
    let found = folder.symlink_metadata()?;
    if !found.is_dir() || found.uid() != uid || found.mode() & 0o077 != 0 {
        return Err(io::Error::other(format!("{} is not private.", folder.display())));
    }
    Ok(())
}

fn run(arguments: Arguments) -> io::Result<()> {
    let ending = SigSet::from_iter([Signal::SIGTERM, Signal::SIGINT]);
    ending.thread_block()?;
    let uid = crowbar_ipc::current_euid();
    let person = socket_for_caller(uid);
    private_folder(person.parent().unwrap_or(Path::new("/")), uid)?;
    let person_listener = bind(&person, uid, 0o600)?;
    let surface_listener = bind(&arguments.surface, uid, 0o660)?;
    let fulcrum = Arc::new(capture::Fulcrum::new(arguments.fulcrum));
    let notifier = {
        let fulcrum = Arc::clone(&fulcrum);
        desktop::Notifier::start(move || fulcrum.unlocked())?
    };
    let options = Options {
        fulcrum,
        home: arguments.home,
        thread_files: arguments.thread_files,
        disk: footage::Disk::PERSONS,
        cameras: camera::Places {
            devices: arguments.devices.clone(),
            system: arguments.system,
            udev: arguments.udev,
        },
        devices: arguments.devices,
        routes: |plan, output, feed| Box::new(graphics::Fitting::new(plan, output, feed)),
        start_limit: START_LIMIT,
    };
    let service = Service::new(options, notifier.sender(), DEFAULT_LEVER_CGROUP_PATH.to_owned());
    if let Err(error) = service.recover() {
        eprintln!("Could not look for interrupted recordings: {error}");
    }
    service.listen(person_listener, Door::Person(uid))?;
    service.listen(surface_listener, Door::Shell(arguments.shell_uid))?;
    ending.wait()?;
    service.leave(LEAVE_TIMEOUT);
    for socket in [&person, &arguments.surface] {
        let _ = fs::remove_file(socket);
    }
    notifier.finish(LAST_NOTICE_TIMEOUT);
    Ok(())
}

fn main() -> ExitCode {
    let Some(arguments) = Arguments::read(std::env::args_os().skip(1)) else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    match run(arguments) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("crowbar-recorder: {error}");
            ExitCode::FAILURE
        }
    }
}
