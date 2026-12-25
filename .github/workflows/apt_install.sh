#!/bin/bash
# Installs Ubuntu packages. A mirror that has not sent them all within LIMIT
# seconds gives way to the next one, which goes on from what already arrived.
# When every mirror is slow, the last one is waited for.
set -euo pipefail

if [ "${CI:-}" != true ]; then
  echo "This replaces the machine's package sources, so it runs only in CI." >&2
  exit 1
fi

limit=${LIMIT:-60}
sources=${SOURCES:-/etc/apt/sources.list.d/ubuntu.sources}
mirrors=(as-configured http://archive.ubuntu.com/ubuntu https://mirrors.edge.kernel.org/ubuntu)

use() {
  local release
  release=$(. /etc/os-release && echo "${VERSION_CODENAME:-}")
  sudo rm -f /etc/apt/sources.list
  sudo tee "$sources" > /dev/null <<EOF
Types: deb
URIs: $1
Suites: $release $release-updates $release-security
Components: main restricted universe multiverse
Signed-By: /usr/share/keyrings/ubuntu-archive-keyring.gpg
EOF
}

download() {
  sudo timeout "$limit" apt-get update -q &&
    sudo timeout "$limit" apt-get install -y -q --no-install-recommends --download-only "$@"
}

for mirror in "${mirrors[@]}"; do
  if [ "$mirror" != as-configured ]; then use "$mirror"; fi
  if download "$@"; then break; fi
  echo "::warning title=Slow package mirror::Packages did not arrive in time from this mirror: $mirror"
done
sudo apt-get install -y -q --no-install-recommends "$@"
