#!/bin/sh
set -eu
dir=$1
shift
version=$(pkg-config --modversion fontconfig)
flags=$(pkg-config --libs --cflags fontconfig)
if [ "$#" -gt 0 ]; then
  libraries=$(sha256sum "$@")
  flags="$flags $libraries"
fi
key=$(printf '%s\n' "$version" "$flags" | sha256sum | cut -c1-16)
tool="$dir/pkg-config-$key"
tmp=$(mktemp "$dir/pkg-config.XXXXXX")
cat > "$tmp" <<'SH'
#!/bin/sh
case " $* " in *" fontconfig "*) unset PKG_CONFIG_ALLOW_SYSTEM_LIBS ;; esac
exec pkg-config "$@"
SH
chmod +x "$tmp"
mv -f "$tmp" "$tool"
printf '%s\n' "$tool"
