use super::*;
use crowbar_protocol::lever::{ProjectArchivePreview, UpdateProject};

fn with_projects() -> AgentController {
    let mut ctrl = controller_with_two_threads();
    ctrl.handle_event(AgentEvent::Projects(
        vec![],
        vec![saved("one", "/work/Books"), saved("two", "/work/Maps")],
        None,
    ));
    ctrl
}

fn review(ctrl: &mut AgentController) -> ProjectArchivePreview {
    let covering = !ctrl.project_form_open();
    let effects = act(ctrl, ThreadAction::PreviewProjectArchive("one".into()));
    assert_eq!(drawer_thread(&effects), covering.then_some(None));
    let ProjectPanel::ReviewArchive {
        request, preview: None, ..
    } = &ctrl.project().panel
    else {
        panic!("No archive review");
    };
    assert!(has_command(
        &effects,
        |cmd| matches!(cmd, AgentCommand::PreviewProjectArchive { project, request: key } if project == "one" && request == key)
    ));
    assert!(!has_command(&effects, |cmd| !matches!(
        cmd,
        AgentCommand::PreviewProjectArchive { .. } | AgentCommand::DrawerThread(None)
    )));
    ProjectArchivePreview {
        project: "one".into(),
        revision: "reviewed".into(),
        request: Some(request.clone()),
        working: 1,
        ..Default::default()
    }
}

fn confirm() -> ThreadAction {
    ThreadAction::ConfirmProjectArchive {
        project: "one".into(),
        revision: "reviewed".into(),
    }
}

fn confirm_request(ctrl: &mut AgentController) -> String {
    let effects = act(ctrl, confirm());
    let (project, request) = ctrl.project().archive_request.as_ref().unwrap();
    assert!(has_command(
        &effects,
        |cmd| matches!(cmd, AgentCommand::ArchiveProject { project: id, revision, request: key } if id == project && request == key && revision == "reviewed")
    ));
    request.clone()
}

fn no_command(effects: &[AgentEffect]) {
    assert!(!has_command(effects, |_| true), "{effects:?}");
}

#[test]
fn cancel_refusal_and_disconnect_invalidate_the_review_even_if_a_late_preview_arrives() {
    let mut ctrl = with_projects();
    let late = review(&mut ctrl);
    no_command(&act(&mut ctrl, confirm()));
    only_view_change(&act(&mut ctrl, ThreadAction::CancelMakeProject), Some("t-1"));
    let next = review(&mut ctrl);
    assert_ne!(late.request, next.request);
    no_command(&ctrl.handle_event(AgentEvent::ProjectArchivePreview(Box::new(late))));
    no_command(&act(&mut ctrl, confirm()));
    ctrl.handle_event(AgentEvent::ProjectArchivePreview(Box::new(next.clone())));
    no_command(&act(
        &mut ctrl,
        ThreadAction::ConfirmProjectArchive {
            project: "two".into(),
            revision: "reviewed".into(),
        },
    ));
    no_command(&act(
        &mut ctrl,
        ThreadAction::ConfirmProjectArchive {
            project: "one".into(),
            revision: "old".into(),
        },
    ));
    let key = confirm_request(&mut ctrl);
    no_command(&act(&mut ctrl, confirm()));
    ctrl.handle_event(AgentEvent::Error {
        code: crate::agent::types::ErrorCode::ProjectError,
        request: Some(key),
        message: "Review again".into(),
    });
    assert_eq!(ctrl.project().error.as_deref(), Some("Review again"));
    assert!(!ctrl.project().saving);
    ctrl.handle_event(AgentEvent::ProjectArchivePreview(Box::new(next)));
    no_command(&act(&mut ctrl, confirm()));
    assert!(ctrl.render_snapshot().undo.is_none());
    let last = review(&mut ctrl);
    ctrl.handle_event(AgentEvent::Disconnected);
    ctrl.handle_event(AgentEvent::ProjectArchivePreview(Box::new(last)));
    assert!(matches!(
        ctrl.project().panel,
        ProjectPanel::ReviewArchive { preview: None, .. }
    ));
    no_command(&act(&mut ctrl, confirm()));
}

