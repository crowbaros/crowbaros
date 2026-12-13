// SPDX-License-Identifier: MIT
//! Window-tree audit and tree-driven click tests for Studio Settings (#542).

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
mod tests {
    use std::fs;
    use std::sync::{Arc, Mutex, mpsc::Sender};

    use crowbar_actions::appearance::{AppearancePaths, NoAnimations};
    use crowbar_actions::fulcrum::{FulcrumBridge, FulcrumError};
    use crowbar_actions::input::InputSettings;
    use crowbar_actions::power::PowerSettings;
    use crowbar_actions::snapshots::{Snapshot, SnapshotInventory};
    use crowbar_ui::{assert_window_tree, bind_text_input_keys, capture_window_tree};
    use gpui::{Entity, Modifiers, Role, TestAppContext, Toggled, VisualTestContext, px, size};

    use crate::Settings;
    use crate::bluetooth::{BluetoothAdapter, BluetoothBackend, BluetoothDevice, BluetoothError, BluetoothState};
    use crate::default_apps::DefaultAppsPaths;
    use crate::displays::DisplayError;
    use crate::fulcrum::FulcrumControl;
    use crate::network::{
        EthernetInterface, LinkState, NetworkBackend, NetworkError, NetworkSnapshot, WifiNetwork, WifiSecurity,
        WifiState, WifiStation,
    };
    use crate::pages::{Backends, PageId, SettingsPage};
    use crate::sound::{AudioBackend, AudioEndpoint, SoundError, SoundSnapshot};
    use crate::storage::{StorageReport, Volume};
    use crate::system_info::SystemSummary;
    use crowbar_actions::displays::{DisplayMode, OutputDraft, OutputInfo};

    struct FakeFulcrumControl;
    impl FulcrumControl for FakeFulcrumControl {
        fn fetch_outputs(&self) -> Result<Vec<OutputInfo>, DisplayError> {
            Ok(vec![
                OutputInfo {
                    name: "DP-1".into(),
                    identity: "Dell U2723QE".into(),
                    width: 1920,
                    height: 1080,
                    refresh: 60000,
                    x: 0,
                    y: 0,
                    scale: 120,
                    modes: vec![
                        DisplayMode {
                            width: 1920,
                            height: 1080,
                            refresh: 60000,
                        },
                        DisplayMode {
                            width: 2560,
                            height: 1440,
                            refresh: 60000,
                        },
                    ],
                },
                OutputInfo {
                    name: "HDMI-A-1".into(),
                    identity: "Side Display".into(),
                    width: 1920,
                    height: 1080,
                    refresh: 60000,
                    x: 1920,
                    y: 0,
                    scale: 120,
                    modes: vec![DisplayMode {
                        width: 1920,
                        height: 1080,
                        refresh: 60000,
                    }],
                },
            ])
        }

        fn apply_outputs(
            &self,
            _live: &[OutputInfo],
            _drafts: &[OutputDraft],
        ) -> Result<Vec<String>, crate::displays::PartialApply> {
            Ok(Vec::new())
        }
    }

    struct FakeSettingsBridge {
        input: Mutex<InputSettings>,
        power: Mutex<PowerSettings>,
    }

    impl FulcrumBridge for FakeSettingsBridge {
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

    struct FakeNetwork;
    impl NetworkBackend for FakeNetwork {
        fn fetch(&self) -> NetworkSnapshot {
            NetworkSnapshot {
                ethernet: vec![EthernetInterface {
                    name: "eth0".into(),
                    state: LinkState::Up,
                    addresses: vec!["192.0.2.10/24".into()],
                    mac: Some("02:00:00:00:00:01".into()),
                }],
                wifi: WifiState::Available(WifiStation {
                    device_path: "/net/connman/iwd/0/1".into(),
                    device_name: "wlan0".into(),
                    powered: true,
                    state: "connected".into(),
                    scanning: false,
                    connected_ssid: Some("StudioNet".into()),
                    addresses: vec!["192.0.2.20/24".into()],
                    networks: vec![
                        WifiNetwork {
                            path: "/net/connman/iwd/0/1/net_1".into(),
                            ssid: "StudioNet".into(),
                            security: WifiSecurity::Psk,
                            signal_dbm: Some(-48),
                            connected: true,
                            known: true,
                            known_network_path: Some("/net/connman/iwd/known/1".into()),
                        },
                        WifiNetwork {
                            path: "/net/connman/iwd/0/1/net_2".into(),
                            ssid: "CoffeeShop".into(),
                            security: WifiSecurity::Psk,
                            signal_dbm: Some(-62),
                            connected: false,
                            known: false,
                            known_network_path: None,
                        },
                    ],
                }),
            }
        }

