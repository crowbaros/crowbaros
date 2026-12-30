// SPDX-License-Identifier: MIT
use super::{
    child_drawer, click_drawer_control, focus_button,
    projects::{control_bounds, deliver, has},
    text_size,
    visible_turns::wheel_at,
};
use crate::drawer::{
    AgentSurface,
    live_rows::{LiveRows, NAME_AFTER},
};
use gpui::{Entity, Pixels, Role, TestAppContext, VisualTestContext, point, px, size};
use serde_json::{Value, json};
use std::time::Duration;

const STATUS: &str = "working-footer:1";
const BURST: &str = "burst:first";

struct Drawer<'a> {
    view: Entity<AgentSurface>,
    win: &'a mut VisualTestContext,
    turn: u64,
    order: u64,
}

impl<'a> Drawer<'a> {
    fn open(cx: &'a mut TestAppContext, mode: &str, text: u8) -> Self {
        cx.update(crate::ui::bind_keys);
        let model = child_drawer(cx);
        model.update(cx, |m, _| {
            m.agent.handle_intent(crate::agent::AgentIntent::DrawerOpened);
            let mut catalog = crate::theme_catalog::fallback(false, None).saved.catalog;
            catalog.active.text_size = text_size(text);
            m.themes = Some(catalog);
        });
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., 1280., false, cx));
        win.simulate_resize(size(px(420.), px(780.)));
        let mut drawer = Self {
            view,
            win,
            turn: 1,
            order: 1,
        };
        drawer.resume(mode);
        drawer
    }

    fn resume(&mut self, mode: &str) {
        let answer = "Every step of the plan has a note beside it. ".repeat(60);
        let mut turns: Vec<_> = (1..self.turn)
            .map(|turn| json!({"turn":turn,"state":"done","message":"Look again","answer":answer}))
            .collect();
        turns.push(json!({
            "turn":self.turn,"state":"working","message":"Check the machine","mode":mode,"answer":answer,
            "started":crate::agent::unix_now() - 20,
            "acts":[{"act":"first","kind":"command","title":"pwd","state":"done","at":answer.len(),"order":1}]
        }));
        self.send(json!({"reply":"resumed","thread":"parent","working":true,"turns":turns}));
        self.win.update(|w, cx| {
            self.view.update(cx, |v, _| v.scroll_to_bottom = true);
            w.refresh();
        });
        self.win.run_until_parked();
        assert!(self.at_end());
    }

    fn send(&mut self, message: Value) {
        deliver(&self.view, self.win, message);
        self.win.update(gpui::Window::simulate_next_frame);
        self.win.run_until_parked();
    }

    fn event(&mut self, mut event: Value) {
        self.order += 1;
        event["thread"] = "parent".into();
        event["turn"] = self.turn.into();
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

#[test]
fn the_status_keeps_focus_and_its_fold_between_commands() {
    for text in [13, 20] {
        let platform = gpui_platform::current_platform(true);
        let mut cx = TestAppContext::build_with_text_system(gpui::TestDispatcher::new(0), None, platform.text_system());
        cx.update(crowbar_ui::load_fonts);
        let mut drawer = Drawer::open(&mut cx, "full-access", text);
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
        for (id, command) in [
            ("quick", "date"),
            ("check", "cargo test --locked -p crowbaros-shell drawer::render::tests"),
        ] {
            drawer.act(id, command, "working");
            let running = format!("Running {command}");
            assert!(!drawer.shows(&running));
            drawer.wait(NAME_AFTER);
            assert!(drawer.shows(&running));
            assert_eq!(drawer.top(BURST), folded);
            drawer.act(id, command, "done");
            assert!(focused(&mut drawer, false));
            assert_eq!(drawer.top(BURST), folded);
        }
    }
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
    assert!(!drawer.shows("Preparing a command") && !drawer.shows("rm notes.txt"));
    drawer.wait(NAME_AFTER);
    assert!(drawer.shows("rm notes.txt"));

    drawer.act("asks", "printf OK", "pending");
    assert!(!drawer.shows("printf OK"));
    drawer.event(
        json!({"event":"request","request":"ask","act":"asks","kind":"command","title":"Run a command",
        "detail":"printf OK","answers":[{"answer":"once","name":"Allow once"},{"answer":"no","name":"Reject"}]}),
    );
    assert!(drawer.shows("printf OK"));
    assert!(has(drawer.win, Role::Button, "Allow once"));

    drawer.act("second", "printf TWO", "pending");
    drawer.event(
        json!({"event":"request","request":"later","act":"second","kind":"command","title":"Run a command",
        "detail":"printf TWO","answers":[{"answer":"once","name":"Allow once"},{"answer":"no","name":"Reject"}]}),
    );
    assert!(drawer.shows("Wants to run printf TWO"));
}

#[test]
fn only_the_timer_shows_a_row_however_late_it_comes() {
    let turn = |state: &str| {
        crate::agent::wire::parse_turn(&json!({
            "turn":1,"state":"working","message":"Check the machine",
            "acts":[{"act":"long","kind":"command","title":"make all","state":state}]
        }))
        .unwrap()
    };
    let start = std::time::Instant::now();
    let mut rows = LiveRows::default();
    let idle = turn("done");
    assert!(!rows.follow(std::slice::from_ref(&idle), None, start));
    let busy = turn("working");
    assert!(rows.follow(std::slice::from_ref(&busy), None, start));
    assert!(!rows.follow(std::slice::from_ref(&busy), None, start + NAME_AFTER * 9));
    assert!(rows.holds(&busy, None, &busy.acts[0]));
    assert!(!rows.reveal(start + NAME_AFTER / 2));
    assert!(rows.holds(&busy, None, &busy.acts[0]));
    assert!(rows.reveal(start + NAME_AFTER));
    assert!(!rows.holds(&busy, None, &busy.acts[0]));
    assert!(!rows.reveal(start + NAME_AFTER));
}

#[test]
fn a_timer_left_from_another_thread_has_nothing_to_show() {
    let turn = |acts: Value| {
        crate::agent::wire::parse_turn(&json!({"turn":1,"state":"working","message":"Check it","acts":acts})).unwrap()
    };
    let act = |id: &str| json!([{"act":id,"kind":"command","title":"make all","state":"working"}]);
    let start = std::time::Instant::now();
    let mut rows = LiveRows::default();
    rows.follow(&[turn(json!([]))], None, start);
    assert!(rows.follow(&[turn(act("left"))], None, start));
    rows.clear();
    assert!(!rows.follow(&[turn(act("opened"))], None, start));
    assert!(!rows.reveal(start + NAME_AFTER));
}

#[test]
fn every_held_act_stays_out_of_the_footer_and_the_timeline() {
    let acts = ["a", "b", "c", "d"].map(|id| json!({"act":id,"kind":"read","title":id,"state":"working","at":0}));
    let turn = crate::agent::wire::parse_turn(&json!({
        "turn":1,"state":"working","message":"Check it","answer":"",
        "acts":acts
    }))
    .unwrap();
    for mask in 0..16_u8 {
        let hold = |id: &str| mask & (1 << (id.as_bytes()[0] - b'a')) != 0;
        let footer = turn.live_footer_without(|act| hold(&act.id)).unwrap();
        let shown: Vec<_> = turn.acts.iter().filter(|act| !hold(&act.id)).collect();
        assert_eq!(footer.act, shown.last().copied(), "{mask:04b}");
        assert_eq!(footer.held.len(), mask.count_ones() as usize);
        let settled: usize = turn
            .timeline_settled(Some(&footer), None)
            .iter()
            .map(|item| match item {
                crate::agent::TimelineItem::WorkBurst { entries, .. } => entries.len(),
                _ => 0,
            })
            .sum();
        assert_eq!(settled, shown.len().saturating_sub(1), "{mask:04b}");
    }
}

#[gpui::test]
fn text_from_before_the_rows_does_not_release_their_room(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, "full-access", 13);
    let turn = |state: &str, answer: &str| {
        json!({"reply":"resumed","thread":"parent","working":true,"turns":[{
            "turn":1,"state":"working","message":"Check the machine","answer":answer,
            "acts":[{"act":"first","kind":"command","title":"pwd","state":"done"},
                {"act":"long","kind":"command","title":"make all","state":state}]
        }]})
    };
    let answer = "Every step of the plan has a note beside it. ".repeat(60);
    drawer.send(turn("working", &answer));
    drawer.wait(NAME_AFTER);
    assert!(drawer.shows("Running make all"));
    let place = drawer.top(BURST);
    drawer.send(turn("done", &answer));
    assert_eq!(drawer.top(BURST), place);
    assert!(drawer.status_is_a_button());
    drawer.send(turn("done", &format!("{answer} All of it passed.")));
    assert!(!drawer.status_is_a_button());
}

