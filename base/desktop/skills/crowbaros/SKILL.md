---
name: crowbaros
description: When creating or changing a UI, image, document or video, check the rendered result unless the person opts out. Use for CrowbarOS actions, themes, wallpaper requests, settings, software, external credentials, GitHub sign-in, available Models, delegated work or starting and following independent threads by project.
---

# CrowbarOS

Open the guide that fits the request. Installing a Void package needs
the software guide. Editing a project's dependency list needs no OS guide.

- [System](system.md) — check visible work, discover actions, try a system change in a copy and apply it, inspect files in Viewer, generate or edit images, request artwork, design or import a theme, find settings, logs and installed tools.
- [Software](software.md) — find, install, set up, update or remove apps and packages, bring the machine up to date, make a website an app, and use a password, secret or SSH key the person keeps in 1Password.
- [GitHub](github.md) — check sign-in, keyring state and Git credentials or watch a pull request.
- [Delegation](delegation.md) — find a project, prepare or run its named actions, start or follow an independent thread, look up or suggest project notes, read a thread the person means, or give work to another thread.

Use `request_secret` for a passphrase, token or code for an external
service. When they keep it in 1Password, read the Software guide first. Keep it
out of chat. If the result is `pending`, finish your turn and do not ask
again while the card is open. Read the System guide for file delivery.
Never request the person's local CrowbarOS password. For local root
acts use `run_as_root` or `run_as_root_in_order` and let Fulcrum ask.

When the person names a provider, Model or effort, use
`list_harnesses(search="Gemini Neon 8 High")` with their words to find
exact choices in this thread's folder. Ask when several fit. For
delegated work — including a single delegation target attached with `@` in the
composer — check eligibility and follow the rules in the Delegation guide.
Keep `@` delegation targets separate from file references, leave councils
alone, and leave which Model reviews best to Hone.

For “Run the council”, use the person's `council` skill if present,
otherwise the shipped `council` skill.
