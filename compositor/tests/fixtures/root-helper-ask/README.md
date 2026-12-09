# The root helper's ask channel's contract

Before the root helper acts as root, it asks Fulcrum, and Fulcrum draws the
ask and sends back the person's answer
([ADR 0054](../../../../docs/adr/0054-the-root-helper-acts-on-fulcrums-word-and-fulcrum-draws-every-ask.md)).
The root helper connects to the socket `--root-helper-socket` names, both ends
state the version ([`frames/`](../frames/README.md)), and then each message is
one frame. These files are every message of that channel, written once.
Fulcrum owns them: its reader and its writers are in
[`src/ask/`](../../../src/ask/).

Each file is one JSON document, named `<op>.<direction>.json`, with the case
between the two where an op has more than one.

| Message | File | What it is |
| --- | --- | --- |
| `ask`, the person's | [`ask.person.request.json`](ask.person.request.json) | The ask for an act the person's own program asked for. It names no thread |
| `ask`, a thread's | [`ask.thread.request.json`](ask.thread.request.json) | The ask for an act a thread asked for, with the thread's ID |
| `update` | [`update.request.json`](update.request.json), [`update.reply.json`](update.reply.json) | Changes the act of the person's ask above while it is open. The root helper does not send it yet |
| `cancel` | [`cancel.request.json`](cancel.request.json), [`cancel.reply.json`](cancel.reply.json) | Ends the person's ask above while it is open |
| A refusal | [`error.reply.json`](error.reply.json) | What Fulcrum answers to a request it cannot carry out: here, a `cancel` for an ask that is not open. A peer reads `reply` and that `message` is text. The text is Fulcrum's to word |

An `ask` gets no reply until it is answered. Its answer names the ask's `id`
and carries back the `act` the person was shown, byte for byte:

| Answer | File | When Fulcrum sends it |
| --- | --- | --- |
| `yes` | [`ask.yes.reply.json`](ask.yes.reply.json) | The person said yes to their own ask, after its half second |
| `no`, `refused` | [`ask.no.refused.reply.json`](ask.no.refused.reply.json) | The person refused their own ask |
| `no`, `stopped` | [`ask.no.stopped.reply.json`](ask.no.stopped.reply.json) | A Stop refused the thread's ask while it waited |
| `no`, `no-trusted-fonts` | [`ask.no.no-trusted-fonts.reply.json`](ask.no.no-trusted-fonts.reply.json) | Fulcrum has no root-owned system font to draw the person's ask with |
| `yes`, `yolo-mode` | [`ask.yes.yolo-mode.reply.json`](ask.yes.yolo-mode.reply.json) | YOLO mode is on, so the person's ask is answered with nothing drawn |
| `yes`, `root-allowance` | [`ask.yes.root-allowance.reply.json`](ask.yes.root-allowance.reply.json) | The thread holds a root allowance, so its ask is answered with nothing drawn |

The person's ask is `rh-4242-1` and the thread's is `rh-4242-2`, as the root
helper numbers them: `rh-`, its process ID, and a count. The thread is
`t-0123456789ab`.

## The tests that read them

The channel has two ends, and each end has tests that read these files. A
test compares parsed JSON, so the spacing here means nothing.

| End | Where | What its test holds |
| --- | --- | --- |
| Fulcrum | `fulcrum_takes_and_answers_every_message_of_the_root_helpers_ask_channel`, in [`tests/suite/contract_ask.rs`](../../suite/contract_ask.rs) | Each request is taken and does what it names, and each reply is what Fulcrum sends when the case in the tables above comes about |
| The root helper's messages | `fulcrum_ask_requests_and_replies_are_those_of_fulcrums_ask_contract`, in [`libs/crowbar-ipc/src/root_helper.rs`](../../../../libs/crowbar-ipc/src/root_helper.rs) | `FulcrumAskRequest` writes the `ask` and `cancel` requests, and `FulcrumAskReply` reads each reply as the answer it is. The `update` files are the only ones it leaves unread |
| The root helper | `each_answer_of_fulcrums_ask_contract_is_the_outcome_it_stands_for` and `an_ask_whose_caller_went_is_cancelled_as_fulcrums_ask_contract_writes`, in [`base/helpers/src/root_helper/tests/fulcrum_contract.rs`](../../../../base/helpers/src/root_helper/tests/fulcrum_contract.rs) | `ask_fulcrum_on_socket` sends each `ask` and the `cancel`, under the ID it numbers them by, and takes each answer, with that ID, as the outcome it stands for |

A field renamed at one end fails that end's test. Renamed here to match, it
fails the tests at the other end. Fulcrum's test fails when a file is here
that it does not read, and the root helper's when one is that is not
`update`'s.

The root helper is built in the root Cargo workspace, which does not build
Fulcrum, so Cargo does not count these files among what its crates depend on.
CI's [`classify.py`](../../../../.github/workflows/classify.py) runs their tests
when a file here changes.