#[test]
fn project_undo_needs_its_own_reply_and_the_same_archive_and_only_restores_visibility() {
    for stale in [true, false] {
        let mut ctrl = with_projects();
        let preview = review(&mut ctrl);
        ctrl.handle_event(AgentEvent::ProjectArchivePreview(Box::new(preview)));
        let key = confirm_request(&mut ctrl);
        let reply = |request| AgentEvent::ProjectArchived {
            project: "one".into(),
            archive: Some("a1".into()),
            request: Some(request),
        };
        ctrl.handle_event(reply("old".into()));
        assert!(ctrl.project().saving && ctrl.project_form_open());
        ctrl.handle_event(reply(key));
        assert!(!ctrl.project_form_open() && !ctrl.project().saving);
        assert!(ctrl.render_snapshot().undo.is_none());
        let mut hidden = saved("one", "/work/Books");
        hidden.archive = Some(if stale { "a2" } else { "a1" }.into());
        ctrl.handle_event(AgentEvent::Projects(vec![hidden], vec![], None));
        assert_eq!(ctrl.render_snapshot().undo.is_some(), !stale);
        let undo = act(&mut ctrl, ThreadAction::UndoOrganization);
        if stale {
            no_command(&undo);
            continue;
        }
        assert!(has_command(
            &undo,
            |cmd| matches!(cmd, AgentCommand::RestoreProject { project, archive, .. } if project == "one" && archive == "a1")
        ));
        assert!(!has_command(&undo, |cmd| !matches!(
            cmd,
            AgentCommand::RestoreProject { .. }
        )));
        assert!(!undo.iter().any(|e| matches!(
            e,
            AgentEffect::GrantShare(_) | AgentEffect::BindShare { .. } | AgentEffect::Root(_)
        )));
        no_command(&act(&mut ctrl, ThreadAction::UndoOrganization));
    }
}

#[test]
fn finish_and_undo_are_only_for_the_same_idle_thread() {
    for flags in 0..16 {
        let mut ctrl = connected_controller();
        let mut row = listed_thread("t", "Books", "/work");
        row.working = flags & 1 != 0;
        row.waiting = flags & 2 != 0;
        row.queued = flags & 4 != 0;
        row.archived = flags & 8 != 0;
        ctrl.handle_event(AgentEvent::Threads {
            threads: vec![row],
            finished: true,
        });
        let finish = act(
            &mut ctrl,
            ThreadAction::FinishThread {
                thread: "t".into(),
                finished: true,
            },
        );
        assert_eq!(
            has_command(
                &finish,
                |cmd| matches!(cmd, AgentCommand::FinishThread { thread, turns: 1, finished: true } if thread == "t")
            ),
            flags == 0
        );
        assert!(ctrl.render_snapshot().undo.is_none());
        if flags == 0 {
            ctrl.handle_event(AgentEvent::ThreadFinished {
                thread: "t".into(),
                turns: 1,
                finished: true,
            });
            assert_eq!(ctrl.render_snapshot().undo, Some("Thread finished"));
            assert!(has_command(
                &act(&mut ctrl, ThreadAction::UndoOrganization),
                |cmd| matches!(cmd, AgentCommand::FinishThread { thread, turns: 1, finished: false } if thread == "t")
            ));
        }
    }
}

#[test]
fn inspect_an_archived_thread_without_opening_a_session_or_restoring_a_project_member_alone() {
    for (member, moved) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut ctrl = with_projects();
        let mut hidden = saved("one", "/work/Books");
        hidden.archive = Some("a1".into());
        ctrl.handle_event(AgentEvent::Projects(vec![hidden], vec![], None));
        let mut row = listed_thread("past", "Books", "/work");
        row.archived = true;
        row.moved_away = moved;
        row.project = member.then(|| "one".into());
        ctrl.handle_event(AgentEvent::ThreadChanges {
            threads: vec![row],
            removed: vec![],
            finished: false,
        });
        let read = act(&mut ctrl, ThreadAction::ArchivedThread("past".into()));
        assert!(has_command(
            &read,
            |cmd| matches!(cmd, AgentCommand::Transcript { thread } if thread == "past")
        ));
        assert_eq!(drawer_thread(&read), Some(None));
        assert!(!has_command(&read, |cmd| !matches!(
            cmd,
            AgentCommand::Transcript { .. } | AgentCommand::DrawerThread(None)
        )));
        let viewed = ctrl.handle_event(AgentEvent::Transcript {
            thread: "past".into(),
            markdown: "A saved reply".into(),
        });
        no_command(&viewed);
        assert!(
            matches!(&ctrl.project().panel, ProjectPanel::ArchivedThread { transcript: Some(text), .. } if text.as_ref() == "A saved reply")
        );
        assert_eq!(ctrl.state().thread(), Some("t-1"));
        let restore = act(&mut ctrl, ThreadAction::RestoreThread("past".into()));
        assert_eq!(
            has_command(
                &restore,
                |cmd| matches!(cmd, AgentCommand::RestoreThread(id) if id == "past")
            ),
            !member && !moved
        );
    }
}

