#!/bin/sh
# SPDX-License-Identifier: MIT
set -eu

collection="$1/libs/crowbar-theme/collection"
share="$2/usr/share"
licenses="$share/licenses/crowbaros"
fonts="$1/libs/crowbar-ui/fonts"
install -D -m 644 "$1/LICENSE" "$licenses/themes.LICENSE"
install -m 644 "$fonts/IBMPlexMono-OFL.txt" "$fonts/Manrope-OFL.txt" "$licenses/"

install_family() {
  case "$1" in ''|*[!a-z0-9-]*) echo "Invalid theme family" >&2; exit 1 ;; esac
  src="$collection/$1"
  dest="$share/crowbaros/themes/collection/$1"
  expected=$2
  shift 2
  install -d "$dest/wallpapers"
  install -m 644 "$src/theme.json" "$dest/"
  for notice do
    [ -n "$notice" ] || continue
    case "${notice#notices/}" in
      ''|.*|*[!a-zA-Z0-9.-]*) echo "Invalid notice path for ${src##*/}" >&2; exit 1 ;;
    esac
    install -D -m 644 "$src/$notice" "$dest/$notice"
  done
  set -- "$src"/wallpapers/*.webp
  if [ "$#" -ne "$expected" ]; then
    echo "Expected $expected wallpapers for ${src##*/}" >&2
    exit 1
  fi
  install -m 644 "$@" "$dest/wallpapers/"
}

while IFS= read -r family; do
  install_family "$family" 5
done < "$collection/originals.txt"
while read -r family first second; do
  test -n "$first" || { echo "Missing theme notice" >&2; exit 1; }
  install_family "$family" 2 "$first" "$second"
done < "$collection/community.txt"
