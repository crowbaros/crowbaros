// SPDX-License-Identifier: MIT
//! End-to-end in-process tests for the `AgentController` MVU reducer.
//! Every test drives the real `AgentController` state machine directly with
//! `AgentIntent` and `AgentEvent` and asserts on the declarative `AgentEffect`
//! stream — zero GPUI windows, sockets, or global state required.

use super::controller::{AgentController, AgentEffect, AgentIntent, CopyWhat, FocusTarget, ThreadAction};
use super::types::{
    AgentCommand, AgentEvent, CommandInfo, DirEntry, DirListing, EffortInfo, Mark, ModeInfo, ModelInfo, Offer, Request,
    RequestAnswer, RequestState, StatusInfo, ThreadSummary, Turn, TurnState,
};

fn status(free_hosted_models: bool, models_chosen: bool) -> StatusInfo {
    StatusInfo {
        lever_version: "0.2.0".into(),
        harness_started: true,
        harnesses: vec!["opencode".into()],
        harness_ids: vec!["opencode".into()],
        free_hosted_models,
        models_chosen,
        default_mode: Some("ask-first".into()),
        new_thread: Default::default(),
        last_pick: Default::default(),
        settings_error: None,
    }
}

fn connected_controller() -> AgentController {
    let mut ctrl = AgentController::new(true);
    let _ = ctrl.handle_event(AgentEvent::Connected {
        status: status(true, true),
        resumed: None,
        preserved_thread: None,
        resume_error: None,
    });
    ctrl
}

fn sample_offer() -> Offer {
    Offer {
        instance: None,
        supported: true,
        modes: vec![
            ModeInfo {
                id: "ask-first".into(),
                name: "Ask first".into(),
            },
            ModeInfo {
                id: "full-access".into(),
                name: "Full access".into(),
            },
        ],
        models: vec![
            ModelInfo {
                id: "acme/small".into(),
                name: "Small".into(),
                provider: Some("acme".into()),
                provider_name: Some("Acme".into()),
                starred: false,
                added: false,
            },
            ModelInfo {
                id: "acme/large".into(),
                name: "Large".into(),
                provider: Some("acme".into()),
                provider_name: Some("Acme".into()),
                starred: false,
                added: false,
            },
            ModelInfo {
                id: "beta/pro".into(),
                name: "Pro".into(),
                provider: Some("beta".into()),
                provider_name: Some("Beta".into()),
                starred: false,
                added: false,
            },
        ],
        default_model: Some("acme/small".into()),
        free_hosted_models: true,
        steering: true,
    }
}

fn has_command(effects: &[AgentEffect], pred: impl Fn(&AgentCommand) -> bool) -> bool {
    effects
        .iter()
        .any(|e| matches!(e, AgentEffect::SendLeverCommand(cmd) if pred(cmd)))
}

#[test]
fn send_and_reconcile_draft_clears_exact_and_keeps_typed_ahead_suffix() {
    let mut ctrl = AgentController::new(true);
    let mut st = status(true, true);
    st.last_pick.model = Some("acme/large".into());
    st.last_pick.effort = Some("high".into());
    let _ = ctrl.handle_event(AgentEvent::Connected {
        status: st,
        resumed: None,
        preserved_thread: None,
        resume_error: None,
    });
    let _ = ctrl.handle_intent(AgentIntent::DrawerOpened);
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::New));

    // Type a draft and submit via Enter.
    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("explain this".into()));
    let effects = ctrl.handle_intent(AgentIntent::Enter);
    assert!(ctrl.state().sending);
    assert!(has_command(&effects, |cmd| matches!(
        cmd,
        AgentCommand::Send {
            thread: None,
            text,
            model,
            effort,
            ..
        } if text == "explain this"
            && model.as_deref() == Some("acme/large")
            && effort.as_deref() == Some("high")
    )));

    // Person types ahead before Lever acknowledges Sent.
    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("explain this\nand also check tests".into()));
    let effects = ctrl.handle_event(AgentEvent::Sent {
        thread: "t-1".into(),
        turn: 1,
    });
    assert!(effects.contains(&AgentEffect::SetComposerText("and also check tests".into())));
    assert_eq!(ctrl.current_draft(), "and also check tests");
    assert_eq!(ctrl.draft_for("t-1"), Some("and also check tests"));

    // Send a second message on the same thread without typing ahead; Sent clears composer.
    let _ = ctrl.handle_event(AgentEvent::Done {
        thread: "t-1".into(),
        turn: 1,
    });
    let _ = ctrl.handle_intent(AgentIntent::Enter);
    let effects = ctrl.handle_event(AgentEvent::Sent {
        thread: "t-1".into(),
        turn: 2,
    });
    assert!(effects.contains(&AgentEffect::SetComposerText(String::new())));
    assert_eq!(ctrl.current_draft(), "");
    assert_eq!(ctrl.draft_for("t-1"), None);
}

#[test]
fn disconnect_clears_in_flight_submitted_so_later_draft_is_not_wiped() {
    let mut ctrl = connected_controller();
    let _ = ctrl.handle_intent(AgentIntent::DrawerOpened);
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::New));
    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("hello".into()));
    let _ = ctrl.handle_intent(AgentIntent::Enter);

    let _ = ctrl.handle_event(AgentEvent::Disconnected);
    assert!(!ctrl.state().connected);
    // Even if a stray Sent arrived later, nothing was submitted across reconnect.
    let effects = ctrl.handle_event(AgentEvent::Sent {
        thread: "t-1".into(),
        turn: 1,
    });
    assert!(!effects.iter().any(|e| matches!(e, AgentEffect::SetComposerText(_))));
    assert_eq!(ctrl.current_draft(), "hello");
}

#[test]
fn onboarding_focuses_surface_handles_sign_in_and_moves_focus_to_composer_when_ready() {
    let mut ctrl = AgentController::new(true);
    let _ = ctrl.handle_event(AgentEvent::Connected {
        status: status(false, false),
        resumed: None,
        preserved_thread: None,
        resume_error: None,
    });
    assert!(ctrl.state().needs_model_choice());

    // Opening drawer during onboarding focuses the surface, not the composer.
    let effects = ctrl.handle_intent(AgentIntent::DrawerOpened);
    assert!(effects.contains(&AgentEffect::Focus(FocusTarget::Surface)));

    // Sign in launches the helper and surfaces errors if launch fails.
    let effects = ctrl.handle_intent(AgentIntent::Action(ThreadAction::SignIn));
    assert!(ctrl.state().sign_in_launched);
    assert!(effects.contains(&AgentEffect::LaunchSignIn));

    let _ = ctrl.handle_intent(AgentIntent::SignInLaunchResult(Err("no terminal available".into())));
    assert!(!ctrl.state().sign_in_launched);
    assert_eq!(ctrl.state().error.as_deref(), Some("no terminal available"));

    // Choosing free models sends SetFreeModels.
    let effects = ctrl.handle_intent(AgentIntent::Action(ThreadAction::ChooseFreeModels(true)));
    assert!(has_command(&effects, |cmd| matches!(
        cmd,
        AgentCommand::SetFreeModels {
            instance: None,
            enabled: true,
        }
    )));

    // Once Lever confirms free models, onboarding finishes and focus moves to Composer.
    let effects = ctrl.handle_event(AgentEvent::FreeModels {
        enabled: true,
        models_chosen: Some(true),
    });
    assert!(!ctrl.state().needs_model_choice());
    assert!(!ctrl.state().list_view);
    assert!(effects.contains(&AgentEffect::Focus(FocusTarget::Composer)));
    assert!(effects.contains(&AgentEffect::SyncMarkOverlay));
}

#[test]
fn slash_menu_fetch_guards_retry_on_catalog_epoch_and_model_pick_chains_into_effort() {
    // Start with a cold harness (`harness_started: false`) so `/model ` drives
    // the on-demand FetchModes request instead of eager startup prefetch.
    let mut ctrl = AgentController::new(true);
    let _ = ctrl.handle_event(AgentEvent::Connected {
        status: StatusInfo {
            lever_version: "0.2.0".into(),
            harness_started: false,
            harnesses: vec!["opencode".into()],
            harness_ids: vec!["opencode".into()],
            free_hosted_models: true,
            models_chosen: true,
            default_mode: Some("ask-first".into()),
            new_thread: Default::default(),
            last_pick: Default::default(),
            settings_error: None,
        },
        resumed: None,
        preserved_thread: None,
        resume_error: None,
    });
    let _ = ctrl.handle_intent(AgentIntent::DrawerOpened);
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::New));

    // Typing "/" opens slash menu and fetches commands once.
    let effects = ctrl.handle_intent(AgentIntent::DraftChanged("/".into()));
    assert!(effects.contains(&AgentEffect::SyncComposerMenu {
        list_open: true,
        rail_open: false,
    }));
    assert!(has_command(&effects, |cmd| matches!(
        cmd,
        AgentCommand::FetchCommands { thread: None, .. }
    )));

    // Narrowing to "/mo" does not re-fetch commands.
    let effects = ctrl.handle_intent(AgentIntent::DraftChanged("/mo".into()));
    assert!(!has_command(&effects, |cmd| matches!(
        cmd,
        AgentCommand::FetchCommands { .. }
    )));

    // Typing "/model " fetches modes/models once.
    let effects = ctrl.handle_intent(AgentIntent::DraftChanged("/model ".into()));
    assert!(has_command(&effects, |cmd| matches!(
        cmd,
        AgentCommand::FetchModes { refresh: false, .. }
    )));

    // Typing "/model l" does not re-fetch modes.
    let effects = ctrl.handle_intent(AgentIntent::DraftChanged("/model l".into()));
    assert!(!has_command(&effects, |cmd| matches!(
        cmd,
        AgentCommand::FetchModes { .. }
    )));

    // Clearing the menu while models are still empty resets asked_offer so retrying fetches again.
    let _ = ctrl.handle_intent(AgentIntent::DraftChanged(String::new()));
    let effects = ctrl.handle_intent(AgentIntent::DraftChanged("/model ".into()));
    assert!(has_command(&effects, |cmd| matches!(
        cmd,
        AgentCommand::FetchModes { refresh: false, .. }
    )));

    // Offer arrives with two providers: rail opens, and StepProvider switches providers.
    let effects = ctrl.handle_event(AgentEvent::Offer(sample_offer()));
    assert!(effects.contains(&AgentEffect::SyncComposerMenu {
        list_open: true,
        rail_open: true,
    }));
    let menu = ctrl.menu().expect("model menu open");
    assert_eq!(menu.provider.as_deref(), Some("acme"));

    let _ = ctrl.handle_intent(AgentIntent::StepProvider(1));
    let menu = ctrl.menu().expect("model menu open");
    assert_eq!(menu.provider.as_deref(), Some("beta"));

    // Escape dismisses the menu without erasing the draft; next edit re-opens it.
    let _ = ctrl.handle_intent(AgentIntent::Dismiss);
    assert!(ctrl.menu().is_none());
    assert_eq!(ctrl.current_draft(), "/model ");

    // Edit draft to filter for "large" and pick it via TakeMenuRow.
    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("/model large".into()));
    let effects = ctrl.handle_intent(AgentIntent::TakeMenuRow);
    assert!(has_command(&effects, |cmd| matches!(
        cmd,
        AgentCommand::SetLastPick {
            model: Some(m),
            effort: None,
            ..
        } if m == "acme/large"
    )));
    assert!(has_command(&effects, |cmd| matches!(
        cmd,
        AgentCommand::FetchEfforts { model, .. } if model == "acme/large"
    )));
    assert_eq!(ctrl.state().pending_model.as_deref(), Some("acme/large"));

    // When Lever replies with multiple efforts for that model, controller opens "/effort ".
    let effects = ctrl.handle_event(AgentEvent::Efforts {
        instance: None,
        model: "acme/large".into(),
        efforts: vec![
            EffortInfo {
                id: "low".into(),
                name: "Low".into(),
            },
            EffortInfo {
                id: "high".into(),
                name: "High".into(),
            },
        ],
    });
    assert!(effects.contains(&AgentEffect::SetComposerText("/effort ".into())));
    assert_eq!(ctrl.current_draft(), "/effort ");

    // Keep a populated Commands menu open: before an epoch bump it does not re-fetch.
    let _ = ctrl.handle_event(AgentEvent::Commands {
        thread: None,
        instance: None,
        commands: vec![CommandInfo {
            name: "review".into(),
            description: "Review changes".into(),
            hint: None,
        }],
        known: true,
    });
    let effects = ctrl.handle_intent(AgentIntent::DraftChanged("/".into()));
    assert!(has_command(&effects, |cmd| matches!(
        cmd,
        AgentCommand::FetchCommands { thread: None, .. }
    )));
    let effects = ctrl.handle_intent(AgentIntent::DraftChanged("/r".into()));
    assert!(!has_command(&effects, |cmd| matches!(
        cmd,
        AgentCommand::FetchCommands { .. }
    )));

    // A Status event that actually changes free_hosted_models bumps catalog_epoch
    // and triggers exactly one fresh FetchCommands while the menu stays open.
    let epoch_before = ctrl.state().catalog_epoch;
    let effects = ctrl.handle_event(AgentEvent::Status(status(false, true)));
    assert_ne!(ctrl.state().catalog_epoch, epoch_before);
    let fetch_count = effects
        .iter()
        .filter(|e| {
            matches!(
                e,
                AgentEffect::SendLeverCommand(AgentCommand::FetchCommands { thread: None, .. })
            )
        })
        .count();
    assert_eq!(fetch_count, 1);

    // Further typing in the same menu does not re-fetch again.
    let effects = ctrl.handle_intent(AgentIntent::DraftChanged("/re".into()));
    assert!(!has_command(&effects, |cmd| matches!(
        cmd,
        AgentCommand::FetchCommands { .. }
    )));
}

#[test]
fn project_form_tracks_place_browses_dirs_validates_and_closes_on_project_made() {
    let mut ctrl = connected_controller();
    let _ = ctrl.handle_intent(AgentIntent::DrawerOpened);
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::New));
    let _ = ctrl.handle_event(AgentEvent::Sent {
        thread: "t-1".into(),
        turn: 1,
    });
    let _ = ctrl.handle_event(AgentEvent::Done {
        thread: "t-1".into(),
        turn: 1,
    });

    // Open project form.
    let effects = ctrl.handle_intent(AgentIntent::Action(ThreadAction::AskMakeProject));
    assert!(ctrl.project().making);
    assert!(effects.contains(&AgentEffect::SetProjectNameText(String::new())));
    assert!(effects.contains(&AgentEffect::SetProjectFolderText("~/Projects".into())));
    assert!(effects.contains(&AgentEffect::Focus(FocusTarget::ProjectName)));

    // Typing a name updates the folder because `place` is attached.
    let effects = ctrl.handle_intent(AgentIntent::ProjectNameChanged("notes".into()));
    assert!(effects.contains(&AgentEffect::SetProjectFolderText("~/Projects/notes".into())));

    // Toggling browse sends ListDirs and Dirs populates listing + home.
    let effects = ctrl.handle_intent(AgentIntent::Action(ThreadAction::ToggleProjectBrowse));
    assert!(ctrl.project().browse_open);
    assert!(has_command(&effects, |cmd| matches!(
        cmd,
        AgentCommand::ListDirs { path } if path.as_deref() == Some("~/Projects/notes")
    )));
    let _ = ctrl.handle_event(AgentEvent::Dirs(DirListing {
        path: "/home/person/Projects".into(),
        home: "/home/person".into(),
        parent: Some("/home/person".into()),
        entries: vec![DirEntry {
            name: "existing".into(),
            path: "/home/person/Projects/existing".into(),
        }],
    }));
    assert_eq!(ctrl.project().browse_home.as_deref(), Some("/home/person"));
    assert_eq!(ctrl.project().browse_entries.len(), 1);

    // Invalid name fails validation without sending MakeProject.
    let _ = ctrl.handle_intent(AgentIntent::ProjectNameChanged("bad/name".into()));
    let effects = ctrl.handle_intent(AgentIntent::Action(ThreadAction::ConfirmMakeProject));
    assert!(ctrl.project().error.is_some());
    assert!(!has_command(&effects, |cmd| matches!(
        cmd,
        AgentCommand::MakeProject { .. }
    )));

    // Valid name sends MakeProject; ProjectMade closes form and focuses Composer.
    let _ = ctrl.handle_intent(AgentIntent::ProjectNameChanged("notes".into()));
    let effects = ctrl.handle_intent(AgentIntent::Action(ThreadAction::ConfirmMakeProject));
    assert!(ctrl.project().making);
    assert!(has_command(&effects, |cmd| matches!(
        cmd,
        AgentCommand::MakeProject {
            thread,
            name,
            place: None,
            path: None,
        } if thread == "t-1" && name.as_deref() == Some("notes")
    )));

    let effects = ctrl.handle_event(AgentEvent::ProjectMade {
        thread: "t-1".into(),
        cwd: "/home/person/Projects/notes".into(),
        created: true,
    });
    assert!(!ctrl.project().making);
    assert!(effects.contains(&AgentEffect::Focus(FocusTarget::Composer)));
    assert!(effects.contains(&AgentEffect::SyncAgentView));

    // Re-open and verify manual folder edit detaches `place`.
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::AskMakeProject));
    let _ = ctrl.handle_intent(AgentIntent::ProjectFolderChanged("/srv/work".into()));
    assert!(ctrl.project().place.is_none());
    let effects = ctrl.handle_intent(AgentIntent::ProjectNameChanged("ignored".into()));
    assert!(
        !effects
            .iter()
            .any(|e| matches!(e, AgentEffect::SetProjectFolderText(_)))
    );
}

#[test]
fn mark_transitions_and_drawer_lifecycle_emit_overlay_keyboard_and_reset_ephemeral_ui() {
    let mut ctrl = connected_controller();
    let _ = ctrl.handle_intent(AgentIntent::DrawerOpened);
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::New));
    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("run task".into()));
    let _ = ctrl.handle_intent(AgentIntent::Enter);
    let _ = ctrl.handle_intent(AgentIntent::DrawerClosed);
    assert!(!ctrl.drawer_up());
    assert_eq!(ctrl.current_draft(), "");

    // Turn working & completing behind a closed drawer drives Mark transitions.
    let effects = ctrl.handle_event(AgentEvent::Sent {
        thread: "t-1".into(),
        turn: 1,
    });
    let _ = ctrl.handle_event(AgentEvent::Message {
        thread: "t-1".into(),
        turn: 1,
        text: "run task".into(),
        context: None,
        from_harness: false,
        from_wait: false,
    });
    assert_eq!(ctrl.state().mark, Mark::Working);
    assert!(effects.contains(&AgentEffect::LogMarkChange {
        prev: Mark::Idle,
        next: Mark::Working,
    }));
    assert!(effects.contains(&AgentEffect::SyncMarkOverlay));
    assert!(effects.contains(&AgentEffect::RefreshWindows));

    let effects = ctrl.handle_event(AgentEvent::Done {
        thread: "t-1".into(),
        turn: 1,
    });
    assert_eq!(ctrl.state().mark, Mark::Done);
    assert!(effects.contains(&AgentEffect::LogMarkChange {
        prev: Mark::Working,
        next: Mark::Done,
    }));

    // Opening drawer acknowledges Done -> Idle and takes keyboard.
    let effects = ctrl.handle_intent(AgentIntent::DrawerOpened);
    assert_eq!(ctrl.state().mark, Mark::Idle);
    assert!(effects.contains(&AgentEffect::LogMarkChange {
        prev: Mark::Done,
        next: Mark::Idle,
    }));
    assert!(effects.contains(&AgentEffect::AgentKeyboard(true)));
    assert!(effects.contains(&AgentEffect::ScrollToBottom));

    // Toggle ephemeral UI and type a draft; closing drawer resets ephemeral UI but keeps draft.
    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("keep me".into()));
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::Acts(1)));
    assert!(ctrl.render_snapshot().opened_turns.contains(&1));
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::AskDelete));
    assert!(ctrl.confirm_delete());

    let effects = ctrl.handle_intent(AgentIntent::DrawerClosed);
    assert!(!ctrl.drawer_up());
    assert!(effects.contains(&AgentEffect::AgentKeyboard(false)));
    assert!(ctrl.render_snapshot().opened_turns.is_empty());
    assert!(!ctrl.confirm_delete());
    assert_eq!(ctrl.draft_for("t-1"), Some("keep me"));

    // Re-opening drawer restores the saved draft.
    let effects = ctrl.handle_intent(AgentIntent::DrawerOpened);
    assert!(effects.contains(&AgentEffect::SetComposerText("keep me".into())));
}

#[test]
fn thread_switching_preserves_drafts_and_alt_digit_answers_waiting_request() {
    use super::types::ResumedThread;

    let mut ctrl = connected_controller();
    let _ = ctrl.handle_intent(AgentIntent::DrawerOpened);
    let _ = ctrl.handle_event(AgentEvent::Threads {
        threads: vec![
            ThreadSummary {
                thread: "t-1".into(),
                title: "First".into(),
                cwd: "/home/person".into(),
                instance: None,
                harness_name: None,
                model: None,
                effort: None,
                mode: None,
                started: 1,
                updated: 2,
                turns: 1,
                state: "done".into(),
                working: false,
                waiting: false,
                subagents: 0,
                archived: false,
                unread: false,
                titling: false,
            },
            ThreadSummary {
                thread: "t-2".into(),
                title: "Second".into(),
                cwd: "/home/person".into(),
                instance: None,
                harness_name: None,
                model: None,
                effort: None,
                mode: None,
                started: 1,
                updated: 3,
                turns: 1,
                state: "waiting".into(),
                working: false,
                waiting: true,
                subagents: 0,
                archived: false,
                unread: false,
                titling: false,
            },
        ],
        finished: false,
    });

    // Open t-1, let Lever finish resuming it, and type a draft.
    let effects = ctrl.handle_intent(AgentIntent::Action(ThreadAction::Open("t-1".into())));
    assert!(has_command(&effects, |cmd| matches!(
        cmd,
        AgentCommand::Select { thread } if thread.as_deref() == Some("t-1")
    )));
    let _ = ctrl.handle_event(AgentEvent::Resumed(ResumedThread {
        thread: "t-1".into(),
        title: "First".into(),
        cwd: "/home/person".into(),
        instance: None,
        harness_name: None,
        model: None,
        effort: None,
        mode: None,
        working: false,
        turns: Vec::new(),
    }));
    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("draft one".into()));

    // Switch to t-2: draft one is saved, composer resets to empty.
    let effects = ctrl.handle_intent(AgentIntent::Action(ThreadAction::Open("t-2".into())));
    assert!(effects.contains(&AgentEffect::SetComposerText(String::new())));
    assert_eq!(ctrl.draft_for("t-1"), Some("draft one"));

    // Lever resumes t-2 with a waiting permission request; Alt+2 answers with "always".
    let _ = ctrl.handle_event(AgentEvent::Resumed(ResumedThread {
        thread: "t-2".into(),
        title: "Second".into(),
        cwd: "/home/person".into(),
        instance: None,
        harness_name: None,
        model: None,
        effort: None,
        mode: None,
        working: true,
        turns: vec![Turn {
            turn: 1,
            message: "run".into(),
            context: None,
            shares: Vec::new(),
            answer: String::new(),
            acts: Vec::new(),
            notes: Vec::new(),
            requests: vec![Request {
                id: "req-1".into(),
                act: None,
                kind: "command".into(),
                title: "Run cargo test".into(),
                detail: "cargo test".into(),
                path: None,
                answers: vec![
                    RequestAnswer {
                        answer: "once".into(),
                        name: "Allow once".into(),
                    },
                    RequestAnswer {
                        answer: "always".into(),
                        name: "Always allow".into(),
                    },
                ],
                questions: Vec::new(),
                state: RequestState::Waiting,
                answer: None,
                sending: None,
                subagent: None,
            }],
            share_requests: Vec::new(),
            mode: None,
            steered: Vec::new(),
            queued: Vec::new(),
            subagents: Vec::new(),
            state: TurnState::Working,
            started: Some(1),
            ended: None,
            from_harness: false,
            from_wait: false,
        }],
    }));

    // Ignored when confirm_delete is open.
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::AskDelete));
    let effects = ctrl.handle_intent(AgentIntent::AnswerWaiting(1));
    assert!(effects.is_empty());

    // Cancel delete, then Alt+2 (0-based index 1) answers with "always".
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::CancelDelete));
    let effects = ctrl.handle_intent(AgentIntent::AnswerWaiting(1));
    assert!(effects.contains(&AgentEffect::LogRequestAnswer("always".into())));
    assert!(has_command(&effects, |cmd| matches!(
        cmd,
        AgentCommand::Answer {
            thread,
            request,
            answer,
        } if thread == "t-2" && request == "req-1" && answer == "always"
    )));

    // Switching back to t-1 restores "draft one".
    let effects = ctrl.handle_intent(AgentIntent::Action(ThreadAction::Open("t-1".into())));
    assert!(effects.contains(&AgentEffect::SetComposerText("draft one".into())));
    let _ = ctrl.handle_event(AgentEvent::Resumed(ResumedThread {
        thread: "t-1".into(),
        title: "First".into(),
        cwd: "/home/person".into(),
        instance: None,
        harness_name: None,
        model: None,
        effort: None,
        mode: None,
        working: false,
        turns: Vec::new(),
    }));

    // Deleting t-1 emits Lifecycle(delete: true), and Lifecycle event returns to list view & focuses Surface.
    let effects = ctrl.handle_intent(AgentIntent::Action(ThreadAction::Delete));
    assert!(has_command(&effects, |cmd| matches!(
        cmd,
        AgentCommand::Lifecycle { thread, delete: true } if thread == "t-1"
    )));
    let effects = ctrl.handle_event(AgentEvent::Lifecycle {
        thread: "t-1".into(),
        deleted: true,
        warning: None,
    });
    assert!(ctrl.state().list_view);
    assert!(effects.contains(&AgentEffect::Focus(FocusTarget::Surface)));
}

#[test]
fn sending_dismissed_slash_command_keeps_menu_and_composer_in_sync() {
    let mut ctrl = connected_controller();
    let _ = ctrl.handle_intent(AgentIntent::DrawerOpened);
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::New));
    let _ = ctrl.handle_event(AgentEvent::Commands {
        thread: None,
        instance: None,
        commands: vec![CommandInfo {
            name: "review".into(),
            description: "Review changes".into(),
            hint: None,
        }],
        known: true,
    });

    // Type a harness slash command so its menu opens, then dismiss with Escape.
    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("/review".into()));
    assert!(ctrl.menu().is_some());
    let effects = ctrl.handle_intent(AgentIntent::Dismiss);
    assert!(ctrl.menu().is_none());
    assert!(effects.contains(&AgentEffect::SyncComposerMenu {
        list_open: false,
        rail_open: false,
    }));

    // Pressing Enter sends "/review" without flashing the menu back open or desyncing Composer.
    let effects = ctrl.handle_intent(AgentIntent::Enter);
    assert!(has_command(&effects, |cmd| matches!(
        cmd,
        AgentCommand::Send { text, .. } if text == "/review"
    )));
    assert!(ctrl.menu().is_none());
    assert!(effects.contains(&AgentEffect::SyncComposerMenu {
        list_open: false,
        rail_open: false,
    }));

    // Once Lever acknowledges Sent and clears the draft, typing "/" opens the menu again.
    let _ = ctrl.handle_event(AgentEvent::Sent {
        thread: "t-1".into(),
        turn: 1,
    });
    let effects = ctrl.handle_intent(AgentIntent::DraftChanged("/review".into()));
    assert!(ctrl.menu().is_some());
    assert!(effects.contains(&AgentEffect::SyncComposerMenu {
        list_open: true,
        rail_open: false,
    }));
}