#[test]
fn only_the_persons_own_thread_archive_can_be_undone_once() {
    for stale in [false, true] {
        let mut ctrl = with_projects();
        let archived = |announced| AgentEvent::Lifecycle {
            thread: "t-2".into(),
            deleted: false,
            warning: None,
            announced,
        };
        act(&mut ctrl, ThreadAction::ArchiveThread("t-2".into()));
        ctrl.handle_event(archived(true));
        assert!(ctrl.render_snapshot().undo.is_none());
        ctrl.handle_event(archived(false));
        assert!(ctrl.render_snapshot().undo.is_some());
        if stale {
            ctrl.handle_event(AgentEvent::ThreadRestored("t-2".into()));
            ctrl.handle_event(archived(true));
            assert!(ctrl.render_snapshot().undo.is_none());
        }
        let effects = act(&mut ctrl, ThreadAction::UndoOrganization);
        assert_eq!(
            has_command(
                &effects,
                |cmd| matches!(cmd, AgentCommand::RestoreThread(thread) if thread == "t-2")
            ),
            !stale
        );
        assert!(!has_command(&effects, |cmd| !matches!(
            cmd,
            AgentCommand::RestoreThread(_)
        )));
        assert!(!effects.iter().any(|e| matches!(
            e,
            AgentEffect::GrantShare(_) | AgentEffect::BindShare { .. } | AgentEffect::Root(_)
        )));
        no_command(&act(&mut ctrl, ThreadAction::UndoOrganization));
    }
}

#[test]
fn a_later_rename_expires_undo_even_if_the_name_is_reused() {
    for stale in [false, true] {
        let mut ctrl = with_projects();
        let named = |name| AgentEvent::ThreadChanges {
            threads: vec![listed_thread("t-2", name, "")],
            removed: vec![],
            finished: false,
        };
        act(
            &mut ctrl,
            ThreadAction::Rename {
                thread: "t-2".into(),
                title: "New".into(),
            },
        );
        assert!(ctrl.render_snapshot().undo.is_none());
        ctrl.handle_event(named("New"));
        assert_eq!(ctrl.render_snapshot().undo, Some("Thread renamed"));
        if stale {
            ctrl.handle_event(named("Another"));
            ctrl.handle_event(named("New"));
            assert!(ctrl.render_snapshot().undo.is_none());
        }
        let undo = act(&mut ctrl, ThreadAction::UndoOrganization);
        assert_eq!(
            has_command(
                &undo,
                |cmd| matches!(cmd, AgentCommand::Rename { thread, title } if thread == "t-2" && title == "Second")
            ),
            !stale
        );
    }
}

#[test]
fn a_disconnected_transcript_stops_loading_and_restoring_never_starts_a_session() {
    let mut ctrl = with_projects();
    let mut row = listed_thread("past", "Books", "/work");
    row.archived = true;
    ctrl.handle_event(AgentEvent::ThreadChanges {
        threads: vec![row],
        removed: vec![],
        finished: false,
    });
    act(&mut ctrl, ThreadAction::ArchivedThread("past".into()));
    ctrl.handle_event(AgentEvent::Disconnected);
    assert!(
        ctrl.project()
            .error
            .as_ref()
            .is_some_and(|s| s.contains("disconnected"))
    );
    no_command(&act(&mut ctrl, ThreadAction::RestoreThread("past".into())));
}

#[test]
fn an_archive_seen_only_in_the_list_puts_the_open_thread_away_without_losing_its_draft() {
    for partial in [false, true] {
        let mut ctrl = controller_with_two_threads();
        ctrl.handle_intent(AgentIntent::DraftChanged("Keep this draft".into()));
        let mut row = ctrl.state().threads()[0].clone();
        row.archived = true;
        let change = if partial {
            AgentEvent::ThreadChanges {
                threads: vec![row],
                removed: vec![],
                finished: false,
            }
        } else {
            AgentEvent::Threads {
                threads: vec![row],
                finished: false,
            }
        };
        let effects = ctrl.handle_event(change);
        assert!(ctrl.state().list_view() && ctrl.state().thread().is_none());
        assert_eq!(ctrl.draft_for("t-1"), Some("Keep this draft"));
        assert_eq!(ctrl.render_snapshot().draft, "");
        assert!(
            effects
                .iter()
                .any(|e| matches!(e, AgentEffect::RevokeShare { thread, kind: None, .. } if thread == "t-1"))
        );
        assert!(ctrl.render_snapshot().undo.is_none());
    }
}

