// SPDX-License-Identifier: MIT
use super::*;
use crate::agent::controller::{QuoteInput, StagedDocument, StagedImage};

fn drawer() -> AgentController {
    let mut ctrl = controller_with_two_threads();
    ctrl.handle_event(AgentEvent::Commands {
        thread: Some("t-1".into()),
        instance: None,
        commands: ["review", "compact", "custom:check-it_2.0", "delete"]
            .into_iter()
            .map(|name| CommandInfo {
                name: name.into(),
                ..Default::default()
            })
            .collect(),
        known: true,
    });
    ctrl
}

#[test]
fn inline_commands_send_the_whole_message_and_leave_the_quote_staged() {
    for draft in [
        "Please run /review src/main.rs before lunch",
        "Please /compact",
        "One line\n  /review\tsecond line\nlast line",
        "  Please\t/custom:check-it_2.0 now  ",
        "Read /tmp/foo then /compact",
        "/review src/main.rs",
    ] {
        let mut ctrl = drawer();
        ctrl.handle_intent(AgentIntent::AddQuote(Box::new(QuoteInput {
            preview: "later".into(),
            markdown: "later".into(),
            ..Default::default()
        })));
        ctrl.handle_intent(AgentIntent::StageAttachments {
            target_key: ctrl.current_draft_key(),
            images: vec![StagedImage {
                id: 0,
                mime_type: "image/png".into(),
                width: 10,
                height: 10,
                label: Some("shot.png".into()),
                data_base64: "iVBORw0KGgo=".into(),
                source_path: None,
            }],
            documents: vec![StagedDocument {
                id: 0,
                name: "notes.md".into(),
                path: "/tmp/notes.md".into(),
                canonical_path: "/tmp/notes.md".into(),
                size: Some(12),
            }],
            notice: None,
        });
        ctrl.handle_intent(AgentIntent::DraftChanged(draft.into()));
        let effects = ctrl.handle_intent(AgentIntent::Enter);
        assert!(
            has_command(
                &effects,
                |cmd| matches!(cmd, AgentCommand::Send { text, has_quotes: false, images, documents, .. }
                    if text == draft && images.is_empty() && documents.is_empty())
            ),
            "{draft:?}: {effects:?}"
        );
        ctrl.handle_event(AgentEvent::Sent {
            thread: "t-1".into(),
            turn: 2,
        });
        let snap = ctrl.render_snapshot();
        assert_eq!(snap.staged_quotes.len(), 1);
        assert_eq!(snap.staged_images.len(), 1);
        assert_eq!(snap.staged_documents.len(), 1);
    }
}

#[test]
fn completing_a_word_cannot_put_a_private_value_into_the_draft_or_move_the_caret_past_it() {
    let mut ctrl = drawer();
    edit(&mut ctrl, "Ask /rev", "");
    ctrl.handle_intent(AgentIntent::StageSecrets(
        [("Example".into(), crowbar_protocol::lever::SecretValue::new("review"))].into(),
    ));
    assert_eq!(ctrl.render_snapshot().staged_secrets.len(), 1);
    assert_eq!(ctrl.menu().unwrap().items[0].id, "command:review");
    ctrl.handle_intent(AgentIntent::TakeMenuRow);
    assert_eq!(ctrl.current_draft(), "Ask /rev");
    assert_eq!(ctrl.draft_caret(), Some("Ask /rev".len()));
}

#[test]
fn inline_secret_opens_the_form_only_on_selection_and_keeps_the_surrounding_words() {
    let mut ctrl = drawer();
    edit(&mut ctrl, "Read /sec", " here");
    let at = row(&ctrl, "command:secret");
    let effects = ctrl.handle_intent(AgentIntent::ClickMenuRow(at));
    assert!(effects.contains(&AgentEffect::OpenSecretForm));
    assert!(!effects.contains(&AgentEffect::Focus(FocusTarget::Composer)));
    assert_eq!(ctrl.current_draft(), "Read  here");
    assert_eq!(ctrl.draft_caret(), Some("Read ".len()));
    assert!(!ctrl.state().sending());
    let draft = "Mention /secret as an example";
    ctrl.handle_intent(AgentIntent::DraftChanged(draft.into()));
    let effects = ctrl.handle_intent(AgentIntent::Enter);
    assert!(!effects.contains(&AgentEffect::OpenSecretForm));
    assert!(has_command(
        &effects,
        |cmd| matches!(cmd, AgentCommand::Send {text, ..} if text == draft)
    ));
}

#[test]
fn inline_commands_complete_the_last_word_without_replacing_the_draft() {
    for before in ["Please ", "Résumé. ", "One\n\t", "See /tmp/foo then "] {
        let mut ctrl = drawer();
        ctrl.handle_intent(AgentIntent::DraftChanged(format!("{before}/rev")));
        assert_eq!(ctrl.menu().unwrap().items[0].id, "command:review");
        ctrl.handle_intent(AgentIntent::TakeMenuRow);
        assert_eq!(ctrl.current_draft(), format!("{before}/review "));
        assert!(ctrl.menu().is_none());
        assert!(!ctrl.state().sending());
    }
}

fn row(ctrl: &AgentController, id: &str) -> usize {
    let menu = ctrl.menu().unwrap();
    menu.items
        .iter()
        .position(|item| item.id == id)
        .unwrap_or_else(|| panic!("{id}: {menu:?}"))
}

fn edit(ctrl: &mut AgentController, left: &str, right: &str) {
    ctrl.handle_intent(AgentIntent::DraftAt {
        text: format!("{left}{right}"),
        caret: Some(left.len()),
    });
}

