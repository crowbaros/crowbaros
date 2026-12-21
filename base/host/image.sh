#!/bin/sh
# Assemble a rootless UEFI GPT disk (p1 fallback \EFI\BOOT\BOOTX64.EFI ESP, p2 Btrfs root) under unshare.
set -eu
# Do not leak a host-only TMPDIR into guest chroots (e.g. grub-mkstandalone).
unset TMPDIR
R="$WORK/staging"
rm -rf "$R" "$WORK/esp.img" "$WORK/root.img"
# Cache lab-only packages in rootfs-lab separately so person images copy cleanly from ROOTFS.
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
    (
      set --
      while IFS= read -r package; do
        set -- "$@" "$package"
      done <<PACKAGES
$LAB_PACKAGES
PACKAGES
      XBPS_ARCH=x86_64 "$XBPS/xbps-install.static" -y -r "$LAB_PART" -c "$PKGCACHE" -R "$REPOS" "$@"
    )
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

test -f "$R/boot/vmlinuz-$KVER" || {
  echo "no kernel $KVER in $ROOTFS/boot; install the root again with: base/void_base.py build --force" >&2
  exit 1
}
test -f "$R/boot/initramfs-$KVER.img" || { echo "no initramfs for kernel $KVER" >&2; exit 1; }

echo "$HOSTNAME" > "$R/etc/hostname"
cat > "$R/etc/fstab" <<FSTAB
LABEL=$ROOT_LABEL	/	btrfs	rw,noatime	0 0
tmpfs	/tmp	tmpfs	defaults,nosuid,nodev	0 0
FSTAB
SV="$R/etc/runit/runsvdir/default"
for s in agetty-ttyS0 dhcpcd sshd; do ln -sfn "/etc/sv/$s" "$SV/$s"; done
# Persist rotated service and kernel logs in /var/log/socklog across boots.
for s in socklog-unix nanoklogd; do ln -sfn "/etc/sv/$s" "$SV/$s"; done
install -d -m 700 "$R/root/.ssh"
install -m 600 "$PUBKEY" "$R/root/.ssh/authorized_keys"
# Disable SSH password auth; the account password is for desktop unlock and sudo only.
printf 'PasswordAuthentication no\nKbdInteractiveAuthentication no\n' > "$R/etc/ssh/sshd_config.d/10-crowbaros.conf"

# Named crowbaros-nvidia.conf to avoid shadowing the package's nouveau-blacklisting nvidia.conf; preserves VRAM across suspend.
echo "options nvidia $NVIDIA_OPTIONS" > "$R/etc/modprobe.d/crowbaros-nvidia.conf"

for s in dbus iwd bluetoothd; do ln -sfn "/etc/sv/$s" "$SV/$s"; done
chroot "$R" groupadd -r netdev
chroot "$R" getent group bluetooth >/dev/null || chroot "$R" groupadd -r bluetooth
install -D -m 755 "$REPO_ROOT/base/system/grow-root" "$R/usr/local/sbin/crowbar-grow-root"
cat > "$R/etc/runit/core-services/04-crowbar-grow-root.sh" <<'GROW'
[ -n "$IS_CONTAINER" ] && return 0
msg "Growing the root to fill its disk..."
/usr/local/sbin/crowbar-grow-root || msg_warn "The root could not grow to fill its disk"
GROW

install -D -m 755 "$REPO_ROOT/base/system/snapshot-mounts" "$R/usr/local/sbin/crowbar-snapshot-mounts"
install -D -m 755 "$REPO_ROOT/base/system/log-mounts" "$R/usr/local/sbin/crowbar-log-mounts"
install -m 644 "$REPO_ROOT/base/system/04-crowbar-store-logs.sh" "$R/etc/runit/core-services/04-crowbar-store-logs.sh"
install -m 644 "$REPO_ROOT/base/system/04-crowbar-snapshots.sh" "$R/etc/runit/core-services/04-crowbar-snapshots.sh"
install -m 644 "$REPO_ROOT/base/system/04-crowbar-zram.sh" "$R/etc/runit/core-services/04-crowbar-zram.sh"
install -m 644 "$REPO_ROOT/base/system/05-crowbar-yolo.sh" "$R/etc/runit/core-services/05-crowbar-yolo.sh"
install -m 644 "$REPO_ROOT/base/system/05-crowbar-machine-id.sh" "$R/etc/runit/core-services/05-crowbar-machine-id.sh"
install -D -m 755 "$REPO_ROOT/base/system/keep-panic-records" "$R/usr/local/sbin/crowbar-keep-panic-records"
install -m 644 "$REPO_ROOT/base/system/98-crowbar-diagnostics.sh" "$R/etc/runit/core-services/98-crowbar-diagnostics.sh"
install -D -m 755 "$REPO_ROOT/base/system/keep-core" "$R/usr/local/sbin/crowbar-keep-core"
install -D -m 755 "$REPO_ROOT/base/system/kernel-boot-menu" "$R/etc/kernel.d/post-install/90-crowbar-boot-menu"
install -D -m 644 "$REPO_ROOT/base/system/sysctl.conf" "$R/etc/sysctl.d/30-crowbaros.conf"
install -D -m 644 "$REPO_ROOT/base/system/gitconfig" "$R/etc/gitconfig"

