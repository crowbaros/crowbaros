# Opening project work from the desktop

I ran the [project desktop check](../../lab/void/README.md#review-projects-on-the-desktop)
on 2026-12-16 UTC at `a8a895fe9c7c41b2a6bf961647f5ae3fa8dda515` on main
`140f8308a49a068e7a6cc1d4c8cb12f8849579df`. The fresh guest matched
the build. All 30 checks in `results.json` passed. I inspected the 20
numbered captures in order alongside `desktop.log`. OpenCode used a
local scripted Model.

## From a folder to a message

I left a draft in Beacon. In frames 01–02, typing Atlas in the launcher
and pressing Enter showed both Atlas folders with distinct Files and
terminal actions. The keyboard selection was visible. I used Down
and Enter to open Files. In 03–04b, Ctrl+Shift+A on a file and Ctrl+P
in the destination picker let me choose a new Atlas thread. I could
read the source, destination and staged path before sending.
Ctrl+Shift+J took me back to the same Files window.

In 05–07 I searched for Field Maps and clicked the project. Files
opened the additional folder. Running `pwd` in the two terminals
confirmed the primary and additional locations, including the space
in the second folder name.

In 08a–09b, Viewer sent a page-one reference to a new Atlas thread
and Editor sent selected words to a new Beacon thread. In 10a–10b
I chose an existing Atlas thread, **River crossing review**, for a
different selection from Beacon. I could see the earlier turn and
type in the message box. Each review left the request count unchanged.
Only the chosen thread got the selection after Send.

## Windows and the unsent draft

In 11–13 the Agent opened Atlas in Files on its own workspace. An
earlier attempt to move Editor while typing was refused. I stopped
typing for five seconds and clicked Send. Editor moved to workspace
two and the current workspace stayed put. I clicked **Not now** on
the request to share the map terminal. The Model received a refusal.
No share remained active. The scripted requests contained none of
the terminal's private line, the unselected file contents or the
unsent draft.

In 14–16 the workspace button showed the Agent's Files window. The
return action reached the same Editor window on workspace two.
The original Beacon draft reopened with no extra quote. There were
still three threads.

## Coverage and limits

The guest used one 1280 × 960 display, Dark and default text size.
Focus and actions were readable in the 427-pixel drawer. Long paths
were shortened. In 09b a long hover tip ran past the right edge.
In 09a a letter repeated in the scripted comment. The selection and
destination were correct. I did not exercise other themes, multiple
displays, physical hardware or live inference in this run.

The affected Rust suites passed 4,407 tests, including the shutdown
test run separately. Nine were ignored. Headless checks covered a
360 × 480 drawer and returns to the requested window. Both Clippy
modes, formatting, dependency checks, guardrails, 159 xtask tests,
237 lab tests, 387 Base tests, 10 packaging tests, 90 workflow tests
and Python and shell lint passed.
