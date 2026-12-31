# crowbar-ipc

Shared local IPC primitives for CrowbarOS Rust components (`base/helpers`, `base/identity`, `base/launcher`,
`base/notify`, `lever`, `lever/client`, `libs/crowbar-actions`, `libs/crowbar-actions/cli`,
`libs/crowbar-vendor-apps`, `libs/crowbar-protocol`,
`apps/shell`, `apps/lever-settings`, and `apps/studio-settings`): the transport, the checks
of who is at the other end of a socket, and the root helper's own wire contract.

The desktop's other wire contracts (Lever's protocol, the launcher's requests,
the notification link, and the action catalog) are
[`crowbar-protocol`](../crowbar-protocol/README.md), which depends on this
crate. This crate never depends on it, and `crowbar-helpers`, which holds the
root helper, links this crate and never that one, so a change to one of those
contracts is not compiled into the process that acts as root (`xtask` checks
both, [the layers](../../docs/architecture.md)).

- **`cgroup`**: Lever's per-thread Linux control group (cgroup v2) path
  contract, the group of the person's buses, and the `/proc/<pid>/cgroup`
  parser.
  Pins Base's delegated subtree (`/sys/fs/cgroup/crowbar-lever`, hierarchy path
  `/crowbar-lever`), Lever's own leaf (`/crowbar-lever/lever`), and each
  thread's directory under `threads/<thread_id>` or
  `threads/.projects/<project_id>/<thread_id>`. Thread directory
  names are 1–255 bytes of ASCII `[A-Za-z0-9_-]` (`is_valid_thread_cgroup_name`),
  which every Lever thread ID (`t-<12 lowercase hex digits>`) satisfies
  literally with no escaping, no `.` / `..` traversal, and no collision with
  cgroup interface files or `.probe-<pid>`. Exposes `thread_cgroup_dir`,
  `cgroup_path_from_dir`, `thread_scope_from_proc_cgroup_under`,
  `thread_id_from_proc_cgroup_under`,
  `thread_id_from_proc_cgroup_bytes_under`, `thread_id_from_cgroup_path`,
  `thread_id_for_pid_under`, `CgroupCaller`, `caller_from_proc_cgroup_under`,
  `caller_for_peer_under` (using `SO_PEERPIDFD` when
  supported to rule out PID reuse), and `*_under` variants for custom test
  subtrees. Processes in either kind of thread directory, including nested
  subgroups, map to `CgroupCaller::Thread(thread_id)` / `Some(thread_id)`,
  Lever's own `lever` leaf maps to `CgroupCaller::Lever` / `None`, and
  everything else maps to no thread. Of that, a path inside Lever's subtree,
  dead (` (deleted)`) and non-UTF-8 ones included, and a file that cannot be
  parsed map to `CgroupCaller::UnderLever`. A path at or below `/crowbar-bus`
  (`BUS_CGROUP_PATH`), dead ones included, maps to `CgroupCaller::StartedByBus`:
  one of the person's buses, or a program one started for the person or for a
  thread. Any other path maps to `CgroupCaller::Other`, the person's own
  program. The launcher service makes that group (`BUS_CGROUP_DIR`), and root
  keeps it.
  Because `/proc/<pid>/cgroup` reports paths relative to the reader's cgroup
  namespace, the contract assumes the reader runs in the initial cgroup
  namespace (as Base's root helper does under runit), so a thread cannot spoof
  its path via `unshare(CLONE_NEWCGROUP)`.
- **`frames`**: 4-byte big-endian length-prefixed JSON framing, incremental
  `FrameDecoder`, version-1 handshakes, and monotonic deadline `FramedStream`
  I/O. `version_frame` is the one builder of the frame that states a version,
  `{"version": n}`, which each end of a channel writes first:
  `states_version` reads its payload back, and `state_version` is the
  blocking handshake. A message longer than a sender's frames goes in parts
  (`try_encode_frame_parts`): each part is a frame of `PART_MARK` (`0x1e`)
  and at least one byte more, and the next frame that is no part ends the
  message. `FrameDecoder`, `read_frame_bytes`, and `FramedStream` join the
  parts on every socket, and their limit is the length of the whole message.
  No JSON text holds `0x1e`, so a frame of JSON is never taken for a part.
  (`compositor/src/frames.rs` stays independent and zero-`serde`.)
- **`identity_check`**: What Base's identity service asks of its unlock helper
  (`Request`, `CheckReply`, `Offered`, `SOCKET`, the service's `ACCOUNT`), and `Action`,
  the list of every [identity check](../../base/README.md#identity-checks) there is:
  its name on the bus, the one program of an app's system files it belongs to, and
  the sentence the person reads.
- **`line`**: Bounded newline-delimited JSON request/reply exchange over Unix
  stream sockets (`line_exchange_with_timeouts`, `line_exchange_stream`, `write_json_line`,
  `read_bounded_line`, `read_buffered_bounded_bytes`), with best-effort zeroing of serialized request buffers
  before drop. The unlock helper and launcher's shell socket accept an
  initial JSON request up to 4096 bytes (`MAX_REQUEST`). The person's
  launch socket accepts up to 64 KiB (`MAX_LAUNCH_REQUEST_BYTES`).
  The module supplies `parse_request_object` and the `refusal` reply.
  The launcher's [appearance watch](../../base/launcher/README.md#what-it-serves-the-shell)
  and native palette watches reply with streams of lines. The shell sends
  lock updates on its watch. Other requests receive one line.
- **`login`**: Whether a peer came from a login, a text console or SSH, by
  the kernel's login user ID (`peer_login_uid`, `login_uid_from`,
  `NO_LOGIN_UID`), which the root helper reads to tell an act off the desktop.
- **`package_use`**: Whether a program XBPS knows nothing of uses a Void package.
  `PackageFiles` holds a package's files and the names of its programs and
  libraries, and says whether whatever uses it has to name it. `UseSearch` finds
  those names in other files. The root helper
  searches the system's files with it and the vendor-app installer the apps', so
  both decide alike which packages an update may remove.
- **`peer`**: Safe `SO_PEERCRED` (`peer_cred`, `peer_uid`), `SO_PEERPIDFD`
  (`peer_pidfd`), and `current_euid` identity lookups.
- **`process`**: When a process started, in clock ticks since boot, read
  from the 22nd field of `/proc/<pid>/stat` (`start_time`, and
  `start_time_from` for the text), so a process ID kept with it is not taken
  for a later process with the same ID. Lever and the vendor-app installer
  read it here. `peer_invocation` identifies the terminal session or
  detached parent shared by successive desktop preview commands. It
  reads the peer's process record with the socket's pidfd when available.
- **`root_helper`**: Strongly typed version-1 framed wire contract for Base's
  root helper (`/run/crowbar-root-helper/socket`): `RootRequest`
  (`status`, `act`, `batch`), `RootAct` (`action`, `command`), `CallerIdentity`,
  `RootErrorCode`, and `RootReply` (`status`, `check_selection`, `running`, `output`, `step`, `your_turn`, `ok`, `error`); and
  the root helper's frames to Fulcrum, `FulcrumAskRequest` (`ask`, marked
  `caller` `person` or `thread` with the thread's ID, and `cancel`) and
  `FulcrumAskReply`. It holds the argument rules both ends check: package
  names, snapshot labels, service names (`is_valid_service_name`), and the
  names Base gives core dumps (`core_program`, with `CORES_DIR` and
  `CORES_IN_HOME`), and
  the services Base keeps up (`KEPT_UP_SERVICES`, `service_act_refusal`),
  which `services start` may start and `services stop`,
  `services restart` and `services disable` refuse. For changes from a system copy it holds which
  files may be changed at all (`applied_path`, `applied_owner`,
  `applied_attributes`, `applied_mode`, `applied_text` and their limits, each
  refusal an `AppliedFileRule`), so that `system-copy changes` and the root
  helper never disagree. A delegated selection names its `delegated_copy`.
  Fulcrum sees `require_person`. After a yes, `check_selection` carries the
  record ID and `SelectionCheck` answers whether the files still match.
  The helper can report `not-applied` if it cannot start that record.
  `misleads` and `unseen` say which characters would show
  a person something other than what is there. It also holds each named act once,
  for the helper and its callers alike: `RootAction` (the twenty thing and act
  pairs), the argument keys, the `RootAct` constructors that build each
  request, and the result each act answers with (`Snapshot`,
  `SnapshotInventory`, `SnapshotChange`, `ServiceActResult`, `CoreCopy`,
  `PowerActResult`, `SoftwareResult`, `SoftwareUpdateResult`, `TimeZoneChange`,
  `AppliedChanges`, `AppliedRecords`, `UpdateAnswer`). For an update of everything
  it holds what a caller may ask for (`UpdateRequest`), its answer to
  `your_turn` (`UpdateTurn`) and the label its snapshot
  has (`update_snapshot_label`, `is_update_snapshot_label`),
  `RESTORE_WAITS`, why software stays as it is until the restart that goes back
  to a snapshot, and
  `STORAGE_TOP`, where the snapshot helper mounts the whole of the person's
  storage, which Studio Settings leaves out of the volumes it lists. A caller's
  end of the socket is here once as well: `Exchange` makes the handshake at
  the contract's version, sends one request, and reads the replies one at a
  time (`begin`, `next_reply`, `next_reply_before`, `wait_without_limit`,
  `answer_password`), and `BeginError` says which of the first two steps
  failed. What a caller does with a reply, how long it waits, who it takes
  the peer to be, and what it reports are its own: `crowbar-actions` asks
  for a password at a terminal, and Lever refuses one.
- **`secret`**: `Secret`, a buffer for the person's password that has all the
  room it will ever have from the start, never moves, and is zeroed when
  dropped, and `wipe`, which zeroes bytes with writes the compiler may not
  leave out.
- **`settings_bridge`**: `SOCKET_ENV`, the name of the environment variable
  (`CROWBAR_DISPLAY_SOCKET`) that names the socket of Fulcrum's settings
  bridge, and `DEFAULT_SOCKET_PATH`, where the socket is on Base. They are
  here, and not in `crowbar-protocol` with the bridge's requests and replies,
  because `crowbar-person` sets the variable for every app and is linked into
  the root helper.
- **`shell_control`**: `FD_ENV`, the name of the environment variable
  (`CROWBAR_SHELL_CONTROL_FD`) in which `crowbar-shell-connect` hands the
  shell its control channel to Fulcrum, and `adopt`, which takes the
  descriptor that value names as the shell's socket and marks it
  close-on-exec. It is here, and not in `crowbar-protocol`, because
  `crowbar-helpers` sets the variable.
- **`unlock`**: The one line of JSON the shell's lock screen writes on the
  unlock helper's socket and the one line the helper answers:
  `UnlockRequest`, which the shell writes, `PASSWORD_FIELD`, by which the
  helper lifts the password out of a line it wipes, and `UnlockReply`, which
  the helper writes and the shell reads. Every message is written out once
  in [`fixtures/unlock/`](fixtures/unlock/README.md), which the tests here,
  the shell's, and the helper's read.

## Test

```sh
cd libs/crowbar-ipc
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```
