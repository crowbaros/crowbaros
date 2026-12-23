// SPDX-License-Identifier: MIT
//! Window-tree audit and tree-driven click tests for Studio Settings (#542).

mod about;
mod accents;
mod accessibility;
mod applications;
mod bluetooth;
mod choices;
mod compact;
mod cursors;
mod date_time;
mod default_apps;
mod device_pages;
mod displays;
mod history;
mod icons;
mod network;
mod profiles;
mod sound;
mod storage;
mod styles;
mod text_size;
mod typography;
mod windows;

pub(crate) fn publish_accent(
    paths: &crowbar_actions::appearance::AppearancePaths,
    choice: &str,
) -> crowbar_actions::appearance::Appearance {
    use crowbar_actions::appearance::{self, AppearanceSetArgs};
    appearance::set(
        paths,
        &AppearanceSetArgs {
            accent: Some(choice.to_owned().try_into().unwrap()),
            ..Default::default()
        },
    )
    .unwrap()
}

pub(crate) fn add_harbor(paths: &crowbar_actions::appearance::AppearancePaths) -> crowbar_theme::Theme {
    let temp = tempfile::tempdir().unwrap();
    let pictures = [("harbor-east.png", 75), ("harbor-west.png", 191)].map(|(name, red)| {
        let path = temp.path().join(name);
        image::RgbaImage::from_pixel(3, 2, image::Rgba([red, 90, 130, 255]))
            .save(&path)
            .unwrap();
        path
    });
    paths
        .theme_store()
        .save_custom_theme(
            "Harbor",
            crowbar_theme::builtin::nord().colors,
            crowbar_theme::Appearance::Dark,
            &pictures,
        )
        .unwrap()
}

