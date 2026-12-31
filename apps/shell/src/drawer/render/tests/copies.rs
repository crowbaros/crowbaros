// SPDX-License-Identifier: MIT
use super::projects::control_bounds;
use super::retry::Drawer;
use super::{child_drawer, large_text_drawer};
use crate::agent::{AgentEvent, wire::parse_agent_event};
use crowbar_protocol::lever::give_work_title;
use gpui::{Entity, Focusable, Role, TestAppContext, VisualTestContext, px, size};
use serde_json::{Value, json};

const PROJECT: &str = "/work/tide";
const COPY: &str = "/state/copies/c-one";
const PARENTS_COPY: &str = "/state/copies/c-parent";
const ONLY_THERE: &str = "This task changed its copy. See Saved results for the project.";
const WHY: &str = "This project starts work in copies.";

fn made(path: &str) -> Value {
    json!({"copy_id":path.rsplit('/').next(),"copy_path":path,"copy_source":PROJECT,"copy_branch":"lever/c-one"})
}

fn joined(mut value: Value, more: &Value) -> Value {
    let more = more.as_object().unwrap().clone();
    value.as_object_mut().unwrap().extend(more);
    value
}

fn task(state: &str, more: &Value) -> Value {
    let begun = !matches!(state, "refused" | "starting");
    let task = json!({"id":"fix","group":"retry","turn":1,"position":1,"state":state,"instance":"work","model":"example",
        "access":"parent","mode":"full-access","started":1,"ended":(state == "done" || state == "refused").then_some(5),
        "child":begun.then(|| json!({"thread":"child","turn":1}))});
    joined(task, more)
}

fn link() -> Value {
    json!({"access":"parent","mode":"full-access","thread":"parent","turn":1,"group":"retry","task":"fix"})
}

fn threads(parent: Value, child: Value) -> Value {
    let parent = joined(
        json!({"thread":"parent","title":"Fix it","mode":"full-access"}),
        &parent,
    );
    let child = joined(
        json!({"thread":"child","title":"Save the count","mode":"full-access","parent":link()}),
        &child,
    );
    json!({"event":"threads","threads":[parent, child]})
}

fn projects() -> Value {
    json!({"reply":"projects","home":"/home/crowbar","projects":[{"id":"tide","name":"Tide","primary":PROJECT}]})
}

fn parent(task: &Value) -> Value {
    json!({"reply":"resumed","thread":"parent","mode":"full-access","turns":[
        {"turn":1,"message":"Fix the limit","state":"done","answer":"Given out","tasks":[task]}]})
}

fn row(drawer: &mut Drawer<'_>) -> String {
    let labels = drawer.labels();
    let row = labels.iter().find(|label| label.starts_with("Task 2 · "));
    row.unwrap_or_else(|| panic!("{labels:?}")).clone()
}

#[gpui::test]
fn a_row_shows_and_speaks_where_its_thread_works(cx: &mut TestAppContext) {
    let in_project = json!({"project":"tide","cwd":PROJECT});
    let below = json!({"project":"tide","cwd":"/work/tide/docs"});
    let beside = json!({"project":"tide","cwd":"/work/tide-old"});
    let no_project = json!({"cwd":PROJECT});
    let shares = json!({"project":"tide","cwd":PARENTS_COPY});
    let owner = joined(shares.clone(), &made(PARENTS_COPY));
    let owns = joined(json!({"project":"tide","cwd":COPY}), &made(COPY));
    let nothing = json!({});
    let reads = json!({"access":"files-only","mode":"read-only+never"});
    let copy = json!({"copy":made(COPY)});
    let chosen =
        json!({"copy":{"why":WHY},"after":[{"task":"api","position":0,"purpose":"Check it","state":"working"}]});
    let waits = json!({"after":[{"task":"api","position":0,"purpose":"Check it","state":"working"}]});
    let failed = json!({"mode":"","error":"A copy could not be made. Nothing was sent."});
    let mut drawer = Drawer::open(cx, 360.);
    drawer.hear(&projects());
    for (above, child, state, more, place, reading) in [
        (
            &in_project,
            &in_project,
            "working",
            &nothing,
            Some("Project folder"),
            None,
        ),
        (&in_project, &below, "done", &nothing, Some("Project folder"), None),
        (&in_project, &nothing, "starting", &waits, Some("Project folder"), None),
        (&in_project, &beside, "working", &nothing, None, None),
        (&no_project, &no_project, "working", &nothing, None, None),
        (&in_project, &owns, "working", &copy, Some("Own copy"), None),
        (&in_project, &owns, "done", &copy, Some("Own copy"), None),
        (&in_project, &nothing, "starting", &chosen, Some("Own copy"), None),
        (&owner, &shares, "working", &nothing, Some("Parent’s copy"), None),
        (&owner, &nothing, "starting", &waits, Some("Parent’s copy"), None),
        (
            &in_project,
            &in_project,
            "done",
            &reads,
            None,
            Some("Reads the project folder."),
        ),
        (&owner, &shares, "done", &reads, None, Some("Reads its parent’s copy.")),
        (&no_project, &no_project, "done", &reads, None, None),
        (&in_project, &nothing, "refused", &failed, None, None),
    ] {
        drawer.hear(&threads(above.clone(), child.clone()));
        drawer.hear(&parent(&task(state, more)));
        for width in [360., 900.] {
            drawer.win.simulate_resize(size(px(width), px(720.)));
            drawer.win.run_until_parked();
            let case = format!("{width} {state} {above} {child} {more}");
            let label = row(&mut drawer);
            for name in ["Project folder", "Own copy", "Parent’s copy"] {
                assert_eq!(
                    label.contains(&format!(" · {name}")),
                    place == Some(name),
                    "{case}: {label}"
                );
            }
            let shown = reading.map(str::to_owned);
            let spoken = label
                .split(" · ")
                .find_map(|part| part.find("Reads ").map(|at| part[at..].to_owned()));
            assert_eq!(spoken, shown, "{case}: {label}");
            assert_eq!(label.contains(WHY), more == &chosen, "{case}: {label}");
            let mark = drawer.win.debug_bounds("task-place");
            assert_eq!(mark.is_some(), place.is_some(), "{case}");
        }
    }
}

#[gpui::test]
fn the_parent_sees_read_only_follow_ups_after_the_experiment_ends(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, 360.);
    for ended in [false, true] {
        let copy = json!({"access":"commands","mode":"read-only+never",
            "system_copy":{"state":"ready","ended":ended,"id":"c-01234567","owner":"child"}});
        drawer.hear(&parent(&task(if ended { "done" } else { "working" }, &copy)));
        let label = row(&mut drawer);
        assert_eq!(label.contains("Commands run as root in the copy"), !ended, "{label}");
        assert_eq!(label.contains("Follow-up messages are read-only."), ended, "{label}");
    }
}

