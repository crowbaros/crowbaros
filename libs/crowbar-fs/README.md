# crowbar-fs

Pure-Rust filesystem and URI primitives shared across CrowbarOS libraries and apps.

## What it provides

- **Private XDG config persistence (`src/config.rs`)**: `xdg_config_dir`, `crowbar_config_dir`, `crowbar_config_path`, `write_private_atomic` (`0o700` directories, `0o600` temp files with `O_CREAT | O_EXCL`, `fsync`, atomic `rename`, parent directory sync), `write_atomic` (configurable modes & symlink-ancestor refusal), and `create_private_temp` / `sync_parent_dir`.
- **FIFO-safe bounded regular-file reads (`src/read.rs`)**: `open_regular_nonblock`, `open_regular_nofollow_nonblock`, `read_regular_bounded`, and `read_regular_prefix` using `O_NONBLOCK | O_CLOEXEC` and post-open `fstat` regular-file verification.
- **`file://` URI & percent-encoding (`src/uri.rs`)**: byte-preserving RFC-style `parse_file_uri` / `parse_open_path` (rejecting remote hosts, non-file schemes, queries/fragments, malformed escapes, and NUL bytes) plus `percent_decode_strict`, `percent_decode_lenient`, and `percent_encode_path`.
- **Linux `inotify` (`src/inotify.rs`)**: `Inotify`, the one wrapper around the kernel interface, which the actions library and Lever both watch through (a non-blocking, close-on-exec instance with `add_watch`, `rm_watch`, and a bounded `read` that decodes each `Event` and reports a queue overflow apart from the events), and what every watcher of a directory that may not exist yet shares: `deepest_existing_dir`, `ANCESTOR_MASK`, and `Event::reaction`. Which directories to watch and when to place a watch again stay with the caller.

## Test

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```
