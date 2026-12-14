# A command one byte beyond the first page

[Trace a finding](https://github.com/crowbaros/crowbaros/issues/1059) · 2026-12-14 UTC

I repeated the [long-answer check](lever-follow-up-2026-12-14.md)
in a clean 1280 × 960 guest at `558d19861095ae4a8fb271f29667a0fccf2656c0`
on main `7a777fff7592625daad7dcce00b00855f796d98c`.
The scripted Codex harness reported a command at byte 65,537.
Lever returned 65,536 of the 65,624 bytes on the first page.

The review pane kept progress with the work and offered **Read more**.
The draft named turn 1. I cleared it, read the rest and drafted again.
The answer and the new draft both started with the recommendation to
test a restart after the second attempt. **Clear** stayed in place
when the pointer moved. The thread still held one turn.

| Before Read more | After Read more |
| --- | --- |
| ![The first page and the turn reference](assets/lever-paging-2026-12-14/first.png) | ![The recommendation in the answer and draft](assets/lever-paging-2026-12-14/conclusion.png) |

The captures show the review pane. I used no live Model, account,
physical hardware, screen reader or real Share.
