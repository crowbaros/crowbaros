// SPDX-License-Identifier: MIT
use super::*;
use crate::agent::controller::DraftArchive;
use crate::agent::slash::{self, MenuKind, Run};
use crate::agent::types::{Queued, ReviewTargetsKey};
use crowbar_protocol::lever::{QueuedState, ReviewModel, ReviewStatus, ReviewTarget, SendDelegate, TurnDelegate};

fn sample_review_targets() -> Vec<ReviewTarget> {
    vec![
        ReviewTarget {
            capabilities: None,
            instance: "codex".into(),
            name: "Codex".into(),
            detail: None,
            status: ReviewStatus::Available,
            models: vec![ReviewModel {
                id: "gpt-5.4".into(),
                efforts: Some(vec!["low".into(), "high".into()]),
            }],
        },
        ReviewTarget {
            capabilities: None,
            instance: "claude-code".into(),
            name: "Claude Code".into(),
            detail: None,
            status: ReviewStatus::DelegationOff,
            models: Vec::new(),
        },
    ]
}

fn resumed_parent() -> super::super::types::ResumedThread {
    super::super::types::ResumedThread {
        needs_history: false,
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
        switches: Default::default(),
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
fn delegate_search_finds_the_display_name_before_a_partial_match_in_another_name() {
    for status in [ReviewStatus::Available, ReviewStatus::IncompatibleAccess] {
        for reverse in [false, true] {
            let mut ctrl = connected_parent_controller();
            ctrl.handle_intent(AgentIntent::DrawerOpened);
            ctrl.handle_intent(AgentIntent::DraftChanged("Review @cod".into()));
            let mut targets = sample_review_targets();
            targets[1].models = targets[0].models.clone();
            for (n, target) in targets.iter_mut().enumerate() {
                target.status = status;
                target.instance = format!("workspace-{n}");
            }
            if reverse {
                targets.reverse();
            }
            ctrl.handle_event(AgentEvent::ReviewTargets {
                capacity: None,
                key: ctrl.state().review_targets_key(),
                targets,
            });
            let menu = ctrl.menu().unwrap();
            assert!(
                menu.items[0].id.contains("workspace-0"),
                "{status:?} {reverse} {:?}",
                menu.items[0]
            );
        }
    }
}

#[test]
fn same_named_delegates_remain_distinct_in_the_list_and_on_the_unsent_message() {
    for selected in [0, 1] {
        let mut ctrl = connected_parent_controller();
        ctrl.handle_intent(AgentIntent::DrawerOpened);
        ctrl.handle_intent(AgentIntent::DraftChanged("Review @cod".into()));
        let mut target = sample_review_targets().remove(0);
        target.models[0].efforts = Some(vec!["high".into()]);
        let mut other = target.clone();
        other.instance = "work".into();
        ctrl.handle_event(AgentEvent::ReviewTargets {
            capacity: None,
            key: ctrl.state().review_targets_key(),
            targets: vec![target, other],
        });
        let menu = ctrl.menu().unwrap();
        assert_ne!(menu.items[0].label, menu.items[1].label);
        ctrl.handle_intent(AgentIntent::ClickMenuRow(selected));
        let picked = ctrl.render_snapshot().staged_delegate.unwrap();
        assert_eq!(picked.instance, ["codex", "work"][selected]);
        assert!(picked.label().contains(&format!("({})", picked.instance)));
    }
}

#[test]
fn blocked_delegates_give_a_short_reason_and_explain_it_without_changing_access() {
    for (status, hint) in [
        (ReviewStatus::IncompatibleAccess, "Check thread access"),
        (ReviewStatus::NoModels, "No eligible Models"),
        (ReviewStatus::Off, "Switched off"),
        (ReviewStatus::DelegationOff, "Delegation disabled"),
        (ReviewStatus::UnsupportedVersion, "Check its version"),
        (ReviewStatus::UnsupportedSettings, "Check its settings"),
    ] {
        let detail = "Reviews need version 2 or newer.";
        let mut ctrl = connected_parent_controller();
        ctrl.handle_intent(AgentIntent::DrawerOpened);
        ctrl.handle_intent(AgentIntent::DraftChanged("Review @claude".into()));
        let mut targets = sample_review_targets();
        targets[1].status = status;
        let explained = matches!(
            status,
            ReviewStatus::UnsupportedVersion | ReviewStatus::UnsupportedSettings
        );
        targets[1].detail = explained.then(|| detail.into());
        ctrl.handle_event(AgentEvent::ReviewTargets {
            capacity: None,
            key: ctrl.state().review_targets_key(),
            targets,
        });
        let menu = ctrl.menu().unwrap();
        let row = &menu.items[0];
        assert_eq!(row.refusal.as_deref(), Some(hint));
        let slash::Take::Refuse(why) = &row.take else { panic!() };
        assert!(why.contains("Claude Code"));
        assert_eq!(why.contains(detail), explained);
        assert_eq!(row.detail == detail, explained);
        if status == ReviewStatus::IncompatibleAccess {
            assert!(why.contains("mode") && why.contains("folder"));
        }
        let effects = ctrl.handle_intent(AgentIntent::Enter);
        assert!(!has_command(&effects, |_| true), "{effects:?}");
        assert_eq!(ctrl.state().error(), Some(why.as_str()));
        assert_eq!(ctrl.current_draft(), "Review @claude");
        assert!(ctrl.render_snapshot().staged_delegate.is_none());
    }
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
    let expected_key = ctrl.render_snapshot().state.review_targets_key();
    assert!(effects.iter().any(|e| matches!(
        e,
        AgentEffect::SendLeverCommand(AgentCommand::FetchReviewTargets { key })
            if key == &expected_key && key.thread.as_deref() == Some("t-parent")
    )));
    let loading_snap = ctrl.render_snapshot();
    let loading_menu = loading_snap.menu.expect("@ menu opens immediately");
    assert_eq!(loading_menu.kind, MenuKind::Targets);
    assert!(loading_menu.items.iter().any(|item| item.id == "target:files"));

    let _ = ctrl.handle_event(AgentEvent::ReviewTargets {
        capacity: None,
        key: expected_key,
        targets: sample_review_targets(),
    });
    let snap = ctrl.render_snapshot();
    let menu = snap.menu.expect("@ menu populated");
    assert_eq!(menu.kind, MenuKind::Targets);
    let ids: Vec<&str> = menu.items.iter().map(|i| i.id.as_str()).collect();
    assert!(ids.contains(&"target:codex:gpt-5.4:low:read-only"), "{ids:?}");
    assert!(ids.contains(&"target:codex:gpt-5.4:high:read-only"), "{ids:?}");
    assert!(ids.contains(&"target:files"), "{ids:?}");
    assert!(ids.contains(&"target-unavailable:claude-code"), "{ids:?}");
    for row in &menu.items {
        if let slash::Take::Run(Run::PickDelegate { delegate, .. }) = &row.take {
            assert_eq!(row.tag.as_deref(), Some(delegate.effort.as_str()));
        }
    }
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
fn picking_delegate_stages_removable_target_keeps_parent_settings_and_sends_with_file_references() {
    let mut ctrl = connected_parent_controller();

    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("Check @\"/tmp/a.rs\" @cod".into()));
    let key = ctrl.render_snapshot().state.review_targets_key();
    let _ = ctrl.handle_event(AgentEvent::ReviewTargets {
        capacity: None,
        key,
        targets: sample_review_targets(),
    });
    let menu = ctrl.render_snapshot().menu.unwrap();
    let high_row = menu
        .items
        .iter()
        .position(|i| i.id == "target:codex:gpt-5.4:high:read-only")
        .unwrap();

    let _ = ctrl.handle_intent(AgentIntent::ClickMenuRow(high_row));
    let snap = ctrl.render_snapshot();
    assert_eq!(snap.draft, "Check @\"/tmp/a.rs\" ");
    let expected = TurnDelegate {
        access: crowbar_protocol::lever::DelegateAccess::ReadOnly,
        instance: "codex".into(),
        name: "Codex".into(),
        model: "gpt-5.4".into(),
        effort: "high".into(),
    };
    assert_eq!(snap.staged_delegate, Some(expected.clone()));
    assert_eq!(snap.state.active_instance(), Some("opencode"));
    assert_eq!(snap.state.shown_model().as_deref(), Some("anthropic/claude-opus-4-6"));
    assert_eq!(snap.state.shown_effort().as_deref(), Some("medium"));
    assert_eq!(snap.state.shown_mode().as_deref(), Some("full-access"));

    let _ = ctrl.handle_intent(AgentIntent::RemoveStagedDelegate);
    assert_eq!(ctrl.render_snapshot().staged_delegate, None);

    let _ = ctrl.handle_intent(AgentIntent::Pick(Run::PickDelegate {
        prefix: "Check @\"/tmp/a.rs\" ".into(),
        delegate: expected.clone(),
    }));
    let send_effects = ctrl.handle_intent(AgentIntent::Enter);
    assert!(
        send_effects.iter().any(|e| matches!(
            e,
            AgentEffect::SendLeverCommand(AgentCommand::Send {
                thread: Some(t),
                text,
                delegate: Some(SendDelegate::Exact { instance, model, effort, .. }),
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
        message: "Delegate unavailable".into(),
        request: None,
    });
    assert_eq!(
        ctrl.render_snapshot().staged_delegate,
        Some(expected.clone()),
        "refusal keeps the delegate staged for editing"
    );

    let _ = ctrl.handle_intent(AgentIntent::Enter);
    let _ = ctrl.handle_event(AgentEvent::Sent {
        thread: "t-parent".into(),
        turn: 1,
    });
    assert_eq!(ctrl.render_snapshot().staged_delegate, None);

    let _ = ctrl.handle_event(AgentEvent::Message {
        thread: "t-parent".into(),
        turn: 1,
        text: "Check @\"/tmp/a.rs\"".into(),
        origin: None,
        images: Vec::new(),
        documents: Vec::new(),
        delegate: Some(expected.clone()),
    });
    let after = ctrl.render_snapshot();
    assert_eq!(after.state.turns().len(), 1);
    assert_eq!(after.state.turns()[0].message, "Check @\"/tmp/a.rs\"");
    assert_eq!(after.state.turns()[0].delegate, Some(expected.clone()));
    assert_eq!(expected.label(), "Codex · gpt-5.4 · high");
}

#[test]
fn stale_review_targets_reply_is_discarded_after_mode_or_draft_change() {
    let mut ctrl = connected_parent_controller();

    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("@".into()));
    let old_key = ctrl.render_snapshot().state.review_targets_key();
    assert_eq!(old_key.parent_mode.as_deref(), Some("full-access"));

    let _ = ctrl.handle_event(AgentEvent::ModeSet {
        thread: "t-parent".into(),
        mode: "ask-first".into(),
    });
    let new_key = ctrl.render_snapshot().state.review_targets_key();
    assert_ne!(old_key, new_key);

    let _ = ctrl.handle_event(AgentEvent::ReviewTargets {
        capacity: None,
        key: old_key,
        targets: sample_review_targets(),
    });
    assert!(
        !ctrl.render_snapshot().state.review_targets_known(),
        "stale reply for old mode must not populate the new mode's cache"
    );

    let _ = ctrl.handle_event(AgentEvent::ReviewTargets {
        capacity: None,
        key: new_key,
        targets: sample_review_targets(),
    });
    assert!(ctrl.render_snapshot().state.review_targets_known());

    let _ = ctrl.handle_intent(AgentIntent::Pick(Run::New));
    let effects = ctrl.handle_intent(AgentIntent::DraftChanged("@".into()));
    let draft_key = ctrl.render_snapshot().state.review_targets_key();
    assert_eq!(draft_key.thread, None);
    assert!(effects.iter().any(|e| matches!(
        e,
        AgentEffect::SendLeverCommand(AgentCommand::FetchReviewTargets { key }) if key == &draft_key
    )));

    let wrong_folder_key = ReviewTargetsKey {
        cwd: Some("/tmp/other-project".into()),
        ..draft_key.clone()
    };
    let _ = ctrl.handle_event(AgentEvent::ReviewTargets {
        capacity: None,
        key: wrong_folder_key,
        targets: sample_review_targets(),
    });
    assert!(
        !ctrl.render_snapshot().state.review_targets_known(),
        "stale reply for a different draft folder must not poison the current draft"
    );
}

#[test]
fn draft_archive_roundtrips_staged_delegate_and_deleting_thread_clears_it() {
    let mut ctrl = AgentController::restore(DraftArchive::default(), 7);
    let _ = ctrl.handle_event(AgentEvent::Connected {
        status: status(true, true),
        resumed: None,
        preserved_thread: None,
        resume_error: None,
    });
    let _ = ctrl.handle_intent(AgentIntent::Pick(Run::New));

    let expected = TurnDelegate {
        access: crowbar_protocol::lever::DelegateAccess::ReadOnly,
        instance: "codex".into(),
        name: "Codex".into(),
        model: "gpt-5.4".into(),
        effort: "high".into(),
    };
    let effects = ctrl.handle_intent(AgentIntent::Pick(Run::PickDelegate {
        prefix: "Check diff ".into(),
        delegate: expected.clone(),
    }));
    let archive = effects
        .iter()
        .find_map(|e| match e {
            AgentEffect::SaveDrafts(snapshot) => Some(snapshot.as_ref().clone()),
            _ => None,
        })
        .expect("staging a delegate on an unsent draft saves DraftArchive");
    let decoded: DraftArchive = serde_json::from_slice(&serde_json::to_vec(&archive).unwrap()).unwrap();
    assert!(decoded.valid());
    let unsent_id = decoded.active.clone().expect("active unsent draft");
    assert_eq!(decoded.delegates.get(&unsent_id), Some(&expected));

    let mut restored_unsent = AgentController::restore(decoded, 9);
    let _ = restored_unsent.handle_event(AgentEvent::Connected {
        status: status(true, true),
        resumed: None,
        preserved_thread: None,
        resume_error: None,
    });
    assert_eq!(
        restored_unsent.render_snapshot().staged_delegate,
        Some(expected.clone())
    );

    let mut followup_archive = DraftArchive::default();
    followup_archive.followups.insert("t-parent".into(), String::new());
    followup_archive.delegates.insert("t-parent".into(), expected.clone());
    assert!(followup_archive.valid());
    let mut restored = AgentController::restore(followup_archive, 11);
    let _ = restored.handle_event(AgentEvent::Connected {
        status: status(true, true),
        resumed: Some(Box::new(resumed_parent())),
        preserved_thread: None,
        resume_error: None,
    });
    assert_eq!(restored.render_snapshot().staged_delegate, Some(expected.clone()));
    assert!(restored.render_snapshot().draft_threads.contains("t-parent"));

    let delete_effects = restored.handle_event(AgentEvent::Lifecycle {
        thread: "t-parent".into(),
        deleted: true,
        warning: None,
        announced: true,
    });
    let after_delete = delete_effects
        .iter()
        .find_map(|e| match e {
            AgentEffect::SaveDrafts(snapshot) => Some(snapshot.as_ref().clone()),
            _ => None,
        })
        .expect("deleting a thread with a staged delegate updates DraftArchive");
    assert!(
        !after_delete.delegates.contains_key("t-parent"),
        "forget_ended_thread must clear composer.delegates"
    );
    assert!(!restored.render_snapshot().draft_threads.contains("t-parent"));
}

#[test]
fn queued_message_preserves_delegate_in_state() {
    let mut ctrl = connected_parent_controller();
    let expected = TurnDelegate {
        access: crowbar_protocol::lever::DelegateAccess::ReadOnly,
        instance: "codex".into(),
        name: "Codex".into(),
        model: "gpt-5.4".into(),
        effort: "high".into(),
    };
    let _ = ctrl.handle_event(AgentEvent::Message {
        thread: "t-parent".into(),
        turn: 1,
        text: "First turn".into(),
        origin: None,
        images: Vec::new(),
        documents: Vec::new(),
        delegate: None,
    });
    let _ = ctrl.handle_event(AgentEvent::Queued {
        thread: "t-parent".into(),
        turn: 1,
        queued: Queued {
            id: "q-1".into(),
            text: "Follow-up review".into(),
            state: QueuedState::Queued,
            images: Vec::new(),
            documents: Vec::new(),
            delegate: Some(expected.clone()),
        },
    });
    let snap = ctrl.render_snapshot();
    assert_eq!(snap.state.turns().len(), 1);
    assert_eq!(snap.state.turns()[0].queued.len(), 1);
    assert_eq!(snap.state.turns()[0].queued[0].delegate, Some(expected));
}

#[test]
fn instances_update_while_at_menu_is_open_refetches_targets_and_errors_stay_scoped_to_key() {
    let mut ctrl = connected_parent_controller();
    let _ = ctrl.handle_intent(AgentIntent::DrawerOpened);

    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("@".into()));
    let key = ctrl.render_snapshot().state.review_targets_key();
    let _ = ctrl.handle_event(AgentEvent::ReviewTargets {
        capacity: None,
        key: key.clone(),
        targets: sample_review_targets(),
    });
    assert!(ctrl.render_snapshot().state.review_targets_known());

    let snapshot = crowbar_protocol::lever::InstancesSnapshot {
        instances: vec![crate::agent::tests::harness_instance(
            "opencode",
            "opencode",
            "OpenCode Renamed",
        )],
        new_thread: crowbar_protocol::lever::NewThreadStart::default(),
        last_pick: crowbar_protocol::lever::LastPick::default(),
        titles: Default::default(),
        delegation: crowbar_protocol::lever::DelegationSettings::default(),
        project_delegation: Vec::new(),
        settings_path: None,
        settings_error: None,
    };
    let effects = ctrl.handle_event(AgentEvent::Instances(snapshot));
    assert!(
        effects.iter().any(|e| matches!(
            e,
            AgentEffect::SendLeverCommand(AgentCommand::FetchReviewTargets { key: refetched }) if refetched == &key
        )),
        "Instances invalidation while @ menu is open must reset latch and re-fetch targets: {effects:?}"
    );

    for (label, event) in [
        ("Resumed", AgentEvent::Resumed(resumed_parent())),
        ("Recovered", AgentEvent::Recovered(resumed_parent())),
    ] {
        let _ = ctrl.handle_event(AgentEvent::ReviewTargets {
            capacity: None,
            key: key.clone(),
            targets: sample_review_targets(),
        });
        assert!(ctrl.render_snapshot().state.review_targets_known());
        let refetch_effects = ctrl.handle_event(event);
        assert!(
            refetch_effects.iter().any(|e| matches!(
                e,
                AgentEffect::SendLeverCommand(AgentCommand::FetchReviewTargets { key: refetched }) if refetched == &key
            )),
            "{label} while @ menu is open must reset latch and re-fetch targets for the same key: {refetch_effects:?}"
        );
    }

    let stale_key = ReviewTargetsKey {
        thread: Some("t-deleted".into()),
        ..key.clone()
    };
    let _ = ctrl.handle_event(AgentEvent::ReviewTargetsError {
        key: stale_key,
        message: "No such thread".into(),
    });
    assert_eq!(ctrl.render_snapshot().state.thread(), Some("t-parent"));
    assert_eq!(ctrl.render_snapshot().state.error(), None);
    assert_eq!(ctrl.render_snapshot().state.review_targets_error(), None);

    let _ = ctrl.handle_event(AgentEvent::ReviewTargetsError {
        key,
        message: "Could not read targets.".into(),
    });
    let snap = ctrl.render_snapshot();
    assert_eq!(snap.state.thread(), Some("t-parent"));
    assert_eq!(snap.state.error(), None);
    assert_eq!(
        snap.menu.as_ref().and_then(|m| m.note.as_deref()),
        Some("Could not read targets.")
    );
}

#[test]
fn arriving_choices_keep_reference_files_under_the_same_key_and_pointer() {
    for intent in [
        AgentIntent::Enter,
        AgentIntent::TakeMenuRow,
        AgentIntent::ClickMenuRow(0),
    ] {
        let mut ctrl = connected_parent_controller();
        ctrl.handle_intent(AgentIntent::DrawerOpened);
        ctrl.handle_intent(AgentIntent::DraftChanged("Inspect @".into()));
        assert_eq!(ctrl.menu().unwrap().items[0].id, "target:files");
        ctrl.handle_event(AgentEvent::ReviewTargets {
            capacity: None,
            key: ctrl.state().review_targets_key(),
            targets: sample_review_targets(),
        });
        let effects = ctrl.handle_intent(intent);
        assert!(effects.contains(&AgentEffect::OpenFileReferencePicker), "{effects:?}");
        assert_eq!(ctrl.current_draft(), "Inspect ");
        assert!(ctrl.render_snapshot().staged_delegate.is_none());
    }
}

#[test]
fn open_delegate_picker_refreshes_capacity_only_when_a_place_changes() {
    use crowbar_protocol::lever::ReviewCapacity;
    let mut ctrl = connected_parent_controller();
    ctrl.handle_intent(AgentIntent::DrawerOpened);
    ctrl.handle_event(AgentEvent::Message {
        thread: "t-parent".into(),
        turn: 1,
        text: "Review".into(),
        origin: None,
        images: vec![],
        documents: vec![],
        delegate: None,
    });
    ctrl.handle_intent(AgentIntent::DraftChanged("Check @cod".into()));
    let capacity = |active| AgentEvent::ReviewTargets {
        key: ctrl.state().review_targets_key(),
        capacity: Some(ReviewCapacity {
            limit: 3,
            active,
            available: 3 - active,
        }),
        targets: sample_review_targets(),
    };
    let initial = capacity(0);
    let working = capacity(1);
    ctrl.handle_event(initial.clone());
    ctrl.handle_intent(AgentIntent::StepMenu(1));
    for (state, refresh) in [("starting", true), ("working", false), ("done", true)] {
        let effects = ctrl.handle_event(AgentEvent::Task {
            thread: "t-parent".into(),
            task: serde_json::from_value(serde_json::json!({
                "id":"task", "group":"group", "turn":1, "position":0,
                "instance":"codex", "model":"gpt-5.4", "state":state, "started":1,
                "child":{"thread":"child", "turn":1}
            }))
            .unwrap(),
        });
        assert_eq!(
            has_command(&effects, |cmd| matches!(cmd, AgentCommand::FetchReviewTargets { .. })),
            refresh,
            "{state}"
        );
        if refresh {
            ctrl.handle_event(if state == "done" {
                initial.clone()
            } else {
                working.clone()
            });
        }
        let free = if state == "done" { 3 } else { 2 };
        assert!(
            ctrl.menu()
                .unwrap()
                .title
                .unwrap()
                .ends_with(&format!("{free} of 3 free"))
        );
        assert_eq!(ctrl.render_snapshot().highlight, 1);
    }
    ctrl.handle_intent(AgentIntent::Enter);
    assert_eq!(ctrl.render_snapshot().staged_delegate.unwrap().effort, "high");
}

#[test]
fn refreshing_an_open_picker_cannot_change_the_tools_under_the_highlight() {
    use crowbar_protocol::lever::{ReviewCapabilities, ReviewTools};
    let mut ctrl = connected_parent_controller();
    ctrl.handle_intent(AgentIntent::DrawerOpened);
    ctrl.handle_intent(AgentIntent::DraftChanged("Check @cod".into()));
    for tools in [ReviewTools::FilesOnly, ReviewTools::CommandsWithScratch] {
        let mut targets = sample_review_targets();
        targets[0].capabilities = Some(ReviewCapabilities {
            tools,
            file_reads: true,
            project_writes: false,
            session_in_folder: false,
            command_network: false,
            provider_network: true,
            free_hosted: false,
            integrations: vec![],
        });
        ctrl.handle_event(AgentEvent::ReviewTargets {
            key: ctrl.state().review_targets_key(),
            capacity: None,
            targets,
        });
        if tools == ReviewTools::FilesOnly {
            ctrl.handle_intent(AgentIntent::StepMenu(1));
        }
    }
    ctrl.handle_intent(AgentIntent::Enter);
    assert_eq!(ctrl.current_draft(), "Check @cod");
    assert!(ctrl.render_snapshot().staged_delegate.is_none());
    assert!(ctrl.menu().unwrap().items[1].refusal.is_some());
}

#[test]
fn arriving_choices_cannot_exchange_a_delegate_or_its_effort() {
    for withdrawn in [false, true] {
        let mut ctrl = connected_parent_controller();
        ctrl.handle_intent(AgentIntent::DrawerOpened);
        ctrl.handle_intent(AgentIntent::DraftChanged("Check @cod".into()));
        let key = ctrl.state().review_targets_key();
        let mut targets = sample_review_targets();
        ctrl.handle_event(AgentEvent::ReviewTargets {
            capacity: None,
            key: key.clone(),
            targets: targets.clone(),
        });
        let selection = "target:codex:gpt-5.4:high:read-only";
        let at = ctrl
            .menu()
            .unwrap()
            .items
            .iter()
            .position(|i| i.id == selection)
            .unwrap();
        ctrl.handle_intent(AgentIntent::HoverMenuRow(at));
        let choices = targets[0].models[0].efforts.as_mut().unwrap();
        if withdrawn {
            choices.pop();
        } else {
            choices.reverse();
        }
        ctrl.handle_event(AgentEvent::ReviewTargets {
            capacity: None,
            key,
            targets,
        });
        let effects = ctrl.handle_intent(AgentIntent::Enter);
        assert!(!effects.contains(&AgentEffect::OpenFileReferencePicker));
        let snap = ctrl.render_snapshot();
        assert_eq!(
            snap.staged_delegate.as_ref().map(|d| d.effort.as_str()),
            (!withdrawn).then_some("high")
        );
        if withdrawn {
            assert_eq!(snap.draft, "Check @cod");
            let menu = snap.menu.unwrap();
            assert_eq!(menu.items[snap.highlight].id, selection);
            assert!(menu.items[snap.highlight].refusal.is_some());
            ctrl.handle_intent(AgentIntent::StepMenu(-1));
            ctrl.handle_intent(AgentIntent::Enter);
            assert_eq!(ctrl.render_snapshot().staged_delegate.unwrap().effort, "low");
        }
    }
}

#[test]
fn enter_in_an_empty_mention_list_keeps_the_draft_until_escape() {
    for state in ["waiting", "none", "error", "skills"] {
        let mut ctrl = connected_parent_controller();
        ctrl.handle_intent(AgentIntent::DrawerOpened);
        let draft = if state == "skills" { "Use $" } else { "Review @cod" };
        ctrl.handle_intent(AgentIntent::DraftChanged(draft.into()));
        let key = ctrl.state().review_targets_key();
        match state {
            "none" => {
                ctrl.handle_event(AgentEvent::ReviewTargets {
                    capacity: None,
                    key,
                    targets: vec![],
                });
            }
            "error" => {
                ctrl.handle_event(AgentEvent::ReviewTargetsError {
                    key,
                    message: "No response.".into(),
                });
            }
            _ => {}
        }
        assert!(ctrl.menu().unwrap().items.is_empty());
        let enter = ctrl.handle_intent(AgentIntent::Enter);
        assert!(
            !has_command(&enter, |cmd| matches!(cmd, AgentCommand::Send { .. })),
            "{state} {enter:?}"
        );
        assert_eq!(ctrl.current_draft(), draft);
        ctrl.handle_intent(AgentIntent::Dismiss);
        assert!(ctrl.menu().is_none());
        let sent = ctrl.handle_intent(AgentIntent::Enter);
        assert!(
            has_command(
                &sent,
                |cmd| matches!(cmd, AgentCommand::Send { text, delegate: None, .. } if text == draft)
            ),
            "{state} {sent:?}"
        );
    }
}
