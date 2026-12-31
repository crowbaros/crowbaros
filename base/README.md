# The CrowbarOS base

Plain Void Linux with the desktop on it, built without root and booted under
UEFI, in a VM or on a real machine ([the guide](HARDWARE.md)). The desktop is
Fulcrum, the shell, Files, Editor, Monitor, Viewer, and Studio Settings, as the
lab ran them. It has no apply engine and no generations.

```sh
base/void_base.py check          # build, boot, check, record a log, power off
base/void_base.py build          # install the Void roots, build the desktop, write the boot disk
                                 # (--lab-account to ignore your account file, as the checks do)
                                 # (--without-murmuration to omit the screensaver)
base/void_base.py boot --clean   # fresh copy of the latest build (default)
base/void_base.py boot --persistent  # keep this guest across boots
                                 # add --window to either boot to see the desktop
base/void_base.py ssh [CMD]      # a root shell, or one command
base/void_base.py ssh --person [CMD]  # a shell or command as the desktop account
base/void_base.py console        # the serial console (Ctrl-] to leave)
base/void_base.py stop           # power off
base/void_base.py root save|restore ARCHIVE
                                 # pack the finished Void root, or unpack one in its place
base/void_base.py root key       # name what installs the Void root, as CI's cache keys it
```

## Choose a clean or persistent VM

