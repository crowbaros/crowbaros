[ -n "$IS_CONTAINER" ] && return 0
msg "Keeping the kernel's records of the last panic..."
/usr/local/sbin/crowbar-keep-panic-records || msg_warn "The kernel's records of the last panic could not be kept"
if [ -f /var/log/dmesg.log ]; then
  chgrp socklog /var/log/dmesg.log && chmod 0640 /var/log/dmesg.log
fi
