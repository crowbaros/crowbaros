use super::*;
use crate::agent::{
    controller::{DraftArchive, FolderAction},
    wire::parse_agent_event,
};
use crowbar_protocol::lever::{ForkMessage, ForkPoint, ForkThread};
use serde_json::{Value, json};

fn receive(ctrl: &mut AgentController, value: Value) -> Vec<AgentEffect> {
    ctrl.handle_event(parse_agent_event(&value).unwrap())
}

fn connected() -> AgentEvent {
    AgentEvent::Connected {
        status: status(true, true),
        resumed: None,
        preserved_thread: None,
        resume_error: None,
    }
}

fn with_source() -> AgentController {
    let mut ctrl = AgentController::restore(DraftArchive::default(), 12);
    ctrl.handle_event(connected());
    ctrl.handle_intent(AgentIntent::DrawerOpened);
    receive(
        &mut ctrl,
        json!({"event":"threads","threads":[
            {"thread":"source","title":"Check dates","turns":2,"last_reply":1,"working":true,"cwd":"/work/site","project":"one"},
            {"thread":"other","title":"Another thread"}
        ]}),
    );
    act(&mut ctrl, ThreadAction::Open("source".into()));
    receive(
        &mut ctrl,
        json!({"reply":"resumed","thread":"source","working":true,"cwd":"/work/site","turns":[
            {"turn":1,"message":"Which day?","state":"done","answer":"Monday"},
            {"turn":2,"message":"Check again","state":"working"}
        ]}),
    );
    ctrl.handle_intent(AgentIntent::DraftChanged("Next, format the dates".into()));
    ctrl
}

fn action(message: ForkMessage) -> ThreadAction {
    ThreadAction::Fork {
        thread: "source".into(),
        point: ForkPoint { turn: 1, message },
    }
}

fn request(ctrl: &mut AgentController, message: ForkMessage) -> ForkThread {
    act(ctrl, action(message))
        .into_iter()
        .find_map(|effect| match effect {
            AgentEffect::SendLeverCommand(AgentCommand::Fork(request)) => Some(request),
            _ => None,
        })
        .unwrap()
}

fn receipt(request: &ForkThread) -> Value {
    json!({"reply":"forked","thread":"child","key":request.key,"origin":{"thread":"source","point":request.point}})
}

fn open_fork(ctrl: &mut AgentController) -> Vec<AgentEffect> {
    let fork = request(ctrl, ForkMessage::Reply);
    let effects = receive(ctrl, receipt(&fork));
    receive(
        ctrl,
        json!({"event":"threads","threads":[
            {"thread":"source","title":"Check dates","turns":2,"last_reply":1,"working":true,"cwd":"/work/site","project":"one"},
            {"thread":"child","title":"Fork","turns":1,"last_reply":1,"cwd":"/work/site","project":"one",
             "fork":{"thread":"source","point":fork.point}}
        ]}),
    );
    receive(
        ctrl,
        json!({"reply":"resumed","thread":"child","cwd":"/work/site","turns":[
            {"turn":1,"message":"Which day?","state":"done","answer":"Monday"}
        ]}),
    );
    effects
}