#[test]
fn run_coalesces_composer_text_reconciles_blocked_actions_and_preserves_menu_click_focus() {
    let mut ctrl = connected_controller();
    let _ = ctrl.handle_intent(AgentIntent::DrawerOpened);
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::New));
    let _ = ctrl.handle_event(AgentEvent::Offer(sample_offer()));
    let _ = ctrl.handle_event(AgentEvent::Efforts {
        instance: None,
        model: "acme/large".into(),
        efforts: vec![
            EffortInfo {
                id: "low".into(),
                name: "Low".into(),
            },
            EffortInfo {
                id: "high".into(),
                name: "High".into(),
            },
        ],
    });

    // Picking a model whose efforts are already cached emits a single SetComposerText("/effort ").
    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("/model large".into()));
    let effects = ctrl.handle_intent(AgentIntent::TakeMenuRow);
    let text_effects: Vec<&str> = effects
        .iter()
        .filter_map(|e| match e {
            AgentEffect::SetComposerText(t) => Some(t.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(text_effects, vec!["/effort "]);
    assert_eq!(ctrl.current_draft(), "/effort ");

    // Clicking a menu row that focuses another control (e.g. /threads -> Surface) does not
    // overwrite that focus with Composer.
    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("/threads".into()));
    let menu = ctrl.menu().expect("commands menu open");
    let threads_idx = menu
        .items
        .iter()
        .position(|i| i.id == "command:threads")
        .expect("threads row present");
    let effects = ctrl.handle_intent(AgentIntent::ClickMenuRow(threads_idx));
    assert!(effects.contains(&AgentEffect::Focus(FocusTarget::Surface)));
    assert!(!effects.contains(&AgentEffect::Focus(FocusTarget::Composer)));

    // Running /new when a new-thread draft already exists emits a single coalesced SetComposerText.
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::New));
    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("start fresh".into()));
    let _ = ctrl.handle_event(AgentEvent::Sent {
        thread: "t-1".into(),
        turn: 1,
    });
    let _ = ctrl.handle_event(AgentEvent::Done {
        thread: "t-1".into(),
        turn: 1,
    });
    // Save a draft under the new-thread key (""), then switch back to t-1 and run /new.
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::New));
    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("saved new draft".into()));
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::Open("t-1".into())));
    let _ = ctrl.handle_event(AgentEvent::Resumed(super::types::ResumedThread {
        thread: "t-1".into(),
        title: "First".into(),
        cwd: "/home/person".into(),
        instance: None,
        harness_name: None,
        model: None,
        effort: None,
        mode: None,
        working: false,
        turns: Vec::new(),
    }));
    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("/new".into()));
    let effects = ctrl.handle_intent(AgentIntent::Enter);
    let text_effects: Vec<&str> = effects
        .iter()
        .filter_map(|e| match e {
            AgentEffect::SetComposerText(t) => Some(t.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(text_effects, vec!["saved new draft"]);
    assert_eq!(ctrl.current_draft(), "saved new draft");

    // Running /archive while a send is in flight (`sending == true`) on an existing thread
    // clears "/archive" and still reconciles & notifies even though apply_action(Archive)
    // returns early while busy.
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::Open("t-1".into())));
    let _ = ctrl.handle_event(AgentEvent::Resumed(super::types::ResumedThread {
        thread: "t-1".into(),
        title: "First".into(),
        cwd: "/home/person".into(),
        instance: None,
        harness_name: None,
        model: None,
        effort: None,
        mode: None,
        working: false,
        turns: Vec::new(),
    }));
    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("in flight".into()));
    let _ = ctrl.handle_intent(AgentIntent::Enter);
    assert!(ctrl.state().sending);
    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("/archive".into()));
    let effects = ctrl.handle_intent(AgentIntent::Enter);
    assert_eq!(ctrl.current_draft(), "");
    assert!(effects.contains(&AgentEffect::SetComposerText(String::new())));
    assert!(effects.contains(&AgentEffect::SyncComposerMenu {
        list_open: false,
        rail_open: false,
    }));
    assert!(effects.contains(&AgentEffect::SyncAgentView));
    assert!(effects.contains(&AgentEffect::NotifyDrawer));
}

#[test]
fn draft_changed_never_emits_focus_effects() {
    let mut ctrl = connected_controller();
    let _ = ctrl.handle_intent(AgentIntent::DrawerOpened);
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::New));

    for text in ["/", "/model ", "hello", ""] {
        let effects = ctrl.handle_intent(AgentIntent::DraftChanged(text.into()));
        assert!(
            !effects.iter().any(|e| matches!(e, AgentEffect::Focus(_))),
            "DraftChanged({text:?}) should not emit Focus"
        );
    }
}

#[test]
fn closed_drawer_ignores_catalog_fetches_on_status_change() {
    let mut ctrl = connected_controller();
    let _ = ctrl.handle_intent(AgentIntent::DrawerOpened);
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::New));
    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("/".into()));
    assert!(ctrl.menu().is_some());

    let _ = ctrl.handle_intent(AgentIntent::DrawerClosed);
    assert!(!ctrl.drawer_up());
    assert!(ctrl.menu().is_none());

    let effects = ctrl.handle_event(AgentEvent::Status(status(false, true)));
    assert!(!has_command(&effects, |cmd| matches!(
        cmd,
        AgentCommand::FetchCommands { .. } | AgentCommand::FetchModes { .. }
    )));
}

#[test]
fn sign_in_completion_returns_keyboard_focus_to_open_drawer() {
    let mut ctrl = AgentController::new(true);
    let _ = ctrl.handle_event(AgentEvent::Connected {
        status: status(false, false),
        resumed: None,
        preserved_thread: None,
        resume_error: None,
    });
    let _ = ctrl.handle_intent(AgentIntent::DrawerOpened);

    let launch = ctrl.handle_intent(AgentIntent::Action(ThreadAction::SignIn));
    assert!(launch.contains(&AgentEffect::AgentKeyboard(false)));
    assert!(launch.contains(&AgentEffect::LaunchSignIn));

    let completed = ctrl.handle_event(AgentEvent::Offer(Offer {
        instance: None,
        free_hosted_models: false,
        ..sample_offer()
    }));
    assert!(!ctrl.state().needs_model_choice());
    assert!(!ctrl.state().sign_in_launched);
    assert!(completed.contains(&AgentEffect::Focus(FocusTarget::Composer)));
    assert!(
        completed.contains(&AgentEffect::AgentKeyboard(true)),
        "expected AgentKeyboard(true) after sign-in completes, got {completed:?}"
    );
}

#[test]
fn a_pick_from_the_picker_sets_the_thread_and_leaves_the_message_box() {
    use crate::slash::Run;

    let mut ctrl = connected_controller();
    let mut asked = ctrl.handle_intent(AgentIntent::DrawerOpened);
    asked.extend(ctrl.handle_intent(AgentIntent::Action(ThreadAction::New)));

    // By the time the picker is up Lever has been asked for what it lists,
    // and is not asked again each time the picker opens.
    asked.extend(ctrl.handle_intent(AgentIntent::PickerOpened));
    let fetches = asked
        .iter()
        .filter(|e| matches!(e, AgentEffect::SendLeverCommand(AgentCommand::FetchModes { .. })))
        .count();
    assert_eq!(fetches, 1);
    let again = ctrl.handle_intent(AgentIntent::PickerOpened);
    assert!(!has_command(&again, |c| matches!(c, AgentCommand::FetchModes { .. })));
    let _ = ctrl.handle_event(AgentEvent::Offer(sample_offer()));

    // What the person has typed stays through a pick, and no list of effort
    // levels takes the box over.
    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("half a thought".into()));
    let picked = ctrl.handle_intent(AgentIntent::Pick(Run::PickModel("acme/large".into())));
    assert!(!picked.iter().any(|e| matches!(e, AgentEffect::SetComposerText(_))));
    assert_eq!(ctrl.current_draft(), "half a thought");
    assert_eq!(ctrl.state().shown_model().as_deref(), Some("acme/large"));
    assert!(has_command(
        &picked,
        |c| matches!(c, AgentCommand::FetchEfforts { model, .. } if model == "acme/large")
    ));
    let _ = ctrl.handle_event(AgentEvent::Efforts {
        instance: None,
        model: "acme/large".into(),
        efforts: vec![EffortInfo {
            id: "high".into(),
            name: "High".into(),
        }],
    });
    assert_eq!(ctrl.current_draft(), "half a thought");
    assert!(ctrl.menu().is_none());

    let _ = ctrl.handle_intent(AgentIntent::Pick(Run::PickEffort("high".into())));
    assert_eq!(ctrl.state().shown_effort().as_deref(), Some("high"));
    let _ = ctrl.handle_intent(AgentIntent::Pick(Run::PickMode("full-access".into())));
    assert_eq!(ctrl.state().shown_mode().as_deref(), Some("full-access"));
    assert_eq!(ctrl.current_draft(), "half a thought");

    // The same pick typed as a command still empties the box.
    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("/model acme/small".into()));
    let typed = ctrl.handle_intent(AgentIntent::Enter);
    assert!(
        typed
            .iter()
            .any(|e| matches!(e, AgentEffect::SetComposerText(text) if text.is_empty()))
    );
}

#[test]
fn the_open_picker_asks_for_effort_levels_once_the_harness_says_the_threads_model() {
    let mut ctrl = connected_controller();
    let _ = ctrl.handle_intent(AgentIntent::DrawerOpened);
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::New));

    // A new thread has no Model until the harness says what it offers, so
    // the picker has no Model to ask the effort levels of as it opens.
    let opened = ctrl.handle_intent(AgentIntent::PickerOpened);
    assert_eq!(ctrl.state().shown_model(), None);
    assert!(!has_command(&opened, |c| matches!(
        c,
        AgentCommand::FetchEfforts { .. }
    )));

    let offered = ctrl.handle_event(AgentEvent::Offer(sample_offer()));
    assert!(has_command(
        &offered,
        |c| matches!(c, AgentCommand::FetchEfforts { model, .. } if model == "acme/small")
    ));
    // Once: what the harness offers arriving again asks nothing more.
    let again = ctrl.handle_event(AgentEvent::Offer(sample_offer()));
    assert!(!has_command(&again, |c| matches!(c, AgentCommand::FetchEfforts { .. })));
}

#[test]
fn controller_scopes_catalog_fetches_to_active_thread_instance() {
    let mut ctrl = AgentController::new(true);
    let mut st = status(true, true);
    st.harnesses = vec!["Inst A".into(), "Inst B".into()];
    st.harness_ids = vec!["inst-a".into(), "inst-b".into()];
    let _ = ctrl.handle_event(AgentEvent::Connected {
        status: st,
        resumed: Some(crate::agent::types::ResumedThread {
            thread: "t-b".into(),
            title: "Thread B".into(),
            cwd: "/tmp".into(),
            instance: Some("inst-b".into()),
            harness_name: Some("Inst B".into()),
            model: Some("b/model-1".into()),
            effort: None,
            mode: Some("ask-first".into()),
            working: false,
            turns: Vec::new(),
        }),
        preserved_thread: None,
        resume_error: None,
    });
    let mut effects = ctrl.handle_intent(AgentIntent::DrawerOpened);
    effects.extend(ctrl.handle_intent(AgentIntent::PickerOpened));
    assert!(
        has_command(&effects, |c| matches!(
            c,
            AgentCommand::FetchModes {
                instance: Some(id),
                ..
            } if id == "inst-b"
        )),
        "expected FetchModes scoped to inst-b, got {effects:?}"
    );
    assert!(
        has_command(&effects, |c| matches!(
            c,
            AgentCommand::FetchEfforts {
                instance: Some(id),
                model,
            } if id == "inst-b" && model == "b/model-1"
        )),
        "expected FetchEfforts scoped to inst-b, got {effects:?}"
    );
}

#[test]
fn a_picker_that_is_put_away_asks_for_no_effort_levels() {
    let mut ctrl = connected_controller();
    let _ = ctrl.handle_intent(AgentIntent::DrawerOpened);
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::New));
    let _ = ctrl.handle_intent(AgentIntent::PickerOpened);
    let _ = ctrl.handle_intent(AgentIntent::PickerClosed);
    let offered = ctrl.handle_event(AgentEvent::Offer(sample_offer()));
    assert!(!has_command(&offered, |c| matches!(
        c,
        AgentCommand::FetchEfforts { .. }
    )));
}

#[test]
fn opening_the_picker_again_asks_again_for_what_could_not_be_had() {
    let mut ctrl = connected_controller();
    let mut first = ctrl.handle_intent(AgentIntent::DrawerOpened);
    first.extend(ctrl.handle_intent(AgentIntent::Action(ThreadAction::New)));
    first.extend(ctrl.handle_intent(AgentIntent::PickerOpened));
    let fetches = |effects: &[AgentEffect]| {
        effects
            .iter()
            .filter(|e| matches!(e, AgentEffect::SendLeverCommand(AgentCommand::FetchModes { .. })))
            .count()
    };
    assert_eq!(fetches(&first), 1);

    let _ = ctrl.handle_event(AgentEvent::Error {
        code: "harness".into(),
        message: "The harness did not answer.".into(),
        request: None,
    });
    assert!(ctrl.state().modes_error.is_some());
    // While the picker stays up it shows what went wrong and asks no more.
    assert_eq!(fetches(&ctrl.handle_intent(AgentIntent::PickerOpened)), 0);

    // Put away and opened again, it asks once more.
    let mut second = ctrl.handle_intent(AgentIntent::PickerClosed);
    second.extend(ctrl.handle_intent(AgentIntent::PickerOpened));
    assert_eq!(fetches(&second), 1);
    assert!(ctrl.state().modes_error.is_none());
}

#[test]
fn the_drawer_learns_where_home_is_once_a_connection_so_folders_show_under_it() {
    let mut ctrl = connected_controller();
    let opened = ctrl.handle_intent(AgentIntent::DrawerOpened);
    let asks = |effects: &[AgentEffect]| {
        effects
            .iter()
            .filter(|e| matches!(e, AgentEffect::SendLeverCommand(AgentCommand::ListDirs { path: None })))
            .count()
    };
    assert_eq!(asks(&opened), 1);
    // Not again while the answer is on its way, nor once it has come.
    assert_eq!(asks(&ctrl.handle_intent(AgentIntent::Action(ThreadAction::New))), 0);
    let _ = ctrl.handle_event(AgentEvent::Dirs(DirListing {
        path: "/home/crowbar".into(),
        home: "/home/crowbar".into(),
        parent: Some("/home".into()),
        entries: Vec::new(),
    }));
    assert_eq!(ctrl.project().browse_home.as_deref(), Some("/home/crowbar"));
    // A list that was not asked for by the project popup opens nothing.
    assert!(!ctrl.project_form_open());
    assert!(ctrl.project().browse_dir.is_none());
    assert_eq!(asks(&ctrl.handle_intent(AgentIntent::Action(ThreadAction::List))), 0);

    // The answer counts when it comes with the drawer put away, too.
    let mut away = connected_controller();
    let _ = away.handle_event(AgentEvent::Dirs(DirListing {
        path: "/home/crowbar".into(),
        home: "/home/crowbar".into(),
        parent: Some("/home".into()),
        entries: Vec::new(),
    }));
    assert_eq!(away.project().browse_home.as_deref(), Some("/home/crowbar"));
    assert_eq!(asks(&away.handle_intent(AgentIntent::DrawerOpened)), 0);
    // Put away and summoned again, the drawer still knows.
    let _ = away.handle_intent(AgentIntent::DrawerClosed);
    assert_eq!(asks(&away.handle_intent(AgentIntent::DrawerOpened)), 0);
    assert_eq!(away.project().browse_home.as_deref(), Some("/home/crowbar"));
}

#[test]
fn clipboard_share_controls_bind_new_threads_attach_once_and_revoke_in_one_click() {
    use super::controller::{ClipboardShareMode, ShareGrant, ShareMenuKind};
    use crate::compositor::ShareAllowance;

    let mut ctrl = connected_controller();
    let _ = ctrl.handle_intent(AgentIntent::DrawerOpened);
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::New));

    // New thread: picking Clipboard Allowance stages it locally, grants pending key on send,
    // and binds the Fulcrum allowance to the real thread ID once Lever replies `Sent`.
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::ToggleShareMenu));
    assert_eq!(ctrl.render_snapshot().share_menu, Some(ShareMenuKind::Clipboard));
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::PickClipboardShare(
        ClipboardShareMode::Allowance,
    )));
    assert_eq!(ctrl.render_snapshot().share_menu, None);
    assert_eq!(ctrl.current_clipboard_share(), ClipboardShareMode::Allowance);

    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("check what I copied".into()));
    let send_effects = ctrl.handle_intent(AgentIntent::Enter);
    let pending_key = send_effects
        .iter()
        .find_map(|e| match e {
            AgentEffect::SendWithShare {
                grants,
                command: AgentCommand::Send { shares, .. },
            } if grants.len() == 1 => {
                let grant = &grants[0];
                assert_eq!(grant.kind, "clipboard");
                assert_eq!(grant.scope, "allowance");
                assert_eq!(shares.len(), 1);
                assert_eq!(shares[0].share_thread.as_deref(), Some(grant.thread.as_str()));
                Some(grant.thread.clone())
            }
            _ => None,
        })
        .expect("new-thread send with clipboard allowance must emit SendWithShare");

    let sent_effects = ctrl.handle_event(AgentEvent::Sent {
        thread: "t-real".into(),
        turn: 1,
    });
    assert!(sent_effects.iter().any(|e| matches!(
        e,
        AgentEffect::BindShare { from, thread } if from == &pending_key && thread == "t-real"
    )));

    // Fulcrum announces the live allowance -> Mark becomes Looking once idle, and active chip shows Allowed.
    let _ = ctrl.handle_event(AgentEvent::Done {
        thread: "t-real".into(),
        turn: 1,
    });
    let _ = ctrl.handle_intent(AgentIntent::SharesChanged(vec![ShareAllowance {
        thread: "t-real".into(),
        kind: "clipboard".into(),
        target: None,
        turn_only: false,
    }]));
    assert_eq!(ctrl.state().mark, Mark::Looking);
    assert_eq!(ctrl.current_clipboard_share(), ClipboardShareMode::Allowance);

    // Next send on an already-allowed thread does NOT re-attach clipboard automatically.
    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("follow up".into()));
    let next_effects = ctrl.handle_intent(AgentIntent::Enter);
    assert!(next_effects.iter().any(|e| matches!(
        e,
        AgentEffect::SendLeverCommand(AgentCommand::Send { shares, .. }) if shares.is_empty()
    )));
    let _ = ctrl.handle_event(AgentEvent::Sent {
        thread: "t-real".into(),
        turn: 2,
    });

    // One click on the active chip revokes immediately in Fulcrum.
    let clear_effects = ctrl.handle_intent(AgentIntent::Action(ThreadAction::ClearClipboardShare));
    assert!(clear_effects.iter().any(|e| matches!(
        e,
        AgentEffect::RevokeShare { thread, kind, target, .. }
            if thread == "t-real" && kind.as_deref() == Some("clipboard") && target.is_none()
    )));

    // Turning Allowance back ON for an existing thread grants immediately and attaches on the next send only.
    let _ = ctrl.handle_intent(AgentIntent::SharesChanged(Vec::new()));
    assert_eq!(ctrl.state().mark, Mark::Working);
    let _ = ctrl.handle_event(AgentEvent::Done {
        thread: "t-real".into(),
        turn: 2,
    });
    let grant_effects = ctrl.handle_intent(AgentIntent::Action(ThreadAction::PickClipboardShare(
        ClipboardShareMode::Allowance,
    )));
    assert!(grant_effects.contains(&AgentEffect::GrantShare(ShareGrant {
        thread: "t-real".into(),
        kind: "clipboard".into(),
        target: None,
        scope: "allowance".into(),
        token: None,
    })));
    assert_eq!(
        ctrl.current_clipboard_share(),
        ClipboardShareMode::Allowance,
        "optimistic pending allowance must be reflected before SharesChanged returns"
    );

    // An unrelated/stale `SharesChanged([])` arriving before Fulcrum processes
    // this grant must NOT clear the pending allowance or defeat quick Enter/Clear.
    let _ = ctrl.handle_intent(AgentIntent::SharesChanged(Vec::new()));
    assert_eq!(
        ctrl.current_clipboard_share(),
        ClipboardShareMode::Allowance,
        "stale empty SharesChanged must not clear an in-flight GrantShare"
    );

    // Quick Enter BEFORE confirming SharesChanged arrives still attaches the clipboard and
    // routes Send through the serialized share worker so it waits for GrantShare.
    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("quick send after allow".into()));
    let quick_send = ctrl.handle_intent(AgentIntent::Enter);
    assert!(quick_send.iter().any(|e| matches!(
        e,
        AgentEffect::SendWithShare {
            grants,
            command: AgentCommand::Send { shares, .. },
        } if grants.is_empty() && shares.len() == 1 && shares[0].scope == "allowance"
    )));

    // Turning Allowance off BEFORE SharesChanged arrives still emits RevokeShare
    // (ordered strictly after GrantShare on the serialized worker).
    let off_before_ack = ctrl.handle_intent(AgentIntent::Action(ThreadAction::ClearClipboardShare));
    assert!(off_before_ack.iter().any(|e| matches!(
        e,
        AgentEffect::RevokeShare { thread, kind, target, .. }
            if thread == "t-real" && kind.as_deref() == Some("clipboard") && target.is_none()
    )));
    assert_eq!(ctrl.current_clipboard_share(), ClipboardShareMode::Off);

    // An existing-thread Once send whose Lever `Send` fails revokes its unused grant.
    let _ = ctrl.handle_event(AgentEvent::Sent {
        thread: "t-real".into(),
        turn: 3,
    });
    let _ = ctrl.handle_event(AgentEvent::Done {
        thread: "t-real".into(),
        turn: 3,
    });
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::PickClipboardShare(
        ClipboardShareMode::Once,
    )));
    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("will fail".into()));
    let _ = ctrl.handle_intent(AgentIntent::Enter);
    let err_effects = ctrl.handle_event(AgentEvent::Error {
        code: "working".into(),
        message: "already working".into(),
        request: None,
    });
    assert!(err_effects.iter().any(|e| matches!(
        e,
        AgentEffect::RevokeShare { thread, kind, target, .. }
            if thread == "t-real" && kind.as_deref() == Some("clipboard") && target.is_none()
    )));

    // Re-picking Allowance on an already-allowed thread must NOT stick in
    // `pending_clipboard_allowance` if Fulcrum coalesces the no-op grant.
    let _ = ctrl.handle_intent(AgentIntent::SharesChanged(vec![ShareAllowance {
        thread: "t-real".into(),
        kind: "clipboard".into(),
        target: None,
        turn_only: false,
    }]));
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::PickClipboardShare(
        ClipboardShareMode::Allowance,
    )));
    // Fulcrum sends no SharesChanged (coalesced), then later revokes (SharesChanged([])).
    let _ = ctrl.handle_intent(AgentIntent::SharesChanged(Vec::new()));
    assert_eq!(
        ctrl.current_clipboard_share(),
        ClipboardShareMode::Off,
        "re-picking Allowance on an already-allowed thread must not leave a stale pending allowance"
    );

    // Archiving a thread clears any in-flight `pending_clipboard_allowance` so
    // it does not leak if the thread is later unarchived/reopened. It is
    // cleared once Lever says the thread is archived: until then the thread
    // may yet stay.
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::PickClipboardShare(
        ClipboardShareMode::Allowance,
    )));
    assert_eq!(ctrl.current_clipboard_share(), ClipboardShareMode::Allowance);
    let asked = ctrl.handle_intent(AgentIntent::Action(ThreadAction::Archive));
    assert!(!asked.iter().any(|e| matches!(e, AgentEffect::RevokeShare { .. })));
    let archive_effects = ctrl.handle_event(AgentEvent::Lifecycle {
        thread: "t-real".into(),
        deleted: false,
        warning: None,
    });
    assert!(archive_effects.iter().any(|e| matches!(
        e,
        AgentEffect::RevokeShare { thread, kind, target, .. }
            if thread == "t-real" && kind.is_none() && target.is_none()
    )));
    assert_eq!(
        ctrl.current_clipboard_share(),
        ClipboardShareMode::Off,
        "archiving a thread must clear pending_clipboard_allowance"
    );
}

