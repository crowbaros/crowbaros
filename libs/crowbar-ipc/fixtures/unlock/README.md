# The unlock helper's socket's contract

The shell's lock screen sends the password the person typed to Base's unlock
helper, `crowbar-unlock`, which checks it and tells the compositor to unlock
([ADR 0032](../../../../docs/adr/0032-fulcrum-serves-the-shell-and-the-persons-apps.md)).
The shell connects, writes one line of JSON, and reads one line back. These
files are every message of that socket, written once. The types are in
[`src/unlock.rs`](../../src/unlock.rs).

Each file is one JSON document. On the socket it is one line, ended by a
newline. The password in the request is a placeholder.

| File | Who writes it | When |
| --- | --- | --- |
| [`unlock.request.json`](unlock.request.json) | The shell | The person enters a password at the lock screen. The request is the password and nothing else |
| [`unlocked.reply.json`](unlocked.reply.json) | The helper | The password matched and the compositor unlocked the desktop |
| [`wrong-password.reply.json`](wrong-password.reply.json) | The helper | The password did not match, after a pause |
| [`not-the-shell.reply.json`](not-the-shell.reply.json) | The helper | The peer is not the shell's account. Its request is not read |
| [`not-only-a-password.reply.json`](not-only-a-password.reply.json) | The helper | The request has no `password`, one that is not a string, or another field beside it |
| [`not-an-object.reply.json`](not-an-object.reply.json) | The helper | The line is JSON and not an object |
| [`request-cut-short.reply.json`](request-cut-short.reply.json) | The helper | The peer stopped writing before the newline |
| [`request-too-long.reply.json`](request-too-long.reply.json) | The helper | The line is longer than 4096 bytes, newline included |
| [`compositor-refused.reply.json`](compositor-refused.reply.json) | The helper | The password matched and the compositor refused to unlock, with no message of its own |

A reply is `"ok": true`, or `"ok": false` with an `error` that says why. The
shell shows `error` to the person as it is. It takes any reply but
`"ok": true` as a refusal.

Three refusals have words that are not the helper's, so no file holds them:
a compositor that refuses with a message, whose message is the `error`; a
line that is not JSON, whose `error` is the parser's; and a socket that
fails, whose `error` is the system's. Each has the shape of the refusals
here. The two refusals of a line cut short or too long are in the words of
[`crowbar_ipc::line`](../../src/line.rs), which reads the line.

## The tests that read them

The socket has two ends, and each end has a test that reads these files. A
test compares parsed JSON, so the spacing here means nothing.

| Reader | Where | What its test holds |
| --- | --- | --- |
| The types | `the_request_is_the_password_under_its_field_and_nothing_else` and `every_reply_written_out_is_one_the_type_writes_and_reads`, in [`src/unlock.rs`](../../src/unlock.rs) | `UnlockRequest` writes the request, and `UnlockReply` reads each reply and writes it back the same |
| The shell | `the_shell_sends_the_request_and_reads_every_reply_of_the_unlock_helpers_contract`, in [`apps/shell/src/unlock.rs`](../../../../apps/shell/src/unlock.rs) | The shell sends the request, takes `unlocked.reply.json` as an unlock, and gives each other reply's `error` as its own |
| The unlock helper | `the_helper_reads_the_request_and_sends_every_reply_of_the_unlock_sockets_contract`, in [`base/helpers/src/unlock.rs`](../../../../base/helpers/src/unlock.rs) | The helper unlocks on the request, and answers each case above with its file |

A field renamed at one end fails that end's test. Renamed here to match, it
fails the test at the other end. The shell's test and the helper's each fail
when a file is here that it does not read.

Both ends depend on `crowbar-ipc`, so a change to a file here runs their
tests in CI.
