use super::*;
use crate::agent::types::CopyResponse;
use crowbar_protocol::lever::{ReviewCopies, VersionsRequest};

fn version(name: &str, saved: bool) -> Value {
    let mut row = json!({
        "task":name,"name":name,"assigned":"done","child":{"thread":format!("child-{name}"),"turn":1},
        "excerpt":"Check the last line.",
        "copy":{"copy_id":format!("copy-{name}"),"copy_path":format!("/copies/{name}"),"copy_source":"/work/Books"},
        "alternative":{"project":"one","source_identity":"project","working_identity":name,
            "basis":"common","observed":1,"decision":u8::from(saved)},
        "revision":format!("edit-{name}"),
        "changes":{"unattributed":["book.txt"],"unattributed_count":1,"alone":true},
        "latest":{"turn":1,"outcome":"done","reported":[],"unattributed":["book.txt"],"comparison":"complete","omitted":0}
    });
    if name == "Rough" {
        row["assigned"] = json!("failed");
        row["latest"]["outcome"] = json!("failed");
        row["blocked"] = json!("Ask for another revision.");
        row["revision"] = Value::Null;
    } else if saved {
        row["alternative"]["chosen"] = json!({"turn":1,"outcome":"done","revision":row["revision"],"at":3});
    }
    row
}

