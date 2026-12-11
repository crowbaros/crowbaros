//! The environment of the person's apps. Base's launcher gives it to every
//! app it starts and to the session bus it keeps, and Base's unlock helper
//! gives it to the keyring's daemon, so a program either starts is at the
//! same bus, compositor socket, and locale as one the other starts.

use crate::account::Account;
use crate::graphics_drivers::driver_environment;
use crowbar_ipc::settings_bridge;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The compositor's socket for apps, as Base links it into the person's
/// runtime directory.
const WAYLAND_DISPLAY: &str = "wayland-0";
/// Where Void keeps the system's `LANG`.
pub const LOCALE: &str = "/etc/locale.conf";

/// What GTK, Qt, and Chromium read to offer the tree of their controls on
/// the accessibility bus, as found on Base with GTK 4.22, Qt 6.11, and Chromium 158:
///
/// - GTK 4 offers its tree with nothing set.
/// - Qt 6 offers its tree only with `QT_LINUX_ACCESSIBILITY_ALWAYS_ON`, or
///   when `org.a11y.Status` says a screen reader runs, which no app should be
///   told when none does.
/// - Chromium joins the bus with `ACCESSIBILITY_ENABLED`, and gives its
///   window's frame and nothing inside it. It gives its controls and its
///   pages only with `--force-renderer-accessibility`, which slows every
///   page, and which the person's own Chromium is not given.
///   Base's Chromium wrapper gives it to a Chromium a thread starts, with a
///   profile of the thread's own.
/// - AccessKit on Linux (`accesskit_unix`, which GPUI uses) wakes only while
///   `org.a11y.Status.IsEnabled` on the session bus is true. Setting
///   `IsEnabled` alone leaves `ScreenReaderEnabled` false.
pub const ACCESSIBILITY_ENVIRONMENT: [(&str, &str); 2] = [
    ("QT_LINUX_ACCESSIBILITY_ALWAYS_ON", "1"),
    ("ACCESSIBILITY_ENABLED", "1"),
];

/// The desktop's names in `XDG_CURRENT_DESKTOP`, most particular first.
///
/// `CrowbarOS` comes first, so the portal reads `crowbaros-portals.conf`.
/// `GNOME` follows because Electron picks its password store from the first
/// desktop it knows: with `GNOME` it keeps its key in the person's keyring
/// through libsecret, and with `CrowbarOS` alone it uses its basic store,
/// which reports encryption unavailable.
pub const DESKTOP_NAMES: &str = "CrowbarOS:GNOME";

/// The session bus's socket, in the person's runtime directory.
pub fn session_bus_socket(uid: u32) -> PathBuf {
    PathBuf::from(format!("/run/user/{uid}/bus"))
}

/// The address of a bus at this socket.
pub fn bus_address_at(socket: &Path) -> String {
    format!("unix:path={}", socket.display())
}

/// The session bus's address, which every app and login is given.
pub fn session_bus_address(uid: u32) -> String {
    bus_address_at(&session_bus_socket(uid))
}

/// The system's `LANG`, as Void's locale.conf sets it, or C.UTF-8.
pub fn system_locale(path: &Path) -> String {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    text.lines()
        .filter_map(|line| line.split_once('='))
        .find(|(name, value)| name.trim() == "LANG" && !value.trim().is_empty())
        .map_or_else(
            || "C.UTF-8".into(),
            |(_, value)| value.trim().trim_matches('"').to_string(),
        )
}

/// The `PATH` an app gets: the person's own programs first.
pub fn app_path(person: &Account) -> String {
    format!(
        "{}/.local/bin:/usr/local/sbin:/usr/local/bin:/usr/bin:/usr/sbin:/sbin:/bin",
        person.dir.display()
    )
}

/// What a login gives the person, and what the desktop adds, with the
/// session bus the launcher keeps for them, and what tells an app to offer
/// the tree of its controls on the accessibility bus, and, on a machine with
/// no NVIDIA display device, what keeps NVIDIA's driver out of the app
/// ([`driver_environment`]).
///
/// It sets no `BROWSER`: programs that read it open links there instead of
/// the person's default browser, and `xdg-settings` refuses to change the
/// default while it is set, so a browser's own "Set as default" fails.
pub fn app_environment(person: &Account, locale: &str) -> Vec<(String, String)> {
    let home = person.dir.display();
    let shell = if person.shell.is_empty() {
        "/bin/sh"
    } else {
        &person.shell
    };
    [
        ("HOME", home.to_string()),
        ("USER", person.name.clone()),
        ("LOGNAME", person.name.clone()),
        ("SHELL", shell.into()),
        ("PATH", app_path(person)),
        ("LANG", locale.into()),
        ("XDG_RUNTIME_DIR", format!("/run/user/{}", person.uid)),
        ("DBUS_SESSION_BUS_ADDRESS", session_bus_address(person.uid)),
        ("XDG_CURRENT_DESKTOP", DESKTOP_NAMES.into()),
        ("XDG_SESSION_TYPE", "wayland".into()),
        ("WAYLAND_DISPLAY", WAYLAND_DISPLAY.into()),
        ("XCURSOR_THEME", "Vanilla-DMZ".into()),
        ("XCURSOR_SIZE", "24".into()),
        (settings_bridge::SOCKET_ENV, settings_bridge::DEFAULT_SOCKET_PATH.into()),
        ("CROWBAR_SESSION", "crowbaros".into()),
        ("RUST_LOG", "info".into()),
    ]
    .into_iter()
    .chain(
        ACCESSIBILITY_ENVIRONMENT
            .into_iter()
            .map(|(name, value)| (name, value.to_string())),
    )
    .map(|(name, value)| (name.to_string(), value))
    .chain(driver_environment())
    .collect()
}

