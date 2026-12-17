# Choosing how a project starts a thread

On 2026-12-17 UTC I ran the [project preferences check](../../lab/void/README.md#review-project-preferences)
on `c1e81d059bf70767dc677c653fafd3d37afe30af`. It included
independent launches on top of main
`5936164e2066e17ce75f4e85e98c5c19c96119d8`. The fresh build used
one 1280 × 960 guest display in Dark with default text size and local
scripted Models. I read the eight passing checks in `results.json`
and inspected captures 01 through 13 in order.

## Two projects called Books

In 01 I selected **second/Books** with the arrow keys and opened
**Project settings** with Shift+F10 and Enter. In 02 Lever Settings
showed the second folder's path. The harness and mode came from Lever
Settings. The Model and effort followed the harness.

I used Tab and Enter to choose OpenCode, Spare One, High and Ask first
in 03–06. Each menu showed a focus outline and a check beside the
current choice. In 07 I reset the mode with **Use Lever Settings**.
In 08 only the mode had reverted to Lever Settings. The first project
kept its original choices. The scripted Model received no message during
inspection, saving or reset.

On `f5f8bf097f794a3578e8664e0d730c3a64853dbd` with the same main base,
the check timed out after closing Settings and reopening the drawer.
The selection was lost. On the completed run I closed Settings with
Escape and opened the drawer again. Ctrl+Shift+N started a draft under
the same second heading. In 09 the picker named the project as the
source of the harness, Model and effort. The mode came from Lever
Settings. In 10 the first message reached Spare One with High effort.

## A draft with its own choice

I chose Spare One and High in another draft, typed a message and moved
the draft to **first/Books**. That folder offered only Stub One. In 11
the drawer named the unavailable Model above the intact message. Enter
had sent nothing. I chose Stub One and returned to **second/Books**.
The text and explicit Model remained in 12. The second message reached
Stub One once. The original thread still showed Spare One and High in
13. The narrow header shortened the full path and the project selector
kept the distinguishing parent folder visible.

The service tests exercised intersecting folder limits, disabled
harnesses and choices that would broaden access. The Settings tests
checked accessible names, source descriptions and focus order. Project
resource budgets and usage controls remain with
[assignment limits](lever-issues.md#l25-queue-assignments-that-exceed-a-project-budget)
and [resource use](lever-issues.md#l26-show-and-limit-resource-use-by-project).

This run did not measure speed or exercise a screen reader, Light,
larger text, multiple displays, physical hardware or live inference.
