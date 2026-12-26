// SPDX-License-Identifier: MIT
use super::*;

fn in_folder<'a>(cx: &'a mut TestAppContext, answer: &str) -> (Entity<AgentSurface>, &'a mut VisualTestContext) {
    let (view, win) = drawer(cx, answer);
    deliver(
        &view,
        win,
        json!({"event":"thread-updated","thread":"parent","cwd":"/work/Books"}),
    );
    (view, win)
}

#[gpui::test]
fn a_file_link_opens_from_its_own_thread_and_leaves_the_message_and_clipboard_alone(cx: &mut TestAppContext) {
    let (view, win) = in_folder(cx, "[The **plan**](docs/Reading%20list.md:42)");
    let launcher = Launcher::new(&view, win);
    win.write_to_clipboard(ClipboardItem::new_string("Before".into()));
    write_in_draft(&view, win);
    assert_eq!(
        names(win, Role::Link),
        ["Open The plan, /work/Books/docs/Reading list.md"]
    );
    click_drawer_control(&view, win, "link:md-1:0:0");
    assert_eq!(
        launcher.requests(),
        [json!({"op":"open_file","path":"/work/Books/docs/Reading list.md"})]
    );
    assert_eq!(clipboard(win).as_deref(), Some("Before"));
    assert!(win.update(|w, cx| view.read(cx).input.focus_handle(cx).is_focused(w)));
    draft_kept(&view, win);
}

#[gpui::test]
fn a_bare_scheme_only_copies_while_explicit_paths_open_an_extensionless_file(cx: &mut TestAppContext) {
    let (view, win) = in_folder(
        cx,
        "[Bare](README:42)\n\n[Relative](./README:42)\n\n[File](file:README:42)",
    );
    let launcher = Launcher::new(&view, win);
    assert!(has(win, Role::Button, "Copy address of Bare, README:42"));
    click_drawer_control(&view, win, "link:md-1:0:0");
    assert_eq!(clipboard(win).as_deref(), Some("README:42"));
    assert!(launcher.requests().is_empty());
    for id in ["link:md-1:1:0", "link:md-1:2:0"] {
        click_drawer_control(&view, win, id);
        assert_eq!(
            launcher.requests(),
            [json!({"op":"open_file","path":"/work/Books/README"})]
        );
        assert_eq!(clipboard(win).as_deref(), Some("README:42"));
    }
}

#[gpui::test]
fn the_file_menu_offers_the_same_actions_to_the_pointer_and_keyboard(cx: &mut TestAppContext) {
    let (view, win) = in_folder(cx, "[Plan](<file://localhost/work/One plan.pdf:42>)");
    let launcher = Launcher::new(&view, win);
    let link = "link:md-1:0:0";
    let path = "/work/One plan.pdf";
    let menu = ["Open", "Show in Files", "Copy path"];
    let open = json!({"op":"open_file","path":path});
    let show = json!({"op":"open_file","path":path,"show_in_files":true});
    for keyboard in [false, true] {
        write_in_draft(&view, win);
        win.write_to_clipboard(ClipboardItem::new_string("Before".into()));
        if keyboard {
            win.simulate_keystrokes("shift-tab");
            win.run_until_parked();
            assert_eq!(focused(win), (Role::Link, Some(format!("Open Plan, {path}"))));
            win.simulate_keystrokes("enter");
            repeat_and_release(win, "enter");
            assert_eq!(launcher.requests(), std::slice::from_ref(&open));
            win.simulate_keystrokes("space");
            win.run_until_parked();
            assert_eq!(launcher.requests(), std::slice::from_ref(&open));
        }
        for (item, key, moves, expected) in [
            ("open-link", "shift-f10", "enter", Some(&open)),
            ("show-in-files", "menu", "down enter", Some(&show)),
            ("copy-link", "shift-f10", "down down enter", None),
        ] {
            if keyboard {
                win.simulate_keystrokes(key);
                win.run_until_parked();
            } else {
                let bounds = control_bounds(&view, win, link).unwrap();
                press(win, bounds.center(), MouseButton::Right);
            }
            assert_eq!(names(win, Role::MenuItem), menu);
            if keyboard {
                win.simulate_keystrokes(moves);
                win.run_until_parked();
                assert_eq!(focused(win).0, Role::Link);
            } else {
                click_drawer_control(&view, win, &format!("thread-menu:{item}"));
                assert!(win.update(|w, cx| view.read(cx).input.focus_handle(cx).is_focused(w)));
            }
            assert!(names(win, Role::MenuItem).is_empty());
            assert_eq!(launcher.requests(), expected.into_iter().cloned().collect::<Vec<_>>());
            assert_eq!(
                clipboard(win).as_deref(),
                Some(if expected.is_some() { "Before" } else { path })
            );
        }
        assert!(copied(win));
        draft_kept(&view, win);
    }
}