#[gpui::test]
fn work_beside_a_waiting_request_leaves_the_conversation_still(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, "ask-first", 13);
    drawer.act("asks", "printf OK", "pending");
    drawer.event(
        json!({"event":"request","request":"ask","act":"asks","kind":"command","title":"Run a command",
        "detail":"printf OK","answers":[{"answer":"once","name":"Allow once"},{"answer":"no","name":"Reject"}]}),
    );
    drawer.wait(NAME_AFTER);
    let read = |drawer: &mut Drawer<'_>, id: &str, state: &str| {
        drawer.event(json!({"event":"act","act":id,"kind":"read","title":format!("{id}.txt"),"state":state}));
    };
    let place = drawer.top(BURST);
    for id in ["one", "two"] {
        read(&mut drawer, id, "working");
        assert!(!drawer.shows(id));
        assert_eq!(drawer.top(BURST), place);
        read(&mut drawer, id, "done");
        assert_eq!(drawer.top(BURST), place);
    }
    read(&mut drawer, "three", "working");
    drawer.wait(NAME_AFTER);
    assert!(drawer.shows("Reading three.txt"));
    let named = drawer.top(BURST);
    assert!(named < place);
    read(&mut drawer, "three", "done");
    assert!(drawer.shows("Waiting for permission"));
    assert_eq!(drawer.top(BURST), named);
    read(&mut drawer, "four", "working");
    drawer.wait(NAME_AFTER);
    assert_eq!(drawer.top(BURST), named);
}

