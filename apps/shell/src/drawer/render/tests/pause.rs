use super::retry::Drawer;
use super::{child_drawer, focus_button, large_text_drawer, press_and_hold, text_size};
use crate::agent::types::AgentCommand;
use crowbar_protocol::lever::GroupAction;
use gpui::{Role, px, size};
use serde_json::json;

#[test]
fn a_narrow_group_keeps_pause_resume_and_stop_on_the_keyboard_in_both_themes() {
    for dark in [true, false] {
        let (mut cx, model) = large_text_drawer(child_drawer);
        cx.update(crate::ui::bind_keys);
        cx.update(crate::composer::bind);
        let theme = crowbar_theme::builtin_themes()
            .into_iter()
            .find(|t| crate::theme::Palette::from_colors(&t.colors).is_dark() == dark)
            .unwrap();
        model.update(&mut cx, |m, _| {
            let mut catalog = crate::theme_catalog::showing(&theme);
            catalog.active.text_size = text_size(20);
            m.themes = Some(catalog);
        });
        let mut drawer = Drawer::with_model(&mut cx, 360., model);
        drawer.win.simulate_resize(size(px(360.), px(1000.)));
        let mut tasks = [
            json!({"access":"parent","mode":"ask-first","id":"test","group":"check","turn":1,"position":0,
                "purpose":"Check the tests","state":"working","instance":"work","model":"example",
                "started":1,"child":{"thread":"child","turn":1}}),
            json!({"access":"parent","mode":"ask-first","id":"review","group":"check","turn":1,"position":1,
                "purpose":"Review the files","state":"working","instance":"work","model":"example",
                "started":1,"waiting":true,"child":{"thread":"reviewer","turn":1}}),
            json!({"access":"parent","mode":"ask-first","id":"summary","group":"check","turn":1,"position":2,
                "purpose":"Write the summary","state":"starting","instance":"work","model":"example",
                "started":1,"project_limit":2}),
        ];
        drawer.hear(&json!({"reply":"resumed","thread":"parent",
            "turns":[{"turn":1,"message":"Check the change","state":"done","tasks":tasks}]}));
        let group = |drawer: &mut Drawer<'_>, action: GroupAction, key| {
            let title = format!("{} check", action.label());
            let tree = crowbar_ui::capture_window_tree(drawer.win).unwrap();
            let button = |name: &str| {
                tree.nodes
                    .iter()
                    .map(|(_, n)| n)
                    .find(|n| n.role() == Role::Button && n.label() == Some(name))
                    .unwrap()
                    .bounds()
                    .unwrap()
            };
            let control = button(&title);
            let stop = button("Stop group check");
            let scale = drawer.win.update(|w, _| f64::from(w.scale_factor()));
            for bounds in [control, stop] {
                assert!(
                    bounds.width() > 0. && bounds.x0 >= 0. && bounds.x1 <= 360. * scale,
                    "{bounds:?}"
                );
            }
            assert!(control.x1 <= stop.x0 || control.y1 <= stop.y0, "{control:?} {stop:?}");
            focus_button(drawer.win, &title);
            press_and_hold(drawer.win, key);
            assert!(drawer.composer_focused());
            let commands = drawer
                .commands
                .try_iter()
                .filter(|cmd| matches!(cmd, AgentCommand::GroupActivity { .. } | AgentCommand::StopGroup { .. }))
                .collect::<Vec<_>>();
            assert_eq!(
                commands,
                [AgentCommand::GroupActivity {
                    thread: "parent".into(),
                    group: "check".into(),
                    action
                }]
            );
        };
        group(&mut drawer, GroupAction::Pause, "enter");
        for (task, state) in tasks.iter_mut().zip(["finishing", "waiting", "paused"]) {
            task["pause"] = json!({"revision":1,"state":state});
            drawer.hear(&json!({"event":"task","thread":"parent","task":task}));
        }
        let labels = drawer.labels();
        for text in [
            "New starts paused",
            "Check the tests · Finishing an operation",
            "Review the files · Paused · Resume the group to answer",
            "Write the summary · Paused",
            "Stop group check",
        ] {
            assert!(labels.iter().any(|line| line.starts_with(text)), "{text} {labels:?}");
        }
        assert!(
            !labels
                .iter()
                .any(|line| line.contains("Ready to start") || line == "Waiting for you"),
            "{labels:?}"
        );
        tasks[0]["waiting"] = json!(true);
        drawer.hear(&json!({"event":"task","thread":"parent","task":tasks[0]}));
        let labels = drawer.labels();
        assert!(
            labels
                .iter()
                .any(|text| text.contains("Finishing an operation · Resume the group to answer")),
            "{labels:?}"
        );
        tasks[0]["pause"]["state"] = json!("unsupported");
        drawer.hear(&json!({"event":"task","thread":"parent","task":tasks[0]}));
        let labels = drawer.labels();
        assert!(
            labels
                .iter()
                .any(|text| text.contains("This turn can’t pause · Resume the group to answer")),
            "{labels:?}"
        );
        group(&mut drawer, GroupAction::Resume, "space");
        for task in &mut tasks {
            let old = task.clone();
            task["pause"] = json!({"revision":2,"state":"released"});
            for update in [&*task, &old] {
                drawer.hear(&json!({"event":"task","thread":"parent","task":update}));
            }
        }
        assert!(drawer.shows("Pause group check"));
        assert!(!drawer.shows("Resume group check"));
    }
}

