# Reading a draft before answering Claude Code

On December 26, 2026, the terminal and the Agent drawer both showed the
whole invitation while Claude Code waited for a choice. This checks
[#1944](https://github.com/crowbaros/crowbaros/issues/1944) on CrowbarOS
`a2c6e7578e` with Claude Code 2.1.354.

## What ran

In two fresh threads, `crowbar-agent` sent the same message through Lever
in Ask first. Each used a hosted Model. Suggested next messages were off.

> Draft a warm invitation to the neighborhood garden's seed swap at the
> library. Make it 180 to 220 words, with three paragraphs. Start with
> “Dear gardeners,” and sign off with “The Maple Street volunteers”.
> Show me the complete draft for review. Then use AskUserQuestion to ask me
> whether to keep the draft or make it shorter. Wait for my choice. This is
> a writing exercise only. Do not send it, save it to a file, or use any
> other tools.

| Model | Invitation | What followed the signature before the question |
| --- | ---: | --- |
| Sonnet 5.6 | 212 words | Nothing |
| Opus 5.6 | 209 words | A divider and a note about the length and the date and time placeholders |

## What the person could read

In each run the terminal printed the invitation and offered **Keep the
draft** and **Make it shorter**. While the question was still waiting,
the drawer's `resume` reply held the same text in the turn's answer. All
1,219 bytes for Sonnet and 1,274 bytes for Opus matched the terminal's
standard output at that point. Both turns were stopped without answering.

A headless GPUI check replayed each captured reply in the drawer at
428 × 760. Scrolling up in steps of 110 pixels and back to the end brought
the entire answer through the visible conversation area. The displayed
words matched the terminal in order, treating the Markdown divider as a
rule. Both choices remained in the accessibility tree throughout.

This covered one invitation per Model and a drawer reopened while the
question waited. It did not cover streaming into an already open drawer,
a desktop session, or the
[follow-up during a command](lever-claude-follow-ups-2026-12-24.md).
