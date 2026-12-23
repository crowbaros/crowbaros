// SPDX-License-Identifier: MIT
use super::*;
use crowbar_ui::{assert_window_omits, assert_window_tree};
use gpui::{Role, TestAppContext, VisualTestContext};

fn window(cx: &mut TestAppContext) -> (Entity<Monitor>, &mut VisualTestContext) {
    cx.update(init);
    let mut monitor = None;
    let (_, win) = cx.add_window_view(|w, cx| {
        let view = cx.new(|cx| Monitor::with_poll(w, cx, Task::ready(())));
        monitor = Some(view.clone());
        Root::new(view, w, cx)
    });
    win.simulate_resize(size(px(1000.), px(920.)));
    win.run_until_parked();
    (monitor.unwrap(), win)
}

fn sample(view: &Entity<Monitor>, win: &mut VisualTestContext, result: Result<Snapshot, String>) {
    win.update(|_, cx| view.update(cx, |m, cx| m.receive(result, cx)));
    win.run_until_parked();
}

fn processes() -> Snapshot {
    let worker = Process {
        name: "worker".into(),
        pid: 99_999_999,
        uid: person_uid(),
        user: "example".into(),
        cpu: Some(12.),
        rss: 1024,
        state: "S".into(),
        start: 1,
        ticks: 12,
    };
    Snapshot {
        processes: vec![
            Process {
                pid: 99_999_998,
                uid: 0,
                user: "system".into(),
                cpu: Some(1.),
                ..worker.clone()
            },
            worker,
        ],
        ..Default::default()
    }
}

const OWN: &str = "worker (99999999) · example · CPU 12.0% · Memory 1.0 KiB · State S";
const FOREIGN: &str = "worker (99999998) · system · CPU 1.0% · Memory 1.0 KiB · State S";

#[gpui::test]
fn overview_names_the_charts_and_current_values_even_between_samples(cx: &mut TestAppContext) {
    let (view, win) = window(cx);
    let loading = assert_window_tree(win);
    assert_eq!(loading.window_title.as_deref(), Some("Monitor"));
    loading.assert_visible(Role::Status, "Reading system metrics…");
    for page in ["Overview", "Processes", "Services & Storage"] {
        assert_eq!(
            loading.assert_visible(Role::Button, page).selected,
            Some(page == "Overview")
        );
    }
    sample(
        &view,
        win,
        Ok(Snapshot {
            cpu: BTreeMap::from([("cpu".into(), Some(25.)), ("cpu0".into(), None)]),
            memory: Memory {
                used: 1024,
                total: 2048,
                ..Default::default()
            },
            net_read: Some(42.),
            ..Default::default()
        }),
    );
    let tree = assert_window_tree(win);
    for chart in [
        "CPU · all cores 25.0%",
        "cpu0 Unavailable",
        "Memory 1.0 KiB / 2.0 KiB",
        "Swap Not configured",
        "Disk read Waiting for samples",
        "Disk write Waiting for samples",
        "Network received 42 B/s",
        "Network sent Waiting for samples",
    ] {
        tree.assert_visible(Role::Image, chart);
    }
    tree.assert_visible(Role::Status, "GPU metrics are not exposed by this system.");
    win.simulate_resize(size(px(1000.), px(1200.)));
    sample(
        &view,
        win,
        Ok(Snapshot {
            gpus: vec![Gpu {
                name: "Card 1".into(),
                utilization: Some(45.),
                used: Some(1024),
                total: Some(4096),
            }],
            ..Default::default()
        }),
    );
    let next = assert_window_tree(win);
    next.assert_visible(Role::Image, "GPU · Card 1 45.0% · 1.0 KiB / 4.0 KiB VRAM");
    next.assert_visible(Role::Image, "VRAM · Card 1 1.0 KiB / 4.0 KiB");
}

