// SPDX-License-Identifier: MIT
use super::{Account, CommandRunner, app};
use crowbar_protocol::launcher::{FILES_DESKTOP, FILES_REVEAL_ENV, FileRefusal, MAX_LAUNCH_ARG_BYTES};
use std::{
    io::{self, Read},
    os::unix::fs::PermissionsExt,
    path::{Component, Path},
};

fn unavailable(error: io::Error) -> FileRefusal {
    match error.kind() {
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory => FileRefusal::Missing,
        _ => FileRefusal::Unavailable,
    }
}

fn desktop_entry(path: &Path) -> bool {
    path.file_name().is_some_and(|name| {
        let name = name.as_encoded_bytes().trim_ascii_end();
        name.last_chunk::<8>()
            .is_some_and(|end| end.eq_ignore_ascii_case(b".desktop"))
            || name
                .last_chunk::<7>()
                .is_some_and(|end| end.eq_ignore_ascii_case(b".kdelnk"))
    })
}

fn program(path: &Path) -> Result<bool, FileRefusal> {
    let (file, meta) = crowbar_fs::open_regular_nonblock(path, None).map_err(|error| match error {
        crowbar_fs::ReadError::NotFound(_) => FileRefusal::Missing,
        _ => FileRefusal::Unavailable,
    })?;
    if meta.permissions().mode() & 0o111 != 0 {
        return Ok(true);
    }
    const LIMIT: usize = 8192;
    let mut bytes = Vec::new();
    file.take(LIMIT as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(unavailable)?;
    let truncated = bytes.len() > LIMIT;
    bytes.truncate(LIMIT);
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
    let shebang = bytes.starts_with(b"#!") && !bytes.starts_with(b"#![");
    Ok(shebang
        || bytes.starts_with(b"\x7fELF")
        || (bytes.starts_with(b"MZ") && bytes.contains(&0))
        || crowbar_actions::apps::could_be_desktop_entry(bytes, truncated))
}

pub(super) fn open(
    raw: &str,
    show_in_files: bool,
    person: &Account,
    runner: &mut dyn CommandRunner,
) -> Result<(), FileRefusal> {
    let path = Path::new(raw);
    if !path.is_absolute() || raw.len() > MAX_LAUNCH_ARG_BYTES || raw.chars().any(char::is_control) {
        return Err(FileRefusal::Unavailable);
    }
    let target = path.canonicalize().map_err(unavailable)?;
    let meta = target.metadata().map_err(unavailable)?;
    if !meta.is_dir() && !meta.is_file() {
        return Err(FileRefusal::Unavailable);
    }
    let files = show_in_files
        || meta.is_dir()
        || meta.permissions().mode() & 0o111 != 0
        || desktop_entry(path)
        || desktop_entry(&target)
        || program(&target)?;
    let mut command = if files {
        let location = if path.components().any(|part| part == Component::ParentDir) {
            match (path.parent(), path.file_name()) {
                (Some(parent), Some(name)) => parent.canonicalize().map_err(unavailable)?.join(name),
                _ => target,
            }
        } else {
            path.to_owned()
        };
        let location = location
            .into_os_string()
            .into_string()
            .map_err(|_| FileRefusal::Unavailable)?;
        let mut command = app::launch_command(Path::new(FILES_DESKTOP), &[location], person);
        command.env(FILES_REVEAL_ENV, "1");
        command
    } else {
        let mut command = app::app_command("/usr/bin/gio", person, &app::system_locale(Path::new(app::LOCALE)));
        command.args(["open", "--"]).arg(target);
        command
    };
    runner
        .launch_with_output(&mut command, app::LaunchOutput::Discard)
        .map_err(|_| FileRefusal::Unavailable)
}
