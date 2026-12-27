# Two graphics cards, December 27, 2026

The release build of Fulcrum at `391606e494`, based on `834698c898`,
ran on physical hardware. Each of two graphics cards had a display
connected before startup.

## Display and input

Fulcrum chose the firmware boot display even though the other card
had the lower device number. The main display kept its 6144 × 2560
mode at 119.991 Hz. The mirror lit at 3840 × 2160 and 30 Hz.

The second display showed the clock, date, sign-in controls and wallpaper.
The picture ran from row 280 through 1879, with a black band on each side
of that range. A moving pointer produced independent DRM completions on
both cards. The mirror's median interval was 33.333 ms over 152 flips.
After switching to a text console and back with the second connector
forced off in sysfs, only the main display was enabled. Restoring detection
and repeating the switch brought the mirror back in the same mode.

## Main display cadence

A temporary build of the frame latency probe opened a 320 × 180 layer
on the lock screen without keyboard focus. It alternated two solid buffers
on frame callbacks. The coloured rectangle was visible in the lower right
of the mirrored picture. The table uses the main output's
`wp_presentation` timestamps, including every interval in each run.
The first two runs used the forced-off connector. The next two used the
30 Hz mirror.

| Mirror | Frames | Frames/s | Median interval | 95th percentile | Longest |
| --- | ---: | ---: | ---: | ---: | ---: |
| Off | 360 | 119.99 | 8.335 ms | 8.662 ms | 8.935 ms |
| Off | 360 | 119.99 | 8.334 ms | 8.715 ms | 8.783 ms |
| On | 600 | 119.99 | 8.334 ms | 8.623 ms | 9.259 ms |
| On | 360 | 119.66 | 8.334 ms | 8.439 ms | 15.850 ms |

All submitted frames received presentation feedback. The main display
continued at about 120 frames/s with the mirror active. One interval
approached two refreshes in the last run. This measures a small animated
region on a locked desktop. It does not establish performance for
full-screen video or heavy GPU loads. No password was entered. Physical
cable removal, window placement while unlocked, suspend and reboot were
outside this run.
