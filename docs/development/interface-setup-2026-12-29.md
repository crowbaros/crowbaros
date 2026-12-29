# Setting up the Interface jobs

On December 29, 2026 UTC I measured two parts of what each [`Interface`
leg](../architecture.md#running-the-checks) does before its own work. One is
the Ubuntu packages it installs. The other is the Cargo build archive that all
five legs restore.

The CI figures come from the logs of the 305 successful Interface jobs in 39
runs on `main` and 23 pull request runs, from December 27, 19:28 to December
29, 14:03. GitHub's runners ran 261 of them and Depot ran 44. The last commit
is `28e857b7`. Times are medians unless the text says otherwise.

## Packages

Every leg installed the libraries GPUI links and nine packages of PDF, picture
and video tools. Only Viewer's code and tests start those tools.

I ran the commands of each leg in Ubuntu 24.04 containers with Rust 1.101.0.
One image had only the libraries. The other also had the tools.

| Leg | Without the tools |
| --- | --- |
| `Apps` | All 22 test programs passed |
| `Shell` | All 3,692 tests passed |
| `Desktop` | Both checks passed |
| `Lint` | Both Clippy commands on every app, and the tests of the four apps that build without GPUI, passed |
| `Viewer` | 206 of 478 tests failed and one timed out. All 478 passed with the tools |

I built every program with only the libraries. The first run of `Shell` hit the
container's limit of 2,048 processes and threads. The result above is from a
run without that limit.

I then took one package at a time from the full image and ran 102 Viewer tests
that cover pictures, PDFs and media. All 102 passed with every package.

| Package removed | Failures in 102 tests |
| --- | ---: |
| `poppler-utils` | 23 |
| `ffmpeg` | 21 |
| `qpdf` | 11 |
| `libmpv2` | 8 |
| `libvips-tools` | 7 |
| `libheif-plugin-libde265` | 5 |
| `libheif-examples` | 4 |
| `libheif-plugin-dav1d` | 3 |
| `libjxl-tools` | 1 |

So Viewer needs every package, and its leg fails when any one is missing.

| | All packages | Libraries alone |
| --- | ---: | ---: |
| Download on GitHub's runner | 78.2 MB | 4.6 MB |
| New files on GitHub's runner | 216 MB | 9 MB |
| Processor time to install in an empty container, three runs | 20.3 to 22.0 s | 6.3 to 6.5 s |

The figures for the libraries alone on GitHub's runner add up the packages in
one job's log that the libraries need. The container starts with fewer packages
than the runner, so its times show the direction and not the saving.

The install step took 27 s on `main` and 7,204 s combined on the 222 GitHub
jobs other than Viewer's. Depot's image already has FFmpeg and Poppler. It
downloads 8.6 MB for all packages and the step takes 6 s.

## The build archive

Nearly every GitHub job restored one archive of about 1.49 GB. That took 50 s,
of which 7 s was the download and 40 s was unpacking. The 261 jobs spent 11,284
s on it, out of 100,627 s of combined runner time. Depot's jobs found no
archive and built all 584 to 595 units, as
[designed](../architecture.md#running-the-checks).

### What each leg builds again

A unit is one crate built one way. `Cold` is a job that found no archive, in
four runs, or one for Shell and Viewer. The compile times leave out what Lint
builds to put in the archive.

| Leg | Cold | After a Lever message edit | Compile, cold | Compile, after the edit |
| --- | ---: | ---: | ---: | ---: |
| `Lint` | 1,450 on `main`, 1,006 on a pull request | 65 | 279 to 401 s | 173 s |
| `Apps` | 637 | 13 | 219 to 262 s | 72 s |
| `Shell` | 595 | 4 | 229 s | 115 s |
| `Viewer` | 584 | 4 | 248 s | 46 s |
| `Desktop` | 659 | 13 | 321 to 406 s | 157 s |

Pushes grouped by what they did to the protocol, for the three cases of #1915.
None of them is a pure case. Of the 23 pushes in the sample that edited Lever's
messages, 22 also edited an app, nearly always the shell, and most pushes with
other protocol edits changed a manifest or the dependencies too:

| Change on `main` | Pushes | Units built again on Lint, Apps, Shell, Viewer and Desktop | Five legs combined |
| --- | ---: | --- | ---: |
| Only `libs/crowbar-protocol/src/lever` | 19 | 65, 13, 4, 4 and 13 | 2,088 s |
| Other protocol files, with or without Lever's | 5 | 94, 13, 4, 4 and 13 | 1,981 s |
| No protocol file, only an app other than the shell | 3 | 2 to 45, 1 to 14, 0 to 5, 0 to 5 and 1 to 15 | 1,767 s |

Pushes with a Lever message edit cost about as much as those with a shared type
edit, and in both every app a leg uses was built again. These times cannot say
what a message edit costs alone. Lint's 94 comes from the four runs that first cleared the
workspace's builds, because dependencies or a manifest had changed too. An app
edit rebuilds more than the app when the archive is some pushes old. The
archive is replaced only when the protocol, `crowbar-ui`, the root manifest,
the dependencies or the tools change.

In one Lever message push the five legs built 99 units. `crowbar-protocol` was
built 11 times, six of them on Lint. Lint compiles the test programs again,
after the other legs have done so, to put them in the archive. Preparing it
took 6,286 s and saving it 799 s over 30 runs.

### What is in it

The test programs' build in the container held 5.9 GB. The workspace's own
crates were 3.4 GB, nearly all test programs, and the dependencies 2.4 GB.
Compressed as CI does, both together were 936 MB and the dependencies alone 352
MB. Unpacking took 20 and 22 s for both, and 9 and 15 s for the dependencies,
on a machine with other work. I did not measure Clippy's part.

### Archives kept

GitHub allows the repository 10 GB. At the end of the sample it held seven
archives of 6.83 GB: the Base root 2.35, Interface 1.49, the Base build 1.00,
Rust 0.85, the Void packages 0.80, Kani 0.33 and Guardrails 0.02. Until that
morning the Base build was 4.14 GB, which made the total about 10 GB. Every
push that changes an input saves another copy before `Old builds` deletes the
one it replaces.

In 43 hours `main` saved 30 Interface archives, about 45 GB. In that time four
runs found no Interface archive on GitHub's runners, eight found no Rust
archive and two found no Base build. GitHub does not log why an archive is
gone. The deletion step does not account for it, since it deletes only when it
finds the replacement. The four Interface runs took 386 to 905 s a leg, against
medians of 262 to 443 s with one.

## Decision

The archive stays as it is.

- **One archive for each leg: no.** The test legs need the same dependencies,
  so each archive would repeat them in a store that was full for most of the
  sample. A missing archive costs a leg more than the 40 s of unpacking.
- **An archive of dependencies alone: not yet.** Most runs in this sample
  rebuilt every app, so they restored about 3 GB of test programs for nothing.
  On the 20 `main` runs whose dependencies had not changed, preparing and saving
  the archive took 4,613 s that such an archive would not need. But 52
  jobs found an archive with their exact key and reused its programs: 12 of
  Lint, 10 of Apps, 9 of Shell, 9 of Viewer and 12 of Desktop. Had each compiled
  for its leg's median after a Lever message edit, that would be about 3,200 s
  more. It leaves about 1,400 s, or 1% of the GitHub runner time in the sample.
  If unpacking also halved, 247 restores would save about 4,440 s more. That is
  the container's ratio, and an upper bound here: CI's archive also holds the
  crates' sources, GPUI and Clippy's files. All of these are estimates.
  Against that, a job that reuses the programs today would wait longer: by the
  difference of the medians 16 s on Viewer, 30 s on Shell, 37 s on Apps, 78 s on
  Desktop and 114 s on Lint. Shell and Viewer reuse nothing when they run on
  Depot.
- **A crate boundary for Lever's messages: not from this.** No push in the
  sample shows the edit alone. Apps outside Lever read those messages too, and
  these logs do not say which apps could have been left alone.

No Interface leg was the last to finish before `CI passed` in any of the 61
runs that show it. On pull requests that was a Lever leg. On `main` it was
almost always `Base boots`. A smaller archive would save runner time and would
not have made any of these runs finish sooner.

Try the archive of dependencies when an Interface leg is what `CI passed` waits
for, or when the store runs out of room again. It has to be tried in CI, with
the checks for stale builds from #1284 and #1843 kept.

## Not measured

- The install step on GitHub's runner with the libraries alone. The first run
  with the change shows it.
- Processor time on CI's runners. The logs give elapsed time only.
- An archive in another layout, or a changed manifest, patch or broken source
  against one. The layout did not change.
