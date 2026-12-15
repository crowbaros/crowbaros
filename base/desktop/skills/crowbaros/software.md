# Packages and vendor apps

Search Void's repositories with `crowbar software search <query>` or
`xbps-query -Rs <name>`. Use `crowbar software install <pkg>` or
`crowbar software remove <pkg>` for changes. These actions go through
the root helper. Fulcrum presents any required ask on the desktop.

For software outside Void's repositories, check `crowbar vendor-apps list`.
Inspect a recipe with `crowbar vendor-apps show <name>` and install with
`crowbar vendor-apps install <name>`. Personal recipes belong under
`~/.config/crowbaros/recipes/`. Use `crowbar describe` for recipe actions.