#[test]
fn inline_commands_follow_the_caret_and_replace_only_the_current_word() {
    let mut ctrl = drawer();
    edit(&mut ctrl, "Résumé /rev", "iew\n/comp before lunch");
    assert_eq!(ctrl.menu().unwrap().items[0].id, "command:review");
    ctrl.handle_intent(AgentIntent::Dismiss);
    assert!(ctrl.menu().is_none());
    edit(&mut ctrl, "Résumé /review\n/comp", " before lunch");
    assert_eq!(ctrl.menu().unwrap().items[0].id, "command:compact");
    ctrl.handle_intent(AgentIntent::DraftAt {
        text: ctrl.current_draft().into(),
        caret: None,
    });
    assert!(ctrl.menu().is_none());
    edit(&mut ctrl, "Résumé /review\n/comp", " before lunch");
    ctrl.handle_intent(AgentIntent::ClickMenuRow(0));
    assert_eq!(ctrl.current_draft(), "Résumé /review\n/compact before lunch");
    assert_eq!(ctrl.draft_caret(), Some("Résumé /review\n/compact".len()));
    assert!(ctrl.menu().is_none());
    edit(&mut ctrl, "Résumé /rev", "oops\n/compact before lunch");
    ctrl.handle_intent(AgentIntent::TakeMenuRow);
    assert_eq!(ctrl.current_draft(), "Résumé /review\n/compact before lunch");
    assert_eq!(ctrl.draft_caret(), Some("Résumé /review".len()));
    let sent = ctrl.handle_intent(AgentIntent::Enter);
    assert!(has_command(&sent, |cmd| matches!(cmd, AgentCommand::Send { text, .. }
        if text == "Résumé /review\n/compact before lunch")));
}

#[test]
fn inline_commands_ignore_slashes_in_paths_urls_comments_and_names_even_at_the_caret() {
    for (left, right) in [
        ("Read /tmp", "/foo"),
        ("Read /home/user/file", ""),
        ("Read https://example.org/docs", ""),
        ("Read //comment", ""),
        ("Read a/b", ""),
        ("See foo/review", ""),
        ("See /review", "/file"),
        ("Read /rev", "?test"),
    ] {
        let mut ctrl = drawer();
        edit(&mut ctrl, left, right);
        assert!(ctrl.menu().is_none(), "{left}|{right}");
    }
}

#[test]
fn inline_commands_treat_unadvertised_names_and_incidental_drawer_names_as_prose() {
    for draft in [
        "Please /delete",
        "Mention /model",
        "Ask about /stop",
        "Say /unknown",
        "Read /tmp/foo and /home/user/file",
        "See https://example.org/docs //comment a/b",
    ] {
        let mut ctrl = drawer();
        ctrl.handle_intent(AgentIntent::AddQuote(Box::new(QuoteInput {
            preview: "reference".into(),
            markdown: "reference".into(),
            ..Default::default()
        })));
        ctrl.handle_intent(AgentIntent::DraftChanged(draft.into()));
        let effects = ctrl.handle_intent(AgentIntent::Enter);
        assert!(!ctrl.confirm_delete());
        assert!(!has_command(&effects, |cmd| matches!(
            cmd,
            AgentCommand::Stop { .. } | AgentCommand::Lifecycle { .. } | AgentCommand::SetModel { .. }
        )));
        assert!(
            has_command(&effects, |cmd| matches!(cmd, AgentCommand::Send { text, .. }
            if text == &format!("> reference\n\n{draft}"))),
            "{draft:?}: {effects:?}"
        );
    }
}

#[test]
fn inline_commands_require_a_pick_for_delete_and_keep_the_confirmation() {
    let mut ctrl = drawer();
    edit(&mut ctrl, "Please /del", " before lunch");
    let at = row(&ctrl, "command:delete");
    let effects = ctrl.handle_intent(AgentIntent::ClickMenuRow(at));
    assert!(ctrl.confirm_delete());
    assert!(!has_command(&effects, |cmd| matches!(
        cmd,
        AgentCommand::Lifecycle { .. } | AgentCommand::Send { .. }
    )));
    ctrl.handle_intent(AgentIntent::Dismiss);
    assert_eq!(ctrl.current_draft(), "Please  before lunch");
    assert_eq!(ctrl.draft_caret(), Some("Please ".len()));
    assert_eq!(ctrl.state().thread(), Some("t-1"));
    assert!(!ctrl.confirm_delete());
}

fn working(turn: u64) -> AgentEvent {
    crate::agent::wire::parse_agent_event(&serde_json::json!({
        "event":"message","thread":"t-1","turn":turn,"text":"Read the introduction"
    }))
    .unwrap()
}

#[test]
fn inline_commands_never_stop_work_on_hover_or_on_enter_after_moving_the_caret() {
    for navigate in [true, false] {
        let mut ctrl = drawer();
        ctrl.handle_event(working(1));
        ctrl.handle_intent(AgentIntent::DraftChanged("Mention /stop".into()));
        assert_eq!(row(&ctrl, "command:stop"), 0);
        if navigate {
            ctrl.handle_intent(AgentIntent::StepMenu(1));
            ctrl.handle_intent(AgentIntent::StepMenu(-1));
            assert!(!ctrl.menu().unwrap().enter_sends);
            edit(&mut ctrl, "Mention /sto", "p");
        } else {
            ctrl.handle_intent(AgentIntent::HoverMenuRow(1));
            ctrl.handle_intent(AgentIntent::HoverMenuRow(0));
        }
        assert!(ctrl.menu().unwrap().enter_sends);
        let effects = ctrl.handle_intent(AgentIntent::Enter);
        assert!(!has_command(&effects, |cmd| matches!(cmd, AgentCommand::Stop { .. })));
        assert!(
            has_command(
                &effects,
                |cmd| matches!(cmd, AgentCommand::Send { text, .. } if text == "Mention /stop")
            ),
            "{effects:?}"
        );
    }
}

