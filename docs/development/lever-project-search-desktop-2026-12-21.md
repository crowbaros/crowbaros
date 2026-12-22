# Finding a saved passage in the Agent drawer

I checked [#1325](https://github.com/crowbaros/crowbaros/issues/1325) on
`c38e9439ff2b77f6da16abe14e779b96e48997de` over
`38de2f5c4d6b212fe687b05c84327408bcc5b126` on main. The
[desktop scenario](../../lab/void/scenarios/project_search.py) used a
fresh image, two synthetic projects and a scripted harness. The shell,
Fulcrum, Lever, terminal client and launcher matched the build.

I opened the five numbered search captures in order.

| Frame | Input and result |
| --- | --- |
| 01 | With “Keep the last paragraph” in the draft, I pressed Ctrl+K and typed `heron`. Both results showed the reply number, thread, project and folder. The second excerpt read “Another blue heron.” in full. |
| 02 | Tab narrowed the results to Workshop-01. The scope label changed, the one match was selected and the draft remained visible. |
| 03 | Enter opened the older reply “The blue heron rests by the water.” at the top of the reading area. The next messages followed it. |
| 04 | Alt+Left restored the same query, scope and selected result. The caret was back after `heron`. |
| 05 | I used Tab to return to both projects, pressed Escape and typed “ here”. The draft read “Keep the last paragraph here” with the caret at the end. |

The desktop log and results recorded three passes and no failures. The
initial Model setup started the harness once. Search, opening the older
reply and returning left that count and the scripted Model requests
unchanged. I used local history only. No remote machine or live Model
was involved.

The [search checks and timings](lever-project-search-2026-12-21.md)
cover long threads, changing access, layout and scale.
