# What `agy login --status` can say

On December 23, 2026, Antigravity CLI 1.6.1 was asked for its sign-in with
`agy login --status`, once with an existing desktop sign-in and otherwise in
a temporary home with no session bus. **Exit code 1 alone does not mean
signed out.** The CLI gives the same answer when it cannot reach the keyring.

| Case | Exit | What the CLI printed |
| --- | --- | --- |
| Signed in | 0 | `Signed in as` and the account, on stdout, in about 0.2 seconds |
| The session bus address leads nowhere | 1 | A warning that it failed to load the token from the keyring, then `Error: not signed in` |
| No session bus address | 1 | `Error: not signed in` alone |
| A sign-in file it cannot parse | 1 | `Error: failed to load saved credentials` |
| Application default credentials asked for and missing | 1 | An error about those credentials |
| An unknown flag | 2 | The usage text and the flag's name |

The CLI's program text also holds a warning for a keyring that takes too
long to answer, after which it falls back to the file.

## Folders

`agy login` takes no `--gemini-dir`. Watching a sign-in file in two folders
showed that `agy login --status` read the one in
`~/.gemini/antigravity-cli`, while `agy acp --gemini-dir <folder>` read the
one in `<folder>/antigravity-cli`. The keyring entry is shared.

`settings.json` in the same place can choose a Gemini API key with
`"modelProvider": "gemini"`, and is read from the same two places. This was
tried with a made-up key in `GEMINI_API_KEY`, no network and no session bus:

| Folder with the setting | `agy login --status` | `agy acp --gemini-dir <folder>` |
| --- | --- | --- |
| The instance's own | Exit 1, not signed in | Opens a session and lists Models |
| The usual one | Exit 0, `Signed in via Gemini API key` | Asks for authentication |

So the command cannot answer for an instance with its own folder when either
folder holds a sign-in file or picks a credential. The CLI's messages also
name a `gateway` entry in its settings, which was not tried successfully.

## What Lever does with it

Lever asks only while the keyring is unlocked. It reports `signed-in` for
exit 0, and `not-signed-in` for exit 1 with the CLI's own message and no
other complaint. For an instance with its own folder it never reports
`not-signed-in`, and reports `signed-in` only when neither folder holds a
sign-in file or a `modelProvider` or `gateway` setting. When the keyring
unlocks, Lever asks again. It also asks again when an instance it holds as
`not-signed-in` opens a session or lists its Models.

The answer can be out of date, since a sign-in from a terminal tells Lever
nothing. So `not-signed-in` is only shown for Antigravity and never refuses
a thread, a delegated task or an image. The CLI answers for itself.

`agy acp --help` lists more ways to pick a folder or sign-in than
`--gemini-dir`, among them `--app-data-dir`, `--cli_dir_name` and
`--use_stubby_auth`, in several spellings. So Lever does not ask for an
instance whose launch arguments hold anything but `acp`, `--stdio`,
`--sandbox` and `--disable-telemetry`. Everything else leaves the instance `ready`,
which Settings shows as **Installed**.

## Limits

No account was signed in or out, so a reachable keyring without an
Antigravity entry was not seen. Lever accepts that answer with or without
the warning `secret not found in keyring`, which is in the program text.
A locked keyring was not tried.

See the [signed-in checks](antigravity-authenticated-2026-12-12.md) and
[Lever's setup guide](../../lever/README.md#harness-instances-and-settings-file).
