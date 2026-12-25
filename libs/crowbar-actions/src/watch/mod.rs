// SPDX-License-Identifier: MIT
//! Event-driven Linux `inotify` watcher for setting files on disk.
//!
//! Programs that show a setting on screen (such as Studio Settings) watch the
//! config directory where actions atomically commit files. Because the config
//! directory may not exist yet on a fresh account, [`DirFileWatcher`] watches
//! the deepest existing ancestor and promotes the watch as directories appear.

mod entries;
mod files;
mod inotify;
#[cfg(test)]
mod sequences;
mod settings;
#[cfg(test)]
mod tests;

pub use entries::LauncherEntriesWatcher;
pub use files::FileWatcher;
pub(crate) use files::{Stamp, stamp};
pub use inotify::DirFileWatcher;
pub use settings::{
    AppearanceSnapshot, AppearanceWatchHandle, AppearanceWatcher, DefaultAppsWatcher, IdleArtSnapshot, IdleArtWatcher,
    InputSnapshot, InputWatcher, PowerSnapshot, PowerWatcher, SpellingWatcher, TimeFormatWatcher, WatchHandle,
    ZoneSuggestionsWatcher,
};
