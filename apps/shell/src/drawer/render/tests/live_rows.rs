// SPDX-License-Identifier: MIT
use super::{
    click_drawer_control, focus_button,
    projects::{control_bounds, deliver, has},
    review_drawer, text_size,
    visible_turns::wheel_at,
};
use crate::drawer::{AgentSurface, render::live_rows::NAME_AFTER};
use gpui::{Entity, Pixels, Role, TestAppContext, VisualTestContext, point, px, size};
use serde_json::{Value, json};
use std::time::Duration;

const STATUS: &str = "working-footer:1";
const BURST: &str = "burst:first";

struct Drawer<'a> {
    view: Entity<AgentSurface>,
    win: &'a mut VisualTestContext,
    order: u64,
}

impl<'a> Drawer<'a> {
    fn open(cx: &'a mut TestAppContext, mode: &str, text: u8) -> Self {
        cx.update(crate::ui::bind_keys);
        let model = review_drawer(cx);
        model.update(cx, |m, _| {
            m.agent.handle_intent(crate::agent::AgentIntent::DrawerOpened);
            let mut catalog = crate::theme_catalog::fallback(false, None).saved.catalog;
            catalog.active = crate::theme::embedded(&m.preferences);
            catalog.active.text_size = text_size(text);
            m.themes = Some(catalog);
        });
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., 1280., false, cx));
        win.simulate_resize(size(px(420.), px(780.)));
        let mut drawer = Self { view, win, order: 1 };
        let answer = "Every step of the plan has a note beside it. ".repeat(60);
        drawer.send(json!({
            "reply":"resumed","thread":"parent","working":true,"turns":[{
                "turn":1,"state":"working","message":"Check the machine","mode":mode,"answer":answer,
                "started":crate::agent::unix_now() - 20,
                "acts":[{"act":"first","kind":"command","title":"pwd","state":"done","at":answer.len(),"order":1}]
            }]
        }));
        drawer.win.update(|w, cx| {
            drawer.view.update(cx, |v, _| v.scroll_to_bottom = true);
            w.refresh();
        });
        drawer.win.run_until_parked();
        assert!(drawer.at_end());
        drawer
    }

    fn send(&mut self, message: Value) {
        deliver(&self.view, self.win, message);
        self.win.update(gpui::Window::simulate_next_frame);
        self.win.run_until_parked();
    }

    fn event(&mut self, mut event: Value) {
        self.order += 1;
        event["thread"] = "parent".into();
        event["turn"] = 1.into();
        event["order"] = self.order.into();
        self.send(event);
    }

    fn act(&mut self, id: &str, title: &str, state: &str) {
        self.event(json!({"event":"act","act":id,"kind":"command","title":title,"state":state}));
    }

    fn wait(&mut self, time: Duration) {
        self.win.executor().advance_clock(time);
        self.win.run_until_parked();
    }

    fn top(&mut self, control: &str) -> Pixels {
        control_bounds(&self.view, self.win, control)
            .unwrap_or_else(|| panic!("Missing {control}"))
            .top()
    }

    fn shows(&mut self, text: &str) -> bool {
        crowbar_ui::capture_window_tree(self.win)
            .unwrap()
            .nodes
            .iter()
            .any(|(_, node)| node.label().is_some_and(|label| label.contains(text)))
    }

    fn at_end(&mut self) -> bool {
        self.view.read_with(self.win, |v, _| v.near_bottom())
    }

    fn status_is_a_button(&mut self) -> bool {
        control_bounds(&self.view, self.win, STATUS).is_some()
    }
}