#[gpui::test]
fn only_a_pending_approval_points_both_threads_to_the_protected_prompt(cx: &mut TestAppContext) {
    let hint = "Review the files in the protected prompt";
    for (stage, ended, waiting) in [
        ("asking", false, true),
        ("asking", true, false),
        ("checking", false, false),
    ] {
        let mut drawer = Drawer::open(cx, 360.);
        let copy = json!({"access":"commands","mode":"read-only+never",
            "system_copy":{"state":stage,"ended":ended,"id":"c-01234567","owner":"child","selected":["/etc/issue"]}});
        let state = if ended { "done" } else { "working" };
        drawer.hear(&parent(&task(state, &copy)));
        let label = row(&mut drawer);
        assert_eq!(label.contains(hint), waiting, "{label}");
        assert_eq!(label.contains("over the Agent"), waiting, "{label}");
        assert_eq!(drawer.win.debug_bounds("task-copy-approval").is_some(), waiting);
        let origin = joined(link(), &copy);
        drawer.hear(&threads(json!({}), json!({"mode":"read-only+never","parent":origin})));
        drawer.open_child();
        drawer.hear(
            &json!({"reply":"resumed","thread":"child","mode":"read-only+never","parent":origin,
            "turns":[{"turn":1,"message":"Try the change","state":state}]}),
        );
        assert_eq!(
            drawer.labels().iter().any(|text| text.contains(hint)),
            waiting,
            "{stage} {ended}"
        );
        let tree = crowbar_ui::capture_window_tree(drawer.win).unwrap();
        assert_eq!(
            tree.nodes.iter().any(|(_, n)| n.role() == Role::Status
                && n.label().is_some_and(|text| text.contains("Waiting for your approval")
                    && text.contains("/etc/issue")
                    && text.contains("over the Agent"))),
            waiting,
            "{stage} {ended}"
        );
        assert_eq!(drawer.win.debug_bounds("child-copy-approval").is_some(), waiting);
        assert!(drawer.win.debug_bounds("child-access-limit").is_some());
    }
}

#[test]
fn a_long_selection_leaves_the_approval_and_follow_up_box_visible_at_large_text() {
    let (mut cx, model) = large_text_drawer(child_drawer);
    let mut drawer = Drawer::with_model(&mut cx, 360., model);
    let paths = (0..crowbar_ipc::root_helper::MAX_APPLIED_FILES)
        .map(|n| format!("/etc/notices/long-login-notice-{n}"))
        .collect::<Vec<_>>();
    let copy = json!({"access":"commands","mode":"read-only+never",
        "system_copy":{"state":"asking","id":"c-01234567","owner":"child","selected":paths}});
    let origin = joined(link(), &copy);
    drawer.hear(&parent(&task("working", &copy)));
    drawer.hear(&threads(json!({}), json!({"mode":"read-only+never","parent":origin})));
    drawer.open_child();
    drawer.hear(
        &json!({"reply":"resumed","thread":"child","working":true,"mode":"read-only+never","parent":origin,
        "turns":[{"turn":1,"message":"Try a change","state":"working"}]}),
    );
    for height in [480., 560., 700., 960.] {
        drawer.win.simulate_resize(size(px(360.), px(height)));
        drawer.win.run_until_parked();
        drawer.win.update(gpui::Window::simulate_next_frame);
        let wait = drawer.win.debug_bounds("child-copy-approval").unwrap();
        let limit = drawer.win.debug_bounds("child-access-limit").unwrap();
        let composer = drawer.win.debug_bounds("composer-surround").unwrap();
        assert!(
            wait.bottom() < limit.top() && limit.bottom() < composer.top() && composer.bottom() <= px(height),
            "{height} {wait:?} {limit:?} {composer:?}"
        );
        assert!(
            drawer
                .labels()
                .iter()
                .any(|name| paths.iter().all(|path| name.contains(path))),
            "{height}"
        );
    }
}

#[gpui::test]
fn copying_a_recovery_command_neither_opens_the_task_nor_runs_the_command(cx: &mut TestAppContext) {
    for removed in [false, true] {
        let mut drawer = Drawer::open(cx, 360.);
        drawer.win.simulate_resize(size(px(360.), px(960.)));
        let mut given = task(
            "interrupted",
            &json!({"access":"commands","mode":"read-only+never",
            "system_copy":{"state":"partial","ended":true,"id":"c-01234567","owner":"child","selected":["/etc/issue","/etc/motd"],
            "applied":[{"record":"a-abcdefgh","changed":["/etc/issue"],"unchanged":["/etc/motd"]}]}}),
        );
        if removed {
            given["child"] = Value::Null;
        }
        drawer.hear(&parent(&given));
        drawer.type_draft("Keep this draft.");
        drawer.commands.try_iter().for_each(drop);
        for args in [
            "applied",
            "list",
            "undo a-abcdefgh",
            "changes c-01234567",
            "discard c-01234567",
        ] {
            let command = format!("crowbar system-copy {args}");
            let name = format!("Copy {command}");
            assert!(drawer.shows(&name), "{name} {:?}", drawer.labels());
            if removed {
                drawer.click(&format!("copy-recovery:fix:{args}"));
            } else {
                super::focus_button(drawer.win, &name);
                drawer.win.simulate_keystrokes("enter");
                drawer.win.run_until_parked();
            }
            assert_eq!(
                drawer.win.read_from_clipboard().and_then(|item| item.text()).as_deref(),
                Some(command.as_str())
            );
            assert!(drawer.shows(&format!("Copied {command}")));
            assert_eq!(drawer.draft(), "Keep this draft.");
            assert!(drawer.commands.try_iter().next().is_none(), "{name}");
        }
    }
}

#[gpui::test]
fn recovery_never_offers_commands_for_missing_or_invalid_targets(cx: &mut TestAppContext) {
    for (state, id, record, changed) in [
        ("missing", "c-12345678", "a-abcdefgh", false),
        ("partial", "c-two words", "a-two words", true),
        ("ready", "c-12345678", "a-abcdefgh", false),
    ] {
        let mut drawer = Drawer::open(cx, 360.);
        let files = if changed { vec!["/etc/issue"] } else { Vec::new() };
        let copy = json!({"system_copy":{"state":state,"ended":true,"id":id,"owner":"child",
            "applied":[{"record":record,"changed":files,"unchanged":["/etc/motd"]}]}});
        drawer.hear(&parent(&task("done", &copy)));
        let labels = drawer.labels();
        let offered = |verb: &str| {
            labels
                .iter()
                .any(|name| name.starts_with(&format!("Copy crowbar system-copy {verb}")))
        };
        assert!(!offered("undo"), "{labels:?}");
        for verb in ["changes", "discard"] {
            assert_eq!(offered(verb), state == "ready", "{labels:?}");
        }
        assert_eq!(offered("list"), state != "missing", "{labels:?}");
    }
}

