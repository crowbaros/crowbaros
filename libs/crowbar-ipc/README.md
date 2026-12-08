# crowbar-ipc

Shared local IPC primitives for CrowbarOS Rust components (`base/helpers`, `base/launcher`,
`base/notify`, `lever`, `lever/client`, `libs/crowbar-actions`, `apps/shell`, and `apps/studio-settings`):

- **`cgroup`**: Lever's per-thread Linux control group (cgroup v2) path
  contract and `/proc/<pid>/cgroup` parser ([ADR 0050](../../docs/adr/0050-a-thread-has-a-harness-process-and-a-process-group-of-its-own.md),
  [ADR 0054](../../docs/adr/0054-the-root-helper-acts-on-fulcrums-word-and-fulcrum-draws-every-ask.md)).
  Pins Base's delegated subtree (`/sys/fs/cgroup/crowbar-lever`, hierarchy path
  `/crowbar-lever`), Lever's own leaf (`/crowbar-lever/lever`), and each
  thread's directory (`/crowbar-lever/threads/<thread_id>`). Thread directory
  names are 1–255 bytes of ASCII `[A-Za-z0-9_-]` (`is_valid_thread_cgroup_name`),
  which every Lever thread ID (`t-<12 lowercase hex digits>`) satisfies
  literally with no escaping, no `.` / `..` traversal, and no collision with
  cgroup interface files or `.probe-<pid>`. Exposes `thread_cgroup_dir`,
  `cgroup_path_from_dir`, `thread_id_from_proc_cgroup`,
  `thread_id_from_proc_cgroup_bytes_under`, `thread_id_from_cgroup_path`,
  `thread_id_for_pid`, `CgroupCaller`, `caller_from_proc_cgroup`,
  `caller_for_peer_under` (using `SO_PEERPIDFD` when
  supported to rule out PID reuse), and `*_under` variants for custom test
  subtrees: processes in `/crowbar-lever/threads/<thread_id>` (including nested
  subgroups) map to `CgroupCaller::Thread(thread_id)` / `Some(thread_id)`,
  Lever's own `lever` leaf maps to `CgroupCaller::Lever` / `None`, and
  non-thread processes, dead (` (deleted)`) cgroups, non-UTF-8 v2 cgroup names,
  cgroup v1 lines, and malformed or out-of-subtree paths map to
  `CgroupCaller::Other` / `None`.
  Because `/proc/<pid>/cgroup` reports paths relative to the reader's cgroup
  namespace, the contract assumes the reader runs in the initial cgroup
  namespace (as Base's root helper does under runit), so a thread cannot spoof
  its path via `unshare(CLONE_NEWCGROUP)`.
- **`describe`**: The action catalog `crowbar describe` prints
  ([ADR 0049](../../docs/adr/0049-every-act-has-a-name-and-the-person-and-the-agent-call-the-same-one.md)):
  `CatalogDescription`, `ActionDescriptor`, and `DESCRIPTION_SCHEMA_VERSION`.
  `crowbar-actions` builds and prints these types and Lever reads the same
  ones back, so a field has one definition. A reader takes an action that
  leaves out `summary`, `description`, or `output_schema`.
  `ActionDescriptor::secret_inputs` names the input fields whose schema says
  `"writeOnly": true`.
- **`frames`**: 4-byte big-endian length-prefixed JSON framing, incremental
  `FrameDecoder`, version-1 handshakes, and monotonic deadline `FramedStream`
  I/O. (`compositor/src/frames.rs` stays independent and zero-`serde`.)
- **`launcher`**: The wire contract of Base's launcher service
  (`base/launcher`), which the service reads and the shell and
  `crowbar-actions` write: `Request` for the shell's socket and
  `PersonRequest` for the person's, each one line of JSON named by `op`, with
  `PowerAction`; where the sockets are (`SHELL_SOCKET`, `person_socket`,
  `SOCKET_ENV`, `socket_for_caller`); and the limits both ends hold to: the
  longest request each socket reads (`MAX_SHELL_REQUEST_BYTES`,
  `MAX_PERSON_REQUEST_BYTES`), the longest replies (`MAX_REPLY_BYTES`,
  `MAX_THEMES_REPLY_BYTES`, `MAX_ENTRIES_REPLY_BYTES`), the icon square
  (`ICON_EDGE`), a launch's arguments and time (`MAX_LAUNCH_ARGS`,
  `MAX_LAUNCH_ARG_BYTES`, `LAUNCH_TIMEOUT`), and the dock's pins
  (`MAX_DOCK_PINS`). Its tests hold each request to the line its client
  wrote before the types were shared. Replies stay untyped JSON.
- **`line`**: Bounded newline-delimited JSON request/reply exchange over Unix
  stream sockets (`line_exchange`, `line_exchange_stream`, `write_json_line`,
  `read_bounded_line`, `read_buffered_bounded_bytes`), with best-effort zeroing of serialized request buffers
  before drop.
- **`notifications`**: The versioned link from the person's notification
  service (`base/notify`) to the shell: `ToShell`, `ToService`, `CloseReason`,
  `Urgency`, how long a card stays (`timeout_for`, `clamp_timeout`), and
  `clean_text`, which both ends use to bound and clean what an app sent.
- **`peer`**: Safe `SO_PEERCRED` (`peer_cred`, `peer_uid`), `SO_PEERPIDFD`
  (`peer_pidfd`), and `current_euid` identity lookups.
- **`protocol`**: Strongly typed `serde` contract for Lever's surface, person,
  and tool sockets (`ClientRequest`, `Reply`, `Event`, `ServerMessage`,
  `DesktopContext`, `TurnWire`, `ActWire`, `RequestWire`, `SubagentWire`,
  `Offer`, `StatusInfo`, and shared formatting/mode helpers).
- **`request`**: The one line of JSON in and one out on the unlock helper's
  socket and the launcher's: the 4096-byte bound (`MAX_REQUEST`), `read_line`,
  `read_buffered_line`, `parse_object`, and the `refusal` reply.
- **`root_helper`**: Strongly typed version-1 framed wire contract for Base's
  root helper (`/run/crowbar-root-helper/socket`, ADR 0054): `RootRequest`
  (`status`, `act`, `batch`), `RootAct` (`action`, `command`), `CallerIdentity`,
  `RootErrorCode`, and `RootReply` (`status`, `running`, `output`, `ok`, `error`); and
  the root helper's frames to Fulcrum, `FulcrumAskRequest` (`ask`, marked
  `caller` `person` or `thread` with the thread's ID, and `cancel`) and
  `FulcrumAskReply`. It holds the argument rules both ends check: package
  names, snapshot labels, and service names (`is_valid_service_name`), and
  the services Base keeps up (`KEPT_UP_SERVICES`, `service_act_refusal`),
  which `services start` may start and `services stop` and
  `services restart` refuse.

## Test

```sh
cd libs/crowbar-ipc
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```
