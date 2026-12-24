// SPDX-License-Identifier: MIT
use super::{
    click_drawer_control, focus_button, press_and_hold,
    projects::{control_bounds, deliver, has},
    review_drawer, text_size,
    visible_turns::wheel_at,
};
use crate::drawer::{AgentSurface, live_rows::NAME_AFTER};
use gpui::{Entity, Pixels, Role, TestAppContext, VisualTestContext, point, px, size};
use serde_json::{Value, json};
use std::time::Duration;

const WARNING: &str = "You can’t recall the brief or files sent to a Model.";
const ASKED: &str = "# Check the *worker*\n\nRead `retry.py` and see [the notes](https://example.org/notes).\n\n\
    ![chart](https://example.org/chart.png)\n\n- one\n- two\n- three\n- four\n- five\n- six\n\n## Last heading";
const FOOTER: &str = "working-footer:helper";

struct Drawer<'a> {
    view: Entity<AgentSurface>,
    win: &'a mut VisualTestContext,
}

impl<'a> Drawer<'a> {
    fn open(cx: &'a mut TestAppContext, width: f32, text: u8) -> Self {
        cx.update(crate::ui::bind_keys);
        cx.update(crate::composer::bind);
        let model = review_drawer(cx);
        model.update(cx, |m, _| {
            m.agent.handle_intent(crate::agent::AgentIntent::DrawerOpened);
            m.preferences.reduced_motion = false;
            let mut catalog = crate::theme_catalog::fallback(false, None).saved.catalog;
            catalog.active = crate::theme::embedded(&m.preferences);
            catalog.active.text_size = text_size(text);
            m.themes = Some(catalog);
        });
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., 1600., false, cx));
        win.simulate_resize(size(px(width), px(780.)));
        Self { view, win }
    }

    fn child(cx: &'a mut TestAppContext, width: f32) -> Self {
        let mut drawer = Self::open(cx, width, 13);
        drawer.win.simulate_resize(size(px(width), px(1000.)));
        drawer.view.update_in(drawer.win, |v, w, cx| {
            v.action(crate::agent::ThreadAction::Open("child".into()), w, cx);
        });
        drawer.send(json!({"reply":"resumed","thread":"child","title":"Check the tests",
            "parent":{"thread":"parent","turn":1,"group":"check","task":"test","access":"files-only"},
            "turns":[{"turn":1,"message":ASKED,"state":"done","answer":"The limit holds."}]}));
        drawer
    }

    fn subagent(cx: &'a mut TestAppContext, width: f32, text: u8, subagent: Value) -> Self {
        let mut drawer = Self::open(cx, width, text);
        drawer.resume(subagent);
        drawer.click("subagent:helper");
        drawer
    }

    fn resume(&mut self, mut subagent: Value) {
        subagent["subagent"] = "helper".into();
        subagent["title"] = "Check the worker".into();
        self.send(json!({"reply":"resumed","thread":"parent","working":true,"turns":[{
            "turn":1,"state":"working","message":"Look into it","answer":"","mode":"full-access","subagents":[subagent]
        }]}));
    }

    fn send(&mut self, message: Value) {
        deliver(&self.view, self.win, message);
        self.settle();
    }

    fn settle(&mut self) {
        self.win.update(gpui::Window::simulate_next_frame);
        self.win.run_until_parked();
    }

    fn act(&mut self, id: &str, title: &str, state: &str) {
        self.send(
            json!({"event":"subagent-act","thread":"parent","turn":1,"subagent":"helper","act":id,
            "kind":"command","title":title,"state":state}),
        );
    }

    fn says(&mut self, text: &str) {
        self.send(
            json!({"event":"subagent-text","thread":"parent","turn":1,"subagent":"helper","role":"answer","text":text}),
        );
    }

    fn wait(&mut self, time: Duration) {
        self.win.executor().advance_clock(time);
        self.settle();
    }

    fn click(&mut self, control: &str) {
        click_drawer_control(&self.view, self.win, control);
        self.settle();
    }

    fn shown(&mut self, control: &str) -> bool {
        control_bounds(&self.view, self.win, control).is_some()
    }

    fn top(&mut self, control: &str) -> Pixels {
        control_bounds(&self.view, self.win, control)
            .unwrap_or_else(|| panic!("Missing {control}"))
            .top()
    }

    fn said(&mut self) -> Vec<String> {
        crowbar_ui::capture_window_tree(self.win)
            .unwrap()
            .nodes
            .iter()
            .filter_map(|(_, node)| node.label().or_else(|| node.value()).map(str::to_owned))
            .collect()
    }

    fn says_on_screen(&mut self, text: &str) -> bool {
        self.said().iter().any(|said| said.contains(text))
    }

    fn words(&mut self, scope: &str) -> Vec<String> {
        self.view.read_with(self.win, |v, _| {
            v.selection_frame_handles()
                .1
                .borrow()
                .scope_segments(scope)
                .iter()
                .map(|segment| segment.display_text.clone())
                .collect()
        })
    }

    fn expanded(&mut self, name: &str) -> Option<bool> {
        crowbar_ui::capture_window_tree(self.win)
            .unwrap()
            .nodes
            .iter()
            .find(|(_, node)| node.role() == Role::Button && node.label().is_some_and(|label| label.starts_with(name)))
            .unwrap_or_else(|| panic!("Missing {name}"))
            .1
            .is_expanded()
    }

    fn has_keyboard(&mut self, name: &str) -> bool {
        let tree = crowbar_ui::capture_window_tree(self.win).unwrap();
        tree.nodes
            .iter()
            .any(|(id, node)| *id == tree.focus && node.label().is_some_and(|label| label.starts_with(name)))
    }

    fn left_below(&mut self) -> Pixels {
        self.view.read_with(self.win, |v, _| {
            let scroll = &v.scroll.subagent.handle;
            scroll.max_offset().y + scroll.offset().y
        })
    }

    fn folds_with_the_keyboard(&mut self, name: &str) {
        self.win.update(|w, cx| w.focus(&self.view.read(cx).focus.clone(), cx));
        for _ in 0..40 {
            self.win.simulate_keystrokes("tab");
            self.settle();
            if self.has_keyboard(name) {
                break;
            }
        }
        assert!(self.has_keyboard(name), "Tab reaches {name}");
        let open = self.expanded(name).unwrap();
        for (key, open) in [("enter", !open), ("space", open)] {
            press_and_hold(self.win, key);
            self.settle();
            assert_eq!(self.expanded(name), Some(open), "{key} on {name}");
            assert!(self.has_keyboard(name), "{key} leaves the keyboard on {name}");
        }
    }
}

