# The reboot shortcut's message

On a console the kernel sees Ctrl+Alt+Del and tells init, which reboots.
Fulcrum takes the keyboard from the kernel, so it sees the chord instead.
Where `--ctrl-alt-del-socket` names a socket, Fulcrum connects to it and
writes one line. Base's service `crowbar-ctrl-alt-del` listens there as root,
reads that line from Fulcrum's account alone, and sends init the signal the
kernel would have.

[`ctrl-alt-del.request.txt`](ctrl-alt-del.request.txt) is that line, written
once: the bytes `ctrl-alt-del` and a line feed, and nothing else. Fulcrum
writes them and closes the connection. Nothing is answered.

## The tests that read it

Each end has a test that reads this file, byte for byte.

| End | Where | What its test holds |
| --- | --- | --- |
| Fulcrum | `what_is_said_at_the_socket_is_the_reboot_shortcuts_message`, in [`src/backend/tty/input.rs`](../../../src/backend/tty/input.rs) | What Fulcrum writes at the socket is this file's bytes |
| Base's service | `the_request_it_takes_is_fulcrums_reboot_shortcut_message`, in [`base/helpers/src/ctrl_alt_del.rs`](../../../../base/helpers/src/ctrl_alt_del.rs) | The request the service takes is this file's bytes, and the compositor's account saying them is heard |

A message changed at one end fails that end's test. Changed here to match, it
fails the test at the other end.

Base's service is built in the root Cargo workspace, which does not build
Fulcrum, so Cargo does not count this file among what its crates depend on.
CI's [`classify.py`](../../../../.github/workflows/classify.py) runs its tests
when a file here changes.
