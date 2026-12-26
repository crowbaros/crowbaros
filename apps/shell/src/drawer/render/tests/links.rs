// SPDX-License-Identifier: MIT
use super::{
    click_drawer_control,
    projects::{control_bounds, deliver, has},
    repeat_and_release, text_size,
    thread_links::{drawer, drawer_with_turn},
};
use crate::{
    agent::{AgentEvent, ThreadAction},
    drawer::{
        AgentSurface,
        selection::{ExtractedSelection, selection_rects},
    },
    launcher_client::LauncherClient,
};
use crowbar_protocol::launcher::web_url_host;
use crowbar_theme::builtin::{nullkeel_dark, nullkeel_light};
use gpui::{
    AccessibleAction, ClipboardItem, Entity, Focusable, Modifiers, MouseButton, Role, TestAppContext,
    VisualTestContext, px, size,
};
use proptest::prelude::*;
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Write},
    os::unix::net::UnixListener,
    sync::mpsc,
    time::Duration,
};

mod files;

pub(super) struct Launcher {
    _dir: tempfile::TempDir,
    opened: mpsc::Receiver<Value>,
}

impl Launcher {
    pub(super) fn answering(view: &Entity<AgentSurface>, win: &mut VisualTestContext, reply: Value) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("shell.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let (tx, opened) = mpsc::channel();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut line = String::new();
                BufReader::new(stream.try_clone().unwrap())
                    .read_line(&mut line)
                    .unwrap();
                if tx.send(serde_json::from_str(&line).unwrap()).is_err() {
                    return;
                }
                writeln!(stream, "{reply}").unwrap();
            }
        });
        let model = view.read_with(win, |v, _| v.model.clone());
        model.update(win, |m, _| m.launcher_client = LauncherClient::with_socket(socket));
        Self { _dir: dir, opened }
    }

    pub(super) fn new(view: &Entity<AgentSurface>, win: &mut VisualTestContext) -> Self {
        Self::answering(view, win, json!({"ok":true}))
    }

    fn requests(&self) -> Vec<Value> {
        self.opened.try_iter().collect()
    }

    pub(super) fn opened(&self) -> Vec<String> {
        self.opened
            .try_iter()
            .map(|request| {
                assert_eq!(request["op"], "open_url");
                request["url"].as_str().unwrap().to_owned()
            })
            .collect()
    }
}

fn without_browser(view: &Entity<AgentSurface>, win: &mut VisualTestContext) -> Launcher {
    Launcher::answering(view, win, json!({"ok":false,"error":"No browser"}))
}

fn focused(win: &mut VisualTestContext) -> (Role, Option<String>) {
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    let node = &tree.nodes.iter().find(|(id, _)| *id == tree.focus).unwrap().1;
    (node.role(), node.label().map(str::to_owned))
}

fn names(win: &mut VisualTestContext, role: Role) -> Vec<String> {
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    tree.nodes
        .iter()
        .filter(|(_, node)| node.role() == role)
        .filter_map(|(_, node)| node.label().map(str::to_owned))
        .collect()
}

fn write_in_draft(view: &Entity<AgentSurface>, win: &mut VisualTestContext) {
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    win.run_until_parked();
}

fn draft_kept(view: &Entity<AgentSurface>, win: &mut VisualTestContext) {
    view.read_with(win, |v, cx| {
        let agent = &v.model.read(cx).agent;
        assert_eq!(agent.state().thread(), Some("parent"));
        assert_eq!(agent.current_draft(), "Keep this draft");
        assert!(!agent.state().sending());
    });
}

fn clipboard(win: &mut VisualTestContext) -> Option<String> {
    win.read_from_clipboard().and_then(|item| item.text())
}

fn scroll(view: &Entity<AgentSurface>, win: &mut VisualTestContext) -> gpui::Pixels {
    view.read_with(win, |v, _| v.scroll.active.handle.offset().y)
}

fn copied(win: &mut VisualTestContext) -> bool {
    has(win, Role::Status, "Copied")
}

fn press(win: &mut VisualTestContext, at: gpui::Point<gpui::Pixels>, button: MouseButton) {
    win.simulate_mouse_down(at, button, Modifiers::default());
    win.simulate_mouse_up(at, button, Modifiers::default());
    win.run_until_parked();
}

const ADDRESS: &str = "https://example.org/help?topic=a&page=2#start";
const ALERT: &str =
    "Could not open example.org in your browser. Try the link again, or copy it and paste it into your browser.";

#[gpui::test]
fn clicking_a_titled_or_bare_web_link_opens_it_once_and_leaves_the_draft_scroll_and_clipboard(cx: &mut TestAppContext) {
    let answer = format!(
        "{}[Guide]({ADDRESS}) or http://localhost:8080/status\n\n{}",
        "A paragraph.\n\n".repeat(40),
        "Another paragraph.\n\n".repeat(40)
    );
    let (view, win) = drawer(cx, &answer);
    let browser = Launcher::new(&view, win);
    win.write_to_clipboard(ClipboardItem::new_string("Before".into()));
    write_in_draft(&view, win);
    view.read_with(win, |v, _| {
        let handle = &v.scroll.active.handle;
        handle.set_offset(gpui::point(px(0.), -handle.max_offset().y / 2.));
    });
    win.update(|w, _| w.refresh());
    win.run_until_parked();
    let before = scroll(&view, win);
    let segment = view.read_with(win, |v, _| {
        let frame = v.quotes.last_frame.borrow();
        let segment = frame
            .scope_segments("md-1")
            .into_iter()
            .find(|s| s.display_text.starts_with("Guide"));
        segment.unwrap().segment_ix
    });
    for (index, address) in [(0, ADDRESS), (1, "http://localhost:8080/status")] {
        click_drawer_control(&view, win, &format!("link:md-1:{segment}:{index}"));
        assert_eq!(browser.opened(), [address]);
        assert!(win.update(|w, cx| view.read(cx).input.focus_handle(cx).is_focused(w)));
        assert_eq!(scroll(&view, win), before);
        draft_kept(&view, win);
    }
    assert_eq!(clipboard(win).as_deref(), Some("Before"));
    assert!(!copied(win));
    win.simulate_input(" with more");
    view.read_with(win, |v, cx| {
        assert_eq!(v.model.read(cx).agent.current_draft(), "Keep this draft with more");
    });
}

