// SPDX-License-Identifier: MIT
//! Persistent desktop chrome: Bar, Dock, and Background.

mod background;
mod bar;
mod dock;

#[cfg(test)]
pub(crate) use background::background_asset;
pub(crate) use background::{finish_transition, open_backgrounds, sync_native, transition};
pub(crate) use bar::{Bar, MarkRoom, recording_width};
#[cfg(test)]
pub(crate) use bar::{WorkspaceOccupancy, bar_workspaces, workspace_occupancy};
pub(crate) use dock::{Dock, dock_layer_width};
#[cfg(test)]
pub(crate) use dock::{
    DockFit, DockMenuItem, DockMenuWindow, DockPinState, dock_menu_window_subtitle, dock_menu_windows, dock_pin_state,
    launch_pulse_opacity, pulse_redraw_in,
};
#[cfg(feature = "gallery")]
pub(crate) use dock::{toggle_dock_menu, toggle_minimized_overflow};

#[cfg(test)]
mod tests {
    use super::{
        DockMenuWindow, DockPinState, WorkspaceOccupancy, background_asset, bar_workspaces, dock_menu_window_subtitle,
        dock_menu_windows, dock_pin_state, workspace_occupancy,
    };
    use crate::catalog::AppEntry;
    use crate::compositor;
    use crate::theme::{Preferences, Wallpaper};
    use crate::ui::asset;
    use std::path::PathBuf;

    #[test]
    fn background_asset_follows_wallpaper_and_studio_neutral_canvas() {
        assert_eq!(background_asset(&Preferences::default(), None), Some("wallpaper.png"));
        assert_eq!(
            background_asset(
                &Preferences {
                    wallpaper: Wallpaper::Nightwatch,
                    ..Default::default()
                },
                None
            ),
            Some("nightwatch.png")
        );
        assert_eq!(
            background_asset(
                &Preferences {
                    wallpaper: Wallpaper::QuietSignal,
                    ..Default::default()
                },
                None
            ),
            Some("quiet-signal.png")
        );
        assert_eq!(
            background_asset(
                &Preferences {
                    wallpaper: Wallpaper::QuietSignal,
                    studio: true,
                    ..Default::default()
                },
                None
            ),
            None
        );
        assert!(asset("quiet-signal.png").is_file());
    }

    #[test]
    fn workspace_occupancy_and_bar_workspaces_handle_extra_and_minimized_workspaces() {
        let client = |addr: &str, ws: i32, attention: bool| compositor::Client {
            agent: false,
            address: addr.into(),
            class: "foot".into(),
            title: "Terminal".into(),
            workspace: compositor::Workspace { id: ws },
            attention,
            fullscreen: false,
            placement: Default::default(),
            minimized: false,
            output: String::new(),
            thread: None,
        };
        assert_eq!(bar_workspaces(1, &[]), vec![1, 2, 3, 4]);

        let clients = vec![
            client("0x1", 3, false),
            client("0x2", 1, false),
            client("0x3", 3, false),
            client("0x4", 6, false),
            client("0x5", 0, false),
        ];
        assert_eq!(bar_workspaces(2, &clients), vec![1, 2, 3, 4, 6]);
        assert_eq!(bar_workspaces(5, &clients), vec![1, 2, 3, 4, 5, 6]);

        let mut all_min = client("0x10", 2, false);
        all_min.minimized = true;
        let mut min_on_mixed = client("0x11", 3, false);
        min_on_mixed.minimized = true;
        let vis_on_mixed = client("0x12", 3, false);
        let mixed = vec![all_min, min_on_mixed, vis_on_mixed];
        assert_eq!(workspace_occupancy(&mixed, 1), WorkspaceOccupancy::Empty);
        assert_eq!(workspace_occupancy(&mixed, 2), WorkspaceOccupancy::AllMinimized);
        assert_eq!(workspace_occupancy(&mixed, 3), WorkspaceOccupancy::Visible);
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
            actions: Vec::new(),
        };
        let settings = AppEntry {
            id: "com.crowbaros.StudioSettings.desktop".into(),
            name: "Settings".into(),
            description: "Appearance".into(),
            path: PathBuf::from("/usr/share/applications/com.crowbaros.StudioSettings.desktop"),
            wm_class: "com.crowbaros.StudioSettings".into(),
            keywords: String::new(),
            icon_name: String::new(),
            actions: Vec::new(),
        };
        let foot_client = compositor::Client {
            agent: false,
            address: "0x1".into(),
            class: "foot".into(),
            title: "Terminal".into(),
            workspace: compositor::Workspace { id: 1 },
            attention: false,
            fullscreen: false,
            placement: Default::default(),
            minimized: false,
            output: String::new(),
            thread: None,
        };
        let settings_client = compositor::Client {
            agent: false,
            address: "0x2".into(),
            class: "com.crowbaros.StudioSettings".into(),
            title: "Settings".into(),
            workspace: compositor::Workspace { id: 1 },
            attention: false,
            fullscreen: false,
            placement: Default::default(),
            minimized: false,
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

        let mut min_foot = compositor::Client {
            agent: false,
            address: "0x3".into(),
            class: "foot".into(),
            title: "Terminal".into(),
            workspace: compositor::Workspace { id: 1 },
            attention: false,
            fullscreen: false,
            placement: Default::default(),
            minimized: true,
            output: String::new(),
            thread: None,
        };
        let all_minimized = compositor::Snapshot {
            workspace: 1,
            clients: vec![min_foot.clone()],
            active: compositor::Client::default(),
            connected: true,
            locked: false,
            visiting: None,
        };
        assert_eq!(
            state(&foot, &all_minimized),
            DockPinState::Minimized { attention: false }
        );

        min_foot.attention = true;
        let urgent_minimized = compositor::Snapshot {
            workspace: 1,
            clients: vec![min_foot.clone()],
            active: compositor::Client::default(),
            connected: true,
            locked: false,
            visiting: None,
        };
        assert_eq!(
            state(&foot, &urgent_minimized),
            DockPinState::Minimized { attention: true }
        );

        let vis_foot = compositor::Client {
            address: "0x4".into(),
            minimized: false,
            ..min_foot
        };
        let mixed = compositor::Snapshot {
            workspace: 1,
            clients: vec![
                compositor::Client {
                    address: "0x3".into(),
                    class: "foot".into(),
                    title: "Hidden".into(),
                    workspace: compositor::Workspace { id: 1 },
                    minimized: true,
                    ..Default::default()
                },
                vis_foot,
            ],
            active: compositor::Client::default(),
            connected: true,
            locked: false,
            visiting: None,
        };
        assert_eq!(state(&foot, &mixed), DockPinState::Running { attention: true });
    }

