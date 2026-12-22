# Keeping the draft with a thread that moves after Back

**Checked** 2026-12-21 on `32e644205e51d801c60e226d8d44ac1a01c5dd4d` over
`260a21cad6544ad852d92fb1c43f43113831413d` on main for
[#1325](https://github.com/crowbaros/crowbaros/issues/1325).

I ran `lab/void/desktop_check.py --only project-search` with a fresh
build in a disposable guest. All four checks passed. I inspected the
ten captures in order. The running programs matched the build. The
[scenario](../../lab/void/scenarios/project_search.py) used two local
projects, a scripted Model and a setup probe. Lever logged one
harness start. The count stayed at one during all three restarts.
Searching, reading and returning made no further Model requests.

| Frames | Input | What I saw |
| --- | --- | --- |
| 01–02 | Ctrl+K, `heron`, Tab | One excerpt from each project, then just the first. The field had focus and the first result stayed selected. |
| 03–04 | Enter, then restart Lever with an import pending for the match | Reply 2 of 160 showed “heron” highlighted. It and the following turns stayed in place. |
| 05 | Alt+Left | The scoped search returned with the same text, selection and draft. |
| 06–07 | Tab, Enter, remove the visited thread during a second restart, then Alt+Left | The list kept the Back arrow and the original draft. Back restored the search with one unselected result and “That result is no longer available.” |
| 08 | Escape, then type ` here` | The focused composer read “Keep the last paragraph here”. |
| 09 | Open Route notes 0002 in Workshop-01, type “Keep the last paragraph”, select the last letter with Shift+Left, then Ctrl+K, `heron`, Enter, Alt+Left and Escape | I visited the result in Workshop-02 and returned to Route notes 0002. The final “h” was still selected in the composer. |
| 10 | Move Route notes 0002 during a third restart and type `hs` | The same title and “The route is ready.” appeared in Workshop-02. Typing replaced the selection. The caret followed “Keep the last paragraphs”. |

The excerpts, controls and notice fit. For the move I set the project's
identifier and folder in the synthetic thread while Lever was stopped
and marked its history for import. This checks reconnection after a
move. I did not use a Move control or a live session.

The [socket tests](../../apps/shell/src/agent/transport/bootstrap_tests.rs)
exercise timeouts, storage errors and a missing reply source. The
[drawer tests](../../apps/shell/src/drawer/render/tests/projects/search/persistence.rs)
cover the loss of the original thread with a draft. I did not induce
those errors in the guest.

See [reading through a restart](lever-project-search-reconnect-2026-12-21.md)
for the two-restart check and [selection and timing](lever-project-search-selection-2026-12-21.md)
for searches while results move.