#[gpui::test]
fn open_on_a_system_copy_visits_the_thread_and_disappears_when_selected(cx: &mut TestAppContext) {
    let copy = json!({"access":"commands","mode":"read-only+never",
        "system_copy":{"state":"asking","id":"c-01234567","owner":"child","selected":["/etc/issue"]}});
    let origin = joined(link(), &copy);
    let report = parent(&task("working", &copy));
    for keyboard in [false, true] {
        let mut drawer = Drawer::open(cx, 760.);
        drawer.win.simulate_resize(size(px(760.), px(960.)));
        drawer.hear(&threads(json!({}), json!({"mode":"read-only+never","parent":origin})));
        drawer.hear(&report);
        let open = drawer.win.debug_bounds("open-copy-thread").unwrap();
        if keyboard {
            super::focus_button_matching(drawer.win, "Open system copy c-01234567", |label| {
                label.starts_with("Task 2 · Working · ")
                    && label.contains("System copy c-01234567 · Owner child · Waiting for your approval")
                    && label.ends_with("Owner thread · Save the count")
            });
            drawer.win.simulate_keystrokes("enter");
        } else {
            drawer.win.simulate_click(open.center(), Default::default());
        }
        drawer.win.run_until_parked();
        assert!(drawer.opens("child"));
        drawer.hear(
            &json!({"reply":"resumed","thread":"child","mode":"read-only+never","parent":origin,
            "turns":[{"turn":1,"message":"Try the change","state":"working"}]}),
        );
        drawer.hear(&json!({"reply":"task-parent","thread":"child","parent":report}));
        assert!(drawer.win.debug_bounds("task-copy-owner").is_some());
        assert!(drawer.win.debug_bounds("open-copy-thread").is_none());
    }
}

#[gpui::test]
fn only_the_matching_owner_gets_a_thread_name_below_the_outcome(cx: &mut TestAppContext) {
    for (owner, child, known) in [
        ("child", Some("child"), true),
        ("some-other-thread", Some("child"), false),
        ("child", None, false),
    ] {
        let mut drawer = Drawer::open(cx, 360.);
        let copy = json!({"access":"commands","mode":"read-only+never",
            "child": child.map(|thread| json!({"thread":thread,"turn":1})),
            "system_copy":{"state":"ready","ended":true,"id":"c-01234567","owner":owner}});
        drawer.hear(&threads(json!({}), json!({"mode":"read-only+never"})));
        drawer.hear(&parent(&task("done", &copy)));
        let label = row(&mut drawer);
        assert!(label.contains(&format!("Owner {owner}")), "{label}");
        assert_eq!(label.contains("Owner thread · Save the count"), known, "{label}");
        let outcome = drawer.win.debug_bounds("copy-outcome").unwrap();
        let id = drawer.win.debug_bounds("task-copy-owner").unwrap();
        assert!(outcome.bottom() <= id.top(), "{outcome:?} {id:?}");
        assert_eq!(drawer.win.debug_bounds("copy-owner-title").is_some(), known);
    }
}

#[gpui::test]
fn a_system_copy_names_its_owner_and_what_took_effect_after_the_child_went(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, 360.);
    let copy = json!({"access":"commands","mode":"read-only+never","child":null,
        "system_copy":{"state":"partial","ended":true,"id":"c-01234567","owner":"t-abc123","selected":["/etc/issue","/etc/motd"],
        "applied":[{"record":"a-abcdefgh","changed":["/etc/issue"],"unchanged":["/etc/motd"]}]}});
    drawer.hear(&parent(&task("done", &copy)));
    for width in [360., 760.] {
        drawer.win.simulate_resize(size(px(width), px(960.)));
        drawer.win.run_until_parked();
        let label = row(&mut drawer);
        assert!(label.contains("Thread unavailable"), "{label}");
        assert!(drawer.win.debug_bounds("open-copy-thread").is_none());
        assert!(!label.contains("Follow-up messages are read-only."), "{label}");
        assert!(!label.contains("Commands run as root in the copy"), "{label}");
        for detail in [
            "System copy c-01234567",
            "Owner t-abc123",
            "Applied  /etc/issue",
            "Unchanged  /etc/motd",
            "crowbar system-copy undo a-abcdefgh",
            "crowbar system-copy changes c-01234567",
            "crowbar system-copy discard c-01234567",
        ] {
            assert!(label.contains(detail), "{width} {label}");
        }
        let place = drawer.win.debug_bounds("task-system-copy").unwrap();
        assert!(place.right() <= px(width), "{width} {place:?}");
    }
}

#[test]
fn the_words_for_a_place_stay_whole_and_the_status_stays_in_the_row() {
    let owns = joined(json!({"project":"tide","cwd":COPY}), &made(COPY));
    let shares = json!({"project":"tide","cwd":PARENTS_COPY});
    let owner = joined(shares.clone(), &made(PARENTS_COPY));
    let in_project = json!({"project":"tide","cwd":PROJECT});
    for large in [false, true] {
        let (mut cx, model) = large_text_drawer(child_drawer);
        if !large {
            model.update(&mut cx, |m, _| m.themes = None);
        }
        for (above, child, more, words) in [
            (in_project.clone(), owns.clone(), json!({"copy":made(COPY)}), "Own copy"),
            (owner.clone(), shares.clone(), json!({}), "Parent’s copy"),
            (in_project.clone(), in_project.clone(), json!({}), "Project folder"),
        ] {
            let more = joined(
                more,
                &json!({"purpose":"Save the retry count with the job it belongs to"}),
            );
            model.update(&mut cx, |m, _| {
                for frame in [
                    &projects(),
                    &threads(above.clone(), child.clone()),
                    &parent(&task("done", &more)),
                ] {
                    m.agent.handle_event(parse_agent_event(frame).unwrap());
                }
            });
            let surface = model.clone();
            let (_, win) = cx.add_window_view(|_, cx| {
                super::super::AgentSurface::new(surface, "Virtual-1".into(), 0., 360., false, cx)
            });
            for width in (360..760).step_by(20) {
                win.simulate_resize(size(px(width as f32), px(900.)));
                win.run_until_parked();
                let mark = win.debug_bounds("task-place").unwrap();
                let words_at = win.debug_bounds("task-place-words").unwrap();
                let rest = win.debug_bounds("task-beside-title").unwrap();
                let case = format!("{words} at {width}, large {large}: {mark:?} {words_at:?} {rest:?}");
                assert!(
                    words_at.top() < mark.bottom() && mark.right() <= words_at.left(),
                    "{case}"
                );
                assert!(words_at.right() <= rest.left(), "{case}");
                let status = win.debug_bounds("task-status").unwrap();
                let harness = win.debug_bounds("task-harness").unwrap();
                assert!(
                    (harness.center().y - mark.center().y).abs() <= px(1.),
                    "{case}: {harness:?}"
                );
                assert!(rest.right() <= px(width as f32), "{case}");
                assert!(status.right() <= px(width as f32 - 16.), "{case}: {status:?}");
                assert!(
                    status.left() >= rest.right() || status.top() >= words_at.bottom(),
                    "{case}: {status:?}"
                );
            }
        }
    }
}

