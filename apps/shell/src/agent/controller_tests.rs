// SPDX-License-Identifier: MIT
//! End-to-end in-process tests for the `AgentController` MVU reducer.
//! Every test drives the real `AgentController` state machine directly with
//! `AgentIntent` and `AgentEvent` and asserts on the declarative `AgentEffect`
//! stream — zero GPUI windows, sockets, or global state required.

mod changes;
mod closing;
mod commands;
mod copies;
mod decisions;
mod delegate;
mod forks;
mod guidance;
mod nested;
mod projects;
mod recovery;
mod requests;
mod secrets;
mod side;
mod thread_choice;
mod visibility;

use super::controller::{AgentController, AgentEffect, AgentIntent, CopyWhat, FocusTarget, ThreadAction};
use super::types::{
    AgentCommand, AgentEvent, CommandInfo, DirEntry, DirListing, EffortInfo, Mark, ModeInfo, ModelInfo, Offer, Request,
    RequestAnswer, RequestState, StatusInfo, ThreadSummary, Turn, TurnState,
};
use crate::compositor::{ShareKind, ShareScope};

fn status(free_hosted_models: bool, models_chosen: bool) -> StatusInfo {
    StatusInfo {
        lever_version: "0.2.0".into(),
        harness_started: true,
        harnesses: vec!["opencode".into()],
        harness_ids: vec!["opencode".into()],
        sign_in: Default::default(),
        free_hosted_models,
        models_chosen,
        default_mode: Some("ask-first".into()),
        new_thread: Default::default(),
        last_pick: Default::default(),
        settings_error: None,
    }
}

pub(crate) fn connected_controller() -> AgentController {
    let mut ctrl = AgentController::new(true);
    let _ = ctrl.handle_event(AgentEvent::Connected {
        status: status(true, true),
        resumed: None,
        preserved_thread: None,
        resume_error: None,
    });
    ctrl
}

#[test]
fn a_sign_in_check_that_could_finish_before_watch_gets_one_fresh_status() {
    let refreshes = |effects: &[AgentEffect]| {
        effects
            .iter()
            .filter(|effect| matches!(effect, AgentEffect::SendLeverCommand(AgentCommand::RefreshStatus)))
            .count()
    };
    for (checking, known) in [(true, true), (true, false), (false, true), (false, false)] {
        let mut ctrl = AgentController::new(true);
        let mut initial = status(false, known);
        initial.harnesses = vec!["codex".into()];
        initial.harness_ids = vec!["work".into()];
        initial.harness_started = false;
        if checking {
            initial.sign_in.pending.push("work".into());
        }
        let effects = ctrl.handle_event(AgentEvent::Connected {
            status: initial.clone(),
            resumed: None,
            preserved_thread: None,
            resume_error: None,
        });
        if checking {
            assert!(ctrl.not_ready().unwrap().why.contains("Checking sign-in…"));
        }
        assert_eq!(refreshes(&effects), usize::from(checking));
        assert_eq!(refreshes(&ctrl.handle_event(AgentEvent::Status(initial.clone()))), 0);
        initial.sign_in.pending.clear();
        initial.models_chosen = true;
        assert_eq!(refreshes(&ctrl.handle_event(AgentEvent::Status(initial))), 0);
        assert!(ctrl.not_ready().is_none());
    }
}

fn sample_offer() -> Offer {
    Offer {
        instance: None,
        supported: true,
        access_source: None,
        requires_mode: false,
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
                auto_unavailable: false,
                id: "acme/small".into(),
                name: "Small".into(),
                provider: Some("acme".into()),
                provider_name: Some("Acme".into()),
                starred: false,
                added: false,
                switches: Default::default(),
            },
            ModelInfo {
                auto_unavailable: false,
                id: "acme/large".into(),
                name: "Large".into(),
                provider: Some("acme".into()),
                provider_name: Some("Acme".into()),
                starred: false,
                added: false,
                switches: Default::default(),
            },
            ModelInfo {
                auto_unavailable: false,
                id: "beta/pro".into(),
                name: "Pro".into(),
                provider: Some("beta".into()),
                provider_name: Some("Beta".into()),
                starred: false,
                added: false,
                switches: Default::default(),
            },
        ],
        default_model: Some("acme/small".into()),
        free_hosted_models: true,
        steering: true,
    }
}

fn refusal(sent: &[AgentEffect], code: &str, message: &str) -> AgentEvent {
    let request = sent.iter().find_map(|effect| match effect {
        AgentEffect::SendLeverCommand(command)
        | AgentEffect::SendWithShare { command, .. }
        | AgentEffect::ResumeAndSend { command, .. } => match command {
            AgentCommand::Send { draft_key, request, .. } => draft_key.clone().or_else(|| request.clone()),
            AgentCommand::Retry { request, .. } | AgentCommand::Recheck { request, .. } => request.clone(),
            _ => None,
        },
        _ => None,
    });
    assert!(request.is_some(), "{sent:?}");
    AgentEvent::Error {
        code: code.into(),
        message: message.into(),
        request,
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

    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("explain this".into()));
    let effects = ctrl.handle_intent(AgentIntent::Enter);
    assert!(ctrl.state().sending());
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

    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("explain this\nand also check tests".into()));
    let effects = ctrl.handle_event(AgentEvent::Sent {
        thread: "t-1".into(),
        turn: 1,
    });
    assert!(effects.contains(&AgentEffect::SetComposerText("and also check tests".into())));
    assert_eq!(ctrl.current_draft(), "and also check tests");
    assert_eq!(ctrl.draft_for("t-1"), Some("and also check tests"));
    assert_eq!(ctrl.state().title(), Some("explain this"));
    assert_eq!(ctrl.state().turns()[0].message, "explain this");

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
    assert_eq!(ctrl.state().title(), Some("explain this"));
    assert_eq!(ctrl.state().turns()[1].message, "and also check tests");
}

#[test]
fn disconnect_clears_in_flight_submitted_so_later_draft_is_not_wiped() {
    let mut ctrl = connected_controller();
    let _ = ctrl.handle_intent(AgentIntent::DrawerOpened);
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::New));
    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("hello".into()));
    let _ = ctrl.handle_intent(AgentIntent::Enter);

    let _ = ctrl.handle_event(AgentEvent::Disconnected);
    assert!(!ctrl.state().connected());
    let effects = ctrl.handle_event(AgentEvent::Sent {
        thread: "t-1".into(),
        turn: 1,
    });
    assert!(!effects.iter().any(|e| matches!(e, AgentEffect::SetComposerText(_))));
    assert_eq!(ctrl.current_draft(), "hello");
    assert!(ctrl.state().turns().is_empty());
}

fn opencode_needs_sign_in(ctrl: &mut AgentController) {
    let mut instance = crate::agent::tests::harness_instance("opencode", "opencode", "OpenCode");
    instance.state = crowbar_protocol::lever::InstanceState::NotSignedIn;
    let _ = ctrl.handle_event(AgentEvent::Instances(crowbar_protocol::lever::InstancesSnapshot {
        instances: vec![instance],
        ..Default::default()
    }));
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
    opencode_needs_sign_in(&mut ctrl);
    assert!(ctrl.state().needs_model_choice());

    let effects = ctrl.handle_intent(AgentIntent::DrawerOpened);
    assert!(effects.contains(&AgentEffect::Focus(FocusTarget::Surface)));

    let effects = ctrl.handle_intent(AgentIntent::Action(ThreadAction::SignIn(None)));
    assert!(ctrl.state().sign_in_launched());
    assert!(effects.contains(&AgentEffect::LaunchSignIn(Some("opencode".into()))));

    let _ = ctrl.handle_intent(AgentIntent::SignInLaunchResult(Err("no terminal available".into())));
    assert!(!ctrl.state().sign_in_launched());
    assert_eq!(ctrl.state().error(), Some("no terminal available"));

    let effects = ctrl.handle_intent(AgentIntent::ModelPickerFreeModels {
        instance: "opencode".into(),
        enabled: true,
    });
    assert!(
        effects.contains(&AgentEffect::SendLeverCommand(AgentCommand::SetFreeModels {
            instance: "opencode".into(),
            enabled: true,
        }))
    );

    let effects = ctrl.handle_event(AgentEvent::FreeModels {
        instance: Some("opencode".into()),
        enabled: true,
        models_chosen: Some(true),
    });
    assert!(!ctrl.state().needs_model_choice());
    assert!(!ctrl.state().list_view());
    assert!(effects.contains(&AgentEffect::Focus(FocusTarget::Composer)));
    assert!(effects.contains(&AgentEffect::SyncMarkOverlay));
}

#[test]
fn slash_menu_fetch_guards_retry_on_catalog_epoch_and_model_pick_chains_into_effort() {
    let mut ctrl = AgentController::new(true);
    let _ = ctrl.handle_event(AgentEvent::Connected {
        status: StatusInfo {
            lever_version: "0.2.0".into(),
            harness_started: false,
            harnesses: vec!["opencode".into()],
            harness_ids: vec!["opencode".into()],
            sign_in: Default::default(),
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

    let effects = ctrl.handle_intent(AgentIntent::DraftChanged("/".into()));
    assert!(effects.contains(&AgentEffect::SyncComposerMenu {
        list_open: true,
        list_arrows: true,
        rail_open: false,
    }));
    assert!(has_command(&effects, |cmd| matches!(
        cmd,
        AgentCommand::FetchCommands { thread: None, .. }
    )));

    let effects = ctrl.handle_intent(AgentIntent::DraftChanged("/mo".into()));
    assert!(!has_command(&effects, |cmd| matches!(
        cmd,
        AgentCommand::FetchCommands { .. }
    )));

    let effects = ctrl.handle_intent(AgentIntent::DraftChanged("/model ".into()));
    assert!(has_command(&effects, |cmd| matches!(
        cmd,
        AgentCommand::FetchModes { refresh: false, .. }
    )));

    let effects = ctrl.handle_intent(AgentIntent::DraftChanged("/model l".into()));
    assert!(!has_command(&effects, |cmd| matches!(
        cmd,
        AgentCommand::FetchModes { .. }
    )));

    let _ = ctrl.handle_intent(AgentIntent::DraftChanged(String::new()));
    let effects = ctrl.handle_intent(AgentIntent::DraftChanged("/model ".into()));
    assert!(has_command(&effects, |cmd| matches!(
        cmd,
        AgentCommand::FetchModes { refresh: false, .. }
    )));

    let effects = ctrl.handle_event(AgentEvent::Offer(sample_offer()));
    assert!(effects.contains(&AgentEffect::SyncComposerMenu {
        list_open: true,
        list_arrows: true,
        rail_open: true,
    }));
    let menu = ctrl.menu().expect("model menu open");
    assert_eq!(menu.provider.as_deref(), Some("acme"));

    let _ = ctrl.handle_intent(AgentIntent::StepProvider(1));
    let menu = ctrl.menu().expect("model menu open");
    assert_eq!(menu.provider.as_deref(), Some("beta"));

    let _ = ctrl.handle_intent(AgentIntent::Dismiss);
    assert!(ctrl.menu().is_none());
    assert_eq!(ctrl.current_draft(), "/model ");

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
    assert_eq!(ctrl.state().pending_model(), Some("acme/large"));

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

    let _ = ctrl.handle_event(AgentEvent::Commands {
        thread: None,
        instance: None,
        commands: vec![CommandInfo {
            kind: Default::default(),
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

    let epoch_before = ctrl.state().catalog_epoch();
    let effects = ctrl.handle_event(AgentEvent::Status(status(false, true)));
    assert_ne!(ctrl.state().catalog_epoch(), epoch_before);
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

    let effects = ctrl.handle_intent(AgentIntent::Action(ThreadAction::AskMakeProject));
    assert!(ctrl.project().making());
    assert!(effects.contains(&AgentEffect::SetProjectNameText(String::new())));
    assert!(effects.contains(&AgentEffect::SetProjectPlaceText("~/Projects".into())));
    assert!(effects.contains(&AgentEffect::Focus(FocusTarget::ProjectName)));

    ctrl.handle_intent(AgentIntent::ProjectNameChanged("notes".into()));
    assert_eq!(ctrl.project().folder, "~/Projects/notes");

    let effects = ctrl.handle_intent(AgentIntent::Action(ThreadAction::ToggleProjectBrowse));
    assert!(ctrl.project().browse_open);
    assert!(has_command(&effects, |cmd| matches!(
        cmd,
        AgentCommand::ListDirs { path, exact: false } if path.as_deref() == Some("~/Projects/notes")
    )));
    let _ = ctrl.handle_event(AgentEvent::Dirs(DirListing {
        identity: None,
        repository: None,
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

    let _ = ctrl.handle_intent(AgentIntent::ProjectNameChanged("bad/name".into()));
    let effects = ctrl.handle_intent(AgentIntent::Action(ThreadAction::ConfirmMakeProject));
    assert!(ctrl.project().error.is_some());
    assert!(!has_command(&effects, |cmd| matches!(
        cmd,
        AgentCommand::MakeProject { .. }
    )));

    let _ = ctrl.handle_intent(AgentIntent::ProjectNameChanged("notes".into()));
    let effects = ctrl.handle_intent(AgentIntent::Action(ThreadAction::ConfirmMakeProject));
    assert!(ctrl.project().making());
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
    assert!(!ctrl.project().making());
    assert!(effects.contains(&AgentEffect::Focus(FocusTarget::Composer)));
    assert!(effects.contains(&AgentEffect::SyncAgentView));

    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::AskMakeProject));
    let _ = ctrl.handle_intent(AgentIntent::ProjectPlaceChanged("/srv/work".into()));
    let _ = ctrl.handle_intent(AgentIntent::ProjectNameChanged("notes".into()));
    assert_eq!(ctrl.project().folder, "/srv/work/notes");
    let effects = ctrl.handle_intent(AgentIntent::Action(ThreadAction::ConfirmMakeProject));
    assert!(has_command(&effects, |cmd| matches!(
        cmd,
        AgentCommand::MakeProject { name, place, path: None, .. }
            if name.as_deref() == Some("notes") && place.as_deref() == Some("/srv/work")
    )));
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

    let effects = ctrl.handle_event(AgentEvent::Sent {
        thread: "t-1".into(),
        turn: 1,
    });
    let _ = ctrl.handle_event(AgentEvent::Message {
        thread: "t-1".into(),
        turn: 1,
        text: "run task".into(),
        origin: None,
        images: Vec::new(),
        documents: Vec::new(),
        delegate: None,
        sender: None,
    });
    assert_eq!(ctrl.state().mark(), Mark::Working);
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
    assert_eq!(ctrl.state().mark(), Mark::Done);
    assert!(effects.contains(&AgentEffect::LogMarkChange {
        prev: Mark::Working,
        next: Mark::Done,
    }));

    let effects = ctrl.handle_intent(AgentIntent::DrawerOpened);
    assert_eq!(ctrl.state().mark(), Mark::Idle);
    assert!(effects.contains(&AgentEffect::LogMarkChange {
        prev: Mark::Done,
        next: Mark::Idle,
    }));
    assert!(effects.contains(&AgentEffect::AgentKeyboard(true)));
    assert!(effects.contains(&AgentEffect::ScrollToBottom));

    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("keep me".into()));
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::WorkBurst("burst:a1".into())));
    assert!(ctrl.render_snapshot().expanded_bursts.contains("burst:a1"));
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::AskDelete));
    assert!(ctrl.confirm_delete());

    let effects = ctrl.handle_intent(AgentIntent::DrawerClosed);
    assert!(!ctrl.drawer_up());
    assert!(effects.contains(&AgentEffect::AgentKeyboard(false)));
    assert!(ctrl.render_snapshot().expanded_bursts.is_empty());
    assert!(!ctrl.confirm_delete());
    assert_eq!(ctrl.draft_for("t-1"), Some("keep me"));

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
                conversation: false,
                result_on_hold: false,
                decisions: Vec::new(),
                finished: false,
                copy: None,
                side: None,
                order: None,
                last_reply: None,
                fork: None,
                project: None,
                project_choices: Vec::new(),
                parent: None,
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
                pending: Vec::new(),
                queued: false,
                subagents: 0,
                archived: false,
                moved_away: false,
                unread: false,
                titling: false,
                closing: None,
            },
            ThreadSummary {
                conversation: false,
                result_on_hold: false,
                decisions: Vec::new(),
                finished: false,
                copy: None,
                side: None,
                order: None,
                last_reply: None,
                fork: None,
                project: None,
                project_choices: Vec::new(),
                parent: None,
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
                pending: Vec::new(),
                queued: false,
                subagents: 0,
                archived: false,
                moved_away: false,
                unread: false,
                titling: false,
                closing: None,
            },
        ],
        finished: false,
    });

    let effects = ctrl.handle_intent(AgentIntent::Action(ThreadAction::Open("t-1".into())));
    assert!(has_command(&effects, |cmd| matches!(
        cmd,
        AgentCommand::Select { thread } if thread.as_deref() == Some("t-1")
    )));
    let _ = ctrl.handle_event(AgentEvent::Resumed(ResumedThread {
        access_source: None,
        current_turn: None,
        needs_history: false,
        suggestion: None,
        parent: None,
        side: None,
        earlier_tasks: Vec::new(),
        thread: "t-1".into(),
        title: "First".into(),
        cwd: "/home/person".into(),
        instance: None,
        harness_name: None,
        model: None,
        effort: None,
        switches: Default::default(),
        mode: None,
        working: false,
        session_instance: None,
        pending_move: None,
        moves: Vec::new(),
        turns: Vec::new(),
    }));
    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("draft one".into()));

    let effects = ctrl.handle_intent(AgentIntent::Action(ThreadAction::Open("t-2".into())));
    assert!(effects.contains(&AgentEffect::SetComposerText(String::new())));
    assert_eq!(ctrl.draft_for("t-1"), Some("draft one"));

    let _ = ctrl.handle_event(AgentEvent::Resumed(ResumedThread {
        access_source: None,
        current_turn: None,
        needs_history: false,
        suggestion: None,
        parent: None,
        side: None,
        earlier_tasks: Vec::new(),
        thread: "t-2".into(),
        title: "Second".into(),
        cwd: "/home/person".into(),
        instance: None,
        harness_name: None,
        model: None,
        effort: None,
        switches: Default::default(),
        mode: None,
        working: true,
        session_instance: None,
        pending_move: None,
        moves: Vec::new(),
        turns: vec![Turn {
            tasks: Vec::new(),
            turn: 1,
            message: "run".into(),
            sender: None,
            shares: Vec::new(),
            images: Vec::new(),
            documents: Vec::new(),
            delegate: None,
            answer: String::new(),
            acts: Vec::new(),
            thoughts: Vec::new(),
            compactions: Vec::new(),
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
                secret: None,
                choice: None,
                note: None,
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
            from_task: false,
            assignment: false,
            changes: None,
            cut_message: None,
            cut_answer: None,
            failure: None,
            retry: None,
            videos: Vec::new(),
        }],
    }));

    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::AskDelete));
    let effects = ctrl.handle_intent(AgentIntent::AnswerWaiting(1));
    assert!(effects.is_empty());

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

    let effects = ctrl.handle_intent(AgentIntent::Action(ThreadAction::Open("t-1".into())));
    assert!(effects.contains(&AgentEffect::SetComposerText("draft one".into())));
    let _ = ctrl.handle_event(AgentEvent::Resumed(ResumedThread {
        access_source: None,
        current_turn: None,
        needs_history: false,
        suggestion: None,
        parent: None,
        side: None,
        earlier_tasks: Vec::new(),
        thread: "t-1".into(),
        title: "First".into(),
        cwd: "/home/person".into(),
        instance: None,
        harness_name: None,
        model: None,
        effort: None,
        switches: Default::default(),
        mode: None,
        working: false,
        session_instance: None,
        pending_move: None,
        moves: Vec::new(),
        turns: Vec::new(),
    }));

    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::AskDelete));
    let effects = ctrl.handle_intent(AgentIntent::Action(ThreadAction::Delete));
    assert!(has_command(&effects, |cmd| matches!(
        cmd,
        AgentCommand::Lifecycle { thread, delete: true } if thread == "t-1"
    )));
    let effects = ctrl.handle_event(AgentEvent::Lifecycle {
        thread: "t-1".into(),
        deleted: true,
        warning: None,
        announced: false,
    });
    assert!(ctrl.state().list_view());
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
            kind: Default::default(),
            name: "review".into(),
            description: "Review changes".into(),
            hint: None,
        }],
        known: true,
    });

    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("/review".into()));
    assert!(ctrl.menu().is_some());
    let effects = ctrl.handle_intent(AgentIntent::Dismiss);
    assert!(ctrl.menu().is_none());
    assert!(effects.contains(&AgentEffect::SyncComposerMenu {
        list_open: false,
        list_arrows: false,
        rail_open: false,
    }));

    let effects = ctrl.handle_intent(AgentIntent::Enter);
    assert!(has_command(&effects, |cmd| matches!(
        cmd,
        AgentCommand::Send { text, .. } if text == "/review"
    )));
    assert!(ctrl.menu().is_none());
    assert!(effects.contains(&AgentEffect::SyncComposerMenu {
        list_open: false,
        list_arrows: false,
        rail_open: false,
    }));

    let _ = ctrl.handle_event(AgentEvent::Sent {
        thread: "t-1".into(),
        turn: 1,
    });
    let effects = ctrl.handle_intent(AgentIntent::DraftChanged("/review".into()));
    assert!(ctrl.menu().is_some());
    assert!(effects.contains(&AgentEffect::SyncComposerMenu {
        list_open: true,
        list_arrows: true,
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
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::New));
    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("saved new draft".into()));
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::Open("t-1".into())));
    let _ = ctrl.handle_event(AgentEvent::Resumed(super::types::ResumedThread {
        access_source: None,
        current_turn: None,
        needs_history: false,
        suggestion: None,
        parent: None,
        side: None,
        earlier_tasks: Vec::new(),
        thread: "t-1".into(),
        title: "First".into(),
        cwd: "/home/person".into(),
        instance: None,
        harness_name: None,
        model: None,
        effort: None,
        switches: Default::default(),
        mode: None,
        working: false,
        session_instance: None,
        pending_move: None,
        moves: Vec::new(),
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
    assert_eq!(text_effects, vec![""]);
    assert_eq!(ctrl.current_draft(), "");
    let saved_id = ctrl.render_snapshot().unsent_threads[0].id.clone();
    assert_eq!(ctrl.render_snapshot().unsent_threads[0].text, "saved new draft");
    let open_draft_effects = ctrl.handle_intent(AgentIntent::Action(ThreadAction::OpenDraft(saved_id)));
    assert!(open_draft_effects.contains(&AgentEffect::SetComposerText("saved new draft".into())));
    assert_eq!(ctrl.current_draft(), "saved new draft");

    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::Open("t-1".into())));
    let _ = ctrl.handle_event(AgentEvent::Resumed(super::types::ResumedThread {
        access_source: None,
        current_turn: None,
        needs_history: false,
        suggestion: None,
        parent: None,
        side: None,
        earlier_tasks: Vec::new(),
        thread: "t-1".into(),
        title: "First".into(),
        cwd: "/home/person".into(),
        instance: None,
        harness_name: None,
        model: None,
        effort: None,
        switches: Default::default(),
        mode: None,
        working: false,
        session_instance: None,
        pending_move: None,
        moves: Vec::new(),
        turns: Vec::new(),
    }));
    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("in flight".into()));
    let _ = ctrl.handle_intent(AgentIntent::Enter);
    assert!(ctrl.state().sending());
    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("/archive".into()));
    let effects = ctrl.handle_intent(AgentIntent::Enter);
    assert_eq!(ctrl.current_draft(), "");
    assert!(effects.contains(&AgentEffect::SetComposerText(String::new())));
    assert!(effects.contains(&AgentEffect::SyncComposerMenu {
        list_open: false,
        list_arrows: false,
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
    opencode_needs_sign_in(&mut ctrl);
    let _ = ctrl.handle_intent(AgentIntent::DrawerOpened);

    let launch = ctrl.handle_intent(AgentIntent::Action(ThreadAction::SignIn(None)));
    assert!(launch.contains(&AgentEffect::AgentKeyboard(false)));
    assert!(launch.contains(&AgentEffect::LaunchSignIn(Some("opencode".into()))));

    let completed = ctrl.handle_event(AgentEvent::Offer(Offer {
        instance: None,
        free_hosted_models: false,
        ..sample_offer()
    }));
    assert!(!ctrl.state().needs_model_choice());
    assert!(!ctrl.state().sign_in_launched());
    assert!(completed.contains(&AgentEffect::Focus(FocusTarget::Composer)));
    assert!(
        completed.contains(&AgentEffect::AgentKeyboard(true)),
        "expected AgentKeyboard(true) after sign-in completes, got {completed:?}"
    );
}

#[test]
fn a_pick_from_the_picker_sets_the_thread_and_leaves_the_message_box() {
    use crate::agent::slash::Run;

    let mut ctrl = connected_controller();
    let mut asked = ctrl.handle_intent(AgentIntent::DrawerOpened);
    asked.extend(ctrl.handle_intent(AgentIntent::Action(ThreadAction::New)));

    asked.extend(ctrl.handle_intent(AgentIntent::PickerOpened));
    let fetches = asked
        .iter()
        .filter(|e| matches!(e, AgentEffect::SendLeverCommand(AgentCommand::FetchModes { .. })))
        .count();
    assert_eq!(fetches, 1);
    let again = ctrl.handle_intent(AgentIntent::PickerOpened);
    assert!(!has_command(&again, |c| matches!(c, AgentCommand::FetchModes { .. })));
    let _ = ctrl.handle_event(AgentEvent::Offer(sample_offer()));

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

    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("/model acme/small".into()));
    let typed = ctrl.handle_intent(AgentIntent::Enter);
    assert!(
        typed
            .iter()
            .any(|e| matches!(e, AgentEffect::SetComposerText(text) if text.is_empty()))
    );
}

fn offer_with_switches() -> AgentEvent {
    let mut offer = sample_offer();
    for (model, ids) in offer.models.iter_mut().zip([&[][..], &["fast", "deep"], &["deep"]]) {
        let offered = ids.iter().map(|id| crowbar_protocol::lever::SwitchInfo {
            id: (*id).into(),
            name: id.to_uppercase(),
            description: "Uses more credits.".into(),
        });
        model.switches = Some(offered.collect());
    }
    AgentEvent::Offer(offer)
}

fn shown_switches(ctrl: &AgentController) -> Vec<(String, bool)> {
    ctrl.state()
        .shown_switches()
        .into_iter()
        .map(|shown| (shown.id.to_owned(), shown.on))
        .collect()
}

fn switches(on: &[(&str, bool)]) -> crowbar_protocol::lever::Switches {
    on.iter().map(|(id, on)| ((*id).to_owned(), *on)).collect()
}

#[test]
fn a_new_threads_switches_belong_to_its_model_and_go_with_its_first_message() {
    use crate::agent::slash::Run;

    let pick = |id: &str, on: bool| AgentIntent::Pick(Run::PickSwitch { id: id.into(), on });
    let mut ctrl = connected_controller();
    ctrl.handle_intent(AgentIntent::DrawerOpened);
    ctrl.handle_intent(AgentIntent::Action(ThreadAction::New));
    ctrl.handle_event(offer_with_switches());
    ctrl.handle_intent(AgentIntent::Pick(Run::PickModel("acme/small".into())));
    assert!(shown_switches(&ctrl).is_empty());
    ctrl.handle_intent(AgentIntent::Pick(Run::PickModel("acme/large".into())));
    assert_eq!(shown_switches(&ctrl), [("fast".into(), false), ("deep".into(), false)]);
    ctrl.handle_intent(pick("fast", true));
    ctrl.handle_intent(pick("deep", true));
    ctrl.handle_intent(pick("fast", false));
    ctrl.handle_intent(AgentIntent::Pick(Run::PickEffort("high".into())));
    assert_eq!(shown_switches(&ctrl), [("fast".into(), false), ("deep".into(), true)]);
    assert_eq!(ctrl.state().switches_on().collect::<Vec<_>>(), ["DEEP"]);

    ctrl.handle_intent(AgentIntent::Pick(Run::PickModel("beta/pro".into())));
    assert_eq!(shown_switches(&ctrl), [("deep".into(), false)]);
    ctrl.handle_intent(AgentIntent::Pick(Run::PickModel("acme/large".into())));
    assert_eq!(shown_switches(&ctrl), [("fast".into(), false), ("deep".into(), false)]);

    ctrl.handle_intent(pick("fast", true));
    ctrl.handle_intent(AgentIntent::DraftChanged("Go".into()));
    let sent = ctrl.handle_intent(AgentIntent::Enter);
    assert!(
        has_command(
            &sent,
            |cmd| matches!(cmd, AgentCommand::Send { switches: chosen, .. } if *chosen == Some(switches(&[("fast", true)])))
        ),
        "{sent:?}"
    );
}

#[test]
fn a_threads_switches_show_what_lever_says_is_in_force() {
    use crate::agent::slash::Run;

    let mut ctrl = connected_controller();
    ctrl.handle_intent(AgentIntent::DrawerOpened);
    ctrl.handle_event(offer_with_switches());
    let resumed = |chosen: serde_json::Value| {
        crate::agent::wire::parse_agent_event(&serde_json::json!({
            "reply":"resumed","thread":"t-1","title":"One","model":"acme/large","effort":"high","switches":chosen,
            "turns":[{"turn":1,"message":"Go","state":"done"}]
        }))
        .unwrap()
    };
    ctrl.handle_intent(AgentIntent::Action(ThreadAction::Open("t-1".into())));
    ctrl.handle_event(resumed(serde_json::json!({"fast":true,"gone":true})));
    ctrl.handle_event(offer_with_switches());
    let gone = ("gone".to_owned(), true);
    assert_eq!(
        shown_switches(&ctrl),
        [("fast".into(), true), ("deep".into(), false), gone.clone()]
    );
    let asked = ctrl.handle_intent(AgentIntent::Pick(Run::PickSwitch {
        id: "deep".into(),
        on: true,
    }));
    assert!(has_command(&asked, |cmd| matches!(
        cmd,
        AgentCommand::SetSwitch { thread, switch, on: true } if thread == "t-1" && switch == "deep"
    )));
    assert_eq!(
        shown_switches(&ctrl),
        [("fast".into(), true), ("deep".into(), false), gone]
    );
    for (message, expected) in [
        (
            serde_json::json!({"reply":"switches-set","thread":"t-1","switches":{"fast":true,"deep":true}}),
            [true, true],
        ),
        (
            serde_json::json!({"event":"thread-updated","thread":"t-1","switches":{"fast":false,"deep":true}}),
            [false, true],
        ),
        (
            serde_json::json!({"event":"thread-updated","thread":"t-1","effort":"low"}),
            [false, true],
        ),
    ] {
        ctrl.handle_event(crate::agent::wire::parse_agent_event(&message).unwrap());
        assert_eq!(
            shown_switches(&ctrl),
            [("fast".into(), expected[0]), ("deep".into(), expected[1])]
        );
    }
    let refusal = "This thread's Model does not offer the switch deep.";
    ctrl.handle_event(AgentEvent::Error {
        code: "invalid-switch".into(),
        message: refusal.into(),
        request: None,
    });
    assert_eq!(ctrl.state().error(), Some(refusal));
}

#[test]
fn a_switch_that_is_on_stays_in_sight_and_can_go_off_when_no_offer_lists_it() {
    use crate::agent::slash::Run;

    let mut ctrl = connected_controller();
    ctrl.handle_intent(AgentIntent::DrawerOpened);
    ctrl.handle_intent(AgentIntent::Action(ThreadAction::Open("t-1".into())));
    let resumed = serde_json::json!({
        "reply":"resumed","thread":"t-1","title":"One","model":"acme/large","switches":{"fast":true,"deep":false},
        "turns":[{"turn":1,"message":"Go","state":"done"}]
    });
    ctrl.handle_event(crate::agent::wire::parse_agent_event(&resumed).unwrap());
    let on = [("fast".to_owned(), true)];
    assert_eq!(shown_switches(&ctrl), on, "before the offer is read");
    let AgentEvent::Offer(mut offer) = offer_with_switches() else {
        unreachable!()
    };
    let hidden = offer.models.remove(1);
    offer.models[1].switches.clone_from(&hidden.switches);
    ctrl.handle_event(AgentEvent::Offer(offer));
    assert_eq!(shown_switches(&ctrl), on, "with its Model hidden");
    assert_eq!(ctrl.state().switches_on().collect::<Vec<_>>(), ["FAST"]);
    let asked = ctrl.handle_intent(AgentIntent::Pick(Run::PickSwitch {
        id: "fast".into(),
        on: false,
    }));
    assert!(has_command(&asked, |cmd| matches!(
        cmd,
        AgentCommand::SetSwitch { thread, switch, on: false } if thread == "t-1" && switch == "fast"
    )));
    let set = serde_json::json!({"reply":"switches-set","thread":"t-1","switches":{"fast":false,"deep":false}});
    ctrl.handle_event(crate::agent::wire::parse_agent_event(&set).unwrap());
    assert!(shown_switches(&ctrl).is_empty());
}

#[test]
fn a_drafts_default_switch_shows_and_can_go_off_while_what_its_model_has_is_unread() {
    use crate::agent::slash::Run;

    let AgentEvent::Offer(mut unread) = offer_with_switches() else {
        unreachable!()
    };
    unread.models[1].switches = None;
    let mut none = unread.clone();
    none.models[1].switches = Some(Vec::new());
    let on = [("fast".to_owned(), true)];
    for (offer, expected) in [(None, &on[..]), (Some(unread), &on), (Some(none), &[])] {
        let mut ctrl = connected_controller();
        ctrl.handle_intent(AgentIntent::DrawerOpened);
        ctrl.handle_intent(AgentIntent::Action(ThreadAction::New));
        ctrl.handle_event(AgentEvent::Instances(crowbar_protocol::lever::InstancesSnapshot {
            instances: vec![crate::agent::tests::harness_instance("work", "claude-code", "Work")],
            new_thread: crowbar_protocol::lever::NewThreadStart {
                instance: Some("work".into()),
                model: Some("acme/large".into()),
                mode: Some("ask-first".into()),
                switches: switches(&[("fast", true)]),
                ..Default::default()
            },
            ..Default::default()
        }));
        if let Some(mut offer) = offer {
            offer.instance = Some("work".into());
            ctrl.handle_event(AgentEvent::Offer(offer));
        }
        assert_eq!(shown_switches(&ctrl), expected);
        if expected.is_empty() {
            continue;
        }
        ctrl.handle_intent(AgentIntent::Pick(Run::PickSwitch {
            id: "fast".into(),
            on: false,
        }));
        assert!(shown_switches(&ctrl).is_empty());
        ctrl.handle_intent(AgentIntent::DraftChanged("Go".into()));
        let sent = ctrl.handle_intent(AgentIntent::Enter);
        let off = Some(switches(&[("fast", false)]));
        assert!(
            has_command(
                &sent,
                |cmd| matches!(cmd, AgentCommand::Send { switches: chosen, .. } if *chosen == off)
            ),
            "{sent:?}"
        );
    }
}

#[test]
fn opening_the_picker_puts_the_header_menu_away() {
    let mut ctrl = connected_controller();
    ctrl.handle_intent(AgentIntent::DrawerOpened);
    act(&mut ctrl, ThreadAction::New);
    act(&mut ctrl, ThreadAction::HeaderMenu);
    assert!(ctrl.render_snapshot().header_menu);
    let opened = ctrl.handle_intent(AgentIntent::PickerOpened);
    assert!(!ctrl.render_snapshot().header_menu);
    assert!(opened.contains(&AgentEffect::SyncAgentView), "{opened:?}");
}

#[test]
fn the_open_picker_asks_for_effort_levels_once_the_harness_says_the_threads_model() {
    let mut ctrl = connected_controller();
    let _ = ctrl.handle_intent(AgentIntent::DrawerOpened);
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::New));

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
        resumed: Some(Box::new(crate::agent::types::ResumedThread {
            access_source: None,
            current_turn: None,
            needs_history: false,
            suggestion: None,
            parent: None,
            side: None,
            earlier_tasks: Vec::new(),
            thread: "t-b".into(),
            title: "Thread B".into(),
            cwd: "/tmp".into(),
            instance: Some("inst-b".into()),
            harness_name: Some("Inst B".into()),
            model: Some("b/model-1".into()),
            effort: None,
            switches: Default::default(),
            mode: Some("ask-first".into()),
            working: false,
            session_instance: None,
            pending_move: None,
            moves: Vec::new(),
            turns: Vec::new(),
        })),
        preserved_thread: None,
        resume_error: None,
    });
    let _ = ctrl.handle_event(AgentEvent::Instances(crowbar_protocol::lever::InstancesSnapshot {
        instances: vec![
            crate::agent::tests::harness_instance("inst-a", "opencode", "Inst A"),
            crate::agent::tests::harness_instance("inst-b", "antigravity", "Inst B"),
        ],
        ..Default::default()
    }));
    let mut effects = ctrl.handle_intent(AgentIntent::DrawerOpened);
    effects.extend(ctrl.handle_intent(AgentIntent::PickerOpened));
    assert!(
        has_command(&effects, |c| matches!(
            c,
            AgentCommand::FetchModes {
                instance: Some(id), scope,
                ..
            } if id == "inst-b" && scope.cwd.as_deref() == Some("/tmp")
        )),
        "expected FetchModes scoped to inst-b, got {effects:?}"
    );
    assert!(
        has_command(&effects, |c| matches!(
            c,
            AgentCommand::FetchEfforts {
                instance: Some(id),
                model, scope
            } if id == "inst-b" && model == "b/model-1" && scope.cwd.as_deref() == Some("/tmp")
        )),
        "expected FetchEfforts scoped to inst-b, got {effects:?}"
    );
    let old = ctrl.state().catalog_scope();
    let moved = ctrl.handle_event(AgentEvent::ProjectMade {
        thread: "t-b".into(),
        cwd: "/work/Books".into(),
        created: true,
    });
    let new = ctrl.state().catalog_scope();
    assert_eq!(new.cwd.as_deref(), Some("/work/Books"));
    assert!(has_command(
        &moved,
        |c| matches!(c, AgentCommand::FetchModes {instance: Some(id), scope, ..} if id == "inst-b" && *scope == new)
    ));
    assert!(has_command(
        &moved,
        |c| matches!(c, AgentCommand::FetchEfforts {instance: Some(id), scope, model} if id == "inst-b" && *scope == new && model == "b/model-1")
    ));
    ctrl.handle_event(AgentEvent::Catalog {
        scope: old,
        instance: Some("inst-b".into()),
        reply: Box::new(AgentEvent::Offer(sample_offer())),
    });
    assert!(!ctrl.state().offer_known());
    let sign_in = ctrl.handle_intent(AgentIntent::Action(ThreadAction::SignIn(None)));
    assert!(sign_in.contains(&AgentEffect::LaunchSignIn(Some("inst-b".into()))));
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
    assert!(ctrl.state().modes_error().is_some());
    assert_eq!(fetches(&ctrl.handle_intent(AgentIntent::PickerOpened)), 0);

    let mut second = ctrl.handle_intent(AgentIntent::PickerClosed);
    second.extend(ctrl.handle_intent(AgentIntent::PickerOpened));
    assert_eq!(fetches(&second), 1);
    assert!(ctrl.state().modes_error().is_none());
}

