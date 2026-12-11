[ -n "$IS_CONTAINER" ] && return 0

crowbar_zram_root=${CROWBAR_ZRAM_ROOT:-}
crowbar_zram_sys=$crowbar_zram_root/sys/block/zram0
crowbar_zram_kib=$(awk '/^MemTotal:/ { half = int($2 / 2); print (half < 8388608 ? half : 8388608) }' \
  "$crowbar_zram_root/proc/meminfo" 2>/dev/null)

crowbar_zram_swap() {
  [ -n "$crowbar_zram_kib" ] && [ "$crowbar_zram_kib" -gt 0 ] || return 1
  modprobe zram || return 1
  [ -w "$crowbar_zram_sys/disksize" ] || return 1
  if grep -qw 'lzo-rle' "$crowbar_zram_sys/comp_algorithm" 2>/dev/null; then
    echo lzo-rle > "$crowbar_zram_sys/comp_algorithm" || msg_warn "zram keeps the kernel's own compression"
  fi
  echo $((crowbar_zram_kib * 1024)) > "$crowbar_zram_sys/disksize" &&
    mkswap "$crowbar_zram_root/dev/zram0" >/dev/null &&
    swapon -p 100 --discard=pages "$crowbar_zram_root/dev/zram0"
}

msg "Setting up compressed swap in memory (zram)..."
crowbar_zram_swap || msg_warn "Compressed swap in memory (zram) could not be set up"
unset -f crowbar_zram_swap
unset crowbar_zram_root crowbar_zram_sys crowbar_zram_kib