#[test]
fn inline_commands_stop_only_the_listed_turn_on_explicit_keyboard_selection() {
    for advance in [true, false] {
        let mut ctrl = drawer();
        ctrl.handle_event(working(1));
        edit(&mut ctrl, "Keep /st", " this");
        let at = row(&ctrl, "command:stop");
        ctrl.handle_intent(AgentIntent::StepMenu(1));
        ctrl.handle_intent(AgentIntent::StepMenu(at as isize - 1));
        if advance {
            ctrl.handle_event(AgentEvent::Stopped {
                thread: "t-1".into(),
                turn: 1,
            });
            ctrl.handle_event(working(2));
            assert!(ctrl.menu().unwrap().items[at].refusal.is_some());
        }
        let effects = ctrl.handle_intent(AgentIntent::Enter);
        if advance {
            assert!(!has_command(&effects, |cmd| matches!(
                cmd,
                AgentCommand::Stop { .. } | AgentCommand::Send { .. }
            )));
            assert_eq!(ctrl.current_draft(), "Keep /st this");
        } else {
            assert!(
                has_command(&effects, |cmd| matches!(cmd, AgentCommand::Stop { turn: Some(1), .. })),
                "{effects:?}"
            );
            assert_eq!(ctrl.current_draft(), "Keep  this");
        }
    }
}

#[test]
fn moving_the_caret_without_editing_stop_cannot_target_a_later_turn() {
    for caret in [Some(3), Some(0), None] {
        let mut ctrl = drawer();
        ctrl.handle_event(working(1));
        ctrl.handle_intent(AgentIntent::DraftChanged("/stop".into()));
        assert_eq!(row(&ctrl, "command:stop"), 0);
        ctrl.handle_intent(AgentIntent::DraftAt {
            text: "/stop".into(),
            caret,
        });
        ctrl.handle_event(AgentEvent::Stopped {
            thread: "t-1".into(),
            turn: 1,
        });
        ctrl.handle_event(working(2));
        let effects = ctrl.handle_intent(AgentIntent::Enter);
        assert!(!has_command(&effects, |cmd| matches!(
            cmd,
            AgentCommand::Stop { .. } | AgentCommand::Send { .. }
        )));
        assert_eq!(ctrl.current_draft(), "/stop");
        edit(&mut ctrl, "/stop", "");
        let at = row(&ctrl, "command:stop");
        assert!(ctrl.menu().unwrap().items[at].refusal.is_some());
    }
}

#[test]
fn inline_commands_filter_pickers_locally_and_leave_the_rest_of_the_draft_alone() {
    let mut ctrl = drawer();
    ctrl.handle_event(AgentEvent::Offer(sample_offer()));
    edit(&mut ctrl, "Keep /mo", " this");
    let at = row(&ctrl, "command:mode");
    ctrl.handle_intent(AgentIntent::ClickMenuRow(at));
    assert_eq!(ctrl.current_draft(), "Keep /mode  this");
    assert_eq!(ctrl.draft_caret(), Some("Keep /mode ".len()));
    assert_eq!(ctrl.menu().unwrap().kind, crate::agent::slash::MenuKind::Modes);
    edit(&mut ctrl, "Keep /mode full", " this");
    assert_eq!(row(&ctrl, "choice:full-access"), 0);
    let effects = ctrl.handle_intent(AgentIntent::Enter);
    assert!(
        has_command(&effects, |cmd| matches!(cmd, AgentCommand::SetMode { mode, .. }
        if mode == "full-access")),
        "{effects:?}"
    );
    assert_eq!(ctrl.current_draft(), "Keep  this");
    assert_eq!(ctrl.draft_caret(), Some("Keep ".len()));
    assert!(ctrl.menu().is_none());
}

#[test]
fn inline_commands_cannot_be_picked_indirectly_by_resolving_a_leading_choice() {
    let mut ctrl = drawer();
    ctrl.handle_event(AgentEvent::Offer(sample_offer()));
    ctrl.handle_intent(AgentIntent::DraftChanged("/mode /delete".into()));
    assert_eq!(row(&ctrl, "command:delete"), 0);
    ctrl.handle_intent(AgentIntent::Dismiss);
    let effects = ctrl.handle_intent(AgentIntent::Enter);
    assert!(!ctrl.confirm_delete());
    assert!(!has_command(&effects, |cmd| matches!(
        cmd,
        AgentCommand::Lifecycle { .. } | AgentCommand::SetMode { .. }
    )));
    assert_eq!(ctrl.current_draft(), "/mode /delete");
}

#[test]
fn inline_commands_keep_the_draft_when_opening_settings_or_the_thread_list() {
    let mut ctrl = drawer();
    edit(&mut ctrl, "/review /set", " src/main.rs");
    ctrl.handle_intent(AgentIntent::TakeMenuRow);
    assert_eq!(ctrl.current_draft(), "/review  src/main.rs");
    edit(&mut ctrl, "Keep /thre", " this");
    ctrl.handle_intent(AgentIntent::TakeMenuRow);
    assert!(ctrl.state().list_view());
    assert_eq!(ctrl.draft_for("t-1"), Some("Keep  this"));
}

#[test]
fn inline_commands_never_run_a_prefix_at_the_caret_or_a_missing_row() {
    let mut ctrl = drawer();
    ctrl.handle_event(working(1));
    edit(&mut ctrl, "/stop", "watch");
    assert_eq!(row(&ctrl, "command:stop"), 0);
    let stale = ctrl.handle_intent(AgentIntent::ClickMenuRow(80));
    assert!(!has_command(&stale, |cmd| matches!(cmd, AgentCommand::Stop { .. })));
    assert_eq!(ctrl.current_draft(), "/stopwatch");
    let sent = ctrl.handle_intent(AgentIntent::Enter);
    assert!(!has_command(&sent, |cmd| matches!(cmd, AgentCommand::Stop { .. })));
    assert!(has_command(
        &sent,
        |cmd| matches!(cmd, AgentCommand::Send { text, .. } if text == "/stopwatch")
    ));
}

