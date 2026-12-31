# Lever Settings

Lever Settings (`crowbaros-lever-settings`, `app_id = "com.crowbaros.LeverSettings"`)
is the Rust/GPUI window where the person sets up Lever's harness instances, new
threads, project copy retention, image generation and the Agent's surface.

## Build and run on Void

Use the dependencies and compositor command in the
[Void development guide](../../docs/development/local-vms.md). Lever Settings
builds with the shell's copy of GPUI, `gpui-pre` 0.3.15 with our patches
([patches](../../third_party/gpui/patches/README.md)), and needs Rust 1.100. From this
directory:

```sh
python3 ../../third_party/gpui/packaging/prepare-gpui.py
cargo build --release --locked
cargo test --release --locked --all-features
../../target/release/crowbaros-lever-settings --version
```

A second invocation focuses the same window for this account. Requests
for a specific page respect pending edits. For a harness draft, Settings
shows a reminder and focuses **Save**. Gallery runs and sessions
with a custom `--socket` have their own windows.

These commands open a specific page.

```sh
crowbaros-lever-settings --page harnesses
crowbaros-lever-settings --page projects
crowbaros-lever-settings --page general
crowbaros-lever-settings --page providers
crowbaros-lever-settings --page capabilities
crowbaros-lever-settings crowbar-lever-settings://projects/p-book
crowbaros-lever-settings crowbar-lever-settings://harnesses
```

For design work without a live Lever service, build with `--features gallery`:

```sh
cargo run --locked --features gallery -- --gallery harnesses
```

The gallery uses sample data. The harness scenes are `harnesses`, `unsaved`,
`many-models`, `harness-default`, `sensitive-set`, `sensitive-locked`, `add-step-1`,
`add-step-2` and `add-step-3`. The other pages use `threads`, `threads-titles`, `threads-switches`,
`project-limits`, `general` and `copy-recovery`. The Projects scenes `project-instructions`
and `project-instructions-empty` save into a stand-in for the Agent's home. Check availability with `connecting`,
`stopped` and `settings-error`. The Claude Code scenes simulate the install
with `install-confirm`, `installing`, `install-failed` and `installed`.
Provider scenes are `providers-empty`, `providers-configured`,
`providers-locked`, `providers-http` and `providers-unsaved`. Capability scenes are
`capabilities-automatic`, `capabilities-ambiguous`, `capabilities-harness`,
`capabilities-provider` and `capabilities-off`. The Projects scenes
`project-capabilities`, `project-capabilities-off` and
`project-capabilities-missing` show intersecting limits, an enclosing
folder that blocks every target and an unavailable pin.

## Pages and live sync

Lever Settings runs as the person's account, opens centred on the display the
pointer is on (Fulcrum places `com.crowbaros.LeverSettings` centred), and talks
directly to Lever over the person socket (`$XDG_RUNTIME_DIR/crowbar-lever/person`).

- **Harnesses** lists each instance, its state and an on/off switch. Select
  one to see its version and sign-in status. **Install needed** means the
  instance is on but Lever could not find its program. **Checking sign-in…**
  means Lever is waiting for the first answer from the harness. **Sign-in unknown**
  means the check ended without an answer. Choose **Check harnesses** to try
  again. **Signed in** and
  **Not signed in** give the harness's own sign-in. **Installed** means Lever
  found the program and the harness could not say whether it is signed in.
  **No Models listed** means Lever returned an
  empty list, and **Models didn’t load** means asking for the list failed.
  Either comes before the sign-in status in the detail and the accessible
  name. Choose **Refresh** under Models to ask again. Settings loads an
  instance's list when you select it, and says nothing about a list it has
  not asked for. Choose **Check harnesses** after signing in or out to
  update the status. **Sign in** opens the
  instance's login through Base's launcher service
  (`com.crowbaros.AgentSignIn.desktop` runs
  `crowbar-agent login`). Resetting a built-in instance or removing an
  added instance asks for confirmation.
