# Antigravity image generation through Lever, 2026-12-19

## What ran

The signed-in Antigravity CLI identified itself as `1.6.1`. These were live
requests using synthetic material. The Lever build came from `779ca9c53`
on the image generation branch with the Linux Landlock rules in the working
tree. This run predates the final checks for an explicit Model acknowledgement
and a change of destination during preparation. Those checks have separate
scripted coverage.

A disposable home and a filtered Secret Service connection kept personal
files out of the test. The only reference was the output of the first
request. `crowbar-agent` called the production Lever person socket. Automatic
reported one ready Harness, Antigravity, with the `image-generator`
capability and Model `gemini-4-neon`.

## Which tool the CLI ran

In an isolated ACP agent, `invoke_subagent` could not find or invoke the
built-in `image-generator` subagent. The CLI did support a main agent with
`generate_image` as its only tool, default components and inherited
customizations excluded, subagents disabled and command execution off.
The ACP stream reported `Run generate_image` in progress and then completed.
The output was a JPEG under the session's private
`.gemini/antigravity-cli/brain` directory. The CLI did not advertise
`session/delete`. Lever ended the process and removed the temporary home.
A separate ACP check using `session/set_config_option` returned the selected
Model as `gemini-4-neon`.

## Observed results

1. The first request specified an output file and used the Automatic route.

   > An original square illustration of a turquoise paper kite with a short white tail against a deep blue sky. One kite, no text or people.

2. The second named the Antigravity instance, passed the first JPEG as a
   reference and let Lever choose the destination.

   > Edit the supplied kite picture. Change only the kite paper from turquoise to bright orange. Keep the composition and blue sky. No people or text.

| Request | Output | Bytes | SHA-256 |
| --- | --- | ---: | --- |
| Original | 1024 × 1024 JPEG | 716429 | `2a8d5353142680e7650834529be04a36857bb732114f245075de82e1b3d20297` |
| Edit | 1024 × 1024 JPEG | 739627 | `e49fc9268a57fb39480b599c151c3a0ce51caf559ffa8b110289961c18ee3e63` |

Visual inspection showed a turquoise paper kite in a blue sky and then an
orange kite with the composition and sky preserved. Each file had mode
`0600`. Neither request left a Lever thread or a staging folder.

This check covers one version, Model and account. It establishes local
cleanup only. It cannot establish how long a remote service retains data.
It did not use a direct cloud Provider. The scripted tests cover rejected
tools, permissions, Stop, timeout and invalid output.
