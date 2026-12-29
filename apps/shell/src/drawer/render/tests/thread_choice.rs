// SPDX-License-Identifier: MIT
use super::projects::{control_bounds, deliver, has};
use super::{child_drawer, click_drawer_control};
use crate::agent::AgentIntent;
use crate::drawer::{AgentSurface, ThreadAction};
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
         "parent":{"access":"files-only","thread":"parent","turn":1,"group":"check","task":"test"}}
    ]})
}

fn request(search: Option<&str>) -> Value {
    json!({"request":"ask","kind":"request_thread","title":"Compare it with the draft","state":"waiting",
        "choice":{"search":search}})
}

fn show(view: &Entity<AgentSurface>, win: &mut VisualTestContext, request: &Value, state: &str) {
    show_all(view, win, std::slice::from_ref(request), state);
}

fn show_all(view: &Entity<AgentSurface>, win: &mut VisualTestContext, requests: &[Value], state: &str) {
    deliver(
        view,
        win,
        json!({"reply":"resumed","thread":"parent","working":state == "working","turns":[
            {"turn":1,"state":state,"message":"Compare them","requests":requests}]}),
    );
    frame(win);
}

fn chapters(count: i64, latest: i64) -> Value {
    let threads: Vec<_> = (0..count)
        .map(|n| {
            let updated = if n == latest { 200 } else { n + 1 };
            json!({"thread":format!("t-{n}"),"title":format!("Chapter {n}"),"updated":updated})
        })
        .chain([json!({"thread":"parent","title":"Review the work","working":true,"updated":99})])
        .collect();
    json!({"event":"threads","threads":threads})
}

fn in_view(view: &Entity<AgentSurface>, win: &mut VisualTestContext, control: &str, at: &str) {
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    let details = tree.nodes.iter().find(|(_, n)| n.label() == Some("Request details"));
    let clip = details.unwrap().1.bounds().unwrap();
    let row = control_bounds(view, win, control).unwrap();
    let row = win.update(|w, _| row.scale(w.scale_factor()));
    assert!(
        f64::from(row.top().0) >= clip.y0 && f64::from(row.bottom().0) <= clip.y1,
        "{control} {row:?} {clip:?} at {at}"
    );
}

fn card<'a>(cx: &'a mut TestAppContext, search: Option<&str>) -> (Entity<AgentSurface>, &'a mut VisualTestContext) {
    cx.update(crowbar_ui::bind_text_input_keys);
    cx.update(crate::composer::bind);
    cx.update(crate::ui::bind_keys);
    let model = child_drawer(cx);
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
    deliver(&view, win, chapters(70, 69));
    let shown = titles(win);
    assert_eq!(shown.len(), 50);
    assert_eq!((shown[0].as_str(), shown[49].as_str()), ("Chapter 69", "Chapter 20"));
    click_drawer_control(&view, win, "thread-search:ask");
    for _ in 0..60 {
        win.simulate_keystrokes("down");
    }
    assert_eq!(chosen(win).as_deref(), Some("Chapter 20"));
    in_view(&view, win, "choose-thread:t-20", "420x960");
    win.simulate_input("chapter 3");
    assert!(titles(win).contains(&"Chapter 3".to_owned()));
}

#[gpui::test]
fn a_chosen_thread_stays_marked_and_in_view_when_the_search_is_cleared_or_the_list_reorders(cx: &mut TestAppContext) {
    let (view, win) = card(cx, None);
    deliver(&view, win, chapters(70, 69));
    frame(win);
    click_drawer_control(&view, win, "thread-search:ask");
    win.simulate_input("chapter 3");
    frame(win);
    for _ in 0..20 {
        win.simulate_keystrokes("down");
    }
    assert_eq!(chosen(win).as_deref(), Some("Chapter 3"));
    win.simulate_keystrokes("ctrl-a backspace");
    assert_eq!(titles(win).len(), 51);
    assert_eq!(chosen(win).as_deref(), Some("Chapter 3"));
    in_view(&view, win, "choose-thread:t-3", "420x960");
    assert!(!allow_disabled(win));

    win.simulate_keystrokes("up");
    assert_eq!(chosen(win).as_deref(), Some("Chapter 20"));
    assert_eq!(titles(win).len(), 50);
    for latest in [5, 6] {
        deliver(&view, win, chapters(70, latest));
        assert_eq!(chosen(win).as_deref(), Some("Chapter 20"));
        in_view(&view, win, "choose-thread:t-20", "420x960");
        assert!(!allow_disabled(win));
    }
    win.simulate_keystrokes("enter");
    frame(win);
    assert_eq!(sending(&view, win).as_deref(), Some("once"));
}

