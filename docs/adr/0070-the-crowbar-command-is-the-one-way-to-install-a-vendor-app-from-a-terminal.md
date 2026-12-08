# The `crowbar` command is the one way to install a vendor app from a terminal

**Status:** accepted on December 8, 2026, by Jim Martin. It replaces the parts of [ADR 0040](0040-a-recipe-installs-a-vendor-app-from-its-vendors-own-release.md) and [ADR 0042](0042-crowbar-install-takes-a-deb-from-its-vendors-apt-repository.md) that name `crowbar-install` as the program that installs a vendor app, the part of [ADR 0065](0065-vendor-app-recipes-become-actions-and-may-declare-root-acts-behind-the-ask.md) that keeps `crowbar-install` as a thin face on the installer, and the line in [ADR 0069](0069-the-vendor-app-installer-is-a-crate-of-its-own-above-the-actions-library.md) that puts that binary in the installer's crate. The rest of each stands: what a recipe is, where an app is installed, what needs root and how it is asked for, and where the installer's code lives.

[ADR 0040](0040-a-recipe-installs-a-vendor-app-from-its-vendors-own-release.md) shipped `crowbar-install` before the OS actions existed. [ADR 0065](0065-vendor-app-recipes-become-actions-and-may-declare-root-acts-behind-the-ask.md) made vendor apps OS actions, so the person and the Agent install one with `crowbar vendor-apps install`, and kept `crowbar-install` beside it. Since then Base has shipped two commands over one installer: `crowbar-install <name>`, `--list`, `--update`, and `--remove`, and `crowbar vendor-apps install`, `list`, `update`, and `remove`. Each had its own argument reading, its own messages, and its own exit codes; Base's boot check and the lab installed through the first and never ran the second; and [ADR 0049](0049-every-act-has-a-name-and-the-person-and-the-agent-call-the-same-one.md) asks for the opposite: every act has one name, and the person and the Agent call the same one.

## The decision

- **`crowbar-install` is gone.** Base no longer builds or installs it, and the installer's crate has no binary.
- **`crowbar vendor-apps` is how a vendor app is installed, listed, updated, and removed from a terminal**, by the person and by the Agent alike. Packages and Lever Settings keep calling the installer in their own process, as before.
- **What `crowbar-install` guarded, the action guards.** It refused to run as root, because nothing a vendor ships is installed as root, and it took the person's password at a terminal for a recipe's root acts. Both already held for `crowbar vendor-apps`, and nothing was added to it.
- **The installer's messages speak as `crowbar vendor-apps`.** Its warnings and its refusal to run as root named `crowbar-install` as the speaker; Packages and Lever Settings show the same messages.
- **Base's boot check and the lab's Claude Code check install through `crowbar vendor-apps`**, and the installer's own tests run the `crowbar` command.
- **Names on disk stay.** The install record `.crowbar-install.json`, an app's backup folder, and the environment variables a recipe's step and the tests read keep their names, because they exist on people's machines.

## Considered Options

- **Keep both commands.** Rejected: two faces on one installer are two argument readers, two sets of messages, and two sets of checks to keep in step, for nothing the second gives.
- **Keep `crowbar-install` and drop the `vendor-apps` actions.** Rejected: the Agent installs a vendor app through the action, and an act the Agent can do and the person cannot name is what [ADR 0049](0049-every-act-has-a-name-and-the-person-and-the-agent-call-the-same-one.md) rules out.
- **Leave a `crowbar-install` that only runs `crowbar vendor-apps`.** Rejected: nothing shipped calls it, and a name kept for no caller is kept forever.

## Consequences

- A person who typed `crowbar-install codex` types `crowbar vendor-apps install codex`. They see the installer's lines as before and then the action's summary, or JSON with `--json`.
- `crowbar vendor-apps list` shows every recipe and whether it is installed, where `crowbar-install --list` showed installed apps alone. It puts right an install that was stopped partway, as the old command did, and does not say so; `install`, `update`, and `remove` still say it.
- A failure exits with the action's code for its kind, where `crowbar-install` always exited 1. Run as root, the command is refused with the code for permission denied.
- A vendor's install step has its output passed on by the command and no longer writes to the terminal itself.
- A note or a script outside this repository that names `crowbar-install` stops working.
- The installer's crate is a library alone. Its tests run the `crowbar` command, so that crate's tests name three of the archive crates to pack the releases they install from, and the check that holds those crates to the installer names it too.
