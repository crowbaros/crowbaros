// SPDX-License-Identifier: MIT
use super::{
    new_thread_before_inventory,
    projects::{control_bounds, deliver},
    text_size,
};
use crate::agent::{AgentEvent, AgentIntent, DraftIntake, ThreadAction, slash::Run, wire::parse_agent_event};
use crate::drawer::{AgentSurface, style};
use gpui::{Bounds, Entity, Focusable, Modifiers, Pixels, TestAppContext, VisualTestContext, point, px, size};
use serde_json::json;
use std::num::NonZeroU16;

const HEIGHT: f32 = 1664.;
const DEFAULT_TEXT: u8 = 13;

fn drawer(cx: &mut TestAppContext, text: u8) -> (Entity<AgentSurface>, &mut VisualTestContext) {
    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    let model = new_thread_before_inventory(cx);
    model.update(cx, |m, _| {
        let mut catalog = crate::theme_catalog::fallback(false, None).saved.catalog;
        catalog.active = crate::theme::embedded(&m.preferences);
        catalog.active.text_size = text_size(text);
        m.themes = Some(catalog);
        m.drawer_columns.threads = NonZeroU16::new(442);
        m.agent
            .handle_intent(AgentIntent::Pick(Run::PickMode("ask-first".into())));
    });
    let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., 1890., false, cx));
    win.simulate_resize(size(px(1890.), px(HEIGHT)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    win.run_until_parked();
    (view, win)
}

fn open_fork(view: &Entity<AgentSurface>, win: &mut VisualTestContext) {
    deliver(
        view,
        win,
        json!({"event":"threads","threads":[
            {"thread":"source","title":"Choose a day","cwd":"/work","turns":3,"last_reply":3,"state":"done"},
            {"thread":"child","title":"Monday","cwd":"/work","turns":1,"last_reply":1,"state":"done",
                "fork":{"thread":"source","point":{"turn":1,"message":"reply"}}}
        ]}),
    );
    send(view, win, |v, cx| {
        v.model.update(cx, |m, _| {
            m.agent
                .handle_intent(AgentIntent::Action(ThreadAction::Open("child".into())));
            m.agent.handle_event(
                parse_agent_event(
                    &json!({"reply":"resumed","thread":"child","title":"Monday","cwd":"/work","turns":[
                        {"turn":1,"state":"done","message":"A question long enough to fill its bubble. ".repeat(20),
                            "answer":"An answer long enough to fill the line. ".repeat(20)}
                    ]}),
                )
                .unwrap(),
            );
            m.agent.handle_intent(AgentIntent::Action(ThreadAction::FinishThread {
                thread: "source".into(),
                finished: true,
            }));
            m.agent.handle_event(AgentEvent::ThreadFinished {
                thread: "source".into(),
                turns: 3,
                finished: true,
            });
        });
    });
}

fn send(
    view: &Entity<AgentSurface>,
    win: &mut VisualTestContext,
    change: impl FnOnce(&mut AgentSurface, &mut gpui::Context<AgentSurface>),
) {
    view.update(win, |v, cx| {
        change(v, cx);
        cx.notify();
    });
    win.run_until_parked();
}

fn fail(view: &Entity<AgentSurface>, win: &mut VisualTestContext) {
    send(view, win, |v, cx| {
        v.model.update(cx, |m, _| {
            m.agent.handle_event(AgentEvent::RowRefused {
                thread: "source".into(),
                message: "The Agent could not rename that thread.".into(),
            });
            assert!(m.agent.state().error().is_some());
        });
    });
}

fn resize(win: &mut VisualTestContext, width: f32, height: f32) {
    win.simulate_resize(size(px(width), px(height)));
    win.run_until_parked();
}

fn area(view: &Entity<AgentSurface>, win: &mut VisualTestContext) -> Bounds<Pixels> {
    view.read_with(win, |v, _| v.frame.borrow().thread_area.unwrap())
}

fn message_box(win: &mut VisualTestContext) -> Bounds<Pixels> {
    win.debug_bounds("composer-surround").unwrap()
}

#[track_caller]
fn near(what: &str, found: Pixels, expected: Pixels) {
    assert!(
        (found - expected).abs() <= px(2.),
        "{what}: {found:?}, not {expected:?}"
    );
}

fn assert_shared_edges(view: &Entity<AgentSurface>, win: &mut VisualTestContext, width: f32, messages: bool) {
    let area = area(view, win);
    let field = message_box(win);
    let at = |what: &str| format!("{what} at {width} with messages {messages}");
    near(&at("margins"), field.left() - area.left(), area.right() - field.right());

    let title = win.debug_bounds("current-thread-title").unwrap();
    if width >= style::WIDE_FROM {
        near(&at("title"), title.left(), field.left());
    } else {
        let back = control_bounds(view, win, "threads").unwrap();
        near(&at("back"), back.left() + px(8.), field.left());
    }
    let close = control_bounds(view, win, "close").unwrap();
    near(&at("close"), close.right() - px(8.), field.right());

    let notice = win
        .debug_bounds("thread-notice")
        .unwrap_or_else(|| panic!("{}", at("no notice")));
    near(&at("notice left"), notice.left(), field.left());
    near(&at("notice right"), notice.right(), field.right());

    if messages {
        let sent = win.debug_bounds("bubble-turn-user-1").unwrap();
        near(&at("message"), sent.right(), field.right());
        let answer = view.read_with(win, |v, _| {
            v.quotes.last_frame.borrow().scope_segments("md-1")[0].bounds
        });
        near(&at("answer left"), answer.left(), field.left());
        near(&at("answer right"), answer.right(), field.right());
        let origin = control_bounds(view, win, "fork-origin:source:1").unwrap();
        near(&at("fork origin"), origin.left() + px(6.), field.left());
        let dismiss = control_bounds(view, win, "dismiss-undo").unwrap();
        near(&at("undo notice"), dismiss.right() - px(8.), field.right());
    } else {
        let start = win.debug_bounds("empty-commands").unwrap();
        near(&at("start"), start.left(), field.left());
        assert!(start.right() <= field.right() + px(1.), "{}", at("start"));
    }
}

#[gpui::test]
fn the_header_the_thread_its_notices_and_the_message_box_share_both_edges_at_every_width(cx: &mut TestAppContext) {
    let (view, win) = drawer(cx, DEFAULT_TEXT);
    for messages in [false, true] {
        if messages {
            open_fork(&view, win);
        }
        fail(&view, win);
        for width in [
            360., 427., 560., 600., 640., 700., 759., 760., 900., 1200., 1890., 2600., 360.,
        ] {
            resize(win, width, HEIGHT);
            assert_shared_edges(&view, win, width, messages);
        }
        resize(win, 1890., HEIGHT);
        let area = area(&view, win);
        let field = message_box(win);
        near("area", area.size.width, px(1448.));
        near("content", field.size.width, px(1300.));
        near("margin", field.left() - area.left(), px(74.));
        near("height", field.size.height, px(140.));
        near("below", px(HEIGHT) - field.bottom(), px(24.));
    }
}

#[gpui::test]
fn the_message_box_grows_with_the_draft_then_scrolls(cx: &mut TestAppContext) {
    let (view, win) = drawer(cx, DEFAULT_TEXT);
    let mut heights = Vec::new();
    for lines in [0, 1, 3, 5, 8, 20] {
        send(&view, win, |v, cx| {
            v.input
                .update(cx, |input, cx| input.set_text(vec!["words"; lines].join("\n"), cx));
        });
        let field = message_box(win);
        near("below", px(HEIGHT) - field.bottom(), px(24.));
        heights.push(field.size.height);
    }
    let [empty, one, three, five, eight, twenty] = heights[..] else {
        unreachable!()
    };
    assert_eq!((empty, one), (three, three), "{heights:?}");
    assert!(three < five && five < eight, "{heights:?}");
    assert_eq!(eight, twenty, "{heights:?}");
}

#[gpui::test]
fn a_press_anywhere_in_the_empty_message_box_starts_writing(cx: &mut TestAppContext) {
    let (view, win) = drawer(cx, DEFAULT_TEXT);
    let field = message_box(win);
    for (what, at) in [
        ("top left", field.origin + point(px(4.), px(4.))),
        ("below the first line", field.origin + point(px(40.), px(80.))),
        ("top right", field.top_right() + point(px(-4.), px(6.))),
        ("middle", field.center()),
        (
            "between the controls",
            point(field.center().x, field.bottom() - px(20.)),
        ),
    ] {
        win.update(|w, cx| w.focus(&view.read(cx).focus.clone(), cx));
        win.run_until_parked();
        win.simulate_click(at, Modifiers::default());
        win.run_until_parked();
        win.update(|w, cx| {
            let v = view.read(cx);
            assert!(v.input.focus_handle(cx).is_focused(w), "{what}");
            assert!(!v.picker_open, "{what}");
        });
        win.simulate_input("a");
        let written = view.read_with(win, |v, cx| v.input.read(cx).text());
        assert_eq!(written, "a", "{what}");
        win.simulate_keystrokes("backspace");
    }
}

#[gpui::test]
fn a_press_below_a_short_draft_puts_the_caret_in_its_last_line(cx: &mut TestAppContext) {
    let (view, win) = drawer(cx, DEFAULT_TEXT);
    send(&view, win, |v, cx| {
        v.input.update(cx, |input, cx| {
            input.set_text("first\nlast", cx);
            input.restore_selection((0, 0), cx);
        });
    });
    let field = message_box(win);
    win.simulate_click(
        point(field.right() - px(30.), field.top() + px(88.)),
        Modifiers::default(),
    );
    win.run_until_parked();
    view.read_with(win, |v, cx| {
        assert_eq!(v.input.read(cx).cursor_offset(), "first\nlast".len());
    });
}

#[gpui::test]
fn the_message_box_gives_way_to_a_short_display_and_a_narrow_drawer(cx: &mut TestAppContext) {
    for text in [11, DEFAULT_TEXT, 20] {
        let (view, win) = drawer(cx, text);
        let p = view.read_with(win, AgentSurface::palette);
        let mut last = px(f32::INFINITY);
        for height in [
            1664., 1200., 1000., 860., 760., 700., 640., 600., 560., 500., 440., 360.,
        ] {
            resize(win, 1890., height);
            let field = message_box(win);
            assert!(field.size.height <= last + px(0.5), "{text} at {height}: {field:?}");
            assert!(
                field.bottom() <= px(height) && field.top() >= px(36.),
                "{text} at {height}"
            );
            last = field.size.height;
        }
        assert!(last < p.grow(90.), "{text}: {last:?}");
        resize(win, 1890., HEIGHT);
        assert_eq!(message_box(win).size.height, p.grow(140.), "{text}");
        for width in [360., 427.] {
            resize(win, width, HEIGHT);
            let field = message_box(win);
            assert!(field.size.height < p.grow(140.), "{text} at {width}: {field:?}");
            for id in ["picker", "send"] {
                let control = control_bounds(&view, win, id).unwrap();
                assert!(field.contains(&control.center()), "{text} at {width}: {id}");
                assert!(control.bottom() <= field.bottom(), "{text} at {width}: {id}");
            }
        }
    }
}

#[gpui::test]
fn the_message_box_gives_way_beside_a_waiting_request(cx: &mut TestAppContext) {
    let (view, win) = drawer(cx, DEFAULT_TEXT);
    open_fork(&view, win);
    let alone = message_box(win);
    deliver(
        &view,
        win,
        json!({"reply":"resumed","thread":"child","title":"Monday","cwd":"/work","working":true,"turns":[
            {"turn":1,"state":"working","message":"Tidy up","requests":[{
                "request":"ask","kind":"command","title":"rm notes","state":"waiting",
                "answers":[{"answer":"yes","name":"Allow once"},{"answer":"no","name":"Reject"}]
            }]}
        ]}),
    );
    let beside = message_box(win);
    assert!(view.read_with(win, |v, cx| {
        v.model.read(cx).agent.render_snapshot().pending_ask.is_some()
    }));
    assert!(beside.size.height < px(90.), "{beside:?}");
    assert_eq!((beside.left(), beside.right()), (alone.left(), alone.right()));
    assert_eq!(beside.bottom(), alone.bottom());
}

#[gpui::test]
fn menus_and_the_start_rows_keep_their_width_in_a_wide_thread(cx: &mut TestAppContext) {
    let (view, win) = drawer(cx, DEFAULT_TEXT);
    let start = win.debug_bounds("empty-commands").unwrap();
    assert_eq!(start.size.width, px(style::CARD_MAX));
    super::click_drawer_control(&view, win, "picker");
    let panel = win.debug_bounds("picker-panel").unwrap();
    let field = message_box(win);
    near("picker", panel.left(), field.left());
    assert_eq!(panel.size.width, px(style::CARD_MAX));
    let control = control_bounds(&view, win, "picker").unwrap();
    assert!(control.size.width <= px(360.), "{control:?}");
}

#[gpui::test]
fn the_picker_opens_and_stays_over_the_control_that_opened_it(cx: &mut TestAppContext) {
    let (view, win) = drawer(cx, DEFAULT_TEXT);
    for (id, at_end) in [("mode", true), ("picker", false), ("empty-mode", false), ("mode", true)] {
        let control = control_bounds(&view, win, id).unwrap();
        super::click_drawer_control(&view, win, id);
        for switched in [false, true] {
            if switched {
                send(&view, win, |v, cx| v.pick_harness("opencode".into(), cx));
            }
            let panel = win.debug_bounds("picker-panel").unwrap();
            let field = message_box(win);
            assert!(
                panel.left() < control.right() && control.left() < panel.right(),
                "{id} {switched}: {panel:?} {control:?}"
            );
            if at_end {
                near(id, panel.right(), field.right());
            } else {
                near(id, panel.left(), field.left());
            }
            assert_eq!(panel.size.width, px(style::CARD_MAX), "{id} {switched}");
        }
        win.update(|w, cx| view.update(cx, |v, cx| v.close_picker(false, w, cx)));
        win.run_until_parked();
    }
}

#[gpui::test]
fn a_press_on_a_control_that_is_off_leaves_the_caret_alone(cx: &mut TestAppContext) {
    let (view, win) = drawer(cx, DEFAULT_TEXT);
    let expect = |view: &Entity<AgentSurface>, win: &mut VisualTestContext, ids: &[&str]| {
        for id in ids {
            let control = control_bounds(view, win, id).unwrap_or_else(|| panic!("missing {id}"));
            assert!(message_box(win).contains(&control.center()), "{id}");
            view.update(win, |v, cx| {
                v.input.update(cx, |input, cx| input.restore_selection((0, 5), cx));
            });
            win.simulate_click(control.center(), Modifiers::default());
            win.run_until_parked();
            win.update(|w, cx| {
                let input = view.read(cx).input.read(cx);
                assert_eq!(input.selection(), (0, 5), "{id}");
                assert!(input.focus_handle(cx).is_focused(w), "{id}");
            });
        }
    };
    send(&view, win, |v, cx| {
        v.input.update(cx, |input, cx| input.set_text("first\nlast", cx));
    });
    let intake = view.update(win, |v, cx| {
        v.popped = true;
        let intake = v.model.update(cx, |m, _| {
            let key = m.agent.attachment_intake_context().0;
            m.agent.track_intake(&key, DraftIntake::Reference)
        });
        cx.notify();
        intake
    });
    win.run_until_parked();
    expect(&view, win, &["send", "reference-files"]);
    drop(intake);
    send(&view, win, |v, cx| {
        v.model
            .update(cx, |m, _| m.agent.handle_event(AgentEvent::Disconnected));
    });
    expect(
        &view,
        win,
        &["send", "picker", "mode", "share-clipboard", "share-window", "share-use"],
    );
}

#[gpui::test]
fn a_subagent_and_its_thread_keep_their_own_edges_side_by_side_and_alone(cx: &mut TestAppContext) {
    let (view, win) = drawer(cx, DEFAULT_TEXT);
    open_fork(&view, win);
    deliver(
        &view,
        win,
        json!({"reply":"resumed","thread":"child","title":"Monday","cwd":"/work","turns":[
            {"turn":1,"state":"done","message":"Compare","answer":"Compared.","subagents":[
                {"subagent":"helper","title":"Compare the drafts","state":"done","messages":[
                    {"role":"answer","text":"A finding long enough to fill its line. ".repeat(20)}
                ]}
            ]}
        ]}),
    );
    super::click_drawer_control(&view, win, "subagent:helper");
    for (width, beside) in [(1890., true), (1200., true), (760., true), (700., false), (360., false)] {
        resize(win, width, HEIGHT);
        let (pane, words) = view.read_with(win, |v, _| {
            (
                v.frame.borrow().subagent_area.unwrap(),
                v.quotes.last_frame.borrow().scope_segments("sub-helper-0")[0].bounds,
            )
        });
        let inset = px(style::column_inset(pane.size.width.into()));
        near(&format!("left at {width}"), words.left() - pane.left(), inset);
        near(&format!("right at {width}"), pane.right() - words.right(), inset);
        let close = control_bounds(&view, win, "subagent-close").unwrap();
        if beside {
            near(&format!("close at {width}"), close.right() - px(8.), words.right());
            let thread = area(&view, win);
            let field = message_box(win);
            assert!(thread.right() <= pane.left() + px(1.), "{width}");
            near(
                &format!("thread at {width}"),
                field.left() - thread.left(),
                thread.right() - field.right(),
            );
        } else {
            near(&format!("back at {width}"), close.left() + px(8.), words.left());
        }
    }
}
