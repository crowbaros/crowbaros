// SPDX-License-Identifier: MIT

use crate::drawer::{
    AgentSurface,
    selection::{SelectionPoint, ThreadSelection},
};
use gpui::{Entity, Focusable, Role, TestAppContext, VisualTestContext, px, size};

fn setup(cx: &mut TestAppContext) -> async_channel::Sender<Option<crowbar_protocol::launcher::SpellingSnapshot>> {
    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    cx.update(crowbar_ui::bind_text_input_keys);
    cx.update(|cx| {
        crowbar_ui::spelling::install_for_tests(
            || crowbar_spelling::Checker::for_tests(&["installation", "review", "the", "work"]),
            |_| Ok(()),
            cx,
        )
    })
}

fn drawer(cx: &mut TestAppContext) -> (Entity<AgentSurface>, &mut VisualTestContext) {
    let model = super::review_drawer(cx);
    let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., 480., false, cx));
    win.simulate_resize(size(px(480.), px(800.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    win.run_until_parked();
    (view, win)
}

fn offers(win: &mut VisualTestContext, text: &str) -> bool {
    win.run_until_parked();
    crowbar_ui::capture_window_tree(win)
        .unwrap()
        .nodes
        .iter()
        .any(|(_, node)| node.role() == Role::MenuItem && node.label() == Some(text))
}

#[gpui::test]
fn renaming_owns_the_keys_only_after_the_spelling_menu_closes(cx: &mut TestAppContext) {
    let _updates = setup(cx);
    let (view, win) = drawer(cx);
    win.simulate_keystrokes("ctrl-l");
    let rename = |win: &mut VisualTestContext| {
        win.update(|w, cx| view.update(cx, |view, cx| view.start_rename("parent".into(), w, cx)));
        win.run_until_parked();
        win.simulate_input("instalation");
        win.simulate_keystrokes("shift-f10");
        assert!(offers(win, "installation"));
    };
    rename(win);
    win.simulate_keystrokes("escape");
    assert!(!offers(win, "Ignore"));
    win.simulate_keystrokes("menu");
    assert!(offers(win, "installation"));
    win.simulate_keystrokes("down enter");
    win.simulate_keystrokes("menu");
    assert!(!offers(win, "Ignore"));
    win.simulate_keystrokes("escape escape");
    assert!(view.read_with(win, |v, cx| v.renaming.is_none() && v.rename_input.read(cx).is_empty()));
    rename(win);
    let scale = win.update(|window, _| window.scale_factor());
    let choice = crowbar_ui::assert_window_tree(win)
        .find(Role::MenuItem, "installation")
        .unwrap()
        .center_logical(scale)
        .unwrap();
    win.simulate_click(choice, Default::default());
    win.run_until_parked();
    win.update(|w, cx| {
        let v = view.read(cx);
        assert!(v.rename_input.focus_handle(cx).is_focused(w));
        assert_eq!(v.rename_input.read(cx).text(), "installation");
        assert_eq!(
            v.renaming,
            Some(crate::drawer::thread_list::Rename::Thread("parent".into()))
        );
    });
    win.simulate_keystrokes("ctrl-z");
    assert_eq!(
        view.read_with(win, |v, cx| v.rename_input.read(cx).text().to_string()),
        "instalation"
    );
    win.simulate_keystrokes("menu");
    assert!(offers(win, "installation"));
    win.simulate_keystrokes("enter");
    assert!(view.read_with(win, |v, cx| v.renaming.is_some()
        && v.rename_input.read(cx).text() == "installation"));
    win.simulate_event(gpui::KeyDownEvent {
        keystroke: gpui::Keystroke::parse("enter").unwrap(),
        is_held: true,
        prefer_character_input: false,
    });
    assert!(view.read_with(win, |v, _| v.renaming.is_some()));
    win.simulate_keystrokes("enter");
    assert!(view.read_with(win, |v, cx| v.renaming.is_none() && v.rename_input.read(cx).is_empty()));
}

#[gpui::test]
fn spelling_edits_only_the_comment_and_an_ignore_lasts_for_one_edit(cx: &mut TestAppContext) {
    let _updates = setup(cx);
    let (view, win) = drawer(cx);
    win.simulate_input("instalation");
    win.simulate_keystrokes("menu");
    assert!(offers(win, "installation"));
    win.simulate_keystrokes("down enter");
    win.update(|w, cx| {
        view.update(cx, |v, cx| {
            let segment = v
                .quotes
                .last_frame
                .borrow()
                .segments
                .iter()
                .find(|s| s.display_text == "Done")
                .unwrap()
                .clone();
            let anchor = SelectionPoint {
                segment: segment.segment_ix,
                offset: 0,
            };
            v.quotes.selection = Some(ThreadSelection {
                scope: segment.scope,
                anchor,
                head: SelectionPoint { offset: 4, ..anchor },
                granularity: Default::default(),
                anchor_word: 0..0,
                anchor_snippet: None,
                tail_snippet: None,
            });
            assert!(v.open_quote_popover_from_selection(w, cx));
        });
    });
    win.run_until_parked();
    win.simulate_input("instalation");
    win.simulate_keystrokes("menu");
    assert!(offers(win, "installation"));
    win.simulate_keystrokes("down enter enter");
    let snapshot = |win: &mut VisualTestContext| {
        view.read_with(win, |v, cx| v.model.read(cx).agent.render_snapshot().staged_quotes)
    };
    let original = snapshot(win).remove(0);
    assert_eq!(original.markdown, "Done");
    assert_eq!(original.comment, "instalation");
    for cancel in [true, false] {
        win.update(|w, cx| view.update(cx, |v, cx| v.edit_staged_quote(&original, w, cx)));
        win.run_until_parked();
        win.simulate_keystrokes("menu");
        assert!(offers(win, "installation"));
        win.simulate_keystrokes("enter");
        win.update(|w, cx| {
            let v = view.read(cx);
            assert!(v.quote_comment_focused(w, cx));
            assert!(v.has_quote_popover());
            assert_eq!(v.quote_comment_entity().read(cx).text(), "installation");
        });
        win.simulate_keystrokes("ctrl-z menu escape");
        assert!(view.read_with(win, |v, cx| v.has_quote_popover()
            && v.quote_comment_entity().read(cx).text() == "instalation"));
        win.simulate_keystrokes("ctrl-shift-z");
        if cancel {
            win.simulate_keystrokes("escape");
            assert_eq!(snapshot(win), std::slice::from_ref(&original));
        } else {
            win.simulate_keystrokes("enter");
        }
    }
    let changed = snapshot(win).remove(0);
    assert_eq!(changed.comment, "installation");
    assert_eq!(changed.markdown, original.markdown);
    assert_eq!(changed.preview, original.preview);
    win.simulate_keystrokes("menu");
    assert!(offers(win, "Select All"));
    assert!(!offers(win, "Ignore"));
    assert_eq!(view.read_with(win, |v, cx| v.input.read(cx).text()), "instalation");
}

#[gpui::test]
fn shell_search_project_and_path_fields_never_request_spelling(cx: &mut TestAppContext) {
    let _updates = cx.update(|cx| {
        crowbar_ui::spelling::install_for_tests(
            || panic!("technical field requested a dictionary"),
            |_| panic!("unexpected save"),
            cx,
        )
    });
    let (view, win) = drawer(cx);
    let fields = view.read_with(win, |v, _| {
        [
            v.project_search.clone(),
            v.filter_input.clone(),
            v.picker_search.clone(),
            v.project_name_input.clone(),
            v.clone_fields().remote.clone(),
            v.clone_fields().destination.clone(),
            v.rename_input.clone(),
        ]
    });
    for input in fields {
        input.update(win, |i, cx| i.set_text("instalation", cx));
        win.run_until_parked();
        assert!(!input.read_with(win, |i, _| i.has_edit_menu()));
    }
}

#[gpui::test]
fn spelling_exceptions_stay_with_a_custom_answer_during_a_rename(cx: &mut TestAppContext) {
    let _updates = setup(cx);
    let (view, win) = super::waiting_review_window(cx);
    win.simulate_resize(size(px(1580.), px(825.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    win.run_until_parked();
    win.simulate_input("instalation");
    win.simulate_keystrokes("menu");
    assert!(offers(win, "installation"));
    win.simulate_keystrokes("down enter");
    win.update(|w, cx| view.update(cx, |view, cx| view.start_rename("parent".into(), w, cx)));
    win.run_until_parked();
    win.simulate_input("instalation");
    win.simulate_keystrokes("menu");
    assert!(offers(win, "installation"));
    win.simulate_keystrokes("escape escape");
    win.update(|w, cx| {
        let v = view.read(cx);
        assert!(v.renaming.is_none());
        let question = v.model.read(cx).agent.pending_question().unwrap();
        assert_eq!(question.custom_answer, "instalation");
        assert!(!question.sending);
        w.focus(&v.input.focus_handle(cx), cx);
    });
    win.simulate_keystrokes("menu");
    assert!(offers(win, "Select All"));
    assert!(!offers(win, "Ignore"));
}

fn offline_draft(cx: &mut TestAppContext) -> (Entity<AgentSurface>, &mut VisualTestContext) {
    let model = super::new_thread_before_inventory(cx);
    let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., 480., false, cx));
    win.simulate_resize(size(px(480.), px(800.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    win.run_until_parked();
    (view, win)
}

#[gpui::test]
#[ignore = "peer for the spelling desktop check"]
fn desktop(cx: &mut TestAppContext) {
    use crate::launcher_client::{LauncherClient, spelling};
    use crowbar_ui::spelling::{
        WritingField,
        desktop::{Desktop, Stage, Updates},
    };
    let (stage, mut desktop) = Desktop::connect().unwrap();
    let client = LauncherClient::with_socket(std::env::current_dir().unwrap().join("shell"));
    let (sender, stream) = async_channel::bounded(1);
    let stop = spelling::subscribe(client.clone(), sender).unwrap();
    let (seen, changes) = std::sync::mpsc::channel();
    let relay = std::thread::spawn(move || {
        while let Ok(snapshot) = stream.recv_blocking() {
            if seen.send(snapshot).is_err() {
                break;
            }
        }
    });
    let updates = cx.update(|cx| Updates::install(changes, move |edit| spelling::change(&client, edit), cx));
    updates
        .deliver(true, if stage == Stage::Remove { &["Omarchy"] } else { &[] })
        .unwrap();
    cx.run_until_parked();
    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    if stage != Stage::Remove {
        let (view, win) = offline_draft(cx);
        let model = view.read_with(win, |v, _| v.model.clone());
        win.simulate_input("instalation notes ");
        assert_eq!(
            model.read_with(win, |m, _| m.agent.current_draft().to_owned()),
            "instalation notes "
        );
        Desktop::assert_quiet(win);
        win.simulate_keystrokes("enter");
        assert!(model.read_with(win, |m, _| m.agent.state().sending()));
    }
    let (view, win) = offline_draft(cx);
    let model = view.read_with(win, |v, _| v.model.clone());
    let input = win.update(|_, cx| view.read(cx).input.clone());
    let marked = |win: &mut VisualTestContext| {
        win.run_until_parked();
        input.update(win, |field, _| field.writing().unwrap().0.marks().next().is_some())
    };
    match stage {
        Stage::Add => {
            win.simulate_input("instalation");
            win.simulate_keystrokes("shift-f10");
            assert!(offers(win, "installation"));
            win.simulate_keystrokes("enter");
            assert_eq!(input.read_with(win, |c, _| c.text()), "installation");
            win.simulate_keystrokes("ctrl-z");
            assert_eq!(input.read_with(win, |c, _| c.text()), "instalation");
            win.simulate_keystrokes("menu");
            assert!(offers(win, "installation"));
            win.simulate_keystrokes("down enter");
            assert!(!marked(win));
            win.simulate_keystrokes("ctrl-a");
            win.simulate_input("Omarchy");
            win.simulate_keystrokes("menu");
            assert!(offers(win, "Add to Dictionary"));
            win.simulate_keystrokes("down enter");
            win.run_until_parked();
            assert!(
                crowbar_ui::assert_window_tree(win)
                    .find(Role::Status, "Could not save the word.")
                    .is_some()
            );
            assert_eq!(input.read_with(win, |c, _| c.text()), "Omarchy");
            desktop.meet("retry").unwrap();
            win.simulate_keystrokes("enter");
            win.run_until_parked();
            updates.deliver(true, &["Omarchy"]).unwrap();
            assert!(!marked(win));
            win.simulate_keystrokes("menu");
            assert!(offers(win, "Remove from Dictionary"));
            assert!(!model.read_with(win, |m, _| m.agent.state().sending()));
        }
        Stage::Remove => {
            win.simulate_input("Omarchy ");
            assert!(!marked(win));
            win.simulate_keystrokes("home menu");
            assert!(offers(win, "Remove from Dictionary"));
            desktop.meet("remove").unwrap();
            updates.deliver(true, &[]).unwrap();
            assert!(marked(win));
            assert!(!offers(win, "Remove from Dictionary"));
            win.simulate_keystrokes("ctrl-a");
            let paste = "instalation 📚 ".repeat(512);
            win.update(|_, cx| {
                input.update(cx, |field, cx| {
                    field.paste_text(&paste, cx);
                    assert!(field.writing().unwrap().0.scan_pending_for_tests());
                });
            });
            let previous = win.update(|_, cx| crowbar_ui::spelling::Dictionary::current(cx).unwrap());
            desktop.meet("paste").unwrap();
            updates.deliver(false, &[]).unwrap();
            assert!(!marked(win));
            assert_eq!(input.read_with(win, |c, _| c.text()), paste);
            assert!(!previous.is_current());
            desktop.meet("disabled").unwrap();
            updates.deliver(true, &[]).unwrap();
            assert!(marked(win));
            assert_eq!(input.read_with(win, |c, _| c.text()), paste);
        }
        Stage::Recover => {
            win.simulate_input("instalation ");
            assert!(!marked(win));
            win.simulate_keystrokes("home menu");
            assert!(!offers(win, "Ignore"));
            Desktop::assert_quiet(win);
            win.simulate_keystrokes("escape end");
            desktop.meet("corrupt").unwrap();
            win.simulate_input("Omarchy ");
            assert!(!marked(win));
            Desktop::assert_quiet(win);
            assert_eq!(input.read_with(win, |c, _| c.text()), "instalation Omarchy ");
            win.simulate_keystrokes("enter");
            assert!(model.read_with(win, |m, _| m.agent.state().sending()));
            desktop.meet("repair").unwrap();
            input.update(win, |field, cx| field.paste_text("instalation ", cx));
            assert!(marked(win));
        }
    }
    drop(stop);
    relay.join().unwrap();
}