#[gpui::test]
fn a_command_named_long_after_it_was_prepared_does_not_flash_its_name(cx: &mut TestAppContext) {
    for mode in ["full-access", "ask-first"] {
        let mut drawer = Drawer::open(cx, mode, 13);
        drawer.act("late", "shell", "pending");
        drawer.wait(NAME_AFTER * 2);
        assert!(drawer.shows("Preparing a command"));
        let place = drawer.top(BURST);
        drawer.act("late", "date", "working");
        assert!(!drawer.shows("date"));
        assert_eq!(drawer.top(BURST), place);
        drawer.act("late", "date", "done");
        assert_eq!(drawer.top(BURST), place);
    }
}

#[gpui::test]
fn a_long_thread_keeps_the_room_when_the_keyboard_or_a_scroll_redraws_it(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, "full-access", 13);
    drawer.turn = 21;
    drawer.resume("full-access");
    let list = |drawer: &mut Drawer<'_>| drawer.view.read_with(drawer.win, |v, _| v.scroll.active.is_list());
    assert!(list(&mut drawer));
    drawer.act("long", "make all", "working");
    drawer.wait(NAME_AFTER);
    let place = drawer.top(BURST);
    drawer.act("long", "make all", "done");
    assert_eq!(drawer.top(BURST), place);

    let middle = point(px(200.), px(300.));
    wheel_at(drawer.win, middle, 5000.);
    assert!(control_bounds(&drawer.view, drawer.win, BURST).is_none());
    wheel_at(drawer.win, middle, -6000.);
    drawer.wait(Duration::ZERO);
    assert_eq!(drawer.top(BURST), place);

    drawer
        .win
        .update(|w, cx| w.focus(&drawer.view.read(cx).focus.clone(), cx));
    drawer.win.simulate_keystrokes("shift-tab");
    for _ in 0..2 {
        drawer.win.update(|w, _| w.refresh());
        drawer.win.run_until_parked();
    }
    assert!(!list(&mut drawer));
    assert_eq!(drawer.top(BURST), place);
    assert!(control_bounds(&drawer.view, drawer.win, "working-footer:21").is_some());
}

#[gpui::test]
fn a_command_that_began_while_the_drawer_was_away_shows_at_once(cx: &mut TestAppContext) {
    use crate::agent::AgentIntent;
    let mut drawer = Drawer::open(cx, "full-access", 13);
    let intent = |drawer: &mut Drawer<'_>, intent| {
        drawer.view.update(drawer.win, |v, cx| {
            v.model.update(cx, |m, _| m.agent.handle_intent(intent));
            cx.notify();
        });
        drawer.win.run_until_parked();
    };
    intent(&mut drawer, AgentIntent::DrawerClosed);
    drawer.act("long", "make all", "working");
    intent(&mut drawer, AgentIntent::DrawerOpened);
    assert!(drawer.shows("Running make all"));
}