#[test]
fn the_project_list_supplies_home_without_having_to_browse_the_folder() {
    let mut ctrl = connected_controller();
    let opened = ctrl.handle_intent(AgentIntent::DrawerOpened);
    assert!(!has_command(&opened, |cmd| matches!(
        cmd,
        AgentCommand::ListDirs { .. }
    )));
    ctrl.handle_event(AgentEvent::Projects(vec![], vec![], Some("/home/crowbar".into())));
    assert_eq!(ctrl.project().browse_home.as_deref(), Some("/home/crowbar"));
    assert!(!ctrl.project_form_open());
    assert!(ctrl.project().browse_dir.is_none());
    ctrl.handle_event(AgentEvent::Projects(vec![], vec![], None));
    ctrl.handle_intent(AgentIntent::DrawerClosed);
    ctrl.handle_intent(AgentIntent::DrawerOpened);
    assert_eq!(ctrl.project().browse_home.as_deref(), Some("/home/crowbar"));
}

#[test]
fn clipboard_share_controls_bind_new_threads_attach_once_and_revoke_in_one_click() {
    use super::controller::{ClipboardShareMode, ShareGrant, ShareMenuKind};
    use crate::compositor::ShareAllowance;

    let mut ctrl = connected_controller();
    let _ = ctrl.handle_intent(AgentIntent::DrawerOpened);
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::New));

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
                assert_eq!(grant.kind, ShareKind::Clipboard);
                assert_eq!(grant.scope, ShareScope::Allowance);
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
    assert_eq!(ctrl.state().mark(), Mark::Looking);
    assert_eq!(ctrl.current_clipboard_share(), ClipboardShareMode::Allowance);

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

    let clear_effects = ctrl.handle_intent(AgentIntent::Action(ThreadAction::ClearClipboardShare));
    assert!(clear_effects.iter().any(|e| matches!(
        e,
        AgentEffect::RevokeShare { thread, kind, target, .. }
            if thread == "t-real" && *kind == Some(ShareKind::Clipboard) && target.is_none()
    )));

    let _ = ctrl.handle_intent(AgentIntent::SharesChanged(Vec::new()));
    assert_eq!(ctrl.state().mark(), Mark::Working);
    let _ = ctrl.handle_event(AgentEvent::Done {
        thread: "t-real".into(),
        turn: 2,
    });
    let grant_effects = ctrl.handle_intent(AgentIntent::Action(ThreadAction::PickClipboardShare(
        ClipboardShareMode::Allowance,
    )));
    assert!(grant_effects.contains(&AgentEffect::GrantShare(ShareGrant {
        thread: "t-real".into(),
        kind: ShareKind::Clipboard,
        target: None,
        scope: ShareScope::Allowance,
        token: None,
        for_recording: false,
    })));
    assert_eq!(
        ctrl.current_clipboard_share(),
        ClipboardShareMode::Allowance,
        "optimistic pending allowance must be reflected before SharesChanged returns"
    );

    let _ = ctrl.handle_intent(AgentIntent::SharesChanged(Vec::new()));
    assert_eq!(
        ctrl.current_clipboard_share(),
        ClipboardShareMode::Allowance,
        "stale empty SharesChanged must not clear an in-flight GrantShare"
    );

    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("quick send after allow".into()));
    let quick_send = ctrl.handle_intent(AgentIntent::Enter);
    assert!(quick_send.iter().any(|e| matches!(
        e,
        AgentEffect::SendWithShare {
            grants,
            command: AgentCommand::Send { shares, .. },
        } if grants.is_empty() && shares.len() == 1 && shares[0].scope == "allowance"
    )));

    let off_before_ack = ctrl.handle_intent(AgentIntent::Action(ThreadAction::ClearClipboardShare));
    assert!(off_before_ack.iter().any(|e| matches!(
        e,
        AgentEffect::RevokeShare { thread, kind, target, .. }
            if thread == "t-real" && *kind == Some(ShareKind::Clipboard) && target.is_none()
    )));
    assert_eq!(ctrl.current_clipboard_share(), ClipboardShareMode::Off);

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
    let sent = ctrl.handle_intent(AgentIntent::Enter);
    let err_effects = ctrl.handle_event(refusal(&sent, "working", "already working"));
    assert!(err_effects.iter().any(|e| matches!(
        e,
        AgentEffect::RevokeShare { thread, kind, target, .. }
            if thread == "t-real" && *kind == Some(ShareKind::Clipboard) && target.is_none()
    )));

    let _ = ctrl.handle_intent(AgentIntent::SharesChanged(vec![ShareAllowance {
        thread: "t-real".into(),
        kind: "clipboard".into(),
        target: None,
        turn_only: false,
    }]));
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::PickClipboardShare(
        ClipboardShareMode::Allowance,
    )));
    let _ = ctrl.handle_intent(AgentIntent::SharesChanged(Vec::new()));
    assert_eq!(
        ctrl.current_clipboard_share(),
        ClipboardShareMode::Off,
        "re-picking Allowance on an already-allowed thread must not leave a stale pending allowance"
    );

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
        announced: false,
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
        access_source: None,
        current_turn: None,
        needs_history: false,
        suggestion: None,
        parent: None,
        side: None,
        earlier_tasks: Vec::new(),
        thread: "t-clip".into(),
        title: "Clipboard".into(),
        cwd: "/home/person".into(),
        instance: None,
        harness_name: None,
        model: None,
        effort: None,
        switches: Default::default(),
        mode: Some("ask-first".into()),
        working: true,
        session_instance: None,
        pending_move: None,
        moves: Vec::new(),
        turns: vec![Turn {
            tasks: Vec::new(),
            turn: 1,
            message: "read it".into(),
            sender: None,
            shares: Vec::new(),
            images: Vec::new(),
            documents: Vec::new(),
            delegate: None,
            acts: Vec::new(),
            thoughts: Vec::new(),
            compactions: Vec::new(),
            notes: Vec::new(),
            requests: Vec::new(),
            share_requests: vec![ShareRequest {
                id: "sh-1".into(),
                kind: "selection".into(),
                target: None,
                label: None,
                hears: None,
                desktop_sound: false,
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
            from_task: false,
            assignment: false,
            changes: None,
            cut_message: None,
            cut_answer: None,
            failure: None,
            retry: None,
            videos: Vec::new(),
            steered: Vec::new(),
            queued: Vec::new(),
        }],
    }));
    assert!(ctrl.state().waiting());
    assert!(ctrl.state().can_stop());

    let effects = ctrl.handle_intent(AgentIntent::AnswerWaiting(1));
    assert!(effects.iter().any(|e| matches!(
        e,
        AgentEffect::AnswerShareWithGrant {
            grants,
            thread,
            request,
            answer,
        } if grants.len() == 1 && grants[0].thread == "t-clip"
            && grants[0].kind == ShareKind::Clipboard
            && grants[0].scope == ShareScope::Allowance
            && thread == "t-clip"
            && request == "sh-1"
            && answer == "allowance"
    )));

    let _ = ctrl.handle_intent(AgentIntent::ShareGrantFailed {
        thread: Some("t-clip".into()),
        request: Some("sh-1".into()),
        kind: Some(ShareKind::Clipboard),
        target: None,
        message: "Desktop is locked.".into(),
    });
    let card = &ctrl.state().turns()[0].share_requests[0];
    assert!(card.sending.is_none());
    assert_eq!(card.error.as_deref(), Some("Desktop is locked."));

    let no_effects = ctrl.handle_intent(AgentIntent::AnswerShare {
        request: "sh-1".into(),
        answer: "no".into(),
    });
    assert!(no_effects.iter().any(|e| matches!(
        e,
        AgentEffect::AnswerShareWithGrant {
            grants,
            request,
            answer,
            ..
        } if grants.is_empty() && request == "sh-1" && answer == "no"
    )));

    let _ = ctrl.handle_event(AgentEvent::ShareRequest {
        thread: "t-clip".into(),
        turn: 1,
        request: ShareRequest {
            id: "sh-race".into(),
            kind: "clipboard".into(),
            target: None,
            label: None,
            hears: None,
            desktop_sound: false,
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
            if thread == "t-clip" && *kind == Some(ShareKind::Clipboard) && target.is_none()
    )));

    let _ = ctrl.handle_event(AgentEvent::ShareRequest {
        thread: "t-clip".into(),
        turn: 1,
        request: ShareRequest {
            id: "sh-second".into(),
            kind: "clipboard".into(),
            target: None,
            label: None,
            hears: None,
            desktop_sound: false,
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
            secret: None,
            choice: None,
            note: None,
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
    let perm_err = ctrl.handle_event(AgentEvent::Error {
        code: "no-request".into(),
        message: "Permission request no longer waits.".into(),
        request: None,
    });
    assert!(
        !perm_err.iter().any(|e| matches!(e, AgentEffect::RevokeShare { .. })),
        "out-of-order permission card no-request must not revoke a Share card's grant"
    );
    let send_err = ctrl.handle_event(AgentEvent::Error {
        code: "not-shared".into(),
        message: "Fulcrum has no active clipboard share for this message.".into(),
        request: None,
    });
    assert!(!send_err.iter().any(|e| matches!(e, AgentEffect::RevokeShare { .. })));
    let exact_err = ctrl.handle_event(AgentEvent::Error {
        code: "no-request".into(),
        message: "That share request no longer waits.".into(),
        request: Some("sh-second".into()),
    });
    assert!(
        exact_err.iter().any(|e| matches!(
            e,
            AgentEffect::RevokeShare { thread, kind, target, .. }
                if thread == "t-clip" && *kind == Some(ShareKind::Clipboard) && target.is_none()
        )),
        "exact request-id match must still revoke sh-second after unrelated errors"
    );

    let _ = ctrl.handle_event(AgentEvent::ShareRequest {
        thread: "t-clip".into(),
        turn: 1,
        request: ShareRequest {
            id: "sh-a".into(),
            kind: "clipboard".into(),
            target: None,
            label: None,
            hears: None,
            desktop_sound: false,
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
            hears: None,
            desktop_sound: false,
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
                && *kind == Some(ShareKind::Clipboard)
                && target.is_none()
                && token.as_deref() == Some("sh-a")
        )),
        "failed earlier one-shot card should clean up only its own token"
    );
    let share_reqs = &ctrl.state().turns()[0].share_requests;
    let card_a = share_reqs.iter().find(|r| r.id == "sh-a").unwrap();
    let card_b = share_reqs.iter().find(|r| r.id == "sh-b").unwrap();
    assert!(card_a.sending.is_none(), "sh-a must clear sending on its own error");
    assert!(card_a.error.is_some(), "sh-a must surface its own error");
    assert_eq!(
        card_b.sending.as_deref(),
        Some("allowance"),
        "sh-a's correlated error must not clear sh-b's sending state"
    );

    let _ = ctrl.handle_event(AgentEvent::ShareRequest {
        thread: "t-clip".into(),
        turn: 1,
        request: ShareRequest {
            id: "sh-b".into(),
            kind: "selection".into(),
            target: None,
            label: None,
            hears: None,
            desktop_sound: false,
            state: RequestState::Answered,
            answer: Some("allowance".into()),
            sending: None,
            error: None,
        },
    });

    let _ = ctrl.handle_intent(AgentIntent::SharesChanged(Vec::new()));
    let _ = ctrl.handle_event(AgentEvent::ShareRequest {
        thread: "t-clip".into(),
        turn: 1,
        request: ShareRequest {
            id: "sh-own".into(),
            kind: "clipboard".into(),
            target: None,
            label: None,
            hears: None,
            desktop_sound: false,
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
                if thread == "t-clip" && *kind == Some(ShareKind::Clipboard) && target.is_none()
        )),
        "a failed Share card must still revoke its own orphaned Allowance even after SharesChanged arrived"
    );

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
                hears: None,
                desktop_sound: false,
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
    let older_err = ctrl.handle_event(AgentEvent::Error {
        code: "no-request".into(),
        message: "That share request no longer waits.".into(),
        request: Some("sh-older".into()),
    });
    assert!(
        !older_err.iter().any(|e| matches!(e, AgentEffect::RevokeShare { .. })),
        "must not revoke while newer provisional card sh-newer is still in flight"
    );
    let _ = ctrl.handle_intent(AgentIntent::SharesChanged(Vec::new()));
    let newer_failed = ctrl.handle_intent(AgentIntent::ShareGrantFailed {
        thread: Some("t-clip".into()),
        request: Some("sh-newer".into()),
        kind: Some(ShareKind::Clipboard),
        target: None,
        message: "Desktop is locked.".into(),
    });
    assert!(
        newer_failed.iter().any(|e| matches!(
            e,
            AgentEffect::RevokeShare { thread, kind, target, .. }
                if thread == "t-clip" && *kind == Some(ShareKind::Clipboard) && target.is_none()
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
        agent: false,
        address: id.into(),
        class: class.into(),
        title: title.into(),
        workspace: Workspace { id: ws },
        attention: false,
        fullscreen: false,
        placement: Default::default(),
        minimized: false,
        output: "Virtual-1".into(),
        thread: None,
    };
    let editor = make_client("0x2", "com.crowbaros.Editor", "notes.md", 1);
    let terminal = make_client("0x3", "com.crowbaros.Terminal", "~/Code/crowbaros", 1);
    let agent_win = make_client("0x9", crate::agent::WINDOW_APP_ID, "Agent", 1);

    let mut ctrl = connected_controller();
    let _ = ctrl.handle_intent(AgentIntent::DrawerOpened);
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::New));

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

    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("compare clipboard and editor".into()));
    let send_effects = ctrl.handle_intent(AgentIntent::Enter);
    let pending_key = send_effects
        .iter()
        .find_map(|e| match e {
            AgentEffect::SendWithShare {
                grants,
                command: AgentCommand::Send { shares, .. },
            } => {
                assert_eq!(grants.len(), 2, "must batch clipboard and window grants atomically");
                assert_eq!(shares.len(), 2);
                assert_eq!(grants[0].thread, grants[1].thread);
                assert!(
                    grants
                        .iter()
                        .any(|g| g.kind == ShareKind::Clipboard && g.scope == ShareScope::Once)
                );
                assert!(grants.iter().any(|g| {
                    g.kind == ShareKind::Window
                        && g.target.as_deref() == Some("0x2")
                        && g.scope == ShareScope::Allowance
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
    assert_eq!(ctrl.state().mark(), Mark::Looking);
    assert_eq!(
        ctrl.current_visual_share(),
        VisualShareMode::Allowance(VisualShareTarget::Window("0x2".into()))
    );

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
            if thread == "t-vis" && *kind == Some(ShareKind::Window) && target.as_deref() == Some("0x2")
    )));
    assert!(switch_effects.contains(&AgentEffect::GrantShare(ShareGrant {
        thread: "t-vis".into(),
        kind: ShareKind::Display,
        target: Some("Virtual-1".into()),
        scope: ShareScope::Allowance,
        token: None,
        for_recording: false,
    })));
    assert_eq!(
        ctrl.current_visual_share(),
        VisualShareMode::Allowance(VisualShareTarget::Display("Virtual-1".into()))
    );

    let clear_effects = ctrl.handle_intent(AgentIntent::Action(ThreadAction::ClearVisualShare));
    assert!(clear_effects.iter().any(|e| matches!(
        e,
        AgentEffect::RevokeShare { thread, kind, target, .. }
            if thread == "t-vis" && *kind == Some(ShareKind::Display) && target.as_deref() == Some("Virtual-1")
    )));
    let _ = ctrl.handle_intent(AgentIntent::SharesChanged(Vec::new()));
    assert_eq!(ctrl.current_visual_share(), VisualShareMode::Off);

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
        access_source: None,
        current_turn: None,
        needs_history: false,
        suggestion: None,
        parent: None,
        side: None,
        earlier_tasks: Vec::new(),
        thread: "t-cap".into(),
        title: "Capture".into(),
        cwd: "/home/person".into(),
        instance: None,
        harness_name: None,
        model: None,
        effort: None,
        switches: Default::default(),
        mode: Some("ask-first".into()),
        working: true,
        session_instance: None,
        pending_move: None,
        moves: Vec::new(),
        turns: vec![Turn {
            tasks: Vec::new(),
            turn: 1,
            message: "look at Editor".into(),
            sender: None,
            shares: Vec::new(),
            images: Vec::new(),
            documents: Vec::new(),
            delegate: None,
            acts: Vec::new(),
            thoughts: Vec::new(),
            compactions: Vec::new(),
            notes: Vec::new(),
            requests: Vec::new(),
            share_requests: vec![
                ShareRequest {
                    id: "sh-win".into(),
                    kind: "window".into(),
                    target: Some("0x2".into()),
                    label: Some("Editor — notes.md".into()),
                    hears: None,
                    desktop_sound: false,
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
                    hears: None,
                    desktop_sound: false,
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
            from_task: false,
            assignment: false,
            changes: None,
            cut_message: None,
            cut_answer: None,
            failure: None,
            retry: None,
            videos: Vec::new(),
            steered: Vec::new(),
            queued: Vec::new(),
        }],
    }));

    assert_eq!(
        ctrl.state().turns()[0].share_requests[0].prompt_copy(),
        "The Agent wants to capture Editor — notes.md."
    );
    assert_eq!(
        ctrl.state().turns()[0].share_requests[1].prompt_copy(),
        "The Agent wants to capture display Virtual-1."
    );

    let win_effects = ctrl.handle_intent(AgentIntent::AnswerShare {
        request: "sh-win".into(),
        answer: "allowance".into(),
    });
    assert!(win_effects.iter().any(|e| matches!(
        e,
        AgentEffect::AnswerShareWithGrant {
            grants,
            thread,
            request,
            answer,
        } if grants.len() == 1 && grants[0].thread == "t-cap"
            && grants[0].kind == ShareKind::Window
            && grants[0].target.as_deref() == Some("0x2")
            && grants[0].scope == ShareScope::Allowance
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
            grants,
            thread,
            request,
            answer,
        } if grants.len() == 1 && grants[0].thread == "t-cap"
            && grants[0].kind == ShareKind::Display
            && grants[0].target.as_deref() == Some("Virtual-1")
            && grants[0].scope == ShareScope::Once
            && grants[0].token.as_deref() == Some("sh-disp")
            && thread == "t-cap"
            && request == "sh-disp"
            && answer == "once"
    )));
}

#[test]
fn a_window_cards_grant_holds_once_answered_and_is_revoked_when_its_answer_crosses_the_withdrawal() {
    use super::types::{RequestView, ResumedThread, ShareRequest, share_request_view};

    let card = |id: &str, target: &str| ShareRequest {
        id: id.into(),
        kind: "window".into(),
        target: Some(target.into()),
        label: Some("Calc".into()),
        hears: None,
        desktop_sound: false,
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
        let turn = &ctrl.state().turns()[0];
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
        access_source: None,
        current_turn: None,
        needs_history: false,
        suggestion: None,
        parent: None,
        side: None,
        earlier_tasks: Vec::new(),
        thread: "t-calc".into(),
        title: "Calc".into(),
        cwd: "/home/person".into(),
        instance: None,
        harness_name: None,
        model: None,
        effort: None,
        switches: Default::default(),
        mode: Some("ask-first".into()),
        working: true,
        session_instance: None,
        pending_move: None,
        moves: Vec::new(),
        turns: vec![Turn {
            tasks: Vec::new(),
            turn: 1,
            message: "look at Calc".into(),
            sender: None,
            shares: Vec::new(),
            images: Vec::new(),
            documents: Vec::new(),
            delegate: None,
            acts: Vec::new(),
            thoughts: Vec::new(),
            compactions: Vec::new(),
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
            from_task: false,
            assignment: false,
            changes: None,
            cut_message: None,
            cut_answer: None,
            failure: None,
            retry: None,
            videos: Vec::new(),
            steered: Vec::new(),
            queued: Vec::new(),
        }],
    }));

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
    assert!(ctrl.state().has_allowance("t-calc", ShareKind::Window, Some("0x11d")));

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
        agent: false,
        address: id.into(),
        class: class.into(),
        title: title.into(),
        workspace: Workspace { id: ws },
        attention: false,
        fullscreen: false,
        placement: Default::default(),
        minimized: false,
        output: "Virtual-1".into(),
        thread: None,
    };
    let editor_w1 = make_client("0x2", "com.crowbaros.Editor", "notes.md", 1);
    let term_w1 = make_client("0x3", "com.crowbaros.Terminal", "shell", 1);

    let mut ctrl = connected_controller();
    let _ = ctrl.handle_intent(AgentIntent::DrawerOpened);
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::New));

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
            if thread == "t-multi" && *kind == Some(ShareKind::Clipboard) && target.is_none()
    )));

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
            if thread == "t-multi" && *kind == Some(ShareKind::Window) && target.as_deref() == Some("0x3")
    )));
}

#[test]
fn round2_revoke_while_busy_token_scoped_card_cleanup_and_off_workspace_refusal() {
    use super::controller::{ShareScope, VisualShareTarget};
    use super::types::{ResumedThread, ShareRequest, Turn, TurnState};
    use crate::compositor::{Client, ShareAllowance, Snapshot, Workspace};

    let make_client = |id: &str, class: &str, title: &str, ws: i32| Client {
        agent: false,
        address: id.into(),
        class: class.into(),
        title: title.into(),
        workspace: Workspace { id: ws },
        attention: false,
        fullscreen: false,
        placement: Default::default(),
        minimized: false,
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

    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::ToggleVisualShareMenu));
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::SelectVisualTarget(
        VisualShareTarget::Window("0x9".into()),
    )));
    assert!(
        ctrl.state().error().is_some_and(|e| e.contains("workspace W2")),
        "expected workspace guidance on SelectVisualTarget, got {:?}",
        ctrl.state().error()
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
        ctrl.state().error().is_some_and(|e| e.contains("workspace W2")),
        "expected workspace guidance on PickVisualShare, got {:?}",
        ctrl.state().error()
    );

    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::Open("t-busy".into())));
    let _ = ctrl.handle_event(AgentEvent::Resumed(ResumedThread {
        access_source: None,
        current_turn: None,
        needs_history: false,
        suggestion: None,
        parent: None,
        side: None,
        earlier_tasks: Vec::new(),
        thread: "t-busy".into(),
        title: "Busy".into(),
        cwd: "/home/person".into(),
        instance: None,
        harness_name: None,
        model: None,
        effort: None,
        switches: Default::default(),
        mode: Some("ask-first".into()),
        working: false,
        session_instance: None,
        pending_move: None,
        moves: Vec::new(),
        turns: vec![Turn {
            tasks: Vec::new(),
            turn: 1,
            message: "check".into(),
            sender: None,
            shares: Vec::new(),
            images: Vec::new(),
            documents: Vec::new(),
            delegate: None,
            acts: Vec::new(),
            thoughts: Vec::new(),
            compactions: Vec::new(),
            notes: Vec::new(),
            requests: Vec::new(),
            share_requests: vec![ShareRequest {
                id: "sh-once-a".into(),
                kind: "window".into(),
                target: Some("0x2".into()),
                label: Some("Editor — notes.md".into()),
                hears: None,
                desktop_sound: false,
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
            from_task: false,
            assignment: false,
            changes: None,
            cut_message: None,
            cut_answer: None,
            failure: None,
            retry: None,
            videos: Vec::new(),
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
    assert!(ctrl.state().sending(), "send should be in flight");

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
            } if thread == "t-busy" && *kind == Some(ShareKind::Window) && target.as_deref() == Some("0x2")
        )),
        "RevokeVisualAllowance must succeed while sending == true, got {busy_revoke:?}"
    );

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
                && *kind == Some(ShareKind::Window)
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
        agent: false,
        address: id.into(),
        class: class.into(),
        title: title.into(),
        workspace: Workspace { id: ws },
        attention: false,
        fullscreen: false,
        placement: Default::default(),
        minimized: false,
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
        !ctrl.state().sending(),
        "refused off-workspace send must not enter sending state"
    );
    assert!(
        !refused
            .iter()
            .any(|e| matches!(e, AgentEffect::SendWithShare { .. } | AgentEffect::SendLeverCommand(_))),
        "refused off-workspace send must not emit Send or grants"
    );
    assert!(
        ctrl.state().error().is_some_and(|e| e.contains("workspace W1")),
        "expected workspace W1 error, got {:?}",
        ctrl.state().error()
    );
    assert_eq!(
        ctrl.current_visual_share(),
        VisualShareMode::Once(VisualShareTarget::Window("0x2".into())),
        "staged visual share must stay intact so the person can switch back and retry"
    );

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
    assert!(ctrl.state().sending());
    assert!(sent.iter().any(|e| matches!(
        e,
        AgentEffect::SendWithShare {
            grants,
            ..
        } if grants.len() == 1 && grants[0].target.as_deref() == Some("0x2")
    )));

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
        agent: false,
        address: "0x2".into(),
        class: "com.crowbaros.Editor".into(),
        title: "notes.md".into(),
        workspace: Workspace { id: 1 },
        attention: false,
        fullscreen: false,
        placement: Default::default(),
        minimized: false,
        output: "Virtual-1".into(),
        thread: None,
    };
    let terminal = Client {
        agent: false,
        address: "0x3".into(),
        class: "com.crowbaros.Terminal".into(),
        title: "~/Code/crowbaros".into(),
        workspace: Workspace { id: 1 },
        attention: false,
        fullscreen: false,
        placement: Default::default(),
        minimized: false,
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

    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("click in editor".into()));
    let send_effects = ctrl.handle_intent(AgentIntent::Enter);
    assert!(
        send_effects.iter().any(|e| matches!(
            e,
            AgentEffect::SendWithShare {
                grants,
                command: AgentCommand::Send { shares, .. },
            } if grants.len() == 1
                && grants[0].kind == ShareKind::UseWindow
                && grants[0].target.as_deref() == Some("0x2")
                && grants[0].scope == ShareScope::Once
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
        origin: None,
        images: Vec::new(),
        documents: Vec::new(),
        delegate: None,
        sender: None,
    });
    assert!(
        sent_effects
            .iter()
            .any(|e| matches!(e, AgentEffect::BindShare { thread, .. } if thread == "t-use")),
        "new-thread use_window once must bind pending share key to real thread ID"
    );

    let _ = ctrl.handle_intent(AgentIntent::SharesChanged(vec![ShareAllowance {
        thread: "t-use".into(),
        kind: "use_window".into(),
        target: Some("0x2".into()),
        turn_only: true,
    }]));
    let snap = ctrl.render_snapshot();
    assert_eq!(snap.live_turn_uses, vec![VisualShareTarget::Window("0x2".into())]);
    assert!(snap.use_allowances.is_empty());

    let revoke_turn = ctrl.handle_intent(AgentIntent::Action(ThreadAction::RevokeUseShare(
        VisualShareTarget::Window("0x2".into()),
    )));
    assert!(
        revoke_turn.iter().any(|e| matches!(
            e,
            AgentEffect::RevokeShare { thread, kind, target, .. }
                if thread == "t-use"
                    && *kind == Some(ShareKind::UseWindow)
                    && target.as_deref() == Some("0x2")
        )),
        "one-click tray revoke must revoke use_window in Fulcrum"
    );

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
                    && g.kind == ShareKind::UseDisplay
                    && g.target.as_deref() == Some("Virtual-1")
                    && g.scope == ShareScope::Allowance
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
                && *kind == Some(ShareKind::UseDisplay)
                && target.as_deref() == Some("Virtual-1")
    )));

    let _ = ctrl.handle_event(AgentEvent::ShareRequest {
        thread: "t-use".into(),
        turn: 1,
        request: ShareRequest {
            id: "sh-use-card".into(),
            kind: "use_window".into(),
            target: Some("0x3".into()),
            label: Some("Terminal — ~/Code/crowbaros".into()),
            hears: None,
            desktop_sound: false,
            state: RequestState::Waiting,
            answer: None,
            sending: None,
            error: None,
        },
    });
    let card = &ctrl.state().turns()[0].share_requests[0];
    assert!(card.is_use());
    assert_eq!(
        card.prompt_copy(),
        "The Agent wants to use Terminal — ~/Code/crowbaros."
    );
    assert_eq!(card.answer_label_for("once"), "Allowed for one turn");
    assert_eq!(card.answer_label_for("allowance"), "Allowed for this thread");

    let ans_effects = ctrl.handle_intent(AgentIntent::AnswerShare {
        request: "sh-use-card".into(),
        answer: "once".into(),
    });
    assert!(matches!(
        ctrl.pending_ask().unwrap().kind,
        super::controller::PendingAskKind::Share { sending: Some(ref status), .. } if status == "Allowing this turn…"
    ));
    assert!(ans_effects.iter().any(|e| matches!(
        e,
        AgentEffect::AnswerShareWithGrant {
            grants,
            thread,
            request,
            answer,
        } if grants.len() == 1 && grants[0].thread == "t-use"
            && grants[0].kind == ShareKind::UseWindow
            && grants[0].target.as_deref() == Some("0x3")
            && grants[0].scope == ShareScope::Once
            && grants[0].token.as_deref() == Some("sh-use-card")
            && thread == "t-use"
            && request == "sh-use-card"
            && answer == "once"
    )));

    let typed_act = Act {
        generated_image: None,
        viewed_images: Vec::new(),
        id: "act-1".into(),
        kind: "input".into(),
        title: "Typed in Terminal — ~/Code/crowbaros".into(),
        state: ActState::Done,
        detail: Some("cargo test".into()),
        at: None,
        seq: None,
        cut_bytes: None,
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
        agent: false,
        address: "0x2".into(),
        class: "com.crowbaros.Editor".into(),
        title: "notes.txt".into(),
        workspace: Workspace { id: 1 },
        attention: false,
        fullscreen: false,
        placement: Default::default(),
        minimized: false,
        output: "Virtual-1".into(),
        thread: None,
    };
    let terminal = Client {
        agent: false,
        address: "0x3".into(),
        class: "com.crowbaros.Terminal".into(),
        title: "~/Code/crowbaros".into(),
        workspace: Workspace { id: 1 },
        attention: false,
        fullscreen: false,
        placement: Default::default(),
        minimized: false,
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
            sender: None,
            state: "queued".into(),
            images: Vec::new(),
            documents: Vec::new(),
            delegate: None,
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
            .error()
            .is_some_and(|e| e.contains("Wait for the current turn")),
        "queued send with staged Once use must be refused even when steering is enabled: {:?}",
        ctrl.state().error()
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
    assert_eq!(ctrl.state().mark(), Mark::Looking);

    let _ = ctrl.handle_event(AgentEvent::Activity {
        working: vec!["t-use".into()],
        waiting: Vec::new(),
    });
    assert_eq!(ctrl.state().mark(), Mark::Working);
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
    assert_eq!(ctrl.state().mark(), Mark::Using);
    assert_eq!(Mark::Using.label(), "using");
    assert_eq!(serde_json::to_value(Mark::Using).unwrap(), "using");
    assert!(effects.contains(&AgentEffect::LogMarkChange {
        prev: Mark::Working,
        next: Mark::Using,
    }));
    assert!(effects.contains(&AgentEffect::SyncMarkOverlay));
    assert!(effects.contains(&AgentEffect::NotifyMarkOverlay));
    assert!(effects.contains(&AgentEffect::RefreshWindows));

    let mut snap = Snapshot {
        connected: true,
        workspace: 1,
        clients: vec![Client {
            agent: false,
            address: "0x9".into(),
            class: "mpv".into(),
            title: "Video".into(),
            workspace: Workspace { id: 1 },
            attention: false,
            fullscreen: true,
            placement: Default::default(),
            minimized: false,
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

    let _ = ctrl.handle_event(AgentEvent::Activity {
        working: vec!["t-use".into()],
        waiting: vec!["t-use".into()],
    });
    assert_eq!(ctrl.state().mark(), Mark::Waiting);

    let _ = ctrl.handle_event(AgentEvent::Activity {
        working: vec!["t-use".into()],
        waiting: Vec::new(),
    });
    assert_eq!(ctrl.state().mark(), Mark::Using);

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
    assert_eq!(ctrl.state().mark(), Mark::Working);
    let _ = ctrl.handle_event(AgentEvent::Activity {
        working: Vec::new(),
        waiting: Vec::new(),
    });
    assert_eq!(ctrl.state().mark(), Mark::Looking);

    let _ = ctrl.handle_intent(AgentIntent::SharesState {
        allowances: Vec::new(),
        active_uses: Vec::new(),
        active_streams: Vec::new(),
        stopped: false,
    });
    assert_eq!(ctrl.state().mark(), Mark::Done);
    let _ = ctrl.handle_intent(AgentIntent::DrawerOpened);
    assert_eq!(ctrl.state().mark(), Mark::Idle);
    let _ = ctrl.handle_intent(AgentIntent::SharesState {
        allowances: Vec::new(),
        active_uses: vec![ActiveWindowUse {
            thread: "t-yolo".into(),
            window: "0x2".into(),
        }],
        active_streams: Vec::new(),
        stopped: false,
    });
    assert_eq!(ctrl.state().mark(), Mark::Using);
    assert!(!ctrl.state().any_allowance_active());
    let _ = ctrl.handle_intent(AgentIntent::SharesState {
        allowances: Vec::new(),
        active_uses: Vec::new(),
        active_streams: Vec::new(),
        stopped: false,
    });
    assert_eq!(ctrl.state().mark(), Mark::Idle);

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
    assert_eq!(ctrl.state().mark(), Mark::Using);
    let disc_effects = ctrl.handle_event(AgentEvent::Disconnected);
    assert_eq!(ctrl.state().mark(), Mark::Idle);
    assert!(disc_effects.contains(&AgentEffect::SyncMarkOverlay));
    assert!(disc_effects.contains(&AgentEffect::NotifyMarkOverlay));
}

#[test]
fn mark_shows_looking_while_capture_stream_is_open_and_clears_when_stream_ends() {
    use crate::agent::types::fullscreen_mark_overlay_output;
    use crate::compositor::{ActiveCaptureStream, ActiveWindowUse, Client, ShareAllowance, Snapshot, Workspace};

    let mut ctrl = connected_controller();
    assert_eq!(ctrl.state().mark(), Mark::Idle);
    assert!(!ctrl.state().any_capture_stream_active());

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
    assert_eq!(ctrl.state().mark(), Mark::Looking);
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
            agent: false,
            address: "0x9".into(),
            class: "mpv".into(),
            title: "Video".into(),
            workspace: Workspace { id: 1 },
            attention: false,
            fullscreen: true,
            placement: Default::default(),
            minimized: false,
            output: "DP-1".into(),
            thread: None,
        }],
        ..Default::default()
    };
    assert_eq!(
        fullscreen_mark_overlay_output(ctrl.state().mark(), None, &snap, false).as_deref(),
        Some("DP-1")
    );

    assert!(!ctrl.state().mark_shows_stop());
    let work_start_effects = ctrl.handle_event(AgentEvent::Activity {
        working: vec!["t-watch".into()],
        waiting: Vec::new(),
    });
    assert_eq!(ctrl.state().mark(), Mark::Looking);
    assert!(ctrl.state().mark_shows_stop());
    assert!(work_start_effects.contains(&AgentEffect::NotifyMarkOverlay));
    assert!(work_start_effects.contains(&AgentEffect::RefreshWindows));

    let work_end_effects = ctrl.handle_event(AgentEvent::Activity {
        working: Vec::new(),
        waiting: Vec::new(),
    });
    assert_eq!(ctrl.state().mark(), Mark::Looking);
    assert!(!ctrl.state().mark_shows_stop());
    assert!(work_end_effects.contains(&AgentEffect::NotifyMarkOverlay));
    assert!(work_end_effects.contains(&AgentEffect::RefreshWindows));

    let work_restart_effects = ctrl.handle_event(AgentEvent::Activity {
        working: vec!["t-watch".into()],
        waiting: Vec::new(),
    });
    assert_eq!(ctrl.state().mark(), Mark::Looking);
    assert!(ctrl.state().mark_shows_stop());
    assert!(work_restart_effects.contains(&AgentEffect::NotifyMarkOverlay));
    assert!(work_restart_effects.contains(&AgentEffect::RefreshWindows));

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
    assert_eq!(ctrl.state().mark(), Mark::Using);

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
    assert_eq!(ctrl.state().mark(), Mark::Looking);

    let end_effects = ctrl.handle_intent(AgentIntent::SharesState {
        allowances: Vec::new(),
        active_uses: Vec::new(),
        active_streams: Vec::new(),
        stopped: false,
    });
    assert_eq!(ctrl.state().mark(), Mark::Working);
    assert!(!ctrl.state().any_capture_stream_active());
    assert!(end_effects.contains(&AgentEffect::NotifyMarkOverlay));
    assert!(end_effects.contains(&AgentEffect::RefreshWindows));

    let _ = ctrl.handle_event(AgentEvent::Activity {
        working: Vec::new(),
        waiting: Vec::new(),
    });
    assert_eq!(ctrl.state().mark(), Mark::Done);
    let _ = ctrl.handle_intent(AgentIntent::DrawerOpened);
    assert_eq!(ctrl.state().mark(), Mark::Idle);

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
    assert_eq!(ctrl.state().mark(), Mark::Looking);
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
    assert_eq!(ctrl.state().mark(), Mark::Looking);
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
    assert_eq!(ctrl.state().mark(), Mark::Looking);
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
        access_source: None,
        current_turn: None,
        needs_history: false,
        suggestion: None,
        parent: None,
        side: None,
        earlier_tasks: Vec::new(),
        thread: "t-1".into(),
        title: "Work in terminal".into(),
        working: true,
        cwd: "/home/crowbar".into(),
        instance: None,
        harness_name: None,
        session_instance: None,
        pending_move: None,
        moves: Vec::new(),
        turns: vec![Turn {
            tasks: Vec::new(),
            turn: 1,
            message: "open terminal".into(),
            sender: None,
            shares: Vec::new(),
            images: Vec::new(),
            documents: Vec::new(),
            delegate: None,
            acts: Vec::new(),
            thoughts: Vec::new(),
            compactions: Vec::new(),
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
            from_task: false,
            assignment: false,
            changes: None,
            cut_message: None,
            cut_answer: None,
            failure: None,
            retry: None,
            videos: Vec::new(),
            steered: Vec::new(),
            queued: Vec::new(),
        }],
        model: None,
        effort: None,
        switches: Default::default(),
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
    assert_eq!(ctrl.state().mark(), Mark::Using);
    assert!(!ctrl.state().hands_stopped());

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
    assert!(ctrl.state().hands_stopped());
    assert_eq!(ctrl.state().use_allowances("t-1").len(), 1);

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
        ctrl.state().hands_stopped(),
        "a stale stopped:false before Fulcrum confirms the stop must not clear it"
    );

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
    assert!(ctrl.state().hands_stopped());
    assert_eq!(ctrl.state().use_allowances("t-1").len(), 1);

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
    assert!(ctrl.state().hands_stopped());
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
    assert!(!ctrl.state().hands_stopped());

    let key_stop_effects = ctrl.handle_intent(AgentIntent::StopAllFromCompositor);
    assert!(
        key_stop_effects.contains(&AgentEffect::StopAgentHands),
        "Super+Escape must emit StopAgentHands: {key_stop_effects:?}"
    );
    assert!(ctrl.state().hands_stopped());
    assert_eq!(ctrl.state().use_allowances("t-1").len(), 1);
}

