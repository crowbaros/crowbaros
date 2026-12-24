// SPDX-License-Identifier: MIT
use super::{
    new_thread_before_inventory,
    projects::{control_bounds, deliver, request_source, waiting_threads},
    text_size,
};
use crate::agent::{
    AgentEvent, AgentIntent, DraftIntake, ThreadAction, VisualShareTarget, slash::Run, wire::parse_agent_event,
};
use crate::compositor::{Client, ShareAllowance, ShareKind, Snapshot, Workspace};
use crate::drawer::{AgentSurface, render::controls::control_id, style};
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

fn assert_presses_keep_the_selection(view: &Entity<AgentSurface>, win: &mut VisualTestContext, ids: &[&str]) {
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
}

#[gpui::test]
fn a_press_on_a_control_that_is_off_leaves_the_caret_alone(cx: &mut TestAppContext) {
    let (view, win) = drawer(cx, DEFAULT_TEXT);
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
    assert_presses_keep_the_selection(&view, win, &["send", "reference-files"]);
    drop(intake);
    send(&view, win, |v, cx| {
        v.model
            .update(cx, |m, _| m.agent.handle_event(AgentEvent::Disconnected));
    });
    assert_presses_keep_the_selection(
        &view,
        win,
        &["send", "picker", "mode", "share-clipboard", "share-window", "share-use"],
    );
}

