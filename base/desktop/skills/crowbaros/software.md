# Packages and vendor apps

Search Void's repositories with `crowbar software search <query>` or
`xbps-query -Rs <name>`. Use `crowbar software install <pkg>` or
`crowbar software remove <pkg>` for changes. These actions go through
the root helper. Fulcrum presents any required ask on the desktop.

For software outside Void's repositories, check `crowbar vendor-apps list`.
Inspect a recipe with `crowbar vendor-apps show <name>` and install with
`crowbar vendor-apps install <name>`. Personal recipes belong under
`~/.config/crowbaros/recipes/`. Use `crowbar describe` for recipe actions.

## Browsers and sign-ins

`chromium` and `google-chrome` started in a thread use that thread's own
profiles, never the person's. A site that needs a sign-in can be signed in
to by the person in the thread's window, and it lasts as long as the thread.
For sign-ins that every new thread's Google Chrome starts with, the person
chooses Sign in for the Agent on Google Chrome in the launcher. That action
and Clear the Agent's sign-ins are the person's to use. A thread that has
already opened Chrome does not get sign-ins saved later.
