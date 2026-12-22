# Keeping a request choice through a search

**Checked** 2026-12-22 for [#1325](https://github.com/crowbaros/crowbaros/issues/1325)
on `876537bbc8659a9cb3b1a16bce756d7556fa9f46` over
`fdb69fa4863e93ab43883e1a84c9d710550cc1e5` on main. I used
disposable desktops and scripted requests. No live Model took part.

## The choice under the focus ring

For each check I pressed Ctrl+K, typed “blue heron” and pressed Enter
to open another thread. I saw the words highlighted in the reply.
Alt+Left took me back to the same selected result. Escape closed
search. I checked the focus ring before pressing Enter again.

| Before Ctrl+K | After Escape and Enter |
| --- | --- |
| A command was waiting above “Keep the last paragraph”. I pressed Shift+Tab to focus **Decline**. | **Decline** had focus. The command was declined once. The follow-up stayed in the composer. |
| I used Shift+Tab twice to focus **Allow once** on the same kind of command. | **Allow once** had focus. Only that decision reached the scripted harness. My draft was still there. |
| I typed “Tomorrow” into a question and pressed Shift+Tab to focus **Decline to answer**. | **Decline to answer** had focus. The request received a single empty answer. “Tomorrow” did not reach the harness. |

On `f4084a42d` the first and third checks put the cursor in the
composer. Enter sent the follow-up in the first case and “Tomorrow”
in the third. On the checked revision, all three visits kept the same
request and text. Search started no harness. After Enter, I checked
the response and the saved conversation. No follow-up or steer went
through. The separate request for an automatic conversation title
after the response contained neither draft.

I repeated the [Answer check](lever-project-search-focus-2026-12-22.md).
After the visit, **Answer** still had focus. Enter opened an empty
field. Only typing “Recovery” and submitting sent the answer. The
original follow-up came back with its caret at the end.

All 31 checks passed across four fresh builds. I reviewed the 30
numbered captures in order.

## When the request changes

In the drawer tests I changed the details of a pending permission
while keeping its request ID. Focus returned to the request heading.
Enter folded the panel and sent nothing. With the permission withdrawn,
the original draft was available again.

I also checked the sharing buttons, a private field, its reveal button,
the private request’s **Decline** button, a collapsed question, an option,
**Previous**, **Next**, **Submit** and **Custom answer**. A notice about
rejected input stayed visible with the answer. A private field returned
empty. These checks exercised focus with synthetic requests. I did
not grant access to a real clipboard or window.
