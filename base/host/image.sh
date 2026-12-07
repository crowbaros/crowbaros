#!/bin/sh
# Turn the Void root into a bootable UEFI disk, inside `unshare -r --mount` so
# every file is recorded as owned by root, and no mount outlives the script.
#
#   p1  ESP, FAT32, label $ESP_LABEL: a standalone GRUB at \EFI\BOOT\BOOTX64.EFI,
#       the path any UEFI firmware boots with no boot entry
#   p2  Btrfs, label $ROOT_LABEL: the Void root; GRUB reads /boot/grub/grub.cfg here
#
# Inputs: ROOTFS WORK OUT (void_base.py moves the disk from there into place
# once this script has finished it) PUBKEY HOSTNAME ROOT_LABEL ESP_LABEL ESP_MIB ROOT_GIB,
# KVER (the kernel to boot, which void_base.py checked), KERNEL_ARGS (added to
# the kernel's command line), NVIDIA_OPTIONS (for NVIDIA's `nvidia` module),
# and for the desktop DESKTOP (base/desktop), REPO_ROOT, and OPENCODE (the
# pinned OpenCode binary, installed unchanged on PATH as /usr/local/bin/opencode).
# The person's account is PERSON_UID, PERSON, and PERSON_FULL_NAME, with
# PERSON_PASSWORD_HASH from the account file or, for the lab account,
# PERSON_PASSWORD, and PERSON_SSH_KEYS, its public keys from the account file,
# one per line. Its arguments are the desktop's programs. For the lab's image,
# LAB_PACKAGES are installed with the static xbps in XBPS, from REPOS, through
# the package cache PKGCACHE, and STUB_MODEL and APPIMAGE_RUNTIME (if set) are
# installed for checks and omitted from every person's image.
set -eu
# Do not leak a host-only TMPDIR into guest chroots (e.g. grub-mkstandalone).
unset TMPDIR
R="$WORK/staging"
rm -rf "$R" "$WORK/esp.img" "$WORK/root.img"
# When LAB_PACKAGES are requested, cache a reflinked rootfs-lab holding those
# packages keyed on the base rootfs stamp and package list so lab checks do not
# reinstall Python/GTK/Qt on every build. A person's image (empty LAB_PACKAGES)
# always copies directly from the clean ROOTFS and never touches rootfs-lab.
if [ -n "$LAB_PACKAGES" ]; then
  LAB_ROOT="$WORK/rootfs-lab"
  LAB_DONE="$WORK/rootfs-lab.done"
  ROOT_STAMP=""
  [ -f "$ROOTFS.done" ] && ROOT_STAMP=$(cat "$ROOTFS.done")
  ROOT_ID=$(stat -c '%i:%Y' "$ROOTFS")
  PKGDB_HASH=$(sha256sum "$ROOTFS"/var/db/xbps/pkgdb-*.plist 2>/dev/null || true)
  WANTED_LAB=$(printf '%s\n%s\n%s\n%s\n%s\n%s\n' "$ROOT_STAMP" "$ROOT_ID" "$KVER" "$PKGDB_HASH" "$REPOS" "$LAB_PACKAGES")
  if [ ! -d "$LAB_ROOT" ] || [ ! -f "$LAB_DONE" ] || [ "$(cat "$LAB_DONE")" != "$WANTED_LAB" ]; then
    LAB_PART="$WORK/rootfs-lab.part"
    rm -rf "$LAB_PART" "$LAB_ROOT" "$LAB_DONE"
    cp -a --reflink=auto "$ROOTFS" "$LAB_PART"
    mount --make-rslave /
    mount --rbind /dev "$LAB_PART/dev"
    # shellcheck disable=SC2086
    XBPS_ARCH=x86_64 "$XBPS/xbps-install.static" -y -r "$LAB_PART" -c "$PKGCACHE" -R "$REPOS" $LAB_PACKAGES
    umount -l "$LAB_PART/dev"
    mv "$LAB_PART" "$LAB_ROOT"
    printf '%s' "$WANTED_LAB" > "$LAB_DONE"
  fi
  cp -a --reflink=auto "$LAB_ROOT" "$R"