#[test]
fn a_choice_for_a_thread_closes_with_it_when_it_is_archived_elsewhere() {
    let mut ctrl = with_projects();
    act(&mut ctrl, ThreadAction::AskMove(None));
    assert!(matches!(ctrl.project().panel, ProjectPanel::Move { .. }));
    let archive = |thread: &str| AgentEvent::Lifecycle {
        thread: thread.into(),
        deleted: false,
        warning: None,
        announced: true,
    };
    ctrl.handle_event(archive("t-2"));
    assert!(matches!(ctrl.project().panel, ProjectPanel::Move { .. }));
    ctrl.handle_event(archive("t-1"));
    assert!(!ctrl.project().is_open());
}

#[test]
fn losing_lever_during_undo_says_where_to_check() {
    let mut ctrl = with_projects();
    let preview = review(&mut ctrl);
    ctrl.handle_event(AgentEvent::ProjectArchivePreview(Box::new(preview)));
    let request = confirm_request(&mut ctrl);
    ctrl.handle_event(AgentEvent::ProjectArchived {
        project: "one".into(),
        archive: Some("a1".into()),
        request: Some(request),
    });
    let mut archived = saved("one", "/work/Books");
    archived.archive = Some("a1".into());
    ctrl.handle_event(AgentEvent::Projects(
        vec![archived],
        vec![saved("two", "/work/Maps")],
        None,
    ));
    let undo = act(&mut ctrl, ThreadAction::UndoOrganization);
    assert!(has_command(&undo, |cmd| matches!(
        cmd,
        AgentCommand::RestoreProject { .. }
    )));
    ctrl.handle_event(AgentEvent::Disconnected);
    assert_eq!(
        ctrl.state().error(),
        Some("Lever disconnected. Check Archived after reconnecting.")
    );
}

#[test]
fn an_empty_side_draft_is_discarded_with_nothing_to_undo() {
    let mut ctrl = controller_with_two_threads();
    let effects = act(&mut ctrl, ThreadAction::DiscardDraft("missing".into()));
    no_command(&effects);
    assert!(ctrl.render_snapshot().undo.is_none());
}

#[test]
fn only_confirmed_deletion_removes_material_and_it_has_no_undo() {
    let mut ctrl = controller_with_two_threads();
    no_command(&act(&mut ctrl, ThreadAction::Delete));
    act(&mut ctrl, ThreadAction::AskDeleteThread("t-2".into()));
    act(&mut ctrl, ThreadAction::CancelDelete);
    no_command(&act(&mut ctrl, ThreadAction::Delete));
    act(&mut ctrl, ThreadAction::AskDeleteThread("t-2".into()));
    let effects = act(&mut ctrl, ThreadAction::Delete);
    assert!(has_command(
        &effects,
        |cmd| matches!(cmd, AgentCommand::Lifecycle { thread, delete: true } if thread == "t-2")
    ));
    no_command(&act(&mut ctrl, ThreadAction::Delete));
    assert!(ctrl.render_snapshot().undo.is_none());
}

#[test]
fn leaving_archived_messages_before_the_reply_never_finishes_an_old_copy() {
    let mut ctrl = with_projects();
    act(
        &mut ctrl,
        ThreadAction::Copy {
            thread: "t-2".into(),
            what: CopyWhat::Thread,
        },
    );
    ctrl.handle_event(AgentEvent::RowRefused {
        thread: "t-2".into(),
        message: "Unavailable".into(),
    });
    let mut row = listed_thread("t-2", "Second", "");
    row.archived = true;
    ctrl.handle_event(AgentEvent::ThreadChanges {
        threads: vec![row],
        removed: vec![],
        finished: false,
    });
    let inspect = act(&mut ctrl, ThreadAction::ArchivedThread("t-2".into()));
    assert!(has_command(&inspect, |cmd| matches!(
        cmd,
        AgentCommand::Transcript { .. }
    )));
    act(&mut ctrl, ThreadAction::CancelMakeProject);
    let late = ctrl.handle_event(AgentEvent::Transcript {
        thread: "t-2".into(),
        markdown: "Saved work".into(),
    });
    assert!(!late.iter().any(|effect| matches!(effect, AgentEffect::Copy(_))));
}

