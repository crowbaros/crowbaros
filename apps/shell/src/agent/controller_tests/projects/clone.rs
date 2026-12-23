use super::*;
use crate::agent::{
    controller::CloneStep,
    types::{CloneJob, ClonePlan},
};
use crowbar_actions::{
    ActionError,
    git::{CloneField, ClonedRepository},
};
use crowbar_protocol::{
    launcher::{FolderApp, FolderLaunch, GitCloneArgs},
    lever::DirectoryIdentity,
};

fn editing() -> AgentController {
    let mut ctrl = AgentController::new(true);
    ctrl.handle_event(AgentEvent::Connected {
        status: StatusInfo {
            harness_started: false,
            harnesses: vec![],
            harness_ids: vec![],
            ..status(false, false)
        },
        resumed: None,
        preserved_thread: None,
        resume_error: None,
    });
    ctrl.handle_intent(AgentIntent::DrawerOpened);
    ctrl.handle_event(AgentEvent::Projects(vec![], vec![], Some("/home/person".into())));
    act(&mut ctrl, ThreadAction::AddProject);
    assert!(act(&mut ctrl, ThreadAction::CloneProject).contains(&AgentEffect::Focus(FocusTarget::ProjectRemote)));
    ctrl.handle_intent(AgentIntent::ProjectRemoteChanged("/source/Books.git".into()));
    assert_eq!(ctrl.project().name, "Books");
    assert_eq!(ctrl.project().folder, "~/Projects/Books");
    ctrl
}