# Fixed UIDs (1000 compositor in _seatd, 1001 shell, $PERSON_UID person with socklog log access); tty2 getty disabled for compositor.
ln -sfn /etc/sv/seatd "$SV/seatd"
rm -f "$SV/agetty-tty2"
chroot "$R" useradd -m -u 1000 -G _seatd crowbar-compositor
chroot "$R" useradd -m -u 1001 crowbar-shell
chroot "$R" useradd -m -u "$PERSON_UID" -G netdev,wheel,audio,bluetooth,socklog -s /bin/bash -c "$PERSON_FULL_NAME" "$PERSON"
config="$R/home/$PERSON/.config"
install -d -m 700 -o "$PERSON_UID" -g "$PERSON_UID" "$config" "$config/ghostty" "$config/crowbaros"
install -m 600 -o "$PERSON_UID" -g "$PERSON_UID" "$DESKTOP/starship.toml" "$config/starship.toml"
install -D -m 644 "$DESKTOP/starship.LICENSE" "$R/usr/share/licenses/crowbaros/starship.LICENSE"
cat "$DESKTOP/starship.bash" >> "$R/home/$PERSON/.bashrc"
chown "$PERSON_UID:$PERSON_UID" "$R/home/$PERSON/.bashrc"
if [ ! -e "$config/ghostty/config" ] && [ ! -e "$config/ghostty/config.ghostty" ]; then
  install -m 600 -o "$PERSON_UID" -g "$PERSON_UID" "$DESKTOP/ghostty/config" "$config/ghostty/config"
  install -m 600 -o "$PERSON_UID" -g "$PERSON_UID" "$DESKTOP/ghostty/config.ghostty" "$config/ghostty/config.ghostty"
fi
install -m 600 -o "$PERSON_UID" -g "$PERSON_UID" "$DESKTOP/ghostty/ghostty.conf" "$config/crowbaros/ghostty.conf"
for service in compositor shell launcher unlock ctrl-alt-del root-helper lever pipewire monitor-status apps transfer vendor-updates; do
  install -D -m 755 "$DESKTOP/$service-run" "$R/etc/sv/crowbar-$service/run"
  install -D -m 755 "$DESKTOP/log-run" "$R/etc/sv/crowbar-$service/log/run"
  ln -sfn "/etc/sv/crowbar-$service" "$SV/crowbar-$service"
done
install -m 755 "$DESKTOP/compositor-finish" "$R/etc/sv/crowbar-compositor/finish"
install -m 755 "$DESKTOP/pipewire-finish" "$R/etc/sv/crowbar-pipewire/finish"
install -m 755 "$DESKTOP/apps-finish" "$R/etc/sv/crowbar-apps/finish"
for path in "$@"; do install -D -m 755 "$path" "$R/usr/local/bin/$(basename "$path")"; done
install -D -m 755 "$OPENCODE" "$R/usr/local/bin/opencode"
install -D -m 644 "$OPENCODE_LICENSE" "$R/usr/share/licenses/opencode/LICENSE"
if [ -n "${MURMURATION_PAIR:-}" ]; then
  python3 "$REPO_ROOT/base/murmuration.py" "$R/usr/local/lib/murmuration"
  (
    diagnostics=$(mktemp)
    trap 'rm -f "$diagnostics"' EXIT
    if ! libraries=$(LC_ALL=C chroot "$R" /lib64/ld-linux-x86-64.so.2 --list /usr/local/lib/murmuration/fjord 2>"$diagnostics") ||
      [ -s "$diagnostics" ] || printf '%s\n' "$libraries" | grep -Fq '=> not found'; then
      printf 'The image cannot load Fjord:\n%s\n' "$libraries" >&2
      cat "$diagnostics" >&2
      exit 1
    fi
  )
  install -d "$R/usr/share/licenses/murmuration"
  for notice in LICENSE THIRD-PARTY.txt COPYRIGHT-library.html Fjord.json; do
    ln -s "../../../local/lib/murmuration/$notice" "$R/usr/share/licenses/murmuration/$notice"
  done
  if [ ! -e "$config/murmuration/idle.json" ] && [ ! -L "$config/murmuration/idle.json" ]; then
    chroot --userspec="$PERSON_UID:$PERSON_UID" "$R" /usr/bin/env -i HOME="/home/$PERSON" \
      /usr/local/bin/crowbar idle-art set --profile automatic
  fi