#[test]
fn deletion_needs_a_fresh_question_after_disconnection_or_another_archive() {
    for event in [
        AgentEvent::Disconnected,
        AgentEvent::Lifecycle {
            thread: "t-2".into(),
            deleted: false,
            warning: None,
            announced: true,
        },
        AgentEvent::ThreadChanges {
            threads: vec![crowbar_protocol::lever::ThreadSummary {
                archived: true,
                ..listed_thread("t-2", "Second", "")
            }],
            removed: vec![],
            finished: false,
        },
        AgentEvent::ThreadChanges {
            threads: vec![],
            removed: vec!["t-2".into()],
            finished: false,
        },
    ] {
        let mut ctrl = controller_with_two_threads();
        act(&mut ctrl, ThreadAction::AskDeleteThread("t-2".into()));
        assert!(ctrl.confirm_delete());
        ctrl.handle_event(event);
        assert!(!ctrl.confirm_delete());
        no_command(&act(&mut ctrl, ThreadAction::Delete));
    }
}

#[test]
fn a_delete_question_for_the_open_thread_cannot_follow_a_different_selection() {
    let mut ctrl = controller_with_two_threads();
    act(&mut ctrl, ThreadAction::AskDelete);
    assert!(ctrl.confirm_delete());
    ctrl.handle_event(AgentEvent::Connected {
        status: status(true, true),
        resumed: None,
        preserved_thread: Some("t-2".into()),
        resume_error: None,
    });
    assert_eq!(ctrl.state().thread(), Some("t-2"));
    assert!(!ctrl.confirm_delete());
    no_command(&act(&mut ctrl, ThreadAction::Delete));
}

#[test]
fn undo_remove_rechecks_the_same_folder_and_never_sends_or_grants_anything() {
    use crowbar_protocol::lever::{DirectoryIdentity, FolderRecovery};
    let mut ctrl = with_projects();
    let mut project = saved("one", "/work/Books");
    project
        .folder_identities
        .insert(project.primary.clone(), DirectoryIdentity("1:2".into()));
    ctrl.handle_event(AgentEvent::Projects(vec![], vec![project.clone()], None));
    act(&mut ctrl, ThreadAction::RemoveProject(project.id.clone()));
    assert!(ctrl.render_snapshot().undo.is_none());
    ctrl.handle_event(AgentEvent::Projects(vec![project], vec![], None));
    assert!(ctrl.render_snapshot().undo.is_some());
    let undo = act(&mut ctrl, ThreadAction::UndoOrganization);
    assert!(has_command(
        &undo,
        |cmd| matches!(cmd, AgentCommand::RecoverProjectFolder(r)
        if r.project == "one" && r.path == "/work/Books" && r.identity.0 == "1:2" && r.action == FolderRecovery::TryAgain)
    ));
    assert!(!has_command(&undo, |cmd| !matches!(
        cmd,
        AgentCommand::RecoverProjectFolder(_)
    )));
    assert!(!undo.iter().any(|e| matches!(
        e,
        AgentEffect::GrantShare(_) | AgentEffect::BindShare { .. } | AgentEffect::Root(_)
    )));
}

#[test]
fn undo_puts_back_project_order_and_uses_the_saved_revision_for_a_label_change() {
    let mut ctrl = with_projects();
    act(
        &mut ctrl,
        ThreadAction::MoveProject {
            project: "two".into(),
            up: true,
        },
    );
    assert_eq!(ctrl.project().saved[0].id, "two");
    no_command(&act(&mut ctrl, ThreadAction::UndoOrganization));
    assert_eq!(ctrl.project().saved[0].id, "one");
    assert!(!ctrl.manual_order());
    let change = UpdateProject {
        project: "one".into(),
        name: Some("Library".into()),
        pinned: Some(true),
        ..Default::default()
    };
    act(&mut ctrl, ThreadAction::UpdateProject(Box::new(change)));
    ctrl.handle_event(AgentEvent::ProjectUpdated {
        project: "one".into(),
        revision: "after".into(),
    });
    let mut revised = saved("one", "/work/Books");
    revised.name = "Library".into();
    revised.pinned = true;
    ctrl.handle_event(AgentEvent::Projects(vec![], vec![revised], None));
    let effects = act(&mut ctrl, ThreadAction::UndoOrganization);
    assert!(has_command(
        &effects,
        |cmd| matches!(cmd, AgentCommand::UpdateProject(change) if change.project == "one"
        && change.name.as_deref() == Some("Books") && change.pinned == Some(false) && change.expected_revision.as_deref() == Some("after"))
    ));
}
