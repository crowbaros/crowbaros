use super::*;
use crate::agent::controller::{DraftPlace, FolderAction};
use crowbar_protocol::lever::{
    CheckWorkFolder, CopyStart, CreateProjectCopy, FolderWriter, GitStarts, LaunchWorkspace, ProjectCopy, WorkFolder,
};
use serde_json::json;

fn choose(ctrl: &mut AgentController, action: FolderAction) -> Vec<AgentEffect> {
    act(ctrl, ThreadAction::WorkFolder(action))
}

fn found(project: &str, folder: &str) -> WorkFolder {
    WorkFolder {
        project: project.into(),
        folder: folder.into(),
        copy_by_default: false,
        earlier: None,
        recovery_points: Vec::new(),
        git: None,
        setup: Vec::new(),
        writers: Vec::new(),
    }
}

fn tell(ctrl: &mut AgentController, folder: WorkFolder) {
    ctrl.handle_event(AgentEvent::WorkFolder {
        request: CheckWorkFolder {
            project: folder.project.clone(),
            folder: Some(folder.folder.clone()),
            request_id: None,
        },
        found: Ok(Box::new(folder)),
    });
}

fn asked(effects: &[AgentEffect]) -> Vec<CheckWorkFolder> {
    effects
        .iter()
        .filter_map(|effect| match effect {
            AgentEffect::SendLeverCommand(AgentCommand::CheckWorkFolder(request)) => Some(request.clone()),
            _ => None,
        })
        .collect()
}