#[test]
fn inline_commands_can_insert_a_skill_without_copying_the_rest_of_the_message() {
    let mut ctrl = drawer();
    ctrl.handle_event(AgentEvent::Commands {
        thread: Some("t-1".into()),
        instance: None,
        commands: vec![CommandInfo {
            kind: crowbar_protocol::lever::CommandKind::Skill,
            name: "check".into(),
            ..Default::default()
        }],
        known: true,
    });
    edit(&mut ctrl, "Use /ski", " here");
    assert_eq!(row(&ctrl, "command:skills"), 0);
    ctrl.handle_intent(AgentIntent::TakeMenuRow);
    assert_eq!(ctrl.current_draft(), "Use $ here");
    assert_eq!(row(&ctrl, "skill:check"), 0);
    ctrl.handle_intent(AgentIntent::TakeMenuRow);
    assert_eq!(ctrl.current_draft(), "Use $check here");
    assert_eq!(ctrl.draft_caret(), Some("Use $check".len()));
}

fn resumed_with_quote() -> AgentController {
    let mut ctrl = controller_with_two_threads();
    ctrl.handle_intent(AgentIntent::AddQuote(Box::new(QuoteInput {
        preview: "for later".into(),
        markdown: "for later".into(),
        ..Default::default()
    })));
    ctrl
}

fn command_reply(thread: &str) -> AgentEvent {
    AgentEvent::Commands {
        thread: Some(thread.into()),
        instance: None,
        commands: vec![CommandInfo {
            name: "compact".into(),
            kind: crowbar_protocol::lever::CommandKind::Compact,
            ..Default::default()
        }],
        known: true,
    }
}

#[test]
fn a_reopened_thread_keeps_private_attachments_out_of_an_inline_command() {
    let mut ctrl = controller_with_two_threads();
    let draft = "Please /compact before lunch";
    ctrl.handle_intent(AgentIntent::StageSecrets(
        [(
            "Example".into(),
            crowbar_protocol::lever::SecretValue::new("dummy-for-the-draft"),
        )]
        .into(),
    ));
    assert_eq!(ctrl.render_snapshot().staged_secrets.len(), 1);
    ctrl.handle_intent(AgentIntent::DraftChanged(draft.into()));
    let asked = ctrl.handle_intent(AgentIntent::Enter);
    assert!(!has_command(&asked, |command| matches!(
        command,
        AgentCommand::Send { .. }
    )));
    assert!(ctrl.render_snapshot().checking_commands);
    let ready = ctrl.handle_event(command_reply("t-1"));
    assert!(has_command(&ready, |command| matches!(
        command, AgentCommand::Send { text, secrets, .. } if text == draft && secrets.is_empty()
    )));
    ctrl.handle_event(AgentEvent::Sent {
        thread: "t-1".into(),
        turn: 2,
    });
    assert_eq!(ctrl.render_snapshot().staged_secrets.len(), 1);
    assert!(!ctrl.render_snapshot().staged_secrets[0].missing);
}

#[test]
fn pasted_inline_commands_on_a_resumed_thread_never_send_a_quote_before_the_catalog_arrives() {
    let mut ctrl = resumed_with_quote();
    let draft = "  Please /compact before lunch  ";
    let mut effects = ctrl.handle_intent(AgentIntent::DraftChanged(draft.into()));
    assert!(ctrl.menu().is_none());
    effects.extend(ctrl.handle_intent(AgentIntent::Enter));
    assert!(
        !has_command(&effects, |cmd| matches!(cmd, AgentCommand::Send { .. })),
        "{effects:?}"
    );
    assert!(
        has_command(
            &effects,
            |cmd| matches!(cmd, AgentCommand::FetchCommands { thread: Some(id), .. } if id == "t-1")
        ),
        "{effects:?}"
    );
    assert_eq!(ctrl.current_draft(), draft);
    let wrong = ctrl.handle_event(command_reply("t-2"));
    assert!(!has_command(&wrong, |cmd| matches!(cmd, AgentCommand::Send { .. })));
    let sent = ctrl.handle_event(command_reply("t-1"));
    assert!(
        has_command(
            &sent,
            |cmd| matches!(cmd, AgentCommand::Send { text, .. } if text == draft)
        ),
        "{sent:?}"
    );
    ctrl.handle_event(AgentEvent::Sent {
        thread: "t-1".into(),
        turn: 2,
    });
    assert_eq!(ctrl.render_snapshot().staged_quotes.len(), 1);
    let later = ctrl.handle_event(command_reply("t-1"));
    assert!(!has_command(&later, |cmd| matches!(cmd, AgentCommand::Send { .. })));
}

#[test]
fn a_command_first_offered_at_session_start_keeps_the_whole_pasted_draft() {
    let mut ctrl = controller_with_two_threads();
    ctrl.handle_event(AgentEvent::Commands {
        thread: Some("t-1".into()),
        instance: None,
        commands: Vec::new(),
        known: true,
    });
    let draft = "  Please /compact before lunch  ";
    let mut effects = ctrl.handle_intent(AgentIntent::DraftChanged(draft.into()));
    effects.extend(ctrl.handle_intent(AgentIntent::Enter));
    assert!(!has_command(&effects, |cmd| matches!(
        cmd,
        AgentCommand::FetchCommands { .. }
    )));
    assert!(
        has_command(
            &effects,
            |cmd| matches!(cmd, AgentCommand::Send { text, .. } if text == draft)
        ),
        "{effects:?}"
    );
}

#[test]
fn a_failed_command_read_leaves_the_pasted_draft_ready_to_retry() {
    let mut ctrl = resumed_with_quote();
    let draft = "Please /compact before lunch";
    ctrl.handle_intent(AgentIntent::DraftChanged(draft.into()));
    ctrl.handle_intent(AgentIntent::Enter);
    assert!(ctrl.render_snapshot().checking_commands);
    ctrl.handle_event(AgentEvent::Error {
        code: "harness".into(),
        message: "The harness did not answer.".into(),
        request: None,
    });
    assert!(!ctrl.render_snapshot().checking_commands);
    assert_eq!(ctrl.current_draft(), draft);
    let retry = ctrl.handle_intent(AgentIntent::Enter);
    assert!(has_command(&retry, |cmd| matches!(
        cmd,
        AgentCommand::FetchCommands { .. }
    )));
    let effects = ctrl.handle_event(command_reply("t-1"));
    assert!(
        has_command(
            &effects,
            |cmd| matches!(cmd, AgentCommand::Send { text, .. } if text == draft)
        ),
        "{effects:?}"
    );
}

