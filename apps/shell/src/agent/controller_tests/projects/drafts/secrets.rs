// SPDX-License-Identifier: MIT
use super::*;
use crowbar_protocol::lever::SecretValue;

const SAMPLE: &str = "dummy-for-a-test";
const NAME: &str = "EXAMPLE_KEY";

fn new_draft() -> AgentController {
    let mut ctrl = restored();
    act(&mut ctrl, ThreadAction::NewInProject("one".into()));
    ctrl.handle_event(catalog(ctrl.state().catalog_scope(), AgentEvent::Offer(sample_offer())));
    ctrl
}

fn add(ctrl: &mut AgentController) -> DraftArchive {
    let effects = ctrl.handle_intent(AgentIntent::StageSecrets(
        [(NAME.into(), SecretValue::new(SAMPLE))].into(),
    ));
    let record = archive(&effects);
    assert!(!serde_json::to_string(&record).unwrap().contains(SAMPLE));
    assert!(!format!("{ctrl:?} {effects:?} {:?}", ctrl.render_snapshot()).contains(SAMPLE));
    let labels = ctrl.render_snapshot().staged_secrets;
    assert_eq!(labels.len(), 1);
    assert_eq!(labels[0].name, NAME);
    assert!(!labels[0].missing);
    assert!(ctrl.suggestion().is_none());
    record
}

#[test]
fn a_secret_alone_can_start_a_thread_and_no_value_reaches_the_archive_or_display() {
    for text in ["", "Check the service"] {
        let mut ctrl = new_draft();
        ctrl.handle_intent(AgentIntent::DraftChanged(text.into()));
        let staged = add(&mut ctrl);
        assert_eq!(staged.drafts[0].text, text);
        assert_eq!(staged.secrets[&active(&ctrl)][0].name, NAME);
        let effects = ctrl.handle_intent(AgentIntent::Enter);
        no_replay(&effects);
        let drafts = archive(&effects);
        assert_eq!(drafts.pending.as_ref().unwrap().text, text);
        assert!(!serde_json::to_string(&drafts).unwrap().contains(SAMPLE));
        let send = ctrl.handle_event(saved_event(&drafts, true));
        assert!(has_command(&send, |cmd| matches!(
            cmd, AgentCommand::Send { secrets, text: words, thread: None, .. }
                if words == text && secrets[NAME].as_str() == SAMPLE
        )));
        assert!(!format!("{send:?}").contains(SAMPLE));
        let done = archive(&ctrl.handle_event(AgentEvent::Sent {
            thread: "t-1".into(),
            turn: 1,
        }));
        assert!(done.secrets.is_empty());
        assert!(ctrl.render_snapshot().staged_secrets.is_empty());
    }
}

#[test]
fn restart_and_undo_restore_the_name_but_require_a_new_value() {
    for undo in [false, true] {
        let mut ctrl = new_draft();
        let staged = add(&mut ctrl);
        if undo {
            let key = active(&ctrl);
            act(&mut ctrl, ThreadAction::DiscardDraft(key));
            act(&mut ctrl, ThreadAction::UndoOrganization);
            let id = ctrl.render_snapshot().unsent_threads[0].id.clone();
            act(&mut ctrl, ThreadAction::OpenDraft(id));
            ctrl.handle_event(catalog(ctrl.state().catalog_scope(), AgentEvent::Offer(sample_offer())));
        } else {
            ctrl = AgentController::restore(staged, 17);
            ctrl.handle_event(connected(true));
            ctrl.handle_event(AgentEvent::Projects(vec![], vec![saved("one", "/work/Books")], None));
            ctrl.handle_intent(AgentIntent::DrawerOpened);
            ctrl.handle_event(catalog(ctrl.state().catalog_scope(), AgentEvent::Offer(sample_offer())));
        }
        assert!(ctrl.render_snapshot().staged_secrets[0].missing);
        assert!(ctrl.render_snapshot().send_blocker().is_some());
        no_replay(&ctrl.handle_intent(AgentIntent::Enter));
        assert!(!ctrl.state().sending());
        let restored = add(&mut ctrl);
        assert_eq!(restored.secrets[&active(&ctrl)].len(), 1);
        assert_eq!(ctrl.render_snapshot().send_blocker(), None);
        let pending = archive(&ctrl.handle_intent(AgentIntent::Enter));
        assert!(has_command(
            &ctrl.handle_event(saved_event(&pending, true)),
            |cmd| matches!(cmd, AgentCommand::Send {secrets,..} if secrets[NAME].as_str()==SAMPLE)
        ));
    }
}

