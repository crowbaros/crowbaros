mod passages;
mod persistence;
mod timing;
use super::*;
use crate::agent::{CommandSender, ThreadAction, types::AgentCommand};
use crowbar_protocol::lever::{ForkMessage, ForkPoint, HistoryLink, HistoryQuery};
use std::sync::mpsc::Receiver;

const EXCERPT: &str = "The blue heron rests by the water.";
const DRAFT: &str = "Keep the last paragraph";
const OLD_ROW: &str = "search-message:old:turn-2-reply";

fn threads() -> Value {
    json!({"event":"threads","threads":[
        {"thread":"parent","title":"Review the work","project":"one","cwd":"/studio/Books","turns":1,"last_reply":1},
        {"thread":"old","title":format!("Manuscript {}", "W".repeat(140)),"project":"one","cwd":"/studio/Books","turns":160,"last_reply":160,"state":"done"},
        {"thread":"route","title":"Route notes","project":"two","cwd":"/walks","turns":1,"state":"done",
          "side":{"thread":"parent","turn":1,"independent":false,"context":"handoff"}}
    ]})
}

fn model(cx: &mut TestAppContext) -> Entity<crate::model::Model> {
    let model = super::super::review_drawer(cx);
    model.update(cx, |m, _| {
        for message in [
            json!({"event":"projects","projects":[
                {"id":"one","name":"Books","primary":"/studio/Books","folders":["/library"]},
                {"id":"two","name":"Routes","primary":"/walks"}
            ]}),
            threads(),
        ] {
            m.agent.handle_event(parse_agent_event(&message).unwrap());
        }
        m.agent
            .handle_intent(AgentIntent::Action(ThreadAction::NewInProject("one".into())));
        m.agent.handle_intent(AgentIntent::DraftChanged(DRAFT.into()));
    });
    model
}