#[test]
fn a_live_source_keeps_its_draft_shares_and_root_while_a_fork_opens_ready_to_write() {
    let mut ctrl = with_source();
    ctrl.handle_intent(AgentIntent::SharesChanged(vec![crate::compositor::ShareAllowance {
        thread: "source".into(),
        kind: "clipboard".into(),
        target: None,
        turn_only: false,
    }]));
    ctrl.handle_intent(AgentIntent::RootState {
        yolo: false,
        until: None,
        allowances: vec!["source".into()],
    });
    assert!(ctrl.state().working() && ctrl.state().thread_has_root_allowance());
    let effects = open_fork(&mut ctrl);
    assert!(has_command(
        &effects,
        |cmd| matches!(cmd,AgentCommand::Select {thread:Some(id)} if id=="child")
    ));
    assert!(effects.contains(&AgentEffect::Focus(FocusTarget::Composer)));
    assert!(effects.contains(&AgentEffect::SetComposerText(String::new())));
    assert!(!has_command(&effects, |cmd| matches!(
        cmd,
        AgentCommand::Send { .. } | AgentCommand::Stop { .. } | AgentCommand::CreateProjectCopy(_)
    )));
    assert_eq!(ctrl.state().thread(), Some("child"));
    assert!(ctrl.current_draft().is_empty());
    assert_eq!(ctrl.draft_for("source"), Some("Next, format the dates"));
    assert!(!ctrl.state().thread_has_root_allowance());
    assert!(!ctrl.state().has_clipboard_allowance("child"));
    assert!(ctrl.state().has_clipboard_allowance("source"));
    ctrl.handle_intent(AgentIntent::DraftChanged("Check only Monday".into()));
    let point = ForkPoint {
        turn: 1,
        message: ForkMessage::Reply,
    };
    act(
        &mut ctrl,
        ThreadAction::OpenOrigin {
            thread: "source".into(),
            point,
        },
    );
    assert_eq!(ctrl.current_draft(), "Next, format the dates");
    assert_eq!(ctrl.draft_for("child"), Some("Check only Monday"));
    assert!(ctrl.state().thread_has_root_allowance());
    let page = receive(
        &mut ctrl,
        json!({"reply":"resumed","thread":"source","turns":[
            {"turn":52,"message":"Continue","state":"done","answer":"Ok"}
        ]}),
    );
    assert!(has_command(
        &page,
        |cmd| matches!(cmd, AgentCommand::EarlierTurns {thread,before:52} if thread=="source")
    ));
    let place = ctrl.render_snapshot().place.unwrap();
    assert_eq!((place.turn, place.message), (1, Some(ForkMessage::Reply)));
}

#[test]
fn reconnection_repeats_the_same_point_and_key_and_a_late_receipt_never_steals_focus() {
    let mut ctrl = with_source();
    let first = request(&mut ctrl, ForkMessage::Message);
    assert_eq!(first.point.unwrap().message, ForkMessage::Message);
    assert!(!has_command(
        &act(&mut ctrl, action(ForkMessage::Reply)),
        |cmd| matches!(cmd, AgentCommand::Fork(_))
    ));
    ctrl.handle_event(AgentEvent::Disconnected);
    let effects = ctrl.handle_event(connected());
    assert!(has_command(
        &effects,
        |cmd| matches!(cmd, AgentCommand::Fork(retry) if retry==&first)
    ));
    act(&mut ctrl, ThreadAction::Open("other".into()));
    receive(&mut ctrl, json!({"reply":"resumed","thread":"other","turns":[]}));
    for _ in 0..2 {
        let effects = receive(&mut ctrl, receipt(&first));
        assert!(!has_command(&effects, |cmd| matches!(cmd, AgentCommand::Select { .. })));
        assert_eq!(ctrl.state().thread(), Some("other"));
    }
    assert!(!ctrl.render_snapshot().forking);
}

#[test]
fn refusal_is_scoped_to_the_request_and_a_new_attempt_gets_a_new_key() {
    let mut ctrl = with_source();
    let first = request(&mut ctrl, ForkMessage::Steer(0));
    receive(
        &mut ctrl,
        json!({"reply":"error","code":"invalid-request","request":"other","message":"Unrelated"}),
    );
    assert!(ctrl.render_snapshot().forking);
    receive(
        &mut ctrl,
        json!({"reply":"error","code":"invalid-request","request":first.key,"message":"Choose a saved message."}),
    );
    assert_eq!(ctrl.state().error(), Some("Choose a saved message."));
    assert_eq!(ctrl.current_draft(), "Next, format the dates");
    assert_ne!(first.key, request(&mut ctrl, ForkMessage::Reply).key);
}