fn helper(state: &str, messages: Value, acts: Value) -> Value {
    json!({"state":state,"started":crate::agent::unix_now() - 20,"messages":messages,"acts":acts})
}

fn long_answer() -> String {
    (1..=60)
        .map(|n| format!("Note {n} on the worker."))
        .collect::<Vec<_>>()
        .join("\n\n")
}

#[gpui::test]
fn a_brief_is_one_line_until_it_opens_as_markdown_with_its_warning(cx: &mut TestAppContext) {
    let mut drawer = Drawer::child(cx, 420.);
    let row = "Brief · Check the *worker*";
    assert_eq!(drawer.expanded(row), Some(false));
    assert!(!drawer.says_on_screen(WARNING));
    assert!(drawer.words("assignment-1").is_empty());
    assert!(!drawer.says_on_screen("Review brief"));

    drawer.click("brief:1");
    assert_eq!(drawer.expanded(row), Some(true));
    assert!(has(drawer.win, Role::Label, WARNING));
    let words = drawer.words("assignment-1");
    assert_eq!(words[0], "Check the worker");
    assert_eq!(words[1], "Read retry.py and see the notes (example.org/…).");
    assert!(words[2].contains("chart"), "a picture shows as its link: {words:?}");
    assert_eq!(words.last().map(String::as_str), Some("…"));
    assert!(!words.iter().any(|word| word == "Last heading"));

    assert_eq!(drawer.expanded("Show all of it"), Some(false));
    drawer.click("brief-whole:1");
    assert_eq!(drawer.expanded("All of it"), Some(true));
    assert_eq!(
        drawer.words("assignment-1").last().map(String::as_str),
        Some("Last heading")
    );
    drawer.click("brief-whole:1");
    drawer.click("brief:1");
    assert_eq!(drawer.expanded(row), Some(false));
    assert!(!drawer.says_on_screen(WARNING) && !drawer.shown("brief-whole:1"));

    drawer.folds_with_the_keyboard(row);
    drawer.click("brief:1");
    focus_button(drawer.win, "Show all of it");
    for (key, name) in [("enter", "All of it"), ("space", "Show all of it")] {
        press_and_hold(drawer.win, key);
        drawer.settle();
        assert!(drawer.has_keyboard(name), "{key}");
    }
}