#[gpui::test]
fn tab_reaches_each_web_link_and_a_held_enter_opens_it_once_without_sending(cx: &mut TestAppContext) {
    let answer = format!("[Guide]({ADDRESS})\n\n[again]({ADDRESS})\n\nhttps://example.org/b");
    let (view, win) = drawer(cx, &answer);
    let browser = Launcher::new(&view, win);
    let links = [
        "Open Guide, example.org",
        "Open again, example.org",
        "Open https://example.org/b",
    ];
    assert_eq!(names(win, Role::Link), links);
    write_in_draft(&view, win);
    for (index, name) in links.iter().enumerate().rev() {
        win.simulate_keystrokes("shift-tab");
        win.run_until_parked();
        assert_eq!(focused(win), (Role::Link, Some((*name).to_owned())));
        let link = control_bounds(&view, win, &format!("link:md-1:{index}:0")).unwrap();
        let ring = win.update(|w, _| {
            let scale = w.scale_factor();
            let link = link.scale(scale);
            w.painted_quads().iter().any(|quad| {
                quad.border_widths.left.0 > 0.
                    && quad.border_color.a > 0.99
                    && quad.bounds.contains(&link.center())
                    && (quad.bounds.size.width.0 - link.size.width.0).abs() <= 3. * scale
            })
        });
        assert!(ring, "{name}");
    }
    win.simulate_keystrokes("enter");
    for _ in 0..3 {
        repeat_and_release(win, "enter");
    }
    assert_eq!(browser.opened(), [ADDRESS]);
    win.simulate_keystrokes("tab tab space");
    win.run_until_parked();
    assert_eq!(browser.opened(), ["https://example.org/b"]);
    assert_eq!(focused(win), (Role::Link, Some(links[2].into())));
    draft_kept(&view, win);
}

#[gpui::test]
fn assistive_technology_opens_a_link_that_wraps_around_other_words(cx: &mut TestAppContext) {
    let answer = format!("Some words that come first here, [a guide with a long title]({ADDRESS}) and more after it.");
    let (view, win) = drawer(cx, &answer);
    let browser = Launcher::new(&view, win);
    let lines = view.read_with(win, |v, _| {
        let frame = v.quotes.last_frame.borrow();
        let segment = frame.scope_segments("md-1")[0];
        let at = segment.display_text.find("a guide").unwrap();
        selection_rects(&segment.layout, at..segment.spans[0].range.end)
    });
    assert!(lines.len() > 1);
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    let link = tree.nodes.iter().find(|(_, node)| node.role() == Role::Link).unwrap().0;
    win.simulate_a11y_action(gpui::accesskit::ActionRequest {
        action: AccessibleAction::Click,
        target_tree: gpui::accesskit::TreeId::ROOT,
        target_node: link,
        data: None,
    });
    win.run_until_parked();
    assert_eq!(browser.opened(), [ADDRESS]);
    for line in lines {
        press(win, line.center(), MouseButton::Left);
        assert_eq!(browser.opened(), [ADDRESS]);
    }
}

#[gpui::test]
fn selecting_a_web_link_by_drag_or_more_clicks_opens_nothing_more(cx: &mut TestAppContext) {
    let answer = format!("Read [the Guide]({ADDRESS}) first");
    let (view, win) = drawer(cx, &answer);
    let browser = Launcher::new(&view, win);
    let link = view.read_with(win, |v, _| {
        let frame = v.quotes.last_frame.borrow();
        let segment = frame.scope_segments("md-1")[0];
        selection_rects(&segment.layout, "Read ".len().."Read the Guide".len())[0]
    });
    let selected = |win: &mut VisualTestContext| {
        view.read_with(win, |v, _| v.selection_pill_snapshot().map(|pill| pill.extracted))
    };
    let start = gpui::point(link.left() + px(1.), link.center().y);
    let end = gpui::point(link.right() + px(1.), link.center().y);
    win.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
    win.simulate_mouse_move(end, MouseButton::Left, Modifiers::default());
    win.simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
    win.run_until_parked();
    let ExtractedSelection { plain, markdown, .. } = selected(win).unwrap();
    assert_eq!(
        (plain.as_str(), markdown),
        ("the Guide", format!("[the Guide]({ADDRESS})"))
    );
    assert!(browser.opened().is_empty());

    let word = gpui::point(link.right() - px(6.), link.center().y);
    for (clicks, words, opens) in [
        (1, None, 1),
        (2, Some("Guide"), 0),
        (3, Some("Read the Guide (example.org/…) first"), 0),
    ] {
        win.simulate_event(gpui::MouseDownEvent {
            button: MouseButton::Left,
            position: word,
            modifiers: Modifiers::default(),
            click_count: clicks,
            first_mouse: false,
        });
        win.simulate_event(gpui::MouseUpEvent {
            button: MouseButton::Left,
            position: word,
            modifiers: Modifiers::default(),
            click_count: clicks,
        });
        win.run_until_parked();
        assert_eq!(selected(win).map(|s| s.plain).as_deref(), words, "{clicks}");
        assert_eq!(browser.opened().len(), opens, "{clicks}");
    }
}