    #[test]
    fn dock_menu_windows_lists_each_window_with_workspace_and_minimized_state() {
        let active = compositor::Client {
            address: "0x1".into(),
            class: "foot".into(),
            title: "~/Code".into(),
            workspace: compositor::Workspace { id: 1 },
            ..Default::default()
        };
        let other_ws = compositor::Client {
            address: "0x2".into(),
            class: "foot".into(),
            title: "htop".into(),
            workspace: compositor::Workspace { id: 2 },
            ..Default::default()
        };
        let min_ws = compositor::Client {
            address: "0x3".into(),
            class: "foot".into(),
            title: String::new(),
            workspace: compositor::Workspace { id: 3 },
            minimized: true,
            ..Default::default()
        };
        let min_current = compositor::Client {
            address: "0x4".into(),
            class: "foot".into(),
            title: "logs".into(),
            workspace: compositor::Workspace { id: 1 },
            minimized: true,
            ..Default::default()
        };
        let snapshot = compositor::Snapshot {
            workspace: 1,
            clients: vec![active.clone(), other_ws, min_ws, min_current],
            active,
            connected: true,
            locked: false,
            visiting: None,
        };
        let refs: Vec<&compositor::Client> = snapshot.clients.iter().collect();
        let rows = dock_menu_windows(&refs, &snapshot, "Terminal");
        assert_eq!(
            rows,
            vec![
                DockMenuWindow {
                    address: "0x1".into(),
                    title: "~/Code".into(),
                    workspace: None,
                    minimized: false,
                    focused: true,
                    agent: false,
                },
                DockMenuWindow {
                    address: "0x2".into(),
                    title: "htop".into(),
                    workspace: Some(2),
                    minimized: false,
                    focused: false,
                    agent: false,
                },
                DockMenuWindow {
                    address: "0x3".into(),
                    title: "Terminal".into(),
                    workspace: Some(3),
                    minimized: true,
                    focused: false,
                    agent: false,
                },
                DockMenuWindow {
                    address: "0x4".into(),
                    title: "logs".into(),
                    workspace: None,
                    minimized: true,
                    focused: false,
                    agent: false,
                },
            ]
        );
        assert_eq!(dock_menu_window_subtitle(&rows[0]), None);
        assert_eq!(dock_menu_window_subtitle(&rows[1]).as_deref(), Some("Workspace 2"));
        assert_eq!(
            dock_menu_window_subtitle(&rows[2]).as_deref(),
            Some("Workspace 3 · Minimized")
        );
        assert_eq!(dock_menu_window_subtitle(&rows[3]).as_deref(), Some("Minimized"));
    }

