// SPDX-License-Identifier: MIT

use crowbar_protocol::settings::{ALL_SETTINGS_PAGES, SETTINGS_PAGE_PARTS, SettingsPageEntry};
use crowbar_ui::Icon;

pub(super) fn pages() -> impl Iterator<Item = &'static SettingsPageEntry> {
    ALL_SETTINGS_PAGES.iter().chain(&SETTINGS_PAGE_PARTS)
}

pub(super) fn matches_intent(page: &SettingsPageEntry, phrase: &str) -> bool {
    matches!(
        (page.slug, phrase),
        ("displays", "display") | ("power", "lock" | "wake on mouse") | ("input", "layout")
    )
}

pub(super) fn icon(name: &str) -> Icon {
    match name {
        "palette" => Icon::Palette,
        "display" => Icon::Display,
        "columns" => Icon::Columns,
        "wifi" => Icon::Wifi,
        "link" => Icon::Link,
        "volume" => Icon::Volume,
        "bluetooth" => Icon::Bluetooth,
        "clock" => Icon::Clock,
        "keyboard" => Icon::Keyboard,
        "power" => Icon::Power,
        "apps" => Icon::Apps,
        "info" => Icon::Info,
        "drive" => Icon::Drive,
        "terminal" => Icon::Terminal,
        "list" => Icon::List,
        "folder" => Icon::Folder,
        "panel-right" => Icon::PanelRight,
        "lock" => Icon::Lock,
        "image" => Icon::Image,
        _ => Icon::Settings,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::launcher::{
        items::{Domain, ItemKind, LauncherItem},
        search::{Query, ranked},
    };

    fn settings_items() -> Vec<LauncherItem> {
        pages()
            .map(|entry| {
                LauncherItem::new(
                    entry.uri.to_owned(),
                    entry.title.to_owned(),
                    entry.subtitle(),
                    &entry.aliases_text(),
                    ItemKind::Setting(entry),
                )
            })
            .collect()
    }

    #[test]
    fn every_settings_registry_entry_maps_to_its_exact_icon_and_setting_domain() {
        let items = settings_items();
        assert_eq!(items.len(), ALL_SETTINGS_PAGES.len() + SETTINGS_PAGE_PARTS.len());
        for (item, entry) in items.iter().zip(pages()) {
            assert_eq!(item.kind.domain(), Domain::Setting);
            assert_eq!(item.kind.label(), "Setting");
            assert_eq!(item.kind.icon().name(), entry.icon);
            assert_eq!(item.title, entry.title);
            assert_eq!(item.subtitle, format!("{} · {}", entry.breadcrumb, entry.summary));
        }
    }

    #[test]
    fn settings_queries_and_colon_prefix_surface_expected_pages() {
        let mut items = settings_items();
        items.push(LauncherItem::new(
            "crowbaros:screenshot".into(),
            "Screenshot".into(),
            "Capture and edit a region, window, or display".into(),
            "print screen capture",
            ItemKind::Command(crate::launcher::Command::Screenshot),
        ));

        let scoped = ranked(&items, &Query::parse(":"), &Default::default(), 0);
        assert_eq!(scoped.len(), ALL_SETTINGS_PAGES.len() + SETTINGS_PAGE_PARTS.len());
        assert!(
            scoped
                .iter()
                .all(|hit| items[hit.index].kind.domain() == Domain::Setting)
        );

        for (query, expected_uri) in [
            ("display", "crowbar-studio-settings://displays"),
            ("window placement", "crowbar-studio-settings://windows"),
            ("resolution", "crowbar-studio-settings://displays"),
            ("refresh rate", "crowbar-studio-settings://displays"),
            ("wifi", "crowbar-studio-settings://network"),
            ("tailscale", "crowbar-studio-settings://remote-access"),
            (":pair device", "crowbar-studio-settings://remote-access"),
            ("bluetooth", "crowbar-studio-settings://bluetooth"),
            ("wallpaper", "crowbar-studio-settings://wallpapers"),
            ("theme", "crowbar-studio-settings://appearance"),
            ("lock", "crowbar-studio-settings://power"),
            ("lock screen", "crowbar-studio-settings://lock-screen"),
            ("lock screen layout", "crowbar-studio-settings://lock-screen"),
            ("login", "crowbar-studio-settings://lock-screen"),
            ("layout", "crowbar-studio-settings://input"),
            ("clock", "crowbar-studio-settings://date-time"),
            (":screensaver", "crowbar-studio-settings://power"),
            ("wake on mouse", "crowbar-studio-settings://power"),
            ("mouse", "crowbar-studio-settings://input"),
            ("time zone", "crowbar-studio-settings://time-zone"),
            ("timezone", "crowbar-studio-settings://time-zone"),
            ("date", "crowbar-studio-settings://date-time"),
            ("ntp", "crowbar-studio-settings://date-time"),
            ("snapshots", "crowbar-studio-settings://storage"),
            ("harnesses", "crowbar-lever-settings://harnesses"),
            ("providers", "crowbar-lever-settings://providers"),
            ("api key", "crowbar-lever-settings://providers"),
            ("image generation", "crowbar-lever-settings://capabilities"),
            (":sound", "crowbar-studio-settings://sound"),
            (":threads", "crowbar-lever-settings://threads"),
        ] {
            let hits = ranked(&items, &Query::parse(query), &Default::default(), 0);
            assert!(!hits.is_empty(), "expected hits for {query:?}");
            assert_eq!(
                items[hits[0].index].id, expected_uri,
                "query {query:?} returned {} instead of {expected_uri}",
                items[hits[0].index].id
            );
        }
        for query in ["lock", ":layout", "lock scr"] {
            let hits = ranked(&items, &Query::parse(query), &Default::default(), 0);
            let first = hits.iter().take(2).map(|hit| items[hit.index].id.as_str());
            assert!(
                first
                    .into_iter()
                    .any(|id| id == "crowbar-studio-settings://lock-screen"),
                "{query}"
            );
        }
    }
}
