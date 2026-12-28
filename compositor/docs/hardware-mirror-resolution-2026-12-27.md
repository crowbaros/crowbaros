# Mirror resolution, December 27, 2026

An instrumented release build of Fulcrum at `9d6370d6cf`, based on
`2a655a8fbb`, ran a separate shell at 125% scale on a machine with two
graphics cards. The connected displays ran at 6144 × 2560 at 119.991 Hz
and 3840 × 2160 at 30 Hz. The test left the running desktop in control
of both displays.

The main GPU rendered the scene offscreen. Fulcrum drew and read back
the mirror through GLES. A worker wrote alternating DRM dumb buffers on
the second card, paced by that display's vertical blanks. The test used
the main output's refresh period for a timer in place of page flips.
This exercises the rendering and copy cost on hardware. It cannot measure
physical scanout, contention from flipping these buffers or input latency
through a KVM.

## Reading the picture

A capture from the second card's 3840 × 2160 buffer showed the picture
from row 280 through 1879, with black above and below. At native size the
top bar read “Sun, Dec 27 · 11:44 PM”. In Editor, “The quick brown fox
jumps over the lazy dog.” and the digits 1234567890 were legible without
clipping. The same crops from the enlarged 1920 × 800 copy were blurred.

## Animation

A client alternated two striped buffers on frame callbacks, first in a
320 × 180 region at the lower right and then across the 4915 × 2048
logical desktop. Each cell covers 360 frames, in run order. Every frame
received presentation feedback. Across each run the median and 95th
percentile of the 359 intervals were 8.334 ms and the longest was
16.668 ms.

| Mirror | Small region, frames/s | Full screen, frames/s |
| --- | ---: | ---: |
| Off | 119.658 | 119.326 |
| 3840 × 2160 | 118.669 | 118.669 |
| 3840 × 2160 | 119.326 | 118.997 |
| Off | 119.326 | 119.326 |

These are the main output's timer-backed `wp_presentation` timestamps.
The mirrored runs missed up to three more refreshes per 359 intervals
than the unmirrored runs. This workload measures composition of existing
buffers. It does not include decoding video or rendering a game.

## Input

The test alternated synthetic key and pointer events every 40 ms inside
the separate compositor. The client changed its full-screen colour on
each event. Four runs per condition gave 380 responses of each kind.
Times run from the scheduled event to dispatch or to presentation feedback
for the responding frame. Input timestamps for feedback have 1 ms precision.

| Measurement | Off, median | 4K, median | Off, p95 | 4K, p95 |
| --- | ---: | ---: | ---: | ---: |
| Dispatch, both kinds | 0.042 ms | 0.052 ms | 0.351 ms | 0.379 ms |
| Key to frame | 5.247 ms | 4.958 ms | 9.149 ms | 9.415 ms |
| Pointer to frame | 6.739 ms | 7.628 ms | 10.509 ms | 11.307 ms |

The pointer response median rose by 0.889 ms. The longest pointer
response was 17.098 ms with the mirror off and 19.398 ms with it on.
These samples measure the app's response, separate from the hardware
cursor. They do not establish equal physical pointer or typing latency.

## Copy cost

Times include the mirror draw and synchronous readback on the main
thread, and separately the buffer write on the worker. The 1080p runs
used smaller buffers at the same 30 Hz pacing. The baseline used the
fixed cap, RGBA conversion and full-frame scaling from `2a655a8fbb`.
Both 1080p runs drew 1920 × 800. The 4K runs drew 3840 × 1600.

| Buffer | Copies | Draw and read, median / p95 | Write, median / p95 |
| --- | ---: | ---: | ---: |
| 1920 × 1080, baseline | 403 | 1.756 / 1.974 ms | 1.001 / 1.118 ms |
| 1920 × 1080 | 407 | 0.999 / 1.804 ms | 0.428 / 0.554 ms |
| 3840 × 2160 | 1270 | 2.963 / 4.149 ms | 1.579 / 1.758 ms |

At 1080p the small and full runs both gave 119.991 frames/s, compared
with 118.997 and 119.326 on the baseline. At 4K the longest draw and
read took 11.389 ms, more than one main refresh period.
