#!/usr/bin/env python3
"""Place a sparse partition image into a disk image at a MiB offset.

Uses SEEK_DATA/SEEK_HOLE to skip holes and os.copy_file_range() to copy each
data extent. On Btrfs (including CI's loop Btrfs mount), copy_file_range at a
4 KiB-aligned offset shares extents by reference (CoW reflink) without copying
gigabytes of data; on other filesystems it performs an in-kernel sparse copy.
"""
import errno
import os
import sys

# Chunk size for copy_file_range (128 MiB, 4 KiB-aligned).
CHUNK = 128 * 1024 * 1024


def copy_extent(src_fd, dst_fd, src_off, dst_off, length):
    remaining = length
    s_off = src_off
    d_off = dst_off
    while remaining > 0:
        step = min(remaining, CHUNK)
        try:
            copied = os.copy_file_range(src_fd, dst_fd, step, offset_src=s_off, offset_dst=d_off)
        except OSError as err:
            if err.errno not in (errno.EXDEV, errno.ENOSYS, errno.EOPNOTSUPP, errno.EINVAL):
                raise
            # Fallback to userspace pread/pwrite when copy_file_range is unavailable.
            buf = os.pread(src_fd, min(step, 4 * 1024 * 1024), s_off)
            if not buf:
                break
            written = 0
            while written < len(buf):
                written += os.pwrite(dst_fd, buf[written:], d_off + written)
            copied = written
        if copied == 0:
            break
        s_off += copied
        d_off += copied
        remaining -= copied


def place(src_path, dst_path, offset_mib):
    dst_base = int(offset_mib) * 1024 * 1024
    with open(src_path, "rb") as src, open(dst_path, "r+b") as dst:
        src_fd = src.fileno()
        dst_fd = dst.fileno()
        size = os.fstat(src_fd).st_size
        pos = 0
        while pos < size:
            try:
                data_start = os.lseek(src_fd, pos, os.SEEK_DATA)
            except OSError as err:
                if err.errno == errno.ENXIO:
                    break  # Remaining tail is all sparse holes.
                # Filesystem does not support SEEK_DATA: copy the rest straight through.
                copy_extent(src_fd, dst_fd, pos, dst_base + pos, size - pos)
                break
            if data_start >= size:
                break
            try:
                hole_start = os.lseek(src_fd, data_start, os.SEEK_HOLE)
            except OSError:
                hole_start = size
            extent_len = min(hole_start, size) - data_start
            if extent_len > 0:
                copy_extent(src_fd, dst_fd, data_start, dst_base + data_start, extent_len)
            pos = hole_start


if __name__ == "__main__":
    if len(sys.argv) != 4:
        raise SystemExit(f"usage: {sys.argv[0]} SRC DST OFFSET_MIB")
    place(sys.argv[1], sys.argv[2], sys.argv[3])