#[gpui::test]
fn a_prompts_row_shows_no_hidden_characters_and_only_its_name_when_nothing_is_readable(cx: &mut TestAppContext) {
    let messages = json!([
        {"role":"prompt","text":"\u{202e}# Check \u{2066}gnp.exe\u{7}\u{1b}"},
        {"role":"answer","text":"Done."},
        {"role":"prompt","text":"\u{202e}\u{7}\n\u{200b}"}]);
    let mut drawer = Drawer::subagent(cx, 420., 13, helper("done", messages, json!([])));
    assert_eq!(drawer.expanded("Prompt · Check gnp.exe"), Some(false));
    assert!(has(drawer.win, Role::Button, "Prompt"));
}

#[gpui::test]
fn each_prompt_of_a_subagent_that_was_asked_again_folds_by_itself_in_its_place(cx: &mut TestAppContext) {
    for (width, text) in [(420., 13), (320., 20), (1100., 13)] {
        let messages = json!([{"role":"prompt","text":ASKED},{"role":"answer","text":"The limit holds."},
            {"role":"prompt","text":"Now run the tests"},{"role":"answer","text":"They pass."}]);
        let acts = json!([
            {"act":"read","kind":"read","title":"retry.py","state":"done","at":0},
            {"act":"run","kind":"command","title":"make check","state":"done","at":16}]);
        let mut drawer = Drawer::subagent(cx, width, text, helper("done", messages.clone(), acts.clone()));
        let (first, second) = ("prompt:helper:0", "prompt:helper:2");
        let places = [first, "burst:read", second, "burst:run"].map(|control| drawer.top(control));
        assert!(places.is_sorted(), "{width} {text}: {places:?}");
        assert_eq!(drawer.expanded("Prompt · Check the *worker*"), Some(false));
        assert_eq!(drawer.expanded("Prompt · Now run the tests"), Some(false));
        assert!(drawer.words("sub-prompt-helper-0").is_empty());

        drawer.click(second);
        assert_eq!(drawer.words("sub-prompt-helper-2"), ["Now run the tests"]);
        assert!(!drawer.shown("prompt-whole:helper:2"), "a short prompt shows whole");
        assert!(drawer.words("sub-prompt-helper-0").is_empty());
        assert!(!drawer.says_on_screen(WARNING));
        drawer.click(first);
        assert!(drawer.shown("prompt-whole:helper:0"));

        drawer.resume(helper("done", messages, acts));
        assert_eq!(drawer.words("sub-prompt-helper-0")[0], "Check the worker");
        assert_eq!(drawer.words("sub-prompt-helper-2"), ["Now run the tests"]);
        drawer.resume(json!({"state":"done"}));
        drawer.view.read_with(drawer.win, |v, cx| {
            assert_eq!(v.model.read(cx).agent.render_snapshot().open_briefs.len(), 2);
        });
        drawer.send(json!({"reply":"resumed","thread":"parent","turns":[{"turn":1,"message":"Look","state":"done"}]}));
        drawer.view.read_with(drawer.win, |v, cx| {
            assert!(v.model.read(cx).agent.render_snapshot().open_briefs.is_empty());
        });
    }
}

