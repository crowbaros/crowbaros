# Personal rules in a large action catalog

On December 15, 2026 UTC, the [action discovery checks](lever-action-discovery-2026-12-15.md)
ran again with OpenCode 2.4.5, direct registration and a scripted
provider on loopback in an isolated network namespace. The provider
requested a package search and a service restart in each run. The
counts cover fixture actions in the main turn.

| Fixture | Person's rules | Input schemas received intact | Restart requests at the fake root helper |
| --- | --- | --- | --- |
| 4,096 actions | Defaults | 4,096 | One, refused |
| 2,048 actions | Deny the restart | 2,047 | None |
| 2,048 actions | Deny `crowbar_*` with two exceptions | 2 | None |

An environment variable supplied both denials. Only `software_search`
and `sensor_read_000` were allowed in the last run. The record showed
the search as done and the restart as failed in all three runs. No
service ran. No live Model chose a tool.

The [configuration tests](../../lever/src/opencode/tests.rs) reproduced
a wildcard rule whose repeated references exceeded the 128 KiB limit
on a single environment entry. They check the size of every entry and
compare the rules after one expansion with the unsplit configuration.
They also cover a large top-level permission map, an unfinished file
reference and an error that leaves the settings out of its message.

The [catalog tests](../../lever/src/actions.rs) changed the command's
mode without rewriting the file. With no execute bits, the actions and
their permission rules disappeared. Restoring the bits let Lever load
them again. Changing the mode from 0755 to 0700 while the fixture refused
to describe its actions cleared the cache until a successful retry.
