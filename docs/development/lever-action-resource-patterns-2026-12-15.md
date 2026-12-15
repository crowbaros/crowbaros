# Ask first with a wildcard resource

On December 15, 2026 UTC, the [Ask first fixture](lever-action-ask-first-2026-12-15.md)
used OpenCode 2.4.5 with a scripted provider on isolated loopback.
The rule for `crowbar_appearance_set` gave `allow` on the resource `*`.
The wildcard came from a literal, an environment variable or a file.
Each case used a resource key in `permission` and a `resource` field
in the `permissions` list in separate runs.

With five actions and the resource left for OpenCode to expand, only
the literal prompted in both formats. The other four calls reached the
fixture command, which refused them.

Lever checked for a wildcard before building the Ask first rules in
the next 12 runs. Each combination ran with 5 and 2,048 actions. Every
input schema matched the fixture. The package search finished. The
appearance change prompted once and the turn stopped on refusal.
Neither the appearance command nor the fake root helper received the
change. No live Model chose a tool.

The [configuration tests](../../lever/src/opencode/tests.rs) also check
General's own denial, rule order, named exceptions, empty references
and a file whose meaning would depend on the project.
