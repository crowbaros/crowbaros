// SPDX-License-Identifier: MIT

use super::{ActionError, DefaultAppsSetArgs, FolderApps, apps};
use crowbar_fs::{FileTarget, ReadError};
use std::fs::TryLockError;
use std::io;
use std::path::Path;

fn read(file: &str, result: Result<String, ReadError>) -> Result<String, ActionError> {
    match result {
        Ok(text) => Ok(text),
        Err(ReadError::NotFound(_)) => Ok(String::new()),
        Err(ReadError::PermissionDenied(_)) => Err(ActionError::permission_denied(format!(
            "Cannot read {file}. Check its permissions and try again."
        ))),
        Err(ReadError::TooLarge { .. }) => Err(ActionError::corrupt_state(format!(
            "{file} exceeds 64 KiB. Shorten the list and try again."
        ))),
        Err(ReadError::Io(error)) if error.kind() == io::ErrorKind::InvalidData => Err(ActionError::corrupt_state(
            format!("Cannot read {file}. Save the list as UTF-8 and try again."),
        )),
        Err(_) => Err(ActionError::io(format!(
            "Cannot read {file}. Check its owner and make sure it is a regular file without links."
        ))),
    }
}

pub(super) fn personal(paths: &FolderApps) -> Result<String, ActionError> {
    read("~/.config/mimeapps.list", paths.personal_defaults())
}

pub(super) fn system(paths: &FolderApps) -> Result<String, ActionError> {
    read(
        apps::SYSTEM_MIMEAPPS,
        crowbar_fs::read_regular_bounded(&paths.system_mimeapps, apps::MAX_DESKTOP_ENTRY_BYTES)
            .and_then(|data| String::from_utf8(data).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e).into())),
    )
}

fn write_error(error: io::Error) -> ActionError {
    if error.kind() == io::ErrorKind::PermissionDenied {
        ActionError::permission_denied(
            "Cannot save default apps in ~/.config. Allow writes to that folder and try again.",
        )
    } else {
        ActionError::io("Cannot save default apps. Check ~/.config/mimeapps.list and try again.")
    }
}

pub(super) fn save(paths: &FolderApps, args: &DefaultAppsSetArgs) -> Result<String, ActionError> {
    let path = paths.personal_mimeapps();
    let dir = path
        .parent()
        .ok_or_else(|| ActionError::unavailable("Cannot find the settings folder."))?;
    crowbar_fs::refuse_symlink_ancestors(dir).map_err(write_error)?;
    crowbar_fs::ensure_dir(dir, 0o700).map_err(write_error)?;
    let lock = std::fs::File::open(dir).map_err(write_error)?;
    lock.try_lock().map_err(|error| match error {
        TryLockError::WouldBlock => ActionError::conflict("Another save is in progress. Try again."),
        TryLockError::Error(error) => write_error(error),
    })?;
    let saved = replace(paths, args, &path);
    lock.unlock().map_err(write_error).and(saved)
}

fn replace(paths: &FolderApps, args: &DefaultAppsSetArgs, path: &Path) -> Result<String, ActionError> {
    let target = FileTarget::inspect(path).map_err(write_error)?;
    let original = personal(paths)?;
    let next = apps::set_defaults(&original, args.category.mimes(), &args.id);
    if next.len() as u64 > apps::MAX_DESKTOP_ENTRY_BYTES {
        return Err(ActionError::corrupt_state(
            "The change would exceed 64 KiB. Shorten mimeapps.list and try again.",
        ));
    }
    if original != next {
        target.write(next.as_bytes()).map_err(|error| {
            if target.verify().is_err() {
                ActionError::conflict("The default apps changed. Refresh the list and try again.")
            } else {
                write_error(error)
            }
        })?;
    }
    Ok(next)
}
