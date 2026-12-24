use super::*;
use crate::project::Folder;
use crowbar_protocol::lever::{LaunchThread, ThreadLaunch, ThreadState, thread_link};

#[test]
fn a_copy_prepared_after_its_caller_was_deleted_cannot_reserve_the_copy_or_request() {
    use crate::project::{ProjectError, copies::CopyPlan};
    use crowbar_protocol::lever::{CopyFolder, CreateProjectCopy, ProjectCopy};

    let store = store_in_temp("late-launch");
    let folder = Folder {
        path: "/work/Book".into(),
        identity: "1:2:3".into(),
        device: None,
    };
    let project = store.open_project(&folder, None).unwrap();
    let turn = begin_thread(&store, "caller", "Prepare a copy");
    let request = CreateProjectCopy {
        project: project.clone(),
        key: "chapter".into(),
        folder: None,
        start: Default::default(),
        branch: None,
        exclude: Vec::new(),
    };
    let CopyPlan::New { source, state } = store.copy_plan(&request).unwrap() else {
        panic!("expected a new copy");
    };
    let launch = CopyLaunch {
        caller: Some("caller".into()),
        request: LaunchThread {
            project: Some(project.clone()),
            request_id: Some("first".into()),
            ..Default::default()
        },
    };
    store.finish_turn("caller", turn, &TurnState::Stopped, None, 2).unwrap();
    store.archive_thread("caller", true).unwrap();
    store.delete_thread("caller", 3).unwrap();
    let copy = ProjectCopy {
        id: "copy-1".into(),
        key: request.key.clone(),
        project,
        source,
        working: CopyFolder {
            path: state.join("copies/copy-1").to_str().unwrap().into(),
            identity: "1:2:4".into(),
        },
        git: None,
        start: request.start.clone(),
        created_at: 4,
        files: 0,
        bytes: 0,
        requested_exclusions: Vec::new(),
        exclusions: Vec::new(),
    };
    assert!(matches!(
        store.save_launch_copy(&request, &copy, &launch),
        Err(ProjectError::Cancelled)
    ));
    assert!(matches!(store.copy_plan(&request).unwrap(), CopyPlan::New { .. }));
    assert_eq!(store.saved_workspace(Some("caller"), &launch.request).unwrap(), None);
    store.close().unwrap();
    std::fs::remove_dir_all(state).unwrap();
}

#[test]
fn upgrading_version_29_preserves_projects_copies_and_catalogs_without_inventing_preferences() {
    check_launch_upgrade(29);
}

#[test]
fn upgrading_version_30_keeps_delivered_and_closed_draft_receipts_separate_from_launch_requests() {
    check_launch_upgrade(30);
}

#[test]
fn upgrading_version_31_keeps_the_recorded_changes_on_the_original_turn() {
    check_launch_upgrade(31);
}

fn prepare_changes(store: &Store, project: &str, version: u32) {
    if version < 31 {
        store
            .conn
            .execute_batch("DROP TABLE turn_diffs; DROP TABLE turn_changes; DROP INDEX folders_by_path;")
            .unwrap();
        return;
    }
    store.conn.execute(
        "INSERT INTO turn_changes(turn_id,project,file_count,incomplete) SELECT id,?1,1,0 FROM turns WHERE thread_id='t-sent'",
        [project],
    ).unwrap();
    store
        .conn
        .execute(
            "INSERT INTO turn_diffs(turn_id,file,diff) SELECT turn_id,0,'+Chapter' FROM turn_changes",
            [],
        )
        .unwrap();
}

#[test]
fn upgrading_version_35_does_not_offer_setup_again_on_a_copy_already_assigned_to_a_thread() {
    check_setup_upgrade(false);
}

#[test]
fn upgrading_version_35_preserves_a_used_copy_after_its_thread_was_deleted() {
    check_setup_upgrade(true);
}

