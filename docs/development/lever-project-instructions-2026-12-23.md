# Instructions on the real harnesses

On December 23, 2026 UTC, Lever gave the person's instructions to three
installed CLIs and each one sent them to its Model. **Codex 0.177.3**,
**Claude Code 2.1.354** and **OpenCode 2.4.5** ran with throwaway homes and
no network but loopback. A script stood in for each Model and kept every
request. No account and no live Model took part. The
[contract](../../lever/README.md#what-a-session-is-given) describes what
Lever does with these findings.

## Through Lever

Each thread had four turns, with Lever restarted between them. The global
file `global/instructions/style.md` held one text, then another, then was
removed, then came back.

| CLI | New session | After a change | After removal | After it came back |
| --- | --- | --- | --- | --- |
| Codex | Developer instructions, after the person's own from `config.toml` | A developer message with the new text | A developer message that the earlier ones no longer apply | Not run |
| Claude Code | System prompt | The new text alone in the system prompt | No text | The new text alone |
| OpenCode | System prompt, under the file's path | Its own notice with the new text | Its own notice that the file no longer applies | Its own notice with the text |

The Codex row is a [test in the suite](../../lever/tests/suite/codex/real_client.rs)
that CI runs. The other two rows came from a temporary test. The stand-ins
that CI uses for Claude Code and OpenCode now follow what these CLIs did.

On Codex, a fork after the first reply of a thread that had since been given
a change was told the change as well. Without that message its Model heard
only the first text.

OpenCode 2.4.5 also took over a session started in a terminal, with the
file saved before the thread was opened. Its Model got the text once with the
first message, not again with the second, and the new text after a change and
a restart.

When the file applied only to another harness, Lever opened such a session
again in the same process. OpenCode 2.4.5 and 2.6.7 may drop a session that is
opened again right after it is closed, so Lever does not close it in between.
The first message and the two after it then went through in 12 of 12 runs on
each version, and the Model could use Lever's tools in every turn.

In another OpenCode run, a thread worked in a subfolder of a project and the
person then made that subfolder a project of its own. With text in the old
project, the new one, both or neither, the Model's system prompt held the new
project's text alone, or none, from the next message on and after a restart.
A message stopped while its session was opening, a changed file and a second
message gave the Model only the changed text.

## What each CLI does by itself

These ran on the CLIs directly, with marked files in a Git repository and
a subfolder as the working folder.

- **Codex drops a change on resume.** `thread/resume` accepts
  `developerInstructions` and leaves the old text in the history. The new
  text appears only after a compaction. `thread/inject_items` adds it at
  once and keeps it across restarts. The parameter replaces
  `developer_instructions` from the person's configuration, so Lever sends
  both. `additionalContext` was not used because Codex cut an entry
  of 131 KB to about 40 KB.
- **Claude Code records its system prompt.** On resume it sent the first
  `appendSystemPrompt` again, whatever the new process was given.
  `systemPromptSnapshot: false` at initialization made it send the current
  one. A later start without that setting went back to the recorded prompt.
  Lever sends the setting with every text, so a recorded prompt never holds
  one.
- **OpenCode watches the file.** It compares the file with what the session
  was told and announces the difference. Once a process has opened a session
  in a folder, it does not find a file written later. Opening the session
  again in that process, or a new one, did not help. A new process found it.
- **Long text.** 131 KB arrived whole through all three channels Lever uses.
- **Files they read.** Codex read `AGENTS.md` from the repository root down
  and `AGENTS.override.md` in its place in the same folder. OpenCode read
  `AGENTS.md`, or `CLAUDE.md` in a folder without one. Claude Code read
  `CLAUDE.md`, `CLAUDE.local.md` and `.claude/CLAUDE.md`, and never
  `AGENTS.md`.
- **How far up they look.** With a repository inside a larger folder, Codex
  and OpenCode read only the repository's own file. Outside Git they read
  only the working folder's. Claude Code read the folder above in both cases.
- **Skills they read.** With one marked skill in each folder, Codex listed
  those in `~/.agents/skills` and its own folder. OpenCode listed those and
  `~/.claude/skills`. Claude Code listed only `~/.claude/skills`.
- **Forks.** `thread/fork` with `lastTurnId` leaves out a developer message
  added after that turn, and ignores a different `developerInstructions`.

## Not covered

Antigravity needs an account to open a session. Its ACP options list no
place for added instructions, so Lever reports that it has none and does not
say which files it reads. Side ran with the scripted CLIs only. Whether a
Model follows the text is a question for [Hone](hone-plan.md).
