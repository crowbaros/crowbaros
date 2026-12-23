// SPDX-License-Identifier: MIT
use super::projects::{control_bounds, deliver, has};
use super::{click_drawer_control, review_drawer};
use crate::drawer::AgentSurface;
use gpui::{Entity, Focusable, Role, TestAppContext, VisualTestContext, Window, px, size};
use serde_json::{Value, json};

const RECIPIENT: &str = "Its text goes to Codex · small.";

fn rows() -> Value {
    json!({"event":"threads","threads":[
        {"thread":"parent","title":"Review the work","instance":"codex","harness_name":"Codex","model":"small",
         "working":true,"updated":90},
        {"thread":"draft","title":"First draft","instance":"codex","harness_name":"Codex","model":"small",
         "project":"book","updated":50},
        {"thread":"trip","title":"Trip notes","instance":"claude","harness_name":"Claude Code","model":"large","updated":70},
        {"thread":"old","title":"Old draft","archived":true,"updated":80},
        {"thread":"side","title":"Side draft","updated":80,
         "side":{"thread":"parent","turn":1,"independent":false,"context":"native"}},
        {"thread":"task","title":"Task draft","updated":80,
         "parent":{"thread":"parent","turn":1,"group":"check","task":"test"}}
    ]})
}

fn request(search: Option<&str>) -> Value {
    json!({"request":"ask","kind":"request_thread","title":"Compare it with the draft","state":"waiting",
        "choice":{"search":search}})
}

fn show(view: &Entity<AgentSurface>, win: &mut VisualTestContext, request: &Value, state: &str) {
    deliver(
        view,
        win,
        json!({"reply":"resumed","thread":"parent","working":state == "working","turns":[
            {"turn":1,"state":state,"message":"Compare them","requests":[request]}]}),
    );
    frame(win);
}

