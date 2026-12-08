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
