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
for s in agetty-ttyS0 dhcpcd chronyd sshd; do ln -sfn "/etc/sv/$s" "$SV/$s"; done
ln -sfn /usr/share/zoneinfo/UTC "$R/etc/localtime"
# Persist rotated service and kernel logs in /var/log/socklog across boots.
for s in socklog-unix nanoklogd; do ln -sfn "/etc/sv/$s" "$SV/$s"; done
install -d -m 700 "$R/root/.ssh"
install -m 600 "$PUBKEY" "$R/root/.ssh/authorized_keys"
# Disable SSH password auth; the account password is for desktop unlock and sudo only.
printf 'PasswordAuthentication no\nKbdInteractiveAuthentication no\n' > "$R/etc/ssh/sshd_config.d/10-crowbaros.conf"

# Named crowbaros-nvidia.conf to avoid shadowing the package's nouveau-blacklisting nvidia.conf; preserves VRAM across suspend.
for s in dbus iwd bluetoothd; do ln -sfn "/etc/sv/$s" "$SV/$s"; done
chroot "$R" groupadd -r netdev
chroot "$R" groupadd -r crowbar-recorder
chroot "$R" getent group bluetooth >/dev/null || chroot "$R" groupadd -r bluetooth
sh "$REPO_ROOT/base/host/install-desktop.sh" "$R" system

# Fixed UIDs (1000 compositor in _seatd, 1001 shell, $PERSON_UID person with socklog log access); tty2 getty disabled for compositor.
ln -sfn /etc/sv/seatd "$SV/seatd"
rm -f "$SV/agetty-tty2"
chroot "$R" useradd -m -u 1000 -G _seatd crowbar-compositor
chroot "$R" useradd -m -u 1001 crowbar-shell
chroot "$R" useradd -m -u "$PERSON_UID" -G netdev,wheel,audio,bluetooth,socklog -s /bin/bash -c "$PERSON_FULL_NAME" "$PERSON"
config="$R/home/$PERSON/.config"
install -d -m 700 -o "$PERSON_UID" -g "$PERSON_UID" "$config" "$config/ghostty" "$config/crowbaros"
install -m 600 -o "$PERSON_UID" -g "$PERSON_UID" "$DESKTOP/starship.toml" "$config/starship.toml"
cat "$DESKTOP/starship.bash" >> "$R/home/$PERSON/.bashrc"
chown "$PERSON_UID:$PERSON_UID" "$R/home/$PERSON/.bashrc"
if [ ! -e "$config/ghostty/config" ] && [ ! -e "$config/ghostty/config.ghostty" ]; then
  install -m 600 -o "$PERSON_UID" -g "$PERSON_UID" "$DESKTOP/ghostty/config" "$config/ghostty/config"
  install -m 600 -o "$PERSON_UID" -g "$PERSON_UID" "$DESKTOP/ghostty/config.ghostty" "$config/ghostty/config.ghostty"
fi
install -m 600 -o "$PERSON_UID" -g "$PERSON_UID" "$DESKTOP/ghostty/ghostty.conf" "$config/crowbaros/ghostty.conf"
sh "$REPO_ROOT/base/host/install-desktop.sh" "$R" services
for path in "$@"; do install -D -m 755 "$path" "$R/usr/local/bin/$(basename "$path")"; done
sh "$REPO_ROOT/base/host/install-desktop.sh" "$R" helpers opencode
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
sh "$REPO_ROOT/base/host/install-desktop.sh" "$R" spelling
HASH=$PERSON_PASSWORD_HASH
if [ -z "$HASH" ]; then HASH=$(chroot "$R" /usr/local/bin/crowbar-unlock hash "$PERSON_PASSWORD"); fi
chroot "$R" usermod -p "$HASH" "$PERSON"
if [ -n "$PERSON_PASSWORD" ]; then
  chroot --userspec="$PERSON_UID:$PERSON_UID" "$R" /usr/bin/env -i HOME="/home/$PERSON" \
    /usr/local/bin/crowbar zone-suggestions set off
fi
# Include build key alongside user SSH keys; holders of the build key already have root SSH access.
install -d -m 700 "$R/home/$PERSON/.ssh"
{ cat "$PUBKEY"; printf '%s' "$PERSON_SSH_KEYS"; } > "$R/home/$PERSON/.ssh/authorized_keys"
chmod 600 "$R/home/$PERSON/.ssh/authorized_keys"
chroot "$R" chown -R "$PERSON:$PERSON" "/home/$PERSON/.ssh"
sh "$REPO_ROOT/base/host/install-desktop.sh" "$R" skills
# Non-interactive SSH skips profile.d and sshd SetEnv lacks $HOME expansion, so expand $PERSON_HOME here.
PERSON_HOME=$(chroot "$R" getent passwd "$PERSON" | cut -d: -f6)
test -n "$PERSON_HOME"
printf 'Match User %s\n    SetEnv XDG_RUNTIME_DIR=/run/user/%s DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/%s/bus PATH=%s/.local/bin:/usr/local/sbin:/usr/local/bin:/usr/bin:/usr/sbin:/sbin:/bin\n' \
  "$PERSON" "$PERSON_UID" "$PERSON_UID" "$PERSON_HOME" > "$R/etc/ssh/sshd_config.d/20-crowbaros-person.conf"
test -f "$R/usr/lib/security/pam_gnome_keyring.so"
printf 'password\toptional\tpam_gnome_keyring.so\n' >> "$R/etc/pam.d/passwd"
sh "$REPO_ROOT/base/host/install-desktop.sh" "$R" assets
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