#[test]
fn sending_with_a_quote_reuses_the_command_read_started_while_typing() {
    let mut ctrl = resumed_with_quote();
    let mut effects = ctrl.handle_intent(AgentIntent::DraftChanged("Please /comp".into()));
    let draft = "Please /compact before lunch";
    effects.extend(ctrl.handle_intent(AgentIntent::DraftChanged(draft.into())));
    effects.extend(ctrl.handle_intent(AgentIntent::Enter));
    assert_eq!(
        effects
            .iter()
            .filter(|effect| matches!(
                effect,
                AgentEffect::SendLeverCommand(AgentCommand::FetchCommands { .. })
            ))
            .count(),
        1
    );
    assert!(!has_command(&effects, |cmd| matches!(cmd, AgentCommand::Send { .. })));
    let sent = ctrl.handle_event(command_reply("t-1"));
    assert!(
        has_command(
            &sent,
            |cmd| matches!(cmd, AgentCommand::Send { text, .. } if text == draft)
        ),
        "{sent:?}"
    );
}

#[test]
fn a_catalog_reply_cannot_send_an_edited_draft() {
    let mut ctrl = resumed_with_quote();
    ctrl.handle_intent(AgentIntent::DraftChanged("Please /compact now".into()));
    ctrl.handle_intent(AgentIntent::Enter);
    ctrl.handle_intent(AgentIntent::DraftChanged("Wait".into()));
    let later = ctrl.handle_event(command_reply("t-1"));
    assert!(!has_command(&later, |cmd| matches!(cmd, AgentCommand::Send { .. })));
    assert_eq!(ctrl.current_draft(), "Wait");
    assert_eq!(ctrl.render_snapshot().staged_quotes.len(), 1);
}

#[test]
fn prose_and_paths_need_no_command_read_to_send_a_quote() {
    for draft in [
        "Plain text",
        "Read /tmp/file or https://example.org/docs",
        "Leave //comment and a/b",
        "Mention /stop here",
    ] {
        let mut ctrl = resumed_with_quote();
        let mut effects = ctrl.handle_intent(AgentIntent::DraftChanged(draft.into()));
        effects.extend(ctrl.handle_intent(AgentIntent::Enter));
        assert!(
            !has_command(&effects, |cmd| matches!(cmd, AgentCommand::FetchCommands { .. })),
            "{draft}: {effects:?}"
        );
        assert!(has_command(
            &effects,
            |cmd| matches!(cmd, AgentCommand::Send { text, has_quotes: true, .. } if text == &format!("> for later\n\n{draft}"))
        ));
    }
}

#[test]
fn a_multiline_draft_starting_with_a_directory_keeps_its_quote() {
    let mut ctrl = drawer();
    ctrl.handle_intent(AgentIntent::AddQuote(Box::new(QuoteInput {
        preview: "see this".into(),
        markdown: "see this".into(),
        ..Default::default()
    })));
    let draft = "/tmp is full\nsee the screenshot";
    ctrl.handle_intent(AgentIntent::DraftChanged(draft.into()));
    let effects = ctrl.handle_intent(AgentIntent::Enter);
    assert!(
        has_command(&effects, |cmd| matches!(cmd, AgentCommand::Send { text, .. }
        if text == &format!("> see this\n\n{draft}"))),
        "{effects:?}"
    );
}

#[test]
fn a_standalone_drawer_action_never_offers_to_send_its_text() {
    for (left, right) in [("/archiv", "e"), ("/archive", " "), ("/a", "rchive"), ("/del", "ete")] {
        let mut ctrl = drawer();
        edit(&mut ctrl, left, right);
        let menu = ctrl.menu().unwrap();
        assert!(!menu.enter_sends, "{left}|{right}");
        assert!(menu.inline.is_none());
        assert_eq!(menu.items[0].label, ctrl.current_draft().trim_end());
    }
}

#[test]
fn standalone_model_choices_keep_the_effort_step_when_the_caret_is_inside_the_name() {
    let mut ctrl = connected_controller();
    ctrl.handle_intent(AgentIntent::DrawerOpened);
    ctrl.handle_intent(AgentIntent::Action(ThreadAction::New));
    ctrl.handle_event(AgentEvent::Offer(sample_offer()));
    edit(&mut ctrl, "/mod", "el");
    assert_eq!(row(&ctrl, "command:model"), 0);
    ctrl.handle_intent(AgentIntent::TakeMenuRow);
    let menu = ctrl.menu().unwrap();
    assert_eq!(menu.kind, crate::agent::slash::MenuKind::Models);
    assert!(menu.inline.is_none());
    assert_eq!(ctrl.current_draft(), "/model ");
    ctrl.handle_intent(AgentIntent::DraftChanged("/model large".into()));
    ctrl.handle_intent(AgentIntent::TakeMenuRow);
    ctrl.handle_event(AgentEvent::Efforts {
        instance: None,
        model: "acme/large".into(),
        efforts: vec![EffortInfo {
            id: "high".into(),
            name: "High".into(),
        }],
    });
    assert_eq!(ctrl.current_draft(), "/effort ");
}

#[test]
fn an_empty_inline_skill_list_only_offers_dismissal() {
    let mut ctrl = controller_with_two_threads();
    edit(&mut ctrl, "Use $", " here");
    let menu = ctrl.menu().unwrap();
    assert!(menu.items.is_empty());
    assert!(menu.empty_completion(ctrl.current_draft()));
}