#[test]
fn removal_or_stop_before_the_first_save_prevents_a_delayed_send() {
    for remove in [
        AgentIntent::ClearAttachments,
        AgentIntent::RemoveStagedSecret(1),
        AgentIntent::StopAllFromMark,
        AgentIntent::StopAllFromCompositor,
    ] {
        let mut ctrl = new_draft();
        add(&mut ctrl);
        let sending = archive(&ctrl.handle_intent(AgentIntent::Enter));
        ctrl.handle_intent(remove);
        assert!(!ctrl.state().sending());
        assert!(ctrl.render_snapshot().staged_secrets.iter().all(|s| s.missing));
        no_replay(&ctrl.handle_event(saved_event(&sending, true)));
        no_replay(&ctrl.handle_intent(AgentIntent::Enter));
    }
}

#[test]
fn a_private_chip_is_bound_to_one_draft_and_a_second_choice_survives_acknowledgement() {
    let mut ctrl = new_draft();
    add(&mut ctrl);
    let original = active(&ctrl);
    act(&mut ctrl, ThreadAction::New);
    assert!(ctrl.render_snapshot().staged_secrets.is_empty());
    act(&mut ctrl, ThreadAction::OpenDraft(original));
    ctrl.handle_event(catalog(ctrl.state().catalog_scope(), AgentEvent::Offer(sample_offer())));
    assert!(!ctrl.render_snapshot().staged_secrets[0].missing);
    assert_eq!(ctrl.render_snapshot().send_blocker(), None);
    let pending = archive(&ctrl.handle_intent(AgentIntent::Enter));
    ctrl.handle_event(saved_event(&pending, true));
    ctrl.handle_intent(AgentIntent::StageSecrets(
        [("Next".into(), SecretValue::new("another-example"))].into(),
    ));
    let sent = archive(&ctrl.handle_event(AgentEvent::Sent {
        thread: "t-1".into(),
        turn: 1,
    }));
    assert_eq!(sent.secrets["t-1"].len(), 1);
    assert_eq!(sent.secrets["t-1"][0].name, "Next");
    assert!(!ctrl.render_snapshot().staged_secrets[0].missing);
}

#[test]
fn inline_secret_refusal_keeps_a_new_leading_command_and_never_sends_the_value_alone() {
    let mut ctrl = new_draft();
    ctrl.handle_event(catalog(
        ctrl.state().catalog_scope(),
        AgentEvent::Commands {
            thread: None,
            instance: Some("opencode".into()),
            commands: vec![CommandInfo {
                name: "review".into(),
                ..Default::default()
            }],
            known: true,
        },
    ));
    ctrl.handle_intent(AgentIntent::StageSecrets(
        [(NAME.into(), SecretValue::new("review"))].into(),
    ));
    let draft = "/rev before lunch";
    let caret = Some("/rev".len());
    ctrl.handle_intent(AgentIntent::DraftAt {
        text: draft.into(),
        caret,
    });
    assert_eq!(ctrl.menu().unwrap().items[0].id, "command:review");
    assert_eq!(ctrl.staged_secrets().len(), 1);
    let refused = ctrl.handle_intent(AgentIntent::TakeMenuRow);
    no_replay(&refused);
    assert_eq!(ctrl.current_draft(), draft);
    assert_eq!(ctrl.draft_caret(), caret);
    assert_eq!(ctrl.menu().unwrap().items[0].id, "command:review");
    let pending = archive(&ctrl.handle_intent(AgentIntent::Enter));
    assert_eq!(pending.pending.as_ref().unwrap().text, draft);
    let send = ctrl.handle_event(saved_event(&pending, true));
    assert!(has_command(&send, |cmd| matches!(
        cmd, AgentCommand::Send { text, secrets, .. } if text == draft && secrets.is_empty()
    )));
    ctrl.handle_event(AgentEvent::Sent {
        thread: "t-1".into(),
        turn: 1,
    });
    assert_eq!(ctrl.staged_secrets().len(), 1);
    assert!(!ctrl.staged_secrets()[0].missing);
}

#[test]
fn the_secret_command_opens_a_private_form_without_sending_a_message() {
    let mut ctrl = new_draft();
    ctrl.handle_intent(AgentIntent::DraftChanged("/secret".into()));
    let effects = ctrl.handle_intent(AgentIntent::Enter);
    assert!(effects.contains(&AgentEffect::OpenSecretForm));
    assert_eq!(ctrl.current_draft(), "");
    no_replay(&effects);
}

