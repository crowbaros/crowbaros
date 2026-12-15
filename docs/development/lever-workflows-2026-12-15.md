# Following work in Lever and Lever Settings

[Threads working together](lever-issues.md#1-threads-working-together) · 2026-12-15 UTC

I ran the [drawer](../../apps/shell/README.md#build-and-run) and
[Lever Settings](../../apps/lever-settings/README.md) galleries from
`1149b9e675f974d0f82f31a6f449e6f619102709`, built on main
`ee830e95fae93519519374ea76181cfbc8c03dab`. The native windows ran in an
isolated Wayland session in both light and dark themes. The galleries use
sample threads, files and harnesses. They handle changes in memory.
No Model ran. The [desktop walkthrough](lever-drawer-2026-12-14.md)
covers the connection to Lever in a guest.

## Choosing where a thread runs

In the [wide picker](assets/lever-workflows-2026-12-15/picker-wide.png)
I used Tab and Enter to browse Anthropic on OpenCode. **Current** stayed
beside Claude Code. The fill followed the harness and provider I browsed.
The outline showed keyboard focus on Claude Opus 5.5. The note below said
that choosing it would move the thread and change **Accept edits** to
**Ask first**.

[At 360 pixels](assets/lever-workflows-2026-12-15/picker-narrow.png),
search had a row of its own. The destination, the change in access and
the scope of the hosted Models switch also fit
[at 360 × 480](assets/lever-workflows-2026-12-15/picker-short.png).
[Searching for Sonnet](assets/lever-workflows-2026-12-15/search.png)
showed the two versions under their respective harnesses.

In the [move history](assets/lever-workflows-2026-12-15/pending.png),
the thread had moved to OpenCode. The clock and **Next** both pointed
to Claude Work for the next turn. The note explained how to stay on
OpenCode.

## Following three reviews

- The [narrow drawer](assets/lever-workflows-2026-12-15/reviews.png)
  showed one answer, one review in progress and one waiting question.
  [With two conversations open](assets/lever-workflows-2026-12-15/beside.png),
  the parent had **Stop all** and the reviewer had **Stop review**.
- In the [waiting review](assets/lever-workflows-2026-12-15/question.png)
  I checked a custom answer. At 360 × 480 I clicked
  [Detach](assets/lever-workflows-2026-12-15/detach.png).
  The confirmation took the place of the question. With the keyboard
  attached before the click, Escape brought back the
  [unsent answer](assets/lever-workflows-2026-12-15/answer.png).
  Clicking **Cancel** did the same.
- The [evidence](assets/lever-workflows-2026-12-15/evidence.png) showed
  that the reviewer reported reading `worker/retry.py` and the parent
  reported editing it. Both turns were linked. **Draft recheck** sat
  beside the warning. In the
  [partial group](assets/lever-workflows-2026-12-15/partial.png), one
  review stopped and one failed. The completed result stayed available.

## Setting up a harness and limiting a project

[Setup](assets/lever-workflows-2026-12-15/setup.png) showed which
switches save immediately. **Save** was inactive with no text changes.
At 800 × 640 the [Models tab](assets/lever-workflows-2026-12-15/models.png)
showed five whole entries and the beginning of the next. Pointing to an
entry or tabbing to its star revealed its ordering arrows. I pressed
Space on the [down arrow](assets/lever-workflows-2026-12-15/order.png)
for Claude Sonnet 4. [The Model moved](assets/lever-workflows-2026-12-15/ordered.png)
to second place with its star and keyboard focus.

In [Project limits](assets/lever-workflows-2026-12-15/limits.png)
the parent folder blocked Claude Code in the release folder. I used the
keyboard to allow Claude Code in the parent. The
[save message](assets/lever-workflows-2026-12-15/saved.png) appeared,
the inherited warning cleared and the release folder's own switch stayed
off. The [unavailable service](assets/lever-workflows-2026-12-15/offline.png)
showed the reconnect attempt and where to start Lever in Monitor.
