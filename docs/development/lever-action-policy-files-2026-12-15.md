# Ask first with a permission file

On December 15, 2026 UTC, the [Ask first check](lever-action-ask-first-2026-12-15.md)
ran with OpenCode 2.4.5, a scripted provider on isolated loopback and a
file supplying the effect of a `crowbar_*` rule. The rule allowed
`software_search` and `sensor_read_000` by name.

With file expansion left to OpenCode, a blanket `allow` reached the
fixture's appearance command without an ask. An inline relative path
read the project’s copy of the file. The same path inside a settings
file used the directory containing the settings, as confirmed with
`opencode debug config --standalone`.

With Lever resolving the effect for the Ask first agents at launch,
each case below ran with 5 and 2,048 fixture actions.

| Inline reference | File contents | Actions visible | Appearance change |
| --- | --- | --- | --- |
| Absolute | `allow` | All | Asked once and stopped on refusal |
| Absolute | `deny` | Two named exceptions | Unavailable |
| Under `~/` | `ask` | All | Asked once and stopped on refusal |
| Relative to the project | `allow` | Two named exceptions | Unavailable |

All visible fixture schemas matched the command. In all eight runs the
package search finished and the record showed the appearance change as
failed. No appearance command or root helper received the change. No
live Model or graphical guest ran.

The [adapter tests](../../lever/src/opencode/tests.rs) also cover paths
relative to a settings file, the 4 KiB limit on a permission file,
unreadable or unrecognized effects and General's own refusal. The
person's inline reference remains available to OpenCode's other modes.
