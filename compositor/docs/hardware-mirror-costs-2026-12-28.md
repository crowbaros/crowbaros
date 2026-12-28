# Mirror copy costs, December 28, 2026

This follows the [live measurements](hardware-mirror-readback-2026-12-28.md).
Fulcrum at `53f97252e1`, based on `2a655a8fbb`, redraws the visible
bounds of a changed surface so filtered edges stay current. An
instrumented release build ran the same 6144 × 2560 desktop at 125%
scale and the same two animations on the main GPU. A worker wrote
alternating DRM dumb buffers on the other card. Timers paced both
outputs at 119.991 Hz and 30 Hz. The main display was still disconnected,
so these results cannot establish physical page-flip or input timing.

## Picture and animation

The 3840 × 2160 buffer held a 3840 × 1600 picture between two 280-pixel
black bars. At native size I could read “Mon, Dec 28 · 12:16 AM” in
the top bar, “Reading.txt”, the Editor menus, “The quick brown fox jumps
over the lazy dog.” and 1234567890. The focused editor showed the caret
at the start of the first line. Nothing was clipped.

Each rate uses 359 intervals from 360 presentation timestamps for a
320 × 180 animation, then a full-screen animation, in run order.

| Mirror | Small, frames/s | Full, frames/s |
| --- | ---: | ---: |
| Off | 119.658 | 118.997 |
| 3840 × 2160 | 119.991 | 117.375 |
| 3840 × 2160 | 119.991 | 117.696 |
| Off | 119.658 | 118.343 |

The median and p95 intervals were 8.334 ms throughout. Full-screen
animation missed two to five more refreshes per 359 intervals with the
mirror active.

## Input

After each pair of animations a client changed its full-screen colour in
response to synthetic keystrokes and pointer motion, alternating every
40 ms. Times run from the scheduled event to presentation feedback.
There were 190 samples of each kind per condition.

| Event | Off, median | 4K, median | Off, p95 | 4K, p95 |
| --- | ---: | ---: | ---: | ---: |
| Key | 6.101 ms | 4.710 ms | 9.586 ms | 8.335 ms |
| Pointer | 7.801 ms | 7.965 ms | 11.256 ms | 19.374 ms |

Dispatch p95 was 0.405 ms with the mirror off and 0.412 ms with it on.
The 95th percentile for pointer responses rose by about one refresh
with the mirror active. This test measures the responding frame,
separate from movement of the hardware cursor.

With the input workload alone, two more runs per condition gave
190 responses of each kind. Key median / p95 went from 5.841 / 10.746 ms
to 6.125 / 9.781 ms. Pointer median / p95 went from 9.195 / 15.815 ms
to 7.917 / 17.769 ms. One mirrored run overlapped another test and was
repeated in isolation. The table and these figures use isolated runs only.

A separate experiment retaining the GPU render target between copies
gave 116.739 frames/s full screen and a pointer p95 of 28.792 ms. It did
not address the long responses.

## Giving the main draw priority

At `95c79346cd` the mirror waited for a pending main draw. Full-screen
animation ran at 119.658 frames/s in both mirrored trials. Pointer p95
was 10.300 ms. A second wake from a different card could still start
the copy early. At `027ecddaf9` only a source draw can end that wait
while a draw remains pending. The same workload gave these results, in
run order. The clock read “Mon, Dec 28 · 12:25 AM” and the whole line of
Editor text and the digits remained readable at native size.

| Mirror | Small, frames/s | Full, frames/s |
| --- | ---: | ---: |
| Off | 119.658 | 119.658 |
| 3840 × 2160 | 119.658 | 119.991 |
| 3840 × 2160 | 119.658 | 119.326 |
| Off | 119.991 | 119.658 |

The same alternating input after the animations gave 190 samples of
each kind per condition.

| Event | Off, median | 4K, median | Off, p95 | 4K, p95 |
| --- | ---: | ---: | ---: | ---: |
| Key | 8.124 ms | 5.051 ms | 14.805 ms | 9.615 ms |
| Pointer | 11.404 ms | 6.571 ms | 16.594 ms | 10.069 ms |

The median and p95 frame intervals stayed at 8.334 ms. Across both
full-screen runs each condition missed two refreshes. Across the small
runs the main display missed one extra refresh with the mirror in 718 intervals. Dispatch
p95 was 0.448 ms without the mirror and 0.382 ms with it. The longest
pointer response reached 18.553 ms with the mirror and 16.864 ms
without it. These are short trials with synthetic events. They do not
establish a physical latency improvement.

With the input workload alone, two runs per condition gave another
190 responses of each kind. Key median / p95 went from 6.187 / 10.641 ms
to 5.515 / 8.999 ms. Pointer median / p95 went from 7.647 / 11.391 ms to
5.770 / 10.350 ms. The 95th percentile for dispatch went from 0.442 ms
to 0.391 ms.

## One 1920 × 1080 mirror

The baseline used the fixed cap, RGBA conversion and full-frame scaling
from `2a655a8fbb` in the same harness. Both versions drew 1920 × 800
for two runs of the same animations. Times include startup. Each draw
and readback too short to log counts as 0.100 ms, its upper bound.
Draw and write times measure work on different threads.

| Code | Copies | Mean draw and read | Mean buffer write | Small, frames/s | Full, frames/s |
| --- | ---: | ---: | ---: | ---: | ---: |
| Baseline | 382 | 1.141 ms | 1.096 ms | 119.658 | 119.658 |
| `53f97252e1` | 380 | 0.771 ms | 0.406 ms | 119.658 | 119.658 |
| `027ecddaf9` | 380 | 0.633 ms | 0.413 ms | 119.991 | 119.991 |

## Mirrors sharing one image

A separate optimized CPU benchmark timed the production row writer,
including the black bars, into ordinary memory. Each value is the
median of seven writes for a 6144 × 2560 desktop. These times exclude
drawing, GPU readback and page flips.

| Shared image | Destination | Write |
| --- | --- | ---: |
| 1920 × 800 | 1920 × 1080 | 0.18 ms |
| 3840 × 1600 | 1920 × 1080 | 3.84 ms |
| 3840 × 1600 | 2560 × 1440 | 54.29 ms |
| 2560 × 1067 | 1920 × 1080 | 41.40 ms |

A single 1080p mirror gets a direct row copy. Halving both dimensions
uses a four-pixel average. Other reductions weight each pixel by its
overlap with the destination. This keeps thin strokes visible but can
limit the refresh rate of every mirror on the same card. The main
display does not wait for those writes.
