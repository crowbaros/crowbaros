#!/bin/sh
here=${0%/*}
[ "$*" = --headless ] || exit 2
does=$(cat "$here/does")
{ cat; echo; } >> "$here/asked"
eval "$does"