#[test]
fn a_late_stop_confirmation_keeps_a_value_staged_after_the_stop() {
    let mut ctrl = restored();
    act(&mut ctrl, ThreadAction::Open("t-1".into()));
    let running = crate::agent::wire::parse_agent_event(&serde_json::json!({
        "reply":"resumed","thread":"t-1","title":"Chapter","working":true,
        "turns":[{"turn":1,"message":"Keep working","state":"working"}]
    }))
    .unwrap();
    ctrl.handle_event(running);
    let stop = ctrl.handle_intent(AgentIntent::StopTurn);
    assert!(has_command(
        &stop,
        |cmd| matches!(cmd, AgentCommand::Stop { thread, .. } if thread == "t-1")
    ));
    add(&mut ctrl);
    ctrl.handle_event(AgentEvent::Stopped {
        thread: "t-1".into(),
        turn: 1,
    });
    assert!(!ctrl.render_snapshot().staged_secrets[0].missing);
}

#[test]
fn stopping_archiving_or_deleting_one_thread_clears_just_its_values() {
    for end in ["stop", "archive", "delete"] {
        let mut ctrl = restored();
        let open = |ctrl: &mut AgentController, id: &str| {
            no_replay(&act(ctrl, ThreadAction::Open(id.into())));
            let AgentEvent::Resumed(mut row) = resumed() else {
                unreachable!()
            };
            row.thread = id.into();
            no_replay(&ctrl.handle_event(AgentEvent::Resumed(row)));
        };
        open(&mut ctrl, "t-1");
        let first = add(&mut ctrl);
        assert_eq!(first.followups["t-1"], "");
        open(&mut ctrl, "t-2");
        assert!(ctrl.render_snapshot().staged_secrets.is_empty());
        let both = add(&mut ctrl);
        assert_eq!(both.secrets.len(), 2);
        let effects = ctrl.handle_event(if end == "stop" {
            AgentEvent::Stopped {
                thread: "t-1".into(),
                turn: 1,
            }
        } else {
            AgentEvent::Lifecycle {
                thread: "t-1".into(),
                deleted: end == "delete",
                warning: None,
                announced: true,
            }
        });
        no_replay(&effects);
        assert!(!ctrl.render_snapshot().staged_secrets[0].missing);
        if end == "delete" {
            let after = archive(&effects);
            assert!(!after.secrets.contains_key("t-1"));
            assert!(!after.followups.contains_key("t-1"));
        } else {
            if end == "archive" {
                ctrl.handle_event(
                    crate::agent::wire::agent_event_of_event(crowbar_protocol::lever::Event::Archived {
                        thread: "t-1".into(),
                        archived: false,
                    })
                    .unwrap(),
                );
            }
            open(&mut ctrl, "t-1");
            assert!(ctrl.render_snapshot().staged_secrets[0].missing);
            no_replay(&ctrl.handle_intent(AgentIntent::Enter));
        }
    }
}

#[test]
fn archiving_a_project_drops_its_unsent_value_before_restore() {
    let mut ctrl = new_draft();
    add(&mut ctrl);
    let project = saved("one", "/work/Books");
    let mut hidden = project.clone();
    hidden.archive = Some("a1".into());
    no_replay(&ctrl.handle_event(AgentEvent::Projects(vec![hidden], vec![], None)));
    no_replay(&ctrl.handle_event(AgentEvent::Projects(vec![], vec![project], None)));
    assert!(ctrl.render_snapshot().staged_secrets[0].missing);
    no_replay(&ctrl.handle_intent(AgentIntent::Enter));
}

#[test]
fn invalid_names_values_and_duplicates_do_not_replace_a_ready_chip_or_reach_storage() {
    let mut ctrl = new_draft();
    let draft = add(&mut ctrl);
    for (name, value) in [
        ("", "dummy"),
        ("bad\nname", "dummy"),
        ("Example", ""),
        (NAME, "replacement"),
        (SAMPLE, "replacement"),
        ("New", "two\nlines"),
        ("New", "New"),
        (&format!("ghp_{}", "a".repeat(36)), "dummy"),
    ] {
        let values = [(name.to_owned(), SecretValue::new(value))].into();
        assert!(ctrl.check_secrets(&values).is_err());
        let effects = ctrl.handle_intent(AgentIntent::StageSecrets(values));
        assert!(!effects.iter().any(|e| matches!(e, AgentEffect::SaveDrafts(_))));
        assert!(!format!("{effects:?}").contains(SAMPLE));
        assert_eq!(ctrl.render_snapshot().staged_secrets.len(), 1);
    }
    let mut duplicate = draft.clone();
    let labels = duplicate.secrets.get_mut(&active(&ctrl)).unwrap();
    labels.push(labels[0].clone());
    assert!(!duplicate.valid());
    let mut orphan = draft;
    orphan.last_secret = 0;
    assert!(!orphan.valid());
    let sending = archive(&ctrl.handle_intent(AgentIntent::Enter));
    let send = ctrl.handle_event(saved_event(&sending, true));
    assert!(has_command(&send, |cmd| matches!(
        cmd, AgentCommand::Send {secrets, ..} if secrets[NAME].as_str() == SAMPLE
    )));
}

