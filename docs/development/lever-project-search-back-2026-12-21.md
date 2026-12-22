# Back while the original thread moves

**Checked** 2026-12-21 on `bc16a0c06af71338e264e56abe9a218b36165f41` over
`0341a0983a4dc60b789c1dfa606b803e31fd9a67` on main for
[#1325](https://github.com/crowbaros/crowbaros/issues/1325).

In the [drawer test](../../apps/shell/src/drawer/render/tests/projects/search/persistence.rs)
I selected the last letter of a draft, visited a match and pressed
Alt+Left. I moved the original thread before Lever replied. I tried
both a missing reply source and a complete copy from the old project.
The drawer requested the same thread in its new project. A duplicate
reply from the first request had no effect. The search field regained
focus with the match selected. Escape restored the draft, selection
and focus in the original thread.

In the [socket tests](../../apps/shell/src/agent/tests.rs) I made
the reload fail and the next send return `working`. The drawer
subscribed to the running turn without sending the message twice.
A late reply left a different selection alone. In the
[controller test](../../apps/shell/src/agent/controller_tests/projects/drafts.rs)
I removed a thread while a file or a quote was ready to send with
no text. The drawer opened the list. Enter sent nothing.

I also repeated the [ten-frame walkthrough](lever-project-search-draft-2026-12-21.md)
with a fresh build and a scripted Model in a disposable guest.
All four checks passed. I inspected the captures in order. The
scoped result, highlighted “heron” in reply 2 of 160, Back arrow,
missing-result notice and draft all fit. After Back and Escape,
the last letter of the draft in Route notes 0002 was selected.
I moved that thread in the synthetic store during a restart.
Typing `hs` replaced the selection in Workshop-02, leaving
“Keep the last paragraphs”. The setup probe remained the only
harness start. I used tests to control the timing of the move
during Back and to exercise failures. The guest move happened
after Back.