#[gpui::test]
fn the_chosen_thread_stays_in_view_when_the_list_gets_shorter(cx: &mut TestAppContext) {
    let (view, win) = card(cx, None);
    deliver(&view, win, chapters(14, 13));
    for height in [480., 640., 800.] {
        win.simulate_resize(size(px(427.), px(height)));
        view.update(win, |v, cx| v.choose_thread("t-3".into(), cx));
        frame(win);
        in_view(&view, win, "choose-thread:t-3", "before files");
        let model = view.read_with(win, |v, _| v.model.clone());
        model.update(win, |m, _| {
            let (target, _) = m.agent.attachment_intake_context();
            m.agent.handle_intent(super::attachments::files(target, 8));
        });
        frame(win);
        frame(win);
        in_view(&view, win, "choose-thread:t-3", &format!("files at {height}"));
        win.simulate_resize(size(px(427.), px(440.)));
        frame(win);
        frame(win);
        in_view(&view, win, "choose-thread:t-3", &format!("shorter than {height}"));
        model.update(win, |m, _| {
            m.agent.handle_intent(AgentIntent::ClearAttachments);
        });
        frame(win);
    }
    assert_eq!(chosen(win).as_deref(), Some("Chapter 3"));
}

#[gpui::test]
fn the_only_thread_is_whole_beside_a_long_reason(cx: &mut TestAppContext) {
    let (view, win) = card(cx, None);
    deliver(&view, win, chapters(1, 0));
    let mut waiting = request(None);
    waiting["title"] = json!("Compare it with a draft. ".repeat(41).trim());
    show(&view, win, &waiting, "working");
    for height in (8..=24u8).map(|step| f32::from(step) * 40.) {
        win.simulate_resize(size(px(427.), px(height)));
        frame(win);
        frame(win);
        in_view(&view, win, "choose-thread:t-0", &format!("427x{height}"));
    }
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
fn the_search_question_names_the_recipient_and_offers_only_this_turn_or_decline(cx: &mut TestAppContext) {
    let (view, win) = card(cx, None);
    let detail = "The Agent can search all projects and threads without one, then read matching threads this turn. Excerpts and messages go to this thread’s harness (Codex) and Model (small).\nSearch for “ochre”";
    let ask = json!({"request":"find","kind":"list_threads","title":"Search across projects?",
        "state":"waiting","detail":detail,"answers":[
            {"answer":"once","name":"Allow this turn"},{"answer":"no","name":"Decline"}]});
    show(&view, win, &ask, "working");
    assert!(has(win, Role::Button, "Collapse Search across projects?"));
    assert!(has(win, Role::Label, detail));
    assert!(has(win, Role::Button, "Allow this turn"));
    assert!(has(win, Role::Button, "Decline"));
    assert_eq!(control_bounds(&view, win, "answer:find:always"), None);
    win.simulate_keystrokes("alt-1");
    frame(win);
    assert_eq!(sending(&view, win).as_deref(), Some("once"));
}

#[gpui::test]
fn a_settled_search_approval_is_labeled_search(cx: &mut TestAppContext) {
    let (view, win) = card(cx, None);
    for (state, answer) in [("answered", "once"), ("withdrawn", "timed_out")] {
        let ask = json!({"request":"find","kind":"list_threads","title":"Search across projects?",
            "state":state,"answer":answer,"answers":[
                {"answer":"once","name":"Allow this turn"},{"answer":"no","name":"Decline"}]});
        show(&view, win, &ask, "done");
        assert!(has(win, Role::Label, "Request · Search"));
    }
}

#[gpui::test]
fn a_list_without_detail_cannot_hide_the_search_that_follows_it(cx: &mut TestAppContext) {
    let (view, win) = card(cx, None);
    deliver(
        &view,
        win,
        json!({"reply":"resumed","thread":"parent","turns":[
            {"turn":1,"state":"done","message":"Search","answer":"Done.","acts":[
                {"act":"list","kind":"list_threads","title":"Listed threads","state":"done"},
                {"act":"found","kind":"list_threads","title":"Searched messages across projects","state":"done",
                    "detail":"Excerpts go to the current harness and Model."}]}]}),
    );
    frame(win);
    assert!(has(
        win,
        Role::Label,
        "Searched messages across projects. Excerpts go to the current harness and Model."
    ));
}

#[gpui::test]
fn search_discloses_the_recipient_even_when_work_is_folded(cx: &mut TestAppContext) {
    let (view, win) = card(cx, None);
    let title = "Searched messages across projects";
    let detail = "Excerpts and messages go to this thread’s harness (Codex) and Model (small).";
    let search = json!({"act":"found","kind":"list_threads","title":title,"state":"done","detail":detail});
    let other = json!({"act":"other","kind":"read","title":"Read the draft","state":"done"});
    let mut next = search.clone();
    next["act"] = json!("found-again");
    for (acts, count) in [
        (json!([search]), 1),
        (json!([other, search]), 1),
        (json!([search, next]), 2),
        (json!([search, other, next]), 2),
    ] {
        deliver(
            &view,
            win,
            json!({"reply":"resumed","thread":"parent","turns":[
            {"turn":1,"state":"done","message":"Find it","answer":"The north bank.","acts":acts}]}),
        );
        frame(win);
        for expanded in [false, true] {
            if expanded {
                view.update_in(win, |v, w, cx| {
                    v.action(ThreadAction::WorkBurst("burst:other".into()), w, cx);
                });
                frame(win);
            }
            let label = format!("{title}. {detail}");
            let tree = crowbar_ui::capture_window_tree(win).unwrap();
            let receipts = tree
                .nodes
                .iter()
                .filter(|(_, node)| node.role() == Role::Label && node.label() == Some(&label))
                .count();
            assert_eq!(receipts, count, "{acts}");
            assert!(
                !tree.nodes.iter().any(|(_, node)| {
                    let name = node.label().unwrap_or_default();
                    node.role() == Role::Button && name.to_lowercase().contains("searched")
                        || name == title
                        || name == detail
                }),
                "{acts}"
            );
            if !acts.as_array().unwrap().iter().any(|act| act["act"] == "other") {
                break;
            }
        }
    }
}

#[gpui::test]
fn the_search_record_opens_the_thread_that_was_read(cx: &mut TestAppContext) {
    let (view, win) = card(cx, None);
    let mut read = json!({"request":"read","kind":"read_thread","title":"Read a thread found by search",
        "state":"answered","choice":{"chosen":{"thread_id":"draft","title":"First draft","project":"Book"},"readable":true}});
    show(&view, win, &read, "working");
    assert!(has(win, Role::Link, "Read · First draft"));
    assert!(has(win, Role::Group, "First draft · Book · Readable this turn"));
    click_drawer_control(&view, win, "take-back:read");
    assert_eq!(sending(&view, win).as_deref(), Some("take-back"));
    read["choice"].as_object_mut().unwrap().remove("readable");
    show(&view, win, &read, "done");
    assert!(has(win, Role::Group, "First draft · Book"));
    assert_eq!(control_bounds(&view, win, "take-back:read"), None);
    click_drawer_control(&view, win, "read-thread:read");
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
        ("withdrawn", Some("timed_out"), "Timed out"),
    ] {
        let settled = json!({"request":"ask","kind":"request_thread","title":"Compare it with the draft",
            "state":state,"answer":answer});
        show(&view, win, &settled, "working");
        assert!(has(win, Role::Group, &format!("Compare it with the draft · {receipt}")));
    }
    show(&view, win, &request(Some("draft")), "interrupted");
    assert!(has(win, Role::Group, "Compare it with the draft · Withdrawn"));
}