#[gpui::test]
fn sorting_selecting_and_filtering_track_the_process_under_the_pointer_and_keys(cx: &mut TestAppContext) {
    let (view, win) = window(cx);
    sample(&view, win, Ok(processes()));
    assert_window_tree(win)
        .assert_visible(Role::Button, "Processes")
        .click(win);
    let tree = assert_window_tree(win);
    tree.assert_visible(Role::ListBox, "Processes");
    tree.assert_visible(
        Role::Status,
        "2 processes · CPU uses 100% per core · ↑/↓ select · Ctrl+E end · Ctrl+K force quit",
    );
    tree.assert_visible(Role::Status, "Only your own processes can be ended.");
    assert_eq!(tree.assert_visible(Role::Button, "Processes").selected, Some(true));
    for name in ["Name", "PID", "User", "CPU descending", "Memory", "State"] {
        assert_eq!(
            tree.assert_visible(Role::Button, name).selected,
            Some(name == "CPU descending")
        );
    }
    for action in ["End Process", "Force Quit…"] {
        assert!(tree.assert_visible(Role::Button, action).disabled);
    }
    tree.assert_visible(Role::ListBoxOption, OWN).click(win);
    let selected = assert_window_tree(win);
    assert_eq!(selected.assert_visible(Role::ListBoxOption, OWN).selected, Some(true));
    assert_eq!(
        selected.assert_visible(Role::ListBoxOption, FOREIGN).selected,
        Some(false)
    );
    win.simulate_keystrokes("down");
    let next = assert_window_tree(win);
    assert_eq!(next.assert_visible(Role::ListBoxOption, FOREIGN).selected, Some(true));
    assert!(next.assert_visible(Role::Button, "End Process").disabled);
    next.assert_visible(Role::Button, "CPU descending").click(win);
    assert_eq!(
        assert_window_tree(win)
            .assert_visible(Role::Button, "CPU ascending")
            .selected,
        Some(true)
    );
    win.simulate_keystrokes("ctrl-f");
    win.simulate_input("wor");
    let matching = assert_window_tree(win);
    for row in [OWN, FOREIGN] {
        matching.assert_visible(Role::ListBoxOption, row);
    }
    win.simulate_keystrokes("ctrl-a");
    win.simulate_input("absent");
    let empty = assert_window_tree(win);
    let query = empty.assert_visible(Role::TextInput, "Search processes");
    assert!(query.focused);
    assert_eq!(query.value.as_deref(), Some("absent"));
    assert!(empty.find(Role::ListBoxOption, FOREIGN).is_none());
    empty.assert_visible(Role::Status, "No processes match your search.");
}

#[gpui::test]
fn losing_the_selected_process_keeps_the_search_shortcut(cx: &mut TestAppContext) {
    if person_uid() == 0 {
        return;
    }
    let (view, win) = window(cx);
    sample(&view, win, Ok(processes()));
    win.simulate_keystrokes("alt-2 down");
    win.update(|w, cx| view.update(cx, |m, cx| m.controls.handle(Control::End, cx).focus(w, cx)));
    assert!(
        assert_window_tree(win)
            .assert_visible(Role::Button, "End Process")
            .focused
    );
    sample(&view, win, Ok(Snapshot::default()));
    assert!(
        assert_window_tree(win)
            .assert_visible(Role::Button, "End Process")
            .disabled
    );
    win.simulate_keystrokes("ctrl-f");
    assert!(
        assert_window_tree(win)
            .assert_visible(Role::TextInput, "Search processes")
            .focused
    );
}