#[test]
fn a_send_stopped_before_lever_frees_the_composer_and_revokes_only_its_own_grants() {
    use super::controller::{ShareScope, VisualShareTarget};
    use crate::compositor::{Client, Snapshot, Workspace};

    let editor = Client {
        agent: false,
        address: "0x2".into(),
        class: "com.crowbaros.Editor".into(),
        title: "notes.md".into(),
        workspace: Workspace { id: 1 },
        attention: false,
        fullscreen: false,
        placement: Default::default(),
        minimized: false,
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
    assert!(ctrl.state().sending());

    let effects = ctrl.handle_intent(AgentIntent::SendNotSent {
        thread: None,
        draft_key: None,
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
        !ctrl.state().sending(),
        "the composer must stop waiting for a send that never left"
    );
    assert!(ctrl.state().error().is_some_and(|e| e.contains("stopped")));
    assert!(ctrl.state().can_send(), "the person can send the message again");
    let retry = ctrl.handle_intent(AgentIntent::Enter);
    assert!(
        retry.iter().any(|e| matches!(
            e,
            AgentEffect::ResumeAndSend { grants, .. }
                if grants.iter().any(|g| g.kind == ShareKind::UseWindow
                    && g.scope == ShareScope::Once
                    && g.target.as_deref() == Some("0x2")
                    && g.thread != pending_key)
        )),
        "sending again must carry the use share picked for the unsent message: {retry:?}"
    );

    let mut ctrl = connected_controller();
    let _ = ctrl.handle_intent(AgentIntent::DrawerOpened);
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::Open("t-1".into())));
    let _ = ctrl.handle_event(AgentEvent::Resumed(super::types::ResumedThread {
        access_source: None,
        current_turn: None,
        needs_history: false,
        suggestion: None,
        parent: None,
        side: None,
        earlier_tasks: Vec::new(),
        thread: "t-1".into(),
        title: "Edit notes".into(),
        working: false,
        cwd: "/home/crowbar".into(),
        instance: None,
        harness_name: None,
        session_instance: None,
        pending_move: None,
        moves: Vec::new(),
        turns: Vec::new(),
        model: None,
        effort: None,
        switches: Default::default(),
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
        thread: Some("t-1".into()),
        draft_key: None,
        message: "Could not give the Agent its hands back: timed out".into(),
    });
    assert!(
        effects.iter().any(|e| matches!(
            e,
            AgentEffect::RevokeShare { thread, token: Some(t), .. } if thread == "t-1" && *t == token
        )),
        "the unsent one-shot grant must be revoked by its token: {effects:?}"
    );
    assert!(!ctrl.state().sending());

    assert!(ctrl.state().hands_stopped());
    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("type in editor again".into()));
    let retry = ctrl.handle_intent(AgentIntent::Enter);
    assert!(
        retry.iter().any(|e| matches!(
            e,
            AgentEffect::ResumeAndSend { grants, .. }
                if grants.iter().any(|g| g.thread == "t-1"
                    && g.kind == ShareKind::UseWindow
                    && g.target.as_deref() == Some("0x2")
                    && g.token.as_ref().is_some_and(|t| *t != token))
        )),
        "after a failed resume the next message must resume first and carry its use share: {retry:?}"
    );

    let _ = ctrl.handle_intent(AgentIntent::SendNotSent {
        thread: Some("t-1".into()),
        draft_key: None,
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
        thread: Some("t-1".into()),
        draft_key: None,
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
    assert_ne!(ctrl.state().mark(), Mark::Waiting);
    let effects = ctrl.handle_intent(AgentIntent::AsksWaiting(vec!["t-root".into()]));
    assert_eq!(ctrl.state().mark(), Mark::Waiting);
    assert!(ctrl.state().mark_shows_stop(), "a Stop is at hand while an ask waits");
    assert!(effects.iter().any(|e| matches!(e, AgentEffect::SyncMarkOverlay)));
    let _ = ctrl.handle_event(AgentEvent::Activity {
        working: Vec::new(),
        waiting: Vec::new(),
    });
    assert_eq!(ctrl.state().mark(), Mark::Waiting);
    let effects = ctrl.handle_intent(AgentIntent::AsksWaiting(Vec::new()));
    assert_ne!(ctrl.state().mark(), Mark::Waiting);
    assert!(effects.iter().any(|e| matches!(e, AgentEffect::SyncMarkOverlay)));
    assert!(ctrl.handle_intent(AgentIntent::AsksWaiting(Vec::new())).is_empty());
}

#[test]
fn a_duration_picked_from_the_bars_yolo_switch_asks_fulcrum_for_that_duration() {
    use super::controller::{RootOp, YoloDuration};
    for duration in YoloDuration::ALL {
        let mut ctrl = connected_controller();
        assert_eq!(
            ctrl.handle_intent(AgentIntent::AskYoloMode(duration)),
            vec![AgentEffect::Root(RootOp::AskYoloMode(duration))]
        );
        assert!(!ctrl.state().yolo_mode(), "only Fulcrum's word turns it on");
    }
}

#[test]
fn yolo_mode_off_turns_it_off_at_once() {
    use super::controller::RootOp;
    let mut ctrl = connected_controller();
    let _ = ctrl.handle_intent(AgentIntent::RootState {
        yolo: true,
        until: None,
        allowances: Vec::new(),
    });
    assert_eq!(
        ctrl.handle_intent(AgentIntent::YoloModeOff),
        vec![AgentEffect::Root(RootOp::YoloModeOff)]
    );
}

#[test]
fn fulcrums_root_event_with_or_without_a_deadline_keeps_yolo_mode_on() {
    let mut ctrl = connected_controller();
    let effects = ctrl.handle_intent(AgentIntent::RootState {
        yolo: true,
        until: Some(1_765_310_400),
        allowances: Vec::new(),
    });
    assert!(ctrl.state().yolo_mode());
    assert!(effects.contains(&AgentEffect::SyncMarkOverlay), "{effects:?}");

    let effects = ctrl.handle_intent(AgentIntent::RootState {
        yolo: true,
        until: None,
        allowances: Vec::new(),
    });
    assert!(!effects.is_empty(), "a deadline lifted is a change");
    assert!(ctrl.state().yolo_mode());

    let _ = ctrl.handle_intent(AgentIntent::RootState {
        yolo: false,
        until: Some(1_765_310_400),
        allowances: Vec::new(),
    });
    assert!(!ctrl.state().yolo_mode());
}

#[test]
fn fulcrums_root_event_sets_yolo_mode_and_the_allowances_the_mark_shows() {
    use super::types::RootSign;
    let mut ctrl = connected_controller();
    assert_eq!(ctrl.state().root_sign(), None);
    let effects = ctrl.handle_intent(AgentIntent::RootState {
        yolo: false,
        until: None,
        allowances: vec!["t-1".into()],
    });
    assert_eq!(ctrl.state().root_sign(), Some(RootSign::Allowance));
    assert!(effects.contains(&AgentEffect::SyncMarkOverlay), "{effects:?}");
    assert!(effects.contains(&AgentEffect::NotifyMarkOverlay), "{effects:?}");

    let _ = ctrl.handle_intent(AgentIntent::RootState {
        yolo: true,
        until: None,
        allowances: vec!["t-1".into()],
    });
    assert!(ctrl.state().yolo_mode());
    assert_eq!(ctrl.state().root_sign(), Some(RootSign::Yolo));
    assert!(
        ctrl.handle_intent(AgentIntent::RootState {
            yolo: true,
            until: None,
            allowances: vec!["t-1".into()],
        })
        .is_empty()
    );
    let _ = ctrl.handle_intent(AgentIntent::RootState {
        yolo: false,
        until: None,
        allowances: Vec::new(),
    });
    assert_eq!(ctrl.state().root_sign(), None);
}

#[test]
fn the_threads_root_allowance_control_acts_on_the_thread_in_front() {
    use super::controller::RootOp;
    use super::types::ResumedThread;
    let mut ctrl = connected_controller();
    assert!(ctrl.handle_intent(AgentIntent::SwitchRootAllowance(true)).is_empty());

    ctrl.handle_intent(AgentIntent::Action(ThreadAction::Open("t-1".into())));
    let _ = ctrl.handle_event(AgentEvent::Resumed(ResumedThread {
        access_source: None,
        current_turn: None,
        needs_history: false,
        suggestion: None,
        parent: None,
        side: None,
        earlier_tasks: Vec::new(),
        thread: "t-1".into(),
        title: "Install the tools".into(),
        cwd: "/home/person".into(),
        instance: None,
        harness_name: None,
        model: None,
        effort: None,
        switches: Default::default(),
        mode: None,
        working: false,
        session_instance: None,
        pending_move: None,
        moves: Vec::new(),
        turns: Vec::new(),
    }));
    assert!(!ctrl.state().thread_has_root_allowance());
    assert_eq!(
        ctrl.handle_intent(AgentIntent::SwitchRootAllowance(true)),
        vec![
            AgentEffect::Root(RootOp::ThreadTitle("t-1".into(), "Install the tools".into())),
            AgentEffect::Root(RootOp::AskRootAllowance("t-1".into())),
        ]
    );
    let _ = ctrl.handle_intent(AgentIntent::RootState {
        yolo: false,
        until: None,
        allowances: vec!["t-2".into()],
    });
    assert!(!ctrl.state().thread_has_root_allowance());
    let _ = ctrl.handle_intent(AgentIntent::RootState {
        yolo: false,
        until: None,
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
        ctrl.state().error(),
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
            sign_in: Default::default(),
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
    assert!(!ctrl.state().no_harness());

    let _ = ctrl.handle_event(AgentEvent::Status(StatusInfo {
        lever_version: "0.2.0".into(),
        harness_started: false,
        harnesses: Vec::new(),
        harness_ids: Vec::new(),
        sign_in: Default::default(),
        free_hosted_models: false,
        models_chosen: false,
        default_mode: None,
        new_thread: Default::default(),
        last_pick: Default::default(),
        settings_error: None,
    }));
    assert!(ctrl.state().needs_first_run_card());
    assert!(ctrl.state().no_harness());
}

#[test]
fn multi_instance_picker_fetches_each_enabled_instance_and_sends_chosen_instance() {
    use crowbar_protocol::lever::{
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
        copy_retention: Default::default(),
        project_delegation: vec![],
        delegation: Default::default(),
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
                    background_compaction: None,
                    prompt_suggestions: true,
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
                    background_compaction: None,
                    prompt_suggestions: true,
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
                    background_compaction: None,
                    prompt_suggestions: true,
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
            scope: ctrl.state().catalog_scope(),
            instance: Some("acp-1".into()),
            refresh: false,
        })),
        "{inst_effects:?}"
    );
    assert!(
        !inst_effects.contains(&AgentEffect::SendLeverCommand(AgentCommand::FetchModes {
            scope: ctrl.state().catalog_scope(),
            instance: Some("claude-off".into()),
            refresh: false,
        })),
        "disabled instance must not be queried: {inst_effects:?}"
    );

    let _ = ctrl.handle_intent(AgentIntent::Pick(crate::agent::slash::Run::PickInstanceModel {
        instance: "acp-1".into(),
        model: "local/coder".into(),
    }));
    assert_eq!(ctrl.state().pending_instance(), Some("acp-1"));
    assert_eq!(ctrl.state().pending_model(), Some("local/coder"));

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

    let free_effects = ctrl.handle_intent(AgentIntent::ModelPickerFreeModels {
        instance: "acp-1".into(),
        enabled: false,
    });
    assert!(!has_command(&free_effects, |cmd| matches!(
        cmd,
        AgentCommand::SetFreeModels { .. }
    )));
}

#[test]
fn pending_instance_does_not_leak_to_later_threads_after_send_or_new_thread() {
    use crowbar_protocol::lever::{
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
            background_compaction: None,
            prompt_suggestions: true,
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
        copy_retention: Default::default(),
        project_delegation: vec![],
        delegation: Default::default(),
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

    let _ = ctrl.handle_intent(AgentIntent::Pick(crate::agent::slash::Run::PickInstanceModel {
        instance: "work".into(),
        model: "work/model".into(),
    }));
    assert_eq!(ctrl.state().pending_instance(), Some("work"));
    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("first".into()));
    let _ = ctrl.handle_intent(AgentIntent::Enter);
    let _ = ctrl.handle_event(AgentEvent::Sent {
        thread: "t-1".into(),
        turn: 1,
    });
    assert_eq!(ctrl.state().thread_instance(), Some("work"));
    assert_eq!(ctrl.state().pending_instance(), None);

    let _ = ctrl.handle_event(AgentEvent::Done {
        thread: "t-1".into(),
        turn: 1,
    });
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::New));
    assert_eq!(ctrl.state().pending_instance(), None);
    assert_eq!(ctrl.state().active_instance(), Some("opencode"));
}

#[test]
fn instances_update_invalidates_cached_offers_when_models_config_changes() {
    use crowbar_protocol::lever::{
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
            background_compaction: None,
            prompt_suggestions: true,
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
        copy_retention: Default::default(),
        project_delegation: vec![],
        delegation: Default::default(),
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
            auto_unavailable: false,
            id: "second/a".into(),
            name: "A".into(),
            provider: Some("second".into()),
            provider_name: None,
            starred: false,
            added: false,
            switches: Default::default(),
        }],
        access_source: None,
        requires_mode: false,
        modes: vec![],
        default_model: None,
        free_hosted_models: true,
        supported: true,
        steering: false,
    }));
    assert!(ctrl.state().has_instance_offer("second"));

    let effects = ctrl.handle_event(AgentEvent::Instances(InstancesSnapshot {
        copy_retention: Default::default(),
        project_delegation: vec![],
        delegation: Default::default(),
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
    assert!(!ctrl.state().has_instance_offer("second"));
    assert!(
        effects.contains(&AgentEffect::SendLeverCommand(AgentCommand::FetchModes {
            scope: ctrl.state().catalog_scope(),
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
            sign_in: Default::default(),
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

    let ready = ctrl.handle_event(AgentEvent::Status(StatusInfo {
        lever_version: "0.2.0".into(),
        harness_started: true,
        harnesses: vec!["OpenCode".into()],
        harness_ids: vec!["opencode".into()],
        sign_in: Default::default(),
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

    let effects = ctrl.handle_intent(AgentIntent::Pick(crate::agent::slash::Run::Settings));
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
fn an_empty_offer_cannot_switch_on_free_models_for_another_harness() {
    use crate::agent::slash::{self, Resolve, Run};
    use crowbar_protocol::lever::{InstancesSnapshot, NewThreadStart};

    for kind in ["antigravity", "acp"] {
        let mut ctrl = connected_controller();
        let _ = ctrl.handle_event(AgentEvent::Instances(InstancesSnapshot {
            instances: vec![
                crate::agent::tests::harness_instance("other", "opencode", "Other"),
                crate::agent::tests::harness_instance("work", kind, "Work"),
            ],
            new_thread: NewThreadStart {
                instance: Some("work".into()),
                ..Default::default()
            },
            ..Default::default()
        }));
        let _ = ctrl.handle_event(AgentEvent::Offer(Offer {
            instance: Some("work".into()),
            models: vec![],
            default_model: None,
            free_hosted_models: false,
            ..sample_offer()
        }));
        assert_eq!(ctrl.state().active_instance(), Some("work"));
        assert_eq!(ctrl.state().offer_models("work"), Some([].as_slice()));
        assert!(ctrl.state().active_free_models_instance().is_none(), "{kind}");
        let shown = ctrl.state().picker_instance(Some("work")).unwrap();
        assert!(ctrl.state().free_models_instance(&shown.config.id).is_none());
        for draft in ["/model ", "/model work:", "/model work"] {
            assert_eq!(
                slash::menu(draft, ctrl.state(), None).unwrap().free_models_instance,
                None
            );
        }
        let commands = slash::menu("/", ctrl.state(), None).unwrap();
        assert!(!commands.items.iter().any(|i| i.label == "/free-models"));
        let offers_sign_in = kind == "antigravity";
        assert_eq!(commands.items.iter().any(|i| i.label == "/sign-in"), offers_sign_in);
        assert_eq!(
            matches!(slash::resolve("/sign-in", ctrl.state()), Resolve::Run(Run::SignIn)),
            offers_sign_in
        );
        let sign_in = ctrl.handle_intent(AgentIntent::Action(ThreadAction::SignIn(None)));
        assert_eq!(
            sign_in.contains(&AgentEffect::LaunchSignIn(Some("work".into()))),
            offers_sign_in
        );
        assert!(!sign_in.contains(&AgentEffect::LaunchSignIn(None)));
        for intent in [
            AgentIntent::ModelPickerFreeModels {
                instance: "work".into(),
                enabled: true,
            },
            AgentIntent::Pick(Run::SetFreeModels {
                instance: "work".into(),
                enabled: true,
            }),
        ] {
            let effects = ctrl.handle_intent(intent);
            assert!(
                !has_command(&effects, |cmd| matches!(cmd, AgentCommand::SetFreeModels { .. })),
                "{effects:?}"
            );
        }
        assert!(matches!(
            slash::resolve("/free-models on", ctrl.state()),
            Resolve::Refuse(_)
        ));
    }
}

#[test]
fn two_opencode_instances_keep_free_models_switch_display_and_target_aligned() {
    use crate::agent::slash::{self, Run};
    use crate::agent::tests::harness_instance;
    use crowbar_protocol::lever::{InstancesSnapshot, NewThreadStart};

    let mut a = harness_instance("oc-a", "opencode", "A");
    a.config.free_hosted_models = true;
    let b = harness_instance("oc-b", "opencode", "B");
    let mut ctrl = connected_controller();
    let _ = ctrl.handle_intent(AgentIntent::DrawerOpened);
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::New));
    let _ = ctrl.handle_event(AgentEvent::Instances(InstancesSnapshot {
        copy_retention: Default::default(),
        project_delegation: vec![],
        delegation: Default::default(),
        instances: vec![a.clone(), b.clone()],
        new_thread: NewThreadStart {
            instance: Some("oc-b".into()),
            ..Default::default()
        },
        last_pick: Default::default(),
        settings_path: None,
        settings_error: None,
        titles: Default::default(),
    }));

    let chosen = &ctrl.state().active_free_models_instance().unwrap().config;
    assert_eq!(chosen.id, "oc-b");
    assert!(!chosen.free_hosted_models);
    let effects = ctrl.handle_intent(AgentIntent::ModelPickerFreeModels {
        instance: chosen.id.clone(),
        enabled: true,
    });
    assert!(
        effects.contains(&AgentEffect::SendLeverCommand(AgentCommand::SetFreeModels {
            enabled: true,
            instance: "oc-b".into(),
        })),
        "{effects:?}"
    );

    let menu = slash::menu("/model oc-a:", ctrl.state(), None).unwrap();
    assert_eq!(menu.free_models_instance.as_deref(), Some("oc-a"));
    assert!(
        slash::menu("/model ", ctrl.state(), None)
            .unwrap()
            .free_models_instance
            .is_none()
    );
    let shown = ctrl.state().picker_instance(Some("oc-a")).unwrap();
    let browsed = &ctrl.state().free_models_instance(&shown.config.id).unwrap().config;
    let toggle = Run::SetFreeModels {
        instance: browsed.id.clone(),
        enabled: !browsed.free_hosted_models,
    };
    let effects = ctrl.handle_intent(AgentIntent::Pick(toggle.clone()));
    assert!(
        effects.contains(&AgentEffect::SendLeverCommand(AgentCommand::SetFreeModels {
            enabled: false,
            instance: "oc-a".into(),
        }))
    );
    assert_eq!(ctrl.state().active_instance(), Some("oc-b"));

    a.config.enabled = false;
    for instances in [vec![a, b.clone()], vec![b]] {
        let _ = ctrl.handle_event(AgentEvent::Instances(InstancesSnapshot {
            instances,
            ..Default::default()
        }));
        let stale = ctrl.handle_intent(AgentIntent::Pick(toggle.clone()));
        assert!(!has_command(&stale, |cmd| matches!(
            cmd,
            AgentCommand::SetFreeModels { .. }
        )));
    }
}

#[test]
fn empty_offer_on_unready_instance_does_not_block_when_another_instance_is_ready() {
    use crowbar_protocol::lever::{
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
            sign_in: Default::default(),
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
        copy_retention: Default::default(),
        project_delegation: vec![],
        delegation: Default::default(),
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
                    background_compaction: None,
                    prompt_suggestions: true,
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
                    background_compaction: None,
                    prompt_suggestions: true,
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

    let _ = ctrl.handle_event(AgentEvent::Offer(Offer {
        instance: Some("opencode".into()),
        models: Vec::new(),
        access_source: None,
        requires_mode: false,
        modes: Vec::new(),
        default_model: None,
        free_hosted_models: false,
        supported: true,
        steering: false,
    }));
    assert!(ctrl.state().models_chosen());
    assert!(!ctrl.state().needs_first_run_card());
}

#[test]
fn live_instances_broadcast_dismisses_first_run_card_and_focuses_composer() {
    use crowbar_protocol::lever::{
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
            sign_in: Default::default(),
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
    assert!(ctrl.state().list_view());

    let effects = ctrl.handle_event(AgentEvent::Instances(InstancesSnapshot {
        copy_retention: Default::default(),
        project_delegation: vec![],
        delegation: Default::default(),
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
                background_compaction: None,
                prompt_suggestions: true,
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
    assert!(ctrl.state().models_chosen());
    assert!(!ctrl.state().needs_first_run_card());
    assert!(!ctrl.state().list_view());
    assert!(
        effects.contains(&AgentEffect::Focus(FocusTarget::Composer)),
        "{effects:?}"
    );

    let _ = ctrl.handle_event(AgentEvent::Instances(InstancesSnapshot {
        copy_retention: Default::default(),
        project_delegation: vec![],
        delegation: Default::default(),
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
                background_compaction: None,
                prompt_suggestions: true,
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
    assert!(!ctrl.state().models_chosen());
    assert!(ctrl.state().needs_first_run_card());
}

#[test]
fn disabling_pending_instance_and_pinning_another_harness_do_not_leak_model_or_effort() {
    use crowbar_protocol::lever::{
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
            background_compaction: None,
            prompt_suggestions: true,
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
        copy_retention: Default::default(),
        project_delegation: vec![],
        delegation: Default::default(),
        instances: vec![make_inst("a", true), make_inst("b", true)],
        new_thread: NewThreadStart {
            remembered_modes: Default::default(),
            instance: Some("a".into()),
            model: None,
            effort: None,
            switches: Default::default(),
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
    assert_eq!(ctrl.state().last_model(), None);
    assert_eq!(ctrl.state().last_effort(), None);

    let _ = ctrl.handle_intent(AgentIntent::Pick(crate::agent::slash::Run::PickInstanceModel {
        instance: "b".into(),
        model: "shared/model".into(),
    }));
    let _ = ctrl.handle_intent(AgentIntent::Pick(crate::agent::slash::Run::PickEffort("high".into())));
    assert_eq!(ctrl.state().pending_instance(), Some("b"));
    assert_eq!(ctrl.state().pending_model(), Some("shared/model"));
    assert_eq!(ctrl.state().pending_effort(), Some("high"));

    let _ = ctrl.handle_event(AgentEvent::Instances(InstancesSnapshot {
        copy_retention: Default::default(),
        project_delegation: vec![],
        delegation: Default::default(),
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
    assert_eq!(ctrl.state().pending_instance(), None);
    assert_eq!(ctrl.state().pending_model(), None);
    assert_eq!(ctrl.state().pending_effort(), None);
}

#[test]
fn switching_instances_with_same_model_id_refetches_efforts() {
    use crowbar_protocol::lever::{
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
            background_compaction: None,
            prompt_suggestions: true,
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
        copy_retention: Default::default(),
        project_delegation: vec![],
        delegation: Default::default(),
        instances: vec![make_inst("a"), make_inst("b")],
        new_thread: Default::default(),
        last_pick: Default::default(),
        settings_path: None,
        settings_error: None,
        titles: Default::default(),
    }));
    let _ = ctrl.handle_intent(AgentIntent::Pick(crate::agent::slash::Run::PickInstanceModel {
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
    assert!(ctrl.state().has_efforts_for("shared/model"));

    let effects = ctrl.handle_intent(AgentIntent::Pick(crate::agent::slash::Run::PickInstanceModel {
        instance: "b".into(),
        model: "shared/model".into(),
    }));
    assert!(!ctrl.state().has_efforts_for("shared/model"));
    assert!(
        effects.contains(&AgentEffect::SendLeverCommand(AgentCommand::FetchEfforts {
            scope: ctrl.state().catalog_scope(),
            instance: Some("b".into()),
            model: "shared/model".into(),
        })),
        "{effects:?}"
    );
}

#[test]
fn disabling_pinned_harness_clears_its_pinned_model_and_launch_edits_evict_offers() {
    use crowbar_protocol::lever::{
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
            background_compaction: None,
            prompt_suggestions: true,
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

    let _ = ctrl.handle_event(AgentEvent::Instances(InstancesSnapshot {
        copy_retention: Default::default(),
        project_delegation: vec![],
        delegation: Default::default(),
        instances: vec![make_inst("a", true, vec![]), make_inst("b", true, vec![])],
        new_thread: NewThreadStart {
            remembered_modes: Default::default(),
            instance: Some("a".into()),
            model: Some("a/pinned".into()),
            effort: Some("high".into()),
            switches: Default::default(),
            mode: None,
        },
        last_pick: Default::default(),
        settings_path: None,
        settings_error: None,
        titles: Default::default(),
    }));
    assert_eq!(ctrl.state().last_model(), Some("a/pinned"));

    let _ = ctrl.handle_event(AgentEvent::Instances(InstancesSnapshot {
        copy_retention: Default::default(),
        project_delegation: vec![],
        delegation: Default::default(),
        instances: vec![make_inst("a", false, vec![]), make_inst("b", true, vec![])],
        new_thread: NewThreadStart {
            remembered_modes: Default::default(),
            instance: Some("a".into()),
            model: Some("a/pinned".into()),
            effort: Some("high".into()),
            switches: Default::default(),
            mode: None,
        },
        last_pick: Default::default(),
        settings_path: None,
        settings_error: None,
        titles: Default::default(),
    }));
    assert_eq!(ctrl.state().active_instance(), Some("b"));
    assert_eq!(ctrl.state().last_model(), None);
    assert_eq!(ctrl.state().last_effort(), None);

    let _ = ctrl.handle_event(AgentEvent::Offer(Offer {
        instance: Some("b".into()),
        models: vec![ModelInfo {
            auto_unavailable: false,
            id: "b/old".into(),
            name: "Old".into(),
            provider: Some("b".into()),
            provider_name: None,
            starred: false,
            added: false,
            switches: Default::default(),
        }],
        access_source: None,
        requires_mode: false,
        modes: vec![],
        default_model: None,
        free_hosted_models: false,
        supported: true,
        steering: false,
    }));
    assert!(ctrl.state().has_instance_offer("b"));

    let _ = ctrl.handle_event(AgentEvent::Instances(InstancesSnapshot {
        copy_retention: Default::default(),
        project_delegation: vec![],
        delegation: Default::default(),
        instances: vec![make_inst("a", false, vec![]), make_inst("b", true, vec!["--new"])],
        new_thread: Default::default(),
        last_pick: Default::default(),
        settings_path: None,
        settings_error: None,
        titles: Default::default(),
    }));
    assert!(!ctrl.state().has_instance_offer("b"));
    assert!(!ctrl.state().offer_known());
}

#[test]
fn answering_structured_question_emits_answer_question_command() {
    use super::types::{Request, RequestAnswer, RequestQuestion, RequestQuestionOption, RequestState, ResumedThread};
    use std::collections::BTreeMap;

    let mut ctrl = connected_controller();
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::Open("t-q".into())));
    let _ = ctrl.handle_event(AgentEvent::Resumed(ResumedThread {
        access_source: None,
        current_turn: None,
        needs_history: false,
        suggestion: None,
        parent: None,
        side: None,
        earlier_tasks: Vec::new(),
        thread: "t-q".into(),
        title: "Question".into(),
        cwd: "/home/person".into(),
        instance: None,
        harness_name: None,
        model: None,
        effort: None,
        switches: Default::default(),
        mode: None,
        working: true,
        session_instance: None,
        pending_move: None,
        moves: Vec::new(),
        turns: vec![Turn {
            tasks: Vec::new(),
            turn: 1,
            message: "choose".into(),
            sender: None,
            shares: Vec::new(),
            images: Vec::new(),
            documents: Vec::new(),
            delegate: None,
            answer: String::new(),
            acts: Vec::new(),
            thoughts: Vec::new(),
            compactions: Vec::new(),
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
            from_task: false,
            assignment: false,
            changes: None,
            cut_message: None,
            cut_answer: None,
            failure: None,
            retry: None,
            videos: Vec::new(),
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
            secret: None,
            choice: None,
            note: None,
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
                answer: None,
            }],
            state: RequestState::Waiting,
            answer: None,
            sending: None,
        },
    });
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
        access_source: None,
        current_turn: None,
        needs_history: false,
        suggestion: None,
        parent: None,
        side: None,
        earlier_tasks: Vec::new(),
        thread: "t-qa".into(),
        title: "Q&A flow".into(),
        cwd: "/home/person".into(),
        instance: None,
        harness_name: None,
        model: None,
        effort: None,
        switches: Default::default(),
        mode: None,
        working: true,
        session_instance: None,
        pending_move: None,
        moves: Vec::new(),
        turns: vec![Turn {
            tasks: Vec::new(),
            turn: 1,
            message: "help".into(),
            sender: None,
            shares: Vec::new(),
            images: Vec::new(),
            documents: Vec::new(),
            delegate: None,
            answer: String::new(),
            acts: Vec::new(),
            thoughts: Vec::new(),
            compactions: Vec::new(),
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
            from_task: false,
            assignment: false,
            changes: None,
            cut_message: None,
            cut_answer: None,
            failure: None,
            retry: None,
            videos: Vec::new(),
        }],
    }));
    let _ = ctrl.handle_intent(AgentIntent::DrawerOpened);
    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("finish refactor later".into()));
    assert_eq!(ctrl.current_draft(), "finish refactor later");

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
            secret: None,
            choice: None,
            note: None,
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
                    answer: None,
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
                    answer: None,
                },
            ],
            state: RequestState::Waiting,
            answer: None,
            sending: None,
        },
    });
    assert!(!effects.iter().any(|e| matches!(e, AgentEffect::SetComposerText(_))));
    assert_eq!(ctrl.current_draft(), "finish refactor later");
    assert!(ctrl.pending_ask().unwrap().collapsed);
    let effects = ctrl.handle_intent(AgentIntent::AskToggleCollapsed);
    assert!(effects.contains(&AgentEffect::SetComposerText(String::new())));
    assert!(effects.contains(&AgentEffect::SetComposerPlaceholder("Type your own answer".into())));
    assert_eq!(ctrl.current_draft(), "");
    assert_eq!(ctrl.draft_for("t-qa"), Some("finish refactor later"));
    let snap = ctrl.render_snapshot();
    let pq = snap.pending_question.expect("active question");
    assert_eq!(pq.question_index, 0);
    assert_eq!(pq.question_count, 2);
    assert!(!pq.can_advance);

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
            secret: None,
            choice: None,
            note: None,
            questions: vec![],
            state: RequestState::Answered,
            answer: Some("PostgreSQL".into()),
            sending: None,
        },
    });
    assert!(done_effects.contains(&AgentEffect::SetComposerText("finish refactor later".into())));
    assert_eq!(ctrl.state().current_turn(), Some(1));
    assert!(done_effects.contains(&AgentEffect::SetComposerPlaceholder("Write a follow-up".into())));
    assert!(ctrl.render_snapshot().pending_question.is_none());
    assert_eq!(ctrl.current_draft(), "finish refactor later");
}

#[test]
fn a_follow_up_hint_tracks_the_current_turn_and_its_delivery_options() {
    use super::types::{Queued, QueuedState};
    let mut ctrl = connected_controller();
    ctrl.handle_intent(AgentIntent::DrawerOpened);
    ctrl.handle_intent(AgentIntent::Action(ThreadAction::New));
    ctrl.handle_intent(AgentIntent::DraftChanged("Check the list".into()));
    ctrl.handle_intent(AgentIntent::Enter);
    let thread = || "notes".to_owned();
    let queued = |state| AgentEvent::Queued {
        thread: thread(),
        turn: 1,
        queued: Queued {
            id: "second".into(),
            text: "Add an index".into(),
            sender: None,
            state,
            images: vec![],
            documents: vec![],
            delegate: None,
        },
    };
    let offer = |steering| {
        AgentEvent::Offer(Offer {
            steering,
            ..sample_offer()
        })
    };
    let follow = "Write a follow-up";
    let later = "Queue a follow-up";
    let sent = ctrl.handle_event(AgentEvent::Sent {
        thread: thread(),
        turn: 1,
    });
    assert!(sent.contains(&AgentEffect::SetComposerPlaceholder(follow.into())));
    ctrl.handle_event(AgentEvent::Message {
        thread: thread(),
        turn: 1,
        text: "Check the list".into(),
        origin: None,
        images: vec![],
        documents: vec![],
        delegate: None,
        sender: None,
    });
    for (event, hint) in [
        (offer(false), later),
        (offer(true), follow),
        (queued(QueuedState::Queued), later),
        (queued(QueuedState::Removed), follow),
        (queued(QueuedState::Queued), later),
        (queued(QueuedState::Confirming), follow),
        (queued(QueuedState::Queued), later),
    ] {
        let effects = ctrl.handle_event(event);
        assert_eq!(ctrl.composer_placeholder(), hint);
        assert!(
            effects.contains(&AgentEffect::SetComposerPlaceholder(hint.into())),
            "{effects:?}"
        );
        assert!(ctrl.current_draft().is_empty());
    }
    ctrl.handle_event(AgentEvent::Done {
        thread: thread(),
        turn: 1,
    });
    assert_eq!(ctrl.composer_placeholder(), later);
    let removed = ctrl.handle_event(queued(QueuedState::Removed));
    assert!(removed.contains(&AgentEffect::SetComposerPlaceholder(
        "Ask the Agent. / for commands".into()
    )));
    assert_eq!(ctrl.composer_placeholder(), "Ask the Agent. / for commands");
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
        access_source: None,
        current_turn: None,
        needs_history: false,
        suggestion: None,
        parent: None,
        side: None,
        earlier_tasks: Vec::new(),
        thread: "t-asks".into(),
        title: "Asks".into(),
        cwd: "/home/person".into(),
        instance: None,
        harness_name: None,
        model: None,
        effort: None,
        switches: Default::default(),
        mode: None,
        working: true,
        session_instance: None,
        pending_move: None,
        moves: Vec::new(),
        turns: vec![Turn {
            tasks: Vec::new(),
            turn: 1,
            message: "check".into(),
            sender: None,
            shares: Vec::new(),
            images: Vec::new(),
            documents: Vec::new(),
            delegate: None,
            answer: String::new(),
            acts: Vec::new(),
            thoughts: Vec::new(),
            compactions: Vec::new(),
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
            from_task: false,
            assignment: false,
            changes: None,
            cut_message: None,
            cut_answer: None,
            failure: None,
            retry: None,
            videos: Vec::new(),
        }],
    }));
    let _ = ctrl.handle_intent(AgentIntent::DrawerOpened);
    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("keep my draft".into()));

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
            secret: None,
            choice: None,
            note: None,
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
    assert_eq!(ctrl.composer_placeholder(), "Write a follow-up");
    let snap = ctrl.render_snapshot();
    assert!(snap.pending_question.is_none());
    let ask = snap.pending_ask.expect("docked permission ask");
    assert_eq!(ask.link.request, "r-cmd");
    assert_eq!(ask.pending_count, 1);
    assert!(!ask.collapsed);
    assert!(matches!(ask.kind, PendingAskKind::Request { .. }));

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
            hears: None,
            desktop_sound: false,
            state: RequestState::Waiting,
            answer: None,
            sending: None,
            error: None,
        },
    });
    let ask = ctrl.render_snapshot().pending_ask.unwrap();
    assert_eq!(ask.link.request, "r-cmd");
    assert_eq!(ask.pending_count, 2);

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
            secret: None,
            choice: None,
            note: None,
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
                answer: None,
            }],
            state: RequestState::Waiting,
            answer: None,
            sending: None,
        },
    });
    assert!(!q_effects.iter().any(|e| matches!(e, AgentEffect::SetComposerText(_))));
    assert!(ctrl.render_snapshot().pending_question.is_none());
    assert_eq!(ctrl.render_snapshot().pending_ask.unwrap().pending_count, 3);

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
            secret: None,
            choice: None,
            note: None,
            questions: Vec::new(),
            state: RequestState::Answered,
            answer: Some("once".into()),
            sending: None,
        },
    });
    let preview = ctrl.render_snapshot().pending_ask.expect("question promoted");
    assert_eq!(ctrl.current_draft(), "keep my draft");
    assert_eq!(preview.pending_count, 2);
    assert!(preview.collapsed && matches!(preview.kind, PendingAskKind::QuestionPrompt { .. }));
    ctrl.handle_intent(AgentIntent::AskToggleCollapsed);
    let ask_q = ctrl.render_snapshot().pending_ask.expect("question opened");
    assert_eq!(ask_q.link.request, "r-q");
    assert!(!ask_q.link.share);
    assert!(!ask_q.collapsed);
    assert_eq!(ask_q.pending_count, 2);
    assert!(matches!(ask_q.kind, PendingAskKind::Question(_)));
    assert!(ctrl.render_snapshot().pending_question.is_some());
    assert_eq!(ctrl.current_draft(), "");
    assert_eq!(ctrl.draft_for("t-asks"), Some("keep my draft"));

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
            secret: None,
            choice: None,
            note: None,
            questions: Vec::new(),
            state: RequestState::Answered,
            answer: Some("no".into()),
            sending: None,
        },
    });
    assert_eq!(ctrl.current_draft(), "keep my draft");
    let ask_sh = ctrl.render_snapshot().pending_ask.expect("share ask promoted");
    assert_eq!(ask_sh.link.request, "sh-win");
    assert!(ask_sh.link.share);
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
        secret: None,
        choice: None,
        note: None,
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
            answer: None,
        }],
        state: RequestState::Waiting,
        answer: None,
        sending: None,
    };

    let open_thread = |ctrl: &mut AgentController, tid: &str| {
        let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::Open(tid.into())));
        let _ = ctrl.handle_event(AgentEvent::Resumed(ResumedThread {
            access_source: None,
            current_turn: None,
            needs_history: false,
            suggestion: None,
            parent: None,
            side: None,
            earlier_tasks: Vec::new(),
            thread: tid.into(),
            title: "Q&A empty draft".into(),
            cwd: "/home/person".into(),
            instance: None,
            harness_name: None,
            model: None,
            effort: None,
            switches: Default::default(),
            mode: None,
            working: true,
            session_instance: None,
            pending_move: None,
            moves: Vec::new(),
            turns: vec![Turn {
                tasks: Vec::new(),
                turn: 1,
                message: "ask".into(),
                sender: None,
                shares: Vec::new(),
                images: Vec::new(),
                documents: Vec::new(),
                delegate: None,
                answer: String::new(),
                acts: Vec::new(),
                thoughts: Vec::new(),
                compactions: Vec::new(),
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
                from_task: false,
                assignment: false,
                changes: None,
                cut_message: None,
                cut_answer: None,
                failure: None,
                retry: None,
                videos: Vec::new(),
            }],
        }));
        let _ = ctrl.handle_intent(AgentIntent::DrawerOpened);
    };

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
        secret: None,
        choice: None,
        note: None,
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
                answer: None,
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
                answer: None,
            },
        ],
        state: RequestState::Waiting,
        answer: None,
        sending: None,
    };
    let resumed_thread = ResumedThread {
        access_source: None,
        current_turn: None,
        needs_history: false,
        suggestion: None,
        parent: None,
        side: None,
        earlier_tasks: Vec::new(),
        thread: "t-prog".into(),
        title: "Progress".into(),
        cwd: "/home/person".into(),
        instance: None,
        harness_name: None,
        model: None,
        effort: None,
        switches: Default::default(),
        mode: None,
        working: true,
        session_instance: None,
        pending_move: None,
        moves: Vec::new(),
        turns: vec![Turn {
            tasks: Vec::new(),
            turn: 1,
            message: "go".into(),
            sender: None,
            shares: Vec::new(),
            images: Vec::new(),
            documents: Vec::new(),
            delegate: None,
            answer: String::new(),
            acts: Vec::new(),
            thoughts: Vec::new(),
            compactions: Vec::new(),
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
            from_task: false,
            assignment: false,
            changes: None,
            cut_message: None,
            cut_answer: None,
            failure: None,
            retry: None,
            videos: Vec::new(),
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

    let _ = ctrl.handle_intent(AgentIntent::DrawerClosed);
    let reopen_effects = ctrl.handle_intent(AgentIntent::DrawerOpened);
    let pq = ctrl.pending_question().expect("restored after reopen");
    assert_eq!(pq.question_index, 1);
    assert_eq!(pq.custom_answer, "halfway");
    assert!(reopen_effects.contains(&AgentEffect::SetComposerText("halfway".into())));

    let _ = ctrl.handle_intent(AgentIntent::QuestionPrevious {
        request: "r-prog".into(),
    });
    let pq0 = ctrl.pending_question().unwrap();
    assert_eq!(pq0.question_index, 0);
    assert_eq!(pq0.selected_options, vec!["Opt A"]);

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
        conversation: false,
        result_on_hold: false,
        decisions: Vec::new(),
        finished: false,
        copy: None,
        side: None,
        order: None,
        last_reply: None,
        fork: None,
        project: None,
        project_choices: Vec::new(),
        parent: None,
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
        pending: Vec::new(),
        queued: false,
        subagents: 0,
        archived: false,
        moved_away: false,
        unread: false,
        titling: false,
        closing: None,
    }
}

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
        access_source: None,
        current_turn: None,
        needs_history: false,
        suggestion: None,
        parent: None,
        side: None,
        earlier_tasks: Vec::new(),
        thread: "t-1".into(),
        title: "First".into(),
        cwd: "/home/person/Code/site".into(),
        instance: None,
        harness_name: None,
        model: None,
        effort: None,
        switches: Default::default(),
        mode: None,
        working: false,
        session_instance: None,
        pending_move: None,
        moves: Vec::new(),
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

    let effects = act(&mut ctrl, rename("  A better\n name "));
    assert!(has_command(&effects, |cmd| matches!(
        cmd,
        AgentCommand::Rename { thread, title } if thread == "t-2" && title == "A better name"
    )));
    assert_eq!(ctrl.state().thread(), Some("t-1"), "the thread in front stays");

    let effects = act(&mut ctrl, rename(" Second "));
    assert!(!has_command(&effects, |cmd| matches!(cmd, AgentCommand::Rename { .. })));
    assert_eq!(ctrl.state().error(), None);

    let effects = act(&mut ctrl, rename("   "));
    assert!(!has_command(&effects, |cmd| matches!(cmd, AgentCommand::Rename { .. })));
    assert_eq!(ctrl.state().error(), Some("A thread's title cannot be empty."));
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
    let effects = act(&mut ctrl, copy("t-2", CopyWhat::Id));
    assert!(effects.contains(&AgentEffect::Copy("t-2".into())), "{effects:?}");
    let effects = act(&mut ctrl, copy("t-1", CopyWhat::Path));
    assert!(
        effects.contains(&AgentEffect::Copy("/home/person/Code/site".into())),
        "{effects:?}"
    );
    let effects = act(&mut ctrl, copy("t-2", CopyWhat::Path));
    assert!(
        !effects.iter().any(|e| matches!(e, AgentEffect::Copy(_))),
        "{effects:?}"
    );
    assert_eq!(ctrl.state().error(), Some("This thread has no folder to copy."));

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
    assert!(!ctrl.state().loading(), "the thread in front waits on nothing");
    assert_eq!(ctrl.state().thread(), Some("t-1"));

    let effects = act(&mut ctrl, ThreadAction::AskDeleteThread("t-2".into()));
    assert!(!has_command(&effects, |cmd| matches!(
        cmd,
        AgentCommand::Lifecycle { .. }
    )));
    assert!(ctrl.confirm_delete());
    assert_eq!(ctrl.render_snapshot().delete_target.as_deref(), Some("t-2"));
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
    assert_eq!(ctrl.state().thread(), Some("t-1"));
    let _ = ctrl.handle_event(AgentEvent::Lifecycle {
        thread: "t-2".into(),
        deleted: true,
        warning: None,
        announced: false,
    });
    assert_eq!(
        ctrl.state().thread(),
        Some("t-1"),
        "the thread in front is still in front"
    );
    assert!(ctrl.state().threads().iter().all(|t| t.thread != "t-2"));

    let _ = act(&mut ctrl, ThreadAction::AskDeleteThread("t-1".into()));
    assert_eq!(ctrl.render_snapshot().delete_target, None);
    let effects = act(&mut ctrl, ThreadAction::Delete);
    assert!(has_command(&effects, |cmd| matches!(
        cmd,
        AgentCommand::Lifecycle { thread, delete: true } if thread == "t-1"
    )));
    assert!(ctrl.state().loading());
}

