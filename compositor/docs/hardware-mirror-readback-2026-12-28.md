# Mirror readback on two graphics cards, December 28, 2026

This follows the [offscreen measurements](hardware-mirror-resolution-2026-12-27.md).
The first live runs exposed a slowdown that the timer-backed output did
not predict. All builds here are based on `2a655a8fbb`.

## Live output

A release build of Fulcrum at `9d6370d6cf` ran its own desktop on a
separate virtual terminal. The main output was 6144 × 2560 at 119.991 Hz,
scale 125%, with a hardware pointer. The second card drove a 3840 × 2160
mirror at 30 Hz. For the single-display runs only the main card was
visible to that compositor.

In the 3840 × 2160 KVM capture, the top bar read “Sun, Dec 27 · 11:53 PM”.
At native size I could read Editor's file name, menus, “The quick brown
fox jumps over the lazy dog.” and the digits 1234567890. The image was
centred between black bars, without clipping.

The same client alternated two striped buffers on frame callbacks,
first in a 320 × 180 region and then over the 4915 × 2048 logical
desktop. Each rate uses all 359 intervals in 360 main display
`wp_presentation` timestamps. No frame was discarded.

| Mirror | Small, frames/s | Full, frames/s | Small p95 | Full p95 |
| --- | ---: | ---: | ---: | ---: |
| On | 107.158 | 119.546 | 16.670 ms | 14.136 ms |
| Off | 119.992 | 120.210 | 8.611 ms | 8.369 ms |
| Off | 119.990 | 120.221 | 8.622 ms | 8.368 ms |
| On | 104.556 | 105.234 | 16.672 ms | 16.668 ms |

After each pair of animations, a virtual keyboard and mouse supplied
100 key presses and 100 pointer motions through the kernel's input
devices. A client changed colour for each on a full-screen layer.
All 800 responses were presented. From the input event's millisecond
timestamp to the responding page flip, key median / p95 went from
3.729 / 7.859 ms to 2.301 / 7.039 ms with the mirror. Pointer median /
p95 went from 5.814 / 9.520 ms to 2.355 / 12.844 ms. The long pointer
responses and missed refreshes called for another change.

## Reusing pixels

In an instrumented run, full readbacks alternated between about 3 and
11 ms. A main refresh takes 8.334 ms. Delaying copies until a main flip
alone gave 105.323 / 119.876 frames/s for small / full animation.
Reusing the allocation gave 118.669 / 120.210 and readbacks around
2.5 ms after the first two. Combining both gave 118.997 / 120.211.
These were live experiments with the same 360-frame workload.

Fulcrum at `97ce718244` reuses the pixels and tracks damage with them
so a small animation can skip the full readback. It leaves the main
display's scheduling alone.

## Check of the revised path

The main display disconnected between the live experiments and the run
of the revised build. That run stopped at the mode check. The comparison
below used an instrumented build at `97ce718244` with the same GPU,
shell, display sizes, scale and animations, and alternating real dumb
buffers on the second card. Both refresh periods used timers, 119.991 Hz
and 30 Hz. The worker returned each snapshot after writing it.

| Mirror | Small, frames/s | Full, frames/s |
| --- | ---: | ---: |
| Off | 119.658 | 118.997 |
| 3840 × 2160 | 119.326 | 118.669 |
| 3840 × 2160 | 119.991 | 118.997 |
| Off | 119.658 | 118.997 |

The median and p95 intervals were 8.334 ms throughout. The same
synthetic input as in the offscreen measurements gave 190 samples of
each kind per condition. Key response median / p95 went from 6.823 /
10.303 ms to 5.435 / 9.533 ms. Pointer response went from 11.802 /
16.997 ms to 8.185 / 17.493 ms. The pointer p95 difference is less
than the 1 ms precision of the event timestamps.

A separate 1920 × 1080 run gave 119.991 frames/s for both animations.
Across the two animations and startup, 188 draws and reads over 100 µs
took 0.743 ms at the median and 2.620 ms at p95. The 189 buffer writes
took 0.390 / 0.419 ms. The earlier 1080p baseline used display blanking
to pace the worker and included input, so the percentiles describe
different workloads.

These timer-backed results measure rendering and copying. They cannot
establish the final build's physical page-flip rate or input latency.
