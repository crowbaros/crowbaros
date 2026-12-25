# GitHub (`gh`) on CrowbarOS

`gh` (`github-cli`) is preinstalled on Base, and `/etc/gitconfig` wires
`https://github.com` and `https://gist.github.com` to
`!/usr/bin/gh auth git-credential` (overridable in `~/.gitconfig`). Once `gh` is
signed in, HTTPS `git clone`, `fetch`, and `push` authenticate automatically.

## Checking auth and keyring state

1. Run `gh auth status` first rather than assuming GitHub is unauthenticated.
2. **Locked keyring:** `gh` stores tokens in `gnome-keyring` (`libsecret`) when
   the secret store is unlocked, which happens automatically on desktop unlock.
   Before first desktop unlock (for example over SSH), `gh auth status` can
   report either a locked keyring or an unexpected invalid/missing token error
   — check whether the desktop keyring needs to be unlocked before asking
   the person to sign in again.
3. **Not signed in:** Tell the person to run `gh auth login` in their own
   terminal. Do **not** run `gh auth login --web` inside an agent thread shell:
   it opens the default browser. Threads set `CROWBAR_THREAD_ID`, with which
   Chromium, Google Chrome, Brave and Microsoft Edge use the thread's own
   profile, without the person's GitHub session. Any other browser opens with
   the person's own.
4. If the person wants to sign in with a token, use `request_secret` with
   `delivery` set to `file`. Explain that GitHub CLI will save the token.
   Check that the keyring is unlocked first, since `gh` can fall back to
   plain text. With the returned path in `file`, run
   `gh auth login --with-token < "$file"` with tracing off. Verify with
   `gh auth status`. Never ask for a token in chat, print it, or make
   another copy of the temporary file.

## Git identity and multiple accounts

- Base leaves `git` `user.name` and `user.email` unset. Before a first commit,
  check `git config user.name` and `git config user.email`; if unset, offer to
  seed them from `gh api user` or ask the person once.
- For multiple GitHub accounts, use `gh auth switch`, or set per-instance
  `GH_TOKEN` (marked sensitive in Lever Settings so it lives in the keyring) or
  `GH_CONFIG_DIR`.

## Permissions

Follow the harness's permission mode, the person's instructions, and their
request. Routine GitHub work (reading, cloning, branches, PRs, issues,
comments, normal pushes) needs no extra confirmation beyond the harness mode.
Pause to confirm only unrequested destructive or irreversible acts (deleting a
repository, force-pushing shared history, making a private repository public),
unless the person's instructions or request already authorize them.