#[gpui::test]
fn a_completed_reply_shows_the_resolved_path_and_the_keyboard_can_reveal_the_last_link(cx: &mut TestAppContext) {
    let turn = json!({"turn":1,"state":"done","ended":2,"message":"Look",
        "answer":"[Notes](Reading%20list.txt:42)\n\n[Bundle](pages.zip)"});
    let (view, win) = drawer_with_turn(cx, turn);
    deliver(
        &view,
        win,
        json!({"event":"thread-updated","thread":"parent","cwd":"/work/Books"}),
    );
    let launcher = Launcher::new(&view, win);
    view.read_with(win, |v, _| {
        let frame = v.quotes.last_frame.borrow();
        let lines = frame.scope_segments("md-1");
        assert_eq!(lines[0].display_text, "Notes (/work/Books/Reading list.txt)");
        assert_eq!(lines[1].display_text, "Bundle (/work/Books/pages.zip)");
    });
    write_in_draft(&view, win);
    win.simulate_keystrokes("shift-tab shift-tab shift-tab");
    win.run_until_parked();
    assert_eq!(
        focused(win),
        (Role::Link, Some("Open Bundle, /work/Books/pages.zip".into()))
    );
    win.simulate_keystrokes("shift-f10 down enter");
    win.run_until_parked();
    assert_eq!(
        launcher.requests(),
        [json!({"op":"open_file","path":"/work/Books/pages.zip","show_in_files":true})]
    );
    draft_kept(&view, win);
}

#[gpui::test]
fn a_missing_or_unavailable_file_offers_its_resolved_path_even_when_the_launcher_cannot_open_it(
    cx: &mut TestAppContext,
) {
    for (error, message, keys) in [
        (
            "missing",
            "Could not find “/work/Books/First draft”. Check the path and try again.",
            "shift-tab enter",
        ),
        (
            "unavailable",
            "Could not open “/work/Books/First draft”. Copy the path to try another app.",
            "shift-tab menu down enter",
        ),
    ] {
        let (view, win) = in_folder(cx, "[Draft](<./First draft:12>)");
        let launcher = Launcher::answering(&view, win, json!({"ok":false,"error":error}));
        win.simulate_resize(size(px(320.), px(800.)));
        win.write_to_clipboard(ClipboardItem::new_string("Before".into()));
        write_in_draft(&view, win);
        win.simulate_keystrokes(keys);
        win.run_until_parked();
        assert_eq!(names(win, Role::Alert), [message]);
        assert_eq!(clipboard(win).as_deref(), Some("Before"));
        assert!(has(win, Role::Button, "Copy path"));
        assert_eq!(launcher.requests().len(), 1);
        for _ in 0..12 {
            win.simulate_keystrokes("tab");
            win.run_until_parked();
            if focused(win).1.as_deref() == Some("Copy path") {
                break;
            }
        }
        assert_eq!(focused(win).1.as_deref(), Some("Copy path"));
        win.simulate_keystrokes("enter");
        win.run_until_parked();
        assert_eq!(clipboard(win).as_deref(), Some("/work/Books/First draft"));
        assert!(has(win, Role::Button, "Copied"));
        click_drawer_control(&view, win, "dismiss-unopened-link");
        assert!(names(win, Role::Alert).is_empty());
        assert!(win.update(|w, cx| view.read(cx).input.focus_handle(cx).is_focused(w)));
        draft_kept(&view, win);
    }
}