fn card<'a>(cx: &'a mut TestAppContext, search: Option<&str>) -> (Entity<AgentSurface>, &'a mut VisualTestContext) {
    cx.update(crowbar_ui::bind_text_input_keys);
    cx.update(crate::composer::bind);
    cx.update(crate::ui::bind_keys);
    let model = review_drawer(cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 420., false, cx));
    win.simulate_resize(size(px(420.), px(960.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    deliver(
        &view,
        win,
        json!({"event":"projects","projects":[{"id":"book","name":"Book","primary":"/work/Book"}]}),
    );
    deliver(&view, win, rows());
    show(&view, win, &request(search), "working");
    (view, win)
}

fn frame(win: &mut VisualTestContext) {
    win.run_until_parked();
    win.update(Window::simulate_next_frame);
    win.run_until_parked();
}

fn options(win: &mut VisualTestContext) -> Vec<(String, bool)> {
    frame(win);
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    tree.nodes
        .iter()
        .filter(|(_, node)| node.role() == Role::ListBoxOption)
        .map(|(_, node)| {
            let label = node.label().unwrap();
            let title = label.split(", ").next().unwrap().to_owned();
            (title, node.is_selected() == Some(true))
        })
        .collect()
}

fn titles(win: &mut VisualTestContext) -> Vec<String> {
    options(win).into_iter().map(|(title, _)| title).collect()
}

fn chosen(win: &mut VisualTestContext) -> Option<String> {
    options(win).into_iter().find_map(|(title, on)| on.then_some(title))
}

fn focused(win: &mut VisualTestContext) -> String {
    frame(win);
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    let (_, node) = tree.nodes.iter().find(|(id, _)| *id == tree.focus).unwrap();
    node.label().unwrap_or_default().to_owned()
}

fn allow_disabled(win: &mut VisualTestContext) -> bool {
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    let mut buttons = tree.nodes.iter().filter(|(_, node)| node.role() == Role::Button);
    let (_, allow) = buttons.find(|(_, node)| node.label() == Some("Allow")).unwrap();
    allow.is_disabled()
}

fn sending(view: &Entity<AgentSurface>, win: &mut VisualTestContext) -> Option<String> {
    view.read_with(win, |v, cx| {
        v.model.read(cx).agent.state().turns()[0].requests[0].sending.clone()
    })
}

fn picked(view: &Entity<AgentSurface>, win: &mut VisualTestContext) -> Option<String> {
    view.read_with(win, |v, _| {
        v.decision_focus().unwrap().threads.as_ref().unwrap().chosen.clone()
    })
}

#[gpui::test]
fn the_card_leaves_the_draft_alone_and_the_keyboard_searches_chooses_and_allows(cx: &mut TestAppContext) {
    let (view, win) = card(cx, None);
    win.update(|w, cx| assert!(view.read(cx).input.focus_handle(cx).is_focused(w)));
    assert_eq!(titles(win), ["Trip notes", "First draft"]);
    assert_eq!(chosen(win), None);
    assert!(allow_disabled(win));
    win.simulate_keystrokes("escape alt-1 enter");
    assert_eq!(sending(&view, win), None);

    click_drawer_control(&view, win, "thread-search:ask");
    assert_eq!(focused(win), "Search your threads");
    win.simulate_keystrokes("enter");
    assert_eq!(sending(&view, win), None);
    win.simulate_keystrokes("down");
    assert_eq!(chosen(win).as_deref(), Some("Trip notes"));
    assert!(has(win, Role::Status, RECIPIENT));
    win.simulate_keystrokes("down down");
    assert_eq!(chosen(win).as_deref(), Some("First draft"));
    assert!(!has(win, Role::Status, RECIPIENT));
    win.simulate_keystrokes("up");
    assert_eq!(chosen(win).as_deref(), Some("Trip notes"));
    win.simulate_input("book");
    assert_eq!(titles(win), ["First draft"]);
    assert_eq!(chosen(win), None);
    assert!(allow_disabled(win));
    win.simulate_keystrokes("enter");
    assert_eq!(sending(&view, win), None);
    win.simulate_keystrokes("down");
    assert!(!allow_disabled(win));
    for label in ["Don’t allow", "Allow"] {
        win.simulate_keystrokes("tab");
        assert_eq!(focused(win), label);
    }
    win.simulate_keystrokes("shift-tab shift-tab enter");
    frame(win);
    assert_eq!(sending(&view, win).as_deref(), Some("once"));
    assert!(has(win, Role::Status, "Waiting for Lever to confirm your answer."));
    win.update(|w, cx| assert!(view.read(cx).input.focus_handle(cx).is_focused(w)));
}

#[gpui::test]
fn the_agents_words_narrow_the_list_only_when_they_match_and_the_pointer_can_choose(cx: &mut TestAppContext) {
    let (view, win) = card(cx, Some("DRAFT book"));
    assert_eq!(titles(win), ["First draft"]);
    assert_eq!(chosen(win), None);
    show(&view, win, &request(Some("nowhere")), "working");
    assert_eq!(titles(win), ["Trip notes", "First draft"]);
    win.simulate_keystrokes("shift-tab");
    click_drawer_control(&view, win, "thread-allow:ask");
    assert_eq!(sending(&view, win), None);
    click_drawer_control(&view, win, "choose-thread:draft");
    frame(win);
    assert_eq!(chosen(win).as_deref(), Some("First draft"));
    click_drawer_control(&view, win, "thread-allow:ask");
    assert_eq!(sending(&view, win).as_deref(), Some("once"));
}

#[gpui::test]
fn escape_in_the_card_or_its_button_allows_nothing(cx: &mut TestAppContext) {
    for key in [true, false] {
        let (view, win) = card(cx, None);
        click_drawer_control(&view, win, "choose-thread:draft");
        frame(win);
        if key {
            click_drawer_control(&view, win, "thread-search:ask");
            win.simulate_keystrokes("escape");
        } else {
            click_drawer_control(&view, win, "thread-refuse:ask");
        }
        assert_eq!(sending(&view, win).as_deref(), Some("no"));
    }
}

#[gpui::test]
fn a_thread_that_leaves_the_list_cannot_be_allowed_and_a_refused_choice_can_be_changed(cx: &mut TestAppContext) {
    let (view, win) = card(cx, None);
    click_drawer_control(&view, win, "choose-thread:draft");
    let mut changed = rows();
    changed["threads"][1]["archived"] = json!(true);
    deliver(&view, win, changed);
    frame(win);
    assert_eq!(titles(win), ["Trip notes"]);
    assert!(allow_disabled(win));
    click_drawer_control(&view, win, "choose-thread:trip");
    frame(win);
    click_drawer_control(&view, win, "thread-allow:ask");
    assert_eq!(sending(&view, win).as_deref(), Some("once"));
    let refusal = "The Agent can't be given that thread. Choose another.";
    deliver(
        &view,
        win,
        json!({"reply":"error","code":"invalid-answer","message":refusal,"request":"ask"}),
    );
    frame(win);
    assert_eq!(sending(&view, win), None);
    assert_eq!(picked(&view, win), None);
    view.read_with(win, |v, cx| {
        assert_eq!(v.model.read(cx).agent.state().error(), Some(refusal));
    });
    click_drawer_control(&view, win, "choose-thread:trip");
    frame(win);
    click_drawer_control(&view, win, "thread-allow:ask");
    deliver(
        &view,
        win,
        json!({"reply":"error","code":"no-request","message":"That request no longer waits.","request":"ask"}),
    );
    frame(win);
    assert!(has(win, Role::Group, "Compare it with the draft · Withdrawn"));
}

#[gpui::test]
fn an_empty_list_says_why(cx: &mut TestAppContext) {
    let (view, win) = card(cx, None);
    click_drawer_control(&view, win, "thread-search:ask");
    win.simulate_input("zebra");
    frame(win);
    assert!(has(
        win,
        Role::Status,
        "No thread matches. Try a word from its title or project."
    ));
    deliver(
        &view,
        win,
        json!({"event":"threads","threads":[{"thread":"parent","title":"Review the work","working":true}]}),
    );
    frame(win);
    assert!(has(win, Role::Status, "You have no other thread to choose."));
}

#[gpui::test]
fn a_long_list_shows_the_newest_and_says_how_to_reach_the_rest(cx: &mut TestAppContext) {
    let (view, win) = card(cx, None);
    let threads: Vec<_> = (0..70)
        .map(|n| json!({"thread":format!("t-{n}"),"title":format!("Chapter {n}"),"updated":n + 1}))
        .chain([json!({"thread":"parent","title":"Review the work","working":true,"updated":99})])
        .collect();
    deliver(&view, win, json!({"event":"threads","threads":threads}));
    let shown = titles(win);
    assert_eq!(shown.len(), 50);
    assert_eq!((shown[0].as_str(), shown[49].as_str()), ("Chapter 69", "Chapter 20"));
    click_drawer_control(&view, win, "thread-search:ask");
    for _ in 0..60 {
        win.simulate_keystrokes("down");
    }
    assert_eq!(chosen(win).as_deref(), Some("Chapter 20"));
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    let details = tree.nodes.iter().find(|(_, n)| n.label() == Some("Request details"));
    let clip = details.unwrap().1.bounds().unwrap();
    let row = control_bounds(&view, win, "choose-thread:t-20").unwrap();
    let row = win.update(|w, _| row.scale(w.scale_factor()));
    assert!(
        f64::from(row.top().0) >= clip.y0 && f64::from(row.bottom().0) <= clip.y1,
        "{row:?} {clip:?}"
    );
    win.simulate_input("chapter 3");
    assert!(titles(win).contains(&"Chapter 3".to_owned()));
}

#[gpui::test]
fn the_record_names_the_thread_links_to_it_and_takes_it_back_only_while_the_turn_works(cx: &mut TestAppContext) {
    let (view, win) = card(cx, None);
    let mut settled = json!({"request":"ask","kind":"request_thread","title":"Compare it with the draft",
        "state":"answered","answer":"once",
        "choice":{"chosen":{"thread_id":"draft","title":"First draft","project":"Book"},"readable":true}});
    show(&view, win, &settled, "working");
    assert!(has(win, Role::Group, "First draft · Book · Readable this turn"));
    assert!(has(win, Role::Link, "Thread · First draft"));
    click_drawer_control(&view, win, "take-back:ask");
    assert_eq!(sending(&view, win).as_deref(), Some("take-back"));
    frame(win);
    assert!(has(win, Role::Button, "Taking back… First draft"));
    click_drawer_control(&view, win, "take-back:ask");
    settled["choice"].as_object_mut().unwrap().remove("readable");
    let mut event = settled.clone();
    event["event"] = json!("request");
    event["thread"] = json!("parent");
    event["turn"] = json!(1);
    deliver(&view, win, event);
    frame(win);
    assert!(has(win, Role::Group, "First draft · Book · Access ended"));
    assert_eq!(control_bounds(&view, win, "take-back:ask"), None);
    settled["choice"]["readable"] = json!(true);
    show(&view, win, &settled, "done");
    assert!(has(win, Role::Group, "First draft · Book · Access ended"));
    assert_eq!(control_bounds(&view, win, "take-back:ask"), None);
    click_drawer_control(&view, win, "read-thread:ask");
    view.read_with(win, |v, cx| {
        assert_eq!(v.model.read(cx).agent.state().thread(), Some("draft"));
    });
}

#[gpui::test]
fn a_request_without_a_thread_says_how_it_ended(cx: &mut TestAppContext) {
    let (view, win) = card(cx, None);
    for (state, answer, receipt) in [
        ("answered", Some("no"), "Not allowed"),
        ("withdrawn", None, "Withdrawn"),
    ] {
        let settled = json!({"request":"ask","kind":"request_thread","title":"Compare it with the draft",
            "state":state,"answer":answer});
        show(&view, win, &settled, "working");
        assert!(has(win, Role::Group, &format!("Compare it with the draft · {receipt}")));
    }
}

#[test]
fn every_control_fits_a_narrow_or_short_drawer_with_larger_text() {
    let (mut cx, model) = super::large_text_drawer(review_drawer);
    cx.update(crowbar_ui::bind_text_input_keys);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 420., false, cx));
    for (width, height) in [(420., 960.), (320., 760.), (360., 480.), (640., 400.)] {
        win.simulate_resize(size(px(width), px(height)));
        deliver(&view, win, rows());
        let mut waiting = request(None);
        waiting["request"] = json!(format!("ask-{height}"));
        show(&view, win, &waiting, "working");
        click_drawer_control(&view, win, &format!("thread-search:ask-{height}"));
        assert_eq!(picked(&view, win), None);
        win.simulate_keystrokes("down down");
        frame(win);
        let viewport = win.update(|w, _| w.viewport_size());
        let bounds = |win: &mut VisualTestContext, name: &str| {
            control_bounds(&view, win, name).unwrap_or_else(|| panic!("{name} at {width}x{height}"))
        };
        let row = bounds(win, "choose-thread:draft");
        let (refuse, allow) = (
            bounds(win, &format!("thread-refuse:ask-{height}")),
            bounds(win, &format!("thread-allow:ask-{height}")),
        );
        for (name, area) in [("row", row), ("refuse", refuse), ("allow", allow)] {
            assert!(
                area.left() >= px(0.) && area.right() <= viewport.width && area.bottom() <= viewport.height,
                "{name} {area:?} at {width}x{height}"
            );
        }
        let tree = crowbar_ui::capture_window_tree(win).unwrap();
        let details = tree.nodes.iter().find(|(_, n)| n.label() == Some("Request details"));
        let clip = details.unwrap().1.bounds().unwrap();
        let shown = win.update(|w, _| row.scale(w.scale_factor()));
        assert!(
            f64::from(shown.top().0) >= clip.y0 && f64::from(shown.bottom().0) <= clip.y1,
            "{shown:?} {clip:?} {allow:?} at {width}x{height}"
        );
        assert_eq!(picked(&view, win).as_deref(), Some("draft"));
    }
}
