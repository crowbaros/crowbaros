#!/bin/sh
# SPDX-License-Identifier: MIT
# Install CrowbarOS desktop assets, service definitions, system hooks, skills,
# spelling dictionaries, names of Void's apps, and bundled OpenCode into a
# target root ($1, "/" for the live system) for both Base image assembly and
# live-apply.
set -eu

if [ "$#" -lt 2 ]; then
  echo "usage: $0 ROOT_DIR MODE [MODE...]" >&2
  exit 2
fi

TARGET_ROOT=$1
shift
case "$TARGET_ROOT" in
  /) R="" ;;
  */) R="${TARGET_ROOT%/}" ;;
  *) R="$TARGET_ROOT" ;;
esac
ROOT_ARG="${R:-/}"

REPO_ROOT="${REPO_ROOT:-$(cd "$(dirname "$0")/../.." && pwd)}"
DESKTOP="${DESKTOP:-$REPO_ROOT/base/desktop}"
PERSON_UID="${PERSON_UID:-1003}"
SV="$R/etc/runit/runsvdir/default"
OFFERED="$R/var/lib/crowbaros/offered-services"
OFFERED_BEFORE_THE_RECORD="agetty-ttyS0 dhcpcd sshd socklog-unix nanoklogd dbus iwd bluetoothd seatd"
SYSTEM_SERVICES="agetty-ttyS0 dhcpcd sshd socklog-unix nanoklogd dbus iwd bluetoothd seatd chronyd"

run_in_root() {
  if [ -n "$R" ]; then
    chroot "$R" "$@"
  else
    "$@"
  fi
}

install_bin() {
  mode=$1
  src=$2
  dst=$3
  dir=$(dirname "$dst")
  base=$(basename "$dst")
  install -d "$dir"
  tmp="$dir/.$base.new.$$"
  install -m "$mode" "$src" "$tmp"
  mv -f "$tmp" "$dst"
}

install_system() {
  install_bin 755 "$REPO_ROOT/base/system/grow-root" "$R/usr/local/sbin/crowbar-grow-root"
  install -d "$R/etc/runit/core-services"
  cat > "$R/etc/runit/core-services/04-crowbar-grow-root.sh" <<'GROW'
[ -n "$IS_CONTAINER" ] && return 0
msg "Growing the root to fill its disk..."
/usr/local/sbin/crowbar-grow-root || msg_warn "The root could not grow to fill its disk"
GROW

  install_bin 755 "$REPO_ROOT/base/system/snapshot-mounts" "$R/usr/local/sbin/crowbar-snapshot-mounts"
  install_bin 755 "$REPO_ROOT/base/system/log-mounts" "$R/usr/local/sbin/crowbar-log-mounts"
  install -m 644 "$REPO_ROOT/base/system/04-crowbar-store-logs.sh" "$R/etc/runit/core-services/04-crowbar-store-logs.sh"
  install -m 644 "$REPO_ROOT/base/system/04-crowbar-snapshots.sh" "$R/etc/runit/core-services/04-crowbar-snapshots.sh"
  install -m 644 "$REPO_ROOT/base/system/04-crowbar-zram.sh" "$R/etc/runit/core-services/04-crowbar-zram.sh"
  install -m 644 "$REPO_ROOT/base/system/05-crowbar-yolo.sh" "$R/etc/runit/core-services/05-crowbar-yolo.sh"
  install -m 644 "$REPO_ROOT/base/system/05-crowbar-machine-id.sh" "$R/etc/runit/core-services/05-crowbar-machine-id.sh"
  install -m 644 "$REPO_ROOT/base/system/05-crowbar-system-bus.sh" "$R/etc/runit/core-services/05-crowbar-system-bus.sh"
  install_bin 755 "$REPO_ROOT/base/system/keep-panic-records" "$R/usr/local/sbin/crowbar-keep-panic-records"
  install -m 644 "$REPO_ROOT/base/system/98-crowbar-diagnostics.sh" "$R/etc/runit/core-services/98-crowbar-diagnostics.sh"
  install_bin 755 "$REPO_ROOT/base/system/keep-core" "$R/usr/local/sbin/crowbar-keep-core"
  install_bin 755 "$REPO_ROOT/base/system/kernel-boot-menu" "$R/etc/kernel.d/post-install/90-crowbar-boot-menu"
  install -D -m 644 "$REPO_ROOT/base/system/sysctl.conf" "$R/etc/sysctl.d/30-crowbaros.conf"
  install -D -m 644 "$REPO_ROOT/base/system/gitconfig" "$R/etc/gitconfig"

  if [ -n "${NVIDIA_OPTIONS:-}" ]; then
    install -d "$R/etc/modprobe.d"
    echo "options nvidia $NVIDIA_OPTIONS" > "$R/etc/modprobe.d/crowbaros-nvidia.conf"
  fi

  install_bin 755 "$DESKTOP/zzz-lock" "$R/etc/zzz.d/suspend/50-crowbar-lock"
  install_bin 755 "$DESKTOP/zzz-clock" "$R/etc/zzz.d/resume/50-crowbar-clock"
  install -D -m 440 "$DESKTOP/sudoers" "$R/etc/sudoers.d/10-crowbaros"
  install_bin 755 "$DESKTOP/power" "$R/usr/local/bin/reboot"
  ln -sfn reboot "$R/usr/local/bin/poweroff"
  run_in_root visudo -cq

  if [ ! -e "$R/etc/localtime" ] && [ ! -L "$R/etc/localtime" ]; then
    ln -s /usr/share/zoneinfo/UTC "$R/etc/localtime"
  fi

  install -D -m 644 "$DESKTOP/crowbar-session.sh" "$R/etc/profile.d/crowbar-session.sh"
  sed -i "s/@PERSON_UID@/$PERSON_UID/g" "$R/etc/profile.d/crowbar-session.sh"
}

