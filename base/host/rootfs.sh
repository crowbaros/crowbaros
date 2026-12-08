#!/bin/sh
set -eu
rm -rf "$ROOTFS"
mkdir -p "$ROOTFS/var/db/xbps/keys" "$ROOTFS/dev" "$ROOTFS/etc/dracut.conf.d"
cp "$KEYS"/*.plist "$ROOTFS/var/db/xbps/keys/"
# Bind host /dev so package scripts and NVIDIA DKMS see a real /dev/null (scoped to this mount namespace).
mount --rbind /dev "$ROOTFS/dev"
# Disable hostonly initramfs while host /dev is bound so the image remains portable across hardware.
echo 'hostonly="no"' > "$ROOTFS/etc/dracut.conf.d/10-crowbaros.conf"
set --
for repo in $REPOS; do set -- "$@" -R "$repo"; done
# shellcheck disable=SC2086
XBPS_ARCH=x86_64 "$XBPS/xbps-install.static" -S -y -r "$ROOTFS" -c "$PKGCACHE" "$@" $PACKAGES
