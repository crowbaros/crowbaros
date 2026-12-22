# Stopping an interrupted assignment

**Checked** 2026-12-22 for [#1061](https://github.com/crowbaros/crowbaros/issues/1061)
on `1c06c33f4055f82c78589e55227dc1d9f01ad5eb` over
`fdb69fa4863e93ab43883e1a84c9d710550cc1e5` on main. I used a
scripted reviewer and disposable stores. No live Model or account
took part.

## What Stop leaves for the person

I interrupted a reviewer after the prompt might have reached it.
I stopped the assignment or the whole group before choosing whether
to send the prompt again. I tried no reply, a short reply, several
lines and text with multibyte characters at the preview limit.

On `289e6652c` all six cases lost the warning after Stop. Reopening
the group brought back the saved work without the warning.

On `1c06c33f4` all six kept **The prompt may have been sent** once,
both immediately and after restart. The partial answer stayed readable
when there was one. The completed answer stayed intact. Neither Stop
offered a repeat and an old decision could no longer start one.
Stopping one assignment held the report for a decision. Stopping the
group suppressed the report.

## The drawer and the terminal

I built a fresh desktop on `5ce09f34c` and another on `1c06c33f4`
over the same main revision. I opened all eight captures from each in
order. I resumed the middle of three unsent assignments, then the
remaining two. The middle answer stayed visible. The parent got
one ordered report on turn 3.

For a second group I opened **Send again…** in the drawer, stopped
the group from the terminal and restarted Lever. On both builds the
confirmation closed, focus returned to the composer, **Last progress**
showed “waiting” and the group said **No report will be sent**.
The earlier group's three saved answers stayed visible.

On `5ce09f34c` I could no longer tell whether the second group's
prompt might have gone out. On `1c06c33f4` the warning above the
partial answer fit on two lines. I saw it once in the drawer and
once in the terminal, both after Stop and after restart. Neither
client offered to repeat the work. The stronger check passed all
19 steps.

## Repeating an earlier prompt

I repeated the [16 Stop and deletion checks](lever-assignment-recovery-stopped-repeat-2026-12-22.md)
and the [eight failure checks](lever-assignment-recovery-repeat-2026-12-22.md).
All 24 kept the warning about the earlier prompt when the repeat
did not go out. Deleting a child removed its text and link.

I also checked which attempt supplied the answer in six cases.
I read a saved 21,617-byte answer after an interruption and after
a reviewer exited. Both copies matched the original across six
pages. Neither read sent another prompt.