#[gpui::test]
fn the_parent_can_open_review_and_both_threads_keep_their_result_after_removal(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, 428.);
    let mut copy = made(COPY);
    let in_project = json!({"project":"tide","cwd":PROJECT});
    let child = |copy: &Value| joined(json!({"project":"tide","cwd":COPY}), copy);
    let done = |copy: &Value| {
        task(
            "done",
            &json!({"copy":copy,"changes":{"reported":["result.txt"],"reported_count":1}}),
        )
    };
    drawer.hear(&projects());
    drawer.hear(&threads(in_project.clone(), child(&copy)));
    drawer.hear(&parent(&done(&copy)));
    assert!(drawer.shows("Review copies for retry"));
    drawer.click("review-group-copies:retry");
    assert!(drawer.shows("Project copies"), "{:?}", drawer.labels());
    drawer.win.simulate_keystrokes("escape");
    assert!(!drawer.shows("Project copies"));
    assert!(row(&mut drawer).contains(ONLY_THERE));
    copy["copy_removed"] = json!(true);
    drawer.hear(&json!({"event":"task","thread":"parent","task":done(&copy)}));
    drawer.hear(&threads(in_project, child(&copy)));
    assert!(!drawer.shows("Review copies for retry"));
    let stale = joined(done(&made(COPY)), &json!({"mode":"ask-first"}));
    drawer.hear(&json!({"event":"task","thread":"parent","task":stale}));
    assert!(!drawer.shows("Review copies for retry"));
    let label = row(&mut drawer);
    assert!(
        label.contains("Copy removed") && label.contains("Changed result.txt."),
        "{label}"
    );
    assert!(!label.contains(ONLY_THERE), "{label}");
    let turns = json!([{"turn":1,"message":"Fix it","state":"done","answer":"The count is saved."}]);
    open_child(&mut drawer, &child(&copy), &turns);
    assert_eq!(
        described(drawer.win, "Copy removed").as_deref(),
        Some(crowbar_protocol::lever::COPY_REMOVED)
    );
    assert!(
        drawer.shows(crowbar_protocol::lever::COPY_REMOVED),
        "{:?}",
        drawer.labels()
    );
}

#[gpui::test]
fn a_finished_task_says_that_its_changes_are_only_in_its_copy(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, 360.);
    let changed = json!({"copy":made(COPY),"changes":{"reported":["worker.py"],"reported_count":1}});
    for width in [360., 900.] {
        drawer.win.simulate_resize(size(px(width), px(720.)));
        for (state, says) in [("working", false), ("done", true)] {
            drawer.hear(&parent(&task(state, &changed)));
            let label = row(&mut drawer);
            assert_eq!(
                label.contains(&format!("Changed worker.py. · {ONLY_THERE}")),
                says,
                "{label}"
            );
            let line = drawer.win.debug_bounds("task-only-in-its-copy");
            assert_eq!(line.is_some(), says, "{state}");
            assert!(line.is_none_or(|line| line.right() <= px(width)), "{line:?}");
        }
    }
}

#[gpui::test]
fn what_changed_in_a_copy_of_its_own_is_told_as_the_work_of_the_task(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, 360.);
    for (alone, says) in [
        (
            false,
            "chapter.txt changed while this thread worked. Lever can’t tell who changed it.",
        ),
        (true, "Changed chapter.txt."),
    ] {
        let changes = json!({"unattributed":["chapter.txt"],"unattributed_count":1,"alone":alone});
        drawer.hear(&parent(&task("done", &json!({"copy":made(COPY),"changes":changes}))));
        let label = row(&mut drawer);
        assert!(label.contains(&format!("{says} · {ONLY_THERE}")), "{label}");
        assert_eq!(label.contains("can’t tell"), !alone, "{label}");
    }
}

#[gpui::test]
fn a_copy_being_made_is_told_as_progress_until_it_is_over(cx: &mut TestAppContext) {
    const SAYS: &str = "Preparing a copy of Tide for the delegate.";
    let note = |id: &str, text: &str| json!({"note":id,"text":text});
    let preparing = joined(note("copies", SAYS), &json!({"progress":true}));
    for ended in [false, true] {
        let mut drawer = Drawer::open(cx, 360.);
        let state = if ended { "done" } else { "working" };
        let resumed = |notes: Value| {
            json!({"reply":"resumed","thread":"parent","mode":"full-access","turns":[
                {"turn":1,"message":"Fix the limit","state":state,"answer":"Given out","notes":notes}]})
        };
        let other = note("other", "The harness began a new session.");
        drawer.hear(&resumed(json!([other])));
        assert!(drawer.win.debug_bounds("note-progress").is_none());
        let told = json!({"event":"note","thread":"parent","turn":1});
        for event in [joined(told, &preparing), resumed(json!([other, preparing]))] {
            drawer.hear(&event);
            let tree = crowbar_ui::capture_window_tree(drawer.win).unwrap();
            let mut said = tree.nodes.iter().filter(|(_, node)| node.label() == Some(SAYS));
            assert_eq!(said.next().map(|(_, node)| node.role()), Some(Role::Status));
            let line = drawer.win.debug_bounds("note-progress").unwrap();
            assert!(line.right() <= px(360.), "{line:?}");
        }
        for gone in ["another", "copies"] {
            let shown = drawer.win.debug_bounds("note-progress").is_some();
            assert!(shown, "{gone}");
            drawer.hear(&json!({"event":"note-gone","thread":"parent","turn":1,"note":gone}));
        }
        assert!(drawer.win.debug_bounds("note-progress").is_none());
        assert!(!drawer.shows(SAYS), "{:?}", drawer.labels());
    }
}

fn open_child(drawer: &mut Drawer<'_>, row: &Value, turns: &Value) {
    drawer.hear(&projects());
    drawer.hear(&threads(json!({"project":"tide","cwd":PROJECT}), row.clone()));
    drawer.open_child();
    drawer.hear(
        &json!({"reply":"resumed","thread":"child","cwd":row["cwd"],"mode":"full-access","parent":link(),"turns":turns}),
    );
}

fn described(win: &mut VisualTestContext, name: &str) -> Option<String> {
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    let mut found = tree.nodes.iter().filter(|(_, node)| node.label() == Some(name));
    found
        .next()
        .map(|(_, node)| node.description().unwrap_or_default().to_owned())
}

#[gpui::test]
fn an_experiment_keeps_its_result_but_loses_root_access_at_the_end(cx: &mut TestAppContext) {
    use crate::agent::slash::{Resolve, resolve};
    use crowbar_protocol::lever::TaskSystemCopy;

    for ended in [false, true] {
        let model = child_drawer(cx);
        let mut drawer = Drawer::with_model(cx, 360., model.clone());
        let origin = joined(
            link(),
            &json!({"access":"commands","mode":"read-only+never",
            "system_copy":{"owner":"child","id":"c-01234567","state":"ready","ended":ended}}),
        );
        drawer.hear(&threads(json!({}), json!({"mode":"read-only+never","parent":origin})));
        drawer.open_child();
        let state = if ended { "done" } else { "working" };
        drawer.hear(
            &json!({"reply":"resumed","thread":"child","mode":"read-only+never","parent":origin,
            "turns":[{"turn":1,"message":"Try the change","state":state}]}),
        );
        for width in [360., 760.] {
            drawer.win.simulate_resize(size(px(width), px(900.)));
            drawer.win.run_until_parked();
            let place = described(drawer.win, "System copy").unwrap();
            assert!(place.contains("System copy c-01234567 · Owner child"), "{place}");
            assert_eq!(place.contains("crowbar system-copy discard c-01234567"), ended);
            assert_eq!(drawer.shows("Root in copy"), !ended, "{:?}", drawer.labels());
            assert!(!drawer.shows("Detach from parent…"));
            let access = if ended { "Read-only commands" } else { "Root in copy" };
            let note = described(drawer.win, access).unwrap();
            assert_eq!(note.contains("Follow-up messages are read-only."), ended, "{note}");
            assert_eq!(note.contains("Commands run as root in the copy"), !ended, "{note}");
            let expected = if ended {
                TaskSystemCopy::FOLLOW_UP
            } else {
                TaskSystemCopy::SCOPE
            };
            assert!(
                drawer.labels().iter().any(|line| line.contains(expected)),
                "{:?}",
                drawer.labels()
            );
            let answer = model.read_with(drawer.win, |m, _| resolve("/mode", m.agent.state()));
            assert!(
                matches!(&answer, Resolve::Refuse(why) if why.contains(expected)),
                "{answer:?}"
            );
        }
    }
}

