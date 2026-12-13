#!/bin/sh
# SPDX-License-Identifier: MIT
set -eu

collection="$1/libs/crowbar-theme/collection"
share="$2/usr/share"
install -D -m 644 "$1/LICENSE" "$share/licenses/crowbaros/themes.LICENSE"
while IFS= read -r family; do
  case "$family" in ''|*[!a-z0-9-]*) exit 1 ;; esac
  src="$collection/$family"
  dest="$share/crowbaros/themes/collection/$family"
  install -d "$dest/wallpapers"
  install -m 644 "$src/theme.json" "$dest/"
  install -m 644 "$src"/wallpapers/*.webp "$dest/wallpapers/"
done < "$collection/originals.txt"