fn controller_with_a_draft_behind() -> AgentController {
    use super::types::ResumedThread;

    let mut ctrl = controller_with_two_threads();
    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("keep me".into()));
    let _ = act(&mut ctrl, ThreadAction::Open("t-2".into()));
    let _ = ctrl.handle_event(AgentEvent::Resumed(ResumedThread {
        access_source: None,
        current_turn: None,
        needs_history: false,
        suggestion: None,
        parent: None,
        side: None,
        earlier_tasks: Vec::new(),
        thread: "t-2".into(),
        title: "Second".into(),
        cwd: String::new(),
        instance: None,
        harness_name: None,
        model: None,
        effort: None,
        switches: Default::default(),
        mode: None,
        working: false,
        session_instance: None,
        pending_move: None,
        moves: Vec::new(),
        turns: Vec::new(),
    }));
    assert_eq!(ctrl.draft_for("t-1"), Some("keep me"));
    assert_eq!(ctrl.state().thread(), Some("t-2"));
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
        assert_eq!(ctrl.draft_for("t-1"), Some("keep me"), "delete={delete}");
        assert!(!revokes_all_of(&effects, "t-1"), "delete={delete}: {effects:?}");

        let effects = ctrl.handle_event(AgentEvent::EndRefused {
            thread: "t-1".into(),
            code: code.into(),
            message: message.into(),
        });
        assert_eq!(ctrl.draft_for("t-1"), Some("keep me"), "delete={delete}");
        assert!(!revokes_all_of(&effects, "t-1"), "delete={delete}: {effects:?}");
        assert_eq!(ctrl.state().error(), Some(message));
        assert_eq!(ctrl.state().thread(), Some("t-2"));
    }
}

#[test]
fn archive_keeps_the_draft_delete_drops_it_and_both_revoke_the_share() {
    let mut ctrl = controller_with_a_draft_behind();
    let _ = act(&mut ctrl, ThreadAction::ArchiveThread("t-1".into()));
    let effects = ctrl.handle_event(AgentEvent::Lifecycle {
        thread: "t-1".into(),
        deleted: false,
        warning: None,
        announced: false,
    });
    assert_eq!(ctrl.draft_for("t-1"), Some("keep me"));
    assert!(revokes_all_of(&effects, "t-1"), "{effects:?}");
    assert_eq!(ctrl.state().thread(), Some("t-2"));

    let mut ctrl = controller_with_a_draft_behind();
    let effects = ctrl.handle_event(AgentEvent::Lifecycle {
        thread: "t-1".into(),
        deleted: true,
        warning: None,
        announced: false,
    });
    assert_eq!(ctrl.draft_for("t-1"), None);
    assert!(revokes_all_of(&effects, "t-1"), "{effects:?}");
}

#[test]
fn archive_restore_from_either_wire_path_changes_visibility_without_reopening_or_revoking_again() {
    use crowbar_protocol::lever::{Event, Reply};
    for announced in [false, true] {
        let mut ctrl = controller_with_a_draft_behind();
        ctrl.handle_event(AgentEvent::Lifecycle {
            thread: "t-1".into(),
            deleted: false,
            warning: None,
            announced,
        });
        let restored = if announced {
            super::wire::agent_event_of_event(Event::Archived {
                thread: "t-1".into(),
                archived: false,
            })
        } else {
            super::wire::agent_event_of_reply(Reply::Archived {
                thread: "t-1".into(),
                archived: false,
            })
        };
        let effects = ctrl.handle_event(restored.unwrap());
        assert!(ctrl.state().threads().iter().any(|t| t.thread == "t-1" && !t.archived));
        assert_eq!(ctrl.state().thread(), Some("t-2"));
        assert!(!revokes_all_of(&effects, "t-1"));
        assert!(!has_command(&effects, |cmd| matches!(cmd, AgentCommand::Send { .. })));
    }
}

#[test]
fn a_refusal_about_a_row_whose_thread_is_gone_leaves_the_thread_in_front() {
    let mut ctrl = controller_with_a_draft_behind();
    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("half a message".into()));
    let _ = act(&mut ctrl, ThreadAction::AskDeleteThread("t-1".into()));
    let _ = act(&mut ctrl, ThreadAction::Delete);
    let _ = ctrl.handle_event(AgentEvent::EndRefused {
        thread: "t-1".into(),
        code: "no-thread".into(),
        message: "This thread no longer exists.".into(),
    });
    assert_eq!(
        ctrl.state().thread(),
        Some("t-2"),
        "the thread being read stays in front"
    );
    assert!(!ctrl.state().list_view());
    assert_eq!(ctrl.state().error(), Some("This thread no longer exists."));
}

#[test]
fn a_refused_archive_or_delete_of_the_thread_in_front_is_that_threads_error() {
    let mut ctrl = controller_with_two_threads();
    let _ = act(&mut ctrl, ThreadAction::ArchiveThread("t-1".into()));
    assert!(ctrl.state().loading());
    let _ = ctrl.handle_event(AgentEvent::EndRefused {
        thread: "t-1".into(),
        code: "storage-error".into(),
        message: "The record could not be written.".into(),
    });
    assert!(!ctrl.state().loading());
    assert_eq!(ctrl.state().thread(), Some("t-1"));

    let mut ctrl = controller_with_two_threads();
    let _ = act(&mut ctrl, ThreadAction::ArchiveThread("t-1".into()));
    let _ = ctrl.handle_event(AgentEvent::EndRefused {
        thread: "t-1".into(),
        code: "no-thread".into(),
        message: "This thread no longer exists.".into(),
    });
    assert!(!ctrl.state().loading());
    assert_eq!(ctrl.state().thread(), None);
}

fn drawer_thread(effects: &[AgentEffect]) -> Option<Option<&str>> {
    effects.iter().find_map(|effect| match effect {
        AgentEffect::SendLeverCommand(AgentCommand::DrawerThread(thread)) => Some(thread.as_deref()),
        _ => None,
    })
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

    let effects = ctrl.handle_event(unread(true, true));
    assert_eq!(drawer_thread(&effects), None);
    assert!(seen(&effects, "t-1"), "{effects:?}");
    assert!(!seen(&effects, "t-2"));
    let effects = ctrl.handle_event(unread(true, true));
    assert!(!seen(&effects, "t-1"), "{effects:?}");
    let _ = ctrl.handle_event(unread(false, true));
    let effects = ctrl.handle_event(unread(true, true));
    assert!(seen(&effects, "t-1"));
    let _ = ctrl.handle_event(unread(false, true));

    let effects = act(&mut ctrl, ThreadAction::MarkUnread("t-1".into()));
    assert_eq!(drawer_thread(&effects), None);
    assert!(has_command(&effects, |cmd| matches!(
        cmd,
        AgentCommand::MarkUnread { thread, unread: true } if thread == "t-1"
    )));
    let effects = ctrl.handle_event(unread(true, true));
    assert!(!seen(&effects, "t-1"), "{effects:?}");
    assert_eq!(ctrl.render_snapshot().looked_at, None, "its row shows it unread");

    let effects = act(&mut ctrl, ThreadAction::List);
    assert_eq!(drawer_thread(&effects), Some(None));
    assert!(!seen(&effects, "t-1") && !seen(&effects, "t-2"));
    let effects = act(&mut ctrl, ThreadAction::Open("t-2".into()));
    assert_eq!(drawer_thread(&effects), None);
    assert!(!seen(&effects, "t-2"), "{effects:?}");
    let effects = ctrl.handle_event(AgentEvent::Resumed(super::types::ResumedThread {
        access_source: None,
        current_turn: None,
        needs_history: false,
        suggestion: None,
        parent: None,
        side: None,
        earlier_tasks: Vec::new(),
        thread: "t-2".into(),
        title: "Second".into(),
        cwd: String::new(),
        instance: None,
        harness_name: None,
        model: None,
        effort: None,
        switches: Default::default(),
        mode: None,
        working: false,
        session_instance: None,
        pending_move: None,
        moves: Vec::new(),
        turns: Vec::new(),
    }));
    assert_eq!(drawer_thread(&effects), Some(Some("t-2")));
    assert!(seen(&effects, "t-2"), "{effects:?}");

    let closed = ctrl.handle_intent(AgentIntent::DrawerClosed);
    assert_eq!(drawer_thread(&closed), Some(None));
    let _ = ctrl.handle_event(unread(true, false));
    let effects = ctrl.handle_event(unread(true, true));
    assert!(!seen(&effects, "t-2"), "{effects:?}");
    let effects = ctrl.handle_intent(AgentIntent::DrawerOpened);
    assert_eq!(drawer_thread(&effects), Some(Some("t-2")));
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
    assert!(!seen(&ctrl.handle_event(unread_first())));
    let _ = ctrl.handle_event(AgentEvent::Disconnected);
    let mut effects = ctrl.handle_event(AgentEvent::Connected {
        status: status(true, true),
        resumed: None,
        preserved_thread: Some("t-1".into()),
        resume_error: None,
    });
    effects.extend(ctrl.handle_event(unread_first()));
    assert_eq!(drawer_thread(&effects), None);
    assert!(!seen(&effects), "{effects:?}");
    let effects = ctrl.handle_event(AgentEvent::Recovered(super::types::ResumedThread {
        access_source: None,
        current_turn: None,
        needs_history: false,
        suggestion: None,
        parent: None,
        side: None,
        earlier_tasks: Vec::new(),
        thread: "t-1".into(),
        title: "First".into(),
        cwd: "/home/person/Code/site".into(),
        instance: None,
        harness_name: None,
        model: None,
        effort: None,
        switches: Default::default(),
        mode: None,
        working: false,
        session_instance: None,
        pending_move: None,
        moves: Vec::new(),
        turns: Vec::new(),
    }));
    assert_eq!(drawer_thread(&effects), Some(Some("t-1")));
    assert!(seen(&effects), "{effects:?}");
}

#[test]
fn a_refusal_from_a_row_or_a_title_not_written_is_said_and_ends_nothing_the_person_has_under_way() {
    let mut ctrl = controller_with_two_threads();
    let _ = act(&mut ctrl, ThreadAction::RegenerateTitle("t-2".into()));
    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("carry on".into()));
    let _ = ctrl.handle_intent(AgentIntent::Enter);
    assert!(ctrl.state().sending(), "the message is on its way");
    for message in [
        "No title was written: The Model is out of credit.",
        "This thread no longer exists.",
    ] {
        let effects = ctrl.handle_event(AgentEvent::RowRefused {
            thread: "t-2".into(),
            message: message.into(),
        });
        assert_eq!(ctrl.state().error(), Some(message));
        assert!(ctrl.state().sending(), "the send is still under way");
        assert_eq!(ctrl.state().thread(), Some("t-1"), "the thread in front stays");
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

    let mut effects = act(&mut ctrl, ThreadAction::Open("t-2".into()));
    effects.extend(ctrl.handle_event(AgentEvent::Error {
        code: "storage-error".into(),
        message: "The record could not be read.".into(),
        request: Some("t-2".into()),
    }));
    effects.extend(ctrl.handle_event(list.clone()));
    assert!(!ctrl.state().loading());
    assert!(!seen(&effects), "{effects:?}");
    assert_eq!(
        ctrl.render_snapshot().looked_at,
        None,
        "its row still says a turn ended unread"
    );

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
        request: Some("t-1".into()),
    }));
    effects.extend(ctrl.handle_event(front_unread));
    assert!(!seen_first(&effects), "{effects:?}");
    assert_eq!(ctrl.render_snapshot().looked_at, None);

    let mut ctrl = controller_with_two_threads();
    let _ = ctrl.handle_event(list.clone());
    let _ = act(&mut ctrl, ThreadAction::Open("t-2".into()));
    let effects = ctrl.handle_event(AgentEvent::Resumed(super::types::ResumedThread {
        access_source: None,
        current_turn: None,
        needs_history: false,
        suggestion: None,
        parent: None,
        side: None,
        earlier_tasks: Vec::new(),
        thread: "t-2".into(),
        title: "Second".into(),
        cwd: String::new(),
        instance: None,
        harness_name: None,
        model: None,
        effort: None,
        switches: Default::default(),
        mode: None,
        working: false,
        session_instance: None,
        pending_move: None,
        moves: Vec::new(),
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

    let _ = act(&mut ctrl, ThreadAction::AskDeleteThread("t-2".into()));
    let effects = ctrl.handle_event(front_unread);
    assert!(!seen(&effects), "{effects:?}");
    assert_eq!(
        ctrl.render_snapshot().looked_at,
        None,
        "its row says a turn ended unread"
    );

    let effects = act(&mut ctrl, ThreadAction::CancelDelete);
    assert!(seen(&effects), "{effects:?}");
    assert_eq!(ctrl.render_snapshot().looked_at.as_deref(), Some("t-1"));
}

#[test]
fn staged_quotes_compose_markdown_send_without_composer_text_and_survive_thread_switches() {
    let mut ctrl = controller_with_two_threads();
    let _ = ctrl.handle_intent(AgentIntent::AddQuote(Box::new(crate::agent::controller::QuoteInput {
        preview: "you should add xyz to your code".into(),
        markdown: "you should add **xyz** to your code".into(),
        is_code: false,
        code_language: None,
        comment: "do this for me".into(),
        ..Default::default()
    })));
    let _ = ctrl.handle_intent(AgentIntent::AddQuote(Box::new(crate::agent::controller::QuoteInput {
        preview: "fn main() {}".into(),
        markdown: "```rust\nfn main() {}\n```".into(),
        is_code: true,
        code_language: Some("rust".into()),
        comment: "refactor this".into(),
        ..Default::default()
    })));

    let snap = ctrl.render_snapshot();
    assert_eq!(snap.staged_quotes.len(), 2);
    assert!(snap.draft_threads.contains("t-1"));
    assert_eq!(ctrl.composer_placeholder(), "Add an optional message");

    let q1_id = snap.staged_quotes[0].id;
    let _ = ctrl.handle_intent(AgentIntent::UpdateQuote {
        id: q1_id,
        comment: "please do this for me".into(),
    });
    assert_eq!(ctrl.render_snapshot().staged_quotes[0].comment, "please do this for me");

    let resume = |id: &str, title: &str| {
        AgentEvent::Resumed(super::types::ResumedThread {
            access_source: None,
            current_turn: None,
            needs_history: false,
            suggestion: None,
            parent: None,
            side: None,
            earlier_tasks: Vec::new(),
            thread: id.into(),
            title: title.into(),
            cwd: "/home/person".into(),
            instance: None,
            harness_name: None,
            model: None,
            effort: None,
            switches: Default::default(),
            mode: None,
            working: false,
            session_instance: None,
            pending_move: None,
            moves: Vec::new(),
            turns: Vec::new(),
        })
    };

    let _ = act(&mut ctrl, ThreadAction::Open("t-2".into()));
    let _ = ctrl.handle_event(resume("t-2", "Second"));
    let snap2 = ctrl.render_snapshot();
    assert!(snap2.staged_quotes.is_empty());
    assert!(snap2.draft_threads.contains("t-1"));

    let _ = act(&mut ctrl, ThreadAction::Open("t-1".into()));
    let _ = ctrl.handle_event(resume("t-1", "First"));
    assert_eq!(ctrl.render_snapshot().staged_quotes.len(), 2);

    let effects = ctrl.handle_intent(AgentIntent::Enter);
    let sent_text = effects.iter().find_map(|e| match e {
        AgentEffect::SendLeverCommand(AgentCommand::Send { text, .. }) => Some(text.clone()),
        _ => None,
    });
    assert_eq!(
        sent_text.as_deref(),
        Some(
            "> you should add **xyz** to your code\n\nplease do this for me\n\n```rust\nfn main() {}\n```\n\nrefactor this"
        )
    );

    let _ = ctrl.handle_event(AgentEvent::Error {
        code: "busy".into(),
        message: "busy".into(),
        request: None,
    });
    assert_eq!(ctrl.render_snapshot().staged_quotes.len(), 2);

    let _ = ctrl.handle_intent(AgentIntent::Enter);
    let _ = ctrl.handle_event(AgentEvent::Sent {
        thread: "t-1".into(),
        turn: 2,
    });
    let after = ctrl.render_snapshot();
    assert!(after.staged_quotes.is_empty());
    assert!(!after.draft_threads.contains("t-1"));
    assert_eq!(ctrl.state().current_turn(), Some(2));
    assert_eq!(ctrl.composer_placeholder(), "Write a follow-up");

    let _ = ctrl.handle_intent(AgentIntent::AddQuote(Box::new(crate::agent::controller::QuoteInput {
        preview: "quick quote".into(),
        markdown: "quick quote".into(),
        is_code: false,
        code_language: None,
        comment: String::new(),
        ..Default::default()
    })));
    assert_eq!(ctrl.render_snapshot().staged_quotes.len(), 1);
    let _ = ctrl.handle_intent(AgentIntent::ClearQuotes);
    assert!(ctrl.render_snapshot().staged_quotes.is_empty());
    assert_eq!(ctrl.composer_placeholder(), "Write a follow-up");
    ctrl.handle_event(AgentEvent::Done {
        thread: "t-1".into(),
        turn: 2,
    });
    assert_eq!(ctrl.composer_placeholder(), "Ask the Agent. / for commands");
}

#[test]
fn unsent_new_threads_appear_as_draft_when_typed_vanish_when_empty_and_support_multiple_drafts() {
    let mut ctrl = controller_with_two_threads();

    let _ = act(&mut ctrl, ThreadAction::New);
    assert!(ctrl.render_snapshot().unsent_threads.is_empty());
    let _ = act(&mut ctrl, ThreadAction::Open("t-1".into()));
    let _ = ctrl.handle_event(AgentEvent::Resumed(super::types::ResumedThread {
        access_source: None,
        current_turn: None,
        needs_history: false,
        suggestion: None,
        parent: None,
        side: None,
        earlier_tasks: Vec::new(),
        thread: "t-1".into(),
        title: "First".into(),
        cwd: "/home/person".into(),
        instance: None,
        harness_name: None,
        model: None,
        effort: None,
        switches: Default::default(),
        mode: None,
        working: false,
        session_instance: None,
        pending_move: None,
        moves: Vec::new(),
        turns: Vec::new(),
    }));
    assert!(ctrl.render_snapshot().unsent_threads.is_empty());

    let _ = act(&mut ctrl, ThreadAction::New);
    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("First unsent draft\nmore details".into()));
    let snap = ctrl.render_snapshot();
    assert_eq!(snap.unsent_threads.len(), 1);
    let first_id = snap.unsent_threads[0].id.clone();
    assert_eq!(snap.unsent_threads[0].title(), "First unsent draft");
    assert_eq!(snap.active_unsent.as_deref(), Some(first_id.as_str()));

    let _ = act(&mut ctrl, ThreadAction::New);
    assert!(ctrl.current_draft().is_empty());
    assert_eq!(ctrl.render_snapshot().unsent_threads.len(), 1);

    let empty_id = ctrl.render_snapshot().active_unsent.clone();
    let _ = act(&mut ctrl, ThreadAction::New);
    assert_eq!(ctrl.render_snapshot().active_unsent, empty_id);

    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("Second unsent draft".into()));
    let snap2 = ctrl.render_snapshot();
    assert_eq!(snap2.unsent_threads.len(), 2);
    let second_id = snap2.unsent_threads[0].id.clone();
    assert_eq!(snap2.unsent_threads[0].title(), "Second unsent draft");

    let _ = act(&mut ctrl, ThreadAction::OpenDraft(first_id.clone()));
    assert_eq!(ctrl.current_draft(), "First unsent draft\nmore details");

    let _ = act(&mut ctrl, ThreadAction::DiscardDraft(second_id));
    let snap3 = ctrl.render_snapshot();
    assert_eq!(snap3.unsent_threads.len(), 1);
    assert_eq!(snap3.unsent_threads[0].id, first_id);

    ctrl.handle_event(AgentEvent::Offer(sample_offer()));
    let sent = ctrl.handle_intent(AgentIntent::Enter);
    assert!(has_command(&sent, |cmd| matches!(cmd, AgentCommand::Send { .. })));
    let _ = ctrl.handle_event(AgentEvent::Sent {
        thread: "t-3".into(),
        turn: 1,
    });
    let snap4 = ctrl.render_snapshot();
    assert!(snap4.unsent_threads.is_empty());
    assert!(snap4.active_unsent.is_none());
}

#[test]
fn sent_preserves_in_flight_draft_and_quotes_and_ignores_unrelated_errors() {
    let mut ctrl = controller_with_two_threads();
    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("initial text".into()));
    let _ = ctrl.handle_intent(AgentIntent::AddQuote(Box::new(crate::agent::controller::QuoteInput {
        preview: "first quote".into(),
        markdown: "first quote".into(),
        is_code: false,
        code_language: None,
        comment: "first note".into(),
        ..Default::default()
    })));

    let _ = ctrl.handle_intent(AgentIntent::Enter);
    let _ = ctrl.handle_event(AgentEvent::Error {
        code: "rename_failed".into(),
        message: "unrelated error".into(),
        request: None,
    });
    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("initial text + follow-up".into()));
    let _ = ctrl.handle_intent(AgentIntent::AddQuote(Box::new(crate::agent::controller::QuoteInput {
        preview: "second quote".into(),
        markdown: "second quote".into(),
        is_code: false,
        code_language: None,
        comment: "added while sending".into(),
        ..Default::default()
    })));

    let _ = ctrl.handle_event(AgentEvent::Sent {
        thread: "t-1".into(),
        turn: 2,
    });

    assert_eq!(ctrl.current_draft(), "+ follow-up");
    assert_eq!(ctrl.draft_for("t-1"), Some("+ follow-up"));
    let snap = ctrl.render_snapshot();
    assert!(snap.draft_threads.contains("t-1"));
    assert_eq!(snap.staged_quotes.len(), 1);
    assert_eq!(snap.staged_quotes[0].preview, "second quote");
}

#[test]
fn harness_slash_command_does_not_attach_or_consume_staged_quotes() {
    let mut ctrl = controller_with_two_threads();
    let _ = ctrl.handle_intent(AgentIntent::AddQuote(Box::new(crate::agent::controller::QuoteInput {
        preview: "keep this".into(),
        markdown: "keep this".into(),
        is_code: false,
        code_language: None,
        comment: "later".into(),
        ..Default::default()
    })));
    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("/compact".into()));

    let effects = ctrl.handle_intent(AgentIntent::Enter);
    let sent_text = effects.iter().find_map(|e| match e {
        AgentEffect::SendLeverCommand(AgentCommand::Send { text, .. }) => Some(text.clone()),
        _ => None,
    });
    assert_eq!(sent_text.as_deref(), Some("/compact"));

    let _ = ctrl.handle_event(AgentEvent::Sent {
        thread: "t-1".into(),
        turn: 2,
    });
    let snap = ctrl.render_snapshot();
    assert_eq!(snap.staged_quotes.len(), 1);
    assert_eq!(snap.staged_quotes[0].preview, "keep this");
}

#[test]
fn sent_on_unsent_new_thread_carries_over_in_flight_quotes() {
    let mut ctrl = controller_with_two_threads();
    let _ = act(&mut ctrl, ThreadAction::New);
    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("Start a new thread".into()));
    let _ = ctrl.handle_intent(AgentIntent::Enter);
    let _ = ctrl.handle_intent(AgentIntent::AddQuote(Box::new(crate::agent::controller::QuoteInput {
        preview: "staged in flight".into(),
        markdown: "staged in flight".into(),
        is_code: false,
        code_language: None,
        comment: "carry over".into(),
        ..Default::default()
    })));
    let _ = ctrl.handle_event(AgentEvent::Sent {
        thread: "t-3".into(),
        turn: 1,
    });
    let snap = ctrl.render_snapshot();
    assert!(snap.unsent_threads.is_empty());
    assert_eq!(snap.staged_quotes.len(), 1);
    assert_eq!(snap.staged_quotes[0].preview, "staged in flight");
    assert!(snap.draft_threads.contains("t-3"));
}

#[test]
fn open_draft_restores_saved_harness_and_model_and_picker_updates_draft_row() {
    let mut ctrl = connected_controller();
    let _ = ctrl.handle_event(AgentEvent::Offer(sample_offer()));

    let _ = act(&mut ctrl, ThreadAction::New);
    let _ = ctrl.handle_intent(AgentIntent::Pick(crate::agent::slash::Run::PickInstanceModel {
        instance: "codex".into(),
        model: "acme/large".into(),
    }));
    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("Codex draft".into()));
    let draft_id = ctrl.render_snapshot().unsent_threads[0].id.clone();
    assert_eq!(
        ctrl.render_snapshot().unsent_threads[0].instance.as_deref(),
        Some("codex")
    );
    assert_eq!(
        ctrl.render_snapshot().unsent_threads[0].model.as_deref(),
        Some("acme/large")
    );

    let _ = ctrl.handle_intent(AgentIntent::Pick(crate::agent::slash::Run::PickInstanceModel {
        instance: "claude".into(),
        model: "beta/pro".into(),
    }));
    assert_eq!(
        ctrl.render_snapshot().unsent_threads[0].instance.as_deref(),
        Some("claude")
    );
    assert_eq!(
        ctrl.render_snapshot().unsent_threads[0].model.as_deref(),
        Some("beta/pro")
    );

    let _ = act(&mut ctrl, ThreadAction::New);
    assert_eq!(ctrl.state().pending_instance(), None);
    assert_eq!(ctrl.state().pending_model(), None);

    let _ = act(&mut ctrl, ThreadAction::OpenDraft(draft_id));
    assert_eq!(ctrl.state().pending_instance(), Some("claude"));
    assert_eq!(ctrl.state().pending_model(), Some("beta/pro"));
}

#[test]
fn drawer_slash_command_preserves_existing_thread_draft_and_hides_draft_badge() {
    let mut ctrl = controller_with_two_threads();
    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("/threads extra".into()));
    assert_eq!(ctrl.draft_for("t-1"), Some("/threads extra"));
    assert!(!ctrl.render_snapshot().draft_threads.contains("t-1"));
}

#[test]
fn share_grant_failure_does_not_break_in_flight_send_reconciliation() {
    let mut ctrl = controller_with_two_threads();
    let _ = ctrl.handle_intent(AgentIntent::AddQuote(Box::new(crate::agent::controller::QuoteInput {
        preview: "quote".into(),
        markdown: "quote".into(),
        is_code: false,
        code_language: None,
        comment: "note".into(),
        ..Default::default()
    })));
    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("look here".into()));
    let _ = ctrl.handle_intent(AgentIntent::Enter);
    let _ = ctrl.handle_intent(AgentIntent::ShareGrantFailed {
        thread: Some("t-1".into()),
        request: None,
        kind: None,
        target: None,
        message: "async bind failed".into(),
    });
    assert_eq!(ctrl.current_draft(), "look here");
    assert_eq!(ctrl.render_snapshot().staged_quotes.len(), 1);

    let _ = ctrl.handle_event(AgentEvent::Sent {
        thread: "t-1".into(),
        turn: 2,
    });
    assert!(ctrl.current_draft().is_empty());
    assert!(ctrl.render_snapshot().staged_quotes.is_empty());
}

#[test]
fn other_threads_open_while_a_send_is_unanswered_and_each_keeps_its_draft() {
    let mut ctrl = controller_with_two_threads();
    let _ = act(&mut ctrl, ThreadAction::New);
    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("saved draft".into()));
    let draft_id = ctrl.render_snapshot().unsent_threads[0].id.clone();

    let _ = act(&mut ctrl, ThreadAction::Open("t-1".into()));
    let _ = ctrl.handle_event(AgentEvent::Resumed(super::types::ResumedThread {
        access_source: None,
        current_turn: None,
        needs_history: false,
        suggestion: None,
        parent: None,
        side: None,
        earlier_tasks: Vec::new(),
        thread: "t-1".into(),
        title: "First".into(),
        cwd: "/home/person".into(),
        instance: None,
        harness_name: None,
        model: None,
        effort: None,
        switches: Default::default(),
        mode: None,
        working: false,
        session_instance: None,
        pending_move: None,
        moves: Vec::new(),
        turns: Vec::new(),
    }));
    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("in flight".into()));
    let _ = ctrl.handle_intent(AgentIntent::Enter);
    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("in flight + more".into()));

    let _ = act(&mut ctrl, ThreadAction::New);
    assert_eq!(ctrl.state().thread(), None);
    assert!(ctrl.current_draft().is_empty());
    assert!(ctrl.state().can_send(), "a new thread does not wait for the message");
    assert_eq!(ctrl.draft_for("t-1"), Some("in flight + more"));

    let _ = act(&mut ctrl, ThreadAction::OpenDraft(draft_id));
    assert_eq!(ctrl.current_draft(), "saved draft");

    let _ = act(&mut ctrl, ThreadAction::Open("t-1".into()));
    assert_eq!(ctrl.current_draft(), "in flight + more");
    assert!(ctrl.state().sending(), "the same message cannot go twice");
}