#[test]
fn a_failed_draft_write_never_sends_the_value_and_the_person_can_still_remove_it() {
    let mut ctrl = new_draft();
    add(&mut ctrl);
    let sending = archive(&ctrl.handle_intent(AgentIntent::Enter));
    let refused = ctrl.handle_event(saved_event(&sending, false));
    no_replay(&refused);
    assert!(!format!("{refused:?}").contains(SAMPLE));
    assert!(!ctrl.state().sending());
    let id = ctrl.render_snapshot().staged_secrets[0].id;
    let removed = archive(&ctrl.handle_intent(AgentIntent::RemoveStagedSecret(id)));
    assert!(removed.secrets.is_empty());
    no_replay(&ctrl.handle_event(saved_event(&sending, true)));
}

#[test]
fn choosing_private_saves_only_the_public_lines_before_and_during_dispatch() {
    let mut ctrl = new_draft();
    let key = format!("ghp_{}", "b".repeat(36));
    let words = format!("Check the service\nSERVICE_KEY={key}\nLeave the other settings.");
    let offer = crate::agent::private_paste::PrivatePaste::check(SecretValue::new(words)).unwrap();
    let (public, values) = offer.private(&[]).unwrap();
    assert_eq!(
        public,
        "Check the service\nSERVICE_KEY=[private]\nLeave the other settings."
    );
    let before = archive(&ctrl.handle_intent(AgentIntent::DraftChanged(public.clone())));
    let staged = archive(&ctrl.handle_intent(AgentIntent::StageSecrets(values)));
    let pending = archive(&ctrl.handle_intent(AgentIntent::Enter));
    for draft in [before, staged, pending.clone()] {
        assert_eq!(draft.drafts[0].text, public);
        assert!(!serde_json::to_string(&draft).unwrap().contains(&key));
    }
    let send = ctrl.handle_event(saved_event(&pending, true));
    assert!(has_command(&send, |cmd| matches!(
        cmd, AgentCommand::Send { text, secrets, .. } if text == &public && secrets["SERVICE_KEY"].as_str() == key
    )));
    assert!(!format!("{send:?}").contains(&key));
    let after = archive(&ctrl.handle_event(AgentEvent::Sent {
        thread: "t-1".into(),
        turn: 1,
    }));
    assert!(after.secrets.is_empty());
    assert!(!serde_json::to_string(&after).unwrap().contains(&key));
}

#[test]
fn a_late_first_message_receipt_cannot_replace_a_fresh_value_with_a_missing_copy() {
    let mut ctrl = new_draft();
    ctrl.handle_intent(AgentIntent::DraftChanged("First message".into()));
    let draft = archive(&ctrl.handle_intent(AgentIntent::Enter));
    ctrl.handle_event(saved_event(&draft, true));
    let edited = add(&mut ctrl);
    let mut ctrl = AgentController::restore(edited, 21);
    ctrl.handle_intent(AgentIntent::DrawerOpened);
    ctrl.handle_event(connected(true));
    act(&mut ctrl, ThreadAction::Open("t-1".into()));
    ctrl.handle_event(resumed());
    let thread = add(&mut ctrl);
    let settled = ctrl.handle_event(AgentEvent::DraftResolved {
        key: draft.key().unwrap().to_owned(),
        thread: Some("t-1".into()),
    });
    no_replay(&settled);
    let record = archive(&settled);
    assert_eq!(record.secrets["t-1"], thread.secrets["t-1"]);
    assert_eq!(ctrl.render_snapshot().staged_secrets.len(), 1);
    assert!(!ctrl.render_snapshot().staged_secrets[0].missing);
}