#[test]
fn mentions_of_native_controls_and_drawer_commands_keep_their_quotes() {
    use crowbar_protocol::lever::CommandKind;
    for draft in [
        "Leave /plan on",
        "Try /fast or /context",
        "Check /limits",
        " /delete",
        "/stop\nexplain",
    ] {
        let mut ctrl = controller_with_two_threads();
        ctrl.handle_event(AgentEvent::Commands {
            thread: Some("t-1".into()),
            instance: None,
            known: true,
            commands: [
                ("plan", CommandKind::Planning),
                ("fast", CommandKind::Speed),
                ("context", CommandKind::Context),
                ("limits", CommandKind::Limits),
            ]
            .into_iter()
            .map(|(name, kind)| CommandInfo {
                name: name.into(),
                kind,
                ..Default::default()
            })
            .collect(),
        });
        ctrl.handle_intent(AgentIntent::AddQuote(Box::new(QuoteInput {
            preview: "reference".into(),
            markdown: "reference".into(),
            ..Default::default()
        })));
        ctrl.handle_intent(AgentIntent::DraftChanged(draft.into()));
        let sent = ctrl.handle_intent(AgentIntent::Enter);
        assert!(
            has_command(&sent, |cmd| matches!(cmd, AgentCommand::Send { text, .. }
            if text == &format!("> reference\n\n{}",draft.trim()))),
            "{draft:?}: {sent:?}"
        );
    }
}

fn command_catalog(thread: Option<&str>, known: bool, names: &[&str]) -> AgentEvent {
    AgentEvent::Commands {
        thread: thread.map(str::to_owned),
        instance: None,
        commands: names
            .iter()
            .map(|name| CommandInfo {
                name: (*name).into(),
                ..Default::default()
            })
            .collect(),
        known,
    }
}

#[test]
fn command_lookup_waits_for_the_probe_before_forwarding_an_advertised_command() {
    let mut ctrl = resumed_with_quote();
    let draft = "  Please /review before lunch  ";
    ctrl.handle_intent(AgentIntent::DraftChanged(draft.into()));
    let mut waiting = ctrl.handle_intent(AgentIntent::Enter);
    waiting.extend(ctrl.handle_event(command_catalog(Some("t-1"), false, &[])));
    assert!(
        !has_command(&waiting, |cmd| matches!(cmd, AgentCommand::Send { .. })),
        "{waiting:?}"
    );
    assert!(ctrl.render_snapshot().checking_commands);
    let sent = ctrl.handle_event(command_catalog(None, true, &["review"]));
    assert!(
        has_command(
            &sent,
            |cmd| matches!(cmd, AgentCommand::Send { text, .. } if text == draft)
        ),
        "{sent:?}"
    );
    ctrl.handle_event(AgentEvent::Sent {
        thread: "t-1".into(),
        turn: 2,
    });
    assert_eq!(ctrl.render_snapshot().staged_quotes.len(), 1);
    let late = ctrl.handle_event(command_catalog(Some("t-1"), true, &["review"]));
    assert!(!has_command(&late, |cmd| matches!(cmd, AgentCommand::Send { .. })));
}

#[test]
fn command_lookup_unreported_or_empty_lists_let_directory_prose_send_its_quote() {
    for known in [false, true] {
        let mut ctrl = resumed_with_quote();
        ctrl.handle_intent(AgentIntent::DraftChanged("Read /tmp first".into()));
        let mut effects = ctrl.handle_intent(AgentIntent::Enter);
        effects.extend(ctrl.handle_event(command_catalog(Some("t-1"), known, &[])));
        if !known {
            assert!(
                !has_command(&effects, |cmd| matches!(cmd, AgentCommand::Send { .. })),
                "{effects:?}"
            );
            effects.extend(ctrl.handle_event(command_catalog(None, true, &[])));
        }
        assert!(
            has_command(
                &effects,
                |cmd| matches!(cmd, AgentCommand::Send { text, .. } if text == "> for later\n\nRead /tmp first")
            ),
            "{effects:?}"
        );
        assert!(!ctrl.render_snapshot().checking_commands);
    }
}

#[test]
fn command_lookup_a_fallback_never_hides_the_next_instance_update_or_overrides_a_session() {
    let mut ctrl = resumed_with_quote();
    let reply = crate::agent::wire::parse_agent_event(&serde_json::json!({
        "reply":"commands", "thread":"t-1", "fallback":true, "known":true, "commands":[]
    }))
    .unwrap();
    ctrl.handle_event(reply);
    ctrl.handle_event(command_catalog(None, true, &["review"]));
    assert_eq!(
        ctrl.state().harness_commands().first().map(|c| c.name.as_str()),
        Some("review")
    );
    ctrl.handle_event(command_catalog(Some("t-1"), true, &[]));
    ctrl.handle_event(command_catalog(None, true, &["compact"]));
    assert!(ctrl.state().harness_commands().is_empty());
}

#[test]
fn command_lookup_a_mode_with_arguments_is_never_offered_as_a_message() {
    let mut ctrl = drawer();
    ctrl.handle_event(AgentEvent::Offer(sample_offer()));
    edit(&mut ctrl, "/mod", "e full-access");
    assert!(ctrl.menu().as_ref().is_none_or(|m| !m.enter_sends), "{:?}", ctrl.menu());
    let changes = ctrl.handle_intent(AgentIntent::Enter);
    assert!(
        has_command(
            &changes,
            |cmd| matches!(cmd, AgentCommand::SetMode { mode, .. } if mode == "full-access")
        ),
        "{changes:?}"
    );
}

#[test]
fn command_lookup_an_empty_inline_mode_filter_only_offers_dismissal() {
    let mut ctrl = drawer();
    ctrl.handle_event(AgentEvent::Offer(sample_offer()));
    edit(&mut ctrl, "Keep /mo", " this");
    let at = row(&ctrl, "command:mode");
    ctrl.handle_intent(AgentIntent::ClickMenuRow(at));
    edit(&mut ctrl, "Keep /mode zzzzzz", " this");
    let menu = ctrl.menu().unwrap();
    assert!(menu.items.is_empty());
    assert!(menu.empty_completion(ctrl.current_draft()));
    assert!(!menu.takes_arrows());
    let effects = ctrl.handle_intent(AgentIntent::Enter);
    assert!(!has_command(&effects, |cmd| matches!(
        cmd,
        AgentCommand::Send { .. } | AgentCommand::SetMode { .. }
    )));
    assert_eq!(ctrl.current_draft(), "Keep /mode zzzzzz this");
}