#[gpui::test]
fn a_recovered_child_names_the_start_once_and_distinguishes_saved_files_from_current_work(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, 360.);
    let point = json!({"thread":"t-book","turn":2});
    let mut row = joined(json!({"project":"tide","cwd":COPY}), &made(COPY));
    row["copy_recovery"] = point.clone();
    open_child(
        &mut drawer,
        &row,
        &json!([{"turn":1,"message":"Check the ending","state":"working"}]),
    );
    let place =
        "Works in its own copy of /work/tide.\n/state/copies/c-one\nBefore turn 2 in t-book\nBranch lever/c-one";
    assert_eq!(described(drawer.win, "Own copy").as_deref(), Some(place));
    let copy = json!({"id":"c-one","project":"tide","key":"k","start":{"recovery-point":point},
        "created_at":1,"files":3,"bytes":9,"source":{"path":PROJECT,"identity":"1:2"},
        "working":{"path":COPY,"identity":"1:3"},"exclusions":[]});
    drawer.happens(AgentEvent::CopyFound(serde_json::from_value(copy).unwrap()));
    assert_eq!(
        described(drawer.win, "Own copy"),
        Some(format!("{place}\nAll saved files were copied."))
    );
}

#[gpui::test]
fn the_header_of_an_open_child_names_the_copy_it_works_in(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, 360.);
    let working = json!([{"turn":1,"message":"Fix it","state":"working"}]);
    let place = "Works in its own copy of /work/tide.\n/state/copies/c-one\nBranch lever/c-one";
    open_child(
        &mut drawer,
        &joined(json!({"project":"tide","cwd":COPY}), &made(COPY)),
        &working,
    );
    assert_eq!(described(drawer.win, "Own copy").as_deref(), Some(place));
    let copy = json!({"id":"c-one","project":"tide","key":"k","start":{"branch":"main"},"created_at":1,"files":3,
        "bytes":9,"source":{"path":PROJECT,"identity":"1:2"},"working":{"path":COPY,"identity":"1:3"},"exclusions":[]});
    drawer.happens(AgentEvent::CopyFound(serde_json::from_value(copy).unwrap()));
    let whole = format!("{place}\nMade from: Branch main\nEverything was copied.");
    for width in [360., 428., 900.] {
        drawer.win.simulate_resize(size(px(width), px(720.)));
        drawer.win.run_until_parked();
        assert_eq!(described(drawer.win, "Own copy").as_ref(), Some(&whole), "{width}");
        let mark = drawer.win.debug_bounds("child-place").unwrap();
        assert!(
            mark.size.width >= px(13.) && mark.right() <= px(width),
            "{width} {mark:?}"
        );
        let words = drawer.win.debug_bounds("child-place-words").unwrap();
        assert!(
            width < 900. || words.top() < mark.bottom(),
            "{width} {mark:?} {words:?}"
        );
    }
    open_child(&mut drawer, &json!({"project":"tide","cwd":PROJECT}), &working);
    assert!(drawer.win.debug_bounds("child-place").is_none());
    let access = described(drawer.win, "Full access").unwrap();
    assert!(access.ends_with("Works in the project folder."), "{access}");
}

#[gpui::test]
fn evidence_of_a_copy_speaks_of_the_project_and_of_the_time_the_copy_was_made(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, 440.);
    let turn = |turn: u64| json!({"turn":turn,"message":"Check it","state":"done","answer":"It resets."});
    let (then, now) = ("12".repeat(20), "34".repeat(20));
    let copied = joined(json!({"project":"tide","cwd":COPY}), &made(COPY));
    let shared = json!({"project":"tide","cwd":PROJECT});
    let project = "The project changed since this copy was made · This answer may be stale";
    let both = "The project and Lever settings changed since this copy was made · This answer may be stale";
    let revision = "Revision changed · This answer may be stale";
    let quiet = "Couldn’t verify the project folder";
    for (row, own, now, folder, settings, title, note) in [
        (&copied, true, &then, Some(true), false, project, None),
        (
            &copied,
            true,
            &now,
            Some(true),
            false,
            project,
            Some("Files in the project changed"),
        ),
        (
            &copied,
            true,
            &now,
            Some(true),
            true,
            both,
            Some("Files in the project and Lever settings changed"),
        ),
        (
            &copied,
            true,
            &now,
            Some(false),
            true,
            both,
            Some("Lever settings changed"),
        ),
        (&copied, true, &now, Some(false), false, project, None),
        (
            &copied,
            true,
            &then,
            None,
            false,
            quiet,
            Some("Project comparison unavailable"),
        ),
        (
            &shared,
            false,
            &then,
            Some(true),
            false,
            "Files changed · This answer may be stale",
            None,
        ),
        (&shared, false, &now, Some(true), false, revision, Some("Files changed")),
        (
            &shared,
            false,
            &now,
            Some(true),
            true,
            revision,
            Some("Files and settings changed"),
        ),
        (
            &shared,
            false,
            &then,
            None,
            false,
            "Couldn’t verify the folder",
            Some("Folder comparison unavailable"),
        ),
    ] {
        open_child(&mut drawer, row, &json!([turn(1), turn(2)]));
        let source = json!({"observed":2,"access":"full-access","revision":then,"folder_changed":folder,
            "settings_changed":settings});
        let record = json!({"reply":"task-evidence","thread":"child","evidence":{"task":"fix","outcome":"done","checked":9,
            "revision":now,"folder":own.then_some(PROJECT),"assigned":{"turn":1,"answer_bytes":9,"source":source}}});
        drawer.hear(&record);
        assert!(drawer.shows(title), "{title}: {:?}", drawer.labels());
        drawer.click("review-evidence");
        drawer.hear(&record);
        let mut shown = |name: &str| {
            let name: &str = name.to_owned().leak();
            drawer.win.debug_bounds(name).is_some()
        };
        assert_eq!(shown("evidence-began:When its copy was made"), own);
        assert_eq!(shown("evidence-began:When it started"), !own);
        assert_eq!(shown("evidence-compared"), own);
        for text in [
            "Files changed",
            "Files and settings changed",
            "Files in the project changed",
            "Files in the project and Lever settings changed",
            "Lever settings changed",
            "Folder comparison unavailable",
            "Project comparison unavailable",
        ] {
            let case = format!("{text}: own {own}, {folder:?}, {settings}, {note:?}");
            assert_eq!(shown(&format!("evidence-note:{text}")), note == Some(text), "{case}");
        }
    }
}

