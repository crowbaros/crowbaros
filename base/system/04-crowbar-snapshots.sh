[ -n "$IS_CONTAINER" ] && return 0
while ! /usr/local/sbin/crowbar-snapshot-mounts; do
  msg_warn "Cannot mount the permanent home. Repair storage before starting the desktop."
  emergency_shell
done
