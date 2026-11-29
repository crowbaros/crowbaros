# The person's runtime directory and session bus, for a login at a console,
# over SSH, or through `su -l`. The launcher service makes the directory and
# starts the bus there, as it does for every app (ADR 0041). What the login
# already has is kept. Base puts the person's user ID in place of the mark.
if [ "$(id -u)" = @PERSON_UID@ ]; then
  XDG_RUNTIME_DIR=${XDG_RUNTIME_DIR:-/run/user/@PERSON_UID@}
  DBUS_SESSION_BUS_ADDRESS=${DBUS_SESSION_BUS_ADDRESS:-unix:path=/run/user/@PERSON_UID@/bus}
  export XDG_RUNTIME_DIR DBUS_SESSION_BUS_ADDRESS
fi
