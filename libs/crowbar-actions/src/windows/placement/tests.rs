// SPDX-License-Identifier: MIT

use super::*;
use crate::{error::ErrorKind, input::InputSettings, power::PowerSettings};
use proptest::prelude::*;
use std::{fs, os::unix::fs::PermissionsExt, sync::Mutex};

fn rect() -> Placement {
    Placement {
        x_bp: 2000,
        y_bp: 1000,
        width_bp: 6000,
        height_bp: 7500,
        apply_size: true,
    }
}

fn saved() -> WindowsSettings {
    WindowsSettings {
        global: Some(rect()),
        apps: [
            ("foot".into(), AppRule::AppDefault {}),
            (
                "org.example.Editor".into(),
                AppRule::Custom {
                    placement: Placement {
                        apply_size: false,
                        ..rect()
                    },
                },
            ),
        ]
        .into(),
        ..Default::default()
    }
}

#[derive(Default)]
struct Bridge {
    state: Mutex<WindowsSettings>,
    changes: Mutex<Vec<WindowUpdate>>,
    refuse: Option<usize>,
    block_rename: Option<PathBuf>,
}

impl FulcrumBridge for Bridge {
    fn load_input_config(&self) -> Result<InputSettings, FulcrumError> {
        unreachable!()
    }
    fn configure_input(&self, _: &InputSettings) -> Result<(), FulcrumError> {
        unreachable!()
    }
    fn load_power_config(&self) -> Result<PowerSettings, FulcrumError> {
        unreachable!()
    }
    fn configure_power(&self, _: &PowerSettings) -> Result<(), FulcrumError> {
        unreachable!()
    }
    fn load_window_placement(&self) -> Result<WindowsSettings, FulcrumError> {
        Ok(self.state.lock().unwrap().clone())
    }
    fn update_window_placement(&self, change: &WindowUpdate) -> Result<(), FulcrumError> {
        let mut changes = self.changes.lock().unwrap();
        changes.push(change.clone());
        if self.refuse == Some(changes.len()) {
            return Err(FulcrumError::Rejected("Refused by Fulcrum.".into()));
        }
        if changes.len() == 1
            && let Some(target) = &self.block_rename
        {
            fs::create_dir(target).unwrap();
        }
        change.apply(&mut self.state.lock().unwrap());
        Ok(())
    }
}

proptest! {
    #[test]
    fn a_rule_is_valid_exactly_when_both_intervals_are_positive_and_contained(
        x in any::<u16>(), y in any::<u16>(), width in any::<u16>(), height in any::<u16>(), apply_size in any::<bool>()
    ) {
        let value = Placement { x_bp: x, y_bp: y, width_bp: width, height_bp: height, apply_size };
        let fits = |at: u16, size: u16| (1..=10000).contains(&size) && at <= 10000 - size;
        prop_assert_eq!(value.validate().is_ok(), fits(x, width) && fits(y, height));
    }

    #[test]
    fn every_valid_interval_survives_a_round_trip_and_replay(
        (x, width) in (0u16..10000).prop_flat_map(|x| (Just(x),1..=10000-x)),
        (y, height) in (0u16..10000).prop_flat_map(|y| (Just(y),1..=10000-y)),
        apply_size in any::<bool>()
    ) {
        let p = Placement { x_bp: x, y_bp: y, width_bp: width, height_bp: height, apply_size };
        let mut expected = WindowsSettings::default();
        PlacementSetArgs::custom(None, p).update(&expected).unwrap().apply(&mut expected);
        PlacementSetArgs::custom(Some("foot".into()), p).update(&expected).unwrap().apply(&mut expected);
        prop_assert_eq!(expected.global, Some(p));
        prop_assert_eq!(expected.placement(Some("foot")), Some(p));
        let mut replayed = saved();
        for change in expected.replay() {
            let request = serde_json::to_string(&change.request()).unwrap();
            prop_assert!(request.len() < 4096);
            prop_assert_eq!(crowbar_protocol::settings_bridge::Request::read(&request), Ok(change.request()));
            change.apply(&mut replayed);
        }
        prop_assert_eq!(replayed, expected);
    }
}

#[test]
fn guide_ids_match_fulcrum_and_distinguish_whole_app_ids() {
    let ids: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../../compositor/tests/fixtures/app-ids/app-ids.json"
    ))
    .unwrap();
    assert_eq!(guide_id(None), ids["placement-guide"]);
    assert!(is_guide(&guide_id(Some("org.example.App"))));
    assert!(!is_guide(&format!("{GUIDE_ID}Other")));
}

#[test]
fn malformed_or_oversized_files_are_left_untouched_before_a_live_change() {
    let dir = tempfile::tempdir().unwrap();
    let paths = WindowsPaths::in_dir(dir.path().to_owned());
    let bridge = Bridge::default();
    for bytes in [
        vec![b' '; 65537],
        br#"{"schema_version":2}"#.to_vec(),
        br#"{"schema_version":1,"unexpected":true}"#.to_vec(),
        br#"{"schema_version":1,"apps":{"bad id":{"mode":"app_default"}}}"#.to_vec(),
        br#"{"schema_version":1,"apps":{"foot":{"mode":"custom"}}}"#.to_vec(),
        br#"{"schema_version":1,"apps":{"foot":{"mode":"app_default","apply_size":false}}}"#.to_vec(),
        br#"{"schema_version":1,"global":{"x_bp":9999,"y_bp":0,"width_bp":2,"height_bp":1}}"#.to_vec(),
    ] {
        fs::write(paths.windows_path(), &bytes).unwrap();
        assert_eq!(
            reset_with(&paths, &PlacementResetArgs::default(), &bridge)
                .unwrap_err()
                .kind,
            ErrorKind::CorruptState
        );
        assert_eq!(fs::read(paths.windows_path()).unwrap(), bytes);
    }
    assert!(bridge.changes.lock().unwrap().is_empty());
}

