# Starting an independent thread by project name

I checked [#1333](https://github.com/crowbaros/crowbaros/issues/1333) on
`9b00d2c0a554372a526f302341a70b3a6e1ef11c` over
`38de2f5c4d6b212fe687b05c84327408bcc5b126` on main. All fixtures were
synthetic. No live Model ran.

## Drawer and terminal

I ran [the project launch check](../../lab/void/README.md#review-a-project-launch)
with a fresh image. The shell, Fulcrum, Lever, terminal client and launcher
matched the build. The desktop log and results recorded 14 passes and no
failures. I opened the six numbered frames in order.

| Frame | Input and result |
| --- | --- |
| 01 | I entered `/launch Check the ending`, typed Books and pressed Enter. Both matches remained, with their different folders visible. |
| 02 | I chose the second folder and typed “Keep these notes”. The source kept focus and the link appeared above the draft. |
| 03 | Opening the link showed the chosen Books folder, “Check the ending” and its answer. |
| 04 | Back returned to the source with the draft and caret intact. |
| 05 | I cleared the draft, entered `/launch Count the plants` and typed Garden. The only match had a visible focus ring and an Enter hint. |
| 06 | Enter started the thread. The source stayed open and showed the new link. Each message reached the scripted Model once. |

With the drawer closed, `crowbar-agent launch Books` asked for a project
ID. Two launches in Garden with the same key printed the same thread
link. One extra thread appeared. The drawer stayed closed and the same
terminal kept focus.

## Project names and keyboard focus

I used the shell gallery's `project-list` scene in Light and Dark. I checked
the 360-pixel drawer with default text, the 760-pixel drawer with large
text and a separate 1,024-pixel window with large text. In each layout I
opened a new draft with Ctrl+N, entered `/launch Review this chapter`
and pressed Enter. The chooser included No project. The long Photographs
name was shortened in the narrow drawer and its folder remained readable.
Typing Manuscript kept both the Writing and Archive matches. Enter did not
choose one. Down highlighted the first row and exposed the Enter hint.

## Scope and recovery

The [bridge checks](../../lever/tests/suite/codex/launch.rs) used a scripted
Codex caller. The verified main session could launch in its own project
and could not select another project by name or ID. The checks covered
explicit choices, project defaults, approval, changes to the destination
and the limits of the source's access. Stopping the source left independent
work running. Stop all reached it.

The [terminal checks](../../lever/tests/terminal_client.rs) exercised
replay after a lost reply. The [drawer checks](../../apps/shell/src/agent/controller_tests/projects/launch.rs)
covered reconnecting while the shell stays open, an unavailable destination,
refusal and preserving newer typing. I did not test recovery across a shell
restart or time a live Model.