#[test]
fn inline_share_card_grants_before_answering_handles_alt_digits_and_surfaces_failures() {
    use super::types::{ResumedThread, ShareRequest, Turn, TurnState};

    let mut ctrl = connected_controller();
    let _ = ctrl.handle_intent(AgentIntent::DrawerOpened);
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::Open("t-clip".into())));
    let _ = ctrl.handle_event(AgentEvent::Resumed(ResumedThread {
        thread: "t-clip".into(),
        title: "Clipboard".into(),
        cwd: "/home/person".into(),
        instance: None,
        harness_name: None,
        model: None,
        effort: None,
        mode: Some("ask-first".into()),
        working: true,
        turns: vec![Turn {
            turn: 1,
            message: "read it".into(),
            context: None,
            shares: Vec::new(),
            acts: Vec::new(),
            notes: Vec::new(),
            requests: Vec::new(),
            share_requests: vec![ShareRequest {
                id: "sh-1".into(),
                kind: "selection".into(),
                target: None,
                label: None,
                state: RequestState::Waiting,
                answer: None,
                sending: None,
                error: None,
            }],
            subagents: Vec::new(),
            mode: Some("ask-first".into()),
            answer: String::new(),
            state: TurnState::Working,
            started: None,
            ended: None,
            from_harness: false,
            from_wait: false,
            steered: Vec::new(),
            queued: Vec::new(),
        }],
    }));
    assert!(ctrl.state().waiting());
    assert!(ctrl.state().can_stop());

    // Alt+2 (`Allow for this thread`) emits AnswerShareWithGrant granting clipboard allowance first.
    let effects = ctrl.handle_intent(AgentIntent::AnswerWaiting(1));
    assert!(effects.iter().any(|e| matches!(
        e,
        AgentEffect::AnswerShareWithGrant {
            grant: Some(g),
            thread,
            request,
            answer,
        } if g.thread == "t-clip"
            && g.kind == "clipboard"
            && g.scope == "allowance"
            && thread == "t-clip"
            && request == "sh-1"
            && answer == "allowance"
    )));

    // If Fulcrum refuses the grant (e.g. locked), the card clears `sending` and shows the error.
    let _ = ctrl.handle_intent(AgentIntent::ShareGrantFailed {
        thread: Some("t-clip".into()),
        request: Some("sh-1".into()),
        kind: Some("clipboard".into()),
        target: None,
        message: "Desktop is locked.".into(),
    });
    let card = &ctrl.state().turns[0].share_requests[0];
    assert!(card.sending.is_none());
    assert_eq!(card.error.as_deref(), Some("Desktop is locked."));

    // Answering "no" (`Not now`) sends no Fulcrum grant.
    let no_effects = ctrl.handle_intent(AgentIntent::AnswerShare {
        request: "sh-1".into(),
        answer: "no".into(),
    });
    assert!(no_effects.iter().any(|e| matches!(
        e,
        AgentEffect::AnswerShareWithGrant {
            grant: None,
            request,
            answer,
            ..
        } if request == "sh-1" && answer == "no"
    )));

    // If Stop/disconnect wins the race and Lever returns `no-request` after the
    // shell queued a Fulcrum grant for an inline card, the shell revokes it.
    let _ = ctrl.handle_event(AgentEvent::ShareRequest {
        thread: "t-clip".into(),
        turn: 1,
        request: ShareRequest {
            id: "sh-race".into(),
            kind: "clipboard".into(),
            target: None,
            label: None,
            state: RequestState::Waiting,
            answer: None,
            sending: None,
            error: None,
        },
    });
    let _ = ctrl.handle_intent(AgentIntent::AnswerShare {
        request: "sh-race".into(),
        answer: "once".into(),
    });
    let race_effects = ctrl.handle_event(AgentEvent::Error {
        code: "no-request".into(),
        message: "That share request no longer waits.".into(),
        request: Some("sh-race".into()),
    });
    assert!(race_effects.iter().any(|e| matches!(
        e,
        AgentEffect::RevokeShare { thread, kind, target, .. }
            if thread == "t-clip" && kind.as_deref() == Some("clipboard") && target.is_none()
    )));

    // Share card clicked FIRST (slow path via Fulcrum worker), permission card
    // clicked SECOND (fast path directly to Lever): when the permission card's
    // `no-request` arrives first, OR an unrelated composer `not-shared` arrives,
    // neither may revoke or remove the Share card's pending grant.
    let _ = ctrl.handle_event(AgentEvent::ShareRequest {
        thread: "t-clip".into(),
        turn: 1,
        request: ShareRequest {
            id: "sh-second".into(),
            kind: "clipboard".into(),
            target: None,
            label: None,
            state: RequestState::Waiting,
            answer: None,
            sending: None,
            error: None,
        },
    });
    let _ = ctrl.handle_event(AgentEvent::Request {
        thread: "t-clip".into(),
        turn: 1,
        request: super::types::Request {
            id: "req-perm".into(),
            act: None,
            subagent: None,
            kind: "shell".into(),
            title: "Run command".into(),
            detail: String::new(),
            path: None,
            answers: vec![super::types::RequestAnswer {
                answer: "once".into(),
                name: "Once".into(),
            }],
            questions: Vec::new(),
            state: RequestState::Waiting,
            answer: None,
            sending: None,
        },
    });
    let _ = ctrl.handle_intent(AgentIntent::AnswerShare {
        request: "sh-second".into(),
        answer: "once".into(),
    });
    let _ = ctrl.handle_intent(AgentIntent::AnswerRequest {
        request: "req-perm".into(),
        answer: "once".into(),
    });
    // Permission card error (request: None) arrives BEFORE Share card settles.
    let perm_err = ctrl.handle_event(AgentEvent::Error {
        code: "no-request".into(),
        message: "Permission request no longer waits.".into(),
        request: None,
    });
    assert!(
        !perm_err.iter().any(|e| matches!(e, AgentEffect::RevokeShare { .. })),
        "out-of-order permission card no-request must not revoke a Share card's grant"
    );
    // Unrelated composer `not-shared` error (request: None) must NOT remove `sh-second`.
    let send_err = ctrl.handle_event(AgentEvent::Error {
        code: "not-shared".into(),
        message: "Fulcrum has no active clipboard share for this message.".into(),
        request: None,
    });
    assert!(!send_err.iter().any(|e| matches!(e, AgentEffect::RevokeShare { .. })));
    // Now `sh-second` itself fails with its own exact request ID -> MUST revoke!
    let exact_err = ctrl.handle_event(AgentEvent::Error {
        code: "no-request".into(),
        message: "That share request no longer waits.".into(),
        request: Some("sh-second".into()),
    });
    assert!(
        exact_err.iter().any(|e| matches!(
            e,
            AgentEffect::RevokeShare { thread, kind, target, .. }
                if thread == "t-clip" && kind.as_deref() == Some("clipboard") && target.is_none()
        )),
        "exact request-id match must still revoke sh-second after unrelated errors"
    );

    // A correlated error for one Share card (`sh-a`) must clear `sending` ONLY
    // on `sh-a` (keeping `sh-b` in-flight) AND must NOT revoke clipboard when a
    // newer Allowance is now active on the same thread.
    let _ = ctrl.handle_event(AgentEvent::ShareRequest {
        thread: "t-clip".into(),
        turn: 1,
        request: ShareRequest {
            id: "sh-a".into(),
            kind: "clipboard".into(),
            target: None,
            label: None,
            state: RequestState::Waiting,
            answer: None,
            sending: None,
            error: None,
        },
    });
    let _ = ctrl.handle_event(AgentEvent::ShareRequest {
        thread: "t-clip".into(),
        turn: 1,
        request: ShareRequest {
            id: "sh-b".into(),
            kind: "selection".into(),
            target: None,
            label: None,
            state: RequestState::Waiting,
            answer: None,
            sending: None,
            error: None,
        },
    });
    let _ = ctrl.handle_intent(AgentIntent::AnswerShare {
        request: "sh-a".into(),
        answer: "once".into(),
    });
    let _ = ctrl.handle_intent(AgentIntent::AnswerShare {
        request: "sh-b".into(),
        answer: "allowance".into(),
    });
    // Suppose the thread now holds a live clipboard Allowance from `sh-b`.
    let _ = ctrl.handle_intent(AgentIntent::SharesChanged(vec![crate::compositor::ShareAllowance {
        thread: "t-clip".into(),
        kind: "clipboard".into(),
        target: None,
        turn_only: false,
    }]));
    let sh_a_err = ctrl.handle_event(AgentEvent::Error {
        code: "no-request".into(),
        message: "That share request no longer waits.".into(),
        request: Some("sh-a".into()),
    });
    assert!(
        !sh_a_err
            .iter()
            .any(|e| matches!(e, AgentEffect::RevokeShare { token: None, .. })),
        "failed earlier one-shot card must not emit an untokened revoke that wipes a newer active Allowance"
    );
    assert!(
        sh_a_err.iter().any(|e| matches!(
            e,
            AgentEffect::RevokeShare {
                thread,
                kind,
                target,
                token,
            } if thread == "t-clip"
                && kind.as_deref() == Some("clipboard")
                && target.is_none()
                && token.as_deref() == Some("sh-a")
        )),
        "failed earlier one-shot card should clean up only its own token"
    );
    let share_reqs = &ctrl.state().turns[0].share_requests;
    let card_a = share_reqs.iter().find(|r| r.id == "sh-a").unwrap();
    let card_b = share_reqs.iter().find(|r| r.id == "sh-b").unwrap();
    assert!(card_a.sending.is_none(), "sh-a must clear sending on its own error");
    assert!(card_a.error.is_some(), "sh-a must surface its own error");
    assert_eq!(
        card_b.sending.as_deref(),
        Some("allowance"),
        "sh-a's correlated error must not clear sh-b's sending state"
    );

    // Settle `sh-b` before starting the next sub-scenario.
    let _ = ctrl.handle_event(AgentEvent::ShareRequest {
        thread: "t-clip".into(),
        turn: 1,
        request: ShareRequest {
            id: "sh-b".into(),
            kind: "selection".into(),
            target: None,
            label: None,
            state: RequestState::Answered,
            answer: Some("allowance".into()),
            sending: None,
            error: None,
        },
    });

    // Conversely, if a Share card (`sh-own`) itself grants an Allowance and
    // Fulcrum's `SharesChanged` arrives BEFORE Lever returns `no-request` for
    // `sh-own`, `sh-own`'s cleanup MUST revoke its own orphaned Allowance!
    let _ = ctrl.handle_intent(AgentIntent::SharesChanged(Vec::new()));
    let _ = ctrl.handle_event(AgentEvent::ShareRequest {
        thread: "t-clip".into(),
        turn: 1,
        request: ShareRequest {
            id: "sh-own".into(),
            kind: "clipboard".into(),
            target: None,
            label: None,
            state: RequestState::Waiting,
            answer: None,
            sending: None,
            error: None,
        },
    });
    let _ = ctrl.handle_intent(AgentIntent::AnswerShare {
        request: "sh-own".into(),
        answer: "allowance".into(),
    });
    let _ = ctrl.handle_intent(AgentIntent::SharesChanged(vec![crate::compositor::ShareAllowance {
        thread: "t-clip".into(),
        kind: "clipboard".into(),
        target: None,
        turn_only: false,
    }]));
    let own_err = ctrl.handle_event(AgentEvent::Error {
        code: "no-request".into(),
        message: "That share request no longer waits.".into(),
        request: Some("sh-own".into()),
    });
    assert!(
        own_err.iter().any(|e| matches!(
            e,
            AgentEffect::RevokeShare { thread, kind, target, .. }
                if thread == "t-clip" && kind.as_deref() == Some("clipboard") && target.is_none()
        )),
        "a failed Share card must still revoke its own orphaned Allowance even after SharesChanged arrived"
    );

    // If a newer provisional Allowance (`sh-newer`) suppresses cleanup when an
    // older card (`sh-older`) fails with `no-request`, and Fulcrum then rejects
    // `sh-newer` (`ShareGrantFailed`), the controller MUST re-evaluate and
    // revoke `sh-older`'s orphaned Allowance.
    let _ = ctrl.handle_intent(AgentIntent::SharesChanged(Vec::new()));
    for id in ["sh-older", "sh-newer"] {
        let _ = ctrl.handle_event(AgentEvent::ShareRequest {
            thread: "t-clip".into(),
            turn: 1,
            request: ShareRequest {
                id: id.into(),
                kind: "clipboard".into(),
                target: None,
                label: None,
                state: RequestState::Waiting,
                answer: None,
                sending: None,
                error: None,
            },
        });
    }
    let _ = ctrl.handle_intent(AgentIntent::AnswerShare {
        request: "sh-older".into(),
        answer: "allowance".into(),
    });
    let _ = ctrl.handle_intent(AgentIntent::SharesChanged(vec![crate::compositor::ShareAllowance {
        thread: "t-clip".into(),
        kind: "clipboard".into(),
        target: None,
        turn_only: false,
    }]));
    let _ = ctrl.handle_intent(AgentIntent::AnswerShare {
        request: "sh-newer".into(),
        answer: "allowance".into(),
    });
    // `sh-older` fails while `sh-newer` is still provisional: do not revoke yet.
    let older_err = ctrl.handle_event(AgentEvent::Error {
        code: "no-request".into(),
        message: "That share request no longer waits.".into(),
        request: Some("sh-older".into()),
    });
    assert!(
        !older_err.iter().any(|e| matches!(e, AgentEffect::RevokeShare { .. })),
        "must not revoke while newer provisional card sh-newer is still in flight"
    );
    // Even if a stale empty `SharesChanged([])` arrives before `sh-newer` is
    // rejected, deferred orphan cleanup MUST survive.
    let _ = ctrl.handle_intent(AgentIntent::SharesChanged(Vec::new()));
    // Fulcrum rejects `sh-newer` -> zero holders remain, so `sh-older`'s orphaned Allowance MUST be revoked.
    let newer_failed = ctrl.handle_intent(AgentIntent::ShareGrantFailed {
        thread: Some("t-clip".into()),
        request: Some("sh-newer".into()),
        kind: Some("clipboard".into()),
        target: None,
        message: "Desktop is locked.".into(),
    });
    assert!(
        newer_failed.iter().any(|e| matches!(
            e,
            AgentEffect::RevokeShare { thread, kind, target, .. }
                if thread == "t-clip" && kind.as_deref() == Some("clipboard") && target.is_none()
        )),
        "when a newer provisional Allowance grant is rejected, any deferred orphaned Allowance must be revoked"
    );
}

#[test]
fn visual_share_pins_window_id_ignores_focus_changes_switches_targets_auto_clears_and_batches_new_thread() {
    use super::controller::{
        ClipboardShareMode, ShareGrant, ShareMenuKind, ShareScope, VisualShareMode, VisualShareTarget,
    };
    use crate::compositor::{Client, ShareAllowance, Snapshot, Workspace};

    let make_client = |id: &str, class: &str, title: &str, ws: i32| Client {
        address: id.into(),
        class: class.into(),
        title: title.into(),
        workspace: Workspace { id: ws },
        attention: false,
        fullscreen: false,
        output: "Virtual-1".into(),
        thread: None,
    };
    let editor = make_client("0x2", "com.crowbaros.Editor", "notes.md", 1);
    let terminal = make_client("0x3", "com.crowbaros.Terminal", "~/Code/crowbaros", 1);
    let agent_win = make_client("0x9", crate::drawer::WINDOW_APP_ID, "Agent", 1);

    let mut ctrl = connected_controller();
    let _ = ctrl.handle_intent(AgentIntent::DrawerOpened);
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::New));

    // Desktop snapshot: Editor is active behind the Agent's surface; Agent's own window is excluded.
    let _ = ctrl.handle_intent(AgentIntent::DesktopSnapshot {
        snapshot: Snapshot {
            workspace: 1,
            clients: vec![editor.clone(), terminal.clone(), agent_win.clone()],
            active: editor.clone(),
            connected: true,
            locked: false,
            visiting: None,
        },
        displays: vec!["Virtual-1".into(), "HDMI-A-1".into()],
    });
    let snap = ctrl.render_snapshot();
    assert_eq!(snap.shareable_windows.len(), 2, "Agent window must be excluded");
    assert_eq!(snap.shareable_displays, vec!["Virtual-1", "HDMI-A-1"]);
    assert_eq!(
        ctrl.default_visual_target(),
        Some(VisualShareTarget::Window("0x2".into()))
    );

    // Even when Fulcrum later reports `active: empty` (drawer holds keyboard focus),
    // the default target stays the active window behind the Agent's surface (`0x2`).
    let _ = ctrl.handle_intent(AgentIntent::DesktopSnapshot {
        snapshot: Snapshot {
            workspace: 1,
            clients: vec![editor.clone(), terminal.clone()],
            active: Client::default(),
            connected: true,
            locked: false,
            visiting: None,
        },
        displays: vec!["Virtual-1".into(), "HDMI-A-1".into()],
    });
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::ToggleVisualShareMenu));
    assert_eq!(ctrl.render_snapshot().share_menu, Some(ShareMenuKind::Visual));
    assert_eq!(
        ctrl.render_snapshot().visual_picker_target,
        Some(VisualShareTarget::Window("0x2".into()))
    );

    // Pin Editor (`0x2`) + Clipboard together on a new thread.
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::PickVisualShare {
        target: VisualShareTarget::Window("0x2".into()),
        scope: ShareScope::Allowance,
    }));
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::PickClipboardShare(
        ClipboardShareMode::Once,
    )));
    assert_eq!(
        ctrl.current_visual_share(),
        VisualShareMode::Allowance(VisualShareTarget::Window("0x2".into()))
    );

    // Focus moves to Terminal (`0x3`): pinned window share MUST NOT follow keyboard focus!
    let _ = ctrl.handle_intent(AgentIntent::DesktopSnapshot {
        snapshot: Snapshot {
            workspace: 1,
            clients: vec![editor.clone(), terminal.clone()],
            active: terminal.clone(),
            connected: true,
            locked: false,
            visiting: None,
        },
        displays: vec!["Virtual-1".into(), "HDMI-A-1".into()],
    });
    assert_eq!(
        ctrl.current_visual_share(),
        VisualShareMode::Allowance(VisualShareTarget::Window("0x2".into())),
        "pinned window target must never silently follow keyboard focus"
    );

    // Sending a new thread with BOTH Clipboard (once) + Window (allowance) emits
    // ONE SendWithShare carrying both grants under the SAME pending key, and BindShare on Sent!
    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("compare clipboard and editor".into()));
    let send_effects = ctrl.handle_intent(AgentIntent::Enter);
    let pending_key =
        send_effects
            .iter()
            .find_map(|e| match e {
                AgentEffect::SendWithShare {
                    grants,
                    command: AgentCommand::Send { shares, .. },
                } => {
                    assert_eq!(grants.len(), 2, "must batch clipboard and window grants atomically");
                    assert_eq!(shares.len(), 2);
                    assert_eq!(grants[0].thread, grants[1].thread);
                    assert!(grants.iter().any(|g| g.kind == "clipboard" && g.scope == "once"));
                    assert!(grants.iter().any(|g| {
                        g.kind == "window" && g.target.as_deref() == Some("0x2") && g.scope == "allowance"
                    }));
                    Some(grants[0].thread.clone())
                }
                _ => None,
            })
            .expect("new thread with clipboard + window must emit batched SendWithShare");

    let sent_effects = ctrl.handle_event(AgentEvent::Sent {
        thread: "t-vis".into(),
        turn: 1,
    });
    assert!(sent_effects.iter().any(|e| matches!(
        e,
        AgentEffect::BindShare { from, thread } if from == &pending_key && thread == "t-vis"
    )));
    let _ = ctrl.handle_event(AgentEvent::Done {
        thread: "t-vis".into(),
        turn: 1,
    });
    let _ = ctrl.handle_intent(AgentIntent::SharesChanged(vec![ShareAllowance {
        thread: "t-vis".into(),
        kind: "window".into(),
        target: Some("0x2".into()),
        turn_only: false,
    }]));
    assert_eq!(ctrl.state().mark, Mark::Looking);
    assert_eq!(
        ctrl.current_visual_share(),
        VisualShareMode::Allowance(VisualShareTarget::Window("0x2".into()))
    );

    // Quick switcher: switch to whole display `Virtual-1` -> revokes old `0x2` allowance and grants `Virtual-1`.
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::ToggleVisualShareMenu));
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::SelectVisualTarget(
        VisualShareTarget::Display("Virtual-1".into()),
    )));
    assert_eq!(
        ctrl.render_snapshot().visual_picker_target,
        Some(VisualShareTarget::Display("Virtual-1".into()))
    );
    let switch_effects = ctrl.handle_intent(AgentIntent::Action(ThreadAction::PickVisualShare {
        target: VisualShareTarget::Display("Virtual-1".into()),
        scope: ShareScope::Allowance,
    }));
    assert!(switch_effects.iter().any(|e| matches!(
        e,
        AgentEffect::RevokeShare { thread, kind, target, .. }
            if thread == "t-vis" && kind.as_deref() == Some("window") && target.as_deref() == Some("0x2")
    )));
    assert!(switch_effects.contains(&AgentEffect::GrantShare(ShareGrant {
        thread: "t-vis".into(),
        kind: "display".into(),
        target: Some("Virtual-1".into()),
        scope: "allowance".into(),
        token: None,
    })));
    assert_eq!(
        ctrl.current_visual_share(),
        VisualShareMode::Allowance(VisualShareTarget::Display("Virtual-1".into()))
    );

    // One-click toggle off revokes immediately.
    let clear_effects = ctrl.handle_intent(AgentIntent::Action(ThreadAction::ClearVisualShare));
    assert!(clear_effects.iter().any(|e| matches!(
        e,
        AgentEffect::RevokeShare { thread, kind, target, .. }
            if thread == "t-vis" && kind.as_deref() == Some("display") && target.as_deref() == Some("Virtual-1")
    )));
    let _ = ctrl.handle_intent(AgentIntent::SharesChanged(Vec::new()));
    assert_eq!(ctrl.current_visual_share(), VisualShareMode::Off);

    // Staged one-shot window share clears automatically if the pinned window closes!
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::PickVisualShare {
        target: VisualShareTarget::Window("0x2".into()),
        scope: ShareScope::Once,
    }));
    assert_eq!(
        ctrl.current_visual_share(),
        VisualShareMode::Once(VisualShareTarget::Window("0x2".into()))
    );
    let _ = ctrl.handle_intent(AgentIntent::DesktopSnapshot {
        snapshot: Snapshot {
            workspace: 1,
            clients: vec![terminal.clone()],
            active: terminal,
            connected: true,
            locked: false,
            visiting: None,
        },
        displays: vec!["Virtual-1".into()],
    });
    assert_eq!(
        ctrl.current_visual_share(),
        VisualShareMode::Off,
        "closing the pinned window must automatically clear a staged visual share"
    );
}

#[test]
fn inline_visual_share_card_grants_exact_window_or_display_target() {
    use super::types::{ResumedThread, ShareRequest, Turn, TurnState};

    let mut ctrl = connected_controller();
    let _ = ctrl.handle_intent(AgentIntent::DrawerOpened);
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::Open("t-cap".into())));
    let _ = ctrl.handle_event(AgentEvent::Resumed(ResumedThread {
        thread: "t-cap".into(),
        title: "Capture".into(),
        cwd: "/home/person".into(),
        instance: None,
        harness_name: None,
        model: None,
        effort: None,
        mode: Some("ask-first".into()),
        working: true,
        turns: vec![Turn {
            turn: 1,
            message: "look at Editor".into(),
            context: None,
            shares: Vec::new(),
            acts: Vec::new(),
            notes: Vec::new(),
            requests: Vec::new(),
            share_requests: vec![
                ShareRequest {
                    id: "sh-win".into(),
                    kind: "window".into(),
                    target: Some("0x2".into()),
                    label: Some("Editor — notes.md".into()),
                    state: RequestState::Waiting,
                    answer: None,
                    sending: None,
                    error: None,
                },
                ShareRequest {
                    id: "sh-disp".into(),
                    kind: "display".into(),
                    target: Some("Virtual-1".into()),
                    label: Some("Virtual-1".into()),
                    state: RequestState::Waiting,
                    answer: None,
                    sending: None,
                    error: None,
                },
            ],
            subagents: Vec::new(),
            mode: Some("ask-first".into()),
            answer: String::new(),
            state: TurnState::Working,
            started: None,
            ended: None,
            from_harness: false,
            from_wait: false,
            steered: Vec::new(),
            queued: Vec::new(),
        }],
    }));

    assert_eq!(
        ctrl.state().turns[0].share_requests[0].prompt_copy(),
        "The Agent wants to capture Editor — notes.md."
    );
    assert_eq!(
        ctrl.state().turns[0].share_requests[1].prompt_copy(),
        "The Agent wants to capture display Virtual-1."
    );

    let win_effects = ctrl.handle_intent(AgentIntent::AnswerShare {
        request: "sh-win".into(),
        answer: "allowance".into(),
    });
    assert!(win_effects.iter().any(|e| matches!(
        e,
        AgentEffect::AnswerShareWithGrant {
            grant: Some(g),
            thread,
            request,
            answer,
        } if g.thread == "t-cap"
            && g.kind == "window"
            && g.target.as_deref() == Some("0x2")
            && g.scope == "allowance"
            && thread == "t-cap"
            && request == "sh-win"
            && answer == "allowance"
    )));

    let disp_effects = ctrl.handle_intent(AgentIntent::AnswerShare {
        request: "sh-disp".into(),
        answer: "once".into(),
    });
    assert!(disp_effects.iter().any(|e| matches!(
        e,
        AgentEffect::AnswerShareWithGrant {
            grant: Some(g),
            thread,
            request,
            answer,
        } if g.thread == "t-cap"
            && g.kind == "display"
            && g.target.as_deref() == Some("Virtual-1")
            && g.scope == "once"
            && g.token.as_deref() == Some("sh-disp")
            && thread == "t-cap"
            && request == "sh-disp"
            && answer == "once"
    )));
}

/// What a window card's answer leaves in Fulcrum once Lever has settled the
/// card (issue #613): an allowance the person made on a card Lever answered
/// holds into the thread's next turn, a one-time grant is dropped whether or
/// not its act used it, and an answer that crosses the card's withdrawal
/// grants nothing.
#[test]
fn a_window_cards_grant_holds_once_answered_and_is_revoked_when_its_answer_crosses_the_withdrawal() {
    use super::types::{RequestView, ResumedThread, ShareRequest, share_request_view};

    let card = |id: &str, target: &str| ShareRequest {
        id: id.into(),
        kind: "window".into(),
        target: Some(target.into()),
        label: Some("Calc".into()),
        state: RequestState::Waiting,
        answer: None,
        sending: None,
        error: None,
    };
    let settled = |id: &str, target: &str, state: RequestState, answer: Option<&str>| AgentEvent::ShareRequest {
        thread: "t-calc".into(),
        turn: 1,
        request: ShareRequest {
            state,
            answer: answer.map(str::to_string),
            ..card(id, target)
        },
    };
    let view = |ctrl: &AgentController, id: &str| {
        let turn = &ctrl.state().turns[0];
        share_request_view(&turn.state, turn.share_requests.iter().find(|r| r.id == id).unwrap())
    };
    let revokes = |effects: &[AgentEffect]| -> Vec<(Option<String>, Option<String>)> {
        effects
            .iter()
            .filter_map(|e| match e {
                AgentEffect::RevokeShare { target, token, .. } => Some((target.clone(), token.clone())),
                _ => None,
            })
            .collect()
    };

    let mut ctrl = connected_controller();
    let _ = ctrl.handle_intent(AgentIntent::DrawerOpened);
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::Open("t-calc".into())));
    let _ = ctrl.handle_event(AgentEvent::Resumed(ResumedThread {
        thread: "t-calc".into(),
        title: "Calc".into(),
        cwd: "/home/person".into(),
        instance: None,
        harness_name: None,
        model: None,
        effort: None,
        mode: Some("ask-first".into()),
        working: true,
        turns: vec![Turn {
            turn: 1,
            message: "look at Calc".into(),
            context: None,
            shares: Vec::new(),
            acts: Vec::new(),
            notes: Vec::new(),
            requests: Vec::new(),
            share_requests: vec![
                card("sh-allow", "0x11d"),
                card("sh-once", "0x12"),
                card("sh-late", "0x13"),
            ],
            subagents: Vec::new(),
            mode: Some("ask-first".into()),
            answer: String::new(),
            state: TurnState::Working,
            started: None,
            ended: None,
            from_harness: false,
            from_wait: false,
            steered: Vec::new(),
            queued: Vec::new(),
        }],
    }));

    // 1. "Allow in thread": Fulcrum holds the allowance, and Lever answers
    //    the card though the read it let through failed. The card shows the
    //    choice, nothing is revoked, and the allowance outlives the turn.
    let _ = ctrl.handle_intent(AgentIntent::AnswerShare {
        request: "sh-allow".into(),
        answer: "allowance".into(),
    });
    let calc_allowed = vec![crate::compositor::ShareAllowance {
        thread: "t-calc".into(),
        kind: "window".into(),
        target: Some("0x11d".into()),
        turn_only: false,
    }];
    let granted = ctrl.handle_intent(AgentIntent::SharesChanged(calc_allowed.clone()));
    let answered = ctrl.handle_event(settled("sh-allow", "0x11d", RequestState::Answered, Some("allowance")));
    assert_eq!(
        view(&ctrl, "sh-allow"),
        RequestView::Answered("Allowed for this thread".into())
    );
    let ended = ctrl.handle_event(AgentEvent::Done {
        thread: "t-calc".into(),
        turn: 1,
    });
    let next = ctrl.handle_intent(AgentIntent::SharesChanged(calc_allowed));
    for effects in [&granted, &answered, &ended, &next] {
        assert!(revokes(effects).is_empty(), "the allowance is kept: {effects:?}");
    }
    assert!(ctrl.state().has_allowance("t-calc", "window", Some("0x11d")));

    // 2. "Share once" on a card Lever answered: the one-time grant serves
    //    that card alone, so any of it its act left unused is dropped.
    let _ = ctrl.handle_intent(AgentIntent::AnswerShare {
        request: "sh-once".into(),
        answer: "once".into(),
    });
    let once = ctrl.handle_event(settled("sh-once", "0x12", RequestState::Answered, Some("once")));
    assert_eq!(
        revokes(&once),
        vec![(Some("0x12".to_string()), Some("sh-once".to_string()))],
        "only the card's own one-time grant goes"
    );

    // 3. The card is withdrawn as the person answers it: the grant the shell
    //    made is revoked, the card reads Withdrawn, and Lever's `no-request`
    //    for the late answer revokes nothing more.
    let _ = ctrl.handle_intent(AgentIntent::AnswerShare {
        request: "sh-late".into(),
        answer: "allowance".into(),
    });
    let withdrawn = ctrl.handle_event(settled("sh-late", "0x13", RequestState::Withdrawn, None));
    assert_eq!(revokes(&withdrawn), vec![(Some("0x13".to_string()), None)]);
    assert_eq!(view(&ctrl, "sh-late"), RequestView::Withdrawn);
    let late = ctrl.handle_event(AgentEvent::Error {
        code: "no-request".into(),
        message: "That share request no longer waits.".into(),
        request: Some("sh-late".into()),
    });
    assert!(revokes(&late).is_empty(), "{late:?}");
    assert_eq!(view(&ctrl, "sh-late"), RequestView::Withdrawn);
}

#[test]
fn multiple_visual_allowances_individual_revoke_workspace_default_and_sent_bind_gap() {
    use super::controller::{ClipboardShareMode, ShareScope, VisualShareMode, VisualShareTarget};
    use crate::compositor::{Client, ShareAllowance, Snapshot, Workspace};

    let make_client = |id: &str, class: &str, title: &str, ws: i32| Client {
        address: id.into(),
        class: class.into(),
        title: title.into(),
        workspace: Workspace { id: ws },
        attention: false,
        fullscreen: false,
        output: "Virtual-1".into(),
        thread: None,
    };
    let editor_w1 = make_client("0x2", "com.crowbaros.Editor", "notes.md", 1);
    let term_w1 = make_client("0x3", "com.crowbaros.Terminal", "shell", 1);

    let mut ctrl = connected_controller();
    let _ = ctrl.handle_intent(AgentIntent::DrawerOpened);
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::New));

    // Workspace 1 has Editor active.
    let _ = ctrl.handle_intent(AgentIntent::DesktopSnapshot {
        snapshot: Snapshot {
            workspace: 1,
            clients: vec![editor_w1.clone(), term_w1.clone()],
            active: editor_w1.clone(),
            connected: true,
            locked: false,
            visiting: None,
        },
        displays: vec!["Virtual-1".into()],
    });
    assert_eq!(
        ctrl.default_visual_target(),
        Some(VisualShareTarget::Window("0x2".into()))
    );

    // Switching to empty workspace 2 while drawer keeps keyboard focus (`active: default`)
    // MUST NOT default to stale window `0x2` on workspace 1 or silently fall back to display `Virtual-1`.
    let _ = ctrl.handle_intent(AgentIntent::DesktopSnapshot {
        snapshot: Snapshot {
            workspace: 2,
            clients: vec![editor_w1.clone(), term_w1.clone()],
            active: Client::default(),
            connected: true,
            locked: false,
            visiting: None,
        },
        displays: vec!["Virtual-1".into()],
    });
    assert_eq!(
        ctrl.default_visual_target(),
        None,
        "empty workspace must require explicit target selection rather than stale window or whole display"
    );

    // Back on workspace 1: start a new thread with Clipboard Allowance + Window Allowance.
    let _ = ctrl.handle_intent(AgentIntent::DesktopSnapshot {
        snapshot: Snapshot {
            workspace: 1,
            clients: vec![editor_w1, term_w1],
            active: Client::default(),
            connected: true,
            locked: false,
            visiting: None,
        },
        displays: vec!["Virtual-1".into()],
    });
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::PickClipboardShare(
        ClipboardShareMode::Allowance,
    )));
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::PickVisualShare {
        target: VisualShareTarget::Window("0x2".into()),
        scope: ShareScope::Allowance,
    }));
    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("start with allowances".into()));
    let _ = ctrl.handle_intent(AgentIntent::Enter);

    // Immediately after Sent (before BindShare/SharesChanged finishes), both allowances
    // stay visible (no Off flicker) and can be revoked immediately!
    let _ = ctrl.handle_event(AgentEvent::Sent {
        thread: "t-multi".into(),
        turn: 1,
    });
    assert_eq!(ctrl.current_clipboard_share(), ClipboardShareMode::Allowance);
    assert_eq!(
        ctrl.current_visual_share(),
        VisualShareMode::Allowance(VisualShareTarget::Window("0x2".into()))
    );
    let early_revoke = ctrl.handle_intent(AgentIntent::Action(ThreadAction::ClearClipboardShare));
    assert!(early_revoke.iter().any(|e| matches!(
        e,
        AgentEffect::RevokeShare { thread, kind, target, .. }
            if thread == "t-multi" && kind.as_deref() == Some("clipboard") && target.is_none()
    )));

    // Fulcrum reports TWO active visual allowances on `t-multi` (e.g. composer pin `0x2` + card grant `0x3`).
    let _ = ctrl.handle_intent(AgentIntent::SharesChanged(vec![
        ShareAllowance {
            thread: "t-multi".into(),
            kind: "window".into(),
            target: Some("0x2".into()),
            turn_only: false,
        },
        ShareAllowance {
            thread: "t-multi".into(),
            kind: "window".into(),
            target: Some("0x3".into()),
            turn_only: false,
        },
    ]));
    let snap = ctrl.render_snapshot();
    assert_eq!(
        snap.visual_allowances,
        vec![
            VisualShareTarget::Window("0x2".into()),
            VisualShareTarget::Window("0x3".into()),
        ],
        "render snapshot must expose every active visual allowance on the thread"
    );

    // Revoking ONLY `0x3` leaves `0x2` untouched and emits RevokeShare for `0x3` alone.
    let single_revoke = ctrl.handle_intent(AgentIntent::Action(ThreadAction::RevokeVisualAllowance(
        VisualShareTarget::Window("0x3".into()),
    )));
    assert_eq!(
        single_revoke
            .iter()
            .filter(|e| matches!(e, AgentEffect::RevokeShare { .. }))
            .count(),
        1
    );
    assert!(single_revoke.iter().any(|e| matches!(
        e,
        AgentEffect::RevokeShare { thread, kind, target, .. }
            if thread == "t-multi" && kind.as_deref() == Some("window") && target.as_deref() == Some("0x3")
    )));
}

