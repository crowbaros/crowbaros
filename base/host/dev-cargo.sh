#!/bin/sh
set -eu
launcher=$(/usr/bin/readlink -f "$0")
tools=${launcher%/*}
tool=${0##*/}
if [ "$tool" = cargo ]; then
    bin=${0%/*}
    home=${HOME:-${bin%/.local/bin}}
    export PATH="$tools/rust/bin:$bin:$PATH:${CARGO_HOME:-$home/.cargo}/bin"
    exec "$tools/rust/bin/cargo" "$@"
fi
export KANI_HOME="$tools/kani"
export PATH="$KANI_HOME/toolchain/bin:$PATH"
export CARGO="$KANI_HOME/toolchain/bin/cargo"
exec "$KANI_HOME/bin/$tool" "$@"
