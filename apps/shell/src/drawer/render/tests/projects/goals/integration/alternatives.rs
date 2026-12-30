use super::*;
use crate::agent::controller::IntegrationChoice;
use crate::drawer::render::tests::focus_button;
use crowbar_protocol::lever::{VersionReview, VersionsRequest};

const NAMES: [&str; 3] = ["Short", "Long", "Rough"];

fn listed(query: &ProjectGoals) -> Value {
    let mut reply = page(query, 1);
    let tasks = NAMES.map(|name| {
        json!({
            "id":name,"group":"maps","thread":"t-1","turn":2,"purpose":name,
            "child":{"thread":name,"turn":1},"copy":format!("copy-{name}"),
            "state":if name=="Rough" {"failed"} else {"done"},
            "version":{"assigned_revision":1,"decision":1}
        })
    });
    reply["status"] = json!({"g-map":{"kind":"review","next":"Review the drafts.","tasks":tasks,
        "version_groups":[{"thread":"t-1","turn":2,"group":"maps"}]}});
    reply
}

fn review(saved: bool) -> VersionReview {
    let versions = NAMES.map(|name| {
        let mut row = json!({
            "task":name,"name":name,"assigned":"done","child":{"thread":name,"turn":1},
            "copy":{"copy_id":format!("copy-{name}"),"copy_path":format!("/work/{name}"),"copy_source":"/work/Books"},
            "alternative":{"project":"one","source_identity":"project","working_identity":name,
                "basis":"common","observed":1,"decision":if saved {2} else {1}},
            "revision":format!("edit-{name}"),
            "latest":{"turn":2,"outcome":"done","reported":["map"],"unattributed":[],"comparison":"complete","omitted":0}
        });
        if name=="Rough" {
            row["assigned"] = json!("failed");
            row["latest"]["outcome"] = json!("failed");
            row["blocked"] = json!("Ask for another pass.");
            row["revision"] = Value::Null;
        } else {
            row["name"] = json!("Ending");
            let turn = if saved || name=="Short" {2} else {1};
            row["alternative"]["chosen"] = json!({"goal_revision":1,"turn":turn,"outcome":"done","revision":row["revision"],"at":5});
            if turn == 1 {
                row["alternative"]["chosen"]["revision"] = json!("earlier-Long");
            }
        }
        row
    });
    serde_json::from_value(json!({
        "thread":"t-1","group":"maps","review":if saved {"saved"} else {"older"},"versions":versions,
        "goal":{"thread":"t-1","goal":"g-map","revision":1,"current_revision":1,"state":"open","text":"Check the map"}
    }))
    .unwrap()
}

fn versions(key: String, review: VersionReview) -> AgentEvent {
    AgentEvent::CopiesChecked {
        key,
        result: Ok(CopyResponse::Versions(Box::new(review))),
    }
}

fn comparison(key: String, decision: u64) -> AgentEvent {
    let review = review(true);
    let sources: Vec<_> = review.versions.iter().take(2).map(|row|json!({
        "copy":row.copy.copy_id,"folder":{"path":row.copy.copy_path,"identity":row.alternative.working_identity},
        "thread":row.task,"task":row.task,"start":"start","revision":"latest",
        "version":{"group":"maps","task":row.task,"decision":decision,"basis":"common","chosen":row.alternative.chosen}
    })).collect();
    let view = json!({"type":"compared","goal":review.goal,"destination":{"path":"/work/Books","identity":"project"},
        "sources":sources,"changes":[],"incomplete":false,"other_acts":0});
    AgentEvent::CopiesChecked {
        key,
        result: Ok(CopyResponse::Integration {
            view: Box::new(serde_json::from_value(view).unwrap()),
            check: None,
        }),
    }
}

fn request(commands: impl Iterator<Item = AgentCommand>) -> (String, VersionsRequest) {
    request_for(commands, "maps")
}

