# The unlock authority's channel's contract

Where an unlock authority listens, only its word unlocks the desktop. It
also has Fulcrum ask who the person is, for an
[identity check](../../../README.md#identity-checks), and tells it which
clients run [an app only the person uses](../../../README.md#apps-only-the-person-uses).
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
| `check` | [`check.request.json`](check.request.json) | [`check.password.reply.json`](check.password.reply.json) or [`check.cancelled.reply.json`](check.cancelled.reply.json) |
| `check_again` | [`check-again.request.json`](check-again.request.json) | As `check` |
| `check_passed` | [`check-passed.request.json`](check-passed.request.json) | [`check-passed.reply.json`](check-passed.reply.json) or [`check.cancelled.reply.json`](check.cancelled.reply.json) |
| `tell_programs` | [`tell-programs.request.json`](tell-programs.request.json) | [`tell-programs.reply.json`](tell-programs.reply.json) |
| `program` | [`program.request.json`](program.request.json) | [`program.reply.json`](program.reply.json) |

A request but `check` and `program` names its op and nothing else. `lock` is answered once
every display shows the desktop locked. The authority is sent no events.

`check` shows the card: `app` is the app's name in 20 bytes at most, `sentence`
what a yes allows, and `says`, which may be left out, the words that came with
the request. Its reply waits for the person and holds the password they typed.
Then the authority sends `check_passed`, which takes the card down, or
`check_again`, which says that the password was wrong and waits for another.
The authority is told at once when the person cancels or the desktop locks, in
between too, so the next reply it reads is `cancelled`, to either request.
Closing the connection ends the check.

`tell_programs` makes its connection the one Fulcrum asks about programs. Its
reply waits until there is a process to ask about, and `pid` names it. The
authority answers with `program`, where `person_only` says whether only the
person may use that process's windows. The reply to it is the next process, and
waits the same way. A `program` with nothing asked is refused. When another
connection sends `tell_programs`, the question that was not answered is asked
there again.

[`error.reply.json`](error.reply.json) is what Fulcrum answers to a request
it refuses: here, a `snapshot`, which is the shell's to ask and not the
authority's. The unlock helper reads `reply`, and gives `message` as its own
error. A `check` is refused so while the desktop is locked, and no card shows.
The text is Fulcrum's to word.

## The tests that read them

The channel has two ends, and each end has a test that reads these files. A
test compares parsed JSON, so the spacing here means nothing.

| End | Where | What its test holds |
| --- | --- | --- |
| Fulcrum | `fulcrum_takes_and_answers_every_message_of_the_unlock_authoritys_channel`, in [`tests/suite/contract_unlock.rs`](../../suite/contract_unlock.rs) | Each request is taken and locks or unlocks the desktop or shows the card or is told a program, and each reply is what Fulcrum sends |
| The unlock helper | `the_helper_sends_and_reads_the_messages_of_fulcrums_unlock_authority_contract`, in [`base/helpers/src/unlock.rs`](../../../../base/helpers/src/unlock.rs) | `tell_compositor` sends `lock` and `unlock`, reads `ok` as done, and gives a refusal's `message` as its own error |
| The unlock helper | `the_helper_tells_programs_in_the_messages_of_fulcrums_contract`, in [`base/helpers/src/programs.rs`](../../../../base/helpers/src/programs.rs) | It sends `tell_programs`, and `program` for each process it is asked about |
| The unlock helper | `the_helper_sends_and_reads_the_checks_messages_of_fulcrums_contract`, in [`base/helpers/src/identity_check.rs`](../../../../base/helpers/src/identity_check.rs) | A check sends each `check` request and passes or ends on the reply |

An op renamed at one end fails that end's test. Renamed here to match, it
fails the test at the other end. Each test also fails when a file is here
that it does not read.

The unlock helper is built in the root Cargo workspace, which does not build
Fulcrum, so Cargo does not count these files among what its crates depend on.
CI's [`classify.py`](../../../../.github/workflows/classify.py) runs its tests
when a file here changes.
