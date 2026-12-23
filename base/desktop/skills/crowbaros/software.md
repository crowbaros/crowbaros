# Packages and vendor apps

Search Void's repositories with `crowbar software search <query>` or
`xbps-query -Rs <name>`. Use `crowbar software install <pkg>` or
`crowbar software remove <pkg>` for changes. These actions go through
the root helper. Fulcrum presents any required ask on the desktop.

For software outside Void's repositories, check `crowbar vendor-apps list`.
Inspect a recipe with `crowbar vendor-apps show <name>` and install with
`crowbar vendor-apps install <name>`. Personal recipes belong under
`~/.config/crowbaros/recipes/`. Use `crowbar describe vendor-apps` for
recipe actions.

## Browsers and sign-ins

`chromium` and `google-chrome` started in a thread use that thread's own
profiles, never the person's. A Google Chrome installed before CrowbarOS did
this uses the person's until it is next updated or installed again: check
that `readlink ~/.local/bin/google-chrome` ends in `crowbar-start`. To use
another profile, pass `--user-data-dir=FOLDER` as one argument. A site that needs a sign-in can be signed in
to by the person in the thread's window, and it lasts as long as the thread.
For sign-ins that threads share, the person chooses Sign in for the Agent on
Google Chrome in the launcher, then closes every window it opened. A thread
gets the saved sign-ins when it first opens Google Chrome, and none saved
later. That action and Clear the Agent's sign-ins are the person's to use.
Those windows and a thread's have the app ID `google-chrome-agent`. The
person's own have `google-chrome`.