#[test]
fn round2_revoke_while_busy_token_scoped_card_cleanup_and_off_workspace_refusal() {
    use super::controller::{ShareScope, VisualShareTarget};
    use super::types::{ResumedThread, ShareRequest, Turn, TurnState};
    use crate::compositor::{Client, ShareAllowance, Snapshot, Workspace};

    let make_client = |id: &str, class: &str, title: &str, ws: i32| Client {
        address: id.into(),
        class: class.into(),
        title: title.into(),
        workspace: Workspace { id: ws },
        attention: false,
        fullscreen: false,
        output: "Virtual-1".into(),
        thread: None,
    };
    let editor_w1 = make_client("0x2", "com.crowbaros.Editor", "notes.md", 1);
    let term_w2 = make_client("0x9", "com.crowbaros.Terminal", "other-ws", 2);

    let mut ctrl = connected_controller();
    let _ = ctrl.handle_intent(AgentIntent::DrawerOpened);
    let _ = ctrl.handle_intent(AgentIntent::DesktopSnapshot {
        snapshot: Snapshot {
            workspace: 1,
            clients: vec![editor_w1.clone(), term_w2],
            active: editor_w1,
            connected: true,
            locked: false,
            visiting: None,
        },
        displays: vec!["Virtual-1".into()],
    });

    // 1. Selecting or picking an off-workspace window is refused clearly rather than
    // failing later when Fulcrum captures it.
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::ToggleVisualShareMenu));
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::SelectVisualTarget(
        VisualShareTarget::Window("0x9".into()),
    )));
    assert!(
        ctrl.state()
            .error
            .as_deref()
            .is_some_and(|e| e.contains("workspace W2")),
        "expected workspace guidance on SelectVisualTarget, got {:?}",
        ctrl.state().error
    );
    let pick_off_ws = ctrl.handle_intent(AgentIntent::Action(ThreadAction::PickVisualShare {
        target: VisualShareTarget::Window("0x9".into()),
        scope: ShareScope::Once,
    }));
    assert!(
        !pick_off_ws
            .iter()
            .any(|e| matches!(e, AgentEffect::GrantShare(_) | AgentEffect::SendWithShare { .. })),
        "off-workspace window pick must not emit a grant"
    );
    assert!(
        ctrl.state()
            .error
            .as_deref()
            .is_some_and(|e| e.contains("workspace W2")),
        "expected workspace guidance on PickVisualShare, got {:?}",
        ctrl.state().error
    );

    // 2. Revoking an individual visual Allowance still works while `sending == true`.
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::Open("t-busy".into())));
    let _ = ctrl.handle_event(AgentEvent::Resumed(ResumedThread {
        thread: "t-busy".into(),
        title: "Busy".into(),
        cwd: "/home/person".into(),
        instance: None,
        harness_name: None,
        model: None,
        effort: None,
        mode: Some("ask-first".into()),
        working: false,
        turns: vec![Turn {
            turn: 1,
            message: "check".into(),
            context: None,
            shares: Vec::new(),
            acts: Vec::new(),
            notes: Vec::new(),
            requests: Vec::new(),
            share_requests: vec![ShareRequest {
                id: "sh-once-a".into(),
                kind: "window".into(),
                target: Some("0x2".into()),
                label: Some("Editor — notes.md".into()),
                state: RequestState::Waiting,
                answer: None,
                sending: None,
                error: None,
            }],
            subagents: Vec::new(),
            mode: Some("ask-first".into()),
            answer: String::new(),
            state: TurnState::Working,
            started: None,
            ended: None,
            from_harness: false,
            from_wait: false,
            steered: Vec::new(),
            queued: Vec::new(),
        }],
    }));
    let _ = ctrl.handle_intent(AgentIntent::SharesChanged(vec![ShareAllowance {
        thread: "t-busy".into(),
        kind: "window".into(),
        target: Some("0x2".into()),
        turn_only: false,
    }]));
    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("sending now".into()));
    let _ = ctrl.handle_intent(AgentIntent::Enter);
    assert!(ctrl.state().sending, "send should be in flight");

    let busy_revoke = ctrl.handle_intent(AgentIntent::Action(ThreadAction::RevokeVisualAllowance(
        VisualShareTarget::Window("0x2".into()),
    )));
    assert!(
        busy_revoke.iter().any(|e| matches!(
            e,
            AgentEffect::RevokeShare {
                thread,
                kind,
                target,
                token: None
            } if thread == "t-busy" && kind.as_deref() == Some("window") && target.as_deref() == Some("0x2")
        )),
        "RevokeVisualAllowance must succeed while sending == true, got {busy_revoke:?}"
    );

    // 3. A failed one-shot inline Share card revokes ONLY its own token (`Some("sh-once-a")`),
    // never wiping an unrelated one-shot grant on the same target.
    let _ = ctrl.handle_intent(AgentIntent::AnswerShare {
        request: "sh-once-a".into(),
        answer: "once".into(),
    });
    let fail_effects = ctrl.handle_event(AgentEvent::Error {
        code: "invalid_request".into(),
        message: "request expired".into(),
        request: Some("sh-once-a".into()),
    });
    assert!(
        fail_effects.iter().any(|e| matches!(
            e,
            AgentEffect::RevokeShare {
                thread,
                kind,
                target,
                token,
            } if thread == "t-busy"
                && kind.as_deref() == Some("window")
                && target.as_deref() == Some("0x2")
                && token.as_deref() == Some("sh-once-a")
        )),
        "failed one-shot Share card must revoke with its own request token, got {fail_effects:?}"
    );
}

#[test]
fn round3_display_unplug_is_authoritative_and_send_preserves_off_workspace_staged_share() {
    use super::controller::{ShareScope, VisualShareMode, VisualShareTarget};
    use crate::compositor::{Client, Snapshot, Workspace};

    let make_client = |id: &str, class: &str, title: &str, ws: i32, output: &str| Client {
        address: id.into(),
        class: class.into(),
        title: title.into(),
        workspace: Workspace { id: ws },
        attention: false,
        fullscreen: false,
        output: output.into(),
        thread: None,
    };
    let editor_w1 = make_client("0x2", "com.crowbaros.Editor", "notes.md", 1, "HDMI-A-1");

    let mut ctrl = connected_controller();
    let _ = ctrl.handle_intent(AgentIntent::DrawerOpened);
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::New));
    let _ = ctrl.handle_intent(AgentIntent::DesktopSnapshot {
        snapshot: Snapshot {
            workspace: 1,
            clients: vec![editor_w1.clone()],
            active: editor_w1.clone(),
            connected: true,
            locked: false,
            visiting: None,
        },
        displays: vec!["DP-1".into(), "HDMI-A-1".into()],
    });

    // 1. Stage HDMI-A-1, then Fulcrum pushes an authoritative unplug event leaving only DP-1.
    //    Cached window `editor_w1` still has `output == "HDMI-A-1"`, yet HDMI-A-1 must vanish
    //    immediately and the staged share must clear.
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::PickVisualShare {
        target: VisualShareTarget::Display("HDMI-A-1".into()),
        scope: ShareScope::Once,
    }));
    assert_eq!(
        ctrl.current_visual_share(),
        VisualShareMode::Once(VisualShareTarget::Display("HDMI-A-1".into()))
    );
    let _ = ctrl.handle_intent(AgentIntent::DisplaysChanged(vec!["DP-1".into()]));
    assert_eq!(ctrl.render_snapshot().shareable_displays, vec!["DP-1".to_string()]);
    assert_eq!(
        ctrl.current_visual_share(),
        VisualShareMode::Off,
        "unplugging a display must clear its staged share even before the next window snapshot"
    );

    // 2. Stage window `0x2` on W1, switch to W2, and press Enter: send must refuse
    //    clearly WITHOUT consuming the staged attachment so switching back to W1 succeeds.
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::PickVisualShare {
        target: VisualShareTarget::Window("0x2".into()),
        scope: ShareScope::Once,
    }));
    let _ = ctrl.handle_intent(AgentIntent::DesktopSnapshot {
        snapshot: Snapshot {
            workspace: 2,
            clients: vec![editor_w1.clone()],
            active: Client::default(),
            connected: true,
            locked: false,
            visiting: None,
        },
        displays: vec!["DP-1".into()],
    });
    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("look at notes".into()));
    let refused = ctrl.handle_intent(AgentIntent::Enter);
    assert!(
        !ctrl.state().sending,
        "refused off-workspace send must not enter sending state"
    );
    assert!(
        !refused
            .iter()
            .any(|e| matches!(e, AgentEffect::SendWithShare { .. } | AgentEffect::SendLeverCommand(_))),
        "refused off-workspace send must not emit Send or grants"
    );
    assert!(
        ctrl.state()
            .error
            .as_deref()
            .is_some_and(|e| e.contains("workspace W1")),
        "expected workspace W1 error, got {:?}",
        ctrl.state().error
    );
    assert_eq!(
        ctrl.current_visual_share(),
        VisualShareMode::Once(VisualShareTarget::Window("0x2".into())),
        "staged visual share must stay intact so the person can switch back and retry"
    );

    // Switching back to W1 lets Enter send with the preserved attachment.
    let _ = ctrl.handle_intent(AgentIntent::DesktopSnapshot {
        snapshot: Snapshot {
            workspace: 1,
            clients: vec![editor_w1.clone()],
            active: editor_w1,
            connected: true,
            locked: false,
            visiting: None,
        },
        displays: vec!["DP-1".into()],
    });
    let sent = ctrl.handle_intent(AgentIntent::Enter);
    assert!(ctrl.state().sending);
    assert!(sent.iter().any(|e| matches!(
        e,
        AgentEffect::SendWithShare {
            grants,
            ..
        } if grants.len() == 1 && grants[0].target.as_deref() == Some("0x2")
    )));

    // 3. If a new-thread `BindShare` fails after `Sent`, `ShareGrantFailed` with
    //    `kind: None` clears the optimistic pending visual/clipboard allowance cleanly.
    let _ = ctrl.handle_event(AgentEvent::Sent {
        thread: "t-w1".into(),
        turn: 1,
    });
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::New));
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::PickVisualShare {
        target: VisualShareTarget::Window("0x2".into()),
        scope: ShareScope::Allowance,
    }));
    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("bind fail test".into()));
    let _ = ctrl.handle_intent(AgentIntent::Enter);
    let _ = ctrl.handle_event(AgentEvent::Sent {
        thread: "t-bind-fail".into(),
        turn: 1,
    });
    assert_eq!(
        ctrl.current_visual_share(),
        VisualShareMode::Allowance(VisualShareTarget::Window("0x2".into()))
    );
    let _ = ctrl.handle_intent(AgentIntent::ShareGrantFailed {
        thread: Some("t-bind-fail".into()),
        request: None,
        kind: None,
        target: None,
        message: "Could not keep share allowance: bind failed".into(),
    });
    assert_eq!(
        ctrl.current_visual_share(),
        VisualShareMode::Off,
        "failed BindShare must clear optimistic pending allowance"
    );
}

#[test]
fn use_share_composer_tray_turn_uses_and_inline_card_lifecycle() {
    use super::controller::{ShareMenuKind, ShareScope, VisualShareMode, VisualShareTarget};
    use super::types::{Act, ActState, ShareRequest};
    use crate::compositor::{Client, ShareAllowance, Snapshot, Workspace};

    let editor = Client {
        address: "0x2".into(),
        class: "com.crowbaros.Editor".into(),
        title: "notes.md".into(),
        workspace: Workspace { id: 1 },
        attention: false,
        fullscreen: false,
        output: "Virtual-1".into(),
        thread: None,
    };
    let terminal = Client {
        address: "0x3".into(),
        class: "com.crowbaros.Terminal".into(),
        title: "~/Code/crowbaros".into(),
        workspace: Workspace { id: 1 },
        attention: false,
        fullscreen: false,
        output: "Virtual-1".into(),
        thread: None,
    };

    let mut ctrl = connected_controller();
    let _ = ctrl.handle_intent(AgentIntent::DrawerOpened);
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::New));
    let _ = ctrl.handle_intent(AgentIntent::DesktopSnapshot {
        snapshot: Snapshot {
            workspace: 1,
            clients: vec![editor.clone(), terminal.clone()],
            active: editor,
            connected: true,
            locked: false,
            visiting: None,
        },
        displays: vec!["Virtual-1".into()],
    });

    // 1. Open the Use popover and stage a turn-scoped `Once` use share on Editor.
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::ToggleUseShareMenu));
    assert_eq!(ctrl.render_snapshot().share_menu, Some(ShareMenuKind::Use));

    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::PickUseShare {
        target: VisualShareTarget::Window("0x2".into()),
        scope: ShareScope::Once,
    }));
    assert_eq!(ctrl.render_snapshot().share_menu, None);
    assert_eq!(
        ctrl.current_use_share(),
        VisualShareMode::Once(VisualShareTarget::Window("0x2".into()))
    );

    // Sending grants `use_window` (`once`) via Fulcrum before Lever send, and binds
    // the pending key to the real thread ID on `Sent`.
    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("click in editor".into()));
    let send_effects = ctrl.handle_intent(AgentIntent::Enter);
    assert!(
        send_effects.iter().any(|e| matches!(
            e,
            AgentEffect::SendWithShare {
                grants,
                command: AgentCommand::Send { shares, .. },
            } if grants.len() == 1
                && grants[0].kind == "use_window"
                && grants[0].target.as_deref() == Some("0x2")
                && grants[0].scope == "once"
                && shares.len() == 1
                && shares[0].kind == "use_window"
        )),
        "expected SendWithShare for use_window once, got {send_effects:?}"
    );
    let sent_effects = ctrl.handle_event(AgentEvent::Sent {
        thread: "t-use".into(),
        turn: 1,
    });
    let _ = ctrl.handle_event(AgentEvent::Message {
        thread: "t-use".into(),
        turn: 1,
        text: "click in editor".into(),
        from_harness: false,
        from_wait: false,
        context: None,
    });
    assert!(
        sent_effects
            .iter()
            .any(|e| matches!(e, AgentEffect::BindShare { thread, .. } if thread == "t-use")),
        "new-thread use_window once must bind pending share key to real thread ID"
    );

    // 2. Fulcrum confirms the live turn-scoped use share (`turn_only: true`).
    let _ = ctrl.handle_intent(AgentIntent::SharesChanged(vec![ShareAllowance {
        thread: "t-use".into(),
        kind: "use_window".into(),
        target: Some("0x2".into()),
        turn_only: true,
    }]));
    let snap = ctrl.render_snapshot();
    assert_eq!(snap.live_turn_uses, vec![VisualShareTarget::Window("0x2".into())]);
    assert!(snap.use_allowances.is_empty());

    // One-click revoke on the tray chip emits `RevokeShare` to Fulcrum.
    let revoke_turn = ctrl.handle_intent(AgentIntent::Action(ThreadAction::RevokeUseShare(
        VisualShareTarget::Window("0x2".into()),
    )));
    assert!(
        revoke_turn.iter().any(|e| matches!(
            e,
            AgentEffect::RevokeShare { thread, kind, target, .. }
                if thread == "t-use"
                    && kind.as_deref() == Some("use_window")
                    && target.as_deref() == Some("0x2")
        )),
        "one-click tray revoke must revoke use_window in Fulcrum"
    );

    // 3. Granting a thread-scoped use Allowance for a display works and clears on ClearUseShare.
    let _ = ctrl.handle_intent(AgentIntent::SharesChanged(Vec::new()));
    let allow_effects = ctrl.handle_intent(AgentIntent::Action(ThreadAction::PickUseShare {
        target: VisualShareTarget::Display("Virtual-1".into()),
        scope: ShareScope::Allowance,
    }));
    assert!(
        allow_effects.iter().any(|e| matches!(
            e,
            AgentEffect::GrantShare(g)
                if g.thread == "t-use"
                    && g.kind == "use_display"
                    && g.target.as_deref() == Some("Virtual-1")
                    && g.scope == "allowance"
        )),
        "PickUseShare(Allowance) must grant use_display immediately"
    );
    let _ = ctrl.handle_intent(AgentIntent::SharesChanged(vec![ShareAllowance {
        thread: "t-use".into(),
        kind: "use_display".into(),
        target: Some("Virtual-1".into()),
        turn_only: false,
    }]));
    assert_eq!(
        ctrl.render_snapshot().use_allowances,
        vec![VisualShareTarget::Display("Virtual-1".into())]
    );
    let clear_effects = ctrl.handle_intent(AgentIntent::Action(ThreadAction::ClearUseShare));
    assert!(clear_effects.iter().any(|e| matches!(
        e,
        AgentEffect::RevokeShare { thread, kind, target, .. }
            if thread == "t-use"
                && kind.as_deref() == Some("use_display")
                && target.as_deref() == Some("Virtual-1")
    )));

    // 4. Inline `use_window` share card formats prompt copy and grants `use_window` on answer.
    let _ = ctrl.handle_event(AgentEvent::ShareRequest {
        thread: "t-use".into(),
        turn: 1,
        request: ShareRequest {
            id: "sh-use-card".into(),
            kind: "use_window".into(),
            target: Some("0x3".into()),
            label: Some("Terminal — ~/Code/crowbaros".into()),
            state: RequestState::Waiting,
            answer: None,
            sending: None,
            error: None,
        },
    });
    let card = &ctrl.state().turns[0].share_requests[0];
    assert!(card.is_use());
    assert_eq!(
        card.prompt_copy(),
        "The Agent wants to use Terminal — ~/Code/crowbaros."
    );
    assert_eq!(card.answer_label_for("once"), "Use for this turn");
    assert_eq!(card.answer_label_for("allowance"), "Allowed to use");

    let ans_effects = ctrl.handle_intent(AgentIntent::AnswerShare {
        request: "sh-use-card".into(),
        answer: "once".into(),
    });
    assert!(ans_effects.iter().any(|e| matches!(
        e,
        AgentEffect::AnswerShareWithGrant {
            grant: Some(g),
            thread,
            request,
            answer,
        } if g.thread == "t-use"
            && g.kind == "use_window"
            && g.target.as_deref() == Some("0x3")
            && g.scope == "once"
            && g.token.as_deref() == Some("sh-use-card")
            && thread == "t-use"
            && request == "sh-use-card"
            && answer == "once"
    )));

    // 5. Recorded `input` act displays "Use" badge and preserves exact typed text.
    let typed_act = Act {
        id: "act-1".into(),
        kind: "input".into(),
        title: "Typed in Terminal — ~/Code/crowbaros".into(),
        state: ActState::Done,
        detail: Some("cargo test".into()),
        at: None,
    };
    assert_eq!(typed_act.display_kind_label(), "Use");
    assert_eq!(typed_act.formatted_detail().as_deref(), Some("cargo test"));
}

#[test]
fn staged_once_use_stays_visible_beside_allowance_and_queued_once_use_is_refused() {
    use super::controller::{ShareScope, VisualShareTarget};
    use super::types::Queued;
    use crate::compositor::{Client, ShareAllowance, Snapshot, Workspace};

    let editor = Client {
        address: "0x2".into(),
        class: "com.crowbaros.Editor".into(),
        title: "notes.txt".into(),
        workspace: Workspace { id: 1 },
        attention: false,
        fullscreen: false,
        output: "Virtual-1".into(),
        thread: None,
    };
    let terminal = Client {
        address: "0x3".into(),
        class: "com.crowbaros.Terminal".into(),
        title: "~/Code/crowbaros".into(),
        workspace: Workspace { id: 1 },
        attention: false,
        fullscreen: false,
        output: "Virtual-1".into(),
        thread: None,
    };

    let mut ctrl = connected_controller();
    let _ = ctrl.handle_intent(AgentIntent::DrawerOpened);
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::New));
    let _ = ctrl.handle_intent(AgentIntent::DesktopSnapshot {
        snapshot: Snapshot {
            workspace: 1,
            clients: vec![editor.clone(), terminal.clone()],
            active: editor,
            connected: true,
            locked: false,
            visiting: None,
        },
        displays: vec!["Virtual-1".into()],
    });
    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("start".into()));
    let _ = ctrl.handle_intent(AgentIntent::Enter);
    let _ = ctrl.handle_event(AgentEvent::Sent {
        thread: "t-use2".into(),
        turn: 1,
    });
    let _ = ctrl.handle_event(AgentEvent::Done {
        thread: "t-use2".into(),
        turn: 1,
    });

    // 1. Live turn-only use share must NOT make `any_allowance_active()` true.
    let _ = ctrl.handle_intent(AgentIntent::SharesChanged(vec![ShareAllowance {
        thread: "t-use2".into(),
        kind: "use_window".into(),
        target: Some("0x2".into()),
        turn_only: true,
    }]));
    assert!(
        !ctrl.state().any_allowance_active(),
        "turn-only use shares must not count as live Allowances for the bar mark"
    );

    // 2. Thread holds a live use Allowance on Display Virtual-1; staging Once on 0x3
    //    must expose `staged_once_use == Some(Window(0x3))` and unstaging it via
    //    `RevokeUseShare(0x3)` must clear ONLY the staged share without revoking Virtual-1.
    let _ = ctrl.handle_intent(AgentIntent::SharesChanged(vec![ShareAllowance {
        thread: "t-use2".into(),
        kind: "use_display".into(),
        target: Some("Virtual-1".into()),
        turn_only: false,
    }]));
    assert!(ctrl.state().any_allowance_active());

    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::PickUseShare {
        target: VisualShareTarget::Window("0x3".into()),
        scope: ShareScope::Once,
    }));
    let snap = ctrl.render_snapshot();
    assert_eq!(snap.staged_once_use, Some(VisualShareTarget::Window("0x3".into())));
    assert_eq!(
        snap.use_allowances,
        vec![VisualShareTarget::Display("Virtual-1".into())]
    );

    // Opening Use menu highlights the staged use target (0x3) rather than capture target (0x2).
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::PickVisualShare {
        target: VisualShareTarget::Window("0x2".into()),
        scope: ShareScope::Once,
    }));
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::ToggleUseShareMenu));
    assert_eq!(
        ctrl.render_snapshot().visual_picker_target,
        Some(VisualShareTarget::Window("0x3".into()))
    );
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::ToggleUseShareMenu));

    // Unstaging 0x3 must NOT emit RevokeShare (it was never granted in Fulcrum) and keeps Virtual-1.
    let unstage = ctrl.handle_intent(AgentIntent::Action(ThreadAction::RevokeUseShare(
        VisualShareTarget::Window("0x3".into()),
    )));
    assert!(
        !unstage.iter().any(|e| matches!(e, AgentEffect::RevokeShare { .. })),
        "unstaging a never-granted Once use share must not send RevokeShare: {unstage:?}"
    );
    assert_eq!(ctrl.render_snapshot().staged_once_use, None);
    assert_eq!(
        ctrl.render_snapshot().use_allowances,
        vec![VisualShareTarget::Display("Virtual-1".into())]
    );

    // 3. While working with steering enabled AND a queued message already waiting,
    //    sending with a staged `Once` use share must be refused instead of leaking into the active turn.
    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("turn 2".into()));
    let _ = ctrl.handle_intent(AgentIntent::Enter);
    let _ = ctrl.handle_event(AgentEvent::Sent {
        thread: "t-use2".into(),
        turn: 2,
    });
    let _ = ctrl.handle_event(AgentEvent::Queued {
        thread: "t-use2".into(),
        turn: 2,
        queued: Queued {
            id: "q-1".into(),
            text: "already queued".into(),
            state: "queued".into(),
        },
    });
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::PickUseShare {
        target: VisualShareTarget::Window("0x3".into()),
        scope: ShareScope::Once,
    }));
    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("run next".into()));
    let refused = ctrl.handle_intent(AgentIntent::Enter);
    assert!(
        ctrl.state()
            .error
            .as_deref()
            .is_some_and(|e| e.contains("Wait for the current turn")),
        "queued send with staged Once use must be refused even when steering is enabled: {:?}",
        ctrl.state().error
    );
    assert!(
        !refused.iter().any(|e| matches!(
            e,
            AgentEffect::SendWithShare { .. } | AgentEffect::SendLeverCommand(AgentCommand::Send { .. })
        )),
        "refused send must not emit Send effect"
    );
}

