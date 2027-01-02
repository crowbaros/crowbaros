// SPDX-License-Identifier: MIT
//! Shared CrowbarOS pure-Rust filesystem helpers:
//! - Private atomic XDG config writes (`0o700` dirs, `0o600` temp files, `fsync`, atomic rename).
//! - FIFO-safe `O_NONBLOCK` regular-file opens and bounded reads.
//! - Byte-preserving `file://` URI decoding and percent-encoding.
//! - A non-blocking Linux `inotify` instance, with every call into the kernel interface behind it.
//! - A watcher of directories that may not exist yet, on that instance.
//! - A new file that has no name in its folder until it is whole.
//! - Telling a place that is not there from one a sandbox's mount hides.
//! - Where a new folder of the person's may go, and why it may not.
//! - The folders and names of the person's captures, and saving one without replacing another.

pub mod capture;
pub mod config;
#[cfg(target_os = "linux")]
mod cover;
mod destination;
#[cfg(target_os = "linux")]
pub mod dir_watcher;
#[cfg(target_os = "linux")]
pub mod inotify;
pub mod new_folder;
pub mod placement;
pub mod read;
mod rename;
pub mod trash;
mod unfinished;
pub mod uri;

pub use config::{
    PERSON_CONFIG_DIR, WriteOptions, create_private_temp, crowbar_cache_dir, crowbar_config_dir, crowbar_config_path,
    ensure_dir, person_config_dir, person_state_dir, refuse_symlink_ancestors, sync_parent_dir, write_atomic,
    write_atomic_preserving_mode, write_private_atomic, write_private_atomic_if_unchanged, xdg_config_dir,
};
#[cfg(target_os = "linux")]
pub use cover::is_covered;
pub use destination::FileTarget;
pub use read::{
    ReadError, open_dir_beneath_nofollow, open_regular_beneath_nofollow, open_regular_nonblock, read_regular_bounded,
    read_regular_prefix,
};
pub use trash::{move_to_trash, move_to_trash_in, restore_from_trash, restore_from_trash_in};
pub use unfinished::Unfinished;
pub use uri::{
    FileUriError, GNOME_FILES_MIME, KDE_CUT_MIME, URI_LIST_MIME, file_selection, parse_file_uri,
    parse_file_uri_lenient, parse_open_path, percent_decode_lenient, percent_decode_strict, percent_encode_path,
};