#[test]
fn a_folder_choice_uses_the_saved_project_and_rechecks_before_releasing_the_draft() {
    let mut ctrl = with_source();
    open_fork(&mut ctrl);
    receive(
        &mut ctrl,
        json!({"reply":"projects","projects":[{"id":"one","name":"Site","primary":"/work/site"}]}),
    );
    ctrl.handle_intent(AgentIntent::DraftChanged("Edit a copy".into()));
    let show = act(&mut ctrl, ThreadAction::WorkFolder(FolderAction::Show));
    assert!(has_command(
        &show,
        |cmd| matches!(cmd,AgentCommand::ProjectCopies(q) if q.project=="one" && q.before.is_none())
    ));
    assert!(!has_command(&ctrl.handle_intent(AgentIntent::Enter), |cmd| matches!(
        cmd,
        AgentCommand::Send { .. }
    )));
    receive(
        &mut ctrl,
        json!({"reply":"project-copies","copies":[],"before":"earlier"}),
    );
    let more = act(&mut ctrl, ThreadAction::WorkFolder(FolderAction::More));
    assert!(has_command(
        &more,
        |cmd| matches!(cmd,AgentCommand::ProjectCopies(q) if q.before.as_deref()==Some("earlier"))
    ));
    receive(&mut ctrl, json!({"reply":"project-copies","copies":[]}));
    let make = act(
        &mut ctrl,
        ThreadAction::WorkFolder(FolderAction::Create(crowbar_protocol::lever::CopyStart::Current)),
    );
    let key = make
        .iter()
        .find_map(|effect| match effect {
            AgentEffect::SendLeverCommand(AgentCommand::CreateProjectCopy(c))
                if c.folder.as_deref() == Some("/work/site") =>
            {
                Some(&c.key)
            }
            _ => None,
        })
        .unwrap();
    let made = json!({
        "project":"one","id":"copy-a","key":key,"created_at":1,"start":"current","files":3,"bytes":26,
        "exclusions":[{"reason":"sensitive","count":1,"examples":[".env"]}],
        "source":{"path":"/work/site","identity":"source"},"working":{"path":"/work/copy","identity":"copy"}
    });
    let choose = ctrl.handle_event(AgentEvent::CopyFinished {
        key: key.clone(),
        made: Ok(serde_json::from_value(made).unwrap()),
    });
    assert!(has_command(
        &choose,
        |cmd| matches!(cmd,AgentCommand::ChooseForkCopy(choice) if choice.thread=="child" && choice.copy=="copy-a" && !choice.original)
    ));
    assert!(ctrl.folder_picker_open());
    let done = receive(
        &mut ctrl,
        json!({"reply":"fork-folder","thread":"child","copy":"copy-a","cwd":"/work/copy"}),
    );
    assert!(!ctrl.folder_picker_open());
    assert!(done.contains(&AgentEffect::Focus(FocusTarget::Composer)));
    assert_eq!(ctrl.current_draft(), "Edit a copy");
    assert_eq!(
        ctrl.render_snapshot().fork_left_out.as_deref(),
        Some("Left out 1 item with a sensitive name (.env).")
    );
    assert_eq!(ctrl.state().cwd(), Some("/work/copy"));
    assert_eq!(ctrl.state().threads()[0].cwd, "/work/site");
    act(&mut ctrl, ThreadAction::WorkFolder(FolderAction::Show));
    ctrl.handle_event(AgentEvent::Disconnected);
    assert!(ctrl.render_snapshot().folder_picker.unwrap().error.is_some());
    ctrl.handle_intent(AgentIntent::Dismiss);
    assert!(!ctrl.folder_picker_open());
}

#[test]
fn the_source_draft_survives_a_shell_restart_while_the_fork_is_in_front() {
    let mut ctrl = with_source();
    let text = "Next, format the dates in both files";
    let mut effects = ctrl.handle_intent(AgentIntent::DraftChanged(text.into()));
    assert_eq!(last_saved(&effects).followups["source"], text);
    effects.extend(act(&mut ctrl, action(ForkMessage::Reply)));
    let saved = last_saved(&effects);
    assert!(saved.valid());
    let mut restored = AgentController::restore(saved, 40);
    restored.handle_event(connected());
    restored.handle_intent(AgentIntent::DrawerOpened);
    act(&mut restored, ThreadAction::Open("child".into()));
    receive(&mut restored, json!({"reply":"resumed","thread":"child","turns":[]}));
    assert!(restored.current_draft().is_empty());
    act(&mut restored, ThreadAction::Open("source".into()));
    assert_eq!(restored.current_draft(), text);
}

