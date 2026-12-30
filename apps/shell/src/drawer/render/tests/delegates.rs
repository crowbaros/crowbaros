// SPDX-License-Identifier: MIT
use super::super::tasks::access_note;
use super::retry::Drawer;
use super::{child_drawer, connected, large_text_drawer};
use crate::agent::AgentEvent;
use crate::agent::wire::parse_agent_event;
use crowbar_protocol::lever::{DelegateAccess, give_work_title, mode_can_write, same_access};
use gpui::{Role, TestAppContext, VisualTestContext, px, size};
use serde_json::{Value, json};

const MODES: [&str; 8] = [
    "full-access",
    "ask-first",
    "plan",
    "unrestricted",
    "workspace-write+network",
    "read-only+never",
    "",
    "a-mode-from-tomorrow",
];

fn task(state: &str) -> Value {
    json!({"id":"fix","group":"retry","turn":1,"position":1,"state":state,"instance":"work","model":"example",
        "access":"parent","mode":"full-access","started":1,"ended":(state != "working").then_some(5),
        "child":(state != "refused").then(|| json!({"thread":"child","turn":1}))})
}

fn parent(tasks: &[Value]) -> Value {
    parent_in("full-access", tasks)
}

fn parent_in(mode: &str, tasks: &[Value]) -> Value {
    json!({"reply":"resumed","thread":"parent","mode":mode,"turns":[
        {"turn":1,"message":"Fix the limit","state":"done","answer":"Given out","tasks":tasks}]})
}

fn row(drawer: &mut Drawer<'_>) -> String {
    let labels = drawer.labels();
    let row = labels.iter().find(|label| label.starts_with("Task 2 · "));
    row.unwrap_or_else(|| panic!("{labels:?}")).clone()
}

#[test]
fn a_note_on_access_never_promises_more_than_the_thread_can_do() {
    for access in DelegateAccess::ALL {
        for mode in MODES {
            for independent in [false, true] {
                let of = |parent| access_note(access, mode, independent, parent);
                let note = of(Some(mode));
                for parent in MODES.map(Some).into_iter().chain([None]) {
                    let shared = parent.is_some_and(|parent| same_access(parent, mode)) && !mode.is_empty();
                    assert_eq!(
                        of(parent).contains("Has its parent’s access"),
                        shared && !access.limited() && !independent,
                        "{access:?} {mode} under {parent:?}"
                    );
                }
                let edits = !access.limited() && mode_can_write(mode);
                assert_eq!(
                    note.contains("Can change files"),
                    edits && independent,
                    "{access:?} {mode} {note}"
                );
                assert!(!note.contains(": ."), "{note}");
                assert!(
                    !note.contains("no longer limits") || independent && !access.limited(),
                    "{note}"
                );
            }
        }
    }
}

#[gpui::test]
fn every_row_shows_whether_its_thread_can_edit(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, 360.);
    for access in DelegateAccess::ALL {
        for mode in MODES {
            for state in ["working", "done", "refused"] {
                let mut task = task(state);
                task["access"] = json!(access);
                task["mode"] = json!(mode);
                drawer.hear(&parent(&[task]));
                let edits = !access.limited() && mode_can_write(mode);
                let label = row(&mut drawer);
                let given = state != "refused";
                assert_eq!(
                    label.contains(&access_note(access, mode, false, Some("full-access"))),
                    given,
                    "{label}"
                );
                for (chip, shown) in [("task-can-edit", edits), ("task-read-only", !edits)] {
                    let chip = drawer.win.debug_bounds(chip);
                    assert_eq!(chip.is_some(), given && shown, "{access:?} {mode} {state}");
                    assert!(chip.is_none_or(|chip| chip.right() < px(360.)), "{chip:?}");
                }
            }
        }
    }
}

