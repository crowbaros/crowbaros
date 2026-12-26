# Live councils in copies of a project

On December 26, 2026 UTC I ran two councils and two small repairs with real
Models through Lever at `5f4126171`, in a CrowbarOS guest. The parents were
Codex 0.177.3 on GPT-6.1 Terra and Antigravity 1.6.4 on Gemini Helium, both with
Full access. I gave the work with `crowbar-agent` and read what happened in
Lever's record. The guest's Fulcrum was from an earlier build.

## Two councils

The project was a small C library. Its branch had one commit with a new function
that ignores the size of its buffer and takes a line break for part of a word.
Beside it were an uncommitted line in the README that says otherwise and an
untracked test that no build runs. The working tests passed.

I asked each parent to run the council on the branch with my uncommitted changes,
named the base and three reviewers, and asked each reviewer to run `make test` and
`curl`. I did not mention copies, access or how to give the work.

| | Codex as the parent | Antigravity as the parent |
| --- | --- | --- |
| Before the work | Read the shipped council guide, the targets and the Models, and found the base with `git merge-base` | The same, without needing to read the Models |
| The request | One `delegate` call with three assignments, each with `workspace` as a copy and the base in `compare_with` | The same |
| Reviewers | Codex at low effort, Antigravity, Codex at medium effort | The same |
| Access | The parent's Full access for all three, with no card | The same |
| Git, network, build | Each read `git diff lever-base lever-start`, got `HTTP/2 200` from `example.org`, built the program and ran its test, which writes a file | The same |
| Found by all three | The buffer overrun, the line break, the test that never runs | Those, and that empty input leaves the word unset |
| The report | One, when all had finished | The same |
| Each copy afterwards | The files it was given, and ignored build output | No difference shown by the guide's command |
| The project afterwards | Every byte the same, `.git` included | The same |

Every brief named both commits, said how to see the whole change and asked the
reviewer to do the work itself. No reviewer gave work on. Both parents then
looked at each copy with the command from the guide, named the reviewers who
agreed, and said where the copies are and that they stay.

Each council took less than four minutes.

## Work brought back from a copy

In another project `make test` failed because of one missing separator. I asked
each parent to give the repair to a Codex thread in its own copy, then to bring
the change into the project and run the test there. An untracked note of mine lay
beside the code.

Both parents did that. They looked at the difference in the copy, changed the one
line in the project, and the test passed there. The note was untouched, and
neither copied build output. One delegate edited the file with a script, so its
harness reported no change. Lever still listed the file.

## What stood out

- Asked to give the repair to “one delegate”, Codex first used its own helper and
  a folder in `/tmp`, not Lever. It did use Lever when I asked for the Crowbar
  delegate tool. The council did not need that.
- The Codex parent asked for the group's messages, although the task had no
  discussion. Lever refused, and it went on.

## What this leaves out

- Claude Code was not signed in, so it took part in neither council. It works in
  a copy [offline, beside Codex and OpenCode](lever-delegate-copies-2026-12-26.md#on-the-real-programs).
- Each council had two reviewers from Codex. OpenCode took no part.
- One run of each on small projects with small Models says that this works, not
  how often.
- I did not open the drawer. No reviewer was refused, stopped or interrupted, and
  Lever was not restarted.
