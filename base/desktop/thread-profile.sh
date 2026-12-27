#!/bin/sh
# Sourced by the browsers' start scripts, with `browser` naming the caller and its arguments in "$@": sets `thread`,
# empty for the person, and for a thread `thread_dir`, the 0700 folder Lever removes with it, and `custom_profile`,
# the folder the arguments name, if any. One that would open the person's profile instead is refused.
is_linked() {
  [ -L "$1" ] || [ -L "$1/Default" ]
}

refuse_profile() {
  echo "$browser: a thread cannot use this profile: $1. Give --user-data-dir=FOLDER, or leave it out" >&2
  exit 64
}

check_profile() {
  case "$1" in
    ''|*[[:space:]]) refuse_profile 'it names no folder' ;;
  esac
  for part in "$1" "$1/Default"; do
    part=$(readlink -m -- "$part") || refuse_profile "$1"
    for config in "$HOME/.config" "${XDG_CONFIG_HOME:-$HOME/.config}" "${CHROME_CONFIG_HOME:-$HOME/.config}"; do
      for persons in "$config/google-chrome" "$config/chromium" "$config/BraveSoftware" "$config/microsoft-edge" \
        "$HOME/.local/state/crowbaros/agent-browser" "${CHROME_USER_DATA_DIR:-$config/google-chrome}"; do
        persons=$(readlink -m -- "$persons")
        case "$part/" in
          "$persons"/*) refuse_profile "$1 is the person's" ;;
        esac
      done
    done
  done
  (umask 077 && mkdir -p -- "$1") 2>/dev/null
  [ -d "$1" ] && [ -w "$1" ] && [ -x "$1" ] || refuse_profile "$1 is not a folder it can write"
}

thread=${CROWBAR_THREAD_ID:-}
if [ -n "$thread" ]; then
  case "$thread" in
    .*|*[!A-Za-z0-9._-]*)
      echo "$browser: CROWBAR_THREAD_ID is not a thread's ID: $thread" >&2
      exit 64 ;;
  esac
  if [ "${#thread}" -gt 128 ] || [ -z "${HOME:-}" ]; then
    echo "$browser: no profile for thread $thread" >&2
    exit 64
  fi
  custom_profile=
  for arg do
    case "$arg" in
      --) break ;;
      --user-data-dir=*)
        check_profile "${arg#*=}"
        custom_profile=${arg#*=} ;;
      *)
        option=${arg#"${arg%%[![:space:]-]*}"}
        case "$option" in
          "$arg") ;;
          user-data-dir|user-data-dir[=[:space:]]*) refuse_profile "$arg" ;;
        esac ;;
    esac
  done
  thread_dir="$HOME/.local/state/crowbaros/threads/$thread"
  if [ -L "${thread_dir%/*}" ] || [ -L "$thread_dir" ] || is_linked "$thread_dir/$browser"; then
    echo "$browser: a folder in $thread_dir/$browser is a link" >&2
    exit 64
  fi
  (umask 077 && mkdir -p "$thread_dir") || exit 1
  export BREAKPAD_DUMP_LOCATION="$thread_dir/$browser-crashes"
fi