fn setup(
    cx: &mut TestAppContext,
    model: Entity<crate::model::Model>,
    width: f32,
) -> (Entity<AgentSurface>, &mut VisualTestContext, Receiver<AgentCommand>) {
    bind(cx);
    let (tx, commands) = CommandSender::capture_commands();
    model.update(cx, |m, _| m.agent_tx = Some(tx));
    let popped = model.read_with(cx, |m, _| m.drawer_place.popped);
    let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., width, popped, cx));
    win.simulate_resize(size(px(width), px(760.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    win.run_until_parked();
    (view, win, commands)
}

fn query(commands: &Receiver<AgentCommand>) -> HistoryQuery {
    let sent: Vec<_> = commands.try_iter().collect();
    no_harness(&sent);
    assert!(!sent.iter().any(|c| matches!(c, AgentCommand::OpenHistory { .. })));
    sent.into_iter()
        .rev()
        .find_map(|cmd| match cmd {
            AgentCommand::SearchHistory(query) => Some(query),
            _ => None,
        })
        .expect("search command")
}

fn no_harness(commands: &[AgentCommand]) {
    assert!(
        !commands.iter().any(|command| matches!(
            command,
            AgentCommand::Select { thread: Some(_) }
                | AgentCommand::LoadHistory(_)
                | AgentCommand::FetchModes { .. }
                | AgentCommand::FetchEfforts { .. }
                | AgentCommand::FetchCommands { .. }
        )),
        "{commands:?}"
    );
}

fn open(commands: &Receiver<AgentCommand>) -> (u64, HistoryLink) {
    let sent: Vec<_> = commands.try_iter().collect();
    no_harness(&sent);
    sent.into_iter()
        .find_map(|cmd| match cmd {
            AgentCommand::OpenHistory { request, link } => Some((request, link)),
            _ => None,
        })
        .expect("open command")
}

fn hit(thread: &str, project: &str, turn: u64, excerpt: &str, text: &str) -> Value {
    json!({"link":{"thread":thread,"project":project,"point":{"turn":turn,"message":"reply"},
                    "position":{"offset":excerpt.find(text).unwrap(),"text":text}},"excerpt":excerpt})
}

fn old() -> Value {
    hit("old", "one", 2, EXCERPT, "blue heron")
}

fn other() -> Value {
    hit("route", "two", 1, "Another blue heron.", "blue heron")
}

fn results(request: u64, hits: &[Value]) -> Value {
    json!({"reply":"history-results","request":request,"page":{"matches":hits}})
}

fn turns(first: u64, last: u64) -> Vec<Value> {
    (first..=last)
        .map(|n| {
            let answer = if n == 2 {
                EXCERPT.to_owned()
            } else {
                format!("Page {n}")
            };
            json!({"turn":n,"message":format!("Read page {n}"),"answer":answer,"state":"done","ended":n})
        })
        .collect()
}

fn passage(text: &str) -> Value {
    json!({"offset":0,"text":text,"bytes":text.len()})
}

fn old_reply(request: u64) -> Value {
    json!({"reply":"history-source","request":request,"passage":passage(EXCERPT),
           "source":{"thread":"old","cwd":"/studio/Books","turns":turns(1,3)}})
}

fn source(request: u64) -> Value {
    json!({"reply":"history-source","request":request,"passage":passage(EXCERPT),"source":{
        "thread":"old","cwd":"/studio/Books","turns":turns(97,160),"more":true,
    }})
}

fn selected(win: &mut VisualTestContext) -> String {
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    tree.nodes
        .iter()
        .find_map(|(_, node)| {
            (node.role() == Role::MenuItem && node.is_selected() == Some(true))
                .then(|| node.label().unwrap().to_owned())
        })
        .expect("selected result")
}

fn focused(win: &mut VisualTestContext) -> String {
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    tree.nodes
        .iter()
        .find(|(id, _)| *id == tree.focus)
        .and_then(|(_, n)| n.label())
        .unwrap_or_default()
        .to_owned()
}

fn old_visible(view: &Entity<AgentSurface>, win: &mut VisualTestContext) {
    win.update(gpui::Window::simulate_next_frame);
    win.run_until_parked();
    view.read_with(win, |v, _| {
        let area = v.scroll.active.bounds();
        let frame = v.quotes.last_frame.borrow();
        let line = frame
            .segments
            .iter()
            .find(|s| s.display_text == EXCERPT)
            .expect("old reply rendered");
        let rows = crate::drawer::selection::selection_rects(&line.layout, 0..line.display_text.len());
        assert!(
            !rows.is_empty()
                && rows
                    .iter()
                    .all(|r| r.top() >= area.top() && r.bottom() <= area.bottom()),
            "{rows:?} in {area:?}"
        );
    });
}

#[test]
fn older_reply_opens_from_two_search_scopes_and_back_restores_the_same_result_query_and_draft_selection() {
    use crate::theme::Theme;
    for theme in [Theme::Dark, Theme::Light] {
        for (width, popped, pointer) in [
            (360., false, false),
            (759., true, true),
            (760., false, true),
            (1023., false, false),
            (1024., true, false),
        ] {
            check_older_reply(width, popped, pointer, theme);
        }
    }
}

fn check_older_reply(width: f32, popped: bool, pointer: bool, theme: crate::theme::Theme) {
    let (mut cx, model) = super::super::large_text_drawer(model);
    model.update(&mut cx, |m, _| {
        m.preferences.theme = theme;
        let mut active = crate::theme::embedded(&m.preferences);
        active.text_size = super::super::text_size(20);
        m.themes.as_mut().unwrap().active = active;
        m.drawer_place.popped = popped;
    });
    let (view, win, commands) = setup(&mut cx, model, width);
    win.simulate_keystrokes("end shift-left shift-left ctrl-k");
    win.simulate_input("blue heron");
    win.run_until_parked();
    let global = query(&commands);
    assert_eq!(global.text, "blue heron");
    assert!(global.project.is_none());
    deliver(&view, win, results(global.request, &[other(), old()]));
    assert!(selected(win).contains("Another blue heron."));
    win.simulate_keystrokes("tab");
    win.run_until_parked();
    let scoped = query(&commands);
    assert_eq!(scoped.project.as_deref(), Some("one"));
    deliver(&view, win, results(scoped.request, &[other(), old()]));
    let title = selected(win);
    for text in [EXCERPT, "Manuscript", "Books", "/studio/Books"] {
        assert!(title.contains(text), "{title}");
    }
    assert!(control_bounds(&view, win, "search-message:route:turn-1-reply").is_none());
    let bounds = control_bounds(&view, win, OLD_ROW).unwrap();
    assert!(
        bounds.left() >= px(0.) && bounds.right() <= px(width) && bounds.bottom() <= px(760.),
        "{bounds:?}"
    );
    click_drawer_control(&view, win, "search-scope");
    let global = query(&commands);
    assert_eq!(global.project, None);
    deliver(&view, win, results(global.request, &[other(), old()]));
    win.simulate_keystrokes("down");
    win.run_until_parked();
    assert_eq!(selected(win), title);
    assert_eq!(focused(win), "Find work or a command");
    if pointer {
        click_drawer_control(&view, win, OLD_ROW);
    } else {
        win.simulate_keystrokes("enter");
    }
    let (request, link) = open(&commands);
    assert_eq!(
        link.point,
        Some(ForkPoint {
            turn: 2,
            message: ForkMessage::Reply
        })
    );
    deliver(&view, win, source(request));
    for (first, before) in [(33, 97), (1, 33)] {
        let sent: Vec<_> = commands.try_iter().collect();
        assert!(
            sent.iter().any(|cmd| *cmd
                == AgentCommand::EarlierTurns {
                    thread: "old".into(),
                    before
                }),
            "{sent:?}"
        );
        no_harness(&sent);
        deliver(
            &view,
            win,
            json!({"reply":"turns","thread":"old","turns":turns(first,before-1),"more":first>1}),
        );
    }
    old_visible(&view, win);
    assert!(has(win, Role::Button, "Back to results"));
    if pointer {
        click_drawer_control(&view, win, "search-back");
    } else {
        win.simulate_keystrokes("alt-left");
        win.run_until_parked();
    }
    assert_eq!(selected(win), title);
    assert_eq!(focused(win), "Find work or a command");
    win.simulate_keystrokes("enter");
    assert_eq!(open(&commands).1, link);
    win.simulate_keystrokes("escape");
    win.run_until_parked();
    win.update(|w, cx| {
        let v = view.read(cx);
        assert!(!v.navigation().search_open());
        assert!(v.input.focus_handle(cx).is_focused(w));
        assert_eq!(v.input.read(cx).text(), DRAFT);
        assert_eq!(v.input.read(cx).selection(), (DRAFT.len(), DRAFT.len() - 2));
        let agent = &v.model.read(cx).agent;
        assert_eq!(agent.current_draft(), DRAFT);
        assert_eq!(agent.selected_project(), Some("one"));
        assert!(agent.state().thread().is_none());
    });
}

#[gpui::test]
fn the_same_words_in_a_message_and_two_follow_ups_open_the_chosen_follow_up(cx: &mut TestAppContext) {
    let model = model(cx);
    let (view, win, commands) = setup(cx, model, 360.);
    win.simulate_keystrokes("ctrl-k");
    win.simulate_input("Please check");
    let request = query(&commands).request;
    let hits = [json!("message"), json!({"steer":0}), json!({"steer":1})].map(|part| {
        let mut item = hit("old", "one", 2, "Please check", "Please check");
        item["link"]["point"]["message"] = part;
        item
    });
    deliver(&view, win, results(request, &hits));
    assert!(selected(win).contains("Message 2"));
    for number in 1..=2 {
        win.simulate_keystrokes("down");
        win.run_until_parked();
        assert!(selected(win).contains(&format!("Follow-up {number} in turn 2")));
    }
    win.simulate_keystrokes("enter");
    let (request, link) = open(&commands);
    assert_eq!(
        link.point,
        Some(ForkPoint {
            turn: 2,
            message: ForkMessage::Steer(1)
        })
    );
    let mut page = turns(1, 10);
    page[1]["message"] = json!("Please check");
    let before = "Earlier text. ".repeat(180);
    page[1]["answer"] = json!(format!("{before}{}", "Later text. ".repeat(180)));
    page[1]["steered"] = json!([
        {"text":"Please check","at":5},{"text":"Please check","at":before.len()}
    ]);
    deliver(
        &view,
        win,
        json!({"reply":"history-source","request":request,
        "passage":passage("Please check"),"source":{"thread":"old","cwd":"/studio/Books","turns":page}}),
    );
    win.update(gpui::Window::simulate_next_frame);
    win.run_until_parked();
    let target = control_bounds(&view, win, "message-menu:2:steer-1").unwrap();
    let area = view.read_with(win, |v, _| v.scroll.active.bounds());
    assert!(
        target.top() >= area.top() && target.bottom() <= area.bottom(),
        "{target:?} in {area:?}"
    );
    win.simulate_keystrokes("alt-left");
    win.run_until_parked();
    assert!(selected(win).contains("Follow-up 2 in turn 2"));
    assert_eq!(focused(win), "Find work or a command");
}

#[gpui::test]
fn projects_folders_titles_and_side_threads_are_reachable_from_the_list(cx: &mut TestAppContext) {
    let model = model(cx);
    let (view, win, commands) = setup(cx, model, 360.);
    win.simulate_keystrokes("ctrl-l");
    win.run_until_parked();
    click_drawer_control(&view, win, "open-search");
    win.simulate_input("library");
    win.run_until_parked();
    assert!(selected(win).contains("Books, Project · /library"));
    click_drawer_control(&view, win, "search-project:one");
    view.read_with(win, |v, cx| {
        assert_eq!(v.model.read(cx).agent.focused_project(), Some("one"));
    });
    win.simulate_keystrokes("ctrl-k");
    win.simulate_input("Route notes");
    win.run_until_parked();
    let scoped = query(&commands);
    assert_eq!(scoped.project.as_deref(), Some("one"));
    deliver(&view, win, results(scoped.request, &[]));
    assert!(has(win, Role::Status, "No matches on this machine"));
    win.simulate_keystrokes("tab");
    win.run_until_parked();
    assert!(query(&commands).project.is_none());
    assert!(selected(win).contains("Route notes"));
    win.simulate_keystrokes("enter");
    let (_, link) = open(&commands);
    assert_eq!(
        link,
        HistoryLink {
            thread: "route".into(),
            project: Some("two".into()),
            position: None,
            point: None
        }
    );
    win.simulate_keystrokes("escape");
    win.run_until_parked();
    view.read_with(win, |v, cx| {
        assert_eq!(v.model.read(cx).agent.focused_project(), Some("one"));
    });
}

#[gpui::test]
fn a_replaced_query_moved_archived_or_deleted_result_and_late_open_cannot_redirect_enter(cx: &mut TestAppContext) {
    for change in ["move", "archive", "delete"] {
        let model = model(cx);
        let (view, win, commands) = setup(cx, model, 760.);
        win.simulate_keystrokes("ctrl-k");
        win.simulate_input("her");
        let first = query(&commands);
        win.simulate_input("on");
        let last = query(&commands);
        deliver(&view, win, results(last.request, &[old(), other()]));
        deliver(&view, win, results(first.request, &[other()]));
        assert!(selected(win).starts_with(EXCERPT));
        win.simulate_keystrokes("enter");
        let (request, _) = open(&commands);
        let mut rows = threads();
        match change {
            "move" => rows["threads"][1]["project"] = json!("two"),
            "archive" => rows["threads"][1]["archived"] = json!(true),
            _ => {
                rows["threads"].as_array_mut().unwrap().remove(1);
            }
        }
        deliver(&view, win, rows);
        deliver(&view, win, source(request));
        assert!(has(win, Role::Status, "That result is no longer available."));
        assert!(control_bounds(&view, win, OLD_ROW).is_none());
        win.simulate_keystrokes("enter");
        assert!(
            !commands
                .try_iter()
                .any(|c| matches!(c, AgentCommand::OpenHistory { .. }))
        );
        win.simulate_keystrokes("down enter");
        assert_eq!(open(&commands).1.thread, "route");
        win.simulate_keystrokes("escape");
        win.update(|w, cx| {
            let v = view.read(cx);
            assert!(v.input.focus_handle(cx).is_focused(w));
            assert_eq!(v.input.read(cx).text(), DRAFT);
        });
    }
}

#[gpui::test]
fn unavailable_search_is_distinct_from_an_empty_page_and_dismissal_ignores_a_late_open(cx: &mut TestAppContext) {
    let model = model(cx);
    let (view, win, commands) = setup(cx, model, 360.);
    win.simulate_keystrokes("ctrl-k");
    win.simulate_input("heron");
    let first = query(&commands);
    deliver(
        &view,
        win,
        json!({"reply":"history-results","request":first.request,"page":null}),
    );
    assert!(has(
        win,
        Role::Status,
        "Saved messages are unavailable. Press Enter to try again."
    ));
    assert!(!has(win, Role::Status, "No matches on this machine"));
    win.simulate_keystrokes("tab");
    deliver(&view, win, results(query(&commands).request, &[old()]));
    win.simulate_keystrokes("enter escape");
    let (request, _) = open(&commands);
    deliver(&view, win, source(request));
    win.update(|w, cx| {
        let v = view.read(cx);
        assert!(v.input.focus_handle(cx).is_focused(w));
        assert_eq!(v.input.read(cx).text(), DRAFT);
        assert!(v.model.read(cx).agent.state().thread().is_none());
    });
}

#[gpui::test]
fn scrolling_and_more_results_keep_the_intended_message_in_view_and_leave_the_query_editable(cx: &mut TestAppContext) {
    let model = model(cx);
    let (view, win, commands) = setup(cx, model, 360.);
    win.simulate_resize(size(px(360.), px(420.)));
    win.simulate_keystrokes("ctrl-k");
    win.simulate_input("heron");
    let first = query(&commands);
    let hits: Vec<_> = (9..=40)
        .rev()
        .map(|n| hit("old", "one", n, &format!("heron {n}"), "heron"))
        .collect();
    let cursor = json!({"record":8,"part":1});
    let mut page = results(first.request, &hits);
    page["page"]["next"] = cursor.clone();
    deliver(&view, win, page);
    for _ in 0..32 {
        win.simulate_keystrokes("down");
    }
    win.run_until_parked();
    assert_eq!(selected(win), "More messages");
    let more = control_bounds(&view, win, "search-older").unwrap();
    assert!(more.top() > px(100.) && more.bottom() < px(420.), "{more:?}");
    win.simulate_keystrokes("enter");
    let second = query(&commands);
    assert_eq!(serde_json::to_value(second.cursor).unwrap(), cursor);
    deliver(&view, win, results(second.request, &[old()]));
    assert!(selected(win).starts_with(EXCERPT));
    win.simulate_keystrokes("up enter");
    assert!(query(&commands).cursor.is_none());
    win.simulate_keystrokes("ctrl-a");
    win.simulate_input("Résumé");
    assert_eq!(query(&commands).text, "Résumé");
    win.simulate_keystrokes("escape");
    assert_eq!(query(&commands).text, "");
}

#[gpui::test]
fn typing_during_a_scan_keeps_waiting_requests_and_stop_all_within_reach(cx: &mut TestAppContext) {
    for control in ["search-waiting", "keys", "search-stop"] {
        let model = model(cx);
        let (view, win, commands) = setup(cx, model, 360.);
        win.simulate_keystrokes("ctrl-k");
        win.simulate_input("heron");
        let pending = query(&commands);
        deliver(&view, win, waiting_threads(false, true));
        assert!(has(win, Role::Status, "Searching saved messages…"));
        assert_eq!(focused(win), "Find work or a command");
        for id in ["search-waiting", "search-stop"] {
            let button = control_bounds(&view, win, id).unwrap();
            assert!(button.left() >= px(0.) && button.right() <= px(360.) && button.bottom() <= px(760.));
        }
        if control == "keys" {
            win.simulate_keystrokes("ctrl-shift-l");
            win.run_until_parked();
        } else {
            click_drawer_control(&view, win, control);
        }
        let sent: Vec<_> = commands.try_iter().collect();
        if control == "search-stop" {
            assert!(sent.contains(&AgentCommand::StopAll), "{sent:?}");
        } else {
            assert!(
                sent.iter()
                    .any(|cmd| matches!(cmd, AgentCommand::OpenRequest(link) if link.thread == "second")),
                "{sent:?}"
            );
            deliver(&view, win, results(pending.request, &[old()]));
            assert!(control_bounds(&view, win, OLD_ROW).is_none());
        }
        view.read_with(win, |v, cx| assert_eq!(v.model.read(cx).agent.current_draft(), DRAFT));
    }
}

#[gpui::test]
fn back_to_a_thread_uses_only_saved_history_and_keeps_the_composer_selection(cx: &mut TestAppContext) {
    for origin in ["parent", "old"] {
        let model = model(cx);
        model.update(cx, |m, _| {
            m.agent
                .handle_intent(AgentIntent::Action(ThreadAction::Open(origin.into())));
            m.agent.handle_event(
                parse_agent_event(&json!({
                    "reply":"resumed","thread":origin,"cwd":"/studio/Books","turns":turns(1,3)
                }))
                .unwrap(),
            );
            m.agent.handle_intent(AgentIntent::DraftChanged(DRAFT.into()));
        });
        let (view, win, commands) = setup(cx, model, 760.);
        win.simulate_keystrokes("home shift-right shift-right ctrl-k");
        win.simulate_input("heron");
        deliver(&view, win, results(query(&commands).request, &[old()]));
        win.simulate_keystrokes("enter");
        let (request, _) = open(&commands);
        deliver(&view, win, old_reply(request));
        assert!(has(win, Role::Button, "Back to results"));
        win.simulate_keystrokes("alt-left");
        win.run_until_parked();
        let sent: Vec<_> = commands.try_iter().collect();
        no_harness(&sent);
        let request = sent
            .iter()
            .find_map(|c| match c {
                AgentCommand::OpenHistory { request, link } if link.thread == origin && link.point.is_none() => {
                    Some(*request)
                }
                _ => None,
            })
            .unwrap();
        deliver(
            &view,
            win,
            json!({"reply":"history-source","request":request,
            "source":{"thread":origin,"cwd":"/studio/Books","turns":turns(1,3)}}),
        );
        no_harness(&commands.try_iter().collect::<Vec<_>>());
        assert_eq!(focused(win), "Find work or a command");
        assert!(selected(win).contains(EXCERPT));
        win.simulate_keystrokes("escape");
        win.run_until_parked();
        win.update(|w, cx| {
            let surface = view.read(cx);
            let agent = &surface.model.read(cx).agent;
            assert_eq!(agent.state().thread(), Some(origin));
            assert_eq!(agent.current_draft(), DRAFT);
            assert!(surface.input.focus_handle(cx).is_focused(w));
            assert_eq!(surface.input.read(cx).selection(), (0, 2));
        });
    }
}

#[gpui::test]
fn returning_to_a_list_preserves_the_keyboard_row_and_the_draft_behind_it(cx: &mut TestAppContext) {
    let model = model(cx);
    let (view, win, commands) = setup(cx, model, 760.);
    win.simulate_keystrokes("ctrl-l home down");
    win.run_until_parked();
    let original = focused(win);
    assert!(!original.is_empty());
    win.simulate_keystrokes("ctrl-k");
    win.simulate_input("heron");
    deliver(&view, win, results(query(&commands).request, &[old()]));
    win.simulate_keystrokes("enter");
    let (request, _) = open(&commands);
    deliver(&view, win, old_reply(request));
    win.simulate_keystrokes("alt-left");
    win.run_until_parked();
    assert!(selected(win).contains(EXCERPT));
    assert_eq!(focused(win), "Find work or a command");
    win.simulate_keystrokes("escape");
    win.run_until_parked();
    assert_eq!(focused(win), original);
    win.simulate_keystrokes("alt-left");
    win.run_until_parked();
    view.read_with(win, |surface, cx| {
        let agent = &surface.model.read(cx).agent;
        assert!(!agent.state().list_view());
        assert!(agent.state().thread().is_none());
        assert_eq!(agent.current_draft(), DRAFT);
    });
}

#[gpui::test]
fn losing_the_project_does_not_widen_the_search_or_accept_a_late_reply(cx: &mut TestAppContext) {
    let model = model(cx);
    let (view, win, commands) = setup(cx, model, 360.);
    win.simulate_keystrokes("ctrl-k tab");
    win.simulate_input("Route");
    let pending = query(&commands);
    assert_eq!(pending.project.as_deref(), Some("one"));
    deliver(
        &view,
        win,
        json!({"event":"projects","projects":[{"id":"two","name":"Routes","primary":"/walks"}]}),
    );
    deliver(&view, win, results(pending.request, &[old()]));
    assert!(has(
        win,
        Role::Status,
        "This project is no longer available. Press Tab to search all projects."
    ));
    for id in ["search-project:two", "search-thread:route", OLD_ROW] {
        assert!(control_bounds(&view, win, id).is_none());
    }
    win.simulate_keystrokes("enter");
    win.simulate_input("s");
    assert!(
        !commands
            .try_iter()
            .any(|cmd| matches!(cmd, AgentCommand::SearchHistory(_) | AgentCommand::OpenHistory { .. }))
    );
    click_drawer_control(&view, win, "search-scope");
    let global = query(&commands);
    assert_eq!(global.project, None);
    assert_eq!(global.text, "Routes");
    assert!(selected(win).contains("Routes"));
}

#[gpui::test]
fn an_arriving_page_keeps_the_selected_thread_and_current_controls_in_place(cx: &mut TestAppContext) {
    let model = model(cx);
    let (view, win, commands) = setup(cx, model, 360.);
    win.simulate_keystrokes("ctrl-k");
    win.simulate_input("Route");
    win.run_until_parked();
    let pending = query(&commands);
    win.simulate_keystrokes("down");
    win.run_until_parked();
    let title = selected(win);
    assert!(title.contains("Route notes"), "{title}");
    let id = "search-thread:route";
    let row = control_bounds(&view, win, id).unwrap();
    deliver(
        &view,
        win,
        results(pending.request, &[hit("old", "one", 2, "The old route.", "route")]),
    );
    assert_eq!(control_bounds(&view, win, id), Some(row));
    assert_eq!(selected(win), title);
    win.simulate_keystrokes("enter");
    assert_eq!(open(&commands).1.thread, "route");
}

#[gpui::test]
fn duplicate_names_keep_the_folder_and_thread_number_when_background_activity_reorders_the_list(
    cx: &mut TestAppContext,
) {
    let model = model(cx);
    let (view, win, commands) = setup(cx, model, 360.);
    deliver(&view, win, projects());
    let mut list = json!({"event":"threads","threads":[
        {"thread":"older","title":"Manuscript","project":"one","cwd":"/work/Books","started":1,"turns":1},
        {"thread":"newer","title":"Manuscript","project":"one","cwd":"/work/Books","started":2,"turns":1},
        {"thread":"third","title":"Manuscript","project":"two","cwd":"/other/Books","started":3,"turns":1}
    ]});
    deliver(&view, win, list.clone());
    win.simulate_keystrokes("ctrl-k");
    win.simulate_input("Manuscript");
    deliver(&view, win, results(query(&commands).request, &[]));
    let first = selected(win);
    assert!(first.contains("#1") && first.contains("work/Books"), "{first}");
    win.simulate_keystrokes("down");
    win.run_until_parked();
    let second = selected(win);
    assert!(second.contains("#2") && second.contains("work/Books"), "{second}");
    list["threads"].as_array_mut().unwrap().swap(0, 1);
    deliver(&view, win, list);
    assert_eq!(selected(win), second);
    win.simulate_keystrokes("down down");
    win.run_until_parked();
    let third = selected(win);
    assert!(third.contains("other/Books") && !third.contains('#'), "{third}");
    win.simulate_keystrokes("enter");
    assert_eq!(open(&commands).1.thread, "third");
}

#[gpui::test]
fn a_long_unicode_title_search_includes_the_distinguishing_last_character(cx: &mut TestAppContext) {
    let model = model(cx);
    let (view, win, commands) = setup(cx, model, 360.);
    let prefix = "旅行".repeat(25);
    let query_text = format!("{prefix}秋");
    let mut list = threads();
    list["threads"][0]["title"] = json!(format!("{prefix}冬"));
    list["threads"][1]["title"] = json!(query_text);
    deliver(&view, win, list);
    win.simulate_keystrokes("ctrl-k");
    win.simulate_input(&query_text);
    let sent = query(&commands);
    assert_eq!(sent.text, query_text);
    deliver(&view, win, results(sent.request, &[]));
    assert!(selected(win).contains(&query_text));
    assert!(control_bounds(&view, win, "search-thread:parent").is_none());
    win.simulate_keystrokes("enter");
    assert_eq!(open(&commands).1.thread, "old");
}