#[test]
fn editing_a_staged_quote_comment_while_sending_preserves_the_updated_quote() {
    let mut ctrl = controller_with_two_threads();
    let _ = ctrl.handle_intent(AgentIntent::AddQuote(Box::new(crate::agent::controller::QuoteInput {
        preview: "excerpt".into(),
        markdown: "excerpt".into(),
        is_code: false,
        code_language: None,
        comment: "original".into(),
        ..Default::default()
    })));
    let quote_id = ctrl.render_snapshot().staged_quotes[0].id;
    let _ = ctrl.handle_intent(AgentIntent::Enter);

    let _ = ctrl.handle_intent(AgentIntent::UpdateQuote {
        id: quote_id,
        comment: "revised while sending".into(),
    });
    let _ = ctrl.handle_event(AgentEvent::Sent {
        thread: "t-1".into(),
        turn: 2,
    });
    let snap = ctrl.render_snapshot();
    assert_eq!(snap.staged_quotes.len(), 1);
    assert_eq!(snap.staged_quotes[0].comment, "revised while sending");
    let sent = snap.state.turns().last().unwrap();
    assert_eq!(sent.turn, 2);
    assert_eq!(sent.message, "> excerpt\n\noriginal");
}

#[test]
fn harness_slash_command_on_blank_new_thread_creates_no_draft_row() {
    let mut ctrl = controller_with_two_threads();
    let _ = act(&mut ctrl, ThreadAction::New);
    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("/compact".into()));
    assert!(ctrl.render_snapshot().unsent_threads.is_empty());
}

#[test]
fn a_quote_of_the_thread_in_view_stages_as_a_quote_chosen_for_that_thread_without_becoming_the_default() {
    use super::controller::{QuoteAt, QuoteInput, QuoteTarget};

    let quote = |at| QuoteInput {
        at,
        preview: "fn main() {}".into(),
        markdown: "```rust\nfn main() {}\n```".into(),
        is_code: true,
        code_language: Some("rust".into()),
        comment: "Explain".into(),
        ..QuoteInput::default()
    };
    let mut here = controller_with_two_threads();
    let mut chosen = controller_with_two_threads();
    let here_effects = here.handle_intent(AgentIntent::AddQuote(Box::new(quote(QuoteAt::Current))));
    let chosen_effects = chosen.handle_intent(AgentIntent::AddQuote(Box::new(quote(QuoteAt::Chosen(
        QuoteTarget::Thread("t-1".into()),
    )))));

    assert_eq!(
        here.render_snapshot().staged_quotes,
        chosen.render_snapshot().staged_quotes
    );
    assert_eq!(here.staged_quotes_for_key("t-1"), 1);
    assert!(here_effects.contains(&AgentEffect::NotifyDrawer));
    assert!(chosen_effects.contains(&AgentEffect::NotifyDrawer));
    assert_eq!(here.sticky_quote_target(), None);
    assert_eq!(chosen.sticky_quote_target(), Some("t-1"));
}

#[test]
fn where_a_quote_goes_decides_the_default_destination_the_error_and_the_closed_drawers_notice() {
    use super::controller::{QuoteAt, QuoteInput, QuoteTarget};

    for (at, chosen) in [
        (QuoteAt::Current, false),
        (QuoteAt::Chosen(QuoteTarget::Thread("t-1".into())), true),
    ] {
        let mut ctrl = controller_with_two_threads();
        let _ = act(
            &mut ctrl,
            ThreadAction::Copy {
                thread: "t-2".into(),
                what: super::controller::CopyWhat::Path,
            },
        );
        let _ = ctrl.handle_intent(AgentIntent::DrawerClosed);
        assert!(ctrl.state().error().is_some());
        let effects = ctrl.handle_intent(AgentIntent::AddQuote(Box::new(QuoteInput {
            at,
            preview: "Excerpt".into(),
            markdown: "Excerpt".into(),
            ..QuoteInput::default()
        })));
        assert_eq!(ctrl.staged_quotes_for_key("t-1"), 1, "chosen: {chosen}");
        assert_eq!(ctrl.sticky_quote_target() == Some("t-1"), chosen, "chosen: {chosen}");
        assert_eq!(ctrl.state().error().is_none(), !chosen, "chosen: {chosen}");
        assert_eq!(
            effects.contains(&AgentEffect::NotifyDrawer),
            !chosen,
            "chosen: {chosen}"
        );
    }
}

#[test]
fn global_quote_to_new_thread_creates_sticky_draft_composes_attribution_and_sends_images() {
    use super::controller::{QuoteSource, QuoteTarget, StagedImage};

    let mut ctrl = controller_with_two_threads();
    let source = QuoteSource {
        app_id: Some("chromium".into()),
        title: Some("Rust docs - Chromium".into()),
        window_id: Some("0x1f".into()),
        workspace: Some(2),
        ..Default::default()
    };
    let image = StagedImage {
        id: 1,
        mime_type: "image/png".into(),
        width: 4,
        height: 3,
        label: Some("screenshot.png".into()),
        data_base64: "iVBORw0KGgo=".into(),
        source_path: None,
    };

    let _ = ctrl.handle_intent(AgentIntent::AddQuote(Box::new(crate::agent::controller::QuoteInput {
        at: crate::agent::controller::QuoteAt::Chosen(QuoteTarget::NewThread),
        preview: "Borrow checker error".into(),
        markdown: "Borrow checker error".into(),
        is_code: false,
        code_language: None,
        comment: "Why does this fail?".into(),
        source: Some(source),
        images: vec![image.clone()],
    })));

    assert_eq!(ctrl.total_staged_quotes(), 1);
    let snap = ctrl.render_snapshot();
    assert_eq!(snap.unsent_threads.len(), 1);
    let draft_id = snap.unsent_threads[0].id.clone();
    assert_eq!(snap.unsent_threads[0].title(), "Why does this fail?");
    assert_eq!(
        ctrl.default_global_quote_target().0,
        QuoteTarget::Draft(draft_id.clone())
    );
    assert_eq!(ctrl.primary_quoted_target(), Some(draft_id.clone()));

    let _ = ctrl.handle_intent(AgentIntent::AddQuote(Box::new(crate::agent::controller::QuoteInput {
        at: crate::agent::controller::QuoteAt::Chosen(ctrl.default_global_quote_target().0),
        preview: String::new(),
        markdown: String::new(),
        is_code: false,
        code_language: None,
        comment: String::new(),
        source: Some(QuoteSource {
            from_clipboard: true,
            ..Default::default()
        }),
        images: vec![StagedImage { id: 2, ..image.clone() }],
    })));
    assert_eq!(ctrl.total_staged_quotes(), 2);

    let _ = act(&mut ctrl, ThreadAction::OpenDraft(draft_id.clone()));
    let staged = ctrl.render_snapshot().staged_quotes;
    assert_eq!(staged.len(), 2);
    let second_quote_id = staged[1].id;
    let second_image_id = staged[1].images[0].id;
    let _ = ctrl.handle_intent(AgentIntent::RemoveQuoteImage {
        quote_id: second_quote_id,
        image_id: second_image_id,
    });
    assert_eq!(ctrl.render_snapshot().staged_quotes.len(), 1);

    ctrl.handle_event(AgentEvent::Offer(sample_offer()));
    let effects = ctrl.handle_intent(AgentIntent::Enter);
    let sent = effects.iter().find_map(|e| match e {
        AgentEffect::SendLeverCommand(AgentCommand::Send { text, images, .. }) => Some((text.clone(), images.clone())),
        _ => None,
    });
    let (text, images) = sent.expect("Send command emitted");
    assert!(
        text.contains("From Chromium — Rust docs (window id: 0x1f, app_id: chromium, workspace: 2):"),
        "{text}"
    );
    assert!(text.contains("> Borrow checker error"), "{text}");
    assert!(text.contains("Why does this fail?"), "{text}");
    assert_eq!(images.len(), 1);
    assert_eq!(images[0].data_base64, "iVBORw0KGgo=");
    assert_eq!(images[0].label.as_deref(), Some("screenshot.png"));

    let _ = ctrl.handle_event(AgentEvent::Sent {
        thread: "t-3".into(),
        turn: 1,
    });
    assert_eq!(ctrl.total_staged_quotes(), 0);
    assert_eq!(ctrl.default_global_quote_target().0, QuoteTarget::Thread("t-3".into()));

    let _ = act(&mut ctrl, ThreadAction::Open("t-2".into()));
    let _ = ctrl.handle_event(AgentEvent::Resumed(super::types::ResumedThread {
        access_source: None,
        current_turn: None,
        needs_history: false,
        suggestion: None,
        parent: None,
        side: None,
        earlier_tasks: Vec::new(),
        thread: "t-2".into(),
        title: "Second".into(),
        cwd: "/home/person".into(),
        instance: None,
        harness_name: None,
        model: None,
        effort: None,
        switches: Default::default(),
        mode: None,
        working: false,
        session_instance: None,
        pending_move: None,
        moves: Vec::new(),
        turns: Vec::new(),
    }));
    assert_eq!(ctrl.default_global_quote_target().0, QuoteTarget::Thread("t-2".into()));
}

proptest::proptest! {
    #[test]
    fn a_message_has_room_for_a_picture_until_its_quotes_and_files_hold_six(
        quotes in proptest::collection::vec(0usize..4, 0..5), attached in 0usize..8,
    ) {
        use super::controller::StagedImage;
        let picture = |at: usize| StagedImage {
            id: 0,
            mime_type: "image/png".into(),
            width: 4,
            height: 4,
            label: Some(format!("{at}.png")),
            data_base64: "iVBORw0KGgo=".into(),
            source_path: None,
        };
        let mut ctrl = controller_with_two_threads();
        for pictures in &quotes {
            let _ = ctrl.handle_intent(AgentIntent::AddQuote(Box::new(crate::agent::controller::QuoteInput {
                preview: "Excerpt".into(),
                images: (0..*pictures).map(picture).collect(),
                ..Default::default()
            })));
        }
        let _ = ctrl.handle_intent(AgentIntent::StageAttachments {
            target_key: "t-1".into(),
            images: (0..attached).map(picture).collect(),
            documents: Vec::new(),
            notice: None,
        });
        let snapshot = ctrl.render_snapshot();
        let held = quotes.iter().sum::<usize>() + snapshot.staged_images.len();
        let notice = ctrl.image_limit_notice_in_view("shot.png");
        proptest::prop_assert_eq!(notice.is_none(), held < 6);
        if let Some(notice) = notice {
            proptest::prop_assert_eq!(notice, "Image limit reached (6). Skipped “shot.png”.");
        }
        let _ = act(&mut ctrl, ThreadAction::Open("t-2".into()));
        proptest::prop_assert!(ctrl.image_limit_notice_in_view("shot.png").is_none(), "another message is empty");
    }
}

#[test]
fn global_quotes_assign_unique_image_ids_refuse_over_six_images_guard_deleted_thread_and_sanitize_header() {
    use super::controller::{QuoteSource, QuoteTarget, StagedImage};

    let mut ctrl = controller_with_two_threads();
    let img = |b64: &str| StagedImage {
        id: 1,
        mime_type: "image/png".into(),
        width: 4,
        height: 4,
        label: None,
        data_base64: b64.into(),
        source_path: None,
    };

    for idx in 0..7 {
        let _ = ctrl.handle_intent(AgentIntent::AddQuote(Box::new(crate::agent::controller::QuoteInput {
            at: crate::agent::controller::QuoteAt::Chosen(QuoteTarget::Thread("t-1".into())),
            preview: String::new(),
            markdown: String::new(),
            is_code: false,
            code_language: None,
            comment: format!("img {idx}"),
            source: None,
            images: vec![img(&format!("b64-{idx}"))],
        })));
    }
    let staged = ctrl.render_snapshot().staged_quotes;
    assert_eq!(staged.len(), 7);
    let ids: std::collections::HashSet<u64> = staged.iter().map(|q| q.images[0].id).collect();
    assert_eq!(ids.len(), 7, "every staged image must get a distinct ID");

    let effects = ctrl.handle_intent(AgentIntent::Enter);
    assert!(
        !has_command(&effects, |c| matches!(c, AgentCommand::Send { .. })),
        "sending more than 6 staged images must be refused without dropping the 7th"
    );
    assert!(ctrl.state().error().is_some_and(|e| e.contains("At most 6 images")));
    assert_eq!(ctrl.render_snapshot().staged_quotes.len(), 7);

    let _ = ctrl.handle_intent(AgentIntent::AddQuote(Box::new(crate::agent::controller::QuoteInput {
        at: crate::agent::controller::QuoteAt::Chosen(QuoteTarget::Thread("t-deleted".into())),
        preview: "orphaned".into(),
        markdown: "orphaned".into(),
        is_code: false,
        code_language: None,
        comment: String::new(),
        source: Some(QuoteSource {
            app_id: Some("chromium\n# injected".into()),
            title: Some("Line one\r\nLine two".into()),
            window_id: Some("0x2a".into()),
            workspace: Some(1),
            ..Default::default()
        }),
        images: Vec::new(),
    })));
    let snap = ctrl.render_snapshot();
    assert_eq!(
        snap.unsent_threads.len(),
        1,
        "deleted target thread must fall back to an unsent draft"
    );
    let header = QuoteSource {
        app_id: Some("chromium\n# injected".into()),
        title: Some("Line one\r\nLine two".into()),
        window_id: Some("0x2a".into()),
        workspace: Some(1),
        ..Default::default()
    }
    .markdown_header()
    .unwrap();
    assert!(!header.contains('\n') && !header.contains('\r'), "{header:?}");

    let file_source = QuoteSource {
        app_id: Some("com.crowbaros.Editor".into()),
        file_path: Some("/home/person/main.rs".into()),
        line_start: Some(12),
        line_end: Some(24),
        ..Default::default()
    };
    assert_eq!(file_source.card_label(), "Editor · main.rs:12-24");
    assert_eq!(
        file_source.markdown_header().as_deref(),
        Some("From Editor (app_id: com.crowbaros.Editor, file: /home/person/main.rs:12-24):")
    );

    let pdf_source = QuoteSource {
        app_id: Some("com.crowbaros.Viewer".into()),
        file_path: Some("/home/person/spec.pdf".into()),
        page: Some(7),
        ..Default::default()
    };
    assert_eq!(pdf_source.card_label(), "Viewer · spec.pdf p.7");
    assert_eq!(
        pdf_source.markdown_header().as_deref(),
        Some("From Viewer (app_id: com.crowbaros.Viewer, file: /home/person/spec.pdf, page: 7):")
    );

    let webapp_source = QuoteSource {
        app_id: Some("chrome-abcdef-Default".into()),
        title: Some("Calendar".into()),
        ..Default::default()
    };
    assert_eq!(webapp_source.card_label(), "Chromium · Calendar");
    for browser in ["chrome", "brave", "msedge"] {
        let app_id = format!("{browser}-calendar.example.org__week-Default");
        let window = super::controller::ShareableWindow {
            personal: true,
            id: "7".into(),
            app_id: app_id.clone(),
            title: "Calendar".into(),
            workspace: 1,
            output: String::new(),
        };
        assert_eq!(window.short_label(), "calendar.example.org");
        let website_source = QuoteSource {
            app_id: Some(app_id),
            ..webapp_source.clone()
        };
        assert_eq!(website_source.card_label(), "calendar.example.org · Calendar");
    }

    let chrome_source = QuoteSource {
        app_id: Some("google-chrome".into()),
        title: Some("Guide — Google Chrome".into()),
        ..Default::default()
    };
    assert_eq!(chrome_source.card_label(), "Chrome · Guide");
    let agents_chrome = QuoteSource {
        app_id: Some(crate::catalog::AGENT_CHROME.into()),
        ..chrome_source
    };
    assert_eq!(agents_chrome.card_label(), "Google Chrome for the Agent · Guide");

    let dir_source = QuoteSource {
        app_id: Some("com.crowbaros.Files".into()),
        file_path: Some("/home/person/docs/".into()),
        ..Default::default()
    };
    assert_eq!(dir_source.card_label(), "Files · docs");

    let long_url = format!(
        "https://example.org/docs/{}/reference?section=quote-intake&tab=full#heading-provenance",
        "segment-".repeat(24)
    );
    let long_title = "Very Long Documentation Page Title Describing Global Quote Provenance Without Losing Context In The Agent Header";
    let long_url_source = QuoteSource {
        app_id: Some("google-chrome".into()),
        title: Some(long_title.into()),
        url: Some(long_url.clone()),
        ..Default::default()
    };
    assert!(long_url_source.card_label().chars().count() <= 64);
    let long_header = long_url_source.markdown_header().unwrap();
    assert!(long_header.contains(&long_url), "{long_header}");
    assert!(long_header.contains(long_title), "{long_header}");
}

#[test]
fn add_quote_on_blank_new_thread_stages_under_active_unsent_draft() {
    let mut ctrl = controller_with_two_threads();
    let _ = act(&mut ctrl, ThreadAction::New);
    let _ = ctrl.handle_intent(AgentIntent::AddQuote(Box::new(crate::agent::controller::QuoteInput {
        preview: "excerpt".into(),
        markdown: "excerpt".into(),
        is_code: false,
        code_language: None,
        comment: "note".into(),
        ..Default::default()
    })));
    let snap = ctrl.render_snapshot();
    assert_eq!(snap.staged_quotes.len(), 1);
    assert_eq!(snap.unsent_threads.len(), 1);
    assert_eq!(snap.staged_quotes[0].preview, "excerpt");
}

#[test]
fn composer_attachments_persist_per_thread_and_unsent_draft_reconcile_on_send_and_open_document() {
    use super::controller::{StagedDocument, StagedImage};

    let mut ctrl = controller_with_two_threads();
    let (t1_key, _) = ctrl.attachment_intake_context();
    assert_eq!(t1_key, "t-1");

    let sample_img = |label: &str, path: Option<&str>| StagedImage {
        id: 0,
        mime_type: "image/png".into(),
        width: 10,
        height: 10,
        label: Some(label.into()),
        data_base64: "iVBORw0KGgo=".into(),
        source_path: path.map(str::to_string),
    };
    let sample_doc = |name: &str, path: &str| StagedDocument {
        id: 0,
        name: name.into(),
        path: path.into(),
        canonical_path: path.into(),
        size: Some(128),
    };

    let _ = ctrl.handle_intent(AgentIntent::StageAttachments {
        target_key: t1_key.clone(),
        images: vec![sample_img("shot.png", Some("/tmp/shot.png"))],
        documents: vec![sample_doc("spec.pdf", "/tmp/spec.pdf")],
        notice: Some("Skipped 1 folder.".into()),
    });
    let snap = ctrl.render_snapshot();
    assert_eq!(snap.staged_images.len(), 1);
    assert_eq!(snap.staged_documents.len(), 1);
    assert_eq!(snap.attachment_notice.as_deref(), Some("Skipped 1 folder."));
    assert!(snap.draft_threads.contains("t-1"));

    let _ = ctrl.handle_intent(AgentIntent::StageAttachments {
        target_key: t1_key.clone(),
        images: vec![sample_img("shot.png", Some("/tmp/shot.png"))],
        documents: vec![sample_doc("spec.pdf", "/tmp/spec.pdf")],
        notice: None,
    });
    assert_eq!(ctrl.render_snapshot().staged_images.len(), 1);
    assert_eq!(ctrl.render_snapshot().staged_documents.len(), 1);

    let _ = ctrl.handle_intent(AgentIntent::DismissAttachmentNotice);
    assert!(ctrl.render_snapshot().attachment_notice.is_none());

    let _ = act(&mut ctrl, ThreadAction::New);
    let (draft_key, _) = ctrl.attachment_intake_context();
    let _ = ctrl.handle_intent(AgentIntent::StageAttachments {
        target_key: draft_key,
        images: Vec::new(),
        documents: vec![sample_doc("notes.md", "/tmp/notes.md")],
        notice: None,
    });
    let new_snap = ctrl.render_snapshot();
    assert_eq!(new_snap.staged_documents.len(), 1);
    assert_eq!(new_snap.unsent_threads.len(), 1);
    assert_eq!(new_snap.unsent_threads[0].title(), "notes.md");

    let send_effects = ctrl.handle_intent(AgentIntent::Enter);
    let sent = send_effects.iter().find_map(|e| match e {
        AgentEffect::SendLeverCommand(AgentCommand::Send { text, documents, .. }) => {
            Some((text.clone(), documents.clone()))
        }
        _ => None,
    });
    let (sent_text, sent_docs) = sent.expect("document-only Send emitted");
    assert!(sent_text.is_empty());
    assert_eq!(sent_docs.len(), 1);
    assert_eq!(sent_docs[0].path, "/tmp/notes.md");
    assert_eq!(sent_docs[0].name.as_deref(), Some("notes.md"));

    let _ = ctrl.handle_event(AgentEvent::Error {
        code: "bad_request".into(),
        message: "try again".into(),
        request: None,
    });
    assert_eq!(ctrl.render_snapshot().staged_documents.len(), 1);

    let _ = ctrl.handle_intent(AgentIntent::Enter);
    let (in_flight_key, _) = ctrl.attachment_intake_context();
    let _ = ctrl.handle_intent(AgentIntent::StageAttachments {
        target_key: in_flight_key,
        images: Vec::new(),
        documents: vec![sample_doc("follow.txt", "/tmp/follow.txt")],
        notice: None,
    });
    let _ = ctrl.handle_event(AgentEvent::Sent {
        thread: "t-3".into(),
        turn: 1,
    });
    let after_sent = ctrl.render_snapshot();
    assert_eq!(after_sent.staged_documents.len(), 1);
    assert_eq!(after_sent.staged_documents[0].name, "follow.txt");

    let _ = act(&mut ctrl, ThreadAction::Open("t-1".into()));
    let _ = ctrl.handle_event(AgentEvent::Resumed(super::types::ResumedThread {
        access_source: None,
        current_turn: None,
        needs_history: false,
        suggestion: None,
        parent: None,
        side: None,
        earlier_tasks: Vec::new(),
        thread: "t-1".into(),
        title: "First".into(),
        cwd: "/home/person".into(),
        instance: None,
        harness_name: None,
        model: None,
        effort: None,
        switches: Default::default(),
        mode: None,
        working: false,
        session_instance: None,
        pending_move: None,
        moves: Vec::new(),
        turns: Vec::new(),
    }));
    let restored = ctrl.render_snapshot();
    assert_eq!(restored.staged_images.len(), 1);
    assert_eq!(restored.staged_documents.len(), 1);

    let open_effects = ctrl.handle_intent(AgentIntent::OpenDocument("/tmp/spec.pdf".into()));
    assert!(
        open_effects
            .iter()
            .any(|e| matches!(e, AgentEffect::OpenFile(p) if p == "/tmp/spec.pdf"))
    );

    let _ = ctrl.handle_intent(AgentIntent::ClearAttachments);
    let cleared = ctrl.render_snapshot();
    assert!(cleared.staged_images.is_empty());
    assert!(cleared.staged_documents.is_empty());
}

#[test]
fn files_in_progress_only_block_their_draft_until_its_last_transfer_finishes() {
    use super::DraftIntake;
    for reference_first in [true, false] {
        let mut ctrl = controller_with_two_threads();
        ctrl.handle_intent(AgentIntent::DraftChanged("Keep this note".into()));
        let elsewhere = ctrl.track_intake("t-2", DraftIntake::PasteFiles);
        assert_eq!(ctrl.render_snapshot().intake_progress, None);
        let first = ctrl.track_intake("t-1", DraftIntake::PasteFiles);
        assert!(!ctrl.file_picker_open());
        let second = ctrl.track_intake("t-1", DraftIntake::Reference);
        assert!(ctrl.file_picker_open());
        let (completed, pending, remaining) = if reference_first {
            (second, first, "Preparing files…")
        } else {
            (first, second, "Inserting paths…")
        };
        assert_eq!(ctrl.render_snapshot().send_blocker(), Some("Preparing files…"));
        drop(completed);
        assert_eq!(ctrl.file_picker_open(), !reference_first);
        let effects = ctrl.handle_intent(AgentIntent::Enter);
        assert!(
            !effects
                .iter()
                .any(|e| matches!(e, AgentEffect::SendLeverCommand(AgentCommand::Send { .. })))
        );
        let snap = ctrl.render_snapshot();
        assert_eq!(snap.send_blocker(), Some(remaining));
        assert_eq!(snap.draft, "Keep this note");
        assert!(!snap.state.sending());
        drop(pending);
        assert!(!ctrl.file_picker_open());
        assert!(ctrl.render_snapshot().intake_progress.is_none());
        assert!(ctrl.render_snapshot().send_blocker().is_none());
        assert!(
            ctrl.handle_intent(AgentIntent::Enter)
                .iter()
                .any(|e| matches!(e, AgentEffect::SendLeverCommand(AgentCommand::Send { .. })))
        );
        drop(elsewhere);
    }
}

#[test]
fn composer_attachments_enforce_combined_six_image_and_six_document_caps() {
    use super::controller::{QuoteTarget, StagedDocument, StagedImage};

    let mut ctrl = controller_with_two_threads();
    let make_img = |label: &str| StagedImage {
        id: 0,
        mime_type: "image/png".into(),
        width: 4,
        height: 4,
        label: Some(label.into()),
        data_base64: "iVBORw0KGgo=".into(),
        source_path: None,
    };

    for idx in 0..4 {
        let _ = ctrl.handle_intent(AgentIntent::AddQuote(Box::new(crate::agent::controller::QuoteInput {
            at: crate::agent::controller::QuoteAt::Chosen(QuoteTarget::Thread("t-1".into())),
            preview: String::new(),
            markdown: String::new(),
            is_code: false,
            code_language: None,
            comment: format!("q{idx}"),
            source: None,
            images: vec![make_img(&format!("q{idx}.png"))],
        })));
    }
    let _ = ctrl.handle_intent(AgentIntent::StageAttachments {
        target_key: "t-1".into(),
        images: vec![make_img("c1.png"), make_img("c2.png"), make_img("c3.png")],
        documents: (0..8)
            .map(|idx| StagedDocument {
                id: 0,
                name: format!("d{idx}.txt"),
                path: format!("/tmp/d{idx}.txt"),
                canonical_path: format!("/tmp/d{idx}.txt"),
                size: Some(10),
            })
            .collect(),
        notice: None,
    });
    let snap = ctrl.render_snapshot();
    assert_eq!(snap.staged_images.len(), 2);
    assert_eq!(snap.staged_documents.len(), 6);
    let notice = snap.attachment_notice.unwrap();
    assert!(notice.contains("c3.png"), "{notice}");
    assert!(notice.contains("d6.txt") && notice.contains("1 more"), "{notice}");
    assert!(!notice.contains("/tmp/") && !notice.contains("c1.png"));
}

#[test]
fn composer_attachments_drop_deleted_thread_renumber_rapid_clipboard_images_and_dedup_canonical_docs() {
    use super::controller::{StagedDocument, StagedImage};

    let mut ctrl = controller_with_two_threads();
    let clip_img = || StagedImage {
        id: 0,
        mime_type: "image/png".into(),
        width: 4,
        height: 4,
        label: Some("image.png".into()),
        data_base64: "iVBORw0KGgo=".into(),
        source_path: None,
    };

    let _ = ctrl.handle_intent(AgentIntent::StageAttachments {
        target_key: "t-1".into(),
        images: vec![clip_img()],
        documents: vec![StagedDocument {
            id: 0,
            name: "link.pdf".into(),
            path: "/tmp/link.pdf".into(),
            canonical_path: "/tmp/real.pdf".into(),
            size: Some(42),
        }],
        notice: None,
    });
    let _ = ctrl.handle_intent(AgentIntent::StageAttachments {
        target_key: "t-1".into(),
        images: vec![clip_img()],
        documents: vec![StagedDocument {
            id: 0,
            name: "real.pdf".into(),
            path: "/tmp/real.pdf".into(),
            canonical_path: "/tmp/real.pdf".into(),
            size: Some(42),
        }],
        notice: None,
    });
    let snap = ctrl.render_snapshot();
    assert_eq!(snap.staged_images.len(), 2);
    assert_eq!(snap.staged_images[0].label.as_deref(), Some("image.png"));
    assert_eq!(snap.staged_images[1].label.as_deref(), Some("image-2.png"));
    assert_eq!(snap.staged_documents.len(), 1);

    let _ = ctrl.handle_intent(AgentIntent::StageAttachments {
        target_key: "t-deleted".into(),
        images: vec![clip_img()],
        documents: Vec::new(),
        notice: Some("stale notice".into()),
    });
    assert!(!ctrl.render_snapshot().draft_threads.contains("t-deleted"));
    assert_ne!(
        ctrl.render_snapshot().attachment_notice.as_deref(),
        Some("stale notice")
    );
}

#[test]
fn blank_new_thread_rapid_pastes_and_typing_during_intake_share_one_unsent_draft() {
    use super::controller::StagedImage;

    let mut ctrl = connected_controller();
    let (key_before, _) = ctrl.attachment_intake_context();
    assert!(key_before.starts_with("draft:"));

    let clip_img = || StagedImage {
        id: 0,
        mime_type: "image/png".into(),
        width: 4,
        height: 4,
        label: Some("image.png".into()),
        data_base64: "iVBORw0KGgo=".into(),
        source_path: None,
    };

    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("please inspect these".into()));
    assert!(ctrl.matches_draft_target(&key_before));

    let _ = ctrl.handle_intent(AgentIntent::StageAttachments {
        target_key: key_before.clone(),
        images: vec![clip_img()],
        documents: Vec::new(),
        notice: None,
    });
    let _ = ctrl.handle_intent(AgentIntent::StageAttachments {
        target_key: key_before,
        images: vec![clip_img()],
        documents: Vec::new(),
        notice: Some("Skipped 1 folder or special file".into()),
    });

    let snap = ctrl.render_snapshot();
    assert_eq!(snap.unsent_threads.len(), 1);
    assert_eq!(snap.staged_images.len(), 2);
    assert_eq!(snap.staged_images[0].label.as_deref(), Some("image.png"));
    assert_eq!(snap.staged_images[1].label.as_deref(), Some("image-2.png"));
    assert_eq!(
        snap.attachment_notice.as_deref(),
        Some("Skipped 1 folder or special file")
    );

    let mut ctrl2 = controller_with_two_threads();
    let _ = act(&mut ctrl2, ThreadAction::New);
    let (new_draft_key, _) = ctrl2.attachment_intake_context();
    assert!(new_draft_key.starts_with("draft:"));
    let _ = act(&mut ctrl2, ThreadAction::Open("t-1".into()));
    let _ = ctrl2.handle_intent(AgentIntent::StageAttachments {
        target_key: new_draft_key.clone(),
        images: vec![clip_img()],
        documents: Vec::new(),
        notice: None,
    });
    assert!(
        ctrl2
            .render_snapshot()
            .unsent_threads
            .iter()
            .any(|d| d.id == new_draft_key)
    );

    let _ = act(&mut ctrl2, ThreadAction::DiscardDraft(new_draft_key.clone()));
    let _ = ctrl2.handle_intent(AgentIntent::StageAttachments {
        target_key: new_draft_key.clone(),
        images: vec![clip_img()],
        documents: Vec::new(),
        notice: None,
    });
    assert!(
        !ctrl2
            .render_snapshot()
            .unsent_threads
            .iter()
            .any(|d| d.id == new_draft_key)
    );
}

#[test]
fn pending_intake_from_sent_draft_lands_on_resulting_thread() {
    use super::controller::StagedImage;

    let mut ctrl = controller_with_two_threads();
    let _ = act(&mut ctrl, ThreadAction::New);
    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("hello from draft".into()));
    let (draft_key, _) = ctrl.attachment_intake_context();
    assert!(draft_key.starts_with("draft:"));

    let _ = ctrl.handle_intent(AgentIntent::Enter);
    let _ = ctrl.handle_event(AgentEvent::Sent {
        thread: "t-3".into(),
        turn: 1,
    });
    assert_eq!(ctrl.state().thread(), Some("t-3"));
    assert!(ctrl.matches_draft_target(&draft_key));

    let img = StagedImage {
        id: 0,
        mime_type: "image/png".into(),
        width: 4,
        height: 4,
        label: Some("image.png".into()),
        data_base64: "iVBORw0KGgo=".into(),
        source_path: None,
    };
    let _ = ctrl.handle_intent(AgentIntent::StageAttachments {
        target_key: draft_key.clone(),
        images: vec![img.clone()],
        documents: Vec::new(),
        notice: Some("Skipped 1 unsupported file".into()),
    });

    let snap = ctrl.render_snapshot();
    assert_eq!(snap.staged_images.len(), 1);
    assert_eq!(snap.staged_images[0].label.as_deref(), Some("image.png"));
    assert_eq!(snap.attachment_notice.as_deref(), Some("Skipped 1 unsupported file"));
    assert!(snap.unsent_threads.is_empty());

    let _ = ctrl.handle_event(AgentEvent::Lifecycle {
        thread: "t-3".into(),
        deleted: true,
        warning: None,
        announced: false,
    });
    let _ = ctrl.handle_intent(AgentIntent::StageAttachments {
        target_key: draft_key,
        images: vec![img],
        documents: Vec::new(),
        notice: None,
    });
    assert!(ctrl.render_snapshot().staged_images.is_empty());
}

fn titled_threads(titles: &[(&str, &str)]) -> AgentEvent {
    AgentEvent::Threads {
        threads: titles
            .iter()
            .map(|(thread, title)| listed_thread(thread, title, "/home/person"))
            .collect(),
        finished: false,
    }
}

#[test]
fn fulcrum_is_told_the_title_of_each_thread_whose_ask_waits_once_and_again_when_it_changes() {
    use super::controller::RootOp;
    let titles = |effects: Vec<AgentEffect>| -> Vec<(String, String)> {
        effects
            .into_iter()
            .filter_map(|effect| match effect {
                AgentEffect::Root(RootOp::ThreadTitle(thread, title)) => Some((thread, title)),
                _ => None,
            })
            .collect()
    };
    let mut ctrl = connected_controller();
    assert!(titles(ctrl.handle_event(titled_threads(&[("t-1", "Set up the printer"), ("t-2", "Tidy")]))).is_empty());

    assert_eq!(
        titles(ctrl.handle_intent(AgentIntent::AsksWaiting(vec!["t-1".into()]))),
        [("t-1".to_string(), "Set up the printer".to_string())]
    );
    assert!(titles(ctrl.handle_event(titled_threads(&[("t-1", "Set up the printer"), ("t-2", "Tidy")]))).is_empty());
    assert_eq!(
        titles(ctrl.handle_event(titled_threads(&[("t-1", "Print a test page"), ("t-2", "Tidy up")]))),
        [("t-1".to_string(), "Print a test page".to_string())]
    );
    assert_eq!(
        titles(ctrl.handle_intent(AgentIntent::AsksWaiting(vec!["t-1".into(), "t-3".into()]))),
        [("t-1".to_string(), "Print a test page".to_string())],
        "Fulcrum is told again with each word of the asks waiting, and of no thread without a title"
    );
    assert_eq!(
        titles(ctrl.handle_event(titled_threads(&[("t-1", "  ")]))),
        [("t-1".to_string(), String::new())],
        "a title gone is told as none"
    );
}

#[test]
fn unusable_instance_skips_fetch_syncs_placeholder_blocks_send_and_allows_model_move() {
    use super::types::ResumedThread;
    use crowbar_protocol::lever::{
        HarnessInstanceConfig, HarnessInstanceStatus, HarnessKind, InstanceModelsConfig, InstanceState,
        InstancesSnapshot,
    };

    let make_inst =
        |id: &str, kind: HarnessKind, name: &str, enabled: bool, state: InstanceState| HarnessInstanceStatus {
            config: HarnessInstanceConfig {
                id: id.into(),
                kind,
                name: name.into(),
                accent: "#49D7E8".into(),
                enabled,
                program: id.into(),
                config_dir: None,
                args: Vec::new(),
                env: Default::default(),
                sensitive_env: Vec::new(),
                free_hosted_models: id == "opencode",
                background_compaction: None,
                prompt_suggestions: true,
                models: InstanceModelsConfig::default(),
                watch_paths: Vec::new(),
            },
            builtin: true,
            installed: true,
            state,
            version: None,
            signed_in_as: None,
            state_detail: None,
            sensitive_env_set: Vec::new(),
            keyring_locked: false,
        };

    let mut ctrl = connected_controller();
    let _ = ctrl.handle_intent(AgentIntent::DrawerOpened);
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::Open("t-off".into())));
    let _ = ctrl.handle_event(AgentEvent::Resumed(ResumedThread {
        access_source: None,
        current_turn: None,
        needs_history: false,
        suggestion: None,
        parent: None,
        side: None,
        earlier_tasks: Vec::new(),
        thread: "t-off".into(),
        title: "Work".into(),
        cwd: "/tmp".into(),
        instance: Some("claude-work".into()),
        session_instance: Some("claude-work".into()),
        harness_name: Some("Claude Work".into()),
        model: Some("claude-opus-4-7".into()),
        effort: None,
        switches: Default::default(),
        mode: Some("ask-first".into()),
        working: false,
        pending_move: None,
        moves: Vec::new(),
        turns: Vec::new(),
    }));

    let effects = ctrl.handle_event(AgentEvent::Instances(InstancesSnapshot {
        copy_retention: Default::default(),
        project_delegation: vec![],
        delegation: Default::default(),
        instances: vec![
            make_inst(
                "opencode",
                HarnessKind::OpenCode,
                "OpenCode",
                true,
                InstanceState::SignedIn,
            ),
            make_inst(
                "claude-work",
                HarnessKind::ClaudeCode,
                "Claude Work",
                false,
                InstanceState::Off,
            ),
        ],
        new_thread: Default::default(),
        last_pick: Default::default(),
        titles: Default::default(),
        settings_path: None,
        settings_error: None,
    }));
    assert!(!has_command(&effects, |cmd| matches!(
        cmd,
        AgentCommand::FetchModes { instance: Some(id), .. } if id == "claude-work"
    )));
    assert_eq!(
        ctrl.composer_placeholder(),
        "Claude Work is off — pick another harness below to continue"
    );
    assert!(effects.contains(&AgentEffect::SetComposerPlaceholder(
        "Claude Work is off — pick another harness below to continue".into()
    )));

    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("hello".into()));
    let effects = ctrl.handle_intent(AgentIntent::Enter);
    assert!(!has_command(&effects, |cmd| matches!(cmd, AgentCommand::Send { .. })));

    let effects = ctrl.handle_intent(AgentIntent::DraftChanged("/model ".into()));
    assert!(has_command(&effects, |cmd| matches!(
        cmd,
        AgentCommand::FetchModes { instance: Some(id), .. } if id == "opencode"
    )));

    let mut oc_offer = sample_offer();
    oc_offer.instance = Some("opencode".into());
    let _ = ctrl.handle_event(AgentEvent::Catalog {
        scope: ctrl.state().catalog_scope(),
        instance: Some("opencode".into()),
        reply: Box::new(AgentEvent::Offer(oc_offer)),
    });

    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("/model opencode:acme/large".into()));
    let effects = ctrl.handle_intent(AgentIntent::Enter);
    assert!(has_command(&effects, |cmd| matches!(
        cmd,
        AgentCommand::SetModel {
            thread,
            instance: Some(inst),
            model,
        } if thread == "t-off" && inst == "opencode" && model == "acme/large"
    )));
    assert_eq!(ctrl.state().thread_instance(), Some("claude-work"));

    let effects = ctrl.handle_event(AgentEvent::ModelSet {
        thread: "t-off".into(),
        instance: Some("opencode".into()),
        harness_name: Some("OpenCode".into()),
        model: "acme/large".into(),
        mode: Some("ask-first".into()),
    });
    assert_eq!(ctrl.state().thread_instance(), Some("opencode"));
    assert!(ctrl.state().can_send());
    assert_eq!(ctrl.composer_placeholder(), "Ask the Agent. / for commands");
    assert!(effects.contains(&AgentEffect::SetComposerPlaceholder(
        "Ask the Agent. / for commands".into()
    )));
}

