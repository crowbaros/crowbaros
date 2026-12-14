// SPDX-License-Identifier: MIT
use super::Bar;
use crate::{
    agent::{AgentEvent, AgentIntent},
    compositor::{Client, Workspace},
    launcher_client::LauncherClient,
    model::Model,
    tests::test_model,
};
use crowbar_ui::{TreeReport, assert_window_tree};
use gpui::{Entity, Role, TestAppContext, VisualTestContext, px, size};

const CLOCK: &str = "Calendar, Wed, Sep 30 · 23:59";

fn bar(cx: &mut TestAppContext) -> (Entity<Model>, VisualTestContext) {
    cx.update(crowbar_ui::load_fonts);
    cx.update(crate::ui::bind_keys);
    let model = test_model(LauncherClient::default(), cx);
    model.update(cx, |m, _| {
        m.clock = "Wed, Sep 30 · 23:59".into();
        m.lock_time = "23:59".into();
        m.snapshot.connected = true;
        m.snapshot.workspace = 9;
        m.snapshot.active.title = "Long document name ".repeat(60);
        m.snapshot.clients = vec![
            Client {
                workspace: Workspace { id: 1 },
                ..Default::default()
            },
            Client {
                workspace: Workspace { id: 4 },
                minimized: true,
                attention: true,
                ..Default::default()
            },
            Client {
                workspace: Workspace { id: 9 },
                minimized: true,
                ..Default::default()
            },
        ];
    });
    let handle = cx.add_window(|_, _| Bar { model: model.clone() });
    (model, VisualTestContext::from_window(*handle, cx))
}

fn resized(win: &mut VisualTestContext, width: f32) -> TreeReport {
    win.simulate_resize(size(px(width), px(24.)));
    win.run_until_parked();
    assert_window_tree(win)
}

fn no_overlaps(win: &mut VisualTestContext, report: &TreeReport, width: f32) {
    let scale = f64::from(win.update(|w, _| w.scale_factor()));
    let mut items: Vec<_> = report
        .controls
        .iter()
        .filter(|item| matches!(item.role, Role::Button | Role::Status | Role::Tab))
        .collect();
    items.sort_by(|a, b| a.bounds.unwrap().x0.total_cmp(&b.bounds.unwrap().x0));
    let mut edge = 0.;
    let mut last = "left edge";
    for item in items {
        let rect = item.bounds.unwrap();
        assert!(!item.hidden && rect.width() / scale >= 16., "{width}: {item:?}");
        assert!(
            rect.x0 >= edge - 0.5 && rect.x1 / scale <= f64::from(width) + 0.5,
            "{width}: {item:?}, {last} ends at {}",
            edge / scale
        );
        assert!(rect.y0 >= 0. && rect.y1 / scale <= 24., "{item:?}");
        last = &item.name;
        edge = rect.x1;
    }
}

#[gpui::test]
fn a_scaled_bar_keeps_the_shield_to_the_left_of_the_clock(cx: &mut TestAppContext) {
    let (_, mut win) = bar(cx);
    for width in [320., 213., 480., 640., 1280.] {
        let report = resized(&mut win, width);
        let shield = report.find(Role::Button, "YOLO mode").unwrap().bounds.unwrap();
        let clock = report.find(Role::Button, CLOCK).unwrap().bounds.unwrap();
        assert!(shield.x1 <= clock.x0, "{width}: {shield:?} {clock:?}");
        no_overlaps(&mut win, &report, width);
    }
}

#[gpui::test]
fn the_bar_names_each_action_and_the_state_of_numbered_workspaces(cx: &mut TestAppContext) {
    let (_, mut win) = bar(cx);
    let report = resized(&mut win, 1280.);
    for name in [
        "Applications",
        "Agent",
        "Quick Themes",
        "Lock",
        "Quick Settings",
        "YOLO mode",
        CLOCK,
    ] {
        let button = report
            .find(Role::Button, name)
            .unwrap_or_else(|| panic!("Missing {name}"));
        if name != "Lock" {
            assert_eq!(button.expanded, Some(false), "{name}");
        }
    }
    for (name, selected) in [
        ("Workspace 1, occupied", false),
        ("Workspace 2", false),
        ("Workspace 4, all minimized, needs attention", false),
        ("Workspace 9, all minimized", true),
    ] {
        let w = report.find(Role::Tab, name).unwrap_or_else(|| panic!("Missing {name}"));
        assert_eq!(w.selected, Some(selected));
    }
    no_overlaps(&mut win, &report, 1280.);
}

#[gpui::test]
fn crowded_bars_keep_stop_access_the_active_workspace_and_timer(cx: &mut TestAppContext) {
    let (model, mut win) = bar(cx);
    model.update(cx, |m, cx| {
        m.timer.toggle(cx.background_executor().now());
        let _ = m.agent.handle_event(AgentEvent::Activity {
            working: vec!["notes".into()],
            waiting: Vec::new(),
        });
        let _ = m.agent.handle_intent(AgentIntent::RootState {
            yolo: false,
            until: None,
            allowances: vec!["notes".into()],
        });
        m.snapshot.clients.extend((5..9).map(|id| Client {
            workspace: Workspace { id },
            ..Default::default()
        }));
        cx.refresh_windows();
    });
    for width in [
        320., 360., 400., 480., 520., 560., 600., 640., 720., 800., 940., 1280., 320.,
    ] {
        let report = resized(&mut win, width);
        let scale = win.update(|w, _| w.scale_factor());
        let stop = model
            .read_with(cx, |m, _| m.agent_view.lock().unwrap().mark_stop.clone())
            .unwrap();
        assert!(
            stop.x >= 0. && stop.w >= 35. && stop.x + stop.w <= width,
            "{width} {stop:?}"
        );
        let timer = report.find(Role::Button, "Timer running, 05:00").unwrap();
        assert!(
            timer.bounds.unwrap().width() / f64::from(scale) >= 34.,
            "{width} {timer:?}"
        );
        for (role, name) in [
            (Role::Button, CLOCK),
            (Role::Button, "YOLO mode"),
            (Role::Status, "Root allowance"),
            (Role::Status, "Agent working"),
            (Role::Button, "Stop"),
        ] {
            assert!(report.find(role, name).is_some(), "{width} missing {name}");
        }
        assert!(
            report.controls.iter().any(|c| c.name.contains("Workspace 9")),
            "{width}"
        );
        no_overlaps(&mut win, &report, width);
    }
}