For real sign-ins, first set up [your account](#the-persons-account) and run
`base/void_base.py build`. Check the account on the last line of the build.
The checks replace the build image with one whose lab password is public.
Always rebuild with your own account after a check before creating a guest
for sign-ins.

From the repository root, boot the persistent guest.

```sh
base/void_base.py boot --persistent --window
```

Set up the harnesses in [Lever Settings](../apps/lever-settings/README.md).
On the host, `base/void_base.py ssh --person crowbar-agent harnesses` lists
them as the same person. Plain `ssh` opens a root shell in the guest.

The first persistent boot copies the build image to a private, sparse 32 GiB
disk. Later persistent boots reuse that disk, including the desktop account,
installed programs, home and machine ID. Rebuilding Base leaves this guest
on its existing version. A provider can still expire a sign-in.

Shut down from inside the guest or run `base/void_base.py stop` before
switching modes. The window title identifies the mode. The persistent
window ignores the close button. Avoid QEMU's **Machine → Quit** menu
item, which can cut power before the guest finishes writing to disk.
If SSH is down, `stop` leaves the persistent guest running so you can shut it
down from the desktop or serial console. Both modes share the SSH port,
console and monitor. Only one can run at a time.

To try the latest build in isolation, run `base/void_base.py boot --clean --window`.
Plain `boot` and `check` also use a fresh copy. Each clean boot replaces
the last clean disk and its firmware settings. Neither mode imports changes
from the other.

Each checkout has its own persistent guest in `.local/vms/base/`. All
checkouts use the same SSH port by default. The directory holds the disk,
UEFI variables, a copy of the SSH key and the SSH host key record. If a file
is missing, boot stops and names the file to restore. Keep the directory
private. Anyone with the disk or the SSH key may have access to your accounts.

**Back up the guest before removing the checkout or cleaning ignored files.**
Git ignores the guest, so `git clean` with `-x` or `-X` can delete it. Shut
down and copy the whole directory somewhere private outside the checkout.
To start a new persistent guest, move the directory aside while the VM is
off, build the image you want and boot with `--persistent`. Keep the old
directory to return to it later.

## What it builds

| Part | What it is |
| --- | --- |
| Packages | `base-minimal`, `linux`, and NVIDIA's driver (`nvidia`, with `linux-headers`, `dkms`, and `pahole` to build its kernel module), `btrfs-progs`, `grub-x86_64-efi`, `mtools`, `openssh`, `sudo`, `dhcpcd`, `chrony`, `iproute2`, `ripgrep`, `starship`, `git`, `github-cli`, `curl`, `jq`, `fd`, `unzip`, `zip`, `zstd`, `patch`, `rsync`, `tree`, `python3`; the commands most people expect on Linux, from `ncurses` (`clear`, `tput`, `reset`), `iputils`, `traceroute`, `mdocml` and `man-pages`, `file`, `e2fsprogs`, `iw`, `ethtool`, `xz`, `bind-utils`, `wget`, `psmisc`, `nano`, `wl-clipboard`, `htop`, `openbsd-netcat`, `whois`, and `time`; for real machines, Intel's microcode (`intel-ucode`), `iwd` for Wi-Fi, `wireless-regdb`, `bluez` for Bluetooth, and Mesa's Vulkan drivers for Intel and AMD GPUs, beside the firmware and AMD's microcode `linux` already brings; and what the desktop needs: `seatd`, Mesa with lavapipe, Wayland, `pipewire` (`wireplumber`, `alsa-pipewire`, `libspa-bluetooth`), `mpv` for playback, `ffmpeg6` for Viewer’s frame and stream readers, `vips` with `libvips-heif` and `libvips-jxl` for large photos, `poppler` and `qpdf` for Viewer’s PDF tools, `xdg-utils`, `foot`, Chromium, `xdg-desktop-portal` and its GTK backend, `fuse`, whose setuid `fusermount` lets the person run an AppImage, and others; the debugging tools `strace`, `gdb`, `lsof`, `pciutils`, `usbutils`, and `perf`, from Void's `current` repository and, for NVIDIA's driver, its `nonfree` repository ([`config.json`](config.json)) |
| Desktop | Fulcrum (`compositor/`), the shell, Files, Editor, Monitor, Viewer, Studio Settings, Lever (`lever/`), the desktop's helpers ([`helpers/`](helpers/README.md)), the launcher ([`launcher/`](launcher/README.md)), the library those two share for the person's account and the apps' environment ([`person/`](person/README.md)), the portal's appearance backend ([`portal/`](portal/README.md)), the person's notification service ([`notify/`](notify/README.md)), and the `crowbar` command ([`crowbar-actions/cli`](../libs/crowbar-actions/cli/README.md)), which links the vendor-app installer ([`crowbar-vendor-apps`](../libs/crowbar-vendor-apps/README.md)) and installs from [`crowbar-actions`](../libs/crowbar-actions/README.md)'s recipes in `/usr/share/crowbaros/recipes`, with the names of Base's own packages, one a line, in `/usr/share/crowbaros/base-packages`, which removing an app never takes, and its [lists of system files](helpers/README.md#system-files) in `/usr/share/crowbaros/system-files`, built in a Void build root of their own so they link Void's libraries, with Rust's own release of Rust 1.100.1, pinned by SHA-256 in `config.json` (`rust_url`, `rust_sha256`), since Void's `rust` package can trail the Rust our copy of GPUI needs, plus the pinned official OpenCode 2.x binary (`opencode`, verified by SHA-256), in `/usr/local/bin`. Base also installs `/etc/gitconfig` (`system/gitconfig`, wiring GitHub and Gist HTTPS credentials to `gh auth git-credential` while leaving `user.name`/`user.email` unset) and read-only OS skills in `/usr/share/crowbaros/skills/` ([`crowbaros`](desktop/skills/crowbaros/SKILL.md) and [`council`](desktop/skills/council/SKILL.md), linked into `~/.agents/skills/` when the person has no entry of that name). The [names and icons of Void's apps](../docs/development/void-apps.md#in-base), pinned by SHA-256 (`void_apps_url`, `void_apps_sha256`), are in `/usr/share/crowbaros/void-apps`. The runit services of the desktop are in [`desktop/`](desktop/) |
| Disk | GPT. An ESP holds a standalone GRUB at `\EFI\BOOT\BOOTX64.EFI`, the path any UEFI firmware boots without a boot entry. The root is Btrfs, labelled `crowbaros-root` |
| Boot | GRUB finds Btrfs by label and reads `/boot/grub/crowbar-system.cfg` in the selected system root, keeping the single-entry menu hidden unless Esc or F4 is pressed during a 1 s timeout. The kernel and initramfs are the ones xbps built. The kernel's command line adds `nvidia-drm.modeset=1 nvidia-drm.fbdev=1`, and `efi_pstore.pstore_disable=0` ([When something fails](#when-something-fails)) |
| Locale | The one Void's `/etc/locale.conf` sets, `en_US.UTF-8`, uncommented in `/etc/default/libc-locales` and generated by `glibc-locales`, so glibc has it. Every app the launcher starts gets it as `LANG` |
| Time zone | `/etc/localtime`, a link to `/usr/share/zoneinfo/UTC` until the person chooses another ([Clock and time zone](#clock-and-time-zone)) |
| Machine ID | None in the image. Each machine writes a random one to `/etc/machine-id` on its first boot, before services start, and `/var/lib/dbus/machine-id` links to it ([`system/05-crowbar-machine-id.sh`](system/05-crowbar-machine-id.sh), a runit core service) |
| Services | runit, with gettys on the consoles and the serial port, `dhcpcd`, `chronyd`, `sshd`, `dbus`, `iwd`, `bluetoothd`, `seatd`, the system's log (`socklog` and `nanoklogd`, kept in `/var/log/socklog`), and the desktop's ten: the compositor on virtual terminal 2, the shell, the launcher, the unlock helper, the [identity service](#identity-checks), the root helper, Lever, the service report's publisher, PipeWire (which spawns WirePlumber and `pipewire-pulse` as the person), and the service that reboots for Ctrl+Alt+Del, each with a log service that keeps its output in `/var/log/crowbar-<service>` ([When something fails](#when-something-fails)). Root logs in over SSH with a key made for the lab, and has no password; the person's account takes the same key. SSH takes keys only |

### Murmuration idle art

Base includes the [Void player and The Fjord](https://github.com/crowbaros/murmuration/releases/tag/fjord-void-2026.12.21).
A fresh home starts with **Start Fjord when idle** and **Wake on mouse**
on, with playback set to **Automatic**. The silent screensaver starts
after two minutes on an idle, unlocked desktop. Choose **Start Screensaver**
in the launcher to play it once, even with automatic starts off. A key
dismisses the picture. For keyboard-only dismissal, turn off **Wake on mouse**
in Studio Settings under **Power**. Lock and suspend take priority.
Login and updates preserve the [playback choices](launcher/README.md#choosing-playback).

Only the image builder downloads the 56.3 MiB archive. The installed files
use 86.9 MiB and work offline. Both `build` and `check` accept
`--without-murmuration` to skip the download, installation and preference.
A failed download or verification stops a normal build and leaves the
preceding image intact.

The [configuration](config.json) pins the release URL, the SHA-256 of the
archive and a digest of all nine files, including the build record, artwork
credits and notices. Base checks the unpacked files on every build, even
on a cache hit, and compares the manifest with the one inside the pack.
It verifies the copies in the image before installing them together in
`/usr/local/lib/murmuration`. The image's dynamic loader checks the player's
libraries and symbol versions. Licences and credits are also available under
`/usr/share/licenses/murmuration`.

For a local candidate, supply the directory from Murmuration's
[`stage.py`](https://github.com/crowbaros/murmuration/blob/main/studies/fjord/native/README.md#stage-a-tested-pair)
and the independent Void build record used to produce it. These options
bypass the release download. Keep both outside Git.

```sh
base/void_base.py build --murmuration-pair /private/releases/fjord \
  --murmuration-record /private/records/fjord-void.json
```

`base/void_base.py check` boots a fresh lab image. With the bundled release
or a local candidate it checks the private socket, the initial settings,
the offline pack, the greeting and cancellation. It turns off automatic
starts and mouse wake in the disposable home and checks both after reboot.

For upgrades, review the [asset rights](https://github.com/crowbaros/murmuration/blob/main/ASSETS.md)
and notices, then compare the candidate with a trusted build record from
the source repository. A copy of the staged `edition.json` cannot establish
its origin. The record pins the source revision, compiler, target, package
count, Void root, glibc versions and player, pack and lockfile hashes.
Run this from the repository root to obtain the files digest for
`murmuration_files_sha256`. Use the release archive's SHA-256 for
`murmuration_sha256`. Retain the preceding image or snapshot for rollback.

```sh
PYTHONPATH=base python3 -c 'import murmuration, sys; print(murmuration.prepare(*sys.argv[1:])[1])' \
  /private/releases/fjord /private/records/fjord-void.json
```

The VM is QEMU with KVM, OVMF firmware, virtio disk and network, SSH
forwarded to `127.0.0.1:22240`, and for the desktop a virtio GPU, keyboard, and
tablet, with no VGA card. The GPU has two connectors, the second unplugged
until a lab check plugs it in, except under `boot --window`: QEMU's window
plugs in every connector, and the tablet's pointer spans every display, so
there the GPU has one.

Studio Settings can snapshot the system and stage a writable copy for the
next boot. Base mounts the same home subvolume before starting services on
every boot. Home is a permanent subvolume of Base's private store,
`/.crowbar-store/home`, so a system snapshot holds an empty `/home` and
excludes the store. A restore makes a writable clone in the store and
publishes its path in the GRUB selector, `.crowbar-store/selected.cfg`; the
running system stays until the next boot.

## Where things go

- Downloads: `~/.cache/crowbaros/void`. The static xbps is pinned by SHA-256
  and refused if it does not match. Each pin's archive and unpacked copy are
  kept under the pin's name, so a new pin is never served the last one's, and
  checkouts with different pins share the cache. CI keeps the installed tools,
  standalone downloads and packages for the build root and lab under a weekly
  key derived from [the pins and package lists](config.json) and
  [the cache script](../.github/workflows/void_cache.py). Packages used only
  to install the Void root travel in the finished root. If that root is
  missing, the build downloads those packages again. The first boot each
  week starts fresh against Void's `current`. After a successful boot of
  `main`, CI deletes the older package and root caches that boot supersedes.
- The root, build root, Cargo target, build image, clean disk, SSH key and boot
  logs live in `.lab/base/`, outside git. The build root and the target are
  kept, so the next build starts from them. A persistent boot makes this
  directory private to protect the monitor and serial sockets.
- The [persistent guest](#choose-a-clean-or-persistent-vm) keeps its disk,
  firmware variables and SSH files in `.local/vms/base/` outside git.
- CI's cached Void root: `root save` packs the finished root into one archive,
  inside the user namespace, so every file keeps its owner and group, and
  `root restore` unpacks one in place of the root there. The build checks a
  restored root as it checks any other. `root key` prints the digest CI keys
  the archive on: `rootfs.py` (which installs, checks, packs, and unpacks the
  root), the `config.json` keys in `ROOT_CONFIG_KEYS` (the packages, the
  repository, and the pinned xbps), and `host/rootfs.sh`. Image assembly
  (`image.py`), boot checks (`boot_checks.py`, `checks/opencode_stub_check.sh`),
  shared VM helpers (`vm.py`), and the CLI (`void_base.py`) are separate
  modules, so changes to them leave the root cache key unchanged.
- `check` writes `.lab/base/boot-<time>.log`, with every check, what it ran,
  the serial console from GRUB to power-off, and the packages the guest has
  (`xbps-query -l`), since Base installs what Void's `current` holds when the
  root is built.

## NVIDIA's driver, and nonfree code

The image carries nonfree code: NVIDIA's driver, from Void's `nonfree`
repository. NVIDIA does not publish its user-space driver as free software, and
the open kernel module needs that driver's firmware to run. The one image boots
in the VM, on a machine with an NVIDIA GPU, and on a machine that draws with
Mesa, so every copy carries the driver. The milestone's spec accepts that cost
to keep one image.

- **The module is built during the build.** Installing `nvidia` runs DKMS in
  the root, which builds `nvidia`, `nvidia-modeset`, `nvidia-drm`, and
  `nvidia-uvm` for the kernel in the root. These are NVIDIA's open kernel
  modules, which Void uses from driver 595. `dkms` depends on `pahole`, so
  xbps installs it first; without it the module's build fails. They run on Turing (RTX 20) and
  later; older cards need Void's `nvidia580` and are not carried.
- **A build without the module stops.** xbps reports success when DKMS fails,
  so the build reads the root's `modules.dep` itself. When the newest kernel in
  `/boot`, the one the image boots, has no NVIDIA module, the build stops,
  names what is missing, and points at DKMS's `make.log`. It checks after every
  install and again before every image.
- **The root borrows the host's `/dev` while it installs.** Without it,
  `/dev/null` in the root is a plain file, and NVIDIA's build reads garbage
  from it and fails. Because dracut would then make an initramfs for the host's
  hardware, the root sets dracut's `hostonly="no"`.
- **Video memory survives a suspend.** Void's `nvidia` package has `zzz`
  run `nvidia-sleep.sh` around a suspend, but the module's own defaults,
  `PreserveVideoMemoryAllocations` 2 and no `TemporaryFilePath`, keep only
  some of it, and the desktop woke grey. The image's
  `/etc/modprobe.d/crowbaros-nvidia.conf` sets
  `NVreg_PreserveVideoMemoryAllocations=1 NVreg_TemporaryFilePath=/var/tmp`
  (`nvidia_options` in [`config.json`](config.json)), so the module saves all
  of it in a file under `/var/tmp`. That is on the root's disk, as `/tmp` is in
  memory. The file holds the video memory in use. The root grows to fill its
  disk, and on the 16 GB disk the [guide](HARDWARE.md) asks for, it has about
  11 GB free, more than an RTX 5060's 8 GB; a GPU with more in use needs a
  larger disk. The module loads from the root, not the initramfs, so the file
  needs no new initramfs. The
  [suspend record](../docs/research/nvidia-suspend-2026-11-21.md) shows it on
  an RTX 5060.
- **Where there is no NVIDIA card, the module does not load,** and Mesa draws.
  The package blacklists `nouveau`. The kernel's NVIDIA settings do nothing
  where `nvidia-drm` never loads.
- **Where there is no NVIDIA card, apps and the shell load none of NVIDIA's
  user-space driver.** Its Vulkan and EGL manifests sit beside Mesa's, so
  every program that draws would load NVIDIA's libraries and run the setuid
  `nvidia-modprobe` to look for a device, which slows each app's start. The
  launcher and `crowbar-shell-connect` give the programs they start
  `VK_LOADER_DRIVERS_DISABLE` and `__EGL_VENDOR_LIBRARY_FILENAMES`, which
  leave NVIDIA's manifests out, when no PCI device is NVIDIA's display
  controller ([`person/`](person/README.md)). Fulcrum and a login over SSH
  are not given them, and a setuid program ignores them.
- **A kernel update boots only once its module is built.** A Void kernel
  update leaves the kernel it replaces in `/boot`, and DKMS builds the module
  for the new one. Base's boot menu names one kernel, and
  `crowbar-boot-kernel` moves it to the newest kernel that is ready: its
  initramfs and NVIDIA's four modules are there. It runs as Void's last
  kernel hook and again after every `software` act the root helper runs
  ([`helpers/`](helpers/README.md)).
  - When a newer kernel lacks its module, the machine boots the newest
    kernel that has it. The act's output says so and points at DKMS's
    `make.log`, and `software update` fails with the same words.
  - When the kernel the machine boots lacks its module, as after a driver
    update whose build failed, the act fails and says what is missing.
  - The kernel hook runs before an update's new driver is built. It moves
    the menu when a kernel is already ready, and otherwise only notes it. So
    after an update of the kernel or the driver from a terminal, run `sudo
    crowbar-boot-kernel` before restarting; a `software` act does this
    itself.
  - The module is asked for only while NVIDIA's driver is installed: DKMS
    holds it, its source is in `/usr/src`, or the kernel the machine boots
    has it.
- **An update of everything removes old kernels.** It keeps the running
  kernel, the newest one before it that can boot, the one the boot menu names and
  any newer one. So a machine holds two kernels after a restart, and three between
  an update and its restart. `software update` and `xbps-install` remove none.
- **A package CrowbarOS needs has to be found.** An update of everything also
  removes [packages nothing uses](helpers/README.md#what-an-update-cleans-up).
  It never removes one that `config.json` lists, since the build installs
  those by name. A package that came only as another's dependency goes when it
  holds only programs and libraries and no file in `/usr/local`, `/etc` or
  `/opt` names one of them. A few kinds of names, such as one that a CrowbarOS
  program puts together while it runs or keeps compressed, are not found, so a
  package used by such a name has to be in `config.json`.
- **The compiler stays in the image.** DKMS, the kernel headers, and GCC are
  installed with the driver, so the image is larger by them. They are what a
  kernel update needs to build the module again.
- **An installed system will carry the driver only where it is used.** The
  Milestone 5 installer adds NVIDIA's driver, and with it DKMS, the headers,
  and GCC, only on a machine with an NVIDIA GPU, Turing or later. The image a
  person boots to install keeps it, so it draws on every machine.

## How it runs without root

Each step that has to own files as root runs inside `unshare` as fake root.
Your subordinate IDs from `/etc/subuid` and `/etc/subgid` are mapped from 1
up, so packages can give files to their own users and groups, such as `tty`
and `_dhcpcd`. Without such a range the build still works, and those files
belong to root.

Each install also runs in a mount namespace of its own, where the root
borrows the host's `/dev` (see above). Nothing of it is left in the root.

Because of that mapping, some files under `.lab/base/rootfs` belong to IDs
other than yours. Remove it with `base/void_base.py build --force`, which
deletes it inside the namespace, or with
`unshare --map-root-user --map-users=1:<start>:<count> --map-groups=1:<start>:<count> rm -rf .lab/base/rootfs`.
The same goes for `.lab/base/buildroot`.

A file capability that a package's install script sets with `setcap` is bound
to the namespace's root, so the booted kernel ignores it. `ping` needs none:
`net.ipv4.ping_group_range` lets every group open an ICMP echo socket
([`system/sysctl.conf`](system/sysctl.conf)).

## What the host needs

Python 3.11 or later, and on Arch or Omarchy:

```sh
sudo pacman -S --needed qemu-desktop edk2-ovmf btrfs-progs dosfstools socat
```

On hosts that also run the [project gallery](../lab/void/README.md#prepare-a-gallery-host),
install its Wayland tools separately with `sudo pacman -S --needed sway wtype grim`.

`util-linux`, `shadow`, `curl`, and `openssh` are already there. `qemu-base`
also works with `qemu-hw-display-virtio-gpu-pci`, but `boot --window` needs the
GTK display that `qemu-desktop` has. Where QEMU's virtio-gpu device is not
installed, set `QEMU_MODULE_DIR` to a directory that holds it. The desktop is
built with Cargo, and its crates are fetched and GPUI is patched on the host:
install Rust through `rustup`, and `patch`. Only `build` needs them.
You also need read and write access to `/dev/kvm`, and a range of subordinate
IDs in `/etc/subuid` and `/etc/subgid` (Arch gives every new user one). `build`
and `boot` check for all of this first, and name what is missing.

The first `build` on a machine downloads the packages for both roots, and
compiles the desktop. It shows each install as it goes, and keeps a copy in
`.lab/base/rootfs.log` and `.lab/base/buildroot.log`. If a build stops partway,
the next `build` installs that root again: it uses a root only after an install
of the configured packages finished. The image is the same: `build` writes it
to `.lab/base/base.raw.part` and moves it to `.lab/base/base.raw` once it is
whole, so a build that stops leaves the last whole image there, or none.

## What it checks

`check` (which CI runs) boots a fresh copy of the disk, waits for the login prompt on the
serial console and for SSH, and then checks in the guest: that it is Void, that
the running kernel is the one in the boot menu, that the boot menu stays hidden
unless asked for, that the root is the Btrfs volume and writable, that it booted
under UEFI, the hostname, that runit is PID 1, that `sshd`, `dhcpcd`, `chronyd`, and the
serial getty run, that chrony answers the person and `/etc/localtime` links to a
zone the system has, that SSH takes keys and
no passwords, that `dbus`, `iwd`, and `bluetoothd` run, that a service's message and a
kernel message both reach the system's log, that the root has grown to fill a
disk larger than the image, that swap is one zram device of the smaller of
half of RAM and 8 GiB at priority 100, that the initramfs carries Intel's and AMD's
microcode, that the person's account is in `netdev` and may use `iwctl`, that
the person's account has a home it owns and a login shell and takes the build's key
over SSH, that a login as the person has the locale `/etc/locale.conf` sets
with no warning from `locale`, that the network has an address, that packages kept their groups, that the kernel's command line carries
NVIDIA's settings, that NVIDIA's module is built for the running kernel and,
with no NVIDIA card in the VM, not loaded, that the module is set to save
video memory across a suspend to `/var/tmp` and that `/var/tmp` is on the
disk, that restarting the compositor's
service leaves one new compositor running, that `seatd`, the compositor, the
shell, the launcher, the unlock helper, Lever, and PipeWire then stay up and the shell's
service runs the shell, that Fulcrum's main thread runs under
`SCHED_RR|SCHED_RESET_ON_FORK` at priority 10 while its other threads do not,
that Fulcrum and the shell run with `oom_score_adj` `-900` while Lever and the
launcher service stay at `0`,
that PipeWire and WirePlumber answer `wpctl status` as the person,
that `crowbar sound get` reads both device lists as the person even if
the guest has no audio devices, and that `crowbar sound set` refuses a
device PipeWire does not have,
that `crowbar bluetooth get` answers as the person that the guest has no
adapter, and that `crowbar bluetooth set` is refused there as unavailable,
that `crowbar network get` reads the interfaces as the person and iwd answers
with a Wi-Fi adapter or with none, and that `crowbar network connect`
refuses a network that is not there,
that PipeWire and `pipewire-pulse` each run a thread at realtime priority with no RTKit,
that restarting PipeWire's service leaves one new `pipewire-pulse` and one WirePlumber,
that `org.bluez` answers on system D-Bus, that Viewer handles default video and audio MIME types and its media runtime links cleanly, that the compositor answers the unlock helper's
`lock`, that Lever answers version 1 and `status` on its surface and person
sockets for the shell and the person alone, runs as the person in the
launcher's app environment with its state theirs alone, owns its delegated
control group at `/sys/fs/cgroup/crowbar-lever` with `cpu`, `memory`, and
`pids` delegated for per-thread harnesses, `memory.high` set to RAM minus
max(1 GiB, 25% of RAM), and `memory.max` set to RAM minus 512 MiB, restarts
after a kill with a restart entry in its log, and stays under 50 MiB idle, that
the person's session bus answers them at `/run/user/1003/bus` as the launcher
started it, in the apps' environment, comes back from the same launcher after
a kill, and refuses root, the shell's account, and the compositor's, that a
login shell and a command over SSH as the person find the bus, and a login
shell as the shell's account does not, that a login shell through `su -l`,
which stands in for a console login, and over SSH, a command over SSH, and
Lever, which the launcher starts as an app,
each have the person's `~/.local/bin` first on the launcher's `PATH`, that the portal offers the person
the Files picker and no portal Base gives no backend, and answers them with
the colour scheme of the appearance they saved, dark and then light, tells
apps of each change once, and takes no settings from GTK's backend, that
before any unlock the person has no keyring and an app reads no secret, that the unlock helper makes the
keyring with the password sent as the shell sends it, that a secret stored
through `libsecret` reads back, that a keyring daemon started again stays
locked until the unlock helper unlocks it, with no prompt, that the password
is in no process's arguments and no log, that a login password that is not
the keyring's unlocks the desktop and leaves the keyring locked, that
`passwd` gives the keyring the person's new password, that locking the
desktop leaves the keyring unlocked, that Lever keeps a harness instance's
sensitive environment variable in the keyring (never in `lever.json`,
any of Lever's databases, its log, or a reply), reports the instance `locked` and refuses
`send` while the keyring is locked, recovers by itself when `crowbar-unlock`
unlocks it, passes the value to a harness started after a Lever restart, and
removes it from the keyring when the instance is removed
(`checks/lever_sensitive_env_check.sh`), that `notify-send` as the person starts the notification service under their bus, as them, which answers as
CrowbarOS's and passes the notification to the shell through a socket only
the shell's account and the person's group may enter, and the shell, locked,
drops it and logs that without its words, that `crowbar vendor-apps`, as the
person, installs a stand-in tool from a release served on the guest's
loopback address, shows its origin and SHA-256, checks it, says no
signature was checked, links it into `~/.local/bin`, lists it installed with
the version it reports, and removes it and leaves its data, that it finds
Void carries `ripgrep`, and that it refuses to install or list as root
(`checks/vendor_apps_check.sh`), that the person runs an
AppImage made in the guest with the lab's pinned AppImage runtime, its
squashfs mounted through FUSE with the setuid `fusermount` and unmounted
after, with no password asked (`checks/appimage_check.sh`), that over SSH,
with a terminal, the person's `crowbar snapshots create` shows the act and
takes their password, says a wrong one is wrong with nothing echoed, and runs
on the right one, while with no terminal it is `unavailable` and runs
nothing, and that the root helper's log says it ran on the password and no
log holds the wrong one typed (`checks/root_helper_password_check.sh`), that the image
holds no retired Harness, no Node.js, and no `crowbar-agent` service, that
`/var/log` is the store's log subvolume and the snapshot an earlier check made
holds none of the desktop's logs, that each of the commands most people
expect on Linux is a program the person runs from their `PATH`, that the
person pings without root, that they find the debugging tools,
the agent CLI tools (`gh`, `curl`, `jq`, `fd`, `unzip`, `zip`, `zstd`, `patch`,
`rsync`, `tree`, and `python3`), `/etc/gitconfig` wiring GitHub and Gist HTTPS
credentials to `gh` with `user.name` and `user.email` unset, and the root-owned
`crowbaros` OS skill linked into `~/.agents/skills/crowbaros` and
`~/.config/opencode/skills/crowbaros`, that svlogd keeps each desktop service's
log, timestamped, with the size and number of files it rotates at, that the
person reads each but the root helper's, and the kernel's messages from the
boot, that a line written into the apps' pipe reaches the apps' log, that a
program of the person's and a service as root,
each sent `SIGABRT`, leave a core dump only root reads and the `socklog` group, the person among it, lists,
with a line in the system's log, that over SSH the person takes a core with
their password at the terminal, the act naming the core, its program, where
the copy goes, and what a core holds, and gets a whole copy their account alone may read, that the
person, with no ask and no password, makes a copy of the system without what
they cannot read, acts as root in it, sees a failed command's own exit status
and both sides of what changed, removes a package from the copy alone, has a
program crash in it with no core kept, has every process in it end when
`crowbar` is stopped or killed, has nothing run where there are no user
namespaces, and discards it with the real files as they were and nothing left
behind
(`checks/system_copy_check.sh`), that a yes over SSH
applies to two real files exactly the lines it showed, while a no, a file that
changed before or during the ask and a second send change nothing, that an undo
gives the files back, that the root helper killed between two files says after it
restarts which of them changed (`checks/system_copy_apply_check.sh`, with
`strace` ending it at a chosen system call), and that the kernel
logged nothing critical. Then it forces a kernel panic (`echo c >
/proc/sysrq-trigger`), waits for the guest to restart and come back to a login
prompt, and checks that the boot after it kept the panic's records and freed
the firmware's room for them, that the person reads the panic's message, and that
the records of what was applied are still there.

The lab's two graphical checks boot a copy of this image under UEFI as well.
The desktop check runs all of these Base boot checks but the forced panic and
the checks after it alongside the desktop checks; the compositor check exercises Fulcrum directly on a TTY:

```sh
lab/void/desktop_check.py
lab/void/compositor_check.py
```

See the [lab's README](../lab/void/README.md#the-desktop-check).

## When something fails

Base keeps what an agent, running as the person, needs to see what went
wrong, down to a kernel panic. All of it is in `/var/log`, which is a
subvolume of Base's private store, `.crowbar-store/log`, as home is:
system snapshots leave it out, so restoring one after a failure keeps the
record of the failure, and no snapshot holds on to old logs and cores. On the
first boot, `crowbar-log-mounts` ([`system/log-mounts`](system/log-mounts))
seeds it from the system's `/var/log`, and on every boot binds it there
before anything writes a log. If it cannot, the boot goes on with the logs in
the system's root, and says so.

| What | Where | Who reads it |
| --- | --- | --- |
| Each desktop service's output | `/var/log/crowbar-<service>/current`, and the files svlogd rotated out beside it, oldest first by name. Each line starts with its time in UTC (`svlogd -tt`). svlogd starts a new file at 4 MiB and keeps ten ([`desktop/log-run`](desktop/log-run)). A service that logs without end is cut short: [`crowbar-log-limit`](helpers/README.md) drops the repeats before svlogd writes them, and the log says how many | The `socklog` group, which the person is in. Lever's, Transfer's and PipeWire's, which may hold the person's session, the person's group alone. The root helper's, its record of every act as root, root alone |
| The apps' output | `/var/log/crowbar-apps/current`, rotated as each desktop service's is. The launcher service and a thread's `apps start` give each app `/run/crowbar-apps-output` for its output, which the `crowbar-apps` service ([`desktop/apps-run`](desktop/apps-run)) links to its own output, the pipe runsv keeps for svlogd, so an app keeps writing though the service restarts. An app started while the link is missing writes nowhere, and one writing while its log service cannot keep up waits for it, as a desktop service does | The person's group |
| The system's log and the kernel's messages | `/var/log/socklog`, as above | The `socklog` group |
| The kernel's messages from this boot | `/var/log/dmesg.log`, which Void writes at the end of stage 1 | The `socklog` group. Void makes it root's alone, as `kernel.dmesg_restrict` is set, and Base opens it to the group that already reads the kernel's messages in `socklog/kernel` |
| The last kernel messages before a panic | `/var/log/crowbar-pstore/<time>/`, one directory for each boot that found records, the newest twenty kept. A directory may hold an oops the kernel recorded as well as the panic | The `socklog` group |
| Core dumps | `/var/log/crowbar-cores/core.<program>.<process>.<time>`, the newest five kept | Root alone, though the `socklog` group, the person among it, lists them. A core holds whatever its program held, which for the shell, Fulcrum, the unlock helper, or the root helper may be the person's password, and for Lever, a harness, or the keyring's daemon values from the keyring. `crowbar diagnostics core <name>` copies one to the person's `~/.cache/crowbaros/cores/`, their account's alone, behind Fulcrum's ask |

- **A panic.** The kernel's `efi_pstore` backend writes up to the last 10 KiB
  of its messages into UEFI variables as it panics, where the firmware takes
  them, and `kernel.panic = 10` restarts the machine ten seconds later
  ([`system/sysctl.conf`](system/sysctl.conf)). The kernel turns the backend
  off unless its command line says otherwise
  (`CONFIG_EFI_VARS_PSTORE_DEFAULT_DISABLE`), so Base's adds
  `efi_pstore.pstore_disable=0`. On the next boot, once the root is writable,
  `crowbar-keep-panic-records`
  ([`system/keep-panic-records`](system/keep-panic-records)) mounts pstore,
  copies its records into `/var/log/crowbar-pstore`, syncs them to the disk,
  and deletes them, which frees the variables for the next panic. A panic
  before stage 1 sets `kernel.panic` waits at its message instead of
  restarting. A hard lockup the kernel's watchdog sees panics too: Void's
  kernel is built with `BOOTPARAM_HARDLOCKUP_PANIC`.
- **A crash.** `kernel.core_pattern` hands every core dump to
  `crowbar-keep-core` ([`system/keep-core`](system/keep-core)), run as root,
  which keeps its first 512 MiB for root alone, and says where it went in the
  system's log, or that it could not keep it. Dumps that come at once take
  turns, so the limits hold. Piped to a handler, a dump does not
  wait on the program's own size limit, so every desktop service leaves one.
  When the same program left a core less than a minute before, it keeps none,
  so a service that crashes as it starts does not fill the disk.
  `fs.suid_dumpable = 2` lets a program that changed its account, as the
  launcher service does, leave a core too. A Rust panic unwinds and exits, and leaves its
  message in the service's log, not a core.
- **Debugging tools.** `strace`, `gdb`, `lsof`, `lspci`, `lsusb`, and `perf`.
  The kernel's Yama setting lets the person trace only their own programs'
  children, so to attach to a program already running, a tool needs root.
- **Magic SysRq.** Void's kernel turns on every SysRq key
  (`CONFIG_MAGIC_SYSRQ_DEFAULT_ENABLE=0x1`), and Base keeps that.

The agent reaches a core through `crowbar diagnostics core`, and anything
else only root reads, such as the root helper's log or the kernel's debug
files, through an explicit root command, which the ask shows as the command
it is. Both wait for the person's yes.

## The desktop's accounts

Four accounts run the desktop. Nothing in the desktop runs as root to start an app.

- `crowbar-compositor` (UID 1000) owns the seat and is the only `_seatd` member.
  Its service writes `-900` to `/proc/self/oom_score_adj` before dropping
  privileges and runs the compositor on virtual terminal 2 through `openvt` and
  `chrt --reset-on-fork --rr 10`, so Fulcrum's main thread runs at realtime
  priority while its other threads reset to the ordinary policy. `openvt` does
  not pass runit's signals on, so the service's `finish` script stops a
  compositor left behind before the next one starts. The new one starts locked.
- `crowbar-shell` (UID 1001) is a separate runit service. Its service writes
  `-900` to `/proc/self/oom_score_adj` before dropping privileges so the
  kernel's OOM killer spares it while apps and Lever stay at `0`. Its two
  compositor sockets check its kernel UID; neither service launches the other.
- `crowbar-identity`, a system account with no home, runs the
  [identity service](#identity-checks) and nothing else.
- The person's account (UID 1003) has a home and a login shell, and its
  password unlocks the desktop. Its name and password come from the account
  file; see [The person's account](#the-persons-account). Every app runs as it.
- The launcher, `crowbar-launcher`, binds the shell's socket as root in a directory
  root owns, so no app can take its place, and then becomes the person's
  account with its groups. It starts a desktop entry (with optional file or
  link arguments), starts the person's default terminal (`open_terminal`),
  opens documents in the person's default app and shows folders, programs
  and desktop entries in Files (`open_file`),
  asks the desktop file chooser portal (`pick_files`) on a detached thread,
  through a new `crowbar-launcher pick-files` process the portal can identify,
  and
  inspects private attachment paths (`inspect_attachment`, returning metadata
  only for documents and magic-verified image bytes for real image files) when
  the shell asks on `/run/crowbar-launch/socket`, which
  takes requests from the shell's UID alone, and also listens on
  `/run/user/1003/crowbar-launcher/socket` (`0700` directory, `0600` socket,
  person's UID alone, `launch` only) so `crowbar apps start` starts the
  person's apps outside any Lever thread's control group: every app the
  person starts with it, and one a thread starts with `for: "person"`. A
  thread's own app does not come here: `crowbar` starts it on the thread's
  socket, in its Agent's workspace. Apps get what a login gives the
  person: their home, the system's locale, and a `PATH` with their
  `~/.local/bin` first, where `crowbar vendor-apps` links a vendor app's command.
  A login shell at a console gets that `PATH` from
  `/etc/profile.d/crowbar-session.sh`, and a command over SSH from sshd, so
  such a command is found the same way everywhere. Apps
  may gain privileges, so `sudo` and `su` work from the terminal.
- Before it serves, the launcher starts the person's session bus,
  `dbus-daemon --session`, as the person, at `/run/user/1003/bus`, and starts
  it again whenever it exits or stops answering there. Every app it starts, and Lever, gets
  `DBUS_SESSION_BUS_ADDRESS` for it. The bus runs in the apps' environment, so
  a service it starts on demand has it too. Only the person may connect: the
  runtime directory is theirs alone, and the bus takes their UID alone. A login
  shell as the person gets the address from `/etc/profile.d/crowbar-session.sh`,
  and a command over SSH as the person from sshd, so a console and SSH reach the
  same bus. The bus and all it starts are in
  [a control group root keeps](launcher/README.md#the-buses-control-group), so
  what it starts for a thread is not taken for the person's.
  PipeWire waits briefly for the bus and gets its address too.
  PipeWire starts WirePlumber and `pipewire-pulse`, which runit does not
  stop with it, so when PipeWire stops its service's finish script stops the
  person's processes left in the service's session and waits for them
  ([`desktop/pipewire-finish`](desktop/pipewire-finish)).
- Beside the session bus, the launcher keeps the person's accessibility bus
  running:
  AT-SPI's `at-spi-bus-launcher`, from `at-spi2-core`, which takes
  `org.a11y.Bus` on the session bus and runs a bus at
  `/run/user/1003/at-spi/bus`. It starts it again whenever it ends, as it does
  when the session bus under it restarts, and sets `org.a11y.Status.IsEnabled`
  to true on the session bus (leaving `ScreenReaderEnabled` false) so AccessKit
  apps such as our GPUI apps wake and publish their trees. Every app's
  environment tells Qt (`QT_LINUX_ACCESSIBILITY_ALWAYS_ON=1`) and Chromium
  (`ACCESSIBILITY_ENABLED=1`) to offer the tree of their controls there; GTK 4
  offers its own with nothing set. Chromium then gives its window and nothing in
  it: the person's own
  Chromium is not started with the flag that would give its controls and every
  page's, which slows every page. Lever's bridge reads a window's tree from this
  bus only while a share lets a thread see the window. The bus takes the
  person's user ID, and root, as AT-SPI's own configuration lets it in; the
  shell's and the compositor's accounts cannot reach it, as the runtime
  directory is the person's alone. Base's boot check holds that it answers, and
  that it answers again after the session bus is killed.
- On the desktop, [`/usr/local/bin/xdg-open`](desktop/xdg-open) hands HTTP
  and HTTPS links to the default browser through `gio open`. The caller can
  continue as soon as the browser starts, even when it captures output.
  Files, other schemes and calls without a display go to Void's
  `/usr/bin/xdg-open`.
- Void's [Blender](../libs/crowbar-actions/recipes/blender.toml) entry runs
  `blender %f`. The desktop finds [`/usr/local/bin/blender`](desktop/blender-wrapper)
  before `/usr/bin/blender`, whether opening the app or a project. The wrapper
  sets `ORIGINAL_XDG_CURRENT_DESKTOP=CrowbarOS` for Blender so it leaves the
  window frame to Fulcrum, then runs Void's program with all the arguments.
  The wrapper is part of Base. When the package is absent, the command exits
  with status 127 and points to Software. Check installation with
  `xbps-query blender`, since `command -v blender` finds the wrapper either way.
- Base's Chromium, `/usr/local/bin/chromium`, is a wrapper
  ([`desktop/chromium-wrapper`](desktop/chromium-wrapper)) that every
  launcher entry for Chromium runs: native on Wayland, with no first-run
  page and no prompt to be the default browser. New default profiles for
  the person and each thread use Fulcrum’s titlebar. The wrapper leaves
  existing profiles and caller-selected profiles alone.
  The wrapper recognizes a thread by `CROWBAR_THREAD_ID`, which Lever sets
  on each thread’s harness and on everything it starts.
  A thread's Chromium gets `--force-renderer-accessibility`, so each page's
  content is in its tree,
  and a profile of the thread's own at
  `~/.local/state/crowbaros/threads/<thread>/chromium`, `0700` and empty of the
  person's sign-ins. Without it, Chromium hands a start to the process already
  running with the same profile, so a thread's page would open in the
  person's browser, on their desktop, without the flag. With it, the thread's
  Chromium is a process of its own on the thread's socket, and its windows
  open in the thread's Agent's workspace. Lever, given `--thread-files`, removes
  `~/.local/state/crowbaros/threads/<thread>` when the thread is deleted, and
  keeps it when the thread is archived. The person's own Chromium starts with
  neither. The compositor check and the desktop check hold both.
- Google Chrome is a vendor app, and its recipe's `[start]` names
  [`/usr/local/lib/crowbaros/start/google-chrome`](desktop/google-chrome-start).
  The `google-chrome` command and the launcher entry both run it. The
  person's Chrome starts with the arguments given and nothing more. A
  thread's gets the flags a thread's Chromium does and a profile of its own,
  `~/.local/state/crowbaros/threads/<thread>/google-chrome`, so it is a
  separate process whichever starts first. The person can sign in there, and
  that sign-in lasts as long as the thread.
  An installed Chrome gets this when it next updates or is installed again.
- Brave and Microsoft Edge are vendor apps whose `[start]` names
  [`/usr/local/lib/crowbaros/start/chromium-based`](desktop/chromium-based-start).
  A thread's starts as a thread's Chromium does, with a profile of its own in a
  folder named after the browser's program, such as
  `~/.local/state/crowbaros/threads/<thread>/brave-browser`. The person's starts
  with the arguments given and nothing more. Edge does not read
  `BREAKPAD_DUMP_LOCATION`, so a thread's Edge writes its crash reports to
  `~/.config/microsoft-edge/Crash Reports`, beside the person's.
- A thread may name another profile for any of these browsers with
  `--user-data-dir=FOLDER`. The start scripts refuse any other spelling, a
  folder the browser could not write, and the person's own or the Agent's
  saved one, by that name or through a link. They also refuse a thread's own
  folder that is a link. Chrome answers most of those by
  opening the person's profile
  ([`desktop/thread-profile.sh`](desktop/thread-profile.sh)).
- Zen's launcher entry runs [`/usr/local/lib/crowbaros/start/zen`](desktop/zen-start)
  through the script its recipe puts beside the AppImage. The person's
  arguments pass through unchanged. For a thread, Zen keeps its profile
  and its list of profiles under `~/.local/state/crowbaros/threads/<thread>/zen`.
  The start program gives Zen the full profile path with `--profile`, so a
  second link can open in the same thread's running Zen. It refuses arguments
  that choose or manage profiles or disable that handoff. An earlier install
  gets the script when Zen next updates or is installed again.
- The Agent's Google Chrome windows, a thread's and the one below, have the
  app ID `google-chrome-agent`. The shell names them Google Chrome for the
  Agent, and a click on Google Chrome never goes to one. Their crash reports,
  and those of a thread's Chromium, go beside their own profiles through
  `BREAKPAD_DUMP_LOCATION`, since each browser writes those to the person's
  folder whatever profile it runs. The person's own profile is never read,
  copied or changed. Every Chrome in a home shares the certificate store in
  `~/.local/share/pki/nssdb`, so a client certificate the person imported may
  be offered in the Agent's too.
- **Sign in for the Agent**, an action on Google Chrome's launcher entry,
  opens a Chrome kept for the Agent in
  `~/.local/state/crowbaros/agent-browser/google-chrome`. When the person has
  closed every window of it, its cookies and site storage are saved and a
  notification says so. Any thread that opens Google Chrome for the first time
  after that starts with a copy, so every thread can use those sign-ins.
  Passwords, history, extensions and Chrome sync are not copied, and nothing
  returns from a thread. Cookies that end with the browser session are not
  kept, and a site may still ask a thread to sign in. The copy is limited to
  512 MiB; past that, the one saved before stays.
  Signing in again while it is being saved or cleared waits up to 90 seconds.
  In that folder, `run.lock` is held from a sign-in's start until its save
  ends, `work.lock` while something is saved, cleared or about to start, and
  `lock` while the saved copy is read or replaced. A start holding `work.lock`
  only tries `run.lock` and never waits for it, so a save can wait for
  `work.lock` while it holds `run.lock`.
  When Chrome restarts itself, the save waits for the new one to close. A new
  one that takes more than two seconds to start can miss that save, and its
  changes are saved after the next Sign in for the Agent.
- **Clear the Agent's sign-ins** asks in a terminal window
  first. It then deletes the Agent's Chrome, bookmarks
  and history included, and the saved copy. A thread that already copied the
  sign-ins keeps them until it is deleted. A site's own list of signed-in
  devices, where it has one, can end those sooner. Removing Google Chrome
  leaves the saved sign-ins, and says where they are and how to delete them.
- A thread is refused both actions, by its `CROWBAR_THREAD_ID` and its control
  group. That guards the normal route and is not a boundary: a thread runs as
  the person's account, so its processes can read and write those files.
  That a copied cookie opens with a real keyring is not yet proven. It was
  tested only with Chrome's own basic password store.
- Base also installs a built-in Chromium/Chrome `Quote` extension
  ([`desktop/chromium-quote/`](desktop/chromium-quote/)) packed as a CRX3 by
  [`host/pack-crx3.py`](host/pack-crx3.py) into
  `/usr/share/crowbaros/chromium-quote/` with a fresh ephemeral P-256 signing
  key per image build (no private key is committed to the repository, so each
  rebuilt image updates the matching extension ID across the policy and native
  host manifests together). It is force-installed via managed policy at
  `/etc/chromium/policies/managed/crowbaros-quote.json` and
  `/etc/opt/chrome/policies/managed/crowbaros-quote.json`, and paired with
  native messaging host manifests at
  `/etc/chromium/native-messaging-hosts/com.crowbaros.quote.json` and
  `/etc/opt/chrome/native-messaging-hosts/com.crowbaros.quote.json` that run
  `/usr/local/lib/crowbaros/crowbar-quote-native-host`
  (`crowbar quote --native-messaging`). Its `Quote` menu item carries the
  CrowbarOS app icon, rendered into `desktop/chromium-quote/icons/` from
  `docs/branding/crowbaros-brand-kit/logos/svg/crowbaros-app-icon.svg`.
  Right-clicking a text selection, a mixed text+image selection (up to 6
  rendered `<img>` elements), or an image sends
  the quote with exact page URL and title to the shell's `/run/crowbar-quote/socket`,
  where the shell enriches it with the active browser window's Fulcrum
  `window_id` and `workspace`. Because managed policies apply system-wide,
  per-thread Chromium profiles inherit the extension too; quotes still require
  the person to confirm and send them from the floating Quote popover.
- The person's notification service, `crowbar-notify`
  ([`notify/`](notify/README.md)), is not a runit service: the person's bus
  starts it, as them, the first time an app asks for
  `org.freedesktop.Notifications`
  (`desktop/org.freedesktop.Notifications.service`). It passes each
  notification to the shell at `/run/crowbar-notify/socket`, in a directory
  the shell's service makes the shell's and the person's group's alone, and
  the shell takes the person's UID alone there. `notify-send`, from
  `libnotify`, sends one from a terminal.
- The person's account is in `wheel`, so `sudo` takes their password, and no
  rule takes none (`desktop/sudoers`): no program running as the person
  restarts, powers off, or sleeps the machine without an ask. On the desktop,
  Quick Settings and `crowbar power restart`, `power off`, and `power sleep`
  go to the root helper behind Fulcrum's ask, and at a console or over SSH
  the same `crowbar` commands take the person's password. There, `reboot`
  and `poweroff` in `/usr/local/bin` run Void's own through `sudo`, which
  takes it too.
- YOLO mode is the one exception.
  While the person has it on, the root helper keeps
  `/etc/sudoers.d/90-crowbaros-yolo`, root's and `0440`, which gives them
  `sudo` with no password, until the deadline they picked (sudo's own
  `NOTAFTER`) or until they turn it off. Base ships no such rule, and a boot
  removes a timed one before any service starts
  (`system/05-crowbar-yolo.sh`, a runit core service).
- `crowbar-ctrl-alt-del` is a root service. The
  compositor reads the keyboard itself, so the kernel never sees
  Ctrl+Alt+Del. The compositor says it at a socket only its group may reach,
  and the service, which takes the compositor's UID alone, sends init the
  SIGINT the kernel would. runit runs `/etc/runit/ctrlaltdel` and reboots, as
  from a console, even while the desktop is locked.
- `crowbar-unlock` is a root service. The compositor
  starts locked and listens for it at a socket only root may use. If the
  sign-in card is hidden, press Enter to show it before typing the password.
  The shell sends the password to the helper, which checks it against the
  account with UID 1003 in `/etc/shadow` and only then tells the compositor
  to unlock. zzz's suspend hook locks the desktop through the same helper.
  It also checks the password for an [identity check](#identity-checks), and
  tells the compositor which apps [only the person
  uses](../compositor/README.md#apps-only-the-person-uses).
- `crowbar-root-helper` is a root service.
  It listens on `/run/crowbar-root-helper/socket` in a `0750`
  `root:<person_group>` directory, accepts only the person's UID (`1003`) via
  `SO_PEERCRED` (refusing `crowbar-shell`, root, and every other account),
  attributes callers to a Lever thread or the person via their control group,
  and serves read-only root queries (`snapshots list`, `system-copy applied`,
  `system-files installed`,
  `status`) with no ask.
  Software, power (`power restart`, `power off`, `power sleep`), snapshot
  (`snapshots create`, `snapshots restore`), and service (`services start`,
  `services stop`, `services restart`, `services enable`, `services disable`) acts,
  `diagnostics core`, which
  copies a core to the person, `system-copy apply` and `system-copy undo`, which
  change files under `/etc`, `system-files install` and `system-files remove`, which
  change an app's folder under `/opt`, and a thread's explicit commands, run only on
  the person's yes at Fulcrum's ask, as `time-zone set` does for a thread.
  The person's own `time-zone set` on the desktop needs none. Its `services stop`,
  `services restart` and `services disable` refuse a service Base keeps up: the desktop's own and
  what they stand on, listed in
  [its README](helpers/README.md#the-services-base-keeps-up). The person's own
  act from a text console or over SSH, as the caller's login user ID shows,
  or with Fulcrum away, takes their password at the terminal instead, checked
  against `/etc/shadow`, three tries at most; a thread's never does
  ([its README](helpers/README.md#the-root-helper-crowbar-root-helper)).
  While YOLO mode's rule says it is on, that act takes no password. The root
  helper writes and removes the rule, and holds a connection open to
  Fulcrum's ask socket so the two agree on YOLO mode.
- The person's secret store is `gnome-keyring`, with `libsecret` and its
  `secret-tool`,
  so an app keeps a sign-in without writing it in plain text. Its login
  keyring takes the person's password, so they meet no second prompt. Once
  the unlock helper has answered the lock screen, it gives the password that
  matched to `gnome-keyring-daemon --replace --unlock`, run as the person in
  the apps' environment, on its standard input alone, and then clears its
  own copy. It does that on a thread of its own, one at a time, so a slow
  keyring never keeps it from answering the next unlock; an unlock that
  comes while the keyring is still being unlocked leaves it to the one
  before.
  That daemon unlocks the login keyring, or makes it the first time, and
  takes the place of any the session bus started on demand. Before the first
  unlock, there is no keyring to read. Locking the desktop leaves the keyring
  unlocked, so a thread working unseen keeps its secrets. Base's `passwd`
  takes `pam_gnome_keyring`, so a new password reaches the keyring too. If
  the two passwords ever differ, the desktop still unlocks, and the helper
  logs that the keyring stayed locked.
- Apps are told the desktop is `CrowbarOS:GNOME` in `XDG_CURRENT_DESKTOP`.
  Electron picks its password store by the first desktop it knows there, and
  knows `GNOME` but not `CrowbarOS`. So an Electron app that names no store
  with `--password-store` keeps its key in the person's keyring through
  `libsecret`, as one that names `gnome-libsecret` does, rather than using its
  basic store, which reports encryption unavailable. The shell and `crowbar
  apps` match an entry's `OnlyShowIn` and `NotShowIn` against `CrowbarOS`
  alone, with `crowbar-actions`, and do not read the list.

Apps reach the compositor at one ordinary Wayland socket, in a directory only
the compositor and the person's group may enter, and the compositor takes only
the person's UID there. The launcher links it into the person's runtime
directory, `/run/user/1003`, as `wayland-0`, the `WAYLAND_DISPLAY` every app
gets, so any Wayland app from Void runs as it is. Base's `/etc/xdg/foot/foot.ini`
binds `Control+Print` to `pipe-visible` and `Control+Shift+Print` to
`pipe-scrollback`, each invoking `/usr/local/bin/crowbar-foot-pipe` (`crowbar-lever foot-pipe`)
so the Agent can read a shared `foot` window's visible screen or scrollback as
plain text. Apps and the shell share one
clipboard, and a new window takes the keyboard, as on any desktop. The shell reads saved appearance
through a read-only request to the launcher, and Studio Settings keeps its
preferences in the person's home. The shell skips the
[wallpaper fade](../apps/shell/README.md#wallpaper-transitions) when reduced
motion or high contrast is on.
Fulcrum has no window animations.

Interactive Bash sessions use Starship in desktop terminals. The prompt shows the
current directory, Git branch and status, and a cyan `❯` that turns into `✗`
after a failed command. Edit `~/.config/starship.toml` to customize it.
The [Omarchy prompt](https://github.com/basecamp/omarchy/blob/master/config/starship.toml)
uses [the MIT license](desktop/starship.LICENSE). CrowbarOS uses `!` for
modified files and `=` for conflicts so the status works without a Nerd Font.
Linux text consoles and shells without Starship keep Void’s Bash prompt.

Foot remains the default terminal. Install the community Ghostty AppImage
with `crowbar vendor-apps install ghostty`, then choose Ghostty in Studio
Settings to use it for Super+Enter. The recipe checks the download against
GitHub's SHA-256 digest. Base ships the recipe and a starter configuration
in `~/.config/ghostty/config` that both Void's Ghostty 1.1.3 and the
Ghostty 1.4 AppImage read. The AppImage also reads `config.ghostty` in
the same folder for SSH environment integration and the epoll backend.
When creating the home directory, Base skips both files if the system skeleton supplies either one.

The starter configuration prefers JetBrainsMono Nerd Font and falls back to the IBM Plex Mono that
Base ships. The configuration includes `../crowbaros/ghostty.conf`, which
starts with Nullkeel Dark and follows the desktop theme.
At a text size other than 13 px it also scales the `font-size` this
configuration sets, and the running app reloads it.
Remove the `config-file` line to choose colors and font size independently.

Ghostty leaves the titlebar to Fulcrum with `gtk-titlebar = false`.
It runs in single-instance mode so the appearance actions can ask the
running app to reload over the session bus. A standalone instance such as
`ghostty -e` can pick up the colors with Ctrl+Shift+Comma.

## Nearby transfers

runit starts [`crowbar-transfer`](transfer/) through
[`desktop/transfer-run`](desktop/transfer-run). The script drops to the
person's account and runs `crowbar-launcher as-app` to supply their home
and session bus. The service listens on a private
[`/run/user/<uid>/crowbar-transfer/socket`](../libs/crowbar-protocol/README.md)
even with discovery off, the default. With discovery on it joins LocalSend's
IPv4 multicast group at `224.0.0.167:53317` over UDP and serves HTTPS on
TCP port 53317. [`crowbar transfer set`](../libs/crowbar-actions/README.md#nearby-transfers)
opens or closes those listeners without a restart. Turning discovery off
also clears nearby devices and cancels LocalSend transfers.
When the service starts before the network is ready, it keeps the saved
choice and retries multicast as the connection comes up. Registration
can add a device to the nearby list without granting it trust.
The service allows two sends at a time, independently of incoming
transfers. Up to eight incoming offers can await review, with at most
two from the same address. Verified trusted transfers bypass this queue.

The person can also start [Browser Drop](../libs/crowbar-transfer/src/browser/)
in Transfer. This starts an independent HTTP listener on the selected
interface and an ephemeral port. The private link grants access to anyone
who has it over unencrypted HTTP. Use a trusted network. The listener
stops on request, when the owning connection closes or after five idle
minutes. Browser Drop never starts at boot.

The hostname and `~/Downloads` supply the initial name and destination.
The service saves schema 1 settings and trusted device fingerprints in
`$XDG_CONFIG_HOME/crowbaros/transfer.json`. Its self-signed certificate and
key live together in `$XDG_STATE_HOME/crowbaros/transfer/identity.json`.
Both files are private to the person (mode `0600`). The default roots are
`~/.config` and `~/.local/state`.

For an incoming request, only a TLS client that proves possession of a
trusted certificate's key can skip review. The service sends a plain
completion notification through `crowbar-notify` on the person's bus.
Other requests wait up to two minutes for approval. The service asks the
launcher for [Transfer](../apps/transfer/README.md), which brings an open
window forward or starts one to review the request. The person can accept,
decline or trust a verified sender when accepting. The app and Quick
Settings share the discovery setting. Only availability and discoverability
cross the launcher socket to the shell.

The [LocalSend engine](../libs/crowbar-transfer/) checks each relative path
and refuses symbolic links. It streams each file to a private `.partial`
beside the destination. It checks the declared length and any supplied
SHA-256 before publishing the file, choosing a free suffix on collision.
The service keeps up to 64 recent receipts and 64 outgoing results in
memory, bounded by the socket reply size. The only workspace crates allowed to name `ureq` are this
engine, for certificate-pinned LocalSend registration, and
`crowbar-vendor-apps`, for installer downloads. Only the service links
the LocalSend engine.

## Screen recording

runit starts [`crowbar-recorder`](recorder/) through
[`desktop/recorder-run`](desktop/recorder-run), as the person in the apps'
environment, as it starts Transfer. It records one display, window or region at
a time, with desktop sound, the microphone and the camera where they are
wanted, to
`~/Videos/Recordings`. It listens on
`/run/crowbar-recorder/surface` for the shell and on
[`/run/user/<uid>/crowbar-recorder/socket`](../libs/crowbar-protocol/README.md)
for the person's programs, such as
[`crowbar record`](../libs/crowbar-actions/README.md#screen-recording). It
refuses every caller in a thread's control group, and every program that the
session bus started, which may be a thread's. From Lever it takes a
recording [for a thread](../docs/architecture.md#recording-for-a-thread),
which it makes only as Fulcrum grants it, for ten minutes at most, into
`recordings/` in that thread's folder of `--thread-files`
(`~/.local/state/crowbaros/threads`), where Lever deletes it with the thread.
Such a recording cannot be paused, and its microphone is the one Fulcrum
named: if PipeWire has none with that serial, name and description, nothing is
recorded. No notification says that it was saved, since its thread shows it.
The recorder names its file as it begins. A start by the person ends it: the
recorder saves it, for up to ten seconds, and then starts theirs.

Pictures come from Fulcrum's `/run/crowbar-trusted/recorder/wayland`, which
serves the recorder alone. The folder belongs to the group `crowbar-recorder`,
which has no member: `recorder-run` gives it to the service, so no other
program of the person's can open the socket. FFmpeg inherits it, so the script
also keeps the person's own folders out of the service's `PATH` and gives it an
empty `HOME`, `/var/empty`. A machine from an image without the group gets it
from `crowbar_dev.py apply`. Until then nothing can record and the rest of the
desktop is unaffected. The video is H.264 High in BT.709 at a constant 60
frames a second, at most 3840x2160, or 2160x3840 when it is taller than wide.
On an NVIDIA GPU a picture stays in the GPU's memory from Fulcrum to NVENC, and
FFmpeg only writes the file. On any other, the service gives FFmpeg each
picture as NV12, to encode with VA-API or with x264 on the CPU. A way that
fails while nothing in the file plays gives way to the next, even once the
recording has started, and so does one that took five seconds of video and
wrote nothing that plays. The last one left is kept. With the next one the
clock starts again and only what came before is missing. A start is answered
within 30 seconds. When nothing on the screen changes, the last picture is
repeated. A window that changes size is fitted inside the size it started at,
with black around it.

An encoder that falls behind loses pictures first. One that cannot write
60 frames a second even so may be two seconds behind. It then shows fewer
pictures, each still where it was captured, so that it keeps step with the
sound. The sound waits with it. Past two seconds what is owed is cut from both,
which makes the video that much shorter. The log gives the pictures captured,
repeated and dropped and the frames cut for each recording.

Sound comes from `pw-record`, one process for each source, which PipeWire
shows as `crowbar-recorder-desktop` and `crowbar-recorder-microphone`. The
recorder mixes them at 48 kHz, bends peaks below full scale and hands FFmpeg
one stereo track, encoded as AAC at 192 kbit/s. The first tenth of a second is
silent, because FFmpeg writes the head of the file only once it has that much
sound. A source that ends, or gives nothing for five seconds, is lost: a
notification says which, and the recording goes on. Desktop sound is looked
for again every two seconds. The microphone is not, so that no other one takes
its place unasked. It is the one that was the default when it was turned on,
by its name, also after a pause. PipeWire names no default for a moment when it
chooses again, so there is none only once it has named none for half a second.
Each is opened once the recording has started, since nothing shows it before. A
recording that was never to have sound has no sound track, or a silent one if the
recorder was interrupted.

A camera is read through an `ffmpeg` of its own from its node in `/dev`. The
nodes belong to the group `video`, which no login has and `recorder-run` gives
the service, so no other program of the person's can open one. The group keeps
the camera's nodes from those programs, and nothing more: one that may trace the
recorder or its `ffmpeg`, as programs of one account may trace each other, could
read the frames there. The frames come from `ffmpeg` on a socket, since a pipe
could be opened through `/proc` with no tracing. The recorder lists what
`/sys/class/video4linux` and udev call a camera and opens none to do so. It asks
for compressed frames of 1280 by 720 at 30 a second, and of a camera that has
none for plain ones near 640 by 480. A camera that MIPI and not USB connects
gives frames only through `libcamera`, which the recorder does not use. A camera
with no serial number counts as another one each time it is plugged in. One that
another program has, that ends, or that gives nothing for three seconds, or for
eight when it is opened, is lost. A notification says which, and the recording
goes on. It is not tried again unasked.

A recording ends when it is stopped, the desktop locks, its window closes, its
display goes away, the disk runs low or something fails. The frames still owed
get four seconds, and the rest are cut. An encoder that stopped reading gets
four more to close the file. Each ending saves what there is. The shell's card
says why it ended and offers the file. A notification says where the file is
when no shell follows the recorder, and why when nothing was saved. Recording needs 1 GiB free to start and stops
below 512 MiB. FFmpeg writes a private fragmented MP4 as it goes, so the file
plays up to its last half second or so if the recorder is killed. A recording
that ends in the ordinary way is rewritten with its index first, without
encoding the picture again. Its sound is made evenly loud, with its peaks 2 dB
below full scale, or copied when that fails. If the rewrite fails or the disk has no room for a second copy, the
fragmented file is kept.

The service's next run gives a name to a file left by a recorder that was
killed. It does the same for one that could not be given its name, which stays
hidden in the folder until then. Only a file with nothing to play is removed.
When runit stops the service, the recording is saved within 5.5 seconds, and
one of more than 64 MiB is not rewritten. Before a suspend,
[`zzz-lock`](desktop/zzz-lock) locks the desktop, which ends a recording, and
waits up to five seconds for it to be saved.

Each socket has 32 places of its own, and 16 programs can follow the recorder
through each. A caller has two seconds to send its
request. A thread is refused before it sends one and takes no place, so nothing
on the person's socket keeps the shell from stopping a recording.

## Clock and time zone

[chrony](https://chrony-project.org/) keeps the clock right. It is Void's
package and runit service (`chronyd`) with its default configuration, so it
asks the servers of `pool.ntp.org`. It sets a clock that is more than a second
off in its first three updates after it starts, and after that corrects it
gradually. After a suspend [`zzz-clock`](desktop/zzz-clock) starts it again, so
a clock that went wrong while the machine slept is set as at boot. The hook
does not wait for it. The hardware clock stays on UTC.

The time zone is the link at `/etc/localtime`. The image ships it at UTC. The
person changes it in Studio Settings under **Date & Time**, with **Time Zone**
in the launcher, or with `crowbar time-zone set Europe/Paris`. Only the
[root helper](helpers/README.md) writes the link. An open program follows a
new zone the next time it draws a time. A program that reads the zone once,
at its start, shows the old one until it is started again.

The link is part of the system, so going back to a snapshot brings back the
zone of that time.

`crowbar clock status` says whether the clock follows a time server that still
answers, and when one last set or confirmed it. `crowbar time-zone get` and `crowbar time-zone
list` read the zone and the ones to choose from.

## The update check

runit starts [`crowbar-vendor-updates`](vendor-updates/) through
[`desktop/vendor-updates-run`](desktop/vendor-updates-run), as the person in
the apps' environment, as it starts Transfer. Every 6 hours it runs
`crowbar software check --json`, which reads Void's index and looks up the
latest release of each installed vendor app whose recipe says
`updates_itself = false`. It downloads and installs nothing, and it sends no
notification: what it finds is kept in
[`ready.json`](../libs/crowbar-actions/README.md#updating-everything), from which
the bar shows [an icon](../apps/shell/README.md#how-it-behaves-on-the-desktop) while
anything waits.

The service looks at its schedule once a minute against the wall clock, so a
check that came due while the machine slept or was off runs soon after it wakes
or the person logs in. It also runs soon after the machine starts, since that may
be on a snapshot from before an update. A look by Software or at a terminal
counts as well. A check that reached neither Void nor a vendor shows nothing new
and is tried again after 1 minute, then 2, 4 and 8, and every 15 minutes after
that. When only one side answered, what it has is kept, and the wait goes on
doubling up to 6 hours, since each check fetches Void's whole index. A look by the
person that reached both sides ends these waits, and the next check is 6 hours
after it. When the machine's default routes change, as when the network is back, a
check that failed is tried again early: a minute after it the first time, and
twice as long after it each further time, so that a route that comes and goes adds
few checks. The waits count from the end of a check, and two checks are always at
least a minute apart. A check made more than 15 minutes late, as after the machine
slept, starts the waits again at 1 minute if it fails. A check that takes over 5
minutes is ended with the XBPS it runs. While an update of everything runs, no check is made.

The service also watches XBPS's package database, and the install record and the
person's own recipe of each app with an update ready. When a package is no
longer at the version it was found at, an app was installed again or removed, or
its own recipe was saved, that update is taken out within seconds, with no other check, whichever program made the change. An
update made while the service was stopped is taken out when it starts, before it
looks again.

## Identity checks

An app such as 1Password asks the system whether the person is at the machine
before it unlocks. Linux apps ask that of polkit, on the system bus. Base has
no polkit, so [`crowbar-identity`](identity/) holds its name,
`org.freedesktop.PolicyKit1`, and answers for the actions listed in
[`crowbar_ipc::identity_check`](../libs/crowbar-ipc/src/identity_check.rs)
alone. Each belongs to one program of an app whose
[system files](helpers/README.md#system-files) root puts in place. Today they are 1Password's three: to
unlock, to let its command line in, and to use an SSH key.

```text
1Password ──system bus──► crowbar-identity ──► crowbar-unlock ──► Fulcrum's card
                          an account of        root           ◄── the password
                          its own
```

- `crowbar-identity` runs as the account `crowbar-identity`, with no other rights.
  It hears only a connection of the person's that asks about the process it belongs to.
  Whether an app is there it asks `crowbar-unlock`, and offers an action only while it is.
  It never sees a password.
- `crowbar-unlock` listens for that account at `/run/crowbar-identity/socket`. It
  reads which program the asking process runs. That has to be the one the root helper's
  record says is in place for the app, here `/opt/1Password/1password`, as root put it
  there. An app with no record, or whose files root is changing, gets no card. Then it
  has [Fulcrum ask for the person's password](../compositor/README.md#identity-checks)
  and checks it as the lock screen's is checked, with the same pause after a wrong
  one and one attempt at a time over both. Before it says yes, it looks once more: the
  record still has to have that same file in place, and the same process has to live
  and still run it. It answers yes or no and
  unlocks nothing.
- After a card that ended without the right password, whoever ended it, `crowbar-unlock`
  refuses every check for 5 seconds. When another card ends so within a minute of that
  pause, the next pause is twice as long, to a minute at most. So no program can keep
  the person from their desktop with cards. The right password sets it back.
- The answer goes back to the app. The root helper never hears of it.

A check gives no right on the machine. Every other action is refused, whoever
asks, so `pkexec` always answers "Not authorized". If the person installs Void's
`polkit`, its `polkitd` cannot take the name while the service runs.

**What a yes says, and what it does not.** A yes says that the person typed their
password, and that the process that asked ran the real app when the card opened and
still did when the password was right. It is no proof against another program of the
person's, since their programs are not separated from each other. One can start the
real app and have it ask. It can hold the bus connection of a process that then became
the real app, and so choose the words on the card and read the answer: the bus and the
kernel name the process that connected, not the one that sends. And a process can
become another program right after the last look. So the card shows those words as the
request's and not as the app's, and a yes grants nothing on the machine.

An app that was replaced by an update while it ran is refused until it is started
again. The service answers polkit's `EnumerateActions` and `CheckAuthorization`
and no other call, so a check that an app wants to withdraw stays until the
person cancels it or the app ends.

**The system bus's folder.** Void gives `/run/dbus` to the bus's own account, and
1Password trusts the system bus only in a folder that is root's.
[`system/05-crowbar-system-bus.sh`](system/05-crowbar-system-bus.sh), a runit core
service, makes it root's before the bus starts.

The service's log is `/var/log/crowbar-identity`. The unlock helper's says which
action was asked for and how it ended.

## Time zone suggestions

runit starts [`crowbar-zone-suggestions`](zone-suggestions/) through
[`desktop/zone-suggestions-run`](desktop/zone-suggestions-run), as the person
in the apps' environment. When the machine joins a network whose clocks show
another time, it sends one notification, such as "Switch to Paris time?",
with both times in the person's
[time format](../libs/crowbar-actions/README.md#time-format), **Switch** and
**Keep**.

- **Switch** changes the time zone through `time-zone set`, if the machine is
  still on that network and its time zone has not changed since. Otherwise a
  card says why nothing changed.
- **Keep** is remembered for that network and that pair of time zones.
- A card that times out or is clicked away changes nothing. It comes back
  once the machine has been on another network, or the service starts again.
  A card dropped unseen, as while the screen is locked or when the shell or
  the notification service starts again, is sent again after 1 minute, then
  twice as long each time, up to 15 minutes. Each network has a wait of its
  own, which starts afresh once another network has been joined.

**What leaves the machine.** One HTTPS request to `https://ipapi.co/timezone/`
for each new network, with no key and a plain `curl` user agent. The service
sees the machine's public address. Its answer is used only if it is a time
zone in `/usr/share/zoneinfo`. A lookup that fails is tried again after 5
minutes, then twice as long each time, up to a day.

**Turning it off.** `crowbar zone-suggestions set off` stops a lookup under
way and makes no more. The setting is
`~/.config/crowbaros/zone-suggestions.json`, and one that cannot be read
counts as off. An image with the lab account ships with suggestions off, so
no check calls the service.

**What counts as a new network.** The service follows the kernel's route
and link changes and waits until they have been still for 5 seconds, or for a minute
at most. It asks the kernel which link and gateway would carry traffic to the
internet. A gateway on Ethernet or Wi-Fi, or a bridge, VLAN or bond over them,
is a network. A VPN, a tunnel or a mobile modem is not, for IPv4 or IPv6
traffic, and gets no lookup. An IPsec VPN with no link of its own is not
recognised, so the network under it is looked up from the VPN's public
address. A network with no IPv4 gateway gets no suggestion.

**What is kept.** `$XDG_STATE_HOME/crowbaros/zone-networks.json` (mode `0600`,
default root `~/.local/state`) holds up to 64 networks. Each is a hash of the
gateway's address and link address, salted for this machine, with its time
zone and the choices to keep. The file has no address or network name. While
a network has no time zone yet, it has when the lookup may next be tried, from
which the last try follows. The service's log, `/var/log/crowbar-zone-suggestions`,
dates each lookup without naming the network. The network joined longest ago
goes first when there are more than 64. A phone's hotspot that keeps its gateway while it travels counts as
the network it was first, so it keeps the zone found there. Deleting the file
and restarting the service forgets every network.

## Offline spelling

The person and lab images each carry one read-only copy of the standard
US English Hunspell dictionary in `/usr/share/crowbaros/spelling/`.
The image build fetches
`en_US.aff`, `en_US.dic` and `README_en_US.txt` from the same
[LibreOffice dictionaries](https://github.com/LibreOffice/dictionaries) revision
(`spelling_revision` in [config.json](config.json)). Each download and
cache hit must match [SHA256SUMS](desktop/spelling/SHA256SUMS). Image
assembly checks the installed bytes again, including the separate
[CrowbarOS names](desktop/spelling/crowbaros.txt). This list contains
only reviewed project vocabulary. Personal words stay out of the image.

The upstream files ship unchanged. The dictionary-specific notice
`README_en_US.txt`, also linked under `/usr/share/licenses/crowbaros/`,
covers SCOWL 2020.12.07 (size 60), its component word lists and the
Ispell-derived affixes. Redistribution requires keeping the copyrights,
permissions, conditions and disclaimers with the data and documentation.
Mark any changes to the affixes and respect the limits on endorsement.
Keep the complete notice with every copy.

To refresh, review one upstream commit, including its US English notice.
Download those three files together from its `en/` directory. Compare
their Git blob IDs with the commit, run
`sha256sum en_US.aff en_US.dic README_en_US.txt` there and
`sha256sum crowbaros.txt` in `base/desktop/spelling/`. Update the revision
and four checksums together. Repeat the
[engine checks](../docs/development/spelling-plan.md#dictionary-qualification)
on that pair, run the
[pinned dictionary test](../docs/development/spelling-plan.md#verifying-a-dictionary-refresh)
and run `python3 -m unittest discover -s base`.

## Offline appearance

The top-bar palette button and Theme Studio offer [46 choices in 17 families](../docs/appearance/collection.md#offline-installation).
Base installs the palettes, wallpaper files and notices alongside the
local fonts and shell assets. The default is Nullkeel Dark with Signal Feather.

When the chosen face lacks a character, the desktop can draw it from
the installed DejaVu and Noto fonts. This includes Chinese, Japanese,
Korean, Devanagari and Thai text in the Agent drawer. The boot check
looks up sample characters in the regular and bold faces. The desktop
uses separate faces so emphasis survives a change of script.

For menus that read desktop entries, Base installs [scalable app icons](desktop/icons/)
in the hicolor theme. These use the same Outline drawings as the shell
on a fixed Nullkeel tile. The shell draws the person's chosen treatment
from the [shared catalog](../libs/crowbar-ui/assets/icons/README.md).

## The portal

Apps written for a Linux desktop ask `xdg-desktop-portal` how the desktop
looks, and ask it for a file picker.
Base carries the portal and two backends for it. The person's session bus
starts each, as the person and in the apps' environment, when an app first
asks.

- GTK's backend, `xdg-desktop-portal-gtk`, chooses an app when another
  asks the portal to open a link or a file, as the
  portal offers that, `OpenURI`, only with a backend that chooses one.
- Ours, `crowbar-portal` ([`portal/`](portal/README.md)), answers how the
  desktop looks and serves the file chooser. It starts Files for Open,
  Attach and single-file saves, including Wayland parents. Open can return
  several selections. It passes multi-file saves, a preset `current_file`,
  filters, extra choices, nonmodal dialogs and other parent types to GTK.
  It reports the saved colour scheme, High contrast preference and text
  size.
  The colour scheme is the tone of the applied theme, dark or light, and the
  default is Nullkeel Dark with no contrast preference. It subscribes to the
  saved appearance and tells apps which keys change. Apps that follow the
  portal can update without restarting.
- `crowbaros-portals.conf`, in `/usr/share/xdg-desktop-portal`, says which
  backend serves what. The portal finds it by the first of the desktop's
  names in `XDG_CURRENT_DESKTOP`, `CrowbarOS`, in lower case, before it
  looks for one by the second, `GNOME`. It names ours for
  settings and file pickers, and GTK's for choosing an app, with no default.
  No other portal that needs a backend has one, so the portal does not offer
  printing, notifications, or adding launcher entries, and GTK's backend asks
  no yes-or-no questions for apps. With a default, the portal would ask it
  for settings as well, and GTK's would report GNOME's, which nothing in
  CrowbarOS sets. So settings come from ours alone.

GTK 3 does not follow the portal's colour scheme, so its fallback dialogs draw by GTK's
own dark preference, `gtk-application-prefer-dark-theme`. Base's
`/etc/gtk-3.0/settings.ini` sets it dark, as nothing saved is Nullkeel Dark.
Each save that applies a theme, wherever the person makes it, writes it to the
person's `gtk-3.0/settings.ini`: dark for a dark theme and light for a light
one. A `settings.ini` that is a link, is not a regular file, cannot
be read, is over 256 KiB, or is not UTF-8 is the person's own and is left as it
is. GTK reads the file when it starts, so a change reaches those dialogs when
GTK's backend next starts.

To attach a dialog to the window of the app that
asked, Files and GTK's backend use Fulcrum's `xdg-foreign`. A dialog opens
over its parent on the same workspace and stays above it. The lab's portal
scenario asks with no parent window, so it does not show the attachment.

## The person's account

Each image has one person's account, with UID 1003, a home in `/home`, and
`bash` as its login shell. Its password unlocks the desktop and logs in on the
consoles. SSH takes keys only, never a password: root's and the person's
account take the build's key, `.lab/base/id_ed25519`, and the person's account
takes the keys the account file lists as well.

`build` reads the account from `base/account.json`, which git ignores:

```json
{"name": "jim", "password_hash": "<what openssl passwd -6 prints>", "full_name": "Jim Martin",
 "ssh_keys": ["ssh-ed25519 AAAA... jim@laptop"]}
```

- `name`: a lowercase account name of up to 32 characters, starting with a
  letter or `_`. Not a name starting with `crowbar-`, and not a user or group
  the image already has, such as `root` or `sshd`.
- `password_hash`: the whole crypt hash, never the password itself. Print one
  with `openssl passwd -6`, which asks for the password twice.
- `full_name`: optional. The lock screen shows it in place of the name.
- `ssh_keys`: optional. Public keys that may log in as this account over SSH,
  each one line as its `.pub` file holds it, with no options before the key's
  type.

The build refuses a file with anything else in it, a hash cut short, or a value
that would break `/etc/passwd` or `/etc/shadow`, before it builds anything.

With no account file, `build` makes the lab account, `crowbar`, whose password
is `crowbar`. `build --lab-account` makes the lab account whatever the file
says. Base's check and the lab's checks build that way, so they type a
password they know. Either way the build prints a warning: that password is in
this repository, so such an image is for the lab alone.

`--lab-account` also adds `squashfs-tools` and the Python, GTK, and Qt
libraries the lab's checks use (`lab_packages` in [`config.json`](config.json)),
the lab's Python stub Model
(`/usr/local/lib/crowbar-lab/stub-model.py`), the pinned AppImage runtime
(`/usr/local/lib/crowbar-lab/appimage-runtime`, `appimage_runtime_url` and its
SHA-256 in `config.json`), Fulcrum's test client
(`/usr/local/bin/crowbar-probe`), and Lever's tree driver
(`/usr/local/bin/crowbar-tree-driver`), which the checks use inside the guest.
The two programs are `LAB_PROGRAMS` in `image.py`. An image built without it
has none of them: each AppImage brings its own runtime, and nothing in the
desktop runs the probe or the tree driver. Every build makes both programs,
whichever image it is for, and leaves them at
`.lab/base/target/compositor/release/crowbar-probe` and
`.lab/base/target/release/crowbar-tree-driver`. Every image ships `python3` in Base's `packages`.

The checks write the same image, `.lab/base/base.raw`, that `build` writes. So
after a check, build again before you write the image to a disk. The build's
last line names the image's account.

## On a real machine

[`HARDWARE.md`](HARDWARE.md) says how to write the image to a disk, boot it
from the firmware's boot menu, and join Wi-Fi from a terminal.

- **Firmware and microcode.** `linux` brings Void's firmware for AMD, Intel,
  and NVIDIA GPUs and for network devices, and AMD's microcode; Base adds
  Intel's from the `nonfree` repository. dracut puts both vendors' microcode
  in the initramfs, where the kernel loads it first. The build reads the
  initramfs and stops if either is missing, as it does for NVIDIA's module.
- **The root grows to fill its disk.** On every boot, once the root is
  writable, `crowbar-grow-root` ([`system/grow-root`](system/grow-root))
  moves GPT's backup header to the disk's end, grows the root partition to
  meet it, and grows the Btrfs on it, all with the root mounted. When the root
  already fills its disk, it does nothing. It grows the root only when the
  root is the disk's last partition. The image's root partition is
  `root_gib` in `config.json`, 11 GiB. `mkfs.btrfs` can make the filesystem
  larger than that, so the build stops, naming both sizes, when it does not
  fit its partition ([`host/root-fits.sh`](host/root-fits.sh)). The version CI
  uses, 6.6.3, sizes the filesystem before it writes any file: what the files
  hold and a quarter more, and 32 KiB for each file and directory. The root
  can therefore reach the limit with gigabytes to spare, and many small files
  count for more than their contents.
- **Swap is compressed memory.** On every boot, before services start, a
  runit core service ([`system/04-crowbar-zram.sh`](system/04-crowbar-zram.sh))
  makes one zram device the smaller of half of RAM and 8 GiB, compressed with
  `lzo-rle` where the kernel offers it, and turns it on as swap at priority
  100 with `discard=pages`. There is no swap on disk. When it cannot, the
  boot warns and goes on without swap.
- **Wi-Fi** is `iwd`, which joins a network, while `dhcpcd` gets the address
  as it does for Ethernet. `iwctl` answers to root and the `netdev` group; the
  person's account is in `netdev`.

## Developing CrowbarOS on CrowbarOS

`base/crowbar_dev.py` prepares a running CrowbarOS machine to build CrowbarOS
natively and apply changes live without rebuilding or reflashing an image. It
reuses `base/host/install-desktop.sh`—the same script `base/host/image.sh`
calls—so live syncs and fresh disk images stay in lockstep.

```sh
base/crowbar_dev.py setup                  # install Void build, gallery and VM packages, pinned Rust, subuid/subgid, kvm group
base/crowbar_dev.py setup gallery          # install only the project gallery tools
base/crowbar_dev.py setup kani             # install the pinned verifier and its private Rust nightly
base/crowbar_dev.py apply shell            # build crowbaros-shell natively (release) and restart crowbar-shell
base/crowbar_dev.py apply --changed        # build and sync everything changed in git since the last sync
base/crowbar_dev.py apply --all            # full live sync: all binaries, assets, skills, services, system, packages
base/crowbar_dev.py nested                 # build and launch Fulcrum (--features nested) in a window on this desktop
base/crowbar_dev.py status                 # show overridden binaries, staged restarts, and service states
base/crowbar_dev.py revert shell           # restore the image's copy of crowbaros-shell (or --prev / --all)
base/crowbar_dev.py list                   # list programs, projects, and syncable layers
```

- **Unprivileged builds, single root Ask.** `setup` installs the pinned Rust
  toolchain from `config.json` (including `clippy` and `rustfmt`) and links
  its tools into `~/.local/bin`, so `cargo test`, `cargo clippy`, and
  `cargo fmt` work in interactive shells, SSH commands, and Lever threads.
  Cargo runs as the person's account, and only the final install and service
  restart elevate through Base's root helper
  (`/run/crowbar-root-helper/socket`), raising one Fulcrum Ask on the desktop
  (or falling back to `sudo` off-desktop).
- **Gallery hosts.** Both `setup` and `setup --no-vm` install the
  [gallery tools](../lab/void/README.md#prepare-a-gallery-host). On an existing
  development host, `setup gallery` leaves Rust, boot files and VM settings alone.
- **Optional proofs.** For [formal verification](../docs/development/formal-verification.md#tooling-and-setup),
  `setup kani` prepares the checkout and installs Kani beside the pinned Rust.
  It skips VM tooling and asks for the Void build packages only if `gcc` or
  `patch` is missing. Keep `~/.local/bin` first on `PATH`, as in a CrowbarOS
  session. Setup checks `cargo`, `cargo fmt` and `cargo clippy` with and without
  Cargo's own bin directory on `PATH`. It leaves rustup and its default alone.
- **Disruptive services stay safe by default.** Applying `compositor` or
  `launcher` installs the binary and stages the restart so open Wayland apps
  are not closed unexpectedly; pass `--restart-now` to restart immediately, or
  test Fulcrum changes non-disruptively first with `crowbar_dev.py nested` or
  `void_base.py boot --window`.
- **Turn-aware Lever self-restart.** When `apply lever` is invoked from inside
  a Lever thread, in `threads/<id>` or `threads/.projects/<project>/<id>`
  under `/crowbar-lever`, the new binary is staged and
  a detached root watchdog outside Lever's control group waits for that
  thread's active turn to finish (up to `--lever-timeout`, default 60s) before
  restarting `crowbar-lever`.
- **Three-layer rollback safety.** Every binary is checked with `ldd` and
  swapped atomically while keeping image originals (`orig/`) and previous
  copies (`prev/`) under `/var/lib/crowbar-dev`. Restarted runit services are
  monitored for crash loops and automatically rolled back to `prev/` on
  failure. Disruptive or system-wide syncs (`compositor`, `launcher`,
  `helpers`, `services`, `system`, `packages`) and `setup` take a Btrfs
  system snapshot before they change the system, and stop when they cannot.
  Through `crowbar-root-helper` the snapshot and the sync are one Ask. As root
  or through `sudo`, `crowbar-snapshots` asks for a `yes` at the terminal, so
  over SSH connect with `ssh -t`. Only `--no-snapshot` goes on without one.
- **System services match the image.** `SYSTEM_SERVICES` in
  [`host/install-desktop.sh`](host/install-desktop.sh) is the one list of
  system services, such as `chronyd`, for the image and for `apply services`
  and `apply --all`. An apply turns on a listed service only the first time a
  machine is offered it. `/var/lib/crowbaros/offered-services` records the
  offers, and the image starts it with every service it enables. To turn a
  service off for good, run `crowbar services disable <name>`, which removes its
  link in `/etc/runit/runsvdir/default`, or put a `down` file in its `/etc/sv`
  folder. An apply leaves both as they are and
  names each service whose link is gone. `crowbar services enable <name>` turns it back on.

  On a machine without the record, an apply takes every listed service but
  `chronyd` that is missing as turned off, so it never opens SSH or a serial
  login there. An image from before a service joined the list also lacks its
  link, such as `bluetoothd` in one from before 2026-11-25. The apply names it,
  and you link it by hand. `chronyd` is turned on once, even if its link was
  removed before the record began.

  This covers the system's services alone. An apply of `services` links all of
  the desktop's own `crowbar-*` services again, even one whose link was removed.
- **The time zone stays.** `apply system` and `apply --all` link
  `/etc/localtime` to UTC only when nothing is there, which programs already
  read as UTC. They keep any zone the person chose.

## Not yet

- The image has not booted a real machine. Nor has NVIDIA's driver drawn from
  it on an NVIDIA machine.
- Kernel updates in the guest. The boot menu's move to a new kernel is
  tested on a stand-in root, not by booting one. Void's GRUB hook also
  rewrites `/boot/grub/grub.cfg`, which the boot does not read: the GRUB
  image carries its own.
- The initramfs is dracut's generic one, about 200 MB.
- No installer.

## The service report

`crowbar-monitor-status` runs `sv status` as a runit service and atomically
publishes its bounded output every five seconds to the root-owned, readable
`/run/crowbar-monitor/services`. `crowbar services list` and `services show`
read it as the person, and refuse it when more than 20 seconds old; Monitor
lists services through them. Lever reads the same report for a thread's wait
on a service (`--services-report`). Runit's supervision directories and control
FIFOs retain their original permissions; this service accepts no requests
and cannot be used to start, stop, or signal a service. A service is started,
stopped, restarted, or turned on or off only through
`crowbar services start|stop|restart|enable|disable`,
which go to the root helper behind Fulcrum's ask. The person's
`socklog` group membership separately permits reading the existing system logs.