#[test]
fn fixed_placement_apps_cannot_save_ineffective_overrides() {
    let dir = tempfile::tempdir().unwrap();
    let paths = WindowsPaths::in_dir(dir.path().to_owned());
    let bridge = Bridge::default();
    for id in ["com.crowbaros.LeverSettings", GUIDE_ID, &guide_id(Some("foot"))] {
        let args = PlacementSetArgs::custom(Some(id.into()), rect());
        let error = set_with(&paths, &args, &bridge).unwrap_err();
        assert_eq!(error.kind, ErrorKind::InvalidInput);
        assert!(error.message.contains("own placement"));
        let mut settings = saved();
        settings.apps.insert(id.to_owned(), AppRule::AppDefault {});
        assert!(settings.validate().is_err());
    }
    assert!(!paths.windows_path().exists());
    assert!(bridge.changes.lock().unwrap().is_empty());
}

#[test]
fn a_full_store_accepts_replacements_but_refuses_extras_and_invalid_ids_before_apply() {
    let dir = tempfile::tempdir().unwrap();
    let paths = WindowsPaths::in_dir(dir.path().join("crowbaros"));
    let bridge = Bridge::default();
    for n in 0..MAX_APP_OVERRIDES {
        bridge
            .state
            .lock()
            .unwrap()
            .apps
            .insert(format!("app{n}"), AppRule::AppDefault {});
    }
    for id in ["", "a b", "a\nb", "a\"b", "a\\b", &"a".repeat(256), "extra"] {
        assert_eq!(
            set_with(&paths, &PlacementSetArgs::custom(Some(id.into()), rect()), &bridge)
                .unwrap_err()
                .kind,
            ErrorKind::InvalidInput
        );
    }
    assert!(bridge.changes.lock().unwrap().is_empty());
    let report = set_with(&paths, &PlacementSetArgs::custom(Some("app0".into()), rect()), &bridge).unwrap();
    assert!(report.live);
    assert_eq!(report.settings.apps.len(), MAX_APP_OVERRIDES);
    assert_eq!(report.settings.placement(Some("app0")), Some(rect()));
    assert_eq!(
        fs::metadata(paths.windows_path()).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(
        fs::metadata(paths.lock_path()).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(load_saved(&paths).unwrap(), Some(report.settings));
}

#[test]
fn live_refusal_keeps_the_old_file_and_removes_the_temp() {
    let dir = tempfile::tempdir().unwrap();
    let paths = WindowsPaths::in_dir(dir.path().to_owned());
    let previous = serde_json::to_vec(&saved()).unwrap();
    fs::write(paths.windows_path(), &previous).unwrap();
    let bridge = Bridge {
        refuse: Some(1),
        ..Default::default()
    };
    let error = set_with(&paths, &PlacementSetArgs::custom(None, rect()), &bridge).unwrap_err();
    assert!(error.message.contains("Refused by Fulcrum"));
    assert_eq!(fs::read(paths.windows_path()).unwrap(), previous);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
}

#[test]
fn a_failed_rename_restores_only_the_changed_scope_and_reports_a_failed_rollback() {
    for (app_id, all) in [(None, false), (Some("foot".to_owned()), false), (None, true)] {
        for refuse in [None, Some(2)] {
            let dir = tempfile::tempdir().unwrap();
            let paths = WindowsPaths::in_dir(dir.path().to_owned());
            let bridge = Bridge {
                state: Mutex::new(saved()),
                block_rename: Some(paths.windows_path()),
                refuse,
                ..Default::default()
            };
            let error = reset_with(
                &paths,
                &PlacementResetArgs {
                    app_id: app_id.clone(),
                    all,
                },
                &bridge,
            )
            .unwrap_err();
            assert_eq!(error.kind, ErrorKind::IoError);
            if refuse.is_some() {
                assert!(error.message.contains("Refused by Fulcrum"));
            } else {
                assert!(error.message.contains("restored"));
                assert_eq!(bridge.load_window_placement().unwrap(), saved());
                let changes = bridge.changes.lock().unwrap();
                if all {
                    assert_eq!(*changes, saved().replay().collect::<Vec<_>>());
                } else if let Some(id) = app_id.as_ref() {
                    assert_eq!(
                        *changes,
                        [
                            WindowUpdate::App(id.clone(), None),
                            WindowUpdate::App(id.clone(), Some(AppRule::AppDefault {}))
                        ]
                    );
                } else {
                    assert_eq!(
                        *changes,
                        [WindowUpdate::Global(None), WindowUpdate::Global(Some(rect()))]
                    );
                }
            }
        }
    }
}

#[test]
fn editing_one_rule_preserves_unrelated_rules_on_disk_and_in_fulcrum() {
    let dir = tempfile::tempdir().unwrap();
    let paths = WindowsPaths::in_dir(dir.path().to_owned());
    let persisted = saved();
    fs::write(paths.windows_path(), serde_json::to_vec(&persisted).unwrap()).unwrap();
    let bridge = Bridge::default();
    bridge
        .state
        .lock()
        .unwrap()
        .apps
        .insert("org.example.Live".into(), AppRule::AppDefault {});
    let args = PlacementResetArgs {
        app_id: Some("foot".into()),
        all: false,
    };
    let report = reset_with(&paths, &args, &bridge).unwrap();
    assert!(report.live);
    assert_eq!(report.settings, bridge.load_window_placement().unwrap());
    assert!(report.settings.apps.contains_key("org.example.Live"));
    let mut expected = persisted;
    expected.apps.remove("foot");
    assert_eq!(load_saved(&paths).unwrap().unwrap(), expected);
}
