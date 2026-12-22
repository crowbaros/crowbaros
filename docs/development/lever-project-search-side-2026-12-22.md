# Returning to a Side question from search

**Checked** 2026-12-22 for [#1325](https://github.com/crowbaros/crowbaros/issues/1325)
on `8d11a68d3fee247a32bcdcbba6935081f270a4ff` over
`cff958fbe2599c0b468cc46c3b17f23098102b69` on main.

## An empty question and an unsent command

In a fresh desktop guest I left “Preserve the original note” in a
thread and opened **Side** without quoting a message. With the question
still empty I used Ctrl+K, typed “another blue” and pressed Enter on a
reply in another thread. Alt+Left returned to the selected reply in
the results. Escape focused the empty question. The same parent title,
**Read-only required**, Model and effort were visible.

I repeated the visit with “plan” selected in
`/review Check the migration plan`. Typing “draft” after Escape
replaced just those four letters. I cleared the question and went back
to the parent. Its note was intact. The thread list stayed the same
during both visits. Neither started a harness or made a Model request.
The desktop log recorded five passes. I opened all 14 captures in order.
The controls and selection were readable and fit in the drawer.

I did not send the question in the guest. In the
[drawer tests](../../apps/shell/src/drawer/render/tests/projects/search/persistence.rs)
I started with an empty question, a command and ordinary text. For each
case I checked the restored destination and selection, entered a question
and acknowledged its draft save. Send produced a Side request with
the original parent and settings and no ordinary send.

## Other ways back

The drawer tests also cover a project chosen after discarding a draft,
before typing has created a draft ID. Moving, replacing or removing the
folder during a visit kept the command and selection. Enter sent nothing
until the destination was reviewed. If a terminal title disappeared
while loading history, Back still led to search. I also tried Back during
a load and started a load with a pending reply to Back. Neither order
caused a delayed jump away from the thread.

I repeated the [four desktop checks](lever-project-search-folder-2026-12-21.md)
with fresh builds and opened the 39 captures in order. The checks used
synthetic data and a scripted local Model. No live Model or remote
machine took part.

- Project search passed four checks. I switched from both projects to
  one, visited reply 2 of 160 and kept the highlight through a restart.
  Back followed a moved thread. Removing a result left the other
  unselected.
- Terminal history passed seven checks. I opened a title and restarted
  Lever without starting a harness. **Load history** fetched the
  messages once. I found the imported reply. A second title showed
  saved replies with the choice to load newer history.
- Folder replacement passed five checks. The drawer showed **Choose
  destination** and blocked Send. I edited the command, chose the
  destination again and saw the edited text and an enabled Send.
- Read failure passed four checks. The drawer hid both excerpts with a
  retry message. After repair, Enter and reconnect each brought back the
  second selection. I opened it both times and returned to the draft.

I compared the drawer with the earlier four runs. Only the time beside
the imported message differed. The
[layout measurements and import limits](lever-project-search-folder-2026-12-21.md#input-to-layout)
are from the earlier revision. Opening a result from a second search
still replaces the first visit, including an unsaved command. Ordinary
drafts stay saved.