#[gpui::test]
fn one_relative_address_opens_in_the_folder_of_the_pane_that_contains_it(cx: &mut TestAppContext) {
    let (view, win) = drawer(cx, "Done.");
    win.simulate_resize(size(px(940.), px(900.)));
    let side = json!({"thread":"parent","turn":1,"independent":false,"context":"handoff"});
    let turns = json!([{"turn":1,"message":"Look","state":"done","answer":"[Guide](guide.md)"}]);
    deliver(
        &view,
        win,
        json!({"event":"threads","threads":[
            {"thread":"parent","title":"Plan","turns":1,"cwd":"/work/Plan"},
            {"thread":"side","title":"Question","side":side,"cwd":"/work/Side"}
        ]}),
    );
    view.update_in(win, |v, w, cx| v.action(ThreadAction::Open("side".into()), w, cx));
    for reply in [
        json!({"reply":"resumed","thread":"side","side":side,"cwd":"/work/Side","turns":turns}),
        json!({"reply":"task-parent","thread":"parent","parent":{
            "thread":"parent","title":"Plan","cwd":"/work/Plan","turns":turns}}),
    ] {
        deliver(&view, win, reply);
    }
    let mut links = names(win, Role::Link);
    links.retain(|name| name.starts_with("Open Guide, "));
    links.sort();
    assert_eq!(
        links,
        ["Open Guide, /work/Plan/guide.md", "Open Guide, /work/Side/guide.md"]
    );
    let launcher = Launcher::new(&view, win);
    let ids = view.read_with(win, |v, _| {
        v.frame
            .borrow()
            .controls
            .iter()
            .filter(|(id, ..)| id.starts_with("link:"))
            .map(|(id, ..)| id.clone())
            .collect::<Vec<_>>()
    });
    assert_eq!(ids.len(), 2);
    for id in ids {
        click_drawer_control(&view, win, &id);
        let folder = if id == "link:md-1:0:0" { "Side" } else { "Plan" };
        assert_eq!(
            launcher.requests(),
            [json!({"op":"open_file","path":format!("/work/{folder}/guide.md")})],
            "{id}"
        );
    }
}

#[gpui::test]
fn archived_file_links_use_the_archived_threads_folder_and_keep_failures_in_its_panel(cx: &mut TestAppContext) {
    let (view, win) = archived_transcript(cx, true, "[Letter](letter.txt)");
    let launcher = Launcher::answering(&view, win, json!({"ok":false,"error":"missing"}));
    assert!(has(win, Role::Link, "Open Letter, /work/Archive/letter.txt"));
    click_drawer_control(&view, win, "link:archived-past:0:0");
    assert_eq!(
        launcher.requests(),
        [json!({"op":"open_file","path":"/work/Archive/letter.txt"})]
    );
    assert_eq!(
        names(win, Role::Alert),
        ["Could not find “/work/Archive/letter.txt”. Check the path and try again."]
    );
    click_drawer_control(&view, win, "copy-unopened-link");
    assert_eq!(clipboard(win).as_deref(), Some("/work/Archive/letter.txt"));
    view.update_in(win, |v, w, cx| v.action(ThreadAction::CancelMakeProject, w, cx));
    win.run_until_parked();
    assert!(names(win, Role::Alert).is_empty());
}

#[gpui::test]
fn a_file_link_that_changes_folder_while_pressed_does_not_open(cx: &mut TestAppContext) {
    let (view, win) = in_folder(cx, "[Plan](plan.md)");
    let launcher = Launcher::new(&view, win);
    let at = control_bounds(&view, win, "link:md-1:0:0").unwrap().center();
    win.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
    deliver(
        &view,
        win,
        json!({"event":"thread-updated","thread":"parent","cwd":"/work/Other"}),
    );
    win.simulate_mouse_up(at, MouseButton::Left, Modifiers::default());
    win.run_until_parked();
    assert_eq!(names(win, Role::Link), ["Open Plan, /work/Other/plan.md"]);
    assert!(launcher.requests().is_empty());
}

#[gpui::test]
fn plain_paths_and_file_links_inside_code_remain_literal(cx: &mut TestAppContext) {
    let answer = "/work/Books/plan.md or file:///work/Books/plan.md or docs/guide.md\n\n`[Plan](plan.md)`\n\n```md\n[File](file:///work/Books/plan.md)\n```";
    let (view, win) = in_folder(cx, answer);
    let text = view.read_with(win, |v, _| {
        v.quotes
            .last_frame
            .borrow()
            .segments
            .iter()
            .map(|s| s.display_text.as_str())
            .collect::<String>()
    });
    for words in [
        answer.lines().next().unwrap(),
        "[Plan](plan.md)",
        "[File](file:///work/Books/plan.md)",
    ] {
        assert!(text.contains(words), "{text}");
    }
    assert!(names(win, Role::Link).is_empty());
    assert!(!view.read_with(win, |v, _| {
        v.frame.borrow().controls.iter().any(|(id, ..)| id.starts_with("link:"))
    }));
}