#[test]
fn new_thread_sent_sets_session_instance_so_cancel_move_works() {
    use crowbar_protocol::lever::{
        HarnessInstanceConfig, HarnessInstanceStatus, HarnessKind, InstanceModelsConfig, InstanceState,
        InstancesSnapshot, PendingMoveWire,
    };

    let make_inst = |id: &str, kind: HarnessKind, name: &str| HarnessInstanceStatus {
        config: HarnessInstanceConfig {
            id: id.into(),
            kind,
            name: name.into(),
            accent: "#49D7E8".into(),
            enabled: true,
            program: id.into(),
            config_dir: None,
            args: Vec::new(),
            env: Default::default(),
            sensitive_env: Vec::new(),
            free_hosted_models: id == "opencode",
            background_compaction: None,
            prompt_suggestions: true,
            models: InstanceModelsConfig::default(),
            watch_paths: Vec::new(),
        },
        builtin: true,
        installed: true,
        state: InstanceState::SignedIn,
        version: None,
        signed_in_as: Some("person@example.org".into()),
        state_detail: None,
        sensitive_env_set: Vec::new(),
        keyring_locked: false,
    };

    let mut ctrl = connected_controller();
    let _ = ctrl.handle_event(AgentEvent::Instances(InstancesSnapshot {
        copy_retention: Default::default(),
        project_delegation: vec![],
        delegation: Default::default(),
        instances: vec![
            make_inst("opencode", HarnessKind::OpenCode, "OpenCode"),
            make_inst("claude-code", HarnessKind::ClaudeCode, "Claude Code"),
        ],
        new_thread: Default::default(),
        last_pick: Default::default(),
        titles: Default::default(),
        settings_path: None,
        settings_error: None,
    }));
    let _ = ctrl.handle_event(AgentEvent::Sent {
        thread: "t-fresh".into(),
        turn: 1,
    });
    assert_eq!(ctrl.state().thread_instance(), Some("opencode"));
    assert_eq!(ctrl.state().session_instance(), Some("opencode"));

    let _ = ctrl.handle_event(AgentEvent::Done {
        thread: "t-fresh".into(),
        turn: 1,
    });
    let _ = ctrl.handle_event(AgentEvent::ThreadUpdated {
        access_source: None,
        thread: "t-fresh".into(),
        title: None,
        cwd: None,
        instance: Some("claude-code".into()),
        session_instance: None,
        harness_name: Some("Claude Code".into()),
        mode: Some("ask-first".into()),
        model: Some("claude-sonnet-4-6".into()),
        effort: None,
        switches: Default::default(),
        pending_move: Some(Some(PendingMoveWire {
            from_instance: "opencode".into(),
            from_harness_name: "OpenCode".into(),
            from_kind: Some(HarnessKind::OpenCode),
            from_accent: None,
            from_model: Some("acme/large".into()),
            to_instance: "claude-code".into(),
            to_harness_name: "Claude Code".into(),
            to_kind: Some(HarnessKind::ClaudeCode),
            to_accent: None,
            to_model: Some("claude-sonnet-4-6".into()),
            mode_changed_to: None,
            pre_pending_mode: Some("ask-first".into()),
        })),
    });
    assert_eq!(ctrl.state().session_instance(), Some("opencode"));
    assert_eq!(
        ctrl.state().pending_move().map(|p| p.from_instance.as_str()),
        Some("opencode")
    );
}

#[test]
fn ambiguous_slash_model_refuses_on_enter_until_user_navigates_menu() {
    use crowbar_protocol::lever::{
        HarnessInstanceConfig, HarnessInstanceStatus, HarnessKind, InstanceModelsConfig, InstanceState,
        InstancesSnapshot,
    };

    let make_inst = |id: &str, kind: HarnessKind, name: &str| HarnessInstanceStatus {
        config: HarnessInstanceConfig {
            id: id.into(),
            kind,
            name: name.into(),
            accent: "#49D7E8".into(),
            enabled: true,
            program: id.into(),
            config_dir: None,
            args: Vec::new(),
            env: Default::default(),
            sensitive_env: Vec::new(),
            free_hosted_models: id == "opencode",
            background_compaction: None,
            prompt_suggestions: true,
            models: InstanceModelsConfig::default(),
            watch_paths: Vec::new(),
        },
        builtin: true,
        installed: true,
        state: InstanceState::SignedIn,
        version: None,
        signed_in_as: Some("person@example.org".into()),
        state_detail: None,
        sensitive_env_set: Vec::new(),
        keyring_locked: false,
    };

    let mut ctrl = connected_controller();
    let _ = ctrl.handle_intent(AgentIntent::DrawerOpened);
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::New));
    let _ = ctrl.handle_event(AgentEvent::Instances(InstancesSnapshot {
        copy_retention: Default::default(),
        project_delegation: vec![],
        delegation: Default::default(),
        instances: vec![
            make_inst("opencode", HarnessKind::OpenCode, "OpenCode"),
            make_inst("claude-code", HarnessKind::ClaudeCode, "Claude Code"),
        ],
        new_thread: Default::default(),
        last_pick: Default::default(),
        titles: Default::default(),
        settings_path: None,
        settings_error: None,
    }));
    let _ = ctrl.handle_event(AgentEvent::Sent {
        thread: "t-ambig".into(),
        turn: 1,
    });
    let _ = ctrl.handle_event(AgentEvent::Done {
        thread: "t-ambig".into(),
        turn: 1,
    });
    let shared_model = ModelInfo {
        auto_unavailable: false,
        id: "shared/opus".into(),
        name: "Shared Opus".into(),
        provider: Some("acme".into()),
        provider_name: Some("Acme".into()),
        starred: false,
        added: false,
        switches: Default::default(),
    };
    let gemini_pro = ModelInfo {
        auto_unavailable: false,
        id: "gemini-pro".into(),
        name: "Gemini Pro".into(),
        provider: Some("acme".into()),
        provider_name: Some("Acme".into()),
        starred: false,
        added: false,
        switches: Default::default(),
    };
    let gemini_exact = ModelInfo {
        auto_unavailable: false,
        id: "gemini".into(),
        name: "Gemini".into(),
        provider: Some("acme".into()),
        provider_name: Some("Acme".into()),
        starred: false,
        added: false,
        switches: Default::default(),
    };
    let _ = ctrl.handle_event(AgentEvent::Offer(Offer {
        instance: Some("opencode".into()),
        supported: true,
        models: vec![shared_model.clone(), gemini_pro],
        default_model: Some("gemini-pro".into()),
        free_hosted_models: false,
        access_source: None,
        requires_mode: false,
        modes: Vec::new(),
        steering: true,
    }));
    let _ = ctrl.handle_event(AgentEvent::Offer(Offer {
        instance: Some("claude-code".into()),
        supported: true,
        models: vec![shared_model, gemini_exact],
        default_model: Some("shared/opus".into()),
        free_hosted_models: false,
        access_source: None,
        requires_mode: false,
        modes: Vec::new(),
        steering: true,
    }));
    let _ = ctrl.handle_event(AgentEvent::ModelSet {
        thread: "t-ambig".into(),
        model: "gemini-pro".into(),
        instance: Some("opencode".into()),
        harness_name: Some("OpenCode".into()),
        mode: None,
    });

    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("/model gemini".into()));
    let exact_effects = ctrl.handle_intent(AgentIntent::Enter);
    assert!(
        has_command(&exact_effects, |cmd| matches!(
            cmd,
            AgentCommand::SetModel {
                thread,
                instance: Some(inst),
                model,
            } if thread == "t-ambig" && inst == "claude-code" && model == "gemini"
        )),
        "a unique exact model match must win on Enter over a highlighted current prefix match: {exact_effects:?}"
    );

    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("/model sha".into()));
    let prefix_effects = ctrl.handle_intent(AgentIntent::Enter);
    assert!(
        has_command(&prefix_effects, |cmd| matches!(
            cmd,
            AgentCommand::SetModel {
                thread,
                instance: Some(_),
                model,
            } if thread == "t-ambig" && model == "shared/opus"
        )),
        "typing a non-exact prefix and pressing Enter must still pick the highlighted row: {prefix_effects:?}"
    );

    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("/model shared/opus".into()));
    let effects = ctrl.handle_intent(AgentIntent::Enter);
    assert!(
        !has_command(&effects, |cmd| matches!(cmd, AgentCommand::SetModel { .. })),
        "typing an ambiguous exact model ID and pressing Enter without navigating must refuse rather than silently picking row 0"
    );
    assert!(ctrl.state().error().is_some());

    let _ = ctrl.handle_intent(AgentIntent::StepMenu(1));
    let effects = ctrl.handle_intent(AgentIntent::Enter);
    assert!(
        has_command(&effects, |cmd| matches!(
            cmd,
            AgentCommand::SetModel {
                thread,
                instance: Some(_),
                model,
            } if thread == "t-ambig" && model == "shared/opus"
        )),
        "explicitly navigating the menu and pressing Enter must select the highlighted harness model: {effects:?}"
    );
}

#[test]
fn target_instance_change_clears_cached_commands_and_stale_move_event_keeps_session() {
    use super::types::{CommandInfo, ResumedThread};
    use crowbar_protocol::lever::{
        HarnessInstanceConfig, HarnessInstanceStatus, HarnessKind, InstanceModelsConfig, InstanceState,
        InstancesSnapshot, PendingMoveWire, ThreadMoveWire,
    };

    let make_inst = |id: &str, kind: HarnessKind, name: &str| HarnessInstanceStatus {
        config: HarnessInstanceConfig {
            id: id.into(),
            kind,
            name: name.into(),
            accent: "#49D7E8".into(),
            enabled: true,
            program: id.into(),
            config_dir: None,
            args: Vec::new(),
            env: Default::default(),
            sensitive_env: Vec::new(),
            free_hosted_models: id == "opencode",
            background_compaction: None,
            prompt_suggestions: true,
            models: InstanceModelsConfig::default(),
            watch_paths: Vec::new(),
        },
        builtin: true,
        installed: true,
        state: InstanceState::SignedIn,
        version: None,
        signed_in_as: Some("person@example.org".into()),
        state_detail: None,
        sensitive_env_set: Vec::new(),
        keyring_locked: false,
    };

    let mut ctrl = connected_controller();
    let _ = ctrl.handle_intent(AgentIntent::DrawerOpened);
    let _ = ctrl.handle_event(AgentEvent::Instances(InstancesSnapshot {
        copy_retention: Default::default(),
        project_delegation: vec![],
        delegation: Default::default(),
        instances: vec![
            make_inst("opencode", HarnessKind::OpenCode, "OpenCode"),
            make_inst("claude-code", HarnessKind::ClaudeCode, "Claude Code"),
        ],
        new_thread: Default::default(),
        last_pick: Default::default(),
        titles: Default::default(),
        settings_path: None,
        settings_error: None,
    }));
    let _ = ctrl.handle_intent(AgentIntent::Action(ThreadAction::Open("t-cmd".into())));
    let _ = ctrl.handle_event(AgentEvent::Resumed(ResumedThread {
        access_source: None,
        current_turn: None,
        needs_history: false,
        suggestion: None,
        parent: None,
        side: None,
        earlier_tasks: Vec::new(),
        thread: "t-cmd".into(),
        title: "Commands".into(),
        cwd: "/tmp".into(),
        instance: Some("opencode".into()),
        session_instance: Some("opencode".into()),
        harness_name: Some("OpenCode".into()),
        mode: Some("ask-first".into()),
        model: Some("a/m1".into()),
        effort: None,
        switches: Default::default(),
        pending_move: None,
        moves: Vec::new(),
        working: false,
        turns: Vec::new(),
    }));
    let _ = ctrl.handle_intent(AgentIntent::DraftChanged("/".into()));
    let _ = ctrl.handle_event(AgentEvent::Commands {
        thread: Some("t-cmd".into()),
        instance: Some("opencode".into()),
        commands: vec![CommandInfo {
            kind: Default::default(),
            name: "compact".into(),
            description: "Compact session".into(),
            hint: None,
        }],
        known: true,
    });
    assert_eq!(ctrl.state().harness_commands().len(), 1);
    let _ = ctrl.handle_intent(AgentIntent::DraftChanged(String::new()));

    let _ = ctrl.handle_event(AgentEvent::ModelSet {
        thread: "t-cmd".into(),
        model: "claude-sonnet-4-6".into(),
        instance: Some("claude-code".into()),
        harness_name: Some("Claude Code".into()),
        mode: Some("ask-first".into()),
    });
    assert!(
        ctrl.state().harness_commands().is_empty(),
        "ModelSet changing target instance must clear thread_commands immediately before ThreadUpdated arrives"
    );

    let _ = ctrl.handle_event(AgentEvent::ThreadUpdated {
        access_source: None,
        thread: "t-cmd".into(),
        title: None,
        cwd: None,
        instance: Some("claude-code".into()),
        session_instance: Some("opencode".into()),
        harness_name: Some("Claude Code".into()),
        mode: Some("ask-first".into()),
        model: Some("claude-sonnet-4-6".into()),
        effort: None,
        switches: Default::default(),
        pending_move: Some(Some(PendingMoveWire {
            from_instance: "opencode".into(),
            from_harness_name: "OpenCode".into(),
            from_kind: Some(HarnessKind::OpenCode),
            from_accent: None,
            from_model: Some("a/m1".into()),
            to_instance: "claude-code".into(),
            to_harness_name: "Claude Code".into(),
            to_kind: Some(HarnessKind::ClaudeCode),
            to_accent: None,
            to_model: Some("claude-sonnet-4-6".into()),
            mode_changed_to: None,
            pre_pending_mode: Some("ask-first".into()),
        })),
    });
    let _ = ctrl.handle_event(AgentEvent::Commands {
        thread: Some("t-cmd".into()),
        instance: Some("opencode".into()),
        commands: vec![CommandInfo {
            kind: Default::default(),
            name: "stale".into(),
            description: "Stale from opencode".into(),
            hint: None,
        }],
        known: true,
    });
    assert!(
        ctrl.state().harness_commands().is_empty(),
        "late per-thread Commands event from previous instance must be ignored"
    );

    let fetch_b = ctrl.handle_intent(AgentIntent::DraftChanged("/".into()));
    assert!(
        has_command(&fetch_b, |cmd| matches!(
            cmd,
            AgentCommand::FetchCommands { thread: Some(t), .. } if t == "t-cmd"
        )),
        "opening slash menu after target switch must re-fetch commands for the new target: {fetch_b:?}"
    );
    let _ = ctrl.handle_intent(AgentIntent::DraftChanged(String::new()));

    let _ = ctrl.handle_event(AgentEvent::ModelSet {
        thread: "t-cmd".into(),
        model: "a/m1".into(),
        instance: Some("opencode".into()),
        harness_name: Some("OpenCode".into()),
        mode: Some("ask-first".into()),
    });
    let _ = ctrl.handle_event(AgentEvent::ThreadUpdated {
        access_source: None,
        thread: "t-cmd".into(),
        title: None,
        cwd: None,
        instance: Some("opencode".into()),
        session_instance: Some("opencode".into()),
        harness_name: Some("OpenCode".into()),
        mode: Some("ask-first".into()),
        model: Some("a/m1".into()),
        effort: None,
        switches: Default::default(),
        pending_move: Some(None),
    });
    let fetch_back = ctrl.handle_intent(AgentIntent::DraftChanged("/".into()));
    assert!(
        has_command(&fetch_back, |cmd| matches!(
            cmd,
            AgentCommand::FetchCommands { thread: Some(t), .. } if t == "t-cmd"
        )),
        "cancelling a pending move back to the original instance must re-fetch commands: {fetch_back:?}"
    );

    let _ = ctrl.handle_event(AgentEvent::ThreadMoved {
        thread: "t-cmd".into(),
        moved: ThreadMoveWire {
            turn: 3,
            from_instance: "opencode".into(),
            from_harness_name: "OpenCode".into(),
            from_kind: Some(HarnessKind::OpenCode),
            from_accent: None,
            from_model: Some("a/m1".into()),
            to_instance: "claude-code".into(),
            to_harness_name: "Claude Code".into(),
            to_kind: Some(HarnessKind::ClaudeCode),
            to_accent: None,
            to_model: Some("claude-sonnet-4-6".into()),
            mode_changed_to: None,
            failed: false,
            error: None,
        },
    });
    assert_eq!(ctrl.state().session_instance(), Some("claude-code"));

    let _ = ctrl.handle_event(AgentEvent::ThreadMoved {
        thread: "t-cmd".into(),
        moved: ThreadMoveWire {
            turn: 2,
            from_instance: "opencode".into(),
            from_harness_name: "OpenCode".into(),
            from_kind: Some(HarnessKind::OpenCode),
            from_accent: None,
            from_model: Some("a/m1".into()),
            to_instance: "other-acp".into(),
            to_harness_name: "Other ACP".into(),
            to_kind: Some(HarnessKind::Acp),
            to_accent: None,
            to_model: None,
            mode_changed_to: None,
            failed: false,
            error: None,
        },
    });
    assert_eq!(
        ctrl.state().session_instance(),
        Some("claude-code"),
        "an older ThreadMoved turn update must not overwrite the newer session_instance"
    );
}

#[test]
fn a_removed_quote_goes_back_where_it_was_until_the_person_sends_or_moves_on() {
    let mut ctrl = controller_with_two_threads();
    for words in ["first", "second", "third"] {
        let _ = ctrl.handle_intent(AgentIntent::AddQuote(Box::new(crate::agent::controller::QuoteInput {
            preview: words.into(),
            markdown: words.into(),
            is_code: false,
            code_language: None,
            comment: String::new(),
            ..Default::default()
        })));
    }
    let staged = |ctrl: &AgentController| -> Vec<String> {
        ctrl.render_snapshot()
            .staged_quotes
            .iter()
            .map(|quote| quote.preview.clone())
            .collect()
    };
    let second = ctrl.render_snapshot().staged_quotes[1].id;

    let _ = ctrl.handle_intent(AgentIntent::RemoveQuote {
        id: second,
        comment: None,
    });
    assert_eq!(staged(&ctrl), ["first", "third"]);
    assert_eq!(ctrl.render_snapshot().removed_quotes, 1);
    let effects = ctrl.handle_intent(AgentIntent::RestoreQuotes);
    assert!(effects.iter().any(|e| matches!(e, AgentEffect::NotifyDrawer)));
    assert_eq!(staged(&ctrl), ["first", "second", "third"]);
    assert_eq!(ctrl.render_snapshot().removed_quotes, 0);
    assert!(ctrl.handle_intent(AgentIntent::RestoreQuotes).is_empty());

    let _ = ctrl.handle_intent(AgentIntent::ClearQuotes);
    assert!(staged(&ctrl).is_empty());
    assert_eq!(ctrl.render_snapshot().removed_quotes, 3);
    let _ = ctrl.handle_intent(AgentIntent::RestoreQuotes);
    assert_eq!(staged(&ctrl), ["first", "second", "third"]);

    let _ = ctrl.handle_intent(AgentIntent::ClearQuotes);
    let _ = ctrl.handle_intent(AgentIntent::ForgetRemovedQuotes);
    assert_eq!(ctrl.render_snapshot().removed_quotes, 0);
    assert!(ctrl.handle_intent(AgentIntent::RestoreQuotes).is_empty());
    assert!(staged(&ctrl).is_empty());
}

#[test]
fn a_removed_quote_is_no_longer_offered_back_once_another_thread_has_been_in_front() {
    use super::types::ResumedThread;

    let mut ctrl = controller_with_two_threads();
    let resumed = |thread: &str| {
        AgentEvent::Resumed(ResumedThread {
            access_source: None,
            current_turn: None,
            needs_history: false,
            suggestion: None,
            parent: None,
            side: None,
            earlier_tasks: Vec::new(),
            thread: thread.into(),
            title: thread.into(),
            cwd: String::new(),
            instance: None,
            harness_name: None,
            model: None,
            effort: None,
            switches: Default::default(),
            mode: None,
            working: false,
            session_instance: None,
            pending_move: None,
            moves: Vec::new(),
            turns: Vec::new(),
        })
    };
    let _ = ctrl.handle_intent(AgentIntent::AddQuote(Box::new(crate::agent::controller::QuoteInput {
        preview: "first".into(),
        markdown: "first".into(),
        is_code: false,
        code_language: None,
        comment: String::new(),
        ..Default::default()
    })));
    let _ = ctrl.handle_intent(AgentIntent::ClearQuotes);
    assert_eq!(ctrl.render_snapshot().removed_quotes, 1);

    let _ = act(&mut ctrl, ThreadAction::Open("t-2".into()));
    let _ = ctrl.handle_event(resumed("t-2"));
    assert_eq!(ctrl.state().thread(), Some("t-2"));
    assert_eq!(ctrl.render_snapshot().removed_quotes, 0);

    let _ = act(&mut ctrl, ThreadAction::Open("t-1".into()));
    let _ = ctrl.handle_event(resumed("t-1"));
    assert_eq!(ctrl.state().thread(), Some("t-1"));
    assert_eq!(ctrl.render_snapshot().removed_quotes, 0);
    assert!(ctrl.handle_intent(AgentIntent::RestoreQuotes).is_empty());
    assert!(ctrl.render_snapshot().staged_quotes.is_empty());
}

#[test]
fn stop_reaches_attached_work_without_making_an_idle_parent_busy() {
    use super::wire::parse_agent_event;
    use serde_json::json;
    let mut ctrl = connected_controller();
    let resumed = |working: bool, tasks| {
        parse_agent_event(&json!({
            "reply":"resumed","thread":"parent","working":working,"earlier_tasks":tasks,
            "turns":[{"turn":9,"message":"Review","state":if working {"working"} else {"done"}}]
        }))
        .unwrap()
    };
    let earlier = json!([{
        "access":"files-only","mode":"read-only+never",
        "id":"review","group":"group","position":0,"turn":2,"instance":"work","model":"example",
        "state":"working","started":1,"child":{"thread":"child","turn":1}
    }]);
    let list = |owner: &str, working: bool, waiting: bool| {
        parse_agent_event(&json!({
            "event":"threads","threads":[{"thread":"child","working":working,"waiting":waiting,
            "parent":{"access":"files-only","thread":owner,"turn":2,"task":"review","group":"group"}}]
        }))
        .unwrap()
    };
    let stop = |ctrl: &mut AgentController, expected: Option<u64>| {
        assert!(ctrl.state().can_stop());
        let effects = ctrl.handle_intent(AgentIntent::StopTurn);
        assert!(has_command(
            &effects,
            |cmd| matches!(cmd,AgentCommand::Stop{thread,turn} if thread=="parent" && *turn==expected)
        ));
    };
    ctrl.handle_intent(AgentIntent::Action(ThreadAction::Open("parent".into())));
    ctrl.handle_event(resumed(false, earlier.clone()));
    assert!(!ctrl.state().working());
    stop(&mut ctrl, None);
    ctrl.handle_event(resumed(true, earlier));
    stop(&mut ctrl, None);
    ctrl.handle_event(resumed(true, json!([])));
    stop(&mut ctrl, Some(9));
    ctrl.handle_event(resumed(false, json!([])));
    ctrl.handle_event(list("other", true, false));
    assert!(!ctrl.state().can_stop());
    for (working, waiting) in [(true, false), (false, true)] {
        ctrl.handle_event(list("parent", working, waiting));
        assert!(!ctrl.state().working());
        stop(&mut ctrl, None);
    }
    ctrl.handle_event(list("parent", false, false));
    assert!(!ctrl.state().can_stop());
}

#[test]
fn opening_an_earlier_delegate_page_and_toggling_a_group_leave_the_composer_alone() {
    use super::wire::parse_agent_event;
    use serde_json::json;
    let mut ctrl = connected_controller();
    let resumed = || {
        parse_agent_event(&json!({
            "reply":"resumed","thread":"parent","more":true,"turns":[{"turn":9,"message":"More"}]
        }))
        .unwrap()
    };
    ctrl.handle_intent(AgentIntent::DrawerOpened);
    ctrl.handle_intent(AgentIntent::Action(ThreadAction::Open("parent".into())));
    ctrl.handle_event(resumed());
    ctrl.handle_intent(AgentIntent::DraftChanged("Check the tests too".into()));
    assert_eq!(ctrl.draft_for("parent"), Some("Check the tests too"));
    let effects = ctrl.handle_intent(AgentIntent::Action(ThreadAction::EarlierTurns));
    assert!(has_command(
        &effects,
        |cmd| matches!(cmd,AgentCommand::EarlierTurns{thread,before} if thread=="parent" && *before==9)
    ));
    ctrl.handle_intent(AgentIntent::Action(ThreadAction::Open("child".into())));
    ctrl.handle_event(
        parse_agent_event(&json!({"reply":"resumed","thread":"child","turns":[{"turn":1,"message":"Check"}]})).unwrap(),
    );
    ctrl.handle_intent(AgentIntent::Action(ThreadAction::Open("parent".into())));
    ctrl.handle_event(resumed());
    let snapshot = ctrl.render_snapshot();
    assert_eq!(snapshot.draft, "Check the tests too");
}

fn waiting_child(thread: &str) -> AgentEvent {
    use serde_json::json;
    super::wire::parse_agent_event(&json!({
        "reply":"resumed","thread":thread,"title":thread,"working":true,
        "parent":{"access":"files-only","thread":"parent","turn":1,"group":"check","task":thread},
        "turns":[{"turn":1,"state":"working","message":"Check the change",
            "requests":[{"request":"same","kind":"question","state":"waiting","title":"Question",
                "questions":[{"id":"choice","prompt":"Which part?"}]}]}]
    }))
    .unwrap()
}

#[test]
fn a_delegate_never_accepts_an_attachment_or_grants_access_while_its_history_opens() {
    use super::controller::{ClipboardShareMode, StagedImage, VisualShareTarget};
    use super::state::{ModePick, SettingPick};

    let mut ctrl = connected_controller();
    ctrl.handle_intent(AgentIntent::DrawerOpened);
    act(&mut ctrl, ThreadAction::Open("child".into()));
    for stage in ["opening", "unknown", "assigned"] {
        if stage == "unknown" {
            ctrl.handle_event(AgentEvent::Disconnected);
            ctrl.handle_event(AgentEvent::Connected {
                status: status(true, true),
                resumed: None,
                preserved_thread: Some("child".into()),
                resume_error: Some("History timed out".into()),
            });
        } else if stage == "assigned" {
            let AgentEvent::Resumed(mut child) = waiting_child("child") else {
                unreachable!()
            };
            child.working = false;
            child.turns.clear();
            ctrl.handle_event(AgentEvent::Recovered(child));
            assert!(ctrl.state().task_parent().is_some());
        }
        let mut state = ctrl.state().clone();
        assert!(!state.can_share(), "{stage}");
        assert!(state.mode_locked(), "{stage}");
        assert_eq!(state.pick_model("other"), SettingPick::Refused);
        assert_eq!(state.pick_effort("low"), SettingPick::Refused);
        assert_eq!(state.pick_mode("full-access"), ModePick::Refused);
        for action in [
            ThreadAction::HeaderMenu,
            ThreadAction::ToggleShareMenu,
            ThreadAction::ToggleUseShareMenu,
            ThreadAction::ToggleVisualShareMenu,
            ThreadAction::PickClipboardShare(ClipboardShareMode::Allowance),
            ThreadAction::PickUseShare {
                target: VisualShareTarget::Display("Virtual-1".into()),
                scope: ShareScope::Allowance,
            },
            ThreadAction::PickVisualShare {
                target: VisualShareTarget::Display("Virtual-1".into()),
                scope: ShareScope::Allowance,
            },
        ] {
            let effects = act(&mut ctrl, action);
            assert!(
                !effects
                    .iter()
                    .any(|effect| matches!(effect, AgentEffect::GrantShare(_))),
                "{stage}"
            );
            let snapshot = ctrl.render_snapshot();
            assert!(!snapshot.header_menu && snapshot.share_menu.is_none(), "{stage}");
        }
        assert!(
            ctrl.handle_intent(AgentIntent::SwitchRootAllowance(true)).is_empty(),
            "{stage}"
        );
        ctrl.handle_intent(AgentIntent::StageAttachments {
            target_key: "child".into(),
            images: vec![StagedImage {
                id: 0,
                mime_type: "image/png".into(),
                width: 1,
                height: 1,
                label: None,
                data_base64: "iVBORw0KGgo=".into(),
                source_path: None,
            }],
            documents: vec![],
            notice: None,
        });
        assert!(ctrl.render_snapshot().staged_images.is_empty(), "{stage}");
    }
}

#[test]
fn typing_an_exact_locked_review_command_never_selects_a_different_command() {
    for command in [
        "/mode",
        "/model",
        "/effort",
        "/project",
        "/MODE",
        "/MoDe plan",
        "/MODEL",
        "/EfFoRt low",
        "/ProJECT",
    ] {
        let mut ctrl = connected_controller();
        ctrl.handle_intent(AgentIntent::DrawerOpened);
        act(&mut ctrl, ThreadAction::Open("child".into()));
        let AgentEvent::Resumed(mut child) = waiting_child("child") else {
            unreachable!()
        };
        child.turns.clear();
        child.working = false;
        ctrl.handle_event(AgentEvent::Resumed(child));
        ctrl.handle_intent(AgentIntent::DraftChanged(command.into()));
        ctrl.handle_intent(AgentIntent::Enter);
        assert!(
            ctrl.state()
                .error()
                .is_some_and(|message| message.contains("assignment")),
            "{command}: {:?}",
            ctrl.current_draft()
        );
        assert_eq!(ctrl.current_draft(), command);
    }
}

#[test]
fn global_quote_keeps_an_image_out_of_an_assigned_delegate_and_allows_text() {
    use super::controller::{QuoteTarget, StagedImage};
    let mut ctrl = connected_controller();
    ctrl.handle_intent(AgentIntent::DrawerOpened);
    let quote = |image| {
        AgentIntent::AddQuote(Box::new(crate::agent::controller::QuoteInput {
            at: crate::agent::controller::QuoteAt::Chosen(QuoteTarget::Thread("child".into())),
            preview: "Excerpt".into(),
            markdown: "Excerpt".into(),
            comment: String::new(),
            is_code: false,
            code_language: None,
            source: None,
            images: if image {
                vec![StagedImage {
                    id: 0,
                    mime_type: "image/png".into(),
                    width: 5,
                    height: 5,
                    label: None,
                    data_base64: "iVBORw0KGgo=".into(),
                    source_path: None,
                }]
            } else {
                vec![]
            },
        }))
    };
    act(&mut ctrl, ThreadAction::Open("child".into()));
    ctrl.handle_intent(quote(true));
    assert_eq!(ctrl.total_staged_quotes(), 0);
    ctrl.handle_event(waiting_child("child"));
    ctrl.handle_intent(quote(true));
    assert_eq!(ctrl.total_staged_quotes(), 0);
    ctrl.handle_intent(quote(false));
    assert_eq!(ctrl.staged_quotes_for_key("child"), 1);
    ctrl.handle_event(super::wire::parse_agent_event(&serde_json::json!({
        "event":"threads","threads":[{"thread":"child","parent":{"access":"files-only","thread":"parent","turn":1,"group":"check","task":"child"}}]
    })).unwrap());
    act(&mut ctrl, ThreadAction::New);
    assert!(ctrl.state().thread().is_none());
    ctrl.handle_intent(quote(true));
    assert_eq!(ctrl.total_staged_quotes(), 1);
    assert_eq!(ctrl.staged_quotes_for_key("child"), 1);
}

#[test]
fn delegate_harness_icons_are_loaded_once_when_shown_and_again_after_reconnect() {
    let mut ctrl = connected_controller();
    ctrl.handle_intent(AgentIntent::DrawerOpened);
    ctrl.handle_intent(AgentIntent::Action(ThreadAction::Open("child".into())));
    let request = AgentEffect::SendLeverCommand(AgentCommand::FetchInstances);
    assert!(ctrl.handle_event(waiting_child("child")).contains(&request));
    assert!(
        !ctrl
            .handle_intent(AgentIntent::DraftChanged("Look".into()))
            .contains(&request)
    );
    ctrl.handle_event(AgentEvent::Disconnected);
    let AgentEvent::Resumed(record) = waiting_child("child") else {
        unreachable!()
    };
    let effects = ctrl.handle_event(AgentEvent::Connected {
        status: status(true, true),
        resumed: Some(Box::new(record)),
        preserved_thread: None,
        resume_error: None,
    });
    assert!(effects.contains(&request));
}

#[test]
fn reconnect_keeps_the_partial_delegate_answer_separate_from_the_thread_draft() {
    for draft in [Some("Next question for the reviewer"), None] {
        let mut ctrl = connected_controller();
        ctrl.handle_intent(AgentIntent::DrawerOpened);
        ctrl.handle_intent(AgentIntent::Action(ThreadAction::Open("child".into())));
        if let Some(text) = draft {
            ctrl.handle_intent(AgentIntent::DraftChanged(text.into()));
        }
        ctrl.handle_event(waiting_child("child"));
        if let Some(text) = draft {
            assert_eq!(ctrl.current_draft(), text);
            ctrl.handle_intent(AgentIntent::AskToggleCollapsed);
        }
        ctrl.handle_intent(AgentIntent::DraftChanged("Partial answer".into()));
        ctrl.handle_event(AgentEvent::Disconnected);
        let AgentEvent::Resumed(record) = waiting_child("child") else {
            unreachable!()
        };
        let mut request = record.turns[0].requests[0].clone();
        ctrl.handle_event(AgentEvent::Connected {
            status: status(true, true),
            resumed: Some(Box::new(record)),
            preserved_thread: None,
            resume_error: None,
        });
        assert_eq!(ctrl.pending_question().unwrap().custom_answer, "Partial answer");
        request.state = RequestState::Answered;
        ctrl.handle_event(AgentEvent::Request {
            thread: "child".into(),
            turn: 1,
            request,
        });
        assert!(ctrl.pending_question().is_none());
        assert_eq!(ctrl.current_draft(), draft.unwrap_or_default());
        assert_eq!(ctrl.draft_for("child"), draft);
    }
}

#[test]
fn a_delayed_delegate_history_restores_only_the_still_waiting_answer() {
    for waiting in [true, false] {
        let mut ctrl = connected_controller();
        ctrl.handle_intent(AgentIntent::DrawerOpened);
        ctrl.handle_intent(AgentIntent::Action(ThreadAction::Open("child".into())));
        ctrl.handle_intent(AgentIntent::DraftChanged("Another point".into()));
        ctrl.handle_event(waiting_child("child"));
        ctrl.handle_intent(AgentIntent::AskToggleCollapsed);
        ctrl.handle_intent(AgentIntent::DraftChanged("Half an answer".into()));
        ctrl.handle_event(AgentEvent::Disconnected);
        ctrl.handle_event(AgentEvent::Connected {
            status: status(true, true),
            resumed: None,
            preserved_thread: Some("child".into()),
            resume_error: Some("History timed out".into()),
        });
        assert!(ctrl.pending_question().is_none());
        assert_eq!(ctrl.current_draft(), "Another point");
        ctrl.handle_intent(AgentIntent::DraftChanged("Another point to check".into()));
        ctrl.handle_event(AgentEvent::Status(status(true, true)));
        let AgentEvent::Resumed(mut record) = waiting_child("child") else {
            unreachable!()
        };
        if !waiting {
            record.turns[0].requests[0].state = RequestState::Withdrawn;
        }
        ctrl.handle_event(AgentEvent::Recovered(record));
        if waiting {
            assert_eq!(ctrl.pending_question().unwrap().custom_answer, "Half an answer");
            assert_eq!(ctrl.current_draft(), "Half an answer");
            let mut request = ctrl.state().turns()[0].requests[0].clone();
            request.state = RequestState::Answered;
            ctrl.handle_event(AgentEvent::Request {
                thread: "child".into(),
                turn: 1,
                request,
            });
        }
        assert!(ctrl.pending_question().is_none());
        assert_eq!(ctrl.current_draft(), "Another point to check");
        assert_eq!(ctrl.draft_for("child"), Some("Another point to check"));
        ctrl.handle_event(waiting_child("child"));
        assert_eq!(ctrl.pending_question().unwrap().custom_answer, "");
    }
}

