# A yes needs no scrolling

**Status:** accepted on December 10, 2026, by Jim Martin. It amends [ADR 0054](0054-the-root-helper-acts-on-fulcrums-word-and-fulcrum-draws-every-ask.md), which made a long act's end come into view before the half-second wait began, and [ADR 0074](0074-the-root-helper-sends-an-act-in-its-own-words-and-every-ask-says-what-it-is.md), which kept that rule and gave the card a hint line for it. It came up during the ask card's design, [#720](https://github.com/crowbaros/crowbaros/issues/720).

These are the facts as read on `main` at `815035fb`, in `compositor/src/ask/`.

- **A long act's Yes is not ready until the act's end is in view.** The half-second wait starts only once the act is scrolled to its end, and scrolling away from the end starts it again.
- **Until then the confirm chord and a click on Yes do nothing**, and the foot shows the hint "Scroll to the end to answer.".
- **At the narrowest region a thread's ask shows in, 240 by 300, an act of two rows can scroll**, so the person scrolls before answering even a short act.

## The decision

- **A yes counts once the ask has been shown, unchanged and uncovered, for half a second**, wherever its act is scrolled to. The wait starts when the card's display has shown the frame that holds it, as it does now.
- **Scrolling neither starts the wait nor starts it again.** A long act still scrolls, with its fades and its scroll thumb.
- **The card has no hint line.**

What stays from ADR 0054 and ADR 0074: the half-second wait and what resets it (the lock, another virtual terminal, a changed act, the card's display going), the confirm chord, Escape, a yes only from the person's own keyboard or pointer, one ask at a time, and the card's words.

## Considered Options

- **Keep the end of the act in view before the wait, as ADR 0054 decided.** Rejected: it puts a step between the person and every yes to a long act, and at the narrowest region it does so for short acts too. No and Escape never waited on it.
- **Keep the rule only for a batch, where the acts the person has not seen are acts that run.** Rejected: one rule for every ask is the one the person can learn, and a batch's title already says how many acts it holds.

## Consequences

- **Fulcrum's** wait no longer depends on the scroll position, and its card loses the hint line. The ask tests check that a long act is answered from its top and that scrolling keeps the wait.
- **The person can say yes to a long act without seeing its end.** The title names the act, a batch's title gives its count, and the scroll thumb and the fade at the foot show that more lies below.
- **The [glossary](../../GLOSSARY.md)'s yes** loses the clause about a scrolling ask's end.
