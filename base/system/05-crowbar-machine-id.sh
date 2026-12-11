crowbar_machine_id="${CROWBAR_MACHINE_ID_ROOT:-}/etc/machine-id"
crowbar_machine_id_now=$(cat "$crowbar_machine_id" 2>/dev/null || :)
case $crowbar_machine_id_now in
  *[!0-9a-f]*|'') crowbar_machine_id_now= ;;
esac
if [ "${#crowbar_machine_id_now}" -ne 32 ]; then
  msg "Writing this machine's ID..."
  { tr -d '-' < /proc/sys/kernel/random/uuid > "$crowbar_machine_id.new" \
      && chmod 444 "$crowbar_machine_id.new" \
      && mv -f "$crowbar_machine_id.new" "$crowbar_machine_id"; } \
    || msg_warn "This machine's ID could not be written"
fi
install -d "${CROWBAR_MACHINE_ID_ROOT:-}/var/lib/dbus" \
  && ln -sfn /etc/machine-id "${CROWBAR_MACHINE_ID_ROOT:-}/var/lib/dbus/machine-id" \
  || msg_warn "D-Bus could not be pointed at this machine's ID"
unset crowbar_machine_id crowbar_machine_id_now
