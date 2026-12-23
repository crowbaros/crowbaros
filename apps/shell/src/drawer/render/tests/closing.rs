// SPDX-License-Identifier: MIT
use super::projects::{control_bounds, deliver, has};
use super::{new_thread_before_inventory, text_size};
use crate::agent::{CommandSender, types::AgentCommand};
use crate::drawer::AgentSurface;
use gpui::{Entity, Focusable, Role, TestAppContext, VisualTestContext, px, size};
use serde_json::{Value, json};
use std::sync::mpsc::Receiver;

const WAITS: &str = "Editor — notes.txt must close before this thread is archived. The app may be asking about unsaved work. End anyway loses what isn’t saved.";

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
    json!({"end":"archive","windows":["Editor — notes.txt"],"count":1,"asked":true})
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
        win.simulate_keystrokes("enter");
        assert!(rx.try_iter().any(
            |cmd| matches!(cmd, AgentCommand::AnswerClosing { thread, end: sent } if thread == "t" && sent == end)
        ));
        deliver(&view, win, waits(&Value::Null));
        deliver(&view, win, json!({"reply":"kept","thread":"t"}));
        assert!(control_bounds(&view, win, "keep-thread:t").is_none());
        assert!(writing(&view, win), "{name}");
    }
}

#[gpui::test]
fn both_answers_fit_a_narrow_drawer_at_every_text_size(cx: &mut TestAppContext) {
    let long = "Editor — a report with a very long name that goes on.txt";
    let many = json!({"end":"delete","windows":[long, "Terminal — make", "Browser — Map"],"count":5,"asked":false});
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
    for (closing, says, keep) in [
        (
            one_window(),
            "Editor — notes.txt must close before “Read the ending” is archived. The app may be asking about unsaved work. End anyway loses what isn’t saved.".to_owned(),
            "Keep thread",
        ),
        (
            json!({"end":"delete","windows":["Editor — notes.txt"],"count":2,"asked":true}),
            format!("Editor — notes.txt and 1 more window must close before “Read the ending” is deleted. {end}"),
            "Keep thread",
        ),
        (
            json!({"end":"archive","project":"one","windows":["A","B","C"],"count":5,"asked":true}),
            format!("A, B, C and 2 more windows must close before Books is archived. {end}"),
            "Keep project",
        ),
        (
            json!({"end":"archive","windows":["Editor — notes.txt"],"count":1,"asked":false}),
            "Editor — notes.txt must close before “Read the ending” is archived. Lever couldn’t ask it to close. Close it yourself. End anyway loses what isn’t saved.".to_owned(),
            "Keep thread",
        ),
    ] {
        deliver(&view, win, waits(&closing));
        assert!(has(win, Role::Status, &says), "{says}");
        assert!(has(win, Role::Button, keep), "{keep}");
    }
}
