use crate::ActionError;
use crowbar_fs::new_folder::{NewFolderError, NewFolderParent};
pub use crowbar_protocol::launcher::{GitCloneArgs, GitClonePlan};
use crowbar_protocol::lever::DirectoryIdentity;
use rustix::fs::{Mode, OFlags, RenameFlags, open, renameat_with};
use rustix::process::{Pid, Signal, kill_process_group};
use serde::{Deserialize, Serialize};
use std::fs;
use std::os::fd::AsRawFd;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

#[cfg(test)]
mod tests;

const GIT: &str = "/usr/bin/git";

pub enum GitEnvironment<'a> {
    Caller,
    Desktop {
        home: &'a Path,
        runtime_dir: &'a str,
        session_bus: &'a str,
    },
}

impl GitEnvironment<'_> {
    fn home(&self) -> PathBuf {
        match self {
            Self::Caller => std::env::var_os("HOME").unwrap_or_default().into(),
            Self::Desktop { home, .. } => home.to_path_buf(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ClonedRepository {
    pub destination: String,
    #[serde(skip)]
    pub identity: DirectoryIdentity,
}

/// The part of a clone request to change after a refusal.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CloneField {
    Remote,
    Parent,
    Name,
}

impl CloneField {
    pub fn refuses(self, error: ActionError) -> CloneRefusal {
        CloneRefusal { field: self, error }
    }
}

/// Why a clone cannot go ahead, and the part of its request to change.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloneRefusal {
    pub field: CloneField,
    #[serde(flatten)]
    pub error: ActionError,
}

fn displayable(value: &str) -> bool {
    !value
        .chars()
        .any(|c| c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
}

fn host_and_port(host: &str) -> bool {
    let name = match host.split_once(':') {
        Some((name, port)) if port.parse::<u16>().is_ok_and(|p| p != 0) => name,
        Some(_) => return false,
        None => host,
    };
    !name.is_empty() && !name.starts_with('-') && name.bytes().all(|c| c.is_ascii_alphanumeric() || b".-_".contains(&c))
}

pub fn repository_name(remote: &str) -> Result<&str, ActionError> {
    let invalid = || {
        ActionError::invalid_input("Enter an HTTPS or Git SSH address without credentials, or an absolute local path.")
    };
    if remote.len() >= libc::PATH_MAX as usize || !displayable(remote) || remote.contains(['?', '#', '\\']) {
        return Err(invalid());
    }
    let path = if remote.starts_with('/') || remote.starts_with("file:///") {
        let path = remote.strip_prefix("file://").unwrap_or(remote);
        if path.contains("://") {
            return Err(invalid());
        }
        path
    } else {
        let (authority, path) = if let Some(ssh) = remote.strip_prefix("git@") {
            ssh.split_once(':').ok_or_else(invalid)?
        } else {
            let address = remote
                .strip_prefix("https://")
                .or_else(|| remote.strip_prefix("ssh://git@"))
                .ok_or_else(invalid)?;
            address.split_once('/').ok_or_else(invalid)?
        };
        if !host_and_port(authority) || path.contains('@') || remote.chars().any(char::is_whitespace) {
            return Err(invalid());
        }
        path
    };
    let last = path.trim_end_matches('/').rsplit('/').next().unwrap_or_default();
    let name = last.strip_suffix(".git").unwrap_or(last);
    if name.trim().is_empty() || matches!(name, "." | "..") {
        return Err(invalid());
    }
    Ok(name)
}

pub fn validate_clone(args: &GitCloneArgs) -> Result<(), CloneRefusal> {
    repository_name(&args.remote).map_err(|err| CloneField::Remote.refuses(err))?;
    validate_destination(&args.destination)
}

/// Checks how a clone's destination is written, without looking at the disk.
pub fn validate_destination(destination: &str) -> Result<(), CloneRefusal> {
    let usable =
        |part: &str| displayable(part) && !matches!(part, "" | "." | "..") && part.len() <= libc::NAME_MAX as usize;
    let (parent, name) = destination.rsplit_once('/').unwrap_or((destination, ""));
    let absolute = parent.is_empty() || parent.strip_prefix('/').is_some_and(|path| path.split('/').all(usable));
    if !absolute || destination.is_empty() || destination.len() >= libc::PATH_MAX as usize {
        return Err(CloneField::Parent.refuses(ActionError::invalid_input("Choose an absolute path for a new folder.")));
    }
    if !usable(name) {
        return Err(CloneField::Name.refuses(ActionError::invalid_input("Choose another name for the new folder.")));
    }
    Ok(())
}

fn refused_folder(error: &NewFolderError) -> CloneRefusal {
    let message = error.to_string();
    match error {
        NewFolderError::Occupied(_) => CloneField::Name.refuses(ActionError::conflict(message)),
        NewFolderError::LongName => CloneField::Name.refuses(ActionError::invalid_input(message)),
        _ => CloneField::Parent.refuses(ActionError::unavailable(message)),
    }
}

/// Checks the destination as [`clone_repository`] does, and changes nothing.
pub fn check_clone_destination(args: &GitCloneArgs, home: &Path) -> Result<GitClonePlan, CloneRefusal> {
    let (destination, parent) = destination_in(args, home)?;
    Ok(GitClonePlan {
        destination,
        makes_parent: parent.is_missing(),
    })
}

fn destination_in(args: &GitCloneArgs, home: &Path) -> Result<(String, NewFolderParent), CloneRefusal> {
    validate_clone(args)?;
    let destination = Path::new(&args.destination);
    let (Some(parent), Some(name)) = (destination.parent(), destination.file_name()) else {
        return Err(unusable_parent());
    };
    let parent = NewFolderParent::check(parent, home).map_err(|err| refused_folder(&err))?;
    let undisplayable = || {
        CloneField::Parent.refuses(ActionError::unavailable(
            "Choose a parent folder with a displayable path.",
        ))
    };
    if !parent.path().to_str().is_some_and(displayable) {
        return Err(undisplayable());
    }
    let path = parent.vacant(name).map_err(|err| refused_folder(&err))?;
    let path = path.into_os_string().into_string().map_err(|_| undisplayable())?;
    Ok((path, parent))
}

fn unusable_parent() -> CloneRefusal {
    CloneField::Parent.refuses(ActionError::unavailable(
        "Choose an existing, writable parent folder at its full path.",
    ))
}

fn cancelled_error() -> CloneRefusal {
    CloneField::Remote.refuses(ActionError::unavailable("Clone cancelled. You can try again."))
}

fn clone_failed() -> CloneRefusal {
    CloneField::Remote.refuses(ActionError::io(
        "Git could not clone this repository. Check the remote, access and free space, then try again.",
    ))
}

fn wait_for_git(mut child: Child, cancelled: &dyn Fn() -> bool) -> Result<(), CloneRefusal> {
    loop {
        let error = if cancelled() {
            cancelled_error()
        } else {
            match child.try_wait() {
                Ok(Some(status)) => return if status.success() { Ok(()) } else { Err(clone_failed()) },
                Ok(None) => {
                    std::thread::sleep(Duration::from_millis(25));
                    continue;
                }
                Err(_) => clone_failed(),
            }
        };
        let _ = kill_process_group(Pid::from_child(&child), Signal::KILL);
        let _ = child.kill();
        let _ = child.wait();
        return Err(error);
    }
}

fn git_command(remote: &str, staging: &Path, environment: GitEnvironment<'_>) -> Command {
    let mut command = Command::new(GIT);
    command
        .current_dir(staging)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_TERMINAL_PROMPT", "0")
        .args([
            "-c",
            "core.hooksPath=/dev/null",
            "clone",
            "--quiet",
            "--template=",
            "--no-local",
            "--no-recurse-submodules",
            "--",
            remote,
            ".",
        ])
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if remote.starts_with("https://") {
        command
            .env("GIT_ALLOW_PROTOCOL", "https")
            .env("GH_PROMPT_DISABLED", "1");
        match environment {
            GitEnvironment::Caller => {
                for name in ["HOME", "XDG_CONFIG_HOME", "XDG_RUNTIME_DIR", "DBUS_SESSION_BUS_ADDRESS"] {
                    if let Some(value) = std::env::var_os(name) {
                        command.env(name, value);
                    }
                }
            }
            GitEnvironment::Desktop {
                home,
                runtime_dir,
                session_bus,
            } => {
                command
                    .env("HOME", home)
                    .env("XDG_RUNTIME_DIR", runtime_dir)
                    .env("DBUS_SESSION_BUS_ADDRESS", session_bus);
            }
        }
    } else {
        command.env("GIT_CONFIG_NOSYSTEM", "1");
        if remote.starts_with("git@") || remote.starts_with("ssh://") {
            command
                .env("GIT_ALLOW_PROTOCOL", "ssh")
                .env("GIT_SSH_COMMAND", "ssh -o BatchMode=yes -o StrictHostKeyChecking=yes");
            if matches!(environment, GitEnvironment::Caller)
                && let Some(socket) = std::env::var_os("SSH_AUTH_SOCK")
            {
                command.env("SSH_AUTH_SOCK", socket);
            }
        } else {
            command.env("GIT_ALLOW_PROTOCOL", "file");
        }
    }
    command
}

pub fn clone_repository(
    args: &GitCloneArgs,
    environment: GitEnvironment<'_>,
    cancelled: &dyn Fn() -> bool,
) -> Result<ClonedRepository, CloneRefusal> {
    let (path, parent) = destination_in(args, &environment.home())?;
    if cancelled() {
        return Err(cancelled_error());
    }
    if path != args.destination {
        return Err(unusable_parent());
    }
    let made = parent.create_missing().map_err(|_| {
        CloneField::Parent.refuses(ActionError::unavailable(format!(
            "Could not create {}. Check free space and try again.",
            parent.path().display()
        )))
    })?;
    let result = clone_into(args, environment, cancelled);
    if result.is_err()
        && let Some(made) = made
    {
        let _ = made.remove_unused();
    }
    result
}

fn clone_into(
    args: &GitCloneArgs,
    environment: GitEnvironment<'_>,
    cancelled: &dyn Fn() -> bool,
) -> Result<ClonedRepository, CloneRefusal> {
    let destination = Path::new(&args.destination);
    let occupied = || refused_folder(&NewFolderError::Occupied(destination.to_owned()));
    let parent = destination.parent().ok_or_else(unusable_parent)?;
    let name = destination.file_name().ok_or_else(unusable_parent)?;
    let directory = open(
        parent,
        OFlags::DIRECTORY | OFlags::CLOEXEC | OFlags::PATH,
        Mode::empty(),
    )
    .map_err(|_| unusable_parent())?;
    let pinned = format!("/proc/self/fd/{}", directory.as_raw_fd());
    let check_parent = || {
        if fs::read_link(&pinned).is_ok_and(|path| path == parent) {
            Ok(())
        } else {
            Err(unusable_parent())
        }
    };
    check_parent()?;
    let staging = tempfile::Builder::new()
        .prefix(".crowbar-clone-")
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in(&pinned)
        .map_err(|_| unusable_parent())?;
    if cancelled() {
        return Err(cancelled_error());
    }
    let identity = DirectoryIdentity::from(&staging.path().symlink_metadata().map_err(|_| unusable_parent())?);
    let child = git_command(&args.remote, staging.path(), environment)
        .spawn()
        .map_err(|_| {
            CloneField::Remote.refuses(ActionError::unavailable(
                "Could not start Git. Check that Git is installed.",
            ))
        })?;
    wait_for_git(child, cancelled)?;
    check_parent()?;
    if cancelled() {
        return Err(cancelled_error());
    }
    let source = staging.path().file_name().ok_or_else(unusable_parent)?;
    renameat_with(&directory, source, &directory, name, RenameFlags::NOREPLACE).map_err(|err| {
        if err == rustix::io::Errno::EXIST {
            occupied()
        } else {
            unusable_parent()
        }
    })?;
    let _ = staging.keep();
    Ok(ClonedRepository {
        destination: args.destination.clone(),
        identity,
    })
}