#[test]
fn a_partial_pause_update_hides_recovery_when_the_second_task_arrives_first() {
    let (mut cx, model) = large_text_drawer(child_drawer);
    let mut drawer = Drawer::with_model(&mut cx, 360., model);
    let mut tasks = [0, 1].map(|i| {
        json!({"access":"files-only","mode":"read-only+never","id":format!("test-{i}"),
        "group":"check","turn":1,"position":i,"purpose":format!("Review {i}"),"instance":"work","model":"example",
        "state":"interrupted","started":1,"ended":5,"child":{"thread":format!("child-{i}"),"turn":1},
        "recovery":{"state":"unsent","revision":2}})
    });
    drawer.hear(&json!({"reply":"resumed","thread":"parent",
        "turns":[{"turn":1,"message":"Review","state":"done","tasks":tasks}]}));
    assert!(drawer.shows("Resume · Review 0"), "{:?}", drawer.labels());
    for index in [1, 0] {
        tasks[index]["pause"] = json!({"revision":1,"state":"paused","inherited":true});
        drawer.hear(&json!({"event":"task","thread":"parent","task":tasks[index]}));
        assert!(drawer.shows("Paused by a parent group"), "{:?}", drawer.labels());
        assert!(drawer.shows("Stop group check"));
        assert!(!drawer.shows("Resume group check"));
        assert!(!drawer.shows("Resume · Review 0"));
        assert!(
            drawer.shows("Resume the parent group to review saved results."),
            "{:?}",
            drawer.labels()
        );
    }
}

#[test]
fn an_inherited_pause_directs_the_person_to_the_parent_for_requests() {
    let (mut cx, model) = large_text_drawer(child_drawer);
    let mut drawer = Drawer::with_model(&mut cx, 360., model);
    let task = json!({"access":"parent","mode":"ask-first","id":"one","group":"check","turn":1,"position":0,
        "purpose":"Check the tests","state":"working","instance":"work","model":"example","waiting":true,
        "started":1,"child":{"thread":"child","turn":1},"pause":{"revision":1,"state":"waiting","inherited":true}});
    drawer.hear(&json!({"reply":"resumed","thread":"parent",
        "turns":[{"turn":1,"message":"Check","state":"done","tasks":[task]}]}));
    assert!(drawer.shows("Paused by a parent group"));
    assert!(!drawer.shows("Resume group check"));
    let labels = drawer.labels();
    assert!(
        labels.iter().any(|l| l.contains("Resume the parent group to answer")),
        "{labels:?}"
    );
}

#[test]
fn a_paused_interruption_tracks_the_desktop_operation_to_its_end() {
    let (mut cx, model) = large_text_drawer(child_drawer);
    let mut drawer = Drawer::with_model(&mut cx, 360., model);
    let mut task = json!({"access":"parent","mode":"ask-first","id":"one","group":"check","turn":1,"position":0,
        "purpose":"Check the tests","state":"interrupted","instance":"work","model":"example",
        "started":1,"ended":5,"child":{"thread":"child","turn":1},"pause":{"revision":1,"state":"paused"}});
    drawer.hear(&json!({"reply":"resumed","thread":"parent",
        "turns":[{"turn":1,"message":"Check","state":"done","tasks":[task]}]}));
    for state in ["unsupported", "finishing", "paused"] {
        task["pause"]["state"] = json!(state);
        drawer.hear(&json!({"event":"task","thread":"parent","task":task}));
        let labels = drawer.labels();
        assert!(labels.iter().any(|line| line.contains("Interrupted")), "{labels:?}");
        assert_eq!(
            labels.iter().any(|line| line.contains("This turn can’t pause")),
            state == "unsupported",
            "{labels:?}"
        );
        assert_eq!(
            labels.iter().any(|line| line.contains("Finishing an operation")),
            state == "finishing",
            "{labels:?}"
        );
        assert!(drawer.shows("Resume group check"));
        assert!(drawer.shows("Stop group check"));
    }
}
