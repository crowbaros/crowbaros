# Unfinished changes in Lever Settings

[Lever Settings](https://github.com/crowbaros/crowbaros/issues/1120) · 2026-12-14 UTC

I used the native gallery from `7e82581cca7eccde58f14801e9d0cdbcbf3318ba`,
built on main `2d20329521b8daf4b9cf14ae2cf1d65db1b77db3`. The window
was 800 × 640. The gallery supplies sample data and handles writes in
memory. The [desktop walkthrough](lever-settings-2026-12-14.md) covers
saving through Lever.

## Leaving a variable unfinished

On the last step of Add harness I typed a name and value, visited Threads,
returned to Harnesses and chose **Add harness** without choosing
**Add variable**.

- [Plain text](assets/lever-settings-entries-2026-12-14/plain.png) kept
  both fields. Focus went to **Add variable**.
- With **Store in keyring** on, the [masked field](assets/lever-settings-entries-2026-12-14/masked.png)
  cleared when I left. On [return](assets/lever-settings-entries-2026-12-14/return.png)
  the name and storage choice remained. The empty value field had focus
  and the message asked me to enter the value or clear the name.

The wizard stayed open in both cases. I used a sample string and wrote
nothing to the keyring.

## Saving one choice

I chose Mint for OpenCode with a different name still in the field.
[The accent was saved](assets/lever-settings-entries-2026-12-14/accent.png).
The header still said OpenCode. The draft said OpenCode Personal, with
**Unsaved fields**, **Discard** and **Save** beside **Reset to defaults**.

## A harness that chooses its own Model

The gallery supplied an Agent Client Protocol instance whose Models reply
had `supported` set to `false`. In both themes the list and detail
said **Ready**. The [Models tab](assets/lever-settings-entries-2026-12-14/default.png)
explained who chooses the Model. Refresh remained available. No Model ran.