#[gpui::test]
fn a_new_prompt_comes_below_the_work_before_it_and_leaves_open_rows_open(cx: &mut TestAppContext) {
    let started = json!([{"role":"prompt","text":"Check the worker","order":0},
        {"role":"answer","text":"Reading it.","order":1}]);
    let read = json!({"act":"read","kind":"read","title":"retry.py","state":"done","at":11,"order":2});
    let run = json!({"act":"run","kind":"command","title":"make check","state":"done","at":11,"order":5});
    let mut drawer = Drawer::subagent(cx, 1100., 13, helper("working", started, json!([read])));
    let (first, second, third) = ("prompt:helper:0", "prompt:helper:2", "prompt:helper:3");
    drawer.click(first);
    drawer.click("burst:read");
    let live = |event: &str, mut fields: Value| {
        for (name, value) in [("event", json!(event)), ("thread", json!("parent")), ("turn", json!(1))] {
            fields[name] = value;
        }
        fields["subagent"] = "helper".into();
        fields
    };
    let asked = |order: u64, text: &str| live("subagent-text", json!({"role":"prompt","text":text,"order":order}));
    drawer.send(asked(3, "Now run"));
    drawer.click(second);
    drawer.send(asked(3, " the tests"));
    drawer.send(asked(4, "And the lints"));
    drawer.send(live("subagent-act", run.clone()));
    let messages = json!([{"role":"prompt","text":"Check the worker","order":0},
        {"role":"answer","text":"Reading it.","order":1},
        {"role":"prompt","text":"Now run the tests","order":3},{"role":"prompt","text":"And the lints","order":4}]);
    for refreshed in [false, true] {
        if refreshed {
            drawer.resume(helper("working", messages.clone(), json!([read, run])));
        }
        let places = [first, "burst:read", second, third, "burst:run"].map(|control| drawer.top(control));
        assert!(places.is_sorted_by(|a, b| a < b), "{refreshed}: {places:?}");
        assert_eq!(drawer.words("sub-prompt-helper-0"), ["Check the worker"]);
        assert_eq!(drawer.words("sub-prompt-helper-2"), ["Now run the tests"]);
        assert_eq!(drawer.expanded("Prompt · And the lints"), Some(false));
        assert_eq!(drawer.expanded("Read 1 file"), Some(true));
        assert_eq!(drawer.words("sub-helper-0"), ["Reading it."]);
    }
}

#[gpui::test]
fn a_subagents_acts_fold_into_runs_between_what_it_says(cx: &mut TestAppContext) {
    let detail = (1..=30).map(|n| format!("line {n}")).collect::<Vec<_>>().join("\n");
    let messages = json!([{"role":"answer","text":"Reading it.\n\nThe limit holds."}]);
    let acts = json!([
        {"act":"one","kind":"command","title":"make","state":"done","at":0,"detail":detail},
        {"act":"two","kind":"command","title":"make check","state":"failed","at":0},
        {"act":"three","kind":"read","title":"retry.py","state":"done","at":0},
        {"act":"four","kind":"read","title":"store.py","state":"done","at":11}]);
    let mut drawer = Drawer::subagent(cx, 1100., 13, helper("done", messages, acts));
    let run = "Ran 2 commands and read 1 file";
    assert_eq!(drawer.expanded(run), Some(false));
    assert_eq!(drawer.expanded("Read 1 file"), Some(false));
    assert!(!drawer.shown("act:one"));
    assert_eq!(drawer.words("sub-helper-0"), ["Reading it."]);
    assert_eq!(drawer.words("sub-helper-1"), ["The limit holds."]);
    let line = |drawer: &mut Drawer<'_>, scope: &str| {
        drawer.view.read_with(drawer.win, |v, _| {
            v.selection_frame_handles().1.borrow().scope_segments(scope)[0]
                .bounds
                .size
                .height
        })
    };
    assert_eq!(line(&mut drawer, "sub-helper-0"), line(&mut drawer, "sub-helper-1"));

    drawer.click("burst:one");
    drawer.click("act:one");
    assert!(!drawer.words("act-detail:one")[0].contains("line 30"));
    drawer.click("act-whole:one");
    assert!(drawer.words("act-detail:one")[0].contains("line 30"));
    drawer.folds_with_the_keyboard(run);
}