#[test]
fn private_draft_guards_edits_and_quotes_before_saving_them() {
    let mut ctrl = new_draft();
    ctrl.handle_intent(AgentIntent::DraftChanged("Check".into()));
    add(&mut ctrl);
    let owner = active(&ctrl);
    ctrl.handle_intent(quote(owner.clone(), "Read this"));
    let id = ctrl.render_snapshot().staged_quotes[0].id;
    for intent in [
        AgentIntent::DraftChanged(format!("Check {SAMPLE}")),
        AgentIntent::DraftAt {
            text: format!("Check {SAMPLE}"),
            caret: Some(5),
        },
        quote(owner.clone(), SAMPLE),
        AgentIntent::UpdateQuote {
            id,
            comment: SAMPLE.into(),
        },
        AgentIntent::RemoveQuote {
            id,
            comment: Some(SAMPLE.into()),
        },
    ] {
        let effects = ctrl.handle_intent(intent);
        for effect in &effects {
            if let AgentEffect::SaveDrafts(drafts) = effect {
                assert!(!serde_json::to_string(drafts).unwrap().contains(SAMPLE));
            }
        }
        assert!(!format!("{ctrl:?} {effects:?} {:?}", ctrl.render_snapshot()).contains(SAMPLE));
        assert_eq!(ctrl.current_draft(), "Check");
    }
    let clean = archive(&ctrl.handle_intent(AgentIntent::DraftChanged("Check again".into())));
    assert!(!serde_json::to_string(&clean).unwrap().contains(SAMPLE));
}

#[test]
fn private_draft_refuses_a_value_already_public_in_a_quote() {
    for in_comment in [false, true] {
        let mut ctrl = new_draft();
        let mut draft = quote(active(&ctrl), if in_comment { SAMPLE } else { "Read this" });
        if !in_comment && let AgentIntent::AddQuote(input) = &mut draft {
            input.markdown = format!("**{SAMPLE}**");
        }
        ctrl.handle_intent(draft);
        assert_eq!(ctrl.render_snapshot().staged_quotes.len(), 1);
        assert!(
            ctrl.check_secrets(&[(NAME.into(), SecretValue::new(SAMPLE))].into())
                .is_err()
        );
    }
}

fn attach_example_word(ctrl: &mut AgentController) {
    ctrl.handle_intent(AgentIntent::StageSecrets(
        [("Service".into(), SecretValue::new("staging"))].into(),
    ));
    let labels = ctrl.staged_secrets();
    assert_eq!(labels.len(), 1);
    assert!(!labels[0].missing);
}

#[test]
fn private_draft_switch_preserves_each_threads_own_followup_in_the_archive() {
    let open = |ctrl: &mut AgentController, id: &str| {
        no_replay(&act(ctrl, ThreadAction::Open(id.into())));
        let AgentEvent::Resumed(mut row) = resumed() else {
            unreachable!()
        };
        row.thread = id.into();
        no_replay(&ctrl.handle_event(AgentEvent::Resumed(row)));
    };
    let original = "Compare staging with production";
    for previous in ["", "Use the attached password"] {
        let mut ctrl = restored();
        open(&mut ctrl, "t-2");
        ctrl.handle_intent(AgentIntent::DraftChanged(original.into()));
        open(&mut ctrl, "t-1");
        ctrl.handle_intent(AgentIntent::DraftChanged(previous.into()));
        attach_example_word(&mut ctrl);
        open(&mut ctrl, "t-2");
        assert_eq!(ctrl.current_draft(), original);
        assert_eq!(ctrl.draft_for("t-2"), Some(original));
        assert!(ctrl.staged_secrets().is_empty());
        let saved = add(&mut ctrl);
        assert_eq!(saved.followups["t-2"], original);
        assert_eq!(saved.followups["t-1"], previous);
        open(&mut ctrl, "t-1");
        assert_eq!(ctrl.current_draft(), previous);
        assert_eq!(ctrl.staged_secrets()[0].name, "Service");
        assert!(!ctrl.staged_secrets()[0].missing);
    }
}

