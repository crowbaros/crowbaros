# Stopping one reader in a live Claude Code workflow

On December 30, 2026 UTC, the live check for
[#1784](https://github.com/crowbaros/crowbaros/issues/1784) used Lever and
`crowbar-agent` at `e49a5add71c7c0a87ed672ecab99203c5e089a0a`, based on
`main` at `06ff11fb402c31e0b3658791b329f2fc2ae58ef3`. Claude Code 2.1.358
ran Opus 5.6 at default effort in Ask first mode.

## Input

A fresh folder contained two synthetic text files, `red.txt` and
`blue.txt`, with distinct closing lines. The person sent the following
prompt and allowed the workflow once after matching its script.

```text
Use the native Workflow tool once with the following exact script. Do not use Agent, a shell, another tool, or edit anything yourself. If Workflow is unavailable, say so and stop. When the workflow ends report which reader finished and which was skipped. Do not retry.
export const meta = { name: 'Survey', description: 'Check the books', phases: [{ title: 'Read' }] }
phase('Read')
return await parallel(['red', 'blue'].map(s => () => agent('First say Checking '+s+'. Use Read on '+s+'.txt only. After reading, use no more tools and reply with the final line. Do not delegate or modify anything.', {label:'Check '+s, phase:'Read'})))
```

## What happened

A resume on Lever's surface socket showed **Survey** with two working
readers, **Check red** and **Check blue**. Each had its own ID and run,
offered Stop and had no message control.

With `THREAD` standing for the thread, `RED` and `BLUE` for Lever's reader
IDs and `RUN` for the red reader's current run, the commands were

```sh
crowbar-agent stop-subagent THREAD RED RUN
crowbar-agent subagent THREAD RED
crowbar-agent subagent THREAD BLUE
```

The first command exited successfully and printed “Asked the subagent to
stop.” The red reader kept its prompt and stopped before reading. The
blue reader kept working. Its record showed “Checking blue.”, a Read of
`blue.txt` and the file's closing line. Survey finished. The parent
continued once, reported the blue result and the skipped red reader,
and made no retry.

After restarting Lever with the same state, a second surface resume
showed the same parent links, states, messages and acts. Both focused
terminal commands opened the saved readers for reading and offered no
live controls.

This check covered a live workflow, its parent, the surface protocol and
the terminal. It did not exercise a graphical drawer or send a message
to a Claude Code reader. The [protocol checks](lever-subagent-controls-2026-12-30.md)
give the scope of the individual controls for each harness.
