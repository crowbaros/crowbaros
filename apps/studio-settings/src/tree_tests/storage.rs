use super::compact::{focused, resize, visible};
use super::tests::{click_control, fake_backends, keypress};
use crate::Settings;
use crate::storage::{Action, Inventory, StorageReport, Volume};
use crowbar_actions::snapshots::Snapshot;
use crowbar_actions::time_format::TimeFormat;
use crowbar_ui::{assert_window_tree, bind_text_input_keys, capture_window_tree};
use gpui::{Entity, Modifiers, MouseButton, Role, TestAppContext, VisualTestContext, px};
use std::sync::{Arc, Mutex};

const LONG_MOUNT: &str = "/media/VolumeWithAVeryLongNameAndNoWordBreaksForTesting";
const LONG_LABEL: &str = "before-the-upgrade-with-a-long-snapshot-name";
const DATE: &str = "2026-12-04 12:00:00 +0000";
const MADE: &str = "Dec 4, 2026 · 12:00:00 PM +00:00";

fn volume(target: &str, available: Option<u64>, total: Option<u64>) -> Volume {
    serde_json::from_value(serde_json::json!({
        "target": target,
        "fstype": "ext4",
        "fsroot": "/",
        "avail": available,
        "size": total
    }))
    .unwrap()
}

pub(super) fn open<'a>(
    app: &'a mut TestAppContext,
    dir: &tempfile::TempDir,
    setup: impl Fn(&mut StorageReport) + Send + Sync + 'static,
) -> (Entity<Settings>, &'a mut VisualTestContext) {
    let (paths, mut backends) = fake_backends(dir);
    let collect = backends.collect_storage;
    backends.collect_storage = Arc::new(move || {
        let mut report = collect()?;
        setup(&mut report);
        Ok(report)
    });
    app.update(crate::bind_settings_keys);
    app.update(bind_text_input_keys);
    let (view, cx) = app.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "Storage");
    (view, cx)
}

#[gpui::test]
fn an_open_page_shows_when_snapshots_were_made_in_the_persons_format(app: &mut TestAppContext) {
    const SHOWN: [(&str, [&str; 2]); 3] = [
        (
            "2026-12-04 15:05:09 -0500",
            ["Dec 4, 2026 · 3:05:09 PM -05:00", "Dec 4, 2026 · 15:05:09 -05:00"],
        ),
        (
            "2026-12-04 00:30:00 +0530",
            ["Dec 4, 2026 · 12:30:00 AM +05:30", "Dec 4, 2026 · 00:30:00 +05:30"],
        ),
        ("2026-12-06 00:00", ["2026-12-06 00:00"; 2]),
    ];
    let dir = tempfile::tempdir().unwrap();
    let (updates, heard) = async_channel::bounded(1);
    app.update(|cx| crowbar_ui::time_format::install((), heard, cx));
    let (_, cx) = open(app, &dir, |report| {
        report.inventory.as_mut().unwrap().snapshots = SHOWN
            .iter()
            .enumerate()
            .map(|(index, (created, _))| Snapshot {
                label: format!("made-{index}"),
                created: (*created).into(),
                exclusive_bytes: None,
            })
            .collect();
    });
    for (column, format) in [TimeFormat::TwelveHour, TimeFormat::TwentyFourHour]
        .into_iter()
        .enumerate()
    {
        updates.force_send(format).unwrap();
        cx.run_until_parked();
        let tree = capture_window_tree(cx).unwrap();
        for (index, (_, shown)) in SHOWN.iter().enumerate() {
            let label = format!("Snapshot made-{index}");
            let (_, row) = tree
                .nodes
                .iter()
                .find(|(_, node)| node.label() == Some(label.as_str()))
                .unwrap();
            let expected = format!("Created {} · Exclusive size unknown", shown[column]);
            assert_eq!(row.description(), Some(expected.as_str()));
        }
    }
}

