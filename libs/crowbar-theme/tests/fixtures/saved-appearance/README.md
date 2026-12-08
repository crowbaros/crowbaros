# What each reader makes of a saved appearance

The person's appearance is saved in one file,
`$XDG_CONFIG_HOME/crowbaros/appearance.json`, and three programs' code reads
it. [`readers.json`](readers.json) is one table of files that could be found
there, and for each file what every reader makes of it. Each reader has a test
that runs the whole table through it, so a change to how the file is read
shows up as a changed row.

A row has the input's name in `input`, the file's text in `file` (`null` for
no file), and `padded_to` where the text is followed by spaces up to that many
bytes. The other fields are the readers:

| Field | Reader | What its text says |
| --- | --- | --- |
| `write_path` | The actions library's `appearance::load_preferences`, which every save reads first, and the `crowbar` command and Studio Settings with it | `saved:` and the four settings, `nothing saved; shown:` and what `appearance get` answers, or `refused,` with the error's kind and its text |
| `theme_store` | The theme store's `ThemeStore`, which the portal, the launcher service, and every app's theme read through | `active:` is what `load_active` gives with no `current-theme.json` beside the file. `kept:` is what the file holds after a theme with no backgrounds is applied over it |
| `shell_through_launcher` | The shell, on Base, where the launcher service reads the file and replies with its JSON | `saved:` and the four settings, or `nothing read; at start:` and what the shell shows when its first read gives nothing |
| `shell_own_file` | The shell in a session of the person's own account, with no launcher service, where it reads the file itself | The same |

The tests are `the_write_path_reads_a_saved_appearance_as_the_readers_table_says`
in `libs/crowbar-actions`, `the_theme_store_reads_a_saved_appearance_as_the_readers_table_says`
in this crate, and `the_shell_reads_the_launchers_reply_as_the_readers_table_says`
and `the_shell_reads_its_own_file_as_the_readers_table_says` in `apps/shell`.
The shell's launcher test gives the reply the launcher service gives for the
file: its JSON, a refusal for text that is not JSON or a file over 64 KiB, and
no preferences for no file.

The readers do not agree on every row. The table records what each does. It
does not say which is right.