#[gpui::test]
fn force_quit_defaults_to_cancel_and_never_acts_on_a_stale_sample(cx: &mut TestAppContext) {
    let (view, win) = window(cx);
    sample(&view, win, Ok(processes()));
    win.simulate_keystrokes("alt-2 down");
    let tree = assert_window_tree(win);
    for action in ["End Process", "Force Quit…"] {
        assert_eq!(tree.assert_visible(Role::Button, action).disabled, person_uid() == 0);
    }
    sample(&view, win, Err("Sample unavailable.".into()));
    win.simulate_keystrokes("ctrl-k");
    assert!(assert_window_tree(win).find(Role::Button, "Force Quit").is_none());
    sample(&view, win, Ok(processes()));
    if person_uid() != 0 {
        win.simulate_keystrokes("ctrl-k");
        let modal = assert_window_tree(win);
        modal.assert_visible(
            Role::AlertDialog,
            "Force quit worker (99999999)? Unsaved work may be lost.",
        );
        assert!(modal.assert_visible(Role::Button, "Cancel").focused);
        assert!(!modal.assert_visible(Role::Button, "Force Quit").disabled);
        assert!(modal.assert_visible(Role::Button, "Overview").disabled);
        assert!(modal.assert_visible(Role::ListBoxOption, OWN).disabled);
        let field = modal.assert_visible(Role::TextInput, "Search processes");
        assert!(field.disabled);
        let raw = crowbar_ui::capture_window_tree(win).unwrap();
        let (_, node) = raw.nodes.iter().find(|(id, _)| *id == field.id).unwrap();
        assert!(!node.supports_action(gpui::accesskit::Action::SetValue));
        modal.assert_visible(Role::Button, "Cancel").click(win);
        assert_window_tree(win)
            .assert_visible(Role::Button, "Force Quit…")
            .click(win);
        win.simulate_keystrokes("tab");
        assert!(
            assert_window_tree(win)
                .assert_visible(Role::Button, "Force Quit")
                .focused
        );
    }
    sample(&view, win, Err("Sample unavailable.".into()));
    let stale = assert_window_tree(win);
    stale.assert_visible(
        Role::Alert,
        "Sample unavailable. Displaying the last sample; retrying automatically.",
    );
    if person_uid() != 0 {
        assert!(stale.assert_visible(Role::Button, "Force Quit").disabled);
    }
    win.simulate_keystrokes("escape");
    assert!(assert_window_tree(win).find(Role::Button, "Force Quit").is_none());
    assert!(
        assert_window_tree(win)
            .assert_visible(Role::Button, "Force Quit…")
            .disabled
    );
}

#[gpui::test]
fn service_actions_follow_the_named_service_and_the_tree_omits_raw_logs(cx: &mut TestAppContext) {
    let (view, win) = window(cx);
    win.simulate_keystrokes("alt-3");
    assert_window_tree(win).assert_visible(Role::Status, "Reading services…");
    let mut snapshot = Snapshot::default();
    snapshot.details.services = Ok(crowbar_actions::services::parse_report(
        "run: /var/service/example: (pid 42) 10s\ndown: /var/service/other: 2s, normally down\n",
    ));
    snapshot.details.storage = "2 GiB free".into();
    snapshot.details.logs = "entry with private-log-value".into();
    sample(&view, win, Ok(snapshot.clone()));
    let tree = assert_window_tree(win);
    tree.assert_visible(Role::Status, "Root filesystem · 2 GiB free");
    tree.assert_visible(Role::Group, "example · running 10s");
    tree.assert_visible(Role::Group, "other · down 2s");
    for (name, down) in [("example", false), ("other", true)] {
        for action in ["Start", "Stop", "Restart"] {
            let button = tree.assert_visible(Role::Button, &format!("{action} {name}"));
            assert_eq!(button.disabled, (action == "Start") != down);
        }
    }
    assert_window_omits(win, "private-log-value");
    win.update(|_, cx| {
        view.update(cx, |m, cx| {
            m.service_busy = true;
            cx.notify();
        });
    });
    assert!(
        assert_window_tree(win)
            .assert_visible(Role::Button, "Start other")
            .disabled
    );
    snapshot.details.services = Err("Try again.".into());
    sample(&view, win, Ok(snapshot));
    let unavailable = assert_window_tree(win);
    unavailable.assert_visible(Role::Alert, "Service status unavailable: Try again.");
    assert!(unavailable.find(Role::Button, "Start other").is_none());
}