- **Setup** holds the display name, accent, program path, config folder and
  launch arguments. **Browse…** beside **Program path** and **Config folder**
  opens the desktop's chooser, here and in **Add harness**. A chosen path fills the
  field and waits for **Save** like a typed one. Canceling changes nothing.
  If the chooser fails or the path cannot be used, a note below the field
  says why and you can still type. A choice that arrives after you select
  another harness or leave the form is dropped. One form opens one chooser
  at a time. Pressing **Browse…** again says that it is still open.
  **Allow delegation** lets other threads give tasks to this instance when
  it is available. The switch keeps your choice while the harness is off,
  missing, locked or needs an update. Its hint names the next step. Switch delegation off to keep the instance for
  ordinary threads. A saved restriction follows the instance ID across
  removal. OpenCode also has a **Free hosted Models** switch.
  For Codex, **Codex access** shows what sets access for this instance.
  Choose **Auto**, **Ask first** or **Full access**, then **Save access**.
  If Auto needs to change network access or allow writes in temporary
  folders, Settings tells you which permissions will change before you save.
  Codex writes its own `config.toml`. This also affects Codex in a terminal
  using the same home. Existing threads keep their access. A mode you choose
  under **Threads** takes priority in Lever alone. If the file changes,
  check the new value and choose again. Project, profile and managed
  settings can only be changed at their source.
- **Models** lists names and IDs. Choose which Models appear in the picker,
  star favourites, change their order, or add a Model by ID. Point to a row
  or focus it with Tab to reach its ordering arrows. Press Space to move the
  focused Model one place. The arrow stays in view and switches direction
  at the end of the list. A Model added by ID also has a remove action on
  that row. **Disable all**, above the list, hides every Model the harness
  lists from the picker. Once all are hidden it reads **Enable all** and
  shows them again. Models added by ID keep their own switch. **Refresh**
  checks the selected instance. When a harness chooses its own Model,
  **Harness default** lets you clear a saved Model for new threads or titles.
  The harness can still take work. Expand the row below the count to
  adjust suggestions and, where available, background compaction. The row
  stays open for that harness until you collapse it or close the window.
- **Suggest next message** on the **Models** tab starts on for each
  harness. When supported, the harness predicts a follow-up for the empty
  message box. This can use extra tokens even if you ignore the prediction.
  The switch saves immediately and lets a running turn finish.