#[test]
fn private_draft_switch_to_an_unsent_message_preserves_the_words_and_owner() {
    let mut ctrl = new_draft();
    let original = "Check the staging site";
    ctrl.handle_intent(AgentIntent::DraftChanged(original.into()));
    let other = active(&ctrl);
    act(&mut ctrl, ThreadAction::New);
    ctrl.handle_intent(AgentIntent::DraftChanged("My separate draft".into()));
    attach_example_word(&mut ctrl);
    let owner = active(&ctrl);
    let opened = act(&mut ctrl, ThreadAction::OpenDraft(other.clone()));
    no_replay(&opened);
    assert_eq!(active(&ctrl), other);
    assert_eq!(ctrl.current_draft(), original);
    assert!(ctrl.staged_secrets().is_empty());
    let saved = archive(&opened);
    assert!(
        saved
            .drafts
            .iter()
            .any(|draft| draft.id == other && draft.text == original)
    );
    assert!(
        saved
            .drafts
            .iter()
            .any(|draft| draft.id == owner && draft.text == "My separate draft")
    );
    assert!(saved.secrets.contains_key(&owner));
    assert!(!saved.secrets.contains_key(&other));
}

#[test]
fn private_draft_launcher_uses_only_the_chosen_prompt_even_when_one_word_matches() {
    for send in [false, true] {
        let mut ctrl = new_draft();
        ctrl.handle_intent(AgentIntent::DraftChanged("Keep these notes here".into()));
        attach_example_word(&mut ctrl);
        let owner = active(&ctrl);
        let prompt = "Explain staging";
        let effects = act(
            &mut ctrl,
            ThreadAction::LauncherPrompt {
                text: prompt.into(),
                send,
            },
        );
        assert_ne!(active(&ctrl), owner);
        assert_eq!(ctrl.current_draft(), prompt);
        assert!(ctrl.staged_secrets().is_empty());
        assert_eq!(ctrl.draft_for(&owner), Some("Keep these notes here"));
        let saved = archive(&effects);
        let next = ctrl.handle_event(saved_event(&saved, true));
        if send {
            assert!(has_command(&next, |cmd| matches!(cmd,
                AgentCommand::Send { text, secrets, .. } if text == prompt && secrets.is_empty()
            )));
        } else {
            no_replay(&next);
        }
    }
}

fn conflicting_metadata(owner: String, field: &str) -> AgentIntent {
    if field == "quote" {
        let mut intent = quote(owner, "See figure");
        let AgentIntent::AddQuote(input) = &mut intent else {
            unreachable!()
        };
        input.images[0].label = Some(format!("{SAMPLE}.png"));
        return intent;
    }
    let mut intent = attachment(owner, "notes.txt");
    let AgentIntent::StageAttachments { images, documents, .. } = &mut intent else {
        unreachable!()
    };
    match field {
        "image" => images[0].label = Some(format!("{SAMPLE}.png")),
        "source" => images[0].source_path = Some(format!("/work/{SAMPLE}/figure.png")),
        "document" => documents[0].name = format!("{SAMPLE}.txt"),
        "path" => documents[0].path = format!("/work/{SAMPLE}/notes.txt"),
        "canonical" => documents[0].canonical_path = format!("/work/{SAMPLE}/notes.txt"),
        _ => unreachable!(),
    }
    intent
}

const METADATA_FIELDS: [&str; 6] = ["document", "image", "path", "canonical", "source", "quote"];

#[test]
fn private_draft_checks_file_names_and_paths_before_staging_a_secret() {
    for field in METADATA_FIELDS {
        let mut ctrl = new_draft();
        ctrl.handle_intent(AgentIntent::DraftChanged("Review".into()));
        ctrl.handle_intent(conflicting_metadata(active(&ctrl), field));
        assert!(format!("{:?}", ctrl.render_snapshot()).contains(SAMPLE), "{field}");
        let effects = ctrl.handle_intent(AgentIntent::StageSecrets(
            [(NAME.into(), SecretValue::new(SAMPLE))].into(),
        ));
        no_replay(&effects);
        assert!(ctrl.staged_secrets().is_empty(), "{field}");
        assert!(ctrl.state().error().is_some_and(|message| message.contains("secret")));
    }
}

#[test]
fn private_draft_rejects_file_metadata_that_repeats_an_attached_value_before_saving() {
    for field in METADATA_FIELDS {
        let mut ctrl = new_draft();
        add(&mut ctrl);
        let effects = ctrl.handle_intent(conflicting_metadata(active(&ctrl), field));
        no_replay(&effects);
        assert!(
            !format!("{ctrl:?} {effects:?} {:?}", ctrl.render_snapshot()).contains(SAMPLE),
            "{field}"
        );
        assert_eq!(ctrl.staged_secrets().len(), 1);
        let saved = archive(&ctrl.handle_intent(AgentIntent::DraftChanged("Review".into())));
        assert!(!serde_json::to_string(&saved).unwrap().contains(SAMPLE), "{field}");
    }
}
