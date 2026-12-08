#!/bin/sh
# mkfs.btrfs --rootdir grows the image file past its target size if needed, which would truncate at the partition.
set -eu
size=$(stat -c %s "$1")
limit=$(($2 * 1024 * 1024 * 1024))
if [ "$size" -gt "$limit" ]; then
  echo "The root filesystem is $size bytes, more than its $2 GiB partition ($limit bytes):" \
    "raise root_gib in base/config.json" >&2
  exit 1
fi