- **Background compaction** on the **Models** tab saves immediately for
  the chosen instance. Codex and OpenCode 2.3.1 or later can prepare a
  summary while working. **Default** follows the harness settings. Claude
  Code and Antigravity can run `/compact` in an idle thread near its limit.
  This is off by default and can delay a follow-up. Both approaches can use
  extra tokens. See [Lever’s settings](../../lever/README.md#harness-instances-and-settings-file).
- **Environment** lists plain values and the state of each sensitive
  variable. Turn on **Store in keyring** before entering a secret. The masked
  field exposes a password input to AccessKit. Lever stores the value in
  the keyring and shows only **Set in keyring**, **Not set** or **Locked**.
  Removing the variable or removing or resetting the instance deletes its
  keyring entry. Plain values go into `lever.json`.
- **Add harness** guides you through choosing a harness, giving the instance
  a name, ID and accent, then checking the runtime settings. In the last
  step, choose **Add variable** for each variable, then **Add harness** to save the
  instance. Visiting another page keeps the unfinished variable name, storage
  choice and any plain value. Re-enter a masked value on return. Cancel leaves
  the instance list unchanged.
- **Antigravity** starts off. Settings and the drawer show the same
  multicolour mark. With two Antigravity instances, each has a swatch in its
  accent colour at the corner. Choose different accents to tell them apart.
  If Lever finds `agy` on its `PATH`, switch the instance on. Otherwise
  choose **Install** to get Google's CLI or enter the path to an existing
  copy. If the CLI is already in `~/.local/bin` and the instance's `PATH`
  leaves that folder out, set
  **Program path** to `~/.local/bin/agy`. A successful install selects
  `~/.local/bin/agy` for that instance and switches it on. Choose **Sign in**
  to open the CLI's login in a terminal. The status is the CLI's own answer,
  without the account's name, since instances can share one sign-in.
  Antigravity can still be given work while it shows **Not signed in** or
  **Installed**, and the CLI's own answer appears in the thread.
  **Installed** means the CLI could not say, for example while the keyring
  is locked, for a signed-out instance with its own **Config folder**, or
  when launch arguments can pick another sign-in.
  Choose **Refresh** under Models to check access. If the CLI asks for
  authentication, sign in to this instance and refresh again.
  You can [retry a failed message in the same thread](../../docs/development/antigravity-sign-in-2026-12-12.md).
  The **Config folder** hint warns that separate folders can share a sign-in. Check the
  account in Antigravity before sending work to another instance. See the
  [install checks](../../docs/development/antigravity-install-2026-12-12.md)
  and [signed-in checks](../../docs/development/antigravity-authenticated-2026-12-12.md).
- **Codex** starts off. Choose its installed program or install it, then
  use **Sign in** to open Codex's login. Choose separate config folders
  for personal and work accounts. Each is that instance's `CODEX_HOME`.
  A new thread follows the instance and project settings, including Full
  access if configured, unless you pick a Codex mode.
- **Install** is available when Lever cannot find a harness at its recipe's
  path (`~/.local/bin/claude`, `~/.local/bin/codex` or `~/.local/bin/agy`)
  or under Antigravity's default program name, `agy`. Custom paths stay
  untouched. Lever Settings asks the `vendor-apps show` action for the
  download source and shows it before you confirm. If the recipe changes,
  you need to review it again. Settings runs the `vendor-apps install`
  action as the person on a separate thread and shows the latest line of
  output. A failure says what went wrong and switches nothing on.
  **Retry install** checks the source and asks again before downloading.
  A successful install switches the instance on if its settings still
  match the ones you confirmed. Edits and a switch off during the download
  take precedence. Lever checks the harnesses again, so an installed,
  enabled harness offers Sign in. Closing the window during an install
  asks first, since it stops the install. Lever Settings has no install code
  of its own. An install made at a terminal shows at Lever's next look and
  switches nothing on.
- **Threads** sets the starting harness, Model, effort, switches and mode.
  **Auto (default)** leaves the starting mode unset. Claude Code, Codex
  and Antigravity start in Auto, OpenCode in Full access and other ACP
  programs in Ask first. Codex uses explicit access from `config.toml`
  when available. Choose **Auto**, **Ask first** or **Full access** to
  override that file. OpenCode has no Auto and uses Full access for Auto.
  Changing the starting mode leaves existing threads alone.
  With a pinned Model, each switch it has shows what it costs and starts off.
  Picking a different harness clears the pinned Model, effort and switches, and
  picking a different Model clears the effort and switches. With a pinned harness,
  **Last picked** uses the most recent Model choice only if it belongs to
  that harness. Under **Delegation**, choose **Whenever useful**
  (the default), **Ask before delegating**, or **Only when I ask**.
  The harness's own permission checks still apply. These choices appear
  in the [list of targets](../../lever/README.md#delegate-targets). Giving a
  [task](../../lever/README.md#delegate) directly from the terminal counts
  as asking. **Levels of delegates** (1 to 5, 3 by default) says how far a
  delegate can pass on part of its work. At 1 a delegate can’t give work to
  others. **Delegates at once** (1 to 16, 8 by default) is the most that can work
  under one thread, counting every level and each task that has yet to start.
  **Delegates per project** (1 to 16, 8 by default) is how many can work
  across all threads in one project. Extra
  [tasks wait for a place](../../lever/README.md#waiting-for-a-project-place).
  Lowering a delegation limit stops nothing already working.
  **Resource limits per project** sets CPU and memory defaults shared
  across a project's threads, helpers and MCP servers. CPU uses 100% for
  one core. Linux can slow work at the CPU limit and end it at the memory
  limit. Open **Activity** with Ctrl+Shift+A in the drawer to check the
  processes, usage and which limits the machine can enforce.
  Under **Titles**, choose which harness and
  Model write a thread's title. Use the thread's own harness or one
  instance for every thread.
  Under **Manage roles**, edit an example or enter a name for a new role.
  A name saves a global role. For one project, enter a path such as
  `project/p-a/roles/reviewer.md`. A project role wins over one for the
  delegate’s harness, then the machine and then the global role.
  **Save** or Ctrl+S records a version in the [Agent’s home](../../lever/README.md#personal-instructions-and-skills).
  **Back to roles** keeps drafts. Clear edits with **Discard** and use
  **Remove** to delete a saved role or team. Saving an empty field leaves
  the saved version intact. **History** can restore a saved version,
  even after removal if you reopen the same path. Editing a role starts no work.

  Under **Manage teams**, open **second-look** or enter a name such as
  `review`. A name saves a file under `global/teams`. Use
  `project/p-a/teams/review.json` to make a choice for just one project.
  A team lists one to three different roles in order. Include an exact
  `target` only for a member whose harness, Model and effort you want to
  keep. **Save** records the revision. Closing or switching between
  roles and teams protects a draft as it does for instructions. See the
  [team format and example](../../lever/README.md#named-teams).
- **Projects** shows the folder and where each starting choice comes from.
  Open the project menu in the drawer and choose **Project settings** to
  go straight to that folder. The project selector has the keyboard.
  The list updates when you choose **Remove project…** in the drawer
  or when all of a project's folders disappear. Reopening the original
  folder restores the project's starting choices. To check a moved or
  missing folder, press `Ctrl+P` in the drawer and choose **Recover projects**.
  Tab to **Check choices** to refresh the list for this folder, or open a
  Model, Effort or Mode menu to look up its choices. Checking can start a
  harness probe. It sends no message to a Model.
  Choose a harness, Model, Effort or Mode to save it just for this
  project. The Model's switches, such as **Fast**, follow Effort once Lever
  has checked the choices. Set each one **On** or **Off**, or leave it to
  Lever Settings. Choosing a Model, Effort, switch or Mode also saves the
  harness that offers it. A different Model or harness clears the switches. **Use Lever Settings** in the same menu resets that
  choice. Reset the other project choices before switching harnesses.
  An explicit choice in a draft takes priority. Existing threads keep
  their own choices. If a saved choice is unavailable, choose another
  value or reset it. A project cannot switch on a harness, widen access,
  allow delegation or grant a Share or root allowance.
  Under **Resource limits**, set **CPU** or **Memory** just for this
  project. **No limit** exempts this project from that default.
  **Use Lever Settings** restores the default for that resource.
  Under **Delegation**, set **Delegates at once** for this project alone.
  This choice belongs to the project, including its other folders. Choose
  **Use Lever Settings** in that menu to follow the default again.
- **Instructions** under **Projects** holds what you want every thread in
  the project to follow. It starts empty, and threads work without it. Write
  plain text or Markdown and choose **Save** or press `Ctrl+S`. **Remove**
  deletes the text. **History** lists the saved versions and can restore
  one. A thread gets the text when its harness starts and keeps it until
  that harness starts again. It grants no access.
  Unsaved text stays with its project while you visit another page. Closing
  the window asks first. If the saved version changed elsewhere, your text
  stays in the field with a warning, and the next **Save** replaces that
  version. **Remove** and **Restore** then show the newer version and change
  nothing.
  **Also applies here** lists the other instructions and personal skills
  for this project, every project, this machine or one harness. It says
  where a more specific file replaces one. **Open** edits that file in the
  same field. For a skill, keep the name and description above the body.
  A supported harness gets the name and description at its next start and
  can ask for the saved text. If you start a replacement after **Remove**,
  its **Unsaved draft** stays on this list until you save or discard it.
  If a saved skill becomes unreadable while you have unsaved edits,
  **Open draft** lets you copy the text or discard just that draft.
  For a skill Lever can’t read, use `crowbar-agent home history PATH`
  with the path shown. To restore a valid revision, use
  `crowbar-agent home recover PATH VALID --expect CURRENT` with the full
  revision IDs from that history. If there is no valid version, prepare a
  corrected file and run `crowbar-agent home edit PATH --expect CURRENT < SKILL.md`.
  See the [Agent's home](../../lever/README.md#personal-instructions-and-skills)
  for the file format and recovery limits.
  The list also shows guidance files such as `AGENTS.md` in the project's
  folder, with the harnesses known to read each one, and the files above it
  that a harness reads itself. Those open in Editor and Lever leaves them
  alone.
- **From a paired machine** under **General** or **Projects** opens a
  [review of definitions](../../lever/fleet-home.md). Use **General** for
  global, machine and harness files or choose the linked local project.
  Enter the address from `fleet share-home`, check the machine ID and
  choose **Inspect**. Compare one path at a time. **Skip** or Escape
  leaves that version alone. A save or removal keeps the earlier version
  in local history. Review each role and team separately. If a saved
  definition changes while you have a draft open in **Threads**, your
  text stays in the editor. **Discard** loads the saved version.
  Applying project preferences is a separate step.
- **Actions** under **Projects** names the commands this project can run,
  such as **Build PDF** or **Run tests**. Choose **Add action** and give it
  a name and one line of shell. If the project has several folders, choose
  the one it runs in. **Edit**, **Remove** and the arrows change the list.
  **Undo** brings back the action you just removed. Saving runs nothing.
  Run an action from the project menu in the drawer, from the launcher or
  by asking the Agent. The Agent can also prepare actions, which appear
  here like your own.
  If the project's actions or folders change while you edit, your text stays
  in the form. The form shows the version saved now and waits for
  **Save again**. A move,
  switch or removal that meets a change saves nothing and shows the new list.
  If Lever disconnects during a save, the page checks the list when it
  reconnects and closes the form if the action was saved.
  **Run after creating a copy** proposes the action when the Agent starts
  a thread in a new copy. It trusts nothing. You approve the exact command
  before it runs. That approval covers one launch and saves no trust. A
  fork's separate copy never runs setup. **Trusted copies** lists only the
  [saved grants](../../lever/README.md#list-projects-and-update-project)
  and lets you revoke them. Editing an action revokes its trust.
  If the project is archived or removed while you edit, the form keeps
  your text until you choose **Cancel**.
  A project holds up to 16 actions and 12 KB of definitions. A command
  can take 4 KB. Put longer work in a script file. Keep passwords and
  keys out of commands. See [how Lever runs an action](../../lever/README.md#run-project-script-and-cancel-project-script).
- **Image generation** under **Projects** applies to a folder and its
  subfolders. Choose **Manage**. The **Folder** menu includes the project's
  folders, saved limits and **Another folder…** for browsing to a folder or
  entering a full path.
  **Inherited** names the enclosing limits Lever found, including through
  symbolic links. **Effective** shows what all the limits allow together
  and the ready target's Model. Lever applies these limits to Agent threads
  and their explicit requests. A thread opened before its folder was
  checked may need a new turn. Under **This folder**, pick a Provider and
  Model, a Harness or **Off**. **Choose allowed targets** starts with every
  switch off. Each switch saves immediately. A switched-on target marked
  **Blocked by an enclosing folder** stays unavailable. **Inherit** clears just this
  folder's choice. Use it to remove a limit on a missing folder.
  No choice can override an enclosing limit or turn on a Capability that
  is off globally. Tab and Shift+Tab move through the controls, Enter opens
  a menu or selects an option, Space toggles a switch and Escape closes the
  menu or returns to Projects.
- **Project limits** under **Threads → Delegation** lets you restrict a
  folder and its subfolders. Choose **Manage**, browse to the folder or enter its full path and
  choose **Add limit**. Delegation there starts off for every harness.
  Each switch changes the rule on that folder. You can save a local
  choice while an enclosing limit blocks it. Settings names the nearest
  blocking folder it can see in the paths. Lever resolves the paths and
  checks every matching limit and the harness's **Allow delegation**
  switch. Choose **Remove** and confirm to lift a limit. If a folder is
  unavailable, restore it or remove its limit before delegating. A removed
  instance must be chosen again if you add it back.
- **General** chooses the docked drawer or a separate window, adjusts the
  width of the docked drawer and shows Lever's version and settings file.
  Lever Settings reads `~/.config/crowbaros/drawer.json` and asks Base's
  launcher service, the file's one writer, to save the place through
  `save_drawer_place` on the person's launcher socket. The shell uses the
  same operation on its own socket. If the launcher cannot be reached or
  refuses, the window says so and keeps showing the saved place.

  **Project copies** shows the space used by personal and delegated copies
  across all projects, including builds. **Refresh** measures again. The
  [storage guide](../../lever/README.md#copy-storage-set-copy-retention)
  explains partial totals and how to recover interrupted work.

  **Keep after integration** defaults to **Forever**. A period of 1, 7,
  30 or 90 days runs from successful integration, so older copies can qualify
  right away. You can change the period even while Lever measures storage.
  Other open windows follow the saved choice. Lever needs a complete
  application, a current project result and an unchanged copy with no unique
  work. You can stage or commit the result in the project. Copies with
  builds, ignored files, local Git notes, tags or extra branches stay for
  review. A copy can hold a version of a file that the project no longer
  has, such as the edits before a merge or the uncommitted work a delegate
  started from. Lever keeps that copy too.
  **Paused** means Lever couldn’t read the settings file. Repair the file
  to resume the saved choice. Deleting a thread leaves its work alone.
  To [review a copy](../../lever/README.md#review-copies-remove-copies)
  yourself, choose **Change → Manage copies** from a draft in the drawer.
  Discarding unique work always needs a separate confirmation.

- **Providers** manages OpenAI Images and Google Gemini. Set a name, base
  URL and default Model ID. For a local OpenAI-compatible server that needs
  no authentication, turn off **Require an API key**. Plain HTTP outside
  loopback requires explicit consent for that address.
  Enter or replace an API key in the masked field, or choose **Clear API key**,
  then **Save Provider**. Lever keeps the key in the keyring. Settings shows
  **Set in keyring**, **Not set** or **Locked**. Removing a Provider also
  removes its key and switches any global slot pinned to it **Off**.
  Project limits keep that Provider's ID and a project pin stays unavailable
  until the Provider returns or you choose another target.
  Changing the server address removes the old key. Enter the new server's
  address before entering a replacement key.
  Switching Providers, leaving the page or closing asks before discarding
  edits. If another window changes the same Provider, discard the draft to
  load the latest settings.
- **Capabilities** changes **Image generation** immediately. **Automatic**
  names the sole ready target or asks you to choose when several are ready.
  Select a specific Harness, a Provider and Model, or **Off**. Settings reads
  `capability-status` after subscribing to Lever's `watch` stream so both pages
  follow changes from other clients.

## Saving and keyboard navigation

The [desktop walkthrough](../../docs/development/lever-settings-2026-12-14.md)
covers setup, masked input, folder limits and keyboard recovery. The
[compact gallery check](../../docs/development/lever-settings-entries-2026-12-14.md)
shows unfinished edits and a harness that chooses its own Model. The
[gallery walkthrough](../../docs/development/lever-workflows-2026-12-15.md)
shows how to reorder Models and check inherited project limits.
The [keyboard and pointer checks](../../docs/development/lever-keyboard-2026-12-15.md)
follow one Model to the bottom of the list and back.

On an existing instance, typing a name, an accent code or a runtime setting
creates a draft. In Setup, editing a field enables **Save** and reveals
**Discard**. Both actions stay available across Setup, Models and
Environment while you have a draft. While connected, switching instances, starting
another setup or closing the window asks before discarding those edits.
Picking an accent swatch, changing a switch or menu, and adding or removing
a Model or variable take effect separately. **Save secret** replaces a
keyring value. Discarding the setup draft leaves these saved choices intact.

Use Tab and Shift+Tab to move through controls. Enter or Space activates a
focused button, switch or menu. Tab moves through an open menu's choices.
Shift+Tab from its first choice goes back to the button. A click outside
the menu closes it.
Escape backs out of a confirmation, menu, open entry, folder list or setup
before closing the window. Ctrl+Q requests a close.

Lever's `watch` stream reflects changes made from a terminal or another
window. The shell and Settings also pick up drawer changes without a restart.
While Lever is stopped the window disables changes and tries to reconnect.