#[cfg(test)]
pub(crate) mod tests {
    use std::fs;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex, mpsc::Sender};

    use crowbar_actions::appearance::{AppearancePaths, NoAnimations};
    use crowbar_actions::fulcrum::{FulcrumBridge, FulcrumError};
    use crowbar_actions::input::InputSettings;
    use crowbar_actions::power::PowerSettings;
    use crowbar_actions::snapshots::{Snapshot, SnapshotInventory};
    use crowbar_ui::{assert_window_tree, bind_text_input_keys, capture_window_tree};
    use gpui::{Entity, Modifiers, Role, TestAppContext, Toggled, VisualTestContext, px, size};

    use super::displays::Monitors;
    use crate::Settings;
    use crate::bluetooth::{BluetoothAdapter, BluetoothBackend, BluetoothDevice, BluetoothError, BluetoothState};
    use crate::network::NetworkBackend;
    use crate::pages::{Backends, PageId, SettingsPage};
    use crate::sound::AudioBackend;
    use crate::storage::{StorageReport, Volume};
    use crate::system_info::SystemSummary;
    use crowbar_actions::ActionError;
    use crowbar_actions::network::{
        EthernetInterface, LinkState, NetworkConnectArgs, NetworkDisconnectArgs, NetworkForgetArgs, NetworkScanArgs,
        NetworkSnapshot, WifiNetwork, WifiSecurity, WifiState, WifiStation,
    };
    use crowbar_actions::sound::{AudioEndpoint, SoundSetArgs, SoundSnapshot};
    use crowbar_ipc::secret::Secret;

    #[derive(Default)]
    pub(super) struct FakeSettingsBridge {
        pub(super) cursor: AtomicBool,
        input: Mutex<InputSettings>,
        power: Mutex<PowerSettings>,
    }

    impl FulcrumBridge for FakeSettingsBridge {
        fn supports_cursor(&self) -> Result<bool, FulcrumError> {
            Ok(self.cursor.load(Ordering::Acquire))
        }

        fn load_input_config(&self) -> Result<InputSettings, FulcrumError> {
            Ok(self.input.lock().unwrap().clone())
        }

        fn configure_input(&self, next: &InputSettings) -> Result<(), FulcrumError> {
            *self.input.lock().unwrap() = next.clone();
            Ok(())
        }

        fn load_power_config(&self) -> Result<PowerSettings, FulcrumError> {
            Ok(self.power.lock().unwrap().clone())
        }

        fn configure_power(&self, next: &PowerSettings) -> Result<(), FulcrumError> {
            *self.power.lock().unwrap() = next.clone();
            Ok(())
        }
    }

    #[derive(Default)]
    struct FakeNetwork {
        unavailable: Arc<AtomicBool>,
    }

    impl NetworkBackend for FakeNetwork {
        fn fetch(&self) -> NetworkSnapshot {
            if self.unavailable.load(Ordering::SeqCst) {
                return NetworkSnapshot {
                    ethernet: Vec::new(),
                    wifi: WifiState::Unavailable {
                        reason: "No adapter".into(),
                    },
                };
            }
            NetworkSnapshot {
                ethernet: vec![EthernetInterface {
                    name: "eth0".into(),
                    state: LinkState::Up,
                    addresses: vec!["192.0.2.10/24".into()],
                    mac: Some("02:00:00:00:00:01".into()),
                }],
                wifi: WifiState::Available(WifiStation {
                    adapter: "wlan0".into(),
                    powered: true,
                    scanning: false,
                    connected_ssid: Some("StudioNet".into()),
                    addresses: vec!["192.0.2.20/24".into()],
                    networks: vec![
                        WifiNetwork {
                            ssid: "StudioNet".into(),
                            security: WifiSecurity::Psk,
                            signal_dbm: Some(-48),
                            connected: true,
                            joining: false,
                            known: true,
                        },
                        WifiNetwork {
                            ssid: "CoffeeShop".into(),
                            security: WifiSecurity::Psk,
                            signal_dbm: Some(-62),
                            connected: false,
                            joining: false,
                            known: false,
                        },
                    ],
                }),
            }
        }

        fn scan(&self, _: &NetworkScanArgs) -> Result<NetworkSnapshot, ActionError> {
            Ok(self.fetch())
        }

        fn connect(&self, _: &NetworkConnectArgs, _: Option<Secret>) -> Result<NetworkSnapshot, ActionError> {
            Ok(self.fetch())
        }

        fn disconnect(&self, _: &NetworkDisconnectArgs) -> Result<NetworkSnapshot, ActionError> {
            Ok(self.fetch())
        }

        fn forget(&self, _: &NetworkForgetArgs, _: &WifiNetwork) -> Result<NetworkSnapshot, ActionError> {
            Ok(self.fetch())
        }

        fn follow(&self, _: &async_channel::Sender<crate::latest::Begun<NetworkSnapshot>>) {}
    }

    #[derive(Default)]
    struct FakeBluetooth {
        unavailable: Arc<AtomicBool>,
    }

    impl BluetoothBackend for FakeBluetooth {
        fn fetch(&self) -> BluetoothState {
            if self.unavailable.load(Ordering::SeqCst) {
                return BluetoothState::NoAdapter;
            }
            BluetoothState::Available {
                adapter: BluetoothAdapter {
                    path: "/org/bluez/hci0".into(),
                    name: "hci0".into(),
                    alias: "CrowbarOS".into(),
                    address: "02:00:00:00:00:02".into(),
                    powered: true,
                    discovering: false,
                },
                devices: vec![
                    BluetoothDevice {
                        path: "/org/bluez/hci0/dev_1".into(),
                        adapter_path: "/org/bluez/hci0".into(),
                        address: "02:00:00:00:00:10".into(),
                        name: "Studio Headphones".into(),
                        icon: None,
                        paired: true,
                        trusted: true,
                        connected: false,
                        rssi: Some(-50),
                        battery_percentage: Some(90),
                    },
                    BluetoothDevice {
                        path: "/org/bluez/hci0/dev_2".into(),
                        adapter_path: "/org/bluez/hci0".into(),
                        address: "02:00:00:00:00:11".into(),
                        name: "Desk Mouse".into(),
                        icon: None,
                        paired: false,
                        trusted: false,
                        connected: false,
                        rssi: Some(-65),
                        battery_percentage: None,
                    },
                ],
            }
        }

        fn set_powered(&self, _: &str, _: bool) -> Result<(), BluetoothError> {
            Ok(())
        }

        fn set_discovery(&self, _: &str, _: bool) -> Result<(), BluetoothError> {
            Ok(())
        }

        fn pair(&self, _: &str) -> Result<(), BluetoothError> {
            Ok(())
        }

        fn connect(&self, _: &str) -> Result<(), BluetoothError> {
            Ok(())
        }

        fn disconnect(&self, _: &str) -> Result<(), BluetoothError> {
            Ok(())
        }

        fn forget(&self, _: &str, _: &str) -> Result<(), BluetoothError> {
            Ok(())
        }
    }

    pub(super) fn removable_adapters(backends: &mut Backends) -> Arc<AtomicBool> {
        let unavailable = Arc::new(AtomicBool::new(false));
        backends.network = Arc::new(FakeNetwork {
            unavailable: unavailable.clone(),
        });
        backends.bluetooth = Arc::new(FakeBluetooth {
            unavailable: unavailable.clone(),
        });
        unavailable
    }

    struct FakeAudio;
    impl AudioBackend for FakeAudio {
        fn fetch(&self) -> Result<SoundSnapshot, ActionError> {
            Ok(SoundSnapshot {
                outputs: vec![
                    AudioEndpoint {
                        id: 1,
                        name: "Speakers".into(),
                        volume_percent: 75,
                        muted: false,
                        is_default: true,
                    },
                    AudioEndpoint {
                        id: 2,
                        name: "HDMI Output".into(),
                        volume_percent: 125,
                        muted: true,
                        is_default: false,
                    },
                ],
                inputs: vec![AudioEndpoint {
                    id: 3,
                    name: "USB Mic".into(),
                    volume_percent: 60,
                    muted: false,
                    is_default: true,
                }],
            })
        }

        fn set(&self, _: &SoundSetArgs) -> Result<SoundSnapshot, ActionError> {
            self.fetch()
        }

        fn spawn_watcher(&self, _tx: Sender<SoundSnapshot>) {}
    }

    #[test]
    fn window_tests_use_small_distinct_pictures_from_their_own_account() {
        use crowbar_actions::appearance::{self, Wallpaper};
        let dir = tempfile::tempdir().unwrap();
        let (paths, _) = fake_backends(&dir);
        let store = paths.theme_store();
        let revision = appearance::load_for_edit(&paths).unwrap().0;
        let mut seen = std::collections::BTreeMap::new();
        for design in crowbar_theme::builtin_themes() {
            for name in &design.backgrounds {
                let file = store.resolve_background_path(&design, Some(name)).unwrap();
                assert!(file.starts_with(dir.path()), "{name}");
                let picture = appearance::preview_background(&paths, &design, name).unwrap();
                assert_eq!((picture.width, picture.height), (32, 18), "{name}");
                assert_eq!(seen.entry(name.clone()).or_insert(picture.digest), &picture.digest);
            }
        }
        assert_eq!(
            seen.values().collect::<std::collections::BTreeSet<_>>().len(),
            seen.len()
        );
        for choice in Wallpaper::ALL {
            let picture = appearance::preview_wallpaper(&paths, &revision, Some(choice)).unwrap();
            assert_eq!(picture.digest, seen[choice.background_filename()]);
        }
    }

    pub(super) fn window_paths(root: &tempfile::TempDir, account: &str) -> AppearancePaths {
        let folder = root.path().join(account).with_extension("art");
        fs::create_dir_all(&folder).unwrap();
        let names: std::collections::BTreeSet<_> = crowbar_theme::builtin_themes()
            .into_iter()
            .flat_map(|design| design.backgrounds)
            .collect();
        for (index, name) in names.into_iter().enumerate() {
            let red = u8::try_from(index).unwrap();
            image::RgbaImage::from_pixel(32, 18, image::Rgba([red, 90, 130, 255]))
                .save(folder.join(name))
                .unwrap();
        }
        let store = crowbar_theme::ThemeStore::new(root.path().join(account), root.path().join("themes"))
            .with_fixture_art(folder);
        AppearancePaths::from(&store)
    }

    pub(crate) fn fake_backends(root: &tempfile::TempDir) -> (AppearancePaths, Backends) {
        let config_dir = root.path().join("config");
        let apps_dir = root.path().join("applications");
        fs::create_dir_all(&config_dir).unwrap();
        fs::create_dir_all(root.path().join(".config")).unwrap();
        fs::create_dir_all(&apps_dir).unwrap();
        fs::write(
            apps_dir.join("firefox.desktop"),
            "[Desktop Entry]\nType=Application\nName=Firefox\nExec=firefox %U\nMimeType=x-scheme-handler/http;x-scheme-handler/https;\nCategories=WebBrowser;\n",
        )
        .unwrap();

        let paths = window_paths(root, "config");
        crowbar_actions::appearance::save_checked(
            &paths,
            &crowbar_actions::appearance::AppearancePreferences::default(),
            &crowbar_actions::appearance::load_for_edit(&paths).unwrap().0,
            crowbar_actions::appearance::AppearanceEdits::default(),
            &NoAnimations,
        )
        .expect("seed saved appearance preferences");
        let backends = Backends {
            watch_settings: false,
            idle_paths: Ok(crowbar_actions::idle_art::IdleArtPaths::in_home(root.path())),
            windows: Arc::new(super::windows::Desktop::default()),
            spelling_available: || true,
            trial_invitation: None,
            start_app: Arc::new(|_| panic!("unexpected app launch")),
            fulcrum: Arc::new(Monitors::default()),
            settings_bridge: Arc::new(FakeSettingsBridge {
                cursor: AtomicBool::new(true),
                ..Default::default()
            }),
            network: Arc::new(FakeNetwork::default()),
            bluetooth: Arc::new(FakeBluetooth::default()),
            audio: Arc::new(FakeAudio),
            clock: Arc::new(super::date_time::Clock::default()),
            snapshot_action: Arc::new(|_, _| panic!("unexpected snapshot action")),
            collect_storage: Arc::new(|| {
                let vol: Volume = serde_json::from_value(serde_json::json!({
                    "target": "/",
                    "fstype": "btrfs",
                    "fsroot": "/@",
                    "size": 32_000_000_000u64,
                    "avail": 20_000_000_000u64,
                    "fs-options": "rw,subvolid=256"
                }))
                .unwrap();
                Ok(StorageReport {
                    inventory: Ok(SnapshotInventory {
                        snapshots: vec![Snapshot {
                            label: "pre-upgrade".into(),
                            created: "2026-12-06 00:00".into(),
                            exclusive_bytes: Some(4096),
                        }],
                        pending: None,
                    }),
                    volumes: vec![vol],
                    shared_home: Some(false),
                })
            }),
            collect_system_info: Arc::new(|| SystemSummary {
                hostname: "crowbar-test".into(),
                os_name: "CrowbarOS".into(),
                kernel: "6.18.0".into(),
                cpu: "Test CPU".into(),
                memory: "2.0 GiB / 8.0 GiB used".into(),
                gpu: "VirtIO GPU".into(),
                disk: "4.0 GiB / 32.0 GiB (btrfs)".into(),
            }),
            default_apps_paths: Ok(crowbar_actions::apps::FolderApps {
                home: root.path().to_owned(),
                uid: crowbar_ipc::peer::current_euid(),
                system_mimeapps: config_dir.join("system-mimeapps.list"),
                system_applications: vec![apps_dir],
            }),
        };
        (paths, backends)
    }

    pub(super) fn capture(paths: &AppearancePaths) -> crowbar_actions::watch::AppearanceSnapshot {
        use crowbar_actions::appearance;
        let (revision, active_theme) = appearance::load_for_edit(paths).unwrap();
        crowbar_actions::watch::AppearanceSnapshot {
            revision: Ok(revision),
            preferences: appearance::load_preferences(paths),
            appearance: appearance::get(paths),
            active_theme,
        }
    }

    pub(super) fn notify(cx: &mut VisualTestContext, view: &gpui::Entity<Settings>, paths: &AppearancePaths) {
        deliver(cx, view, paths, capture(paths));
    }

    pub(super) fn deliver(
        cx: &mut VisualTestContext,
        view: &gpui::Entity<Settings>,
        paths: &AppearancePaths,
        snapshot: crowbar_actions::watch::AppearanceSnapshot,
    ) {
        cx.update(|_, cx| {
            view.update(cx, |settings, cx| {
                settings
                    .pages
                    .appearance
                    .observe(snapshot, crowbar_actions::appearance::theme_catalog(paths), cx);
                cx.notify();
            });
        });
        cx.run_until_parked();
    }

    pub(super) fn click_control(cx: &mut VisualTestContext, role: Role, name: &str) {
        let report = assert_window_tree(cx);
        let control = report
            .find(role, name)
            .unwrap_or_else(|| panic!("expected {role:?} {name:?} in tree: {:#?}", report.controls));
        let scale = cx.update(|window, _| window.scale_factor());
        let center = control
            .center_logical(scale)
            .unwrap_or_else(|| panic!("control {role:?} {name:?} has empty bounds: {:?}", control.bounds));
        cx.simulate_click(center, Modifiers::none());
        cx.run_until_parked();
    }

    pub(super) fn keypress(cx: &mut VisualTestContext, key: &str) {
        cx.simulate_keystrokes(key);
        cx.update(|window, cx| {
            let keystroke = gpui::Keystroke::parse_with_os(key, cx.platform_info().os).unwrap();
            window.dispatch_event(gpui::PlatformInput::KeyUp(gpui::KeyUpEvent { keystroke }), cx);
        });
        cx.run_until_parked();
    }

    fn focused_radio(cx: &mut VisualTestContext, name: &str) {
        let tree = capture_window_tree(cx).unwrap();
        let report = crowbar_ui::audit_tree(Some(&tree)).unwrap();
        let radio = report
            .find(Role::RadioButton, name)
            .unwrap_or_else(|| panic!("missing {name}"));
        assert_eq!(radio.id, tree.focus, "focus on {name}");
        assert_eq!(radio.toggled, Some(Toggled::True), "{name}");
        assert!(!radio.hidden);
        assert!(radio.bounds.is_some());
    }

    #[gpui::test]
    fn undo_reveals_the_saved_design_after_searching_for_a_different_one(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (paths, backends) = fake_backends(&dir);
        super::add_harbor(&paths);
        cx.update(crate::bind_settings_keys);
        cx.update(bind_text_input_keys);
        let (_, cx) = cx.add_window_view(|window, cx| Settings::new(paths, backends, window, cx));
        cx.simulate_resize(size(px(800.), px(640.)));
        cx.run_until_parked();
        cx.simulate_keystrokes("ctrl-f");
        cx.simulate_input("harbor");
        keypress(cx, "enter");
        focused_radio(cx, "Theme: Harbor");
        cx.simulate_keystrokes("down right ctrl-z");
        cx.run_until_parked();
        focused_radio(cx, "Theme: Nullkeel Dark");
        let report = assert_window_tree(cx);
        assert!(report.find(Role::Button, "Clear search").is_none());
        assert!(report.find(Role::Status, "Unsaved changes").is_none());
    }

    #[test]
    fn settings_opens_in_the_work_area_when_its_window_would_overlap_the_dock() {
        let bounds = gpui::Bounds::new(gpui::Point::default(), size(px(980.), px(720.)));
        for (width, height) in [(800., 698.), (1024., 768.), (1366., 768.)] {
            assert!(matches!(
                crate::opening_bounds(bounds, None, &[size(px(width), px(height))]),
                gpui::WindowBounds::Maximized(_)
            ));
        }
        let compact = size(px(1024.), px(768.));
        let wide = size(px(1440.), px(900.));
        for screens in [&[wide][..], &[wide, compact][..], &[]] {
            assert_eq!(
                crate::opening_bounds(bounds, None, screens),
                gpui::WindowBounds::Windowed(bounds)
            );
        }
        assert_eq!(
            crate::opening_bounds(bounds, Some(compact), &[wide, compact]),
            gpui::WindowBounds::Maximized(bounds)
        );
    }

    #[test]
    fn only_a_floating_window_that_no_longer_fits_maximizes_on_display_shrink() {
        let bounds = gpui::Bounds::new(gpui::Point::default(), size(px(980.), px(720.)));
        let floating = gpui::WindowBounds::Windowed(bounds);
        let wide = size(px(1280.), px(960.));
        let small = size(px(427.), px(320.));
        for decorations in [
            gpui::Decorations::Server,
            gpui::Decorations::Client {
                tiling: gpui::Tiling::default(),
            },
        ] {
            let maximize = |window, from, to| crate::maximize_on_shrink(window, decorations, from, to);
            assert!(maximize(floating, wide, small));
            assert!(maximize(floating, wide, size(px(1280.), px(720.))));
            assert!(!maximize(floating, wide, size(px(1219.), px(914.))));
            assert!(maximize(floating, wide, size(px(1024.), px(768.))));
            let large =
                gpui::WindowBounds::Windowed(gpui::Bounds::new(gpui::Point::default(), size(px(1100.), px(870.))));
            assert!(!maximize(large, wide, size(px(1219.), px(914.))));
            assert!(maximize(large, wide, small));
            assert!(!maximize(floating, small, small));
            assert!(!maximize(floating, small, wide));
            for window in [
                gpui::WindowBounds::Fullscreen(bounds),
                gpui::WindowBounds::Maximized(bounds),
            ] {
                assert!(!maximize(window, wide, small));
            }
        }
    }

    #[gpui::test]
    fn opening_displays_checks_a_shrink_observed_on_another_page(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (paths, backends) = fake_backends(&dir);
        cx.update(crate::bind_settings_keys);
        let (view, cx) = cx.add_window_view(|window, cx| Settings::new(paths, backends, window, cx));
        cx.simulate_resize(crate::opening_size());
        cx.run_until_parked();
        cx.update(|window, cx| {
            view.update(cx, |this, cx| {
                let current = crate::display_size(window, cx).unwrap();
                let larger = size(current.width + px(640.), current.height + px(360.));
                this.display_size = Some(larger);
                this.fit_display(window, cx);
                assert_eq!(this.display_size, Some(larger));
                this.select_page(PageId::Displays, window, cx);
                assert_eq!(this.display_size, Some(current));
            });
        });
    }

    #[test]
    fn a_snapped_window_stays_in_its_tile_when_the_desktop_shrinks() {
        let bounds = gpui::Bounds::new(gpui::Point::default(), size(px(636.), px(854.)));
        let window = gpui::WindowBounds::Windowed(bounds);
        let wide = size(px(1280.), px(960.));
        for (tile, desktop) in [
            (size(px(605.), px(808.)), size(px(1219.), px(914.))),
            (size(px(209.), px(214.)), size(px(427.), px(320.))),
        ] {
            let resized = gpui::WindowBounds::Windowed(gpui::Bounds::new(gpui::Point::default(), tile));
            assert!(!crate::maximize_on_shrink(
                resized,
                gpui::Decorations::Server,
                wide,
                desktop
            ));
        }
        for left in [true, false] {
            let tiling = gpui::Tiling {
                top: true,
                bottom: true,
                left,
                right: !left,
            };
            let decorations = gpui::Decorations::Client { tiling };
            for next in [size(px(1219.), px(914.)), size(px(640.), px(480.))] {
                assert!(!crate::maximize_on_shrink(window, decorations, wide, next));
            }
        }
    }

    #[gpui::test]
    fn the_gallery_and_all_switches_fit_above_save_on_a_short_display(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (paths, backends) = fake_backends(&dir);
        cx.update(crate::bind_settings_keys);
        let (view, cx) = cx.add_window_view(|window, cx| Settings::new(paths, backends, window, cx));
        cx.run_until_parked();
        keypress(cx, "right");
        for (width, height) in [(796., 534.), (800., 640.), (1020., 662.), (980., 720.)] {
            cx.simulate_resize(size(px(width), px(height)));
            cx.run_until_parked();
            let report = assert_window_tree(cx);
            let footer = report.find(Role::Button, "Save changes").unwrap().bounds.unwrap();
            for name in ["Studio Mode", "Reduced motion preference", "High contrast"] {
                let bounds = report.find(Role::Switch, name).unwrap().bounds.unwrap();
                assert!(bounds.y1 < footer.y0, "{width} {name} {bounds:?} {footer:?}");
                let scale = cx.update(|w, _| f64::from(w.scale_factor()));
                for tile in report
                    .controls
                    .iter()
                    .filter(|c| c.role == Role::RadioButton && c.name.starts_with("Theme: "))
                {
                    let card = tile.bounds.unwrap();
                    assert!(card.y1 + 16. * scale <= bounds.y0, "{width} {card:?} {bounds:?}");
                }
            }
            let scroll = cx.read(|cx| view.read(cx).pages.appearance.scroll.clone());
            assert_eq!(scroll.max_offset().y, px(0.), "{width}");
        }
        cx.simulate_resize(size(px(796.), px(534.)));
        keypress(cx, "ctrl-i");
        let report = assert_window_tree(cx);
        let scale = cx.update(|w, _| f64::from(w.scale_factor()));
        for name in ["Accent: Orange", "Accent: Default"] {
            let bounds = report.find(Role::RadioButton, name).unwrap().bounds.unwrap();
            assert!(bounds.width() >= 44. * scale, "{name} {bounds:?}");
        }
    }

    #[gpui::test]
    fn dragging_the_short_page_reaches_all_switches_without_editing_the_selection(cx: &mut TestAppContext) {
        use gpui::{MouseButton, point};
        let dir = tempfile::tempdir().unwrap();
        let (paths, backends) = fake_backends(&dir);
        cx.update(crate::bind_settings_keys);
        let (view, cx) = cx.add_window_view(|window, cx| Settings::new(paths, backends, window, cx));
        cx.simulate_resize(size(px(800.), px(596.)));
        cx.run_until_parked();
        cx.simulate_keystrokes("right ctrl-i");
        cx.run_until_parked();
        let scroll = cx.read(|cx| view.read(cx).pages.appearance.scroll.clone());
        assert!(scroll.max_offset().y > px(0.));
        assert_eq!(scroll.offset().y, px(0.));
        let press = point(scroll.bounds().right() - px(6.), scroll.bounds().center().y);
        let end = point(press.x - px(30.), scroll.bounds().bottom());
        cx.simulate_mouse_move(press, None, Modifiers::none());
        cx.simulate_mouse_down(press, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_move(end, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::none());
        cx.run_until_parked();
        assert_eq!(scroll.offset().y, -scroll.max_offset().y);
        let tree = assert_window_tree(cx);
        let save = tree.find(Role::Button, "Save changes").unwrap().bounds.unwrap();
        for name in ["Studio Mode", "Reduced motion preference", "High contrast"] {
            assert!(tree.find(Role::Switch, name).unwrap().bounds.unwrap().y1 < save.y0);
        }
        assert_eq!(
            tree.find(Role::RadioButton, "Theme: Nullkeel Light").unwrap().toggled,
            Some(Toggled::True)
        );
        cx.simulate_click(point(press.x, scroll.bounds().top() + px(8.)), Modifiers::none());
        cx.run_until_parked();
        assert_eq!(scroll.offset().y, px(0.));
    }

    #[gpui::test]
    fn dragging_the_theme_scrollbar_browses_aligned_rows_without_trying_a_theme(cx: &mut TestAppContext) {
        use gpui::{MouseButton, point};
        let dir = tempfile::tempdir().unwrap();
        let (paths, backends) = fake_backends(&dir);
        super::add_harbor(&paths);
        let store = paths.theme_store();
        let before = store.display_appearance().unwrap();
        cx.update(crate::bind_settings_keys);
        let (_, cx) = cx.add_window_view(|window, cx| Settings::new(paths, backends, window, cx));
        cx.simulate_resize(size(px(980.), px(720.)));
        cx.run_until_parked();
        let report = assert_window_tree(cx);
        assert!(report.find(Role::Button, "Next themes").is_none());
        let rail = report.find(Role::ScrollBar, "Browse themes").unwrap().bounds.unwrap();
        let scale = cx.update(|w, _| f64::from(w.scale_factor()));
        let press = point(
            px((f64::midpoint(rail.x0, rail.x1) / scale) as f32),
            px((rail.y0 / scale) as f32 + 9.),
        );
        let end = point(press.x - px(20.), px((rail.y1 / scale) as f32));
        cx.simulate_mouse_move(press, None, Modifiers::none());
        cx.simulate_mouse_down(press, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_move(end, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::none());
        cx.run_until_parked();
        let report = assert_window_tree(cx);
        assert!(report.find(Role::RadioButton, "Theme: Nullkeel Dark").is_none());
        assert!(report.find(Role::RadioButton, "Theme: Harbor").is_some());
        assert!(report.find(Role::Button, "Save changes").is_none());
        keypress(cx, "pageup");
        focused_radio(cx, "Theme: Nullkeel Dark");
        assert_eq!(store.display_appearance().unwrap(), before);
    }

    #[gpui::test]
    fn scrolling_the_theme_grid_browses_more_artwork_without_making_an_edit(cx: &mut TestAppContext) {
        use gpui::{ScrollDelta, ScrollEvent, ScrollSource, TouchPhase, point};
        let dir = tempfile::tempdir().unwrap();
        let (paths, backends) = fake_backends(&dir);
        let store = paths.theme_store();
        let saved = store.display_appearance().unwrap();
        cx.update(crate::bind_settings_keys);
        let (_, cx) = cx.add_window_view(|window, cx| Settings::new(paths, backends, window, cx));
        cx.simulate_resize(size(px(980.), px(720.)));
        cx.run_until_parked();
        let report = assert_window_tree(cx);
        let scale = cx.update(|window, _| window.scale_factor());
        let position = report
            .find(Role::RadioButton, "Theme: Nullkeel Dark")
            .unwrap()
            .center_logical(scale)
            .unwrap();
        let scroll = |cx: &mut VisualTestContext, delta| {
            cx.simulate_event(ScrollEvent {
                position,
                delta: ScrollDelta::Lines(point(0., delta)),
                modifiers: Default::default(),
                touch_phase: TouchPhase::Moved,
                source: ScrollSource::Pointer,
            });
            cx.run_until_parked();
            let report = assert_window_tree(cx);
            assert!(report.find(Role::Status, "Active theme: Nullkeel Dark").is_some());
            assert!(report.find(Role::Status, "Unsaved changes").is_none());
            assert!(report.find(Role::Button, "Save changes").is_none());
            assert_eq!(store.display_appearance().unwrap(), saved);
            report.find(Role::RadioButton, "Theme: Nullkeel Dark").is_some()
        };
        assert!(!scroll(cx, -1.));
        assert!(scroll(cx, 1.));
        focused_radio(cx, "Theme: Nullkeel Dark");
        keypress(cx, "pagedown");
        assert!(
            assert_window_tree(cx)
                .find(Role::RadioButton, "Theme: Nullkeel Dark")
                .is_none()
        );
        keypress(cx, "pageup");
        focused_radio(cx, "Theme: Nullkeel Dark");
        keypress(cx, "ctrl-f");
        assert!(!scroll(cx, -1.));
        let tree = capture_window_tree(cx).unwrap();
        let report = crowbar_ui::audit_tree(Some(&tree)).unwrap();
        assert_eq!(report.find(Role::TextInput, "Search themes").unwrap().id, tree.focus);
        assert_eq!(store.display_appearance().unwrap(), saved);
    }

    #[gpui::test]
    fn a_filtered_pair_keeps_equal_tiles_smaller_than_the_preview_and_clear_of_switches(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (paths, backends) = fake_backends(&dir);
        cx.update(crate::bind_settings_keys);
        let (view, cx) = cx.add_window_view(|window, cx| Settings::new(paths, backends, window, cx));
        cx.simulate_resize(size(px(1020.), px(662.)));
        cx.run_until_parked();
        keypress(cx, "ctrl-f");
        cx.simulate_input("paper");
        cx.run_until_parked();
        click_control(cx, Role::RadioButton, "Theme: Nullkeel Paper");
        keypress(cx, "right");
        focused_radio(cx, "Theme: Warm Paper");
        for (width, height) in [(1020., 662.), (980., 720.), (800., 640.)] {
            cx.simulate_resize(size(px(width), px(height)));
            cx.run_until_parked();
            let report = assert_window_tree(cx);
            assert_eq!(
                report
                    .controls
                    .iter()
                    .filter(|c| c.name.starts_with("Theme: ") && c.role == Role::RadioButton)
                    .count(),
                2
            );
            let scale = cx.update(|w, _| f64::from(w.scale_factor()));
            let bounds = |name| report.find(Role::RadioButton, name).unwrap().bounds.unwrap();
            let paper = bounds("Theme: Nullkeel Paper");
            let warm = bounds("Theme: Warm Paper");
            let toggle = report.find(Role::Switch, "Studio Mode").unwrap().bounds.unwrap();
            assert_eq!(paper.y0, warm.y0);
            assert_eq!(paper.y1, warm.y1);
            assert!((paper.width() - warm.width()).abs() <= scale);
            assert!(warm.width() <= 254. * scale, "{width} {warm:?}");
            assert!(warm.y1 + 16. * scale <= toggle.y0, "{width} {warm:?} {toggle:?}");
            assert!(toggle.height() >= 60. * scale, "{width} {toggle:?}");
            let scroll = cx.read(|cx| view.read(cx).pages.appearance.scroll.clone());
            assert_eq!(scroll.max_offset().y, px(0.), "{width}");
        }
    }

    fn add_personal_themes(paths: &AppearancePaths, count: usize) {
        let store = paths.theme_store();
        for i in 0..count {
            let mut theme = crowbar_theme::builtin::nord();
            theme.id = format!("custom-{i:03}");
            theme.name = format!("Custom {i:03}");
            theme.backgrounds.clear();
            let root = store.user_themes_dir().join(&theme.id);
            fs::create_dir_all(&root).unwrap();
            fs::write(root.join("theme.json"), serde_json::to_vec(&theme).unwrap()).unwrap();
        }
    }

    #[gpui::test]
    fn maximized_appearance_keeps_the_desktop_and_theme_grid_in_proportion(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (paths, backends) = fake_backends(&dir);
        add_personal_themes(&paths, 6);
        let (_, cx) = cx.add_window_view(|window, cx| Settings::new(paths, backends, window, cx));
        cx.simulate_resize(size(px(1920.), px(1080.)));
        cx.run_until_parked();
        let report = assert_window_tree(cx);
        let scale = cx.update(|window, _| f64::from(window.scale_factor()));
        let tile = report
            .find(Role::RadioButton, "Theme: Nullkeel Dark")
            .unwrap()
            .bounds
            .unwrap();
        assert!(tile.width() <= tile.height() * 2.2, "{tile:?}");
        let preview = report
            .controls
            .iter()
            .find(|c| c.name.starts_with("Desktop preview:"))
            .unwrap()
            .bounds
            .unwrap();
        assert!(preview.width() >= 390. * scale, "{preview:?}");
        assert!((tile.x0 - preview.x0).abs() < 2. * scale);
        click_control(cx, Role::Button, "Customize");
        let report = assert_window_tree(cx);
        assert!(report.find(Role::Button, "Reset theme").is_some());
        for (width, height, shown) in [
            (1920., 1080., 10),
            (1280., 960., 10),
            (1920., 1200., 15),
            (980., 896., 8),
        ] {
            cx.simulate_resize(size(px(width), px(height)));
            cx.run_until_parked();
            let report = assert_window_tree(cx);
            let themes = report
                .controls
                .iter()
                .filter(|c| c.role == Role::RadioButton && c.name.starts_with("Theme: "));
            assert!(report.find(Role::Button, "Reset theme").is_some());
            assert_eq!(themes.count(), shown, "{width} × {height}");
            let toggle = report.find(Role::Switch, "Studio Mode").unwrap().bounds.unwrap();
            assert!(
                toggle.y1 < (f64::from(height) - 56.) * scale,
                "{width} × {height}: {toggle:?}"
            );
        }
    }

    #[gpui::test]
    fn tiled_appearance_keeps_the_title_above_its_tools_and_can_stage_a_picture(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (paths, backends) = fake_backends(&dir);
        cx.update(crate::bind_settings_keys);
        let (_, cx) = cx.add_window_view(|window, cx| Settings::new(paths, backends, window, cx));
        cx.simulate_resize(size(px(716.), px(808.)));
        cx.run_until_parked();
        let report = assert_window_tree(cx);
        let active = report
            .find(Role::Status, "Active theme: Nullkeel Dark")
            .unwrap()
            .bounds
            .unwrap();
        let tools = report.find(Role::Button, "Customize").unwrap().bounds.unwrap();
        assert!(active.y1 < tools.y0, "{active:?} {tools:?}");
        let choose = report.find(Role::Button, "Choose image…").unwrap();
        assert!(!choose.disabled);
        keypress(cx, "right");
        let report = assert_window_tree(cx);
        let active = report.find(Role::Button, "Choose image…").unwrap();
        assert!(!active.disabled);
        assert_eq!(choose.bounds.unwrap().size(), active.bounds.unwrap().size());
        let tree = capture_window_tree(cx).unwrap();
        let (_, node) = tree.nodes.iter().find(|(id, _)| *id == active.id).unwrap();
        assert!(node.description().unwrap().contains("Save changes to keep it"));
        let preview = report.find(Role::Status, "Unsaved changes").unwrap().bounds.unwrap();
        let saved = report
            .find(Role::Status, "Active theme: Nullkeel Dark")
            .unwrap()
            .bounds
            .unwrap();
        assert!(preview.y1 <= saved.y0);
        keypress(cx, "ctrl-z");
        let undone = assert_window_tree(cx);
        assert!(undone.find(Role::Button, "Choose image…").is_some());
        assert!(undone.find(Role::Status, "Back to Nullkeel Dark.").is_some());
    }

    #[gpui::test]
    fn details_keep_one_full_row_of_desktops_accessible_above_the_save_bar(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (paths, backends) = fake_backends(&dir);
        cx.update(crate::bind_settings_keys);
        let (view, cx) = cx.add_window_view(|window, cx| Settings::new(paths, backends, window, cx));
        cx.simulate_resize(size(px(980.), px(720.)));
        cx.run_until_parked();
        keypress(cx, "right");
        keypress(cx, "ctrl-i");
        let scroll = cx.read(|cx| view.read(cx).pages.appearance.scroll.clone());
        let report = assert_window_tree(cx);
        let top = |name| report.find(Role::Button, name).unwrap().bounds.unwrap().y0;
        assert_eq!(top("Style…"), top("Icons & cursors…"));
        assert_eq!(top("Style…"), top("Apps…"));
        assert_eq!(top("Typography…"), top("Icons & cursors…"));
        assert_eq!(top("Reset theme"), top("Theme Studio"));
        assert_eq!(scroll.max_offset().y, px(0.));
        let tiles = report
            .controls
            .iter()
            .filter(|c| c.role == Role::RadioButton && c.name.starts_with("Theme: "))
            .collect::<Vec<_>>();
        assert_eq!(tiles.len(), 4);
        let save = report.find(Role::Button, "Save changes").unwrap().bounds.unwrap();
        assert!(
            tiles
                .iter()
                .all(|tile| tile.bounds.is_some_and(|bounds| bounds.y1 < save.y0))
        );
        let scrollbar = report.find(Role::ScrollBar, "Browse themes").unwrap().bounds.unwrap();
        let scale = cx.update(|window, _| f64::from(window.scale_factor()));
        cx.simulate_click(
            gpui::point(
                px((f64::midpoint(scrollbar.x0, scrollbar.x1) / scale) as f32),
                px((scrollbar.y1 / scale) as f32 - 6.),
            ),
            Modifiers::none(),
        );
        cx.run_until_parked();
        assert!(
            assert_window_tree(cx)
                .find(Role::RadioButton, "Theme: Nullkeel Light")
                .is_none()
        );
        keypress(cx, "ctrl-i");
        let report = assert_window_tree(cx);
        assert_eq!(
            report
                .controls
                .iter()
                .filter(|c| c.role == Role::RadioButton && c.name.starts_with("Theme: "))
                .count(),
            8
        );
        assert_eq!(
            report.find(Role::RadioButton, "Theme: Nullkeel Light").unwrap().toggled,
            Some(Toggled::True)
        );
    }

    #[gpui::test]
    fn a_saved_desktop_puts_the_artwork_before_editing_commands(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (paths, backends) = fake_backends(&dir);
        cx.update(crate::bind_settings_keys);
        let (_, cx) = cx.add_window_view(|window, cx| Settings::new(paths, backends, window, cx));
        cx.simulate_resize(size(px(980.), px(720.)));
        cx.run_until_parked();
        let report = assert_window_tree(cx);
        let scale = cx.update(|window, _| f64::from(window.scale_factor()));
        let preview = report
            .controls
            .iter()
            .find(|c| c.name.starts_with("Desktop preview:"))
            .unwrap()
            .bounds
            .unwrap();
        assert!(
            preview.width() >= 280. * scale && preview.height() >= 150. * scale,
            "{preview:?}"
        );
        for name in ["Reset theme", "Theme Studio", "Undo", "Save changes"] {
            assert!(report.find(Role::Button, name).is_none(), "{name}");
        }
        keypress(cx, "right");
        let report = assert_window_tree(cx);
        for name in ["Undo", "Save changes"] {
            assert!(!report.find(Role::Button, name).unwrap().disabled, "{name}");
        }
        keypress(cx, "ctrl-i");
        let report = assert_window_tree(cx);
        assert!(report.find(Role::Button, "Reset theme").is_some());
        assert!(report.find(Role::Button, "Theme Studio").is_some());
    }

    #[gpui::test]
    fn favorites_follow_the_catalog_choice_on_open_and_return_without_losing_a_draft(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (paths, backends) = fake_backends(&dir);
        let harbor = super::add_harbor(&paths);
        let store = paths.theme_store();
        let initial = store.display_appearance().unwrap();
        store.set_theme_favorite(&harbor, true).unwrap();
        cx.update(crate::bind_settings_keys);
        cx.update(bind_text_input_keys);
        let (_, cx) = cx.add_window_view(|window, cx| Settings::new(paths, backends, window, cx));
        cx.simulate_resize(size(px(800.), px(640.)));
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked();
        cx.simulate_keystrokes("ctrl-f");
        cx.simulate_input("Harbor");
        keypress(cx, "enter");
        let starred = |cx: &mut VisualTestContext| {
            let report = assert_window_tree(cx);
            let card = report.find(Role::RadioButton, "Theme: Harbor").unwrap();
            assert_eq!(card.toggled, Some(Toggled::True));
            assert!(report.find(Role::Button, "Save changes").is_some());
            let tree = capture_window_tree(cx).unwrap();
            let (_, node) = tree.nodes.iter().find(|(id, _)| *id == card.id).unwrap();
            node.description().unwrap().contains("Favorite")
        };
        assert!(starred(cx));
        for marked in [false, true] {
            cx.deactivate_window();
            store.set_theme_favorite(&harbor, marked).unwrap();
            cx.update(|window, _| window.activate_window());
            cx.run_until_parked();
            assert_eq!(starred(cx), marked);
            focused_radio(cx, "Theme: Harbor");
        }
        assert_eq!(store.display_appearance().unwrap(), initial);
    }

    #[gpui::test]
    fn search_filters_without_editing_and_escape_keeps_the_selected_second_picture(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (paths, backends) = fake_backends(&dir);
        let harbor = super::add_harbor(&paths);
        let store = paths.theme_store();
        let initial = store.display_appearance().unwrap();
        cx.update(crate::bind_settings_keys);
        cx.update(bind_text_input_keys);
        let (_, cx) = cx.add_window_view(|window, cx| Settings::new(paths, backends, window, cx));
        cx.simulate_resize(size(px(800.), px(640.)));
        cx.run_until_parked();
        focused_radio(cx, "Theme: Nullkeel Dark");
        cx.simulate_keystrokes("ctrl-f");
        cx.simulate_input("HaRbOr personal");
        cx.run_until_parked();
        let report = assert_window_tree(cx);
        assert!(report.find(Role::TextInput, "Search themes").is_some());
        assert!(report.find(Role::RadioButton, "Theme: Nullkeel Dark").is_none());
        assert_eq!(
            report.find(Role::RadioButton, "Theme: Harbor").unwrap().toggled,
            Some(Toggled::False)
        );
        assert!(report.find(Role::Button, "Save changes").is_none());
        keypress(cx, "enter");
        focused_radio(cx, "Theme: Harbor");
        cx.simulate_keystrokes("down right");
        focused_radio(cx, "Wallpaper: harbor-west.png");
        cx.simulate_keystrokes("ctrl-f ctrl-a");
        cx.simulate_input("missing design");
        keypress(cx, "enter");
        let empty = assert_window_tree(cx);
        assert!(empty.find(Role::Status, "No themes match your search").is_some());
        assert_eq!(
            empty
                .find(Role::RadioButton, "Wallpaper: harbor-west.png")
                .unwrap()
                .toggled,
            Some(Toggled::True)
        );
        assert_eq!(store.display_appearance().unwrap(), initial);
        keypress(cx, "escape");
        focused_radio(cx, "Theme: Harbor");
        assert!(assert_window_tree(cx).find(Role::ScrollBar, "Browse themes").is_some());
        cx.simulate_keystrokes("ctrl-s");
        cx.run_until_parked();
        let saved = store.display_appearance().unwrap();
        assert_eq!(saved.revision(), initial.revision() + 1);
        assert!(saved.matches_theme(&harbor));
        assert_eq!(saved.identity(&store).selected_background(), Some("harbor-west.png"));
    }

    #[gpui::test]
    async fn live_settings_show_the_draft_wallpaper_until_undo_expiry_or_save(cx: &mut TestAppContext) {
        use crowbar_actions::appearance::preview_fixture;
        use std::os::unix::net::UnixListener;
        cx.executor().allow_parking();
        cx.update(crate::bind_settings_keys);
        let dir = tempfile::tempdir().unwrap();
        let (paths, mut backends) = fake_backends(&dir);
        backends.start_app = Arc::new(|args| {
            assert_eq!(args.id, "com.crowbaros.ThemeStudio.desktop");
            Ok(())
        });
        let store = paths.theme_store();
        let before = store.display_appearance().unwrap();
        let socket = dir.path().join("launcher");
        let listener = UnixListener::bind(&socket).unwrap();
        let paths = paths.with_launcher_socket(socket);
        let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
        cx.simulate_resize(size(px(980.), px(720.)));
        cx.run_until_parked();
        let showing = |s: &Settings| {
            matches!(
                s.pages.appearance.state.preview_scope(),
                Some(crate::pages::appearance::PreviewScope::Desktop)
            )
        };
        for action in [
            "ctrl-z",
            "expire",
            "leave",
            "leave-picking",
            "return-picking",
            "studio-picking",
            "ctrl-s",
        ] {
            let peer = preview_fixture::receive(&listener);
            keypress(cx, "right");
            cx.condition(&view, |s, _| showing(s)).await;
            let shown = peer.join().unwrap();
            assert_eq!(shown.edit.active.theme_id, "nullkeel-light");
            assert_eq!(shown.edit.active.background.as_deref(), Some("hoarfrost.png"));
            assert!(!shown.edit.keep_wallpaper);
            assert_eq!(shown.edit.settings.editor.as_ref(), Some(&shown.edit.active));
            assert_eq!(store.display_appearance().unwrap(), before);
            let picking = action.ends_with("-picking");
            if action == "leave" || picking {
                let photo = dir.path().join("photo.png");
                if picking {
                    image::RgbaImage::from_pixel(2, 1, image::Rgba([12, 34, 56, 255]))
                        .save(&photo)
                        .unwrap();
                    keypress(cx, "ctrl-shift-w");
                    assert!(cx.did_prompt_for_paths());
                }
                if action == "studio-picking" {
                    keypress(cx, "ctrl-shift-e");
                } else {
                    click_control(cx, Role::Tab, "Displays");
                }
                shown.assert_released();
                if action == "return-picking" {
                    click_control(cx, Role::Tab, "Appearance");
                }
                if picking {
                    cx.simulate_path_prompt_response(|_| Some(vec![photo]));
                    cx.run_until_parked();
                }
                if matches!(action, "leave" | "leave-picking") {
                    click_control(cx, Role::Tab, "Appearance");
                }
                cx.read(|cx| {
                    let page = &view.read(cx).pages.appearance;
                    assert!(page.has_unsaved_edits());
                    assert_eq!(page.state.compact_notice(), Some("Preview ended"));
                });
                let peer = preview_fixture::receive(&listener);
                click_control(cx, Role::Switch, "Reduced motion preference");
                cx.condition(&view, |s, _| showing(s)).await;
                let next = peer.join().unwrap();
                assert_ne!(next.edit.settings.reduced_motion, before.preferences().reduced_motion);
                assert_eq!(next.edit.active.theme_id, "nullkeel-light");
                if picking {
                    let (_, pixels) = crowbar_theme::wallpaper::decode(&next.pixels).unwrap();
                    assert_eq!(pixels, [12, 34, 56, 255].repeat(2));
                }
                keypress(cx, "ctrl-z");
                next.assert_released();
            } else if action == "expire" {
                drop(shown);
                cx.condition(&view, |s, _| !showing(s)).await;
                cx.run_until_parked();
                assert!(cx.read(|cx| view.read(cx).pages.appearance.has_unsaved_edits()));
                keypress(cx, "ctrl-z");
            } else {
                keypress(cx, action);
                shown.assert_released();
            }
            if action != "ctrl-s" {
                assert_eq!(store.display_appearance().unwrap(), before);
            }
        }
        let saved = store.display_appearance().unwrap();
        assert_eq!(saved.revision(), before.revision() + 1);
        assert_eq!(saved.theme_id(), "nullkeel-light");
        assert_eq!(saved.background(), Some("hoarfrost.png"));
    }

    #[gpui::test]
    async fn a_new_picture_ends_the_live_draft_and_stays_pinned_on_the_next_edit(cx: &mut TestAppContext) {
        use crowbar_actions::appearance::{self, preview_fixture};
        use std::os::unix::net::UnixListener;
        cx.executor().allow_parking();
        cx.update(crate::bind_settings_keys);
        let dir = tempfile::tempdir().unwrap();
        let (paths, backends) = fake_backends(&dir);
        let socket = dir.path().join("launcher");
        let listener = UnixListener::bind(&socket).unwrap();
        let paths = paths.with_launcher_socket(socket);
        let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
        cx.simulate_resize(size(px(980.), px(720.)));
        cx.run_until_parked();
        let peer = preview_fixture::receive(&listener);
        keypress(cx, "right");
        let live = |s: &Settings| {
            matches!(
                s.pages.appearance.state.preview_scope(),
                Some(crate::pages::appearance::PreviewScope::Desktop)
            )
        };
        cx.condition(&view, |s, _| live(s)).await;
        let shown = peer.join().unwrap();
        let (base, _) = appearance::load_for_edit(&paths).unwrap();
        appearance::set_personal_wallpaper(&paths, &base, 1, 1, &[42; 4]).unwrap();
        notify(cx, &view, &paths);
        notify(cx, &view, &paths);
        shown.assert_released();
        assert!(cx.read(|cx| !live(view.read(cx))));
        let tree = assert_window_tree(cx);
        assert!(
            tree.find(Role::Status, "Light · Personal picture across themes")
                .is_some()
        );
        let peer = preview_fixture::receive(&listener);
        click_control(cx, Role::Switch, "Reduced motion preference");
        cx.condition(&view, |s, _| live(s)).await;
        let next = peer.join().unwrap();
        assert_eq!(next.edit.settings.base_revision, base.choice().revision() + 1);
        assert!(next.edit.keep_wallpaper);
        assert!(next.pixels.is_empty());
        keypress(cx, "ctrl-z");
        next.assert_released();
    }

    #[gpui::test]
    async fn customize_keeps_the_reviewed_picture_and_releases_the_desktop_on_exit(cx: &mut TestAppContext) {
        use crowbar_actions::appearance;
        use std::io::{BufRead, BufReader, Read, Write};
        use std::os::unix::net::UnixListener;
        use std::time::Duration;

        cx.executor().allow_parking();
        cx.update(crate::bind_settings_keys);
        for finish in ["ctrl-z", "ctrl-s", "alt-r", "expire", "leave", "leave-while-opening"] {
            let dir = tempfile::tempdir().unwrap();
            let (paths, mut backends) = fake_backends(&dir);
            let harbor = super::add_harbor(&paths);
            let picture = "harbor-west.png";
            let digest = appearance::preview_background(&paths, &harbor, picture).unwrap().digest;
            let design = appearance::catalog_fingerprint(&harbor).unwrap();
            let store = paths.theme_store();
            let baseline = store.display_appearance().unwrap();
            let revision = baseline.revision();
            let path = dir.path().join("launcher");
            let listener = UnixListener::bind(&path).unwrap();
            let paths = paths.with_launcher_socket(path);
            backends.trial_invitation = Some("a".repeat(32));
            let peer = std::thread::spawn(move || {
                let (mut owner, _) = listener.accept().unwrap();
                owner.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
                let mut line = String::new();
                BufReader::new(&owner).read_line(&mut line).unwrap();
                let request: serde_json::Value = serde_json::from_str(&line).unwrap();
                assert_eq!(request["command"]["action"], "accept");
                assert_eq!(request["command"]["base_revision"], revision);
                writeln!(
                    owner,
                    "{}",
                    serde_json::json!({
                        "ok":true, "trial":{
                            "trial_id":"b".repeat(32), "theme_id":"harbor", "background":picture,
                            "sequence":5,"base_revision":revision,"keeps_photo":false,"expires_in_seconds":90
                        }, "digest":digest,"design":design
                    })
                )
                .unwrap();
                owner
            });
            let (view, cx) = cx.add_window_view(|window, cx| {
                let mut settings = Settings::new(paths, backends, window, cx);
                if finish == "leave-while-opening" {
                    settings.select_page(PageId::Displays, window, cx);
                }
                settings
            });
            cx.simulate_resize(size(px(800.), px(640.)));
            cx.run_until_parked();
            if finish == "leave-while-opening" {
                let mut owner = peer.join().unwrap();
                owner.set_nonblocking(true).unwrap();
                assert_eq!(owner.read(&mut [0]).unwrap(), 0);
                assert_eq!(store.display_appearance().unwrap(), baseline);
                assert!(cx.read(|cx| view.read(cx).pages.appearance.has_unsaved_edits()));
                continue;
            }
            focused_radio(cx, "Theme: Harbor");
            let tree = assert_window_tree(cx);
            let footer = |cx: &VisualTestContext| cx.read(|cx| view.read(cx).pages.appearance.footer_status());
            assert_eq!(footer(cx), "Previewing on your desktop. Undo returns to Nullkeel Dark.");
            assert!(tree.find(Role::Status, "Unsaved changes").is_some());
            assert_eq!(
                tree.find(Role::RadioButton, "Wallpaper: harbor-west.png")
                    .unwrap()
                    .toggled,
                Some(Toggled::True)
            );
            cx.simulate_resize(size(px(213.), px(133.)));
            cx.run_until_parked();
            super::compact::visible(cx, Role::Status, "Desktop preview");
            super::compact::visible(cx, Role::RadioButton, "Theme: Harbor");
            super::compact::visible(cx, Role::Button, "Undo");
            super::compact::visible(cx, Role::Button, "Save changes");
            if finish != "expire" {
                keypress(cx, "ctrl-h");
                super::compact::visible(cx, Role::Status, "Desktop preview");
            }
            focused_radio(cx, "Theme: Harbor");
            if matches!(finish, "ctrl-s" | "ctrl-z") {
                cx.simulate_resize(size(px(209.), px(27.)));
                cx.run_until_parked();
                super::compact::visible(cx, Role::Status, "Desktop preview");
                click_control(cx, Role::Button, "Full screen");
                cx.simulate_resize(size(px(213.), px(133.)));
                cx.run_until_parked();
                super::compact::visible(cx, Role::Status, "Desktop preview");
                super::compact::visible(cx, Role::Button, "Exit full screen");
            }
            assert_eq!(store.display_appearance().unwrap(), baseline);
            let mut owner = peer.join().unwrap();
            owner.set_nonblocking(true).unwrap();
            assert_eq!(owner.read(&mut [0]).unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
            if finish == "leave" {
                cx.simulate_resize(size(px(980.), px(720.)));
                cx.run_until_parked();
                click_control(cx, Role::Tab, "Displays");
                assert_eq!(owner.read(&mut [0]).unwrap(), 0);
                assert_eq!(store.display_appearance().unwrap(), baseline);
                click_control(cx, Role::Tab, "Appearance");
                assert!(cx.read(|cx| view.read(cx).pages.appearance.has_unsaved_edits()));
                cx.simulate_resize(size(px(213.), px(133.)));
                cx.run_until_parked();
                super::compact::visible(cx, Role::Status, "Settings preview");
                keypress(cx, "ctrl-s");
                cx.run_until_parked();
            } else if finish == "expire" {
                drop(owner);
                cx.condition(&view, |settings, _| {
                    settings
                        .pages
                        .appearance
                        .footer_status()
                        .starts_with("Desktop preview ended")
                })
                .await;
                cx.run_until_parked();
                assert_eq!(footer(cx), "Desktop preview ended. Your changes are still in Settings.");
                super::compact::visible(cx, Role::Status, "Settings preview");
                super::compact::visible(cx, Role::Status, "Preview ended");
                super::compact::visible(cx, Role::Button, "Save changes");
                focused_radio(cx, "Theme: Harbor");
                assert_eq!(store.display_appearance().unwrap(), baseline);
                keypress(cx, "ctrl-s");
                cx.run_until_parked();
            } else {
                keypress(cx, finish);
                cx.run_until_parked();
                owner.set_nonblocking(false).unwrap();
                assert_eq!(owner.read(&mut [0]).unwrap(), 0);
            }
            let saved = store.display_appearance().unwrap();
            if matches!(finish, "ctrl-s" | "expire" | "leave") {
                assert!(saved.matches_theme(&harbor));
                assert_eq!(saved.background(), Some(picture));
                assert_eq!(saved.revision(), revision + 1);
            } else {
                assert_eq!(saved, baseline);
            }
        }
    }

    #[gpui::test]
    fn inspect_and_reset_keep_switches_and_retry_the_whole_draft(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (paths, backends) = fake_backends(&dir);
        let harbor = super::add_harbor(&paths);
        let store = paths.theme_store();
        crowbar_actions::appearance::apply_theme(&paths, &harbor.id, Some("harbor-west.png")).unwrap();
        let before = store.display_appearance().unwrap();
        cx.update(crate::bind_settings_keys);
        let (_, cx) = cx.add_window_view(|window, cx| Settings::new(paths, backends, window, cx));
        cx.simulate_resize(size(px(980.), px(720.)));
        cx.run_until_parked();
        focused_radio(cx, "Theme: Harbor");
        cx.simulate_keystrokes("ctrl-i");
        let details = assert_window_tree(cx);
        assert!(
            details
                .find(Role::Status, "Variant: Dark · Personal · harbor")
                .is_some()
        );
        assert!(
            details
                .find(Role::Status, "Wallpaper: harbor-west.png · Saved choice")
                .is_some()
        );
        keypress(cx, "escape");
        assert!(
            assert_window_tree(cx)
                .find(Role::Status, "Variant: Dark · Personal · harbor")
                .is_none()
        );
        cx.simulate_keystrokes("alt-r");
        focused_radio(cx, "Theme: Harbor");
        let preview = assert_window_tree(cx);
        assert!(preview.find(Role::Status, "Unsaved changes").is_some());
        assert_eq!(
            preview
                .find(Role::RadioButton, "Wallpaper: harbor-east.png")
                .unwrap()
                .toggled,
            Some(Toggled::True)
        );
        assert_eq!(store.display_appearance().unwrap(), before);
        cx.simulate_keystrokes("ctrl-z down");
        focused_radio(cx, "Wallpaper: harbor-west.png");
        cx.simulate_keystrokes("alt-r ctrl-i");
        assert!(
            assert_window_tree(cx)
                .find(Role::Status, "Wallpaper: harbor-east.png · Theme default")
                .is_some()
        );
        let lock = store.lock_appearance().unwrap();
        cx.simulate_keystrokes("ctrl-s");
        cx.run_until_parked();
        assert_eq!(store.display_appearance().unwrap(), before);
        assert!(assert_window_tree(cx).find(Role::Status, "Unsaved changes").is_some());
        assert!(
            !assert_window_tree(cx)
                .find(Role::Button, "Save changes")
                .unwrap()
                .disabled
        );
        drop(lock);
        cx.simulate_keystrokes("ctrl-s");
        cx.run_until_parked();
        let saved = store.display_appearance().unwrap();
        assert_eq!(saved.revision(), before.revision() + 1);
        assert_eq!(saved.identity(&store).selected_background(), Some("harbor-east.png"));
        assert!(saved.matches_theme(&harbor));
        assert_eq!(saved.preferences().reduced_motion, before.preferences().reduced_motion);
        assert_eq!(saved.preferences().studio, before.preferences().studio);
        assert!(assert_window_tree(cx).find(Role::Status, "Unsaved changes").is_none());
    }

    #[gpui::test]
    fn a_pinned_picture_leaves_the_wallpaper_pager_inside_the_compact_window(cx: &mut TestAppContext) {
        use crowbar_actions::appearance;
        let dir = tempfile::tempdir().unwrap();
        let (paths, backends) = fake_backends(&dir);
        let store = paths.theme_store();
        let pictures = (1..=5)
            .map(|i| {
                let path = dir.path().join(format!("mist-{i}.png"));
                image::RgbaImage::from_pixel(3, 2, image::Rgba([i, 40, 75, 255]))
                    .save(&path)
                    .unwrap();
                path
            })
            .collect::<Vec<_>>();
        let theme = store
            .save_custom_theme(
                "Mist",
                crowbar_theme::builtin::nord().colors,
                crowbar_theme::Appearance::Dark,
                &pictures,
            )
            .unwrap();
        appearance::apply_theme(&paths, &theme.id, None).unwrap();
        let (revision, _) = appearance::load_for_edit(&paths).unwrap();
        appearance::pin_wallpaper(&paths, &revision, &pictures[4]).unwrap();
        let before = store.display_appearance().unwrap();
        cx.update(crate::bind_settings_keys);
        let (_, cx) = cx.add_window_view(|window, cx| Settings::new(paths, backends, window, cx));
        cx.simulate_resize(size(px(800.), px(640.)));
        cx.run_until_parked();
        let report = assert_window_tree(cx);
        let scale = cx.update(|window, _| f64::from(window.scale_factor()));
        let right = scale * 778.;
        let pager = report.find(Role::Button, "Next wallpapers").unwrap().bounds.unwrap();
        assert!(pager.x1 < right, "{pager:?} beyond {right}");
        let unpin = report
            .find(Role::Button, "Unpin and follow theme wallpaper")
            .unwrap()
            .bounds
            .unwrap();
        let previous = report
            .find(Role::Button, "Previous wallpapers")
            .unwrap()
            .bounds
            .unwrap();
        assert!(unpin.x1 + 32. * scale < previous.x0, "{unpin:?} {previous:?}");
        click_control(cx, Role::Button, "Next wallpapers");
        assert!(
            assert_window_tree(cx)
                .find(Role::RadioButton, "Wallpaper: mist-5.png")
                .is_some()
        );
        assert_eq!(store.display_appearance().unwrap(), before);
    }

    #[gpui::test]
    fn settings_pins_one_picture_and_follows_the_last_collection_choice(cx: &mut TestAppContext) {
        use crowbar_actions::appearance;
        let dir = tempfile::tempdir().unwrap();
        let (paths, backends) = fake_backends(&dir);
        let harbor = super::add_harbor(&paths);
        appearance::apply_theme(&paths, &harbor.id, Some("harbor-west.png")).unwrap();
        let store = paths.theme_store();
        let original = store.display_appearance().unwrap();
        let picture = dir.path().join("lake.png");
        let pixels = [7u8, 88, 164, 255];
        image::RgbaImage::from_pixel(3, 2, image::Rgba(pixels))
            .save(&picture)
            .unwrap();
        cx.update(crate::bind_settings_keys);
        let (_, cx) = cx.add_window_view(|window, cx| Settings::new(paths, backends, window, cx));
        cx.simulate_resize(size(px(980.), px(720.)));
        cx.run_until_parked();
        assert!(assert_window_tree(cx).find(Role::Status, "Theme wallpaper").is_some());
        click_control(cx, Role::Button, "Choose image…");
        cx.run_until_parked();
        let choosing = assert_window_tree(cx);
        assert!(choosing.find(Role::Button, "Saving…").is_none());
        assert!(choosing.find(Role::Button, "Undo").is_none());
        cx.simulate_path_prompt_response(|options| {
            assert!(options.files && !options.directories && !options.multiple);
            None
        });
        cx.run_until_parked();
        assert_eq!(store.display_appearance().unwrap(), original);
        cx.simulate_keystrokes("ctrl-shift-w");
        cx.simulate_path_prompt_response(|_| Some(vec![picture.clone()]));
        cx.run_until_parked();
        assert_eq!(store.display_appearance().unwrap(), original);
        let staged = assert_window_tree(cx);
        assert!(staged.find(Role::Status, "Personal picture · Pinned").is_some());
        assert!(staged.find(Role::Button, "Undo").is_some());
        keypress(cx, "ctrl-z");
        assert_eq!(store.display_appearance().unwrap(), original);
        assert!(assert_window_tree(cx).find(Role::Status, "Theme wallpaper").is_some());
        cx.simulate_keystrokes("ctrl-shift-w");
        cx.simulate_path_prompt_response(|_| Some(vec![picture.clone()]));
        cx.run_until_parked();
        fs::remove_file(&picture).unwrap();
        keypress(cx, "ctrl-s");
        let pinned = store.display_appearance().unwrap();
        assert_eq!(pinned.revision(), original.revision() + 1);
        assert!(pinned.wallpaper_pinned());
        assert_eq!(
            crowbar_theme::wallpaper::decode(&pinned.wallpaper_bytes(&store).unwrap().unwrap())
                .unwrap()
                .1,
            pixels.repeat(6)
        );
        let tree = assert_window_tree(cx);
        assert!(tree.find(Role::Status, "Personal picture · Pinned").is_some());
        assert!(tree.find(Role::Button, "Unpin and follow theme wallpaper").is_some());
        cx.simulate_resize(size(px(796.), px(534.)));
        keypress(cx, "ctrl-f");
        cx.simulate_input("nullkeel light");
        cx.run_until_parked();
        click_control(cx, Role::RadioButton, "Theme: Nullkeel Light");
        let report = assert_window_tree(cx);
        let active = report.find(Role::Status, "Active theme: Harbor").unwrap();
        let details = report
            .find(Role::Status, "Light · Personal picture across themes")
            .unwrap()
            .bounds
            .unwrap();
        let saved = active.bounds.unwrap();
        let scale = cx.update(|window, _| f64::from(window.scale_factor()));
        assert!(details.width() > 60. * scale && details.x1 + 8. * scale <= saved.x0);
        assert!(saved.width() >= 76. * scale, "{saved:?}");
        keypress(cx, "ctrl-z");
        click_control(cx, Role::RadioButton, "Wallpaper: harbor-east.png");
        cx.simulate_keystrokes("ctrl-s");
        assert_eq!(store.display_appearance().unwrap(), pinned);
        assert!(assert_window_tree(cx).find(Role::Status, "Unsaved changes").is_none());
        keypress(cx, "ctrl-alt-w");
        assert_eq!(store.display_appearance().unwrap(), pinned);
        assert!(
            assert_window_tree(cx)
                .find(Role::Button, "Unpin and follow theme wallpaper")
                .is_none()
        );
        keypress(cx, "ctrl-z");
        assert!(
            assert_window_tree(cx)
                .find(Role::Button, "Unpin and follow theme wallpaper")
                .is_some()
        );
        keypress(cx, "ctrl-alt-w");
        keypress(cx, "ctrl-s");
        let restored = store.display_appearance().unwrap();
        assert_eq!(restored.revision(), pinned.revision() + 1);
        assert_eq!(restored.identity(&store).selected_background(), Some("harbor-west.png"));
        assert!(!restored.wallpaper_pinned());
        let tree = assert_window_tree(cx);
        assert!(tree.find(Role::Button, "Unpin and follow theme wallpaper").is_none());
        assert_eq!(
            tree.find(Role::RadioButton, "Wallpaper: harbor-west.png")
                .unwrap()
                .toggled,
            Some(Toggled::True)
        );
    }

    #[gpui::test]
    fn unpinning_uses_the_draft_even_when_the_saved_design_lost_its_art(cx: &mut TestAppContext) {
        use crowbar_actions::appearance;
        let dir = tempfile::tempdir().unwrap();
        let (paths, backends) = fake_backends(&dir);
        let store = paths.theme_store();
        let harbor = super::add_harbor(&paths);
        let picture = Some("harbor-east.png");
        appearance::apply_theme(&paths, "harbor", picture).unwrap();
        let (base, _) = appearance::load_for_edit(&paths).unwrap();
        appearance::set_personal_wallpaper(&paths, &base, 1, 1, &[42; 4]).unwrap();
        let saved = store.display_appearance().unwrap();
        fs::remove_file(store.resolve_background_path(&harbor, picture).unwrap()).unwrap();
        cx.update(crate::bind_settings_keys);
        let (_, cx) = cx.add_window_view(|window, cx| Settings::new(paths, backends, window, cx));
        cx.simulate_resize(size(px(980.), px(720.)));
        cx.run_until_parked();
        keypress(cx, "ctrl-f");
        cx.simulate_input("Nullkeel Light");
        cx.run_until_parked();
        click_control(cx, Role::RadioButton, "Theme: Nullkeel Light");
        keypress(cx, "ctrl-alt-w");
        assert_eq!(store.display_appearance().unwrap(), saved);
        assert_eq!(
            assert_window_tree(cx)
                .find(Role::RadioButton, "Wallpaper: Hoarfrost")
                .unwrap()
                .toggled,
            Some(Toggled::True)
        );
        keypress(cx, "ctrl-s");
        let released = store.display_appearance().unwrap();
        assert_eq!(released.revision(), saved.revision() + 1);
        assert_eq!(released.theme_id(), "nullkeel-light");
        assert!(!released.wallpaper_pinned());
        assert_eq!(released.background(), Some("hoarfrost.png"));
    }

    #[gpui::test]
    fn images_can_be_replaced_or_unpinned_during_a_theme_edit_and_commit_together(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (paths, backends) = fake_backends(&dir);
        let store = paths.theme_store();
        let original = store.display_appearance().unwrap();
        let picture = dir.path().join("source.png");
        cx.update(crate::bind_settings_keys);
        let (_, cx) = cx.add_window_view(|window, cx| Settings::new(paths, backends, window, cx));
        cx.simulate_resize(size(px(980.), px(720.)));
        cx.run_until_parked();
        keypress(cx, "right");
        let pin = |cx: &mut gpui::VisualTestContext, value| {
            image::RgbaImage::from_pixel(2, 1, image::Rgba([value, 50, 33, 255]))
                .save(&picture)
                .unwrap();
            cx.simulate_keystrokes("ctrl-shift-w");
            assert!(cx.did_prompt_for_paths());
            cx.simulate_path_prompt_response(|_| Some(vec![picture.clone()]));
            cx.run_until_parked();
            let tree = assert_window_tree(cx);
            assert!(tree.find(Role::Status, "Personal picture · Pinned").is_some());
            assert!(
                tree.find(Role::Status, "Light · Personal picture across themes")
                    .is_some()
            );
        };
        pin(cx, 1);
        keypress(cx, "ctrl-alt-w");
        let tree = assert_window_tree(cx);
        assert_eq!(
            tree.find(Role::RadioButton, "Wallpaper: Hoarfrost").unwrap().toggled,
            Some(Toggled::True)
        );
        pin(cx, 2);
        pin(cx, 3);
        assert_eq!(store.display_appearance().unwrap(), original);
        keypress(cx, "ctrl-s");
        let saved = store.display_appearance().unwrap();
        assert_eq!(saved.theme_id(), "nullkeel-light");
        assert_eq!(saved.revision(), original.revision() + 1);
        assert!(saved.wallpaper_pinned());
        assert_eq!(saved.background(), Some("hoarfrost.png"));
        assert_eq!(
            crowbar_theme::wallpaper::decode(&saved.wallpaper_bytes(&store).unwrap().unwrap())
                .unwrap()
                .1,
            [3, 50, 33, 255].repeat(2)
        );
        click_control(cx, Role::RadioButton, "Theme: Nullkeel Dark");
        keypress(cx, "ctrl-alt-w");
        assert_eq!(store.display_appearance().unwrap(), saved);
        keypress(cx, "ctrl-s");
        let released = store.display_appearance().unwrap();
        assert_eq!(released.revision(), saved.revision() + 1);
        assert_eq!(released.theme_id(), "nullkeel-dark");
        assert!(!released.wallpaper_pinned());
        assert_eq!(released.background(), Some("signal-feather.png"));
    }

    #[gpui::test]
    fn settings_refuses_a_stale_picture_prompt_and_keeps_a_draft_intact(cx: &mut TestAppContext) {
        use crowbar_actions::appearance;
        let dir = tempfile::tempdir().unwrap();
        let (paths, backends) = fake_backends(&dir);
        let store = paths.theme_store();
        let original = store.display_appearance().unwrap();
        let picture = dir.path().join("photo.png");
        cx.update(crate::bind_settings_keys);
        let (view, cx) = cx.add_window_view(|window, cx| Settings::new(paths.clone(), backends, window, cx));
        cx.simulate_resize(size(px(800.), px(640.)));
        cx.run_until_parked();
        cx.simulate_keystrokes("right ctrl-shift-w");
        assert!(cx.did_prompt_for_paths());
        cx.simulate_path_prompt_response(|_| None);
        cx.run_until_parked();
        assert!(assert_window_tree(cx).find(Role::Status, "Unsaved changes").is_some());
        cx.simulate_keystrokes("ctrl-z ctrl-shift-w");
        cx.simulate_path_prompt_response(|_| Some(vec![picture.clone()]));
        cx.run_until_parked();
        assert_eq!(store.display_appearance().unwrap(), original);
        cx.update(|_, cx| assert!(view.read(cx).pages.appearance.error().is_some()));
        image::RgbaImage::new(1, 1).save(&picture).unwrap();
        cx.simulate_keystrokes("ctrl-shift-w");
        assert!(cx.did_prompt_for_paths());
        let (revision, _) = appearance::load_for_edit(&paths).unwrap();
        appearance::set_personal_wallpaper(&paths, &revision, 1, 1, &[14, 23, 72, 255]).unwrap();
        let newer = store.display_appearance().unwrap();
        cx.simulate_path_prompt_response(|_| Some(vec![picture.clone()]));
        cx.run_until_parked();
        assert_eq!(store.display_appearance().unwrap(), newer);
        cx.update(|_, cx| assert!(view.read(cx).pages.appearance.error().is_some()));
    }

    #[gpui::test]
    fn reset_theme_keeps_the_locked_photo_and_studio_draft_across_selection(cx: &mut TestAppContext) {
        use crowbar_actions::appearance;
        let dir = tempfile::tempdir().unwrap();
        let (paths, backends) = fake_backends(&dir);
        let harbor = super::add_harbor(&paths);
        let store = paths.theme_store();
        let initial = appearance::load_for_edit(&paths).unwrap().0;
        appearance::set_personal_wallpaper(&paths, &initial, 1, 1, &[93, 32, 49, 255]).unwrap();
        let photo = store.display_appearance().unwrap();
        cx.update(crate::bind_settings_keys);
        let (_, cx) = cx.add_window_view(|window, cx| Settings::new(paths, backends, window, cx));
        cx.simulate_resize(size(px(980.), px(720.)));
        cx.run_until_parked();
        cx.simulate_keystrokes("end down right");
        let tree = capture_window_tree(cx).unwrap();
        let report = crowbar_ui::audit_tree(Some(&tree)).unwrap();
        let west = report.find(Role::RadioButton, "Wallpaper: harbor-west.png").unwrap();
        assert_eq!(tree.focus, west.id);
        assert_eq!(west.toggled, Some(Toggled::False));
        assert!(report.find(Role::Status, "Personal picture · Pinned").is_some());
        click_control(cx, Role::Switch, "Studio Mode");
        let summary = assert_window_tree(cx);
        assert!(
            summary
                .find(Role::Status, "Studio Mode: On · Unsaved global setting")
                .is_some()
        );
        cx.simulate_keystrokes("alt-r ctrl-i");
        let details = assert_window_tree(cx);
        assert!(
            details
                .find(Role::Status, "Wallpaper: Personal picture · Locked across themes")
                .is_some()
        );
        assert!(
            details
                .find(Role::Status, "Studio Mode: On · Unsaved global setting")
                .is_some()
        );
        assert_eq!(store.display_appearance().unwrap(), photo);
        cx.simulate_keystrokes("ctrl-s");
        cx.run_until_parked();
        let saved = store.display_appearance().unwrap();
        assert!(saved.matches_theme(&harbor));
        assert!(saved.preferences().studio);
        assert!(saved.preferences().reduced_motion);
        assert_eq!(
            saved.wallpaper_bytes(&store).unwrap(),
            photo.wallpaper_bytes(&store).unwrap()
        );
        assert_eq!(saved.wallpaper_info(), photo.wallpaper_info());
    }

    #[gpui::test]
    fn opening_theme_studio_keeps_the_draft_on_refusal_and_retry(cx: &mut TestAppContext) {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let dir = tempfile::tempdir().unwrap();
        let (paths, mut backends) = fake_backends(&dir);
        let harbor = super::add_harbor(&paths);
        let store = paths.theme_store();
        let before = store.display_appearance().unwrap();
        let attempts = Arc::new(AtomicUsize::default());
        backends.start_app = Arc::new({
            let attempts = attempts.clone();
            move |args| {
                assert_eq!(args.id, "com.crowbaros.ThemeStudio.desktop");
                assert!(args.files.is_empty() && args.link.is_none() && args.start_for.is_none());
                if attempts.fetch_add(1, Ordering::SeqCst) == 0 {
                    Err(crowbar_actions::ActionError::unavailable("No launcher"))
                } else {
                    Ok(())
                }
            }
        });
        cx.update(crate::bind_settings_keys);
        let (_, cx) = cx.add_window_view(|window, cx| Settings::new(paths, backends, window, cx));
        cx.simulate_resize(size(px(800.), px(640.)));
        cx.run_until_parked();
        cx.simulate_keystrokes("end down right ctrl-shift-e");
        cx.run_until_parked();
        focused_radio(cx, "Wallpaper: harbor-west.png");
        assert!(
            assert_window_tree(cx)
                .find(
                    Role::Status,
                    "Could not open Theme Studio. Your draft stays in Settings."
                )
                .is_some()
        );
        click_control(cx, Role::Button, "Customize");
        click_control(cx, Role::Button, "Theme Studio");
        let report = assert_window_tree(cx);
        assert!(
            report
                .find(Role::Status, "Theme Studio opened. Your draft stays in Settings.")
                .is_some()
        );
        assert_eq!(attempts.load(Ordering::SeqCst), 2);
        assert_eq!(
            report
                .find(Role::RadioButton, "Wallpaper: harbor-west.png")
                .unwrap()
                .toggled,
            Some(Toggled::True)
        );
        assert_eq!(store.display_appearance().unwrap(), before);
        cx.simulate_keystrokes("ctrl-s");
        cx.run_until_parked();
        let saved = store.display_appearance().unwrap();
        assert!(saved.matches_theme(&harbor));
        assert_eq!(saved.identity(&store).selected_background(), Some("harbor-west.png"));
        assert!(
            assert_window_tree(cx)
                .find(Role::Status, "Theme Studio opened. Your draft stays in Settings.")
                .is_none()
        );
    }

    #[gpui::test]
    fn a_local_preview_keeps_the_saved_frame_until_the_desktop_changes(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (paths, backends) = fake_backends(&dir);
        cx.update(crate::bind_settings_keys);
        let (view, cx) = cx.add_window_view(|window, cx| Settings::new(paths, backends, window, cx));
        cx.simulate_resize(size(px(980.), px(720.)));
        cx.run_until_parked();
        let palette = |cx: &VisualTestContext| cx.read(|cx| view.read(cx).pages.appearance.active_palette());
        let saved = palette(cx);
        keypress(cx, "right");
        let draft = palette(cx);
        assert_ne!(draft.is_dark, saved.is_dark);
        let painted = |cx: &mut VisualTestContext, color| {
            cx.update(|w, _| {
                w.painted_quads().iter().any(|q| {
                    q.background.as_solid() == Some(gpui::rgb(color).into())
                        && q.bounds.size.height >= px(500.).scale(w.scale_factor())
                })
            })
        };
        assert!(painted(cx, saved.surface));
        assert!(painted(cx, draft.canvas));
        let preview = view.read_with(cx, |v, _| v.pages.appearance.footer_status());
        assert!(assert_window_tree(cx).find(Role::Status, &preview).is_some());
        keypress(cx, "ctrl-s");
        assert_eq!(palette(cx), draft);
        assert!(painted(cx, draft.surface));
        let saved = view.read_with(cx, |v, _| v.pages.appearance.footer_status());
        assert!(assert_window_tree(cx).find(Role::Status, &saved).is_some());
    }

    #[gpui::test]
    fn desktop_preview_tracks_the_draft_and_respects_the_neutral_canvas(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (paths, backends) = fake_backends(&dir);
        let harbor = super::add_harbor(&paths);
        let store = paths.theme_store();
        crowbar_actions::appearance::apply_theme(&paths, &harbor.id, Some("harbor-west.png")).unwrap();
        let before = store.display_appearance().unwrap();
        cx.update(crate::bind_settings_keys);
        let (_, cx) = cx.add_window_view(|window, cx| Settings::new(paths, backends, window, cx));
        cx.simulate_resize(size(px(800.), px(640.)));
        cx.run_until_parked();
        let west = "Desktop preview: Harbor · harbor-west.png";
        assert!(assert_window_tree(cx).find(Role::Status, west).is_some());
        cx.simulate_keystrokes("down left");
        cx.run_until_parked();
        let east = "Desktop preview: Harbor · harbor-east.png";
        assert!(assert_window_tree(cx).find(Role::Status, east).is_some());
        click_control(cx, Role::Switch, "Studio Mode");
        let report = assert_window_tree(cx);
        assert!(
            report
                .find(Role::Status, "Desktop preview: Harbor · Neutral canvas")
                .is_some()
        );
        assert!(report.find(Role::Status, east).is_none());
        cx.simulate_keystrokes("ctrl-z");
        cx.run_until_parked();
        assert!(assert_window_tree(cx).find(Role::Status, west).is_some());
        assert_eq!(store.display_appearance().unwrap(), before);
    }

    #[gpui::test]
    fn a_theme_without_art_reports_the_same_builtin_in_details_preview_and_save(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (paths, backends) = fake_backends(&dir);
        let harbor = super::add_harbor(&paths);
        let store = paths.theme_store();
        let blank = store
            .save_custom_theme("Zenith", harbor.colors.clone(), harbor.appearance, &[])
            .unwrap();
        crowbar_actions::appearance::apply_theme(&paths, &harbor.id, Some("harbor-west.png")).unwrap();
        let before = store.display_appearance().unwrap();
        let label = before.preferences().wallpaper.label();
        cx.update(crate::bind_settings_keys);
        let (_, cx) = cx.add_window_view(|window, cx| Settings::new(paths, backends, window, cx));
        cx.simulate_resize(size(px(800.), px(640.)));
        cx.run_until_parked();
        cx.simulate_keystrokes("end ctrl-i");
        cx.run_until_parked();
        let report = assert_window_tree(cx);
        assert_eq!(
            capture_window_tree(cx).unwrap().focus,
            report.find(Role::Button, "Customize").unwrap().id
        );
        assert_eq!(
            report.find(Role::RadioButton, "Theme: Zenith").unwrap().toggled,
            Some(Toggled::True)
        );
        assert!(
            report
                .find(Role::Status, &format!("Desktop preview: Zenith · {label}"))
                .is_some()
        );
        assert!(
            report
                .find(Role::Status, &format!("Wallpaper: {label} · Built-in"))
                .is_some()
        );
        assert_eq!(store.display_appearance().unwrap(), before);
        cx.simulate_keystrokes("ctrl-s");
        cx.run_until_parked();
        let saved = store.display_appearance().unwrap();
        assert!(saved.matches_theme(&blank));
        assert!(saved.wallpaper_info().is_none());
        assert_eq!(saved.preferences().wallpaper.label(), label);
    }

    #[gpui::test]
    fn live_search_and_clear_keep_the_draft_through_close_confirmation(cx: &mut TestAppContext) {
        use crowbar_actions::watch::AppearanceWatcher;
        let dir = tempfile::tempdir().unwrap();
        let (paths, backends) = fake_backends(&dir);
        let store = paths.theme_store();
        let saved = store.display_appearance().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let _watch = AppearanceWatcher::spawn_with_catalog(paths.clone(), move |entry| tx.send(entry).is_ok()).unwrap();
        cx.update(crate::bind_settings_keys);
        cx.update(bind_text_input_keys);
        let (view, cx) = cx.add_window_view(|window, cx| Settings::new(paths.clone(), backends, window, cx));
        cx.simulate_resize(size(px(800.), px(640.)));
        cx.run_until_parked();
        let observe = |cx: &mut VisualTestContext| {
            let snapshot = rx.recv_timeout(std::time::Duration::from_secs(2)).unwrap();
            deliver(cx, &view, &paths, snapshot);
        };
        cx.simulate_keystrokes("right ctrl-f");
        cx.simulate_input("harbor");
        cx.run_until_parked();
        let empty = "No themes match your search";
        assert!(assert_window_tree(cx).find(Role::Status, empty).is_some());
        let harbor = super::add_harbor(&paths);
        observe(cx);
        let results = assert_window_tree(cx);
        assert!(results.find(Role::RadioButton, "Theme: Harbor").is_some());
        assert!(results.find(Role::RadioButton, "Theme: Nullkeel Light").is_none());
        store.delete_custom_theme(&harbor.id).unwrap();
        observe(cx);
        assert!(assert_window_tree(cx).find(Role::Status, empty).is_some());
        click_control(cx, Role::Button, "Clear search");
        focused_radio(cx, "Theme: Nullkeel Light");
        cx.simulate_keystrokes("ctrl-q");
        cx.run_until_parked();
        let confirm = assert_window_tree(cx);
        assert!(confirm.find(Role::Button, "Keep editing").is_some());
        assert!(confirm.find(Role::Button, "Discard & close").is_some());
        keypress(cx, "escape");
        let kept = assert_window_tree(cx);
        assert_eq!(
            kept.find(Role::RadioButton, "Theme: Nullkeel Light").unwrap().toggled,
            Some(Toggled::True)
        );
        assert!(kept.find(Role::Status, "Unsaved changes").is_some());
        cx.simulate_keystrokes("ctrl-z");
        cx.run_until_parked();
        assert!(assert_window_tree(cx).find(Role::Status, "Unsaved changes").is_none());
        assert_eq!(store.display_appearance().unwrap(), saved);
    }

    #[gpui::test]
    fn the_saved_motion_switch_explains_which_effect_it_skips(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (paths, backends) = fake_backends(&dir);
        let store = paths.theme_store();
        cx.update(crate::bind_settings_keys);
        let (_, cx) = cx.add_window_view(|window, cx| Settings::new(paths, backends, window, cx));
        cx.simulate_resize(size(px(800.), px(640.)));
        cx.run_until_parked();
        cx.simulate_keystrokes("tab tab tab tab tab tab tab");
        cx.run_until_parked();
        let name = "Reduced motion preference";
        for expected in [Toggled::True, Toggled::False] {
            let tree = capture_window_tree(cx).unwrap();
            let controls = crowbar_ui::audit_tree(Some(&tree)).unwrap();
            let switch = controls.find(Role::Switch, name).unwrap();
            assert_eq!(switch.toggled, Some(expected));
            let (_, node) = tree.nodes.iter().find(|(id, _)| *id == switch.id).unwrap();
            assert_eq!(node.description(), Some("Skip the fade between wallpapers."));
            if expected == Toggled::True {
                assert_eq!(tree.focus, switch.id);
                assert!(switch.bounds.is_some());
                keypress(cx, "space");
                cx.simulate_keystrokes("ctrl-s");
                cx.run_until_parked();
            }
        }
        assert!(!store.saved_appearance().unwrap().unwrap().preferences().reduced_motion);
    }

    #[gpui::test]
    fn inspecting_from_a_switch_keeps_keyboard_focus_in_view(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (paths, backends) = fake_backends(&dir);
        cx.update(crate::bind_settings_keys);
        let (_, cx) = cx.add_window_view(|window, cx| Settings::new(paths, backends, window, cx));
        cx.simulate_resize(size(px(800.), px(640.)));
        cx.run_until_parked();
        cx.simulate_keystrokes("tab tab tab tab tab tab");
        cx.run_until_parked();
        let tree = capture_window_tree(cx).unwrap();
        let report = crowbar_ui::audit_tree(Some(&tree)).unwrap();
        assert_eq!(report.find(Role::Switch, "Studio Mode").unwrap().id, tree.focus);
        cx.simulate_keystrokes("ctrl-i");
        cx.run_until_parked();
        let tree = capture_window_tree(cx).unwrap();
        let report = crowbar_ui::audit_tree(Some(&tree)).unwrap();
        let focus = report.controls.iter().find(|entry| entry.id == tree.focus).unwrap();
        assert!(report.find(Role::Button, "Save changes").is_none());
        let bottom = cx.update(|window, _| f64::from(f32::from(window.viewport_size().height) * window.scale_factor()));
        assert!(
            focus.bounds.is_some_and(|rect| rect.y0 > 0. && rect.y1 < bottom),
            "focus {} {:?}, bottom {bottom:?}",
            focus.name,
            focus.bounds
        );
        assert_eq!(focus.name, "Customize");
        assert_eq!(focus.expanded, Some(true));
        keypress(cx, "space");
        let closed = assert_window_tree(cx);
        let collapsed = closed.find(Role::Button, "Customize").unwrap();
        assert_eq!(collapsed.expanded, Some(false));
        assert_eq!(collapsed.bounds, focus.bounds);
        assert!(closed.find(Role::Status, "Unsaved changes").is_none());
    }

    #[gpui::test]
    fn inspecting_from_the_second_gallery_row_keeps_a_visible_control_focused(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (paths, backends) = fake_backends(&dir);
        cx.update(crate::bind_settings_keys);
        let (_, cx) = cx.add_window_view(|window, cx| Settings::new(paths, backends, window, cx));
        cx.simulate_resize(size(px(800.), px(640.)));
        cx.run_until_parked();
        cx.simulate_keystrokes("tab tab tab tab tab ctrl-i");
        cx.run_until_parked();
        let tree = capture_window_tree(cx).unwrap();
        let report = crowbar_ui::audit_tree(Some(&tree)).unwrap();
        let focus = report.controls.iter().find(|entry| entry.id == tree.focus).unwrap();
        assert!(report.find(Role::Button, "Save changes").is_none());
        let bottom = cx.update(|window, _| f64::from(f32::from(window.viewport_size().height) * window.scale_factor()));
        let scale = cx.update(|window, _| f64::from(window.scale_factor()));
        assert!(
            focus
                .bounds
                .is_some_and(|rect| rect.y0 > 0. && rect.y1 < bottom && rect.y1 - rect.y0 > 28. * scale),
            "focus {} {:?}, bottom {bottom:?}",
            focus.name,
            focus.bounds
        );
        assert!(report.find(Role::Status, "Unsaved changes").is_none());
    }

    #[gpui::test]
    fn escape_in_a_search_leaves_inspection_open_and_enter_uses_the_current_query(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (paths, backends) = fake_backends(&dir);
        super::add_harbor(&paths);
        cx.update(crate::bind_settings_keys);
        cx.update(bind_text_input_keys);
        let (_, cx) = cx.add_window_view(|window, cx| Settings::new(paths, backends, window, cx));
        cx.simulate_resize(size(px(800.), px(640.)));
        cx.run_until_parked();
        cx.simulate_keystrokes("ctrl-i ctrl-f");
        cx.simulate_input("no matching theme");
        keypress(cx, "escape");
        let open = assert_window_tree(cx);
        assert_eq!(open.find(Role::Button, "Customize").unwrap().expanded, Some(true));
        assert!(
            open.find(Role::Status, "Wallpaper: Signal Feather · Saved choice")
                .is_some()
        );
        assert!(open.find(Role::Button, "Clear search").is_none());
        focused_radio(cx, "Theme: Nullkeel Dark");
        keypress(cx, "escape");
        assert!(assert_window_tree(cx).find(Role::Button, "Customize").is_some());
        cx.simulate_keystrokes("ctrl-f");
        cx.simulate_input("harbor");
        keypress(cx, "enter");
        focused_radio(cx, "Theme: Harbor");
    }

    #[gpui::test]
    fn navigation_keeps_wallpaper_and_switch_focus_visible_while_inspecting(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (paths, backends) = fake_backends(&dir);
        cx.update(crate::bind_settings_keys);
        let (_, cx) = cx.add_window_view(|window, cx| Settings::new(paths, backends, window, cx));
        cx.simulate_resize(size(px(800.), px(640.)));
        cx.run_until_parked();
        cx.simulate_keystrokes("ctrl-i down");
        cx.run_until_parked();
        let tree = capture_window_tree(cx).unwrap();
        let report = crowbar_ui::audit_tree(Some(&tree)).unwrap();
        let choice = report.controls.iter().find(|entry| entry.id == tree.focus).unwrap();
        assert!(choice.name.starts_with("Wallpaper: "));
        let bounds = choice.bounds.unwrap();
        assert!(report.find(Role::Button, "Save changes").is_none());
        let bottom = cx.update(|window, _| f64::from(f32::from(window.viewport_size().height) * window.scale_factor()));
        let scale = cx.update(|window, _| f64::from(window.scale_factor()));
        assert!(
            bounds.y1 < bottom && bounds.y1 - bounds.y0 > 85. * scale,
            "focus {bounds:?}, bottom {bottom:?}"
        );
        keypress(cx, "up");
        for _ in 0..3 {
            let tree = capture_window_tree(cx).unwrap();
            let report = crowbar_ui::audit_tree(Some(&tree)).unwrap();
            let focused = report.controls.iter().find(|c| c.id == tree.focus).unwrap();
            assert!(focused.name.starts_with("Theme: "), "{focused:?}");
            assert!(focused.bounds.is_some_and(|b| b.y1 <= bottom && b.y0 > 0.));
            keypress(cx, "tab");
        }
        let tree = capture_window_tree(cx).unwrap();
        let report = crowbar_ui::audit_tree(Some(&tree)).unwrap();
        let studio = report.find(Role::Switch, "Studio Mode").unwrap();
        assert_eq!(tree.focus, studio.id);
        assert!(
            studio
                .bounds
                .is_some_and(|rect| rect.y1 < bottom && rect.y1 - rect.y0 > 38. * scale),
            "Studio Mode {:?}, bottom {bottom} at {scale}",
            studio.bounds
        );
        assert!(
            report
                .find(Role::Switch, "Reduced motion preference")
                .unwrap()
                .bounds
                .is_some()
        );
        cx.simulate_keystrokes("ctrl-f");
        cx.run_until_parked();
        let search = assert_window_tree(cx)
            .find(Role::TextInput, "Search themes")
            .unwrap()
            .bounds
            .unwrap();
        assert!(search.y0 > 0. && search.y1 < bottom);
    }

    #[gpui::test]
    fn inspect_names_the_variant_even_when_studio_hides_its_colors(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (paths, backends) = fake_backends(&dir);
        let store = paths.theme_store();
        let saved = store.display_appearance().unwrap();
        cx.update(crate::bind_settings_keys);
        cx.update(bind_text_input_keys);
        let (_, cx) = cx.add_window_view(|window, cx| Settings::new(paths, backends, window, cx));
        cx.simulate_resize(size(px(980.), px(720.)));
        cx.run_until_parked();
        click_control(cx, Role::Switch, "Studio Mode");
        cx.simulate_keystrokes("ctrl-f");
        cx.simulate_input("mocha dark");
        keypress(cx, "enter");
        focused_radio(cx, "Theme: Catppuccin Mocha");
        cx.simulate_keystrokes("ctrl-i");
        cx.run_until_parked();
        let report = assert_window_tree(cx);
        assert!(
            report
                .find(Role::Status, "Variant: Mocha · Built-in · catppuccin-mocha")
                .is_some()
        );
        assert!(
            report
                .find(Role::Status, "Desktop preview: Catppuccin Mocha · Neutral canvas")
                .is_some()
        );
        assert_eq!(store.display_appearance().unwrap(), saved);
    }

    #[gpui::test]
    fn keyboard_focus_moves_within_named_groups_without_editing_the_selection(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (paths, backends) = fake_backends(&dir);
        let store = paths.theme_store();
        let saved = store.display_appearance().unwrap();
        cx.update(crate::bind_settings_keys);
        let (_, cx) = cx.add_window_view(|window, cx| Settings::new(paths, backends, window, cx));
        cx.simulate_resize(size(px(800.), px(640.)));
        cx.run_until_parked();
        focused_radio(cx, "Theme: Nullkeel Dark");
        cx.simulate_keystrokes("tab");
        let focus = |cx: &mut VisualTestContext, selected: &str, next: &str, dirty| {
            let tree = capture_window_tree(cx).unwrap();
            let report = crowbar_ui::audit_tree(Some(&tree)).unwrap();
            assert!(report.find(Role::RadioGroup, "Themes").is_some());
            assert!(report.find(Role::RadioGroup, "Wallpapers").is_some());
            let focused = report.find(Role::RadioButton, next).unwrap();
            assert_eq!(tree.focus, focused.id);
            assert_eq!(focused.toggled, Some(Toggled::False));
            assert_eq!(
                report.find(Role::RadioButton, selected).unwrap().toggled,
                Some(Toggled::True)
            );
            assert_eq!(report.find(Role::Status, "Unsaved changes").is_some(), dirty);
        };
        focus(cx, "Theme: Nullkeel Dark", "Theme: Nullkeel Light", false);
        keypress(cx, "space");
        cx.simulate_keystrokes("tab");
        focus(cx, "Theme: Nullkeel Light", "Theme: Warm Paper", true);
        cx.simulate_keystrokes("shift-tab");
        focused_radio(cx, "Theme: Nullkeel Light");
        assert_eq!(store.display_appearance().unwrap(), saved);
    }

    #[gpui::test]
    fn keyboard_opens_the_whole_catalog_and_saves_a_personal_second_background(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (paths, backends) = fake_backends(&dir);
        let harbor = super::add_harbor(&paths);
        let store = paths.theme_store();
        let initial = store.display_appearance().unwrap();
        cx.update(crate::bind_settings_keys);
        let (_, cx) = cx.add_window_view(|window, cx| Settings::new(paths, backends, window, cx));
        cx.simulate_resize(size(px(800.), px(640.)));
        cx.run_until_parked();
        focused_radio(cx, "Theme: Nullkeel Dark");
        cx.simulate_keystrokes("tab");
        keypress(cx, "space");
        focused_radio(cx, "Theme: Nullkeel Light");
        cx.simulate_keystrokes("tab");
        keypress(cx, "enter");
        focused_radio(cx, "Theme: Warm Paper");
        cx.simulate_keystrokes("ctrl-z");
        assert_eq!(store.display_appearance().unwrap(), initial);
        cx.simulate_keystrokes("end");
        focused_radio(cx, "Theme: Harbor");
        cx.simulate_keystrokes("down");
        focused_radio(cx, "Wallpaper: harbor-east.png");
        cx.simulate_keystrokes("right");
        focused_radio(cx, "Wallpaper: harbor-west.png");
        let unsaved = assert_window_tree(cx);
        assert!(unsaved.find(Role::Status, "Active theme: Nullkeel Dark").is_some());
        assert_eq!(store.display_appearance().unwrap(), initial);
        cx.simulate_keystrokes("ctrl-s");
        assert_eq!(store.appearance_history().unwrap().len(), 2);
        let saved = store.display_appearance().unwrap();
        assert!(saved.matches_theme(&harbor));
        assert_eq!(saved.identity(&store).selected_background(), Some("harbor-west.png"));
        focused_radio(cx, "Wallpaper: harbor-west.png");
        cx.simulate_keystrokes("up");
        focused_radio(cx, "Theme: Harbor");
        assert!(
            assert_window_tree(cx)
                .find(Role::Status, "Active theme: Harbor")
                .is_some()
        );
        cx.simulate_keystrokes("home");
        focused_radio(cx, "Theme: Nullkeel Dark");
        cx.simulate_keystrokes("ctrl-z");
        focused_radio(cx, "Theme: Harbor");
        assert_eq!(store.display_appearance().unwrap(), saved);
    }

    enum AppearanceStep {
        Preview(u64),
        Saved(u64),
        Light,
        Away,
    }

    fn save_harbor_and_switches(paths: AppearancePaths, cx: &mut TestAppContext, mut step: impl FnMut(AppearanceStep)) {
        use crowbar_theme::style::{Density, Effects, Size, Style, StyleSettings};

        let dir = tempfile::tempdir().unwrap();
        let (_, backends) = fake_backends(&dir);
        let store = paths.theme_store();
        let harbor = store.get_theme("harbor").unwrap();
        assert!(store.saved_appearance().unwrap().is_none());
        cx.update(crate::bind_settings_keys);
        cx.update(bind_text_input_keys);
        let (view, cx) = cx.add_window_view(|window, cx| Settings::new(paths, backends, window, cx));
        cx.simulate_resize(size(px(980.), px(720.)));
        cx.run_until_parked();
        cx.simulate_keystrokes("ctrl-shift-i");
        super::styles::choose(cx, "Style", "Classic");
        super::styles::choose(cx, "Density", "Compact");
        click_control(cx, Role::Button, "Fine-tune style");
        super::styles::choose(cx, "Dock icons", "Large");
        super::styles::choose(cx, "Effects", "Minimal");
        cx.simulate_keystrokes("ctrl-i ctrl-f");
        keypress(cx, "enter");
        cx.simulate_keystrokes("end down right");
        keypress(cx, "ctrl-shift-t");
        super::styles::choose(cx, "Font pair", "Modern");
        let text_size = crowbar_theme::typography::TextSize::new(15).unwrap();
        super::typography::step_to(cx, text_size);
        super::styles::choose(cx, "Monospace weight", "Semibold");
        click_control(cx, Role::Switch, "Lock interface font");
        keypress(cx, "ctrl-shift-o");
        super::styles::choose(cx, "Icon treatment", "Duotone");
        super::styles::choose(cx, "Folder color", "Gold");
        click_control(cx, Role::Switch, "Lock icons");
        keypress(cx, "ctrl-shift-p");
        super::styles::choose(cx, "Cursor family", "Solid");
        super::styles::choose(cx, "Cursor size", "40 px");
        click_control(cx, Role::Switch, "Lock cursor size");
        cx.simulate_keystrokes("ctrl-i ctrl-f");
        keypress(cx, "enter");
        keypress(cx, "down");
        let held = store.lock_appearance().unwrap();
        cx.simulate_keystrokes("ctrl-s");
        drop(held);
        let assert_retry = |cx: &mut VisualTestContext| {
            cx.update(|_, cx| {
                let page = &view.read(cx).pages.appearance;
                assert!(page.dirty() && page.error().is_some());
            });
        };
        assert_retry(cx);
        focused_radio(cx, "Wallpaper: harbor-west.png");
        assert!(store.saved_appearance().unwrap().is_none());
        let mut picture = None;
        for (revision, toggle, studio) in [
            (1, None, false),
            (2, Some("Reduced motion preference"), false),
            (3, Some("Studio Mode"), true),
            (4, Some("Studio Mode"), false),
        ] {
            if let Some(name) = toggle {
                click_control(cx, Role::Switch, name);
            }
            step(AppearanceStep::Preview(revision));
            cx.simulate_keystrokes("ctrl-s");
            cx.update(|_, cx| assert!(view.read(cx).pages.appearance.error().is_none()));
            let current = store.saved_appearance().unwrap().unwrap();
            assert_eq!(current.revision(), revision);
            assert!(current.matches_theme(&harbor));
            assert_eq!(current.colors(), &harbor.colors);
            assert_eq!(current.preferences().reduced_motion, revision == 1);
            assert_eq!(current.preferences().studio, studio);
            assert_eq!(current.preferences().text_size, text_size);
            let cursor = current.cursor().resolve();
            assert_eq!(cursor.family.value, crowbar_theme::cursor::Family::Solid);
            assert_eq!(cursor.size.value.pixels(), 40);
            assert_eq!(cursor.size.source, crowbar_theme::personalization::Source::Locked);
            let icons = current.icons().resolve(studio);
            assert_eq!(icons.treatment.value, crowbar_theme::icons::Treatment::Duotone);
            assert_eq!(icons.folder.choice, crowbar_theme::icons::FolderColor::Gold);
            assert_eq!(icons.folder.value == crowbar_theme::icons::FolderColor::Neutral, studio);
            assert_eq!(
                current.personalization().visuals,
                StyleSettings {
                    style: Style::Classic,
                    density: Density::Compact,
                    dock_icons: Size::Large,
                    effects: Effects::Minimal,
                    ..Default::default()
                }
            );
            assert_eq!(current.identity(&store).selected_background(), Some("harbor-west.png"));
            let info = current.wallpaper_info().unwrap();
            assert_eq!(picture.get_or_insert_with(|| info.clone()), info);
            let tree = assert_window_tree(cx);
            for label in ["Theme: Harbor", "Wallpaper: harbor-west.png"] {
                assert_eq!(
                    tree.find(Role::RadioButton, label).unwrap().toggled,
                    Some(Toggled::True)
                );
            }
            step(AppearanceStep::Saved(revision));
        }
        click_control(cx, Role::RadioButton, "Theme: Harbor");
        cx.simulate_keystrokes("home right");
        focused_radio(cx, "Theme: Nullkeel Light");
        step(AppearanceStep::Light);
        click_control(cx, Role::Tab, "Displays");
        step(AppearanceStep::Away);
        click_control(cx, Role::Tab, "Appearance");
        cx.simulate_keystrokes("ctrl-f");
        keypress(cx, "enter");
        focused_radio(cx, "Theme: Nullkeel Light");
        cx.simulate_keystrokes("ctrl-s");
        assert_retry(cx);
        focused_radio(cx, "Theme: Nullkeel Light");
        let current = store.saved_appearance().unwrap().unwrap();
        assert_eq!(current.theme_id(), "nord");
        assert_eq!(current.revision(), 5);
    }

    #[gpui::test]
    fn a_personal_second_picture_survives_a_motion_save_and_both_studio_toggles(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let paths = window_paths(&dir, "config");
        super::add_harbor(&paths);
        save_harbor_and_switches(paths.clone(), cx, |step| {
            if matches!(step, AppearanceStep::Away) {
                crowbar_actions::appearance::apply_theme(&paths, "nord", None).unwrap();
            }
        });
    }

    #[gpui::test]
    #[ignore = "peer for the saved appearance journey"]
    fn appearance_journey_settings(cx: &mut TestAppContext) {
        use std::io::{Read, Write};
        cx.executor().allow_parking();
        let (_, mut driver) = crowbar_theme::saved_appearance_fixtures::journey_account().unwrap();
        let paths = AppearancePaths::for_user().unwrap();
        save_harbor_and_switches(paths, cx, |step| {
            match step {
                AppearanceStep::Preview(revision) => writeln!(driver, "preview {revision}"),
                AppearanceStep::Saved(revision) => writeln!(driver, "{revision}"),
                AppearanceStep::Light => writeln!(driver, "draft"),
                AppearanceStep::Away => writeln!(driver, "away"),
            }
            .unwrap();
            driver.read_exact(&mut [0]).unwrap();
        });
    }

    #[gpui::test]
    fn browsing_more_themes_is_read_only_and_studio_mode_exposes_the_underlying_choice(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (paths, backends) = fake_backends(&dir);
        let harbor = super::add_harbor(&paths);
        let store = paths.theme_store();
        store
            .apply_theme(&harbor.id, Some("harbor-west.png"), Some(true))
            .unwrap();
        crowbar_actions::appearance::set_background(&paths, "harbor-west.png").unwrap();
        let initial = store.display_appearance().unwrap();
        let (_, cx) = cx.add_window_view(|window, cx| Settings::new(paths, backends, window, cx));
        cx.simulate_resize(size(px(980.), px(720.)));
        cx.run_until_parked();
        focused_radio(cx, "Theme: Harbor");
        let report = assert_window_tree(cx);
        assert_eq!(
            report
                .find(Role::RadioButton, "Wallpaper: harbor-west.png")
                .unwrap()
                .toggled,
            Some(Toggled::True)
        );
        assert_eq!(
            report.find(Role::Switch, "Studio Mode").unwrap().toggled,
            Some(Toggled::True)
        );
        keypress(cx, "pageup");
        let report = assert_window_tree(cx);
        assert!(report.find(Role::RadioButton, "Theme: Nullkeel Dark").is_some());
        assert!(report.find(Role::Button, "Save changes").is_none());
        assert!(report.find(Role::Status, "Active theme: Harbor").is_some());
        keypress(cx, "pagedown");
        click_control(cx, Role::RadioButton, "Wallpaper: harbor-east.png");
        focused_radio(cx, "Wallpaper: harbor-east.png");
        assert_eq!(store.display_appearance().unwrap(), initial);
    }

    #[gpui::test]
    fn the_keyboard_reaches_all_installed_choices_and_their_backgrounds_under_studio_mode(cx: &mut TestAppContext) {
        use crowbar_actions::appearance::{self, AppearanceSetArgs, Wallpaper};
        let dir = tempfile::tempdir().unwrap();
        let (initial, backends) = fake_backends(&dir);
        let system = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../libs/crowbar-theme");
        let paths = AppearancePaths::in_dir(initial.config_dir().to_owned(), system);
        appearance::set(
            &paths,
            &AppearanceSetArgs {
                studio: Some(true),
                ..Default::default()
            },
        )
        .unwrap();
        let store = paths.theme_store();
        let mut designs = store.list_themes();
        assert_eq!(designs.len(), 44);
        let paper = designs.iter().position(|d| d.id == "warm-paper").unwrap();
        designs[2..=paper].rotate_right(1);
        let initial = store.appearance_history().unwrap();
        cx.update(crate::bind_settings_keys);
        let (_, cx) = cx.add_window_view(|window, cx| Settings::new(paths, backends, window, cx));
        cx.simulate_resize(size(px(800.), px(640.)));
        cx.run_until_parked();
        for design in designs {
            let theme = format!("Theme: {}", design.name);
            focused_radio(cx, &theme);
            cx.simulate_keystrokes("down home");
            for (i, name) in design.backgrounds.iter().enumerate() {
                if i > 0 {
                    cx.simulate_keystrokes("right");
                }
                let label = Wallpaper::ALL
                    .into_iter()
                    .find(|w| w.background_filename() == name)
                    .map_or_else(|| crowbar_ui::artwork_title(name), |w| w.label().to_owned());
                focused_radio(cx, &format!("Wallpaper: {label}"));
            }
            cx.simulate_keystrokes("up");
            focused_radio(cx, &theme);
            cx.simulate_keystrokes("right");
        }
        focused_radio(cx, "Theme: Nullkeel Dark");
        cx.simulate_keystrokes("ctrl-z");
        assert_eq!(store.appearance_history().unwrap(), initial);
    }

    #[gpui::test]
    fn the_last_personal_choice_and_sixteenth_wallpaper_are_reachable_beyond_the_first_catalog_page(
        cx: &mut TestAppContext,
    ) {
        use crowbar_actions::appearance::{self, AppearanceSetArgs};
        let dir = tempfile::tempdir().unwrap();
        let (paths, backends) = fake_backends(&dir);
        let store = paths.theme_store();
        add_personal_themes(&paths, 130);
        let pictures = (1..=16)
            .map(|i| {
                let file = dir.path().join(format!("evening-{i:02}.png"));
                image::RgbaImage::from_pixel(3, 2, image::Rgba([i, 40, 75, 255]))
                    .save(&file)
                    .unwrap();
                file
            })
            .collect::<Vec<_>>();
        let evening = store
            .save_custom_theme(
                "Evening",
                crowbar_theme::builtin::nord().colors,
                crowbar_theme::Appearance::Dark,
                &pictures,
            )
            .unwrap();
        assert_eq!(store.list_themes().len(), 141);
        appearance::set(
            &paths,
            &AppearanceSetArgs {
                studio: Some(true),
                ..Default::default()
            },
        )
        .unwrap();
        let before = store.display_appearance().unwrap();
        cx.update(crate::bind_settings_keys);
        let (_, cx) = cx.add_window_view(|window, cx| Settings::new(paths, backends, window, cx));
        cx.simulate_resize(size(px(800.), px(640.)));
        cx.run_until_parked();
        cx.simulate_keystrokes("left");
        focused_radio(cx, "Theme: Evening");
        cx.simulate_keystrokes("down end");
        focused_radio(cx, "Wallpaper: evening-16.png");
        cx.simulate_keystrokes("right");
        focused_radio(cx, "Wallpaper: evening-01.png");
        cx.simulate_keystrokes("left");
        focused_radio(cx, "Wallpaper: evening-16.png");
        assert_eq!(store.display_appearance().unwrap(), before);
        cx.simulate_keystrokes("ctrl-s");
        let saved = store.display_appearance().unwrap();
        assert_eq!(saved.revision(), before.revision() + 1);
        assert!(saved.matches_theme(&evening));
        assert_eq!(saved.identity(&store).selected_background(), Some("evening-16.png"));
        focused_radio(cx, "Wallpaper: evening-16.png");
        cx.simulate_keystrokes("up left");
        focused_radio(cx, "Theme: Custom 129");
        cx.simulate_keystrokes("down");
        focused_radio(cx, "Theme: Custom 129");
        cx.simulate_keystrokes("ctrl-z");
        focused_radio(cx, "Theme: Evening");
    }

    #[gpui::test]
    fn reactivating_the_selected_preset_keeps_its_pending_wallpaper_on_save_and_reload(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (paths, backends) = fake_backends(&dir);
        let store = paths.theme_store();
        let before = store.display_appearance().unwrap();
        let folder = dir.path().join("themes/nullkeel-light/backgrounds");
        fs::create_dir_all(&folder).unwrap();
        let pixels = [31, 67, 103, 255];
        image::RgbaImage::from_pixel(2, 2, image::Rgba(pixels))
            .save(folder.join("hoarfrost.png"))
            .unwrap();
        cx.update(crate::bind_settings_keys);
        let (view, cx) = cx.add_window_view(|window, cx| Settings::new(paths, backends, window, cx));
        cx.simulate_resize(size(px(800.), px(640.)));
        cx.run_until_parked();
        cx.simulate_keystrokes("right down home");
        focused_radio(cx, "Wallpaper: Hoarfrost");
        cx.simulate_keystrokes("up");
        focused_radio(cx, "Theme: Nullkeel Light");
        keypress(cx, "space");
        let tree = assert_window_tree(cx);
        assert_eq!(
            tree.find(Role::RadioButton, "Wallpaper: Hoarfrost").unwrap().toggled,
            Some(Toggled::True)
        );
        assert_eq!(store.display_appearance().unwrap(), before);
        cx.simulate_keystrokes("ctrl-s");
        cx.run_until_parked();
        let saved = store.display_appearance().unwrap();
        assert_eq!(saved.revision(), before.revision() + 1);
        assert_eq!(saved.theme_id(), "nullkeel-light");
        assert_eq!(saved.identity(&store).selected_background(), Some("hoarfrost.png"));
        let bytes = saved.wallpaper_bytes(&store).unwrap().unwrap();
        assert_eq!(crowbar_theme::wallpaper::decode(&bytes).unwrap().1, pixels.repeat(4));
        cx.update(|_, cx| {
            view.update(cx, |settings, cx| assert!(settings.pages.appearance.refresh(cx)));
        });
        cx.run_until_parked();
        let tree = assert_window_tree(cx);
        for name in ["Theme: Nullkeel Light", "Wallpaper: Hoarfrost"] {
            assert_eq!(tree.find(Role::RadioButton, name).unwrap().toggled, Some(Toggled::True));
        }
        assert_eq!(store.display_appearance().unwrap(), saved);
    }

    #[gpui::test]
    fn changing_designs_reveals_the_selected_picture_after_browsing_other_wallpapers(cx: &mut TestAppContext) {
        use crowbar_actions::appearance::{self, AppearanceSetArgs};
        let dir = tempfile::tempdir().unwrap();
        let (paths, backends) = fake_backends(&dir);
        let store = paths.theme_store();
        for name in ["Sea", "Sky"] {
            let pictures = (1..=4)
                .map(|i| {
                    let file = dir.path().join(format!("{name}-{i}.png"));
                    image::RgbaImage::from_pixel(3, 2, image::Rgba([i, 40, 75, 255]))
                        .save(&file)
                        .unwrap();
                    file
                })
                .collect::<Vec<_>>();
            store
                .save_custom_theme(
                    name,
                    crowbar_theme::builtin::nord().colors,
                    crowbar_theme::Appearance::Dark,
                    &pictures,
                )
                .unwrap();
        }
        appearance::set(
            &paths,
            &AppearanceSetArgs {
                studio: Some(true),
                ..Default::default()
            },
        )
        .unwrap();
        let before = store.display_appearance().unwrap();
        cx.update(crate::bind_settings_keys);
        let (_, cx) = cx.add_window_view(|window, cx| Settings::new(paths, backends, window, cx));
        cx.simulate_resize(size(px(800.), px(640.)));
        cx.run_until_parked();
        cx.simulate_keystrokes("end");
        focused_radio(cx, "Theme: Sky");
        let scale = cx.update(|window, _| f64::from(window.scale_factor()));
        for width in [716., 800., 980.] {
            cx.simulate_resize(size(px(width), px(640.)));
            cx.run_until_parked();
            let report = assert_window_tree(cx);
            let next = report.find(Role::Button, "Next wallpapers").unwrap().bounds.unwrap();
            let previous = report
                .find(Role::Button, "Previous wallpapers")
                .unwrap()
                .bounds
                .unwrap();
            let hint = report.find(Role::Button, "Choose image…").unwrap().bounds.unwrap();
            assert!(next.x1 <= (f64::from(width) - 23.) * scale, "{next:?}");
            assert!(hint.x1 + 32. * scale < previous.x0, "{hint:?} {previous:?}");
        }
        cx.simulate_resize(size(px(800.), px(640.)));
        cx.run_until_parked();
        click_control(cx, Role::Button, "Next wallpapers");
        assert!(
            assert_window_tree(cx)
                .find(Role::RadioButton, "Wallpaper: sky-4.png")
                .is_some()
        );
        click_control(cx, Role::RadioButton, "Theme: Sea");
        focused_radio(cx, "Theme: Sea");
        let tree = assert_window_tree(cx);
        let picture = tree.find(Role::RadioButton, "Wallpaper: sea-1.png").unwrap();
        assert_eq!(picture.toggled, Some(Toggled::True));
        assert_eq!(store.display_appearance().unwrap(), before);
    }

    #[gpui::test]
    fn a_motion_update_keeps_the_page_and_keyboard_focus_while_browsing_other_designs(cx: &mut TestAppContext) {
        use crowbar_actions::appearance::{self, AppearanceSetArgs};
        use crowbar_actions::watch::AppearanceWatcher;
        let dir = tempfile::tempdir().unwrap();
        let (paths, backends) = fake_backends(&dir);
        let mut watcher = AppearanceWatcher::new(paths.clone()).unwrap();
        cx.update(crate::bind_settings_keys);
        let (view, cx) = cx.add_window_view(|window, cx| Settings::new(paths.clone(), backends, window, cx));
        cx.simulate_resize(size(px(800.), px(640.)));
        cx.run_until_parked();
        keypress(cx, "pagedown");
        let focused_name = |cx: &mut VisualTestContext| {
            let tree = capture_window_tree(cx).unwrap();
            let report = crowbar_ui::audit_tree(Some(&tree)).unwrap();
            report
                .controls
                .into_iter()
                .find(|control| control.id == tree.focus)
                .unwrap()
                .name
        };
        let before = focused_name(cx);
        assert!(before.starts_with("Theme: ") && !before.contains("Nullkeel Dark"));
        appearance::set(
            &paths,
            &AppearanceSetArgs {
                reduced_motion: Some(false),
                ..Default::default()
            },
        )
        .unwrap();
        let snapshot = watcher.wait_change(std::time::Duration::from_secs(2)).unwrap();
        deliver(cx, &view, &paths, snapshot);
        assert_eq!(focused_name(cx), before);
        assert!(assert_window_tree(cx).find(Role::Button, "Save changes").is_none());
        keypress(cx, "space");
        focused_radio(cx, &before);
        assert_eq!(paths.theme_store().appearance_history().unwrap().len(), 2);
    }

    #[gpui::test]
    fn equally_named_designs_distinguish_the_saved_choice_and_the_preview(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (paths, backends) = fake_backends(&dir);
        let store = paths.theme_store();
        let mut design = crowbar_theme::builtin::nullkeel_dark();
        design.colors = crowbar_theme::builtin::nord().colors;
        let folder = store.user_themes_dir().join(&design.id);
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("theme.json"), serde_json::to_vec(&design).unwrap()).unwrap();
        let (_, cx) = cx.add_window_view(|window, cx| Settings::new(paths, backends, window, cx));
        cx.simulate_resize(size(px(800.), px(640.)));
        cx.run_until_parked();
        let builtin = "Nullkeel Dark (Built-in · nullkeel-dark)";
        let personal = "Nullkeel Dark (Personal · nullkeel-dark)";
        focused_radio(cx, &format!("Theme: {builtin}"));
        click_control(cx, Role::RadioButton, &format!("Theme: {personal}"));
        focused_radio(cx, &format!("Theme: {personal}"));
        assert!(
            assert_window_tree(cx)
                .find(Role::Status, &format!("Active theme: {builtin}"))
                .is_some()
        );
        click_control(cx, Role::Button, "Save changes");
        assert!(store.display_appearance().unwrap().personal_theme());
        assert!(
            assert_window_tree(cx)
                .find(Role::Status, &format!("Active theme: {personal}"))
                .is_some()
        );
    }

    #[gpui::test]
    fn replacing_a_previewed_picture_requires_a_fresh_choice_before_saving(cx: &mut TestAppContext) {
        use crowbar_actions::watch::AppearanceWatcher;
        let dir = tempfile::tempdir().unwrap();
        let (paths, backends) = fake_backends(&dir);
        let harbor = super::add_harbor(&paths);
        let store = paths.theme_store();
        let (tx, rx) = std::sync::mpsc::channel();
        let _watch = AppearanceWatcher::spawn_with_catalog(paths.clone(), move |entry| tx.send(entry).is_ok()).unwrap();
        let start = store.display_appearance().unwrap();
        cx.update(crate::bind_settings_keys);
        let (view, cx) = cx.add_window_view(|window, cx| Settings::new(paths.clone(), backends, window, cx));
        cx.simulate_resize(size(px(920.), px(720.)));
        cx.run_until_parked();
        cx.simulate_keystrokes("end down right");
        cx.run_until_parked();
        focused_radio(cx, "Wallpaper: harbor-west.png");
        let file = store.resolve_background_path(&harbor, Some("harbor-west.png")).unwrap();
        let pixels = [37, 93, 127, 255];
        image::RgbaImage::from_pixel(3, 2, image::Rgba(pixels))
            .save(&file)
            .unwrap();
        let snapshot = rx.recv_timeout(std::time::Duration::from_secs(2)).unwrap();
        deliver(cx, &view, &paths, snapshot);
        cx.simulate_keystrokes("ctrl-s");
        cx.run_until_parked();
        assert_eq!(store.display_appearance().unwrap(), start);
        focused_radio(cx, "Wallpaper: harbor-west.png");
        assert!(assert_window_tree(cx).find(Role::Button, "Reload saved").is_some());
        keypress(cx, "space");
        cx.simulate_keystrokes("ctrl-s");
        cx.run_until_parked();
        let saved = store.display_appearance().unwrap();
        assert_eq!(saved.revision(), start.revision() + 1);
        assert_eq!(saved.identity(&store).selected_background(), Some("harbor-west.png"));
        let bytes = saved.wallpaper_bytes(&store).unwrap().unwrap();
        assert_eq!(crowbar_theme::wallpaper::decode(&bytes).unwrap().1, pixels.repeat(6));
    }

    #[gpui::test]
    fn opening_and_reloading_studio_mode_return_before_catalog_resolution(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (paths, backends) = fake_backends(&dir);
        paths
            .theme_store()
            .apply_theme("tokyo-night", None, Some(true))
            .unwrap();
        let (view, cx): (Entity<Settings>, &mut VisualTestContext) = cx.add_window_view(|window, cx| {
            let settings = Settings::new(paths, backends, window, cx);
            assert!(!settings.pages.appearance.can_refresh());
            assert!(!settings.pages.appearance.blocks_close());
            settings
        });
        cx.run_until_parked();
        for reload in [false, true] {
            cx.update(|_, cx| {
                view.update(cx, |settings, cx| {
                    let page = &mut settings.pages.appearance;
                    assert!(page.can_refresh());
                    assert!(page.state.draft.studio);
                    assert!(page.state.toggle(crate::pages::appearance::AppearanceToggle::Studio));
                    assert_eq!(page.active_palette().canvas, 0x1a1b26);
                    if !reload {
                        assert!(page.refresh(cx));
                        assert!(!page.can_refresh());
                        assert!(!page.can_primary());
                        assert!(!page.blocks_close());
                        assert!(!page.state.toggle(crate::pages::appearance::AppearanceToggle::Studio));
                        assert!(!page.state.draft.studio);
                    }
                });
            });
            cx.run_until_parked();
        }
    }

    #[gpui::test]
    fn studio_settings_passes_shared_tree_audit_across_every_page_and_clicks_land(cx: &mut TestAppContext) {
        let dir = tempfile::Builder::new().prefix("cb-studio-tree-").tempdir().unwrap();
        let (paths, backends) = fake_backends(&dir);
        cx.update(bind_text_input_keys);

        let (view, cx): (Entity<Settings>, &mut VisualTestContext) =
            cx.add_window_view(|window, cx| Settings::new(paths, backends, window, cx));
        cx.simulate_resize(size(px(980.), px(720.)));
        cx.run_until_parked();

        let report = assert_window_tree(cx);
        assert_eq!(report.window_title.as_deref(), Some("Studio Settings"));
        for page in [
            "Appearance",
            "Displays",
            "Windows",
            "Network",
            "Sound",
            "Bluetooth",
            "Input",
            "Power",
            "Date & Time",
            "Default Apps",
            "About",
            "Storage",
        ] {
            let tab = report.assert_visible(Role::Tab, page);
            assert!(!tab.disabled);
            assert_eq!(tab.selected, Some(page == "Appearance"));
        }
        assert!(report.find(Role::TabList, "Settings pages").is_some());
        assert_eq!(
            report.find(Role::Tab, "Appearance").and_then(|n| n.selected),
            Some(true)
        );
        assert_eq!(
            report
                .find(Role::RadioButton, "Theme: Nullkeel Dark")
                .and_then(|n| n.toggled),
            Some(Toggled::True)
        );
        assert_eq!(
            report.find(Role::Switch, "Studio Mode").and_then(|n| n.toggled),
            Some(Toggled::False)
        );
        assert!(report.find(Role::Button, "Undo").is_none());
        assert!(report.find(Role::Button, "Save changes").is_none());
        for label in ["Minimize", "Maximize", "Close"] {
            assert!(report.find(Role::Button, label).is_none());
        }
        let handle = cx.update(|w, _| w.window_handle());
        cx.simulate_window_decorations_change(
            handle,
            gpui::Decorations::Client {
                tiling: Default::default(),
            },
        );
        cx.update(|w, _| w.refresh());
        let report = assert_window_tree(cx);
        assert!(!report.find(Role::Button, "Minimize").unwrap().disabled);
        assert!(!report.find(Role::Button, "Maximize").unwrap().disabled);
        assert!(!report.find(Role::Button, "Close").unwrap().disabled);

        click_control(cx, Role::RadioButton, "Theme: Nullkeel Light");
        click_control(cx, Role::Switch, "Studio Mode");
        let after_edit = assert_window_tree(cx);
        assert_eq!(
            after_edit
                .find(Role::RadioButton, "Theme: Nullkeel Light")
                .and_then(|n| n.toggled),
            Some(Toggled::True)
        );
        assert_eq!(
            after_edit.find(Role::Switch, "Studio Mode").and_then(|n| n.toggled),
            Some(Toggled::True)
        );
        assert!(!after_edit.find(Role::Button, "Undo").unwrap().disabled);
        assert!(!after_edit.find(Role::Button, "Save changes").unwrap().disabled);

        click_control(cx, Role::Button, "Close");
        let confirm = assert_window_tree(cx);
        confirm.assert_visible(Role::AlertDialog, "Discard unsaved changes?");
        assert!(confirm.assert_visible(Role::Button, "Keep editing").focused);
        assert!(!confirm.assert_visible(Role::Button, "Discard & close").disabled);
        assert!(confirm.find(Role::Button, "Keep editing").is_some());
        assert!(confirm.find(Role::Button, "Discard & close").is_some());
        click_control(cx, Role::Button, "Keep editing");
        assert!(
            assert_window_tree(cx)
                .find(Role::AlertDialog, "Discard unsaved changes?")
                .is_none()
        );
        click_control(cx, Role::Button, "Undo");
        let reverted = assert_window_tree(cx);
        assert_eq!(
            reverted
                .find(Role::RadioButton, "Theme: Nullkeel Dark")
                .and_then(|n| n.toggled),
            Some(Toggled::True)
        );
        assert!(reverted.find(Role::Button, "Undo").is_none());

        click_control(cx, Role::Tab, "Displays");
        assert_eq!(cx.read(|cx| view.read(cx).page), PageId::Displays);
        let displays = assert_window_tree(cx);
        assert_eq!(
            displays.find(Role::Tab, "Displays").and_then(|n| n.selected),
            Some(true)
        );
        assert!(
            displays
                .find(Role::RadioButton, "Display Dell U2723QE · DP-1")
                .is_some()
        );
        assert!(
            displays
                .find(Role::RadioButton, "Display Side Display · HDMI-A-1")
                .is_some()
        );
        assert!(displays.find(Role::Button, "Position: Left of HDMI-A-1").is_some());
        assert_eq!(
            displays.find(Role::SpinButton, "Scale").unwrap().numeric_value,
            Some(100.)
        );
        assert!(displays.find(Role::Button, "Resolution: 1920×1080").is_some());
        super::displays::change_scale(cx, "150%");
        let displays_after = assert_window_tree(cx);
        assert_eq!(
            displays_after.find(Role::SpinButton, "Scale").unwrap().numeric_value,
            Some(150.)
        );
        assert!(displays_after.find(Role::Button, "Apply changes").is_none());
        assert!(displays_after.find(Role::Button, "Refresh").is_some());

        click_control(cx, Role::Tab, "Network");
        let network = assert_window_tree(cx);
        assert!(network.find(Role::Button, "Scan").is_some());
        assert!(network.find(Role::Button, "StudioNet").is_some());
        assert!(network.find(Role::Button, "CoffeeShop").is_some());
        click_control(cx, Role::Button, "StudioNet");
        let current = assert_window_tree(cx);
        assert!(current.find(Role::Button, "Disconnect StudioNet").is_some());
        assert!(current.find(Role::Button, "Forget StudioNet").is_some());
        assert!(current.find(Role::Button, "Connect to CoffeeShop").is_none());
        click_control(cx, Role::Button, "CoffeeShop");
        click_control(cx, Role::Button, "Connect to CoffeeShop");
        cx.simulate_input("s3cr3t-wifi-pass");
        cx.run_until_parked();
        let prompt_raw = capture_window_tree(cx).expect("tree update with passphrase prompt");
        let prompt = assert_window_tree(cx);
        assert!(
            !prompt
                .find(Role::Button, "Submit passphrase for CoffeeShop")
                .unwrap()
                .disabled,
            "typed passphrase should enable submit button"
        );
        let pass = prompt
            .find(Role::PasswordInput, "Wi-Fi passphrase")
            .expect("masked passphrase field in tree");
        assert_eq!(pass.value, None, "password input must not leak value");
        assert!(
            prompt_raw
                .nodes
                .iter()
                .all(|(_, node)| node.value() != Some("s3cr3t-wifi-pass")),
            "secret must not appear anywhere in the tree while masked"
        );
        assert_eq!(
            prompt.find(Role::Button, "Show passphrase").and_then(|n| n.toggled),
            Some(Toggled::False)
        );
        assert!(prompt.find(Role::Button, "Cancel").is_some());
        assert!(prompt.find(Role::Button, "CoffeeShop").is_some());
        assert!(prompt.find(Role::Button, "Connect to CoffeeShop").is_none());

        click_control(cx, Role::Button, "Show passphrase");
        let revealed_raw = capture_window_tree(cx).expect("tree update after Show passphrase");
        let revealed = assert_window_tree(cx);
        assert_eq!(
            revealed.find(Role::Button, "Show passphrase").and_then(|n| n.toggled),
            Some(Toggled::True)
        );
        let pass_revealed = revealed
            .find(Role::PasswordInput, "Wi-Fi passphrase")
            .expect("revealed passphrase field must stay PasswordInput");
        assert_eq!(
            pass_revealed.value, None,
            "revealed passphrase field must not leak value"
        );
        assert!(
            revealed_raw
                .nodes
                .iter()
                .all(|(_, node)| node.value() != Some("s3cr3t-wifi-pass")),
            "secret must not appear anywhere in the tree after clicking Show passphrase"
        );

        click_control(cx, Role::Tab, "Sound");
        let sound_raw = capture_window_tree(cx).expect("tree update on Sound page");
        let sound = assert_window_tree(cx);
        let slider = sound
            .find(Role::Slider, "Speakers volume")
            .expect("Speakers volume slider");
        assert_eq!(slider.numeric_value, Some(75.0));
        let amplified_slider = sound
            .find(Role::Slider, "HDMI Output volume")
            .expect("HDMI Output volume slider");
        assert_eq!(amplified_slider.numeric_value, Some(125.0));
        let amplified_max = sound_raw
            .nodes
            .iter()
            .find(|(id, _)| *id == amplified_slider.id)
            .and_then(|(_, node)| node.max_numeric_value());
        assert!(
            amplified_max.is_some_and(|max| max >= 125.0),
            "amplified slider max ({amplified_max:?}) must be >= current value 125%"
        );
        assert!(sound.find(Role::Button, "Decrease Speakers volume").is_none());
        assert!(sound.find(Role::Button, "Increase Speakers volume").is_none());
        assert_eq!(
            sound.find(Role::Switch, "Mute Speakers").and_then(|n| n.toggled),
            Some(Toggled::False)
        );
        assert!(sound.find(Role::Button, "Set HDMI Output as default").is_some());
        assert_eq!(
            sound.find(Role::Switch, "Mute HDMI Output").and_then(|n| n.toggled),
            Some(Toggled::True)
        );

        click_control(cx, Role::Tab, "Bluetooth");
        let bt = assert_window_tree(cx);
        assert_eq!(
            bt.find(Role::Switch, "Bluetooth power").and_then(|n| n.toggled),
            Some(Toggled::True)
        );
        assert!(bt.find(Role::Button, "Forget Studio Headphones").is_none());
        click_control(cx, Role::Button, "Studio Headphones");
        let bt = assert_window_tree(cx);
        assert!(bt.find(Role::Button, "Forget Studio Headphones").is_some());
        assert!(bt.find(Role::Button, "Connect to Studio Headphones").is_some());
        click_control(cx, Role::Button, "Desk Mouse");
        assert!(
            assert_window_tree(cx)
                .find(Role::Button, "Pair with Desk Mouse")
                .is_some()
        );

        click_control(cx, Role::Tab, "Input");
        let input = assert_window_tree(cx);
        assert!(input.find(Role::Switch, "Natural scrolling").is_some());
        click_control(cx, Role::Button, "Keyboard layout: English (US)");
        assert!(
            assert_window_tree(cx)
                .find(Role::RadioButton, "Keyboard layout: English (US)")
                .is_some()
        );
        keypress(cx, "escape");

        click_control(cx, Role::Tab, "Power");
        for field in ["Screen lock: 5 minutes", "Suspend: Never"] {
            click_control(cx, Role::Button, field);
            assert!(assert_window_tree(cx).find(Role::RadioButton, field).is_some());
            keypress(cx, "escape");
        }

        click_control(cx, Role::Tab, "Default Apps");
        click_control(cx, Role::Button, "Web Browser: Not set");
        let defaults = assert_window_tree(cx);
        assert!(defaults.find(Role::RadioButton, "Web Browser: Firefox").is_some());

        click_control(cx, Role::Tab, "About");
        let about = assert_window_tree(cx);
        assert!(about.find(Role::Button, "Refresh").is_some());

        click_control(cx, Role::Tab, "Storage");
        let storage = assert_window_tree(cx);
        assert!(storage.find(Role::TextInput, "Snapshot name").is_some());
        assert!(storage.find(Role::Button, "Create snapshot…").is_some());
        assert!(storage.find(Role::Button, "Restore snapshot pre-upgrade").is_some());
    }

    #[gpui::test]
    fn deep_link_opens_requested_page_and_single_instance_navigation_switches_cleanly(cx: &mut TestAppContext) {
        use crowbar_protocol::settings::{ControlReply, ControlRequest, NavigateOutcome};

        let dir = tempfile::tempdir().unwrap();
        let (paths, backends) = fake_backends(&dir);
        cx.update(crate::bind_settings_keys);
        cx.update(bind_text_input_keys);
        let (view, cx) =
            cx.add_window_view(|window, cx| Settings::new_at_page(paths, backends, PageId::Displays, window, cx));
        cx.simulate_resize(size(px(980.), px(720.)));
        cx.run_until_parked();

        assert_eq!(cx.read(|cx| view.read(cx).page), PageId::Displays);
        let tree = assert_window_tree(cx);
        assert!(
            tree.find(Role::Tab, "Displays")
                .is_some_and(|n| n.selected == Some(true))
        );

        let reply = cx.update(|window, cx| {
            view.update(cx, |settings, cx| {
                settings.handle_external_navigation(
                    ControlRequest::Navigate {
                        target: Some("crowbar-studio-settings://sound".into()),
                        trial_invitation: None,
                    },
                    window,
                    cx,
                )
            })
        });
        cx.run_until_parked();
        assert_eq!(
            reply,
            ControlReply::Ok {
                outcome: NavigateOutcome::Navigated,
            }
        );
        assert_eq!(cx.read(|cx| view.read(cx).page), PageId::Sound);

        let bad = cx.update(|window, cx| {
            view.update(cx, |settings, cx| {
                settings.handle_external_navigation(
                    ControlRequest::Navigate {
                        target: Some("crowbar-studio-settings://nonexistent".into()),
                        trial_invitation: None,
                    },
                    window,
                    cx,
                )
            })
        });
        assert!(matches!(bad, ControlReply::Error { .. }), "{bad:?}");
        assert_eq!(cx.read(|cx| view.read(cx).page), PageId::Sound);
    }

    #[gpui::test]
    fn external_navigation_never_discards_unsaved_appearance_edits_or_pending_trial_invitation(
        cx: &mut TestAppContext,
    ) {
        use crowbar_protocol::settings::{ControlReply, ControlRequest, NavigateOutcome};

        let dir = tempfile::tempdir().unwrap();
        let (paths, backends) = fake_backends(&dir);
        super::add_harbor(&paths);
        cx.update(crate::bind_settings_keys);
        cx.update(bind_text_input_keys);
        let (view, cx) = cx.add_window_view(|window, cx| Settings::new(paths, backends, window, cx));
        cx.simulate_resize(size(px(980.), px(720.)));
        cx.run_until_parked();

        click_control(cx, Role::Switch, "High contrast");
        assert!(cx.read(|cx| view.read(cx).pages.appearance.has_unsaved_edits()));

        let blocked = cx.update(|window, cx| {
            view.update(cx, |settings, cx| {
                settings.handle_external_navigation(
                    ControlRequest::Navigate {
                        target: Some("crowbar-studio-settings://sound".into()),
                        trial_invitation: None,
                    },
                    window,
                    cx,
                )
            })
        });
        cx.run_until_parked();
        assert_eq!(
            blocked,
            ControlReply::Ok {
                outcome: NavigateOutcome::BlockedByDraft,
            }
        );
        assert_eq!(cx.read(|cx| view.read(cx).page), PageId::Appearance);
        assert!(cx.read(|cx| view.read(cx).pages.appearance.has_unsaved_edits()));
        let tree = assert_window_tree(cx);
        assert!(
            tree.find(Role::Status, "Save or undo your Appearance changes first.")
                .is_some()
        );
        assert_eq!(
            tree.find(Role::Button, "Save changes").unwrap().id,
            capture_window_tree(cx).unwrap().focus
        );

        keypress(cx, "tab");
        cx.run_until_parked();
        super::compact::visible(cx, Role::Status, "Save or undo your Appearance changes first.");
        super::compact::resize(cx, 213., 133.);
        super::compact::visible(cx, Role::Status, "Save or undo first");
        let blocked_trial = cx.update(|window, cx| {
            view.update(cx, |settings, cx| {
                settings.handle_external_navigation(
                    ControlRequest::Navigate {
                        target: Some("crowbar-studio-settings://appearance".into()),
                        trial_invitation: Some("c".repeat(32)),
                    },
                    window,
                    cx,
                )
            })
        });
        cx.run_until_parked();
        assert_eq!(
            blocked_trial,
            ControlReply::Ok {
                outcome: NavigateOutcome::BlockedByDraft,
            }
        );
        assert!(cx.read(|cx| view.read(cx).pages.appearance.has_unsaved_edits()));
    }

    #[gpui::test]
    fn an_edit_while_a_forwarded_preview_is_opening_is_kept_and_explained(cx: &mut TestAppContext) {
        use crowbar_protocol::settings::ControlRequest;
        let dir = tempfile::tempdir().unwrap();
        let (paths, backends) = fake_backends(&dir);
        super::add_harbor(&paths);
        let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
        cx.run_until_parked();
        cx.update(|w, cx| {
            view.update(cx, |settings, cx| {
                settings.handle_external_navigation(
                    ControlRequest::Navigate {
                        target: None,
                        trial_invitation: Some("a".repeat(32)),
                    },
                    w,
                    cx,
                );
                let draft = &mut settings.pages.appearance.state.draft;
                draft.reduced_motion = !draft.reduced_motion;
            });
        });
        cx.run_until_parked();
        cx.read(|cx| {
            let page = &view.read(cx).pages.appearance;
            assert!(page.has_unsaved_edits());
            assert_eq!(
                page.error().as_deref(),
                Some("Save or undo your edits before opening a preview.")
            );
        });
    }

    #[gpui::test]
    fn a_forwarded_preview_during_reload_is_either_opened_or_reported(cx: &mut TestAppContext) {
        use crowbar_protocol::settings::ControlRequest;
        let dir = tempfile::tempdir().unwrap();
        let (paths, backends) = fake_backends(&dir);
        let paths = paths.with_launcher_socket(dir.path().join("unavailable"));
        let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
        cx.run_until_parked();
        cx.update(|w, cx| {
            view.update(cx, |settings, cx| {
                assert!(settings.pages.appearance.refresh(cx));
                settings.handle_external_navigation(
                    ControlRequest::Navigate {
                        target: None,
                        trial_invitation: Some("a".repeat(32)),
                    },
                    w,
                    cx,
                )
            })
        });
        cx.run_until_parked();
        assert_eq!(
            cx.read(|cx| view.read(cx).pages.appearance.error()).as_deref(),
            Some("Could not open that preview. Choose the theme again.")
        );
    }

    #[gpui::test]
    fn a_failed_forwarded_preview_is_visible_after_leaving_appearance_history(cx: &mut TestAppContext) {
        use crowbar_protocol::settings::ControlRequest;
        let dir = tempfile::tempdir().unwrap();
        let (paths, backends) = fake_backends(&dir);
        let paths = paths.with_launcher_socket(dir.path().join("unavailable"));
        cx.update(crate::bind_settings_keys);
        let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
        cx.run_until_parked();
        keypress(cx, "ctrl-h");
        cx.update(|window, cx| {
            view.update(cx, |settings, cx| {
                assert!(settings.pages.appearance.browsing_history());
                settings.handle_external_navigation(
                    ControlRequest::Navigate {
                        target: None,
                        trial_invitation: Some("a".repeat(32)),
                    },
                    window,
                    cx,
                );
                assert!(!settings.pages.appearance.browsing_history());
                assert!(settings.page_focus(window).is_focused(window));
            });
        });
        cx.run_until_parked();
        assert_eq!(
            cx.read(|cx| view.read(cx).pages.appearance.error()).as_deref(),
            Some("Could not open that preview. Choose the theme again.")
        );
    }

    enum PreviewStart {
        ReloadFromSound,
        History,
        OpenHistoryBeforeReply,
    }

    #[gpui::test]
    fn running_clean_studio_settings_accepts_forwarded_trial_invitation_and_preserves_connected_trial(
        cx: &mut TestAppContext,
    ) {
        forwarded_preview(cx, PreviewStart::ReloadFromSound);
    }

    #[gpui::test]
    fn a_forwarded_preview_replaces_history_with_save_and_undo(cx: &mut TestAppContext) {
        forwarded_preview(cx, PreviewStart::History);
    }

    #[gpui::test]
    fn a_late_forwarded_preview_cannot_stage_a_hidden_draft_under_history(cx: &mut TestAppContext) {
        forwarded_preview(cx, PreviewStart::OpenHistoryBeforeReply);
    }

    fn forwarded_preview(cx: &mut TestAppContext, start: PreviewStart) {
        use crowbar_actions::appearance;
        use crowbar_protocol::settings::{ControlReply, ControlRequest, NavigateOutcome};
        use std::io::{BufRead, BufReader, Write};
        use std::os::unix::net::UnixListener;
        use std::time::Duration;

        let dir = tempfile::tempdir().unwrap();
        let (paths, backends) = fake_backends(&dir);
        let harbor = super::add_harbor(&paths);
        let picture = "harbor-west.png";
        let digest = appearance::preview_background(&paths, &harbor, picture).unwrap().digest;
        let design = appearance::catalog_fingerprint(&harbor).unwrap();
        let baseline = paths.theme_store().display_appearance().unwrap();
        let revision = baseline.revision();
        let sock = dir.path().join("launcher");
        let listener = UnixListener::bind(&sock).unwrap();
        let paths = paths.with_launcher_socket(sock);

        let peer = std::thread::spawn(move || {
            let (mut owner, _) = listener.accept().unwrap();
            owner.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
            let mut line = String::new();
            BufReader::new(&owner).read_line(&mut line).unwrap();
            let request: serde_json::Value = serde_json::from_str(&line).unwrap();
            assert_eq!(request["command"]["action"], "accept");
            assert_eq!(request["command"]["base_revision"], revision);
            writeln!(
                owner,
                "{}",
                serde_json::json!({
                    "ok": true,
                    "trial": {
                        "trial_id": "b".repeat(32),
                        "theme_id": "harbor",
                        "background": picture,
                        "sequence": 5,
                        "base_revision": revision,
                        "keeps_photo": false,
                        "expires_in_seconds": 90
                    },
                    "digest": digest,
                    "design": design
                })
            )
            .unwrap();
            owner
        });

        cx.executor().allow_parking();
        cx.update(crate::bind_settings_keys);
        cx.update(bind_text_input_keys);
        let initial_page = match start {
            PreviewStart::ReloadFromSound => PageId::Sound,
            PreviewStart::History | PreviewStart::OpenHistoryBeforeReply => PageId::Appearance,
        };
        let (view, cx) =
            cx.add_window_view(|window, cx| Settings::new_at_page(paths, backends, initial_page, window, cx));
        cx.simulate_resize(size(px(980.), px(720.)));
        cx.run_until_parked();
        assert_eq!(cx.read(|cx| view.read(cx).page), initial_page);
        if matches!(start, PreviewStart::History) {
            keypress(cx, "ctrl-h");
            assert!(cx.read(|cx| view.read(cx).pages.appearance.browsing_history()));
        }
        let reply = cx.update(|window, cx| {
            view.update(cx, |settings, cx| {
                if matches!(start, PreviewStart::ReloadFromSound) {
                    assert!(settings.pages.appearance.refresh(cx));
                }
                let reply = settings.handle_external_navigation(
                    ControlRequest::Navigate {
                        target: None,
                        trial_invitation: Some("a".repeat(32)),
                    },
                    window,
                    cx,
                );
                if matches!(start, PreviewStart::OpenHistoryBeforeReply) {
                    settings.pages.appearance.toggle_history(window, cx);
                }
                reply
            })
        });
        cx.run_until_parked();
        assert_eq!(
            reply,
            ControlReply::Ok {
                outcome: NavigateOutcome::Navigated,
            }
        );
        let _owner = peer.join().unwrap();
        cx.run_until_parked();
        if matches!(start, PreviewStart::OpenHistoryBeforeReply) {
            assert!(cx.read(|cx| view.read(cx).pages.appearance.browsing_history()));
            assert!(!cx.read(|cx| view.read(cx).pages.appearance.has_unsaved_edits()));
            return;
        }
        assert_eq!(cx.read(|cx| view.read(cx).page), PageId::Appearance);
        assert!(!cx.read(|cx| view.read(cx).pages.appearance.browsing_history()));
        assert!(cx.read(|cx| view.read(cx).pages.appearance.can_primary()));
        assert!(cx.read(|cx| view.read(cx).pages.appearance.has_unsaved_edits()));
        assert_eq!(
            cx.read(|cx| view.read(cx).pages.appearance.footer_status()),
            "Previewing on your desktop. Undo returns to Nullkeel Dark."
        );

        let blocked = cx.update(|window, cx| {
            view.update(cx, |settings, cx| {
                settings.handle_external_navigation(
                    ControlRequest::Navigate {
                        target: Some("crowbar-studio-settings://displays".into()),
                        trial_invitation: None,
                    },
                    window,
                    cx,
                )
            })
        });
        cx.run_until_parked();
        assert_eq!(
            blocked,
            ControlReply::Ok {
                outcome: NavigateOutcome::BlockedByDraft,
            }
        );
        assert_eq!(cx.read(|cx| view.read(cx).page), PageId::Appearance);
        assert_eq!(
            cx.read(|cx| view.read(cx).pages.appearance.footer_status()),
            "Previewing on your desktop. Undo returns to Nullkeel Dark."
        );

        keypress(cx, "ctrl-z");
        cx.run_until_parked();
        assert!(!cx.read(|cx| view.read(cx).pages.appearance.has_unsaved_edits()));
        drop(_owner);
    }
}