#[test]
fn mark_shows_using_in_bar_and_fullscreen_overlay_with_correct_precedence() {
    use crate::agent::types::fullscreen_mark_overlay_output;
    use crate::compositor::{ActiveWindowUse, Client, ShareAllowance, Snapshot, Workspace};

    let mut ctrl = connected_controller();
    // 1. Live use allowance without active window ownership shows Looking (not Using).
    let _ = ctrl.handle_intent(AgentIntent::SharesState {
        allowances: vec![ShareAllowance {
            thread: "t-use".into(),
            kind: "use_window".into(),
            target: Some("0x2".into()),
            turn_only: false,
        }],
        active_uses: Vec::new(),
        active_streams: Vec::new(),
        stopped: false,
    });
    assert_eq!(ctrl.state().mark, Mark::Looking);

    // 2. While a thread is working AND Fulcrum reports an active window use,
    //    Mark transitions to Using (takes precedence over Working) and emits
    //    SyncMarkOverlay + NotifyMarkOverlay + RefreshWindows.
    let _ = ctrl.handle_event(AgentEvent::Activity {
        working: vec!["t-use".into()],
        waiting: Vec::new(),
    });
    assert_eq!(ctrl.state().mark, Mark::Working);
    let effects = ctrl.handle_intent(AgentIntent::SharesState {
        allowances: vec![ShareAllowance {
            thread: "t-use".into(),
            kind: "use_window".into(),
            target: Some("0x2".into()),
            turn_only: false,
        }],
        active_uses: vec![ActiveWindowUse {
            thread: "t-use".into(),
            window: "0x2".into(),
        }],
        active_streams: Vec::new(),
        stopped: false,
    });
    assert_eq!(ctrl.state().mark, Mark::Using);
    assert_eq!(Mark::Using.label(), "using");
    assert_eq!(serde_json::to_value(Mark::Using).unwrap(), "using");
    assert!(effects.contains(&AgentEffect::LogMarkChange {
        prev: Mark::Working,
        next: Mark::Using,
    }));
    assert!(effects.contains(&AgentEffect::SyncMarkOverlay));
    assert!(effects.contains(&AgentEffect::NotifyMarkOverlay));
    assert!(effects.contains(&AgentEffect::RefreshWindows));

    // 3. Fullscreen MarkOverlay shows over a fullscreen window while Mark::Using
    //    and hides when the drawer is up or the session is locked.
    let mut snap = Snapshot {
        connected: true,
        workspace: 1,
        clients: vec![Client {
            address: "0x9".into(),
            class: "mpv".into(),
            title: "Video".into(),
            workspace: Workspace { id: 1 },
            attention: false,
            fullscreen: true,
            output: "DP-1".into(),
            thread: None,
        }],
        ..Default::default()
    };
    assert_eq!(
        fullscreen_mark_overlay_output(Mark::Using, None, &snap, false).as_deref(),
        Some("DP-1")
    );
    assert_eq!(fullscreen_mark_overlay_output(Mark::Using, None, &snap, true), None);
    snap.locked = true;
    assert_eq!(fullscreen_mark_overlay_output(Mark::Using, None, &snap, false), None);

    // 4. Waiting still takes precedence over Using when a request needs the person.
    let _ = ctrl.handle_event(AgentEvent::Activity {
        working: vec!["t-use".into()],
        waiting: vec!["t-use".into()],
    });
    assert_eq!(ctrl.state().mark, Mark::Waiting);

    // Once the request is answered, Mark returns to Using while active_uses remains.
    let _ = ctrl.handle_event(AgentEvent::Activity {
        working: vec!["t-use".into()],
        waiting: Vec::new(),
    });
    assert_eq!(ctrl.state().mark, Mark::Using);

    // 5. Clearing active_uses (e.g. end_turn or revoke) falls back cleanly:
    //    back to Working while the turn wraps up, then Looking while allowance lasts.
    let _ = ctrl.handle_intent(AgentIntent::SharesState {
        allowances: vec![ShareAllowance {
            thread: "t-use".into(),
            kind: "use_window".into(),
            target: Some("0x2".into()),
            turn_only: false,
        }],
        active_uses: Vec::new(),
        active_streams: Vec::new(),
        stopped: false,
    });
    assert_eq!(ctrl.state().mark, Mark::Working);
    let _ = ctrl.handle_event(AgentEvent::Activity {
        working: Vec::new(),
        waiting: Vec::new(),
    });
    assert_eq!(ctrl.state().mark, Mark::Looking);

    // 6. Clearing the allowance while drawer is put away reveals Done (the finished turn),
    //    and summoning the drawer clears Done -> Idle. Then under YOLO mode with zero allowances,
    //    active_uses alone drives Mark::Using and returns to Idle when active_uses clears.
    let _ = ctrl.handle_intent(AgentIntent::SharesState {
        allowances: Vec::new(),
        active_uses: Vec::new(),
        active_streams: Vec::new(),
        stopped: false,
    });
    assert_eq!(ctrl.state().mark, Mark::Done);
    let _ = ctrl.handle_intent(AgentIntent::DrawerOpened);
    assert_eq!(ctrl.state().mark, Mark::Idle);
    let _ = ctrl.handle_intent(AgentIntent::SharesState {
        allowances: Vec::new(),
        active_uses: vec![ActiveWindowUse {
            thread: "t-yolo".into(),
            window: "0x2".into(),
        }],
        active_streams: Vec::new(),
        stopped: false,
    });
    assert_eq!(ctrl.state().mark, Mark::Using);
    assert!(!ctrl.state().any_allowance_active());
    let _ = ctrl.handle_intent(AgentIntent::SharesState {
        allowances: Vec::new(),
        active_uses: Vec::new(),
        active_streams: Vec::new(),
        stopped: false,
    });
    assert_eq!(ctrl.state().mark, Mark::Idle);

    // 7. Disconnecting from Lever while Using or Looking clears the mark to Idle
    //    instead of stranding it in the bar or fullscreen overlay.
    let _ = ctrl.handle_intent(AgentIntent::SharesState {
        allowances: vec![ShareAllowance {
            thread: "t-use".into(),
            kind: "use_window".into(),
            target: Some("0x2".into()),
            turn_only: false,
        }],
        active_uses: vec![ActiveWindowUse {
            thread: "t-use".into(),
            window: "0x2".into(),
        }],
        active_streams: Vec::new(),
        stopped: false,
    });
    assert_eq!(ctrl.state().mark, Mark::Using);
    let disc_effects = ctrl.handle_event(AgentEvent::Disconnected);
    assert_eq!(ctrl.state().mark, Mark::Idle);
    assert!(disc_effects.contains(&AgentEffect::SyncMarkOverlay));
    assert!(disc_effects.contains(&AgentEffect::NotifyMarkOverlay));
}

#[test]
fn mark_shows_looking_while_capture_stream_is_open_and_clears_when_stream_ends() {
    use crate::agent::types::fullscreen_mark_overlay_output;
    use crate::compositor::{ActiveCaptureStream, ActiveWindowUse, Client, ShareAllowance, Snapshot, Workspace};

    let mut ctrl = connected_controller();
    assert_eq!(ctrl.state().mark, Mark::Idle);
    assert!(!ctrl.state().any_capture_stream_active());

    // 1. An active stream on a window drives Mark::Looking even with no passive
    //    allowance (e.g. turn-scoped use share or YOLO mode), and shows over a
    //    fullscreen window.
    let effects = ctrl.handle_intent(AgentIntent::SharesState {
        allowances: Vec::new(),
        active_uses: Vec::new(),
        active_streams: vec![ActiveCaptureStream {
            thread: "t-watch".into(),
            kind: "window".into(),
            target: "0x4".into(),
        }],
        stopped: false,
    });
    assert_eq!(ctrl.state().mark, Mark::Looking);
    assert!(ctrl.state().any_capture_stream_active());
    assert!(effects.contains(&AgentEffect::LogMarkChange {
        prev: Mark::Idle,
        next: Mark::Looking,
    }));
    assert!(effects.contains(&AgentEffect::SyncMarkOverlay));
    assert!(effects.contains(&AgentEffect::NotifyMarkOverlay));
    assert!(effects.contains(&AgentEffect::RefreshWindows));

    let snap = Snapshot {
        connected: true,
        workspace: 1,
        clients: vec![Client {
            address: "0x9".into(),
            class: "mpv".into(),
            title: "Video".into(),
            workspace: Workspace { id: 1 },
            attention: false,
            fullscreen: true,
            output: "DP-1".into(),
            thread: None,
        }],
        ..Default::default()
    };
    assert_eq!(
        fullscreen_mark_overlay_output(ctrl.state().mark, None, &snap, false).as_deref(),
        Some("DP-1")
    );

    // 2. While a thread is Working and also streaming a display, active-stream
    //    Looking takes precedence over Working so the person sees it is watching,
    //    while the Stop control stays visible because the turn is still running
    //    and both bar and fullscreen overlay refresh when Stop appears/disappears.
    assert!(!ctrl.state().mark_shows_stop());
    let work_start_effects = ctrl.handle_event(AgentEvent::Activity {
        working: vec!["t-watch".into()],
        waiting: Vec::new(),
    });
    assert_eq!(ctrl.state().mark, Mark::Looking);
    assert!(ctrl.state().mark_shows_stop());
    assert!(work_start_effects.contains(&AgentEffect::NotifyMarkOverlay));
    assert!(work_start_effects.contains(&AgentEffect::RefreshWindows));

    let work_end_effects = ctrl.handle_event(AgentEvent::Activity {
        working: Vec::new(),
        waiting: Vec::new(),
    });
    assert_eq!(ctrl.state().mark, Mark::Looking);
    assert!(!ctrl.state().mark_shows_stop());
    assert!(work_end_effects.contains(&AgentEffect::NotifyMarkOverlay));
    assert!(work_end_effects.contains(&AgentEffect::RefreshWindows));

    let work_restart_effects = ctrl.handle_event(AgentEvent::Activity {
        working: vec!["t-watch".into()],
        waiting: Vec::new(),
    });
    assert_eq!(ctrl.state().mark, Mark::Looking);
    assert!(ctrl.state().mark_shows_stop());
    assert!(work_restart_effects.contains(&AgentEffect::NotifyMarkOverlay));
    assert!(work_restart_effects.contains(&AgentEffect::RefreshWindows));

    // 3. Active window use (Using) and Waiting still outrank active-stream Looking.
    let _ = ctrl.handle_intent(AgentIntent::SharesState {
        allowances: Vec::new(),
        active_uses: vec![ActiveWindowUse {
            thread: "t-watch".into(),
            window: "0x4".into(),
        }],
        active_streams: vec![ActiveCaptureStream {
            thread: "t-watch".into(),
            kind: "display".into(),
            target: "DP-1".into(),
        }],
        stopped: false,
    });
    assert_eq!(ctrl.state().mark, Mark::Using);

    // 4. Ending active_uses returns to Looking while the display stream stays open.
    let _ = ctrl.handle_intent(AgentIntent::SharesState {
        allowances: Vec::new(),
        active_uses: Vec::new(),
        active_streams: vec![ActiveCaptureStream {
            thread: "t-watch".into(),
            kind: "display".into(),
            target: "DP-1".into(),
        }],
        stopped: false,
    });
    assert_eq!(ctrl.state().mark, Mark::Looking);

    // 5. Ending the stream immediately drops back to Working (while turn runs)
    //    and then Idle once the turn ends.
    let end_effects = ctrl.handle_intent(AgentIntent::SharesState {
        allowances: Vec::new(),
        active_uses: Vec::new(),
        active_streams: Vec::new(),
        stopped: false,
    });
    assert_eq!(ctrl.state().mark, Mark::Working);
    assert!(!ctrl.state().any_capture_stream_active());
    assert!(end_effects.contains(&AgentEffect::NotifyMarkOverlay));
    assert!(end_effects.contains(&AgentEffect::RefreshWindows));

    let _ = ctrl.handle_event(AgentEvent::Activity {
        working: Vec::new(),
        waiting: Vec::new(),
    });
    assert_eq!(ctrl.state().mark, Mark::Done);
    let _ = ctrl.handle_intent(AgentIntent::DrawerOpened);
    assert_eq!(ctrl.state().mark, Mark::Idle);

    // 6. Starting/ending a stream while already showing calm Looking from a
    //    passive allowance still refreshes windows/overlay so the highlight updates.
    let _ = ctrl.handle_intent(AgentIntent::SharesState {
        allowances: vec![ShareAllowance {
            thread: "t-watch".into(),
            kind: "window".into(),
            target: Some("0x4".into()),
            turn_only: false,
        }],
        active_uses: Vec::new(),
        active_streams: Vec::new(),
        stopped: false,
    });
    assert_eq!(ctrl.state().mark, Mark::Looking);
    assert!(!ctrl.state().any_capture_stream_active());

    let stream_on = ctrl.handle_intent(AgentIntent::SharesState {
        allowances: vec![ShareAllowance {
            thread: "t-watch".into(),
            kind: "window".into(),
            target: Some("0x4".into()),
            turn_only: false,
        }],
        active_uses: Vec::new(),
        active_streams: vec![ActiveCaptureStream {
            thread: "t-watch".into(),
            kind: "window".into(),
            target: "0x4".into(),
        }],
        stopped: false,
    });
    assert_eq!(ctrl.state().mark, Mark::Looking);
    assert!(ctrl.state().any_capture_stream_active());
    assert!(stream_on.contains(&AgentEffect::NotifyMarkOverlay));
    assert!(stream_on.contains(&AgentEffect::RefreshWindows));

    let stream_off = ctrl.handle_intent(AgentIntent::SharesState {
        allowances: vec![ShareAllowance {
            thread: "t-watch".into(),
            kind: "window".into(),
            target: Some("0x4".into()),
            turn_only: false,
        }],
        active_uses: Vec::new(),
        active_streams: Vec::new(),
        stopped: false,
    });
    assert_eq!(ctrl.state().mark, Mark::Looking);
    assert!(!ctrl.state().any_capture_stream_active());
    assert!(stream_off.contains(&AgentEffect::NotifyMarkOverlay));
    assert!(stream_off.contains(&AgentEffect::RefreshWindows));
}

#[test]
fn global_stop_from_mark_or_key_stops_hands_interrupts_lever_preserves_shares_and_resumes_on_next_send() {
    use crate::agent::types::ResumedThread;
    use crate::compositor::{ActiveWindowUse, ShareAllowance};

    let mut ctrl = connected_controller();
    let _ = ctrl.handle_intent(AgentIntent::DrawerOpened);
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::Open("t-1".into())));
    let _ = ctrl.handle_event(AgentEvent::Resumed(ResumedThread {
        thread: "t-1".into(),
        title: "Work in terminal".into(),
        working: true,
        cwd: "/home/crowbar".into(),
        instance: None,
        harness_name: None,
        turns: vec![Turn {
            turn: 1,
            message: "open terminal".into(),
            context: None,
            shares: Vec::new(),
            acts: Vec::new(),
            notes: Vec::new(),
            requests: Vec::new(),
            share_requests: Vec::new(),
            subagents: Vec::new(),
            mode: Some("ask-first".into()),
            answer: String::new(),
            state: TurnState::Working,
            started: None,
            ended: None,
            from_harness: false,
            from_wait: false,
            steered: Vec::new(),
            queued: Vec::new(),
        }],
        model: None,
        effort: None,
        mode: None,
    }));
    let _ = ctrl.handle_intent(AgentIntent::SharesState {
        allowances: vec![ShareAllowance {
            thread: "t-1".into(),
            kind: "use_window".into(),
            target: Some("0x2".into()),
            turn_only: false,
        }],
        active_uses: vec![ActiveWindowUse {
            thread: "t-1".into(),
            window: "0x2".into(),
        }],
        active_streams: Vec::new(),
        stopped: false,
    });
    let _ = ctrl.handle_event(AgentEvent::Activity {
        working: vec!["t-1".into()],
        waiting: Vec::new(),
    });
    assert_eq!(ctrl.state().mark, Mark::Using);
    assert!(!ctrl.state().hands_stopped);

    // 1. Clicking the Stop control on the mark emits StopAgentHands
    //    while keeping active allowances intact.
    let mark_stop_effects = ctrl.handle_intent(AgentIntent::StopAllFromMark);
    assert!(
        mark_stop_effects.contains(&AgentEffect::StopAgentHands),
        "mark stop control must emit StopAgentHands: {mark_stop_effects:?}"
    );
    assert!(
        !mark_stop_effects
            .iter()
            .any(|e| matches!(e, AgentEffect::RevokeShare { .. })),
        "mark stop control must preserve active shares and allowances: {mark_stop_effects:?}"
    );
    assert!(ctrl.state().hands_stopped);
    assert_eq!(ctrl.state().use_allowances("t-1").len(), 1);

    // A `shares_changed` Fulcrum sent before it saw the stop still says
    // `stopped: false`. It must not clear the stop, or the next message would
    // skip the resume and race ahead of Lever's stop-all.
    let _ = ctrl.handle_intent(AgentIntent::SharesState {
        allowances: vec![ShareAllowance {
            thread: "t-1".into(),
            kind: "use_window".into(),
            target: Some("0x2".into()),
            turn_only: false,
        }],
        active_uses: Vec::new(),
        active_streams: Vec::new(),
        stopped: false,
    });
    assert!(
        ctrl.state().hands_stopped,
        "a stale stopped:false before Fulcrum confirms the stop must not clear it"
    );

    // Fulcrum confirms global stop and cleared active_uses while keeping allowances.
    let _ = ctrl.handle_intent(AgentIntent::SharesState {
        allowances: vec![ShareAllowance {
            thread: "t-1".into(),
            kind: "use_window".into(),
            target: Some("0x2".into()),
            turn_only: false,
        }],
        active_uses: Vec::new(),
        active_streams: Vec::new(),
        stopped: true,
    });
    let _ = ctrl.handle_event(AgentEvent::Stopped {
        thread: "t-1".into(),
        turn: 1,
    });
    let _ = ctrl.handle_event(AgentEvent::Activity {
        working: Vec::new(),
        waiting: Vec::new(),
    });
    assert!(ctrl.state().hands_stopped);
    assert_eq!(ctrl.state().use_allowances("t-1").len(), 1);

    // 2. Sending the person's next message emits ResumeAndSend so Fulcrum clears global_stop
    //    before Lever dispatches the turn, carrying on with the preserved allowance.
    //    `hands_stopped` remains true until Fulcrum confirms `stopped: false` via SharesState,
    //    so a transient resume_agent failure is retried automatically on the next message.
    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("continue in terminal".into()));
    let send_effects = ctrl.handle_intent(AgentIntent::Enter);
    assert!(
        send_effects.iter().any(|e| matches!(
            e,
            AgentEffect::ResumeAndSend {
                grants,
                command: AgentCommand::Send { text, .. }
            } if grants.is_empty() && text == "continue in terminal"
        )),
        "next message after global stop must emit ResumeAndSend: {send_effects:?}"
    );
    assert!(ctrl.state().hands_stopped);
    let _ = ctrl.handle_intent(AgentIntent::SharesState {
        allowances: vec![ShareAllowance {
            thread: "t-1".into(),
            kind: "use_window".into(),
            target: Some("0x2".into()),
            turn_only: false,
        }],
        active_uses: Vec::new(),
        active_streams: Vec::new(),
        stopped: false,
    });
    assert!(!ctrl.state().hands_stopped);

    // 3. Pressing Super+Escape (StopAllFromCompositor) emits the same StopAgentHands, which
    //    tells Fulcrum to stop again on the share worker: a resume for an earlier message
    //    still queued there would otherwise clear the stop the key just made.
    let key_stop_effects = ctrl.handle_intent(AgentIntent::StopAllFromCompositor);
    assert!(
        key_stop_effects.contains(&AgentEffect::StopAgentHands),
        "Super+Escape must emit StopAgentHands: {key_stop_effects:?}"
    );
    assert!(ctrl.state().hands_stopped);
    assert_eq!(ctrl.state().use_allowances("t-1").len(), 1);
}

#[test]
fn a_send_stopped_before_lever_frees_the_composer_and_revokes_only_its_own_grants() {
    use super::controller::{ShareScope, VisualShareTarget};
    use crate::compositor::{Client, Snapshot, Workspace};

    let editor = Client {
        address: "0x2".into(),
        class: "com.crowbaros.Editor".into(),
        title: "notes.md".into(),
        workspace: Workspace { id: 1 },
        attention: false,
        fullscreen: false,
        output: "Virtual-1".into(),
        thread: None,
    };
    let editor_again = editor.clone();
    let mut ctrl = connected_controller();
    let _ = ctrl.handle_intent(AgentIntent::DrawerOpened);
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::New));
    let _ = ctrl.handle_intent(AgentIntent::DesktopSnapshot {
        snapshot: Snapshot {
            workspace: 1,
            clients: vec![editor.clone()],
            active: editor,
            connected: true,
            locked: false,
            visiting: None,
        },
        displays: vec!["Virtual-1".into()],
    });
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::ToggleUseShareMenu));
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::PickUseShare {
        target: VisualShareTarget::Window("0x2".into()),
        scope: ShareScope::Once,
    }));
    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("click in editor".into()));
    let send_effects = ctrl.handle_intent(AgentIntent::Enter);
    let pending_key = send_effects
        .iter()
        .find_map(|e| match e {
            AgentEffect::SendWithShare { grants, .. } => Some(grants[0].thread.clone()),
            _ => None,
        })
        .expect("a new thread with a once use share sends through the share worker");
    assert!(ctrl.state().sending);

    // A Stop reached the share worker first, so the send never went to Lever.
    let effects = ctrl.handle_intent(AgentIntent::SendNotSent {
        message: "The Agent was stopped before this message was sent. Send it again to carry on.".into(),
    });
    assert!(
        effects.iter().any(|e| matches!(
            e,
            AgentEffect::RevokeShare { thread, kind: None, .. } if *thread == pending_key
        )),
        "the unsent new thread's pending grants must be revoked: {effects:?}"
    );
    assert!(
        !ctrl.state().sending,
        "the composer must stop waiting for a send that never left"
    );
    assert!(ctrl.state().error.as_deref().is_some_and(|e| e.contains("stopped")));
    assert!(ctrl.state().can_send(), "the person can send the message again");
    let retry = ctrl.handle_intent(AgentIntent::Enter);
    assert!(
        retry.iter().any(|e| matches!(
            e,
            AgentEffect::ResumeAndSend { grants, .. }
                if grants.iter().any(|g| g.kind == "use_window"
                    && g.scope == "once"
                    && g.target.as_deref() == Some("0x2")
                    && g.thread != pending_key)
        )),
        "sending again must carry the use share picked for the unsent message: {retry:?}"
    );

    // On a thread that already exists, the unsent message's one-shot use grant
    // is revoked by its token, so it cannot outlive the send it was made for.
    let mut ctrl = connected_controller();
    let _ = ctrl.handle_intent(AgentIntent::DrawerOpened);
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::Open("t-1".into())));
    let _ = ctrl.handle_event(AgentEvent::Resumed(super::types::ResumedThread {
        thread: "t-1".into(),
        title: "Edit notes".into(),
        working: false,
        cwd: "/home/crowbar".into(),
        instance: None,
        harness_name: None,
        turns: Vec::new(),
        model: None,
        effort: None,
        mode: None,
    }));
    let _ = ctrl.handle_intent(AgentIntent::DesktopSnapshot {
        snapshot: Snapshot {
            workspace: 1,
            clients: vec![editor_again.clone()],
            active: editor_again,
            connected: true,
            locked: false,
            visiting: None,
        },
        displays: vec!["Virtual-1".into()],
    });
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::ToggleUseShareMenu));
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::PickUseShare {
        target: VisualShareTarget::Window("0x2".into()),
        scope: ShareScope::Once,
    }));
    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("type in editor".into()));
    let send_effects = ctrl.handle_intent(AgentIntent::Enter);
    let token = send_effects
        .iter()
        .find_map(|e| match e {
            AgentEffect::SendWithShare { grants, .. } if grants[0].thread == "t-1" => grants[0].token.clone(),
            _ => None,
        })
        .unwrap_or_else(|| panic!("an existing thread's once use share is granted by token: {send_effects:?}"));
    let effects = ctrl.handle_intent(AgentIntent::SendNotSent {
        message: "Could not give the Agent its hands back: timed out".into(),
    });
    assert!(
        effects.iter().any(|e| matches!(
            e,
            AgentEffect::RevokeShare { thread, token: Some(t), .. } if thread == "t-1" && *t == token
        )),
        "the unsent one-shot grant must be revoked by its token: {effects:?}"
    );
    assert!(!ctrl.state().sending);

    // Fulcrum kept the hands, so the next message must ask for them back first.
    assert!(ctrl.state().hands_stopped);
    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("type in editor again".into()));
    let retry = ctrl.handle_intent(AgentIntent::Enter);
    assert!(
        retry.iter().any(|e| matches!(
            e,
            AgentEffect::ResumeAndSend { grants, .. }
                if grants.iter().any(|g| g.thread == "t-1"
                    && g.kind == "use_window"
                    && g.target.as_deref() == Some("0x2")
                    && g.token.as_ref().is_some_and(|t| *t != token))
        )),
        "after a failed resume the next message must resume first and carry its use share: {retry:?}"
    );

    // A newly turned on Allowance attaches to the next message; held back by a
    // Stop, that message attaches it again when it is sent again.
    let _ = ctrl.handle_intent(AgentIntent::SendNotSent {
        message: "The Agent was stopped before this message was sent. Send it again to carry on.".into(),
    });
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::ToggleUseShareMenu));
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::PickUseShare {
        target: VisualShareTarget::Window("0x2".into()),
        scope: ShareScope::Allowance,
    }));
    let carries_allowance = |effects: &[AgentEffect]| {
        effects.iter().any(|e| match e {
            AgentEffect::ResumeAndSend {
                command: AgentCommand::Send { shares, .. },
                ..
            } => shares
                .iter()
                .any(|s| s.kind == "use_window" && s.scope == "allowance" && s.target.as_deref() == Some("0x2")),
            _ => false,
        })
    };
    let first = ctrl.handle_intent(AgentIntent::Enter);
    assert!(
        carries_allowance(&first),
        "the new Allowance attaches to the next message: {first:?}"
    );
    let _ = ctrl.handle_intent(AgentIntent::SendNotSent {
        message: "The Agent was stopped before this message was sent. Send it again to carry on.".into(),
    });
    let again = ctrl.handle_intent(AgentIntent::Enter);
    assert!(
        carries_allowance(&again),
        "a message held back by a Stop attaches its new Allowance when sent again: {again:?}"
    );
}

#[test]
fn end_on_a_wait_asks_lever_to_end_it_even_while_the_thread_works() {
    let mut ctrl = connected_controller();
    let _ = ctrl.handle_event(AgentEvent::Sent {
        thread: "t-1".into(),
        turn: 1,
    });
    let effects = ctrl.handle_intent(AgentIntent::Action(ThreadAction::EndWait("w-1".into())));
    assert!(
        effects.iter().any(|e| matches!(
            e,
            AgentEffect::SendLeverCommand(AgentCommand::EndWait { wait }) if wait == "w-1"
        )),
        "{effects:?}"
    );
}

#[test]
fn a_threads_waiting_ask_shows_in_the_mark_until_fulcrum_says_it_is_answered() {
    let mut ctrl = connected_controller();
    assert_ne!(ctrl.state().mark, Mark::Waiting);
    let effects = ctrl.handle_intent(AgentIntent::AsksWaiting(vec!["t-root".into()]));
    assert_eq!(ctrl.state().mark, Mark::Waiting);
    assert!(ctrl.state().mark_shows_stop(), "a Stop is at hand while an ask waits");
    assert!(effects.iter().any(|e| matches!(e, AgentEffect::SyncMarkOverlay)));
    // Fulcrum, not Lever, holds the ask: a quiet Lever leaves the mark waiting.
    let _ = ctrl.handle_event(AgentEvent::Activity {
        working: Vec::new(),
        waiting: Vec::new(),
    });
    assert_eq!(ctrl.state().mark, Mark::Waiting);
    let effects = ctrl.handle_intent(AgentIntent::AsksWaiting(Vec::new()));
    assert_ne!(ctrl.state().mark, Mark::Waiting);
    assert!(effects.iter().any(|e| matches!(e, AgentEffect::SyncMarkOverlay)));
    assert!(ctrl.handle_intent(AgentIntent::AsksWaiting(Vec::new())).is_empty());
}

// YOLO mode and a thread's root allowance (ADR 0054, #569).

#[test]
fn yolo_modes_switch_asks_fulcrum_to_turn_it_on_and_turns_it_off_at_once() {
    use super::controller::RootOp;
    let mut ctrl = connected_controller();
    assert_eq!(
        ctrl.handle_intent(AgentIntent::SwitchYoloMode(true)),
        vec![AgentEffect::Root(RootOp::AskYoloMode)],
        "on raises Fulcrum's ask, and turns nothing on itself"
    );
    assert!(!ctrl.state().yolo_mode);
    assert_eq!(
        ctrl.handle_intent(AgentIntent::SwitchYoloMode(false)),
        vec![AgentEffect::Root(RootOp::YoloModeOff)]
    );
}

#[test]
fn fulcrums_root_event_sets_yolo_mode_and_the_allowances_the_mark_shows() {
    use super::types::RootSign;
    let mut ctrl = connected_controller();
    assert_eq!(ctrl.state().root_sign(), None);
    let effects = ctrl.handle_intent(AgentIntent::RootState {
        yolo: false,
        allowances: vec!["t-1".into()],
    });
    assert_eq!(ctrl.state().root_sign(), Some(RootSign::Allowance));
    assert!(effects.contains(&AgentEffect::SyncMarkOverlay), "{effects:?}");
    assert!(effects.contains(&AgentEffect::NotifyMarkOverlay), "{effects:?}");

    // YOLO mode shows over an allowance.
    let _ = ctrl.handle_intent(AgentIntent::RootState {
        yolo: true,
        allowances: vec!["t-1".into()],
    });
    assert!(ctrl.state().yolo_mode);
    assert_eq!(ctrl.state().root_sign(), Some(RootSign::Yolo));
    // The same state again changes nothing.
    assert!(
        ctrl.handle_intent(AgentIntent::RootState {
            yolo: true,
            allowances: vec!["t-1".into()],
        })
        .is_empty()
    );
    let _ = ctrl.handle_intent(AgentIntent::RootState {
        yolo: false,
        allowances: Vec::new(),
    });
    assert_eq!(ctrl.state().root_sign(), None);
}