fn card(threads: usize, moves: &str) -> Value {
    json!({"reply":"resumed","thread":"parent","title":"Fix the limit","working":true,
        "turns":[{"turn":1,"state":"working","message":"Fix the limit",
        "requests":[{"request":"give","title":give_work_title(threads),"kind":"other",
            "detail":"Codex · gpt-5.4 · high\n/work/tide\nAccess: Ask first\n\nFix it.","state":"waiting",
            "answers":[{"answer":"once","name":"Allow once"},{"answer":"elsewhere","name":moves},
                {"answer":"no","name":"Decline"}]}]}]})
}

const MOVES: [&str; 3] = [
    "Allow in separate copies",
    "Allow in the project folder",
    "Allow in the shared copy",
];

fn card_drawer<'a>(
    cx: &'a mut TestAppContext,
    model: &Entity<crate::model::Model>,
    card: &Value,
) -> (Entity<super::super::AgentSurface>, &'a mut VisualTestContext) {
    model.update(cx, |m, _| {
        m.agent.handle_event(parse_agent_event(card).unwrap());
    });
    let surface = model.clone();
    cx.add_window_view(|_, cx| super::super::AgentSurface::new(surface, "Virtual-1".into(), 0., 360., false, cx))
}

#[test]
fn a_card_with_three_answers_shows_and_names_each_at_every_size() {
    for large in [false, true] {
        for moves in MOVES {
            let (mut cx, model) = large_text_drawer(child_drawer);
            if !large {
                model.update(&mut cx, |m, _| m.themes = None);
            }
            let (view, win) = card_drawer(&mut cx, &model, &card(2, moves));
            for (width, height) in [
                (213., 240.),
                (320., 480.),
                (360., 480.),
                (360., 900.),
                (428., 900.),
                (900., 860.),
            ] {
                win.simulate_resize(size(px(width), px(height)));
                win.run_until_parked();
                let case = format!("{moves}, {width} by {height}, large {large}");
                let mut last = px(0.);
                for (key, label) in [("once", "Allow once"), ("elsewhere", moves), ("no", "Decline")] {
                    let at = control_bounds(&view, win, &format!("answer:give:{key}"));
                    let at = at.unwrap_or_else(|| panic!("{case}: {label} is clipped"));
                    assert!(at.right() <= px(width) && at.bottom() <= px(height), "{case}: {at:?}");
                    let place = at.top() + at.left() / 10.;
                    assert!(place > last, "{case}: {label} out of order");
                    last = place;
                    let tree = crowbar_ui::capture_window_tree(win).unwrap();
                    let named =
                        |node: &gpui::accesskit::Node| node.role() == Role::Button && node.label() == Some(label);
                    assert_eq!(
                        tree.nodes.iter().filter(|(_, node)| named(node)).count(),
                        1,
                        "{case}: {label}"
                    );
                }
                assert!(win.debug_bounds("permission-warning").is_none(), "{case}");
                assert!(win.debug_bounds("decision-caption:Choose").is_none(), "{case}");
            }
        }
    }
}

#[gpui::test]
fn the_keyboard_can_choose_a_system_copy_without_granting_the_original_access(cx: &mut TestAppContext) {
    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    let mut ask = card(1, MOVES[0]);
    let choices = ask["turns"][0]["requests"][0]["answers"].as_array_mut().unwrap();
    choices.insert(2, json!({"answer":"in-system-copy","name":"Allow in a system copy"}));
    for width in [360., 760.] {
        let model = child_drawer(cx);
        let (view, win) = card_drawer(cx, &model, &ask);
        win.simulate_resize(size(px(width), px(900.)));
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        win.run_until_parked();
        win.update(gpui::Window::simulate_next_frame);
        let at = control_bounds(&view, win, "answer:give:in-system-copy").unwrap();
        assert!(at.right() <= px(width) && at.bottom() <= px(900.), "{width} {at:?}");
        super::focus_button(win, "Allow in a system copy");
        win.simulate_keystrokes("enter");
        win.run_until_parked();
        model.read_with(win, |m, _| {
            let ask = &m.agent.state().turns()[0].requests[0];
            assert_eq!(ask.sending.as_deref(), Some("in-system-copy"));
        });
    }
}

fn system_copy_card(brief: &str, moves: Option<&str>) -> Value {
    let mut ask = card(1, moves.unwrap_or_default());
    let request = &mut ask["turns"][0]["requests"][0];
    request["detail"] = json!(format!(
        "{brief}\n\n{}",
        crowbar_protocol::lever::TaskSystemCopy::PLACEMENT
    ));
    let choices = request["answers"].as_array_mut().unwrap();
    choices.insert(2, json!({"answer":"in-system-copy","name":"Allow in a system copy"}));
    if moves.is_none() {
        choices.remove(1);
    }
    ask
}

#[test]
fn recovery_keeps_the_outcome_and_copy_controls_in_view_at_large_text() {
    let copy = json!({"purpose":"Try a login notice","access":"commands","mode":"read-only+never",
        "child":{"thread":"t-d746ce823bd9","turn":1},
        "group":"g-notice","group_purpose":"Login notice",
        "system_copy":{"state":"partial","ended":true,"id":"c-7f3a91d2","owner":"t-d746ce823bd9",
        "selected":["/etc/issue","/etc/motd"],
        "applied":[{"record":"a-52anm465","changed":["/etc/issue"],"unchanged":["/etc/motd"]}]}});
    let request = json!({"reply":"resumed","thread":"parent","working":true,
        "turns":[{"turn":1,"state":"working","message":"Try a new login notice. Show me the files before applying them.",
        "tasks":[task("interrupted", &copy)]}]});
    for width in [360., 760.] {
        let (mut cx, model) = large_text_drawer(child_drawer);
        let (view, win) = card_drawer(&mut cx, &model, &request);
        super::projects::deliver(
            &view,
            win,
            threads(
                json!({}),
                json!({"thread":"t-d746ce823bd9","title":"Try a login notice"}),
            ),
        );
        win.simulate_resize(size(px(width), px(960.)));
        win.run_until_parked();
        win.update(gpui::Window::simulate_next_frame);
        let area = view.read_with(win, |v, _| v.frame.borrow().thread_area.unwrap());
        let open = win.debug_bounds("open-copy-thread").unwrap();
        let place = win.debug_bounds("task-place-words").unwrap();
        assert!(open.left() >= place.right() || open.top() >= place.bottom());
        let tree = crowbar_ui::capture_window_tree(win).unwrap();
        assert!(
            tree.nodes
                .iter()
                .any(|(_, n)| n.label().is_some_and(|label| label.starts_with("Parent working"))),
            "{width}"
        );
        let task = control_bounds(&view, win, "task:fix").unwrap();
        assert!(task.is_contained_within(&area), "{width} {task:?} in {area:?}");
        let owner = win.debug_bounds("copy-owner-title").unwrap();
        let selection = win.debug_bounds("copy-files:Selected").unwrap();
        assert!(selection.bottom() < owner.top() && owner.bottom() <= task.bottom());
        assert!(selection.right() <= task.right() - px(10.), "{selection:?} {task:?}");
        assert!(
            tree.nodes
                .iter()
                .any(|(_, n)| n.label() == Some("Copy a terminal command"))
        );
        let mut bounds = |args: &str, purpose: &str| {
            let command = format!("Copy crowbar system-copy {args}");
            assert!(
                tree.nodes.iter().any(|(_, n)| n.role() == Role::Button
                    && n.label() == Some(&command)
                    && n.description() == Some(purpose)),
                "{width} {command} {purpose}"
            );
            let key = format!("copy-recovery:fix:{args}");
            let button = control_bounds(&view, win, &key).unwrap_or_else(|| panic!("{width} {key}"));
            assert!(
                button.is_contained_within(&area),
                "{width} {key} {button:?} in {area:?}"
            );
            button
        };
        let applied = bounds("applied", "Check applied files");
        let list = bounds("list", "Check if it’s still available");
        let changes = bounds("changes c-7f3a91d2", "Review changes");
        let undo = bounds("undo a-52anm465", "Undo applied files");
        let discard = bounds("discard c-7f3a91d2", "Discard the copy");
        for check in [applied, list, changes] {
            assert!(check.bottom() < undo.top(), "{width} {check:?} {undo:?}");
        }
        assert!(
            discard.top() - undo.bottom() > undo.top() - changes.bottom(),
            "{width} {changes:?} {undo:?} {discard:?}"
        );
    }
}

