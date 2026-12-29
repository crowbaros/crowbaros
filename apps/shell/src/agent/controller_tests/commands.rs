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
                |cmd| matches!(cmd, AgentCommand::Send { text, images, documents, .. }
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
fn commands_not_reported_or_empty_let_prose_with_directories_send_its_quote() {
    for known in [false, true] {
        let mut ctrl = resumed_with_quote();
        ctrl.handle_intent(AgentIntent::DraftChanged("Read /tmp first".into()));
        let mut effects = ctrl.handle_intent(AgentIntent::Enter);
        effects.extend(ctrl.handle_event(AgentEvent::Commands {
            thread: Some("t-1".into()),
            instance: None,
            commands: Vec::new(),
            known,
        }));
        assert!(
            has_command(
                &effects,
                |cmd| matches!(cmd, AgentCommand::Send { text, .. } if text == "> for later\n\nRead /tmp first")
            ),
            "{effects:?}"
        );
    }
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
            |cmd| matches!(cmd,AgentCommand::Send{text,..} if text == &format!("> for later\n\n{draft}"))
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
