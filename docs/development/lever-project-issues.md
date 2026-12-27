# Delivering projects in Lever

These are the deliveries for the [projects plan](lever-projects.md).
[Tracker #1318](https://github.com/crowbaros/crowbaros/issues/1318) holds
most of them, as stage 4 of the [Lever tracker](https://github.com/crowbaros/crowbaros/issues/1046).
Copies are in [stage 2](https://github.com/crowbaros/crowbaros/issues/1670) and paired
machines in [stage 7](https://github.com/crowbaros/crowbaros/issues/1674), beside the
delegated work that uses them.
Each row gives a change a person can use, what it needs and the evidence
that would close it. The seven stages group related outcomes. Follow the
dependencies for each row. P numbers refer to project decisions. L numbers
refer to the [delegation deliveries](lever-issues.md).

[1. Start](#1-projects-and-new-threads) · [2. Drawer](#2-the-project-drawer) ·
[3. Knowledge](#3-project-knowledge-and-preferences) · [4. Related threads](#4-related-threads) ·
[5. Copies](#5-concurrent-work) · [6. Desktop](#6-desktop-integration) ·
[7. Fleet](#7-the-fleet) · [Evidence](#evidence-for-each-delivery)

Start with **1a** and **1b**. They let someone open an existing folder and
start another independent thread there. Finish [the first milestone](#first-milestone-walkthrough)
before treating the experience as ready. A project picker alone would
still leave the person searching for work after switching projects.

## How this fits existing work

[Issue #737](https://github.com/crowbaros/crowbaros/issues/737) proposes
a catalog, projects and copies, cross-thread operations and drawer links.
Keep those responsibilities connected across deliveries. These choices
matter when splitting the proposal into issues.

| Work | Where it belongs |
| --- | --- |
| Catalog and independent launches | Keep catalog caching and the general launch, send, wait and stop operations in #737. Use existing directory-aware first sends in stage 1. Stage 4 shares the launch and link operations. For a fresh thread use explicit choices, destination project preferences and then Lever Settings. Carrying the caller's Model requires a choice. |
| Persistent projects | Stage 1 gives the folder record stable identity. Recognize known roots and offer candidates. Registering every non-home working directory would turn unrelated terminal visits into permanent projects. Preserve uncertain history for the person to place. |
| Discovery and links | Establish scoped reads with membership. Reuse the same check for search, direct IDs, snippets and links. [Lever's history tools](../../lever/README.md#who-can-read-a-thread) check the live caller and both threads before returning history. A link grants no authority. |
| Defaults, project actions and copies | Stages 3, 5 and 6 cover the project settings, copy facility and scripts proposed in #737. Start copies from intended current work, including uncommitted edits. Keep unique work even when its thread goes away. |
| Attached work | [Tracker #1046](https://github.com/crowbaros/crowbaros/issues/1046) owns delegation, task evidence and returns. Reuse its access, Stop, recovery and promotion checks. An independent launch or Side question creates no assignment. |
| Desktop and fleet | Use the existing shell, Lever Settings, action layer, Agent's home and pairing work in the [OS milestones](../VISION.md#what-we-build-first). Reuse the [activity](lever-issues.md#5-managing-activity) and [remote assignment](lever-issues.md#8-working-across-machines) work where it applies. |

## 1. Projects and new threads

[P01–06, P11, P13, P15–16, P35, P44, P47, P51–53](lever-projects.md#start-a-thread)

| Issue | Needs | Acceptance check |
| --- | --- | --- |
| [#1319](https://github.com/crowbaros/crowbaros/issues/1319) **1a. Open a folder and return to its project** | Existing thread records and folder picker | Create a folder or open an existing one. Add a second root. Reopen through an alias without duplicates. Preserve two projects with identical names. Restart with an empty project and one with only archived history. Associate known subfolders, suggest repository roots and offer a choice for ambiguous terminal work. Restart again without changes to files or thread IDs. [Walkthrough and timings](lever-projects-2026-12-16.md) · [Folder recovery and contrast](lever-project-recovery-2026-12-16.md). |
| [#1320](https://github.com/crowbaros/crowbaros/issues/1320) **1b. Start in this project from the first message** | 1a | Choose **+** on a folded project. Verify focus, destination, available Models and first harness directory. Retarget a draft before sending. Confirm that the original thread, including a running turn, stays untouched. Try an unavailable folder and an incompatible Model. Preserve the draft without sending elsewhere. Repeat from the terminal. [Walkthrough and timing](lever-project-starts-2026-12-16.md). |
| [#1321](https://github.com/crowbaros/crowbaros/issues/1321) **1c. Keep several drafts through a restart** | 1b | Type in two drafts in the same project and one outside it. Include a quote, attachment and distinct choices. Restart the shell and Lever. Restore each draft exactly once. Disconnect just before and just after send acknowledgement. Reconcile the first turn without duplicating work or reviving a share. [Draft recovery walkthrough](lever-project-drafts-2026-12-16.md). |
| [#1322](https://github.com/crowbaros/crowbaros/issues/1322) **1d. Reach a request in folded work** | 1b | Group threads by project with compact rows, keyboard navigation and a global waiting count. Open the right request even when two threads use the same request ID. Withdraw it during navigation. Preserve the previous draft, reading position and focus. Share request identity and navigation with [L23](lever-issues.md#l23-go-from-the-agents-mark-to-a-waiting-child). [Walkthrough and timings](lever-project-requests-2026-12-17.md). |
| [#1323](https://github.com/crowbaros/crowbaros/issues/1323) **1e. Enforce project history boundaries** | 1a | Exercise the person's list and the Agent's list and direct reads with two projects, overlapping folders and two unrelated threads without projects. Prevent disclosure through a guessed ID or stale link. Verify deliberate cross-project references and existing authorized task returns. Include these checks when enabling membership for Agent reads. [History walkthrough](lever-project-history-2026-12-16.md) and [folder and tool checks](lever-project-history-recheck-2026-12-16.md). |

### First milestone walkthrough

**Needs 1a–1e.** Use scripted harnesses and fixture data. Keep a plain
folder and a repository with recognizable, different files. Give the
harnesses different choices by directory. Record what each actually
received, including whether a first message arrived at all.
The [drawer check](../../lab/void/README.md#review-a-drawer-change)
exercises the folder, first-turn and request paths with a local scripted
Model. Use the [project gallery](../../lab/void/README.md#review-the-project-list-in-both-themes)
to inspect the same list controls with long and duplicate names.
Run the [draft recovery check](../../lab/void/README.md#review-draft-recovery)
separately for the restarts and interrupted sends in steps 5–7.

1. Summon the Agent on a fresh desktop. Ask an ordinary question without
   choosing a project. Check where it ran.
2. Open the existing repository as **CrowbarOS**. Inspect the folder
   before and after. Opening it should start no Model or write any files.
3. Fold CrowbarOS. Press **+** beside its name and type immediately.
   Check the accessible name **New thread in CrowbarOS**, keyboard focus,
   primary folder and offered Models. Pick a Model specific to that folder
   and an effort. Type a message. Use Ctrl+Shift+P to find Manuscript by
   path. Try to send with the incompatible Model, then try a missing
   folder. Each refusal should explain the problem and keep the text.
   Return to CrowbarOS and send. Verify the first harness turn's working
   directory, Model, effort and message.
4. Keep that turn working. Start three more from the folded heading,
   including Ctrl+L, Down to **+**, Enter and the Ctrl+Shift+N shortcut.
   Check each first turn's directory and separate history. The original
   receives none of the other questions and no Stop. Leave another
   message in draft. From all projects, use **New thread** or Ctrl+N
   and check **No project** and the home Models. Start a terminal thread
   at home and another in a CrowbarOS subfolder. Check that only the
   second belongs to CrowbarOS and keeps the exact subfolder.
5. Prepare two drafts in the repository. Give them different harnesses,
   Models and efforts. Add a quote and a document to one. Type a third
   at home before the home Models arrive. Switch to **Manuscript**, an
   ordinary folder. Ask a question there and return to CrowbarOS. Check
   both projects' selection and history. Unfold CrowbarOS and check for
   two distinct **Draft** rows there and a third under **No project**.
   Reuse an empty draft without changing any started one.
   Run the [history check](../../lab/void/README.md#review-project-history)
   with two unrelated questions at home. Compare the person's rows with
   the Agent's count, titles, excerpts and direct reads. Paste one selected
   passage across projects. Check that the harness gets just that passage
   and a Model-written link grants no access. Repeat a read after adding
   an overlapping root, choosing an owner, archiving and deleting the
   source. Check that the verified parent still gets its assigned answer
   and that neither side can browse through the assignment. Repeat with
   search and Side when they land.
6. Hide and summon the drawer, pop it out and dock it. Type one letter
   on each return. Turn off the harnesses. Restart Lever and the shell.
   Read and edit all three drafts. Verify each appears once and keeps
   its first keystroke, destination, choices and staged material. Turn
   on just the first harness. Trying the other draft must leave it
   editable. Check that no message was queued or sent.
7. At home, stage a clipboard allowance and interrupt the first send
   before delivery. Check that the draft remains and the allowance ends.
   Edit it, send again and disconnect just before the acknowledgement
   reaches the drawer. Restart the shell while disconnected. Reconnect,
   then repeat with a fresh message and disconnect just after the
   acknowledgement. Check one saved turn and one prompt per delivered
   message, both untouched project drafts and no restored share or root
   allowance. The home thread must use a compatible Model.
8. Fold CrowbarOS and Manuscript. While the drawer is hidden, have a
   thread in each ask for a decision using the same harness request ID.
   Check that the terminal keeps focus. Open the drawer, leave a draft
   and press Ctrl+L. Check both counts even with a project offscreen
   or filtered out. Press **2 waiting**, choose Manuscript and answer.
   Verify only its thread received the answer. Press **Back** and keep
   typing. Ctrl+Shift+L should open the remaining request directly.
   Use Alt+Left to return. Repeat from partway up a long conversation
   and check the passage and keyboard focus. With two requests again,
   withdraw the highlighted one in the chooser. Enter must leave focus
   there. Escape returns to the draft. Unfold CrowbarOS, check the
   compact row and its details, then use Stop without opening the thread.
9. Restart Lever and the desktop. Recover the same projects, threads,
   drafts and reading positions. Inspect interrupted work without replay.
10. Repeat the essential paths using only the keyboard. Check accessible
    names, focus order, escape and return. Include a folded heading's **+**.
11. Repeat in narrow, wide and popped-out layouts in light and dark
    themes. Include the [scale and timing checks](#evidence-for-each-delivery).

## 2. The project drawer

[P07–14, P30–31, P38–41, P44, P48](lever-projects.md#the-project-drawer)

| Issue | Needs | Acceptance check |
| --- | --- | --- |
| [#1324](https://github.com/crowbaros/crowbaros/issues/1324) **2a. Organize and focus** | 1c, 1d | Pin, reorder, rename and identify projects. Keep five recent rows plus the selection and requests without duplicates. Page through older work. Enter and leave a focused project with the keyboard. Background updates leave the target under the pointer or focus in place. |
| [#1325](https://github.com/crowbaros/crowbaros/issues/1325) **2b. Find a message and return** | 2a, 1e | Use Ctrl+K to find a project, action and passage on an older page. Open the exact message, then return to results. Compare scoped and global searches with no Model running. Remove stale excerpts on archive, move and deletion. [An answer in progress](lever-project-search-answers-2026-12-22.md), [a withdrawn request](lever-project-search-withdrawal-2026-12-22.md), [returning to Stop](lever-project-search-stop-2026-12-22.md), [keeping a request choice](lever-project-search-decisions-2026-12-22.md), [restoring keyboard focus](lever-project-search-focus-2026-12-22.md), [keeping a follow-up](lever-project-search-follow-up-2026-12-22.md), [returning to a request](lever-project-search-request-2026-12-22.md), [returning to Side](lever-project-search-side-2026-12-22.md), [folder changes and timings](lever-project-search-folder-2026-12-21.md), [terminal history](lever-project-search-titles-2026-12-21.md), [retrying a read](lever-project-search-retry-2026-12-21.md) and [earlier checks](lever-project-search-retry-2026-12-21.md#earlier-checks). |
| [#1326](https://github.com/crowbaros/crowbaros/issues/1326) **2c. Finish, archive, restore and undo** | 2a | Finish and reopen a thread with a message. Preview a project archive with running work, waits, a schedule and a pending request. Cancel it, then confirm. Check [archive and restore](../../lever/README.md#archive-and-delete) without restarting any work. Undo reversible changes and discarded drafts. Verify files and unique work survive. |
| [#1327](https://github.com/crowbaros/crowbaros/issues/1327) **2d. Move work and recover a missing folder** | 1c, 1e | Compare moving an idle thread with starting fresh from an excerpt. Recheck search visibility, prior links, handoff, waits, new rules and revoked allowances. Test a replaced folder, a disconnected drive and an interrupted move. Preserve history and require a deliberate destination. |

## 3. Project knowledge and preferences

[P04, P17–20, P37, P49](lever-projects.md#what-a-thread-knows)

| Issue | Needs | Acceptance check |
| --- | --- | --- |
| [#1328](https://github.com/crowbaros/crowbaros/issues/1328) **3a. Choose project defaults** | 1b, existing Lever Settings | Open the project's settings from its menu. Verify explicit, inherited and reset choices, unavailable capabilities and intersecting folder limits. An existing thread keeps its choices. Coordinate with [L25–26](lever-issues.md#5-managing-activity) for resource controls. [Settings and draft walkthrough](lever-project-preferences-2026-12-17.md). |
| [#1329](https://github.com/crowbaros/crowbaros/issues/1329) **3b. Inspect optional instructions** | 3a, Agent's home | Start with no instructions, then configure them for one project. Show applicable sources across two harnesses. Preserve repository instructions and enforce tighter access limits. Check a second project for leakage. Share scope resolution with [L19–22](lever-issues.md#4-teams-and-roles). [Instruction checks](lever-project-instructions-2026-12-23.md). |
| [#1330](https://github.com/crowbaros/crowbaros/issues/1330) **3c. Consult notes and earlier decisions** | 1e, 2b | Record a decision with a source. Find it from a fresh thread and inspect the citation. Correct it, then forget it and check derived search results. Inspect what was actually supplied on unrelated turns. No mandatory note read, summary or extra Model call. |

## 4. Related threads

[P22, P25–29, P34, P49–50, P54](lever-projects.md#related-threads)

| Issue | Needs | Acceptance check |
| --- | --- | --- |
| [#1331](https://github.com/crowbaros/crowbaros/issues/1331) **4a. Ask on the side** | 1c–1e, verified harness access | Exercise Side, both slash commands and a selected passage during a live turn. Compare a native fork, a bounded handoff and a refused start. Check that Side has the parent's access and no more, reaches its parent once and can't delegate. Verify the original draft and turn survive. Check Back, split view, switching, search privacy, explicit return, promotion and Stop. [Scripted Side checks](lever-project-side-2026-12-17.md) · [Recheck after review](lever-project-side-2026-12-17-rebased.md). |
| [#1332](https://github.com/crowbaros/crowbaros/issues/1332) **4b. Fork a thread or branch at a chosen message** | 1b, 1c, 1e, verified history boundary | After the Agent corrects an answer, choose **Fork** on the thread and **Branch from here** on the earlier answer. Only the first history includes the correction. Verify both source links after a restart. Stop the source and continue each independent thread. |
| [#1333](https://github.com/crowbaros/crowbaros/issues/1333) **4c. Launch independent work by name** | 1b, 1e, #737 launch and link operations | Start by project from the drawer, terminal and a verified Agent caller. Resolve ambiguous names deliberately. Repeat a request after disconnect. Expect one thread and a working link without focus theft. Contrast with an attached task, a native helper and Side. Verify local Stop and Super+Escape. |

For **4b**, try the thread menu and Ctrl+K before the first reply and
while a subsequent turn runs. Finish that turn before sending to the
fork. Verify that its reply stays out of the inherited history. Repeat
with a native fork and a bounded handoff, disclosing any omissions.
Confirm the source draft, pending requests, shares and root allowance
stay with the source. Check that neither action changes files or Git
branches and that selecting a separate copy still works.

For **4c**, see the [drawer walkthrough](lever-project-launch-2026-12-21.md)
and [terminal launch and replay checks](lever-project-launch-timing-2026-12-21.md).

## 5. Concurrent work

[P21, P32–33, P51](lever-projects.md#working-on-the-same-files)

| Issue | Needs | Acceptance check |
| --- | --- | --- |
| [#1334](https://github.com/crowbaros/crowbaros/issues/1334) **5a. Choose where to work** | 1b, project copy facility from #737 | Show simultaneous writers and potential overlap. Exercise Git and ordinary copies, intended uncommitted edits, exclusions, several roots and an existing copy. Cancel creation or exhaust space. The original remains intact. Verify the actual location and applicable limits before launch. A copy can't start from an earlier [recovery point](../../lever/README.md#preview-recovery-point-and-restore-recovery-point) yet. [Drawer](../../apps/shell/README.md#where-a-draft-works) · [Terminal](../../lever/client/README.md#using-it). |
| [#1082](https://github.com/crowbaros/crowbaros/issues/1082), [#1083](https://github.com/crowbaros/crowbaros/issues/1083), [#1085](https://github.com/crowbaros/crowbaros/issues/1085) **5b. Compare, combine and recover** | 5a, project history | Try two versions. Keep one change, combine another and preserve an intervening edit. Interrupt integration, undo and cleanup separately. Recover unique work, including an unpushed commit and a plain document. Recheck retained storage after restart. |

Share the copy facility with [L31–38](lever-issues.md#7-room-to-experiment).
The project work supplies independent threads and the common operations.
L32 [attaches a copy to an assignment](../../lever/README.md#where-a-delegate-works).
Integration (L35), undo (L36) and cleanup (L38) are each built once for every
managed copy, so 5b has no issue of its own. System copies remain with L39.

## 6. Desktop integration

[P23–24, P34, P36–37, P45](lever-projects.md#managing-projects)

| Issue | Needs | Acceptance check |
| --- | --- | --- |
| [#1336](https://github.com/crowbaros/crowbaros/issues/1336) **6a. Open work from the desktop** | 1b, existing OS and app actions | Reach the project from the launcher. Open Files and a terminal in its folder. Start a thread from Files, Editor and Viewer. Route a selection to an existing thread. Arrange windows, test denial of a share and confirm no window content arrives without permission. [Desktop walkthrough](lever-project-desktop-2026-12-16.md) · [Quote review](lever-project-desktop-review-2026-12-16.md) · [Folder actions and filenames](lever-project-desktop-paths-2026-12-16.md). |
| [#1337](https://github.com/crowbaros/crowbaros/issues/1337) **6b. Run a named project action** | 3a, action layer and #737 script operations | Prepare **Build PDF** and **Run tests**. Compare the drawer and Agent paths, including the command, working folder, output, cancellation and failure. Verify that opening a project runs nothing. Change a trusted command or destination and check trust again. Repeat in a copy once 5a lands. |
| [#1338](https://github.com/crowbaros/crowbaros/issues/1338) **6c. Clone and open** | 1a, Git operation through the action layer | Name the remote and destination. Exercise cancellation, an occupied folder and a failed clone. Preserve existing files. On success open the project once, without automatically running supplied code. [Clone walkthrough](lever-project-clone-2026-12-16.md) · [Recovery and restart](lever-project-clone-recovery-2026-12-16.md). |

## 7. The fleet

[P42–43, P51](lever-projects.md#paired-machines)

| Issue | Needs | Acceptance check |
| --- | --- | --- |
| [#1339](https://github.com/crowbaros/crowbaros/issues/1339) **7a. Link places on paired machines** | 1a, 3a, pairing and the Agent's home | Associate two repositories, link ordinary folders and undo a mistaken match. Use different paths on each machine. Verify portable preferences, local limits and separate trust. No implicit file transfer. |
| [#1340](https://github.com/crowbaros/crowbaros/issues/1340) **7b. Start and return on the chosen machine** | 7a, 1c–1e, remote thread access | Open a thread link on its owner. Check request routing with matching IDs on both machines. Disconnect before and after launch. Show incomplete search results, preserve the draft or reconcile the launch and never substitute a local run. Check unavailable harnesses and destination permissions alongside [L40–41](lever-issues.md#8-working-across-machines). |

## Evidence for each delivery

Apply [P46 and P53](lever-projects.md#delivery-standard) and the
[repository checks](../../AGENTS.md#checks). Review the proposed interaction
in context, including empty, busy and unavailable states. Preserve the
[design system](../../DESIGN.md), [desktop focus behavior](../../apps/shell/README.md#how-it-behaves-on-the-desktop)
and access to Stop. For each issue, keep the implementation, tests,
user-facing guidance and relevant evidence together.

- **Behavior.** Use deterministic fixtures in CI for reopening saved
  records, permissions, request routing, recovery, client parity and refusal
  paths. Verify both what Lever supplied and what the harness received. For a
  missing capability, check that work did not start. A stub can prove
  routing. Report native harness support only for a verified version and
  interface. Follow the [Lever defaults](lever-plan.md#defaults-for-building-lever)
  for claims about which guidance helps.
- **Desktop.** Start with the [feature map](../../lab/void/README.md#check-a-desktop-change).
  The existing `lab/void/desktop_check.py --only drawer` covers the ordinary
  drawer. Extend the scripted desktop checks to reach the new states. Use
  a fresh build. Inspect numbered captures in order at 360 pixels, around
  the 760-pixel two-column and 1,024-pixel three-column transitions where
  applicable, pinned and in a separate window. Check light and dark,
  long and duplicate names, larger text, contrast, clipping, keyboard
  focus, accessible names, expanded states, first keystrokes and Back.
  Use a recording for motion.
- **Scale.** Use the same small fixture and a repeatable larger one, for
  example 30 projects and 600 threads, on baseline and candidate builds.
  Time input to visible result for opening the list, expanding, switching,
  focusing a draft, typing, scrolling, finding a passage and reaching a
  request during background activity. Verify the result of each input.
  Report sample counts, median, p95 and baseline variation for comparable
  paths. Establish a first measurement for new paths. Check that idle
  navigation spawns no harness and that activity cannot starve Stop.
- **Record.** Identify the tested revision and base, inputs, actual results,
  unreachable states, relevant logs and captures. Separate scripted and
  live evidence. Add a fresh record for each validation. Use synthetic data
  and omit personal paths, machine details and credentials.