        fn scan(&self, _: &str) -> Result<(), NetworkError> {
            Ok(())
        }

        fn connect(&self, _: &str, _: Option<String>) -> Result<(), NetworkError> {
            Ok(())
        }

        fn disconnect(&self, _: &str) -> Result<(), NetworkError> {
            Ok(())
        }

        fn forget(&self, _: &str) -> Result<(), NetworkError> {
            Ok(())
        }
    }

    struct FakeBluetooth;
    impl BluetoothBackend for FakeBluetooth {
        fn fetch(&self) -> BluetoothState {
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

    struct FakeAudio;
    impl AudioBackend for FakeAudio {
        fn fetch(&self) -> Result<SoundSnapshot, SoundError> {
            Ok(SoundSnapshot {
                sinks: vec![
                    AudioEndpoint {
                        id: 1,
                        name: "Speakers".into(),
                        volume: 0.75,
                        muted: false,
                        is_default: true,
                    },
                    AudioEndpoint {
                        id: 2,
                        name: "HDMI Output".into(),
                        volume: 1.25,
                        muted: true,
                        is_default: false,
                    },
                ],
                sources: vec![AudioEndpoint {
                    id: 3,
                    name: "USB Mic".into(),
                    volume: 0.60,
                    muted: false,
                    is_default: true,
                }],
            })
        }

        fn set_default(&self, _: u32) -> Result<(), SoundError> {
            Ok(())
        }

        fn set_volume(&self, _: u32, _: f32) -> Result<(), SoundError> {
            Ok(())
        }

        fn set_mute(&self, _: u32, _: bool) -> Result<(), SoundError> {
            Ok(())
        }

        fn spawn_watcher(&self, _tx: Sender<SoundSnapshot>) {}
    }

    fn fake_backends(root: &tempfile::TempDir) -> (AppearancePaths, Backends) {
        let config_dir = root.path().join("config");
        let apps_dir = root.path().join("applications");
        fs::create_dir_all(&config_dir).unwrap();
        fs::create_dir_all(&apps_dir).unwrap();
        fs::write(
        apps_dir.join("firefox.desktop"),
        "[Desktop Entry]\nName=Firefox\nMimeType=x-scheme-handler/http;x-scheme-handler/https;\nCategories=WebBrowser;\n",
    )
    .unwrap();

        let paths = AppearancePaths::in_dir(config_dir.clone(), root.path().join("themes"));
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
            fulcrum: Arc::new(FakeFulcrumControl),
            settings_bridge: Arc::new(FakeSettingsBridge {
                input: Mutex::new(InputSettings::default()),
                power: Mutex::new(PowerSettings::default()),
            }),
            network: Arc::new(FakeNetwork),
            bluetooth: Arc::new(FakeBluetooth),
            audio: Arc::new(FakeAudio),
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
            default_apps_paths: DefaultAppsPaths {
                user_mimeapps: Some(config_dir.join("mimeapps.list")),
                system_mimeapps: config_dir.join("system-mimeapps.list"),
                desktop_dirs: vec![apps_dir],
            },
        };
        (paths, backends)
    }

