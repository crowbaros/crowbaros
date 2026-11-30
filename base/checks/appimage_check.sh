#!/bin/sh
# Guest script for the AppImage boot check, run as the person over SSH. It
# makes a small AppImage the way a vendor does: the lab's pinned AppImage
# runtime, then a squashfs of an AppDir. Then it runs it as the person. The
# runtime mounts the squashfs through FUSE, with Base's setuid fusermount,
# and runs the AppRun inside, which prints where it runs from and a file it
# reads from the mount. Nothing comes from a vendor, and nothing asks for a
# password. It leaves the home as it found it.

RUNTIME=/usr/local/lib/crowbar-lab/appimage-runtime
w=$(mktemp -d)
mkdir -p "$w/AppDir"
cat > "$w/AppDir/AppRun" <<'APPRUN'
#!/bin/sh
echo "apprun uid $(id -u)"
echo "appimage $APPIMAGE"
echo "mounted $(awk -v d="$APPDIR" '$2 == d { print $3 }' /proc/self/mounts)"
echo "payload $(cat "$APPDIR/payload")"
echo "appdir $APPDIR"
APPRUN
chmod 755 "$w/AppDir/AppRun"
echo "read through FUSE" > "$w/AppDir/payload"

echo "uid $(id -u)"
stat -c 'fusermount %U %a' "$(command -v fusermount)"
stat -c 'device %a' /dev/fuse
mksquashfs "$w/AppDir" "$w/squashfs" -root-owned -noappend -comp zstd -quiet >/dev/null
echo "mksquashfs-rc $?"
cat "$RUNTIME" "$w/squashfs" > "$w/check.AppImage"
chmod 755 "$w/check.AppImage"
echo "file $w/check.AppImage"

# The runtime unmounts the squashfs when AppRun ends, so the mount it used is
# gone after.
out=$(timeout 60 "$w/check.AppImage" </dev/null 2>&1)
echo "rc $?"
printf '%s\n' "$out" | sed 's/^/run /'
appdir=$(printf '%s\n' "$out" | sed -n 's/^appdir //p')
echo "left $(awk -v d="$appdir" '$2 == d' /proc/self/mounts | wc -l)"
rm -rf "$w"