fn long_report(report: &mut StorageReport) {
    report.volumes.insert(0, volume(LONG_MOUNT, Some(8192), None));
    let snapshot = &mut report.inventory.as_mut().unwrap().snapshots[0];
    snapshot.label = LONG_LABEL.into();
    snapshot.created = DATE.into();
}

#[test]
fn the_root_space_comes_first_and_the_mounts_and_snapshots_fit_the_page() {
    let platform = gpui_platform::current_platform(true);
    let mut app = TestAppContext::build_with_text_system(gpui::TestDispatcher::new(0), None, platform.text_system());
    app.update(crowbar_ui::load_fonts);
    let dir = tempfile::tempdir().unwrap();
    let (view, cx) = open(&mut app, &dir, long_report);
    let scroll = cx.read(|cx| view.read(cx).navigation.content.clone());
    for (width, height) in [
        (209., 129.),
        (213., 133.),
        (284., 160.),
        (356., 230.),
        (455., 312.),
        (456., 330.),
        (640., 400.),
        (704., 480.),
        (980., 720.),
    ] {
        resize(cx, width, height);
        keypress(cx, "home");
        let area = scroll.bounds();
        let root = cx.debug_bounds("/").expect("root volume");
        assert!(
            root.top() >= area.top() && root.bottom() <= area.bottom(),
            "{width}: {root:?} in {area:?}"
        );
        for label in [LONG_MOUNT, "Snapshot layout", "Snapshot form", LONG_LABEL, DATE] {
            let bounds = cx.debug_bounds(label).unwrap_or_else(|| panic!("missing {label}"));
            assert!(
                bounds.left() >= area.left() && bounds.right() <= area.right() - px(16.),
                "{label} at {width}: {bounds:?} in {area:?}"
            );
            assert!(bounds.top() >= root.bottom(), "{label} before root");
            if width < 284. && (label == LONG_LABEL || label == LONG_MOUNT) {
                assert!(bounds.size.height > px(17.), "{label} should wrap at {width}");
            }
        }
        let name = cx.debug_bounds("Snapshot input").unwrap();
        let create = cx.debug_bounds("Create snapshot").unwrap();
        assert!(name.size.width >= px(156.), "{width}: {name:?}");
        if width < 356. {
            assert!(name.bottom() <= create.top());
        }
        keypress(cx, "end");
        visible(cx, Role::Button, &format!("Restore snapshot {LONG_LABEL}"));
    }
}

#[gpui::test]
fn space_and_snapshot_details_keep_the_units_labels_and_unknown_values(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_, cx) = open(cx, &dir, |report| {
        long_report(report);
        report.volumes.push(volume("/backup", None, Some(1 << 30)));
        report.volumes.push(volume("/archive", None, None));
        let list = &mut report.inventory.as_mut().unwrap().snapshots;
        let mut second = list[0].clone();
        second.label = "after".into();
        second.exclusive_bytes = None;
        list.push(second);
    });
    let names = [
        ("Volume /", "btrfs · 18.6 GiB available · 29.8 GiB total"),
        (
            &*format!("Volume {LONG_MOUNT}"),
            "ext4 · 8 KiB available · Total size unknown",
        ),
        ("Volume /backup", "ext4 · Available space unknown · 1.0 GiB total"),
        ("Volume /archive", "ext4 · Available space unknown · Total size unknown"),
        (
            &*format!("Snapshot {LONG_LABEL}"),
            &*format!("Created {MADE} · Exclusive size 4 KiB"),
        ),
        ("Snapshot after", &*format!("Created {MADE} · Exclusive size unknown")),
    ];
    for width in [980., 213.] {
        resize(cx, width, 440.);
        let tree = assert_window_tree(cx);
        let raw = capture_window_tree(cx).unwrap();
        for (name, description) in names {
            let group = tree.find(Role::Group, name).unwrap_or_else(|| panic!("missing {name}"));
            let node = raw.nodes.iter().find(|(id, _)| *id == group.id).unwrap();
            assert_eq!(node.1.description(), Some(description), "{name}");
        }
    }
}

