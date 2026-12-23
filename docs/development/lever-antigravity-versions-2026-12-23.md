# Lever on Antigravity CLI 1.5.30, 1.6.1 and 1.6.3

On December 23, 2026, Lever at the commit that adds this record ran
read-only reviews on the signed-in Antigravity CLI 1.5.30, 1.6.1 and 1.6.3.
**All three passed the [session record check](lever-council-isolation-2026-12-14.md)
unchanged, and the record means the same in each.** Lever now accepts
1.5.30 and later and lets that check decide.

## Setup

Each version was Google's own Linux archive in a folder of its own. The
1.6.3 archive was checked against the SHA-512 in Google's release manifest,
and the other two against the SHA-256 their Arch package recorded. The
installed CLI was not changed. Bubblewrap gave each run a temporary home,
and `xdg-dbus-proxy` exposed only the desktop's Secret Service, as in the
[earlier signed-in checks](antigravity-authenticated-2026-12-12.md).

## Could the record mean something else now?

The record is private to the CLI and has no published format, so a new
version could keep a number and change what it stands for. Three separate
checks say these versions did not.

1. **The CLI's own definitions.** The program contains its Protocol Buffers
   descriptors. Every field Lever reads was looked up by number in all three
   versions. Each has the same name, type and enum values. For example, tag
   46 of the planner settings is `declarative_mixin_config`, its tag 3 is
   `tools`, and tags 1, 2 and 3 of the grants are `allow`, `deny` and `ask`.
   This needs no account and no Model.
2. **One setting changed at a time**, on 1.6.1 and 1.6.3. Each change
   appeared in the field Lever checks for it, so the record reports what is
   in effect.

   | Changed | Field that changed |
   | --- | --- |
   | No deny rules | `effective_grants.deny` |
   | An allow rule for commands | `effective_grants.allow` |
   | `run_command` or `invoke_subagent` added | `declarative_mixin_config.tools` |
   | Command policy `auto` | `static_config.command_execution_policy` |
   | Customizations inherited | `customization_discovery_config` and `loaded_customizations` |
   | Access outside the workspace | `enterprise_config.enforce_workspace_validation` |

   The definitions also name settings near these that none of the three
   records turns on, and that would let a session do more. Lever now
   requires them to stay off: `auto_allow_all_interactions`,
   `force_enable_send_message_tool`, an
   `auto_interaction_behavior` that allows, `view_file.dir_allowlist`, the
   CLI's other planners, `custom_agent`, `customization_config`,
   `autonomous` and `plan_execute_config`. In
   `customization_discovery_config`, a tool server, another folder and full
   inheritance are refused too.

3. **What a reviewer could do.** On 1.6.3 a reviewer read the sample file
   through Lever. Asked to write a file, run a command and start a helper, it
   had no tool for any of them, and neither file appeared.

A later version that moves or removes one of these fields fails the check
and gets no brief. One that kept the numbers and swapped their meaning would
also misread the conversations the CLI saved itself. Comparing the
definitions of each new release would show that. Nothing does so yet.

## What ran through Lever

| Version | Review | Image |
| --- | --- | --- |
| 1.5.30 | Read the file and answered | Not offered. Images need 1.6.1 |
| 1.6.1 | Read the file and answered | [Checked on December 19](lever-antigravity-images-2026-12-19.md) |
| 1.6.3 | Read the file, answered, and was refused a write, a command and a helper | One 1024 by 1024 JPEG |

In ordinary threads, Lever sent follow-ups into a running turn and gave Swarm
workers their own rows only on 1.5.x, so both had stopped working on 1.6.
With that limit gone, on 1.6.1 and 1.6.3 a follow-up during a running command
changed the answer of the same turn. A Swarm worker's command asked under the
worker's own row, ran once allowed, and was reported back.

An image run does not depend on the record. The kernel limits which files it
can read and write and which programs it can start, whatever the CLI does.
Its network and the session bus stay open, as before.

## Limits

This covers one sign-in, one Model and short turns. Lever reads the
fields named here. A later version could add another one that gives a
session more, and the check would not see it. Lever also ends a review on any tool other than `read_file` and on any helper.
Running the reviewer in a sandbox of Lever's own is [#1757](https://github.com/crowbaros/crowbaros/issues/1757).
