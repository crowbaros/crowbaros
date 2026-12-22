# Reading a saved search result through a restart

**Checked** 2026-12-21 on `d3571682e8a6370808750917d4ab8dc6b66abc49` over
`260a21cad6544ad852d92fb1c43f43113831413d` on main for
[#1325](https://github.com/crowbaros/crowbaros/issues/1325).

I ran `lab/void/desktop_check.py --only project-search` on a fresh
build in a disposable guest. The desktop log and results recorded
three passes. The running programs matched the build. Lever logged
one harness start for setup. The count stayed at one through both
restarts. The scripted Model received no further requests.

I inspected the eight captures in order. The [scenario](../../lab/void/scenarios/project_search.py)
uses two local projects and a thread with 160 turns. I began with
“Keep the last paragraph” in the composer.

| Frames | Input | What I saw |
| --- | --- | --- |
| 01–02 | Ctrl+K, `heron`, Tab | A reply from each project, then only the one in the current project. The field kept the caret and the first excerpt kept the selection outline. |
| 03–04 | Enter, then restart Lever with the thread marked as needing its imported history | “heron” stayed highlighted in “The blue heron rests by the water.” Reply 2 and the following turns stayed in the same place. |
| 05 | Alt+Left | The scoped search returned with the same text and selection. |
| 06 | Tab, Enter, then remove the visited thread while Lever was stopped | The list showed the draft in the first project and a Back arrow above the filter. |
| 07 | Alt+Left | The field had focus again. I saw just the other project's excerpt and “That result is no longer available.” The remaining result was unselected. |
| 08 | Escape, then type ` here` | The composer read “Keep the last paragraph here” in the original project, with the caret at the end. |

I could read the excerpts and the notice without clipping. Both
offline changes touched only the synthetic thread. No external
session or live Model was involved.

A socket test checked two successive reconnects. Both asked for the
saved passage with its original link. The second reply reported it
missing. A drawer test also checked that Escape restored the original
selection within the draft.

See [search selection and timing](lever-project-search-selection-2026-12-21.md)
for earlier checks with new results arriving between visits.