else
  cp -a --reflink=auto "$ROOTFS" "$R"
fi
rm -rf "$R/var/cache/xbps"
mkdir -p "$R/var/cache/xbps"

# The kernel and the initramfs that xbps built for it.
test -f "$R/boot/vmlinuz-$KVER" || {
  echo "no kernel $KVER in $ROOTFS/boot; install the root again with: base/void_base.py build --force" >&2
  exit 1
}
test -f "$R/boot/initramfs-$KVER.img" || { echo "no initramfs for kernel $KVER" >&2; exit 1; }

# Identity, mounts, services, and access.
echo "$HOSTNAME" > "$R/etc/hostname"
cat > "$R/etc/fstab" <<FSTAB
LABEL=$ROOT_LABEL	/	btrfs	rw,relatime	0 0
tmpfs	/tmp	tmpfs	defaults,nosuid,nodev	0 0
FSTAB
SV="$R/etc/runit/runsvdir/default"
for s in agetty-ttyS0 dhcpcd sshd; do ln -sfn "/etc/sv/$s" "$SV/$s"; done
# The system's log: socklog takes what services send to /dev/log, nanoklogd
# the kernel's messages, and svlogd keeps both in /var/log/socklog on the root,
# in rotated files, so a boot that went wrong can be read on the next one.
for s in socklog-unix nanoklogd; do ln -sfn "/etc/sv/$s" "$SV/$s"; done
install -d -m 700 "$R/root/.ssh"
install -m 600 "$PUBKEY" "$R/root/.ssh/authorized_keys"
# SSH by key alone: the person's account has a password, and it is not for SSH.
printf 'PasswordAuthentication no\nKbdInteractiveAuthentication no\n' > "$R/etc/ssh/sshd_config.d/10-crowbaros.conf"

# NVIDIA's module saves all video memory across a suspend, in a file under
# /var/tmp, on the root's disk; /tmp is in memory. Its own defaults keep only
# some, and the desktop wakes grey. The module loads from the root, not the
# initramfs, so it reads this. Not named nvidia.conf, which would hide the
# package's own in /usr/lib/modprobe.d, the one that blacklists nouveau.
echo "options nvidia $NVIDIA_OPTIONS" > "$R/etc/modprobe.d/crowbaros-nvidia.conf"

# Real machines. Wi-Fi is iwd, which joins a network; dhcpcd, which already
# serves every interface, gets the address. iwd answers on the system bus, to
# root and to the `netdev` group, which the person's account joins below. On
# every boot, once the root is writable, the root grows to fill its disk.
for s in dbus iwd bluetoothd; do ln -sfn "/etc/sv/$s" "$SV/$s"; done
chroot "$R" groupadd -r netdev
chroot "$R" getent group bluetooth >/dev/null || chroot "$R" groupadd -r bluetooth
install -D -m 755 "$REPO_ROOT/base/system/grow-root" "$R/usr/local/sbin/crowbar-grow-root"
cat > "$R/etc/runit/core-services/04-crowbar-grow-root.sh" <<'GROW'
# Grow the root to fill its disk: see /usr/local/sbin/crowbar-grow-root.
[ -n "$IS_CONTAINER" ] && return 0
msg "Growing the root to fill its disk..."
/usr/local/sbin/crowbar-grow-root || msg_warn "The root could not grow to fill its disk"
GROW

install -D -m 755 "$REPO_ROOT/base/system/snapshot-mounts" "$R/usr/local/sbin/crowbar-snapshot-mounts"
install -m 644 "$REPO_ROOT/base/system/04-crowbar-snapshots.sh" "$R/etc/runit/core-services/04-crowbar-snapshots.sh"

