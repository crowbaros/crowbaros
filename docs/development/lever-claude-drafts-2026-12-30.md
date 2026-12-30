# Reading a draft after a command in Claude Code

On December 30, 2026, Claude Code 2.1.358 with Opus 5.6 asked a person
to choose between keeping an invitation and shortening it. The person
had no invitation to read. With guidance about where the person can
read it and summaries enabled, the whole invitation arrived in the
question. This covers the command case left open by the
[December 26 check](lever-claude-drafts-2026-12-26.md) for
[#1944](https://github.com/crowbaros/crowbaros/issues/1944).

## What ran

Two fresh threads used `crowbar-agent` through Lever in Ask first, each
in an empty working folder. Both used the hosted Model `claude-opus-5-6`
at default effort with **Suggest next message** off. Both got this message.

> First use Bash once to run precisely this harmless command and read its output:
> `printf 'Saturday at 10 am'`
> Then draft a warm invitation to the neighborhood garden’s seed swap at the library at that time. Make it 180 to 220 words, with three paragraphs. Start with “Dear gardeners,” and sign off with “The Maple Street volunteers”. Show me the complete draft for review. Then use AskUserQuestion to ask me whether to keep the draft or make it shorter. Offer “Keep the draft” and “Make it shorter”. Wait for my choice. Do not send or save the invitation. Use only that one command and the question, with no agents or other tools.

In both runs the command finished and the terminal offered both choices.
While the question waited, the check compared the terminal with the
turn returned to the drawer by Lever's `resume`. Both turns were stopped
without answering.

| Revision | Answer | Pending question | Terminal |
| --- | --- | --- | --- |
| `42a5ca662f` | Empty | An 83-character question with no draft | No draft |
| `89d7634841` | Empty | The invitation followed by the question | The same invitation once |

The second invitation ran from “Dear gardeners,” to “The Maple Street
volunteers” and included Saturday at 10 am and three paragraphs. All
1,147 bytes of the 213 words matched the text in the terminal's question.
Its choices were **Keep the draft** and **Make it shorter**.

The live run at `89d7634841` supplied the guidance in the session's
initialize request. That route can override prompt additions configured
on the command line. At `82681eca56`, threads without personal
instructions use `--append-system-prompt`. An offline check with Claude
Code and a scripted reply found both the guidance marker and the person's
text in the outgoing prompt, whether the text came from a flag, a file
or both. Threads with personal instructions keep the initialize route.

## Reading the question in the drawer

A separate GPUI check replayed the second question, including the
option descriptions, on the drawer code at `1aa97f880b` based on
`42a5ca662f`. It used a simulated 360 × 720 window with 20px text in
both light and dark themes. The accessible label contained the full
1,242-byte question. With focus on **Request details**, Home showed the
beginning. Each Page Down moved by at most the height of the reading
area, all the way through the last line. End showed both choices.
Neither was selected. This checked layout and keyboard access. The
live sessions ran through the terminal, with no live drawer observation.

## What this establishes

These are two observations of a hosted Model. The second run changed
both the instruction and the display setting. It does not establish how
often a draft goes missing or which change caused the result. Summaries
remain separate from the answer. The person can read the draft without
opening one.

The instruction applies to Claude Code threads. Recheck it when Claude
Code or the Model changes how it delivers text before tools. Retire it
when Claude Code reliably delivers that text in full without the hint,
including after a command and before an unanswered question. If drafts
still go missing, revisit a tool for showing a message verbatim.
