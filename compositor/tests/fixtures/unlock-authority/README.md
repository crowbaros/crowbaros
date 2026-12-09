# The unlock authority's channel's contract

Where an unlock authority listens, only its word unlocks the desktop
([ADR 0032](../../../../docs/adr/0032-fulcrum-serves-the-shell-and-the-persons-apps.md)).
The unlock helper, `crowbar-unlock`, connects to the socket `--unlock-socket`
names, both ends state the version ([`frames/`](../frames/README.md)), and
then each message is one frame. These files are every message of that
channel, written once. Fulcrum owns them: its reader is `authority_request`,
in [`src/control/requests.rs`](../../../src/control/requests.rs).

Each file is one JSON document, named `<op>.<direction>.json`.

| Op | Request | Reply |
| --- | --- | --- |
| `lock` | [`lock.request.json`](lock.request.json) | [`lock.reply.json`](lock.reply.json) |
| `unlock` | [`unlock.request.json`](unlock.request.json) | [`unlock.reply.json`](unlock.reply.json) |

A request names its op and nothing else. `lock` is answered once every
display shows the desktop locked. The authority is sent no events.

[`error.reply.json`](error.reply.json) is what Fulcrum answers to a request
it refuses: here, a `snapshot`, which is the shell's to ask and not the
authority's. The unlock helper sends nothing that draws a refusal. It reads
`reply`, and gives `message` as its own error. The text is Fulcrum's to word.

## The tests that read them

The channel has two ends, and each end has a test that reads these files. A
test compares parsed JSON, so the spacing here means nothing.

| End | Where | What its test holds |
| --- | --- | --- |
| Fulcrum | `fulcrum_takes_and_answers_every_message_of_the_unlock_authoritys_channel`, in [`tests/suite/contract_unlock.rs`](../../suite/contract_unlock.rs) | Each request is taken and locks or unlocks the desktop, and each reply is what Fulcrum sends |
| The unlock helper | `the_helper_sends_and_reads_the_messages_of_fulcrums_unlock_authority_contract`, in [`base/helpers/src/unlock.rs`](../../../../base/helpers/src/unlock.rs) | `tell_compositor` sends each request, reads `ok` as done, and gives a refusal's `message` as its own error |

An op renamed at one end fails that end's test. Renamed here to match, it
fails the test at the other end. Each test also fails when a file is here
that it does not read.

The unlock helper is built in the root Cargo workspace, which does not build
Fulcrum, so Cargo does not count these files among what its crates depend on.
CI's [`classify.py`](../../../../.github/workflows/classify.py) runs its tests
when a file here changes.
