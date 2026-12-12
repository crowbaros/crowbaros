# Local theme validation examples

Run these commands from the repository root. A path names a folder containing
`theme.json` or the manifest itself. The parent has to be supplied explicitly.

```sh
examples=libs/crowbar-theme/tests/fixtures/theme-v2
crowbar theme validate "$examples/valid/harbor"
crowbar theme validate "$examples/valid/harbor-amber" --parent "$examples/valid/harbor" --json
crowbar theme validate "$examples/valid/low-contrast.json" --parent "$examples/valid/harbor"
crowbar theme validate "$examples/invalid/missing-role.json"
```

[Harbor](valid/harbor/theme.json) and [Harbor Amber](valid/harbor-amber/theme.json)
are the complete and derived examples in the
[theme specification](../../../../../docs/appearance/theme-spec.md).
Amber overrides two colors in Harbor 1.0.0's dark variant. Both pass.
[Dim](valid/low-contrast.json) uses Harbor's canvas color for its text.
It passes with a contrast warning for `variants.dark.colors.text` against
`variants.dark.colors.canvas` at 1:1. These private designs lack
redistribution terms, which the report lists separately.

For each invalid example except `missing-role.json`, supply Harbor as above.
Each fails with `invalid-input` (exit 2). The
[JSON Schema](../../../schema/theme-v2.schema.json) checks the shape of a
parsed document. Duplicate keys require reading the original JSON and
missing artwork requires checking files in the bundle.

| Example | Field | Reason |
| --- | --- | --- |
| [bad-id](invalid/bad-id.json) | `id` | Uppercase letters and an underscore |
| [unknown-field](invalid/unknown-field.json) | `variants.dark.studio` | Personal setting inside a theme |
| [duplicate-key](invalid/duplicate-key.json) | `variants.dark.colors.accent` | Repeated key |
| [unknown-role](invalid/unknown-role.json) | `variants.dark.colors.brand` | No such palette role |
| [bad-color](invalid/bad-color.json) | `variants.dark.colors.accent` | Alpha channel in an opaque color |
| [short-ansi](invalid/short-ansi.json) | `variants.dark.colors.ansi` | One color in a replacement array of sixteen |
| [missing-role](invalid/missing-role.json) | `variants.dark.colors.on_accent` | Required label color omitted without a parent |
| [unsafe-file](invalid/unsafe-file.json) | `variants.dark.file` | Reference leaves the variants folder |
| [missing-art](invalid/missing-art.json) | `previews.small.file` | No such image under previews |