fn request_for(commands: impl Iterator<Item = AgentCommand>, group: &str) -> (String, VersionsRequest) {
    let mut pending = commands.filter_map(|command| match command {
        AgentCommand::Versions { key, request } => Some((key, request)),
        AgentCommand::Integrate { .. } | AgentCommand::ManageCopies { .. } => panic!("expected only versions"),
        _ => None,
    });
    let (key, request) = pending.next().expect("one request");
    assert!(pending.next().is_none());
    assert_eq!((request.thread.as_str(), request.group.as_str()), ("t-1", group));
    (key, request)
}

fn compare() -> Action {
    Action::Compare {
        copies: vec!["copy-Short".into(), "copy-Long".into()],
    }
}

fn activate(win: &mut VisualTestContext, label: &str) {
    focus_button(win, label);
    win.simulate_keystrokes("enter");
    win.run_until_parked();
}

#[gpui::test]
fn goal_alternatives_choose_again_from_the_keyboard_and_cancel_before_preview(cx: &mut TestAppContext) {
    bind(cx);
    for theme in [nullkeel_light(), nullkeel_dark()] {
        let model = drawer_test_model(cx);
        let (tx, commands) = CommandSender::capture_commands();
        model.update(cx, |m, _| {
            m.agent = conversation();
            m.agent_tx = Some(tx);
            let mut catalog = crate::theme_catalog::showing(&theme);
            catalog.active.text_size = crate::drawer::render::tests::text_size(20);
            m.themes = Some(catalog);
        });
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 360., false, cx));
        win.simulate_resize(size(px(360.), px(720.)));
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        win.simulate_input("Keep my draft");
        win.simulate_keystrokes("ctrl-shift-g");
        win.run_until_parked();
        deliver(&view, win, listed(&goals(&commands)));
        assert!(has(win, Role::Link, "Compare versions"));
        assert!(!has(win, Role::Link, "Visit workspace"));
        win.simulate_keystrokes("a");
        let (key, first) = request(commands.try_iter());
        assert_eq!((first.review, first.selected), (None, None));
        deliver_event(&view, win, versions(key, review(false)));
        assert!(has(win, Role::Dialog, "Compare versions"));
        assert!(has(win, Role::Button, "Select · Ending · Copy copy-Short"));
        assert!(!has(win, Role::Button, "Select · Rough"));
        assert!(!has(win, Role::Button, "Compare changes"));
        assert!(!has(win, Role::Button, "Review removal · Ending · Copy copy-Short"));
        let short = |win: &mut VisualTestContext| {
            let tree = crowbar_ui::capture_window_tree(win).unwrap();
            tree.nodes
                .iter()
                .find_map(|(_, node)| {
                    (node.role() == Role::Group)
                        .then(|| node.label())
                        .flatten()
                        .filter(|label| label.contains("Copy copy-Short"))
                        .map(ToString::to_string)
                })
                .unwrap()
        };
        let shown = short(win);
        assert!(shown.contains("Earlier choice · turn 2"), "{shown}");
        assert!(
            !shown.contains("Unselected") && !shown.contains("Selected ·"),
            "{shown}"
        );
        activate(win, "Select · Ending · Copy copy-Short");
        let pending = short(win);
        assert!(pending.contains("Selected · save to keep this choice"), "{pending}");
        activate(win, "Select · Ending · Copy copy-Long");
        let tree = crowbar_ui::capture_window_tree(win).unwrap();
        assert!(tree.nodes.iter().any(|(_, node)| {
            node.role() == Role::Group
                && node.label().is_some_and(|label| {
                    label.contains("Turn 2 · Version edit-Long")
                        && label.contains("Earlier choice · turn 1 · version earlier-Long · goal revision 1")
                })
        }));
        activate(win, "Save choice");
        let (key, saved) = request(commands.try_iter());
        assert_eq!(saved.review.as_deref(), Some("older"));
        assert_eq!(saved.selected, Some(vec!["Short".into(), "Long".into()]));
        deliver_event(&view, win, versions(key, review(true)));
        assert!(has(
            win,
            Role::Status,
            "Choice saved. The project and all copies are unchanged."
        ));
        assert!(!has(win, Role::Button, "Apply selection"));
        assert!(
            commands
                .try_iter()
                .all(|c| !matches!(c, AgentCommand::Integrate { .. }))
        );
        activate(win, "Compare changes");
        let key = expect_request(commands.try_iter(), compare());
        deliver_event(&view, win, comparison(key, 2));
        assert!(has(win, Role::Dialog, "Choose changes"));
        win.simulate_keystrokes("escape");
        win.run_until_parked();
        deliver(&view, win, listed(&goals(&commands)));
        model.read_with(win, |m, _| {
            assert_eq!(m.agent.project().goals().unwrap().current().unwrap().goal, "g-map");
        });
        win.simulate_keystrokes("escape");
        win.run_until_parked();
        win.update(|w, cx| assert!(view.read(cx).input.focus_handle(cx).is_focused(w)));
        model.read_with(win, |m, _| assert_eq!(m.agent.current_draft(), "Keep my draft"));
    }
}

