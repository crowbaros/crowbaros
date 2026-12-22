// SPDX-License-Identifier: MIT

use super::{ActionError, DefaultAppsSetArgs, FolderApps, apps};
use crowbar_fs::{FileTarget, ReadError};
use std::io;

fn read(result: Result<String, ReadError>) -> Result<String, ActionError> {
    match result {
        Ok(text) => Ok(text),
        Err(ReadError::NotFound(_)) => Ok(String::new()),
        Err(ReadError::PermissionDenied(_)) => Err(ActionError::permission_denied(
            "Cannot read the default apps. Check the permissions on mimeapps.list and choose Refresh.",
        )),
        Err(ReadError::TooLarge { .. }) => Err(ActionError::corrupt_state(
            "The default apps list exceeds 64 KiB. Shorten mimeapps.list and try again.",
        )),
        Err(ReadError::Io(error)) if error.kind() == io::ErrorKind::InvalidData => Err(ActionError::corrupt_state(
            "The default apps list is not valid UTF-8. Check mimeapps.list and try again.",
        )),
        Err(_) => Err(ActionError::io(
            "Cannot read the default apps. Check that mimeapps.list is a regular file without links and try again.",
        )),
    }
}

pub(super) fn personal(paths: &FolderApps) -> Result<String, ActionError> {
    read(paths.personal_defaults())
}

pub(super) fn system(paths: &FolderApps) -> Result<String, ActionError> {
    read(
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
    lock.try_lock()
        .map_err(|_| ActionError::conflict("Another save is in progress. Try again."))?;
    let target = FileTarget::inspect(&path).map_err(write_error)?;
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