#[gpui::test]
fn two_requests_at_once_show_one_card_and_no_row_without_words(cx: &mut TestAppContext) {
    let (view, win) = card(cx, None);
    let mut second = request(Some("draft"));
    second["request"] = json!("second");
    second["title"] = json!("Read the trip");
    let mut first = request(Some("trip"));
    for state in ["waiting", "answered"] {
        first["state"] = json!(state);
        first["answer"] = json!((state == "answered").then_some("no"));
        show_all(&view, win, &[first.clone(), second.clone()], "working");
        let tree = crowbar_ui::capture_window_tree(win).unwrap();
        let blank = tree
            .nodes
            .iter()
            .filter(|(_, node)| node.role() == Role::Group && node.label().unwrap_or_default().is_empty())
            .count();
        assert_eq!(blank, 0, "{state}");
        let asking = if state == "waiting" { "ask" } else { "second" };
        assert!(control_bounds(&view, win, &format!("thread-allow:{asking}")).is_some());
    }
    assert!(has(win, Role::Group, "Compare it with the draft · Not allowed"));
}

#[gpui::test]
fn escape_on_the_folded_card_reaches_what_is_open_beside_it(cx: &mut TestAppContext) {
    let (view, win) = card(cx, None);
    win.simulate_resize(size(px(900.), px(960.)));
    deliver(
        &view,
        win,
        json!({"reply":"resumed","thread":"parent","working":true,"turns":[
            {"turn":1,"state":"working","message":"Compare them","requests":[request(None)],
             "subagents":[{"subagent":"helper","title":"Helper","state":"working"}]}]}),
    );
    view.update_in(win, |v, w, cx| {
        v.action(ThreadAction::Subagent("helper".into()), w, cx);
    });
    frame(win);
    let beside = |win: &mut VisualTestContext| {
        view.read_with(win, |v, cx| {
            v.model.read(cx).agent.open_subagent_showing().map(str::to_owned)
        })
    };
    click_drawer_control(&view, win, "pending-ask-toggle:ask");
    frame(win);
    win.update(|w, cx| {
        let heading = view.read(cx).decision_focus().unwrap().heading.clone();
        w.focus(&heading, cx);
    });
    assert_eq!(beside(win).as_deref(), Some("helper"));
    win.simulate_keystrokes("escape");
    assert_eq!(beside(win), None);
    assert_eq!(sending(&view, win), None);
}

