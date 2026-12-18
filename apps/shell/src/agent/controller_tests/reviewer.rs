// SPDX-License-Identifier: MIT
use super::*;
use crate::agent::slash::{self, MenuKind, Run};
use crowbar_protocol::lever::{ReviewModel, ReviewStatus, ReviewTarget, SendReviewer, TurnReviewer};

fn sample_review_targets() -> Vec<ReviewTarget> {
    vec![
        ReviewTarget {
            instance: "codex".into(),
            name: "Codex".into(),
            status: ReviewStatus::Available,
            models: vec![ReviewModel {
                id: "gpt-5.4".into(),
                efforts: Some(vec!["low".into(), "high".into()]),
            }],
        },
        ReviewTarget {
            instance: "claude-code".into(),
            name: "Claude Code".into(),
            status: ReviewStatus::DelegationOff,
            models: Vec::new(),
        },
    ]
}

fn resumed_parent() -> super::super::types::ResumedThread {
    super::super::types::ResumedThread {
        suggestion: None,
        parent: None,
        side: None,
        earlier_tasks: Vec::new(),
        thread: "t-parent".into(),
        title: "Parent".into(),
        cwd: "/tmp/work".into(),
        instance: Some("opencode".into()),
        session_instance: Some("opencode".into()),
        harness_name: Some("OpenCode".into()),
        model: Some("anthropic/claude-opus-4-6".into()),
        effort: Some("medium".into()),
        mode: Some("full-access".into()),
        working: false,
        pending_move: None,
        moves: Vec::new(),
        turns: Vec::new(),
    }
}

fn connected_parent_controller() -> AgentController {
    let mut ctrl = AgentController::new(true);
    let _ = ctrl.handle_event(AgentEvent::Connected {
        status: status(true, true),
        resumed: Some(Box::new(resumed_parent())),
        preserved_thread: None,
        resume_error: None,
    });
    ctrl
}

#[test]
fn typing_at_offers_review_targets_beside_file_references_and_ignores_paths_and_emails() {
    assert_eq!(slash::mention("@"), Some(("", "")));
    assert_eq!(slash::mention("check @cod"), Some(("check ", "cod")));
    assert_eq!(slash::mention("@\"/tmp/file.rs\""), None);
    assert_eq!(slash::mention("email user@example.org"), None);
    assert_eq!(slash::mention("@codex done"), None);

    let mut ctrl = connected_parent_controller();

    let effects = ctrl.handle_intent(AgentIntent::DraftChanged("@".into()));
    assert!(effects.iter().any(|e| matches!(
        e,
        AgentEffect::SendLeverCommand(AgentCommand::FetchReviewTargets {
            thread: Some(t),
            cwd: None,
            parent_instance: None,
            parent_mode: None,
        }) if t == "t-parent"
    )));
    let loading_snap = ctrl.render_snapshot();
    let loading_menu = loading_snap.menu.expect("@ menu opens immediately");
    assert_eq!(loading_menu.kind, MenuKind::Targets);
    assert!(loading_menu.items.iter().any(|item| item.id == "target:files"));

    let _ = ctrl.handle_event(AgentEvent::ReviewTargets {
        thread: Some("t-parent".into()),
        targets: sample_review_targets(),
    });
    let snap = ctrl.render_snapshot();
    let menu = snap.menu.expect("@ menu populated");
    assert_eq!(menu.kind, MenuKind::Targets);
    let ids: Vec<&str> = menu.items.iter().map(|i| i.id.as_str()).collect();
    assert!(ids.contains(&"target:codex:gpt-5.4:low"), "{ids:?}");
    assert!(ids.contains(&"target:codex:gpt-5.4:high"), "{ids:?}");
    assert!(ids.contains(&"target:files"), "{ids:?}");
    assert!(ids.contains(&"target-unavailable:claude-code"), "{ids:?}");
    let unavailable = menu
        .items
        .iter()
        .find(|i| i.id == "target-unavailable:claude-code")
        .unwrap();
    assert!(unavailable.refusal.as_deref().is_some_and(|r| r.contains("disabled")));

    let file_row = menu.items.iter().position(|i| i.id == "target:files").unwrap();
    let effects = ctrl.handle_intent(AgentIntent::ClickMenuRow(file_row));
    assert!(effects.contains(&AgentEffect::OpenFileReferencePicker));
    assert_eq!(ctrl.render_snapshot().draft, "");
}

