# The root helper's ask channel's contract

Before the root helper acts as root, it asks Fulcrum, and Fulcrum draws the
ask and sends back the person's answer.
The root helper connects to the socket `--root-helper-socket` names, both ends
state version 2 ([`frames/`](../frames/README.md)), and then each message is
one frame. These files are every message of that channel, written once.
Fulcrum owns them: its reader and its writers are in
[`src/ask/`](../../../src/ask/).

Each file is one JSON document, named `<op>.<direction>.json`, with the case
between the two where an op has more than one.

| Message | File | What it is |
| --- | --- | --- |
| `ask`, the person's | [`ask.person.request.json`](ask.person.request.json) | The ask for an act the person's own program asked for. It names no thread |
| `ask`, a thread's | [`ask.thread.request.json`](ask.thread.request.json) | The ask for an act a thread asked for, with the thread's ID |
| `ask`, a batch | [`ask.batch.request.json`](ask.batch.request.json) | The ask for an ordered list of acts the person's own program asked for, behind one yes |
| `ask`, files from a system copy | [`ask.files.request.json`](ask.files.request.json) | The longest ask `system-copy apply` or `system-copy undo` raises: 16 files and 120 changed lines in 25 sections, each of at most 16 rows |
| `ask`, a delegate’s selection | [`ask.delegate.request.json`](ask.delegate.request.json) | The files selected from the delegate’s named system copy require the person’s own answer |
| `ask`, a whole update | [`ask.update.request.json`](ask.update.request.json) | The ask for `software update-everything`: a snapshot and the one that goes after it, Void's packages, the packages one app needs, and what is cleaned up |
| `update` | [`update.request.json`](update.request.json), [`update.reply.json`](update.reply.json) | Changes the act of the person's ask above while it is open. The root helper does not send it yet |
| `cancel` | [`cancel.request.json`](cancel.request.json), [`cancel.reply.json`](cancel.reply.json) | Ends the person's ask above while it is open |
| `yolo`, timed | [`yolo.timed.request.json`](yolo.timed.request.json), [`yolo.reply.json`](yolo.reply.json) | YOLO mode's record says it is on until `until`, a Unix time in whole seconds |
| `yolo`, until off | [`yolo.until-off.request.json`](yolo.until-off.request.json), [`yolo.reply.json`](yolo.reply.json) | YOLO mode's record says it is on until it is turned off |
| `yolo`, off | [`yolo.off.request.json`](yolo.off.request.json), [`yolo.reply.json`](yolo.reply.json) | YOLO mode's record says it is off |
| A refusal | [`error.reply.json`](error.reply.json) | What Fulcrum answers to a request it cannot carry out: here, a `cancel` for an ask that is not open. A peer reads `reply` and that `message` is text. The text is Fulcrum's to word |

An ask's `act` is the words the card shows, which the root helper writes and
Fulcrum draws in fixed slots.
One act is an object with a `title`, a `sentence` when it has one, and its
`rows`. A row is a `label`, its `value`, and `machine`, which says whether
the value is machine text, set in monospace, or words. A batch is an object
with a `title` and its `acts`, in order, each one act as above. With
`require_person: true`, even YOLO mode and a root allowance leave it waiting
for the person. Fulcrum echoes the field in the answer. Nothing else
is in an act: Fulcrum refuses a field it does not know.

Changed files are one act of the root helper's, shown in the same shape as a
batch. The first of its `acts` has a row for every file, and says in its
`sentence` what the whole act does. Each of the others is a file, or the rest of
one with more lines than an act has rows.
An app's system files are shown so too: the first of the `acts` says what
changes, and the others name every file. In a batch with other acts these are
numbered parts, and the `title` counts both, as in `2 acts as root, in 9 parts`.
A whole update is one act too: each of its `acts` is a part of it, and its
`title` says what it is in place of a count.

An `ask` gets no reply until it is answered. Its answer names the ask's `id`
and carries back the `act` the person was shown, every word of it byte for
byte:

| Answer | File | When Fulcrum sends it |
| --- | --- | --- |
| `yes` | [`ask.yes.reply.json`](ask.yes.reply.json) | The person said yes to their own ask, after its half second |
| `yes`, a delegate’s selection | [`ask.yes.delegate.reply.json`](ask.yes.delegate.reply.json) | The person said yes to those files and lines |
| `no`, `refused` | [`ask.no.refused.reply.json`](ask.no.refused.reply.json) | The person refused their own ask |
| `no`, `stopped` | [`ask.no.stopped.reply.json`](ask.no.stopped.reply.json) | A Stop refused the thread's ask while it waited |
| `no`, `no-trusted-fonts` | [`ask.no.no-trusted-fonts.reply.json`](ask.no.no-trusted-fonts.reply.json) | Fulcrum has no root-owned system font to draw the person's ask with |
| `yes`, `yolo-mode` | [`ask.yes.yolo-mode.reply.json`](ask.yes.yolo-mode.reply.json) | YOLO mode is on, so the person's ask is answered with nothing drawn |
| `yes`, `root-allowance` | [`ask.yes.root-allowance.reply.json`](ask.yes.root-allowance.reply.json) | The thread holds a root allowance, so its ask is answered with nothing drawn |