# The desktop. Three accounts: the compositor, which alone is in `_seatd`; the
# shell; and the person's, with a home and a login shell, in `netdev` to join
# Wi-Fi and `wheel` for sudo, whose password unlocks the desktop and as whom
# every app runs. The socklog group lets Monitor read system logs using Void's
# existing read permission. Its UID is fixed, as the desktop's services find it by UID.
# runit starts the seat manager, the compositor on virtual terminal 2 in place
# of its getty, the shell, the launcher, as the person, the unlock helper, and
# the service that reboots for Ctrl+Alt+Del; see desktop/ and helpers/. The
# compositor's service stops a compositor its openvt left behind.
ln -sfn /etc/sv/seatd "$SV/seatd"
rm -f "$SV/agetty-tty2"
chroot "$R" useradd -m -u 1000 -G _seatd crowbar-compositor
chroot "$R" useradd -m -u 1001 crowbar-shell
chroot "$R" useradd -m -u "$PERSON_UID" -G netdev,wheel,audio,bluetooth,socklog -s /bin/bash -c "$PERSON_FULL_NAME" "$PERSON"
for service in compositor shell launcher unlock ctrl-alt-del root-helper lever pipewire monitor-status; do
  install -D -m 755 "$DESKTOP/$service-run" "$R/etc/sv/crowbar-$service/run"
  ln -sfn "/etc/sv/crowbar-$service" "$SV/crowbar-$service"
