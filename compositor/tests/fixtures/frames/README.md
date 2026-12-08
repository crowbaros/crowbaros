# The framing's contract

Every channel of Fulcrum's own carries its messages in frames
([ADR 0035](../../../../docs/adr/0035-fulcrum-draws-every-ask-and-holds-what-the-agent-may-take.md)):
the shell's control channel, the unlock authority's, and the root helper's
ask channel. A frame is its message's length in bytes, as four bytes with the
most significant first, and then the message, which is JSON in UTF-8. Nothing
comes between frames.

A channel opens with the version. The peer's first frame states it and
nothing else, Fulcrum answers with the same frame, and the channel goes on
with messages. A peer whose first frame is anything else is closed, and sent
nothing.

These files are the bytes of two frames, written once. Fulcrum owns them: its
framing is [`src/frames.rs`](../../../src/frames.rs).

| File | The frame | Its message |
| --- | --- | --- |
| [`version.hex`](version.hex) | The frame that states version 1, as each end sends it first | `{"version":1}`, 13 bytes |
| [`message.hex`](message.hex) | One message after the versions | `{"reply":"error","message":"no op \"café\""}`, 45 bytes: its `é` is two, so a length counted in characters is one short |

Each file is the frame's bytes in order, each byte as two hexadecimal digits,
with spaces and line ends between them that mean nothing. The first line is
the length.

## The tests that read them

The framing has two ends, and each end has a test that reads these files.

| End | Where | What its test holds |
| --- | --- | --- |
| Fulcrum | `frames::tests`, in [`src/frames.rs`](../../../src/frames.rs) | `frame` and `version` write exactly these bytes, and `Unread` and `stated_version` read them back, a byte at a time and one frame after the other |
| Every peer | `encode_frame`, `FrameDecoder`, and `states_version`, in [`libs/crowbar-ipc/src/frames/`](../../../../libs/crowbar-ipc/src/frames/) | The same of the framing the shell, the unlock helper, and the root helper use |

`crowbar-ipc` is built in the root Cargo workspace, which does not build
Fulcrum, so Cargo does not count these files among what its crates depend on.
