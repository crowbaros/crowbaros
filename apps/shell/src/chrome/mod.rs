// SPDX-License-Identifier: MIT
//! Persistent desktop chrome: Bar, Dock, Background, and the fullscreen
//! Agent MarkOverlay.

mod background;
mod bar;
mod dock;
mod mark;

pub(crate) use background::Background;
#[cfg(test)]
pub(crate) use background::background_asset;
pub(crate) use bar::{Bar, bar_mark_asset};
#[cfg(test)]
pub(crate) use bar::{bar_workspaces, occupied_workspaces};
pub(crate) use dock::{Dock, DockMenu, activate_app, dock_layer_width, pin_app, reconcile_dock, unpin_app};
#[cfg(test)]
pub(crate) use dock::{DockMenuItem, DockPinState, dock_fit, dock_pill_width, dock_pin_state, slot_offset};
pub(crate) use mark::{MarkOverlay, mark_shows_stop};
#[cfg(test)]
pub(crate) use mark::{render_mark_pill, render_root_sign};

#[cfg(test)]
mod tests {
    use super::{DockPinState, background_asset, bar_mark_asset, bar_workspaces, dock_pin_state, occupied_workspaces};
    use crate::appearance::{Preferences, Theme, Wallpaper};
    use crate::catalog::AppEntry;
    use crate::compositor;
    use crate::ui::asset;
    use std::path::PathBuf;

    #[test]
    fn bar_mark_matches_theme_and_studio_override() {
        assert_eq!(bar_mark_asset(&Preferences::default()), "mark-micro");
        assert_eq!(
            bar_mark_asset(&Preferences {
                theme: Theme::Light,
                ..Default::default()
            }),
            "mark-dark"
        );
        assert_eq!(
            bar_mark_asset(&Preferences {
                theme: Theme::WarmPaper,
                ..Default::default()
            }),
            "mark-dark"
        );
        assert_eq!(
            bar_mark_asset(&Preferences {
                theme: Theme::Light,
                studio: true,
                ..Default::default()
            }),
            "mark-frost"
        );
    }

    #[test]
    fn background_asset_follows_wallpaper_and_studio_neutral_canvas() {
        assert_eq!(background_asset(&Preferences::default()), Some("wallpaper.png"));
        assert_eq!(
            background_asset(&Preferences {
                wallpaper: Wallpaper::Nightwatch,
                ..Default::default()
            }),
            Some("nightwatch.png")
        );
        assert_eq!(
            background_asset(&Preferences {
                wallpaper: Wallpaper::QuietSignal,
                ..Default::default()
            }),
            Some("quiet-signal.png")
        );
        assert_eq!(
            background_asset(&Preferences {
                wallpaper: Wallpaper::QuietSignal,
                studio: true,
                ..Default::default()
            }),
            None
        );
        assert!(asset("quiet-signal.png").is_file());
    }

    #[test]
    fn occupied_workspaces_deduplicates_and_bar_includes_extra_workspaces() {
        let client = |addr: &str, ws: i32, attention: bool| compositor::Client {
            address: addr.into(),
            class: "foot".into(),
            title: "Terminal".into(),
            workspace: compositor::Workspace { id: ws },
            attention,
            fullscreen: false,
            output: String::new(),
            thread: None,
        };
        assert!(occupied_workspaces(&[]).is_empty());
        assert_eq!(bar_workspaces(1, &[]), vec![1, 2, 3, 4]);

        let clients = vec![
            client("0x1", 3, false),
            client("0x2", 1, false),
            client("0x3", 3, false),
            client("0x4", 6, false),
            client("0x5", 0, false),
        ];
        assert_eq!(occupied_workspaces(&clients), vec![1, 3, 6]);
        assert_eq!(bar_workspaces(2, &clients), vec![1, 2, 3, 4, 6]);
        assert_eq!(bar_workspaces(5, &clients), vec![1, 2, 3, 4, 5, 6]);
    }

