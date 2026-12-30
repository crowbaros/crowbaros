use super::*;
use crate::agent::controller::{GoalAction, GoalTarget};
use crowbar_protocol::lever::{DelegateAccess, LaunchWorkspace, SendDelegate, TurnDelegate};

const BRIEF: &str = "Check the page numbers";

fn targeted() -> AgentController {
    let mut ctrl = restored();
    ctrl.handle_event(rows(true));
    no_replay(&act(&mut ctrl, conversation()));
    no_replay(&ctrl.handle_event(opened()));
    ctrl.handle_intent(AgentIntent::DraftChanged(BRIEF.into()));
    let read = act(&mut ctrl, ThreadAction::Goal(GoalAction::View("g-key".into())));
    no_replay(&read);
    let query = read
        .iter()
        .find_map(|effect| match effect {
            AgentEffect::SendLeverCommand(AgentCommand::ProjectGoals(query)) => Some(query),
            _ => None,
        })
        .unwrap();
    no_replay(
        &ctrl.handle_event(
            crate::agent::wire::parse_agent_event(&serde_json::json!({
                "reply":"project-goals","version":1,"request":query.request,"project":"one","thread":"main","idle":true,
                "goals":[{"goal":"g-key","revision":2,"state":"open","turn":1,"source":"Check the index",
                    "text":"Review a chapter","actor":"agent","change":"add","changed":1}]
            }))
            .unwrap(),
        ),
    );
    let target = GoalTarget::from(ctrl.project().goals().unwrap().current().unwrap());
    let staged = act(&mut ctrl, ThreadAction::Goal(GoalAction::Message(target)));
    no_replay(&staged);
    let draft = archive(&staged);
    assert_eq!(draft.followups["main"], BRIEF);
    let goal = &draft.goals["main"];
    assert_eq!(goal.project, "one");
    assert_eq!((goal.work.goal.as_str(), goal.work.expected_revision), ("g-key", 2));
    assert_eq!(ctrl.render_snapshot().staged_goal.as_ref(), Some(goal));
    ctrl
}

fn submit(ctrl: &mut AgentController) -> DraftArchive {
    let before = ctrl.handle_intent(AgentIntent::Enter);
    no_replay(&before);
    let pending = archive(&before);
    assert_eq!(
        pending.pending.as_ref().unwrap().goal.as_ref(),
        Some(&pending.goals["main"].work)
    );
    let sent = ctrl.handle_event(saved_event(&pending, true));
    assert!(has_command(&sent, |c| matches!(c,
        AgentCommand::Send { conversation: Some(project), thread: Some(thread), expected_mode: Some(mode), goal: Some(work),
            draft_key: Some(key), workspace: Some(place), text, delegate, .. }
        if project == "one" && thread == "main" && mode == "ask-first" && text == BRIEF
        && Some(key.as_str()) == pending.key() && **work == pending.goals["main"].work
        && matches!(&place.workspace, LaunchWorkspace::Root { folder: Some(path) } if path == "/work/Books")
        && match (&pending.pending.as_ref().unwrap().delegate, delegate.as_deref()) {
            (None,None) => true,
            (Some(chosen), Some(SendDelegate::Exact{instance, model, effort, access})) =>
                instance == &chosen.instance && model == &chosen.model && effort == &chosen.effort && *access == chosen.access,
            _ => false
        }
    )));
    pending
}

fn accepted(draft: &DraftArchive) -> AgentEvent {
    AgentEvent::DraftResolved {
        key: draft.key().unwrap().into(),
        thread: Some("main".into()),
    }
}

#[test]
fn a_targeted_send_waits_for_storage_preserves_the_delegate_and_only_clears_the_accepted_text() {
    let mut ctrl = targeted();
    ctrl.handle_intent(AgentIntent::Pick(Run::PickDelegate {
        prefix: BRIEF.into(),
        delegate: TurnDelegate {
            saved: None,
            access: DelegateAccess::FilesOnly,
            instance: "reviewer".into(),
            name: "Reviewer".into(),
            model: "selected".into(),
            effort: "medium".into(),
        },
    }));
    let before = ctrl.handle_intent(AgentIntent::Enter);
    no_replay(&before);
    let failed = archive(&before);
    no_replay(&ctrl.handle_event(saved_event(&failed, false)));
    assert!(!ctrl.state().sending());
    assert_eq!(ctrl.current_draft(), BRIEF);
    let pending = submit(&mut ctrl);
    assert!(pending.pending.as_ref().unwrap().delegate.is_some());
    assert_ne!(pending.key(), failed.key());
    no_replay(&ctrl.handle_event(accepted(&failed)));
    assert!(ctrl.state().sending());
    ctrl.handle_intent(AgentIntent::DraftChanged(format!("{BRIEF}\nKeep this thought")));
    let reply = ctrl.handle_event(accepted(&pending));
    no_replay(&reply);
    let saved = archive(&reply);
    assert!(saved.pending.is_none() && saved.goals.is_empty() && saved.delegates.is_empty());
    assert_eq!(saved.followups["main"], "Keep this thought");
    assert_eq!(ctrl.current_draft(), "Keep this thought");
    assert!(!ctrl.state().sending());
    no_replay(&ctrl.handle_event(accepted(&pending)));
    assert_eq!(ctrl.current_draft(), "Keep this thought");
}