#[test]
fn delegate_questions_with_the_same_id_keep_their_own_answers_and_drafts() {
    let mut ctrl = connected_controller();
    ctrl.handle_intent(AgentIntent::DrawerOpened);
    let open = |ctrl: &mut AgentController, thread: &str| {
        ctrl.handle_intent(AgentIntent::Action(ThreadAction::Open(thread.into())));
        ctrl.handle_event(waiting_child(thread));
    };
    open(&mut ctrl, "first");
    ctrl.handle_intent(AgentIntent::DraftChanged("First answer".into()));
    open(&mut ctrl, "second");
    assert_eq!(ctrl.pending_question().unwrap().custom_answer, "");
    ctrl.handle_intent(AgentIntent::DraftChanged("Second answer".into()));
    open(&mut ctrl, "first");
    assert_eq!(ctrl.pending_question().unwrap().custom_answer, "First answer");
    let effects = ctrl.handle_intent(AgentIntent::QuestionAdvance { request: "same".into() });
    assert!(effects.iter().any(|e| matches!(
        e, AgentEffect::SendLeverCommand(AgentCommand::AnswerQuestion {thread,request,responses})
            if thread == "first" && request == "same" && responses["choice"] == "First answer"
    )));
    open(&mut ctrl, "second");
    assert_eq!(ctrl.pending_question().unwrap().custom_answer, "Second answer");
}

fn task_parent_reply(child: &str, parent: &str) -> AgentEvent {
    super::wire::parse_agent_event(&serde_json::json!({
        "reply":"task-parent","thread":child,"parent":{"thread":parent,"working":true,"title":"Parent",
        "turns":[{"turn":1,"state":"working","message":"Parent question","answer":"Here",
        "tasks":[{"access":"files-only","mode":"read-only+never","id":child,"group":"check","turn":1,"state":"working","instance":"work","model":"example",
        "position":0,"started":1,"child":{"thread":child,"turn":1}}]}]}
    }))
    .unwrap()
}

#[test]
fn promotion_confirms_the_open_assignment_once_and_preserves_an_unfinished_answer() {
    use super::wire::parse_agent_event;
    use serde_json::json;
    let mut ctrl = connected_controller();
    ctrl.handle_intent(AgentIntent::DrawerOpened);
    act(&mut ctrl, ThreadAction::Open("child".into()));
    ctrl.handle_event(waiting_child("child"));
    ctrl.handle_event(task_parent_reply("child", "parent"));
    ctrl.handle_intent(AgentIntent::DraftChanged("Unfinished answer".into()));
    let ask = ThreadAction::AskPromotion("child".into());
    let confirm = ThreadAction::ConfirmPromotion("child".into());
    let command = AgentEffect::SendLeverCommand(AgentCommand::Promote {
        thread: "child".into(),
        task: "child".into(),
    });
    assert!(act(&mut ctrl, confirm.clone()).is_empty());
    assert!(act(&mut ctrl, ThreadAction::AskPromotion("other".into())).is_empty());
    assert!(!act(&mut ctrl, ask.clone()).contains(&command));
    assert!(ctrl.render_snapshot().confirm_promotion);
    assert!(!ctrl.composer_visible());
    assert!(ctrl.handle_intent(AgentIntent::Enter).is_empty());
    assert!(
        ctrl.handle_intent(AgentIntent::QuestionAdvance { request: "same".into() })
            .is_empty()
    );
    assert!(!ctrl.pending_question().unwrap().sending);
    assert!(!ctrl.handle_intent(AgentIntent::Dismiss).contains(&command));
    assert!(!ctrl.render_snapshot().confirm_promotion);
    assert_eq!(ctrl.pending_question().unwrap().custom_answer, "Unfinished answer");
    assert!(act(&mut ctrl, confirm.clone()).is_empty());
    act(&mut ctrl, ask.clone());
    act(&mut ctrl, ThreadAction::CancelPromotion);
    assert!(!ctrl.render_snapshot().confirm_promotion);
    assert!(act(&mut ctrl, confirm.clone()).is_empty());
    act(&mut ctrl, ask.clone());
    assert!(act(&mut ctrl, ThreadAction::ConfirmPromotion("other".into())).is_empty());
    let confirmed = act(&mut ctrl, confirm.clone());
    assert!(confirmed.contains(&command));
    assert!(confirmed.contains(&AgentEffect::Focus(FocusTarget::Composer)));
    assert!(ctrl.composer_visible());
    assert!(act(&mut ctrl, confirm).is_empty());
    assert!(ctrl.state().attached_parent().is_some());
    ctrl.handle_event(parse_agent_event(&json!({"event":"threads","threads":[
        {"thread":"child","working":true,"waiting":true,"parent":{"access":"files-only","thread":"parent","turn":1,"group":"check","task":"child","independent":true}},
        {"thread":"parent","working":true}
    ]})).unwrap());
    assert!(ctrl.state().attached_parent().is_none());
    assert_eq!(ctrl.state().visible_parent().unwrap().thread, "parent");
    assert_eq!(
        ctrl.state()
            .listed(false)
            .map(|t| t.thread.as_str())
            .collect::<Vec<_>>(),
        ["child", "parent"]
    );
    assert!(!ctrl.state().accepts_attachments("child"));
    assert!(!ctrl.state().can_share());
    assert!(ctrl.state().can_stop());
    assert!(act(&mut ctrl, ask).is_empty());
    let old = ctrl.handle_intent(AgentIntent::StopParent {
        child: "child".into(),
        parent: "parent".into(),
    });
    assert!(!has_command(&old, |cmd| matches!(cmd, AgentCommand::Stop { .. })));
    assert_eq!(ctrl.pending_question().unwrap().custom_answer, "Unfinished answer");
    let stop = ctrl.handle_intent(AgentIntent::StopTurn);
    assert!(has_command(
        &stop,
        |cmd| matches!(cmd,AgentCommand::Stop {thread,..} if thread == "child")
    ));
}

#[test]
fn promotion_expires_when_the_drawer_closes_the_connection_changes_or_the_assignment_changes() {
    use super::wire::parse_agent_event;
    use serde_json::json;
    let mut ctrl = connected_controller();
    ctrl.handle_intent(AgentIntent::DrawerOpened);
    act(&mut ctrl, ThreadAction::Open("child".into()));
    ctrl.handle_event(waiting_child("child"));
    let ask = ThreadAction::AskPromotion("child".into());
    let confirm = ThreadAction::ConfirmPromotion("child".into());
    act(&mut ctrl, ask.clone());
    ctrl.handle_intent(AgentIntent::DrawerClosed);
    ctrl.handle_intent(AgentIntent::DrawerOpened);
    assert!(act(&mut ctrl, confirm.clone()).is_empty());
    act(&mut ctrl, ask.clone());
    ctrl.handle_event(AgentEvent::Disconnected);
    assert!(act(&mut ctrl, confirm.clone()).is_empty());
    let AgentEvent::Resumed(record) = waiting_child("child") else {
        unreachable!()
    };
    ctrl.handle_event(AgentEvent::Connected {
        status: status(true, true),
        resumed: Some(Box::new(record)),
        preserved_thread: None,
        resume_error: None,
    });
    assert!(act(&mut ctrl, confirm.clone()).is_empty());
    act(&mut ctrl, ask);
    assert!(ctrl.render_snapshot().confirm_promotion);
    ctrl.handle_event(
        parse_agent_event(&json!({"event":"threads","threads":[
            {"thread":"child","working":true,"parent":{"access":"files-only","thread":"parent","turn":2,"group":"next","task":"another"}}
        ]}))
        .unwrap(),
    );
    assert!(!ctrl.render_snapshot().confirm_promotion);
    assert!(act(&mut ctrl, confirm).is_empty());
}

#[test]
fn promotion_leaves_the_activity_of_an_independent_thread_out_of_its_former_parents_stop() {
    use super::wire::parse_agent_event;
    use serde_json::json;
    let mut ctrl = connected_controller();
    act(&mut ctrl, ThreadAction::Open("parent".into()));
    let mut task = json!({"access":"files-only","mode":"read-only+never","id":"review","group":"group","position":0,"turn":1,"instance":"work","model":"example",
        "state":"working","started":1,"child":{"thread":"child","turn":1}});
    ctrl.handle_event(
        parse_agent_event(&json!({"reply":"resumed","thread":"parent","turns":[
            {"turn":1,"message":"Review","state":"done","tasks":[task]}
        ]}))
        .unwrap(),
    );
    assert!(ctrl.state().can_stop());
    task["independent"] = json!(true);
    ctrl.handle_event(parse_agent_event(&json!({"event":"task","thread":"parent","task":task})).unwrap());
    ctrl.handle_event(parse_agent_event(&json!({"event":"threads","threads":[
        {"thread":"child","working":true,"waiting":true,"parent":{"access":"files-only","thread":"parent","turn":1,"group":"group","task":"review","independent":true}},
        {"thread":"parent"}
    ]})).unwrap());
    assert!(!ctrl.state().can_stop());
    assert!(!ctrl.state().attached_work());
    assert!(ctrl.state().turns()[0].tasks[0].independent);
    assert_eq!(ctrl.state().turns()[0].tasks[0].child.as_ref().unwrap().thread, "child");
    assert!(ctrl.elapsed_time_running());
    task["state"] = json!("done");
    task["ended"] = json!(7);
    ctrl.handle_event(parse_agent_event(&json!({"event":"task","thread":"parent","task":task})).unwrap());
    assert!(!ctrl.elapsed_time_running());
    assert!(!ctrl.state().can_stop());
}

#[test]
fn a_late_withdrawal_never_turns_into_a_stop_of_a_running_task() {
    use super::wire::parse_agent_event;
    use serde_json::json;
    let mut ctrl = connected_controller();
    ctrl.handle_intent(AgentIntent::DrawerOpened);
    act(&mut ctrl, ThreadAction::Open("parent".into()));
    let mut task = json!({"access":"files-only","mode":"read-only+never","id":"queued","group":"review","position":0,
        "turn":1,"instance":"work","model":"example","state":"starting","started":1,"project_limit":2});
    ctrl.handle_event(
        parse_agent_event(&json!({"reply":"resumed","thread":"parent","turns":[
        {"turn":1,"message":"Check this","state":"done","tasks":[task]}]}))
        .unwrap(),
    );
    let withdraw = |ctrl: &mut AgentController, parent: &str| {
        ctrl.handle_intent(AgentIntent::WithdrawTask {
            parent: parent.into(),
            task: "queued".into(),
        })
        .into_iter()
        .filter_map(|effect| match effect {
            AgentEffect::SendLeverCommand(command) => Some(command),
            _ => None,
        })
        .collect::<Vec<_>>()
    };
    assert!(withdraw(&mut ctrl, "other").is_empty());
    assert_eq!(
        withdraw(&mut ctrl, "parent"),
        [AgentCommand::WithdrawTask {
            thread: "parent".into(),
            task: "queued".into()
        }]
    );
    task.as_object_mut().unwrap().remove("project_limit");
    task["child"] = json!({"thread":"child","turn":1});
    task["state"] = json!("working");
    ctrl.handle_event(parse_agent_event(&json!({"event":"task","thread":"parent","task":task})).unwrap());
    assert!(withdraw(&mut ctrl, "parent").is_empty());
}

#[test]
fn group_stop_only_targets_work_shown_in_the_parent_or_beside_an_assignment() {
    use super::wire::parse_agent_event;
    use serde_json::json;
    let mut ctrl = connected_controller();
    ctrl.handle_intent(AgentIntent::DrawerOpened);
    act(&mut ctrl, ThreadAction::Open("parent".into()));
    let mut task = json!({"access":"files-only","mode":"read-only+never","id":"child","group":"check","position":0,"turn":1,"instance":"work","model":"example",
        "state":"done","started":1,"ended":2,"child":{"thread":"child","turn":1},"excerpt":"Finding"});
    let mut sibling = task.clone();
    sibling["id"] = json!("other");
    sibling["group"] = json!("another");
    sibling["child"]["thread"] = json!("sibling");
    sibling["state"] = json!("working");
    sibling["ended"] = json!(null);
    ctrl.handle_event(
        parse_agent_event(
            &json!({"reply":"resumed","thread":"parent","earlier_tasks":[task, sibling],
        "turns":[{"turn":2,"message":"Other work","state":"working"}]}),
        )
        .unwrap(),
    );
    let stop = |ctrl: &mut AgentController, parent: &str, group: &str| {
        ctrl.handle_intent(AgentIntent::StopGroup {
            parent: parent.into(),
            group: group.into(),
        })
        .into_iter()
        .filter_map(|effect| match effect {
            AgentEffect::SendLeverCommand(command) => Some(command),
            _ => None,
        })
        .collect::<Vec<_>>()
    };
    let command = |group: &str| {
        vec![AgentCommand::StopGroup {
            thread: "parent".into(),
            group: group.into(),
        }]
    };
    assert!(stop(&mut ctrl, "parent", "check").is_empty());
    assert!(stop(&mut ctrl, "child", "another").is_empty());
    let update =
        |task: &serde_json::Value| parse_agent_event(&json!({"event":"task","thread":"parent","task":task})).unwrap();
    task["group_work_pending"] = json!(true);
    ctrl.handle_event(update(&task));
    assert_eq!(stop(&mut ctrl, "parent", "check"), command("check"));
    task["group_work_pending"] = json!(false);
    ctrl.handle_event(update(&task));
    assert!(stop(&mut ctrl, "parent", "check").is_empty());
    task["return_pending"] = json!(true);
    ctrl.handle_event(update(&task));
    assert_eq!(stop(&mut ctrl, "parent", "check"), command("check"));
    let late = update(&task);
    task["return_pending"] = json!(false);
    task["group_stopped"] = json!(true);
    ctrl.handle_event(update(&task));
    ctrl.handle_event(late);
    assert!(stop(&mut ctrl, "parent", "check").is_empty());
    let mut unfinished = sibling.clone();
    unfinished["id"] = json!("unfinished");
    unfinished["group"] = json!("check");
    unfinished["position"] = json!(1);
    unfinished["child"]["thread"] = json!("unfinished");
    ctrl.handle_event(update(&unfinished));
    assert!(stop(&mut ctrl, "parent", "check").is_empty());
    assert_eq!(ctrl.state().earlier_tasks()[0].excerpt.as_deref(), Some("Finding"));
    assert_eq!(stop(&mut ctrl, "parent", "another"), command("another"));
    sibling["independent"] = json!(true);
    ctrl.handle_event(update(&sibling));
    assert!(stop(&mut ctrl, "parent", "another").is_empty());
    ctrl.handle_event(AgentEvent::Activity {
        working: vec!["sibling".into()],
        waiting: Vec::new(),
    });
    sibling["return_pending"] = json!(true);
    ctrl.handle_event(update(&sibling));
    assert_eq!(stop(&mut ctrl, "parent", "another"), command("another"));
    assert!(!ctrl.stopping_threads().contains("sibling"));
    sibling["return_pending"] = json!(false);
    ctrl.handle_event(update(&sibling));
    assert!(stop(&mut ctrl, "parent", "another").is_empty());
    act(&mut ctrl, ThreadAction::Open("child".into()));
    ctrl.handle_event(waiting_child("child"));
    assert!(stop(&mut ctrl, "parent", "check").is_empty());
    ctrl.handle_event(task_parent_reply("child", "parent"));
    ctrl.handle_intent(AgentIntent::DraftChanged("Unfinished answer".into()));
    sibling["independent"] = json!(false);
    ctrl.handle_event(update(&sibling));
    assert_eq!(stop(&mut ctrl, "parent", "another"), command("another"));
    assert_eq!(ctrl.state().thread(), Some("child"));
    assert_eq!(ctrl.pending_question().unwrap().custom_answer, "Unfinished answer");
    assert_eq!(stop(&mut ctrl, "parent", "check"), command("check"));
    assert!(ctrl.pending_question().is_none());
    ctrl.handle_event(AgentEvent::Disconnected);
    assert!(stop(&mut ctrl, "parent", "check").is_empty());
}

#[test]
fn group_activity_beside_a_delegate_keeps_the_draft_and_ignores_stale_actions() {
    use super::wire::parse_agent_event;
    use crowbar_protocol::lever::GroupAction;
    use serde_json::json;
    let mut ctrl = connected_controller();
    ctrl.handle_intent(AgentIntent::DrawerOpened);
    act(&mut ctrl, ThreadAction::Open("child".into()));
    ctrl.handle_event(waiting_child("child"));
    let act_on = |ctrl: &mut AgentController, parent: &str, action| {
        ctrl.handle_intent(AgentIntent::GroupActivity {
            parent: parent.into(),
            group: "check".into(),
            action,
        })
        .into_iter()
        .filter_map(|effect| match effect {
            AgentEffect::SendLeverCommand(command) => Some(command),
            _ => None,
        })
        .collect::<Vec<_>>()
    };
    let command = |action| {
        vec![AgentCommand::GroupActivity {
            thread: "parent".into(),
            group: "check".into(),
            action,
        }]
    };
    assert!(act_on(&mut ctrl, "parent", GroupAction::Pause).is_empty());
    ctrl.handle_event(task_parent_reply("child", "parent"));
    ctrl.handle_intent(AgentIntent::DraftChanged("Unfinished answer".into()));
    assert!(act_on(&mut ctrl, "other", GroupAction::Pause).is_empty());
    assert!(act_on(&mut ctrl, "parent", GroupAction::Resume).is_empty());
    assert_eq!(
        act_on(&mut ctrl, "parent", GroupAction::Pause),
        command(GroupAction::Pause)
    );
    assert!(act_on(&mut ctrl, "parent", GroupAction::Resume).is_empty());
    ctrl.handle_event(
        parse_agent_event(&json!({"event":"task","thread":"parent","task":{
            "access":"files-only","mode":"read-only+never","id":"child","group":"check","position":0,"turn":1,
            "instance":"work","model":"example","state":"working","started":1,"child":{"thread":"child","turn":1},
            "waiting":true,"pause":{"state":"waiting","revision":1}
        }}))
        .unwrap(),
    );
    assert!(act_on(&mut ctrl, "parent", GroupAction::Pause).is_empty());
    assert_eq!(
        act_on(&mut ctrl, "parent", GroupAction::Resume),
        command(GroupAction::Resume)
    );
    assert_eq!(ctrl.state().thread(), Some("child"));
    assert_eq!(ctrl.pending_question().unwrap().custom_answer, "Unfinished answer");
    ctrl.handle_event(AgentEvent::Disconnected);
    assert!(act_on(&mut ctrl, "parent", GroupAction::Resume).is_empty());
}

