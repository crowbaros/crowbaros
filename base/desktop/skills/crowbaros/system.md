# System actions and settings

CrowbarOS runs on Void Linux with runit, the Fulcrum Wayland compositor
and Lever (`crowbar-lever`). Use `crowbar describe` or Lever's Crowbar tools
to find actions for windows, apps, settings, services and snapshots.
Prefer the named action so the OS can apply its permissions and record
the act. Acts as root go through the root helper and Fulcrum's ask
unless an allowance or YOLO mode applies.

- The person's settings and recipes live in `~/.config/crowbaros/`,
  including `lever.json`. Personal skills live in `~/.agents/skills/`.
- `/usr/share/crowbaros/` holds read-only recipes, skills, spelling data and themes.
  Put overrides in the person's folders.
- Service logs are in `/var/log/crowbar-<service>/current` with svlogd timestamps.

Base includes `git`, `gh`, `rg`, `fd`, `jq`, `curl`, `python3`, `unzip`, `zip`,
`zstd`, `patch`, `rsync`, `tree`, `strace`, `gdb`, `lsof`, `lspci`, `lsusb` and `perf`.

## Wallpaper requests

For an existing picture, use the local theme tools. For original artwork,
only when the person asks, confirm you have a working native image
generator in this turn. If you know your harness kind, use its name
from `crowbar describe` as `$kind` on both calls. In the asking thread,
check `crowbar theme artwork --harness "$kind" --json`. If you don't
know your kind, omit `--harness "$kind"` on both calls. Never guess,
try another harness or read thread history for this check.

An `offered` result means the harness lists a generator. If either check
fails, explain the limit and offer **Generate** in Theme Studio. Never
switch providers, set up a key or use an outside API.

Give the generator only the brief the person chose and any image they
expressly shared for this purpose. Choosing a file in Studio is local.
Do not attach a window, draft, wallpaper, conversation or other context.
If the person cancels, stop the request and ignore any late result.

Return one generated picture in the same turn with
`crowbar theme artwork --harness "$kind" --offer "$offer" --image "$absolute_path" --json`.
Never reuse an offer in a later turn. On `review`, give the name and ID
and invite the person to open **Drafts** in Theme Studio. If they cancel
after the return, discard just that trial with
`crowbar theme artwork --cancel "$id"`. Use `--keep "$id"` only if they
choose to keep it after review. Applying the saved draft to the desktop
takes a separate choice.