fn commands(effects: Vec<AgentEffect>) -> impl Iterator<Item = AgentCommand> {
    effects.into_iter().filter_map(|effect| match effect {
        AgentEffect::SendLeverCommand(command) => Some(command),
        _ => None,
    })
}

fn open(agent: &mut AgentController) -> String {
    let query = read(act(agent, GoalAction::Open));
    agent.handle_event(parse_agent_event(&listed(&query)).unwrap());
    let panel = agent.project().goals().unwrap();
    let target = GoalTarget::from(panel.current().unwrap());
    let group = &panel.status[&target.id].version_groups[0];
    let open = GoalAction::Copies(target, GoalCopies::versions(group));
    request(commands(act(agent, open))).0
}

fn folder(agent: &mut AgentController, action: FolderAction) -> Vec<AgentEffect> {
    agent.handle_intent(AgentIntent::Action(ThreadAction::WorkFolder(action)))
}

#[test]
fn goal_alternatives_two_groups_on_the_same_turn_need_an_explicit_group() {
    let mut agent = conversation();
    let query = read(act(&mut agent, GoalAction::Open));
    let mut listed = listed(&query);
    listed["status"]["g-map"]["version_groups"]
        .as_array_mut()
        .unwrap()
        .push(json!({"group":"other","thread":"t-1","turn":2}));
    let tasks = listed["status"]["g-map"]["tasks"].as_array_mut().unwrap();
    for name in ["Short", "Long"] {
        tasks.push(json!({
            "id":format!("other-{name}"),"group":"other","thread":"t-1","turn":2,"purpose":name,
            "child":{"thread":format!("other-{name}"),"turn":1},"copy":format!("other-copy-{name}"),
            "state":"done","version":{"assigned_revision":1,"decision":0}
        }));
    }
    agent.handle_event(parse_agent_event(&listed).unwrap());
    let panel = agent.project().goals().unwrap();
    let target = GoalTarget::from(panel.current().unwrap());
    let status = &panel.status[&target.id];
    assert!(status.single_version_group().is_none());
    let groups: Vec<_> = status.version_groups.iter().map(GoalCopies::versions).collect();
    assert_eq!(groups.len(), 2);
    let unknown = GoalCopies::Versions {
        thread: "t-1".into(),
        group: "missing".into(),
    };
    assert!(
        commands(act(&mut agent, GoalAction::Copies(target.clone(), unknown)))
            .next()
            .is_none()
    );
    let effects = act(&mut agent, GoalAction::Copies(target, groups[1].clone()));
    let (_, versions) = request_for(commands(effects), "other");
    assert_eq!((versions.review, versions.selected), (None, None));
}

