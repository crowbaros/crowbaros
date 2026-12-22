# Returning to a waiting question after search

**Checked** 2026-12-22 for [#1325](https://github.com/crowbaros/crowbaros/issues/1325)
on `c39dcfa55086127e55afaf305c81df8909a883ee` over
`cff958fbe2599c0b468cc46c3b17f23098102b69` on main. I used disposable guests with
scripted replies and synthetic files. No live Model or remote machine
took part.

## A question and a command at the same time

I left “Keep my other draft” in the composer. A scripted Codex turn
asked permission to run `pwd`, then asked “Which change should I check?”
with the command still waiting. I opened the requests with Ctrl+Shift+L
and picked the question by name. I typed “Recover it” and selected the
last three characters, including the space.

With Ctrl+K I searched for “blue heron”. Enter opened a highlighted
reply in another thread. Alt+Left returned to that result. Escape
focused the question with the same selection. Typing “y” gave
“Recovery”. I submitted it once. Only the question received that
answer. I saw no approval of the command. The script withdrew the
command as the turn finished. Back took me to the original draft with
the caret in place. The search visit started no harness or prompt.

I opened the ten captures in order. The selected answer, matching text
and focus were readable. The menu listed the question first in this
run. The [drawer test](../../apps/shell/src/drawer/render/tests/projects/search/persistence.rs)
puts it second. I checked all four combinations of a question present
or absent in the watched list and in the returned thread. Back restored
the selected question only when both still showed it waiting. If either
had lost it, the command was active and the answer field was empty.
Back itself sent neither a decision nor an answer. Editing and submitting
the restored text sent one answer to the original question.

## Loading messages from a terminal thread

A new terminal title appeared once with no saved turns. I opened it,
restarted Lever and still saw **Load history**. I checked the saved
messages before and after choosing it. Only that choice started the
harness. One load brought in the prompt and answer without another
Model request.

I repeated this with the harness held at startup. **Back** dimmed while
“Loading history…” was visible. I pressed Alt+Left and clicked **Back**.
The title stayed open. When I released the harness, the reply appeared
and stayed in place. **Back** became available again. The drawer test
checks the disabled state in the window tree and a separate error for
an unrelated request while reading a passage.

In both runs I returned to the selected result, pressed Escape and
replaced just “plan” in my command. I found the imported message in
search. While Lever was stopped I had marked a second title as due
for a refresh in the test store. It showed the latest 64 saved turns,
97 through 160, alongside **Load history**. I left these messages as
they were. No second load started.

## Other ways back

I repeated the [search and Side checks](lever-project-search-side-2026-12-22.md)
and the [folder and retry checks](lever-project-search-folder-2026-12-21.md)
on fresh builds.

- I narrowed “heron” to one project, opened reply 2 of 160 and
  restarted Lever. The highlight survived. Back followed a move.
  Removing a result left the remaining one unselected.
- I replaced a project folder during a visit. The drawer kept the
  command and selection. Enter sent nothing. I edited the command
  and chose the folder again. The warning cleared and Send became
  available.
- I made a saved message unreadable. The drawer hid both excerpts.
  After repair I got the same second result back with Enter and
  again after reconnecting.
- I returned to an empty Side question, then one with a command.
  The parent and read-only setting stayed in place. On the second
  return I replaced just the selected word. Closing Side left the
  parent's draft intact.

The seven fresh runs recorded 40 passes in the desktop logs. I opened
all 76 captures in order. I could read the highlighted text, the retry
message and the warning for the changed folder. The terminal title
and its controls fit before and after the load. The folder, retry
and Side captures matched the earlier run in the drawer.

Opening a result from another search replaces the first visit. Opening
a waiting request from a match also ends the visit. An unsaved command
or an empty Side question can be lost when leaving this way. Ordinary
drafts stay saved. The [timing and import measurements](lever-project-search-folder-2026-12-21.md#input-to-layout)
are from the earlier revision.
