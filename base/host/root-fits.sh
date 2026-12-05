#!/bin/sh
# Stop the build when the root filesystem is larger than its partition.
# mkfs.btrfs --rootdir lays out its chunks to fit what the root holds, and
# grows the image file when they need more than it was given. A root that
# grew past its partition is cut off by it, and the image does not boot.
# Usage: root-fits.sh ROOT_IMAGE ROOT_GIB
set -eu
size=$(stat -c %s "$1")
limit=$(($2 * 1024 * 1024 * 1024))
if [ "$size" -gt "$limit" ]; then
  echo "The root filesystem is $size bytes, more than its $2 GiB partition ($limit bytes):" \
    "raise root_gib in base/config.json" >&2
  exit 1
fi
