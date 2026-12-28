# The `crowbar` command

The `crowbar` command (package `crowbar-cli`), which Base installs at
`/usr/local/bin/crowbar`: the face of CrowbarOS's OS actions at a terminal,
at a console, over SSH, and to Lever's tool server.

It holds no action of its own. [`crowbar-actions`](../README.md) defines every
action, describes it for `crowbar describe`, and dispatches it. This crate
reads the command line (`src/cli_flags.rs`), prints help (`src/cli_help.rs`),
builds the dispatch context, and prints the answer (`src/main.rs`). The
command's conventions, its flags, its exit codes, and how it asks for a
password off the desktop are in [the library's README](../README.md).
`crowbar --help` lists the actions, and `crowbar describe <thing> <act>`
describes one.

It is a crate of its own because its dispatch must be able to install a
vendor app. It links [`crowbar-vendor-apps`](../../crowbar-vendor-apps/README.md)
and supplies that engine for the vendor-app and theme package ports.
This keeps the HTTP client and archive readers out of the actions library.

Where [a sandbox hides the person's settings](../README.md#settings-a-sandbox-hides),
a command that needs them exits `4` and names the Crowbar tool to use instead.

[`crowbar git clone`](../README.md#clone-a-git-repository) checks out a
repository at an unused path. For example,
`crowbar git clone https://example.org/team/book.git "$HOME/Book" --json`
returns the new folder. Leave credentials out of the address. Ctrl+C
cancels a running clone. Use **Add project** in the drawer to open a
checkout as a project.

[Sound commands](../README.md#sound) list the outputs and inputs, set a
volume, mute a device or make it the default.

[Bluetooth commands](../README.md#bluetooth) turn the adapter on or off,
scan for devices, and pair, connect, disconnect or remove one.

[Network commands](../README.md#network) show the wired and Wi-Fi
connections and join, leave or forget a network. `crowbar network connect`
asks for a passphrase at the terminal (`src/terminal.rs`) and shows nothing
of it. Never put a passphrase in an argument.

[Display commands](../README.md#displays) list the connected displays and set
a mode, place or scale. A new mode lasts 15 seconds unless you run the
`crowbar displays keep` command it prints.

[Default app commands](../README.md#default-apps) share the choices in
Studio Settings. Run `crowbar default-apps get` and pass a listed ID
to `crowbar default-apps set`, for example
`crowbar default-apps set terminal foot.desktop`.

[Viewer commands](../README.md#viewer) read images, PDFs and media without
a display, save pages or frames to new PNGs, open or compare files and
jump to a cited page or time.

[Spelling commands](../README.md#spelling) read and set the preference
or add and remove a single learned word. For a private word, pass JSON
on standard input with `--input -`.

[Time format commands](../README.md#time-format) read and set whether times
show in 12-hour or 24-hour, for example `crowbar time-format set 24-hour`.

Use [theme releases](../README.md#install-a-theme) in stages. `crowbar theme download` saves an archive pinned by GitHub
commit and SHA-256. `crowbar theme install` checks a download ID, local
folder, manifest or archive offline. Use `--review` to see the proposed
IDs and digest without writing. Install with `--sha256` to require the
reviewed bytes, then use `crowbar theme apply ID` to select a variant.

To [review an update](../README.md#review-theme-updates), run
`crowbar theme update ID PATH --json`. Use `--download ID` for a cached
release, or `--pin`, `--unpin` or `--rollback` for a catalog decision.
Check the comparison and repeat the same command with `--accept CODE`
using its `review` value. With only the family ID, the command reports
the current and previous versions. Apply remains a separate step.

[Import colors](../README.md#import-local-colors) from a YAML
scheme, a Ghostty theme file, an Omarchy folder or its `colors.toml`. An
Omarchy theme also comes from its marketplace page, its name there or its
public GitHub repository. `crowbar theme marketplace WORDS`
[searches](../README.md#search-the-marketplace) for one.

```sh
crowbar theme create "Night Ferry" --import base16 ./night.yaml --json
crowbar theme create "Blue Lagoon" --import base24 ./lagoon.yaml --json
crowbar theme create "Harbor Light" --import ghostty ./harbor.ghostty --json
crowbar theme create "Estuary" --import omarchy ./estuary --json
crowbar theme create "Coffee Day" --import omarchy coffee-day --json
crowbar theme create "Bebop" --import omarchy https://github.com/dalejandrot/omarchy-bebop-theme --json
```

Review `import` for credits, inferred roles, skipped fields and export
limits. Base24 and Ghostty include desktop and terminal mappings.
Append `/tree/REF` to a repository to select a branch, tag or commit. Check the commit in
`import.source`. Omarchy themes include up to 16 private wallpapers and
report the supplied v4 roles. Over 25 MB of them stay behind unless you add
`--all-wallpapers`. The reader leaves scripts and app settings alone.

[Theme commands](../README.md#make-and-edit-themes) edit any theme of the
library in its place, including the ones CrowbarOS ships. `crowbar theme
show ID --json` gives its version, [role values, links and correction
preview](../README.md#inspect-and-edit-the-palette). Pass the version as
`--expected-version` to `theme edit` with one color operation, or repeat
`--color ROLE=#rrggbb` to set several roles at once. `theme create` takes
the same flag. Both report the contrast pairs below target and the new
version.
[`theme reset`, `theme delete` and `theme restore`](../README.md#reset-delete-and-restore)
bring back an original, remove a theme or list a deleted one again.

None of these changes the desktop. Use
[`crowbar theme preview ID`](../README.md#desktop-previews) to try a theme
for up to 30 seconds and cancel in the same terminal with the trial ID
from the receipt. `crowbar theme apply ID` puts it on the desktop.
[`crowbar appearance set`](../README.md#change-settings-together) changes
the style, fonts, icons, cursor and text size for every theme.
[`crowbar fonts` and `crowbar icon-packs`](../README.md#fonts) list what is
installed and add or take away fonts and app icons for the person.
[`crowbar appearance undo`](../README.md#undo) takes back the last change
to the desktop.

[`crowbar wallpaper list`](../README.md#wallpapers) names every wallpaper of
every theme and the person's own. `crowbar wallpaper set ID` shows one
without changing the theme, or a color with `@solid` and `@gradient`.
`crowbar wallpaper adjust` takes `--fit fill|fit|center`, `--dim PERCENT`,
`--tint on|off` and `--keep on|off`. `crowbar wallpaper add PATH` copies a
picture to `Pictures/Wallpapers` and `crowbar wallpaper remove ID` moves it
to the Trash. Add `--lock` to `wallpaper set`, `adjust`, `pin` or `follow` to
change the [lock screen](../README.md#lock-screen) alone.
`crowbar appearance set` takes `--lock-layout`, `--lock-card-timeout`,
`--lock-card-reveal`, `--lock-hide-clock` and `--lock-clock-dim` with either wallpaper.

[`crowbar theme artwork --json`](../README.md#agent-artwork) checks Lever's
image generation capability. Review the Provider or Harness and Model, then use
`crowbar theme artwork --offer "$offer" --prompt "$prompt"` with an optional
`--reference "$picture"` for one 16:9 wallpaper. Ctrl+C stops the request.
In an Agent thread, use `generate_image` and return its result with
`--offer "$offer" --image "$picture"`. The picture becomes a new theme.
Look at it in Theme Studio and remove it with `theme delete` if it is not
wanted.

## Build and test

```sh
cargo fmt --check
cargo clippy --locked --all-targets --all-features -- -D warnings
cargo test --locked --all-features
```

The tests run the built `crowbar` against homes, sockets, and a stand-in for
Fulcrum of their own (`tests/suite/cli.rs`, `tests/suite/windows.rs`, and
`tests/suite/vendor_apps_actions.rs`). The [desktop tests](tests/suite/cli/desktop.rs)
and [library tests](tests/suite/cli/library.rs) exercise the
[appearance](../README.md#the-saved-desktop) and
[theme](../README.md#make-and-edit-themes) commands with terminal arguments
and JSON input.

The [hidden settings tests](tests/suite/cli/hidden_settings.rs) run the command
under `bwrap` with `~/.config` covered. Where the account has no user
namespaces they say that they were skipped, and fail only if
`CROWBAR_ISOLATION_TESTS` is set.

The vendor-app installer's tests are here too, since this is the program
that installs at a terminal: `tests/suite/vendor_apps_install.rs`,
`vendor_apps_deb.rs`, `vendor_apps_appimage.rs`, and `vendor_apps_shipped.rs` serve a stand-in for each
origin on the loopback address and run `crowbar vendor-apps` in a home of
their own. They never reach the network. They build their stand-in releases
with `backhand`, `liblzma`, and `ruzstd`, which are dependencies of the tests
alone.

### The `test-support` feature

The feature is off by default, and Base builds `crowbar` without it. It turns
on [`crowbar-vendor-apps`](../../crowbar-vendor-apps/README.md)'s feature of
the same name, which ends the command at once, as a kill would, at the point
the environment variable `CROWBAR_INSTALL_TEST_STOP_AT` names. Five tests use
it to prove that the next run puts right an install that died there. They are
compiled only with the feature, which `--all-features` turns on.

A build with the feature and a build without it write the same
`target/debug/crowbar`, so never run the two at once.
