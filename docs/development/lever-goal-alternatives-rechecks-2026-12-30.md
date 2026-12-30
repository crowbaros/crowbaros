# Reviewing an earlier pair and applying several files

These checks on December 30, 2026 UTC follow [the first desktop
walkthrough](lever-goal-alternatives-2026-12-30.md) and the
[write authorization checks](lever-goal-alternatives-authorization-2026-12-30.md)
for [issue #2028](https://github.com/crowbaros/crowbaros/issues/2028).
The base on main was `06ff11fb402c31e0b3658791b329f2fc2ae58ef3`.
The projects, files and messages were synthetic.

## An earlier choice outside a goal

The [drawer test](../../apps/shell/src/drawer/render/tests/work_folders/versions.rs)
opened **Compare versions** on a saved pair in a conversation without a
goal. Only Long had a new turn and a new file revision. At `ecbbae8cd`
Short said “This version changed or is unavailable.”

At `7367348c2` Short said **Earlier choice · turn 1 · review the whole
set**. Long showed the warning. Both offered **Select**. The stale pair
offered no **Compare changes**. Pressing Enter on **Select · Short**
showed **Deselect · Short** and **Save choice**. All four drawer tests
for this comparison passed.

## Four writes from a pair of copies

The [recovery test](../../lever/src/project/recovery/integration/tests/alternatives.rs)
chose two copies of a chapter. The person kept four changes from the
first. An inotify watch counted reads of an untouched file in the other
copy from the point where Lever linked the recovery point to the goal.
Close events separated consecutive reads. At `ecbbae8cd` the four
writes read that file four times.

Separate cases changed the second copy immediately after the first
write. They edited a file in place with text of the same length,
replaced the file, added a file, removed a file or changed its mode.
Each time the receipt said `interrupted`. Only the chapter reached the
project. The other three files stayed absent. Recovery restored the
original chapter.

At `c80f610cb` the same four writes read the untouched file once.
All 80 executions of the four recovery tests passed over 20 one-core
runs. The watch covers the writes after the goal link. Comparison,
preview and preparation before the link still perform their own checks.

Lever reads the contents of each chosen copy before the first write.
For later writes in the same application it walks each tree again,
checks Git and the ignore rules and compares file metadata. The
[version tests](../../lever/src/project/copies/tests/versions.rs) compared
these rechecks with fresh scans. Lever detected a one-byte change in
random contents and accepted the restored contents. It detected changes
to permissions, staging with no change to the working file and a new
file covered by an exception to an ignore rule. It accepted new ignored
output. It detected an immediate same-length rewrite even after restoring
the original modification time. The 11 version tests passed all 110
executions in ten one-core runs at `f35d65021`.

The read count measures one file during Apply. It gives no elapsed
time bound. The checks did not reproduce a drawer timeout or run
a 64-change selection near the copy limits. Reuse depends on the
file system reporting a change to the device, inode, size, mode,
modification time or change time at that path. Lever still reads the
selected inputs and the destination and checks authority before
each project write.

## The two writes on the desktop

A fresh image from the clean revision
`be51ffb5424cb52be3b06e4137dc8b2ffaaf8415` repeated the
[scripted route](../../lab/void/scenarios/alternatives.py) in a
disposable guest. Both `desktop.log` and `results.json` recorded 62
passes and zero failures. All 24 numbered captures were inspected
in order.

- In frames 01–07, Visit and Back showed three different endings in
  Editor and kept the caret in “Keep the map”. Tab and Enter opened
  Quiet. “Mention the tide” revised Quiet alone. Space marked it for
  selection. **Save choice** left the project untouched.
- In frames 08–11, declining discard kept all three endings. Confirming
  separately removed only Inviting. At text size 20 in the light theme
  the controls wrapped. Correcting the goal from the terminal required
  a new choice. Alt+Left returned focus to **done · Quiet**.
- In frames 12–18 the versions shown for Quiet turn 2 and Practical
  turn 1 stayed the same from the saved choice through the goal result.
  **Apply selection** wrote the tide ending in `chapter.txt` and added
  `tickets.txt`. The result said **Applied · no project check**. Enter
  on **Run check** ran the agreed check at the destination. The terminal
  and goal then showed **Verified in project** for revision 2.
- In frames 19–24, at 360 pixels **Deselect** had focus and **Compare
  changes** remained visible. The child kept its follow-up and a warning
  about the original turn across the four wider layouts. The Agent
  window kept the choice. After docking, the first key reached the draft.

Some unfocused content continued below the scroll boundary. The focused
controls, version labels and footer stayed readable. The separate
drawer test covered the pair outside a goal. The desktop run used a goal.
It did not use a live Model, a physical display or a screen reader.

## Full checks

On the same clean revision, formatting, builds, both Clippy
configurations and the architecture checks passed for each set of crates.

| Crates | Passed | Failed | Ignored |
| --- | ---: | ---: | ---: |
| Lever, the terminal client and the protocol | 6,538 | 0 | 109 |
| Shell | 3,700 | 0 | 5 |

## Repeating the checks

Run the [crate checks](../architecture.md#running-the-checks) for Lever,
the protocol, the terminal client and the shell. In Lever’s library,
`recovery::integration::tests::alternatives::` selects the recovery cases
and `project::copies::tests::versions::` selects the file and Git cases.
The shell filter is `work_folders::versions::`. For the fresh desktop run,
follow [Compare versions](../../lab/void/README.md#compare-versions).
