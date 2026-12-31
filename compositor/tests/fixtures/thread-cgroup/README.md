# The thread control groups' contract

Lever puts each thread's processes in a control group of the thread's own:
`threads/<thread ID>` or `threads/.projects/<project ID>/<thread ID>` under
Lever's own control group, `/crowbar-lever`.
Fulcrum and the root helper each learn which thread a process belongs to by
reading `/proc/<pid>/cgroup`, each with code of its own. These files are what
that file can hold, with the thread each one names, written once.

Each `.cgroup` file is the whole of one `/proc/<pid>/cgroup` file, as the
kernel writes it. [`threads.json`](threads.json) is one flat JSON object. It
gives each file's name the ID of the thread it names, or `null` where it
names none.

| File | The process is in | Thread |
| --- | --- | --- |
| [`thread.cgroup`](thread.cgroup) | A thread's control group | `t-0123456789ab` |
| [`project-thread.cgroup`](project-thread.cgroup) | A thread under its project's limit | `t-0123456789ab` |
| [`project-subgroup.cgroup`](project-subgroup.cgroup) | An action below a project thread | `t-0123456789ab` |
| [`project-only.cgroup`](project-only.cgroup) | Only the project group | None |
| [`thread-subgroup.cgroup`](thread-subgroup.cgroup) | A group inside a thread's, as a subagent's is | `t-0123456789ab` |
| [`hybrid.cgroup`](hybrid.cgroup) | A thread's control group, on a machine that also has a named version 1 hierarchy | `t-0123456789ab` |
| [`lever.cgroup`](lever.cgroup) | Lever's own group, `lever` | None |
| [`lever-subtree.cgroup`](lever-subtree.cgroup) | Lever's control group itself | None |
| [`threads-directory.cgroup`](threads-directory.cgroup) | `threads` itself, in no thread's group | None |
| [`sibling-name.cgroup`](sibling-name.cgroup) | A group beside `threads` whose name starts as it does | None |
| [`elsewhere.cgroup`](elsewhere.cgroup) | A group named as a thread's is, under another control group | None |
| [`bus.cgroup`](bus.cgroup) | The group of the person's buses, as a program that a bus started is, whoever asked for it | None |
| [`person.cgroup`](person.cgroup) | A session's group, as the person's own program is | None |
| [`root.cgroup`](root.cgroup) | The root control group | None |
| [`legacy.cgroup`](legacy.cgroup) | Version 1 hierarchies alone, with no unified line, one of them named as a thread's is | None |

Every file here is one the kernel can write. A group the kernel marks
` (deleted)`, and a group under `threads` whose name is no thread ID, are not
here: the two ends do not yet give the same answer for them.

## The tests that read them

Each end has a test that reads these files.

| End | Where | What its test holds |
| --- | --- | --- |
| Fulcrum | `each_control_group_file_names_the_thread_the_contract_gives_it`, in [`tests/suite/contract_cgroup.rs`](../../suite/contract_cgroup.rs) | `thread_of_cgroup`, in [`src/window_actions.rs`](../../../src/window_actions.rs), given `/crowbar-lever/threads`, names the thread `threads.json` gives each file |
| The root helper and Lever | `each_control_group_file_names_the_thread_fulcrums_contract_gives_it`, in [`libs/crowbar-ipc/src/cgroup.rs`](../../../../libs/crowbar-ipc/src/cgroup.rs) | Given `/crowbar-lever`, `caller_from_proc_cgroup_bytes_under`, which the root helper reads a caller with, and `thread_id_from_proc_cgroup_under`, which Lever does, each name the thread `threads.json` gives a file, and no thread where it gives none. The first takes `bus.cgroup` alone for a program a bus started |

Each test also fails when a `.cgroup` file is here that `threads.json` does
not name.

`crowbar-ipc` is built in the root Cargo workspace, which does not build
Fulcrum, so Cargo does not count these files among what its crates depend on.
CI's [`classify.py`](../../../../.github/workflows/classify.py) runs its tests
when a file here changes.