    #[test]
    fn dock_shelf_sizing_accounts_for_the_gap_and_stays_within_display() {
        use super::DockFit;
        let pins = DockFit::new(4, 0, Some(1024.));
        assert_eq!(pins.pill_width(), 208.);
        let fit = DockFit::new(0, 1, None);
        assert_eq!(fit.pill_width(), 97.);
        assert_eq!(fit.app_offset(0), -fit.shelf_offset(0));
        let narrow = DockFit::new(crate::dock::MAX_PINS, 6, Some(1280.));
        assert!(narrow.pill_width() <= 1280. - 16.);
        assert!(narrow.layer_width(Some(1280.)) <= 1280.);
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
        use super::{DockFit, dock_layer_width};
        let full = DockFit::new(1, 0, None);
        assert_eq!(dock_layer_width(0, 0, None), crate::ui::DOCK_WIDTH);
        assert!(dock_layer_width(12, 0, None) > DockFit::new(12, 0, None).pill_width());
        assert_eq!(full.app_offset(0), -full.app_offset(1));
        assert_eq!(DockFit::new(2, 0, None).app_offset(1), 0.);
    }

    #[test]
    fn the_dock_fits_its_display_with_every_pin_the_launcher_service_keeps() {
        use super::DockFit;
        let slots = crate::dock::MAX_PINS;
        assert!(DockFit::new(slots, 0, None).pill_width() > 1024.);
        for display in [1024., 1280., 1920.] {
            let fit = DockFit::new(slots, 0, Some(display));
            assert!(fit.pill_width() <= display - 16., "{display}: {fit:?}");
            assert!(fit.layer_width(Some(display)) <= display);
            assert!(fit.icon() >= 14.);
        }
        assert_eq!(DockFit::new(4, 0, Some(1024.)), DockFit::new(4, 0, None));
    }

    #[test]
    fn a_launch_pulse_breathes_on_its_loop_and_changes_only_at_each_eighth_of_a_second() {
        use super::launch_pulse_opacity;
        use crate::model::LAUNCH_PULSE;
        use std::time::Duration;
        let at = |ms: u64| launch_pulse_opacity(Duration::from_millis(ms));
        let near = |a: Option<f32>, b: Option<f32>| matches!((a, b), (Some(a), Some(b)) if (a - b).abs() < 1e-6);
        for ms in (0..12_000).step_by(5) {
            assert!(near(at(ms), at(ms / 125 * 125)), "{ms} ms");
            assert!(at(ms).is_some_and(|o| (0.3..=1.).contains(&o)), "{ms} ms");
        }
        let loop_of = (0..1_200).step_by(125).filter_map(at);
        let (low, high) = loop_of.fold((1f32, 0f32), |(low, high), o| (low.min(o), high.max(o)));
        assert!(low < 0.35 && high > 0.95, "{low}..{high}");
        assert!(near(at(0), at(6_000)) && near(at(125), at(6_125)));
        assert!(at(0).is_some_and(|o| (o - 0.65).abs() < 1e-3));
        assert!(at(11_999).is_some());
        assert_eq!(launch_pulse_opacity(LAUNCH_PULSE), None);
    }

    #[test]
    fn the_dock_redraws_its_pulses_eight_times_a_second_and_not_at_all_without_one() {
        use super::pulse_redraw_in;
        use crate::model::LAUNCH_PULSE;
        use std::time::Duration;
        assert_eq!(pulse_redraw_in([]), None);
        assert_eq!(pulse_redraw_in([LAUNCH_PULSE]), None);
        let starts = [Duration::ZERO, Duration::from_millis(60), Duration::from_millis(3_010)];
        let mut now = Duration::ZERO;
        let mut redraws = vec![0u32; 16];
        while let Some(wait) = pulse_redraw_in(starts.iter().filter_map(|start| now.checked_sub(*start))) {
            assert!(wait > Duration::ZERO);
            now += wait;
            if let Some(second) = redraws.get_mut(now.as_secs() as usize) {
                *second += 1;
            }
        }
        assert!(now >= LAUNCH_PULSE + Duration::from_millis(3_010), "{now:?}");
        assert!(redraws.iter().all(|n| *n <= 9), "{redraws:?}");
        assert!(redraws.iter().sum::<u32>() <= 8 * 15 + 2, "{redraws:?}");
        assert!(redraws[..15].iter().all(|n| *n >= 7), "{redraws:?}");
    }
}