#[gpui::test]
fn a_pending_restore_names_the_snapshot_and_disables_changes(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_, cx) = open(cx, &dir, |report| {
        long_report(report);
        report.inventory.as_mut().unwrap().pending = Some(LONG_LABEL.into());
    });
    for width in [980., 213.] {
        resize(cx, width, 440.);
        let tree = assert_window_tree(cx);
        let pending = format!("Restore {LONG_LABEL} at next boot");
        assert!(tree.find(Role::Status, &pending).is_some());
        for (role, name) in [
            (Role::TextInput, "Snapshot name"),
            (Role::Button, "Create snapshot…"),
            (Role::Button, &format!("Restore snapshot {LONG_LABEL}")),
        ] {
            assert!(tree.find(role, name).unwrap().disabled, "{name}");
        }
        if width < 704. {
            visible(cx, Role::Status, "Restore pending");
        }
    }
}

#[gpui::test]
fn empty_and_unavailable_storage_have_distinct_messages(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_, cx) = open(cx, &dir, |report| {
        report.volumes.clear();
        report.inventory = Err("Snapshot inventory is unavailable.".into());
    });
    resize(cx, 213., 133.);
    visible(cx, Role::Status, "No mounted volumes found.");
    keypress(cx, "end");
    visible(cx, Role::Status, "Snapshot inventory is unavailable.");
    let tree = assert_window_tree(cx);
    assert!(tree.find(Role::TextInput, "Snapshot name").is_none());
    assert!(tree.find(Role::Button, "Create snapshot…").is_none());
    keypress(cx, "tab");
    keypress(cx, "tab");
    focused(cx, Role::Button, "Refresh");
    keypress(cx, "f5");
    focused(cx, Role::Button, "Refresh");
}

#[gpui::test]
fn tab_and_reverse_tab_keep_the_focused_snapshot_control_above_the_footer(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, cx) = open(cx, &dir, long_report);
    let scroll = cx.read(|cx| view.read(cx).navigation.content.clone());
    for (width, height) in [(209., 129.), (213., 133.), (316., 94.), (640., 222.), (704., 480.)] {
        resize(cx, width, height);
        let area = scroll.bounds();
        if height < 196. {
            keypress(cx, "tab");
            focused(cx, Role::Button, "Full screen");
        }
        for (key, role, name, selector) in [
            ("tab", Role::TextInput, "Snapshot name", "Snapshot input"),
            ("tab", Role::Button, "Create snapshot…", "Create snapshot"),
            ("tab", Role::Button, &*format!("Restore snapshot {LONG_LABEL}"), ""),
            ("shift-tab", Role::Button, "Create snapshot…", "Create snapshot"),
            ("shift-tab", Role::TextInput, "Snapshot name", "Snapshot input"),
        ] {
            keypress(cx, key);
            focused(cx, role, name);
            if selector.is_empty() {
                continue;
            }
            let control = cx.debug_bounds(selector).unwrap();
            assert!(
                control.top() >= area.top() && control.bottom() <= area.bottom(),
                "{width} {key} {name}: {control:?} in {area:?}"
            );
            let form = cx.debug_bounds("Snapshot form").unwrap();
            if area.size.height >= px(67.) {
                assert!(
                    form.top() >= area.top() && form.bottom() <= area.bottom(),
                    "{width} {key} {name}: {form:?} in {area:?}"
                );
            }
        }
        keypress(cx, "shift-tab");
        if height < 196. {
            keypress(cx, "shift-tab");
        }
    }
}

#[gpui::test]
fn a_focused_restore_identifies_its_snapshot_in_a_short_window(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, cx) = open(cx, &dir, long_report);
    let scroll = cx.read(|cx| view.read(cx).navigation.content.clone());
    resize(cx, 213., 133.);
    for _ in 0..3 {
        keypress(cx, "tab");
    }
    for key in ["tab", "shift-tab"] {
        keypress(cx, key);
        focused(cx, Role::Button, &format!("Restore snapshot {LONG_LABEL}"));
        let label = cx.debug_bounds(LONG_LABEL).unwrap();
        if label.top() < scroll.bounds().top() {
            visible(cx, Role::Status, LONG_LABEL);
        }
        keypress(cx, "tab");
        focused(cx, Role::Button, "Refresh");
    }
}