#[gpui::test]
fn a_press_on_a_share_that_opens_nothing_leaves_the_caret_alone(cx: &mut TestAppContext) {
    let (view, win) = drawer(cx, DEFAULT_TEXT);
    open_fork(&view, win);
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    send(&view, win, |v, cx| {
        v.input.update(cx, |input, cx| input.set_text("first\nlast", cx));
    });
    let intent = view.read_with(win, |v, cx| {
        let thread = v.model.read(cx).agent.state().thread().unwrap().to_owned();
        AgentIntent::SharesChanged(vec![ShareAllowance {
            thread,
            kind: ShareKind::DesktopSound.as_str().into(),
            target: None,
            turn_only: false,
        }])
    });
    send(&view, win, |v, cx| {
        v.model.update(cx, |m, _| {
            m.agent.handle_intent(intent);
        });
    });
    assert_presses_keep_the_selection(&view, win, &["share-sound-active"]);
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

fn share_windows(view: &Entity<AgentSurface>, win: &mut VisualTestContext) {
    let window = |id: &str, workspace| Client {
        address: id.into(),
        class: "com.crowbaros.Editor".into(),
        title: format!("Notes {id}"),
        workspace: Workspace { id: workspace },
        ..Default::default()
    };
    let clients = [("0x1", 1), ("0x2", 1), ("0x3", 1), ("0x4", 2), ("0x5", 2)].map(|(id, at)| window(id, at));
    send(view, win, |v, cx| {
        v.model.update(cx, |m, _| {
            m.agent.handle_intent(AgentIntent::DesktopSnapshot {
                snapshot: Snapshot {
                    connected: true,
                    workspace: 1,
                    active: clients[0].clone(),
                    clients: clients.to_vec(),
                    ..Default::default()
                },
                displays: vec!["Virtual-1".into()],
            })
        });
    });
}

fn toggle(view: &Entity<AgentSurface>, win: &mut VisualTestContext, menu: &ThreadAction) {
    win.update(|w, cx| view.update(cx, |v, cx| v.action(menu.clone(), w, cx)));
    win.run_until_parked();
    win.update(gpui::Window::simulate_next_frame);
    win.run_until_parked();
}

#[gpui::test]
fn an_open_share_menu_gives_way_to_the_message_box_and_shows_the_focused_row(cx: &mut TestAppContext) {
    let targets = ["0x1", "0x2", "0x3"]
        .map(|id| VisualShareTarget::Window(id.into()))
        .into_iter()
        .chain([VisualShareTarget::Display("Virtual-1".into())]);
    let rows: Vec<_> = targets
        .map(|t| control_id(&ThreadAction::SelectVisualTarget(t)))
        .collect();
    for (text, lines) in [(DEFAULT_TEXT, 0), (20, 0), (DEFAULT_TEXT, 5), (20, 5), (20, 8)] {
        let (view, win) = drawer(cx, text);
        let (heights, least) = if lines == 0 {
            (560u16..=760, 2.)
        } else {
            open_fork(&view, win);
            send(&view, win, |v, cx| {
                v.input
                    .update(cx, |input, cx| input.set_text(vec!["words"; lines].join("\n"), cx));
            });
            (480u16..=1000, 1.8)
        };
        share_windows(&view, win);
        for menu in [
            ThreadAction::ToggleVisualShareMenu,
            ThreadAction::ToggleUseShareMenu,
            ThreadAction::ToggleShareMenu,
        ] {
            for width in [360., 480., 640., 1890.] {
                if lines == 0 && width < 640. {
                    continue;
                }
                for height in heights.clone().step_by(20) {
                    let at = format!("{menu:?} with {lines} lines of {text} px text at {width} by {height}");
                    resize(win, width, height.into());
                    toggle(&view, win, &menu);
                    let field = message_box(win);
                    let send = control_bounds(&view, win, "send").unwrap();
                    let list = view.read_with(win, |v, _| v.share_menu_scroll.bounds());
                    assert!(field.bottom() <= px(height.into()), "{at}: {field:?}");
                    assert!(
                        field.contains(&send.center()) && send.bottom() <= field.bottom(),
                        "{at}: {send:?}"
                    );
                    if menu != ThreadAction::ToggleShareMenu {
                        for row in rows.iter().chain(rows.first()) {
                            let row = control_bounds(&view, win, row).unwrap();
                            assert!(list.size.height >= least * row.size.height, "{at}: {row:?} in {list:?}");
                            assert!(
                                row.top() >= list.top() - px(1.) && row.bottom() <= list.bottom() + px(1.),
                                "{at}: {row:?} in {list:?}"
                            );
                            win.simulate_keystrokes("down");
                            win.run_until_parked();
                        }
                    }
                    toggle(&view, win, &menu);
                }
            }
        }
    }
}

#[gpui::test]
fn a_share_menu_names_its_keys_unless_the_display_is_short(cx: &mut TestAppContext) {
    for (text, short, tall) in [(DEFAULT_TEXT, 559., 560.), (20, 840., 880.)] {
        let (view, win) = drawer(cx, text);
        share_windows(&view, win);
        for menu in [
            ThreadAction::ToggleVisualShareMenu,
            ThreadAction::ToggleUseShareMenu,
            ThreadAction::ToggleShareMenu,
        ] {
            for (height, shown) in [(short, false), (tall, true)] {
                resize(win, 640., height);
                toggle(&view, win, &menu);
                let keys = win.debug_bounds("share-menu-keys");
                assert_eq!(keys.is_some(), shown, "{menu:?} with {text} px text at {height}");
                toggle(&view, win, &menu);
            }
        }
    }
}

#[gpui::test]
fn a_share_menu_keeps_the_right_edge_and_its_width_with_larger_text(cx: &mut TestAppContext) {
    for text in [DEFAULT_TEXT, 20] {
        let (view, win) = drawer(cx, text);
        share_windows(&view, win);
        let p = view.read_with(win, AgentSurface::palette);
        for menu in [
            ThreadAction::ToggleVisualShareMenu,
            ThreadAction::ToggleUseShareMenu,
            ThreadAction::ToggleShareMenu,
        ] {
            for width in [640., 1890.] {
                resize(win, width, HEIGHT);
                toggle(&view, win, &menu);
                let panel = win.debug_bounds("share-menu").unwrap();
                let field = message_box(win);
                near("right", panel.right(), field.right());
                near("width", panel.size.width, p.grow(style::CARD_MAX).min(field.size.width));
                toggle(&view, win, &menu);
            }
        }
    }
}

#[gpui::test]
fn a_long_draft_scrolls_to_keep_the_caret_in_view(cx: &mut TestAppContext) {
    let (view, win) = drawer(cx, DEFAULT_TEXT);
    for (width, height) in [(1890., HEIGHT), (360., 800.), (1890., 560.)] {
        resize(win, width, height);
        send(&view, win, |v, cx| {
            v.input
                .update(cx, |input, cx| input.set_text(vec!["words"; 40].join("\n"), cx));
        });
        let field = message_box(win);
        for (key, times) in [("up", 40), ("down", 40), ("up", 5), ("up", 30), ("down", 9)] {
            for _ in 0..times {
                win.simulate_keystrokes(key);
            }
            win.run_until_parked();
            let (caret, text) = view.read_with(win, |v, cx| v.input.read(cx).caret_and_text());
            let at = format!("{times} times {key} at {width} by {height}: {caret:?} in {text:?} in {field:?}");
            assert!(
                caret.top() >= text.top() - px(1.) && caret.bottom() <= text.bottom() + px(1.),
                "{at}"
            );
            assert!(text.top() >= field.top() && text.bottom() <= field.bottom(), "{at}");
            assert!(field.bottom() <= px(height), "{at}");
        }
    }
}

#[gpui::test]
fn a_back_button_reaches_past_the_edge_wherever_it_shows(cx: &mut TestAppContext) {
    let (view, win) = drawer(cx, DEFAULT_TEXT);
    let past = |what: &str, view: &Entity<AgentSurface>, win: &mut VisualTestContext, control: &str| {
        let area = area(view, win);
        let back = control_bounds(view, win, control).unwrap_or_else(|| panic!("{what}: no {control}"));
        let inset = px(style::column_inset(area.size.width.into()));
        near(what, back.left() + px(8.), area.left() + inset);
    };
    win.simulate_keystrokes("ctrl-l");
    for width in [360., 640., 759.] {
        resize(win, width, HEIGHT);
        assert!(view.read_with(win, |v, cx| v.model.read(cx).agent.state().list_view()));
        past(&format!("list at {width}"), &view, win, "list-back");
    }
    resize(win, 1890., HEIGHT);
    let back = control_bounds(&view, win, "list-back").unwrap();
    near("beside a thread", back.left() + px(8.), px(style::GUTTER));
    win.simulate_keystrokes("alt-left");
    open_fork(&view, win);
    deliver(&view, win, waiting_threads(false, true));
    win.simulate_keystrokes("ctrl-shift-l");
    deliver(&view, win, request_source("second"));
    for width in [360., 640., 760., 1890.] {
        resize(win, width, HEIGHT);
        past(&format!("visit at {width}"), &view, win, "request-back");
    }
}

#[gpui::test]
fn a_thread_beside_its_delegate_keeps_its_header_buttons_on_its_own_edges(cx: &mut TestAppContext) {
    cx.update(crate::ui::bind_keys);
    let model = super::open_child(cx);
    let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., 1890., false, cx));
    for width in [760., 900., 1000.] {
        resize(win, width, HEIGHT);
        let pane = view.read_with(win, |v, _| v.scroll.beside.width());
        let inset = px(style::column_inset(pane.into()));
        let back = control_bounds(&view, win, "threads").unwrap();
        near(&format!("back at {width}"), back.left() + px(8.), inset);
        let new = control_bounds(&view, win, "new-thread").unwrap();
        near(&format!("new thread at {width}"), new.right() - px(8.), pane - inset);
    }
}