#[gpui::test]
fn a_reply_that_began_beside_a_command_releases_the_room_when_the_command_ends(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, "full-access", 13);
    drawer.act("long", "make all", "working");
    drawer.wait(NAME_AFTER);
    drawer.event(json!({"event":"text","text":"All of it passed."}));
    assert!(drawer.shows("Running make all"));
    drawer.act("long", "make all", "done");
    assert!(!drawer.status_is_a_button());
    assert!(drawer.at_end());
}

#[gpui::test]
fn a_quick_command_allowed_after_a_long_look_neither_moves_the_conversation_nor_shows_its_name(
    cx: &mut TestAppContext,
) {
    let mut drawer = Drawer::open(cx, "ask-first", 13);
    let place = drawer.top(BURST);
    let request = |drawer: &mut Drawer<'_>, state: &str, answer: Value| {
        drawer.event(
            json!({"event":"request","request":"ask","act":"asks","kind":"command","title":"Run a command",
            "detail":"date","state":state,"answer":answer,
            "answers":[{"answer":"once","name":"Allow once"},{"answer":"no","name":"Reject"}]}),
        );
    };
    drawer.act("asks", "date", "pending");
    request(&mut drawer, "waiting", Value::Null);
    drawer.wait(NAME_AFTER * 3);
    assert!(has(drawer.win, Role::Button, "Allow once"));
    request(&mut drawer, "answered", "once".into());
    drawer.act("asks", "date", "working");
    assert!(!drawer.shows("Running date"));
    drawer.wait(NAME_AFTER / 2);
    assert!(!drawer.shows("Running date"));
    drawer.act("asks", "date", "done");
    assert_eq!(drawer.top(BURST), place);
    assert!(!drawer.status_is_a_button());
}

#[gpui::test]
fn a_command_already_running_in_the_thread_opened_next_shows_at_once(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, "full-access", 13);
    let opened = json!({"reply":"resumed","thread":"other","working":true,"turns":[{
        "turn":1,"state":"working","message":"Build it","started":crate::agent::unix_now() - 20,
        "acts":[{"act":"other-long","kind":"command","title":"make other","state":"working","at":0,"order":1}]
    }]});
    drawer.win.update(|w, cx| {
        drawer.view.update(cx, |v, cx| {
            let effects = v.model.update(cx, |m, _| {
                let mut effects =
                    m.agent
                        .handle_intent(crate::agent::AgentIntent::Action(crate::agent::ThreadAction::Open(
                            "other".into(),
                        )));
                effects.extend(
                    m.agent
                        .handle_event(crate::agent::wire::parse_agent_event(&opened).unwrap()),
                );
                effects
            });
            v.apply_effects(effects, Some(w), cx);
            cx.notify();
        });
    });
    drawer.win.run_until_parked();
    assert!(drawer.shows("Running make other"));
}

#[gpui::test]
fn a_row_the_person_opened_stays_when_its_command_is_allowed(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, "ask-first", 13);
    let detail = (1..12).map(|n| format!("line {n}\n")).collect::<String>();
    let act = |state: &str| json!({"event":"act","act":"asks","kind":"command","title":"make all","state":state,"detail":detail});
    let request = |state: &str, answer: Value| {
        json!({"event":"request","request":"ask","act":"asks","kind":"command","title":"Run a command",
            "detail":"make all","state":state,"answer":answer,
            "answers":[{"answer":"once","name":"Allow once"},{"answer":"no","name":"Reject"}]})
    };
    drawer.event(act("pending"));
    drawer.event(request("waiting", Value::Null));
    drawer.view.update(drawer.win, |v, cx| {
        v.model.update(cx, |m, _| {
            m.agent.handle_intent(crate::agent::AgentIntent::AskToggleCollapsed);
        });
        cx.notify();
    });
    drawer.win.run_until_parked();
    click_drawer_control(&drawer.view, drawer.win, "act:asks");
    drawer.wait(NAME_AFTER);
    let place = drawer.top(BURST);
    drawer.event(request("answered", "once".into()));
    assert_eq!(drawer.top(BURST), place);
    drawer.event(act("working"));
    assert!(drawer.shows("Running make all"));
    assert_eq!(drawer.top(BURST), place);
    drawer.wait(NAME_AFTER);
    assert_eq!(drawer.top(BURST), place);
}