struct Snapshots {
    inventory: Inventory,
    requests: Vec<String>,
    refuse: bool,
    read_error: Option<String>,
}

fn actions<'a>(
    app: &'a mut TestAppContext,
    dir: &tempfile::TempDir,
) -> (Arc<Mutex<Snapshots>>, Entity<Settings>, &'a mut VisualTestContext) {
    let (paths, mut backends) = fake_backends(dir);
    let collect = backends.collect_storage;
    let data = Arc::new(Mutex::new(Snapshots {
        inventory: collect().unwrap().inventory.unwrap(),
        requests: Vec::new(),
        refuse: false,
        read_error: None,
    }));
    let read = data.clone();
    backends.collect_storage = Arc::new(move || {
        let mut report = collect()?;
        let mut data = read.lock().unwrap();
        if let Some(error) = data.read_error.take() {
            return Err(error);
        }
        report.inventory = Ok(data.inventory.clone());
        Ok(report)
    });
    let write = data.clone();
    backends.snapshot_action = Arc::new(move |action, name| {
        let mut data = write.lock().unwrap();
        let request = match action {
            Action::Create => format!("create {name}"),
            Action::Rollback => format!("restore {name}"),
        };
        data.requests.push(request);
        if std::mem::take(&mut data.refuse) {
            return Err("Cancelled.".into());
        }
        match action {
            Action::Create => data.inventory.snapshots.insert(
                0,
                Snapshot {
                    label: name.into(),
                    created: DATE.into(),
                    exclusive_bytes: None,
                },
            ),
            Action::Rollback => data.inventory.pending = Some(name.into()),
        }
        Ok(())
    });
    app.update(crate::bind_settings_keys);
    app.update(bind_text_input_keys);
    let (view, cx) = app.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "Storage");
    (data, view, cx)
}

fn field(cx: &mut VisualTestContext) -> String {
    assert_window_tree(cx)
        .find(Role::TextInput, "Snapshot name")
        .unwrap()
        .value
        .clone()
        .unwrap_or_default()
}

#[gpui::test]
fn create_by_keyboard_and_restore_by_pointer_request_each_change_once(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (data, _, cx) = actions(cx, &dir);
    resize(cx, 213., 133.);
    keypress(cx, "tab");
    keypress(cx, "tab");
    focused(cx, Role::TextInput, "Snapshot name");
    cx.simulate_input("before_update");
    keypress(cx, "tab");
    focused(cx, Role::Button, "Create snapshot…");
    keypress(cx, "enter");
    assert_eq!(data.lock().unwrap().requests, ["create before_update"]);
    assert_eq!(field(cx), "");
    visible(cx, Role::Status, "Snapshot created");
    keypress(cx, "tab");
    let restore = "Restore snapshot before_update";
    focused(cx, Role::Button, restore);
    click_control(cx, Role::Button, restore);
    assert_eq!(
        data.lock().unwrap().requests,
        ["create before_update", "restore before_update"]
    );
    visible(cx, Role::Status, "Restore pending");
    let tree = assert_window_tree(cx);
    assert!(tree.find(Role::Status, "Restore before_update at next boot").is_some());
    assert!(tree.find(Role::Button, restore).unwrap().disabled);
    focused(cx, Role::Button, "Refresh");
    resize(cx, 980., 720.);
    click_control(cx, Role::Button, restore);
    keypress(cx, "space");
    assert_eq!(data.lock().unwrap().requests.len(), 2);
}

