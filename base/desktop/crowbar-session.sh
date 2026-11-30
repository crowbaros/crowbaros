# The person's runtime directory, session bus, and PATH, for a login at a
# console, over SSH, or through `su -l`. The launcher service makes the
# directory and starts the bus there, as it does for every app (ADR 0041).
# What the login already has is kept. PATH gets the person's ~/.local/bin
# first, where `crowbar-install` links a vendor app's command (ADR 0040), as
# the launcher's PATH for an app has it; `login`, `su`, or sshd set the rest.
# Base puts the person's user ID in place of the mark.
if [ "$(id -u)" = @PERSON_UID@ ]; then
  XDG_RUNTIME_DIR=${XDG_RUNTIME_DIR:-/run/user/@PERSON_UID@}
  DBUS_SESSION_BUS_ADDRESS=${DBUS_SESSION_BUS_ADDRESS:-unix:path=/run/user/@PERSON_UID@/bus}
  if [ -n "${HOME:-}" ]; then
    case "${PATH:-}" in
      "$HOME/.local/bin" | "$HOME/.local/bin:"*) ;;
      *) PATH=$HOME/.local/bin${PATH:+:$PATH} ;;
    esac
  fi
  export XDG_RUNTIME_DIR DBUS_SESSION_BUS_ADDRESS PATH
fi
