# Packages and vendor apps

Search Void's repositories with `crowbar software search <query>` or
`xbps-query -Rs <name>`. Use `crowbar software install <pkg>` or
`crowbar software remove <pkg>` for changes. These actions go through
the root helper. Fulcrum presents any required ask on the desktop.

For software outside Void's repositories, check `crowbar vendor-apps list`.
Each app has a `title`, the name to use with the person, and a `name`, which
the commands take.
Inspect a recipe with `crowbar vendor-apps show <name>` and install with
`crowbar vendor-apps install <name>`. Personal recipes belong under
`~/.config/crowbaros/recipes/`. Use `crowbar describe vendor-apps` for
recipe actions and `crowbar describe vendor-apps save` for every recipe key.
When `source` is `refused`, the app's recipe file is there and has a fault:
`recipe_error` from `show` says which. Correct that file at `recipe_path`.

When you write a recipe:

- Fill in `app`, which is what the person sees: at least `name`, `group` and
  `maker`. `maker` is who publishes the download, even when that is not who
  makes the app. Put what does not work in `app.notes`.
- `description` says what the app is in one line, without its name.
- Every download needs a checksum its vendor publishes. Where there is none,
  say so and write no recipe.
- A redirect to another host is refused unless `origin.redirects` names that
  host. Name one only after seeing the vendor's own site redirect to it.
- `desktop.entry` and `desktop.icons` say where a tarball, or a Debian package
  that keeps them outside the usual folders, has its launcher entry and icons.
- Name Void packages the app needs in `root.packages`. Only those missing
  raise an ask, on install and on update. A recipe you save runs no other
  command as root. If the app needs one, say so and write no recipe.
- List what the app keeps in the home in `remove.keeps`, and say what is in it
  in `remove.holds`. The person is told how to delete those paths, so never
  name a folder where their own work can be, such as one with git worktrees.
  Name that folder in `remove.work`, and the app's own paths beside it in
  `remove.keeps`.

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