#[test]
fn the_threads_root_allowance_control_acts_on_the_thread_in_front() {
    use super::controller::RootOp;
    use super::types::ResumedThread;
    let mut ctrl = connected_controller();
    // With no thread in front there is nothing to give an allowance to.
    assert!(ctrl.handle_intent(AgentIntent::SwitchRootAllowance(true)).is_empty());

    let _ = ctrl.handle_event(AgentEvent::Resumed(ResumedThread {
        thread: "t-1".into(),
        title: "Install the tools".into(),
        cwd: "/home/person".into(),
        instance: None,
        harness_name: None,
        model: None,
        effort: None,
        mode: None,
        working: false,
        turns: Vec::new(),
    }));
    assert!(!ctrl.state().thread_has_root_allowance());
    assert_eq!(
        ctrl.handle_intent(AgentIntent::SwitchRootAllowance(true)),
        vec![AgentEffect::Root(RootOp::AskRootAllowance("t-1".into()))]
    );
    // Another thread's allowance is not this one's.
    let _ = ctrl.handle_intent(AgentIntent::RootState {
        yolo: false,
        allowances: vec!["t-2".into()],
    });
    assert!(!ctrl.state().thread_has_root_allowance());
    let _ = ctrl.handle_intent(AgentIntent::RootState {
        yolo: false,
        allowances: vec!["t-1".into(), "t-2".into()],
    });
    assert!(ctrl.state().thread_has_root_allowance());
    assert_eq!(
        ctrl.handle_intent(AgentIntent::SwitchRootAllowance(false)),
        vec![AgentEffect::Root(RootOp::EndRootAllowance("t-1".into()))]
    );
}

#[test]
fn an_ask_fulcrum_would_not_raise_is_said_in_the_drawer() {
    let mut ctrl = connected_controller();
    let _ = ctrl.handle_intent(AgentIntent::DrawerOpened);
    let effects = ctrl.handle_intent(AgentIntent::RootAskFailed(
        "Could not ask for YOLO mode: cannot ask while the desktop is locked".into(),
    ));
    assert!(effects.contains(&AgentEffect::NotifyDrawer), "{effects:?}");
    assert_eq!(
        ctrl.state().error.as_deref(),
        Some("Could not ask for YOLO mode: cannot ask while the desktop is locked")
    );
}

#[test]
fn settings_command_and_open_settings_action_launch_lever_settings() {
    let mut ctrl = connected_controller();
    let _ = ctrl.handle_intent(AgentIntent::DrawerOpened);
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::New));

    let from_action = ctrl.handle_intent(AgentIntent::Action(ThreadAction::OpenSettings {
        page: Some("harnesses".into()),
    }));
    assert!(
        from_action.contains(&AgentEffect::LaunchSettings {
            page: Some("harnesses".into()),
        }),
        "{from_action:?}"
    );
    assert!(from_action.contains(&AgentEffect::AgentKeyboard(false)));

    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("/settings".into()));
    let from_slash = ctrl.handle_intent(AgentIntent::Enter);
    assert!(
        from_slash.contains(&AgentEffect::LaunchSettings { page: None }),
        "{from_slash:?}"
    );
    assert!(from_slash.contains(&AgentEffect::SetComposerText(String::new())));
}

#[test]
fn first_run_card_shows_when_unready_or_no_harness_is_on() {
    let mut ctrl = AgentController::new(true);
    let _ = ctrl.handle_event(AgentEvent::Connected {
        status: StatusInfo {
            lever_version: "0.2.0".into(),
            harness_started: false,
            harnesses: vec!["OpenCode".into()],
            harness_ids: vec!["opencode".into()],
            free_hosted_models: false,
            models_chosen: false,
            default_mode: None,
            new_thread: Default::default(),
            last_pick: Default::default(),
            settings_error: None,
        },
        resumed: None,
        preserved_thread: None,
        resume_error: None,
    });
    assert!(ctrl.state().needs_first_run_card());
    assert!(!ctrl.state().no_harness);

    let _ = ctrl.handle_event(AgentEvent::Status(StatusInfo {
        lever_version: "0.2.0".into(),
        harness_started: false,
        harnesses: Vec::new(),
        harness_ids: Vec::new(),
        free_hosted_models: false,
        models_chosen: false,
        default_mode: None,
        new_thread: Default::default(),
        last_pick: Default::default(),
        settings_error: None,
    }));
    assert!(ctrl.state().needs_first_run_card());
    assert!(ctrl.state().no_harness);
}

#[test]
fn multi_instance_picker_fetches_each_enabled_instance_and_sends_chosen_instance() {
    use crowbar_ipc::protocol::{
        HarnessInstanceConfig, HarnessInstanceStatus, HarnessKind, InstanceModelsConfig, InstanceState,
        InstancesSnapshot,
    };

    let mut ctrl = connected_controller();
    let _ = ctrl.handle_intent(AgentIntent::DrawerOpened);
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::New));

    let open_effects = ctrl.handle_intent(AgentIntent::PickerOpened);
    assert!(
        open_effects.contains(&AgentEffect::SendLeverCommand(AgentCommand::FetchInstances)),
        "{open_effects:?}"
    );

    let inst_effects = ctrl.handle_event(AgentEvent::Instances(InstancesSnapshot {
        instances: vec![
            HarnessInstanceStatus {
                config: HarnessInstanceConfig {
                    id: "opencode".into(),
                    kind: HarnessKind::OpenCode,
                    name: "OpenCode".into(),
                    accent: "#6e9cd8".into(),
                    enabled: true,
                    program: "/usr/local/bin/opencode".into(),
                    config_dir: None,
                    args: vec!["acp".into()],
                    env: Default::default(),
                    sensitive_env: Vec::new(),
                    free_hosted_models: true,
                    models: InstanceModelsConfig::default(),
                    watch_paths: Vec::new(),
                },
                builtin: true,
                installed: true,
                state: InstanceState::SignedIn,
                version: Some("1.0".into()),
                signed_in_as: None,
                state_detail: None,
                sensitive_env_set: Vec::new(),
                keyring_locked: false,
            },
            HarnessInstanceStatus {
                config: HarnessInstanceConfig {
                    id: "acp-1".into(),
                    kind: HarnessKind::Acp,
                    name: "Local ACP".into(),
                    accent: "#74b49b".into(),
                    enabled: true,
                    program: "/usr/local/bin/acp".into(),
                    config_dir: None,
                    args: Vec::new(),
                    env: Default::default(),
                    sensitive_env: Vec::new(),
                    free_hosted_models: false,
                    models: InstanceModelsConfig::default(),
                    watch_paths: Vec::new(),
                },
                builtin: false,
                installed: true,
                state: InstanceState::SignedIn,
                version: None,
                signed_in_as: None,
                state_detail: None,
                sensitive_env_set: Vec::new(),
                keyring_locked: false,
            },
            HarnessInstanceStatus {
                config: HarnessInstanceConfig {
                    id: "claude-off".into(),
                    kind: HarnessKind::ClaudeCode,
                    name: "Claude Code".into(),
                    accent: "#d97757".into(),
                    enabled: false,
                    program: "~/.local/bin/claude".into(),
                    config_dir: None,
                    args: Vec::new(),
                    env: Default::default(),
                    sensitive_env: Vec::new(),
                    free_hosted_models: false,
                    models: InstanceModelsConfig::default(),
                    watch_paths: Vec::new(),
                },
                builtin: true,
                installed: false,
                state: InstanceState::NotInstalled,
                version: None,
                signed_in_as: None,
                state_detail: None,
                sensitive_env_set: Vec::new(),
                keyring_locked: false,
            },
        ],
        new_thread: Default::default(),
        last_pick: Default::default(),
        settings_path: None,
        settings_error: None,
        titles: Default::default(),
    }));

    assert!(
        inst_effects.contains(&AgentEffect::SendLeverCommand(AgentCommand::FetchModes {
            instance: Some("acp-1".into()),
            refresh: false,
        })),
        "{inst_effects:?}"
    );
    assert!(
        !inst_effects.contains(&AgentEffect::SendLeverCommand(AgentCommand::FetchModes {
            instance: Some("claude-off".into()),
            refresh: false,
        })),
        "disabled instance must not be queried: {inst_effects:?}"
    );

    let _ = ctrl.handle_intent(AgentIntent::Pick(crate::slash::Run::PickInstanceModel {
        instance: "acp-1".into(),
        model: "local/coder".into(),
    }));
    assert_eq!(ctrl.state().pending_instance.as_deref(), Some("acp-1"));
    assert_eq!(ctrl.state().pending_model.as_deref(), Some("local/coder"));

    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("hello".into()));
    let send_effects = ctrl.handle_intent(AgentIntent::Enter);
    assert!(
        send_effects.iter().any(|e| matches!(
            e,
            AgentEffect::SendLeverCommand(AgentCommand::Send {
                instance: Some(inst),
                model: Some(model),
                ..
            }) if inst == "acp-1" && model == "local/coder"
        )),
        "expected Send with chosen instance and model: {send_effects:?}"
    );

    // Free hosted models switch targets the enabled OpenCode instance.
    let free_effects = ctrl.handle_intent(AgentIntent::ModelPickerFreeModels(false));
    assert!(
        free_effects.contains(&AgentEffect::SendLeverCommand(AgentCommand::SetFreeModels {
            enabled: false,
            instance: Some("opencode".into()),
        })),
        "{free_effects:?}"
    );
}

#[test]
fn pending_instance_does_not_leak_to_later_threads_after_send_or_new_thread() {
    use crowbar_ipc::protocol::{
        HarnessInstanceConfig, HarnessInstanceStatus, HarnessKind, InstanceModelsConfig, InstanceState,
        InstancesSnapshot, NewThreadStart,
    };

    let make_inst = |id: &str, name: &str| HarnessInstanceStatus {
        config: HarnessInstanceConfig {
            id: id.into(),
            kind: HarnessKind::OpenCode,
            name: name.into(),
            accent: "#6e9cd8".into(),
            enabled: true,
            program: "/usr/local/bin/opencode".into(),
            config_dir: None,
            args: vec!["acp".into()],
            env: Default::default(),
            sensitive_env: Vec::new(),
            free_hosted_models: true,
            models: InstanceModelsConfig::default(),
            watch_paths: Vec::new(),
        },
        builtin: false,
        installed: true,
        state: InstanceState::SignedIn,
        version: None,
        signed_in_as: None,
        state_detail: None,
        sensitive_env_set: Vec::new(),
        keyring_locked: false,
    };

    let mut ctrl = connected_controller();
    let _ = ctrl.handle_intent(AgentIntent::DrawerOpened);
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::New));
    let _ = ctrl.handle_event(AgentEvent::Instances(InstancesSnapshot {
        instances: vec![make_inst("opencode", "OpenCode"), make_inst("work", "Work")],
        new_thread: NewThreadStart {
            instance: Some("opencode".into()),
            ..Default::default()
        },
        last_pick: Default::default(),
        settings_path: None,
        settings_error: None,
        titles: Default::default(),
    }));

    // Pick a Model from the second instance and send the first thread.
    let _ = ctrl.handle_intent(AgentIntent::Pick(crate::slash::Run::PickInstanceModel {
        instance: "work".into(),
        model: "work/model".into(),
    }));
    assert_eq!(ctrl.state().pending_instance.as_deref(), Some("work"));
    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("first".into()));
    let _ = ctrl.handle_intent(AgentIntent::Enter);
    let _ = ctrl.handle_event(AgentEvent::Sent {
        thread: "t-1".into(),
        turn: 1,
    });
    assert_eq!(ctrl.state().thread_instance.as_deref(), Some("work"));
    assert_eq!(ctrl.state().pending_instance, None);

    // Start a fresh thread: configured starting harness ("opencode") applies,
    // not the earlier one-off pick ("work").
    let _ = ctrl.handle_event(AgentEvent::Done {
        thread: "t-1".into(),
        turn: 1,
    });
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::New));
    assert_eq!(ctrl.state().pending_instance, None);
    assert_eq!(ctrl.state().active_instance(), Some("opencode"));
}

#[test]
fn instances_update_invalidates_cached_offers_when_models_config_changes() {
    use crowbar_ipc::protocol::{
        HarnessInstanceConfig, HarnessInstanceStatus, HarnessKind, InstanceModelsConfig, InstanceState,
        InstancesSnapshot,
    };

    let make_inst = |id: &str, hidden: Vec<String>| HarnessInstanceStatus {
        config: HarnessInstanceConfig {
            id: id.into(),
            kind: HarnessKind::OpenCode,
            name: id.into(),
            accent: "#6e9cd8".into(),
            enabled: true,
            program: "/usr/local/bin/opencode".into(),
            config_dir: None,
            args: vec!["acp".into()],
            env: Default::default(),
            sensitive_env: Vec::new(),
            free_hosted_models: true,
            models: InstanceModelsConfig {
                hidden,
                ..Default::default()
            },
            watch_paths: Vec::new(),
        },
        builtin: false,
        installed: true,
        state: InstanceState::SignedIn,
        version: None,
        signed_in_as: None,
        state_detail: None,
        sensitive_env_set: Vec::new(),
        keyring_locked: false,
    };

    let mut ctrl = connected_controller();
    let _ = ctrl.handle_intent(AgentIntent::DrawerOpened);
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::New));
    let _ = ctrl.handle_intent(AgentIntent::PickerOpened);
    let _ = ctrl.handle_event(AgentEvent::Instances(InstancesSnapshot {
        instances: vec![make_inst("opencode", vec![]), make_inst("second", vec![])],
        new_thread: Default::default(),
        last_pick: Default::default(),
        settings_path: None,
        settings_error: None,
        titles: Default::default(),
    }));
    let _ = ctrl.handle_event(AgentEvent::Offer(Offer {
        instance: Some("second".into()),
        models: vec![ModelInfo {
            id: "second/a".into(),
            name: "A".into(),
            provider: Some("second".into()),
            provider_name: None,
            starred: false,
            added: false,
        }],
        modes: vec![],
        default_model: None,
        free_hosted_models: true,
        supported: true,
        steering: false,
    }));
    assert!(ctrl.state().instance_offers.contains_key("second"));

    // Updating the second instance's hidden Models evicts its cached offer and
    // causes the open picker to fetch a fresh offer for it.
    let effects = ctrl.handle_event(AgentEvent::Instances(InstancesSnapshot {
        instances: vec![
            make_inst("opencode", vec![]),
            make_inst("second", vec!["second/a".into()]),
        ],
        new_thread: Default::default(),
        last_pick: Default::default(),
        settings_path: None,
        settings_error: None,
        titles: Default::default(),
    }));
    assert!(!ctrl.state().instance_offers.contains_key("second"));
    assert!(
        effects.contains(&AgentEffect::SendLeverCommand(AgentCommand::FetchModes {
            instance: Some("second".into()),
            refresh: false,
        })),
        "{effects:?}"
    );
}

#[test]
fn no_harness_first_run_card_focuses_surface_and_moves_focus_to_composer_when_enabled() {
    let mut ctrl = AgentController::new(true);
    let _ = ctrl.handle_event(AgentEvent::Connected {
        status: StatusInfo {
            lever_version: "0.2.0".into(),
            harness_started: false,
            harnesses: Vec::new(),
            harness_ids: Vec::new(),
            free_hosted_models: false,
            models_chosen: false,
            default_mode: None,
            new_thread: Default::default(),
            last_pick: Default::default(),
            settings_error: None,
        },
        resumed: None,
        preserved_thread: None,
        resume_error: None,
    });
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::New));
    let opened = ctrl.handle_intent(AgentIntent::DrawerOpened);
    assert!(opened.contains(&AgentEffect::Focus(FocusTarget::Surface)), "{opened:?}");

    // Switching a harness on in Lever Settings moves focus into the composer.
    let ready = ctrl.handle_event(AgentEvent::Status(StatusInfo {
        lever_version: "0.2.0".into(),
        harness_started: true,
        harnesses: vec!["OpenCode".into()],
        harness_ids: vec!["opencode".into()],
        free_hosted_models: true,
        models_chosen: true,
        default_mode: None,
        new_thread: Default::default(),
        last_pick: Default::default(),
        settings_error: None,
    }));
    assert!(ready.contains(&AgentEffect::Focus(FocusTarget::Composer)), "{ready:?}");
}

#[test]
fn picking_settings_from_slash_menu_clears_slash_draft() {
    let mut ctrl = connected_controller();
    let _ = ctrl.handle_intent(AgentIntent::DrawerOpened);
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::New));
    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("/model ".into()));

    let effects = ctrl.handle_intent(AgentIntent::Pick(crate::slash::Run::Settings));
    assert!(
        effects.contains(&AgentEffect::LaunchSettings { page: None }),
        "{effects:?}"
    );
    assert!(
        effects.contains(&AgentEffect::SetComposerText(String::new())),
        "expected slash draft cleared: {effects:?}"
    );
}

#[test]
fn two_opencode_instances_keep_free_models_switch_display_and_target_aligned() {
    use crowbar_ipc::protocol::{
        HarnessInstanceConfig, HarnessInstanceStatus, HarnessKind, InstanceModelsConfig, InstanceState,
        InstancesSnapshot, NewThreadStart,
    };

    let make_oc = |id: &str, free: bool| HarnessInstanceStatus {
        config: HarnessInstanceConfig {
            id: id.into(),
            kind: HarnessKind::OpenCode,
            name: id.into(),
            accent: "#6e9cd8".into(),
            enabled: true,
            program: "/usr/local/bin/opencode".into(),
            config_dir: None,
            args: vec!["acp".into()],
            env: Default::default(),
            sensitive_env: Vec::new(),
            free_hosted_models: free,
            models: InstanceModelsConfig::default(),
            watch_paths: Vec::new(),
        },
        builtin: false,
        installed: true,
        state: InstanceState::SignedIn,
        version: None,
        signed_in_as: None,
        state_detail: None,
        sensitive_env_set: Vec::new(),
        keyring_locked: false,
    };

    let mut ctrl = connected_controller();
    let _ = ctrl.handle_intent(AgentIntent::DrawerOpened);
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::New));
    let _ = ctrl.handle_event(AgentEvent::Instances(InstancesSnapshot {
        instances: vec![make_oc("oc-a", true), make_oc("oc-b", false)],
        new_thread: NewThreadStart {
            instance: Some("oc-b".into()),
            ..Default::default()
        },
        last_pick: Default::default(),
        settings_path: None,
        settings_error: None,
        titles: Default::default(),
    }));

    // Active instance is oc-b, so display and toggle target both refer to oc-b.
    assert_eq!(ctrl.state().opencode_instance_id(), Some("oc-b"));
    assert!(!ctrl.state().opencode_free_hosted_models());
    let effects = ctrl.handle_intent(AgentIntent::ModelPickerFreeModels(true));
    assert!(
        effects.contains(&AgentEffect::SendLeverCommand(AgentCommand::SetFreeModels {
            enabled: true,
            instance: Some("oc-b".into()),
        })),
        "{effects:?}"
    );
}

#[test]
fn empty_offer_on_unready_instance_does_not_block_when_another_instance_is_ready() {
    use crowbar_ipc::protocol::{
        HarnessInstanceConfig, HarnessInstanceStatus, HarnessKind, InstanceModelsConfig, InstanceState,
        InstancesSnapshot, NewThreadStart,
    };

    let mut ctrl = AgentController::new(true);
    let _ = ctrl.handle_event(AgentEvent::Connected {
        status: StatusInfo {
            lever_version: "0.2.0".into(),
            harness_started: true,
            harnesses: vec!["OpenCode".into(), "Claude Code".into()],
            harness_ids: vec!["opencode".into(), "claude".into()],
            free_hosted_models: false,
            models_chosen: true,
            default_mode: None,
            new_thread: NewThreadStart {
                instance: Some("opencode".into()),
                ..Default::default()
            },
            last_pick: Default::default(),
            settings_error: None,
        },
        resumed: None,
        preserved_thread: None,
        resume_error: None,
    });
    let _ = ctrl.handle_event(AgentEvent::Instances(InstancesSnapshot {
        instances: vec![
            HarnessInstanceStatus {
                config: HarnessInstanceConfig {
                    id: "opencode".into(),
                    kind: HarnessKind::OpenCode,
                    name: "OpenCode".into(),
                    accent: "#6e9cd8".into(),
                    enabled: true,
                    program: "/usr/local/bin/opencode".into(),
                    config_dir: None,
                    args: vec!["acp".into()],
                    env: Default::default(),
                    sensitive_env: Vec::new(),
                    free_hosted_models: false,
                    models: InstanceModelsConfig::default(),
                    watch_paths: Vec::new(),
                },
                builtin: true,
                installed: true,
                state: InstanceState::NotSignedIn,
                version: None,
                signed_in_as: None,
                state_detail: None,
                sensitive_env_set: Vec::new(),
                keyring_locked: false,
            },
            HarnessInstanceStatus {
                config: HarnessInstanceConfig {
                    id: "claude".into(),
                    kind: HarnessKind::ClaudeCode,
                    name: "Claude Code".into(),
                    accent: "#d97757".into(),
                    enabled: true,
                    program: "~/.local/bin/claude".into(),
                    config_dir: None,
                    args: Vec::new(),
                    env: Default::default(),
                    sensitive_env: Vec::new(),
                    free_hosted_models: false,
                    models: InstanceModelsConfig::default(),
                    watch_paths: Vec::new(),
                },
                builtin: true,
                installed: true,
                state: InstanceState::SignedIn,
                version: None,
                signed_in_as: None,
                state_detail: None,
                sensitive_env_set: Vec::new(),
                keyring_locked: false,
            },
        ],
        new_thread: NewThreadStart {
            instance: Some("opencode".into()),
            ..Default::default()
        },
        last_pick: Default::default(),
        settings_path: None,
        settings_error: None,
        titles: Default::default(),
    }));

    // An empty offer for unsigned-in OpenCode must not flip models_chosen back
    // to false while Claude Code is enabled and signed in.
    let _ = ctrl.handle_event(AgentEvent::Offer(Offer {
        instance: Some("opencode".into()),
        models: Vec::new(),
        modes: Vec::new(),
        default_model: None,
        free_hosted_models: false,
        supported: true,
        steering: false,
    }));
    assert!(ctrl.state().models_chosen);
    assert!(!ctrl.state().needs_first_run_card());
}

#[test]
fn live_instances_broadcast_dismisses_first_run_card_and_focuses_composer() {
    use crowbar_ipc::protocol::{
        HarnessInstanceConfig, HarnessInstanceStatus, HarnessKind, InstanceModelsConfig, InstanceState,
        InstancesSnapshot,
    };

    let mut ctrl = AgentController::new(true);
    let _ = ctrl.handle_event(AgentEvent::Connected {
        status: StatusInfo {
            lever_version: "0.2.0".into(),
            harness_started: false,
            harnesses: Vec::new(),
            harness_ids: Vec::new(),
            free_hosted_models: false,
            models_chosen: false,
            default_mode: None,
            new_thread: Default::default(),
            last_pick: Default::default(),
            settings_error: None,
        },
        resumed: None,
        preserved_thread: None,
        resume_error: None,
    });
    let _ = ctrl.handle_intent(AgentIntent::DrawerOpened);
    assert!(ctrl.state().needs_first_run_card());
    assert!(ctrl.state().list_view);

    // Switching on a Ready ACP instance in Lever Settings only broadcasts
    // `Event::Instances` (not `Event::Status`); the first-run card must clear
    // live and move focus into the composer.
    let effects = ctrl.handle_event(AgentEvent::Instances(InstancesSnapshot {
        instances: vec![HarnessInstanceStatus {
            config: HarnessInstanceConfig {
                id: "local-acp".into(),
                kind: HarnessKind::Acp,
                name: "Local ACP".into(),
                accent: "#6d8191".into(),
                enabled: true,
                program: "/usr/local/bin/acp".into(),
                config_dir: None,
                args: Vec::new(),
                env: Default::default(),
                sensitive_env: Vec::new(),
                free_hosted_models: false,
                models: InstanceModelsConfig::default(),
                watch_paths: Vec::new(),
            },
            builtin: false,
            installed: true,
            state: InstanceState::Ready,
            version: None,
            signed_in_as: None,
            state_detail: None,
            sensitive_env_set: Vec::new(),
            keyring_locked: false,
        }],
        new_thread: Default::default(),
        last_pick: Default::default(),
        settings_path: None,
        settings_error: None,
        titles: Default::default(),
    }));
    assert!(ctrl.state().models_chosen);
    assert!(!ctrl.state().needs_first_run_card());
    assert!(!ctrl.state().list_view);
    assert!(
        effects.contains(&AgentEffect::Focus(FocusTarget::Composer)),
        "{effects:?}"
    );

    // Conversely, turning off the only ready harness while an unsigned-in
    // harness remains on brings the first-run card back live.
    let _ = ctrl.handle_event(AgentEvent::Instances(InstancesSnapshot {
        instances: vec![HarnessInstanceStatus {
            config: HarnessInstanceConfig {
                id: "opencode".into(),
                kind: HarnessKind::OpenCode,
                name: "OpenCode".into(),
                accent: "#49d7e8".into(),
                enabled: true,
                program: "/usr/local/bin/opencode".into(),
                config_dir: None,
                args: vec!["acp".into()],
                env: Default::default(),
                sensitive_env: Vec::new(),
                free_hosted_models: false,
                models: InstanceModelsConfig::default(),
                watch_paths: Vec::new(),
            },
            builtin: true,
            installed: true,
            state: InstanceState::NotSignedIn,
            version: None,
            signed_in_as: None,
            state_detail: None,
            sensitive_env_set: Vec::new(),
            keyring_locked: false,
        }],
        new_thread: Default::default(),
        last_pick: Default::default(),
        settings_path: None,
        settings_error: None,
        titles: Default::default(),
    }));
    assert!(!ctrl.state().models_chosen);
    assert!(ctrl.state().needs_first_run_card());
}

#[test]
fn disabling_pending_instance_and_pinning_another_harness_do_not_leak_model_or_effort() {
    use crowbar_ipc::protocol::{
        HarnessInstanceConfig, HarnessInstanceStatus, HarnessKind, InstanceModelsConfig, InstanceState,
        InstancesSnapshot, LastPick, NewThreadStart,
    };

    let make_inst = |id: &str, enabled: bool| HarnessInstanceStatus {
        config: HarnessInstanceConfig {
            id: id.into(),
            kind: HarnessKind::OpenCode,
            name: id.into(),
            accent: "#6e9cd8".into(),
            enabled,
            program: "/usr/local/bin/opencode".into(),
            config_dir: None,
            args: vec!["acp".into()],
            env: Default::default(),
            sensitive_env: Vec::new(),
            free_hosted_models: true,
            models: InstanceModelsConfig::default(),
            watch_paths: Vec::new(),
        },
        builtin: false,
        installed: true,
        state: InstanceState::SignedIn,
        version: None,
        signed_in_as: None,
        state_detail: None,
        sensitive_env_set: Vec::new(),
        keyring_locked: false,
    };

    let mut ctrl = connected_controller();
    let _ = ctrl.handle_intent(AgentIntent::DrawerOpened);
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::New));

    // Pinned starting harness "a" with no pinned Model must not inherit
    // last_pick from harness "b".
    let _ = ctrl.handle_event(AgentEvent::Instances(InstancesSnapshot {
        instances: vec![make_inst("a", true), make_inst("b", true)],
        new_thread: NewThreadStart {
            instance: Some("a".into()),
            model: None,
            effort: None,
            mode: None,
        },
        last_pick: LastPick {
            instance: Some("b".into()),
            model: Some("b/only".into()),
            effort: Some("high".into()),
        },
        settings_path: None,
        settings_error: None,
        titles: Default::default(),
    }));
    assert_eq!(ctrl.state().last_model, None);
    assert_eq!(ctrl.state().last_effort, None);

    // Pick a Model + effort on "b", then disable "b" mid-draft: pending_model
    // and pending_effort must clear with pending_instance.
    let _ = ctrl.handle_intent(AgentIntent::Pick(crate::slash::Run::PickInstanceModel {
        instance: "b".into(),
        model: "shared/model".into(),
    }));
    let _ = ctrl.handle_intent(AgentIntent::Pick(crate::slash::Run::PickEffort("high".into())));
    assert_eq!(ctrl.state().pending_instance.as_deref(), Some("b"));
    assert_eq!(ctrl.state().pending_model.as_deref(), Some("shared/model"));
    assert_eq!(ctrl.state().pending_effort.as_deref(), Some("high"));

    let _ = ctrl.handle_event(AgentEvent::Instances(InstancesSnapshot {
        instances: vec![make_inst("a", true), make_inst("b", false)],
        new_thread: NewThreadStart {
            instance: Some("a".into()),
            ..Default::default()
        },
        last_pick: Default::default(),
        settings_path: None,
        settings_error: None,
        titles: Default::default(),
    }));
    assert_eq!(ctrl.state().pending_instance, None);
    assert_eq!(ctrl.state().pending_model, None);
    assert_eq!(ctrl.state().pending_effort, None);
}

