# Reusing builds between checkouts

On December 29, 2026 I compared three ways to build Lever's test suite in a
second checkout of `28e857b7`: from nothing, with a compiler cache, and from a
copy of the first checkout's build. I also released one checkout's outputs
with [`base/outputs.py`](../../base/outputs.py).

## Work

Each Lever row ran `cargo build --offline --locked --all-features -p
crowbar-lever --profile test --examples --test suite` with Rust 1.101.0 and
eight jobs, held to eight logical processors. Target and intermediate folders were
new and private, and no other compiler wrapper was set. The cache was sccache
0.23.0 with its own folder, server and socket. The one-file change added a
function to `lever/src/lib.rs`.

Processor time is that of Cargo and its children, plus the cache server's and its
children's. The peak is their anonymous memory, sampled every 0.25 s. The
machine was shared and busy, with a load average from 23 to 44, so elapsed
times compare loosely. Queue time is not included.

## Lever

| Build | Trial | Elapsed (s) | CPU (s) | Peak (GiB) | Hits / misses |
| --- | --- | ---: | ---: | ---: | ---: |
| First checkout, no cache | 1 | 144.7 | 508.0 | 2.54 | |
| First checkout, empty cache | 1 | 280.1 | 681.1 | 2.56 | 0 / 821 |
| Second checkout, no cache | 1 | 199.8 | 618.0 | 2.61 | |
| | 2 | 158.2 | 530.3 | 2.61 | |
| Second checkout, filled cache | 1 | 182.3 | 428.9 | 2.67 | 604 / 217 |
| | 2 | 136.0 | 364.0 | 2.56 | 604 / 217 |
| Second checkout, copied build | 1 | 87.3 | 144.9 | 2.66 | |
| Second checkout, copied build, its files newer | 1 | 113.4 | 200.0 | 2.64 | |
| One file changed, no cache | 1 | 30.8 | 46.4 | 1.61 | |
| One file changed, cache | 1 | 23.1 | 37.7 | 1.87 | 0 / 0 |

The same build's processor time changed with the machine's load. The three plain
builds took from 508 to 618 s, a spread of about 20%, so any one figure is
approximate. In both trials the cache took about 31% off the second checkout's
processor time. That rests on two pairs, each run under similar load. Filling
the cache cost about 173 s more than the plain first build. That is one run of
each, with a load average of 44 against 23, so it is only a rough cost. The
later build saved 189 s in one trial and 166 s in the other, so over two
checkouts the cache comes out about even. A gain needs a third checkout, which I
did not build. The cache did nothing for the edited file: Cargo compiles
workspace crates incrementally, and sccache passes those through, as it does
programs and procedural macros. With no hits, the gap between the two edit
rows is not the cache's doing.

The outputs took 3.81 GiB in each checkout with or without the cache. The
cache held 0.19 GiB after the first build and 0.31 GiB after the last.

I also started two builds of `crowbar-protocol` together, four jobs each. Each
figure is the processor time of both builds. The run that filled the cache was
done once, and the others twice.

| Two builds together | Run 1, CPU (s) | Run 2, CPU (s) |
| --- | ---: | ---: |
| No cache | 101.4 | 99.7 |
| Empty cache | 118.5 | |
| Filled cache | 92.6 | 91.3 |

For a crate this small a full cache saved 8 to 9%, less than the spread the
machine's load gave Lever's builds.

## The cache server and a test run

`capacity.py` gives a test run a temporary directory and deletes it afterwards.
I ran `cargo test` in one small package through it, then `cargo build` in
another, with two dependencies from the registry.

| Server | Test run | Build after it |
| --- | --- | --- |
| Started by the test run | Passed | `Failed to create temp dir` |
| Started first with `sccache --start-server` | Passed | Passed |

With the server started first, a second test run and build in new folders passed
too, with six hits in all. After the failure, stopping the server and starting it
again was enough. With `SCCACHE_IDLE_TIMEOUT=0` an idle server still ran after
621 s, past sccache's default limit of 600 s, and with 3 it was gone within
minutes. I did not leave one idle for a whole day.

## What must rebuild

A small package with a helper crate went through the same cache, with
incremental builds off so that the helper could be cached.

| Change | Helper | Program printed |
| --- | --- | --- |
| None, new folders | Reused | Its own text |
| Compiler, flags, feature, or helper version and lockfile | Rebuilt | The new values |
| Another checkout, same source | Rebuilt | Its own text |
| Another checkout, different source | Rebuilt | Its own text |
| Helper broken in one checkout | Failed there | The other checkout still ran its own |
| Every cache file overwritten with junk | Rebuilt, then reused | Its own text |
| Cache emptied | Rebuilt | Its own text |
| Cache turned off, server stopped | Rebuilt | Its own text |

## A copied build can run the wrong code

The copy was the cheapest, and it is not safe. I built one checkout, then
gave a copy of its build to another whose helper said something else but whose
files were older. Cargo compiled nothing and ran the first checkout's code.
With newer files it rebuilt. Cargo compares file times here, and a checkout's
files can be older than another's build. So there is no copying tool.

## Releasing one checkout's outputs

Two checkouts each built `crowbar-protocol` through `capacity.py` into external
folders. Each held 584 MiB, none of it in shared extents.

| Step | Result |
| --- | --- |
| Dry run on the second | Lists what would go, removes nothing |
| Release of the second | Both folders gone |
| Release again | Refused, no build recorded it |
| Build the first again | Nothing compiled, 0.33 s in Cargo |
| Build the second again | 60.0 s of processor time, 62.5 s the first time |

A release while that checkout had a build running was refused. Free space on
the shared disk moved for other reasons too, so it is not a measure here.

## Not measured

Shell, a returning reviewer's own build beside these, time spent waiting for
Cargo's locks, changes to the local GPUI patches, and which edits rebuild Shell.