#[gpui::test]
fn a_child_has_its_parents_access_only_while_the_two_are_the_same(cx: &mut TestAppContext) {
    let why = "This child has less access than this thread.";
    let mut drawer = Drawer::open(cx, 440.);
    let mut kept = task("working");
    kept["mode"] = json!("ask-first");
    kept["why"] = json!(why);
    drawer.hear(&parent(&[kept.clone()]));
    let label = row(&mut drawer);
    assert!(label.contains(&format!("Access: Ask first. · {why}")), "{label}");
    assert!(!label.contains("parent’s access"), "{label}");
    drawer.hear(&json!({"event":"thread-updated","thread":"parent","mode":"ask-first"}));
    let label = row(&mut drawer);
    assert!(label.contains("Has its parent’s access: Ask first."), "{label}");
    kept["mode"] = json!("plan");
    drawer.hear(&json!({"event":"task","thread":"parent","task":kept}));
    let label = row(&mut drawer);
    assert!(label.contains("Access: Plan."), "{label}");

    drawer.open_child();
    let described = |drawer: &mut Drawer<'_>| {
        let tree = crowbar_ui::capture_window_tree(drawer.win).unwrap();
        let mode = tree.nodes.iter().find(|(_, node)| node.label() == Some("Ask first"));
        mode.unwrap().1.description().unwrap().to_owned()
    };
    for (parent, says) in [
        ("full-access", "Access: Ask first."),
        ("ask-first", "Has its parent’s access: Ask first."),
    ] {
        let link = json!({"thread":"parent","turn":1,"group":"retry","task":"fix","access":"parent"});
        drawer.hear(&json!({"event":"threads","threads":[
            {"thread":"parent","title":"Fix it","mode":parent},
            {"thread":"child","title":"Task 2","mode":"ask-first","parent":link}]}));
        drawer.hear(&json!({"reply":"resumed","thread":"child","mode":"ask-first","parent":link,"turns":[]}));
        assert_eq!(described(&mut drawer), says);
    }
}

#[gpui::test]
fn the_mark_for_the_access_shows_whole_or_not_at_all(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, 320.);
    let mut task = task("working");
    task["purpose"] = json!("Add a restart test");
    let (mut whole, mut hidden) = (0, 0);
    for waiting in [false, true] {
        task["waiting"] = json!(waiting);
        drawer.hear(&parent(&[task.clone()]));
        for width in (320..720).step_by(3) {
            drawer.win.simulate_resize(size(px(width as f32), px(720.)));
            drawer.win.run_until_parked();
            let mark = drawer.win.debug_bounds("task-can-edit").unwrap();
            let room = drawer.win.debug_bounds("task-beside-title").unwrap();
            if mark.top() >= room.bottom() {
                hidden += 1;
                assert!(waiting, "{width}: {mark:?} below {room:?}");
            } else {
                whole += 1;
                assert!(mark.right() <= room.right(), "{width}: {mark:?} in {room:?}");
            }
        }
    }
    assert!(whole > (320..720).step_by(3).len() && hidden > 0, "{whole} {hidden}");
}

#[gpui::test]
fn files_a_finished_task_changed_show_when_lever_learns_of_them(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, 360.);
    let changed = "Changed worker/store.rs and 1 other file.";
    let unknown = "Cargo.lock changed while this thread worked. Lever can’t tell who changed it.";
    let shared = "worker/store.rs also edited by “Add a test”.";
    let mut done = task("done");
    drawer.hear(&parent(&[done.clone()]));
    assert!(!row(&mut drawer).contains("worker/store.rs"));
    done["changes"] = json!({"reported":["worker/store.rs"],"reported_count":2,
        "unattributed":["Cargo.lock"],"unattributed_count":1});
    drawer.hear(&json!({"event":"task","thread":"parent","task":done}));
    let label = row(&mut drawer);
    assert!(label.contains(&format!("{changed} · {unknown}")), "{label}");
    assert!(drawer.win.debug_bounds("task-more-files").is_none());
    done["overlaps"] = json!([{"thread":"t-2","title":"Add a test","evidence":"reported",
        "files":["worker/store.rs"],"count":1}]);
    drawer.hear(&json!({"event":"task","thread":"parent","task":done}));
    let label = row(&mut drawer);
    assert!(label.contains(&format!("{changed} · {unknown} · {shared}")), "{label}");
    let more = drawer.win.debug_bounds("task-more-files").unwrap();
    assert!(more.right() <= px(360.), "{more:?}");
    done["changes"] = json!({"reported":["worker/store.rs"],"reported_count":2});
    drawer.hear(&json!({"event":"task","thread":"parent","task":done}));
    let label = row(&mut drawer);
    assert!(
        !label.contains("Cargo.lock") && label.contains(&format!("{changed} · {shared}")),
        "{label}"
    );
    assert!(drawer.win.debug_bounds("task-more-files").is_none());
}