#[test]
fn switching_instances_with_same_model_id_refetches_efforts() {
    use crowbar_ipc::protocol::{
        HarnessInstanceConfig, HarnessInstanceStatus, HarnessKind, InstanceModelsConfig, InstanceState,
        InstancesSnapshot,
    };

    let make_inst = |id: &str| HarnessInstanceStatus {
        config: HarnessInstanceConfig {
            id: id.into(),
            kind: HarnessKind::OpenCode,
            name: id.into(),
            accent: "#6e9cd8".into(),
            enabled: true,
            program: "/usr/local/bin/opencode".into(),
            config_dir: None,
            args: vec!["acp".into()],
            env: Default::default(),
            sensitive_env: Vec::new(),
            free_hosted_models: true,
            models: InstanceModelsConfig::default(),
            watch_paths: Vec::new(),
        },
        builtin: false,
        installed: true,
        state: InstanceState::SignedIn,
        version: None,
        signed_in_as: None,
        state_detail: None,
        sensitive_env_set: Vec::new(),
        keyring_locked: false,
    };

    let mut ctrl = connected_controller();
    let _ = ctrl.handle_intent(AgentIntent::DrawerOpened);
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::New));
    let _ = ctrl.handle_intent(AgentIntent::PickerOpened);
    let _ = ctrl.handle_event(AgentEvent::Instances(InstancesSnapshot {
        instances: vec![make_inst("a"), make_inst("b")],
        new_thread: Default::default(),
        last_pick: Default::default(),
        settings_path: None,
        settings_error: None,
        titles: Default::default(),
    }));
    let _ = ctrl.handle_intent(AgentIntent::Pick(crate::slash::Run::PickInstanceModel {
        instance: "a".into(),
        model: "shared/model".into(),
    }));
    let _ = ctrl.handle_event(AgentEvent::Efforts {
        instance: Some("a".into()),
        model: "shared/model".into(),
        efforts: vec![EffortInfo {
            id: "low".into(),
            name: "Low".into(),
        }],
    });
    assert!(ctrl.state().efforts.contains_key("shared/model"));

    // Switching to instance "b" with the same Model ID clears instance "a"'s
    // cached efforts and asks Lever for instance "b"'s effort levels.
    let effects = ctrl.handle_intent(AgentIntent::Pick(crate::slash::Run::PickInstanceModel {
        instance: "b".into(),
        model: "shared/model".into(),
    }));
    assert!(!ctrl.state().efforts.contains_key("shared/model"));
    assert!(
        effects.contains(&AgentEffect::SendLeverCommand(AgentCommand::FetchEfforts {
            instance: Some("b".into()),
            model: "shared/model".into(),
        })),
        "{effects:?}"
    );
}

#[test]
fn disabling_pinned_harness_clears_its_pinned_model_and_launch_edits_evict_offers() {
    use crowbar_ipc::protocol::{
        HarnessInstanceConfig, HarnessInstanceStatus, HarnessKind, InstanceModelsConfig, InstanceState,
        InstancesSnapshot, NewThreadStart,
    };

    let make_inst = |id: &str, enabled: bool, args: Vec<&str>| HarnessInstanceStatus {
        config: HarnessInstanceConfig {
            id: id.into(),
            kind: HarnessKind::Acp,
            name: id.into(),
            accent: "#6e9cd8".into(),
            enabled,
            program: "/usr/local/bin/acp".into(),
            config_dir: None,
            args: args.into_iter().map(String::from).collect(),
            env: Default::default(),
            sensitive_env: Vec::new(),
            free_hosted_models: false,
            models: InstanceModelsConfig::default(),
            watch_paths: Vec::new(),
        },
        builtin: false,
        installed: true,
        state: InstanceState::Ready,
        version: None,
        signed_in_as: None,
        state_detail: None,
        sensitive_env_set: Vec::new(),
        keyring_locked: false,
    };

    let mut ctrl = connected_controller();
    let _ = ctrl.handle_intent(AgentIntent::DrawerOpened);
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::New));
    let _ = ctrl.handle_intent(AgentIntent::PickerOpened);

    // Pin harness "a" and its Model "a/pinned", then disable "a" while "b" stays on.
    let _ = ctrl.handle_event(AgentEvent::Instances(InstancesSnapshot {
        instances: vec![make_inst("a", true, vec![]), make_inst("b", true, vec![])],
        new_thread: NewThreadStart {
            instance: Some("a".into()),
            model: Some("a/pinned".into()),
            effort: Some("high".into()),
            mode: None,
        },
        last_pick: Default::default(),
        settings_path: None,
        settings_error: None,
        titles: Default::default(),
    }));
    assert_eq!(ctrl.state().last_model.as_deref(), Some("a/pinned"));

    let _ = ctrl.handle_event(AgentEvent::Instances(InstancesSnapshot {
        instances: vec![make_inst("a", false, vec![]), make_inst("b", true, vec![])],
        new_thread: NewThreadStart {
            instance: Some("a".into()),
            model: Some("a/pinned".into()),
            effort: Some("high".into()),
            mode: None,
        },
        last_pick: Default::default(),
        settings_path: None,
        settings_error: None,
        titles: Default::default(),
    }));
    assert_eq!(ctrl.state().active_instance(), Some("b"));
    assert_eq!(ctrl.state().last_model, None);
    assert_eq!(ctrl.state().last_effort, None);

    // Cache an offer for "b", then change "b"'s launch args: cached offer must
    // be evicted so the picker fetches fresh Models from the updated process.
    let _ = ctrl.handle_event(AgentEvent::Offer(Offer {
        instance: Some("b".into()),
        models: vec![ModelInfo {
            id: "b/old".into(),
            name: "Old".into(),
            provider: Some("b".into()),
            provider_name: None,
            starred: false,
            added: false,
        }],
        modes: vec![],
        default_model: None,
        free_hosted_models: false,
        supported: true,
        steering: false,
    }));
    assert!(ctrl.state().instance_offers.contains_key("b"));

    let _ = ctrl.handle_event(AgentEvent::Instances(InstancesSnapshot {
        instances: vec![make_inst("a", false, vec![]), make_inst("b", true, vec!["--new"])],
        new_thread: Default::default(),
        last_pick: Default::default(),
        settings_path: None,
        settings_error: None,
        titles: Default::default(),
    }));
    assert!(!ctrl.state().instance_offers.contains_key("b"));
    assert!(!ctrl.state().offer_known);
}

#[test]
fn answering_structured_question_emits_answer_question_command() {
    use super::types::{Request, RequestAnswer, RequestQuestion, RequestQuestionOption, RequestState, ResumedThread};
    use std::collections::BTreeMap;

    let mut ctrl = connected_controller();
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::Open("t-q".into())));
    let _ = ctrl.handle_event(AgentEvent::Resumed(ResumedThread {
        thread: "t-q".into(),
        title: "Question".into(),
        cwd: "/home/person".into(),
        instance: None,
        harness_name: None,
        model: None,
        effort: None,
        mode: None,
        working: true,
        turns: vec![Turn {
            turn: 1,
            message: "choose".into(),
            context: None,
            shares: Vec::new(),
            answer: String::new(),
            acts: Vec::new(),
            notes: Vec::new(),
            requests: Vec::new(),
            share_requests: Vec::new(),
            mode: None,
            steered: Vec::new(),
            queued: Vec::new(),
            subagents: Vec::new(),
            state: TurnState::Working,
            started: Some(1),
            ended: None,
            from_harness: false,
            from_wait: false,
        }],
    }));
    let _ = ctrl.handle_event(AgentEvent::Request {
        thread: "t-q".into(),
        turn: 1,
        request: Request {
            id: "r-q".into(),
            act: None,
            subagent: None,
            kind: "question".into(),
            title: "Scope".into(),
            detail: "Pick storage".into(),
            path: None,
            answers: vec![RequestAnswer {
                answer: "no".into(),
                name: "Skip".into(),
            }],
            questions: vec![RequestQuestion {
                id: "q-1".into(),
                header: Some("Scope".into()),
                prompt: "Pick storage".into(),
                multi_select: false,
                options: vec![RequestQuestionOption {
                    id: "option-1".into(),
                    label: "SQLite".into(),
                    description: None,
                    preview: None,
                }],
            }],
            state: RequestState::Waiting,
            answer: None,
            sending: None,
        },
    });
    // Alt+digit must not auto-trigger Skip or options on structured question cards.
    let alt_effects = ctrl.handle_intent(AgentIntent::AnswerWaiting(0));
    assert!(
        !alt_effects
            .iter()
            .any(|e| matches!(e, AgentEffect::SendLeverCommand(_))),
        "Alt+1 must not answer a structured question card"
    );

    let _ = ctrl.handle_intent(AgentIntent::QuestionToggleOption {
        request: "r-q".into(),
        question_id: "q-1".into(),
        option_label: "SQLite".into(),
    });
    let effects = ctrl.handle_intent(AgentIntent::QuestionAdvance { request: "r-q".into() });
    let mut responses = BTreeMap::new();
    responses.insert("q-1".into(), "SQLite".into());
    assert!(effects.contains(&AgentEffect::LogRequestAnswer("reply".into())));
    assert!(
        effects.contains(&AgentEffect::SendLeverCommand(AgentCommand::AnswerQuestion {
            thread: "t-q".into(),
            request: "r-q".into(),
            responses,
        }))
    );
}

#[test]
fn pending_question_docks_over_composer_stashes_draft_steps_and_submits() {
    use super::types::{Request, RequestAnswer, RequestQuestion, RequestQuestionOption, RequestState, ResumedThread};
    use std::collections::BTreeMap;

    let mut ctrl = connected_controller();
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::Open("t-qa".into())));
    let _ = ctrl.handle_event(AgentEvent::Resumed(ResumedThread {
        thread: "t-qa".into(),
        title: "Q&A flow".into(),
        cwd: "/home/person".into(),
        instance: None,
        harness_name: None,
        model: None,
        effort: None,
        mode: None,
        working: true,
        turns: vec![Turn {
            turn: 1,
            message: "help".into(),
            context: None,
            shares: Vec::new(),
            answer: String::new(),
            acts: Vec::new(),
            notes: Vec::new(),
            requests: Vec::new(),
            share_requests: Vec::new(),
            mode: None,
            steered: Vec::new(),
            queued: Vec::new(),
            subagents: Vec::new(),
            state: TurnState::Working,
            started: Some(1),
            ended: None,
            from_harness: false,
            from_wait: false,
        }],
    }));
    let _ = ctrl.handle_intent(AgentIntent::DrawerOpened);
    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("finish refactor later".into()));
    assert_eq!(ctrl.current_draft(), "finish refactor later");

    // Receiving a structured question stashes the thread draft, clears composer text,
    // and updates the composer placeholder.
    let effects = ctrl.handle_event(AgentEvent::Request {
        thread: "t-qa".into(),
        turn: 1,
        request: Request {
            id: "r-qa".into(),
            act: None,
            subagent: None,
            kind: "question".into(),
            title: "Question".into(),
            detail: "Configure?".into(),
            path: None,
            answers: vec![RequestAnswer {
                answer: "no".into(),
                name: "Skip".into(),
            }],
            questions: vec![
                RequestQuestion {
                    id: "q-1".into(),
                    header: Some("DB".into()),
                    prompt: "Which database?".into(),
                    multi_select: false,
                    options: vec![
                        RequestQuestionOption {
                            id: "option-1".into(),
                            label: "PostgreSQL".into(),
                            description: Some("ACID SQL".into()),
                            preview: Some("CREATE TABLE users();".into()),
                        },
                        RequestQuestionOption {
                            id: "option-2".into(),
                            label: "SQLite".into(),
                            description: None,
                            preview: None,
                        },
                    ],
                },
                RequestQuestion {
                    id: "q-2".into(),
                    header: Some("Features".into()),
                    prompt: "Which features?".into(),
                    multi_select: true,
                    options: vec![
                        RequestQuestionOption {
                            id: "option-1".into(),
                            label: "Auth".into(),
                            description: None,
                            preview: None,
                        },
                        RequestQuestionOption {
                            id: "option-2".into(),
                            label: "Metrics".into(),
                            description: None,
                            preview: None,
                        },
                    ],
                },
            ],
            state: RequestState::Waiting,
            answer: None,
            sending: None,
        },
    });
    assert!(effects.contains(&AgentEffect::SetComposerText(String::new())));
    assert!(effects.contains(&AgentEffect::SetComposerPlaceholder(
        "Type your own answer, or leave this blank to use the selected option".into()
    )));
    assert_eq!(ctrl.current_draft(), "");
    assert_eq!(ctrl.draft_for("t-qa"), Some("finish refactor later"));
    let snap = ctrl.render_snapshot();
    let pq = snap.pending_question.expect("active question");
    assert_eq!(pq.question_index, 0);
    assert_eq!(pq.question_count, 2);
    assert!(!pq.can_advance);

    // Selecting option on Q1 marks it selected; typing custom text overrides selected;
    // clearing custom text restores the option; slash menu stays suppressed.
    let _ = ctrl.handle_intent(AgentIntent::QuestionToggleOption {
        request: "r-qa".into(),
        question_id: "q-1".into(),
        option_label: "PostgreSQL".into(),
    });
    assert_eq!(
        ctrl.render_snapshot().pending_question.unwrap().selected_options,
        vec!["PostgreSQL"]
    );
    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("/mode".into()));
    assert!(ctrl.menu().is_none(), "slash menu must stay closed during Q&A");
    let pq_custom = ctrl.render_snapshot().pending_question.unwrap();
    assert!(pq_custom.selected_options.is_empty());
    assert_eq!(pq_custom.custom_answer, "/mode");

    let _ = ctrl.handle_intent(AgentIntent::DraftChanged(String::new()));
    assert_eq!(
        ctrl.render_snapshot().pending_question.unwrap().selected_options,
        vec!["PostgreSQL"]
    );

    // Advance via Enter from Q1 to Q2, go Previous and Next again, toggle two multi-select options, then submit via Enter.
    let _ = ctrl.handle_intent(AgentIntent::Enter);
    assert_eq!(ctrl.render_snapshot().pending_question.unwrap().question_index, 1);
    let _ = ctrl.handle_intent(AgentIntent::AskToggleCollapsed);
    assert!(ctrl.render_snapshot().pending_question.unwrap().collapsed);
    let _ = ctrl.handle_intent(AgentIntent::AskToggleCollapsed);

    let _ = ctrl.handle_intent(AgentIntent::QuestionPrevious { request: "r-qa".into() });
    assert_eq!(ctrl.render_snapshot().pending_question.unwrap().question_index, 0);
    let _ = ctrl.handle_intent(AgentIntent::QuestionAdvance { request: "r-qa".into() });

    let _ = ctrl.handle_intent(AgentIntent::QuestionToggleOption {
        request: "r-qa".into(),
        question_id: "q-2".into(),
        option_label: "Auth".into(),
    });
    let _ = ctrl.handle_intent(AgentIntent::QuestionToggleOption {
        request: "r-qa".into(),
        question_id: "q-2".into(),
        option_label: "Metrics".into(),
    });

    let submit_effects = ctrl.handle_intent(AgentIntent::Enter);
    let expected = BTreeMap::from([
        ("q-1".into(), "PostgreSQL".into()),
        ("q-2".into(), "Auth, Metrics".into()),
    ]);
    assert!(
        submit_effects.contains(&AgentEffect::SendLeverCommand(AgentCommand::AnswerQuestion {
            thread: "t-qa".into(),
            request: "r-qa".into(),
            responses: expected,
        }))
    );

    // Once Lever marks the request Answered, stashed thread draft & default placeholder come back.
    let done_effects = ctrl.handle_event(AgentEvent::Request {
        thread: "t-qa".into(),
        turn: 1,
        request: Request {
            id: "r-qa".into(),
            act: None,
            subagent: None,
            kind: "question".into(),
            title: "Question".into(),
            detail: "Configure?".into(),
            path: None,
            answers: vec![],
            questions: vec![],
            state: RequestState::Answered,
            answer: Some("PostgreSQL".into()),
            sending: None,
        },
    });
    assert!(done_effects.contains(&AgentEffect::SetComposerText("finish refactor later".into())));
    assert!(done_effects.contains(&AgentEffect::SetComposerPlaceholder(
        "Ask the Agent. / for commands".into()
    )));
    assert!(ctrl.render_snapshot().pending_question.is_none());
    assert_eq!(ctrl.current_draft(), "finish refactor later");
}

#[test]
fn waiting_permission_and_share_requests_dock_in_pending_ask_queue_without_hijacking_draft() {
    use super::controller::PendingAskKind;
    use super::types::{
        Request, RequestAnswer, RequestQuestion, RequestQuestionOption, RequestState, ResumedThread, ShareRequest,
    };

    let mut ctrl = connected_controller();
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::Open("t-asks".into())));
    let _ = ctrl.handle_event(AgentEvent::Resumed(ResumedThread {
        thread: "t-asks".into(),
        title: "Asks".into(),
        cwd: "/home/person".into(),
        instance: None,
        harness_name: None,
        model: None,
        effort: None,
        mode: None,
        working: true,
        turns: vec![Turn {
            turn: 1,
            message: "check".into(),
            context: None,
            shares: Vec::new(),
            answer: String::new(),
            acts: Vec::new(),
            notes: Vec::new(),
            requests: Vec::new(),
            share_requests: Vec::new(),
            mode: None,
            steered: Vec::new(),
            queued: Vec::new(),
            subagents: Vec::new(),
            state: TurnState::Working,
            started: Some(1),
            ended: None,
            from_harness: false,
            from_wait: false,
        }],
    }));
    let _ = ctrl.handle_intent(AgentIntent::DrawerOpened);
    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("keep my draft".into()));

    // 1. A permission request docks in `pending_ask` while leaving composer draft/placeholder intact.
    let perm_effects = ctrl.handle_event(AgentEvent::Request {
        thread: "t-asks".into(),
        turn: 1,
        request: Request {
            id: "r-cmd".into(),
            act: None,
            subagent: None,
            kind: "command".into(),
            title: "id -un".into(),
            detail: "id -un".into(),
            path: None,
            answers: vec![
                RequestAnswer {
                    answer: "once".into(),
                    name: "Allow once".into(),
                },
                RequestAnswer {
                    answer: "no".into(),
                    name: "Reject".into(),
                },
            ],
            questions: Vec::new(),
            state: RequestState::Waiting,
            answer: None,
            sending: None,
        },
    });
    assert!(
        !perm_effects
            .iter()
            .any(|e| matches!(e, AgentEffect::SetComposerText(_)))
    );
    assert_eq!(ctrl.current_draft(), "keep my draft");
    let snap = ctrl.render_snapshot();
    assert!(snap.pending_question.is_none());
    let ask = snap.pending_ask.expect("docked permission ask");
    assert_eq!(ask.id, "r-cmd");
    assert_eq!(ask.pending_count, 1);
    assert!(!ask.collapsed);
    assert!(matches!(ask.kind, PendingAskKind::Request { .. }));

    // Collapsing toggles `collapsed`; when a Share request also waits behind it, `pending_count` is 2.
    let _ = ctrl.handle_intent(AgentIntent::AskToggleCollapsed);
    assert!(ctrl.render_snapshot().pending_ask.unwrap().collapsed);
    let _ = ctrl.handle_event(AgentEvent::ShareRequest {
        thread: "t-asks".into(),
        turn: 1,
        request: ShareRequest {
            id: "sh-win".into(),
            kind: "window".into(),
            target: Some("0x2".into()),
            label: Some("Editor".into()),
            state: RequestState::Waiting,
            answer: None,
            sending: None,
            error: None,
        },
    });
    let ask = ctrl.render_snapshot().pending_ask.unwrap();
    assert_eq!(ask.id, "r-cmd");
    assert_eq!(ask.pending_count, 2);

    // A structured question queued behind `r-cmd` does not hijack the draft yet.
    let q_effects = ctrl.handle_event(AgentEvent::Request {
        thread: "t-asks".into(),
        turn: 1,
        request: Request {
            id: "r-q".into(),
            act: None,
            subagent: None,
            kind: "question".into(),
            title: "Scope".into(),
            detail: "Pick storage".into(),
            path: None,
            answers: vec![RequestAnswer {
                answer: "no".into(),
                name: "Skip".into(),
            }],
            questions: vec![RequestQuestion {
                id: "q-1".into(),
                header: Some("Scope".into()),
                prompt: "Pick storage".into(),
                multi_select: false,
                options: vec![RequestQuestionOption {
                    id: "option-1".into(),
                    label: "SQLite".into(),
                    description: None,
                    preview: None,
                }],
            }],
            state: RequestState::Waiting,
            answer: None,
            sending: None,
        },
    });
    assert!(!q_effects.iter().any(|e| matches!(e, AgentEffect::SetComposerText(_))));
    assert!(ctrl.render_snapshot().pending_question.is_none());
    assert_eq!(ctrl.render_snapshot().pending_ask.unwrap().pending_count, 3);

    // Answering `r-cmd` promotes `r-q` (Request queue precedes ShareRequest queue), resetting collapse
    // and now stashing the draft for Q&A.
    let _ = ctrl.handle_intent(AgentIntent::AnswerWaiting(0));
    let _ = ctrl.handle_event(AgentEvent::Request {
        thread: "t-asks".into(),
        turn: 1,
        request: Request {
            id: "r-cmd".into(),
            act: None,
            subagent: None,
            kind: "command".into(),
            title: "id -un".into(),
            detail: "id -un".into(),
            path: None,
            answers: vec![],
            questions: Vec::new(),
            state: RequestState::Answered,
            answer: Some("once".into()),
            sending: None,
        },
    });
    let ask_q = ctrl.render_snapshot().pending_ask.expect("question promoted");
    assert_eq!(ask_q.id, "r-q");
    assert!(!ask_q.collapsed);
    assert_eq!(ask_q.pending_count, 2);
    assert!(matches!(ask_q.kind, PendingAskKind::Question(_)));
    assert!(ctrl.render_snapshot().pending_question.is_some());
    assert_eq!(ctrl.current_draft(), "");
    assert_eq!(ctrl.draft_for("t-asks"), Some("keep my draft"));

    // Answering `r-q` restores the draft and promotes `sh-win` (`PendingAskKind::Share`).
    let _ = ctrl.handle_intent(AgentIntent::QuestionDismiss { request: "r-q".into() });
    let _ = ctrl.handle_event(AgentEvent::Request {
        thread: "t-asks".into(),
        turn: 1,
        request: Request {
            id: "r-q".into(),
            act: None,
            subagent: None,
            kind: "question".into(),
            title: "Scope".into(),
            detail: "Pick storage".into(),
            path: None,
            answers: vec![],
            questions: Vec::new(),
            state: RequestState::Answered,
            answer: Some("no".into()),
            sending: None,
        },
    });
    assert_eq!(ctrl.current_draft(), "keep my draft");
    let ask_sh = ctrl.render_snapshot().pending_ask.expect("share ask promoted");
    assert_eq!(ask_sh.id, "sh-win");
    assert_eq!(ask_sh.pending_count, 1);
    assert!(matches!(ask_sh.kind, PendingAskKind::Share { .. }));
}

#[test]
fn custom_question_answer_clears_composer_and_does_not_leak_when_no_prior_draft() {
    use super::types::{Request, RequestAnswer, RequestQuestion, RequestQuestionOption, RequestState, ResumedThread};

    let make_question = |id: &str, prompt: &str| Request {
        id: id.into(),
        act: None,
        subagent: None,
        kind: "question".into(),
        title: prompt.into(),
        detail: prompt.into(),
        path: None,
        answers: vec![RequestAnswer {
            answer: "no".into(),
            name: "Skip".into(),
        }],
        questions: vec![RequestQuestion {
            id: "q-1".into(),
            header: Some("Q".into()),
            prompt: prompt.into(),
            multi_select: false,
            options: vec![RequestQuestionOption {
                id: "option-1".into(),
                label: "Alpha".into(),
                description: None,
                preview: None,
            }],
        }],
        state: RequestState::Waiting,
        answer: None,
        sending: None,
    };

    let open_thread = |ctrl: &mut AgentController, tid: &str| {
        let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::Open(tid.into())));
        let _ = ctrl.handle_event(AgentEvent::Resumed(ResumedThread {
            thread: tid.into(),
            title: "Q&A empty draft".into(),
            cwd: "/home/person".into(),
            instance: None,
            harness_name: None,
            model: None,
            effort: None,
            mode: None,
            working: true,
            turns: vec![Turn {
                turn: 1,
                message: "ask".into(),
                context: None,
                shares: Vec::new(),
                answer: String::new(),
                acts: Vec::new(),
                notes: Vec::new(),
                requests: Vec::new(),
                share_requests: Vec::new(),
                mode: None,
                steered: Vec::new(),
                queued: Vec::new(),
                subagents: Vec::new(),
                state: TurnState::Working,
                started: Some(1),
                ended: None,
                from_harness: false,
                from_wait: false,
            }],
        }));
        let _ = ctrl.handle_intent(AgentIntent::DrawerOpened);
    };

    // 1. Submit custom answer starting from an empty composer.
    let mut ctrl = connected_controller();
    open_thread(&mut ctrl, "t-empty-sub");
    assert_eq!(ctrl.current_draft(), "");
    let _ = ctrl.handle_event(AgentEvent::Request {
        thread: "t-empty-sub".into(),
        turn: 1,
        request: make_question("r-1", "First?"),
    });
    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("custom submit".into()));
    let _ = ctrl.handle_intent(AgentIntent::QuestionAdvance { request: "r-1".into() });
    let mut resolved = make_question("r-1", "First?");
    resolved.state = RequestState::Answered;
    resolved.answer = Some("custom submit".into());
    let effects = ctrl.handle_event(AgentEvent::Request {
        thread: "t-empty-sub".into(),
        turn: 1,
        request: resolved,
    });
    assert!(effects.contains(&AgentEffect::SetComposerText(String::new())));
    assert_eq!(ctrl.current_draft(), "");
    assert_eq!(ctrl.draft_for("t-empty-sub"), None);

    // 2. Dismiss AND withdraw starting from an empty composer with custom text typed.
    let mut ctrl_dismiss = connected_controller();
    open_thread(&mut ctrl_dismiss, "t-empty-dis");
    let _ = ctrl_dismiss.handle_event(AgentEvent::Request {
        thread: "t-empty-dis".into(),
        turn: 1,
        request: make_question("r-d", "Dismiss?"),
    });
    let _ = ctrl_dismiss.handle_intent(AgentIntent::DraftChanged("partial custom".into()));
    let _ = ctrl_dismiss.handle_intent(AgentIntent::QuestionDismiss { request: "r-d".into() });
    let mut dismissed_req = make_question("r-d", "Dismiss?");
    dismissed_req.state = RequestState::Answered;
    dismissed_req.answer = Some("no".into());
    let effects = ctrl_dismiss.handle_event(AgentEvent::Request {
        thread: "t-empty-dis".into(),
        turn: 1,
        request: dismissed_req,
    });
    assert!(effects.contains(&AgentEffect::SetComposerText(String::new())));
    assert_eq!(ctrl_dismiss.current_draft(), "");

    let mut ctrl_withdraw = connected_controller();
    open_thread(&mut ctrl_withdraw, "t-empty-wd");
    let _ = ctrl_withdraw.handle_event(AgentEvent::Request {
        thread: "t-empty-wd".into(),
        turn: 1,
        request: make_question("r-w", "Withdraw?"),
    });
    let _ = ctrl_withdraw.handle_intent(AgentIntent::DraftChanged("abandoned text".into()));
    let mut withdrawn_req = make_question("r-w", "Withdraw?");
    withdrawn_req.state = RequestState::Withdrawn;
    let effects = ctrl_withdraw.handle_event(AgentEvent::Request {
        thread: "t-empty-wd".into(),
        turn: 1,
        request: withdrawn_req,
    });
    assert!(effects.contains(&AgentEffect::SetComposerText(String::new())));
    assert_eq!(ctrl_withdraw.current_draft(), "");

    // 3. Back-to-back questions (Q1 -> Q2) must never stash Q1's custom answer into draft.
    let mut ctrl_seq = connected_controller();
    open_thread(&mut ctrl_seq, "t-seq");
    let _ = ctrl_seq.handle_event(AgentEvent::Request {
        thread: "t-seq".into(),
        turn: 1,
        request: make_question("r-q1", "Question one?"),
    });
    let _ = ctrl_seq.handle_event(AgentEvent::Request {
        thread: "t-seq".into(),
        turn: 1,
        request: make_question("r-q2", "Question two?"),
    });
    let _ = ctrl_seq.handle_intent(AgentIntent::DraftChanged("answer one".into()));
    let _ = ctrl_seq.handle_intent(AgentIntent::QuestionAdvance { request: "r-q1".into() });
    let mut q1_done = make_question("r-q1", "Question one?");
    q1_done.state = RequestState::Answered;
    q1_done.answer = Some("answer one".into());
    let promo_effects = ctrl_seq.handle_event(AgentEvent::Request {
        thread: "t-seq".into(),
        turn: 1,
        request: q1_done,
    });
    assert!(promo_effects.contains(&AgentEffect::SetComposerText(String::new())));
    assert_eq!(ctrl_seq.current_draft(), "");
    assert_eq!(ctrl_seq.draft_for("t-seq"), None);
    assert_eq!(ctrl_seq.pending_question().unwrap().request_id, "r-q2");

    let mut q2_done = make_question("r-q2", "Question two?");
    q2_done.state = RequestState::Answered;
    q2_done.answer = Some("Alpha".into());
    let _ = ctrl_seq.handle_event(AgentEvent::Request {
        thread: "t-seq".into(),
        turn: 1,
        request: q2_done,
    });
    assert_eq!(ctrl_seq.current_draft(), "");
    assert_eq!(ctrl_seq.draft_for("t-seq"), None);
}

