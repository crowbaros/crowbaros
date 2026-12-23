// SPDX-License-Identifier: MIT
use super::projects::{control_bounds, deliver, has};
use super::{new_thread_before_inventory, text_size};
use crate::agent::{CommandSender, types::AgentCommand};
use crate::drawer::AgentSurface;
use gpui::{Entity, Focusable, Role, TestAppContext, VisualTestContext, px, size};
use serde_json::{Value, json};
use std::{sync::mpsc::Receiver, time::Duration};

const WAITS: &str = "Workspace 1: Editor — notes.txt must close before this thread is archived. The app may be asking about unsaved work. End anyway loses what isn’t saved.";

fn drawer(
    cx: &mut TestAppContext,
    text: u8,
    width: f32,
) -> (Entity<AgentSurface>, &mut VisualTestContext, Receiver<AgentCommand>) {
    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    cx.update(crowbar_ui::bind_text_input_keys);
    let model = new_thread_before_inventory(cx);
    let (tx, rx) = CommandSender::capture_commands();
    model.update(cx, |m, _| {
        m.agent_tx = Some(tx);
        let mut catalog = crate::theme_catalog::fallback(false, None).saved.catalog;
        catalog.active = crate::theme::embedded(&m.preferences);
        catalog.active.text_size = text_size(text);
        m.themes = Some(catalog);
    });
    let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., width, false, cx));
    win.simulate_resize(size(px(width), px(700.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    deliver(&view, win, json!({"reply":"sent","thread":"t","turn":1}));
    deliver(&view, win, json!({"event":"done","thread":"t","turn":1}));
    (view, win, rx)
}

fn waits(closing: &Value) -> Value {
    json!({"event":"threads","threads":[
        {"thread":"t","title":"Read the ending","cwd":"/work/Books","turns":1,"state":"done","closing":closing},
        {"thread":"other","title":"Footnotes","cwd":"/work/Notes","turns":1,"state":"done"}
    ]})
}

fn one_window() -> Value {
    json!({"revision":"r1","end":"archive","windows":["Workspace 1: Editor — notes.txt"],"count":1,"asked":true})
}

fn focused(win: &mut VisualTestContext) -> Option<String> {
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    let (_, node) = tree.nodes.iter().find(|(id, _)| *id == tree.focus)?;
    node.label().map(str::to_owned)
}

fn tab_to(win: &mut VisualTestContext, name: &str) {
    for _ in 0..60 {
        win.simulate_keystrokes("tab");
        if focused(win).is_some_and(|label| label.starts_with(name)) {
            return;
        }
    }
    panic!("Tab never reaches {name}");
}

fn settles(win: &mut VisualTestContext) {
    win.executor().advance_clock(Duration::from_millis(500));
}

fn answers(rx: &Receiver<AgentCommand>) -> Vec<(String, bool)> {
    let answers = rx.try_iter().filter_map(|command| match command {
        AgentCommand::AnswerClosing { thread, end, .. } => Some((thread, end)),
        _ => None,
    });
    answers.collect()
}

#[gpui::test]
fn the_keyboard_answers_a_thread_that_waits_for_a_window_and_returns_to_the_message(cx: &mut TestAppContext) {
    for (name, end) in [("Keep thread", false), ("End anyway", true)] {
        let (view, win, rx) = drawer(cx, 13, 360.);
        assert!(control_bounds(&view, win, "keep-thread:t").is_none());
        deliver(&view, win, waits(&one_window()));
        assert!(has(win, Role::Status, WAITS));
        let writing = |view: &Entity<AgentSurface>, win: &mut VisualTestContext| {
            win.update(|w, cx| view.read(cx).input.focus_handle(cx).is_focused(w))
        };
        assert!(writing(&view, win), "the notice takes no focus");
        tab_to(win, name);
        settles(win);
        win.simulate_keystrokes("enter");
        assert!(rx.try_iter().any(
            |cmd| matches!(cmd, AgentCommand::AnswerClosing { thread, end: sent, .. } if thread == "t" && sent == end)
        ));
        deliver(&view, win, waits(&Value::Null));
        deliver(&view, win, json!({"reply":"kept","thread":"t"}));
        assert!(control_bounds(&view, win, "keep-thread:t").is_none());
        assert!(writing(&view, win), "{name}");
    }
}

#[gpui::test]
fn a_key_meant_for_one_thread_never_ends_the_windows_of_the_next(cx: &mut TestAppContext) {
    for in_list in [false, true] {
        let (view, win, rx) = drawer(cx, 13, 360.);
        let both = |first: Value| {
            json!({"event":"threads","threads":[
                {"thread":"t","title":"Read the ending","cwd":"/work/Books","turns":1,"state":"done","closing":first},
                {"thread":"other","title":"Footnotes","cwd":"/work/Notes","turns":1,"state":"done","closing":one_window()}
            ]})
        };
        if in_list {
            win.simulate_keystrokes("ctrl-l");
        }
        deliver(&view, win, both(one_window()));
        tab_to(win, "End anyway");
        settles(win);
        deliver(&view, win, both(Value::Null));
        assert!(control_bounds(&view, win, "end-windows:other").is_some());
        settles(win);
        assert_ne!(
            focused(win).as_deref().map(|label| label.starts_with("End anyway")),
            Some(true)
        );
        win.simulate_keystrokes("enter");
        assert!(answers(&rx).is_empty(), "{in_list}");
        if !in_list {
            assert!(win.update(|w, cx| view.read(cx).input.focus_handle(cx).is_focused(w)));
        }
    }
}

#[gpui::test]
fn the_notice_moves_nothing_under_the_pointer_and_ends_no_window_as_it_appears(cx: &mut TestAppContext) {
    let (view, win, rx) = drawer(cx, 13, 360.);
    win.simulate_keystrokes("ctrl-l");
    deliver(&view, win, waits(&Value::Null));
    let rows = |win: &mut VisualTestContext| {
        ["thread:t", "thread:other", "list-settings"].map(|id| control_bounds(&view, win, id))
    };
    let before = rows(win);
    assert!(before.iter().all(Option::is_some), "{before:?}");
    deliver(&view, win, waits(&one_window()));
    assert_eq!(rows(win), before);
    let end = control_bounds(&view, win, "end-windows:t").unwrap().center();
    win.simulate_click(end, gpui::Modifiers::default());
    assert!(answers(&rx).is_empty(), "it has only just appeared");
    settles(win);
    win.simulate_click(end, gpui::Modifiers::default());
    assert_eq!(answers(&rx), [("t".to_owned(), true)]);
}

fn later() -> Value {
    json!({"revision":"r2","end":"archive","windows":["Workspace 1: Editor — notes.txt", "Workspace 1: Editor — todo.txt"],"count":2,"asked":true})
}

#[gpui::test]
fn a_key_meant_for_one_answer_never_gives_another(cx: &mut TestAppContext) {
    let gone = json!({"revision":"r0","end":"archive","windows":[],"count":0,"asked":true,"paused":true});
    let deletes =
        json!({"revision":"r3","end":"delete","windows":["Workspace 1: Editor — notes.txt"],"count":1,"asked":true});
    for (before, name, after) in [
        (&gone, "Archive thread", &later()),
        (&one_window(), "End anyway", &later()),
        (&one_window(), "End anyway", &deletes),
    ] {
        let (view, win, rx) = drawer(cx, 13, 360.);
        deliver(&view, win, waits(before));
        tab_to(win, name);
        settles(win);
        deliver(&view, win, waits(after));
        win.simulate_keystrokes("enter");
        assert!(answers(&rx).is_empty(), "{name}");
        assert!(win.update(|w, cx| view.read(cx).input.focus_handle(cx).is_focused(w)));
        settles(win);
        win.simulate_keystrokes("enter");
        assert!(answers(&rx).is_empty(), "{name}");
        tab_to(win, "End anyway");
        win.simulate_keystrokes("enter");
        assert_eq!(answers(&rx), [("t".to_owned(), true)]);
    }
}

#[gpui::test]
fn a_press_that_began_on_one_answer_never_gives_another(cx: &mut TestAppContext) {
    let (view, win, rx) = drawer(cx, 13, 360.);
    deliver(&view, win, waits(&one_window()));
    settles(win);
    let end = |win: &mut VisualTestContext| control_bounds(&view, win, "end-windows:t").unwrap().center();
    let at = end(win);
    win.simulate_mouse_down(at, gpui::MouseButton::Left, gpui::Modifiers::default());
    deliver(&view, win, waits(&later()));
    let at = end(win);
    win.simulate_mouse_move(at, gpui::MouseButton::Left, gpui::Modifiers::default());
    settles(win);
    win.simulate_mouse_up(at, gpui::MouseButton::Left, gpui::Modifiers::default());
    assert!(answers(&rx).is_empty());
    win.simulate_click(at, gpui::Modifiers::default());
    assert_eq!(answers(&rx), [("t".to_owned(), true)]);
}

#[gpui::test]
fn the_notice_lines_up_with_the_message_box_at_every_width(cx: &mut TestAppContext) {
    for width in [320., 640., 1000., 1800.] {
        let (view, win, _rx) = drawer(cx, 13, width);
        deliver(&view, win, waits(&one_window()));
        let keep = control_bounds(&view, win, "keep-thread:t").unwrap();
        let border = keep.left() - win.debug_bounds("composer-surround").unwrap().left();
        assert!((px(0.)..=px(2.)).contains(&border), "{width} {border:?}");
    }
}

#[gpui::test]
fn both_answers_fit_a_narrow_drawer_at_every_text_size(cx: &mut TestAppContext) {
    let long = "Workspace 1: Editor — a report with a very long name that goes on.txt";
    let many = json!({"revision":"r1","end":"delete","windows":[long, "Workspace 2: foot — make", "Workspace 3: Google Chrome — Map"],"count":5,"asked":false});
    for text in [11, 13, 20] {
        for width in [320., 360., 720.] {
            for closing in [&many, &one_window()] {
                let (view, win, _rx) = drawer(cx, text, width);
                deliver(&view, win, waits(closing));
                let at = |win: &mut VisualTestContext, id: &str| {
                    control_bounds(&view, win, id).unwrap_or_else(|| panic!("no {id} at {text}, {width}"))
                };
                let keep = at(win, "keep-thread:t");
                let end = at(win, "end-windows:t");
                for bounds in [keep, end] {
                    assert!(
                        bounds.left() >= px(0.) && bounds.right() <= px(width),
                        "{text} {width} {bounds:?}"
                    );
                    assert!(bounds.bottom() <= px(700.), "{text} {width} {bounds:?}");
                }
                assert!(!keep.intersects(&end), "{text} {width}");
            }
        }
    }
}

#[gpui::test]
fn the_list_names_the_thread_the_project_and_the_windows_that_are_waited_for(cx: &mut TestAppContext) {
    let (view, win, _rx) = drawer(cx, 13, 360.);
    deliver(
        &view,
        win,
        json!({"event":"projects","projects":[{"id":"one","name":"Books","primary":"/work/Books"}]}),
    );
    win.simulate_keystrokes("ctrl-l");
    let end = "The apps may be asking about unsaved work. End anyway loses what isn’t saved.";
    for (closing, says, keep, ends) in [
        (
            one_window(),
            "Workspace 1: Editor — notes.txt must close before “Read the ending” is archived. The app may be asking about unsaved work. End anyway loses what isn’t saved.".to_owned(),
            "Keep thread",
            "End anyway. Unsaved work in Workspace 1: Editor — notes.txt is lost.",
        ),
        (
            json!({"revision":"r1","end":"delete","windows":["Workspace 1: Editor — notes.txt"],"count":2,"asked":true}),
            format!("Workspace 1: Editor — notes.txt and 1 more window must close before “Read the ending” is deleted. {end}"),
            "Keep thread",
            "End anyway. Unsaved work in Workspace 1: Editor — notes.txt and 1 more window is lost.",
        ),
        (
            json!({"revision":"r1","end":"archive","project":"one","windows":["A","B","C"],"count":5,"asked":true}),
            format!("A, B, C and 2 more windows must close before Books is archived. {end}"),
            "Keep project",
            "End anyway. Unsaved work in A, B, C and 2 more windows is lost.",
        ),
        (
            json!({"revision":"r1","end":"archive","windows":["Workspace 1: Editor — notes.txt"],"count":1,"asked":true,"paused":true}),
            "Workspace 1: Editor — notes.txt is still open, so “Read the ending” was not archived. End anyway loses what isn’t saved.".to_owned(),
            "Keep thread",
            "End anyway. Unsaved work in Workspace 1: Editor — notes.txt is lost.",
        ),
        (
            json!({"revision":"r1","end":"archive","windows":["A","B"],"count":2,"asked":true,"paused":true}),
            "A and B are still open, so “Read the ending” was not archived. End anyway loses what isn’t saved.".to_owned(),
            "Keep thread",
            "End anyway. Unsaved work in A and B is lost.",
        ),
        (
            json!({"revision":"r1","end":"delete","windows":[],"count":0,"asked":true,"paused":true}),
            "The windows have closed, but “Read the ending” was not deleted. Keep it, or delete it now.".to_owned(),
            "Keep thread",
            "Delete thread",
        ),
        (
            json!({"revision":"r1","end":"archive","project":"one","windows":[],"count":0,"asked":true,"paused":true}),
            "The windows have closed, but Books was not archived. Keep it, or archive it now.".to_owned(),
            "Keep project",
            "Archive project",
        ),
        (
            json!({"revision":"r1","end":"archive","windows":[],"count":0,"asked":true}),
            "The windows have closed, but the desktop isn’t answering, so “Read the ending” isn’t archived yet. Lever goes on once the desktop answers.".to_owned(),
            "Keep thread",
            "Archive thread",
        ),
        (
            json!({"revision":"r1","end":"delete","windows":[],"count":0,"asked":true}),
            "The windows have closed, but the desktop isn’t answering, so “Read the ending” isn’t deleted yet. Lever goes on once the desktop answers.".to_owned(),
            "Keep thread",
            "Delete thread",
        ),
        (
            json!({"revision":"r1","end":"archive","windows":["Workspace 1: Editor — notes.txt"],"count":1,"asked":false}),
            "Workspace 1: Editor — notes.txt must close before “Read the ending” is archived. Lever couldn’t ask it to close. Close it yourself. End anyway loses what isn’t saved.".to_owned(),
            "Keep thread",
            "End anyway. Unsaved work in Workspace 1: Editor — notes.txt is lost.",
        ),
    ] {
        deliver(&view, win, waits(&closing));
        assert!(has(win, Role::Status, &says), "{says}");
        assert!(has(win, Role::Button, keep), "{keep}");
        assert!(has(win, Role::Button, ends), "{ends}");
    }
}

#[gpui::test]
fn the_keyboard_works_on_after_a_delete_is_confirmed(cx: &mut TestAppContext) {
    for (in_list, thread) in [(false, "t"), (true, "t"), (true, "other")] {
        for by_mouse in [false, true] {
            for answer in [Some("Keep thread"), Some("End anyway"), None] {
                let told = format!("{in_list} {thread} {by_mouse} {answer:?}");
                let (view, win, rx) = drawer(cx, 13, 360.);
                deliver(&view, win, waits(&Value::Null));
                if in_list {
                    win.simulate_keystrokes("ctrl-l");
                    let title = if thread == "t" { "Read the ending" } else { "Footnotes" };
                    tab_to(win, title);
                    win.simulate_keystrokes("shift-f10 up enter");
                } else {
                    win.simulate_input("/delete");
                    win.simulate_keystrokes("enter");
                }
                if by_mouse {
                    let confirm = control_bounds(&view, win, "confirm-delete").unwrap().center();
                    win.simulate_click(confirm, gpui::Modifiers::default());
                } else {
                    tab_to(win, "Delete thread");
                    win.simulate_keystrokes("enter");
                }
                let deletes = |command: &AgentCommand| matches!(command, AgentCommand::Lifecycle { thread: id, delete: true } if id == thread);
                assert!(rx.try_iter().any(|command| deletes(&command)), "{told}");
                if let Some(answer) = answer {
                    let closing = json!({"revision":"r1","end":"delete","windows":["Workspace 1: Editor — notes.txt"],"count":1,"asked":true});
                    let row = |id: &str, title: &str| {
                        let closing = if id == thread { &closing } else { &Value::Null };
                        json!({"thread":id,"title":title,"cwd":"/work/Books","turns":1,"state":"done","closing":closing})
                    };
                    deliver(
                        &view,
                        win,
                        json!({"event":"threads","threads":[row("t", "Read the ending"), row("other", "Footnotes")]}),
                    );
                    tab_to(win, answer);
                    settles(win);
                    win.simulate_keystrokes("enter");
                    assert_eq!(answers(&rx), [(thread.to_owned(), answer == "End anyway")], "{told}");
                } else {
                    win.simulate_keystrokes("tab");
                    assert!(focused(win).is_some(), "{told} waits");
                    deliver(&view, win, json!({"reply":"deleted","thread":thread,"warning":null}));
                    let left = if thread == "t" {
                        ("other", "Footnotes")
                    } else {
                        ("t", "Read the ending")
                    };
                    deliver(
                        &view,
                        win,
                        json!({"event":"threads","threads":[
                            {"thread":left.0,"title":left.1,"cwd":"/work/Books","turns":1,"state":"done"}
                        ]}),
                    );
                    win.simulate_keystrokes("tab");
                    let first = focused(win);
                    win.simulate_keystrokes("tab");
                    assert!(first.is_some() && first != focused(win), "{told} {first:?}");
                }
            }
        }
    }
}

#[gpui::test]
fn shift_tab_after_a_delete_from_the_list_goes_up_from_the_footer_to_keep_thread(cx: &mut TestAppContext) {
    for thread in ["t", "other"] {
        let (view, win, rx) = drawer(cx, 13, 360.);
        let waiting = |closing: &Value| {
            let row = |id: &str, title: &str| {
                let closing = if id == thread { closing } else { &Value::Null };
                json!({"thread":id,"title":title,"cwd":"/work/Books","turns":1,"state":"done","closing":closing})
            };
            json!({"event":"threads","threads":[row("t", "Read the ending"), row("other", "Footnotes")]})
        };
        deliver(&view, win, waiting(&Value::Null));
        win.simulate_keystrokes("ctrl-l");
        let row = control_bounds(&view, win, &format!("thread:{thread}"))
            .unwrap()
            .center();
        win.simulate_mouse_down(row, gpui::MouseButton::Right, gpui::Modifiers::default());
        win.simulate_mouse_up(row, gpui::MouseButton::Right, gpui::Modifiers::default());
        let delete = control_bounds(&view, win, "thread-menu:delete").unwrap().center();
        win.simulate_click(delete, gpui::Modifiers::default());
        win.simulate_keystrokes("shift-tab");
        assert_eq!(focused(win).as_deref(), Some("Delete thread"), "{thread}");
        win.simulate_keystrokes("enter");
        let deletes = |command: AgentCommand| matches!(command, AgentCommand::Lifecycle { thread: id, delete: true } if id == thread);
        assert!(rx.try_iter().any(deletes), "{thread}");
        let closing = json!({"revision":"r1","end":"delete","windows":["Workspace 1: Editor — notes.txt"],"count":1,"asked":true});
        deliver(&view, win, waiting(&closing));
        let order = [(); 3].map(|()| {
            win.simulate_keystrokes("shift-tab");
            focused(win).unwrap_or_default()
        });
        let end = "End anyway. Unsaved work in Workspace 1: Editor — notes.txt is lost.";
        assert_eq!(order, ["Lever Settings", end, "Keep thread"], "{thread}");
        settles(win);
        win.simulate_keystrokes("enter");
        assert_eq!(answers(&rx), [(thread.to_owned(), false)]);
    }
}