#[test]
fn command_lookup_editing_the_name_of_a_drawer_action_preserves_existing_arguments() {
    for (before, after) in [
        ("/si", "de quick question"),
        ("/la", "unch fix bug"),
        ("/mo", "del large"),
        ("/ef", "fort high"),
        ("/arc", "hive extra"),
        ("/la", "unch first\nline"),
    ] {
        let mut ctrl = drawer();
        ctrl.handle_event(AgentEvent::Offer(sample_offer()));
        edit(&mut ctrl, before, after);
        assert!(
            ctrl.menu()
                .as_ref()
                .is_none_or(|menu| !menu.enter_sends && menu.inline.is_none()),
            "{before}|{after}"
        );
    }
}

#[test]
fn command_lookup_an_existing_model_argument_is_never_turned_into_an_inline_filter() {
    let mut ctrl = drawer();
    ctrl.handle_event(AgentEvent::Offer(sample_offer()));
    edit(&mut ctrl, "/mo", "del large");
    let effects = ctrl.handle_intent(AgentIntent::TakeMenuRow);
    assert!(
        !ctrl.current_draft().contains("  "),
        "{:?} {effects:?}",
        ctrl.current_draft()
    );
    assert!(ctrl.menu().as_ref().is_none_or(|menu| menu.inline.is_none()));
}

#[test]
fn command_lookup_a_probe_started_by_typing_finishes_the_send_only_once() {
    let mut ctrl = resumed_with_quote();
    let mut effects = ctrl.handle_intent(AgentIntent::DraftChanged("Please /rev".into()));
    effects.extend(ctrl.handle_event(command_catalog(Some("t-1"), false, &[])));
    let draft = "  Please /review before lunch  ";
    effects.extend(ctrl.handle_intent(AgentIntent::DraftChanged(draft.into())));
    effects.extend(ctrl.handle_intent(AgentIntent::Enter));
    effects.extend(ctrl.handle_event(command_catalog(Some("t-2"), true, &["review"])));
    assert!(ctrl.render_snapshot().checking_commands);
    assert_eq!(
        effects
            .iter()
            .filter(|effect| matches!(
                effect,
                AgentEffect::SendLeverCommand(AgentCommand::FetchCommands { .. })
            ))
            .count(),
        1
    );
    assert!(!has_command(&effects, |cmd| matches!(cmd, AgentCommand::Send { .. })));
    let sent = ctrl.handle_event(command_catalog(None, true, &["review"]));
    assert!(
        has_command(
            &sent,
            |cmd| matches!(cmd, AgentCommand::Send { text, .. } if text == draft)
        ),
        "{sent:?}"
    );
    let later = ctrl.handle_event(command_catalog(None, true, &["review"]));
    assert!(!has_command(&later, |cmd| matches!(cmd, AgentCommand::Send { .. })));
}

#[test]
fn command_lookup_a_warm_codex_fallback_keeps_the_quote_for_the_next_message() {
    for before_send in [false, true] {
        let mut ctrl = resumed_with_quote();
        let reply = crate::agent::wire::parse_agent_event(&serde_json::json!({
            "reply":"commands", "thread":"t-1", "known":true, "fallback":true,
            "commands":[{"kind":"compact","name":"compact","description":"Summarize context"}]
        }))
        .unwrap();
        if before_send {
            ctrl.handle_event(reply.clone());
            ctrl.handle_event(command_catalog(None, true, &[]));
        }
        let draft = "  Please /compact before lunch  ";
        ctrl.handle_intent(AgentIntent::DraftChanged(draft.into()));
        let mut effects = ctrl.handle_intent(AgentIntent::Enter);
        if !before_send {
            assert!(ctrl.render_snapshot().checking_commands);
            effects.extend(ctrl.handle_event(reply));
        }
        assert!(
            has_command(
                &effects,
                |cmd| matches!(cmd, AgentCommand::Send { text, .. } if text == draft)
            ),
            "{effects:?}"
        );
        ctrl.handle_event(AgentEvent::Sent {
            thread: "t-1".into(),
            turn: 2,
        });
        assert_eq!(ctrl.render_snapshot().staged_quotes.len(), 1);
    }
}

#[test]
fn command_lookup_filling_a_leading_choice_reuses_its_argument_separator() {
    for separator in [" ", "\t", "  "] {
        let mut ctrl = drawer();
        ctrl.handle_event(AgentEvent::Offer(sample_offer()));
        edit(&mut ctrl, "/mo", &format!("{separator}large"));
        let at = row(&ctrl, "command:model");
        ctrl.handle_intent(AgentIntent::ClickMenuRow(at));
        assert_eq!(ctrl.current_draft(), format!("/model{separator}large"));
        assert_eq!(ctrl.draft_caret(), Some("/model".len()));
        assert!(ctrl.menu().is_none());
    }
}

fn reconnect(ctrl: &mut AgentController) {
    ctrl.handle_event(AgentEvent::Disconnected);
    let AgentEvent::Resumed(record) = crate::agent::wire::parse_agent_event(&serde_json::json!({
        "reply":"resumed","thread":"t-1","title":"First","cwd":"/home/person/Code/site","turns":[]
    }))
    .unwrap() else {
        unreachable!()
    };
    ctrl.handle_event(AgentEvent::Connected {
        status: status(true, true),
        resumed: Some(Box::new(record)),
        preserved_thread: None,
        resume_error: None,
    });
}

