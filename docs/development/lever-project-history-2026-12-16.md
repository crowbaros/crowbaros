# Checking which threads the Agent can read

On December 16, 2026 UTC the [project history walkthrough](../../lab/void/README.md#review-project-history)
ran on a fresh build at `19e6196bdf6729cdf94b97610098874440c39503`.
Its base on `main` was `785104a5acf7ae20d19e804fa9583006056d45c5`.
Run `lab/void/desktop_check.py --only project-history` from the repository
root. The guest ran Lever and OpenCode with a local scripted Model.
It used synthetic folders and conversations. No hosted Model ran.

## What the person and the Agent saw

All 29 checks in `results.json` passed. I inspected the four drawer
captures in order. The project names, code block, draft and refusal fit
the default drawer. The focus stayed with the drawer at each capture.

| Input and capture | Observed result |
| --- | --- |
| Open the thread list, `01-person` | The person saw five threads across CrowbarOS, Manuscript and two questions with no project. The Agent in CrowbarOS listed its own thread and the saved route. At home it listed only itself and could not read the other question. |
| Open Chapter notes, `02-source` | The Manuscript thread showed a sentence above and below the code block, with a Copy control beside the block. |
| Copy the block, open the CrowbarOS question and paste, `03-selected` | Only “A blue heron” appeared in the composer. The answer above it showed the link with the title Chapter notes. |
| Press Enter, `04-refused` | The selected line reached OpenCode. The new Model requests contained neither adjacent sentence nor the source title. The scripted answer echoed the tool error including “This thread is unavailable.” |

The saved route first returned its answer. Adding a root below the
repository made the same ID unavailable. Choosing CrowbarOS restored
the read. Archiving and deleting the route both prevented further
reads. The deleted thread contributed no title or count to the list.

## Repeatable checks and limits

The [in-process tests](../../lever/tests/in_process/service_in_process/history.rs)
also checked stale sessions, Stop, pagination, assignments, overlapping
folders and aliases. The [wait tests](../../lever/tests/in_process/service_in_process/wait_thread.rs)
checked the project and caller again at reply time. The handoff check
covered saved wait results alongside history and task details. Across
the protocol, Lever, terminal client, shell and Lever Settings, 3,057
tests passed and three desktop peers were ignored. The harness shutdown
test ran separately under an isolated user ID. Formatting, both Clippy
checks, guardrails, 158 xtask tests, Python lint, 221 lab tests and 90
workflow tests passed.

This check covered Lever's history tools under the shared account. It
did not measure isolation of programs or access to files outside Lever.
It used one display and the default appearance. It measured no timing
or scale changes. Repeat the membership checks when search and Side
are available.