#[gpui::test]
fn only_a_left_release_in_place_on_the_link_still_shown_there_follows_it(cx: &mut TestAppContext) {
    type Step = fn(&Entity<AgentSurface>, &mut VisualTestContext, gpui::Point<gpui::Pixels>);
    fn up(win: &mut VisualTestContext, at: gpui::Point<gpui::Pixels>, button: MouseButton) {
        win.simulate_mouse_up(at, button, Modifiers::default());
    }
    fn drag(win: &mut VisualTestContext, at: gpui::Point<gpui::Pixels>) {
        win.simulate_mouse_move(at, MouseButton::Left, Modifiers::default());
    }
    fn answer(view: &Entity<AgentSurface>, win: &mut VisualTestContext, answer: &str) {
        deliver(
            view,
            win,
            json!({"reply":"resumed","thread":"parent","turns":[
                {"turn":1,"message":"How is the work going?","state":"done","answer":answer}
            ]}),
        );
    }
    fn wheel(win: &mut VisualTestContext, at: gpui::Point<gpui::Pixels>, by: f32) {
        win.simulate_event(gpui::ScrollEvent {
            position: at,
            delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(by))),
            ..Default::default()
        });
        win.run_until_parked();
    }
    let ways: [(&str, bool, Step); 18] = [
        ("a release in place", true, |_, win, at| up(win, at, MouseButton::Left)),
        ("a small slip", true, |_, win, at| {
            let near = at + gpui::point(px(0.), px(3.));
            drag(win, near);
            up(win, near, MouseButton::Left);
        }),
        ("a redraw with the same link", true, |view, win, at| {
            answer(
                view,
                win,
                &format!("[Renamed]({ADDRESS})\n\n[Other](crowbar-thread://t-abc)\n\nMore"),
            );
            up(win, at, MouseButton::Left);
        }),
        ("a lost release", false, |_, win, at| {
            win.simulate_mouse_move(at + gpui::point(px(1.), px(0.)), None, Modifiers::default());
        }),
        ("a lost release, then a late one", false, |_, win, at| {
            win.simulate_mouse_move(at, None, Modifiers::default());
            up(win, at, MouseButton::Left);
        }),
        ("a drag that comes back", false, |_, win, at| {
            drag(win, at + gpui::point(px(0.), px(60.)));
            drag(win, at);
            up(win, at, MouseButton::Left);
        }),
        ("a right click", false, |_, win, at| {
            win.simulate_mouse_down(at, MouseButton::Right, Modifiers::default());
            up(win, at, MouseButton::Right);
            up(win, at, MouseButton::Left);
        }),
        ("a middle release", false, |_, win, at| {
            up(win, at, MouseButton::Middle);
            up(win, at, MouseButton::Left);
        }),
        ("a middle press", false, |_, win, at| {
            win.simulate_mouse_down(at, MouseButton::Middle, Modifiers::default());
            up(win, at, MouseButton::Left);
        }),
        ("a middle press beside the drawer's words", false, |_, win, at| {
            win.simulate_mouse_down(gpui::point(px(2.), px(790.)), MouseButton::Middle, Modifiers::default());
            up(win, at, MouseButton::Left);
        }),
        ("a wheel there and back", false, |_, win, at| {
            wheel(win, at, -30.);
            wheel(win, at, 30.);
            up(win, at, MouseButton::Left);
        }),
        ("the link gone", false, |view, win, at| {
            answer(view, win, "Nothing to follow here");
            up(win, at, MouseButton::Left);
        }),
        ("another destination", false, |view, win, at| {
            answer(
                view,
                win,
                "[Guide](https://other.example/a)\n\n[Other](crowbar-thread://t-404)",
            );
            up(win, at, MouseButton::Left);
        }),
        ("another kind of link", false, |view, win, at| {
            answer(view, win, "[Guide](file:///a)\n\n[Other](https://other.example/a)");
            up(win, at, MouseButton::Left);
        }),
        ("the link moved", false, |view, win, at| {
            answer(
                view,
                win,
                &format!("New\n\nwords\n\nfirst\n\n[Guide]({ADDRESS})\n\n[Other](crowbar-thread://t-abc)"),
            );
            up(win, at, MouseButton::Left);
        }),
        ("a menu from the keyboard", false, |_, win, at| {
            win.simulate_keystrokes("shift-f10");
            up(win, at, MouseButton::Left);
        }),
        ("another thread with the same link there", false, |view, win, at| {
            deliver(
                view,
                win,
                json!({"event":"threads","threads":[
                    {"thread":"parent","title":"Research"},
                    {"thread":"t-abc","title":"Check the tables","working":true},
                    {"thread":"next","title":"Next"}
                ]}),
            );
            view.update_in(win, |v, w, cx| v.action(ThreadAction::Open("next".into()), w, cx));
            deliver(
                view,
                win,
                json!({"reply":"resumed","thread":"next","turns":[
                    {"turn":1,"message":"How is the work going?","state":"done",
                     "answer":format!("[Guide]({ADDRESS})\n\n[Other](crowbar-thread://t-abc)")}
                ]}),
            );
            up(win, at, MouseButton::Left);
        }),
        ("an archived thread's panel", false, |view, win, at| {
            view.update_in(win, |v, w, cx| {
                v.action(ThreadAction::ArchivedThread("t-123".into()), w, cx);
            });
            win.run_until_parked();
            up(win, at, MouseButton::Left);
        }),
    ];
    let mut wrong = Vec::new();
    for (link, thread) in [("link:md-1:0:0", false), ("thread-link:t-abc", true)] {
        for (way, follows, step) in &ways {
            let filler = "A longer paragraph.\n\n".repeat(40);
            let (view, win) = drawer(
                cx,
                &format!("[Guide]({ADDRESS})\n\n[Other](crowbar-thread://t-abc)\n\n{filler}"),
            );
            let browser = Launcher::new(&view, win);
            view.read_with(win, |v, _| {
                v.scroll.active.handle.set_offset(gpui::point(px(0.), px(0.)));
            });
            win.update(|w, _| w.refresh());
            win.run_until_parked();
            let at = control_bounds(&view, win, link).unwrap().center();
            win.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
            step(&view, win, at);
            win.run_until_parked();
            let opened = browser.opened().len();
            let changed = view.read_with(win, |v, cx| v.model.read(cx).agent.state().thread() == Some("t-abc"));
            if (opened, changed) != (usize::from(*follows && !thread), *follows && thread) {
                wrong.push(format!("{link} after {way}: opened {opened}, changed thread {changed}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[gpui::test]
fn a_click_that_slips_a_little_anywhere_on_a_link_follows_it_and_selects_nothing(cx: &mut TestAppContext) {
    let (view, win) = drawer(cx, &format!("[A guide with a title]({ADDRESS})"));
    let browser = Launcher::new(&view, win);
    let link = control_bounds(&view, win, "link:md-1:0:0").unwrap();
    let mut wrong = Vec::new();
    for step in 0..12_u8 {
        for slip in [-3., -2., -1., 1., 2., 3.] {
            let at = gpui::point(link.left() + px(8. + f32::from(step) * 7.3), link.center().y);
            let near = at + gpui::point(px(slip), px(0.));
            win.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
            win.simulate_mouse_move(near, MouseButton::Left, Modifiers::default());
            win.simulate_mouse_up(near, MouseButton::Left, Modifiers::default());
            win.run_until_parked();
            let selected = view.read_with(win, |v, _| v.has_selection());
            if browser.opened() != [ADDRESS] || selected {
                wrong.push((step, slip, selected));
            }
        }
    }
    assert!(wrong.is_empty(), "{} of 72: {wrong:?}", wrong.len());
    let center = link.center();
    for (edge, out) in [
        (
            gpui::point(link.left() + px(1.), center.y),
            gpui::point(px(-3.), px(0.)),
        ),
        (
            gpui::point(link.right() - px(1.), center.y),
            gpui::point(px(3.), px(0.)),
        ),
        (gpui::point(center.x, link.top() + px(1.)), gpui::point(px(0.), px(-3.))),
        (
            gpui::point(center.x, link.bottom() - px(1.)),
            gpui::point(px(0.), px(3.)),
        ),
    ] {
        win.simulate_mouse_down(edge, MouseButton::Left, Modifiers::default());
        win.simulate_mouse_move(edge + out, MouseButton::Left, Modifiers::default());
        win.simulate_mouse_up(edge + out, MouseButton::Left, Modifiers::default());
        win.run_until_parked();
        if browser.opened() != [ADDRESS] || view.read_with(win, |v, _| v.has_selection()) {
            wrong.push((99, f32::from(out.x + out.y), false));
        }
    }
    assert!(wrong.is_empty(), "across an edge: {wrong:?}");
}

#[gpui::test]
fn another_button_calls_a_link_press_off_over_layers_that_cover_the_drawer(cx: &mut TestAppContext) {
    let (view, win) = drawer(cx, &format!("[Guide]({ADDRESS})"));
    win.simulate_resize(size(px(1200.), px(800.)));
    win.run_until_parked();
    let browser = Launcher::new(&view, win);
    let link = control_bounds(&view, win, "link:md-1:0:0").unwrap().center();
    let divider = control_bounds(&view, win, "resize-threads").unwrap().center();
    win.simulate_mouse_down(link, MouseButton::Left, Modifiers::default());
    win.simulate_mouse_down(divider, MouseButton::Middle, Modifiers::default());
    win.simulate_mouse_up(link, MouseButton::Left, Modifiers::default());
    win.run_until_parked();
    assert!(browser.opened().is_empty(), "the divider");

    let (view, win) = archived_transcript(cx, false, &format!("[Guide]({ADDRESS})\n\nOther words"));
    let browser = Launcher::new(&view, win);
    let link = control_bounds(&view, win, "link:archived-past:0:0").unwrap().center();
    for button in [MouseButton::Middle, MouseButton::Right] {
        win.simulate_mouse_down(link, MouseButton::Left, Modifiers::default());
        win.simulate_mouse_down(link + gpui::point(px(0.), px(30.)), button, Modifiers::default());
        win.simulate_mouse_up(link, MouseButton::Left, Modifiers::default());
        win.run_until_parked();
        assert!(browser.opened().is_empty(), "{button:?} in an archived thread");
    }
    press(win, link, MouseButton::Left);
    assert_eq!(browser.opened(), [ADDRESS]);
}

#[gpui::test]
fn a_press_held_while_the_drawer_hides_opens_nothing(cx: &mut TestAppContext) {
    let (view, win) = drawer(cx, &format!("[Guide]({ADDRESS})"));
    let browser = Launcher::new(&view, win);
    let at = control_bounds(&view, win, "link:md-1:0:0").unwrap().center();
    win.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
    let model = view.read_with(win, |v, _| v.model.clone());
    let hidden = view.downgrade();
    drop(view);
    win.update(|w, cx| crate::drawer::window::keep_layer(&model, "Virtual-1".into(), w, cx));
    win.simulate_mouse_up(at, MouseButton::Left, Modifiers::default());
    win.run_until_parked();
    assert!(hidden.upgrade().is_none());
    assert!(browser.opened().is_empty());
}

#[gpui::test]
fn the_link_menu_copies_and_opens_from_the_pointer_and_the_keyboard(cx: &mut TestAppContext) {
    let answer = format!("[Guide]({ADDRESS}) and [Guide]({ADDRESS})");
    let (view, win) = drawer(cx, &answer);
    let browser = Launcher::new(&view, win);
    write_in_draft(&view, win);
    let link = control_bounds(&view, win, "link:md-1:0:0").unwrap();
    press(win, link.center(), MouseButton::Right);
    assert_eq!(names(win, Role::MenuItem), ["Open link", "Copy link"]);
    assert!(has(win, Role::Menu, "Link"));
    click_drawer_control(&view, win, "thread-menu:copy-link");
    assert_eq!(clipboard(win).as_deref(), Some(ADDRESS));
    assert!(copied(win));
    let note = win.debug_bounds("link-copied").unwrap();
    assert!(!note.intersects(&link) && note.left() >= px(0.) && note.top() >= px(0.));
    assert!(win.update(|w, cx| view.read(cx).input.focus_handle(cx).is_focused(w)));
    win.executor().advance_clock(Duration::from_millis(1600));
    win.run_until_parked();
    assert!(!copied(win));

    win.write_to_clipboard(ClipboardItem::new_string("Before".into()));
    for key in ["shift-f10", "menu"] {
        write_in_draft(&view, win);
        win.simulate_keystrokes("shift-tab");
        win.run_until_parked();
        win.simulate_keystrokes(key);
        win.run_until_parked();
        win.simulate_keystrokes("escape");
        win.run_until_parked();
        assert!(names(win, Role::MenuItem).is_empty(), "{key}");
        assert_eq!(focused(win).0, Role::Link, "{key}");
        assert_eq!(clipboard(win).as_deref(), Some("Before"), "{key}");
        win.simulate_keystrokes(key);
        win.simulate_keystrokes("enter");
        win.run_until_parked();
        assert_eq!(browser.opened(), [ADDRESS], "{key}");
        win.simulate_keystrokes(key);
        win.simulate_keystrokes("down enter");
        win.run_until_parked();
        assert_eq!(clipboard(win).as_deref(), Some(ADDRESS), "{key}");
        assert!(copied(win), "{key}");
        assert_eq!(focused(win).0, Role::Link, "{key}");
        assert!(browser.opened().is_empty(), "{key}");
        win.write_to_clipboard(ClipboardItem::new_string("Before".into()));
    }
    draft_kept(&view, win);
}

#[gpui::test]
fn a_link_that_cannot_open_says_so_and_offers_its_address(cx: &mut TestAppContext) {
    for theme in [nullkeel_dark(), nullkeel_light()] {
        for (width, text) in [(360., 13), (1024., 13), (320., 20)] {
            let (view, win) = drawer(cx, &format!("[Guide]({ADDRESS})"));
            win.simulate_resize(size(px(width), px(800.)));
            let model = view.read_with(win, |v, _| v.model.clone());
            model.update(win, |m, _| {
                let mut catalog = crate::theme_catalog::showing(&theme);
                catalog.active.text_size = text_size(text);
                m.themes = Some(catalog);
            });
            let _failing = without_browser(&view, win);
            write_in_draft(&view, win);
            click_drawer_control(&view, win, "link:md-1:0:0");
            assert!(has(win, Role::Alert, ALERT), "{theme:?} {width}");
            for control in ["copy-unopened-link", "dismiss-unopened-link"] {
                let bounds = control_bounds(&view, win, control).unwrap();
                assert!(
                    bounds.left() >= px(0.) && bounds.right() <= px(width),
                    "{control} {width} {text}"
                );
            }
            click_drawer_control(&view, win, "copy-unopened-link");
            assert_eq!(clipboard(win).as_deref(), Some(ADDRESS));
            assert!(has(win, Role::Button, "Copied"));
            assert!(win.update(|w, cx| view.read(cx).input.focus_handle(cx).is_focused(w)));
            draft_kept(&view, win);
            click_drawer_control(&view, win, "link:md-1:0:0");
            assert!(has(win, Role::Alert, ALERT));
            assert!(!has(win, Role::Button, "Copied"));

            let browser = Launcher::new(&view, win);
            click_drawer_control(&view, win, "link:md-1:0:0");
            assert_eq!(browser.opened(), [ADDRESS]);
            assert!(!has(win, Role::Alert, ALERT));
        }
    }
}

#[gpui::test]
fn the_notice_of_a_link_that_cannot_open_works_by_keyboard_and_stays_with_its_thread(cx: &mut TestAppContext) {
    let (view, win) = drawer(cx, &format!("[Guide]({ADDRESS})"));
    let _failing = without_browser(&view, win);
    write_in_draft(&view, win);
    win.simulate_keystrokes("shift-tab enter");
    win.run_until_parked();
    assert!(has(win, Role::Alert, ALERT));
    let reach = |win: &mut VisualTestContext, name: &str| {
        for _ in 0..12 {
            win.simulate_keystrokes("tab");
            win.run_until_parked();
            if focused(win).1.as_deref() == Some(name) {
                return;
            }
        }
        panic!("Tab never reached {name}");
    };
    reach(win, "Copy link");
    win.simulate_keystrokes("enter");
    win.run_until_parked();
    assert_eq!(clipboard(win).as_deref(), Some(ADDRESS));
    reach(win, "Dismiss");
    win.simulate_keystrokes("enter");
    win.run_until_parked();
    assert!(!has(win, Role::Alert, ALERT));
    assert!(win.update(|w, cx| view.read(cx).input.focus_handle(cx).is_focused(w)));
    draft_kept(&view, win);

    click_drawer_control(&view, win, "link:md-1:0:0");
    assert!(has(win, Role::Alert, ALERT));
    view.update_in(win, |v, w, cx| v.action(ThreadAction::Open("t-abc".into()), w, cx));
    win.run_until_parked();
    assert!(!has(win, Role::Alert, ALERT));
}

#[gpui::test]
fn an_address_the_browser_never_gets_is_copied_and_says_so(cx: &mut TestAppContext) {
    let addresses = [
        ("file://example.org/etc/hostname", "Files (example.org/…)"),
        ("docs/guide.md", "Files (docs/…)"),
        ("mailto:ana@example.org", "Files (mailto:ana@example.org)"),
        ("javascript:alert`1`", "Files (javascript:alert`1`)"),
        ("https://example.org@other.example/a", "Files (other.example/…)"),
        ("https://other.example\\@example.org/a", "Files (other.example/…)"),
        ("https://ex\u{0430}mple.org/a", "Files (ex\u{0430}mple.org/…)"),
    ];
    for (address, shown) in addresses {
        let (view, win) = drawer(cx, &format!("[Files]({address})"));
        let browser = Launcher::new(&view, win);
        let text = view.read_with(win, |v, _| {
            v.quotes.last_frame.borrow().scope_segments("md-1")[0]
                .display_text
                .clone()
        });
        assert_eq!(text, shown);
        assert!(names(win, Role::Link).is_empty(), "{address}");
        let link = control_bounds(&view, win, "link:md-1:0:0").unwrap();
        press(win, link.center(), MouseButton::Left);
        assert_eq!(clipboard(win).as_deref(), Some(address));
        assert!(copied(win), "{address}");
        win.executor().advance_clock(Duration::from_millis(1600));
        win.run_until_parked();
        assert!(!copied(win), "{address}");

        win.write_to_clipboard(ClipboardItem::new_string("Before".into()));
        write_in_draft(&view, win);
        win.simulate_keystrokes("shift-tab");
        win.run_until_parked();
        assert_eq!(
            focused(win),
            (Role::Button, Some(format!("Copy address of Files, {address}")))
        );
        win.simulate_keystrokes("enter");
        win.run_until_parked();
        assert_eq!(clipboard(win).as_deref(), Some(address));
        assert!(copied(win), "{address}");
        press(win, link.center(), MouseButton::Right);
        assert_eq!(names(win, Role::MenuItem), ["Copy link"], "{address}");
        assert!(browser.opened().is_empty(), "{address}");
        draft_kept(&view, win);
    }
}

#[gpui::test]
fn a_styled_title_is_one_link_and_a_hidden_host_is_shown_beside_a_bare_address(cx: &mut TestAppContext) {
    let (view, win) = drawer(
        cx,
        &format!(
            "[see **the** `guide`]({ADDRESS})\n\nhttps://example.org@other.example/a\n\nhttps://xn--mnchen-3ya.example/a"
        ),
    );
    let text = view.read_with(win, |v, _| {
        let frame = v.quotes.last_frame.borrow();
        frame
            .scope_segments("md-1")
            .iter()
            .map(|s| s.display_text.clone())
            .collect::<Vec<_>>()
    });
    assert_eq!(
        text,
        [
            "see the guide (example.org/…)",
            "https://example.org@other.example/a (other.example/…)",
            "https://xn--mnchen-3ya.example/a"
        ]
    );
    assert_eq!(
        names(win, Role::Link),
        [
            "Open see the guide, example.org",
            "Open https://xn--mnchen-3ya.example/a"
        ]
    );
}

#[gpui::test]
fn links_in_code_and_in_words_from_other_apps_stay_literal(cx: &mut TestAppContext) {
    let (view, win) = drawer_with_turn(
        cx,
        json!({
            "turn":1,"state":"done",
            "message":format!("From clipboard:\n> [copied]({ADDRESS})"),
            "answer":format!("`[inline]({ADDRESS})`\n```md\n[fenced]({ADDRESS})\n```")
        }),
    );
    let text = view.read_with(win, |v, _| {
        let frame = v.quotes.last_frame.borrow();
        frame
            .segments
            .iter()
            .map(|s| s.display_text.clone())
            .collect::<String>()
    });
    for label in ["copied", "inline", "fenced"] {
        assert!(text.contains(&format!("[{label}]({ADDRESS})")), "{text}");
    }
    assert!(names(win, Role::Link).is_empty());
}

#[gpui::test]
fn a_web_link_opens_and_reports_a_failure_from_a_quote_a_table_and_a_subagents_pane(cx: &mut TestAppContext) {
    let answer = format!("> [Quoted]({ADDRESS})\n\n| Where |\n| --- |\n| [Cell]({ADDRESS}) |");
    let turn = json!({"turn":1,"state":"done","ended":2,"message":"Look","answer":answer,"subagents":[
        {"subagent":"helper","title":"Helper","state":"done",
         "messages":[{"role":"answer","text":format!("[Found]({ADDRESS})")}]}]});
    for width in [360., 1024.] {
        let (view, win) = drawer_with_turn(cx, turn.clone());
        win.simulate_resize(size(px(width), px(800.)));
        win.run_until_parked();
        let browser = Launcher::new(&view, win);
        assert_eq!(
            names(win, Role::Link),
            ["Open Quoted, example.org", "Open Cell, example.org"]
        );
        let ids = view.read_with(win, |v, _| {
            let frame = v.frame.borrow();
            let ids = frame.controls.iter().map(|(id, ..)| id.clone());
            ids.filter(|id| id.starts_with("link:")).collect::<Vec<_>>()
        });
        for id in ids {
            click_drawer_control(&view, win, &id);
            assert_eq!(browser.opened(), [ADDRESS], "{id}");
        }
        view.update_in(win, |v, w, cx| v.action(ThreadAction::Subagent("helper".into()), w, cx));
        win.run_until_parked();
        assert!(names(win, Role::Link).contains(&"Open Found, example.org".to_owned()));
        click_drawer_control(&view, win, "link:sub-helper-0:0:0");
        assert_eq!(browser.opened(), [ADDRESS]);
        let _failing = without_browser(&view, win);
        click_drawer_control(&view, win, "link:sub-helper-0:0:0");
        assert_eq!(names(win, Role::Alert), [ALERT], "{width}");
    }
}

#[gpui::test]
fn a_web_link_opens_from_a_side_and_from_the_conversation_beside_it(cx: &mut TestAppContext) {
    let (view, win) = drawer(cx, "Done.");
    win.simulate_resize(size(px(940.), px(900.)));
    let side = json!({"thread":"parent","turn":1,"independent":false,"context":"handoff"});
    let turn = |answer: String| json!([{"turn":1,"message":"Look","state":"done","answer":answer}]);
    deliver(
        &view,
        win,
        json!({"event":"threads","threads":[
            {"thread":"parent","title":"Plan","turns":1},
            {"thread":"side","title":"Question","side":side}
        ]}),
    );
    view.update_in(win, |v, w, cx| v.action(ThreadAction::Open("side".into()), w, cx));
    for reply in [
        json!({"reply":"resumed","thread":"side","side":side,"turns":turn(format!("[Here]({ADDRESS})"))}),
        json!({"reply":"task-parent","thread":"parent","parent":{
            "thread":"parent","title":"Plan","turns":turn(format!("[There]({ADDRESS})"))}}),
    ] {
        deliver(&view, win, reply);
    }
    let mut links = names(win, Role::Link);
    links.retain(|name| name.ends_with(", example.org"));
    links.sort();
    assert_eq!(links, ["Open Here, example.org", "Open There, example.org"]);
    let ids = view.read_with(win, |v, _| {
        let frame = v.frame.borrow();
        let ids = frame.controls.iter().map(|(id, ..)| id.clone());
        ids.filter(|id| id.starts_with("link:")).collect::<Vec<_>>()
    });
    assert_eq!(ids.len(), 2);
    for id in ids {
        let browser = Launcher::new(&view, win);
        click_drawer_control(&view, win, &id);
        assert_eq!(browser.opened(), [ADDRESS], "{id}");
        let _failing = without_browser(&view, win);
        click_drawer_control(&view, win, &id);
        assert_eq!(names(win, Role::Alert), [ALERT], "{id}");
    }
}

#[gpui::test]
fn a_web_link_under_a_streaming_answer_keeps_the_keyboard(cx: &mut TestAppContext) {
    let (view, win) = drawer_with_turn(
        cx,
        json!({"turn":1,"state":"working","message":"Look","answer":format!("[Guide]({ADDRESS})\n\nMore")}),
    );
    let browser = Launcher::new(&view, win);
    write_in_draft(&view, win);
    for _ in 0..20 {
        win.simulate_keystrokes("shift-tab");
        win.run_until_parked();
        if focused(win).0 == Role::Link {
            break;
        }
    }
    deliver(
        &view,
        win,
        json!({"event":"text","thread":"parent","turn":1,"text":" words and [Next](https://example.org/n)"}),
    );
    assert_eq!(focused(win), (Role::Link, Some("Open Guide, example.org".into())));
    win.simulate_keystrokes("enter");
    win.run_until_parked();
    assert_eq!(browser.opened(), [ADDRESS]);
}

fn archived_transcript<'a>(
    cx: &'a mut TestAppContext,
    from_list: bool,
    messages: &str,
) -> (Entity<AgentSurface>, &'a mut VisualTestContext) {
    let (view, win) = drawer(cx, "Done.");
    deliver(
        &view,
        win,
        json!({"event":"threads","threads":[
            {"thread":"parent","title":"Research","turns":1},
            {"thread":"past","title":"Footnotes","archived":true,"turns":1,"cwd":"/work/Archive"}
        ]}),
    );
    if from_list {
        view.update_in(win, |v, w, cx| v.action(ThreadAction::List, w, cx));
        win.run_until_parked();
        view.read_with(win, |v, cx| assert!(v.model.read(cx).agent.state().list_view()));
    }
    view.update_in(win, |v, w, cx| {
        v.action(ThreadAction::ArchivedThread("past".into()), w, cx);
        v.model.update(cx, |m, _| {
            m.agent.handle_event(AgentEvent::Transcript {
                thread: "past".into(),
                markdown: messages.into(),
            })
        });
        cx.notify();
    });
    win.run_until_parked();
    assert!(has(win, Role::Dialog, "Footnotes"));
    (view, win)
}

#[gpui::test]
fn links_in_an_archived_transcript_open_copy_and_show_their_menu_over_the_panel(cx: &mut TestAppContext) {
    for from_list in [false, true] {
        let (view, win) = archived_transcript(
            cx,
            from_list,
            &format!("[Guide]({ADDRESS})\n\n[Mail](mailto:me@example.org)"),
        );
        let browser = Launcher::new(&view, win);
        win.write_to_clipboard(ClipboardItem::new_string("Before".into()));
        click_drawer_control(&view, win, "link:archived-past:0:0");
        assert_eq!(browser.opened(), [ADDRESS], "{from_list}");
        click_drawer_control(&view, win, "link:archived-past:1:0");
        assert_eq!(clipboard(win).as_deref(), Some("mailto:me@example.org"), "{from_list}");
        assert!(copied(win), "{from_list}");

        let link = control_bounds(&view, win, "link:archived-past:0:0").unwrap();
        press(win, link.center(), MouseButton::Right);
        assert_eq!(names(win, Role::MenuItem), ["Open link", "Copy link"], "{from_list}");
        click_drawer_control(&view, win, "thread-menu:copy-link");
        assert_eq!(clipboard(win).as_deref(), Some(ADDRESS), "{from_list}");
        assert!(has(win, Role::Dialog, "Footnotes"), "{from_list}");

        for _ in 0..12 {
            if focused(win).0 == Role::Link {
                break;
            }
            win.simulate_keystrokes("tab");
            win.run_until_parked();
        }
        assert_eq!(focused(win).0, Role::Link, "{from_list}");
        win.simulate_keystrokes("shift-f10");
        win.run_until_parked();
        assert_eq!(names(win, Role::MenuItem), ["Open link", "Copy link"], "{from_list}");
        press(win, gpui::point(px(2.), px(790.)), MouseButton::Left);
        assert!(names(win, Role::MenuItem).is_empty(), "{from_list}");
        assert!(has(win, Role::Dialog, "Footnotes"), "{from_list}");
        assert_eq!(focused(win).0, Role::Link, "{from_list}");
        win.simulate_keystrokes("menu escape");
        win.run_until_parked();
        assert!(has(win, Role::Dialog, "Footnotes"), "{from_list}");
        assert_eq!(focused(win).0, Role::Link, "{from_list}");
        win.simulate_keystrokes("enter");
        win.run_until_parked();
        assert_eq!(browser.opened(), [ADDRESS], "{from_list}");
        press(win, gpui::point(px(2.), px(790.)), MouseButton::Left);
        assert!(!has(win, Role::Dialog, "Footnotes"), "{from_list}");
    }
}

#[gpui::test]
fn a_link_that_cannot_open_from_an_archived_transcript_says_so_there_and_only_there(cx: &mut TestAppContext) {
    for (from_list, width) in [(false, 360.), (true, 360.), (true, 1024.)] {
        let (view, win) = archived_transcript(cx, from_list, &format!("[Guide]({ADDRESS})"));
        win.simulate_resize(size(px(width), px(800.)));
        win.run_until_parked();
        let _failing = without_browser(&view, win);
        click_drawer_control(&view, win, "link:archived-past:0:0");
        assert_eq!(names(win, Role::Alert), [ALERT], "{from_list} {width}");
        win.update(|w, _| w.refresh());
        win.run_until_parked();
        click_drawer_control(&view, win, "copy-unopened-link");
        assert_eq!(clipboard(win).as_deref(), Some(ADDRESS), "{from_list} {width}");
        click_drawer_control(&view, win, "dismiss-unopened-link");
        assert!(names(win, Role::Alert).is_empty(), "{from_list} {width}");
        assert!(has(win, Role::Dialog, "Footnotes"), "{from_list} {width}");

        click_drawer_control(&view, win, "link:archived-past:0:0");
        assert_eq!(names(win, Role::Alert), [ALERT], "{from_list} {width}");
        view.update_in(win, |v, w, cx| v.action(ThreadAction::CancelMakeProject, w, cx));
        win.run_until_parked();
        assert!(!has(win, Role::Dialog, "Footnotes"), "{from_list} {width}");
        assert!(names(win, Role::Alert).is_empty(), "{from_list} {width}");
    }
}

#[gpui::test]
fn a_late_failure_says_nothing_after_the_thread_changes_or_the_link_is_opened_again(cx: &mut TestAppContext) {
    let (view, win) = drawer(cx, &format!("[Guide]({ADDRESS})"));
    let failing = without_browser(&view, win);
    view.update_in(win, |v, w, cx| {
        v.open_web_link(ADDRESS.into(), cx);
        v.action(ThreadAction::Open("t-abc".into()), w, cx);
    });
    win.run_until_parked();
    assert_eq!(failing.opened(), [ADDRESS]);
    assert!(names(win, Role::Alert).is_empty());
    view.read_with(win, |v, _| assert_eq!(v.unopened_link(), None));

    let first = without_browser(&view, win);
    view.update_in(win, |v, _, cx| v.open_web_link(ADDRESS.into(), cx));
    let second = Launcher::new(&view, win);
    view.update_in(win, |v, _, cx| v.open_web_link(ADDRESS.into(), cx));
    win.run_until_parked();
    assert_eq!(first.opened(), [ADDRESS]);
    assert_eq!(second.opened(), [ADDRESS]);
    assert!(names(win, Role::Alert).is_empty());
}

#[gpui::test]
fn words_that_turn_the_text_around_cannot_disguise_the_host(cx: &mut TestAppContext) {
    for (answer, shown, name) in [
        (
            "[\u{202e}Guide](https://moc.elgoog.com/a)",
            "Guide (moc.elgoog.com/…)",
            "Open Guide, moc.elgoog.com",
        ),
        (
            "Read \u{202e}\u{2067}this: [Guide](https://moc.elgoog.com/a) first",
            "Read this: Guide (moc.elgoog.com/…) first",
            "Open Guide, moc.elgoog.com",
        ),
        (
            "[\u{202e}](https://moc.elgoog.com/a)",
            " (moc.elgoog.com/…)",
            "Open https://moc.elgoog.com/a",
        ),
        (
            "https://moc.elgoog.com/\u{202e}a",
            "https://moc.elgoog.com/a (moc.elgoog.com/…)",
            "Open https://moc.elgoog.com/a",
        ),
    ] {
        let (view, win) = drawer(cx, answer);
        let text = view.read_with(win, |v, _| {
            v.quotes.last_frame.borrow().scope_segments("md-1")[0]
                .display_text
                .clone()
        });
        assert_eq!(text, shown);
        assert_eq!(names(win, Role::Link), [name]);
        let browser = Launcher::new(&view, win);
        click_drawer_control(&view, win, "link:md-1:0:0");
        assert_eq!(browser.opened().len(), 1);
    }
}

fn link_to(address: &str) -> (crate::drawer::links::Link, String) {
    (
        super::super::markdown_view::address_link("Guide", address, None),
        super::super::markdown_view::link_place(address),
    )
}

proptest! {
    #[test]
    fn only_an_address_with_a_real_web_host_opens_in_a_browser_and_the_host_shown_is_that_one(
        address in "(https?|HTTPS|file|ftp|javascript|data|mailto)?(:|://|:/)?[a-z0-9.@:\\\\%\\[\\]é-]{0,16}[/?#]?[a-z@/:.]{0,8}",
        user in "[a-z.]{1,8}",
        host in "[a-z]{1,8}\\.(example|org)",
    ) {
        use crate::drawer::links::Link;
        for address in [address, format!("https://{host}/a@{user}"), format!("https://{user}@{host}/a")] {
            let (link, place) = link_to(&address);
            match (link, web_url_host(&address)) {
                (Link::Web { url, name }, Some(real)) => {
                    prop_assert_eq!(&url, &address);
                    let named = name.ends_with(&format!(", {real}"));
                    prop_assert!(named, "{}", name);
                    prop_assert!(place.starts_with(real));
                }
                (Link::Copy { url, name }, None) => {
                    prop_assert_eq!(&url, &address);
                    prop_assert!(name.ends_with(&address));
                }
                (Link::File { path, name }, None) => {
                    prop_assert!(path.starts_with('/'));
                    prop_assert!(name.ends_with(&path));
                }
                (link, real) => prop_assert!(false, "{:?} {:?}", link, real),
            }
        }
        prop_assert_eq!(link_to(&format!("https://{user}@{host}/a")).1, format!("{host}/…"));
    }
}
