# Answering Antigravity questions through Lever

On December 12, 2026 UTC, the official Antigravity CLI 1.5.29 asked
interactive questions through Lever. The checks used synthetic prompts in
an isolated folder, the existing sign-in and Ask first. All Model calls
went through `agy acp`. See the [signed-in checks](antigravity-authenticated-2026-12-12.md)
for the isolation and account boundaries.

## What the CLI sent

Without a form capability, one trial showed a pending `ask_question` tool
and ended the prompt without an interactive request. With
`clientCapabilities.elicitation.form`, the CLI sent `elicitation/create`
with the same session and tool call IDs as the pending question. Each
numbered choice field had a matching text field for a custom answer.

## Through Lever

| Check | Result |
| --- | --- |
| One fruit and several colors | A single request showed two questions. An approval and a partial response each returned `invalid-answer`. Choosing Pear, Red and Blue produced all three words in the reply. |
| Terminal client | In a pseudo-terminal, `crowbar-agent` prompted for each question. Entering `2` and `1,3` returned Pear, Red and Blue on standard output and the client exited successfully. |
| Custom text | Answering Peach, outside the choices, produced Peach in the reply. |
| Skip | The CLI acknowledged the skip and ended the turn. |
| Stop | The question became withdrawn, the turn stopped and the same thread answered a new message with the requested text. |

Resuming the threads showed the questions and the answers or withdrawal.
The socket checks passed twice. The terminal check ran once.

The simulated harness also exercised withdrawal by the harness, an ended
prompt, an unrelated tool, a private field and unsupported forms. These
checks did not exercise a graphical guest, a fresh sign-in or native Swarm
workers.
