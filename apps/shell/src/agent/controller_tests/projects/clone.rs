use super::*;
use crate::agent::{controller::CloneStep, types::CloneJob};
use crowbar_actions::{ActionError, git::ClonedRepository};
use crowbar_protocol::{
    launcher::{FolderApp, FolderLaunch},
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
    assert_eq!(ctrl.project().folder, "~/Books");
    ctrl
}

fn review(ctrl: &mut AgentController) {
    let review = act(ctrl, ThreadAction::ReviewClone);
    assert!(!has_command(&review, |_| true));
    assert!(!review.iter().any(|e| matches!(e, AgentEffect::CloneRepository(_))));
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
    ctrl.handle_intent(AgentIntent::ProjectFolderChanged("/other".into()));
    ctrl.handle_intent(AgentIntent::ProjectRemoteChanged("/other".into()));
    let job = start(&mut ctrl);
    assert_eq!(job.args.remote, "/source/Books.git");
    assert_eq!(job.args.destination, "/home/person/Books");
    let repeated = act(&mut ctrl, ThreadAction::ConfirmClone);
    assert!(!repeated.iter().any(|e| matches!(e, AgentEffect::CloneRepository(_))));
    only_opens(&ctrl.handle_event(completed(&job)), "/home/person/Books");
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
    assert_eq!(ctrl.project().get("one").unwrap().primary, "/home/person/Books");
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
    ctrl.handle_intent(AgentIntent::ProjectFolderChanged("/draft/Book".into()));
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
        Err(ActionError::unavailable("Cancelled")),
    ));
    assert!(!has_command(&stopped, |_| true));
    assert_eq!(ctrl.project().folder, "~/Books");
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
    ctrl.handle_intent(AgentIntent::ProjectFolderChanged(format!(
        "~/{}Books",
        "chapter/".repeat(20)
    )));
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
    assert!(ctrl.project().folder.is_empty());
    assert!(ctrl.project().error.is_some());
}