install_services() {
  install -d "$SV"
  install -D -m 644 "$DESKTOP/crowbar-identity.conf" "$R/usr/share/dbus-1/system.d/crowbar-identity.conf"
  for service in compositor shell launcher unlock identity ctrl-alt-del root-helper lever pipewire monitor-status apps transfer recorder vendor-updates zone-suggestions; do
    install -D -m 755 "$DESKTOP/$service-run" "$R/etc/sv/crowbar-$service/run"
    install -D -m 755 "$DESKTOP/log-run" "$R/etc/sv/crowbar-$service/log/run"
    ln -sfn "/etc/sv/crowbar-$service" "$SV/crowbar-$service"
  done
  install -D -m 755 "$DESKTOP/remote-run" "$R/etc/sv/crowbar-remote/run"
  install -D -m 755 "$DESKTOP/log-run" "$R/etc/sv/crowbar-remote/log/run"
  install -m 755 "$DESKTOP/compositor-finish" "$R/etc/sv/crowbar-compositor/finish"
  install -m 755 "$DESKTOP/pipewire-finish" "$R/etc/sv/crowbar-pipewire/finish"
  install -m 755 "$DESKTOP/apps-finish" "$R/etc/sv/crowbar-apps/finish"
  enable_system_services
}

enable_system_services() {
  if [ ! -e "$OFFERED" ]; then
    install -d "$(dirname "$OFFERED")"
    for service in $OFFERED_BEFORE_THE_RECORD; do echo "$service"; done > "$OFFERED.new"
    mv -f "$OFFERED.new" "$OFFERED"
  fi
  for service in $SYSTEM_SERVICES; do
    if [ ! -e "$SV/$service" ] && [ ! -L "$SV/$service" ]; then
      if grep -qxF "$service" "$OFFERED"; then
        echo "$service: off on this machine; left off"
        continue
      fi
      if [ ! -d "$R/etc/sv/$service" ]; then
        echo "$service: not turned on, since its package is not installed" >&2
        [ -z "${REQUIRE_SERVICES:-}" ] || exit 1
        continue
      fi
      ln -s "/etc/sv/$service" "$SV/$service"
      echo "$service: turned on"
    fi
    if ! grep -qxF "$service" "$OFFERED"; then
      { cat "$OFFERED"; echo "$service"; } > "$OFFERED.new"
      mv -f "$OFFERED.new" "$OFFERED"
    fi
  done
}