#[test]
fn losing_a_goal_receipt_checks_the_key_after_disconnect_and_restart_without_resending_or_switching() {
    let mut ctrl = targeted();
    let pending = submit(&mut ctrl);
    no_replay(&ctrl.handle_event(AgentEvent::Error {
        code: crate::agent::types::DISCONNECTED.into(),
        request: pending.key().map(str::to_owned),
        message: "Disconnected".into(),
    }));
    no_replay(&ctrl.handle_event(AgentEvent::Disconnected));
    let check = |effects: &[AgentEffect]| {
        no_replay(effects);
        assert!(has_command(
            effects,
            |cmd| matches!(cmd, AgentCommand::ResolveDraft {key} if Some(key.as_str()) == pending.key())
        ));
    };
    check(&ctrl.handle_event(connected(true)));
    let mut ctrl = AgentController::restore(pending.clone(), 101);
    check(&ctrl.handle_event(connected(true)));
    no_replay(&ctrl.handle_event(names()));
    no_replay(&ctrl.handle_event(rows(true)));
    no_replay(&ctrl.handle_intent(AgentIntent::DrawerOpened));
    no_replay(&act(&mut ctrl, ThreadAction::Open("newer".into())));
    ctrl.handle_intent(AgentIntent::DraftChanged("Other draft".into()));
    let effects = ctrl.handle_event(accepted(&pending));
    no_replay(&effects);
    assert!(!has_command(&effects, |cmd| matches!(
        cmd,
        AgentCommand::SelectConversation { .. } | AgentCommand::Select { .. }
    )));
    assert_eq!(ctrl.state().thread(), Some("newer"));
    assert_eq!(ctrl.current_draft(), "Other draft");
    let saved = archive(&effects);
    assert!(saved.pending.is_none() && saved.goals.is_empty());
    assert!(!saved.followups.contains_key("main"));
}

#[test]
fn an_ordinary_refusal_never_settles_an_unanswered_goal_message_in_another_thread() {
    for elsewhere in [false, true] {
        let mut ctrl = targeted();
        act(&mut ctrl, ThreadAction::PickClipboardShare(ClipboardShareMode::Once));
        let pending = archive(&ctrl.handle_intent(AgentIntent::Enter));
        let sending = ctrl.handle_event(saved_event(&pending, true));
        assert!(sending.iter().any(|effect| matches!(effect,
            AgentEffect::SendWithShare { command: AgentCommand::Send {
                draft_key: Some(key), goal: Some(_), .. }, .. } if Some(key.as_str()) == pending.key()
        )));
        no_replay(&act(&mut ctrl, ThreadAction::Open("newer".into())));
        no_replay(
            &ctrl.handle_event(
                crate::agent::wire::parse_agent_event(&serde_json::json!({
                    "reply":"resumed","thread":"newer","cwd":"/work/Books","mode":"ask-first",
                    "turns":[{"turn":1,"message":"Open this","state":"done","answer":"Ready."}]
                }))
                .unwrap(),
            ),
        );
        ctrl.handle_intent(AgentIntent::DraftChanged("Leave the index alone".into()));
        let sent = ctrl.handle_intent(AgentIntent::Enter);
        let id = sent
            .iter()
            .find_map(|effect| match effect {
                AgentEffect::SendLeverCommand(AgentCommand::Send {
                    thread: Some(thread),
                    request: Some(id),
                    draft_key: None,
                    ..
                }) if thread == "newer" => Some(id.clone()),
                _ => None,
            })
            .expect("ordinary message");
        if elsewhere {
            no_replay(&act(&mut ctrl, ThreadAction::Open("loose".into())));
        }
        let refused = ctrl.handle_event(AgentEvent::Error {
            request: Some(id),
            code: "refused".into(),
            message: "Check the folder.".into(),
        });
        assert!(!has_command(&refused, |cmd| matches!(
            cmd,
            AgentCommand::ResolveDraft { .. }
        )));
        assert!(ctrl.state().sends_from(Some("main")));
        assert!(!ctrl.state().sends_from(Some("newer")));
        let settled = archive(&ctrl.handle_event(accepted(&pending)));
        assert!(settled.pending.is_none() && settled.goals.is_empty());
        assert_eq!(settled.followups["newer"], "Leave the index alone");
    }
}

#[test]
fn an_unaccepted_message_keeps_its_target_but_cannot_follow_a_moved_conversation() {
    let mut ctrl = targeted();
    let pending = submit(&mut ctrl);
    no_replay(&ctrl.handle_event(AgentEvent::DraftResolved {
        key: pending.key().unwrap().into(),
        thread: None,
    }));
    assert_eq!(ctrl.current_draft(), BRIEF);
    assert_eq!(
        ctrl.render_snapshot().staged_goal.as_ref(),
        Some(&pending.goals["main"])
    );
    no_replay(&ctrl.handle_event(moved()));
    no_replay(&act(&mut ctrl, ThreadAction::Open("main".into())));
    no_replay(&ctrl.handle_event(opened()));
    no_replay(&ctrl.handle_intent(AgentIntent::Enter));
    assert!(
        ctrl.state()
            .error()
            .is_some_and(|message| message.contains("another project conversation"))
    );
    let saved = archive(&ctrl.handle_intent(AgentIntent::RemoveStagedGoal));
    assert!(saved.goals.is_empty() && saved.pending.is_none());
    assert_eq!(ctrl.current_draft(), BRIEF);
}

#[test]
fn invalid_goal_drafts_and_pending_targets_cannot_be_restored() {
    let pending = submit(&mut targeted());
    for revision in [0, u64::MAX] {
        let mut invalid = pending.clone();
        invalid.goals.get_mut("main").unwrap().work.expected_revision = revision;
        assert!(!invalid.valid());
        invalid.goals.clear();
        assert!(invalid.valid());
        invalid
            .pending
            .as_mut()
            .unwrap()
            .goal
            .as_mut()
            .unwrap()
            .expected_revision = revision;
        assert!(!invalid.valid());
    }
    let mut missing = pending;
    missing.followups.clear();
    assert!(!missing.valid());
}