#[gpui::test]
fn what_a_subagent_shows_stands_between_its_runs_in_order(cx: &mut TestAppContext) {
    let place = json!({"jump":{"citation":{"window":"0x2","page":4},"instance":vec![7;32]}}).to_string();
    let act = |id: &str| json!({"act":id,"kind":"command","title":"make","state":"done","at":0});
    let acts = json!([
        act("one"),
        {"act":"rec","kind":crowbar_protocol::lever::RECORDING_ACT,"title":"Recording Files","state":"done","at":0,
            "detail":json!({"what":"Files","path":"/t/a.mp4","length_ms":4000}).to_string()},
        act("two"),
        {"act":"card","kind":crowbar_protocol::viewer::INSPECT,"title":"Inspect in Viewer","state":"done","at":0,
            "detail":place},
        act("three"),
        {"act":"draw","kind":"generate_image","title":"Generate image","state":"done","at":0,"generated_image":{
            "id":"sunset","mime_type":"image/jpeg","width":1536,"height":1024,
            "source":{"provider":"Studio"},"model":"illustrator","thumbnail_base64":""}},
        act("four")]);
    let mut drawer = Drawer::subagent(cx, 1100., 13, helper("done", json!([]), acts));
    let controls = [
        "burst:one",
        "viewer-inspect:rec",
        "burst:two",
        "viewer-inspect:card",
        "burst:three",
        "image-viewer:sunset",
        "burst:four",
    ];
    let places = controls.map(|control| drawer.top(control));
    assert!(places.is_sorted_by(|a, b| a < b), "{places:?}");
}

#[gpui::test]
fn a_working_subagent_has_the_threads_live_footer_below_its_work(cx: &mut TestAppContext) {
    let messages = json!([{"role":"prompt","text":"Check it"}]);
    let done = json!([{"act":"first","kind":"command","title":"pwd","state":"done","at":0}]);
    let mut drawer = Drawer::subagent(cx, 420., 13, helper("working", messages, done));
    assert!(drawer.says_on_screen("Working · 2") && !drawer.shown(FOOTER));

    drawer.act("quick", "date", "working");
    assert!(!drawer.says_on_screen("Running date"));
    drawer.act("quick", "date", "done");
    drawer.act("long", "make all", "working");
    drawer.wait(NAME_AFTER);
    assert!(drawer.says_on_screen("Running make all"));
    assert!(drawer.says_on_screen("Ran 2 commands"));
    assert!(drawer.top(FOOTER) > drawer.top("burst:first"));
    assert!(drawer.view.read_with(drawer.win, |v, _| v.shimmer_ticking()));

    drawer.click("act:long");
    drawer.send(
        json!({"event":"subagent-act","thread":"parent","turn":1,"subagent":"helper","act":"long",
        "kind":"command","title":"make all","state":"working","detail":"building\nlinking"}),
    );
    assert!(drawer.words("act-detail:long")[0].contains("linking"));

    drawer.folds_with_the_keyboard("Working · ");
    drawer.click(FOOTER);
    assert_eq!(drawer.expanded("Working · "), Some(false));
    assert!(drawer.says_on_screen("s · Running make all") && !drawer.shown("act:long"));
    drawer.act("long", "make all", "working");
    assert_eq!(drawer.expanded("Working · "), Some(false));
    drawer.click(FOOTER);

    let request = |state: &str| {
        json!({"event":"request","thread":"parent","turn":1,"request":"ask","subagent":"helper",
            "act":"asks","kind":"command","title":"Run a command","detail":"rm notes","state":state,"answer":"once",
            "answers":[{"answer":"once","name":"Allow once"},{"answer":"no","name":"Reject"}]})
    };
    drawer.act("long", "make all", "done");
    drawer.act("asks", "rm notes", "pending");
    drawer.send(request("waiting"));
    assert_eq!(drawer.expanded("Waiting for you"), Some(true));
    assert!(drawer.says_on_screen("Wants to run rm notes"));
    drawer.send(request("answered"));
    drawer.act("asks", "rm notes", "done");
    drawer.says("The limit holds.");
    assert!(drawer.says_on_screen("Replying · "));

    drawer.send(
        json!({"event":"subagent","thread":"parent","turn":1,"subagent":"helper",
        "title":"Check the worker","state":"done"}),
    );
    assert!(!drawer.shown(FOOTER) && !drawer.says_on_screen("Replying"));
}