fi
sh "$REPO_ROOT/base/host/install-spelling.sh" "$R"
install -d "$R/usr/share/crowbaros/recipes"
install -m 644 "$REPO_ROOT"/libs/crowbar-actions/recipes/*.toml "$R/usr/share/crowbaros/recipes/"
install -m 644 "$REPO_ROOT"/libs/crowbar-actions/recipes/*.png "$R/usr/share/crowbaros/recipes/"
install -m 644 "$REPO_ROOT"/libs/crowbar-actions/recipes/*.LICENSE "$R/usr/share/crowbaros/recipes/"
for helper in unlock shell-connect ctrl-alt-del snapshots root-helper boot-kernel; do
  ln -sfn crowbar-helpers "$R/usr/local/bin/crowbar-$helper"
done
install -D -m 644 "$DESKTOP/org.freedesktop.Notifications.service" \
  "$R/usr/share/dbus-1/services/org.freedesktop.Notifications.service"
install -D -m 755 "$DESKTOP/zzz-lock" "$R/etc/zzz.d/suspend/50-crowbar-lock"
install -m 440 "$DESKTOP/sudoers" "$R/etc/sudoers.d/10-crowbaros"
install -D -m 755 "$DESKTOP/power" "$R/usr/local/bin/reboot"
ln -sfn reboot "$R/usr/local/bin/poweroff"
chroot "$R" visudo -cq
HASH=$PERSON_PASSWORD_HASH
if [ -z "$HASH" ]; then HASH=$(chroot "$R" /usr/local/bin/crowbar-unlock hash "$PERSON_PASSWORD"); fi
chroot "$R" usermod -p "$HASH" "$PERSON"
# Include build key alongside user SSH keys; holders of the build key already have root SSH access.
install -d -m 700 "$R/home/$PERSON/.ssh"
{ cat "$PUBKEY"; printf '%s' "$PERSON_SSH_KEYS"; } > "$R/home/$PERSON/.ssh/authorized_keys"
chmod 600 "$R/home/$PERSON/.ssh/authorized_keys"
chroot "$R" chown -R "$PERSON:$PERSON" "/home/$PERSON/.ssh"
install -d -m 755 "$R/usr/share/crowbaros/skills"
install -d -m 755 "$R/home/$PERSON/.agents/skills"
for skill in "$DESKTOP"/skills/*; do
  [ -d "$skill" ] || continue
  skill_name=$(basename "$skill")
  install -d -m 755 "$R/usr/share/crowbaros/skills/$skill_name"
  cp -a "$skill/." "$R/usr/share/crowbaros/skills/$skill_name/"
  find "$R/usr/share/crowbaros/skills/$skill_name" -type d -exec chmod 755 {} +
  find "$R/usr/share/crowbaros/skills/$skill_name" -type f -exec chmod 644 {} +
  link="$R/home/$PERSON/.agents/skills/$skill_name"
  if [ ! -e "$link" ] && [ ! -L "$link" ]; then
    ln -s "/usr/share/crowbaros/skills/$skill_name" "$link"
  fi
done
chroot "$R" chown -Rh "$PERSON:$PERSON" "/home/$PERSON/.agents"
# Non-interactive SSH skips profile.d and sshd SetEnv lacks $HOME expansion, so expand $PERSON_HOME here.
install -D -m 644 "$DESKTOP/crowbar-session.sh" "$R/etc/profile.d/crowbar-session.sh"
sed -i "s/@PERSON_UID@/$PERSON_UID/g" "$R/etc/profile.d/crowbar-session.sh"
PERSON_HOME=$(chroot "$R" getent passwd "$PERSON" | cut -d: -f6)
test -n "$PERSON_HOME"
printf 'Match User %s\n    SetEnv XDG_RUNTIME_DIR=/run/user/%s DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/%s/bus PATH=%s/.local/bin:/usr/local/sbin:/usr/local/bin:/usr/bin:/usr/sbin:/sbin:/bin\n' \
  "$PERSON" "$PERSON_UID" "$PERSON_UID" "$PERSON_HOME" > "$R/etc/ssh/sshd_config.d/20-crowbaros-person.conf"
install -D -m 644 "$DESKTOP/gtk-3.0-settings.ini" "$R/etc/gtk-3.0/settings.ini"
install -D -m 644 "$DESKTOP/crowbaros-portals.conf" "$R/usr/share/xdg-desktop-portal/crowbaros-portals.conf"
install -D -m 644 "$DESKTOP/crowbar.portal" "$R/usr/share/xdg-desktop-portal/portals/crowbar.portal"
install -D -m 644 "$DESKTOP/org.freedesktop.impl.portal.desktop.crowbar.service" \
  "$R/usr/share/dbus-1/services/org.freedesktop.impl.portal.desktop.crowbar.service"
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
install -m 644 "$REPO_ROOT/apps/transfer/packaging/com.crowbaros.Transfer.desktop" "$R/usr/share/applications/"
install -m 644 "$DESKTOP/com.crowbaros.AgentSignIn.desktop" "$R/usr/share/applications/"
install -d "$R/usr/share/icons/hicolor/scalable/apps"
install -m 644 "$DESKTOP"/icons/*.svg "$R/usr/share/icons/hicolor/scalable/apps/"
install -d "$R/usr/share/crowbaros/themes"
cp -a "$DESKTOP/themes/." "$R/usr/share/crowbaros/themes/"
sh "$REPO_ROOT/base/host/install-originals.sh" "$REPO_ROOT" "$R"
install -m 644 "$REPO_ROOT/libs/crowbar-ui/fonts/IBMPlexMono-Regular.ttf" "$REPO_ROOT"/libs/crowbar-ui/fonts/Manrope-*.ttf "$R/usr/share/fonts/crowbaros/"
chroot "$R" fc-cache -f
# Void ships libc-locales commented out; uncomment and generate LANG from locale.conf so glibc apps do not warn.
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
install -d "$R/etc/pipewire/pipewire.conf.d" "$R/etc/alsa/conf.d"
ln -sfn /usr/share/examples/wireplumber/10-wireplumber.conf "$R/etc/pipewire/pipewire.conf.d/10-wireplumber.conf"
ln -sfn /usr/share/examples/pipewire/20-pipewire-pulse.conf "$R/etc/pipewire/pipewire.conf.d/20-pipewire-pulse.conf"
ln -sfn /usr/share/alsa/alsa.conf.d/50-pipewire.conf "$R/etc/alsa/conf.d/50-pipewire.conf"
ln -sfn /usr/share/alsa/alsa.conf.d/99-pipewire-default.conf "$R/etc/alsa/conf.d/99-pipewire-default.conf"
install -D -m 644 "$DESKTOP/mpv.conf" "$R/etc/mpv/mpv.conf"
install -D -m 755 "$DESKTOP/chromium-wrapper" "$R/usr/local/bin/chromium"
install -D -m 755 "$DESKTOP/crowbar-quote-native-host" "$R/usr/local/lib/crowbaros/crowbar-quote-native-host"
python3 "$REPO_ROOT/base/host/pack-crx3.py" --source "$DESKTOP/chromium-quote" --root "$R"
install -D -m 644 "$DESKTOP/mimeapps.list" "$R/etc/xdg/mimeapps.list"
sed -i 's|^Exec=\(/usr/bin/\)\?chromium\b|Exec=/usr/local/bin/chromium|g' "$R/usr/share/applications/chromium.desktop"
printf '[Icon Theme]\nInherits=Vanilla-DMZ\n' > "$R/usr/share/icons/default/index.theme"

if [ -n "${STUB_MODEL:-}" ]; then
  install -D -m 755 "$STUB_MODEL" "$R/usr/local/lib/crowbar-lab/stub-model.py"
fi
if [ -n "${APPIMAGE_RUNTIME:-}" ]; then
  install -D -m 644 "$APPIMAGE_RUNTIME" "$R/usr/local/lib/crowbar-lab/appimage-runtime"
fi

mkdir -p "$R/boot/grub"
install -m 644 "$REPO_ROOT/base/system/snapshot-grub.cfg" "$R/boot/grub/grub.cfg"
cat > "$R/boot/grub/crowbar-system.cfg" <<GRUB
set timeout_style=hidden
set timeout=1
serial --unit=0 --speed=115200
terminal_input console serial
terminal_output console serial
menuentry "CrowbarOS base (Void Linux, kernel $KVER)" {
    search --no-floppy --label $ROOT_LABEL --set=root
    linux \$crowbar_path/boot/vmlinuz-$KVER root=LABEL=$ROOT_LABEL rootflags=subvol=\$crowbar_subvol rw rootfstype=btrfs loglevel=4 console=tty0 console=ttyS0,115200 $KERNEL_ARGS
    initrd \$crowbar_path/boot/initramfs-$KVER.img
}
GRUB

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

rm -f "$R/etc/machine-id" "$R/var/lib/dbus/machine-id"

# Keep system roots free of live /home; stage 1 extracts this seed into .crowbar-store before logins.
tar --numeric-owner --acls --xattrs -cpf "$R/.crowbar-factory-home.tar" -C "$R/home" .
chmod 600 "$R/.crowbar-factory-home.tar"
rm -rf "$R/home"
mkdir -m 755 "$R/home"
truncate -s "${ROOT_GIB}G" "$WORK/root.img"
mkfs.btrfs -q -f -L "$ROOT_LABEL" --rootdir "$R" "$WORK/root.img"
sh "$REPO_ROOT/base/host/root-fits.sh" "$WORK/root.img" "$ROOT_GIB"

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
