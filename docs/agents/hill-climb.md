# The hill climb

The hill climb runs the desktop check, scores the run against the last one
on the same target, and files or updates a `hillclimb` issue for each
failure (#618). Someone who picks up an issue reruns its scenario and the
score shows whether the fix worked. This page is the reference each person's
own hill-climb skill follows. It names no machine. What it leaves to that
skill is marked **your skill**: how your test machine is reached and its
disk written, which checkout the hill climb runs in, and where the report
goes.

The hill climb reports, and files or updates issues. Fixing, pushing, and
pull requests wait for a person to ask.

## When it runs

`AGENTS.md` lets an agent run the desktop check when the person it works
for asks, now or ahead of time on a schedule they set. Either way the loop
below is the same. A scheduled run is unattended: when a step needs the
person, such as a decision or a disk to write that they have not already
agreed to, it stops there and says so in the report.

## Guardrails

- **A lab build on a fresh disk.** The VM boots a new copy of Base's disk
  every run. On real hardware, write a lab build (`base/void_base.py build
  --lab-account`) to the test machine's disk before each run. Base's boot
  checks set the person's password, write to the keyring, and restart
  Fulcrum, Lever, and the session bus, which harms a person's own account.
  The scenarios also reboot, stage a snapshot's restore, and install Claude
  Code, so a reused disk carries the last run's changes into this one, and
  its score compares with nothing.
- **Keyring and session bus checks run in the guest or on the test machine.**
  The machine running the agent has the person's own keyring and bus. To
  retry a failed step, rerun its scenario with `--only`, never by hand on the
  runner.
- **Issues, comments, and shots name nothing about our homes or machines.**
  Say "the VM" or "real hardware with" the GPU the scorecard names. Read every
  body before it goes out, and every shot before it is attached. Leave out
  host names, addresses other than QEMU's own, accounts other than the lab
  account, and absolute paths: give a run's files relative to the checkout,
  as `.lab/void-desktop-checks/<run>/`.
- **Every run is evidence.** The hill climb never uses `--no-build`, and
  runs from a checkout with no uncommitted changes.
- **The desktop check alone is scored.** The Claude Code check
  (`lab/void/claude_check.py`) installs the newest Claude Code, so its result
  moves when CrowbarOS did not. It is no part of the hill climb.

## The checkout it runs in

A run's files are under the `.lab/` of the checkout it ran in, so the last
scorecard is found only there. Run the hill climb from one checkout kept for
it and used for nothing else, a worktree of the repository at `origin/main`.
Its `.lab/void-desktop-checks/` then holds every run, VM and hardware alike,
and its own Base build cache, `.lab/base/`, which another checkout's checks
never write. The first build there is a cold one. **Your skill** names this
checkout.

## The loop

### 1. Bring the checkout to `main`

```sh
git fetch origin
git switch --detach origin/main
git status --porcelain        # prints nothing, or stop: the run would not be evidence
```

### 2. Find the last scorecard

The last whole-suite, evidence scorecard of the same target, found before
this run writes its own. `kind` is `vm` or `hardware`:

```sh
kind=vm
last=$(for card in .lab/void-desktop-checks/*/scorecard.json; do
  jq -r --arg kind "$kind" \
    'select(.evidence and (.dirty | not) and .only == null and .target.kind == $kind)
     | "\(.written) \(input_filename)"' "$card" 2>/dev/null
done | sort | tail -n 1 | cut -d' ' -f2-)
```

`--no-build` runs write `scorecard-not-evidence.json`, so the glob skips
them. With no last scorecard, this is the first run: every failure is new,
and the report says there was nothing to compare with.

### 3. Run the desktop check

On the VM:

```sh
lab/void/desktop_check.py
```

It builds Base with the lab account and runs Base's boot checks and every
scenario in the suite, in order, on one boot. A failed check ends the run, so
the scenarios after it are `not run`. It exits 1 when a check failed, and 0
otherwise. Its last line ends `Evidence: <run directory>`. Set `run` to that
directory, which holds `desktop.log`, `results.json`, `scorecard.json`, and the
shots. Most of a run is the build: give it no short timeout.

On real hardware, with a lab build of this commit freshly written to the
machine's disk:

```sh
CROWBAR_HARDWARE=<ssh destination> lab/void/desktop_check.py --target hardware
```

It builds nothing. The machine is named in the runner's environment or its
own SSH config, never in the repository. The run:

- stops before any check, and says why, on a disk that is not a lab build or
  that has run the scenarios before;
- names the build the disk holds in its log, and says `NOT EVIDENCE` when the
  disk was built from another commit than the checkout: write the disk again;
- skips what only the VM can do, each with its reason;
- writes `scorecard.json` with `target.kind` set to `hardware`.

The lab's README, under On real hardware, says what it skips and what it
keeps out of its files.

**Your skill** says how the test machine is reached, and how a fresh lab
build is written to its disk first.

### 4. Compare

With no last scorecard there is nothing to compare: skip this step, and take
every failure in the new scorecard as new in step 5.

```sh
[ -n "$last" ] && lab/void/scorecard.py compare "$last" "$run"
```

Each line starts with what it reports. The ones the hill climb acts on:

| Line | What it means | What the hill climb does |
| --- | --- | --- |
| `NEWLY FAILS` | A check fails that did not in the last run | Files or updates an issue (step 5) |
| `SLOWER` | A timing moved by more than its measured noise | Files or updates an issue for the timing, from `--json`'s `timings` with `verdict` `slower` |
| `NEWLY PASSES` | A check that failed now passes | Reports it, and names the open issue for it |
| `RAN DIFFERENTLY` | A scenario skipped or not run in one run | Reports it. An earlier failure usually cut the run short |
| `DIFFERS` | The runs differ in target, harness, `only`, or uncommitted changes | Reports it. A harness that moved explains a change that CrowbarOS did not |
| `NOT JUDGED` | A timing with no measured noise | Reports how many. No timing's noise is measured yet |
| `RESULT` | `nothing regressed`, or `regressed:` with what did | Goes in the report as it is |

It exits 0 when nothing regressed, 1 when something did, and 2 when it cannot
read a scorecard. On 2, report the error and file nothing.

A check that failed in both runs is no `NEWLY FAILS` line, but it still
fails. Step 5 works from every failure in the new scorecard, and the
comparison says which are new.

### 5. File or update an issue for each failure

The failures of the new run, one JSON object each, since a detail may run
to several lines:

```sh
commit=$(jq -r .commit "$run/scorecard.json")
jq -c '.scenarios | to_entries[] | select(.value.result == "fail") | .key as $s
       | .value.checks[] | select(.result == "fail") | {scenario: $s, check: .name, detail}' \
  "$run/scorecard.json"
jq -c '.outside_scenarios[] | select(.result == "fail") | {check: .name, detail}' "$run/scorecard.json"
```

One issue covers one scenario. Its body's first line is the **finding
mark**, which the next run finds it by:

```text
Hill-climb finding: scenario <name>
```

Timings use `Hill-climb finding: timing <name>`, and failures before any
scenario `Hill-climb finding: before any scenario`. The issues that plan the
hill climb (#618 to #622, and #656) carry `hillclimb` and no finding mark, so
the hill climb never takes one for a finding.

For each scenario that failed, as `name`, look for an open finding:

```sh
gh issue list --repo crowbaros/crowbaros --label hillclimb --state open --limit 500 \
    --json number,title,body \
  | jq --arg mark "Hill-climb finding: scenario $name" \
      '.[] | select((.body | split("\n")[0] | rtrimstr("\r")) == $mark) | .number'
```

- **An open finding:** comment on it with this run. Each run an issue
  holds has its **run line**, `Hill-climb run: <commit> on <kind>`, with the
  full commit and `vm` or `hardware`. When the issue already holds this run's
  line, add nothing:

  ```sh
  gh issue view <n> --repo crowbaros/crowbaros --json body,comments \
    | jq --arg line "Hill-climb run: $commit on $kind" '[.body, .comments[].body] | any(contains($line))'
  gh issue comment <n> --repo crowbaros/crowbaros --body-file <comment>
  ```

  The comment starts with the run line, then says whether the comparison
  called the failure new or it failed in the last run too, and gives each
  failed check with its detail, and the shots.
- **No open finding:** file one. Search `--state closed` with the same mark,
  and name any it finds as seen before.

  ```sh
  gh issue create --repo crowbaros/crowbaros --label hillclimb --label needs-triage \
      --title "<scenario>: <check> fails" --body-file <body>
  ```

A new finding's body:

````markdown
Hill-climb finding: scenario <name>

Hill-climb run: <commit> on <kind>

The desktop check's `<name>` scenario failed on `main` at <commit>, on <the VM, or real hardware with the GPU>.

**Failed:** `<check>`

```text
<the check's detail>
```

**Last run:** <passed at <commit>, failed there too, or none to compare with>.
**Harness:** <harness name and version from the scorecard>.
**Shots:** <names, attached below>.

**Rerun only this scenario:**

```sh
<the command for the run's target, below>
```

Filed by the hill climb (`docs/agents/hill-climb.md`). Keep the first line:
the next run finds this issue by it.
````

The rerun command is for the target the run was on, since a failure on real
hardware may pass on the VM:

```sh
lab/void/desktop_check.py --only <name>                      # the VM
CROWBAR_HARDWARE=<ssh destination> \
  lab/void/desktop_check.py --target hardware --only <name>  # real hardware
```

For real hardware, the body also says to write a lab build of the commit to
the machine's disk first, and leaves `<ssh destination>` as it is: the
machine is never named.

`gh` cannot attach an image. List the shots that show the failure by name,
and put their paths in the report, so the person drops them into the issue.
The scorecard's `shots` list holds the run's captures, and a check's detail
often names the one it read.

A failure before any scenario means the run never reached the desktop: the
build, the boot, or the guest's SSH. When its detail shows the runner at
fault, such as a full disk, no network, or another check running in the same
checkout, report it and file nothing. Otherwise file it as above.

A scenario `not run` is reported and not filed. The failure before it is
the finding.

### 6. The exploratory run, when asked

The exploratory run lands with #621. It gives the Agent a real Model, Claude
Fable 5.2, through a signed-in Claude Code harness instance, and asks it for
tasks a person might. Nobody scores it, and it is not compared. Run it only
when the person asks and has set the token it reads, as #621's section of
the lab's README says:

```sh
lab/void/exploratory_run.py
```

When Lever does not report the instance signed in, the run stops before the
first task. Its findings' `run.stopped` says why. Report that, and file
nothing.

It writes `findings.json` in its run's directory under
`.lab/void-exploratory-runs/`. A task is a finding when its `error` is set,
its `turn_end` is not `done`, or something it should leave has `seen` false.
File each as in step 5, with the mark `Hill-climb finding: exploratory task
<id>`, after checking for an open finding with that mark and for an open issue
that already describes the same fault. The body says what was asked, what it
should have left and what was found, how the turn ended, the harness and its
version, and the Model. It says that a real Model ran, so the fault may be
the Model's. Rerun one task with `lab/void/exploratory_run.py --only <id>`.
When `run.token_found_in` names a file, file nothing from that file, and tell
the person.

### 7. Report

The report holds:

- what ran: the `main` commit, the target with its renderer and GPU, and the
  check's `RESULT` line;
- the score: the comparison's `RESULT` line and each `NEWLY FAILS`,
  `NEWLY PASSES`, `RAN DIFFERENTLY`, `SKIPPED DIFFERENTLY`, and `DIFFERS`
  line, or that there was no last run;
- the issues filed and the issues commented on, each with its link, and the
  shots to attach to each, by path;
- the failures not filed, and why;
- the exploratory run's result, or why it did not run;
- the run's directory.

**Your skill** says where a scheduled run leaves it. The report stays with
the person, so it may name the runner's paths.

## Picking up a finding

Run the issue's scenario alone on `main`, then on your branch, and compare
the two. Use the issue's own rerun command, so both runs are on the target
the finding came from: for real hardware that is `--target hardware`, with a
lab build of each commit freshly written to the machine's disk before its
run.

```sh
lab/void/desktop_check.py --only <name>                # on main: it fails
lab/void/desktop_check.py --only <name>                # on your branch
lab/void/scorecard.py compare <main's run> <your run>
```

`NEWLY PASSES` on the failed check, and `RESULT: nothing regressed`, show the
fix worked. Say so in the pull request. The hill climb's next run on `main`
after the merge shows it in the score.