#[gpui::test]
fn quick_commands_never_move_the_conversation_or_show_their_names(cx: &mut TestAppContext) {
    for mode in ["full-access", "ask-first"] {
        let mut drawer = Drawer::open(cx, mode, 13);
        let place = drawer.top(BURST);
        for n in 0..8 {
            let (id, title) = (format!("quick-{n}"), format!("date +{n}"));
            for state in ["pending", "working"] {
                drawer.act(&id, &title, state);
                drawer.wait(NAME_AFTER / 4);
                assert_eq!(drawer.top(BURST), place, "{mode} {id} {state}");
                assert!(!drawer.shows(&title), "{mode} {id} {state}");
            }
            drawer.act(&id, &title, "done");
            assert_eq!(drawer.top(BURST), place, "{mode} {id} done");
            drawer.wait(NAME_AFTER * 2);
            assert_eq!(drawer.top(BURST), place, "{mode} after {id}");
        }
        assert!(drawer.shows("Ran 9 commands"));
        assert!(!drawer.status_is_a_button());
    }
}

#[gpui::test]
fn room_for_the_live_rows_stays_between_acts_and_goes_once_with_the_reply(cx: &mut TestAppContext) {
    for text in [11, 13, 20] {
        let mut drawer = Drawer::open(cx, "full-access", text);
        let before = drawer.top(BURST);
        drawer.act("long", "make all", "working");
        drawer.wait(NAME_AFTER);
        assert!(drawer.shows("Running make all"));
        let place = drawer.top(BURST);
        assert!(place < before);
        assert!(drawer.at_end());

        drawer.act("long", "make all", "done");
        assert!(!drawer.shows("Running make all"));
        assert_eq!(drawer.top(BURST), place, "after a long command at {text}");

        drawer.event(json!({"event":"compaction","compaction":"c","state":"in-progress"}));
        assert!(drawer.shows("Compacting"));
        assert_eq!(drawer.top(BURST), place, "while compacting at {text}");
        drawer.event(json!({"event":"compaction","compaction":"c","state":"completed"}));
        let compacted = drawer.top(BURST);

        drawer.event(json!({"event":"thought","thought":"t","text":"Weighing the results"}));
        assert!(drawer.shows("Weighing the results"));
        assert_eq!(drawer.top(BURST), compacted, "while reasoning at {text}");
        drawer.act("second", "make check", "working");
        drawer.wait(NAME_AFTER);
        let both = drawer.top(BURST);
        assert!(both < compacted);
        drawer.act("second", "make check", "done");
        let settled = drawer.top(BURST);
        drawer.event(json!({"event":"thought","thought":"u","text":"Reading the log"}));
        assert_eq!(drawer.top(BURST), settled);
        drawer.act("third", "make install", "working");
        drawer.wait(NAME_AFTER);
        assert!(drawer.shows("Reading the log") && drawer.shows("Running make install"));
        assert_eq!(drawer.top(BURST), settled, "reasoning and a command at {text}");
        drawer.act("third", "make install", "done");
        assert_eq!(drawer.top(BURST), settled);

        assert!(drawer.status_is_a_button());
        drawer.event(json!({"event":"text","text":"All of it passed."}));
        assert!(!drawer.status_is_a_button());
        assert!(drawer.at_end());
        drawer.event(json!({"event":"done"}));
        assert!(!drawer.shows("Working"));
        assert!(drawer.at_end());
    }
}

#[gpui::test]
fn a_quick_command_leaves_the_row_of_the_one_still_running(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, "full-access", 13);
    drawer.act("long", "make all", "working");
    drawer.wait(NAME_AFTER);
    click_drawer_control(&drawer.view, drawer.win, "act:long");
    let lines = (1..60).map(|n| format!("line {n}\n")).collect::<String>();
    drawer.event(json!({"event":"act-output","act":"long","text":lines}));
    let offset = |drawer: &mut Drawer<'_>| {
        drawer.view.read_with(drawer.win, |v, _| {
            v.live_tails().borrow().get("live-act:long").unwrap().handle.offset()
        })
    };
    drawer.view.read_with(drawer.win, |v, _| {
        let tails = v.live_tails().borrow();
        tails["live-act:long"].handle.set_offset(point(px(0.), px(-40.)));
    });
    drawer.wait(Duration::ZERO);
    let place = drawer.top("act:long");
    drawer.act("quick", "date", "working");
    assert!(drawer.shows("Running make all") && !drawer.shows("Running date"));
    assert_eq!(drawer.top("act:long"), place);
    assert_eq!(offset(&mut drawer), point(px(0.), px(-40.)));
    drawer.act("quick", "date", "done");
    assert!(drawer.shows("Running make all"));
    assert_eq!(drawer.top("act:long"), place);
    assert_eq!(offset(&mut drawer), point(px(0.), px(-40.)));
}