The root helper sends a `yolo` request when it connects, and once in answer
to each `yolo` event below, in order, saying what the record holds after it,
and at no other time. At a timed YOLO mode's deadline it removes the rule and
sends nothing: Fulcrum ends the mode itself and sends its off event, which
the root helper answers. Only the root helper's own rule is ever recorded
as on, so a record never says on unless the person said yes. The connection
that sent the latest keeps the record, and is the only one sent the `yolo`
events;
while none has, or once it has closed, no connection keeps it. A record
whose `until` has passed says off. Fulcrum counts the events it sent the
keeper that the keeper has not answered, and each record from the keeper
answers the oldest of them:

- With none outstanding, Fulcrum holds YOLO mode as the record says.
- A record that answers an event before the last changes nothing.
- The record that answers the last event is the record. Where it says
  otherwise than that event, the root helper could not record it, and
  Fulcrum holds YOLO mode as the record says and tells the shell.
- When the person turned YOLO mode on or off and no keeper answered it,
  because none was connected or the keeper went first, Fulcrum sends the
  next keeper that event in place of taking its first record, unless the
  record already says it.

Fulcrum sends the keeper a `yolo` event, unasked, when YOLO mode changes by
the person's word or by its deadline. The root helper records it, and then
sends a `yolo` request with what the record now says:

| Event | File | When Fulcrum sends it |
| --- | --- | --- |
| `yolo`, timed | [`yolo.timed.event.json`](yolo.timed.event.json) | The person turned YOLO mode on for a time, and it ends at `until` |
| `yolo`, until off | [`yolo.until-off.event.json`](yolo.until-off.event.json) | The person turned YOLO mode on until they turn it off |
| `yolo`, off | [`yolo.off.event.json`](yolo.off.event.json) | The person turned YOLO mode off, or its deadline came |

The person's ask is `rh-4242-1`, the thread's is `rh-4242-2`, the person's
batch is `rh-4242-3`, the one for files is `rh-4242-4`, and the update is
`rh-4242-5`, as the root helper numbers them: `rh-`, its
process ID, and a count. The thread is
`t-0123456789ab`.

## The tests that read them

The channel has two ends, and each end has tests that read these files. A
test compares parsed JSON, so the spacing here means nothing.

| End | Where | What its test holds |
| --- | --- | --- |
| Fulcrum | `fulcrum_takes_and_answers_every_message_of_the_root_helpers_ask_channel`, in [`tests/suite/contract_ask.rs`](../../suite/contract_ask.rs) | Each request is taken and does what it names, each reply is what Fulcrum sends when the case in the tables above comes about, and each `yolo` event is what Fulcrum sends the keeper when the person turns YOLO mode on for a time, on until off, or off, and nothing else is sent it |
| The root helper's messages | `fulcrum_ask_requests_and_replies_are_those_of_fulcrums_ask_contract`, in [`libs/crowbar-ipc/src/root_helper.rs`](../../../../libs/crowbar-ipc/src/root_helper.rs) | `FulcrumAskRequest` writes the `ask` and `cancel` requests, and `FulcrumAskReply` reads each reply as the answer it is. The `update` files are the only ones it leaves unread |
| The root helper | `the_root_helper_words_each_act_as_fulcrums_ask_contract_writes_it`, `each_answer_of_fulcrums_ask_contract_is_the_outcome_it_stands_for`, and `an_ask_whose_caller_went_is_cancelled_as_fulcrums_ask_contract_writes`, in [`base/helpers/src/root_helper/tests/fulcrum_contract.rs`](../../../../base/helpers/src/root_helper/tests/fulcrum_contract.rs), with `the_longest_ask_is_the_one_fulcrums_contract_holds` and `every_ask_that_is_allowed_fits_fulcrum_whole`, in [`base/helpers/src/root_helper/files/tests.rs`](../../../../base/helpers/src/root_helper/files/tests.rs) | The root helper words installing `tree`, a batch of that and restarting the machine, and a whole update, as the person's ask, the batch and the update hold them, and its longest ask for files as that file holds it. No ask for files it allows has more sections, or more rows in one. `ask_fulcrum_on_socket` sends each `ask` and the `cancel`, under the ID it numbers them by, and takes each answer, with that ID, as the outcome it stands for. The root helper's end also reads the `yolo` requests, as what it sends for each record, and the `yolo` events, as what it records |

A field renamed at one end fails that end's test. Renamed here to match, it
fails the tests at the other end. Fulcrum's test fails when a file is here
that it does not read, and the root helper's when one is that is not
`update`'s.

The root helper is built in the root Cargo workspace, which does not build
Fulcrum, so Cargo does not count these files among what its crates depend on.
CI's [`classify.py`](../../../../.github/workflows/classify.py) runs their tests
when a file here changes.