#[gpui::test]
fn a_subagents_link_uses_the_thread_folder_and_an_absolute_link_needs_no_folder(cx: &mut TestAppContext) {
    let turn = json!({"turn":1,"state":"done","ended":2,"message":"Look","answer":"[Letter](file:///tmp/Letter.txt)",
        "subagents":[{"subagent":"helper","title":"Helper","state":"done",
        "messages":[{"role":"answer","text":"[Found](details.txt:42)"}]}]});
    let (view, win) = drawer_with_turn(cx, turn);
    let launcher = Launcher::new(&view, win);
    assert!(has(win, Role::Link, "Open Letter, /tmp/Letter.txt"));
    click_drawer_control(&view, win, "link:md-1:0:0");
    assert_eq!(
        launcher.requests(),
        [json!({"op":"open_file","path":"/tmp/Letter.txt"})]
    );
    deliver(
        &view,
        win,
        json!({"event":"thread-updated","thread":"parent","cwd":"/work/Helper"}),
    );
    view.update_in(win, |v, w, cx| v.action(ThreadAction::Subagent("helper".into()), w, cx));
    win.run_until_parked();
    assert!(has(win, Role::Link, "Open Found, /work/Helper/details.txt"));
    click_drawer_control(&view, win, "link:sub-helper-0:0:0");
    assert_eq!(
        launcher.requests(),
        [json!({"op":"open_file","path":"/work/Helper/details.txt"})]
    );
}

#[gpui::test]
fn a_quoted_file_link_uses_the_source_thread_or_offers_to_copy_the_address(cx: &mut TestAppContext) {
    use crate::agent::quote_place::QuotePlace;
    use crowbar_protocol::lever::{ForkMessage, ForkPoint};

    let point = ForkPoint {
        turn: 1,
        message: ForkMessage::Reply,
    };
    let place = QuotePlace::record("Guide", 0..5, "t-abc", Some(point), "Books").unwrap();
    let sent = format!("{}\n> [Guide](guide.md)\n\nReview this.", place.header().unwrap());
    let (view, win) = drawer_with_turn(cx, json!({"turn":1,"message":sent,"state":"done","answer":"Yes."}));
    deliver(
        &view,
        win,
        json!({"event":"thread-updated","thread":"parent","cwd":"/work/Side"}),
    );
    deliver(
        &view,
        win,
        json!({"event":"threads","threads":[
            {"thread":"parent","title":"Question","cwd":"/work/Side"},
            {"thread":"t-abc","title":"Books","cwd":"/work/Books"}
        ]}),
    );
    assert!(has(win, Role::Link, "Open Guide, /work/Books/guide.md"));
    deliver(
        &view,
        win,
        json!({"event":"threads","threads":[
            {"thread":"parent","title":"Question","cwd":"/work/Side"},
            {"thread":"t-abc","title":"Books","cwd":"/work/Books","archived":true}
        ]}),
    );
    let links = names(win, Role::Link);
    assert!(links.contains(&"Open Guide, /work/Books/guide.md".into()), "{links:?}");
    deliver(
        &view,
        win,
        json!({"event":"threads","threads":[
            {"thread":"parent","title":"Question","cwd":"/work/Side"}
        ]}),
    );
    assert!(has(win, Role::Button, "Copy address of Guide, guide.md"));
    assert!(!has(win, Role::Link, "Open Guide, /work/Side/guide.md"));
}

#[gpui::test]
fn an_archived_recipient_resolves_a_quote_in_its_source_and_other_links_in_its_own_folder(cx: &mut TestAppContext) {
    use crate::agent::quote_place::QuotePlace;
    use crowbar_protocol::lever::{ForkMessage, ForkPoint};

    let point = ForkPoint {
        turn: 1,
        message: ForkMessage::Reply,
    };
    let place = QuotePlace::record("Guide", 0..5, "t-abc", Some(point), "*Books*").unwrap();
    let transcript = format!(
        "# Footnotes\n\n**You**\n\n{}\n> [Guide](guide.md)\n\nRead it.\n\n**Agent**\n\n> [Other](other.md)\n",
        place.header().unwrap()
    );
    let (view, win) = archived_transcript(cx, true, &transcript);
    let folders = |win: &mut VisualTestContext| {
        let links = names(win, Role::Link);
        assert!(
            !links.contains(&"Open Guide, /work/Archive/guide.md".into()),
            "{links:?}"
        );
        assert!(
            links.contains(&"Open Other, /work/Archive/other.md".into()),
            "{links:?}"
        );
    };
    folders(win);
    assert!(has(win, Role::Button, "Copy address of Guide, guide.md"));
    deliver(
        &view,
        win,
        json!({"event":"threads","threads":[
            {"thread":"parent","title":"Research","turns":1},
            {"thread":"past","title":"Footnotes","archived":true,"turns":1,"cwd":"/work/Archive"},
            {"thread":"t-abc","title":"Books","archived":true,"turns":1,"cwd":"/work/Books"}
        ]}),
    );
    folders(win);
    assert!(has(win, Role::Link, "Open Guide, /work/Books/guide.md"));
}