install_helpers() {
  install -d "$R/usr/local/bin"
  for helper in unlock shell-connect ctrl-alt-del snapshots root-helper boot-kernel log-limit; do
    ln -sfn crowbar-helpers "$R/usr/local/bin/crowbar-$helper"
  done
}

install_assets() {
  install -D -m 644 "$DESKTOP/starship.LICENSE" "$R/usr/share/licenses/crowbaros/starship.LICENSE"

  install_helpers

  install -d "$R/usr/share/crowbaros/recipes"
  install -m 644 "$REPO_ROOT"/libs/crowbar-actions/recipes/*.toml "$R/usr/share/crowbaros/recipes/"
  install -m 644 "$REPO_ROOT"/libs/crowbar-actions/recipes/*.png "$R/usr/share/crowbaros/recipes/"
  install -m 644 "$REPO_ROOT"/libs/crowbar-actions/recipes/*.svg "$R/usr/share/crowbaros/recipes/"
  install -m 644 "$REPO_ROOT"/libs/crowbar-actions/recipes/*.LICENSE "$R/usr/share/crowbaros/recipes/"
  install -m 644 "$REPO_ROOT/libs/crowbar-actions/recipes/ICONS.md" "$R/usr/share/crowbaros/recipes/"
  install -d "$R/usr/share/crowbaros/system-files"
  install -m 644 "$REPO_ROOT"/libs/crowbar-actions/system-files/*.json "$R/usr/share/crowbaros/system-files/"
  python3 -c 'import json, sys; print("\n".join(json.load(open(sys.argv[1]))["packages"]))' \
    "$REPO_ROOT/base/config.json" > "$R/usr/share/crowbaros/base-packages"
  chmod 644 "$R/usr/share/crowbaros/base-packages"

  install -D -m 644 "$DESKTOP/org.freedesktop.Notifications.service" \
    "$R/usr/share/dbus-1/services/org.freedesktop.Notifications.service"
  install -D -m 644 "$DESKTOP/gtk-3.0-settings.ini" "$R/etc/gtk-3.0/settings.ini"
  install -D -m 644 "$DESKTOP/crowbaros-portals.conf" "$R/usr/share/xdg-desktop-portal/crowbaros-portals.conf"
  install -D -m 644 "$DESKTOP/crowbar.portal" "$R/usr/share/xdg-desktop-portal/portals/crowbar.portal"
  install -D -m 644 "$DESKTOP/org.freedesktop.impl.portal.desktop.crowbar.service" \
    "$R/usr/share/dbus-1/services/org.freedesktop.impl.portal.desktop.crowbar.service"

  install -d "$R/usr/share/crowbaros-shell" "$R/usr/share/applications" "$R/usr/share/fonts/crowbaros" "$R/usr/share/icons/default"
  install -m 644 "$REPO_ROOT/apps/shell/assets/wallpaper.png" "$REPO_ROOT/apps/shell/assets/nightwatch.png" "$REPO_ROOT/apps/shell/assets/mark.png" "$REPO_ROOT/apps/shell/assets/quiet-signal.png" "$R/usr/share/crowbaros-shell/"
  install -m 644 "$REPO_ROOT/apps/studio-settings/packaging/com.crowbaros.StudioSettings.desktop" "$R/usr/share/applications/"
  install -m 644 "$REPO_ROOT/apps/lever-settings/packaging/com.crowbaros.LeverSettings.desktop" "$R/usr/share/applications/"
  install -m 644 "$REPO_ROOT/apps/editor/packaging/com.crowbaros.Editor.desktop" "$R/usr/share/applications/"
  install -m 644 "$REPO_ROOT/apps/monitor/packaging/com.crowbaros.Monitor.desktop" "$R/usr/share/applications/"
  install -m 644 "$REPO_ROOT/apps/viewer/packaging/com.crowbaros.Viewer.desktop" "$R/usr/share/applications/"
  install -m 644 "$REPO_ROOT/apps/software/packaging/com.crowbaros.Software.desktop" "$R/usr/share/applications/"
  install -m 644 "$REPO_ROOT/apps/theme-studio/packaging/com.crowbaros.ThemeStudio.desktop" "$R/usr/share/applications/"
  install -m 644 "$REPO_ROOT/apps/calc/packaging/com.crowbaros.Calc.desktop" "$R/usr/share/applications/"
  install -m 644 "$REPO_ROOT/apps/files/packaging/com.crowbaros.Files.desktop" "$R/usr/share/applications/"
  install -m 644 "$REPO_ROOT/apps/transfer/packaging/com.crowbaros.Transfer.desktop" "$R/usr/share/applications/"
  install -m 644 "$DESKTOP/com.crowbaros.AgentSignIn.desktop" "$R/usr/share/applications/"
  install -d "$R/usr/share/icons/hicolor/scalable/apps"
  install -m 644 "$DESKTOP"/icons/*.svg "$R/usr/share/icons/hicolor/scalable/apps/"
  install -d "$R/usr/share/crowbaros/themes"
  cp -a "$DESKTOP/themes/." "$R/usr/share/crowbaros/themes/"
  sh "$REPO_ROOT/base/host/install-originals.sh" "$REPO_ROOT" "$ROOT_ARG"
  install -m 644 "$REPO_ROOT/libs/crowbar-ui/fonts/IBMPlexMono-Regular.ttf" "$REPO_ROOT"/libs/crowbar-ui/fonts/Manrope-*.ttf "$R/usr/share/fonts/crowbaros/"
  if [ -z "${CROWBAR_SKIP_FC_CACHE:-}" ]; then
    run_in_root fc-cache -f
  fi

  install -D -m 644 "$DESKTOP/foot.ini" "$R/etc/xdg/foot/foot.ini"
  install_bin 755 "$DESKTOP/crowbar-foot-pipe" "$R/usr/local/bin/crowbar-foot-pipe"
  install -d "$R/etc/pipewire/pipewire.conf.d" "$R/etc/alsa/conf.d"
  ln -sfn /usr/share/examples/wireplumber/10-wireplumber.conf "$R/etc/pipewire/pipewire.conf.d/10-wireplumber.conf"
  ln -sfn /usr/share/examples/pipewire/20-pipewire-pulse.conf "$R/etc/pipewire/pipewire.conf.d/20-pipewire-pulse.conf"
  ln -sfn /usr/share/alsa/alsa.conf.d/50-pipewire.conf "$R/etc/alsa/conf.d/50-pipewire.conf"
  ln -sfn /usr/share/alsa/alsa.conf.d/99-pipewire-default.conf "$R/etc/alsa/conf.d/99-pipewire-default.conf"
  install -D -m 644 "$DESKTOP/mpv.conf" "$R/etc/mpv/mpv.conf"
  install_bin 755 "$DESKTOP/xdg-open" "$R/usr/local/bin/xdg-open"
  install_bin 755 "$DESKTOP/blender-wrapper" "$R/usr/local/bin/blender"
  install -D -m 644 "$DESKTOP/thread-profile.sh" "$R/usr/local/lib/crowbaros/thread-profile.sh"
  install_bin 755 "$DESKTOP/chromium-wrapper" "$R/usr/local/bin/chromium"
  install_bin 755 "$DESKTOP/google-chrome-start" "$R/usr/local/lib/crowbaros/start/google-chrome"
  install_bin 755 "$DESKTOP/chromium-based-start" "$R/usr/local/lib/crowbaros/start/chromium-based"
  install_bin 755 "$DESKTOP/zen-start" "$R/usr/local/lib/crowbaros/start/zen"
  install -D -m 644 "$DESKTOP/agent-sign-in.html" "$R/usr/share/crowbaros/agent-browser/sign-in.html"
  install_bin 755 "$DESKTOP/crowbar-quote-native-host" "$R/usr/local/lib/crowbaros/crowbar-quote-native-host"
  python3 "$REPO_ROOT/base/host/pack-crx3.py" --source "$DESKTOP/chromium-quote" --root "$ROOT_ARG"
  install -D -m 644 "$DESKTOP/mimeapps.list" "$R/etc/xdg/mimeapps.list"
  if [ -f "$R/usr/share/applications/chromium.desktop" ]; then
    sed -i 's|^Exec=\(/usr/bin/\)\?chromium\b|Exec=/usr/local/bin/chromium|g' "$R/usr/share/applications/chromium.desktop"
  fi
  printf '[Icon Theme]\nInherits=Vanilla-DMZ\n' > "$R/usr/share/icons/default/index.theme"
}

replace_folder() {
  live="$1/$2"
  next="$1/.$2.new"
  last="$1/.$2.old"
  shift 2
  rm -rf "$next"
  install -d -m 755 "$next"
  cp -R "$@" "$next/"
  find "$next" -type d -exec chmod 755 {} +
  find "$next" -type f -exec chmod 644 {} +
  rm -rf "$last"
  if [ -e "$live" ]; then mv "$live" "$last"; fi
  mv "$next" "$live"
  rm -rf "$last"
}

install_skills() {
  install -d -m 755 "$R/usr/share/crowbaros/skills"
  person_name="${PERSON:-}"
  if [ -z "$person_name" ] && [ -z "$R" ]; then
    person_name=$(getent passwd "$PERSON_UID" | cut -d: -f1 || true)
  fi
  if [ -n "$person_name" ] && [ -d "$R/home/$person_name" ]; then
    install -d -m 755 "$R/home/$person_name/.agents/skills"
  fi
  for skill in "$DESKTOP"/skills/*; do
    [ -d "$skill" ] || continue
    skill_name=$(basename "$skill")
    replace_folder "$R/usr/share/crowbaros/skills" "$skill_name" "$skill/."
    if [ -n "$person_name" ] && [ -d "$R/home/$person_name/.agents/skills" ]; then
      link="$R/home/$person_name/.agents/skills/$skill_name"
      if [ ! -e "$link" ] && [ ! -L "$link" ]; then
        ln -s "/usr/share/crowbaros/skills/$skill_name" "$link"
      fi
    fi
  done
  if [ -n "$person_name" ] && [ -d "$R/home/$person_name/.agents" ] && [ -z "${CROWBAR_SKIP_CHOWN:-}" ]; then
    run_in_root chown -Rh "$person_name:$person_name" "/home/$person_name/.agents"
  fi
}

install_spelling() {
  sh "$REPO_ROOT/base/host/install-spelling.sh" "$ROOT_ARG"
}

install_void_apps() {
  install -d -m 755 "$R/usr/share/crowbaros"
  replace_folder "$R/usr/share/crowbaros" void-apps \
    "$VOID_APPS/README" "$VOID_APPS/apps.json" "$VOID_APPS/SOURCES.tsv" "$VOID_APPS/icons" "$VOID_APPS/licenses"
}

list_base_apps() {
  if [ "$(realpath "$ROOT_ARG")" = / ]; then
    echo "base-apps lists what comes with an image: a running system has the person's apps too" >&2
    exit 2
  fi
  install -d "$R/usr/share/crowbaros"
  for folder in "$R/usr/local/share/applications" "$R/usr/share/applications"; do
    [ ! -d "$folder" ] || find "$folder" -name '*.desktop' -printf '%P\n'
  done | tr / - | LC_ALL=C sort -u > "$R/usr/share/crowbaros/base-apps"
  chmod 644 "$R/usr/share/crowbaros/base-apps"
}

install_opencode() {
  install_bin 755 "$OPENCODE" "$R/usr/local/bin/opencode"
  install -D -m 644 "$OPENCODE_LICENSE" "$R/usr/share/licenses/opencode/LICENSE"
}

for mode in "$@"; do
  case "$mode" in
    all)
      install_system
      install_services
      install_assets
      install_skills
      install_spelling
      install_void_apps
      install_opencode
      ;;
    system) install_system ;;
    services) install_services ;;
    helpers) install_helpers ;;
    assets) install_assets ;;
    skills) install_skills ;;
    spelling) install_spelling ;;
    void-apps) install_void_apps ;;
    opencode) install_opencode ;;
    base-apps) list_base_apps ;;
    *)
      echo "unknown install mode: $mode" >&2
      exit 2
      ;;
  esac
done
