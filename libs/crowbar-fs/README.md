# crowbar-fs

Pure-Rust filesystem and URI primitives shared across CrowbarOS libraries and apps.

## What it provides

- **FreeDesktop Trash**. Files and Viewer reserve a private `.trashinfo` before
  placing the item in the home Trash. The original path preserves Unix bytes.
  A link can lead to the data directory. Trash itself, its files and info
  directories and the metadata file must be real entries. Restore reads
  bounded metadata, resolves the original folder and chooses a free name
  on collision. Undo also refuses a changed path or redirected parent.
  A cross-filesystem move publishes a staged copy
  before checking the original tree for changes and removing it. Files and
  Trash use the same [placement routines](src/placement.rs).
 An item from another disk is copied, and its
  original is removed only after the copy and its record are written out, so a loss of
  power leaves one of them whole. A move in Files does the same, once for all the items of one paste (`Moves`).
- **Private XDG config persistence (`src/config.rs`)**: `xdg_config_dir`, `crowbar_config_dir`, `crowbar_config_path`, `crowbar_cache_dir`, `write_private_atomic` (`0o700` directories, `0o600` temp files with `O_CREAT | O_EXCL`, `fsync`, atomic `rename`, parent directory sync), `write_atomic` (configurable modes & symlink-ancestor refusal), and `create_private_temp` / `sync_parent_dir`.
- **Covered places (`src/cover.rs`)**: `is_covered` tells whether a sandbox's mount hides a path from this process, as a sandbox does with `~/.config`, so that a caller does not take hidden settings for missing ones. It reads the mount of the nearest folder that exists in `/proc/self/mountinfo`.
- **Document destinations**. `FileTarget` records the directory and regular file seen at open or overwrite review. Publishing syncs a temporary file, verifies those identities and file metadata again, and renames it into place. New files use `RENAME_NOREPLACE`. For existing files the final metadata check and rename are separate operations.
- **FIFO-safe bounded regular-file reads (`src/read.rs`)**: `open_regular_nonblock`, `read_regular_bounded`, and `read_regular_prefix` using `O_NONBLOCK | O_CLOEXEC` and post-open `fstat` regular-file verification.
- **`file://` URI & percent-encoding (`src/uri.rs`)**: byte-preserving RFC-style `parse_file_uri` / `parse_open_path` (rejecting remote hosts, non-file schemes, queries/fragments, malformed escapes, and NUL bytes) plus `percent_decode_strict`, `percent_decode_lenient`, and `percent_encode_path`.
- **Linux `inotify` (`src/inotify.rs`)**: `Inotify`, the one wrapper around the kernel interface: a non-blocking, close-on-exec instance with `add_watch`, `rm_watch`, and a bounded `read` that decodes each `Event` and reports a queue overflow apart from the events. Lever places its own watches on it for directories it knows are there, a thread's project folders and the folder of Base's service report. The parts for following a directory that may not exist yet (`deepest_existing_dir`, `ANCESTOR_MASK`, and `Event::reaction`) are the crate's own, so the watcher below is the only one made of them.
- **Watching directories that may not exist yet (`src/dir_watcher.rs`)**: `DirWatcher`, the one watcher that follows a list of `Target`s (a directory and the names of the entries in it that count) on one `inotify` instance. While a target's directory is missing its watch is on the deepest ancestor that exists, and the watch moves down as directories appear and back up when the one it is on is deleted or moved. `drain` reads what waits within a bound and returns `Drained`: whether a target changed, and each watch the kernel refused as an `Unplaced`, for the caller to report or not. The caller gives the events to ask of a target's own directory. `DirWatcher::keeping` follows one directory and keeps the watch it has until a better one is placed; `DirWatcher::replacing` follows several and places every watch again each time one must move. Input and power use the first. Appearance and the harness session stores use the second. `replace_targets` keeps the same descriptor and queued events on retained directories while adding or removing targets.
- **[Snapshot delivery](src/dir_watcher/snapshot.rs)**. A `SnapshotWatcher` waits for a relevant directory event or a stop signal. It groups events for 60 ms from the first change before asking the caller for a snapshot. The worker sleeps indefinitely between bursts. Sources that support reconnecting can recover an interrupted watch. Only a failed reconnect schedules a retry. Dropping the `WatchHandle` interrupts either wait and joins the thread.
- **New folders (`src/new_folder.rs`)**: `NewFolderParent::check` tells whether a folder can take a new one, with links resolved and each problem named, and `vacant` whether the name is free. `create_missing` returns a `MadeFolder`, which removes only the folder it made and only while it is empty. `PROJECTS_PLACE` is the default parent for a project or a clone, and the only one that may be missing. Lever and the Git action share both.
- **Unfinished files (`src/unfinished.rs`)**: `Unfinished::in_dir` starts a file in the folder it is meant for, with no name there. `publish` syncs it and gives it the first free name, never replacing an entry. A program that is killed before that leaves nothing. On a filesystem that cannot hold such a file, as FAT, it has a hidden temporary name instead, which only a drop removes.
- **Captures (`src/capture.rs`)**: `Kind` is the one place the person's captures' folders are named, `Pictures/Screenshots` for a screenshot and `Videos/Recordings` for a recording, both under their home. It also gives each kind its file names, which `valid_filename` checks. `Kind::draft` opens a `Draft`, a private temporary file in that folder to write to. `Draft::publish` syncs it and gives it a name of its time, never replacing an entry already there. A draft dropped before that leaves nothing behind. `save_screenshot` saves a PNG of at most `MAX_SCREENSHOT_BYTES` this way.

## Test

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```
