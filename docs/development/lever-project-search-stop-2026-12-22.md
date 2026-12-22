# Returning to Stop after a search

**Checked** 2026-12-22 for [#1325](https://github.com/crowbaros/crowbaros/issues/1325)
on `6c09c4db82bcb647d9e97d3a34e06c6de3d51ecc` over
`137eee8f52a9ac64a0663bcb680449c30c016973` on main.
I used three fresh desktops and a scripted harness. No live Model
took part. All 21 checks passed. I inspected all 24 numbered captures.

## A reply in progress

I typed “Keep the last paragraph” while a reply was in progress.
I pressed Shift+Tab until the focus ring reached **Stop**, pressed
Ctrl+K, typed “blue heron” and pressed Enter. The matching words
were highlighted in a finished thread. Alt+Left returned to the
selected result. Escape closed search.

- With the reply still in progress, the ring returned to **Stop**.
  Enter interrupted the reply once. The drawer showed **Stopped**.
- When I stopped the reply from a second client during the visit,
  there was no **Stop** on return. Enter sent nothing.

Both times I saw the full draft. The thread still had one turn.
No follow-up reached the harness and no other harness started.

On `c2af1c8be`, the same keys put the caret in the draft.
Enter sent the draft into the running turn and cleared the field.
I saw this in the capture and in the harness input. My first attempt
to reach **Stop** went two controls too far. I checked the ring
before repeating the comparison.

## Other ways back

I searched for “heron”, switched between all projects and the selected
project and opened reply 2 of 160. Restarting Lever kept the highlight.
Back kept the project filter and selected passage. When I removed the
match, the other project’s result was still available. I could edit
the draft and keep a selection after moving the original thread.

The Shell tests also close search before the first frame of the
returning thread. Enter still acts on the chosen request button or
**Stop**. A new turn or a different waiting command does not inherit
the old button’s focus. In a long request, Page Down, Space and Enter
in **Request details** sent neither an answer nor the draft.