fn last_saved(effects: &[AgentEffect]) -> DraftArchive {
    let saved = effects
        .iter()
        .rev()
        .find_map(|effect| match effect {
            AgentEffect::SaveDrafts(value) => Some(serde_json::to_vec(value.as_ref()).unwrap()),
            _ => None,
        })
        .unwrap();
    serde_json::from_slice(&saved).unwrap()
}

#[test]
fn a_restart_keeps_a_selected_fork_and_the_message_its_origin_link_opened() {
    let restart = |saved: DraftArchive| {
        let mut ctrl = AgentController::restore(saved, 13);
        ctrl.handle_event(connected());
        ctrl.handle_intent(AgentIntent::DrawerOpened);
        assert!(ctrl.state().list_view());
        ctrl
    };
    let mut ctrl = with_source();
    open_fork(&mut ctrl);
    let restored = restart(last_saved(&act(&mut ctrl, ThreadAction::List)));
    assert_eq!(restored.render_snapshot().selected_thread.as_deref(), Some("child"));

    let mut ctrl = with_source();
    open_fork(&mut ctrl);
    let point = ForkPoint {
        turn: 1,
        message: ForkMessage::Message,
    };
    act(
        &mut ctrl,
        ThreadAction::OpenOrigin {
            thread: "source".into(),
            point,
        },
    );
    receive(
        &mut ctrl,
        json!({"reply":"resumed","thread":"source","working":true,"cwd":"/work/site","turns":[
            {"turn":1,"message":"Which day?","state":"done","answer":"Monday"}
        ]}),
    );
    let mut restored = restart(last_saved(&act(&mut ctrl, ThreadAction::List)));
    assert_eq!(restored.render_snapshot().selected_thread.as_deref(), Some("source"));
    receive(
        &mut restored,
        json!({"event":"threads","threads":[
            {"thread":"source","title":"Check dates","turns":2,"last_reply":1,"cwd":"/work/site","project":"one"}
        ]}),
    );
    act(&mut restored, ThreadAction::Open("source".into()));
    let place = restored.render_snapshot().place.unwrap();
    assert_eq!((place.turn, place.message), (1, Some(ForkMessage::Message)));
}

#[test]
fn a_fork_left_while_its_copy_is_made_still_works_in_it_or_says_why_not() {
    for made in [true, false] {
        let mut ctrl = with_source();
        open_fork(&mut ctrl);
        receive(
            &mut ctrl,
            json!({"reply":"projects","projects":[{"id":"one","name":"Site","primary":"/work/site"}]}),
        );
        ctrl.handle_intent(AgentIntent::DraftChanged("Edit a copy".into()));
        act(&mut ctrl, ThreadAction::WorkFolder(FolderAction::Show));
        receive(&mut ctrl, json!({"reply":"project-copies","copies":[]}));
        let make = act(
            &mut ctrl,
            ThreadAction::WorkFolder(FolderAction::Create(crowbar_protocol::lever::CopyStart::Current)),
        );
        let key = make
            .iter()
            .find_map(|effect| match effect {
                AgentEffect::SendLeverCommand(AgentCommand::CreateProjectCopy(request)) => Some(request.key.clone()),
                _ => None,
            })
            .unwrap();
        let left = act(&mut ctrl, ThreadAction::New);
        assert!(!has_command(&left, |cmd| matches!(
            cmd,
            AgentCommand::CancelProjectCopy(_)
        )));
        assert!(!ctrl.folder_picker_open());
        let copy = json!({
            "project":"one","id":"copy-a","key":key,"created_at":1,"start":"current","files":3,"bytes":26,
            "exclusions":[],
            "source":{"path":"/work/site","identity":"source"},"working":{"path":"/work/copy","identity":"copy"}
        });
        let ended = ctrl.handle_event(AgentEvent::CopyFinished {
            key,
            made: made
                .then(|| serde_json::from_value(copy).unwrap())
                .ok_or_else(|| "There is not enough free space.".into()),
        });
        assert_eq!(
            has_command(
                &ended,
                |cmd| matches!(cmd,AgentCommand::ChooseForkCopy(choice) if choice.thread=="child" && choice.copy=="copy-a")
            ),
            made
        );
        if made {
            let done = receive(
                &mut ctrl,
                json!({"reply":"fork-folder","thread":"child","copy":"copy-a","cwd":"/work/copy"}),
            );
            assert!(!done.contains(&AgentEffect::Focus(FocusTarget::Composer)));
        }
        act(&mut ctrl, ThreadAction::Open("child".into()));
        receive(
            &mut ctrl,
            json!({"reply":"resumed","thread":"child","cwd":if made { "/work/copy" } else { "/work/site" },"turns":[
                {"turn":1,"message":"Which day?","state":"done","answer":"Monday"}
            ]}),
        );
        assert_eq!(ctrl.folder_picker_open(), !made);
        if !made {
            let picker = ctrl.render_snapshot().folder_picker.unwrap();
            assert_eq!(picker.error.as_deref(), Some("There is not enough free space."));
            assert!(!has_command(&ctrl.handle_intent(AgentIntent::Enter), |cmd| matches!(
                cmd,
                AgentCommand::Send { .. }
            )));
        }
        assert_eq!(ctrl.current_draft(), "Edit a copy");
    }
}