#[test]
fn picking_reviewer_stages_removable_target_keeps_parent_settings_and_sends_with_file_references() {
    let mut ctrl = connected_parent_controller();

    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("Check @\"/tmp/a.rs\" @cod".into()));
    let _ = ctrl.handle_event(AgentEvent::ReviewTargets {
        thread: Some("t-parent".into()),
        targets: sample_review_targets(),
    });
    let menu = ctrl.render_snapshot().menu.unwrap();
    let high_row = menu
        .items
        .iter()
        .position(|i| i.id == "target:codex:gpt-5.4:high")
        .unwrap();

    let _ = ctrl.handle_intent(AgentIntent::ClickMenuRow(high_row));
    let snap = ctrl.render_snapshot();
    assert_eq!(snap.draft, "Check @\"/tmp/a.rs\" ");
    let expected = TurnReviewer {
        instance: "codex".into(),
        name: "Codex".into(),
        model: "gpt-5.4".into(),
        effort: "high".into(),
    };
    assert_eq!(snap.staged_reviewer, Some(expected.clone()));
    assert_eq!(snap.state.active_instance(), Some("opencode"));
    assert_eq!(snap.state.shown_model().as_deref(), Some("anthropic/claude-opus-4-6"));
    assert_eq!(snap.state.shown_effort().as_deref(), Some("medium"));
    assert_eq!(snap.state.shown_mode().as_deref(), Some("full-access"));

    let _ = ctrl.handle_intent(AgentIntent::RemoveStagedReviewer);
    assert_eq!(ctrl.render_snapshot().staged_reviewer, None);

    let _ = ctrl.handle_intent(AgentIntent::Pick(Run::PickReviewer {
        prefix: "Check @\"/tmp/a.rs\" ".into(),
        reviewer: expected.clone(),
    }));
    let send_effects = ctrl.handle_intent(AgentIntent::Enter);
    assert!(
        send_effects.iter().any(|e| matches!(
            e,
            AgentEffect::SendLeverCommand(AgentCommand::Send {
                thread: Some(t),
                text,
                reviewer: Some(SendReviewer::Exact { instance, model, effort }),
                ..
            }) if t == "t-parent"
                && text == "Check @\"/tmp/a.rs\""
                && instance == "codex"
                && model == "gpt-5.4"
                && effort == "high"
        )),
        "{send_effects:?}"
    );

    let _ = ctrl.handle_event(AgentEvent::Error {
        code: crowbar_protocol::lever::ErrorCode::Refused,
        message: "Reviewer unavailable".into(),
        request: None,
    });
    assert_eq!(
        ctrl.render_snapshot().staged_reviewer,
        Some(expected.clone()),
        "refusal keeps the reviewer staged for editing"
    );

    let _ = ctrl.handle_intent(AgentIntent::Enter);
    let _ = ctrl.handle_event(AgentEvent::Sent {
        thread: "t-parent".into(),
        turn: 1,
    });
    assert_eq!(ctrl.render_snapshot().staged_reviewer, None);

    let _ = ctrl.handle_event(AgentEvent::Message {
        thread: "t-parent".into(),
        turn: 1,
        text: "Check @\"/tmp/a.rs\"".into(),
        origin: None,
        images: Vec::new(),
        documents: Vec::new(),
        reviewer: Some(expected.clone()),
    });
    let after = ctrl.render_snapshot();
    assert_eq!(after.state.turns().len(), 1);
    assert_eq!(after.state.turns()[0].message, "Check @\"/tmp/a.rs\"");
    assert_eq!(after.state.turns()[0].reviewer, Some(expected.clone()));
    assert_eq!(expected.label(), "Codex · gpt-5.4 · high");
}