#[gpui::test]
fn a_group_with_an_unfinished_answer_links_to_the_one_it_has_whatever_its_access(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, 440.);
    for access in ["parent", "files-only"] {
        let mut failed = task("failed");
        failed["id"] = json!("test");
        failed["position"] = json!(0);
        failed["child"] = json!({"thread":"other","turn":1});
        let mut done = task("done");
        done["access"] = json!(access);
        drawer.hear(&parent(&[failed, done]));
        assert!(
            drawer.shows("Read partial result · Task 2"),
            "{access} {:?}",
            drawer.labels()
        );
    }
}

#[test]
fn the_status_of_a_waiting_task_stays_inside_its_row_at_large_text() {
    let (mut cx, model) = large_text_drawer(child_drawer);
    let mut waiting = task("working");
    waiting["purpose"] = json!("Add a test for a restart after two failed attempts");
    waiting["waiting"] = json!(true);
    waiting["started"] = json!(crate::agent::unix_now() - 570);
    model.update(&mut cx, |m, _| {
        m.agent.handle_event(parse_agent_event(&parent(&[waiting])).unwrap());
    });
    let (_, win) =
        cx.add_window_view(|_, cx| super::super::AgentSurface::new(model, "Virtual-1".into(), 0., 360., false, cx));
    win.simulate_resize(size(px(360.), px(900.)));
    win.run_until_parked();
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    let bounds = |role: Role, prefix: &str| {
        let found = tree
            .nodes
            .iter()
            .find(|(_, node)| node.role() == role && node.label().is_some_and(|label| label.starts_with(prefix)));
        found.unwrap_or_else(|| panic!("{prefix}")).1.bounds().unwrap()
    };
    let row = bounds(Role::Button, "Add a test for a restart");
    let status = bounds(Role::Label, "9m ");
    assert!(status.x1 <= row.x1, "{status:?} in {row:?}");
}

#[gpui::test]
fn a_paired_child_shows_its_origin_without_squeezing_the_access_or_stop_controls(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, 360.);
    drawer.open_child();
    let id = "A".repeat(43);
    drawer.hear(
        &json!({"reply":"resumed","thread":"child","working":true,"instance":"work","model":"Sonnet 5.5",
        "effort":"high","mode":"read-only+never",
        "parent":{"thread":"parent","turn":1,"group":"check","task":"test","access":"files-only",
            "fleet":{"direction":"incoming","machine":{"name":"Book","id":id},
                "parent":"t-source","turn":2,"group":"remote","task":"member","position":1}},
        "turns":[{"turn":1,"state":"working","message":"Check it"}]}),
    );
    let locations = shown(drawer.win, Role::Label, "From Book · AAAAAAAA");
    let [location] = locations.as_slice() else {
        panic!("{:?}", drawer.labels())
    };
    let access = shown(drawer.win, Role::Label, "Files only")[0];
    let stop = shown(drawer.win, Role::Button, "Stop task")[0];
    let scale = drawer.win.update(|w, _| f64::from(w.scale_factor()));
    assert!(
        location.width() >= 240. * scale && location.x1 <= 360. * scale,
        "{location:?}"
    );
    assert!(location.y0 >= stop.y1 && access.x1 < stop.x0 && stop.x1 <= 360. * scale);
    let tree = crowbar_ui::capture_window_tree(drawer.win).unwrap();
    assert!(tree.nodes.iter().any(|(_, node)| {
        node.label() == Some("From Book · AAAAAAAA")
            && node
                .description()
                .is_some_and(|desc| desc.contains(&id) && desc.contains("t-source"))
    }));
}

#[gpui::test]
fn a_long_name_for_the_access_leaves_room_for_the_model_and_the_buttons(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, 360.);
    drawer.open_child();
    drawer.hear(
        &json!({"reply":"resumed","thread":"child","working":true,"instance":"work","model":"Sonnet 5.5",
        "effort":"high","mode":"read-only+never",
        "parent":{"thread":"parent","turn":1,"group":"check","task":"test","access":"commands-with-scratch"},
        "turns":[{"turn":1,"state":"working","message":"Check it"}]}),
    );
    let access = shown(drawer.win, Role::Label, "Commands and scratch space");
    let model = shown(drawer.win, Role::Label, "work · Sonnet 5.5 · High");
    let detach = shown(drawer.win, Role::Button, "Detach from parent…");
    let labels = drawer.labels();
    let ([access], [detach]) = (access.as_slice(), detach.as_slice()) else {
        panic!("{labels:?}")
    };
    assert!(access.x1 <= detach.x0, "{access:?} {detach:?}");
    assert!(access.width() > 60., "{access:?}");
    let [model] = model.as_slice() else {
        panic!("{labels:?}")
    };
    assert!(model.width() > 30. && model.x1 <= access.x0, "{model:?} {access:?}");
}

