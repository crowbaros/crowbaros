# Stopping a report while a reviewer works independently

On 2026-12-21 I ran `lab/void/desktop_check.py --only group-stop` on a
fresh build of `4babcfee8` over `8a73adf43` on main. The disposable
guest used a scripted harness. All 23 checks passed.

I opened the seven numbered captures in order. Frames 01 to 04 covered
the [two groups and restart](lever-group-stop-2026-12-21.md). The
stopped group kept its completed answer and offered **Read partial
result**. The other group returned “Finding 3” once. Restarting Lever
and repeating Stop left both outcomes intact.

For the last three frames I started a separate review and made its only
reviewer independent.

| Frame | What I did and saw |
| --- | --- |
| 05 | The group showed **Return pending** and **Stop group**. The reviewer showed **Independent** beside its elapsed time. The terminal listed the pending return and the independent reviewer. |
| 06 | I clicked **Stop group**. The group showed **Group stopped**. The reviewer still showed **Independent** and its timer advanced. The terminal still listed the reviewer as working and had no pending return. |
| 07 | I let the reviewer finish. The drawer and terminal showed “Finding 1” for the stopped group. The child kept its answer and the parent still had only its original turn. |

The group status, reviewer and controls fit without clipping. The drawer
kept keyboard focus. I did not run a live Model or test a late approval
in the guest.