#[gpui::test]
fn a_reader_above_the_end_keeps_their_place_as_rows_come_and_go(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, "full-access", 13);
    drawer.act("long", "make all", "working");
    drawer.wait(NAME_AFTER);
    wheel_at(drawer.win, point(px(200.), px(300.)), 120.);
    let offset = |drawer: &mut Drawer<'_>| drawer.view.read_with(drawer.win, |v, _| v.thread_scroll().offset());
    let place = offset(&mut drawer);
    assert!(!drawer.at_end());
    drawer.act("long", "make all", "done");
    assert_eq!(offset(&mut drawer), place);
    drawer.act("next", "make check", "working");
    drawer.wait(NAME_AFTER);
    assert_eq!(offset(&mut drawer), place);
    drawer.act("next", "make check", "done");
    drawer.event(json!({"event":"text","text":"All of it passed."}));
    assert_eq!(offset(&mut drawer), place);
}

#[gpui::test]
fn the_status_keeps_focus_and_its_fold_between_commands(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, "full-access", 13);
    drawer.act("long", "make all", "working");
    drawer.wait(NAME_AFTER);
    let open = drawer.top(BURST);
    drawer
        .win
        .update(|w, cx| w.focus(&drawer.view.read(cx).focus.clone(), cx));
    focus_button(drawer.win, "Running make all");
    drawer.win.simulate_keystrokes("shift-tab");
    drawer.act("long", "make all", "done");
    let focused = |drawer: &mut Drawer<'_>, expanded| {
        let tree = crowbar_ui::capture_window_tree(drawer.win).unwrap();
        tree.nodes.iter().any(|(id, node)| {
            *id == tree.focus
                && node.role() == Role::Button
                && node.label().is_some_and(|label| label.starts_with("Working · "))
                && node.is_expanded() == Some(expanded)
        })
    };
    assert!(focused(&mut drawer, true));
    super::press_and_hold(drawer.win, "enter");
    assert!(focused(&mut drawer, false));
    let folded = drawer.top(BURST);
    assert!(folded > open);
    drawer.act("quick", "date", "working");
    assert!(!drawer.shows("Running date"));
    drawer.wait(NAME_AFTER);
    assert!(drawer.shows("Running date"));
    assert_eq!(drawer.top(BURST), folded);
    drawer.act("quick", "date", "done");
    assert!(focused(&mut drawer, false));
    assert_eq!(drawer.top(BURST), folded);
}

#[gpui::test]
fn a_command_that_needs_an_answer_shows_at_once_and_a_run_of_preparing_ones_shows_in_time(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, "ask-first", 13);
    for n in 0..4 {
        drawer.act(&format!("empty-{n}"), "shell", "pending");
        assert!(!drawer.shows("Preparing a command"), "{n}");
        drawer.wait(NAME_AFTER / 4);
    }
    assert!(drawer.shows("Preparing a command"));
    drawer.act("empty-4", "shell", "pending");
    assert!(drawer.shows("Preparing a command"));
    drawer.act("empty-4", "rm notes.txt", "pending");
    assert!(drawer.shows("rm notes.txt"));

    drawer.act("asks", "printf OK", "pending");
    assert!(!drawer.shows("printf OK"));
    drawer.event(
        json!({"event":"request","request":"ask","act":"asks","kind":"command","title":"Run a command",
        "detail":"printf OK","answers":[{"answer":"once","name":"Allow once"},{"answer":"no","name":"Reject"}]}),
    );
    assert!(drawer.shows("printf OK"));
    assert!(has(drawer.win, Role::Button, "Allow once"));
}
