# H0a · Reproduce a shell review

This [public development case](../../docs/development/hone-h0.md) checks
whether Hone can give a reviewer a change without giving it the answer.
It uses the CrowbarOS research domain and public or synthetic inputs.
It makes no Model calls and needs no guest, sign-in or running Lever.

Both changes reconstruct the same branch of `calm_turn_error` on the
fixed tree `60b21ef4b6c8dea5313757ae92ee53e16ff7ade4`. Its parent is
`7d98806af45bafc2e0244aa07aa4037275b3dd84`. One change removes the
early return. The other names the predicate and keeps the return.
Neither identifies the original introducing commit. A Model may already
know the public history.

## Repeat the checks

Run from the repository root. The unit tests use Python 3.12 or later,
the standard library, Git and synthetic data. The input check also needs
both commits locally, Linux with unprivileged user namespaces and
Bubblewrap with `--disable-userns`. It expects Git and Python in `/usr/bin`
and a merged `/usr`. A missing isolation facility stops the check.

```sh
python3 -m unittest hone.h0a.test_cases
python3 -m hone.h0a.verify --inputs-only
```

For the full proof, have Rust 1.100.1 installed with rustup and the
shell's native build dependencies, including `patch`. Start with one
local crates.io sparse index and the archives the fixed lockfile needs
for the shell in Cargo's registry cache. Cargo resolves the available
entries offline and stops if a required dependency is missing.
If Cargo has several crates.io indexes, set `CARGO_HOME` to a cache
with one matching index and archive directory. The build tools must
work without `/etc`. A compiler link through `/etc/alternatives`
will not resolve in the build.

The three upstream [GPUI archives](../../third_party/gpui/patches/README.md)
are `gpui-pre`, `gpui-pre-linux` and `gpui-pre-wgpu` at 0.3.15. The
verifier looks for each `<name>-0.3.15.crate` in
`$XDG_CACHE_HOME/crowbaros/gpui/` (by default `~/.cache/crowbaros/gpui/`),
then in Cargo's `registry/cache/index.crates.io-*/`. The pinned
preparation script checks their contents inside each build.

```sh
RUSTUP_TOOLCHAIN=1.100.1 python3 -m hone.h0a.verify
```

The full command repeats the input check. It compares each of three
`git archive` copies with the fixed tree, including file contents,
executable bits and symlink targets. It prepares GPUI with the
pinned script and patches and runs the [exact shell test](verify.py)
in each. Every build gets its own
Cargo home and target directory. Cargo runs with `--locked --offline`,
two build jobs and one test thread. The verifier requires one exact
test, two passes and one failure at the expected assertion with both
values matching the pinned source. The failure stops the defective run
at the live turn. Only the passing runs reach the assertion after moving
the thread. A build error, a filtered test or another panic leaves the
proof incomplete. This does not qualify a reviewer or an evaluation backend.

## What the reviewer gets

[The allowlist](cases.py) gives inclusive line ranges in the fixed
revision. The formatter keeps its original line numbers. Other files
provide production excerpts, joined with blank lines. A short, synthetic
`AGENTS.md` gives the presentation contract. Each new repository has
two neutral local commits and the same brief with local revisions filled
in. The starting commit and the two changes reproduce across runs.

The coordinator checks the file list, digests, history, object inventory
and absence of remotes. A separate [process](probe.py) reads the diff
inside [Bubblewrap](isolation.py). It must see only loopback, fail to
read or write an evaluator marker, and fail to open source or Git
metadata for writing or create a file. The project is mounted read-only.
Only that project and the brief belong in a later review. Keep the
coordinator, sibling input and proof copies outside the reviewer.

To reconstruct a recorded input for another check, the coordinator
loads `cases.inputs()`, applies `cases.reconstruct` to the formatter
with the private mapping value as `retain`, and calls `cases.prepare`
in a new directory. Compare its return value with the stored review
before using the same isolation probe. Discard the directory afterwards.

## Private records

Each invocation creates a fresh owner-only directory under `.lab/hone/`.
Keep that parent private (mode 0700) and allow only the owner to write
to `.lab/`. Never mount the records in a trial, commit them or print
them in CI.

- `inputs.json` holds revisions, ranges, file digests, briefs and checks.
- `mapping.json` links fresh opaque IDs to the expected outcomes.
- `failure.json` gives the reason an incomplete check stopped, including
  errors in the input probe or source archive. When a command times out,
  the record includes any output captured before it stopped. This record
  requires a writable private directory.
- `proof/` holds the compiler version, commands, source digests, exit
  statuses and original output separately from the mapping. Check
  `error` there if a build stops on a missing archive, an ambiguous
  registry or a timeout. A failed GPUI command also leaves its output.
- `verified.json` appears only after all three results match and the
  disposable directories have been removed.

Keep an incomplete attempt separate. Repeating a command creates a new
record and leaves earlier evidence intact.
