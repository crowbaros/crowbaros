# Returning from search after a request is withdrawn

**Checked** 2026-12-22 for [#1325](https://github.com/crowbaros/crowbaros/issues/1325)
on `82431fd9dc4f0f6cbd321ffb473037aa6694b0a0` over
`137eee8f52a9ac64a0663bcb680449c30c016973` on main.
I used two fresh desktops and a scripted harness. All 22 checks
passed. I inspected the 16 numbered captures in order. No live Model
took part.

## With a draft in the drawer

I typed “Keep the last paragraph” while a reply was in progress.

- For a command, I pressed Shift+Tab twice to put the ring on **Allow once**.
- For a folded question, I pressed Enter to put the ring on **Answer**.

I pressed Ctrl+K, typed “blue heron” and pressed Enter. In both runs
I saw the matching words highlighted in another thread. I stopped
the original turn from a second client. Alt+Left put me back on
the same excerpt. Escape closed search.

The drawer showed **Request withdrawn**. The draft had no caret.
Enter left it intact. The original thread still had one turn.
The harness received no answer, follow-up or new prompt on return.
Tab put the ring on **Threads**.

## Checking what started

My first check counted one more harness start than I expected.
The log showed a job to write the original thread's title after
the other client stopped the turn. I repeated the stop without
opening search and saw the same title job. I then checked the two
sides of the visit separately. Neither opening the passage nor
returning and pressing Enter started a harness.

## Keyboard checks in Shell

On `c0bd5bd4f` the tests caught Enter sending the draft after
a request disappeared, a scrollable request losing focus when I
closed search before the first frame, and **Stop** losing focus as
work changed in place. On `4469093b8`, **Stop all** could still
act on different attached work after a visit.

On the checked revision the keyboard tests passed. Page Down moved
the command in **Request details** and Enter left the panel open.
A visible **Stop** kept focus during an ordinary update. After a
search, Enter acted only on the same work. A replacement child
received no stop request.
