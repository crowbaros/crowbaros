#!/bin/sh
# Sourced by the browsers' start scripts, with `browser` naming the caller: sets `thread`, empty for the person,
# and for a thread `thread_dir`, the 0700 folder Lever removes with it.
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
  thread_dir="$HOME/.local/state/crowbaros/threads/$thread"
  (umask 077 && mkdir -p "$thread_dir") || exit 1
fi