fn attached_threads() -> Value {
    json!({"event":"threads","threads":[
        {"thread":"t-1","project":"one","conversation":true,"title":"Map","cwd":"/work/Books","turns":2},
        {"thread":"Long","project":"one","title":"Long","cwd":"/work/Long",
            "copy_id":"copy-Long","copy_source":"/work/Books","copy_path":"/work/Long",
            "parent":{"access":"parent","thread":"t-1","turn":2,"group":"maps","task":"Long"}}
    ]})
}

fn revised_child() -> Value {
    json!({"reply":"resumed","thread":"Long","cwd":"/work/Long","project":"one","turns":[
        {"turn":1,"state":"done","message":"Make it longer.","answer":"Done."},
        {"turn":2,"state":"done","message":"Revise that version.","answer":"Revised."}
    ]})
}

fn parent_history(request: u64) -> Value {
    json!({"reply":"history-source","request":request,"source":{"thread":"t-1","cwd":"/work/Books","turns":[
        {"turn":1,"state":"done","message":"Read the map","answer":"Read."},
        {"turn":2,"state":"done","message":ORIGINAL,"answer":"Ready."}
    ]}})
}

#[gpui::test]
fn goal_alternatives_a_group_beyond_the_latest_tasks_is_reachable_from_the_keyboard(cx: &mut TestAppContext) {
    bind(cx);
    let model = drawer_test_model(cx);
    let (tx, commands) = CommandSender::capture_commands();
    model.update(cx, |m, _| {
        m.agent = conversation();
        m.agent_tx = Some(tx);
    });
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 360., false, cx));
    win.simulate_resize(size(px(360.), px(720.)));
    deliver(&view, win, attached_threads());
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    win.simulate_input("Keep my draft");
    win.simulate_keystrokes("ctrl-shift-g");
    win.run_until_parked();
    let mut reply = listed(&goals(&commands));
    let status = &mut reply["status"]["g-map"];
    status["tasks"] = Value::Array(
        (2..=9)
            .map(|i| {
                json!({
                    "id":format!("recent-{i}"),"group":"newer","thread":"t-1","turn":2,"state":"done"
                })
            })
            .collect(),
    );
    status["more_tasks"] = json!(true);
    status["version_groups"] = json!([{"thread":"t-1","turn":2,"group":"maps"}]);
    deliver(&view, win, reply.clone());
    assert!(has(win, Role::Link, "Compare versions"));
    win.simulate_keystrokes("a");
    let mut another_group = reply.clone();
    another_group["status"]["g-map"]["version_groups"] = json!([
        {"thread":"t-1","turn":2,"group":"newer"},
        {"thread":"t-1","turn":2,"group":"maps"}
    ]);
    for (mut reply, focus) in [
        (reply, "Compare versions"),
        (another_group, "Group 2 · Compare versions · Turn 2 · maps"),
    ] {
        let (key, first) = request(commands.try_iter());
        assert_eq!((first.review, first.selected), (None, None));
        deliver_event(&view, win, versions(key, review(true)));
        assert!(has(win, Role::Button, "Compare changes"));
        activate(win, "Open thread · Ending · Copy copy-Long");
        assert!(
            commands
                .try_iter()
                .any(|command| matches!(command, AgentCommand::Select {thread: Some(id)} if id=="Long"))
        );
        deliver(&view, win, revised_child());
        win.simulate_keystrokes("alt-left");
        win.run_until_parked();
        let back = commands
            .try_iter()
            .find_map(|command| match command {
                AgentCommand::OpenHistory { request, link } if link.thread == "t-1" => Some(request),
                _ => None,
            })
            .unwrap();
        deliver(&view, win, parent_history(back));
        reply["request"] = json!(goals(&commands).request);
        deliver(&view, win, reply);
        model.read_with(win, |m, _| assert_eq!(m.agent.current_draft(), "Keep my draft"));
        focus_is(win, focus);
        win.simulate_keystrokes("enter");
        win.run_until_parked();
    }
    request(commands.try_iter());
}