fn check(ctrl: &mut AgentController) -> (u64, GitCloneArgs) {
    let effects = act(ctrl, ThreadAction::ReviewClone);
    assert!(!has_command(&effects, |_| true));
    let checks = effects
        .into_iter()
        .filter_map(|effect| match effect {
            AgentEffect::CheckClone { request, args } => Some((request, args)),
            AgentEffect::CloneRepository(_) => panic!("A review must not start Git"),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(checks.len(), 1);
    checks.into_iter().next().unwrap()
}

fn passed((request, args): (u64, GitCloneArgs)) -> AgentEvent {
    AgentEvent::CloneChecked(
        request,
        Ok(ClonePlan {
            args,
            makes_parent: false,
        }),
    )
}

pub(super) fn review(ctrl: &mut AgentController) {
    let checked = check(ctrl);
    assert!(!has_command(&ctrl.handle_event(passed(checked)), |_| true));
    assert!(matches!(
        ctrl.project().panel,
        ProjectPanel::Clone(CloneStep::Review(_))
    ));
}

fn start(ctrl: &mut AgentController) -> CloneJob {
    let effects = act(ctrl, ThreadAction::ConfirmClone);
    assert!(!has_command(&effects, |_| true));
    let jobs = effects
        .into_iter()
        .filter_map(|e| match e {
            AgentEffect::CloneRepository(job) => Some(job),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(jobs.len(), 1);
    jobs.into_iter().next().unwrap()
}

fn completed(job: &CloneJob) -> AgentEvent {
    AgentEvent::CloneFinished(job.clone(), Ok(DirectoryIdentity("2:8:42".into())))
}

fn only_opens(effects: &[AgentEffect], destination: &str) {
    let commands = effects
        .iter()
        .filter_map(|e| match e {
            AgentEffect::SendLeverCommand(command) => Some(command),
            AgentEffect::CloneRepository(_) => panic!("A completed clone must only open its folder"),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(
        commands,
        [&AgentCommand::OpenProject {
            path: destination.into(),
            create: false,
            expected_identity: Some(DirectoryIdentity("2:8:42".into())),
        }]
    );
}

#[test]
fn a_reviewed_clone_registers_once_and_lands_on_the_durable_project_before_first_use() {
    let mut ctrl = editing();
    let premature = act(&mut ctrl, ThreadAction::ConfirmClone);
    assert!(!premature.iter().any(|e| matches!(e, AgentEffect::CloneRepository(_))));
    review(&mut ctrl);
    ctrl.handle_intent(AgentIntent::ProjectPlaceChanged("/other".into()));
    ctrl.handle_intent(AgentIntent::ProjectNameChanged("Other".into()));
    ctrl.handle_intent(AgentIntent::ProjectRemoteChanged("/other".into()));
    let job = start(&mut ctrl);
    assert_eq!(job.args.remote, "/source/Books.git");
    assert_eq!(job.args.destination, "/home/person/Projects/Books");
    let repeated = act(&mut ctrl, ThreadAction::ConfirmClone);
    assert!(!repeated.iter().any(|e| matches!(e, AgentEffect::CloneRepository(_))));
    only_opens(&ctrl.handle_event(completed(&job)), "/home/person/Projects/Books");
    assert!(!has_command(&ctrl.handle_event(completed(&job)), |_| true));
    assert!(!has_command(&act(&mut ctrl, ThreadAction::OpenClone), |_| true));
    let mut registered = saved("one", &job.args.destination);
    registered
        .folder_identities
        .insert(job.args.destination.clone(), DirectoryIdentity("2:8:42".into()));
    ctrl.handle_event(AgentEvent::Projects(vec![], vec![registered], None));
    ctrl.handle_event(AgentEvent::ProjectSaved(Some("one".into())));
    assert_eq!(ctrl.project().panel, ProjectPanel::Inspect("one".into()));
    assert_eq!(ctrl.project().saved.len(), 1);
    assert_eq!(
        ctrl.project().get("one").unwrap().primary,
        "/home/person/Projects/Books"
    );
    let open = act(
        &mut ctrl,
        ThreadAction::OpenProjectFolder {
            project: "one".into(),
            index: 0,
            path: job.args.destination.clone(),
            app: FolderApp::Files,
        },
    );
    assert!(open.contains(&AgentEffect::OpenFolder(
        ctrl.project().folder_request,
        FolderLaunch {
            app: FolderApp::Files,
            path: job.args.destination,
            identity: DirectoryIdentity("2:8:42".into()),
        },
    )));
    assert!(!ctrl.state().harness_started());
    assert!(ctrl.state().threads().is_empty() && ctrl.state().turns().is_empty());
}

#[test]
fn confirmation_rechecks_the_saved_roots_and_preserves_manual_destinations() {
    let mut ctrl = editing();
    ctrl.handle_intent(AgentIntent::ProjectPlaceChanged("/draft".into()));
    ctrl.handle_intent(AgentIntent::ProjectNameChanged("Book".into()));
    ctrl.handle_intent(AgentIntent::ProjectRemoteChanged("/source/New".into()));
    review(&mut ctrl);
    act(&mut ctrl, ThreadAction::EditClone);
    assert_eq!(ctrl.project().folder, "/draft/Book");
    review(&mut ctrl);
    ctrl.handle_event(AgentEvent::Projects(
        vec![],
        vec![ProjectSummary {
            folders: vec!["/draft/Book".into()],
            ..saved("other", "/work/Other")
        }],
        None,
    ));
    let refused = act(&mut ctrl, ThreadAction::ConfirmClone);
    assert!(!refused.iter().any(|e| matches!(e, AgentEffect::CloneRepository(_))));
    assert!(ctrl.project().error.as_deref().unwrap().contains("already uses"));
    assert!(ctrl.project().clone_request().is_err());
}

#[test]
fn cancelling_or_closing_a_clone_cannot_open_a_folder_for_a_later_attempt() {
    let mut ctrl = editing();
    review(&mut ctrl);
    let first = start(&mut ctrl);
    act(&mut ctrl, ThreadAction::CancelClone);
    assert!(first.cancelled());
    let stopped = ctrl.handle_event(AgentEvent::CloneFinished(
        first.clone(),
        Err(CloneField::Remote.refuses(ActionError::unavailable("Cancelled"))),
    ));
    assert!(!has_command(&stopped, |_| true));
    assert_eq!(ctrl.project().folder, "~/Projects/Books");
    assert_eq!(ctrl.project().error.as_deref(), Some("Cancelled"));
    review(&mut ctrl);
    let second = start(&mut ctrl);
    assert_ne!(first, second);
    assert!(!has_command(&ctrl.handle_event(completed(&first)), |_| true));
    assert!(!second.cancelled());
    ctrl.handle_intent(AgentIntent::DrawerClosed);
    assert!(second.cancelled());
    assert!(!has_command(&ctrl.handle_event(completed(&second)), |_| true));
    assert!(!ctrl.project_form_open());
}

#[test]
fn registration_retry_after_disconnection_or_refusal_only_opens_the_completed_clone() {
    let mut ctrl = editing();
    review(&mut ctrl);
    let job = start(&mut ctrl);
    ctrl.handle_event(AgentEvent::Disconnected);
    assert!(!has_command(&ctrl.handle_event(completed(&job)), |_| true));
    assert!(ctrl.project().error.as_deref().unwrap().contains("disconnected"));
    ctrl.handle_event(AgentEvent::Connected {
        status: status(true, true),
        resumed: None,
        preserved_thread: None,
        resume_error: None,
    });
    only_opens(&act(&mut ctrl, ThreadAction::OpenClone), &job.args.destination);
    ctrl.handle_event(AgentEvent::Error {
        code: "project-error".into(),
        request: None,
        message: "Could not open the folder.".into(),
    });
    assert!(!ctrl.project().saving);
    only_opens(&act(&mut ctrl, ThreadAction::OpenClone), &job.args.destination);
}

#[test]
fn a_clone_published_just_before_cancellation_waits_for_an_explicit_open() {
    let mut ctrl = editing();
    review(&mut ctrl);
    let job = start(&mut ctrl);
    act(&mut ctrl, ThreadAction::CancelClone);
    assert!(!has_command(&ctrl.handle_event(completed(&job)), |_| true));
    assert!(!ctrl.project().saving);
    assert_eq!(
        ctrl.project().panel,
        ProjectPanel::Clone(CloneStep::Cloned(ClonedRepository {
            destination: job.args.destination.clone(),
            identity: DirectoryIdentity("2:8:42".into()),
        }))
    );
    assert!(
        ctrl.project()
            .error
            .as_deref()
            .unwrap()
            .contains("finished before cancellation")
    );
    only_opens(&act(&mut ctrl, ThreadAction::OpenClone), &job.args.destination);
}

#[test]
fn the_whole_review_must_fit_one_launcher_request() {
    let mut ctrl = editing();
    let remote = format!("https://example.org/{}/Books.git", "a".repeat(4000));
    ctrl.handle_intent(AgentIntent::ProjectRemoteChanged(remote));
    ctrl.handle_intent(AgentIntent::ProjectPlaceChanged(format!("~/{}", "chapter/".repeat(20))));
    let effects = act(&mut ctrl, ThreadAction::ReviewClone);
    assert!(ctrl.project().error.as_deref().unwrap().contains("too long"));
    assert!(
        !effects
            .iter()
            .any(|effect| matches!(effect, AgentEffect::CloneRepository(_)))
    );
    assert!(matches!(ctrl.project().panel, ProjectPanel::Clone(CloneStep::Edit(_))));
    ctrl.handle_intent(AgentIntent::ProjectRemoteChanged("/source/Books.git".into()));
    review(&mut ctrl);
    let job = start(&mut ctrl);
    assert_eq!(
        job.args.destination,
        format!("/home/person/{}Books", "chapter/".repeat(20))
    );
}

#[test]
fn an_invalid_remote_cannot_enter_a_review_or_a_saved_project() {
    let mut ctrl = editing();
    ctrl.handle_intent(AgentIntent::ProjectRemoteChanged(
        "https://name:private@example.org/Book".into(),
    ));
    let result = act(&mut ctrl, ThreadAction::ReviewClone);
    assert!(!has_command(&result, |_| true));
    assert_eq!(
        ctrl.project().panel,
        ProjectPanel::Clone(CloneStep::Edit(String::new()))
    );
    assert!(!format!("{:?}", ctrl.project()).contains("private"));
    assert!(ctrl.project().name.is_empty());
    assert!(ctrl.project().error.is_some());
}

#[test]
fn only_the_latest_check_of_an_unchanged_form_can_open_the_review() {
    let edits: [fn(&mut AgentController); 4] = [
        |ctrl| {
            ctrl.handle_intent(AgentIntent::ProjectNameChanged("Reading".into()));
        },
        |ctrl| {
            ctrl.handle_intent(AgentIntent::ProjectPlaceChanged("~/Code".into()));
        },
        |ctrl| {
            ctrl.handle_intent(AgentIntent::ProjectRemoteChanged("/source/Notes.git".into()));
        },
        |ctrl| {
            act(ctrl, ThreadAction::AddProject);
            act(ctrl, ThreadAction::CloneProject);
            ctrl.handle_intent(AgentIntent::ProjectRemoteChanged("/source/Books.git".into()));
        },
    ];
    for edit in edits {
        let mut ctrl = editing();
        let stale = check(&mut ctrl);
        assert!(
            !act(&mut ctrl, ThreadAction::ReviewClone)
                .iter()
                .any(|effect| matches!(effect, AgentEffect::CheckClone { .. }))
        );
        edit(&mut ctrl);
        ctrl.handle_event(passed(stale));
        assert!(matches!(ctrl.project().panel, ProjectPanel::Clone(CloneStep::Edit(_))));
        review(&mut ctrl);
    }
}

#[test]
fn a_refused_folder_keeps_the_form_and_puts_the_keyboard_on_the_field_to_change() {
    let mut ctrl = editing();
    ctrl.handle_intent(AgentIntent::ProjectNameChanged("Reading".into()));
    ctrl.handle_intent(AgentIntent::ProjectPlaceChanged("~/Code".into()));
    let before = ctrl.project().clone();
    for (field, focus) in [
        (CloneField::Parent, FocusTarget::ProjectParent),
        (CloneField::Name, FocusTarget::ProjectName),
        (CloneField::Remote, FocusTarget::ProjectRemote),
    ] {
        let refusal = field.refuses(ActionError::unavailable("Not here"));
        let refused_check = |ctrl: &mut AgentController| {
            let (request, _) = check(ctrl);
            AgentEvent::CloneChecked(request, Err(refusal.clone()))
        };
        let refused_clone = |ctrl: &mut AgentController| {
            review(ctrl);
            AgentEvent::CloneFinished(start(ctrl), Err(refusal.clone()))
        };
        for attempt in [
            &refused_check as &dyn Fn(&mut AgentController) -> AgentEvent,
            &refused_clone,
        ] {
            let event = attempt(&mut ctrl);
            let refused = ctrl.handle_event(event);
            assert!(refused.contains(&AgentEffect::Focus(focus)));
            let after = ctrl.project();
            assert_eq!(after.refusal(field), Some("Not here"));
            assert_eq!(
                (&after.panel, &after.place, &after.name),
                (&before.panel, &before.place, &before.name)
            );
        }
    }
    let (request, args) = check(&mut ctrl);
    ctrl.handle_event(AgentEvent::Projects(vec![], vec![saved("one", "/shelf/Reading")], None));
    let linked = GitCloneArgs {
        destination: "/shelf/Reading".into(),
        ..args
    };
    let refused = ctrl.handle_event(passed((request, linked)));
    assert!(refused.contains(&AgentEffect::Focus(FocusTarget::ProjectName)));
    assert!(ctrl.project().error.as_deref().unwrap().contains("already uses"));
}

#[test]
fn a_name_follows_the_remote_as_it_is_typed_even_past_what_a_folder_can_hold() {
    let mut ctrl = editing();
    let remote = format!("https://example.org/{}/Book.git", "book".repeat(80));
    for end in (20..=remote.len()).step_by(3).chain([remote.len()]) {
        ctrl.handle_intent(AgentIntent::ProjectRemoteChanged(remote[..end].into()));
        assert!(ctrl.project().name.len() <= 255);
    }
    assert_eq!(ctrl.project().folder, "~/Projects/Book");
}

#[test]
fn a_chosen_parent_and_name_outlast_the_remote_and_the_other_ways_to_add() {
    let mut ctrl = editing();
    let browse = act(&mut ctrl, ThreadAction::BrowseProjectParent);
    assert!(has_command(
        &browse,
        |cmd| matches!(cmd, AgentCommand::ListDirs { path, exact: false } if path.as_deref() == Some("~/Projects"))
    ));
    ctrl.handle_event(listing("/home/person", None));
    assert!(ctrl.project().can_use_folder());
    act(&mut ctrl, ThreadAction::BrowseProjectDir("/home/person/.shelf".into()));
    ctrl.handle_event(listing("/home/person/.shelf", None));
    let chosen = act(&mut ctrl, ThreadAction::UseProjectFolder("/home/person/.shelf".into()));
    assert!(!has_command(&chosen, |_| true));
    assert!(chosen.contains(&AgentEffect::SetProjectPlaceText("~/.shelf".into())));
    assert!(chosen.contains(&AgentEffect::Focus(FocusTarget::ProjectParent)));
    ctrl.handle_intent(AgentIntent::ProjectRemoteChanged("/source/Notes.git".into()));
    assert_eq!(ctrl.project().folder, "~/.shelf/Notes");
    ctrl.handle_intent(AgentIntent::ProjectNameChanged("Reading".into()));
    ctrl.handle_intent(AgentIntent::ProjectRemoteChanged(String::new()));
    ctrl.handle_intent(AgentIntent::ProjectRemoteChanged("/source/Other.git".into()));
    assert_eq!(ctrl.project().folder, "~/.shelf/Reading");
    act(&mut ctrl, ThreadAction::BrowseProjectParent);
    act(&mut ctrl, ThreadAction::ToggleProjectBrowse);
    assert_eq!(ctrl.project().folder, "~/.shelf/Reading");
    act(&mut ctrl, ThreadAction::AddProject);
    assert_eq!(ctrl.project().place.as_deref(), Some("~/.shelf"));
    act(&mut ctrl, ThreadAction::CancelMakeProject);
    act(&mut ctrl, ThreadAction::AddProject);
    act(&mut ctrl, ThreadAction::CloneProject);
    assert_eq!(ctrl.project().place.as_deref(), Some("~/Projects"));
}

#[test]
fn choosing_another_parent_puts_away_the_notice_of_a_cancelled_clone() {
    let mut ctrl = editing();
    review(&mut ctrl);
    let job = start(&mut ctrl);
    act(&mut ctrl, ThreadAction::CancelClone);
    ctrl.handle_event(AgentEvent::CloneFinished(
        job,
        Err(CloneField::Remote.refuses(ActionError::unavailable("Clone cancelled. You can try again."))),
    ));
    assert!(ctrl.project().clone_notice.is_some());
    act(&mut ctrl, ThreadAction::BrowseProjectParent);
    ctrl.handle_event(listing("/home/person/.shelf", None));
    act(&mut ctrl, ThreadAction::UseProjectFolder("/home/person/.shelf".into()));
    assert_eq!(ctrl.project().clone_notice, None);
}

#[test]
fn an_earlier_refusal_does_not_place_a_later_error_beside_its_field() {
    let mut ctrl = editing();
    let (request, _) = check(&mut ctrl);
    let taken = CloneField::Name.refuses(ActionError::conflict("Already there"));
    ctrl.handle_event(AgentEvent::CloneChecked(request, Err(taken)));
    assert_eq!(ctrl.project().refusal(CloneField::Name), Some("Already there"));
    act(&mut ctrl, ThreadAction::BrowseProjectParent);
    act(&mut ctrl, ThreadAction::ToggleProjectBrowse);
    ctrl.handle_event(AgentEvent::Disconnected);
    let project = ctrl.project();
    assert!(project.error.as_deref().unwrap().contains("disconnected"));
    for field in [CloneField::Remote, CloneField::Parent, CloneField::Name] {
        assert_eq!(project.refusal(field), None);
    }
}

#[test]
fn a_clone_takes_the_ways_to_write_a_parent_that_a_new_folder_takes() {
    let mut ctrl = editing();
    for (parent, destination) in [
        ("/srv//x", "/srv/x/Books"),
        ("/srv/./x/", "/srv/x/Books"),
        ("~//Code", "/home/person/Code/Books"),
        ("~/./Code", "/home/person/Code/Books"),
    ] {
        ctrl.handle_intent(AgentIntent::ProjectPlaceChanged(parent.into()));
        assert_eq!(check(&mut ctrl).1.destination, destination, "{parent}");
    }
    ctrl.handle_intent(AgentIntent::ProjectPlaceChanged("~/Code/../Work".into()));
    let refused = act(&mut ctrl, ThreadAction::ReviewClone);
    assert!(refused.contains(&AgentEffect::Focus(FocusTarget::ProjectParent)));
    assert!(
        ctrl.project()
            .refusal(CloneField::Parent)
            .unwrap()
            .contains("without “..”")
    );
}