#[test]
fn a_system_copy_card_names_the_actual_default_at_every_height() {
    for (moves, first, action, second, other) in [
        (
            Some(MOVES[0]),
            "In this folder",
            "Edit this folder",
            Some("Allow in a project copy"),
            "Edit a project copy",
        ),
        (
            Some(MOVES[1]),
            "In a project copy",
            "Edit a project copy",
            Some(MOVES[1]),
            "Edit project folder",
        ),
        (
            Some(MOVES[2]),
            "In a project copy",
            "Edit a project copy",
            Some(MOVES[2]),
            "Edit shared copy",
        ),
        (None, "As shown", "As shown", None, ""),
    ] {
        let (mut cx, model) = large_text_drawer(child_drawer);
        let (view, win) = card_drawer(&mut cx, &model, &system_copy_card("Check it.", moves));
        for height in [480_u16, 900, 960] {
            let viewport = size(px(360.), px(f32::from(height)));
            win.simulate_resize(viewport);
            win.run_until_parked();
            win.update(gpui::Window::simulate_next_frame);
            let tree = crowbar_ui::capture_window_tree(win).unwrap();
            let label = format!("Allow once · {first}");
            for (key, name, effect) in [
                ("once", Some(label.as_str()), action),
                ("elsewhere", second, other),
                (
                    "in-system-copy",
                    Some("Allow in a system copy"),
                    "Root in a system copy",
                ),
                ("no", Some("Decline"), "Decline"),
            ] {
                let Some(name) = name else { continue };
                let at = control_bounds(&view, win, &format!("answer:give:{key}")).unwrap();
                assert!(
                    at.right() <= viewport.width && at.bottom() <= viewport.height,
                    "{height} {at:?}"
                );
                let button = tree
                    .nodes
                    .iter()
                    .find(|(_, n)| n.role() == Role::Button && n.label() == Some(name))
                    .unwrap_or_else(|| panic!("{moves:?} {name} {height}"));
                if effect != name {
                    assert_eq!(button.1.description(), Some(effect), "{moves:?} {key} {height}");
                }
                if height == 960 || at.size.width > viewport.width / 2. {
                    let line = view.read_with(win, |v, cx| v.palette(cx).interface.line(18.));
                    assert!(at.size.height < line * 2., "{moves:?} {effect} {height} {at:?}");
                }
            }
        }
    }
}

#[test]
fn a_short_system_copy_brief_and_the_access_explanation_fit_above_all_four_answers() {
    use crowbar_protocol::lever::TaskSystemCopy;
    let brief = "OpenCode · Sonnet · high\n/home/crowbar/checkouts/tide\nAccess: Ask first\nAsks before commands and edits unless already allowed.\n\nTry a new login notice. Show me the files before applying them.";
    let ask = system_copy_card(brief, Some(MOVES[0]));
    for width in [360., 760.] {
        let (mut cx, model) = large_text_drawer(child_drawer);
        let (view, win) = card_drawer(&mut cx, &model, &ask);
        win.simulate_resize(size(px(width), px(960.)));
        win.run_until_parked();
        win.update(gpui::Window::simulate_next_frame);
        let tree = crowbar_ui::capture_window_tree(win).unwrap();
        let bounds = |label| {
            tree.nodes
                .iter()
                .find(|(_, n)| n.label() == Some(label))
                .unwrap()
                .1
                .bounds()
                .unwrap()
        };
        let details = bounds("Request details");
        let placement = bounds(TaskSystemCopy::PLACEMENT);
        let text = bounds(brief);
        let scale = win.update(|w, _| f64::from(w.scale_factor()));
        let physical = |value: gpui::Pixels| f64::from(f32::from(value)) * scale;
        let end = win.debug_bounds("request-detail").unwrap().bottom();
        assert!(details.y0 <= placement.y0 && placement.y1 <= text.y0);
        assert!(
            physical(end) <= details.y1 + 1.,
            "{width}: {details:?} {placement:?} {text:?} {end:?}"
        );
        for key in ["once", "elsewhere", "in-system-copy", "no"] {
            let at = control_bounds(&view, win, &format!("answer:give:{key}")).unwrap();
            assert!(
                physical(at.top()) >= details.y1 && at.right() <= px(width) && at.bottom() <= px(960.),
                "{width} {key} {at:?}"
            );
        }
    }
}

