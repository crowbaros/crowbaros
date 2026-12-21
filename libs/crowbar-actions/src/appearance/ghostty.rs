// SPDX-License-Identifier: MIT

use super::{AppStatus, AppearancePaths};
use std::{collections::HashMap, time::Duration};
use zbus::{
    blocking::{Connection, connection::Builder, fdo::DBusProxy},
    fdo,
    zvariant::Value,
};

const NAME: &str = "com.mitchellh.ghostty";

fn request(bus: &Connection) -> zbus::Result<AppStatus> {
    let owner = match DBusProxy::new(bus)?.get_name_owner(NAME.try_into()?) {
        Ok(owner) => owner,
        Err(fdo::Error::NameHasNoOwner(_)) => return Ok(AppStatus::NotRunning),
        Err(error) => return Err(error.into()),
    };
    bus.call_method(
        Some(owner.as_str()),
        "/com/mitchellh/ghostty",
        Some("org.gtk.Actions"),
        "Activate",
        &("reload-config", Vec::<Value>::new(), HashMap::<&str, Value>::new()),
    )?
    .body()
    .deserialize::<()>()?;
    Ok(AppStatus::ReloadRequested)
}

pub(super) fn reload(paths: &AppearancePaths) -> AppStatus {
    let bus = match paths.session_bus.as_deref() {
        Some(address) => Builder::address(address),
        None => Builder::session(),
    };
    bus.and_then(|builder| builder.method_timeout(Duration::from_millis(500)).build())
        .and_then(|bus| request(&bus))
        .unwrap_or(AppStatus::ReloadFailed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_personal_terminal_configuration_without_the_managed_palette_does_not_request_a_reload() {
        let root = tempfile::tempdir().unwrap();
        let paths = AppearancePaths::in_dir(root.path().join("crowbaros"), root.path().join("themes"))
            .with_session_bus(format!("unix:path={}", root.path().join("missing").display()));
        paths.theme_store().apply_theme("nord", None, None).unwrap();
        std::fs::create_dir(root.path().join("ghostty")).unwrap();
        let config = root.path().join("ghostty/config");
        let mine = "# config-file = ../crowbaros/ghostty.conf\nfont-size = 15\n";
        std::fs::write(&config, mine).unwrap();
        let report = crate::appearance::sync_apps(&paths).unwrap();
        assert_eq!(report.ghostty, AppStatus::PersonalConfig);
        assert_eq!(std::fs::read_to_string(&config).unwrap(), mine);
    }

    #[test]
    fn a_text_size_change_rewrites_the_linked_palette_with_a_font_size_and_asks_for_a_reload() {
        use crate::appearance::{AppearanceSetArgs, NoAnimations, TextSize, set_with_motion};

        let root = tempfile::tempdir().unwrap();
        let paths = AppearancePaths::in_dir(root.path().join("crowbaros"), root.path().join("themes"))
            .with_session_bus(format!("unix:path={}", root.path().join("missing").display()));
        paths.theme_store().apply_theme("nord", None, None).unwrap();
        std::fs::create_dir(root.path().join("ghostty")).unwrap();
        let config = "config-file = ../crowbaros/ghostty.conf\nfont-size = 10\n";
        std::fs::write(root.path().join("ghostty/config"), config).unwrap();
        crate::appearance::sync_apps(&paths).unwrap();
        let palette = root.path().join("crowbaros/ghostty.conf");
        let colors = std::fs::read_to_string(&palette).unwrap();
        assert!(!colors.contains("font-size"), "{colors}");
        for (px, line) in [(16, Some("font-size = 12.5\n")), (13, None)] {
            let changes = AppearanceSetArgs {
                text_size: TextSize::new(px),
                ..Default::default()
            };
            let saved = set_with_motion(&paths, &changes, &NoAnimations).unwrap();
            assert_eq!(saved.applications.unwrap().ghostty, AppStatus::ReloadFailed, "{px}");
            let expected = format!("{colors}{}", line.unwrap_or_default());
            assert_eq!(std::fs::read_to_string(&palette).unwrap(), expected, "{px}");
        }
        assert_eq!(
            std::fs::read_to_string(root.path().join("ghostty/config")).unwrap(),
            config
        );
    }

    #[test]
    fn either_config_name_enables_a_reload_and_reports_an_unavailable_bus() {
        let root = tempfile::tempdir().unwrap();
        let paths = AppearancePaths::in_dir(root.path().join("crowbaros"), root.path().join("themes"))
            .with_session_bus(format!("unix:path={}", root.path().join("missing").display()));
        paths.theme_store().apply_theme("nord", None, None).unwrap();
        let sync = || crate::appearance::sync_apps(&paths).unwrap().ghostty;
        let dir = root.path().join("ghostty");
        std::fs::create_dir(&dir).unwrap();
        assert_eq!(sync(), AppStatus::NotConfigured);
        for name in ["config", "config.ghostty"] {
            let file = dir.join(name);
            std::fs::write(&file, "config-file = ../crowbaros/ghostty.conf").unwrap();
            assert_eq!(sync(), AppStatus::ReloadFailed, "{name}");
            std::fs::remove_file(file).unwrap();
        }
    }
}