fn inside(view: &Entity<AgentSurface>, win: &mut VisualTestContext, control: &str, at: &str) {
    let viewport = win.update(|w, _| w.viewport_size());
    let area = control_bounds(view, win, control).unwrap_or_else(|| panic!("{control} at {at}"));
    let allow = view.read_with(win, |v, _| {
        let frame = v.frame.borrow();
        let allow = frame.controls.iter().find(|(id, _, _)| id.starts_with("thread-allow:"));
        allow.unwrap().1
    });
    let heading = view.read_with(win, |v, _| {
        let frame = v.frame.borrow();
        let heading = frame
            .controls
            .iter()
            .find(|(id, _, _)| id.starts_with("pending-ask-toggle:"));
        heading.unwrap().1
    });
    assert!(
        area.left() >= px(0.) && area.right() <= viewport.width,
        "{control} {area:?} at {at}"
    );
    assert!(
        area.top() >= heading.bottom() && area.bottom() <= allow.top(),
        "{control} {area:?} between {heading:?} and {allow:?} at {at}"
    );
}

#[test]
fn every_control_fits_a_narrow_or_short_drawer_with_larger_text_and_a_long_reason() {
    let long = "Compare it with a draft. ".repeat(41);
    assert_eq!(long.trim().len(), 1024);
    for (text, reason) in [(20, "Compare it"), (20, long.trim()), (14, long.trim())] {
        let (mut cx, model) = super::large_text_drawer(child_drawer);
        cx.update(crowbar_ui::bind_text_input_keys);
        cx.update(crate::ui::bind_keys);
        model.update(&mut cx, |m, _| {
            m.themes.as_mut().unwrap().active.text_size = super::text_size(text);
        });
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 420., false, cx));
        let sizes = (10..=24u8).flat_map(|step| [320., 420.].map(|width| (width, f32::from(step) * 40.)));
        for (width, height) in sizes.chain([(640., 400.)]) {
            let ask = format!("ask-{width}-{height}");
            let at = format!("{width}x{height}, text {text}, {} bytes", reason.len());
            win.simulate_resize(size(px(width), px(height)));
            deliver(&view, win, rows());
            let mut waiting = request(None);
            waiting["request"] = json!(ask);
            waiting["title"] = json!(reason);
            show(&view, win, &waiting, "working");
            inside(&view, win, "choose-thread:trip", &at);
            in_view(&view, win, "choose-thread:trip", &at);
            view.update(win, |v, cx| v.choose_thread("trip".into(), cx));
            frame(win);
            frame(win);
            in_view(&view, win, "choose-thread:trip", &at);
            let tree = crowbar_ui::capture_window_tree(win).unwrap();
            let (_, notice) = tree
                .nodes
                .iter()
                .find(|(_, node)| node.label() == Some(RECIPIENT))
                .unwrap();
            let allow = control_bounds(&view, win, &format!("thread-allow:{ask}")).unwrap();
            let allow = win.update(|w, _| allow.scale(w.scale_factor()));
            assert!(
                notice.bounds().unwrap().y1 <= f64::from(allow.top().0),
                "{notice:?} {allow:?} at {at}"
            );
            view.update_in(win, |v, _, cx| {
                v.thread_form_mut().unwrap().chosen = None;
                cx.notify();
            });
            win.update(|w, cx| {
                let search = view
                    .read(cx)
                    .decision_focus()
                    .unwrap()
                    .threads
                    .as_ref()
                    .unwrap()
                    .search
                    .clone();
                w.focus(&search.focus_handle(cx), cx);
            });
            assert_eq!(picked(&view, win), None);
            for typed in [false, true] {
                if typed {
                    win.simulate_keystrokes("down down backspace");
                    win.simulate_input("d");
                }
                frame(win);
                frame(win);
                inside(&view, win, &format!("thread-search:{ask}"), &at);
            }
            win.simulate_keystrokes("shift-tab");
            let overflows = reason.len() > 1000;
            let label = focused(win);
            assert_eq!(label == "Why the Agent asks", overflows, "{label} at {at}");
            if overflows {
                win.simulate_keystrokes("end");
                view.read_with(win, |v, _| {
                    let scroll = &v.decision_focus().unwrap().threads.as_ref().unwrap().reason_scroll;
                    assert_eq!(scroll.offset().y, -scroll.max_offset().y, "{at}");
                });
            }
            win.simulate_keystrokes("tab backspace down down");
            frame(win);
            let viewport = win.update(|w, _| w.viewport_size());
            let bounds = |win: &mut VisualTestContext, name: &str| {
                control_bounds(&view, win, name).unwrap_or_else(|| panic!("{name} at {at}"))
            };
            let (refuse, allow) = (
                bounds(win, &format!("thread-refuse:{ask}")),
                bounds(win, &format!("thread-allow:{ask}")),
            );
            for (name, area) in [("refuse", refuse), ("allow", allow)] {
                assert!(
                    area.left() >= px(0.) && area.right() <= viewport.width && area.bottom() <= viewport.height,
                    "{name} {area:?} at {at}"
                );
            }
            if let Some(composer) = win.debug_bounds("composer-surround") {
                assert!(allow.bottom() <= composer.top(), "{allow:?} {composer:?} at {at}");
            }
            inside(&view, win, "choose-thread:draft", &at);
            assert_eq!(picked(&view, win).as_deref(), Some("draft"));
        }
    }
}