    #[test]
    fn dock_pin_state_distinguishes_idle_backgrounded_focused_and_attention() {
        let foot = AppEntry {
            id: "foot.desktop".into(),
            name: "Terminal".into(),
            description: "Wayland terminal".into(),
            path: PathBuf::from("/usr/share/applications/foot.desktop"),
            wm_class: "foot".into(),
            keywords: String::new(),
            icon_name: String::new(),
        };
        let settings = AppEntry {
            id: "com.crowbaros.StudioSettings.desktop".into(),
            name: "Settings".into(),
            description: "Appearance".into(),
            path: PathBuf::from("/usr/share/applications/com.crowbaros.StudioSettings.desktop"),
            wm_class: "com.crowbaros.StudioSettings".into(),
            keywords: String::new(),
            icon_name: String::new(),
        };
        let foot_client = compositor::Client {
            address: "0x1".into(),
            class: "foot".into(),
            title: "Terminal".into(),
            workspace: compositor::Workspace { id: 1 },
            attention: false,
            fullscreen: false,
            output: String::new(),
            thread: None,
        };
        let settings_client = compositor::Client {
            address: "0x2".into(),
            class: "com.crowbaros.StudioSettings".into(),
            title: "Settings".into(),
            workspace: compositor::Workspace { id: 1 },
            attention: false,
            fullscreen: false,
            output: String::new(),
            thread: None,
        };

        let apps = vec![foot.clone(), settings.clone()];
        let state = |app: &AppEntry, snapshot: &compositor::Snapshot| {
            dock_pin_state(
                &crate::dock::windows_of(&[], &apps, &app.id, snapshot),
                &snapshot.active,
            )
        };
        let empty = compositor::Snapshot::default();
        assert_eq!(dock_pin_state(&[], &empty.active), DockPinState::Idle);
        assert_eq!(state(&foot, &empty), DockPinState::Idle);

        let focused_foot = compositor::Snapshot {
            workspace: 1,
            clients: vec![foot_client.clone(), settings_client.clone()],
            active: foot_client.clone(),
            connected: true,
            locked: false,
            visiting: None,
        };
        assert_eq!(state(&foot, &focused_foot), DockPinState::Focused { attention: false });
        assert_eq!(
            state(&settings, &focused_foot),
            DockPinState::Running { attention: false }
        );

        let mut urgent_settings = settings_client.clone();
        urgent_settings.attention = true;
        let urgent_snapshot = compositor::Snapshot {
            workspace: 1,
            clients: vec![foot_client.clone(), urgent_settings],
            active: foot_client,
            connected: true,
            locked: false,
            visiting: None,
        };
        assert_eq!(
            state(&settings, &urgent_snapshot),
            DockPinState::Running { attention: true }
        );

        let no_active = compositor::Snapshot {
            workspace: 2,
            clients: vec![settings_client],
            active: compositor::Client::default(),
            connected: true,
            locked: false,
            visiting: None,
        };
        assert_eq!(state(&settings, &no_active), DockPinState::Running { attention: false });
        assert_eq!(state(&foot, &no_active), DockPinState::Idle);
    }

    #[test]
    fn an_apps_menu_offers_new_window_and_quit_only_while_it_runs() {
        use super::DockMenuItem::*;
        use super::dock::dock_menu_items;
        assert_eq!(
            dock_menu_items(true, true, false),
            vec![NewWindow, RemoveFromDock, Quit]
        );
        assert_eq!(dock_menu_items(true, false, true), vec![NewWindow, KeepInDock, Quit]);
        assert_eq!(dock_menu_items(false, true, false), vec![RemoveFromDock]);
        assert_eq!(dock_menu_items(false, false, true), vec![KeepInDock]);
        assert_eq!(dock_menu_items(true, false, false), vec![NewWindow, Quit]);
    }

    #[test]
    fn the_dock_grows_with_its_apps_and_a_menu_opens_over_its_slot() {
        use super::{dock_fit, dock_layer_width, dock_pill_width, slot_offset};
        let full = dock_fit(1, None);
        assert_eq!(dock_layer_width(0, None), crate::ui::DOCK_WIDTH);
        assert!(dock_layer_width(12, None) > dock_pill_width(12, dock_fit(12, None)));
        assert_eq!(slot_offset(1, 0, full), -slot_offset(1, 1, full));
        assert_eq!(slot_offset(2, 1, full), 0.);
    }

    #[test]
    fn the_dock_fits_its_display_with_every_pin_the_launcher_service_keeps() {
        use super::{dock_fit, dock_layer_width, dock_pill_width};
        let slots = crate::dock::MAX_PINS;
        assert!(dock_pill_width(slots, dock_fit(slots, None)) > 1024.);
        for display in [1024., 1280., 1920.] {
            let fit = dock_fit(slots, Some(display));
            assert!(dock_pill_width(slots, fit) <= display - 16., "{display}: {fit:?}");
            assert!(dock_layer_width(slots, Some(display)) <= display);
            assert!(fit.icon() >= 11.);
        }
        assert_eq!(dock_fit(4, Some(1024.)), dock_fit(4, None));
    }

    #[test]
    fn yolo_modes_state_and_a_root_allowance_draw_as_their_own_pills() {
        let palette = crate::appearance::Palette::default();
        for sign in [crate::agent::RootSign::Yolo, crate::agent::RootSign::Allowance] {
            let _ = super::render_root_sign(sign, palette, None);
        }
        for theme in [crate::appearance::Theme::Dark, crate::appearance::Theme::Light] {
            let p = crate::appearance::Palette::for_preferences(&crate::appearance::Preferences {
                theme,
                ..Default::default()
            });
            let amber = crowbar_theme::ensure_contrast(p.warning(), p.canvas, 3.0);
            assert!(crowbar_theme::contrast_ratio(amber, p.canvas) >= 3.0, "{theme:?}");
        }
    }

    #[test]
    fn render_mark_pill_produces_using_pill_and_hides_unhighlighted_idle() {
        let palette = crate::appearance::Palette::default();
        assert!(super::render_mark_pill(crate::agent::Mark::Idle, false, palette).is_none());
        assert!(super::render_mark_pill(crate::agent::Mark::Idle, true, palette).is_some());
        assert!(super::render_mark_pill(crate::agent::Mark::Using, false, palette).is_some());
        assert!(super::render_mark_pill(crate::agent::Mark::Using, true, palette).is_some());
    }

    #[test]
    fn mark_shows_stop_control_only_while_using_working_or_waiting() {
        use crate::agent::Mark;
        assert!(super::mark_shows_stop(Mark::Using));
        assert!(super::mark_shows_stop(Mark::Working));
        assert!(super::mark_shows_stop(Mark::Waiting));
        assert!(!super::mark_shows_stop(Mark::Looking));
        assert!(!super::mark_shows_stop(Mark::Done));
        assert!(!super::mark_shows_stop(Mark::Idle));
    }
}
