// SPDX-License-Identifier: MIT
//! Window-tree audit and tree-driven click tests for Studio Settings (#542).

mod about;
mod accessibility;
mod bluetooth;
mod choices;
mod compact;
mod cursors;
mod date_time;
mod default_apps;
mod device_pages;
mod displays;
mod icons;
mod mcp_servers;
mod network;
mod remote_access;
mod sound;
mod storage;
mod style_lists;
mod style_saving;
mod styles;
mod tabs;
mod text_size;
mod theme_keys;
mod themes;
mod typography;
mod wallpapers;
mod windows;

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

    use crowbar_actions::appearance::{self, AppearanceChange, AppearancePaths, PreferenceEdits, WallpaperChange};
    use crowbar_actions::fulcrum::{FulcrumBridge, FulcrumError};
    use crowbar_actions::input::InputSettings;
    use crowbar_actions::power::PowerSettings;
    use crowbar_actions::snapshots::{Snapshot, SnapshotInventory};
    use crowbar_ui::{UiPalette, assert_window_tree, bind_text_input_keys, capture_window_tree};
    use gpui::{Entity, Modifiers, Role, TestAppContext, Toggled, VisualTestContext, px, size};

    use super::displays::Monitors;
    use crate::Settings;
    use crate::bluetooth::{BluetoothBackend, Reading, Scan};
    use crate::network::NetworkBackend;
    use crate::pages::{Backends, PageId};
    use crate::sound::AudioBackend;
    use crate::storage::{StorageReport, Volume};
    use crate::system_info::SystemSummary;
    use crowbar_actions::ActionError;
    use crowbar_actions::bluetooth::{
        BluetoothAdapter, BluetoothDevice, BluetoothDeviceArgs, BluetoothSetArgs, BluetoothSnapshot, Discovery,
        fake::FakeBluez,
    };
    use crowbar_actions::network::{
        EthernetInterface, LinkState, NetworkConnectArgs, NetworkDisconnectArgs, NetworkForgetArgs, NetworkScanArgs,
        NetworkSnapshot, WifiNetwork, WifiSecurity, WifiState, WifiStation,
    };
    use crowbar_actions::sound::{AudioEndpoint, SoundSetArgs, SoundSnapshot};
    use crowbar_ipc::secret::Secret;

    #[derive(Default)]
    pub(crate) struct FakeSettingsBridge {
        pub(super) cursor: AtomicBool,
        input: Mutex<InputSettings>,
        power: Mutex<PowerSettings>,
        pub(crate) on_lock: Mutex<Option<OnLock>>,
    }

    type OnLock = Box<dyn Fn() -> Result<(), FulcrumError> + Send>;

    impl FulcrumBridge for FakeSettingsBridge {
        fn lock(&self) -> Result<(), FulcrumError> {
            self.on_lock.lock().unwrap().as_ref().unwrap()()
        }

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

    /// A powered adapter with one paired and one unpaired device.
    pub(super) fn studio_bluetooth() -> BluetoothSnapshot {
        let device = |address: &str, name: &str, paired| BluetoothDevice {
            address: address.into(),
            name: name.into(),
            icon: None,
            paired,
            trusted: paired,
            connected: false,
            signal_dbm: Some(-50),
            battery_percent: paired.then_some(90),
        };
        BluetoothSnapshot {
            adapter: Some(BluetoothAdapter {
                name: "CrowbarOS".into(),
                address: "02:00:00:00:00:02".into(),
                powered: true,
                scanning: false,
            }),
            devices: vec![
                device("02:00:00:00:00:10", "Studio Headphones", true),
                device("02:00:00:00:00:11", "Desk Mouse", false),
            ],
        }
    }

    #[derive(Default)]
    struct FakeBluetooth {
        unavailable: Arc<AtomicBool>,
    }

    impl BluetoothBackend for FakeBluetooth {
        fn fetch(&self) -> Result<BluetoothSnapshot, ActionError> {
            Ok(if self.unavailable.load(Ordering::SeqCst) {
                BluetoothSnapshot::default()
            } else {
                studio_bluetooth()
            })
        }

        fn set(&self, _: &BluetoothSetArgs) -> Result<BluetoothSnapshot, ActionError> {
            self.fetch()
        }

        fn start_scan(&self) -> Result<(Box<dyn Scan>, BluetoothSnapshot), ActionError> {
            let (scan, _) = Discovery::start_with(FakeBluez::new(self.fetch()?))?;
            Ok((Box::new(scan), self.fetch()?))
        }

        fn pair(&self, _: &BluetoothDeviceArgs) -> Result<BluetoothSnapshot, ActionError> {
            self.fetch()
        }

        fn connect(&self, _: &BluetoothDeviceArgs) -> Result<BluetoothSnapshot, ActionError> {
            self.fetch()
        }

        fn disconnect(&self, _: &BluetoothDeviceArgs) -> Result<BluetoothSnapshot, ActionError> {
            self.fetch()
        }

        fn remove(&self, _: &BluetoothDeviceArgs) -> Result<BluetoothSnapshot, ActionError> {
            self.fetch()
        }

        fn watch(&self, _: async_channel::Sender<crate::latest::Begun<Reading>>) -> Option<Box<dyn Send>> {
            None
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
        let mut files = std::collections::BTreeMap::new();
        let mut seen = std::collections::BTreeMap::new();
        for design in crowbar_theme::builtin_themes() {
            for name in &design.backgrounds {
                let file = store.resolve_background_path(&design, Some(name)).unwrap();
                assert!(file.starts_with(dir.path()), "{name}");
                files.insert(name.clone(), fs::read(&file).unwrap());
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
            let file = fs::read(store.wallpaper_path(choice)).unwrap();
            assert!(file == files[choice.background_filename()], "{choice:?}");
        }
    }

    pub(crate) fn window_paths(root: &tempfile::TempDir, account: &str) -> AppearancePaths {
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
        apply_theme(&paths, "nullkeel-dark", None);
        let backends = Backends {
            watch_settings: false,
            draw_pictures: false,
            idle_paths: Ok(crowbar_actions::idle_art::IdleArtPaths::in_home(root.path())),
            windows: Arc::new(super::windows::Desktop::default()),
            spelling_available: || true,
            start_app: Arc::new(|_| panic!("unexpected app launch")),
            fulcrum: Arc::new(Monitors::default()),
            settings_bridge: Arc::new(FakeSettingsBridge {
                cursor: AtomicBool::new(true),
                ..Default::default()
            }),
            network: Arc::new(FakeNetwork::default()),
            mcp: Arc::new(|_| Err("Lever is unavailable.".into())),
            remote: Arc::new(super::remote_access::Remote::default()),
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
            person: "Alex".into(),
            default_apps_paths: Ok(crowbar_actions::apps::FolderApps {
                home: root.path().to_owned(),
                uid: crowbar_ipc::peer::current_euid(),
                system_mimeapps: config_dir.join("system-mimeapps.list"),
                system_applications: vec![apps_dir],
            }),
        };
        (paths, backends)
    }

    pub(super) fn apply(paths: &AppearancePaths, change: &AppearanceChange) -> appearance::SaveResult {
        appearance::apply(paths, change).unwrap()
    }

    pub(super) fn apply_theme(paths: &AppearancePaths, id: &str, background: Option<&str>) -> appearance::SaveResult {
        apply(
            paths,
            &AppearanceChange {
                theme: Some(id.into()),
                wallpaper: background.map(|name| WallpaperChange::Background(name.into())),
                ..Default::default()
            },
        )
    }

    pub(super) fn allow_motion(paths: &AppearancePaths) -> appearance::SaveResult {
        set(
            paths,
            PreferenceEdits {
                reduced_motion: Some(false),
                ..Default::default()
            },
        )
    }

    pub(super) fn set(paths: &AppearancePaths, preferences: PreferenceEdits) -> appearance::SaveResult {
        apply(
            paths,
            &AppearanceChange {
                preferences,
                ..Default::default()
            },
        )
    }

    pub(super) fn notify(cx: &mut VisualTestContext, view: &gpui::Entity<Settings>) {
        cx.update(|_, cx| {
            view.update(cx, |settings, cx| settings.pages.wallpapers.appearance.read_store(cx));
        });
        cx.run_until_parked();
    }

    pub(super) fn palette(cx: &VisualTestContext, view: &Entity<Settings>) -> UiPalette {
        cx.read(|cx| {
            let page = &view.read(cx).pages.wallpapers.appearance;
            page.palette(&crowbar_ui::FontBook::current(cx))
        })
    }

    pub(super) fn search_theme(cx: &mut VisualTestContext, query: &str) {
        keypress(cx, "ctrl-f");
        keypress(cx, "ctrl-a");
        cx.simulate_input(query);
        cx.run_until_parked();
        keypress(cx, "enter");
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

    pub(super) const MOTION: &str = "Reduced motion preference";

    pub(super) fn focused_radio(cx: &mut VisualTestContext, name: &str) {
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

    enum AppearanceStep {
        Theme,
        Preferences,
        Motion,
        Away,
    }

    fn save_harbor_and_preferences(
        paths: AppearancePaths,
        cx: &mut TestAppContext,
        mut step: impl FnMut(AppearanceStep),
    ) {
        use crowbar_theme::{
            cursor::{self, Cursor},
            icons::{FolderColor, IconStyle, Treatment},
            preferences::AppearancePreferences,
            style::{Density, Size, Style, StyleSettings},
            typography::{FontName, TextSize, Typography},
        };

        let dir = tempfile::tempdir().unwrap();
        let (_, backends) = fake_backends(&dir);
        let store = paths.theme_store();
        let harbor = store.get_theme("harbor").unwrap();
        assert!(store.saved_appearance().unwrap().is_none());
        cx.update(crate::bind_settings_keys);
        cx.update(bind_text_input_keys);
        super::typography::Shop::default().open(cx);
        let (view, cx) = cx.add_window_view(|window, cx| Settings::new(paths, backends, window, cx));
        cx.simulate_resize(size(px(980.), px(1700.)));
        cx.run_until_parked();
        let held = store.lock_appearance().unwrap();
        search_theme(cx, "harbor");
        drop(held);
        let message = cx.read(|cx| view.read(cx).pages.wallpapers.appearance.state.error.clone().unwrap());
        assert!(message.starts_with("Harbor was not applied. "), "{message}");
        assert!(store.saved_appearance().unwrap().is_none());
        assert!(
            assert_window_tree(cx)
                .find(Role::Status, "Active theme: Nullkeel Dark")
                .is_some()
        );
        keypress(cx, "enter");
        assert!(cx.read(|cx| view.read(cx).pages.wallpapers.appearance.state.error.is_none()));
        step(AppearanceStep::Theme);
        click_control(cx, Role::RadioButton, "Wallpaper: Harbor West");

        cx.simulate_keystrokes("ctrl-shift-i");
        super::styles::choose(cx, "Style", "Sharp");
        super::styles::choose(cx, "Density", "Compact");
        super::styles::reach(cx, "Fine-tune");
        keypress(cx, "enter");
        super::styles::choose(cx, "Bar and dock size", "Large");
        keypress(cx, "ctrl-shift-t");
        super::typography::choose_font(cx, "Interface font", "Source Sans 3");
        super::typography::choose_font(cx, "Monospace font", "JetBrains Mono");
        keypress(cx, "ctrl-shift-i");
        let text_size = TextSize::new(15).unwrap();
        super::typography::step_to(cx, text_size);
        keypress(cx, "ctrl-shift-o");
        super::styles::choose(cx, "Icon style", "Duotone");
        super::styles::choose(cx, "Folder tint", "Gold");
        keypress(cx, "ctrl-shift-p");
        super::styles::choose(cx, "Cursor style", "Solid");
        super::styles::choose(cx, "Cursor size", "40 px");
        let mut picture = None;
        for reduced_motion in [true, false] {
            if !reduced_motion {
                for _ in 0..6 {
                    keypress(cx, "tab");
                    if super::compact::focused_control(cx).1 == MOTION {
                        break;
                    }
                }
                super::compact::focused(cx, Role::Switch, MOTION);
                keypress(cx, "space");
            }
            assert!(cx.read(|cx| view.read(cx).pages.wallpapers.appearance.state.error.is_none()));
            let current = store.saved_appearance().unwrap().unwrap();
            assert!(current.shows_edition(&harbor));
            assert_eq!(
                *current.preferences(),
                AppearancePreferences {
                    visuals: StyleSettings {
                        style: Style::Sharp,
                        density: Density::Compact,
                        bar_and_dock: Size::Large,
                        ..Default::default()
                    },
                    typography: Typography {
                        interface: FontName::new("Source Sans 3").unwrap(),
                        monospace: FontName::new("JetBrains Mono").unwrap(),
                    },
                    text_size,
                    icons: IconStyle {
                        treatment: Treatment::Duotone,
                        folder: FolderColor::Gold,
                        ..Default::default()
                    },
                    cursor: Cursor {
                        family: cursor::Family::Solid,
                        size: 40.try_into().unwrap(),
                    },
                    reduced_motion,
                    ..Default::default()
                }
            );
            assert_eq!(current.identity(&store).selected_background(), Some("harbor-west.png"));
            let info = current.wallpaper_info().unwrap();
            assert_eq!(picture.get_or_insert_with(|| info.clone()), info);
            step(if reduced_motion {
                AppearanceStep::Preferences
            } else {
                AppearanceStep::Motion
            });
        }
        click_control(cx, Role::Tab, "Displays");
        step(AppearanceStep::Away);
        click_control(cx, Role::Tab, "Appearance");
        notify(cx, &view);
        click_control(cx, Role::Tab, "Themes");
        let tree = assert_window_tree(cx);
        assert!(tree.find(Role::Status, "Active theme: Nord").is_some());
        assert!(tree.find(Role::Button, "Undo the last change").is_some());
        assert_eq!(store.saved_appearance().unwrap().unwrap().theme_id(), "nord");
    }

    #[gpui::test]
    fn every_choice_is_saved_as_it_is_made(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let paths = window_paths(&dir, "config");
        super::add_harbor(&paths);
        save_harbor_and_preferences(paths.clone(), cx, |step| {
            if matches!(step, AppearanceStep::Away) {
                apply_theme(&paths, "nord", None);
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
        save_harbor_and_preferences(paths, cx, |step| {
            match step {
                AppearanceStep::Theme => writeln!(driver, "theme"),
                AppearanceStep::Preferences => writeln!(driver, "preferences"),
                AppearanceStep::Motion => writeln!(driver, "motion"),
                AppearanceStep::Away => writeln!(driver, "away"),
            }
            .unwrap();
            driver.read_exact(&mut [0]).unwrap();
        });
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
            "Remote Access",
            "Sound",
            "Bluetooth",
            "Input",
            "Power",
            "Date & Time",
            "Default Apps",
            "MCP Servers",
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
        assert!(report.find(Role::Button, "Undo the last change").is_none());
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

        let chosen = |cx: &mut VisualTestContext, name| {
            let theme = assert_window_tree(cx).find(Role::RadioButton, name).unwrap().toggled;
            assert_eq!(theme, Some(Toggled::True), "{name}");
        };
        click_control(cx, Role::RadioButton, "Theme: Nullkeel Light");
        chosen(cx, "Theme: Nullkeel Light");
        click_control(cx, Role::Tab, "Style & Text");
        let style = assert_window_tree(cx);
        let motion = style.find(Role::Switch, MOTION).unwrap();
        assert_eq!(motion.toggled, Some(Toggled::True));
        click_control(cx, Role::Tab, "Themes");
        click_control(cx, Role::Button, "Undo the last change");
        chosen(cx, "Theme: Nullkeel Dark");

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
                    },
                    window,
                    cx,
                )
            })
        });
        assert!(matches!(bad, ControlReply::Error { .. }), "{bad:?}");
        assert_eq!(cx.read(|cx| view.read(cx).page), PageId::Sound);
    }
}