#[gpui::test]
fn invalid_or_duplicate_names_stay_local_and_cancelling_the_ask_keeps_the_name(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (data, _, cx) = actions(cx, &dir);
    for name in ["before upgrade", "pre-upgrade", "before"] {
        click_control(cx, Role::TextInput, "Snapshot name");
        keypress(cx, "ctrl-a");
        cx.simulate_input(name);
        data.lock().unwrap().refuse = true;
        click_control(cx, Role::Button, "Create snapshot…");
        assert_eq!(field(cx), name);
        if name != "before" {
            assert!(data.lock().unwrap().requests.is_empty());
        }
    }
    assert_eq!(data.lock().unwrap().requests, ["create before"]);
    resize(cx, 640., 360.);
    click_control(cx, Role::Button, "Error details");
    visible(cx, Role::Alert, "Cancelled.");
    keypress(cx, "escape");
    resize(cx, 980., 720.);
    click_control(cx, Role::Button, "Create snapshot…");
    assert_eq!(data.lock().unwrap().requests, ["create before", "create before"]);
    assert_eq!(field(cx), "");
    visible(cx, Role::Button, "Restore snapshot before");
}

#[gpui::test]
fn a_pressed_restore_does_not_transfer_to_a_new_snapshot_with_the_same_label(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (data, _, cx) = actions(cx, &dir);
    let tree = assert_window_tree(cx);
    let restore = tree.find(Role::Button, "Restore snapshot pre-upgrade").unwrap();
    let position = restore
        .center_logical(cx.update(|window, _| window.scale_factor()))
        .unwrap();
    cx.simulate_mouse_move(position, None, Modifiers::none());
    cx.simulate_mouse_down(position, MouseButton::Left, Modifiers::none());
    data.lock().unwrap().inventory.snapshots[0].created = DATE.into();
    keypress(cx, "f5");
    cx.simulate_mouse_up(position, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    focused(cx, Role::Button, "Refresh");
    assert!(data.lock().unwrap().requests.is_empty());
    keypress(cx, "shift-tab");
    focused(cx, Role::Button, "Restore snapshot pre-upgrade");
    keypress(cx, "space");
    assert_eq!(data.lock().unwrap().requests, ["restore pre-upgrade"]);
}

#[gpui::test]
fn the_pending_restore_stays_clear_when_the_reread_fails(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (data, _, cx) = actions(cx, &dir);
    data.lock().unwrap().read_error = Some("Could not read mounted volumes.".into());
    click_control(cx, Role::Button, "Restore snapshot pre-upgrade");
    assert_eq!(data.lock().unwrap().requests, ["restore pre-upgrade"]);
    let tree = assert_window_tree(cx);
    assert!(tree.find(Role::Status, "Restore pre-upgrade at next boot").is_some());
    assert!(tree.find(Role::Button, "Create snapshot…").unwrap().disabled);
    assert!(
        tree.find(Role::Button, "Restore snapshot pre-upgrade")
            .unwrap()
            .disabled
    );
    resize(cx, 213., 133.);
    click_control(cx, Role::Button, "Error details");
    let report = "Restore pre-upgrade at next boot\nCould not read mounted volumes.";
    visible(cx, Role::Alert, report);
    data.lock().unwrap().read_error = Some("Could not read mounted volumes.".into());
    keypress(cx, "f5");
    click_control(cx, Role::Button, "Error details");
    visible(cx, Role::Alert, report);
    keypress(cx, "f5");
    visible(cx, Role::Status, "Restore pending");
    assert_eq!(data.lock().unwrap().requests.len(), 1);
}

#[gpui::test]
fn an_empty_inventory_explains_the_snapshot_scope_and_keeps_creation_available(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_, cx) = open(cx, &dir, |report| {
        report.inventory.as_mut().unwrap().snapshots.clear();
        report.volumes.push(volume("/home", Some(1 << 30), Some(2 << 30)));
        report.volumes.push(volume("/var/log", Some(1024), Some(1 << 20)));
    });
    let tree = assert_window_tree(cx);
    let group = tree.find(Role::Group, "System snapshots").expect("snapshot scope");
    let raw = capture_window_tree(cx).unwrap();
    let (_, node) = raw.nodes.iter().find(|(id, _)| *id == group.id).unwrap();
    assert_eq!(
        node.description(),
        Some("Btrfs subvolume ID 256 · root /@. Snapshots exclude /home.")
    );
    visible(cx, Role::Status, "No system snapshots yet.");
    assert!(!tree.find(Role::Button, "Create snapshot…").unwrap().disabled);
    assert!(!tree.controls.iter().any(|c| c.name.starts_with("Restore snapshot ")));
    resize(cx, 209., 129.);
    visible(cx, Role::Status, "3 mounted volumes");
    keypress(cx, "end");
    visible(cx, Role::Status, "No system snapshots yet.");
    visible(cx, Role::Button, "Create snapshot…");
}