#[test]
fn stop_beside_a_delegate_only_targets_its_displayed_parent_and_keeps_the_answer() {
    let mut ctrl = connected_controller();
    ctrl.handle_intent(AgentIntent::DrawerOpened);
    ctrl.handle_intent(AgentIntent::Action(ThreadAction::Open("child".into())));
    ctrl.handle_event(waiting_child("child"));
    ctrl.handle_intent(AgentIntent::DraftChanged("Unfinished answer".into()));
    let stop = |ctrl: &mut AgentController, child: &str, parent: &str| {
        let effects = ctrl.handle_intent(AgentIntent::StopParent {
            child: child.into(),
            parent: parent.into(),
        });
        effects
            .into_iter()
            .filter_map(|effect| match effect {
                AgentEffect::SendLeverCommand(cmd) => Some(cmd),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    assert!(stop(&mut ctrl, "child", "parent").is_empty());
    ctrl.handle_event(task_parent_reply("child", "parent"));
    assert!(stop(&mut ctrl, "child", "other").is_empty());
    assert!(stop(&mut ctrl, "other", "parent").is_empty());
    assert_eq!(
        stop(&mut ctrl, "child", "parent"),
        vec![AgentCommand::Stop {
            thread: "parent".into(),
            turn: None
        }]
    );
    assert_eq!(ctrl.state().thread(), Some("child"));
    assert_eq!(ctrl.pending_question().unwrap().custom_answer, "Unfinished answer");
    ctrl.handle_event(AgentEvent::Disconnected);
    assert!(stop(&mut ctrl, "child", "parent").is_empty());
}

#[test]
fn only_the_open_delegates_parent_is_shown_and_the_live_records_stay_separate() {
    let mut ctrl = connected_controller();
    ctrl.handle_intent(AgentIntent::DrawerOpened);
    ctrl.handle_intent(AgentIntent::Action(ThreadAction::Open("first".into())));
    let effects = ctrl.handle_event(waiting_child("first"));
    assert!(
        effects.contains(&AgentEffect::SendLeverCommand(AgentCommand::TaskParent {
            thread: "first".into()
        }))
    );
    ctrl.handle_intent(AgentIntent::Action(ThreadAction::Open("second".into())));
    ctrl.handle_event(waiting_child("second"));
    ctrl.handle_intent(AgentIntent::DraftChanged("For the second".into()));
    ctrl.handle_event(waiting_child("first"));
    assert_eq!(ctrl.state().thread(), Some("second"));
    ctrl.handle_event(task_parent_reply("first", "parent"));
    ctrl.handle_event(task_parent_reply("second", "elsewhere"));
    assert!(ctrl.render_snapshot().parent_state.is_none());
    ctrl.handle_event(task_parent_reply("second", "parent"));
    let update = |thread: &str, text: &str| AgentEvent::Text {
        thread: thread.into(),
        turn: 1,
        text: text.into(),
    };
    let effects = ctrl.handle_event(update("parent", " and there"));
    assert!(effects.contains(&AgentEffect::NotifyDrawer));
    assert!(!effects.contains(&AgentEffect::ScrollToBottomIfNearBottom));
    ctrl.handle_event(update("second", "My answer"));
    ctrl.handle_event(update("first", "Other child"));
    let snap = ctrl.render_snapshot();
    assert_eq!(snap.state.thread(), Some("second"));
    assert_eq!(snap.state.turns()[0].answer, "My answer");
    assert_eq!(snap.parent_state.unwrap().turns()[0].answer, "Here and there");
    assert_eq!(snap.pending_question.unwrap().custom_answer, "For the second");
    ctrl.handle_event(AgentEvent::Disconnected);
    assert!(ctrl.render_snapshot().parent_state.is_none());
    let AgentEvent::Resumed(record) = waiting_child("second") else {
        unreachable!()
    };
    let effects = ctrl.handle_event(AgentEvent::Connected {
        status: status(true, true),
        resumed: Some(Box::new(record)),
        preserved_thread: None,
        resume_error: None,
    });
    assert!(
        effects.contains(&AgentEffect::SendLeverCommand(AgentCommand::TaskParent {
            thread: "second".into()
        }))
    );
    ctrl.handle_event(task_parent_reply("second", "parent"));
    assert!(ctrl.render_snapshot().parent_state.is_some());
    ctrl.handle_event(AgentEvent::Lifecycle {
        thread: "parent".into(),
        deleted: true,
        warning: None,
        announced: true,
    });
    ctrl.handle_event(task_parent_reply("second", "parent"));
    assert!(ctrl.render_snapshot().parent_state.is_none());
    assert_eq!(ctrl.state().thread(), Some("second"));
}

#[test]
fn a_saved_place_reloads_only_the_needed_pages_in_the_parent_and_beside_a_delegate() {
    use super::{ReadingPlace, wire::parse_agent_event};
    use serde_json::json;
    let mut ctrl = connected_controller();
    let read = |n: u64| json!({"turn":n, "message":format!("Question {n}"),"state":"done"});
    let parent = |n: u64| json!({"thread":"parent","turns":[read(n)]});
    let resume = |n: u64| {
        let mut reply = parent(n);
        reply["reply"] = json!("resumed");
        parse_agent_event(&reply).unwrap()
    };
    let page = |n: u64| {
        parse_agent_event(&json!({"reply":"turns","thread":"parent","more":true,
        "turns":[read(n)]}))
        .unwrap()
    };
    let before = |effects: &[AgentEffect], n| {
        has_command(
            effects,
            |cmd| matches!(cmd, AgentCommand::EarlierTurns { thread, before } if thread == "parent" && *before == n),
        )
    };
    ctrl.handle_intent(AgentIntent::DrawerOpened);
    ctrl.handle_intent(AgentIntent::Action(ThreadAction::Open("parent".into())));
    ctrl.handle_event(resume(4));
    let place = ReadingPlace {
        message: None,
        offset: -200,
        turn: 4,
        distance: -8,
        height: 50,
        at_bottom: false,
        composer: true,
    };
    ctrl.handle_intent(AgentIntent::RememberPlace {
        thread: "other".into(),
        place,
    });
    assert!(ctrl.render_snapshot().place.is_none());
    ctrl.handle_intent(AgentIntent::RememberPlace {
        thread: "parent".into(),
        place,
    });
    ctrl.handle_intent(AgentIntent::Action(ThreadAction::Open("child".into())));
    ctrl.handle_event(waiting_child("child"));
    let response = parse_agent_event(&json!({"reply":"task-parent","thread":"child","parent":parent(6)})).unwrap();
    assert!(before(&ctrl.handle_event(response), 6));
    assert!(before(&ctrl.handle_event(page(5)), 5));
    assert!(!before(&ctrl.handle_event(page(5)), 5));
    assert!(!before(&ctrl.handle_event(page(4)), 4));
    let snapshot = ctrl.render_snapshot();
    assert_eq!(snapshot.parent_state.unwrap().turns()[0].turn, 4);
    assert_eq!(snapshot.state.thread(), Some("child"));
    assert_eq!(snapshot.parent_place, Some(place));
    ctrl.handle_intent(AgentIntent::Action(ThreadAction::Open("parent".into())));
    assert!(before(&ctrl.handle_event(resume(5)), 5));
    assert!(!before(&ctrl.handle_event(page(4)), 4));
    assert_eq!(ctrl.state().turns()[0].turn, 4);
    ctrl.handle_event(AgentEvent::Lifecycle {
        thread: "parent".into(),
        deleted: true,
        warning: None,
        announced: true,
    });
    ctrl.handle_intent(AgentIntent::Action(ThreadAction::Open("parent".into())));
    assert!(!before(&ctrl.handle_event(resume(5)), 5));
    assert_eq!(ctrl.render_snapshot().place, None);
}

fn finding(thread: &str, task: &str) -> AgentEvent {
    super::wire::parse_agent_event(&serde_json::json!({
        "reply":"task-evidence","thread":thread,
        "evidence":{"task":task,"outcome":"done","assigned":{"turn":1,"answer_bytes":8,
            "source":{"observed":127,"access":"read-only+never","revision":"ab".repeat(20),"entries":10,
            "folder_changed":true,"settings_changed":false}},"checked":140,"revision":"ab".repeat(20)}
    }))
    .unwrap()
}

fn completed_assignment(thread: &str) -> AgentEvent {
    super::wire::parse_agent_event(&serde_json::json!({
        "reply":"resumed","thread":thread,"parent":{"access":"files-only","thread":"parent","turn":2,"task":"retry","group":"retry-group"},
        "mode":"read-only+never","turns":[{"turn":1,"message":"Check retry","state":"done","answer":"café",
        "cut":[{"text":"answer","bytes":8}]}]
    }))
    .unwrap()
}

#[test]
fn when_an_open_child_gets_a_new_assignment_the_previous_evidence_is_no_longer_current() {
    use super::wire::parse_agent_event;
    use serde_json::json;
    let mut ctrl = connected_controller();
    ctrl.handle_intent(AgentIntent::DrawerOpened);
    act(&mut ctrl, ThreadAction::Open("child".into()));
    ctrl.handle_event(completed_assignment("child"));
    ctrl.handle_event(finding("child", "retry"));
    assert!(ctrl.render_snapshot().task_evidence.is_some());
    act(&mut ctrl, ThreadAction::CheckEvidence("child".into()));
    ctrl.handle_event(parse_agent_event(&json!({"event":"threads","threads":[
        {"thread":"child","working":true,"parent":{"thread":"parent","turn":4,"task":"next","group":"more","access":"commands"}}
    ]})).unwrap());
    ctrl.handle_event(finding("child", "retry"));
    assert!(ctrl.render_snapshot().task_evidence.is_none());
    ctrl.handle_event(
        parse_agent_event(&json!({"event":"message","thread":"child","turn":2,
        "origin":"assignment","text":"Count the results"}))
        .unwrap(),
    );
    assert!(ctrl.state().turns()[1].assignment);
    let effects = ctrl.handle_event(parse_agent_event(&json!({"event":"done","thread":"child","turn":2})).unwrap());
    assert!(has_command(&effects, |cmd| matches!(
        cmd,
        AgentCommand::TaskEvidence { .. }
    )));
    ctrl.handle_event(finding("child", "next"));
    assert_eq!(ctrl.render_snapshot().task_evidence.unwrap().task, "next");
}

#[test]
fn task_evidence_stays_with_its_assignment_and_a_recheck_begins_as_an_editable_draft() {
    let mut ctrl = connected_controller();
    ctrl.handle_intent(AgentIntent::DrawerOpened);
    act(&mut ctrl, ThreadAction::Open("child".into()));
    let effects = ctrl.handle_event(completed_assignment("child"));
    assert!(has_command(
        &effects,
        |cmd| matches!(cmd,AgentCommand::TaskEvidence{thread} if thread=="child")
    ));
    ctrl.handle_event(finding("other", "retry"));
    ctrl.handle_event(finding("child", "wrong"));
    assert!(ctrl.render_snapshot().task_evidence.is_none());
    assert!(!ctrl.render_snapshot().checking_evidence);
    assert!(has_command(
        &act(&mut ctrl, ThreadAction::CheckEvidence("child".into())),
        |cmd| matches!(cmd, AgentCommand::TaskEvidence { .. })
    ));
    ctrl.handle_event(finding("child", "retry"));
    assert!(!ctrl.render_snapshot().checking_evidence);
    assert!(act(&mut ctrl, ThreadAction::CopyRevision("child".into())).contains(&AgentEffect::Copy("ab".repeat(20))));
    ctrl.handle_intent(AgentIntent::DraftChanged("Unfinished".into()));
    act(&mut ctrl, ThreadAction::DraftRecheck("child".into()));
    assert_eq!(ctrl.current_draft(), "Unfinished");
    ctrl.handle_intent(AgentIntent::DraftChanged(String::new()));
    act(&mut ctrl, ThreadAction::DraftRecheck("other".into()));
    assert_eq!(ctrl.current_draft(), "");
    act(&mut ctrl, ThreadAction::AskPromotion("child".into()));
    assert!(ctrl.confirm_promotion());
    assert!(act(&mut ctrl, ThreadAction::DraftRecheck("child".into())).is_empty());
    assert_eq!(ctrl.current_draft(), "");
    act(&mut ctrl, ThreadAction::CancelPromotion);
    let draft = act(&mut ctrl, ThreadAction::DraftRecheck("child".into()));
    assert!(draft.contains(&AgentEffect::Focus(FocusTarget::Composer)));
    assert!(!has_command(&draft, |cmd| matches!(cmd, AgentCommand::Send { .. })));
    assert_eq!(
        ctrl.current_draft(),
        "Recheck turn 1 against the current files. What changed and what still holds?"
    );
    assert_eq!(ctrl.state().turns().len(), 1);
    assert!(ctrl.render_snapshot().unedited_recheck);
    act(&mut ctrl, ThreadAction::ClearRecheck("other".into()));
    assert!(ctrl.render_snapshot().unedited_recheck);
    act(&mut ctrl, ThreadAction::ClearRecheck("child".into()));
    assert_eq!(ctrl.current_draft(), "");
    act(&mut ctrl, ThreadAction::DraftRecheck("child".into()));
    let focus = "Recheck only the updated retry count.";
    ctrl.handle_intent(AgentIntent::DraftChanged(focus.into()));
    assert!(!ctrl.render_snapshot().unedited_recheck);
    act(&mut ctrl, ThreadAction::ClearRecheck("child".into()));
    assert_eq!(ctrl.current_draft(), focus);
    assert!(ctrl.render_snapshot().recheck.is_some());
    ctrl.handle_intent(AgentIntent::DrawerClosed);
    ctrl.handle_intent(AgentIntent::DrawerOpened);
    assert_eq!(ctrl.current_draft(), focus);
    for _ in 0..2 {
        let send = ctrl.handle_intent(AgentIntent::Enter);
        assert!(
            send.iter().any(|e| matches!(e,
                AgentEffect::SendLeverCommand(AgentCommand::Recheck {thread:t,task,text,..}) |
                AgentEffect::ResumeAndSend{command:AgentCommand::Recheck {thread:t,task,text,..},..}
                if t=="child" && task=="retry" && text==focus
            )),
            "{send:?}"
        );
        ctrl.handle_event(refusal(&send, "working", "Still working"));
        assert_eq!(ctrl.current_draft(), focus);
        assert!(ctrl.render_snapshot().recheck.is_some());
    }
    ctrl.handle_event(AgentEvent::Disconnected);
    assert!(ctrl.render_snapshot().task_evidence.is_none());
    ctrl.handle_event(finding("child", "retry"));
    assert!(ctrl.render_snapshot().task_evidence.is_none());
}

#[test]
fn task_evidence_drops_a_pre_edit_check_when_switching_between_children_or_reopening_one() {
    for back in [true, false] {
        let mut ctrl = connected_controller();
        ctrl.handle_intent(AgentIntent::DrawerOpened);
        act(&mut ctrl, ThreadAction::Open("first".into()));
        let evidence = |effects: &[AgentEffect], id: &str| {
            has_command(
                effects,
                |cmd| matches!(cmd,AgentCommand::TaskEvidence {thread} if thread==id),
            )
        };
        assert!(evidence(&ctrl.handle_event(completed_assignment("first")), "first"));
        act(&mut ctrl, ThreadAction::Open("second".into()));
        assert!(!evidence(&ctrl.handle_event(completed_assignment("second")), "second"));
        if back {
            act(&mut ctrl, ThreadAction::Open("first".into()));
            assert!(!evidence(&ctrl.handle_event(completed_assignment("first")), "first"));
        }
        let current = if back { "first" } else { "second" };
        let mut early = finding("first", "retry");
        if let AgentEvent::TaskEvidence {
            evidence: Some(record), ..
        } = &mut early
        {
            record.assigned.source.as_mut().unwrap().folder_changed = Some(false);
        }
        assert!(evidence(&ctrl.handle_event(early), current));
        let pending = ctrl.render_snapshot();
        assert!(pending.checking_evidence && pending.task_evidence.is_none());
        ctrl.handle_event(finding(current, "retry"));
        let shown = ctrl.render_snapshot();
        assert!(!shown.checking_evidence);
        assert_eq!(
            shown
                .task_evidence
                .as_ref()
                .unwrap()
                .assigned
                .source
                .as_ref()
                .unwrap()
                .folder_changed,
            Some(true)
        );
    }
}

#[test]
fn task_evidence_after_reconnect_pages_the_gap_before_live_text() {
    let mut ctrl = connected_controller();
    ctrl.handle_intent(AgentIntent::DrawerOpened);
    act(&mut ctrl, ThreadAction::Open("child".into()));
    let mut record = completed_assignment("child");
    if let AgentEvent::Resumed(history) = &mut record {
        history.working = true;
        history.turns[0].state = super::TurnState::Working;
    }
    ctrl.handle_event(record);
    ctrl.handle_event(AgentEvent::Text {
        thread: "child".into(),
        turn: 1,
        text: " on ice".into(),
    });
    let turn = &ctrl.state().turns()[0];
    assert_eq!(turn.answer, "café…");
    assert_eq!(turn.next_answer_offset(), Some(5));
    assert_eq!(turn.cut_answer, Some(15));
    ctrl.handle_event(
        super::wire::parse_agent_event(&serde_json::json!({
            "reply":"text","thread":"child","turn":1,"text":"answer","offset":5,"bytes":15,"slice":" #1 on ice"
        }))
        .unwrap(),
    );
    let turn = &ctrl.state().turns()[0];
    assert_eq!(turn.answer, "café #1 on ice");
    assert!(turn.cut_answer.is_none());
}

#[test]
fn task_evidence_keeps_the_final_task_outcome_when_the_report_and_the_parent_update_cross() {
    use super::wire::parse_agent_event;
    use crowbar_protocol::lever::TaskState;
    use serde_json::json;
    for report_first in [true, false] {
        let mut ctrl = connected_controller();
        ctrl.handle_intent(AgentIntent::DrawerOpened);
        act(&mut ctrl, ThreadAction::Open("child".into()));
        ctrl.handle_event(completed_assignment("child"));
        let task = |child: &str, state: &str| {
            json!({"access":"files-only","mode":"read-only+never","id":"retry","group":"retry-group","turn":2,
            "position":0,"instance":"cd","model":"example","started":1,"child":{"thread":child,"turn":1},"state":state})
        };
        ctrl.handle_event(parse_agent_event(&json!({"reply":"task-parent","thread":"child",
            "parent":{"thread":"parent","turns":[{"turn":2,"state":"done","message":"Review","tasks":[task("child","working")]}]}
        })).unwrap());
        let mut report = finding("child", "retry");
        let AgentEvent::TaskEvidence {
            evidence: Some(record), ..
        } = &mut report
        else {
            panic!()
        };
        record.outcome = TaskState::Working;
        let done = |child: &str| {
            parse_agent_event(&json!({"event":"task","thread":"parent","task":task(child,"done")})).unwrap()
        };
        let outcome = |c: &AgentController| c.render_snapshot().task_evidence.unwrap().outcome.clone();
        if report_first {
            ctrl.handle_event(report.clone());
            ctrl.handle_event(done("other"));
            assert_eq!(outcome(&ctrl), TaskState::Working);
        }
        ctrl.handle_event(done("child"));
        if !report_first {
            ctrl.handle_event(report);
        }
        assert_eq!(outcome(&ctrl), TaskState::Done);
        let returned = ctrl.handle_event(AgentEvent::Message {
            thread: "parent".into(),
            turn: 3,
            text: "Review results".into(),
            origin: Some(crowbar_protocol::lever::TurnOrigin::TaskResult),
            images: Vec::new(),
            documents: Vec::new(),
            delegate: None,
            sender: None,
        });
        assert!(has_command(
            &returned,
            |cmd| matches!(cmd,AgentCommand::TaskEvidence {thread} if thread=="child")
        ));
        let mut result = finding("child", "retry");
        if let AgentEvent::TaskEvidence { evidence: Some(e), .. } = &mut result {
            e.return_turn = Some(3);
        }
        ctrl.handle_event(result);
        assert_eq!(ctrl.render_snapshot().task_evidence.unwrap().return_turn, Some(3));
    }
}

#[test]
fn task_evidence_quotes_only_the_assigned_answer_in_an_editable_recheck() {
    let mut ctrl = connected_controller();
    ctrl.handle_intent(AgentIntent::DrawerOpened);
    act(&mut ctrl, ThreadAction::Open("child".into()));
    let work = "Checking files.";
    let answer = "1. **The retry count resets.** Persist the count.";
    ctrl.handle_event(super::wire::parse_agent_event(&serde_json::json!({
        "reply":"resumed","thread":"child","parent":{"access":"files-only","thread":"parent","turn":2,"task":"retry","group":"retry-group"},
        "turns":[{"turn":1,"message":"Check retry","state":"done","answer":format!("{work}{answer}"),
          "acts":[{"act":"a","kind":"read","title":"sample.txt","detail":"file contents","state":"done","at":work.len()}]},
          {"turn":2,"message":"Other question","state":"done","answer":"Later answer."}]
    })).unwrap());
    ctrl.handle_event(finding("child", "retry"));
    let draft = act(&mut ctrl, ThreadAction::DraftRecheck("child".into()));
    assert!(!has_command(&draft, |cmd| matches!(cmd, AgentCommand::Send { .. })));
    assert_eq!(
        ctrl.current_draft(),
        "In turn 1 you wrote “The retry count resets.” Recheck this against the current files. What changed and what still holds?"
    );
    assert!(ctrl.render_snapshot().unedited_recheck);
    assert_eq!(ctrl.state().turns()[0].answer, format!("{work}{answer}"));
}

#[test]
fn task_evidence_reopens_only_the_linked_turn_even_when_it_is_on_an_earlier_page() {
    let mut ctrl = connected_controller();
    ctrl.handle_intent(AgentIntent::DrawerOpened);
    act(&mut ctrl, ThreadAction::Open("child".into()));
    ctrl.handle_event(completed_assignment("child"));
    ctrl.handle_event(finding("child", "retry"));
    use super::TaskPlace;
    let source = |target| ThreadAction::TaskSource {
        child: "child".into(),
        target,
    };
    act(&mut ctrl, source(TaskPlace::Assignment));
    assert_eq!(ctrl.render_snapshot().place.unwrap().turn, 1);
    assert!(ctrl.render_snapshot().opened_turns.contains(&1));
    act(&mut ctrl, ThreadAction::TaskDetails("child".into()));
    assert!(ctrl.render_snapshot().task_details);
    act(&mut ctrl, source(TaskPlace::Answer));
    let answer = ctrl.render_snapshot();
    assert!(!answer.task_details && !answer.opened_turns.contains(&1) && !answer.expanded_context.contains(&1));
    assert_eq!(answer.place.unwrap().turn, 1);
    ctrl.handle_intent(AgentIntent::DraftChanged("Mine".into()));
    act(&mut ctrl, source(TaskPlace::Parent));
    let effects = ctrl.handle_event(
        super::wire::parse_agent_event(&serde_json::json!({
            "reply":"resumed","thread":"parent","more":true,"turns":[{"turn":30,"message":"Later"}]
        }))
        .unwrap(),
    );
    assert!(has_command(
        &effects,
        |cmd| matches!(cmd,AgentCommand::EarlierTurns{thread,before:30} if thread=="parent")
    ));
    let snap = ctrl.render_snapshot();
    assert_eq!(snap.place.unwrap().turn, 2);
    assert!(snap.opened_turns.contains(&2) && snap.expanded_context.contains(&2));
    assert!(snap.task_evidence.is_none());
    assert_eq!(ctrl.draft_for("child"), Some("Mine"));
}

#[test]
fn task_evidence_reads_a_cut_answer_in_order_and_ignores_stale_and_duplicate_slices() {
    let mut ctrl = connected_controller();
    ctrl.handle_intent(AgentIntent::DrawerOpened);
    act(&mut ctrl, ThreadAction::Open("child".into()));
    ctrl.handle_event(completed_assignment("child"));
    ctrl.handle_event(finding("child", "retry"));
    act(&mut ctrl, ThreadAction::DraftRecheck("child".into()));
    let prepared = ctrl.current_draft().to_owned();
    let read = || ThreadAction::ReadAnswer {
        thread: "child".into(),
        turn: 1,
    };
    assert!(has_command(
        &act(&mut ctrl, read()),
        |cmd| matches!(cmd,AgentCommand::ReadAnswer{thread,turn:1,offset:5} if thread=="child")
    ));
    let slice = |thread: &str, turn: u64, offset: u64, text: &str| {
        super::wire::parse_agent_event(&serde_json::json!({
            "reply":"text","thread":thread,"turn":turn,"text":"answer","offset":offset,"bytes":8,"slice":text
        }))
        .unwrap()
    };
    ctrl.handle_event(slice("other", 1, 5, "bad"));
    ctrl.handle_event(slice("child", 2, 5, "bad"));
    ctrl.handle_event(slice("child", 1, 4, "bad"));
    ctrl.handle_event(slice("child", 1, 5, "oversize"));
    assert_eq!(ctrl.state().turns()[0].answer, "café…");
    ctrl.handle_event(slice("child", 1, 5, " 1"));
    ctrl.handle_event(slice("child", 1, 5, " 1"));
    assert_eq!(ctrl.state().turns()[0].answer, "café 1…");
    ctrl.handle_event(slice("child", 1, 7, "!"));
    assert_eq!(ctrl.state().turns()[0].answer, "café 1!");
    assert!(ctrl.state().turns()[0].cut_answer.is_none());
    assert_eq!(ctrl.current_draft(), prepared);
    assert!(ctrl.render_snapshot().unedited_recheck);
    act(&mut ctrl, ThreadAction::ClearRecheck("child".into()));
    assert!(ctrl.current_draft().is_empty());
    assert!(!has_command(&act(&mut ctrl, read()), |cmd| matches!(
        cmd,
        AgentCommand::ReadAnswer { .. }
    )));
}

#[test]
fn task_evidence_rechecks_on_reopening_the_drawer_during_a_check() {
    let mut ctrl = connected_controller();
    ctrl.handle_intent(AgentIntent::DrawerOpened);
    act(&mut ctrl, ThreadAction::Open("child".into()));
    ctrl.handle_event(completed_assignment("child"));
    assert!(ctrl.render_snapshot().checking_evidence);
    ctrl.handle_intent(AgentIntent::DrawerClosed);
    ctrl.handle_intent(AgentIntent::DrawerOpened);
    let mut early = finding("child", "retry");
    if let AgentEvent::TaskEvidence {
        evidence: Some(record), ..
    } = &mut early
    {
        record.assigned.source.as_mut().unwrap().folder_changed = Some(false);
    }
    assert!(has_command(
        &ctrl.handle_event(early),
        |cmd| matches!(cmd, AgentCommand::TaskEvidence {thread} if thread=="child")
    ));
    let pending = ctrl.render_snapshot();
    assert!(pending.checking_evidence && pending.task_evidence.is_none());
    ctrl.handle_event(finding("child", "retry"));
    let checked = ctrl.render_snapshot();
    assert!(!checked.checking_evidence);
    assert_eq!(
        checked
            .task_evidence
            .unwrap()
            .assigned
            .source
            .as_ref()
            .unwrap()
            .folder_changed,
        Some(true)
    );
}

#[test]
fn task_evidence_rechecks_the_turn_in_the_warning_and_jumps_to_its_answer() {
    for (original, follow_up, stopped, target, quote) in [
        (false, true, false, 2, "The count survives."),
        (true, true, false, 1, "The count resets."),
        (false, false, false, 1, "The count resets."),
        (false, true, true, 1, "The count resets."),
    ] {
        let mut ctrl = connected_controller();
        ctrl.handle_intent(AgentIntent::DrawerOpened);
        act(&mut ctrl, ThreadAction::Open("child".into()));
        let answer = if stopped { "" } else { "The count survives." };
        ctrl.handle_event(super::wire::parse_agent_event(&serde_json::json!({
            "reply":"resumed","thread":"child","parent":{"access":"files-only","thread":"parent","turn":2,"task":"retry","group":"retry-group"},
            "turns":[{"turn":1,"message":"Check retry","state":"done","answer":"The count resets."},
                     {"turn":2,"message":"Check again","state":if stopped {"stopped"} else {"done"},"answer":answer}]
        })).unwrap());
        let mut event = finding("child", "retry");
        if let AgentEvent::TaskEvidence {
            evidence: Some(record), ..
        } = &mut event
        {
            record.assigned.source.as_mut().unwrap().folder_changed = Some(original);
            let mut latest = record.assigned.clone();
            latest.turn = 2;
            latest.answer_bytes = answer.len() as u64;
            latest.source.as_mut().unwrap().folder_changed = Some(follow_up);
            record.latest = Some(latest);
        }
        ctrl.handle_event(event);
        act(&mut ctrl, ThreadAction::DraftRecheck("child".into()));
        assert!(
            ctrl.current_draft()
                .starts_with(&format!("In turn {target} you wrote “{quote}”")),
            "{}",
            ctrl.current_draft()
        );
        act(
            &mut ctrl,
            ThreadAction::TaskSource {
                child: "child".into(),
                target: super::TaskPlace::Answer,
            },
        );
        assert_eq!(ctrl.render_snapshot().place.unwrap().turn, target);
        act(
            &mut ctrl,
            ThreadAction::TaskSource {
                child: "child".into(),
                target: super::TaskPlace::Assignment,
            },
        );
        assert_eq!(ctrl.render_snapshot().place.unwrap().turn, 1);
    }
}

#[test]
fn task_evidence_does_not_assume_a_stopped_turn_reached_a_finding() {
    for (answer, draft) in [
        (
            "",
            "Check the assignment from turn 1 against the current files. What did you find?",
        ),
        (
            "Looking.",
            "Recheck turn 1 against the current files. What changed and what still holds?",
        ),
    ] {
        let mut ctrl = connected_controller();
        ctrl.handle_intent(AgentIntent::DrawerOpened);
        act(&mut ctrl, ThreadAction::Open("child".into()));
        ctrl.handle_event(super::wire::parse_agent_event(&serde_json::json!({
            "reply":"resumed","thread":"child","parent":{"access":"files-only","thread":"parent","turn":2,"task":"retry","group":"retry-group"},
            "turns":[{"turn":1,"message":"Check retry","state":"stopped","answer":answer}]
        })).unwrap());
        let mut event = finding("child", "retry");
        if let AgentEvent::TaskEvidence {
            evidence: Some(record), ..
        } = &mut event
        {
            record.assigned.answer_bytes = answer.len() as u64;
            record.outcome = crowbar_protocol::lever::TaskState::Stopped;
        }
        ctrl.handle_event(event);
        act(&mut ctrl, ThreadAction::DraftRecheck("child".into()));
        assert_eq!(ctrl.current_draft(), draft);
    }
}

#[test]
fn task_evidence_omits_list_markers_from_the_finding() {
    let AgentEvent::Resumed(mut record) = completed_assignment("child") else {
        unreachable!()
    };
    let answer = &mut record.turns[0];
    answer.cut_answer = None;
    for prefix in ["- ", "* ", "+ ", "1) ", "23. ", ""] {
        answer.answer = format!("{prefix}**The retry count resets.** Persist it.");
        assert_eq!(answer.finding_excerpt(), Some("The retry count resets."), "{prefix}");
    }
}

fn prepared_recheck() -> AgentController {
    let mut ctrl = connected_controller();
    ctrl.handle_intent(AgentIntent::DrawerOpened);
    act(&mut ctrl, ThreadAction::Open("child".into()));
    ctrl.handle_event(completed_assignment("child"));
    ctrl.handle_event(finding("child", "retry"));
    act(&mut ctrl, ThreadAction::DraftRecheck("child".into()));
    assert!(ctrl.render_snapshot().unedited_recheck);
    ctrl
}

#[test]
fn task_evidence_a_recheck_includes_a_text_quote_without_attaching_images() {
    use super::controller::{QuoteTarget, StagedImage};
    let mut ctrl = prepared_recheck();
    let original = ctrl.current_draft().to_owned();
    ctrl.handle_intent(AgentIntent::AddQuote(Box::new(crate::agent::controller::QuoteInput {
        at: crate::agent::controller::QuoteAt::Chosen(QuoteTarget::Thread("child".into())),
        preview: "picture".into(),
        markdown: "picture".into(),
        is_code: false,
        code_language: None,
        comment: String::new(),
        source: None,
        images: vec![StagedImage {
            id: 0,
            mime_type: "image/png".into(),
            width: 5,
            height: 5,
            label: None,
            data_base64: "iVBORw0KGgo=".into(),
            source_path: None,
        }],
    })));
    assert!(ctrl.render_snapshot().staged_quotes.is_empty());
    ctrl.handle_intent(AgentIntent::AddQuote(Box::new(crate::agent::controller::QuoteInput {
        preview: "Just the second attempt".into(),
        markdown: "Just the **second** attempt".into(),
        is_code: false,
        code_language: None,
        comment: String::new(),
        ..Default::default()
    })));
    let snapshot = ctrl.render_snapshot();
    assert_eq!(snapshot.staged_quotes.len(), 1);
    let expected = super::controller::compose_message_with_quotes(&snapshot.staged_quotes, &original);
    let send = ctrl.handle_intent(AgentIntent::Enter);
    assert!(
        send.iter().any(|e| matches!(e,
            AgentEffect::SendLeverCommand(AgentCommand::Recheck {thread,task,text,..}) |
            AgentEffect::ResumeAndSend{command:AgentCommand::Recheck {thread,task,text,..},..}
            if thread=="child" && task=="retry" && text==&expected && text.contains("**second**")
        )),
        "{send:?}"
    );
}

#[test]
fn task_evidence_an_orphaned_draft_can_be_cleared_but_never_sent_as_a_plain_message() {
    let mut ctrl = prepared_recheck();
    ctrl.handle_event(AgentEvent::Lifecycle {
        thread: "parent".into(),
        deleted: true,
        warning: None,
        announced: true,
    });
    let AgentEvent::Resumed(mut child) = completed_assignment("child") else {
        unreachable!()
    };
    child.parent = None;
    ctrl.handle_event(AgentEvent::Resumed(child));
    assert!(ctrl.state().task_parent().is_none());
    assert!(ctrl.render_snapshot().unedited_recheck);
    ctrl.handle_intent(AgentIntent::Enter);
    assert_eq!(ctrl.state().error(), Some("This assignment is no longer available."));
    assert!(ctrl.render_snapshot().unedited_recheck);
    act(&mut ctrl, ThreadAction::ClearRecheck("child".into()));
    assert!(ctrl.render_snapshot().recheck.is_none());
    assert!(ctrl.current_draft().is_empty());
}

#[test]
fn a_delegate_shows_a_suggestion_only_once_independent_with_its_parents_access() {
    use super::wire::parse_agent_event;
    use crowbar_protocol::lever::DelegateAccess;
    use serde_json::json;
    for access in DelegateAccess::ALL {
        for independent in [false, true] {
            let mut ctrl = controller_with_two_threads();
            let resumed = parse_agent_event(&json!({
                "reply":"resumed","thread":"t-1",
                "parent":{"thread":"parent","turn":1,"task":"k","group":"g","access":access.id(),"independent":independent},
                "suggestion":{"turn":2,"text":"Add tests"},
                "turns":[
                    {"turn":1,"message":"Build it","state":"done","origin":"assignment"},
                    {"turn":2,"message":"Check it","state":"done"}
                ]
            }))
            .unwrap();
            ctrl.handle_event(resumed);
            let expected = (independent && access == DelegateAccess::Parent).then_some("Add tests");
            assert_eq!(ctrl.suggestion(), expected, "{access:?}, independent={independent}");
        }
    }
}

#[test]
fn prompt_suggestions_never_send_or_overwrite_a_draft_and_dismissal_survives_resume() {
    use super::wire::parse_agent_event;
    use serde_json::json;
    let mut ctrl = controller_with_two_threads();
    let resume = || {
        parse_agent_event(&json!({"reply":"resumed","thread":"t-1","suggestion":{"turn":1,"text":"Add tests"},"turns":[{"turn":1,"message":"Build it","state":"done"}]})).unwrap()
    };
    ctrl.handle_event(resume());
    assert_eq!(ctrl.suggestion(), Some("Add tests"));
    ctrl.handle_intent(AgentIntent::PickerOpened);
    assert!(ctrl.suggestion().is_none());
    ctrl.handle_intent(AgentIntent::PickerClosed);
    assert_eq!(ctrl.suggestion(), Some("Add tests"));
    let effects = ctrl.handle_intent(AgentIntent::Enter);
    assert!(!has_command(&effects, |cmd| matches!(cmd, AgentCommand::Send { .. })));
    ctrl.handle_intent(AgentIntent::DraftChanged("Mine".into()));
    assert_eq!(ctrl.suggestion(), None);
    ctrl.handle_intent(AgentIntent::AcceptSuggestion("Add tests".into()));
    assert_eq!(ctrl.current_draft(), "Mine");
    ctrl.handle_intent(AgentIntent::DraftChanged(String::new()));
    ctrl.handle_event(AgentEvent::PromptSuggestion {
        thread: "t-1".into(),
        turn: 2,
        text: Some("Wrong turn".into()),
    });
    assert_eq!(ctrl.suggestion(), Some("Add tests"));
    ctrl.handle_intent(AgentIntent::Dismiss);
    ctrl.handle_event(resume());
    assert_eq!(ctrl.suggestion(), None);
}

#[test]
fn spelling_ignores_follow_a_draft_until_it_is_discarded_or_sent() {
    let mut ctrl = controller_with_two_threads();
    act(&mut ctrl, ThreadAction::New);
    let first = ctrl.spelling_scope();
    ctrl.handle_intent(AgentIntent::DraftChanged("instalation".into()));
    assert!(ctrl.spelling_scope().same_scope(&first));
    first.ignore("instalation");
    let id = ctrl.render_snapshot().active_unsent.unwrap();
    act(&mut ctrl, ThreadAction::New);
    ctrl.handle_intent(AgentIntent::DraftChanged("instalation".into()));
    assert!(!ctrl.spelling_scope().contains("instalation"));
    ctrl.spelling_scope().ignore("other");
    let second = ctrl.render_snapshot().active_unsent.unwrap();
    act(&mut ctrl, ThreadAction::DiscardDraft(second));
    assert!(!ctrl.spelling_scope().contains("other"));
    act(&mut ctrl, ThreadAction::OpenDraft(id));
    assert!(ctrl.spelling_scope().contains("instalation"));
    ctrl.handle_intent(AgentIntent::DrawerClosed);
    ctrl.handle_intent(AgentIntent::DrawerOpened);
    assert!(ctrl.spelling_scope().same_scope(&first));
    ctrl.handle_intent(AgentIntent::Enter);
    assert!(ctrl.spelling_scope().same_scope(&first));
    ctrl.handle_event(AgentEvent::Sent {
        thread: "third".into(),
        turn: 1,
    });
    assert!(!ctrl.spelling_scope().contains("instalation"));
    ctrl.handle_event(AgentEvent::Done {
        thread: "third".into(),
        turn: 1,
    });
    ctrl.handle_intent(AgentIntent::DraftChanged("mistkae".into()));
    ctrl.spelling_scope().ignore("mistkae");
    ctrl.handle_intent(AgentIntent::Enter);
    ctrl.handle_intent(AgentIntent::DraftChanged("mistkae\nmistkae".into()));
    ctrl.handle_event(AgentEvent::Sent {
        thread: "third".into(),
        turn: 2,
    });
    assert_eq!(ctrl.current_draft(), "mistkae");
    assert!(!ctrl.spelling_scope().contains("mistkae"));
}

#[test]
fn spelling_ignores_never_cross_answers_threads_or_the_stashed_draft() {
    let mut ctrl = connected_controller();
    ctrl.handle_intent(AgentIntent::DrawerOpened);
    act(&mut ctrl, ThreadAction::Open("first".into()));
    ctrl.handle_intent(AgentIntent::DraftChanged("stashed".into()));
    ctrl.spelling_scope().ignore("stashed");
    ctrl.handle_event(waiting_child("first"));
    assert!(ctrl.spelling_scope().contains("stashed"));
    ctrl.handle_intent(AgentIntent::AskToggleCollapsed);
    assert!(!ctrl.spelling_scope().contains("stashed"));
    ctrl.handle_intent(AgentIntent::DraftChanged("mistkae".into()));
    ctrl.spelling_scope().ignore("mistkae");
    ctrl.handle_intent(AgentIntent::DrawerClosed);
    ctrl.handle_intent(AgentIntent::DrawerOpened);
    assert!(ctrl.spelling_scope().contains("mistkae"));
    act(&mut ctrl, ThreadAction::Open("second".into()));
    ctrl.handle_event(waiting_child("second"));
    ctrl.handle_intent(AgentIntent::DraftChanged("mistkae".into()));
    assert!(!ctrl.spelling_scope().contains("mistkae"));
    act(&mut ctrl, ThreadAction::Open("first".into()));
    ctrl.handle_event(waiting_child("first"));
    assert!(ctrl.spelling_scope().contains("mistkae"));
    let mut request = ctrl.state().turns()[0].requests[0].clone();
    request.state = RequestState::Answered;
    ctrl.handle_event(AgentEvent::Request {
        thread: "first".into(),
        turn: 1,
        request,
    });
    assert_eq!(ctrl.current_draft(), "stashed");
    assert!(ctrl.spelling_scope().contains("stashed"));
    assert!(!ctrl.spelling_scope().contains("mistkae"));
    ctrl.handle_event(waiting_child("first"));
    assert!(!ctrl.spelling_scope().contains("mistkae"));
}

#[test]
fn answers_reach_the_thread_that_sent_and_leave_the_one_in_view_alone() {
    let mut ctrl = controller_with_two_threads();
    ctrl.handle_event(AgentEvent::Offer(sample_offer()));
    ctrl.handle_intent(AgentIntent::DraftChanged("For the first".into()));
    let first = ctrl.handle_intent(AgentIntent::Enter);
    assert!(has_command(
        &first,
        |cmd| matches!(cmd, AgentCommand::Send { thread: Some(t), .. } if t == "t-1")
    ));
    act(&mut ctrl, ThreadAction::Open("t-2".into()));
    ctrl.handle_event(super::tests::lever_event(
        serde_json::json!({"reply":"resumed","thread":"t-2","turns":[]}),
    ));
    ctrl.handle_intent(AgentIntent::DraftChanged("For the second".into()));
    let second = ctrl.handle_intent(AgentIntent::Enter);
    assert!(has_command(
        &second,
        |cmd| matches!(cmd, AgentCommand::Send { thread: Some(t), .. } if t == "t-2")
    ));

    let refused = ctrl.handle_event(refusal(&first, "storage-error", "The disk is full."));
    no_send(&refused);
    assert_eq!(ctrl.state().thread(), Some("t-2"));
    assert_eq!(
        ctrl.state().error(),
        Some("The message in “First” was not sent. It is still in its message box. The disk is full.")
    );
    assert_eq!(ctrl.draft_for("t-1"), Some("For the first"));
    assert!(ctrl.state().sending(), "the second one still waits for its own answer");

    ctrl.handle_event(super::tests::lever_event(serde_json::json!({
        "reply":"queued","thread":"t-2","turn":1,"queued":"q-2","state":"steering"
    })));
    assert!(!ctrl.state().sending());
    assert_eq!(ctrl.current_draft(), "");
    assert_eq!(ctrl.draft_for("t-1"), Some("For the first"));
}

fn no_send(effects: &[AgentEffect]) {
    assert!(!has_command(effects, |cmd| matches!(cmd, AgentCommand::Send { .. })));
}

#[test]
fn a_first_message_answered_elsewhere_keeps_the_view_and_its_thread_for_a_reconnect() {
    let mut ctrl = controller_with_two_threads();
    ctrl.handle_event(AgentEvent::Offer(sample_offer()));
    act(&mut ctrl, ThreadAction::New);
    ctrl.handle_intent(AgentIntent::DraftChanged("Start something".into()));
    let sent = ctrl.handle_intent(AgentIntent::Enter);
    assert!(has_command(&sent, |cmd| matches!(
        cmd,
        AgentCommand::Send { thread: None, .. }
    )));
    act(&mut ctrl, ThreadAction::Open("t-2".into()));
    ctrl.handle_event(super::tests::lever_event(
        serde_json::json!({"reply":"resumed","thread":"t-2","turns":[]}),
    ));
    let began = ctrl.handle_event(AgentEvent::Sent {
        thread: "t-3".into(),
        turn: 1,
    });
    assert_eq!(ctrl.state().thread(), Some("t-2"));
    assert!(ctrl.render_snapshot().unsent_threads.is_empty());
    assert!(has_command(&began, |cmd| matches!(
        cmd,
        AgentCommand::RememberThread(source) if source.thread() == "t-2"
    )));
}

fn refused_untagged() -> AgentEvent {
    AgentEvent::Error {
        code: "invalid-model".into(),
        message: "Not offered.".into(),
        request: None,
    }
}

#[test]
fn a_refusal_of_something_else_never_ends_a_message_that_is_on_its_way() {
    let mut ctrl = controller_with_two_threads();
    ctrl.handle_event(AgentEvent::Offer(sample_offer()));
    ctrl.handle_intent(AgentIntent::DraftChanged("For the first".into()));
    let first = ctrl.handle_intent(AgentIntent::Enter);

    ctrl.handle_event(refused_untagged());
    assert!(ctrl.state().sending(), "a refused Model is not a refused message");
    no_send(&ctrl.handle_intent(AgentIntent::Enter));

    act(&mut ctrl, ThreadAction::Open("t-2".into()));
    ctrl.handle_event(super::tests::lever_event(serde_json::json!({
        "reply":"error","code":"storage-error","message":"The disk is full.","request":"t-2"
    })));
    assert!(!ctrl.state().loading(), "the thread that did not open says so");
    assert_eq!(ctrl.state().error(), Some("The disk is full."));
    assert!(ctrl.state().sends_from(Some("t-1")));

    ctrl.handle_intent(AgentIntent::DraftChanged("For the second".into()));
    let second = ctrl.handle_intent(AgentIntent::Enter);
    ctrl.handle_event(refusal(&second, "storage-error", "No room."));
    assert!(!ctrl.state().sending());
    assert_eq!(ctrl.current_draft(), "For the second");
    assert!(ctrl.state().sends_from(Some("t-1")), "the first one has no answer yet");

    ctrl.handle_event(refusal(&first, "storage-error", "No room."));
    assert!(!ctrl.state().sends_from(Some("t-1")));
    assert_eq!(ctrl.draft_for("t-1"), Some("For the first"));
}

#[test]
fn a_late_refusal_to_open_a_thread_leaves_the_one_in_view_alone() {
    let mut ctrl = controller_with_two_threads();
    act(&mut ctrl, ThreadAction::Open("t-2".into()));
    act(&mut ctrl, ThreadAction::Open("t-1".into()));
    assert!(ctrl.state().loading());
    let refused = |thread: &str| {
        super::tests::lever_event(serde_json::json!({
            "reply":"error","code":"no-thread","message":"There is no such thread.","request":thread
        }))
    };
    ctrl.handle_event(refused("t-2"));
    assert_eq!(ctrl.state().thread(), Some("t-1"));
    assert!(ctrl.state().loading());
    assert_eq!(ctrl.state().error(), None);
    ctrl.handle_event(refused("t-1"));
    assert_eq!(ctrl.state().thread(), None);
}

#[test]
fn trying_a_message_again_never_answers_for_a_first_message_that_waits() {
    for accepted in [false, true] {
        let mut ctrl = controller_with_two_threads();
        ctrl.handle_event(AgentEvent::Offer(sample_offer()));
        ctrl.handle_event(super::tests::lever_event(serde_json::json!({
            "reply":"resumed","thread":"t-1","turns":[{"turn":1,"message":"Install it","state":"failed",
                "error":"Unreachable","failure":{"cause":"unreachable","harness":"Codex"},"retry":{}}]
        })));
        let retry = act(&mut ctrl, ThreadAction::RetryTurn { turn: 1, repeat: false });
        assert!(
            has_command(&retry, |cmd| matches!(cmd, AgentCommand::Retry { .. })),
            "{retry:?} {:?} {:?} {:?}",
            ctrl.render_snapshot().send_blocker(),
            ctrl.state().turns(),
            ctrl.state().working()
        );

        act(&mut ctrl, ThreadAction::New);
        ctrl.handle_intent(AgentIntent::DraftChanged("Start something".into()));
        let first = ctrl.handle_intent(AgentIntent::Enter);
        let effects = ctrl.handle_event(AgentEvent::Sent {
            thread: "t-1".into(),
            turn: 2,
        });
        assert!(
            !effects
                .iter()
                .any(|effect| matches!(effect, AgentEffect::SetComposerText(_)))
        );
        assert_eq!(ctrl.state().thread(), None);
        assert!(
            ctrl.state().sending(),
            "the first message still waits for its own answer"
        );
        assert_eq!(ctrl.current_draft(), "Start something");
        if accepted {
            ctrl.handle_event(AgentEvent::Sent {
                thread: "t-3".into(),
                turn: 1,
            });
            assert_eq!(ctrl.state().thread(), Some("t-3"));
            assert_eq!(ctrl.current_draft(), "");
        } else {
            ctrl.handle_event(refusal(&first, "storage-error", "The disk is full."));
            assert_eq!(ctrl.current_draft(), "Start something");
            assert_eq!(ctrl.render_snapshot().unsent_threads.len(), 1);
        }
        assert!(!ctrl.state().sending());
    }
}

#[test]
fn a_thread_left_while_it_ends_never_pulls_the_person_back() {
    for (delete, refused, back) in [false, true]
        .into_iter()
        .flat_map(|delete| [(delete, false), (delete, true)])
        .flat_map(|(delete, refused)| [(delete, refused, false), (delete, refused, true)])
    {
        let case = format!("delete {delete}, refused {refused}, back {back}");
        let mut ctrl = controller_with_two_threads();
        ctrl.handle_event(AgentEvent::Offer(sample_offer()));
        ctrl.handle_intent(AgentIntent::DraftChanged("For the first".into()));
        ctrl.handle_intent(AgentIntent::Enter);
        act(&mut ctrl, ThreadAction::Open("t-2".into()));
        ctrl.handle_event(super::tests::lever_event(
            serde_json::json!({"reply":"resumed","thread":"t-2","turns":[]}),
        ));
        ctrl.handle_intent(AgentIntent::DraftChanged("For the second".into()));
        if delete {
            act(&mut ctrl, ThreadAction::AskDeleteThread("t-2".into()));
            act(&mut ctrl, ThreadAction::Delete);
        } else {
            act(&mut ctrl, ThreadAction::ArchiveThread("t-2".into()));
        }
        assert!(ctrl.state().loading(), "{case}");
        let there = if back {
            act(&mut ctrl, ThreadAction::Open("t-1".into()));
            Some("t-1")
        } else {
            act(&mut ctrl, ThreadAction::New);
            ctrl.handle_intent(AgentIntent::DraftChanged("Start something".into()));
            None
        };
        assert_eq!(ctrl.state().thread(), there, "{case}");

        ctrl.handle_event(if refused {
            AgentEvent::EndRefused {
                thread: "t-2".into(),
                code: "storage-error".into(),
                message: "The record could not be written.".into(),
            }
        } else {
            AgentEvent::Lifecycle {
                thread: "t-2".into(),
                deleted: delete,
                warning: None,
                announced: false,
            }
        });
        assert_eq!(ctrl.state().thread(), there, "{case}");
        assert!(!ctrl.state().list_view(), "{case}");
        assert_eq!(ctrl.state().loading(), back, "{case}");
        assert_eq!(ctrl.state().error().is_some(), refused, "{case}");
        assert!(ctrl.state().sends_from(Some("t-1")), "{case}");
        let written = if back { "For the first" } else { "Start something" };
        assert_eq!(ctrl.current_draft(), written, "{case}");
        let kept = refused || !delete;
        assert_eq!(ctrl.draft_for("t-2").is_some(), kept, "{case}");
    }
}

#[test]
fn trying_a_message_again_leaves_a_refused_one_in_the_box() {
    for elsewhere in [false, true] {
        let mut ctrl = controller_with_two_threads();
        ctrl.handle_event(AgentEvent::Offer(sample_offer()));
        let failed = || {
            super::tests::lever_event(serde_json::json!({
                "reply":"resumed","thread":"t-1","turns":[{"turn":1,"message":"Install it","state":"failed",
                    "error":"Unreachable","failure":{"cause":"unreachable","harness":"Codex"},"retry":{}}]
            }))
        };
        ctrl.handle_event(failed());
        ctrl.handle_intent(AgentIntent::DraftChanged("Use the mirror".into()));
        let sent = ctrl.handle_intent(AgentIntent::Enter);
        if elsewhere {
            act(&mut ctrl, ThreadAction::Open("t-2".into()));
        }
        ctrl.handle_event(refusal(&sent, "storage-error", "The disk is full."));
        if elsewhere {
            act(&mut ctrl, ThreadAction::Open("t-1".into()));
            ctrl.handle_event(failed());
        }
        assert_eq!(ctrl.current_draft(), "Use the mirror");

        let retry = act(&mut ctrl, ThreadAction::RetryTurn { turn: 1, repeat: false });
        assert!(has_command(&retry, |cmd| matches!(cmd, AgentCommand::Retry { .. })));
        let answered = ctrl.handle_event(AgentEvent::Sent {
            thread: "t-1".into(),
            turn: 2,
        });
        assert!(
            !answered
                .iter()
                .any(|effect| matches!(effect, AgentEffect::SetComposerText(_))),
            "elsewhere: {elsewhere}, {answered:?}"
        );
        assert_eq!(ctrl.current_draft(), "Use the mirror", "elsewhere: {elsewhere}");
        assert!(!ctrl.state().sending());
    }
}

proptest::proptest! {
    #[test]
    fn any_order_of_sends_and_answers_sends_each_message_once_and_clears_only_what_was_saved(
        steps in proptest::collection::vec((0u8..7, 0usize..4), 1..50)
    ) {
        use proptest::prelude::*;
        let threads = ["t-1", "t-2"];
        let mut ctrl = controller_with_two_threads();
        ctrl.handle_event(AgentEvent::Offer(sample_offer()));
        let mut open = 0;
        let mut loaded = true;
        let mut opening = Vec::new();
        let mut boxes = [String::new(), String::new()];
        let mut unanswered: Vec<(usize, String, AgentEvent)> = Vec::new();
        for (step, (action, pick)) in steps.into_iter().enumerate() {
            match action {
                0 => {
                    prop_assert!(ctrl.can_open_from_launcher(), "something unanswered holds the person");
                    let target = pick % 2;
                    if open != target {
                        let effects = act(&mut ctrl, ThreadAction::Open(threads[target].into()));
                        let asked = has_command(&effects, |cmd| matches!(cmd, AgentCommand::Select { .. }));
                        prop_assert!(asked, "it asks Lever for the thread at once");
                        opening.push(target);
                        (open, loaded) = (target, false);
                    }
                }
                1 => {
                    boxes[open] = format!("{step}: a message");
                    ctrl.handle_intent(AgentIntent::DraftChanged(boxes[open].clone()));
                }
                2 => {
                    let effects = ctrl.handle_intent(AgentIntent::Enter);
                    let may = loaded
                        && !boxes[open].is_empty()
                        && !unanswered.iter().any(|(thread, ..)| *thread == open);
                    let went = effects.iter().find_map(|effect| match effect {
                        AgentEffect::SendLeverCommand(AgentCommand::Send { thread, text, .. }) => {
                            Some((thread.clone(), text.clone()))
                        }
                        _ => None,
                    });
                    prop_assert_eq!(&went, &may.then(|| (Some(threads[open].to_owned()), boxes[open].clone())));
                    if may {
                        unanswered.push((open, boxes[open].clone(), refusal(&effects, "storage-error", "Not now.")));
                    }
                }
                3 | 4 if !unanswered.is_empty() => {
                    let (thread, text, refused) = unanswered.remove(pick % unanswered.len());
                    if action == 3 {
                        ctrl.handle_event(super::tests::lever_event(serde_json::json!({
                            "reply":"queued","thread":threads[thread],"turn":1,"queued":"q","state":"steering"
                        })));
                        if boxes[thread] == text {
                            boxes[thread].clear();
                        }
                    } else {
                        ctrl.handle_event(refused);
                    }
                }
                5 if !opening.is_empty() => {
                    let thread = opening.remove(pick % opening.len());
                    ctrl.handle_event(super::tests::lever_event(serde_json::json!({
                        "reply":"resumed","thread":threads[thread],"turns":[]
                    })));
                    loaded |= thread == open;
                }
                6 => {
                    ctrl.handle_event(refused_untagged());
                }
                _ => {}
            }
            prop_assert_eq!(ctrl.state().thread(), Some(threads[open]));
            prop_assert_eq!(ctrl.state().loading(), !loaded);
            prop_assert_eq!(ctrl.current_draft(), boxes[open].as_str());
            prop_assert_eq!(ctrl.draft_for(threads[1 - open]).unwrap_or_default(), boxes[1 - open].as_str());
            for (at, thread) in threads.iter().enumerate() {
                let waits = unanswered.iter().any(|(from, ..)| *from == at);
                prop_assert_eq!(ctrl.state().sends_from(Some(thread)), waits);
            }
        }
    }
}
