# crowbar-ipc

Shared local IPC primitives for CrowbarOS Rust components (`base/helpers`, `base/notify`,
`lever`, `lever/client`, `apps/shell`, and `apps/studio-settings`):

- **`frames`**: 4-byte big-endian length-prefixed JSON framing, incremental
  `FrameDecoder`, version-1 handshakes, and monotonic deadline `FramedStream`
  I/O. (`compositor/src/frames.rs` stays independent and zero-`serde`.)
- **`line`**: Bounded newline-delimited JSON request/reply exchange over Unix
  stream sockets (`line_exchange`, `line_exchange_stream`, `write_json_line`,
  `read_bounded_line`), with best-effort zeroing of serialized request buffers
  before drop.
- **`notifications`**: The versioned link from the person's notification
  service (`base/notify`) to the shell: `ToShell`, `ToService`, `CloseReason`,
  `Urgency`, how long a card stays (`timeout_for`, `clamp_timeout`), and
  `clean_text`, which both ends use to bound and clean what an app sent.
- **`peer`**: Safe `SO_PEERCRED` peer-UID lookup (`peer_uid`).
- **`protocol`**: Strongly typed `serde` contract for Lever's surface, person,
  and tool sockets (`ClientRequest`, `Reply`, `Event`, `ServerMessage`,
  `DesktopContext`, `TurnWire`, `ActWire`, `RequestWire`, `SubagentWire`,
  `Offer`, `StatusInfo`, and shared formatting/mode helpers).

## Test

```sh
cd libs/crowbar-ipc
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```