#[gpui::test]
fn reading_a_missing_inventory_keeps_a_known_pending_restore_until_a_fresh_read(cx: &mut TestAppContext) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let dir = tempfile::tempdir().unwrap();
    let reads = AtomicUsize::new(0);
    let (_, cx) = open(cx, &dir, move |report| match reads.fetch_add(1, Ordering::SeqCst) {
        0 => report.inventory.as_mut().unwrap().pending = Some("pre-upgrade".into()),
        1 => report.inventory = Err("Snapshot inventory is unavailable.".into()),
        _ => (),
    });
    resize(cx, 213., 133.);
    for _ in 0..2 {
        visible(cx, Role::Status, "Restore pending");
        let tree = assert_window_tree(cx);
        assert!(tree.find(Role::Status, "Restore pre-upgrade at next boot").is_some());
        keypress(cx, "f5");
    }
    let tree = assert_window_tree(cx);
    assert!(tree.find(Role::Status, "Restore pending").is_none());
    assert!(!tree.find(Role::Button, "Create snapshot…").unwrap().disabled);
    keypress(cx, "ctrl-l");
    keypress(cx, "escape");
    keypress(cx, "tab");
    focused(cx, Role::Button, "Full screen");
    keypress(cx, "tab");
    focused(cx, Role::TextInput, "Snapshot name");
}

#[test]
fn a_short_window_has_room_for_the_common_snapshot_layout_and_scope_together() {
    let platform = gpui_platform::current_platform(true);
    let mut app = TestAppContext::build_with_text_system(gpui::TestDispatcher::new(0), None, platform.text_system());
    app.update(crowbar_ui::load_fonts);
    let dir = tempfile::tempdir().unwrap();
    let (view, cx) = open(&mut app, &dir, |report| {
        report.volumes[0] = serde_json::from_value(serde_json::json!({
            "target": "/",
            "fstype": "btrfs",
            "fsroot": "/",
            "fs-options": "rw,subvolid=5"
        }))
        .unwrap();
    });
    let scroll = cx.read(|cx| view.read(cx).navigation.content.clone());
    for (width, height) in [(209., 129.), (213., 133.)] {
        resize(cx, width, height);
        let details = cx.debug_bounds("Snapshot layout").unwrap();
        let viewport = scroll.bounds();
        assert!(
            details.size.height <= viewport.size.height,
            "{details:?} in {viewport:?}"
        );
    }
}

#[gpui::test]
fn tab_skips_the_disabled_snapshot_form_while_a_restore_is_pending(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_, cx) = open(cx, &dir, |report| {
        report.inventory.as_mut().unwrap().pending = Some("pre-upgrade".into());
    });
    resize(cx, 213., 133.);
    keypress(cx, "tab");
    focused(cx, Role::Button, "Full screen");
    keypress(cx, "tab");
    focused(cx, Role::Button, "Refresh");
    keypress(cx, "shift-tab");
    focused(cx, Role::Button, "Full screen");
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "Storage");
    focused(cx, Role::Tab, "Storage");
    click_control(cx, Role::TextInput, "Snapshot name");
    focused(cx, Role::Tab, "Storage");
    click_control(cx, Role::Button, "Refresh");
    click_control(cx, Role::TextInput, "Snapshot name");
    focused(cx, Role::Button, "Refresh");
}