#[test]
fn command_lookup_reconnecting_retires_both_lists_from_the_previous_lever() {
    let mut ctrl = resumed_with_quote();
    ctrl.handle_event(command_catalog(None, true, &["old"]));
    ctrl.handle_event(command_catalog(Some("t-1"), true, &[]));
    reconnect(&mut ctrl);
    assert!(!ctrl.state().commands_reported());
    assert!(ctrl.state().harness_commands().is_empty());
    ctrl.handle_event(command_catalog(None, true, &["review"]));
    ctrl.handle_event(AgentEvent::CommandFallback {
        thread: "t-1".into(),
        instance: None,
        commands: vec![CommandInfo {
            name: "review".into(),
            ..Default::default()
        }],
    });
    let draft = "  Please /review before lunch  ";
    ctrl.handle_intent(AgentIntent::DraftChanged(draft.into()));
    let effects = ctrl.handle_intent(AgentIntent::Enter);
    assert!(
        has_command(
            &effects,
            |cmd| matches!(cmd, AgentCommand::Send { text, .. } if text == draft)
        ),
        "{effects:?}"
    );
    assert_eq!(ctrl.render_snapshot().staged_quotes.len(), 1);
}

fn check_withdrawn_command(withdraw: impl FnOnce(&mut AgentController)) {
    let mut ctrl = drawer();
    ctrl.handle_intent(AgentIntent::DraftChanged("/rev".into()));
    let menu = ctrl.menu().unwrap();
    assert_eq!(menu.items.len(), 1);
    assert_eq!(menu.items[0].id, "command:review");
    withdraw(&mut ctrl);
    let menu = ctrl.menu().unwrap();
    assert_eq!(menu.items.len(), 1);
    assert_eq!(menu.items[0].take, crate::agent::slash::Take::Unavailable);
    let effects = ctrl.handle_intent(AgentIntent::Enter);
    assert!(
        !has_command(&effects, |cmd| matches!(cmd, AgentCommand::Send { .. })),
        "{effects:?}"
    );
    assert_eq!(ctrl.current_draft(), "/rev");
    assert!(!menu.enter_sends);
    assert!(menu.note.is_none());
    ctrl.handle_event(command_catalog(Some("t-1"), true, &["review"]));
    ctrl.handle_intent(AgentIntent::Enter);
    assert_eq!(ctrl.current_draft(), "/review ");
}

#[test]
fn command_lookup_withdrawn_row_blocks_enter_after_reconnecting() {
    check_withdrawn_command(reconnect);
}

#[test]
fn command_lookup_withdrawn_row_blocks_enter_after_an_empty_report() {
    check_withdrawn_command(|ctrl| {
        ctrl.handle_event(command_catalog(Some("t-1"), true, &[]));
    });
}

#[test]
fn command_lookup_enter_sends_a_search_that_never_had_a_match() {
    let mut ctrl = drawer();
    ctrl.handle_intent(AgentIntent::DraftChanged("/zzzzzz".into()));
    let menu = ctrl.menu().unwrap();
    assert!(menu.items.is_empty() && menu.enter_sends);
    let effects = ctrl.handle_intent(AgentIntent::Enter);
    assert!(has_command(
        &effects,
        |cmd| matches!(cmd, AgentCommand::Send { text, .. } if text == "/zzzzzz")
    ));
}

#[test]
fn command_lookup_hover_keeps_a_pending_send_intact() {
    let mut ctrl = resumed_with_quote();
    let draft = "Please /mo";
    ctrl.handle_intent(AgentIntent::DraftChanged(draft.into()));
    assert!(!ctrl.menu().unwrap().items.is_empty());
    ctrl.handle_intent(AgentIntent::Enter);
    ctrl.handle_event(command_catalog(Some("t-1"), false, &[]));
    ctrl.handle_intent(AgentIntent::HoverMenuRow(0));
    assert!(ctrl.render_snapshot().checking_commands);
    let sent = ctrl.handle_event(command_catalog(None, true, &["mo"]));
    assert!(
        has_command(
            &sent,
            |cmd| matches!(cmd, AgentCommand::Send { text, .. } if text == draft)
        ),
        "{sent:?}"
    );
}

#[test]
fn command_lookup_retries_after_a_cancelled_send_and_an_empty_probe_event() {
    let mut ctrl = resumed_with_quote();
    ctrl.handle_intent(AgentIntent::DraftChanged("Read /tmp first".into()));
    ctrl.handle_intent(AgentIntent::Enter);
    ctrl.handle_event(command_catalog(Some("t-1"), false, &[]));
    ctrl.handle_intent(AgentIntent::DraftChanged("Wait".into()));
    let cancelled = ctrl.handle_event(command_catalog(None, true, &[]));
    assert!(!has_command(&cancelled, |cmd| matches!(cmd, AgentCommand::Send { .. })));
    let draft = "  Please /review before lunch  ";
    ctrl.handle_intent(AgentIntent::DraftChanged(draft.into()));
    let again = ctrl.handle_intent(AgentIntent::Enter);
    assert!(
        has_command(&again, |cmd| matches!(cmd, AgentCommand::FetchCommands { .. })),
        "{again:?}"
    );
    assert!(!has_command(&again, |cmd| matches!(cmd, AgentCommand::Send { .. })));
    let sent = ctrl.handle_event(command_catalog(Some("t-1"), true, &["review"]));
    assert!(has_command(
        &sent,
        |cmd| matches!(cmd, AgentCommand::Send { text, .. } if text == draft)
    ));
}

#[test]
fn command_lookup_a_choice_before_prose_still_opens_the_picker_and_preserves_the_suffix() {
    let mut ctrl = drawer();
    ctrl.handle_event(AgentEvent::Offer(sample_offer()));
    edit(&mut ctrl, "/mod", " before lunch");
    let at = row(&ctrl, "command:model");
    ctrl.handle_intent(AgentIntent::ClickMenuRow(at));
    assert_eq!(ctrl.menu().unwrap().kind, crate::agent::slash::MenuKind::Models);
    let at = row(&ctrl, "choice:acme/large");
    let picked = ctrl.handle_intent(AgentIntent::ClickMenuRow(at));
    assert!(
        has_command(
            &picked,
            |cmd| matches!(cmd, AgentCommand::SetModel { model, .. } if model == "acme/large")
        ),
        "{picked:?}"
    );
    assert_eq!(ctrl.current_draft(), " before lunch");
    assert_eq!(ctrl.draft_caret(), Some(0));
}
