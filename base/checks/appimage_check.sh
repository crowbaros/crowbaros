#!/bin/sh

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

out=$(timeout 60 "$w/check.AppImage" </dev/null 2>&1)
echo "rc $?"
printf '%s\n' "$out" | sed 's/^/run /'
appdir=$(printf '%s\n' "$out" | sed -n 's/^appdir //p')
echo "left $(awk -v d="$appdir" '$2 == d' /proc/self/mounts | wc -l)"
rm -rf "$w"