#[gpui::test]
fn a_created_snapshot_is_named_in_the_compact_error_when_the_reread_fails(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (data, _, cx) = actions(cx, &dir);
    resize(cx, 213., 133.);
    keypress(cx, "tab");
    keypress(cx, "tab");
    cx.simulate_input("before_update");
    keypress(cx, "tab");
    data.lock().unwrap().read_error = Some("Could not read mounted volumes.".into());
    keypress(cx, "enter");
    assert_eq!(field(cx), "");
    click_control(cx, Role::Button, "Error details");
    visible(
        cx,
        Role::Alert,
        "Created 'before_update'.\nCould not read mounted volumes.",
    );
    keypress(cx, "f5");
    keypress(cx, "end");
    assert!(
        assert_window_tree(cx)
            .find(Role::Button, "Restore snapshot before_update")
            .is_some()
    );
    assert_eq!(data.lock().unwrap().requests, ["create before_update"]);
}

#[gpui::test]
fn a_new_validation_error_does_not_repeat_the_last_snapshot_success(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (data, _, cx) = actions(cx, &dir);
    click_control(cx, Role::TextInput, "Snapshot name");
    cx.simulate_input("before");
    click_control(cx, Role::Button, "Create snapshot…");
    click_control(cx, Role::TextInput, "Snapshot name");
    cx.simulate_input("before");
    click_control(cx, Role::Button, "Create snapshot…");
    assert_eq!(data.lock().unwrap().requests, ["create before"]);
    resize(cx, 640., 360.);
    click_control(cx, Role::Button, "Error details");
    visible(cx, Role::Alert, "A snapshot already has this name.");
}

fn visible_target(view: &Entity<Settings>, cx: &mut VisualTestContext, label: &'static str) {
    let scroll = cx.read(|cx| view.read(cx).navigation.content.clone());
    let area = scroll.bounds();
    let name = cx.debug_bounds(label).expect("snapshot name");
    let action = format!("Restore snapshot {label}");
    focused(cx, Role::Button, &action);
    let restore = cx.debug_bounds("Focused restore").expect("restore button");
    assert!(
        name.top() >= area.top() && name.bottom() <= area.bottom(),
        "{label} at {name:?} outside {area:?}"
    );
    assert!(
        restore.top() >= area.top() && restore.bottom() <= area.bottom(),
        "{restore:?} outside {area:?}"
    );
}

#[gpui::test]
fn a_name_error_and_a_cancelled_restore_leave_the_target_visible(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (data, view, cx) = actions(cx, &dir);
    resize(cx, 213., 133.);
    for _ in 0..3 {
        keypress(cx, "tab");
    }
    focused(cx, Role::Button, "Create snapshot…");
    keypress(cx, "enter");
    keypress(cx, "tab");
    visible(cx, Role::Button, "Error details");
    visible_target(&view, cx, "pre-upgrade");
    data.lock().unwrap().refuse = true;
    keypress(cx, "enter");
    assert_eq!(data.lock().unwrap().requests, ["restore pre-upgrade"]);
    visible(cx, Role::Button, "Error details");
    visible_target(&view, cx, "pre-upgrade");
    click_control(cx, Role::Button, "Error details");
    visible(cx, Role::Alert, "Cancelled.");
}

#[test]
fn switching_between_similar_snapshot_names_reveals_the_whole_target() {
    let platform = gpui_platform::current_platform(true);
    let mut app = TestAppContext::build_with_text_system(gpui::TestDispatcher::new(0), None, platform.text_system());
    app.update(crowbar_ui::load_fonts);
    let dir = tempfile::tempdir().unwrap();
    let first = "WWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWW1";
    let second = "WWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWW2";
    let third = "before-an-update-with-many-long-words-and-a-date";
    let names = [first, second, third];
    let (view, cx) = open(&mut app, &dir, move |report| {
        let snapshots = &mut report.inventory.as_mut().unwrap().snapshots;
        let base = snapshots[0].clone();
        *snapshots = names
            .into_iter()
            .map(|label| Snapshot {
                label: label.into(),
                ..base.clone()
            })
            .collect();
    });
    for (width, height) in [(209., 129.), (213., 133.), (355., 133.), (356., 133.), (640., 133.)] {
        resize(cx, width, height);
        click_control(cx, Role::Button, "Refresh");
        focused(cx, Role::Button, "Refresh");
        for label in [third, second, first] {
            keypress(cx, "shift-tab");
            visible_target(&view, cx, label);
        }
        for label in [second, third] {
            keypress(cx, "tab");
            visible_target(&view, cx, label);
        }
    }
}

