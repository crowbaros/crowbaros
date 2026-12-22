# Returning to a command after its project folder changes

**Checked** 2026-12-21 for [#1325](https://github.com/crowbaros/crowbaros/issues/1325)
on `c886f88424d114c8ed5c9ce415bceca0575d5f4c` over
`cff958fbe2599c0b468cc46c3b17f23098102b69` on main.

## A different folder at the same path

In a disposable guest I started a new thread in Workshop-01, typed
`/review Check the migration plan` and selected “plan”. I pressed
Ctrl+K, typed “another blue” and opened a saved reply in Workshop-02.
While reading, I moved the original folder aside, created a new one at
the same path and used Lever’s folder recovery operation to select it.
I checked that the two folder identities differed.

I opened the eight captures from a fresh build in order.

- **01–03.** The word stayed selected behind the palette. The result
  named Workshop-02 and opened with “Another blue” highlighted.
- **04–06.** Alt+Left restored the same query and result. Escape put
  focus back in the original command. The drawer asked me to choose
  a destination and disabled Send. Typing “draft” replaced only “plan”.
  Enter left the command in place.
- **07–08.** I opened **Choose destination** and picked Workshop-01.
  The warning cleared. The edited command still had focus and Send
  was available. The warning, choices and input fit the drawer.

A first check expected an unchanged thread list across folder recovery.
Only the update times of that project’s ten threads changed. I checked
all other fields by thread ID, then compared the complete list after
recovery with the lists after Enter and after choosing a destination.
They matched. Neither the harness start count nor the request count
increased. The fresh desktop run recorded five passes and no failures.

The [drawer tests](../../apps/shell/src/drawer/render/tests/projects/search/persistence.rs)
also cover a moved folder, a removed destination and a late reply to
Back. I opened and dismissed a second search before delivering that
reply. The drawer stayed on the passage. A new Back restored the
selected result. Escape restored the original thread and text selection.
Opening a result in a second search replaces the first search and any
unsaved slash command associated with it. Ordinary drafts stay saved.

## Repeating the search checks

I repeated the [three guest checks](lever-project-search-titles-2026-12-21.md)
with fresh builds and opened all 31 captures in order. The desktop
logs recorded four passes for project search, four for a failed read
and seven for terminal history. I used synthetic data, OpenCode and
a scripted local Model. No live Model or remote machine took part.

- Tab narrowed “heron” from two projects to one. Reply 2 of 160 kept
  its highlight through a restart. Removing that result left the other
  unselected. Back followed the original thread to its new project.
- With an unreadable message the drawer hid both excerpts. Repairing
  the message and pressing Enter restored the second selection. A
  second repair and reconnect did the same. Escape returned focus to
  the draft and typing replaced the selected letter.
- The terminal title offered **Load history** before and after a
  restart. I chose it once and could then find the imported reply.
  I also marked a thread with 160 saved turns as needing a refresh
  while Lever was stopped. Its loading choice fit above the saved
  replies. Back and Escape restored the edited command.

I compared the drawer frames to the earlier runs. Only the time
beside the imported message differed.

## Input to layout

I ran the [release check](../../lab/void/search_timing.py) twice.
Each cell gives the median and 95th percentile in milliseconds over
20 samples. The clock stops at GPUI layout, before display refresh.

| Threads | Turns | Search | Run 1 | Run 2 |
| ---: | ---: | --- | ---: | ---: |
| 20 | 179 | All projects | 3.91 / 4.44 | 3.94 / 4.27 |
| 600 | 759 | All projects | 5.68 / 6.58 | 6.27 / 7.25 |
| 600 | 9,744 | All projects | 24.39 / 26.54 | 23.55 / 24.75 |
| 600 | 9,744 | One project | 12.16 / 13.00 | 11.90 / 13.20 |
| 600 | 9,744 | No match | 23.41 / 26.18 | 24.21 / 26.78 |

Lever’s service code matches the [search and Stop checks](lever-project-search-titles-2026-12-21.md).
I also checked the separate **Load history** action. It uses the
ordinary import path. I held the scripted import for 850 ms and sent
**Stop all** on the same connection. In three trials its acknowledgement
took 840–846 ms. Another connection answered status in 0.69–0.91 ms.
Searching saved messages and opening a title never requested that import.