done
install -m 755 "$DESKTOP/compositor-finish" "$R/etc/sv/crowbar-compositor/finish"
for path in "$@"; do install -D -m 755 "$path" "$R/usr/local/bin/$(basename "$path")"; done
# OpenCode, the bundled harness (ADR 0036), installed unchanged on PATH.
install -D -m 755 "$OPENCODE" "$R/usr/local/bin/opencode"
# The recipes crowbar-install ships (ADR 0040), owned by root. A person's own
# in ~/.config/crowbaros/recipes take the place of one of the same name.
install -d "$R/usr/share/crowbaros/recipes"
install -m 644 "$REPO_ROOT"/libs/crowbar-actions/recipes/*.toml "$R/usr/share/crowbaros/recipes/"
# The desktop helpers are one program, which takes the name it runs by.
for helper in unlock launcher shell-connect ctrl-alt-del snapshots root-helper; do
  ln -sfn crowbar-helpers "$R/usr/local/bin/crowbar-$helper"
done
# The person's notification service, which their session bus starts on
# first use (ADR 0041).
install -D -m 644 "$DESKTOP/org.freedesktop.Notifications.service" \
  "$R/usr/share/dbus-1/services/org.freedesktop.Notifications.service"
install -D -m 755 "$DESKTOP/zzz-lock" "$R/etc/zzz.d/suspend/50-crowbar-lock"
# The person is in `wheel`, so sudo takes their password, and no rule takes
# none. `reboot` and `poweroff` in /usr/local/bin ask sudo for Void's own; on
# the desktop, power goes through the root helper and Fulcrum's ask.
install -m 440 "$DESKTOP/sudoers" "$R/etc/sudoers.d/10-crowbaros"
install -D -m 755 "$DESKTOP/power" "$R/usr/local/bin/reboot"
ln -sfn reboot "$R/usr/local/bin/poweroff"
chroot "$R" visudo -cq
HASH=$PERSON_PASSWORD_HASH
if [ -z "$HASH" ]; then HASH=$(chroot "$R" /usr/local/bin/crowbar-unlock hash "$PERSON_PASSWORD"); fi
chroot "$R" usermod -p "$HASH" "$PERSON"
# SSH as the person takes the build's key, as root's does, and the keys the
# account file lists. Whoever holds the build's key is root already.
install -d -m 700 "$R/home/$PERSON/.ssh"
{ cat "$PUBKEY"; printf '%s' "$PERSON_SSH_KEYS"; } > "$R/home/$PERSON/.ssh/authorized_keys"
chmod 600 "$R/home/$PERSON/.ssh/authorized_keys"
chroot "$R" chown -R "$PERSON:$PERSON" "/home/$PERSON/.ssh"
# A login as the person finds their runtime directory, the session bus the
# launcher starts there, and the PATH the launcher gives an app, with their
# ~/.local/bin first: a login shell from profile.d, and a command over SSH,
# which reads no profile, from sshd. sshd takes no home in SetEnv, so this
# writes the person's in.
install -D -m 644 "$DESKTOP/crowbar-session.sh" "$R/etc/profile.d/crowbar-session.sh"
sed -i "s/@PERSON_UID@/$PERSON_UID/g" "$R/etc/profile.d/crowbar-session.sh"
PERSON_HOME=$(chroot "$R" getent passwd "$PERSON" | cut -d: -f6)
test -n "$PERSON_HOME"
printf 'Match User %s\n    SetEnv XDG_RUNTIME_DIR=/run/user/%s DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/%s/bus PATH=%s/.local/bin:/usr/local/sbin:/usr/local/bin:/usr/bin:/usr/sbin:/sbin:/bin\n' \
  "$PERSON" "$PERSON_UID" "$PERSON_UID" "$PERSON_HOME" > "$R/etc/ssh/sshd_config.d/20-crowbaros-person.conf"
# The portal (ADR 0041): GTK's backend opens file pickers, and ours reports
# the person's appearance, as the portals file for the CrowbarOS desktop says.
# The session bus starts each when an app first asks.
install -D -m 644 "$DESKTOP/crowbaros-portals.conf" "$R/usr/share/xdg-desktop-portal/crowbaros-portals.conf"
install -D -m 644 "$DESKTOP/crowbar.portal" "$R/usr/share/xdg-desktop-portal/portals/crowbar.portal"
install -D -m 644 "$DESKTOP/org.freedesktop.impl.portal.desktop.crowbar.service" \
  "$R/usr/share/dbus-1/services/org.freedesktop.impl.portal.desktop.crowbar.service"
# The person's keyring takes their password (ADR 0041): the unlock helper
# unlocks it with the one typed at the lock screen, and `passwd` gives it the
# new password when the login's changes.
test -f "$R/usr/lib/security/pam_gnome_keyring.so"
printf 'password\toptional\tpam_gnome_keyring.so\n' >> "$R/etc/pam.d/passwd"
install -d "$R/usr/share/crowbaros-shell" "$R/usr/share/applications" "$R/usr/share/fonts/crowbaros" "$R/usr/share/icons/default"
install -m 644 "$REPO_ROOT/apps/shell/assets/wallpaper.png" "$REPO_ROOT/apps/shell/assets/nightwatch.png" "$REPO_ROOT/apps/shell/assets/mark.png" "$REPO_ROOT/apps/shell/assets/quiet-signal.png" "$R/usr/share/crowbaros-shell/"
install -m 644 "$REPO_ROOT/apps/studio-settings/packaging/com.crowbaros.StudioSettings.desktop" "$R/usr/share/applications/"
install -m 644 "$REPO_ROOT/apps/lever-settings/packaging/com.crowbaros.LeverSettings.desktop" "$R/usr/share/applications/"
install -m 644 "$REPO_ROOT/apps/editor/packaging/com.crowbaros.Editor.desktop" "$R/usr/share/applications/"
install -m 644 "$REPO_ROOT/apps/monitor/packaging/com.crowbaros.Monitor.desktop" "$R/usr/share/applications/"
install -m 644 "$REPO_ROOT/apps/viewer/packaging/com.crowbaros.Viewer.desktop" "$R/usr/share/applications/"
install -m 644 "$REPO_ROOT/apps/software/packaging/com.crowbaros.Software.desktop" "$R/usr/share/applications/"
install -m 644 "$REPO_ROOT/apps/theme-studio/packaging/com.crowbaros.ThemeStudio.desktop" "$R/usr/share/applications/"
install -m 644 "$REPO_ROOT/apps/calc/packaging/com.crowbaros.Calc.desktop" "$R/usr/share/applications/"
install -m 644 "$REPO_ROOT/apps/files/packaging/com.crowbaros.Files.desktop" "$R/usr/share/applications/"
install -m 644 "$DESKTOP/com.crowbaros.AgentSignIn.desktop" "$R/usr/share/applications/"
install -D -m 644 "$REPO_ROOT/apps/files/packaging/com.crowbaros.Files.svg" "$R/usr/share/icons/hicolor/scalable/apps/com.crowbaros.Files.svg"
# Every built-in is a discoverable bundle; backgrounds share the installed artwork.
install -d "$R/usr/share/crowbaros/themes"
cp -a "$DESKTOP/themes/." "$R/usr/share/crowbaros/themes/"
for theme in "$R"/usr/share/crowbaros/themes/*; do
    install -d "$theme/backgrounds"
    install -m 644 "$REPO_ROOT/apps/shell/assets/wallpaper.png" "$theme/backgrounds/signal-feather.png"
    install -m 644 "$REPO_ROOT/apps/shell/assets/nightwatch.png" "$REPO_ROOT/apps/shell/assets/quiet-signal.png" "$theme/backgrounds/"
done
# The shell's fonts for foot and the apps, and the cursor theme the desktop's
# services name, as the default for anything that names none.
install -m 644 "$REPO_ROOT/apps/shell/fonts/IBMPlexMono-Regular.ttf" "$REPO_ROOT"/apps/shell/fonts/Manrope-*.ttf "$R/usr/share/fonts/crowbaros/"
chroot "$R" fc-cache -f
# The locale /etc/locale.conf sets, which every app gets as LANG. Void lists
# each locale in /etc/default/libc-locales commented out, so glibc has only
# C.UTF-8 and apps warn that LANG is not supported. Uncomment that one and
# have glibc-locales generate it, as it does again whenever it is updated.
LOCALE=$(sed -n 's/^LANG=//p' "$R/etc/locale.conf" | tr -d '"')
[ -n "$LOCALE" ] || { echo "/etc/locale.conf sets no LANG" >&2; exit 1; }
sed -i "s/^#\($LOCALE \)/\1/" "$R/etc/default/libc-locales"
grep -q "^$LOCALE " "$R/etc/default/libc-locales" || { echo "glibc-locales lists no $LOCALE" >&2; exit 1; }
chroot "$R" xbps-reconfigure -f glibc-locales
test -z "$(chroot "$R" env -i LANG="$LOCALE" locale 2>&1 >/dev/null)" || {
  echo "glibc-locales did not generate $LOCALE" >&2
  exit 1
}
install -D -m 644 "$DESKTOP/foot.ini" "$R/etc/xdg/foot/foot.ini"
install -D -m 755 "$DESKTOP/crowbar-foot-pipe" "$R/usr/local/bin/crowbar-foot-pipe"
# PipeWire spawns WirePlumber and pipewire-pulse, and takes default ALSA output.
install -d "$R/etc/pipewire/pipewire.conf.d" "$R/etc/alsa/conf.d"
ln -sfn /usr/share/examples/wireplumber/10-wireplumber.conf "$R/etc/pipewire/pipewire.conf.d/10-wireplumber.conf"
ln -sfn /usr/share/examples/pipewire/20-pipewire-pulse.conf "$R/etc/pipewire/pipewire.conf.d/20-pipewire-pulse.conf"
ln -sfn /usr/share/alsa/alsa.conf.d/50-pipewire.conf "$R/etc/alsa/conf.d/50-pipewire.conf"
ln -sfn /usr/share/alsa/alsa.conf.d/99-pipewire-default.conf "$R/etc/alsa/conf.d/99-pipewire-default.conf"
# mpv is the default video/audio player, native on Wayland with PipeWire audio.
install -D -m 644 "$DESKTOP/mpv.conf" "$R/etc/mpv/mpv.conf"
# Chromium is the default browser, native on Wayland through a wrapper.
install -D -m 755 "$DESKTOP/chromium-wrapper" "$R/usr/local/bin/chromium"
install -D -m 644 "$DESKTOP/mimeapps.list" "$R/etc/xdg/mimeapps.list"
sed -i 's|^Exec=\(/usr/bin/\)\?chromium\b|Exec=/usr/local/bin/chromium|g' "$R/usr/share/applications/chromium.desktop"
printf '[Icon Theme]\nInherits=Vanilla-DMZ\n' > "$R/usr/share/icons/default/index.theme"

# The lab's image alone gets STUB_MODEL and APPIMAGE_RUNTIME (LAB_PACKAGES were
# already layered into the cached rootfs-lab above).
if [ -n "${STUB_MODEL:-}" ]; then
  install -D -m 755 "$STUB_MODEL" "$R/usr/local/lib/crowbar-lab/stub-model.py"
fi
if [ -n "${APPIMAGE_RUNTIME:-}" ]; then
  install -D -m 644 "$APPIMAGE_RUNTIME" "$R/usr/local/lib/crowbar-lab/appimage-runtime"
fi

# The boot menu, on the root.
mkdir -p "$R/boot/grub"
install -m 644 "$REPO_ROOT/base/system/snapshot-grub.cfg" "$R/boot/grub/grub.cfg"
cat > "$R/boot/grub/crowbar-system.cfg" <<GRUB
set timeout=2
serial --unit=0 --speed=115200
terminal_input console serial
terminal_output console serial
menuentry "CrowbarOS base (Void Linux, kernel $KVER)" {
    search --no-floppy --label $ROOT_LABEL --set=root
    linux \$crowbar_path/boot/vmlinuz-$KVER root=LABEL=$ROOT_LABEL rootflags=subvol=\$crowbar_subvol rw rootfstype=btrfs loglevel=4 console=tty0 console=ttyS0,115200 $KERNEL_ARGS
    initrd \$crowbar_path/boot/initramfs-$KVER.img
}
GRUB

# A standalone GRUB whose embedded config finds the root by label and reads
# the menu from it. Built with the guest's own GRUB.
cat > "$R/tmp/early.cfg" <<EARLY
search --no-floppy --label $ROOT_LABEL --set=root
EARLY
cat "$REPO_ROOT/base/system/snapshot-grub.cfg" >> "$R/tmp/early.cfg"
chroot "$R" grub-mkstandalone -O x86_64-efi -o /tmp/BOOTX64.EFI \
  --modules="part_gpt btrfs fat search search_label configfile linux normal serial terminal echo test gzio all_video efi_gop" \
  "boot/grub/grub.cfg=/tmp/early.cfg"
truncate -s "${ESP_MIB}M" "$R/tmp/esp.img"
mkfs.vfat -F 32 -n "$ESP_LABEL" "$R/tmp/esp.img" >/dev/null
chroot "$R" mmd -i /tmp/esp.img ::/EFI ::/EFI/BOOT
chroot "$R" mcopy -i /tmp/esp.img /tmp/BOOTX64.EFI ::/EFI/BOOT/BOOTX64.EFI
mv "$R/tmp/esp.img" "$WORK/esp.img"
rm -f "$R/tmp/early.cfg" "$R/tmp/BOOTX64.EFI"

# No system root contains a live home. Stage 1 publishes this factory seed
# in the permanent store before any service accepts a login.
tar --numeric-owner --acls --xattrs -cpf "$R/.crowbar-factory-home.tar" -C "$R/home" .
chmod 600 "$R/.crowbar-factory-home.tar"
rm -rf "$R/home"
mkdir -m 755 "$R/home"
truncate -s "${ROOT_GIB}G" "$WORK/root.img"
mkfs.btrfs -q -f -L "$ROOT_LABEL" --rootdir "$R" "$WORK/root.img"
sh "$REPO_ROOT/base/host/root-fits.sh" "$WORK/root.img" "$ROOT_GIB"

# Both partitions into one GPT disk.
ROOT_MIB=$((ROOT_GIB * 1024))
rm -f "$OUT"
truncate -s "$((1 + ESP_MIB + ROOT_MIB + 1))M" "$OUT"
sfdisk -q "$OUT" <<PARTS
label: gpt
start=2048, size=$((ESP_MIB * 2048)), type=C12A7328-F81F-11D2-BA4B-00A0C93EC93B, name="$ESP_LABEL"
start=$(((1 + ESP_MIB) * 2048)), size=$((ROOT_MIB * 2048)), type=4F68BCE3-E8CD-4DB1-96E7-FBCAF984B709, name="$ROOT_LABEL"
PARTS
python3 "$REPO_ROOT/base/host/place-partition.py" "$WORK/esp.img" "$OUT" 1
python3 "$REPO_ROOT/base/host/place-partition.py" "$WORK/root.img" "$OUT" $((1 + ESP_MIB))
rm -f "$WORK/esp.img" "$WORK/root.img"
rm -rf "$R"