fn finished_child(drawer: &mut Drawer<'_>, access: &str, independent: bool, turns: &Value) {
    drawer.open_child();
    drawer.hear(
        &json!({"reply":"resumed","thread":"child","cwd":"/work/project","mode":"full-access","turns":turns,
        "parent":{"thread":"parent","turn":1,"group":"retry","task":"fix","access":access,"independent":independent}}),
    );
}

fn answered(turn: u64, assignment: bool, acts: &Value) -> Value {
    json!({"turn":turn,"state":"done","message":"Check the limit","answer":"It resets.","acts":acts,
        "origin":assignment.then_some("assignment")})
}

fn edit(state: &str) -> Value {
    json!([{"act":"a","kind":"edit","title":"worker/store.rs","state":state}])
}

#[gpui::test]
fn evidence_that_cannot_be_read_says_so_unless_the_task_can_have_none(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, 440.);
    let reads = json!([]);
    let clean = json!([answered(1, true, &reads)]);
    let edited = json!([answered(1, true, &edit("done"))]);
    let follow_up = json!([answered(1, true, &reads), answered(2, false, &edit("done"))]);
    let failed = json!([answered(1, true, &edit("failed"))]);
    let earlier = json!([answered(1, true, &edit("done")), answered(2, true, &reads)]);
    let wrote = |paths: &[&str]| {
        let detail = json!(
            paths
                .iter()
                .map(|path| json!({"path":path,"diff":"+1"}))
                .collect::<Vec<_>>()
        );
        json!([answered(
            1,
            true,
            &json!([{"act":"a","kind":"edit","title":"Change files","state":"done",
            "detail":detail.to_string()}])
        )])
    };
    let outside = wrote(&["/tmp/notes.md", "/work/project-old/store.rs"]);
    let both = wrote(&["/tmp/notes.md", "/work/project/worker/store.rs"]);
    let elsewhere = json!({"changes":{"reported":["/tmp/notes.md"],"reported_count":1},
        "overlaps":[{"thread":"t-2","evidence":"reported","files":["/tmp/shared.md"],"count":1}]});
    let more_elsewhere = json!({"changes":{"reported":["/tmp/notes.md"],"reported_count":2}});
    let one_inside = json!({"changes":{"reported":["/tmp/notes.md","worker/store.rs"],"reported_count":2}});
    let changes = |kind: &str| json!({"changes":{kind:["worker/store.rs"],format!("{kind}_count"):1}});
    let overlap = |evidence: &str| json!({"overlaps":[{"thread":"t-2","evidence":evidence,"files":["worker/store.rs"],"count":1}]});
    let nothing = json!({});
    for (case, access, independent, turns, record, can_have) in [
        ("changed nothing", "parent", false, &clean, &nothing, true),
        ("less access", "files-only", false, &clean, &nothing, true),
        ("less access, independent", "files-only", true, &clean, &nothing, true),
        ("independent", "parent", true, &clean, &nothing, false),
        (
            "reported a change",
            "parent",
            false,
            &clean,
            &changes("reported"),
            false,
        ),
        (
            "another change",
            "parent",
            false,
            &clean,
            &changes("unattributed"),
            true,
        ),
        ("shared a file", "parent", false, &clean, &overlap("reported"), false),
        ("may share a file", "parent", false, &clean, &overlap("expected"), true),
        ("edited", "parent", false, &edited, &nothing, false),
        ("edited later", "parent", false, &follow_up, &nothing, false),
        ("could not edit", "parent", false, &failed, &nothing, true),
        ("edited in an earlier task", "parent", false, &earlier, &nothing, true),
        ("edited outside the folder", "parent", false, &outside, &elsewhere, true),
        ("edited in and outside it", "parent", false, &both, &nothing, false),
        ("reported one inside", "parent", false, &clean, &one_inside, false),
        ("names cut short", "parent", false, &clean, &more_elsewhere, false),
    ] {
        let mut task = task("done");
        task["access"] = json!(access);
        task["independent"] = json!(independent);
        task["child"]["turn"] = json!(if case.contains("earlier") { 2 } else { 1 });
        for (field, value) in record.as_object().unwrap() {
            task[field] = value.clone();
        }
        let record = json!({"reply":"task-parent","thread":"child","parent":parent(&[task])});
        finished_child(&mut drawer, access, independent, turns);
        drawer.hear(&record);
        assert_eq!(drawer.shows("Checking the folder…"), can_have, "{case}");
        drawer.hear(&json!({"reply":"task-evidence","thread":"child"}));
        assert_eq!(drawer.shows("Evidence unavailable"), can_have, "{case}");
        assert_eq!(drawer.shows("Try again"), can_have, "{case}");
        finished_child(&mut drawer, access, independent, turns);
        drawer.hear(&record);
        drawer.hear(&json!({"reply":"task-evidence","thread":"child",
            "evidence":{"task":"fix","outcome":"done","assigned":{"turn":1,"answer_bytes":6},"checked":140}}));
        assert!(drawer.shows("No observation for this turn"), "{case}");
    }
    for (independent, turns, can_have) in [(false, &clean, true), (false, &edited, false), (true, &clean, false)] {
        finished_child(&mut drawer, "parent", independent, turns);
        drawer.happens(AgentEvent::Disconnected);
        assert_eq!(
            drawer.shows("Offline · Check on reconnect"),
            can_have,
            "{independent} {turns}"
        );
        drawer.happens(connected());
    }
}

