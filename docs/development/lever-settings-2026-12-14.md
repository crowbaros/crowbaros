# Setting up a harness and limiting delegation

[Lever Settings](https://github.com/crowbaros/crowbaros/issues/1120) · 2026-12-14 UTC

I used three clean branch builds based on main at
`2d20329521b8daf4b9cf14ae2cf1d65db1b77db3`. Each ran in a fresh
1280 × 960 graphical guest with Fulcrum, the shell, the launcher and
Lever. I opened the 980 × 720 Settings window from the launcher.
The pictures show the window or a crop of it. All names, folders and
values belong to the lab.

## Adding and editing an instance

Build `b19da376b97ee0485d4d0dd4f518fc1d1ce2e78c`.

1. I chose Claude Code, then **Install**. The [confirmation](assets/lever-settings-2026-12-14/confirm.png)
   showed the download source and gave **Cancel** focus. Escape returned
   focus to **Install**. I repeated the first two clicks with the desktop
   walkthrough’s targets and clicked **Cancel**. The executable was still
   absent. A GPUI test uses the same points and checks that the third
   lands inside the confirmation button.
2. I gave a second Claude Code instance the name Claude Work and a green
   accent. I switched on keyring storage, typed a [sample value](assets/lever-settings-2026-12-14/mask.png)
   and switched storage back to plain text. The value field was empty.
   I entered `lab` and added the variable, then the harness. The saved
   file contained no copy of the masked sample. The [new instance](assets/lever-settings-2026-12-14/added.png)
   was selected and on. Both the list and the detail said **Install needed**.
3. I edited the name and turned off **Allow delegation**. I tried to
   switch harnesses, kept editing, then chose **Discard & switch**.
   On returning I saw Claude Work again. Lever’s reply still listed
   `claude-work` under disabled instances for delegation. I added the
   Model `example/test`, starred it and hid it. Lever reported the ID
   in all three lists.
4. I created limits on `tide` and `tide/release`. Both started empty.
   I allowed OpenCode in the [child folder](assets/lever-settings-2026-12-14/local-rule.png).
   Lever returned an empty parent list and just OpenCode on the child.
   The warning named the parent. Allowing OpenCode there cleared that
   warning. I cancelled removal and checked that both limits remained.
5. In General I set the drawer width to **Wide (48%)** and chose
   **Popped-out window**. I opened the Agent in the window and docked
   it with Ctrl+O. The launcher’s file kept the fraction `0.48`.

A delegation save message followed me to other pages. I checked the
correction on the next build.

## Saving, reconnecting and moving between pages

Build `8e6844078b4f8841790dac42ca03b3282b861367`.

1. I disabled delegation for OpenCode and started changing its name. The
   save message cleared. I went to Threads, then back to Harnesses.
   The [draft](assets/lever-settings-2026-12-14/draft.png) said
   `OpenCode lab`. Lever still reported `OpenCode`. After **Save**, Lever
   reported the new name and still listed OpenCode as disabled for delegation.
2. I started another name change and stopped Lever in the guest.
   [Settings](assets/lever-settings-2026-12-14/offline.png) kept the last
   list, disabled writes and showed where to restart the service. When I
   started Lever, the [unfinished edit](assets/lever-settings-2026-12-14/reconnected.png)
   and **Save** and **Discard** were together again. I discarded the draft.
   Lever still reported `OpenCode lab`.
3. I used Tab and Enter in the [delegation menu](assets/lever-settings-2026-12-14/menu.png)
   to choose **Ask before delegating**. I chose OpenCode for new threads
   and titles. I added a limit and began entering another path. The
   previous save message cleared. Lever rejected the missing folder and
   kept just the first limit.
4. After I dismissed that error, the window ignored Escape and Ctrl+Q
   until I clicked the field. I did that, returned to Threads and closed
   Settings. I reopened it from the launcher. The [defaults](assets/lever-settings-2026-12-14/threads.png)
   and the folder limit were still there. I checked the focus correction
   on the next build.

## Keyboard recovery

Build `65724f15398c4ad2286a6da8e792ecfab2eae16a`.

I entered a missing path again and dismissed the error. Focus went back
to the [folder field](assets/lever-settings-2026-12-14/folder.png) with
the path intact. Escape focused [Manage](assets/lever-settings-2026-12-14/manage.png)
and Ctrl+Q closed Settings. I opened the app again and cancelled the
Claude Code confirmation with Escape. Focus returned to **Install**.
I added a valid folder limit. The empty field had focus and the rule
had an empty allowlist. Escape and Ctrl+Q worked here too.

## Window sizes and limits

The native gallery on the last build supplied sample data for a separate
check of 20 views in the light and dark themes. At 800 × 640 I checked
the [last setup step](assets/lever-settings-2026-12-14/wizard.png)
and [long Model names](assets/lever-settings-2026-12-14/models.png).
At 980 × 720 I checked the [locked keyring](assets/lever-settings-2026-12-14/locked.png)
and [failed download](assets/lever-settings-2026-12-14/failure.png).
At 1320 × 864 I checked [Setup](assets/lever-settings-2026-12-14/wide.png)
and the alignment of the Threads and Project limits pages.

I used synthetic input throughout. I did not confirm a download, sign in,
run a Model, store a real secret, send delegated work or use a
screen reader. I checked the saved folder rules and their presentation.
I did not test enforcement through symlinks, a reboot or real hardware.
