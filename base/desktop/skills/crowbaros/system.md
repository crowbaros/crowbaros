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