#[test]
fn a_whole_row_stays_in_view_and_nothing_behind_allow_can_be_chosen_beside_files_a_long_draft_or_an_error() {
    let reason = "Compare it with a draft. ".repeat(41);
    let mut list = rows();
    let threads = list["threads"].as_array_mut().unwrap();
    threads.extend((0..8).map(|n| {
        json!({"thread":format!("t-{n}"),"title":format!("Chapter {n}"),"instance":"claude",
            "harness_name":"Claude Code","model":"large","updated":n + 1})
    }));
    let failed = "Lever couldn’t save the answer. Try again.";
    for (text, attached, draft, error) in [
        (14, 1, false, false),
        (14, 0, true, false),
        (14, 8, true, true),
        (20, 0, false, true),
        (20, 8, true, false),
        (20, 8, true, true),
    ] {
        let (mut cx, model) = super::large_text_drawer(child_drawer);
        cx.update(crowbar_ui::bind_text_input_keys);
        cx.update(crate::ui::bind_keys);
        model.update(&mut cx, |m, _| {
            m.themes.as_mut().unwrap().active.text_size = super::text_size(text);
        });
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 420., false, cx));
        show(&view, win, &request(None), "working");
        if attached > 0 {
            model.update(win, |m, _| {
                let (target, _) = m.agent.attachment_intake_context();
                m.agent.handle_intent(super::attachments::files(target, attached));
            });
        }
        if draft {
            win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
            win.simulate_input(&"Thoughts on the plan.\n".repeat(12));
        }
        let sizes = (4..=24u8).flat_map(|step| [320., 427.].map(|width| (width, f32::from(step) * 40.)));
        for (width, height) in sizes {
            let at = format!("{width}x{height}, text {text}, {attached} files, draft {draft}, error {error}");
            let ask = format!("ask-{width}-{height}");
            win.simulate_resize(size(px(width), px(height)));
            deliver(&view, win, list.clone());
            let mut waiting = request(None);
            waiting["request"] = json!(ask);
            waiting["title"] = json!(reason.trim());
            show(&view, win, &waiting, "working");
            if error {
                deliver(
                    &view,
                    win,
                    json!({"reply":"error","code":"storage-error","message":failed,"request":ask}),
                );
            }
            frame(win);
            frame(win);
            let bounds = |win: &mut VisualTestContext, name: &str| {
                control_bounds(&view, win, name).unwrap_or_else(|| panic!("{name} at {at}"))
            };
            let allow_id = format!("thread-allow:{ask}");
            let allow = bounds(win, &allow_id);
            for _ in 0..2 {
                win.simulate_click(allow.center(), gpui::Modifiers::default());
                frame(win);
                assert_eq!(picked(&view, win), None, "{at}");
                assert_eq!(sending(&view, win), None, "{at}");
            }
            if height < 320. {
                continue;
            }
            assert_eq!(
                has(win, Role::Alert, failed),
                error && (attached == 0 || height >= 360.),
                "{at}"
            );
            let tree = crowbar_ui::capture_window_tree(win).unwrap();
            let why = tree.nodes.iter().find(|(_, n)| n.label() == Some("Why the Agent asks"));
            let why = why.unwrap().1.bounds().unwrap();
            let search = bounds(win, &format!("thread-search:{ask}"));
            let top = win.update(|w, _| search.scale(w.scale_factor())).top();
            assert!(why.y1 <= f64::from(top.0), "{why:?} {search:?} at {at}");
            inside(&view, win, &format!("thread-search:{ask}"), &at);
            inside(&view, win, "choose-thread:trip", &at);
            in_view(&view, win, "choose-thread:trip", &at);
            click_drawer_control(&view, win, "choose-thread:trip");
            assert_eq!(picked(&view, win).as_deref(), Some("trip"), "{at}");
            for thread in ["trip", "t-0"] {
                view.update(win, |v, cx| v.choose_thread(thread.into(), cx));
                frame(win);
                frame(win);
                assert_eq!(picked(&view, win).as_deref(), Some(thread), "{at}");
                assert!(has(win, Role::Status, RECIPIENT), "{at}");
                inside(&view, win, &format!("choose-thread:{thread}"), &at);
                in_view(&view, win, &format!("choose-thread:{thread}"), &at);
            }
            let composer = win.debug_bounds("composer-surround").unwrap();
            let allow = bounds(win, &allow_id);
            assert!(allow.bottom() <= composer.top(), "{allow:?} {composer:?} at {at}");
            let (stop, send) = (bounds(win, "stop"), bounds(win, "send"));
            assert!(!stop.intersects(&send), "{stop:?} {send:?} at {at}");
            for control in [stop, send] {
                assert!(
                    control.top() >= composer.top() && control.bottom() <= px(height) && control.right() <= px(width),
                    "{control:?} {composer:?} at {at}"
                );
            }
        }
    }
}
