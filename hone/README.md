# Hone

[H0a](h0a/README.md) reconstructs a historical shell review from a
pinned revision. Its synthetic preparation tests need only Python and
Git. CI runs them with `python3 -m unittest hone.h0a.test_cases`. The
historical builds and the check of the isolated inputs run locally.

[H0b](../docs/development/hone-issues.md#h0-qualify-the-backend) checks
whether Inspect AI can grade a saved review twice with one execution.
The experiment uses a synthetic tab counter and scripted replies in the
CrowbarOS research domain. It measures the adapter and the graders.
[Backend qualification](../docs/development/hone-h0.md) remains open.

## Set up

Use Linux with Python 3.12–3.14, `libseccomp.so.2` and permission to install
seccomp filters on your own processes. CI uses uv 0.14.0. From the repository
root, install the locked wheels into `hone/.venv`. Only setup needs access to
the public package index.

```sh
uv sync --project hone --locked --no-build --no-python-downloads
```

The [lock](uv.lock) pins Inspect AI 0.3.297, the Python seccomp bindings
and their dependencies. With the wheels cached, add `--offline` to repeat
setup disconnected. Base, Lever and the Void lab use their own environments.

## Verify offline

```sh
hone/.venv/bin/python -EsB hone/offline.py
hone/.venv/bin/python -EsB hone/offline.py --test
```

Each command starts a fresh proof. The first prints the verdicts and the
private run directory. The second runs the proof and its checks, including
wrong files and line numbers, unavailable isolation and failed executions.
The Hone CI job runs the second command.

[The experiment](experiment.toml) supplies a brief and five trials.
Each becomes an Inspect sample. The solver starts one external process
per sample. Inspect's `none` model rejects generation. No harness, Provider,
sign-in, guest or historical case is involved.

| Trial | Scripted review | `behavior_v1` | `location_v2` |
| --- | --- | --- | --- |
| a | Correct finding and location | Hit | Hit |
| b | No finding on the defective input | Miss | Miss |
| c | No finding on the control | Clean | Clean |
| d | Unsubstantiated finding on the control | Unsupported | Unsupported |
| e | Correct finding without a location | Hit | Rejected |

The first grader matches the exact scripted description of the failure.
The second also requires the correct file and line. A missing answer or
failed process stops further reviewer calls and the proof. Neither counts
as a missed finding.

## Isolation and evidence

The coordinator clears inherited settings, starts with a temporary home
and blocks network sockets before loading Inspect. Each reviewer gets the
brief, a reply selector and read-only standard input from a fresh project.
Before running the script, the launcher installs a Linux syscall filter.
It permits reads from standard input, writes to standard output and the
runtime operations needed to finish. The proof requires the kernel to deny
reading a private evaluator marker, writing the project, reading or writing
the actual grade log and opening a socket. Any setup or probe failure stops
execution. This boundary covers the bundled scripted reviewer only.

Each private `.lab/hone/runs/<run-id>/` contains the frozen definition, a
marker, the invocation record and the original Inspect log in `execution/`.
Hone reloads that log from disk and appends the second grade to a copy.
It reads back the copy, checks that each answer has both grades and
verifies the full answers, earlier verdicts, original log digest and five
invocations stayed unchanged. Only a verified copy becomes
`location_v2.eval`, linked by the original log digest.

Keep `.lab/hone/` and its `runs/` directory accessible only to the owner
(mode 0700). CI reports failing test names or the exception type. It
uploads no records or failure diagnostics.