#[test]
fn multi_question_progress_persists_across_drawer_close_and_thread_list() {
    use super::types::{Request, RequestAnswer, RequestQuestion, RequestQuestionOption, RequestState, ResumedThread};

    let mut ctrl = connected_controller();
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::Open("t-prog".into())));
    let q_req = Request {
        id: "r-prog".into(),
        act: None,
        subagent: None,
        kind: "question".into(),
        title: "Config".into(),
        detail: "Pick config".into(),
        path: None,
        answers: vec![RequestAnswer {
            answer: "no".into(),
            name: "Skip".into(),
        }],
        questions: vec![
            RequestQuestion {
                id: "q-1".into(),
                header: Some("One".into()),
                prompt: "First".into(),
                multi_select: false,
                options: vec![RequestQuestionOption {
                    id: "option-1".into(),
                    label: "Opt A".into(),
                    description: None,
                    preview: None,
                }],
            },
            RequestQuestion {
                id: "q-2".into(),
                header: Some("Two".into()),
                prompt: "Second".into(),
                multi_select: false,
                options: vec![RequestQuestionOption {
                    id: "option-1".into(),
                    label: "Opt B".into(),
                    description: None,
                    preview: None,
                }],
            },
        ],
        state: RequestState::Waiting,
        answer: None,
        sending: None,
    };
    let resumed_thread = ResumedThread {
        thread: "t-prog".into(),
        title: "Progress".into(),
        cwd: "/home/person".into(),
        instance: None,
        harness_name: None,
        model: None,
        effort: None,
        mode: None,
        working: true,
        turns: vec![Turn {
            turn: 1,
            message: "go".into(),
            context: None,
            shares: Vec::new(),
            answer: String::new(),
            acts: Vec::new(),
            notes: Vec::new(),
            requests: vec![q_req.clone()],
            share_requests: Vec::new(),
            mode: None,
            steered: Vec::new(),
            queued: Vec::new(),
            subagents: Vec::new(),
            state: TurnState::Working,
            started: Some(1),
            ended: None,
            from_harness: false,
            from_wait: false,
        }],
    };
    let _ = ctrl.handle_event(AgentEvent::Resumed(resumed_thread.clone()));
    let _ = ctrl.handle_intent(AgentIntent::DrawerOpened);

    let _ = ctrl.handle_intent(AgentIntent::QuestionToggleOption {
        request: "r-prog".into(),
        question_id: "q-1".into(),
        option_label: "Opt A".into(),
    });
    let _ = ctrl.handle_intent(AgentIntent::QuestionAdvance {
        request: "r-prog".into(),
    });
    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("halfway".into()));
    assert_eq!(ctrl.pending_question().unwrap().question_index, 1);

    // Closing and reopening drawer restores question 2 and partial custom text `"halfway"`.
    let _ = ctrl.handle_intent(AgentIntent::DrawerClosed);
    let reopen_effects = ctrl.handle_intent(AgentIntent::DrawerOpened);
    let pq = ctrl.pending_question().expect("restored after reopen");
    assert_eq!(pq.question_index, 1);
    assert_eq!(pq.custom_answer, "halfway");
    assert!(reopen_effects.contains(&AgentEffect::SetComposerText("halfway".into())));

    // Stepping back confirms Q1's option was preserved too.
    let _ = ctrl.handle_intent(AgentIntent::QuestionPrevious {
        request: "r-prog".into(),
    });
    let pq0 = ctrl.pending_question().unwrap();
    assert_eq!(pq0.question_index, 0);
    assert_eq!(pq0.selected_options, vec!["Opt A"]);

    // Returning to list view and re-opening thread preserves progress too.
    let _ = ctrl.handle_intent(AgentIntent::QuestionAdvance {
        request: "r-prog".into(),
    });
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::List));
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::Open("t-prog".into())));
    let open_effects = ctrl.handle_event(AgentEvent::Resumed(resumed_thread));
    let pq_reopen = ctrl.pending_question().expect("restored after list/open");
    assert_eq!(pq_reopen.question_index, 1);
    assert_eq!(pq_reopen.custom_answer, "halfway");
    assert!(open_effects.contains(&AgentEffect::SetComposerText("halfway".into())));

    // Once resolved, progress is cleaned up.
    let mut done = q_req;
    done.state = RequestState::Answered;
    done.answer = Some("done".into());
    let _ = ctrl.handle_event(AgentEvent::Request {
        thread: "t-prog".into(),
        turn: 1,
        request: done,
    });
    assert!(ctrl.pending_question().is_none());
}

fn listed_thread(id: &str, title: &str, cwd: &str) -> ThreadSummary {
    ThreadSummary {
        thread: id.into(),
        title: title.into(),
        cwd: cwd.into(),
        instance: None,
        harness_name: None,
        model: None,
        effort: None,
        mode: None,
        started: 1,
        updated: 2,
        turns: 1,
        state: "done".into(),
        working: false,
        waiting: false,
        subagents: 0,
        archived: false,
        unread: false,
        titling: false,
    }
}

/// A connected controller with the drawer up and two threads listed, the
/// first of them in front.
fn controller_with_two_threads() -> AgentController {
    use super::types::ResumedThread;

    let mut ctrl = connected_controller();
    let _ = ctrl.handle_intent(AgentIntent::DrawerOpened);
    let _ = ctrl.handle_event(AgentEvent::Threads {
        threads: vec![
            listed_thread("t-1", "First", "/home/person/Code/site"),
            listed_thread("t-2", "Second", ""),
        ],
        finished: false,
    });
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::Open("t-1".into())));
    let _ = ctrl.handle_event(AgentEvent::Resumed(ResumedThread {
        thread: "t-1".into(),
        title: "First".into(),
        cwd: "/home/person/Code/site".into(),
        instance: None,
        harness_name: None,
        model: None,
        effort: None,
        mode: None,
        working: false,
        turns: Vec::new(),
    }));
    ctrl
}

fn act(ctrl: &mut AgentController, action: ThreadAction) -> Vec<AgentEffect> {
    ctrl.handle_intent(AgentIntent::Action(action))
}

#[test]
fn a_rows_menu_names_a_thread_only_with_a_title_that_is_new_and_not_empty() {
    let mut ctrl = controller_with_two_threads();
    let rename = |title: &str| ThreadAction::Rename {
        thread: "t-2".into(),
        title: title.into(),
    };

    // What was typed goes to Lever on one line, whichever thread is in front.
    let effects = act(&mut ctrl, rename("  A better\n name "));
    assert!(has_command(&effects, |cmd| matches!(
        cmd,
        AgentCommand::Rename { thread, title } if thread == "t-2" && title == "A better name"
    )));
    assert_eq!(ctrl.state().thread.as_deref(), Some("t-1"), "the thread in front stays");

    // The title it has already is not sent again.
    let effects = act(&mut ctrl, rename(" Second "));
    assert!(!has_command(&effects, |cmd| matches!(cmd, AgentCommand::Rename { .. })));
    assert_eq!(ctrl.state().error, None);

    // An empty one is refused here, and the person is told.
    let effects = act(&mut ctrl, rename("   "));
    assert!(!has_command(&effects, |cmd| matches!(cmd, AgentCommand::Rename { .. })));
    assert_eq!(ctrl.state().error.as_deref(), Some("A thread's title cannot be empty."));
}

#[test]
fn a_rows_menu_asks_lever_for_a_new_title_and_copies_the_thread_when_its_markdown_comes() {
    let mut ctrl = controller_with_two_threads();
    let effects = act(&mut ctrl, ThreadAction::RegenerateTitle("t-2".into()));
    assert!(has_command(&effects, |cmd| matches!(
        cmd,
        AgentCommand::RegenerateTitle { thread } if thread == "t-2"
    )));

    let copy = |thread: &str, what| ThreadAction::Copy {
        thread: thread.into(),
        what,
    };
    // The ID and the folder are the shell's to copy at once.
    let effects = act(&mut ctrl, copy("t-2", CopyWhat::Id));
    assert!(effects.contains(&AgentEffect::Copy("t-2".into())), "{effects:?}");
    let effects = act(&mut ctrl, copy("t-1", CopyWhat::Path));
    assert!(
        effects.contains(&AgentEffect::Copy("/home/person/Code/site".into())),
        "{effects:?}"
    );
    // A thread with no folder has none to copy.
    let effects = act(&mut ctrl, copy("t-2", CopyWhat::Path));
    assert!(
        !effects.iter().any(|e| matches!(e, AgentEffect::Copy(_))),
        "{effects:?}"
    );
    assert_eq!(
        ctrl.state().error.as_deref(),
        Some("This thread has no folder to copy.")
    );

    // The thread itself is Lever's to give, as Markdown, and is copied when
    // it comes. Markdown nobody asked for is copied nowhere.
    let effects = act(&mut ctrl, copy("t-2", CopyWhat::Thread));
    assert!(has_command(&effects, |cmd| matches!(
        cmd,
        AgentCommand::Transcript { thread } if thread == "t-2"
    )));
    assert!(!effects.iter().any(|e| matches!(e, AgentEffect::Copy(_))));
    let effects = ctrl.handle_event(AgentEvent::Transcript {
        thread: "t-1".into(),
        markdown: "# First\n".into(),
    });
    assert!(
        !effects.iter().any(|e| matches!(e, AgentEffect::Copy(_))),
        "{effects:?}"
    );
    let effects = ctrl.handle_event(AgentEvent::Transcript {
        thread: "t-2".into(),
        markdown: "# Second\n".into(),
    });
    assert!(effects.contains(&AgentEffect::Copy("# Second\n".into())), "{effects:?}");
    let again = ctrl.handle_event(AgentEvent::Transcript {
        thread: "t-2".into(),
        markdown: "# Second\n".into(),
    });
    assert!(!again.iter().any(|e| matches!(e, AgentEffect::Copy(_))), "copied once");
}

#[test]
fn a_rows_menu_archives_and_deletes_its_own_thread_and_leaves_the_one_in_front() {
    let mut ctrl = controller_with_two_threads();

    let effects = act(&mut ctrl, ThreadAction::ArchiveThread("t-2".into()));
    assert!(has_command(&effects, |cmd| matches!(
        cmd,
        AgentCommand::Lifecycle { thread, delete: false } if thread == "t-2"
    )));
    assert!(!ctrl.state().loading, "the thread in front waits on nothing");
    assert_eq!(ctrl.state().thread.as_deref(), Some("t-1"));

    // Delete asks first, about the row's thread.
    let effects = act(&mut ctrl, ThreadAction::AskDeleteThread("t-2".into()));
    assert!(!has_command(&effects, |cmd| matches!(
        cmd,
        AgentCommand::Lifecycle { .. }
    )));
    assert!(ctrl.confirm_delete());
    assert_eq!(ctrl.render_snapshot().delete_target.as_deref(), Some("t-2"));
    // Cancel forgets which thread was asked about.
    let _ = act(&mut ctrl, ThreadAction::CancelDelete);
    assert!(!ctrl.confirm_delete());
    assert_eq!(ctrl.render_snapshot().delete_target, None);

    let _ = act(&mut ctrl, ThreadAction::AskDeleteThread("t-2".into()));
    let effects = act(&mut ctrl, ThreadAction::Delete);
    assert!(has_command(&effects, |cmd| matches!(
        cmd,
        AgentCommand::Lifecycle { thread, delete: true } if thread == "t-2"
    )));
    assert!(!ctrl.confirm_delete());
    assert_eq!(ctrl.state().thread.as_deref(), Some("t-1"));
    let _ = ctrl.handle_event(AgentEvent::Lifecycle {
        thread: "t-2".into(),
        deleted: true,
        warning: None,
    });
    assert_eq!(
        ctrl.state().thread.as_deref(),
        Some("t-1"),
        "the thread in front is still in front"
    );
    assert!(ctrl.state().threads.iter().all(|t| t.thread != "t-2"));

    // Asked from the row of the thread in front, it is the question the
    // thread's own Delete asks, and deletes that thread.
    let _ = act(&mut ctrl, ThreadAction::AskDeleteThread("t-1".into()));
    assert_eq!(ctrl.render_snapshot().delete_target, None);
    let effects = act(&mut ctrl, ThreadAction::Delete);
    assert!(has_command(&effects, |cmd| matches!(
        cmd,
        AgentCommand::Lifecycle { thread, delete: true } if thread == "t-1"
    )));
    assert!(ctrl.state().loading);
}

/// Two threads, with a draft left in `t-1` and `t-2` in front.
fn controller_with_a_draft_behind() -> AgentController {
    use super::types::ResumedThread;

    let mut ctrl = controller_with_two_threads();
    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("keep me".into()));
    let _ = act(&mut ctrl, ThreadAction::Open("t-2".into()));
    let _ = ctrl.handle_event(AgentEvent::Resumed(ResumedThread {
        thread: "t-2".into(),
        title: "Second".into(),
        cwd: String::new(),
        instance: None,
        harness_name: None,
        model: None,
        effort: None,
        mode: None,
        working: false,
        turns: Vec::new(),
    }));
    assert_eq!(ctrl.draft_for("t-1"), Some("keep me"));
    assert_eq!(ctrl.state().thread.as_deref(), Some("t-2"));
    ctrl
}

fn revokes_all_of(effects: &[AgentEffect], id: &str) -> bool {
    effects.iter().any(|e| {
        matches!(
            e,
            AgentEffect::RevokeShare { thread, kind: None, target: None, token: None } if thread == id
        )
    })
}

#[test]
fn a_row_delete_or_archive_lever_refuses_keeps_the_threads_draft_and_shares() {
    for (delete, code, message) in [
        (
            true,
            "working",
            "Stop this thread and wait for it to finish before deleting it.",
        ),
        (false, "storage-error", "The record could not be written."),
    ] {
        let mut ctrl = controller_with_a_draft_behind();
        let effects = if delete {
            let _ = act(&mut ctrl, ThreadAction::AskDeleteThread("t-1".into()));
            act(&mut ctrl, ThreadAction::Delete)
        } else {
            act(&mut ctrl, ThreadAction::ArchiveThread("t-1".into()))
        };
        assert!(has_command(&effects, |cmd| matches!(
            cmd,
            AgentCommand::Lifecycle { thread, .. } if thread == "t-1"
        )));
        // Lever has not answered: the thread may yet stay.
        assert_eq!(ctrl.draft_for("t-1"), Some("keep me"), "delete={delete}");
        assert!(!revokes_all_of(&effects, "t-1"), "delete={delete}: {effects:?}");

        let effects = ctrl.handle_event(AgentEvent::EndRefused {
            thread: "t-1".into(),
            code: code.into(),
            message: message.into(),
        });
        assert_eq!(ctrl.draft_for("t-1"), Some("keep me"), "delete={delete}");
        assert!(!revokes_all_of(&effects, "t-1"), "delete={delete}: {effects:?}");
        assert_eq!(ctrl.state().error.as_deref(), Some(message));
        assert_eq!(ctrl.state().thread.as_deref(), Some("t-2"));
    }
}

#[test]
fn a_thread_lever_ends_keeps_no_draft_and_no_share() {
    // Asked from its row here.
    let mut ctrl = controller_with_a_draft_behind();
    let _ = act(&mut ctrl, ThreadAction::ArchiveThread("t-1".into()));
    let effects = ctrl.handle_event(AgentEvent::Lifecycle {
        thread: "t-1".into(),
        deleted: false,
        warning: None,
    });
    assert_eq!(ctrl.draft_for("t-1"), None);
    assert!(revokes_all_of(&effects, "t-1"), "{effects:?}");
    assert_eq!(ctrl.state().thread.as_deref(), Some("t-2"));

    // Deleted by another client: nothing was asked here.
    let mut ctrl = controller_with_a_draft_behind();
    let effects = ctrl.handle_event(AgentEvent::Lifecycle {
        thread: "t-1".into(),
        deleted: true,
        warning: None,
    });
    assert_eq!(ctrl.draft_for("t-1"), None);
    assert!(revokes_all_of(&effects, "t-1"), "{effects:?}");
}

#[test]
fn a_refusal_about_a_row_whose_thread_is_gone_leaves_the_thread_in_front() {
    let mut ctrl = controller_with_a_draft_behind();
    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("half a message".into()));
    let _ = act(&mut ctrl, ThreadAction::AskDeleteThread("t-1".into()));
    let _ = act(&mut ctrl, ThreadAction::Delete);
    // Another client deleted it first.
    let _ = ctrl.handle_event(AgentEvent::EndRefused {
        thread: "t-1".into(),
        code: "no-thread".into(),
        message: "This thread no longer exists.".into(),
    });
    assert_eq!(
        ctrl.state().thread.as_deref(),
        Some("t-2"),
        "the thread being read stays in front"
    );
    assert!(!ctrl.state().list_view);
    assert_eq!(ctrl.state().error.as_deref(), Some("This thread no longer exists."));
}

#[test]
fn a_refused_archive_or_delete_of_the_thread_in_front_is_that_threads_error() {
    // Refused: the thread stays, and waits on nothing.
    let mut ctrl = controller_with_two_threads();
    let _ = act(&mut ctrl, ThreadAction::ArchiveThread("t-1".into()));
    assert!(ctrl.state().loading);
    let _ = ctrl.handle_event(AgentEvent::EndRefused {
        thread: "t-1".into(),
        code: "storage-error".into(),
        message: "The record could not be written.".into(),
    });
    assert!(!ctrl.state().loading);
    assert_eq!(ctrl.state().thread.as_deref(), Some("t-1"));

    // Gone already: nothing is left to show.
    let mut ctrl = controller_with_two_threads();
    let _ = act(&mut ctrl, ThreadAction::ArchiveThread("t-1".into()));
    let _ = ctrl.handle_event(AgentEvent::EndRefused {
        thread: "t-1".into(),
        code: "no-thread".into(),
        message: "This thread no longer exists.".into(),
    });
    assert!(!ctrl.state().loading);
    assert_eq!(ctrl.state().thread, None);
}

#[test]
fn the_thread_the_drawer_shows_is_seen_once_and_one_marked_unread_stays_so_while_in_front() {
    let mut ctrl = controller_with_two_threads();
    let unread = |first: bool, second: bool| {
        let mut one = listed_thread("t-1", "First", "/home/person/Code/site");
        one.unread = first;
        let mut two = listed_thread("t-2", "Second", "");
        two.unread = second;
        AgentEvent::Threads {
            threads: vec![one, two],
            finished: false,
        }
    };
    let seen = |effects: &[AgentEffect], id: &str| {
        has_command(
            effects,
            |cmd| matches!(cmd, AgentCommand::MarkUnread { thread, unread: false } if thread == id),
        )
    };

    // A turn of each ended: the one in front is looked at, the other is not.
    let effects = ctrl.handle_event(unread(true, true));
    assert!(seen(&effects, "t-1"), "{effects:?}");
    assert!(!seen(&effects, "t-2"));
    // Lever is told once, however many times its list comes before it says so.
    let effects = ctrl.handle_event(unread(true, true));
    assert!(!seen(&effects, "t-1"), "{effects:?}");
    // Lever's list says it is read, and a later turn's end is seen again.
    let _ = ctrl.handle_event(unread(false, true));
    let effects = ctrl.handle_event(unread(true, true));
    assert!(seen(&effects, "t-1"));
    let _ = ctrl.handle_event(unread(false, true));

    // The person marks the thread in front unread: it stays so while it is
    // in front.
    let effects = act(&mut ctrl, ThreadAction::MarkUnread("t-1".into()));
    assert!(has_command(&effects, |cmd| matches!(
        cmd,
        AgentCommand::MarkUnread { thread, unread: true } if thread == "t-1"
    )));
    let effects = ctrl.handle_event(unread(true, true));
    assert!(!seen(&effects, "t-1"), "{effects:?}");
    assert_eq!(ctrl.render_snapshot().looked_at, None, "its row shows it unread");

    // In the list, no thread is being looked at.
    let effects = act(&mut ctrl, ThreadAction::List);
    assert!(!seen(&effects, "t-1") && !seen(&effects, "t-2"));
    // Opening the other thread looks at it, once Lever has given it: a
    // thread that is still being opened has not been shown.
    let effects = act(&mut ctrl, ThreadAction::Open("t-2".into()));
    assert!(!seen(&effects, "t-2"), "{effects:?}");
    let effects = ctrl.handle_event(AgentEvent::Resumed(super::types::ResumedThread {
        thread: "t-2".into(),
        title: "Second".into(),
        cwd: String::new(),
        instance: None,
        harness_name: None,
        model: None,
        effort: None,
        mode: None,
        working: false,
        turns: Vec::new(),
    }));
    assert!(seen(&effects, "t-2"), "{effects:?}");

    // With the drawer away nothing is looked at.
    let _ = ctrl.handle_intent(AgentIntent::DrawerClosed);
    let _ = ctrl.handle_event(unread(true, false));
    let effects = ctrl.handle_event(unread(true, true));
    assert!(!seen(&effects, "t-2"), "{effects:?}");
    // Until it comes back up, showing the thread.
    let effects = ctrl.handle_intent(AgentIntent::DrawerOpened);
    assert!(seen(&effects, "t-2"), "{effects:?}");
}

#[test]
fn lever_is_told_again_that_a_thread_was_looked_at_after_a_lost_connection() {
    let mut ctrl = controller_with_two_threads();
    let unread_first = || {
        let mut one = listed_thread("t-1", "First", "/home/person/Code/site");
        one.unread = true;
        AgentEvent::Threads {
            threads: vec![one, listed_thread("t-2", "Second", "")],
            finished: false,
        }
    };
    let seen = |effects: &[AgentEffect]| {
        has_command(
            effects,
            |cmd| matches!(cmd, AgentCommand::MarkUnread { thread, unread: false } if thread == "t-1"),
        )
    };
    assert!(seen(&ctrl.handle_event(unread_first())));
    // The connection goes before Lever answers, and comes back with the
    // thread still unread: it is said again.
    // Without that, its list coming again would not have Lever told twice.
    assert!(!seen(&ctrl.handle_event(unread_first())));
    let _ = ctrl.handle_event(AgentEvent::Disconnected);
    // The thread is kept in front, but Lever has yet to give it again: a
    // turn that ended meanwhile has not been shown.
    let mut effects = ctrl.handle_event(AgentEvent::Connected {
        status: status(true, true),
        resumed: None,
        preserved_thread: Some("t-1".into()),
        resume_error: None,
    });
    effects.extend(ctrl.handle_event(unread_first()));
    assert!(!seen(&effects), "{effects:?}");
    // Lever gives it, and is told it was looked at.
    let effects = ctrl.handle_event(AgentEvent::Recovered(super::types::ResumedThread {
        thread: "t-1".into(),
        title: "First".into(),
        cwd: "/home/person/Code/site".into(),
        instance: None,
        harness_name: None,
        model: None,
        effort: None,
        mode: None,
        working: false,
        turns: Vec::new(),
    }));
    assert!(seen(&effects), "{effects:?}");
}

#[test]
fn a_refusal_from_a_row_or_a_title_not_written_is_said_and_ends_nothing_the_person_has_under_way() {
    let mut ctrl = controller_with_two_threads();
    let _ = act(&mut ctrl, ThreadAction::RegenerateTitle("t-2".into()));
    // The person sends in the thread in front before Lever says what became
    // of what was asked of the other thread's row.
    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("carry on".into()));
    let _ = ctrl.handle_intent(AgentIntent::Enter);
    assert!(ctrl.state().sending, "the message is on its way");
    for message in [
        "No title was written: The Model is out of credit.",
        "This thread no longer exists.",
    ] {
        let effects = ctrl.handle_event(AgentEvent::RowRefused {
            thread: "t-2".into(),
            message: message.into(),
        });
        assert_eq!(ctrl.state().error.as_deref(), Some(message));
        assert!(ctrl.state().sending, "the send is still under way");
        assert_eq!(ctrl.state().thread.as_deref(), Some("t-1"), "the thread in front stays");
        assert!(
            !effects.iter().any(|e| matches!(e, AgentEffect::RevokeShare { .. })),
            "{effects:?}"
        );
    }
}

#[test]
fn a_thread_that_could_not_be_opened_is_not_looked_at() {
    let mut ctrl = controller_with_two_threads();
    let mut two = listed_thread("t-2", "Second", "");
    two.unread = true;
    let list = AgentEvent::Threads {
        threads: vec![listed_thread("t-1", "First", "/home/person/Code/site"), two],
        finished: false,
    };
    let seen = |effects: &[AgentEffect]| {
        has_command(
            effects,
            |cmd| matches!(cmd, AgentCommand::MarkUnread { thread, unread: false } if thread == "t-2"),
        )
    };
    let _ = ctrl.handle_event(list.clone());
    assert_eq!(ctrl.render_snapshot().looked_at.as_deref(), Some("t-1"));

    // The person picks the unread thread, and Lever cannot give it.
    let mut effects = act(&mut ctrl, ThreadAction::Open("t-2".into()));
    effects.extend(ctrl.handle_event(AgentEvent::Error {
        code: "storage-error".into(),
        message: "The record could not be read.".into(),
        request: None,
    }));
    effects.extend(ctrl.handle_event(list.clone()));
    assert!(!ctrl.state().loading);
    assert!(!seen(&effects), "{effects:?}");
    assert_eq!(
        ctrl.render_snapshot().looked_at,
        None,
        "its row still says a turn ended unread"
    );

    // The same holds for the thread that was in front, picked again from
    // the list after a turn of it ended there.
    let mut ctrl = controller_with_two_threads();
    let _ = act(&mut ctrl, ThreadAction::List);
    let mut one = listed_thread("t-1", "First", "/home/person/Code/site");
    one.unread = true;
    let front_unread = AgentEvent::Threads {
        threads: vec![one, listed_thread("t-2", "Second", "")],
        finished: false,
    };
    let seen_first = |effects: &[AgentEffect]| {
        has_command(
            effects,
            |cmd| matches!(cmd, AgentCommand::MarkUnread { thread, unread: false } if thread == "t-1"),
        )
    };
    let mut effects = ctrl.handle_event(front_unread.clone());
    effects.extend(act(&mut ctrl, ThreadAction::Open("t-1".into())));
    effects.extend(ctrl.handle_event(AgentEvent::Error {
        code: "storage-error".into(),
        message: "The record could not be read.".into(),
        request: None,
    }));
    effects.extend(ctrl.handle_event(front_unread));
    assert!(!seen_first(&effects), "{effects:?}");
    assert_eq!(ctrl.render_snapshot().looked_at, None);

    // Picked again, and given this time, it is looked at.
    let mut ctrl = controller_with_two_threads();
    let _ = ctrl.handle_event(list.clone());
    let _ = act(&mut ctrl, ThreadAction::Open("t-2".into()));
    let effects = ctrl.handle_event(AgentEvent::Resumed(super::types::ResumedThread {
        thread: "t-2".into(),
        title: "Second".into(),
        cwd: String::new(),
        instance: None,
        harness_name: None,
        model: None,
        effort: None,
        mode: None,
        working: false,
        turns: Vec::new(),
    }));
    assert!(seen(&effects), "{effects:?}");
    assert_eq!(ctrl.render_snapshot().looked_at.as_deref(), Some("t-2"));
}

#[test]
fn a_thread_is_not_looked_at_while_a_delete_is_asked_about_in_its_place() {
    let mut ctrl = controller_with_two_threads();
    let mut one = listed_thread("t-1", "First", "/home/person/Code/site");
    one.unread = true;
    let front_unread = AgentEvent::Threads {
        threads: vec![one, listed_thread("t-2", "Second", "")],
        finished: false,
    };
    let seen = |effects: &[AgentEffect]| {
        has_command(
            effects,
            |cmd| matches!(cmd, AgentCommand::MarkUnread { thread, unread: false } if thread == "t-1"),
        )
    };

    // The question about another row's thread is on screen where the thread
    // in front was, when a turn of the thread in front ends.
    let _ = act(&mut ctrl, ThreadAction::AskDeleteThread("t-2".into()));
    let effects = ctrl.handle_event(front_unread);
    assert!(!seen(&effects), "{effects:?}");
    assert_eq!(
        ctrl.render_snapshot().looked_at,
        None,
        "its row says a turn ended unread"
    );

    // The question is put away, and the thread is on screen again.
    let effects = act(&mut ctrl, ThreadAction::CancelDelete);
    assert!(seen(&effects), "{effects:?}");
    assert_eq!(ctrl.render_snapshot().looked_at.as_deref(), Some("t-1"));
}