#[gpui::test]
fn a_subagents_request_and_its_question_leave_the_same_room_below(cx: &mut TestAppContext) {
    let (view, win) = drawer(cx, DEFAULT_TEXT);
    open_fork(&view, win);
    for (width, height) in [(700., HEIGHT), (640., 640.), (360., HEIGHT)] {
        resize(win, width, height);
        let below = style::message_room(width, px(height), view.read_with(win, AgentSurface::palette)).below;
        for (kind, card) in [("permission", "subagent-request"), ("question", "composer-surround")] {
            deliver(
                &view,
                win,
                json!({"reply":"resumed","thread":"child","title":"Monday","cwd":"/work","working":true,"turns":[
                    {"turn":1,"state":"working","message":"Tidy up",
                        "subagents":[{"subagent":"helper","title":"Tidy the notes","state":"working"}],
                        "requests":[{"request":kind,"subagent":"helper","kind":kind,"title":"Which notes?",
                            "state":"waiting","answers":[{"answer":"reply","name":"Answer"}],
                            "questions":[{"id":"q","prompt":"Which notes?"}]}]}
                ]}),
            );
            if view.read_with(win, |v, _| v.frame.borrow().subagent_area.is_none()) {
                super::click_drawer_control(&view, win, "subagent:helper");
            }
            let card = win.debug_bounds(card).unwrap_or_else(|| panic!("no {kind} at {width}"));
            near(&format!("{kind} at {width}"), px(height) - card.bottom(), below);
        }
    }
}