#[test]
fn a_fork_in_its_own_copy_still_knows_the_folder_it_was_copied_from() {
    let mut ctrl = with_source();
    let fork = request(&mut ctrl, ForkMessage::Reply);
    receive(&mut ctrl, receipt(&fork));
    receive(
        &mut ctrl,
        json!({"reply":"projects","projects":[{"id":"one","name":"Site","primary":"/work/site"}]}),
    );
    receive(
        &mut ctrl,
        json!({"event":"threads","threads":[
            {"thread":"source","title":"Check dates","turns":2,"last_reply":1,"working":true,"cwd":"/work/site","project":"one"},
            {"thread":"child","title":"Fork","turns":1,"last_reply":1,"cwd":"/work/copies/a","project":"one",
             "copy_id":"copy-a","copy_path":"/work/copies/a","copy_source":"/work/site",
             "fork":{"thread":"source","point":fork.point,"copy":"copy-a"}}
        ]}),
    );
    receive(
        &mut ctrl,
        json!({"reply":"resumed","thread":"child","cwd":"/work/copies/a","turns":[
            {"turn":1,"message":"Which day?","state":"done","answer":"Monday"}
        ]}),
    );
    act(&mut ctrl, ThreadAction::WorkFolder(FolderAction::Show));
    receive(
        &mut ctrl,
        json!({"reply":"project-copies","before":"earlier","copies":[{"copy":{
            "project":"one","id":"copy-b","key":"b","created_at":2,"start":"current","files":1,"bytes":1,"exclusions":[],
            "source":{"path":"/work/site","identity":"source"},"working":{"path":"/work/copies/b","identity":"b"}
        },"source_available":true,"working_available":true}]}),
    );
    let folders = ctrl.render_snapshot().folder_picker.unwrap();
    assert_eq!(folders.source.as_deref(), Some("/work/site"));
    assert_eq!(folders.selected.as_deref(), Some("copy-a"));
    let make = act(
        &mut ctrl,
        ThreadAction::WorkFolder(FolderAction::Create(crowbar_protocol::lever::CopyStart::Current)),
    );
    assert!(has_command(&make, |cmd| matches!(
        cmd,
        AgentCommand::CreateProjectCopy(c) if c.folder.as_deref() == Some("/work/site")
    )));
}

