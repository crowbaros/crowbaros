[ -n "$IS_CONTAINER" ] && return 0
/usr/local/sbin/crowbar-log-mounts || msg_warn "The logs could not be kept outside system snapshots; they are in this system's root"
