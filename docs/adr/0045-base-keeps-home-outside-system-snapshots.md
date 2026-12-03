# Base keeps home outside system snapshots

**Status:** accepted on December 3, 2026, by Jim Martin. Proposed for #369 on December 1, 2026.

The vision calls for a way to undo system changes. Restoring yesterday's
system must preserve today's personal files, including deletions. The original
Base image put both in Btrfs subvolume 5.

## Layout and boot

On a newly built image, runit stage 1 publishes the factory home in
`/.crowbar-store/home`, a permanent subvolume. It binds that subvolume to the
empty `/home` mountpoint before services or logins begin. Failure to mount it
stops startup for repair. Older images with personal files inside their
system root cannot create or restore snapshots through this interface.

The private store is itself a subvolume. A Btrfs system snapshot therefore
contains an empty home mountpoint and excludes the store, even when the
running root is the top level. The helper reaches the store through a private
mount of subvolume 5 on every boot. Listing exposes the labels, creation
times and exclusive qgroup byte counts of up to 128 read-only snapshots.

A restore creates a writable clone in the store. After Btrfs commits the
clone, the helper atomically publishes its path in the GRUB selector. The
standalone EFI program loads the kernel menu, kernel and initramfs from that
root and passes the same subvolume to Linux. The old system keeps running
until reboot. The read-only snapshot remains available for another restore.

## Authority and recovery

Studio Settings runs as the person. Sudo allows a passwordless metadata read
for the exact `crowbar-snapshots list` command. Mutations use the person's
normal sudo authentication and a separate terminal confirmation naming the
target. The helper accepts a bounded label, verifies the mounted roots and
the empty underlying home mountpoint, then operates only inside the
root-owned store. Mutations serialize on a file lock. A pending selection
prevents another mutation until it boots.

The store retains previous system roots. Each restore consumes one of 128
root slots. A crash before the selector is published can leave an unused
clone. A maintainer can inspect the top level offline and remove
`.crowbar-store/selected.cfg` to return to the original root. Home remains
in the permanent store throughout.