#[test]
fn editing_a_later_message_forks_before_it_and_prefills_the_composer() {
    let mut ctrl = with_source();
    let effects = act(
        &mut ctrl,
        ThreadAction::EditMessage {
            thread: "source".into(),
            point: ForkPoint {
                turn: 2,
                message: ForkMessage::Message,
            },
        },
    );
    let fork = effects
        .into_iter()
        .find_map(|effect| match effect {
            AgentEffect::SendLeverCommand(AgentCommand::Fork(request)) => Some(request),
            _ => None,
        })
        .unwrap();
    assert!(fork.before);
    assert_eq!(
        fork.point,
        Some(ForkPoint {
            turn: 2,
            message: ForkMessage::Message,
        })
    );
    let opened = receive(
        &mut ctrl,
        json!({
            "reply": "forked",
            "thread": "child",
            "key": fork.key,
            "origin": {
                "thread": "source",
                "point": fork.point.unwrap(),
                "before": true,
            }
        }),
    );
    assert_eq!(ctrl.state().thread(), Some("child"));
    assert_eq!(ctrl.current_draft(), "Check again");
    assert_eq!(ctrl.draft_for("source"), Some("Next, format the dates"));
    assert!(opened.contains(&AgentEffect::SetComposerText("Check again".into())));
    assert!(opened.contains(&AgentEffect::Focus(FocusTarget::Composer)));

    let archive = opened
        .iter()
        .rev()
        .find_map(|effect| match effect {
            AgentEffect::SaveDrafts(archive) => Some((**archive).clone()),
            _ => None,
        })
        .unwrap();
    let restored = AgentController::restore(archive, 99);
    assert_eq!(restored.draft_for("source"), Some("Next, format the dates"));
    assert_eq!(restored.draft_for("child"), Some("Check again"));
}

#[test]
fn delayed_edit_fork_receipt_never_overwrites_source_composer_while_busy_and_saves_child_draft() {
    let mut ctrl = with_source();
    let effects = act(
        &mut ctrl,
        ThreadAction::EditMessage {
            thread: "source".into(),
            point: ForkPoint {
                turn: 2,
                message: ForkMessage::Message,
            },
        },
    );
    let fork = effects
        .into_iter()
        .find_map(|effect| match effect {
            AgentEffect::SendLeverCommand(AgentCommand::Fork(request)) => Some(request),
            _ => None,
        })
        .unwrap();
    ctrl.handle_intent(AgentIntent::DraftChanged("Keep typing on source".into()));
    ctrl.handle_intent(AgentIntent::Enter);
    assert!(ctrl.state().sending());
    let late = receive(
        &mut ctrl,
        json!({
            "reply": "forked",
            "thread": "child",
            "key": fork.key,
            "origin": {
                "thread": "source",
                "point": fork.point.unwrap(),
                "before": true,
            }
        }),
    );
    assert_eq!(ctrl.state().thread(), Some("source"));
    assert!(!late.contains(&AgentEffect::SetComposerText("Check again".into())));
    assert_eq!(ctrl.draft_for("child"), Some("Check again"));
}

#[test]
fn editing_the_first_message_starts_a_new_draft_in_the_same_project_and_falls_back_when_unloaded() {
    let mut ctrl = with_source();
    let fallback = act(
        &mut ctrl,
        ThreadAction::EditMessage {
            thread: "source".into(),
            point: ForkPoint {
                turn: 1,
                message: ForkMessage::Message,
            },
        },
    );
    assert_eq!(ctrl.state().thread(), None);
    assert_eq!(ctrl.current_draft(), "Which day?");
    assert_eq!(ctrl.draft_for("source"), Some("Next, format the dates"));
    let archive = fallback
        .iter()
        .rev()
        .find_map(|effect| match effect {
            AgentEffect::SaveDrafts(archive) => Some((**archive).clone()),
            _ => None,
        })
        .unwrap();
    assert_eq!(
        AgentController::restore(archive, 77).draft_for("source"),
        Some("Next, format the dates")
    );

    let mut ctrl = with_source();
    receive(
        &mut ctrl,
        json!({"reply":"projects","projects":[{"id":"one","name":"Site","primary":"/work/site"}]}),
    );
    let effects = act(
        &mut ctrl,
        ThreadAction::EditMessage {
            thread: "source".into(),
            point: ForkPoint {
                turn: 1,
                message: ForkMessage::Message,
            },
        },
    );
    assert!(!has_command(&effects, |cmd| matches!(cmd, AgentCommand::Fork(_))));
    assert_eq!(ctrl.state().thread(), None);
    assert_eq!(ctrl.state().draft_project().map(|p| p.id.as_str()), Some("one"));
    assert_eq!(ctrl.current_draft(), "Which day?");
    assert_eq!(ctrl.draft_for("source"), Some("Next, format the dates"));
    assert!(effects.contains(&AgentEffect::SetComposerText("Which day?".into())));
    assert!(effects.contains(&AgentEffect::Focus(FocusTarget::Composer)));
}