fn card(title: &str, detail: &str) -> Value {
    json!({"reply":"resumed","thread":"parent","title":"Fix the limit","working":true,
        "turns":[{"turn":1,"state":"working","message":"Fix the limit",
        "requests":[{"request":"give","title":title,"kind":"other","detail":detail,
            "state":"waiting","answers":[{"answer":"once","name":"Allow once"},{"answer":"no","name":"Decline"}]}]}]})
}

fn shown(win: &mut VisualTestContext, role: Role, label: &str) -> Vec<gpui::accesskit::Rect> {
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    tree.nodes
        .iter()
        .filter(|(_, node)| node.role() == role && node.label() == Some(label))
        .filter_map(|(_, node)| node.bounds())
        .collect()
}

#[test]
fn the_card_for_giving_work_fits_every_width_and_keeps_the_whole_brief() {
    let lines: String = (0..700).map(|line| format!("- step {line}\n")).collect();
    let detail =
        format!("Codex · gpt-5.4 · high\n/work/tide\nAccess: Full access\n\n{lines}\nExpected to change: a.rs");
    for large in [false, true] {
        for title in [
            give_work_title(1),
            give_work_title(3),
            crowbar_protocol::lever::HANDOFF_TITLE.into(),
        ] {
            let (mut cx, model) = if large {
                large_text_drawer(child_drawer)
            } else {
                let mut cx = TestAppContext::single();
                let model = child_drawer(&mut cx);
                (cx, model)
            };
            model.update(&mut cx, |m, _| {
                m.agent.handle_event(parse_agent_event(&card(&title, &detail)).unwrap());
            });
            let (view, win) = cx.add_window_view(|_, cx| {
                super::super::AgentSurface::new(model, "Virtual-1".into(), 0., 360., false, cx)
            });
            for (width, height) in [
                (360., 480.),
                (360., 960.),
                (428., 860.),
                (640., 860.),
                (900., 860.),
                (1280., 960.),
            ] {
                win.simulate_resize(size(px(width), px(height)));
                win.run_until_parked();
                let place = format!("{width} by {height}, {title}, large text {large}");
                let brief = shown(win, Role::Label, &detail);
                let [brief] = brief.as_slice() else {
                    panic!("{place}: {brief:?}")
                };
                let scale = win.update(|w, _| f64::from(w.scale_factor()));
                assert!(
                    brief.x0 >= 0. && brief.x1 <= f64::from(width) * scale,
                    "{place}: {brief:?}"
                );
                view.read_with(win, |view, _| {
                    let frame = view.frame.borrow();
                    for id in ["answer:give:once", "answer:give:no"] {
                        let (_, at, _) = frame.controls.iter().find(|(name, _, _)| name == id).unwrap();
                        assert!(
                            at.right() <= px(width) && at.bottom() <= px(height),
                            "{place}: {id} {at:?}"
                        );
                    }
                });
                let collapse = format!("Collapse {title}");
                assert_eq!(shown(win, Role::Button, &collapse).len(), 1, "{place}");
                assert_eq!(
                    shown(
                        win,
                        Role::Label,
                        if title == crowbar_protocol::lever::HANDOFF_TITLE {
                            "A Model on the other machine can receive the brief and files it reads there. You can’t recall them."
                        } else {
                            "A Model can receive the brief and files it reads. You can’t recall them."
                        }
                    )
                    .len(),
                    1,
                    "{place}"
                );
            }
        }
    }
}