fn copying(effects: &[AgentEffect]) -> CreateProjectCopy {
    effects
        .iter()
        .find_map(|effect| match effect {
            AgentEffect::SendLeverCommand(AgentCommand::CreateProjectCopy(request)) => Some(request.clone()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("{effects:?}"))
}

fn cancelled(effects: &[AgentEffect]) -> Option<&str> {
    effects.iter().find_map(|effect| match effect {
        AgentEffect::SendLeverCommand(AgentCommand::CancelProjectCopy(request)) => Some(request.key.as_str()),
        _ => None,
    })
}

fn copy_of(request: &CreateProjectCopy) -> Box<ProjectCopy> {
    let copy = json!({
        "id":"c-one","project":request.project,"key":request.key,"start":request.start,"created_at":1,
        "files":3,"bytes":26,
        "exclusions":[{"reason":"sensitive","count":1,"examples":[".env"]}],
        "source":{"path":request.folder,"identity":"source"},
        "working":{"path":"/state/copies/c-one","identity":"copy"}
    });
    Box::new(serde_json::from_value(copy).unwrap())
}

fn finish(ctrl: &mut AgentController, request: &CreateProjectCopy, made: Result<(), &str>) -> Vec<AgentEffect> {
    ctrl.handle_event(AgentEvent::CopyFinished {
        key: request.key.clone(),
        made: made.map(|()| copy_of(request)).map_err(str::to_owned),
    })
}

fn place(ctrl: &AgentController) -> DraftPlace {
    ctrl.render_snapshot().work_place.unwrap().workspace.place
}

#[test]
fn a_draft_offers_the_same_delegates_in_the_project_folder_and_in_a_copy() {
    let asked = |effects: &[AgentEffect]| {
        effects.iter().any(|effect| {
            matches!(
                effect,
                AgentEffect::SendLeverCommand(AgentCommand::FetchDelegateTargets { .. })
            )
        })
    };
    let offered = |ctrl: &AgentController| {
        let menu = ctrl.menu().unwrap();
        let item = menu.items.iter().rfind(|item| item.refusal.is_none()).unwrap();
        (item.label.clone(), item.detail.clone())
    };
    for by_default in [true, false] {
        let mut ctrl = draft("");
        ctrl.handle_intent(AgentIntent::DrawerOpened);
        assert!(asked(
            &ctrl.handle_intent(AgentIntent::DraftChanged("Check it with @".into()))
        ));
        let key = ctrl.state().delegate_targets_key();
        assert_eq!((&key.thread, key.cwd.as_deref()), (&None, Some("/work/Books")));
        assert_eq!(key.project.as_deref(), Some("one"));
        let target = json!({"instance":"opencode","name":"OpenCode","status":"available","access":"parent",
            "mode":"full-access","models":[{"id":"zen/big-pickle","efforts":["high"]}]});
        ctrl.handle_event(AgentEvent::DelegateTargets {
            saved: None,
            key: key.clone(),
            parent_mode: "full-access".into(),
            capacity: None,
            targets: vec![serde_json::from_value(target).unwrap()],
        });
        let in_folder = offered(&ctrl);
        assert_eq!(in_folder.1, "Full access");

        let folder = WorkFolder {
            copy_by_default: by_default,
            ..found("one", "/work/Books")
        };
        let effects = ctrl.handle_event(AgentEvent::WorkFolder {
            request: CheckWorkFolder {
                project: "one".into(),
                folder: Some("/work/Books".into()),
                request_id: None,
            },
            found: Ok(Box::new(folder)),
        });
        assert!(!asked(&effects));
        assert_eq!(offered(&ctrl), in_folder);
        let effects = choose(&mut ctrl, FolderAction::Create(CopyStart::Current));
        assert!(!asked(&effects));
        let request = copying(&effects);
        assert_eq!(offered(&ctrl), in_folder);
        finish(&mut ctrl, &request, Ok(()));
        assert_eq!((ctrl.state().delegate_targets_key(), offered(&ctrl)), (key, in_folder));
    }
}

fn draft(text: &str) -> AgentController {
    let mut ctrl = restored();
    act(&mut ctrl, ThreadAction::NewInProject("one".into()));
    let scope = ctrl.state().catalog_scope();
    ctrl.handle_event(catalog(scope, AgentEvent::Offer(sample_offer())));
    ctrl.handle_intent(AgentIntent::DraftChanged(text.into()));
    ctrl
}

fn offer(ctrl: &mut AgentController) -> Vec<AgentEffect> {
    let scope = ctrl.state().catalog_scope();
    ctrl.handle_event(catalog(scope, AgentEvent::Offer(sample_offer())))
}

fn sent(ctrl: &mut AgentController) -> (String, Option<LaunchWorkspace>) {
    offer(ctrl);
    let entered = ctrl.handle_intent(AgentIntent::Enter);
    let drafts = archive(&entered);
    let effects = ctrl.handle_event(saved_event(&drafts, true));
    effects
        .iter()
        .find_map(|effect| match effect {
            AgentEffect::SendLeverCommand(AgentCommand::Send { workspace, .. }) => {
                let place = workspace.clone().unwrap();
                Some((place.folder, Some(place.workspace)))
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("{effects:?}"))
}

fn in_copy() -> Option<LaunchWorkspace> {
    Some(LaunchWorkspace::ExistingCopy {
        id: Some("c-one".into()),
        path: None,
    })
}

#[test]
fn a_draft_waits_for_its_copy_shows_what_it_leaves_out_and_sends_only_there() {
    let mut ctrl = draft("Check the ending");
    assert_eq!(place(&ctrl), DraftPlace::Folder);
    let shown = choose(&mut ctrl, FolderAction::Show);
    assert!(has_command(
        &shown,
        |c| matches!(c, AgentCommand::ProjectCopies(q) if q.project == "one")
    ));
    assert_eq!(asked(&shown).len(), 1);
    no_start(&ctrl.handle_intent(AgentIntent::Enter));
    ctrl.handle_event(AgentEvent::ProjectCopies {
        copies: Vec::new(),
        before: None,
    });
    let request = copying(&choose(&mut ctrl, FolderAction::Create(CopyStart::Current)));
    assert_eq!(
        (request.project.as_str(), request.folder.as_deref()),
        ("one", Some("/work/Books"))
    );
    assert!(!ctrl.folder_picker_open());
    assert_eq!(place(&ctrl), DraftPlace::Copying(request.clone()));
    assert!(
        ctrl.render_snapshot()
            .send_blocker()
            .unwrap()
            .contains("Wait for the copy")
    );
    no_start(&ctrl.handle_intent(AgentIntent::Enter));
    ctrl.handle_intent(AgentIntent::DraftChanged("Check the ending again".into()));
    finish(&mut ctrl, &request, Ok(()));
    let DraftPlace::Copy(copy) = place(&ctrl) else {
        panic!("{:?}", place(&ctrl))
    };
    assert_eq!(
        copy.left_out().collect::<Vec<_>>(),
        ["1 item with a sensitive name (.env)"]
    );
    assert_eq!(ctrl.current_draft(), "Check the ending again");
    assert_eq!(sent(&mut ctrl), ("/work/Books".into(), in_copy()));
    ctrl.handle_event(AgentEvent::Sent {
        thread: "t-copy".into(),
        turn: 1,
    });
    let rows = json!([{"thread":"t-copy","title":"Check the ending","turns":1,"working":true,"project":"one",
        "cwd":"/state/copies/c-one","copy_id":"c-one","copy_path":"/state/copies/c-one","copy_source":"/work/Books"}]);
    ctrl.handle_event(AgentEvent::Threads {
        threads: serde_json::from_value(rows).unwrap(),
        finished: false,
    });
    assert_eq!(ctrl.state().cwd(), Some("/state/copies/c-one"));
    assert!(ctrl.render_snapshot().work_place.is_none());
}

#[test]
fn a_failed_copy_keeps_the_draft_and_never_sends_to_the_original_until_that_is_chosen() {
    let mut ctrl = draft("Check the ending");
    let request = copying(&choose(&mut ctrl, FolderAction::Create(CopyStart::Current)));
    finish(&mut ctrl, &request, Err("There is not enough free space."));
    assert_eq!(
        place(&ctrl),
        DraftPlace::Failed {
            request: request.clone(),
            reason: "There is not enough free space.".into()
        }
    );
    no_start(&ctrl.handle_intent(AgentIntent::Enter));
    assert!(ctrl.state().error().unwrap().contains("Choose where to work"));
    assert_eq!(ctrl.current_draft(), "Check the ending");
    assert_eq!(copying(&choose(&mut ctrl, FolderAction::Retry)), request);
    finish(&mut ctrl, &request, Err("Still full."));
    choose(&mut ctrl, FolderAction::Show);
    ctrl.handle_event(AgentEvent::ProjectCopies {
        copies: Vec::new(),
        before: None,
    });
    choose(&mut ctrl, FolderAction::Folder);
    assert_eq!(ctrl.current_draft(), "Check the ending");
    assert_eq!(
        sent(&mut ctrl),
        ("/work/Books".into(), Some(LaunchWorkspace::Root { folder: None }))
    );
}

#[test]
fn cancelling_or_leaving_a_copy_stops_it_and_a_late_copy_changes_nothing() {
    let mut ctrl = draft("Check the ending");
    let request = copying(&choose(&mut ctrl, FolderAction::Create(CopyStart::Current)));
    let effects = choose(&mut ctrl, FolderAction::Cancel);
    assert_eq!(cancelled(&effects), Some(request.key.as_str()));
    assert!(matches!(place(&ctrl), DraftPlace::Failed { .. }));
    finish(&mut ctrl, &request, Ok(()));
    assert!(matches!(place(&ctrl), DraftPlace::Failed { .. }));
    no_start(&ctrl.handle_intent(AgentIntent::Enter));
    assert_eq!(ctrl.current_draft(), "Check the ending");

    let again = copying(&choose(&mut ctrl, FolderAction::Retry));
    let left = retarget(&mut ctrl, Some("two"));
    assert_eq!(cancelled(&left), Some(again.key.as_str()));
    assert_eq!(place(&ctrl), DraftPlace::Folder);
    assert_eq!(
        ctrl.render_snapshot().work_place.unwrap().workspace.folder,
        "/other/Books"
    );

    let mut ctrl = draft("Throw this away");
    let request = copying(&choose(&mut ctrl, FolderAction::Create(CopyStart::Current)));
    let id = active(&ctrl);
    let effects = act(&mut ctrl, ThreadAction::DiscardDraft(id));
    assert_eq!(cancelled(&effects), Some(request.key.as_str()));
}

#[test]
fn a_new_attempt_waits_until_the_cancelled_copy_has_ended() {
    for (retry, cancelled_copy) in [(true, Ok(())), (true, Err("cancelled")), (false, Err("cancelled"))] {
        let mut ctrl = draft("Check the ending");
        let first = copying(&choose(&mut ctrl, FolderAction::Create(CopyStart::Current)));
        assert!(cancelled(&choose(&mut ctrl, FolderAction::Cancel)).is_some());
        let again = if retry {
            FolderAction::Retry
        } else {
            FolderAction::Create(CopyStart::RemoteDefault)
        };
        if !retry {
            choose(&mut ctrl, FolderAction::Show);
            ctrl.handle_event(AgentEvent::ProjectCopies {
                copies: Vec::new(),
                before: None,
            });
        }
        let creates =
            |effects: &[AgentEffect]| has_command(effects, |c| matches!(c, AgentCommand::CreateProjectCopy(_)));
        assert!(!creates(&choose(&mut ctrl, again)));
        assert!(matches!(place(&ctrl), DraftPlace::Copying(_)));
        let second = copying(&finish(&mut ctrl, &first, cancelled_copy));
        assert_eq!(second.key == first.key, retry);
        assert_eq!(place(&ctrl), DraftPlace::Copying(second.clone()));
        finish(&mut ctrl, &second, Ok(()));
        assert!(matches!(place(&ctrl), DraftPlace::Copy(_)));
    }

    let mut ctrl = draft("Bring this back");
    let first = copying(&choose(&mut ctrl, FolderAction::Create(CopyStart::Current)));
    let id = active(&ctrl);
    act(&mut ctrl, ThreadAction::DiscardDraft(id));
    act(&mut ctrl, ThreadAction::UndoOrganization);
    let id = ctrl.render_snapshot().unsent_threads[0].id.clone();
    act(&mut ctrl, ThreadAction::OpenDraft(id));
    assert!(matches!(place(&ctrl), DraftPlace::Failed { .. }));
    choose(&mut ctrl, FolderAction::Retry);
    let second = copying(&finish(&mut ctrl, &first, Err("cancelled")));
    assert_eq!(place(&ctrl), DraftPlace::Copying(second));
}

#[test]
fn a_restart_keeps_the_choice_and_says_when_a_copy_was_interrupted() {
    for ready in [false, true] {
        let mut ctrl = draft("Check the ending");
        let started = choose(&mut ctrl, FolderAction::Create(CopyStart::Current));
        let request = copying(&started);
        let saved = if ready {
            archive(&finish(&mut ctrl, &request, Ok(())))
        } else {
            archive(&started)
        };
        let mut ctrl = AgentController::restore(saved, 40);
        ctrl.handle_event(connected(true));
        ctrl.handle_intent(AgentIntent::DrawerOpened);
        ctrl.handle_event(AgentEvent::Projects(
            vec![],
            vec![super::saved("one", "/work/Books")],
            None,
        ));
        assert_eq!(ctrl.current_draft(), "Check the ending");
        let scope = ctrl.state().catalog_scope();
        ctrl.handle_event(catalog(scope, AgentEvent::Offer(sample_offer())));
        if ready {
            assert_eq!(sent(&mut ctrl), ("/work/Books".into(), in_copy()));
        } else {
            let DraftPlace::Failed { reason, .. } = place(&ctrl) else {
                panic!("{:?}", place(&ctrl))
            };
            assert!(reason.contains("interrupted"));
            no_start(&ctrl.handle_intent(AgentIntent::Enter));
            assert_eq!(copying(&choose(&mut ctrl, FolderAction::Retry)).key, request.key);
        }
    }
}

#[test]
fn a_copy_without_a_message_is_a_draft_to_return_to() {
    let mut ctrl = draft("");
    let request = copying(&choose(&mut ctrl, FolderAction::Create(CopyStart::Current)));
    let id = active(&ctrl);
    act(&mut ctrl, ThreadAction::New);
    assert!(ctrl.render_snapshot().work_place.is_none());
    finish(&mut ctrl, &request, Ok(()));
    act(&mut ctrl, ThreadAction::OpenDraft(id));
    assert!(matches!(place(&ctrl), DraftPlace::Copy(_)));
}

#[test]
fn enter_cannot_create_a_copy_without_an_available_model_while_access_is_pending() {
    let mut ctrl = restored();
    let mut project = super::saved("one", "/work/Books");
    project.start.model = Some("acme/small".into());
    project.start.mode = Some("ask-first".into());
    ctrl.handle_event(AgentEvent::Projects(vec![], vec![project], None));
    act(&mut ctrl, ThreadAction::NewInProject("one".into()));
    tell(
        &mut ctrl,
        WorkFolder {
            copy_by_default: true,
            ..found("one", "/work/Books")
        },
    );
    let mut empty = sample_offer();
    empty.models.clear();
    empty.default_model = None;
    ctrl.handle_event(catalog(ctrl.state().catalog_scope(), AgentEvent::Offer(empty)));
    ctrl.handle_intent(AgentIntent::DraftChanged("Check the ending".into()));
    assert!(ctrl.state().awaiting_instance_access());
    assert!(ctrl.render_snapshot().work_place.unwrap().asks_for_copy());
    assert_eq!(ctrl.render_snapshot().send_blocker(), Some("Choose an available Model"));
    let effects = ctrl.handle_intent(AgentIntent::Enter);
    no_start(&effects);
    assert!(!has_command(&effects, |cmd| matches!(
        cmd,
        AgentCommand::CreateProjectCopy(_)
    )));
    assert_eq!(ctrl.current_draft(), "Check the ending");
}

#[test]
fn a_project_that_starts_in_copies_makes_one_and_waits_for_a_second_send() {
    let mut ctrl = draft("Check the ending");
    tell(
        &mut ctrl,
        WorkFolder {
            copy_by_default: true,
            ..found("one", "/work/Books")
        },
    );
    assert!(ctrl.render_snapshot().work_place.unwrap().asks_for_copy());
    let entered = ctrl.handle_intent(AgentIntent::Enter);
    no_start(&entered);
    let request = copying(&entered);
    finish(&mut ctrl, &request, Ok(()));
    assert!(!ctrl.state().sending());
    assert_eq!(sent(&mut ctrl).1, in_copy());
}

#[test]
fn each_folder_of_a_project_can_be_worked_in_or_copied() {
    let mut ctrl = draft("Fix the cover");
    let project = ProjectSummary {
        folders: vec!["/work/Art".into()],
        ..super::saved("one", "/work/Books")
    };
    ctrl.handle_event(AgentEvent::Projects(vec![], vec![project], None));
    choose(&mut ctrl, FolderAction::Show);
    ctrl.handle_event(AgentEvent::ProjectCopies {
        copies: Vec::new(),
        before: None,
    });
    let looked = choose(&mut ctrl, FolderAction::Root("/work/Art".into()));
    assert_eq!(asked(&looked)[0].folder.as_deref(), Some("/work/Art"));
    tell(
        &mut ctrl,
        WorkFolder {
            git: Some(GitStarts {
                branch: Some("main".into()),
                committed: true,
                branches: vec!["main".into()],
                remote_default: None,
            }),
            ..found("one", "/work/Art")
        },
    );
    assert!(
        ctrl.render_snapshot()
            .folder_picker
            .unwrap()
            .folder
            .unwrap()
            .git
            .is_some()
    );
    assert!(!has_command(
        &choose(&mut ctrl, FolderAction::Root("/work/Elsewhere".into())),
        |c| matches!(c, AgentCommand::CheckWorkFolder(_))
    ));
    choose(&mut ctrl, FolderAction::Folder);
    assert_eq!(
        sent(&mut ctrl),
        ("/work/Art".into(), Some(LaunchWorkspace::Root { folder: None }))
    );
}

#[test]
fn the_draft_names_who_else_works_there_and_asks_again_when_that_changes() {
    let mut ctrl = restored();
    let opened = act(&mut ctrl, ThreadAction::NewInProject("one".into()));
    let request = asked(&opened).remove(0);
    assert_eq!(
        (request.project.as_str(), request.folder.as_deref()),
        ("one", Some("/work/Books"))
    );
    assert!(asked(&ctrl.handle_intent(AgentIntent::DraftChanged("Check".into()))).is_empty());
    assert!(ctrl.render_snapshot().work_place.unwrap().others.is_none());

    let rows = |working: bool| -> Vec<crate::agent::types::ThreadSummary> {
        serde_json::from_value(json!([
            {"thread":"other","title":"Fix the ending","turns":1,"working":working,"cwd":"/work/Books"}
        ]))
        .unwrap()
    };
    tell(&mut ctrl, found("one", "/work/Books"));
    let changed = ctrl.handle_event(AgentEvent::Threads {
        threads: rows(true),
        finished: false,
    });
    assert_eq!(asked(&changed), std::slice::from_ref(&request));
    tell(
        &mut ctrl,
        WorkFolder {
            writers: vec![FolderWriter {
                thread: "other".into(),
                title: "Fix the ending".into(),
                files: vec!["chapters/two.md".into()],
                count: 1,
                around: false,
            }],
            ..found("one", "/work/Books")
        },
    );
    tell(&mut ctrl, found("two", "/other/Books"));
    let others = ctrl.render_snapshot().work_place.unwrap().others.unwrap();
    assert!(
        others.contains("“Fix the ending” is working here on chapters/two.md"),
        "{others}"
    );
    assert!(others.contains("can’t tell"), "{others}");
    let copy = copying(&choose(&mut ctrl, FolderAction::Create(CopyStart::Current)));
    assert_eq!(copy.folder.as_deref(), Some("/work/Books"));
    assert_eq!(
        asked(&ctrl.handle_event(AgentEvent::Threads {
            threads: rows(false),
            finished: false,
        }))
        .len(),
        1
    );
    ctrl.handle_intent(AgentIntent::DrawerClosed);
    assert_eq!(asked(&ctrl.handle_intent(AgentIntent::DrawerOpened)).len(), 1);
    assert!(matches!(place(&ctrl), DraftPlace::Copying(_)));
}

fn several_folders() -> AgentController {
    let mut ctrl = draft("Fix the cover");
    let project = ProjectSummary {
        folders: vec!["/work/Art".into()],
        ..super::saved("one", "/work/Books")
    };
    ctrl.handle_event(AgentEvent::Projects(vec![], vec![project], None));
    ctrl
}

fn show(ctrl: &mut AgentController) {
    choose(ctrl, FolderAction::Show);
    ctrl.handle_event(AgentEvent::ProjectCopies {
        copies: Vec::new(),
        before: None,
    });
}

#[test]
fn the_folder_in_use_stays_marked_after_looking_at_another() {
    let mut ctrl = several_folders();
    let marked = |ctrl: &AgentController| ctrl.render_snapshot().folder_picker.unwrap().in_folder();
    tell(&mut ctrl, found("one", "/work/Books"));
    show(&mut ctrl);
    assert!(marked(&ctrl));
    choose(&mut ctrl, FolderAction::Root("/work/Art".into()));
    assert!(!marked(&ctrl));
    choose(&mut ctrl, FolderAction::Root("/work/Books".into()));
    assert!(marked(&ctrl));

    let mut ctrl = several_folders();
    tell(
        &mut ctrl,
        WorkFolder {
            copy_by_default: true,
            ..found("one", "/work/Books")
        },
    );
    show(&mut ctrl);
    for root in ["/work/Art", "/work/Books"] {
        assert!(!marked(&ctrl));
        choose(&mut ctrl, FolderAction::Root(root.into()));
    }
    assert!(!marked(&ctrl));
}

fn looks_for_models_in(ctrl: &AgentController, effects: &[AgentEffect], folder: &str) {
    assert_eq!(ctrl.state().catalog_scope().cwd.as_deref(), Some(folder));
    assert!(
        has_command(
            effects,
            |c| matches!(c, AgentCommand::FetchModes { scope, .. } if scope.cwd.as_deref() == Some(folder))
        ),
        "{folder} {effects:?}"
    );
}

#[test]
fn models_are_looked_up_where_the_draft_works() {
    let mut ctrl = several_folders();
    show(&mut ctrl);
    choose(&mut ctrl, FolderAction::Root("/work/Art".into()));
    let chosen = choose(&mut ctrl, FolderAction::Folder);
    looks_for_models_in(&ctrl, &chosen, "/work/Art");
    assert_eq!(ctrl.state().delegate_targets_key().cwd.as_deref(), Some("/work/Art"));
    let scope = ctrl.state().catalog_scope();
    ctrl.handle_event(catalog(scope, AgentEvent::Offer(sample_offer())));

    let request = copying(&choose(&mut ctrl, FolderAction::Create(CopyStart::Current)));
    assert_eq!(request.folder.as_deref(), Some("/work/Art"));
    assert_eq!(ctrl.state().catalog_scope().cwd.as_deref(), Some("/work/Art"));
    let made = finish(&mut ctrl, &request, Ok(()));
    looks_for_models_in(&ctrl, &made, "/state/copies/c-one");
    assert_eq!(ctrl.state().delegate_targets_key().cwd.as_deref(), Some("/work/Art"));
    let id = active(&ctrl);
    act(&mut ctrl, ThreadAction::New);
    assert_eq!(ctrl.state().catalog_scope().cwd, None);
    act(&mut ctrl, ThreadAction::OpenDraft(id));
    let entered = ctrl.handle_intent(AgentIntent::Enter);
    looks_for_models_in(&ctrl, &entered, "/state/copies/c-one");
    let drafts = archive(&offer(&mut ctrl));
    assert!(has_command(&ctrl.handle_event(saved_event(&drafts, true)), |c| {
        matches!(c, AgentCommand::Send { workspace: Some(place), .. } if Some(&place.workspace) == in_copy().as_ref())
    }));

    let mut ctrl = draft("Fix the cover");
    let request = copying(&choose(&mut ctrl, FolderAction::Create(CopyStart::Current)));
    finish(&mut ctrl, &request, Ok(()));
    offer(&mut ctrl);
    let left = retarget(&mut ctrl, Some("two"));
    looks_for_models_in(&ctrl, &left, "/other/Books");
}

fn fail_look(ctrl: &mut AgentController, reason: &str) -> Vec<AgentEffect> {
    ctrl.handle_event(AgentEvent::WorkFolder {
        request: CheckWorkFolder {
            project: "one".into(),
            folder: Some("/work/Books".into()),
            request_id: None,
        },
        found: Err(reason.into()),
    })
}

#[test]
fn a_folder_lever_cannot_check_says_so_can_be_checked_again_and_never_holds_up_send() {
    let mut ctrl = draft("Check the ending");
    let line = |ctrl: &AgentController| {
        let place = ctrl.render_snapshot().work_place.unwrap();
        (place.unchecked, place.checking)
    };
    assert_eq!(line(&ctrl), (None, true));
    assert!(asked(&fail_look(&mut ctrl, "The folder is missing.")).is_empty());
    assert_eq!(line(&ctrl), (Some("The folder is missing.".into()), false));
    let again = choose(&mut ctrl, FolderAction::Check);
    assert_eq!(asked(&again).len(), 1);
    assert_eq!(line(&ctrl), (Some("The folder is missing.".into()), true));
    assert!(asked(&choose(&mut ctrl, FolderAction::Check)).is_empty());
    tell(&mut ctrl, found("one", "/work/Books"));
    assert_eq!(line(&ctrl), (None, false));

    show(&mut ctrl);
    tell(&mut ctrl, found("one", "/work/Books"));
    let looked = choose(&mut ctrl, FolderAction::Check);
    assert_eq!(asked(&looked).len(), 1);
    fail_look(&mut ctrl, "Too slow.");
    let picker = ctrl.render_snapshot().folder_picker.unwrap();
    assert_eq!((picker.unchecked.as_deref(), picker.error), (Some("Too slow."), None));
    choose(&mut ctrl, FolderAction::Close);

    ctrl.handle_event(AgentEvent::Disconnected);
    assert_eq!(line(&ctrl).0.as_deref(), Some("Lever is offline."));
    let back = ctrl.handle_event(connected(true));
    assert_eq!(asked(&back).len(), 1);
    fail_look(&mut ctrl, "Too slow.");
    let scope = ctrl.state().catalog_scope();
    ctrl.handle_event(catalog(scope, AgentEvent::Offer(sample_offer())));
    assert!(ctrl.render_snapshot().send_blocker().is_none());
    let entered = ctrl.handle_intent(AgentIntent::Enter);
    let drafts = archive(&entered);
    assert!(has_command(&ctrl.handle_event(saved_event(&drafts, true)), |c| {
        matches!(c, AgentCommand::Send { .. })
    }));
}

#[test]
fn an_edit_elsewhere_checks_the_visible_folder_again_one_look_at_a_time() {
    let mut ctrl = restored();
    act(&mut ctrl, ThreadAction::NewInProject("one".into()));
    for _ in 0..3 {
        assert!(asked(&ctrl.handle_event(AgentEvent::FilesEdited(None))).is_empty());
    }
    let answer = |ctrl: &mut AgentController| {
        ctrl.handle_event(AgentEvent::WorkFolder {
            request: CheckWorkFolder {
                project: "one".into(),
                folder: Some("/work/Books".into()),
                request_id: None,
            },
            found: Ok(Box::new(found("one", "/work/Books"))),
        })
    };
    assert_eq!(asked(&answer(&mut ctrl)).len(), 1);
    assert!(asked(&answer(&mut ctrl)).is_empty());
    assert_eq!(asked(&ctrl.handle_event(AgentEvent::FilesEdited(None))).len(), 1);
    answer(&mut ctrl);
    ctrl.handle_intent(AgentIntent::DrawerClosed);
    assert!(asked(&ctrl.handle_event(AgentEvent::FilesEdited(None))).is_empty());
    assert_eq!(asked(&ctrl.handle_intent(AgentIntent::DrawerOpened)).len(), 1);
}

fn starts_in_copies(folder: &str) -> WorkFolder {
    WorkFolder {
        copy_by_default: true,
        ..found("one", folder)
    }
}

#[test]
fn a_failed_check_keeps_what_lever_said_about_where_the_project_starts() {
    let mut ctrl = several_folders();
    tell(&mut ctrl, starts_in_copies("/work/Books"));
    assert_eq!(asked(&ctrl.handle_event(AgentEvent::FilesEdited(None))).len(), 1);
    fail_look(&mut ctrl, "Try again shortly.");
    show(&mut ctrl);
    fail_look(&mut ctrl, "Try again shortly.");
    for root in ["/work/Art", "/work/Books"] {
        assert!(!ctrl.render_snapshot().folder_picker.unwrap().in_folder());
        choose(&mut ctrl, FolderAction::Root(root.into()));
    }
    choose(&mut ctrl, FolderAction::Close);
    let entered = ctrl.handle_intent(AgentIntent::Enter);
    no_start(&entered);
    assert_eq!(copying(&entered).folder.as_deref(), Some("/work/Books"));

    let mut ctrl = draft("Check the ending");
    tell(&mut ctrl, starts_in_copies("/work/Books"));
    assert_eq!(asked(&ctrl.handle_event(AgentEvent::FilesEdited(None))).len(), 1);
    fail_look(&mut ctrl, "Try again shortly.");
    choose(&mut ctrl, FolderAction::Check);
    tell(&mut ctrl, found("one", "/work/Books"));
    offer(&mut ctrl);
    let entered = ctrl.handle_intent(AgentIntent::Enter);
    let drafts = archive(&entered);
    assert!(has_command(&ctrl.handle_event(saved_event(&drafts, true)), |c| {
        matches!(c, AgentCommand::Send { workspace: None, .. })
    }));
}

#[test]
fn no_folder_is_marked_before_lever_has_said_where_the_project_starts() {
    let marked = |ctrl: &AgentController| ctrl.render_snapshot().folder_picker.unwrap().in_folder();
    let mut ctrl = draft("Check the ending");
    fail_look(&mut ctrl, "Too slow.");
    show(&mut ctrl);
    assert!(!marked(&ctrl));
    tell(&mut ctrl, found("one", "/work/Books"));
    assert!(marked(&ctrl));
    choose(&mut ctrl, FolderAction::Check);
    fail_look(&mut ctrl, "Too slow.");
    assert!(marked(&ctrl));

    let mut ctrl = draft("Check the ending");
    fail_look(&mut ctrl, "Too slow.");
    show(&mut ctrl);
    choose(&mut ctrl, FolderAction::Folder);
    show(&mut ctrl);
    assert!(marked(&ctrl));
}