#[test]
fn copying_and_editing_a_truncated_message_reads_the_full_text_across_multibyte_slices() {
    let mut ctrl = with_source();
    let head = "Prefix é";
    let tail = "—suffix";
    let full = format!("{head}{tail}");
    receive(
        &mut ctrl,
        json!({
            "reply": "resumed",
            "thread": "source",
            "cwd": "/work/site",
            "turns": [
                {"turn": 1, "message": "First", "state": "done", "answer": "One"},
                {
                    "turn": 2,
                    "message": head,
                    "state": "done",
                    "answer": "Two",
                    "cut": [{"text": "message", "bytes": full.len()}]
                }
            ]
        }),
    );
    let start_copy = act(
        &mut ctrl,
        ThreadAction::CopyMessage {
            thread: "source".into(),
            point: ForkPoint {
                turn: 2,
                message: ForkMessage::Message,
            },
        },
    );
    assert!(has_command(&start_copy, |cmd| matches!(
        cmd,
        AgentCommand::ReadMessage { thread, turn: 2, offset } if thread == "source" && *offset == head.len() as u64
    )));
    let mid_len = "—".len();
    let mid = receive(
        &mut ctrl,
        json!({
            "reply": "text",
            "thread": "source",
            "turn": 2,
            "text": "message",
            "offset": head.len(),
            "bytes": full.len(),
            "slice": &tail[..mid_len],
        }),
    );
    assert!(has_command(&mid, |cmd| matches!(
        cmd,
        AgentCommand::ReadMessage { thread, turn: 2, offset }
            if thread == "source" && *offset == (head.len() + mid_len) as u64
    )));
    let done = receive(
        &mut ctrl,
        json!({
            "reply": "text",
            "thread": "source",
            "turn": 2,
            "text": "message",
            "offset": head.len() + mid_len,
            "bytes": full.len(),
            "slice": &tail[mid_len..],
        }),
    );
    assert!(done.contains(&AgentEffect::Copy(full.clone())));
    assert_eq!(ctrl.state().turns()[1].message, full);
    assert_eq!(ctrl.state().turns()[1].cut_message, None);

    ctrl.handle_intent(AgentIntent::DraftChanged("Another prompt".into()));
    ctrl.handle_intent(AgentIntent::Enter);
    assert!(ctrl.state().sending());
    let while_busy = act(
        &mut ctrl,
        ThreadAction::CopyMessage {
            thread: "source".into(),
            point: ForkPoint {
                turn: 1,
                message: ForkMessage::Message,
            },
        },
    );
    assert!(while_busy.contains(&AgentEffect::Copy("First".into())));
}

#[test]
fn open_origin_on_the_current_thread_resets_scroll_and_remembers_the_target_message() {
    let mut ctrl = with_source();
    let effects = act(
        &mut ctrl,
        ThreadAction::OpenOrigin {
            thread: "source".into(),
            point: ForkPoint {
                turn: 1,
                message: ForkMessage::Message,
            },
        },
    );
    assert!(effects.contains(&AgentEffect::ResetScroll));
    let place = ctrl.render_snapshot().place.unwrap();
    assert_eq!((place.turn, place.message), (1, Some(ForkMessage::Message)));
}

#[test]
fn a_hidden_project_keeps_its_fork_source_and_existing_quote_target() {
    use crate::agent::QuoteTarget;
    let mut ctrl = with_source();
    open_fork(&mut ctrl);
    receive(
        &mut ctrl,
        json!({"event":"projects","projects":[],"hidden":[{"id":"one","name":"Site","primary":"/work/site"}]}),
    );
    act(&mut ctrl, ThreadAction::WorkFolder(FolderAction::Show));
    let folders = ctrl.render_snapshot().folder_picker.unwrap();
    assert_eq!(folders.source.as_deref(), Some("/work/site"));
    let choices = ctrl.quote_target_options();
    assert_eq!(choices[0].target, QuoteTarget::Thread("child".into()));
    assert!(
        !choices
            .iter()
            .any(|choice| matches!(choice.target, QuoteTarget::NewInProject(_)))
    );
}