fn surface(
    cx: &mut TestAppContext,
    large: bool,
) -> (Entity<AgentSurface>, &mut VisualTestContext, Receiver<AgentCommand>) {
    let (model, commands) = desk(cx, large);
    let mut threads = vec![json!({"thread":"parent","title":"Compare endings","project":"one","cwd":"/work/Books"})];
    let mut tasks = Vec::new();
    for (position, name) in ["Short", "Long", "Rough"].into_iter().enumerate() {
        let row = version(name, false);
        let mut copy = row["copy"].clone();
        copy["alternative"] = row["alternative"].clone();
        tasks.push(json!({
            "access":"parent","mode":"full-access","id":name,"purpose":name,"group":"endings","turn":1,"position":position,
            "instance":"work","model":"example","state":row["assigned"],"started":1,"ended":2,
            "child":row["child"],"copy":copy,"excerpt":row["excerpt"]
        }));
        threads.push(
            json!({"thread":row["child"]["thread"],"title":name,"project":"one","cwd":copy["copy_path"],
            "parent":{"access":"parent","thread":"parent","turn":1,"group":"endings","task":name}}),
        );
    }
    model.update(cx, |m, _| {
        let list = json!({"event":"threads","threads":threads});
        m.agent
            .handle_event(crate::agent::wire::parse_agent_event(&list).unwrap());
        m.agent
            .handle_intent(AgentIntent::Action(ThreadAction::Open("parent".into())));
        let opened = json!({"reply":"resumed","thread":"parent","cwd":"/work/Books","mode":"full-access",
            "turns":[{"turn":1,"message":"Try three endings","state":"done","answer":"Two are ready.","tasks":tasks}]});
        m.agent
            .handle_event(crate::agent::wire::parse_agent_event(&opened).unwrap());
    });
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 400., false, cx));
    win.simulate_resize(size(px(400.), px(620.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    win.simulate_input("Keep this draft");
    win.run_until_parked();
    (view, win, commands)
}

fn comparison(commands: &Receiver<AgentCommand>) -> (String, VersionsRequest) {
    let mut requests = commands.try_iter().filter_map(|command| match command {
        AgentCommand::Versions { key, request } => Some((key, request)),
        _ => None,
    });
    let (key, request) = requests.next().expect("one comparison");
    assert!(requests.next().is_none());
    assert_eq!((request.thread.as_str(), request.group.as_str()), ("parent", "endings"));
    (key, request)
}

fn result(key: String, saved: bool) -> AgentEvent {
    let versions = ["Short", "Long", "Rough"].map(|name| version(name, saved));
    let page =
        json!({"thread":"parent","group":"endings","review":if saved {"next"} else {"first"},"versions":versions});
    AgentEvent::CopiesChecked {
        key,
        result: Ok(CopyResponse::Versions(serde_json::from_value(page).unwrap())),
    }
}

fn compare(win: &mut VisualTestContext, commands: &Receiver<AgentCommand>) -> String {
    focus_button(win, "Compare versions for endings");
    win.simulate_keystrokes("enter");
    let (key, request) = comparison(commands);
    assert_eq!((request.review, request.selected), (None, None));
    key
}

#[gpui::test]
fn comparing_in_a_narrow_drawer_saves_only_the_chosen_versions_and_keeps_the_draft(cx: &mut TestAppContext) {
    let (view, win, commands) = surface(cx, true);
    let key = compare(win, &commands);
    hear(&view, win, result(key, false));
    assert!(has(win, Role::Dialog, "Compare versions"));
    assert!(has(
        win,
        Role::Group,
        "Short · assignment done\nCheck the last line.\nChanged · book.txt"
    ));
    assert!(!has(win, Role::Button, "Select · Rough"));
    assert!(!has(win, Role::Button, "Save choice"));
    win.simulate_keystrokes("tab space");
    assert!(has(win, Role::Button, "Deselect · Short"));
    focus_button(win, "Select · Long");
    win.simulate_keystrokes("enter");
    assert!(has(win, Role::Button, "Deselect · Long"));
    assert!(
        commands
            .try_iter()
            .all(|c| !matches!(c, AgentCommand::Versions { .. } | AgentCommand::ManageCopies { .. }))
    );
    focus_button(win, "Save choice");
    win.simulate_keystrokes("space");
    let (key, request) = comparison(&commands);
    assert_eq!(request.review.as_deref(), Some("first"));
    assert_eq!(request.selected, Some(vec!["Short".into(), "Long".into()]));
    hear(&view, win, result(key, true));
    assert!(has(
        win,
        Role::Status,
        "Choice saved. The project and all copies are unchanged."
    ));
    assert!(!has(win, Role::Button, "Save choice"));
    for name in ["Short", "Long"] {
        focus_button(win, &format!("Deselect · {name}"));
        win.simulate_keystrokes("enter");
    }
    focus_button(win, "Clear choice");
    win.simulate_keystrokes("enter");
    let (key, request) = comparison(&commands);
    assert_eq!(request.review.as_deref(), Some("next"));
    assert_eq!(request.selected, Some(Vec::new()));
    hear(
        &view,
        win,
        AgentEvent::CopiesChecked {
            key,
            result: Err("The versions changed.".into()),
        },
    );
    assert!(has(win, Role::Alert, "The versions changed."));
    assert!(!has(win, Role::Button, "Clear choice"));
    focus_button(win, "Check again");
    win.simulate_keystrokes("enter");
    let (key, request) = comparison(&commands);
    assert_eq!((request.review, request.selected), (None, None));
    hear(&view, win, result(key, true));
    focus_button(win, "Review removal · Rough");
    win.update(gpui::Window::simulate_next_frame);
    win.run_until_parked();
    let area = view.read_with(win, |v, _| v.project_review_scroll().bounds());
    let button = control_bounds(&view, win, "review-task-copy:Rough").unwrap();
    assert!(button.top() >= area.top() - px(1.) && button.bottom() <= area.bottom() + px(1.));
    win.simulate_keystrokes("enter");
    assert!(
        commands.try_iter().any(|command| matches!(command,
        AgentCommand::ManageCopies { target: ReviewCopies::Task { task }, confirmation: None, .. } if task == "Rough"))
    );
    win.simulate_keystrokes("escape");
    win.update(|w, cx| assert!(view.read(cx).input.focus_handle(cx).is_focused(w)));
    view.read_with(win, |v, cx| {
        assert_eq!(v.model.read(cx).agent.current_draft(), "Keep this draft");
    });
}

#[gpui::test]
fn version_review_distinguishes_an_unchanged_member_of_a_stale_pair_outside_a_goal(cx: &mut TestAppContext) {
    let (view, win, commands) = surface(cx, true);
    let mut reply = result(compare(win, &commands), true);
    let AgentEvent::CopiesChecked {
        result: Ok(CopyResponse::Versions(review)),
        ..
    } = &mut reply
    else {
        panic!()
    };
    assert!(review.goal.is_none());
    review.versions[1].revision = Some("edit-Long-again".into());
    review.versions[1].latest.as_mut().unwrap().turn = 2;
    hear(&view, win, reply);
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    let label = |name: &str| {
        tree.nodes
            .iter()
            .filter(|(_, node)| node.role() == Role::Group)
            .filter_map(|(_, node)| node.label())
            .find(|text| text.starts_with(name))
            .unwrap()
    };
    let short = label("Short · assignment done");
    assert!(
        short.contains("Earlier choice · turn 1 · review the whole set"),
        "{short}"
    );
    assert!(
        !short.contains("changed or is unavailable") && !short.contains("Unselected"),
        "{short}"
    );
    let long = label("Long · assignment done");
    assert!(long.contains("This version changed or is unavailable"), "{long}");
    assert!(has(
        win,
        Role::Status,
        "A chosen version changed or is unavailable. Choose again or clear the choice. Every copy was kept."
    ));
    assert!(has(win, Role::Button, "Select · Short"));
    assert!(has(win, Role::Button, "Select · Long"));
    assert!(!has(win, Role::Button, "Compare changes"));
    focus_button(win, "Select · Short");
    win.simulate_keystrokes("enter");
    assert!(has(win, Role::Button, "Deselect · Short"));
    assert!(has(win, Role::Button, "Save choice"));
}

#[gpui::test]
fn version_review_never_confirms_an_incomplete_or_stale_choice_in_the_drawer(cx: &mut TestAppContext) {
    let (view, win, commands) = surface(cx, false);
    for case in ["extra", "missing", "stale", "partial", "replaced", "earlier"] {
        let key = compare(win, &commands);
        hear(&view, win, result(key, false));
        focus_button(win, "Select · Short");
        win.simulate_keystrokes("enter");
        focus_button(win, "Save choice");
        win.simulate_keystrokes("enter");
        let (key, request) = comparison(&commands);
        assert_eq!(request.selected, Some(vec!["Short".into()]));
        let mut reply = result(key, true);
        let AgentEvent::CopiesChecked {
            result: Ok(CopyResponse::Versions(review)),
            ..
        } = &mut reply
        else {
            panic!()
        };
        if case != "extra" {
            review.versions[1].alternative.chosen = None;
        }
        match case {
            "missing" => review.versions[0].alternative.chosen = None,
            "stale" => review.versions[0].revision = Some("later".into()),
            "partial" => review.versions.truncate(2),
            "replaced" => review.versions[1].task = "different".into(),
            "earlier" => review.versions.iter_mut().for_each(|row| row.alternative.decision = 3),
            _ => {}
        }
        hear(&view, win, reply);
        assert!(
            !has(
                win,
                Role::Status,
                "Choice saved. The project and all copies are unchanged."
            ),
            "{case}"
        );
        assert!(has(win, Role::Button, "Check again"), "{case}");
        assert!(
            crowbar_ui::capture_window_tree(win)
                .unwrap()
                .nodes
                .iter()
                .any(|(_, node)| node.role() == Role::Alert)
        );
        win.simulate_keystrokes("escape");
    }
}

#[gpui::test]
fn a_late_reply_or_lost_connection_cannot_finish_a_new_choice(cx: &mut TestAppContext) {
    let (view, win, commands) = surface(cx, false);
    let first = compare(win, &commands);
    win.simulate_keystrokes("escape");
    let second = compare(win, &commands);
    assert_ne!(first, second);
    hear(&view, win, result(first, true));
    assert!(!has(win, Role::Button, "Deselect · Short"));
    hear(&view, win, result(second, false));
    focus_button(win, "Select · Short");
    win.simulate_keystrokes("enter");
    focus_button(win, "Save choice");
    win.simulate_keystrokes("enter");
    let (key, _) = comparison(&commands);
    hear(&view, win, AgentEvent::Disconnected);
    hear(&view, win, result(key, true));
    assert!(!has(
        win,
        Role::Status,
        "Choice saved. The project and all copies are unchanged."
    ));
    view.read_with(win, |v, cx| {
        let agent = &v.model.read(cx).agent;
        assert!(
            agent
                .render_snapshot()
                .folder_picker
                .is_none_or(|picker| !picker.busy())
        );
        assert_eq!(agent.current_draft(), "Keep this draft");
    });
}
