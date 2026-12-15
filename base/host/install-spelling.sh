#!/bin/sh
# SPDX-License-Identifier: MIT
set -eu
dest="$1/usr/share/crowbaros/spelling"
install -d -m 755 "$dest"
install -m 644 "$SPELLING_AFF" "$dest/en_US.aff"
install -m 644 "$SPELLING_DIC" "$dest/en_US.dic"
install -m 644 "$SPELLING_NOTICE" "$dest/README_en_US.txt"
install -m 644 "$DESKTOP/spelling/crowbaros.txt" "$dest/crowbaros.txt"
install -d "$1/usr/share/licenses/crowbaros"
ln -sfn ../../crowbaros/spelling/README_en_US.txt "$1/usr/share/licenses/crowbaros/README_en_US.txt"
(cd "$dest" && sha256sum --strict --check -) < "$DESKTOP/spelling/SHA256SUMS"
