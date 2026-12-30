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