fn check_setup_upgrade(delete: bool) {
    use crate::project::actions::CopySetup;
    let store = store_in_temp("setup-upgrade");
    let db = store.path().to_owned();
    let folder = Folder {
        path: "/work/Book".into(),
        identity: "1:2:3".into(),
        device: None,
    };
    let project = store.open_project(&folder, None).unwrap();
    save_draft_receipts(&store, &folder, &project);
    save_copy(&store, &folder, &project);
    store
        .conn
        .execute_batch(
            "UPDATE threads SET copy_id='copy-1' WHERE id='t-sent';
         ALTER TABLE project_copies DROP COLUMN setup;
         UPDATE meta SET value='35' WHERE key='schema_version';",
        )
        .unwrap();
    if delete {
        store.conn.execute("DELETE FROM threads WHERE id='t-sent'", []).unwrap();
    }
    store.close().unwrap();
    for now in [2, 3] {
        let store = Store::open(&db, now).unwrap();
        let saved: String = store
            .conn
            .query_row("SELECT setup FROM project_copies WHERE id='copy-1'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(serde_json::from_str::<CopySetup>(&saved).unwrap(), CopySetup::Used);
        store.close().unwrap();
    }
    std::fs::remove_dir_all(db.parent().unwrap()).unwrap();
}

fn save_draft_receipts(store: &Store, folder: &Folder, project: &str) {
    store
        .begin_turn_with_attachments(
            "t-sent",
            Some(NewThread {
                project: Some(&ThreadProject::Chosen(project.to_owned())),
                title: "Saved draft",
                cwd: &folder.path,
                harness_instance: Some("desk"),
                harness_name: Some("Desk"),
                mode: STARTING_MODE,
            }),
            "Sent once",
            None,
            TurnAttachments {
                draft_key: Some("one"),
                ..Default::default()
            },
            1,
        )
        .unwrap();
    assert_eq!(store.resolve_draft("closed").unwrap(), None);
}

fn save_copy(store: &Store, folder: &Folder, project: &str) {
    store
        .conn
        .execute(
            "INSERT INTO project_copies(id,project,request_key,request,source_identity,branch,details)
         VALUES ('copy-1',?1,'first','{}',?2,'chapter','{}')",
            params![project, folder.identity],
        )
        .unwrap();
}

fn check_launch_upgrade(version: u32) {
    let store = store_in_temp("launch-upgrade");
    let db = store.path().to_owned();
    let folder = Folder {
        path: "/work/Book".into(),
        identity: "1:2:3".into(),
        device: None,
    };
    let project = store.open_project(&folder, None).unwrap();
    let projects = store.projects().unwrap();
    if version == 29 {
        store.conn.execute_batch("DROP TABLE draft_sends;").unwrap();
    } else {
        save_draft_receipts(&store, &folder, &project);
    }
    prepare_changes(&store, &project, version);
    store
        .catalogs()
        .save("desk", &folder.path, &[3; 32], b"offers")
        .unwrap();
    save_copy(&store, &folder, &project);
    store
        .conn
        .execute_batch(
            "DROP TABLE launch_requests;
         DROP TABLE thread_launches;
         DROP INDEX copy_owner;
         DROP INDEX thread_working_folder;
         ALTER TABLE threads DROP COLUMN copy_id;
         ALTER TABLE queued DROP COLUMN requires_caller;
         ALTER TABLE projects DROP COLUMN default_instance;
         ALTER TABLE projects DROP COLUMN default_model;
         ALTER TABLE projects DROP COLUMN default_effort;
         ALTER TABLE projects DROP COLUMN default_mode;
         ALTER TABLE projects DROP COLUMN default_workspace;",
        )
        .unwrap();
    store
        .conn
        .execute(
            "UPDATE meta SET value=?1 WHERE key='schema_version'",
            [version.to_string()],
        )
        .unwrap();
    store.close().unwrap();
    for now in [2, 3] {
        let store = Store::open(&db, now).unwrap();
        assert_eq!(store.projects().unwrap(), projects);
        let (upgraded, branch): (u32, String) = store
            .conn
            .query_row(
                "SELECT CAST(value AS INTEGER), branch FROM meta, project_copies
             WHERE key='schema_version' AND id='copy-1' AND project=?1 AND source_identity=?2",
                params![project, folder.identity],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert!(upgraded >= 32);
        assert_eq!(upgraded, schema::SCHEMA_VERSION);
        if version == 31 {
            let diff: String = store
                .conn
                .query_row(
                    "SELECT d.diff FROM turn_diffs d JOIN turn_changes c USING(turn_id)
                 JOIN turns t ON t.id=c.turn_id WHERE t.thread_id='t-sent' AND c.project=?1 AND d.file=0",
                    [&project],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(diff, "+Chapter");
        }
        if version >= 30 {
            assert!(store.draft_settled("closed").unwrap());
            assert_eq!(store.resolve_draft("closed").unwrap(), None);
            assert_eq!(store.resolve_draft("one").unwrap().as_deref(), Some("t-sent"));
            assert_eq!(store.get_thread("t-sent").unwrap().unwrap().turns.len(), 1);
        } else {
            assert!(!store.draft_settled("one").unwrap());
        }
        assert_eq!(branch, "chapter");
        let mut catalogs = Vec::new();
        store
            .catalogs()
            .read(|instance, path, key, offers| {
                catalogs.push((instance, path, key, offers.to_vec()));
            })
            .unwrap();
        assert_eq!(
            catalogs,
            [("desk".into(), folder.path.clone(), [3; 32], b"offers".to_vec())]
        );
        let start = store.launch_project(Some(&project), None).unwrap();
        assert_eq!(start.folder, folder);
        assert_eq!(start.defaults, Default::default());
        assert_eq!(start.workspace, "root");
        let request = LaunchThread {
            project: Some(project.clone()),
            request_id: Some("one".into()),
            ..Default::default()
        };
        assert_eq!(
            store
                .prior_launch(None, &request, Some(&project), std::slice::from_ref(&folder))
                .unwrap(),
            None
        );
        store.close().unwrap();
    }
    std::fs::remove_dir_all(db.parent().unwrap()).unwrap();
}

#[test]
fn a_launch_owns_one_receipt_and_turn_even_after_an_interrupted_send_or_deletion() {
    let store = store_in_temp("launch");
    let path = store.path().to_owned();
    let folder = Folder {
        path: "/work/Book".into(),
        identity: "1:2:3".into(),
        device: None,
    };
    let id = store.open_project(&folder, None).unwrap();
    let request = LaunchThread {
        project: Some(id.clone()),
        message: Some("Check the ending".into()),
        request_id: Some("once".into()),
        ..Default::default()
    };
    let mut receipt = ThreadLaunch {
        copy: None,
        copy_start: None,
        copy_exclusions: Default::default(),
        thread_id: "t-abc".into(),
        title: "Check the ending".into(),
        link: thread_link("t-abc", "Check the ending").unwrap(),
        project_id: Some(id.clone()),
        cwd: folder.path.clone(),
        instance: "desk".into(),
        harness_name: "Desk".into(),
        model: "small".into(),
        effort: Some("high".into()),
        switches: Default::default(),
        mode: "ask-first".into(),
        state: ThreadState::Working,
        turn: Some(1),
    };
    let prior = |store: &Store, source: Option<&str>, args: &LaunchThread| {
        store.prior_launch(source, args, Some(&id), std::slice::from_ref(&folder))
    };
    let source = Some("owner");
    let launch = LaunchRecord {
        configured_access: false,
        project_baseline: None,
        request: &request,
        source: Some(("owner", 5)),
        switches: &Default::default(),
        folders: std::slice::from_ref(&folder),
        receipt: &receipt,
    };
    store
        .conn
        .execute_batch(
            "CREATE TRIGGER refuse_receipt BEFORE INSERT ON launch_requests BEGIN SELECT RAISE(ABORT, 'busy'); END;",
        )
        .unwrap();
    assert!(store.begin_launch(launch, 2).is_err());
    assert!(store.get_thread(&receipt.thread_id).unwrap().is_none());
    assert!(prior(&store, source, &request).unwrap().is_none());
    store.conn.execute_batch("DROP TRIGGER refuse_receipt").unwrap();
    let replacement = Folder {
        path: folder.path.clone(),
        identity: "replacement".into(),
        device: None,
    };
    let replaced = LaunchRecord {
        folders: std::slice::from_ref(&replacement),
        ..launch
    };
    assert!(store.begin_launch(replaced, 2).is_err());
    assert!(store.get_thread(&receipt.thread_id).unwrap().is_none());
    assert!(prior(&store, source, &request).unwrap().is_none());
    store.begin_launch(launch, 2).unwrap();
    assert_eq!(prior(&store, source, &request).unwrap().as_ref(), Some(&receipt));
    assert!(prior(&store, None, &request).unwrap().is_none());
    assert!(prior(&store, Some("elsewhere"), &request).unwrap().is_none());
    let record = store.get_thread(&receipt.thread_id).unwrap().unwrap();
    assert_eq!(record.turns.len(), 1);
    assert_eq!(record.turns[0].origin, Some(TurnOrigin::Launch));
    let from_person = |thread: &str| -> bool {
        let sql = "SELECT from_person FROM turns WHERE thread_id=?1";
        store.conn.query_row(sql, [thread], |row| row.get(0)).unwrap()
    };
    assert!(!from_person("t-abc"));
    let own = LaunchRecord {
        source: None,
        receipt: &ThreadLaunch {
            thread_id: "t-own".into(),
            ..receipt.clone()
        },
        ..launch
    };
    store.begin_launch(own, 2).unwrap();
    assert!(from_person("t-own"));
    store.archive_thread("t-own", true).unwrap();
    store.delete_thread("t-own", 2).unwrap();
    assert!(record.parent.is_none());
    assert_eq!(record.model, Some(receipt.model.clone()));
    assert_eq!(record.effort, receipt.effort);
    assert_eq!(summary_of(&store, &receipt.thread_id).project, Some(id.clone()));
    assert!(
        store
            .pending_launch_folder("t-abc", &folder.path, "desk", "ask-first")
            .unwrap()
            .is_some()
    );
    store.close().unwrap();
    let store = Store::open(&path, 3).unwrap();
    receipt.state = ThreadState::Interrupted;
    store
        .set_thread_title("t-abc", "Private later title", TitleBy::Person, 4)
        .unwrap();
    assert_eq!(prior(&store, source, &request).unwrap().as_ref(), Some(&receipt));
    assert!(
        store
            .prior_launch(source, &request, Some(&id), std::slice::from_ref(&replacement))
            .is_err()
    );
    let mut changed = request.clone();
    changed.message = Some("Send twice".into());
    assert!(prior(&store, source, &changed).is_err());
    assert!(
        store
            .pending_launch_folder("t-abc", &folder.path, "desk", "ask-first")
            .unwrap()
            .is_some()
    );
    let follow_up = store.create_turn("t-abc", "Try again", None, None, 5).unwrap();
    store
        .finish_turn("t-abc", follow_up, &TurnState::Done, None, 6)
        .unwrap();
    assert!(
        store
            .pending_launch_folder("t-abc", &folder.path, "desk", "ask-first")
            .unwrap()
            .is_none()
    );
    assert_eq!(prior(&store, source, &request).unwrap().as_ref(), Some(&receipt));
    store.archive_thread("t-abc", true).unwrap();
    assert!(prior(&store, source, &request).is_err());
    store.delete_thread("t-abc", 5).unwrap();
    assert!(prior(&store, source, &request).is_err());
    assert_eq!(
        store
            .conn
            .query_row("SELECT COUNT(*) FROM thread_launches", [], |row| row.get::<_, i64>(0))
            .unwrap(),
        0
    );
    store.close().unwrap();
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[test]
fn only_a_current_verified_root_confers_project_membership() {
    let store = store_in_temp("launch-membership");
    let path = store.path().to_owned();
    let root = Folder {
        path: "/tmp".into(),
        identity: "one".into(),
        device: None,
    };
    let id = store.open_project(&root, None).unwrap();
    begin_thread(&store, "owner", "Book");
    let folders = vec![root.clone()];
    let verify = |folders: &[Folder]| store.verified_project("owner", "/tmp", folders).unwrap();
    assert_eq!(verify(&folders), None);
    store
        .match_projects([("/tmp".into(), Some(folders.clone()))].into())
        .unwrap();
    assert_eq!(verify(&folders), Some(id.clone()));
    assert_eq!(
        verify(&[Folder {
            path: "/tmp".into(),
            identity: "two".into(),
            device: None,
        }]),
        None
    );
    let other = store
        .open_project(
            &Folder {
                path: "/elsewhere/tmp".into(),
                identity: "other".into(),
                device: None,
            },
            None,
        )
        .unwrap();
    assert!(store.launch_project(Some("tmp"), None).is_err());
    store
        .conn
        .execute("UPDATE projects SET name=?1 WHERE id=?2", params![id, other])
        .unwrap();
    assert_eq!(store.launch_project(Some(&id), None).unwrap().folder, root);
    store.open_project(&root, Some(&other)).unwrap();
    store
        .match_projects([("/tmp".into(), Some(folders.clone()))].into())
        .unwrap();
    assert_eq!(verify(&folders), None);
    assert!(store.launch_project(None, Some("/tmp")).is_err());
    store.choose_project("owner", "/tmp", &folders, Some(&id)).unwrap();
    assert_eq!(verify(&folders), Some(id));
    store.archive_thread("owner", true).unwrap();
    assert_eq!(verify(&folders), None);
    store.close().unwrap();
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[test]
fn upgrading_versions_32_through_34_keeps_catalogs_root_receipts_and_project_choices() {
    for version in 32..=34 {
        upgrade_launch_schema(version);
    }
}

fn upgrade_launch_schema(version: u32) {
    use crowbar_protocol::lever::{ProjectStart, SetProjectStart};

    let store = store_in_temp("project-start-upgrade");
    let db = store.path().to_owned();
    let folder = Folder {
        path: "/work/Book".into(),
        identity: "1:2:3".into(),
        device: None,
    };
    let project = store.open_project(&folder, None).unwrap();
    save_draft_receipts(&store, &folder, &project);
    save_copy(&store, &folder, &project);
    store
        .catalogs()
        .save("desk", &folder.path, &[4; 32], b"models")
        .unwrap();
    let request = LaunchThread {
        project: Some(project.clone()),
        request_id: Some("original".into()),
        ..Default::default()
    };
    let receipt = ThreadLaunch {
        copy: None,
        copy_start: None,
        copy_exclusions: Default::default(),
        thread_id: "t-draft".into(),
        title: "Draft".into(),
        link: thread_link("t-draft", "Draft").unwrap(),
        project_id: Some(project.clone()),
        cwd: folder.path.clone(),
        instance: "desk".into(),
        harness_name: "Desk".into(),
        model: "original".into(),
        effort: None,
        switches: Default::default(),
        mode: "read-only".into(),
        state: ThreadState::Idle,
        turn: None,
    };
    let project_baseline = (version >= 33).then_some("workspace-write");
    store
        .begin_launch(
            LaunchRecord {
                configured_access: true,
                project_baseline,
                request: &request,
                source: None,
                switches: &Default::default(),
                folders: std::slice::from_ref(&folder),
                receipt: &receipt,
            },
            2,
        )
        .unwrap();
    if version == 32 {
        store
            .conn
            .execute_batch("ALTER TABLE thread_launches DROP COLUMN project_baseline;")
            .unwrap();
    }
    if version < 34 {
        store
            .conn
            .execute_batch("ALTER TABLE queued DROP COLUMN requires_caller;")
            .unwrap();
    }
    store
        .conn
        .execute_batch(
            "DROP INDEX copy_owner;
             DROP INDEX copy_reservation;
             DROP INDEX thread_working_folder;
             ALTER TABLE threads DROP COLUMN copy_id;
             ALTER TABLE launch_requests DROP COLUMN preparing_copy;
             ALTER TABLE threads DROP COLUMN switches;
             ALTER TABLE projects DROP COLUMN default_switches;
             UPDATE projects SET default_instance='desk', default_model='writer', default_effort='high',
               default_mode='workspace-write', default_workspace='copy';",
        )
        .unwrap();
    store
        .conn
        .execute("UPDATE meta SET value=?1 WHERE key='schema_version'", [version])
        .unwrap();
    store.close().unwrap();
    let mut start = ProjectStart {
        instance: Some("desk".into()),
        model: Some("writer".into()),
        effort: Some("high".into()),
        switches: Default::default(),
        mode: Some("workspace-write".into()),
    };
    for now in [3, 4] {
        let store = Store::open(&db, now).unwrap();
        let version: String = store
            .conn
            .query_row("SELECT value FROM meta WHERE key='schema_version'", [], |row| {
                row.get(0)
            })
            .unwrap();
        let version = version.parse::<u32>().unwrap();
        assert_eq!(version, schema::SCHEMA_VERSION);
        assert!(version >= 36);
        assert!(store.draft_settled("closed").unwrap());
        assert_eq!(store.resolve_draft("closed").unwrap(), None);
        assert_eq!(store.resolve_draft("one").unwrap().as_deref(), Some("t-sent"));
        let copy: String = store
            .conn
            .query_row(
                "SELECT branch FROM project_copies WHERE id='copy-1' AND project=?1 AND source_identity=?2",
                params![project, folder.identity],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(copy, "chapter");
        assert_eq!(
            store.saved_workspace(None, &request).unwrap(),
            Some(crowbar_protocol::lever::LaunchWorkspace::Root { folder: None })
        );
        let mut catalogs = Vec::new();
        store
            .catalogs()
            .read(|instance, path, key, bytes| {
                catalogs.push((instance, path, key, bytes.to_vec()));
            })
            .unwrap();
        assert_eq!(
            catalogs,
            [("desk".into(), folder.path.clone(), [4; 32], b"models".to_vec())]
        );
        assert_eq!(
            store
                .prior_launch(None, &request, Some(&project), std::slice::from_ref(&folder))
                .unwrap()
                .as_ref(),
            Some(&receipt)
        );
        let launch = store
            .pending_launch_folder("t-draft", &folder.path, "desk", "read-only")
            .unwrap()
            .unwrap();
        assert!(launch.configured_access);
        assert_eq!(launch.project_baseline.as_deref(), project_baseline);
        assert!(launch.saved.holds(std::slice::from_ref(&folder)));
        assert_eq!(store.projects().unwrap()[0].start, start);
        assert_eq!(
            store.project_start(&project).unwrap(),
            (folder.path.clone(), start.clone())
        );
        let destination = store.launch_project(Some(&project), None).unwrap();
        assert_eq!(destination.defaults, start);
        assert_eq!(destination.workspace, "copy");
        let reset = SetProjectStart {
            project: project.clone(),
            expected: start,
            start: ProjectStart::default(),
        };
        assert!(store.save_project_start(&reset).unwrap()[0].start.is_empty());
        start = reset.start;
        assert_eq!(store.launch_project(None, Some(&folder.path)).unwrap().defaults, start);
        store.close().unwrap();
    }
    std::fs::remove_dir_all(db.parent().unwrap()).unwrap();
}