/// A program as the launcher starts an app: with the person's environment
/// and nothing of this process's, starting in the person's home.
pub fn app_command(program: &str, person: &Account, locale: &str) -> Command {
    let mut command = Command::new(program);
    command
        .env_clear()
        .envs(app_environment(person, locale))
        .current_dir(&person.dir);
    command
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn person(home: &Path) -> Account {
        Account {
            name: "alex".into(),
            uid: 1003,
            gid: 0,
            dir: home.into(),
            shell: "/bin/bash".into(),
        }
    }

    fn environment(person: &Account) -> std::collections::HashMap<String, String> {
        app_environment(person, "en_GB.UTF-8").into_iter().collect()
    }

    #[test]
    fn the_bus_is_at_the_standard_place_in_the_persons_runtime_directory() {
        assert_eq!(session_bus_socket(1003), Path::new("/run/user/1003/bus"));
        assert_eq!(session_bus_address(1003), "unix:path=/run/user/1003/bus");
        assert_eq!(bus_address_at(Path::new("/tmp/x/bus")), "unix:path=/tmp/x/bus");
    }

    #[test]
    fn an_app_gets_the_cursor_theme_and_size() {
        let env = environment(&person(Path::new("/home/alex")));
        assert_eq!(env["XCURSOR_THEME"], "Vanilla-DMZ");
        assert_eq!(env["XCURSOR_SIZE"], "24");
    }

    #[test]
    fn an_app_opens_links_in_the_persons_default_browser_not_one_named_for_it() {
        let env = environment(&person(Path::new("/home/alex")));
        assert!(!env.contains_key("BROWSER"), "{:?}", env.get("BROWSER"));
    }

    #[test]
    fn an_app_learns_it_is_on_crowbaros_desktop() {
        let env = environment(&person(Path::new("/home/alex")));
        assert_eq!(env["XDG_CURRENT_DESKTOP"].split(':').next(), Some("CrowbarOS"));
        assert_eq!(env["CROWBAR_SESSION"], "crowbaros");
    }

    #[test]
    fn apps_are_told_a_desktop_electron_knows_after_crowbaros() {
        let env = environment(&person(Path::new("/home/alex")));
        let names: Vec<&str> = env["XDG_CURRENT_DESKTOP"].split(':').collect();
        assert_eq!(names, ["CrowbarOS", "GNOME"]);
    }

    #[test]
    fn an_app_is_the_person_at_the_ordinary_wayland_socket() {
        let mut alex = person(Path::new("/home/alex"));
        let env = environment(&alex);
        assert_eq!(
            [&env["HOME"], &env["USER"], &env["LOGNAME"], &env["SHELL"]],
            ["/home/alex", "alex", "alex", "/bin/bash"]
        );
        assert_eq!(
            [&env["XDG_RUNTIME_DIR"], &env["WAYLAND_DISPLAY"]],
            ["/run/user/1003", "wayland-0"]
        );
        assert_eq!(env["DBUS_SESSION_BUS_ADDRESS"], "unix:path=/run/user/1003/bus");
        assert!(env["PATH"].starts_with("/home/alex/.local/bin:"));
        assert_eq!(env["LANG"], "en_GB.UTF-8");
        alex.shell = String::new();
        assert_eq!(environment(&alex)["SHELL"], "/bin/sh");
    }

    #[test]
    fn every_app_is_told_to_offer_its_tree() {
        let apps = app_environment(&person(Path::new("/home/alex")), "C.UTF-8");
        for (name, value) in ACCESSIBILITY_ENVIRONMENT {
            assert!(
                apps.contains(&(name.to_string(), value.to_string())),
                "{name}={value} is missing from {apps:?}"
            );
        }
        assert!(
            !apps
                .iter()
                .any(|(name, _)| name == "NO_AT_BRIDGE" || name == "GTK_A11Y")
        );
    }

    #[test]
    fn an_app_is_kept_from_nvidias_driver_where_the_machine_has_no_nvidia_display() {
        let apps = app_environment(&person(Path::new("/home/alex")), "C.UTF-8");
        for pair in driver_environment() {
            assert!(apps.contains(&pair), "{pair:?} is missing from {apps:?}");
        }
    }

    #[test]
    fn an_app_gets_the_systems_locale() {
        let dir = TempDir::new().unwrap();
        let conf = dir.path().join("locale.conf");
        std::fs::write(&conf, "# comment\nLANG=\"en_GB.UTF-8\"\n").unwrap();
        assert_eq!(system_locale(&conf), "en_GB.UTF-8");
        assert_eq!(system_locale(&dir.path().join("missing")), "C.UTF-8");
    }
}