#[gpui::test]
fn scrolling_a_restore_button_past_the_footer_drops_focus_before_the_title_leaves(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (data, view, cx) = actions(cx, &dir);
    data.lock().unwrap().inventory.snapshots[0].label = LONG_LABEL.into();
    resize(cx, 213., 133.);
    click_control(cx, Role::Button, "Refresh");
    keypress(cx, "shift-tab");
    visible_target(&view, cx, LONG_LABEL);
    let area = cx.read(|cx| view.read(cx).navigation.content.bounds());
    let button = assert_window_tree(cx)
        .find(Role::Button, &format!("Restore snapshot {LONG_LABEL}"))
        .unwrap()
        .center_logical(cx.update(|w, _| w.scale_factor()))
        .unwrap();
    let mut y = button.y;
    while y < area.bottom() {
        keypress(cx, "up");
        y += px(18.);
    }
    assert!(cx.debug_bounds(LONG_LABEL).unwrap().top() < area.bottom());
    focused(cx, Role::Group, "Storage settings");
    keypress(cx, "enter");
    assert!(data.lock().unwrap().requests.is_empty());
}

#[gpui::test]
fn a_one_line_viewport_distinguishes_restore_buttons_even_with_an_error(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, cx) = open(cx, &dir, |report| {
        let list = &mut report.inventory.as_mut().unwrap().snapshots;
        list[0].label = format!("{LONG_LABEL}-1");
        list.push(Snapshot {
            label: format!("{LONG_LABEL}-2"),
            ..list[0].clone()
        });
    });
    resize(cx, 213., 94.);
    for _ in 0..3 {
        keypress(cx, "tab");
    }
    focused(cx, Role::Button, "Create snapshot…");
    keypress(cx, "enter");
    let area = cx.read(|cx| view.read(cx).navigation.content.bounds());
    for (i, caption, title) in [
        (1, "Restore #1…", "#1 before-the-upgrade-with-a-long-snapshot-name-1"),
        (2, "Restore #2…", "#2 before-the-upgrade-with-a-long-snapshot-name-2"),
    ] {
        keypress(cx, "tab");
        focused(cx, Role::Button, &format!("{caption} {LONG_LABEL}-{i}"));
        visible(cx, Role::Button, "Error details");
        let button = cx.debug_bounds(caption).unwrap_or_else(|| panic!("missing {caption}"));
        assert!(button.top() >= area.top() && button.bottom() <= area.bottom());
        assert!(cx.debug_bounds(title).unwrap().bottom() <= button.top());
    }
}

#[gpui::test]
fn snapshot_names_cannot_reuse_the_layout_or_create_button_identity(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_, cx) = open(cx, &dir, |report| {
        let snapshots = &mut report.inventory.as_mut().unwrap().snapshots;
        snapshots[0].label = "layout".into();
        snapshots.push(Snapshot {
            label: "create".into(),
            ..snapshots[0].clone()
        });
    });
    for (width, height) in [(980., 720.), (213., 133.)] {
        resize(cx, width, height);
        let tree = assert_window_tree(cx);
        let mut ids = std::collections::HashSet::new();
        for (role, name) in [
            (Role::Group, "System snapshots"),
            (Role::Group, "Snapshot layout"),
            (Role::Button, "Create snapshot…"),
            (Role::Group, "Snapshot create"),
            (Role::Button, "Restore snapshot layout"),
            (Role::Button, "Restore snapshot create"),
        ] {
            let control = tree.find(role, name).unwrap_or_else(|| panic!("missing {name}"));
            assert!(ids.insert(control.id), "duplicate identifier for {name}");
        }
    }
}