#[test]
fn goal_alternatives_a_hidden_group_prevents_the_single_group_shortcut() {
    let mut agent = conversation();
    let query = read(act(&mut agent, GoalAction::Open));
    let mut reply = listed(&query);
    let status = &mut reply["status"]["g-map"];
    status["more_tasks"] = json!(true);
    status["version_groups"] = json!([{"thread":"t-1","turn":2,"group":"maps"},
        {"thread":"t-1","turn":1,"group":"earlier"}]);
    agent.handle_event(parse_agent_event(&reply).unwrap());
    let panel = agent.project().goals().unwrap();
    let status = &panel.status["g-map"];
    assert!(status.single_version_group().is_none());
    let target = GoalTarget::from(panel.current().unwrap());
    let older = GoalCopies::Versions {
        thread: "t-1".into(),
        group: "earlier".into(),
    };
    let effects = act(&mut agent, GoalAction::Copies(target, older));
    request_for(commands(effects), "earlier");
}

#[test]
fn goal_alternatives_reject_another_goal_or_a_comparison_from_an_earlier_decision() {
    for wrong_goal in [true, false] {
        let mut agent = conversation();
        let key = open(&mut agent);
        let mut saved = review(true);
        if wrong_goal {
            saved.goal.as_mut().unwrap().goal = "g-key".into();
        }
        agent.handle_event(versions(key, saved));
        let choice = FolderAction::Integrate(IntegrationChoice::Chosen("saved".into()));
        let effects = folder(&mut agent, choice);
        if wrong_goal {
            assert!(commands(effects).next().is_none());
        } else {
            let key = expect_request(commands(effects), compare());
            agent.handle_event(comparison(key, 1));
        }
        let picker = agent.render_snapshot().folder_picker.unwrap();
        assert!(picker.error.is_some());
        assert!(picker.integration.view.is_none());
        assert!(picker.versions.unwrap().review.is_none());
    }
}

#[test]
fn goal_alternatives_revisiting_an_attached_copy_returns_to_the_goal_and_its_draft() {
    let mut agent = conversation();
    agent.handle_intent(AgentIntent::DraftChanged("Keep my draft".into()));
    let key = open(&mut agent);
    agent.handle_event(versions(key, review(true)));
    let visit = FolderAction::OpenVersion {
        review: "saved".into(),
        task: "Long".into(),
    };
    assert!(commands(folder(&mut agent, visit.clone())).next().is_none());
    let unavailable = agent.render_snapshot().folder_picker.unwrap();
    assert!(
        unavailable
            .error
            .as_deref()
            .is_some_and(|message| message.contains("thread is unavailable"))
    );
    assert_eq!(unavailable.versions.unwrap().selected, ["Short", "Long"]);
    agent.handle_event(parse_agent_event(&attached_threads()).unwrap());
    let effects = folder(&mut agent, visit);
    assert!(commands(effects).any(|command| matches!(command,AgentCommand::Select {thread:Some(id)} if id=="Long")));
    assert!(agent.render_snapshot().folder_picker.is_none());
    agent.handle_event(parse_agent_event(&revised_child()).unwrap());
    assert!(agent.visiting_activity());
    assert_eq!(agent.current_draft(), "");
    let effects = agent.handle_intent(AgentIntent::Action(ThreadAction::BackFromVisit));
    let request = commands(effects)
        .find_map(|command| match command {
            AgentCommand::OpenHistory { request, link }
                if link.thread == "t-1" && link.project.as_deref() == Some("one") =>
            {
                Some(request)
            }
            _ => None,
        })
        .unwrap();
    let effects = agent.handle_event(parse_agent_event(&parent_history(request)).unwrap());
    let query = commands(effects)
        .find_map(|command| match command {
            AgentCommand::ProjectGoals(query) => Some(query),
            _ => None,
        })
        .unwrap();
    agent.handle_event(parse_agent_event(&listed(&query)).unwrap());
    assert_eq!(agent.project().goals().unwrap().current().unwrap().goal, "g-map");
    assert_eq!(agent.current_draft(), "Keep my draft");
}