#[gpui::test]
fn the_pane_follows_new_output_until_the_person_scrolls_up(cx: &mut TestAppContext) {
    for width in [420., 1100.] {
        let messages = json!([{"role":"prompt","text":"Check it"},{"role":"answer","text":long_answer()}]);
        let mut drawer = Drawer::subagent(cx, width, 13, helper("working", messages, json!([])));
        assert!(drawer.left_below() <= px(2.), "a subagent at work opens at its newest");
        drawer.says("\n\nOne more note.");
        drawer.act("long", "make all", "working");
        drawer.wait(NAME_AFTER);
        assert!(drawer.left_below() <= px(2.));
        drawer.win.simulate_resize(size(px(width - 40.), px(600.)));
        drawer.settle();
        assert!(drawer.left_below() <= px(2.), "a new size leaves it at the end");

        wheel_at(drawer.win, point(px(width - 160.), px(300.)), 200.);
        let place = drawer.top("prompt:helper:0");
        assert!(drawer.left_below() > px(100.));
        drawer.says("\n\nAnd another.");
        drawer.act("long", "make all", "done");
        drawer.says("\n\nAnd a last one.");
        assert!(drawer.left_below() > px(100.));
        assert_eq!(drawer.top("prompt:helper:0"), place);
        assert!(has(drawer.win, Role::Heading, "Check the worker"));

        drawer.win.simulate_keystrokes("end");
        drawer.settle();
        drawer.says("\n\nAt the end again.");
        assert!(drawer.left_below() <= px(2.));
    }
}

#[gpui::test]
fn a_request_that_opens_over_the_pane_leaves_it_at_the_end(cx: &mut TestAppContext) {
    let messages = json!([{"role":"prompt","text":"Check it"},{"role":"answer","text":long_answer()}]);
    let mut drawer = Drawer::subagent(cx, 420., 13, helper("working", messages, json!([])));
    drawer.send(
        json!({"event":"request","thread":"parent","turn":1,"request":"ask","subagent":"helper",
        "kind":"command","title":"Run a command","detail":"rm notes","state":"waiting",
        "answers":[{"answer":"once","name":"Allow once"},{"answer":"no","name":"Reject"}]}),
    );
    assert!(drawer.left_below() <= px(2.));
    let height = |drawer: &mut Drawer<'_>| {
        drawer
            .view
            .read_with(drawer.win, |v, _| v.frame.borrow().subagent_area.unwrap().size.height)
    };
    let open = height(&mut drawer);
    for _ in 0..2 {
        drawer.view.update_in(drawer.win, |v, w, cx| {
            v.dispatch_intent(crate::agent::AgentIntent::AskToggleCollapsed, w, cx);
        });
        drawer.settle();
        assert!(drawer.left_below() <= px(2.));
        assert!(height(&mut drawer) >= open);
    }
    assert_eq!(height(&mut drawer), open);
}

#[gpui::test]
fn the_keyboard_brings_a_row_out_of_sight_into_view(cx: &mut TestAppContext) {
    let messages = json!([{"role":"prompt","text":ASKED},{"role":"answer","text":long_answer()}]);
    let acts = json!([{"act":"last","kind":"command","title":"make","state":"done","at":100_000}]);
    let mut drawer = Drawer::subagent(cx, 420., 13, helper("done", messages, acts));
    drawer.click("prompt:helper:0");
    for (name, control) in [
        ("Ran 1 command", "burst:last"),
        ("Show all of it", "prompt-whole:helper:0"),
        ("Prompt · Check the *worker*", "prompt:helper:0"),
    ] {
        focus_button(drawer.win, name);
        drawer.settle();
        let row = control_bounds(&drawer.view, drawer.win, control).unwrap();
        let area = drawer
            .view
            .read_with(drawer.win, |v, _| v.frame.borrow().subagent_area.unwrap());
        assert!(
            row.top() >= area.top() && row.bottom() <= area.bottom(),
            "{name}: {row:?} {area:?}"
        );
    }
}

#[gpui::test]
fn opening_a_row_leaves_it_under_the_pointer_and_a_finished_subagent_opens_at_its_start(cx: &mut TestAppContext) {
    let messages = json!([{"role":"prompt","text":ASKED},{"role":"answer","text":long_answer()}]);
    let mut drawer = Drawer::subagent(cx, 420., 13, helper("done", messages, json!([])));
    let place = drawer.top("prompt:helper:0");
    drawer.click("prompt:helper:0");
    assert_eq!(drawer.top("prompt:helper:0"), place);
    drawer.resume(helper("working", json!([{"role":"prompt","text":ASKED}]), json!([])));
    let place = drawer.top("prompt:helper:0");
    drawer.click("prompt:helper:0");
    drawer.click("prompt:helper:0");
    drawer.click("prompt-whole:helper:0");
    assert_eq!(drawer.top("prompt:helper:0"), place);
}