    fn click_control(cx: &mut VisualTestContext, role: Role, name: &str) {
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
                    assert!(page.state.toggle_studio());
                    assert_eq!(page.active_palette().canvas, 0x1a1b26);
                    if !reload {
                        assert!(page.refresh(cx));
                        assert!(!page.can_refresh());
                        assert!(!page.can_primary());
                        assert!(!page.blocks_close());
                        assert!(!page.state.toggle_studio());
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
        assert!(report.find(Role::TabList, "Settings pages").is_some());
        assert_eq!(
            report.find(Role::Tab, "Appearance").and_then(|n| n.selected),
            Some(true)
        );
        assert_eq!(
            report.find(Role::RadioButton, "Theme: Dark").and_then(|n| n.toggled),
            Some(Toggled::True)
        );
        assert_eq!(
            report.find(Role::Switch, "Studio Mode").and_then(|n| n.toggled),
            Some(Toggled::False)
        );
        assert!(report.find(Role::Button, "Undo").unwrap().disabled);
        assert!(report.find(Role::Button, "Save changes").unwrap().disabled);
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

        click_control(cx, Role::RadioButton, "Theme: Light");
        click_control(cx, Role::Switch, "Studio Mode");
        let after_edit = assert_window_tree(cx);
        assert_eq!(
            after_edit
                .find(Role::RadioButton, "Theme: Light")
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
        assert!(confirm.find(Role::Button, "Keep editing").is_some());
        assert!(confirm.find(Role::Button, "Discard & close").is_some());
        click_control(cx, Role::Button, "Keep editing");
        click_control(cx, Role::Button, "Undo");
        let reverted = assert_window_tree(cx);
        assert_eq!(
            reverted.find(Role::RadioButton, "Theme: Dark").and_then(|n| n.toggled),
            Some(Toggled::True)
        );
        assert!(reverted.find(Role::Button, "Undo").unwrap().disabled);

        click_control(cx, Role::Tab, "Displays");
        assert_eq!(cx.read(|cx| view.read(cx).page), PageId::Displays);
        let displays = assert_window_tree(cx);
        assert_eq!(
            displays.find(Role::Tab, "Displays").and_then(|n| n.selected),
            Some(true)
        );
        assert!(displays.find(Role::RadioButton, "Display DP-1").is_some());
        assert!(displays.find(Role::RadioButton, "Display HDMI-A-1").is_some());
        assert!(displays.find(Role::Button, "Place DP-1 left of HDMI-A-1").is_some());
        assert!(displays.find(Role::RadioButton, "Scale 150%").is_some());
        assert!(displays.find(Role::RadioButton, "1920 × 1080 @ 60 Hz").is_some());
        click_control(cx, Role::RadioButton, "Scale 150%");
        let displays_dirty = assert_window_tree(cx);
        assert_eq!(
            displays_dirty
                .find(Role::RadioButton, "Scale 150%")
                .and_then(|n| n.toggled),
            Some(Toggled::True)
        );
        assert!(!displays_dirty.find(Role::Button, "Apply changes").unwrap().disabled);
        click_control(cx, Role::Button, "Undo");

        click_control(cx, Role::Tab, "Network");
        let network = assert_window_tree(cx);
        assert!(network.find(Role::Button, "Disconnect Wi-Fi").is_some());
        assert!(network.find(Role::Button, "Scan").is_some());
        assert!(network.find(Role::Button, "Forget StudioNet").is_some());
        assert!(network.find(Role::Button, "Connect to CoffeeShop").is_some());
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
        assert!(prompt.find(Role::Button, "Connect to CoffeeShop").is_some());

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
        assert!(sound.find(Role::Button, "Decrease Speakers volume").is_some());
        assert!(sound.find(Role::Button, "Increase Speakers volume").is_some());
        assert_eq!(
            sound.find(Role::Button, "Mute Speakers").and_then(|n| n.toggled),
            Some(Toggled::False)
        );
        assert!(sound.find(Role::Button, "Set HDMI Output as default").is_some());
        assert_eq!(
            sound.find(Role::Button, "Mute HDMI Output").and_then(|n| n.toggled),
            Some(Toggled::True)
        );

        click_control(cx, Role::Tab, "Bluetooth");
        let bt = assert_window_tree(cx);
        assert_eq!(
            bt.find(Role::Switch, "Bluetooth power").and_then(|n| n.toggled),
            Some(Toggled::True)
        );
        assert!(bt.find(Role::Button, "Forget Studio Headphones").is_some());
        assert!(bt.find(Role::Button, "Connect to Studio Headphones").is_some());
        assert!(bt.find(Role::Button, "Pair with Desk Mouse").is_some());

        click_control(cx, Role::Tab, "Input");
        let input = assert_window_tree(cx);
        assert!(input.find(Role::RadioButton, "Keyboard layout: English (US)").is_some());
        assert!(input.find(Role::Switch, "Natural scrolling").is_some());

        click_control(cx, Role::Tab, "Power");
        let power = assert_window_tree(cx);
        assert!(
            power
                .find(Role::RadioButton, "Automatic screen lock: 5 minutes")
                .is_some()
        );
        assert!(power.find(Role::RadioButton, "Automatic suspend: Never").is_some());

        click_control(cx, Role::Tab, "Default Apps");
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
}