#[test]
fn a_system_copy_choice_shows_the_limits_before_the_long_brief_and_keeps_the_answers_reachable() {
    use crowbar_protocol::lever::TaskSystemCopy;
    let brief = format!(
        "OpenCode · Sonnet · high\n/home/crowbar/checkouts/tide\nAccess: Ask first\n\n{}Check the ending.",
        "Read the notes. ".repeat(60)
    );
    let ask = system_copy_card(&brief, Some(MOVES[0]));
    for (width, height) in [(360., 960.), (760., 960.), (360., 480.)] {
        let (mut cx, model) = large_text_drawer(child_drawer);
        cx.update(crate::ui::bind_keys);
        cx.update(crate::composer::bind);
        let (view, win) = card_drawer(&mut cx, &model, &ask);
        win.simulate_resize(size(px(width), px(height)));
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        win.run_until_parked();
        win.update(gpui::Window::simulate_next_frame);
        let tree = crowbar_ui::capture_window_tree(win).unwrap();
        for label in [TaskSystemCopy::PLACEMENT, &brief] {
            assert!(
                tree.nodes.iter().any(|(_, n)| n.label() == Some(label)),
                "{width} by {height}"
            );
        }
        let details = tree
            .nodes
            .iter()
            .find(|(_, n)| n.label() == Some("Request details"))
            .unwrap()
            .1
            .bounds()
            .unwrap();
        let scale = win.update(|w, _| f64::from(w.scale_factor()));
        let physical = |value: gpui::Pixels| f64::from(f32::from(value)) * scale;
        let placement = win.debug_bounds("system-copy-option").unwrap();
        let text = win.debug_bounds("request-detail").unwrap();
        assert!(placement.bottom() <= text.top() && physical(text.bottom()) > details.y1);
        if height >= 960. {
            assert!(
                physical(placement.top()) >= details.y0 && physical(placement.bottom()) <= details.y1,
                "{width} {placement:?} {details:?}"
            );
            let line = view.read_with(win, |v, cx| v.palette(cx).interface.line(17.));
            assert!(
                physical(text.top() + px(8.) + line * 3.) <= details.y1,
                "Access outside {details:?} at {width}: {text:?}"
            );
        }
        for key in ["once", "elsewhere", "in-system-copy", "no"] {
            let at = control_bounds(&view, win, &format!("answer:give:{key}")).unwrap();
            assert!(
                at.right() <= px(width) && at.bottom() <= px(height),
                "{width} by {height} {key} {at:?}"
            );
        }
        super::asks::focus_request_details(win);
        win.simulate_keystrokes("end");
        win.run_until_parked();
        let bottom = win.debug_bounds("request-detail").unwrap().bottom();
        assert!(
            physical(bottom) <= details.y1 + 1.,
            "{width} by {height}: {bottom:?} {details:?}"
        );
        win.simulate_keystrokes("home");
        win.run_until_parked();
        assert_eq!(win.debug_bounds("system-copy-option").unwrap(), placement);
        win.update(gpui::Window::simulate_next_frame);
        win.simulate_keystrokes("alt-3");
        win.run_until_parked();
        model.read_with(win, |m, _| {
            assert_eq!(
                m.agent.state().turns()[0].requests[0].sending.as_deref(),
                Some("in-system-copy")
            );
        });
    }
}

#[test]
fn the_system_copy_and_its_access_fit_in_both_threads_at_large_text() {
    for ended in [false, true] {
        let (mut cx, model) = large_text_drawer(child_drawer);
        let line = model.read_with(&cx, |m, _| m.palette().interface.line(17.));
        let mut drawer = Drawer::with_model(&mut cx, 360., model);
        let copy = json!({"access":"commands","mode":"read-only+never",
            "purpose":"Try a login notice",
            "system_copy":{"state":"ready","ended":ended,"id":"c-01234567","owner":"t-d746ce823bd9"}});
        let state = if ended { "done" } else { "working" };
        drawer.hear(&parent(&task(state, &copy)));
        drawer.win.simulate_resize(size(px(360.), px(960.)));
        drawer.win.run_until_parked();
        let place = drawer.win.debug_bounds("task-place-words").unwrap();
        let access = drawer
            .win
            .debug_bounds(if ended {
                "task-read-only-words"
            } else {
                "task-copy-root-words"
            })
            .unwrap();
        let facts = drawer.win.debug_bounds("task-system-copy").unwrap();
        let owner = drawer.win.debug_bounds("task-copy-owner").unwrap();
        assert!(
            owner.size.height <= line && facts.intersect(&owner) == owner,
            "{owner:?} in {facts:?}"
        );
        assert!(
            access.right() <= px(344.) && access.bottom() <= facts.top(),
            "{place:?} {access:?} {facts:?}"
        );
        assert!(
            place.right() <= access.left() || place.bottom() <= access.top(),
            "{place:?} {access:?}"
        );
        let origin = joined(
            link(),
            &json!({"access":"commands","mode":"read-only+never","system_copy":copy["system_copy"]}),
        );
        drawer.hear(&threads(json!({}), json!({"mode":"read-only+never","parent":origin})));
        drawer.open_child();
        drawer.hear(
            &json!({"reply":"resumed","thread":"child","mode":"read-only+never","parent":origin,
            "instance":"work","model":"Sonnet 5.5","effort":"high",
            "turns":[{"turn":1,"message":"Try the change","state":state}]}),
        );
        let mark = drawer.win.debug_bounds("child-place").unwrap();
        let words = drawer.win.debug_bounds("child-place-words").unwrap();
        assert_eq!(mark.intersect(&words), words, "{mark:?} {words:?}");
    }
}

#[gpui::test]
fn the_keyboard_reaches_and_gives_each_of_the_three_answers(cx: &mut TestAppContext) {
    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    let answers = [("once", "Allow once"), ("elsewhere", MOVES[0]), ("no", "Decline")];
    for width in [360., 900.] {
        for (index, (answer, name)) in answers.into_iter().enumerate() {
            for shortcut in [false, true] {
                let model = child_drawer(cx);
                let (view, win) = card_drawer(cx, &model, &card(2, MOVES[0]));
                win.simulate_resize(size(px(width), px(900.)));
                win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
                win.run_until_parked();
                win.update(gpui::Window::simulate_next_frame);
                if shortcut {
                    win.simulate_keystrokes(["alt-1", "alt-2", "alt-3"][index]);
                } else {
                    let first = super::focus_button(win, "Decline");
                    let more = answers.len() - 1 - index;
                    for _ in 0..more {
                        win.simulate_keystrokes("shift-tab");
                        win.update(gpui::Window::simulate_next_frame);
                        win.run_until_parked();
                    }
                    let tree = crowbar_ui::capture_window_tree(win).unwrap();
                    let focused = tree.nodes.iter().find(|(id, _)| *id == tree.focus).unwrap();
                    assert_eq!(focused.1.label(), Some(name), "{first} steps, then {more}");
                    win.simulate_keystrokes("enter");
                }
                win.run_until_parked();
                model.read_with(win, |m, _| {
                    let request = &m.agent.state().turns()[0].requests[0];
                    assert_eq!(request.sending.as_deref(), Some(answer), "{width} {name} {shortcut}");
                });
            }
        }
    }
}

#[gpui::test]
fn a_parent_shown_beside_its_child_compares_the_childs_access_with_its_own(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, 1280.);
    drawer.win.simulate_resize(size(px(1280.), px(900.)));
    let less = task("done", &json!({"mode":"ask-first"}));
    drawer.hear(&threads(json!({}), json!({"mode":"ask-first"})));
    drawer.open_child();
    drawer.hear(
        &json!({"reply":"resumed","thread":"child","mode":"ask-first","parent":link(),
        "turns":[{"turn":1,"message":"Fix it","state":"done","answer":"Fixed."}]}),
    );
    drawer.hear(&json!({"reply":"task-parent","thread":"child","parent":parent(&less)}));
    let label = row(&mut drawer);
    assert!(label.contains("Access: Ask first."), "{label}");
}
