//! `crowbar-shell-connect`: connects the separately supervised shell to the
//! compositor without inheriting seat access.
//!
//! It runs as the shell's account, connects to the compositor's Wayland
//! socket and its control channel, makes sure the compositor's account serves
//! both, and becomes the shell with the two connections, as WAYLAND_SOCKET
//! and CROWBAR_SHELL_CONTROL_FD, and with what keeps NVIDIA's driver out of
//! the shell on a machine with no NVIDIA display device.

use crate::sys;
use crowbar_ipc::shell_control;
use crowbar_person::graphics_drivers::driver_environment;
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

const DIRECTORY: &str = "/run/crowbar-trusted/compositor";
const COMPOSITOR: &str = "crowbar-compositor";
const SHELL_PROGRAM: &str = "/usr/local/bin/crowbaros-shell";

/// A connection to the socket at `path`, served by `compositor_uid`. While
/// the compositor is not yet listening, it tries again, `attempts` times in
/// all, `delay` apart.
fn connect(path: &Path, compositor_uid: u32, attempts: u32, delay: Duration) -> io::Result<UnixStream> {
    for _ in 0..attempts {
        match UnixStream::connect(path) {
            Ok(channel) => {
                if sys::peer_uid(&channel)? != compositor_uid {
                    return Err(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        "Wrong compositor service identity",
                    ));
                }
                return Ok(channel);
            }
            Err(e) if matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused) => {
                std::thread::sleep(delay);
            }
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::TimedOut,
        "Compositor service did not become ready",
    ))
}

/// The shell, with its two connections and the drivers' environment.
fn shell(wayland: &UnixStream, control: &UnixStream, drivers: Vec<(String, String)>) -> Command {
    let mut command = Command::new(SHELL_PROGRAM);
    command
        .arg0("crowbaros-shell")
        .env("WAYLAND_SOCKET", wayland.as_raw_fd().to_string())
        .env(shell_control::FD_ENV, control.as_raw_fd().to_string())
        .envs(drivers);
    command
}

/// `crowbar-shell-connect`, as the shell's runit service starts it.
pub(crate) fn main(args: &[String]) -> Result<(), String> {
    if !args.is_empty() {
        return Err("usage: crowbar-shell-connect".into());
    }
    let compositor = sys::require(sys::account_by_name(COMPOSITOR), COMPOSITOR)?;
    let mut channels = vec![];
    for name in ["wayland", "control"] {
        let channel = connect(
            &Path::new(DIRECTORY).join(name),
            compositor.uid,
            100,
            Duration::from_millis(200),
        )
        .map_err(|e| e.to_string())?;
        sys::keep_across_exec(&channel).map_err(|e| e.to_string())?;
        channels.push(channel);
    }
    let error = shell(&channels[0], &channels[1], driver_environment()).exec();
    Err(format!("{SHELL_PROGRAM}: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;
    use tempfile::TempDir;

    const QUICK: Duration = Duration::from_millis(10);

    #[test]
    fn the_shell_connects_to_the_compositors_account() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("wayland");
        let _listener = UnixListener::bind(&path).unwrap();
        assert!(connect(&path, crate::sys::uid(), 3, QUICK).is_ok());
    }

    #[test]
    fn the_shell_gets_its_connections_and_the_drivers_environment() {
        let (wayland, control) = UnixStream::pair().unwrap();
        let drivers = vec![("VK_LOADER_DRIVERS_DISABLE".to_string(), "nvidia_icd.json".to_string())];
        let command = shell(&wayland, &control, drivers);
        let env: Vec<(String, String)> = command
            .get_envs()
            .map(|(k, v)| (k.to_str().unwrap().into(), v.unwrap().to_str().unwrap().into()))
            .collect();
        assert_eq!(command.get_program(), SHELL_PROGRAM);
        for pair in [
            ("WAYLAND_SOCKET", wayland.as_raw_fd().to_string()),
            (shell_control::FD_ENV, control.as_raw_fd().to_string()),
            ("VK_LOADER_DRIVERS_DISABLE", "nvidia_icd.json".to_string()),
        ] {
            assert!(
                env.contains(&(pair.0.to_string(), pair.1.clone())),
                "{pair:?} is missing from {env:?}"
            );
        }
    }

    #[test]
    fn a_socket_served_by_another_account_is_refused() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("wayland");
        let _listener = UnixListener::bind(&path).unwrap();
        let error = connect(&path, crate::sys::uid() + 1, 3, QUICK).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::PermissionDenied);
    }

    #[test]
    fn the_shell_waits_for_the_compositor_and_then_gives_up() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("wayland");
        let started = std::time::Instant::now();
        assert!(connect(&path, crate::sys::uid(), 3, QUICK).is_err());
        assert!(started.elapsed() >= QUICK * 3);
        let late = path.clone();
        let server = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            let listener = UnixListener::bind(&late).unwrap();
            listener.accept().unwrap();
        });
        assert!(connect(&path, crate::sys::uid(), 2_000, QUICK).is_ok());
        server.join().unwrap();
    }
}
