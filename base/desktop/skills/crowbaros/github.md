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

## Watch a pull request

Run this in the thread's usual foreground shell with the pull request
URL. `setsid` starts one background watcher. The pipe lets the shell
return as soon as the watcher prints the first result and its own PID.

```sh
setsid -f sh -s -- https://github.com/OWNER/REPO/pull/123 \
  --json headRefOid,state,mergeable,statusCheckRollup,reviews,comments \
  --jq '[.statusCheckRollup[]? | [.name // .context,
           if .status=="COMPLETED" then .conclusion else .state // "PENDING" end]] as $checks |
         ({headRefOid,state,comment:.comments[-1].id,
           reviews:([.reviews[]? | [.id,.state]] | sort),
           checks:([$checks[] | select(.[1]!="PENDING")] | sort)} | @json),
         (.mergeable // "UNKNOWN"),
         ({pending:[$checks[] | select(.[1]=="PENDING")]} | @json)' <<'WATCH' | cat
snapshot_line() { printf '%s\n' "$1" | sed -n "${2}p"; }
before=$(gh pr view "$@" </dev/null) || exit 1
printf "%s\npid=%s\n" "$before" "$$"
exec >/dev/null 2>&1
initial=$(snapshot_line "$before" 1)
mergeable=$(snapshot_line "$before" 2)
for _ in $(seq 30); do
  sleep 60 || exit 1
  now=$(gh pr view "$@" </dev/null) || exit 1
  [ "$(snapshot_line "$now" 1)" = "$initial" ] || exit 0
  case "$mergeable:$(snapshot_line "$now" 2)" in
    CONFLICTING:MERGEABLE|MERGEABLE:CONFLICTING|UNKNOWN:CONFLICTING) exit 0 ;;
  esac
done
exit 8
WATCH
```

The watcher checks once a minute. It prints finished checks, mergeability
and pending checks on separate lines. A new pending check or a queued
check starting leaves it running. An unknown mergeability result cannot
clear a known conflict. If there's no PID, check the error.
If the first read already answers the request, stop the watcher.
Otherwise call `set_wait` with `on="process_exited"`, the printed numeric
`pid` and a `note` giving the URL, the starting state and when to stop.
Once Lever returns a wait ID, end the turn. If it refuses the PID,
check whether the watcher ended and stop it if still running.

To stop watching, first end any saved wait with `end_wait` and its
`wait` ID. Otherwise stopping the watcher can wake the thread.
Set `pid` to the positive number it printed. Check that
`ps -p "$pid" -o pgid=,args=` still shows that group ID and the watcher
for this URL. Only then run `kill -TERM "-$pid"` to stop the whole
group, including a sleep or a read in progress.

On wake or an early exit, read the pull request again with `gh pr view`
and the same JSON fields. After a restart the exit status may be unknown.
Zero means something changed, 1 an error and 8 no change in 30 tries.
Say which checks passed, failed or remain pending on the current head,
who reviewed or commented, or whether it conflicts, merged or closed.
Watch again only while the request still calls for it.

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
