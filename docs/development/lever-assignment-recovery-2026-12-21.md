# Deciding what to resume after an interrupted assignment

I checked [#1061](https://github.com/crowbaros/crowbaros/issues/1061)
with synthetic assignments and a scripted Codex app server. No live Model
or account was involved.

## Drawer and terminal

I ran the [assignment recovery check](../../lab/void/README.md#review-assignment-recovery)
on a fresh image of `09c4d9c45b3419c494bb6234180df5e288efbb99`
over `8a73adf43755268634da084426a38e90d37e67ae` on main. The shell,
Fulcrum, Lever, terminal client and launcher service matched the build.
The desktop log and results recorded 15 passes and no failures. I opened
the seven numbered captures in order.

| Frame | Input and result |
| --- | --- |
| 01 | I interrupted Lever while the harness checked three assignments. After reconnecting, each row said **Prompt not sent**. The terminal offered the same three individual choices and a choice for the group. |
| 02 | I chose **Resume** for the second part. Only that prompt reached the harness. Its answer stayed visible with the two remaining choices. |
| 03 | I chose **Resume 2 unsent**. The first and third prompts each reached the harness once. |
| 04 | I released the third answer, then the first. One report reached the parent with Finding 1, Finding 2 and Finding 3 in that order. |
| 05 | I interrupted Lever after a fourth assignment began to answer. The drawer showed its progress. The terminal offered an explicit repeat or a report. |
| 06 | **Send again…** warned that the Model might have received the work and that repeating it could repeat an action or charge. I cancelled. |
| 07 | I stopped the parent. The repeat choice disappeared and the first three answers remained. The harness received no second copy of any prompt and the parent received no further report. |

The composer kept the draft area clear of the recovery controls. The
confirmation fit in the drawer and showed both actions in full. The
scripted harness printed its raw acceptance reply in the transcript.

## Reading the choices

On `80f180d133d7b696a6f1d47acc3f410177ef9158` over
`38de2f5c4d6b212fe687b05c84327408bcc5b126` on main I compared the
[seven gallery scenes](../../apps/shell/README.md#assignment-recovery-scenes)
with the terminal client's output for matching scripted summaries.
I checked all 42 captures in Light and Dark, in a 360-pixel drawer with
default text, a 760-pixel drawer with large text and a separate
1,024-pixel window with large text. Long titles and excerpts ended in
ellipses where needed. I could read the actions and the repeat warning
in each layout.

The drawer and terminal distinguished an unsent prompt, a prompt that
might have reached the Model, a saved answer, a group in progress,
a report on hold, an interrupted parent turn and a Stop. The interrupted
parent turn gave its number and offered no second return. The stopped
group offered no continuation.

The guest run exercised **Cancel** at the warning. The
[scripted recovery tests](../../lever/tests/suite/codex/groups/recovery.rs)
cover confirming a repeat, an interrupted return, an active command,
a waiting request and a lost harness.
