use super::*;
use crate::project::{
    CheckedFolders, CheckedMove, Folder, FolderFingerprint, FolderJob, ProjectMaker, ProjectTarget, RecoveredFolder,
};
use crowbar_protocol::lever::{CreateProjectCopy, MoveToProject, ProjectCopy, RecoverProjectFolder};
use std::collections::BTreeMap;
use std::fs;

fn index(store: &Store, home: &Path) -> usize {
    let mut count = 0;
    loop {
        let batch = store.pending_project_folders(&[]).unwrap();
        if batch.is_empty() {
            return count;
        }
        assert!(batch.len() <= 64);
        count += batch.len();
        assert!(count <= 1000);
        let CheckedFolders::Matches(paths) = FolderJob::Match(batch.into()).run(home).unwrap() else {
            panic!("expected folder matches");
        };
        store.match_projects(paths).unwrap();
    }
}

fn folder(path: &Path) -> Folder {
    Folder::ancestors(path.to_str().unwrap()).into_iter().next().unwrap()
}

#[test]
fn a_message_during_automatic_work_reopens_finished_work_only_when_accepted() {
    use crowbar_protocol::lever::{QueuedState, TurnOrigin};
    let store = store_in_temp("finished-messages");
    for delivery in ["queued", "steered", "fallback", "uncertain", "dropped"] {
        begin_thread(&store, delivery, "Review");
        store.finish_turn(delivery, 1, &TurnState::Done, None, 10).unwrap();
        assert!(store.finish_thread(delivery, 1, true).unwrap());
        let finished = || {
            store
                .list_threads()
                .unwrap()
                .iter()
                .find(|t| t.id == delivery)
                .unwrap()
                .finished
        };
        let turn = store
            .create_turn(delivery, "Clock", None, Some(TurnOrigin::Wait), 11)
            .unwrap();
        assert!(finished());
        let queued = store
            .insert_queued(NewQueuedTurn {
                thread_id: delivery,
                catalog_folder: None,
                turn_number: turn,
                text: "Read this too",
                from_surface: true,
                from_person: true,
                requires_caller: false,
                sent_by: None,
                had_shares: false,
                images: None,
                documents: None,
                delegate: None,
                now: 12,
                state: if delivery == "queued" {
                    QueuedState::Queued
                } else {
                    QueuedState::Steering
                },
            })
            .unwrap();
        if delivery != "queued" {
            assert!(finished());
            if delivery == "steered" {
                store
                    .accept_queued_steer(
                        &queued.id,
                        NewSteer {
                            thread_id: delivery,
                            turn_number: turn,
                            text: "Read this too",
                            shares: None,
                            images: None,
                            documents: None,
                            now: 13,
                        },
                    )
                    .unwrap();
            } else {
                let to = match delivery {
                    "fallback" => QueuedState::Queued,
                    "uncertain" => QueuedState::Uncertain,
                    _ => QueuedState::Dropped,
                };
                assert!(
                    store
                        .set_queued_state(delivery, &queued.id, &queued.state, &to)
                        .unwrap()
                );
            }
        }
        assert_eq!(finished(), matches!(delivery, "uncertain" | "dropped"), "{delivery}");
    }
}

fn a_store_keeps_its_projects_across_archive_and_restore(from: u32) {
    let store = store_in_temp(&format!("project-archive-{from}"));
    let path = store.path().to_owned();
    sides::project(&store);
    sides::save_copy_and_actions(&store);
    store.finish_turn("worker", 1, &TurnState::Done, None, 10).unwrap();
    store.insert_note("worker", 1, "{}", "Only note", true, 11).unwrap();
    store
        .conn
        .execute_batch(
            "INSERT INTO project_folders(project,path,identity,main)
            VALUES ('p-notes','/work/Notes','notes',1), ('p-book','/work/Book','book',1);
         UPDATE projects SET pinned=1,icon='pencil',default_model='example' WHERE id='p-notes';
         UPDATE projects SET visibility='removed' WHERE id='p-book';
         DROP TRIGGER thread_list_change;
         ALTER TABLE projects DROP COLUMN archive_id;
         ALTER TABLE projects DROP COLUMN archive_epoch;
         ALTER TABLE threads DROP COLUMN project_archive;
         ALTER TABLE threads DROP COLUMN finished;
",
        )
        .unwrap();
    store
        .conn
        .execute(
            "UPDATE meta SET value=?1 WHERE key='schema_version'",
            [from.to_string()],
        )
        .unwrap();
    store.close().unwrap();
    let store = Store::open(&path, 12).unwrap();
    let original = store.projects().unwrap();
    assert_eq!(original.len(), 1);
    assert_eq!(store.hidden_projects().unwrap()[0].archive, None);
    assert!(store.list_threads().unwrap().iter().all(|t| !t.finished && !t.archived));
    assert!(store.finish_thread("worker", 1, true).unwrap());
    let scope = store.archive_scope("p-notes").unwrap();
    let archive = store.archive_project(&scope, 13).unwrap().archive;
    assert!(store.projects().unwrap().is_empty());
    assert!(store.is_thread_archived("worker").unwrap());
    assert!(store.archive_scope("p-notes").is_err());
    store.close().unwrap();
    let store = Store::open(&path, 14).unwrap();
    assert_eq!(store.restore_project("p-notes", &archive).unwrap(), ["worker"]);
    assert!(store.archive_project(&scope, 15).is_err());
    assert_eq!(store.projects().unwrap(), original);
    assert!(
        store
            .list_threads()
            .unwrap()
            .iter()
            .any(|t| t.id == "worker" && t.finished && !t.archived)
    );
    assert_eq!(
        store
            .conn
            .query_row("SELECT plain_text FROM notes WHERE thread_id='worker'", [], |row| {
                row.get::<_, String>(0)
            })
            .unwrap(),
        "Only note"
    );
    sides::check_copy_and_actions(&store);
}

#[test]
fn stores_from_before_archive_keep_project_settings_copies_and_notes_across_archive_and_restore() {
    for from in [49, 50] {
        a_store_keeps_its_projects_across_archive_and_restore(from);
    }
}

#[test]
fn project_restore_inverts_exactly_its_own_membership_for_every_prior_archive_and_finish_combination() {
    let store = store_in_temp("archive-subsets");
    store.conn.execute_batch(
        "INSERT INTO projects(id,name) VALUES ('p-one','One'),('p-two','Two');
         INSERT INTO project_folders(project,path,identity,main) VALUES ('p-one','/one','one',1),('p-two','/two','two',1);
         INSERT INTO threads(id,project_id,project_state,title,cwd,created_at,updated_at)
            VALUES ('a','p-one','chosen','A','/one',1,1),('b','p-one','matched','B','/one',2,2),
                   ('c','p-two','chosen','C','/two',3,3);",
    ).unwrap();
    for mask in 0..64 {
        for (index, thread) in ["a", "b", "c"].into_iter().enumerate() {
            store
                .conn
                .execute(
                    "UPDATE threads SET archived=?2,finished=?3 WHERE id=?1",
                    rusqlite::params![thread, (mask >> index) & 1, (mask >> (index + 3)) & 1],
                )
                .unwrap();
        }
        let snapshot = || {
            store
                .list_threads()
                .unwrap()
                .into_iter()
                .map(|t| (t.id, t.archived, t.finished, t.project))
                .collect::<Vec<_>>()
        };
        let before = snapshot();
        let scope = store.archive_scope("p-one").unwrap();
        let stop = store.archive_project(&scope, 20).unwrap();
        let mut archived = before.clone();
        for (_, hidden, _, owner) in &mut archived {
            *hidden |= owner.as_deref() == Some("p-one");
        }
        assert_eq!(snapshot(), archived);
        assert!(store.restore_project("p-two", &stop.archive).is_err());
        assert!(store.restore_project("p-one", "old").is_err());
        assert_eq!(snapshot(), archived);
        store.restore_project("p-one", &stop.archive).unwrap();
        assert_eq!(snapshot(), before);
    }
}

#[test]
fn a_v38_store_gains_project_icons_and_keeps_pins_actions_moves_and_sides() {
    use super::sides;
    use crowbar_protocol::lever::{ProjectIcon, UpdateProject};
    let store = store_in_temp("project-icons");
    let db = store.path().to_owned();
    sides::project(&store);
    store.finish_turn("parent", 1, &TurnState::Done, None, 12).unwrap();
    sides::save_copy_and_actions(&store);
    store
        .conn
        .execute_batch(
            "INSERT INTO project_folders(project,path,identity,main) VALUES ('p-book','/work/Book','book',1),
                 ('p-notes','/work/Notes','notes',1);
             UPDATE projects SET pinned=1 WHERE id='p-notes';",
        )
        .unwrap();
    store
        .conn
        .execute(
            "UPDATE threads SET moved_from_cwd='/work/Old',moved_from_folder=?1 WHERE id='parent'",
            [sides::MOVED_FROM],
        )
        .unwrap();
    sides::open_side(&store, 1);
    let original = store.projects().unwrap();
    store
        .conn
        .execute_batch(
            "ALTER TABLE projects DROP COLUMN icon;
             ALTER TABLE projects DROP COLUMN visibility;
             ALTER TABLE project_folders DROP COLUMN missing;
             UPDATE meta SET value='38' WHERE key='schema_version';",
        )
        .unwrap();
    store.close().unwrap();
    let store = Store::open(&db, 40).unwrap();
    let upgraded: String = store
        .conn
        .query_row("SELECT value FROM meta WHERE key='schema_version'", [], |r| r.get(0))
        .unwrap();
    assert_eq!(upgraded, schema::SCHEMA_VERSION.to_string());
    let migrated = store.projects().unwrap();
    assert_eq!(migrated, original);
    assert!(
        store
            .project_paths()
            .unwrap()
            .values()
            .all(|p| !p.missing && p.missing_paths.is_empty())
    );
    assert_eq!(
        migrated
            .iter()
            .map(|p| (p.id.as_str(), p.pinned, &p.icon))
            .collect::<Vec<_>>(),
        [
            ("p-book", false, &ProjectIcon::Folder),
            ("p-notes", true, &ProjectIcon::Folder)
        ]
    );
    sides::check_copy_and_actions(&store);
    sides::check_moved_from(&store);
    assert_eq!(store.attached_children("parent", None).unwrap(), ["aside"]);
    assert_eq!(store.side_origin("aside").unwrap().unwrap().thread, "parent");
    let current = store.action_project("p-book").unwrap();
    let change = UpdateProject {
        project: "p-book".into(),
        icon: Some(ProjectIcon::Image),
        pinned: Some(true),
        ..Default::default()
    };
    let next = current.edited(&change, |_| unreachable!()).unwrap();
    assert_eq!(next.revision().unwrap(), {
        let mut pinned = current.clone();
        pinned.pinned = true;
        pinned.revision().unwrap()
    });
    let updated = store.save_action_project(&current, &next).unwrap();
    assert!(updated[0].pinned);
    assert_eq!(updated[0].icon, ProjectIcon::Image);
    assert_eq!(updated[1], migrated[1]);
    store.close().unwrap();
    let store = Store::open(&db, 50).unwrap();
    assert_eq!(store.projects().unwrap(), updated);
    sides::check_copy_and_actions(&store);
    sides::check_moved_from(&store);
}

#[test]
fn upgrading_twice_preserves_the_record_and_keeps_uncertain_history_unplaced() {
    let store = store_in_temp("project-migration");
    let db = store.path().to_owned();
    let home = db.parent().unwrap();
    let project = home.join("Manual");
    let other = home.join("Trip");
    fs::create_dir_all(project.join("Notes")).unwrap();
    fs::create_dir(&other).unwrap();
    fs::write(project.join("page"), "the first page").unwrap();
    for (id, cwd) in [
        ("placed", project.clone()),
        ("session", project.join("Notes")),
        ("unrelated", other.clone()),
        ("missing", home.join("Lost")),
    ] {
        let turn = begin_thread(&store, id, id);
        store.finish_turn(id, turn, &TurnState::Done, None, 31).unwrap();
        store
            .conn
            .execute("UPDATE threads SET cwd=?1 WHERE id=?2", params![cwd.to_str(), id])
            .unwrap();
    }
    store.archive_thread("placed", true).unwrap();
    store.close().unwrap();
    Connection::open(&db)
        .unwrap()
        .execute_batch(
            "UPDATE threads SET needs_handoff=1,handoff_kind='project' WHERE id IN ('placed','missing');
         DROP INDEX pending_folders;
         ALTER TABLE threads DROP COLUMN project_state;
         ALTER TABLE threads DROP COLUMN project_id;
         ALTER TABLE threads DROP COLUMN project_choices;
         DROP TABLE project_folders;
         DROP TABLE projects;
         UPDATE meta SET value='26' WHERE key='schema_version';",
        )
        .unwrap();
    let mut previous = None;
    for now in [40, 50] {
        let store = Store::open(&db, now).unwrap();
        assert_eq!(index(&store, home) == 0, previous.is_some());
        let list = store.projects().unwrap();
        assert_eq!(list.len(), 1);
        if let Some(previous) = &previous {
            assert_eq!(&list, previous);
        }
        assert_eq!(list[0].primary, project.to_str().unwrap());
        assert!(summary_of(&store, "placed").archived);
        assert_eq!(
            summary_of(&store, "session").cwd,
            project.join("Notes").to_str().unwrap()
        );
        for id in ["placed", "session", "unrelated", "missing"] {
            let summary = summary_of(&store, id);
            assert_eq!(summary.updated, 31);
            assert_eq!(
                summary.project.as_ref(),
                matches!(id, "placed" | "session").then_some(&list[0].id)
            );
            let record = store.get_thread(id).unwrap().unwrap();
            assert_eq!(record.turns.len(), 1);
            assert_eq!(record.turns[0].message, id);
            assert_eq!(record.turns[0].state, TurnState::Done);
        }
        previous = Some(list);
        store.close().unwrap();
    }
    assert_eq!(fs::read_to_string(project.join("page")).unwrap(), "the first page");
    assert_eq!(fs::read_dir(&project).unwrap().count(), 2);
    assert!(!home.join("Lost").exists());
    fs::remove_dir_all(home).unwrap();
}

#[test]
fn incoming_sessions_use_known_folders_in_bounded_batches_without_importing_history() {
    let store = store_in_temp("project-scale");
    let home = store.path().parent().unwrap().to_owned();
    let mut expected = std::collections::HashMap::new();
    for i in 0..30 {
        let path = home.join(format!("Shelf-{i}"));
        fs::create_dir(&path).unwrap();
        let project = store.open_project(&folder(&path), None).unwrap();
        for j in 0..20 {
            let dir = path.join(format!("chapter-{j}"));
            fs::create_dir(&dir).unwrap();
            let thread = format!("t-{i}-{j}");
            store
                .create_discovered_thread(
                    &thread,
                    "Chapter",
                    dir.to_str().unwrap(),
                    None,
                    None,
                    &thread,
                    STARTING_MODE,
                    1,
                    1,
                )
                .unwrap();
            expected.insert(thread, project.clone());
        }
    }
    let batch = store.pending_project_folders(&[]).unwrap();
    let deferred = &batch[0..2];
    let next = store.pending_project_folders(deferred).unwrap();
    assert_eq!(next.len(), 64);
    assert!(next.iter().all(|path| !deferred.contains(path)));
    assert_eq!(index(&store, &home), 600);
    assert_eq!(index(&store, &home), 0);
    assert_eq!(store.projects().unwrap().len(), 30);
    let rows = store.list_threads().unwrap();
    assert_eq!(rows.len(), 600);
    let (page, total) = store.agent_history_page("t-7-0", &[], 15, 10).unwrap();
    assert_eq!(total, 20);
    assert_eq!(page.len(), 5);
    assert!(page.iter().all(|row| row.id.starts_with("t-7-")));
    for row in rows {
        assert_eq!(row.turns, 0);
        assert_eq!(row.project, expected.remove(&row.id));
        assert!(row.project_choices.is_empty());
    }
    store.close().unwrap();
    fs::remove_dir_all(home).unwrap();
}

#[test]
fn a_redirected_alias_keeps_the_saved_owner_without_sharing_history_after_rematching() {
    let store = store_in_temp("project-history-alias");
    let home = store.path().parent().unwrap().to_owned();
    let book = home.join("Book");
    let trip = home.join("Trip");
    let alias = home.join("Current");
    fs::create_dir(&book).unwrap();
    fs::create_dir(&trip).unwrap();
    std::os::unix::fs::symlink(&book, &alias).unwrap();
    let owner = store.open_project(&folder(&book), None).unwrap();
    for (id, path) in [("book", &book), ("alias", &alias), ("trip", &trip)] {
        store
            .create_discovered_thread(id, id, path.to_str().unwrap(), None, None, id, STARTING_MODE, 1, 1)
            .unwrap();
    }
    let allowed = |a, b| store.agent_history_access(a, b).unwrap().is_some();
    index(&store, &home);
    assert!(allowed("book", "alias"));
    fs::remove_file(&alias).unwrap();
    std::os::unix::fs::symlink(&trip, &alias).unwrap();
    store.open_project(&folder(&trip), None).unwrap();
    assert!(!allowed("alias", "book"));
    index(&store, &home);
    assert_eq!(summary_of(&store, "alias").project, Some(owner));
    for other in ["book", "trip"] {
        assert!(!allowed("alias", other));
        assert!(!allowed(other, "alias"));
    }
    assert_eq!(store.agent_history_page("alias", &[], 0, 10).unwrap().1, 1);
    fs::remove_file(&alias).unwrap();
    std::os::unix::fs::symlink(&book, &alias).unwrap();
    store.open_project(&folder(&book), None).unwrap();
    index(&store, &home);
    assert!(allowed("alias", "book"));
    assert!(!allowed("alias", "trip"));
    store.close().unwrap();
    fs::remove_dir_all(home).unwrap();
}

#[test]
fn overlapping_folders_recheck_identity_and_never_overwrite_a_deliberate_choice() {
    let store = store_in_temp("project-overlap");
    let home = store.path().parent().unwrap().to_owned();
    let first = home.join("Book");
    let other = home.join("Web");
    let shared = first.join("Artwork");
    for path in [&first, &other, &shared] {
        fs::create_dir(path).unwrap();
    }
    let a = store.open_project(&folder(&first), None).unwrap();
    let b = store.open_project(&folder(&other), None).unwrap();
    store.open_project(&folder(&shared), Some(&a)).unwrap();
    store.open_project(&folder(&shared), Some(&b)).unwrap();
    let cwd = shared.to_str().unwrap();
    store
        .create_discovered_thread("work", "Work", cwd, None, None, "work", STARTING_MODE, 1, 1)
        .unwrap();
    index(&store, &home);
    let ambiguous = summary_of(&store, "work");
    assert!(ambiguous.project.is_none());
    assert_eq!(ambiguous.project_choices.len(), 2);
    fs::rename(&shared, home.join("Old")).unwrap();
    fs::create_dir(&shared).unwrap();
    let third = home.join("Another");
    fs::create_dir(&third).unwrap();
    store.open_project(&folder(&third), None).unwrap();
    index(&store, &home);
    let still_ambiguous = summary_of(&store, "work");
    assert!(still_ambiguous.project.is_none());
    assert_eq!(still_ambiguous.project_choices, ambiguous.project_choices);
    assert!(
        store
            .choose_project("work", cwd, &Folder::ancestors(cwd), Some(&b))
            .is_err()
    );
    store
        .choose_project("work", cwd, &Folder::ancestors(cwd), None)
        .unwrap();
    store.open_project(&folder(&first), Some(&b)).unwrap();
    assert!(store.open_project(&folder(&first), None).is_err());
    index(&store, &home);
    let explicit = summary_of(&store, "work");
    assert!(explicit.project.is_none() && explicit.project_choices.is_empty());
    assert_eq!(explicit.cwd, cwd);
    store.close().unwrap();
    fs::remove_dir_all(home).unwrap();
}

#[test]
fn project_creation_respects_a_managed_directory_below_a_state_alias() {
    let store = store_in_temp("project-state-alias");
    let home = store.path().parent().unwrap().to_owned();
    let state = home.join("State");
    let copies = state.join("copies");
    fs::create_dir_all(&copies).unwrap();
    let alias = home.join("Alias");
    std::os::unix::fs::symlink(&state, &alias).unwrap();
    let destination = copies.join("Draft");
    let path = destination.to_str().unwrap().to_owned();
    let copies = alias.join("copies");
    let target = ProjectTarget::Exact(path.clone());
    assert!(target.prepare(&home, &[], ProjectMaker::Person, &copies).is_err());
    assert!(
        FolderJob::Create {
            path,
            reserved: Vec::new(),
            copies
        }
        .run(&home)
        .is_err()
    );
    assert!(!destination.exists());
    store.close().unwrap();
    fs::remove_dir_all(home).unwrap();
}

#[test]
fn a_parent_alias_cannot_hide_a_redirected_saved_folder() {
    let store = store_in_temp("project-parent-alias");
    let home = store.path().parent().unwrap().to_owned();
    let copies = store.copies_directory().unwrap();
    let parent = home.join("Code");
    let alias = home.join("Link");
    let saved = parent.join("Book");
    let other = home.join("Elsewhere");
    fs::create_dir_all(&saved).unwrap();
    fs::create_dir(&other).unwrap();
    std::os::unix::fs::symlink(&parent, &alias).unwrap();
    let target = ProjectTarget::Exact("~/Link/Book".into());
    let reserved = [folder(&saved)];
    let original = target
        .clone()
        .prepare(&home, &reserved, ProjectMaker::Person, &copies)
        .unwrap();
    assert_eq!(original.folder, folder(&saved));
    fs::rename(&saved, home.join("Original")).unwrap();
    std::os::unix::fs::symlink(&other, &saved).unwrap();
    assert!(target.prepare(&home, &reserved, ProjectMaker::Person, &copies).is_err());
    let nested = ProjectTarget::Exact("~/Link/Book/Notes".into());
    assert!(nested.prepare(&home, &reserved, ProjectMaker::Person, &copies).is_err());
    assert!(!other.join("Notes").exists());
    store.close().unwrap();
    fs::remove_dir_all(home).unwrap();
}

#[test]
fn every_hop_to_a_saved_project_keeps_the_original_location() {
    use std::os::unix::fs::symlink;
    for redirect in ["parent", "book", "replacement"] {
        let store = store_in_temp("project-hops");
        let home = store.path().parent().unwrap().to_owned();
        let copies = store.copies_directory().unwrap();
        let parent = home.join("Code");
        let book = parent.join("Book");
        let other = home.join("Elsewhere");
        fs::create_dir_all(&book).unwrap();
        fs::create_dir_all(other.join("Sub")).unwrap();
        symlink("Code", home.join("Link")).unwrap();
        symlink("Link", home.join("Again")).unwrap();
        symlink("Code/Book", home.join("Direct")).unwrap();
        let reserved = vec![folder(&book)];
        let saved = if redirect == "parent" { &parent } else { &book };
        fs::rename(saved, home.join("Original")).unwrap();
        if redirect == "replacement" {
            fs::create_dir(saved).unwrap();
        } else {
            symlink(&other, saved).unwrap();
        }
        let mut targets = vec!["~/Direct/Notes", "~/Again/Book/Notes"];
        if redirect == "parent" {
            targets.extend(["~/Code/Sub/../Book", "~/Again/Sub/../Book", "~/Link/Book"]);
            assert!(
                ProjectTarget::Named {
                    name: "Book".into(),
                    place: Some("~/Again/Sub/..".into())
                }
                .prepare(&home, &reserved, ProjectMaker::Person, &copies)
                .is_err()
            );
        }
        if redirect == "book" {
            targets.push("~/Direct");
        }
        for path in targets {
            for job in [
                FolderJob::Create {
                    path: path.into(),
                    copies: copies.clone(),
                    reserved: reserved.clone(),
                },
                FolderJob::Open {
                    expected_identity: None,
                    path: path.into(),
                    project: None,
                    reserved: reserved.clone(),
                },
            ] {
                assert!(job.run(&home).is_err(), "{redirect} {path}");
            }
            assert!(
                ProjectTarget::Exact(path.into())
                    .prepare(&home, &reserved, ProjectMaker::Person, &copies)
                    .is_err(),
                "{redirect} {path}"
            );
        }
        assert!(!other.join("Book").exists());
        assert!(!other.join("Notes").exists());
        assert!(!book.join("Notes").exists());
        store.close().unwrap();
        fs::remove_dir_all(home).unwrap();
    }
}

#[test]
fn an_inferred_owner_is_rechecked_after_a_subfolder_returns() {
    let store = store_in_temp("project-retry-inferred");
    let home = store.path().parent().unwrap().to_owned();
    let book = home.join("Book");
    let pages = book.join("Pages");
    let draft = pages.join("Draft");
    fs::create_dir_all(&draft).unwrap();
    let one = store.open_project(&folder(&book), None).unwrap();
    store
        .create_discovered_thread(
            "work",
            "Work",
            draft.to_str().unwrap(),
            None,
            None,
            "work",
            STARTING_MODE,
            1,
            1,
        )
        .unwrap();
    index(&store, &home);
    assert_eq!(summary_of(&store, "work").project.as_ref(), Some(&one));
    fs::rename(&draft, home.join("Old")).unwrap();
    let two = store.open_project(&folder(&pages), None).unwrap();
    index(&store, &home);
    fs::rename(home.join("Old"), &draft).unwrap();
    store.open_project(&folder(&book), None).unwrap();
    index(&store, &home);
    let row = summary_of(&store, "work");
    assert!(row.project.is_none());
    let mut expected = vec![one, two];
    expected.sort();
    assert_eq!(row.project_choices, expected);
    store
        .choose_project("work", &row.cwd, &Folder::ancestors(&row.cwd), None)
        .unwrap();
    store.open_project(&folder(&book), None).unwrap();
    assert_eq!(index(&store, &home), 0);
    assert!(summary_of(&store, "work").project_choices.is_empty());
    store.close().unwrap();
    fs::remove_dir_all(home).unwrap();
}

#[test]
fn reopening_a_project_retries_a_temporarily_missing_working_folder() {
    let store = store_in_temp("project-retry");
    let home = store.path().parent().unwrap().to_owned();
    let book = home.join("Book");
    let pages = book.join("Pages");
    fs::create_dir(&book).unwrap();
    let id = store.open_project(&folder(&book), None).unwrap();
    store
        .create_discovered_thread(
            "work",
            "Work",
            pages.to_str().unwrap(),
            None,
            None,
            "work",
            STARTING_MODE,
            1,
            1,
        )
        .unwrap();
    index(&store, &home);
    assert!(summary_of(&store, "work").project.is_none());
    fs::create_dir(&pages).unwrap();
    assert_eq!(store.open_project(&folder(&book), None).unwrap(), id);
    index(&store, &home);
    assert_eq!(summary_of(&store, "work").project, Some(id));
    store.close().unwrap();
    fs::remove_dir_all(home).unwrap();
}

#[test]
fn a_move_to_a_shared_root_leaves_the_choice_to_the_person() {
    let store = store_in_temp("project-shared-move");
    let home = store.path().parent().unwrap().to_owned();
    let book = home.join("Book");
    let web = home.join("Web");
    fs::create_dir(&book).unwrap();
    fs::create_dir(&web).unwrap();
    let one = store.open_project(&folder(&book), None).unwrap();
    let two = store.open_project(&folder(&web), None).unwrap();
    store.open_project(&folder(&book), Some(&two)).unwrap();
    let turn = begin_thread(&store, "work", "hello");
    store.finish_turn("work", turn, &TurnState::Done, None, 31).unwrap();
    let destination = ProjectTarget::Exact(book.to_str().unwrap().into())
        .prepare(&home, &[], ProjectMaker::Person, &store.copies_directory().unwrap())
        .unwrap();
    store
        .move_thread_to_project("work", &destination, true, None, 32)
        .unwrap();
    let moved = summary_of(&store, "work");
    assert_eq!(moved.cwd, destination.cwd);
    assert!(moved.project.is_none());
    let mut expected = vec![one, two.clone()];
    expected.sort();
    assert_eq!(moved.project_choices, expected);
    store
        .choose_project("work", &moved.cwd, &Folder::ancestors(&moved.cwd), Some(&two))
        .unwrap();
    assert_eq!(summary_of(&store, "work").project, Some(two));
    assert_eq!(store.projects().unwrap().len(), 2);
    store.close().unwrap();
    fs::remove_dir_all(home).unwrap();
}

#[test]
fn a_failed_session_handoff_rolls_back_the_folder_and_the_thread() {
    let store = store_in_temp("project-rollback");
    let home = store.path().parent().unwrap().to_owned();
    let path = home.join("Book");
    fs::create_dir(&path).unwrap();
    let destination = ProjectTarget::Exact(path.to_str().unwrap().into())
        .prepare(&home, &[], ProjectMaker::Person, &store.copies_directory().unwrap())
        .unwrap();
    let turn = begin_thread(&store, "book", "keep this");
    store.finish_turn("book", turn, &TurnState::Done, None, 31).unwrap();
    store.set_harness_session_id("book", "original").unwrap();
    let original = store.thread_meta("book").unwrap().unwrap();
    store
        .conn
        .execute_batch(
            "CREATE TRIGGER refuse_move BEFORE INSERT ON ignored_sessions
         BEGIN SELECT RAISE(ABORT,'cannot retire the session'); END;",
        )
        .unwrap();
    assert!(
        store
            .move_thread_to_project("book", &destination, true, Some("original"), 32)
            .is_err()
    );
    assert!(store.projects().unwrap().is_empty());
    let after = store.thread_meta("book").unwrap().unwrap();
    assert_eq!(after.cwd, original.cwd);
    assert_eq!(after.harness_session_id, original.harness_session_id);
    assert_eq!(after.needs_handoff, original.needs_handoff);
    assert!(summary_of(&store, "book").project.is_none());
    store.close().unwrap();
    fs::remove_dir_all(home).unwrap();
}

#[test]
fn promoting_a_current_subfolder_replaces_only_that_threads_inferred_owner() {
    let store = store_in_temp("project-current");
    let home = store.path().parent().unwrap().to_owned();
    let book = home.join("Book");
    let pages = book.join("Pages");
    let chapter = pages.join("One");
    fs::create_dir_all(&chapter).unwrap();
    let outer = store.open_project(&folder(&book), None).unwrap();
    for (id, path) in [("pages", &pages), ("chapter", &chapter), ("other", &chapter)] {
        store
            .create_discovered_thread(id, id, path.to_str().unwrap(), None, None, id, STARTING_MODE, 1, 1)
            .unwrap();
    }
    index(&store, &home);
    assert_eq!(summary_of(&store, "pages").project, Some(outer.clone()));
    for (id, path) in [("pages", &pages), ("chapter", &chapter)] {
        let destination = ProjectTarget::Exact(path.to_str().unwrap().into())
            .prepare(&home, &[], ProjectMaker::Person, &store.copies_directory().unwrap())
            .unwrap();
        store.move_thread_to_project(id, &destination, false, None, 3).unwrap();
        index(&store, &home);
        let row = summary_of(&store, id);
        let project = store
            .projects()
            .unwrap()
            .into_iter()
            .find(|p| p.primary == path.to_str().unwrap())
            .unwrap();
        assert_eq!(row.project, Some(project.id));
        assert!(row.project_choices.is_empty());
        assert!(summary_of(&store, "other").project_choices.contains(&outer));
    }
    assert_eq!(summary_of(&store, "other").project_choices.len(), 3);
    store.close().unwrap();
    fs::remove_dir_all(home).unwrap();
}

#[test]
fn the_home_folder_and_its_alias_stay_outside_projects_and_invalid_names_create_nothing() {
    let store = store_in_temp("project-home");
    let home = store.path().parent().unwrap().to_owned();
    std::os::unix::fs::symlink(&home, home.join("link")).unwrap();
    for path in ["~", "~/link"] {
        let job = FolderJob::Open {
            expected_identity: None,
            path: path.into(),
            reserved: Vec::new(),
            project: None,
        };
        assert!(job.run(&home).is_err());
    }
    let job = FolderJob::Create {
        copies: store.copies_directory().unwrap(),
        path: format!("~/Projects/{}", "a".repeat(256)),
        reserved: vec![],
    };
    assert!(job.run(&home).is_err());
    assert!(!home.join("Projects").exists());
    store.close().unwrap();
    fs::remove_dir_all(home).unwrap();
}

#[test]
fn a_person_can_still_choose_a_verified_enclosing_project_after_a_nested_folder_is_replaced() {
    let store = store_in_temp("project-narrow");
    let home = store.path().parent().unwrap().to_owned();
    let book = home.join("Book");
    let pages = book.join("Pages");
    fs::create_dir_all(&pages).unwrap();
    let outer = store.open_project(&folder(&book), None).unwrap();
    let inner = store.open_project(&folder(&pages), None).unwrap();
    let cwd = pages.to_str().unwrap();
    store
        .create_discovered_thread("work", "Work", cwd, None, None, "work", STARTING_MODE, 1, 1)
        .unwrap();
    index(&store, &home);
    assert_eq!(summary_of(&store, "work").project_choices.len(), 2);
    fs::rename(&pages, home.join("Old")).unwrap();
    fs::create_dir(&pages).unwrap();
    let current = Folder::ancestors(cwd);
    assert!(store.choose_project("work", cwd, &current, Some(&inner)).is_err());
    assert!(summary_of(&store, "work").project.is_none());
    store.choose_project("work", cwd, &current, Some(&outer)).unwrap();
    assert_eq!(summary_of(&store, "work").project.as_deref(), Some(outer.as_str()));
    store.close().unwrap();
    fs::remove_dir_all(home).unwrap();
}

#[test]
fn only_the_last_missing_folder_hides_a_project_and_late_checks_cannot_restore_a_removed_one() {
    let store = store_in_temp("project-availability");
    let home = store.path().parent().unwrap().to_owned();
    let book = home.join("Book");
    let art = home.join("Art");
    fs::create_dir(&book).unwrap();
    fs::create_dir(&art).unwrap();
    let id = store.open_project(&folder(&book), None).unwrap();
    let check = || {
        let job = FolderJob::availability(store.project_paths().unwrap());
        let CheckedFolders::Availability(changes) = job.run(&home).unwrap() else {
            panic!()
        };
        changes
    };
    fs::rename(&book, home.join("Away")).unwrap();
    let stale = check();
    store.open_project(&folder(&art), Some(&id)).unwrap();
    assert!(!store.update_missing_projects(stale).unwrap());
    assert!(!store.update_missing_projects(check()).unwrap());
    assert!(check().is_empty());
    let original = store.projects().unwrap();
    assert_eq!(original.len(), 1);
    fs::remove_dir(&art).unwrap();
    assert!(store.update_missing_projects(check()).unwrap());
    assert!(store.projects().unwrap().is_empty());
    assert_eq!(store.hidden_projects().unwrap(), original);
    fs::create_dir(&book).unwrap();
    assert!(check().is_empty());
    fs::remove_dir(&book).unwrap();
    fs::rename(home.join("Away"), &book).unwrap();
    let stale = check();
    assert_eq!(stale.len(), 1);
    store.remove_project(&id).unwrap();
    assert!(!store.update_missing_projects(stale).unwrap());
    assert!(store.projects().unwrap().is_empty());
    assert_eq!(store.hidden_projects().unwrap(), original);
    assert_eq!(store.open_project(&folder(&book), None).unwrap(), id);
    assert_eq!(store.projects().unwrap(), original);
    store.close().unwrap();
    fs::remove_dir_all(home).unwrap();
}

#[test]
fn a_returning_folder_retries_membership_even_if_another_folder_returned_first() {
    let store = store_in_temp("returning-project");
    let home = store.path().parent().unwrap().to_owned();
    let book = home.join("Book");
    let other = home.join("Other");
    let away = home.join("Away");
    fs::create_dir(&book).unwrap();
    fs::create_dir(&other).unwrap();
    let id = store.open_project(&folder(&book), None).unwrap();
    let art = home.join("Art");
    fs::create_dir(&art).unwrap();
    store.open_project(&folder(&art), Some(&id)).unwrap();
    let cwd = book.to_str().unwrap();
    store
        .create_discovered_thread("work", "Work", cwd, None, None, "work", STARTING_MODE, 1, 1)
        .unwrap();
    index(&store, &home);
    assert_eq!(store.stored_project("work", cwd).unwrap().unwrap().0, id);
    let refresh = || {
        let job = FolderJob::availability(store.project_paths().unwrap());
        let CheckedFolders::Availability(changes) = job.run(&home).unwrap() else {
            panic!()
        };
        assert!(store.update_missing_projects(changes).unwrap());
    };
    fs::rename(&art, home.join("AwayArt")).unwrap();
    fs::rename(&book, &away).unwrap();
    refresh();
    store.open_project(&folder(&other), None).unwrap();
    index(&store, &home);
    assert!(store.stored_project("work", cwd).unwrap().is_none());
    fs::rename(home.join("AwayArt"), &art).unwrap();
    refresh();
    index(&store, &home);
    assert!(store.stored_project("work", cwd).unwrap().is_none());
    fs::rename(&away, &book).unwrap();
    refresh();
    index(&store, &home);
    assert_eq!(store.stored_project("work", cwd).unwrap().unwrap().0, id);
    store.close().unwrap();
    fs::remove_dir_all(home).unwrap();
}

#[test]
fn reopening_a_removed_primary_folder_shared_with_another_project_restores_only_its_owner() {
    let store = store_in_temp("restore-shared");
    let home = store.path().parent().unwrap().to_owned();
    let book = home.join("Book");
    let other = home.join("Other");
    fs::create_dir(&book).unwrap();
    fs::create_dir(&other).unwrap();
    let a = store.open_project(&folder(&book), None).unwrap();
    let b = store.open_project(&folder(&other), None).unwrap();
    store.open_project(&folder(&book), Some(&b)).unwrap();
    store.remove_project(&a).unwrap();
    let path = book.to_str();
    assert!(store.launch_project(None, path).is_err());
    assert_eq!(store.launch_project(Some(&b), path).unwrap().id, b);
    assert!(store.launch_project(Some(&a), path).is_err());
    store.remove_project(&b).unwrap();
    assert!(store.launch_project(Some(&a), None).is_err());
    assert_eq!(store.open_project(&folder(&book), None).unwrap(), a);
    let visible = store.projects().unwrap();
    assert_eq!(visible.len(), 1);
    assert_eq!(visible[0].id, a);
    store.close().unwrap();
    fs::remove_dir_all(home).unwrap();
}

#[test]
fn removed_projects_reject_new_members_stale_choices_and_additional_folders() {
    let store = store_in_temp("hidden-members");
    let home = store.path().parent().unwrap().to_owned();
    let book = home.join("Book");
    let art = home.join("Art");
    let shared = home.join("Shared");
    for path in [&book, &art, &shared] {
        fs::create_dir(path).unwrap();
    }
    let id = store.open_project(&folder(&book), None).unwrap();
    let other = store.open_project(&folder(&art), None).unwrap();
    store.open_project(&folder(&shared), Some(&id)).unwrap();
    store.open_project(&folder(&shared), Some(&other)).unwrap();
    let cwd = shared.to_str().unwrap();
    store
        .create_discovered_thread("choice", "Choice", cwd, None, None, "choice", STARTING_MODE, 1, 1)
        .unwrap();
    index(&store, &home);
    assert_eq!(summary_of(&store, "choice").project_choices.len(), 2);
    let original = book.to_str().unwrap();
    store
        .create_discovered_thread("old", "Old", original, None, None, "old", STARTING_MODE, 1, 1)
        .unwrap();
    index(&store, &home);
    assert_eq!(summary_of(&store, "old").project.as_ref(), Some(&id));
    store.remove_project(&id).unwrap();
    let extra = home.join("Extra");
    fs::create_dir(&extra).unwrap();
    store.open_project(&folder(&extra), None).unwrap();
    let folders = Folder::ancestors(book.to_str().unwrap());
    assert!(
        matches!(store.project_for_new_thread(None, None, &folders).unwrap(), ThreadProject::Matched(ids) if ids.is_empty())
    );
    assert!(
        store
            .choose_project("choice", cwd, &Folder::ancestors(cwd), Some(&id))
            .is_err()
    );
    store
        .create_discovered_thread(
            "later",
            "Later",
            book.to_str().unwrap(),
            None,
            None,
            "later",
            STARTING_MODE,
            2,
            2,
        )
        .unwrap();
    index(&store, &home);
    assert!(summary_of(&store, "later").project.is_none());
    assert_eq!(
        store.verified_project("old", original, &folders).unwrap().as_ref(),
        Some(&id)
    );
    assert!(!store.outside_projects(&folders).unwrap());
    assert!(store.open_project(&folder(&art), Some(&id)).is_err());
    assert_eq!(store.hidden_projects().unwrap()[0].folders.len(), 1);
    store.close().unwrap();
    fs::remove_dir_all(home).unwrap();
}

#[test]
fn an_ancestor_symlink_cannot_restore_a_missing_project() {
    use std::os::unix::fs::symlink;
    let store = store_in_temp("redirected-parent");
    let home = store.path().parent().unwrap().to_owned();
    let parent = home.join("Work");
    let book = parent.join("Book");
    let away = home.join("Away");
    fs::create_dir_all(&book).unwrap();
    store.open_project(&folder(&book), None).unwrap();
    let scan = || {
        let job = FolderJob::availability(store.project_paths().unwrap());
        let CheckedFolders::Availability(changes) = job.run(&home).unwrap() else {
            panic!()
        };
        store.update_missing_projects(changes).unwrap()
    };
    fs::rename(&parent, &away).unwrap();
    assert!(scan());
    symlink(&away, &parent).unwrap();
    assert!(!scan());
    assert!(store.projects().unwrap().is_empty());
    fs::remove_file(&parent).unwrap();
    fs::rename(&away, &parent).unwrap();
    assert!(scan());
    assert_eq!(store.projects().unwrap().len(), 1);
    store.close().unwrap();
    fs::remove_dir_all(home).unwrap();
}

fn location(path: &str, identity: &str, device: Option<u64>) -> Folder {
    Folder {
        path: path.into(),
        identity: identity.into(),
        device,
    }
}

fn earlier_digest(folder: &Folder) -> Vec<u8> {
    let saved = Vec::from(FolderFingerprint::checked(std::slice::from_ref(folder)).saved());
    saved[1..].to_vec()
}

#[test]
fn a_move_made_before_an_update_returns_only_to_the_original_previous_folder() {
    let disk = "2050:5:9";
    let drive = "41:5:9";
    let named = "fs-00000000000000a1:5:9";
    for (number, (saved, identity, device, returns)) in [
        (disk, disk, 2050, true),
        (disk, "2050:5:10", 2050, false),
        (disk, "2050:6:9", 2050, false),
        (drive, named, 41, true),
        (drive, "fs-00000000000000a1:5:10", 41, false),
        (drive, named, 42, false),
    ]
    .into_iter()
    .enumerate()
    {
        let store = store_in_temp(&format!("earlier-move-{number}"));
        let path = store.path().to_owned();
        begin_thread(&store, "moved", "Moved");
        let book = location("/work/Book", "2050:7:9", Some(2050));
        let project = store.open_project(&book, None).unwrap();
        store
            .conn
            .execute(
                "UPDATE threads SET cwd=?1,project_id=?2,project_state='chosen',
                 moved_from_cwd='/work/Old',moved_from_folder=?3 WHERE id='moved'",
                params![book.path, project, earlier_digest(&location("/work/Old", saved, None))],
            )
            .unwrap();
        store
            .conn
            .execute("UPDATE meta SET value='55' WHERE key='schema_version'", [])
            .unwrap();
        store.close().unwrap();
        let store = Store::open(&path, 2).unwrap();
        let request: MoveToProject = serde_json::from_value(serde_json::json!({
            "thread":"moved","turns":1,
            "from":{"project":project,"cwd":book.path,"folder_identity":book.identity},
            "to":{"project":null,"cwd":"/work/Old"},
        }))
        .unwrap();
        let checked = CheckedMove {
            folders: vec![location("/work/Old", identity, Some(device))],
            origin: None,
        };
        let moved = store.move_to_project(&request, &checked, None, None, 3);
        match moved {
            Ok(_) => assert!(returns, "{saved} {identity}"),
            Err(error) => {
                assert!(!returns, "{saved} {identity}: {error:?}");
                assert!(error.message().contains("previous folder changed"), "{error:?}");
            }
        }
        store.close().unwrap();
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }
}

#[test]
fn a_snapshot_of_a_removed_projects_folder_opens_only_while_that_folder_is_still_in_place() {
    let mounted = Path::new("/dev/shm").join(format!("crowbar-removed-{}", std::process::id()));
    let book = mounted.join("Book");
    fs::create_dir_all(&book).unwrap();
    let current = folder(&book);
    let part = crowbar_protocol::lever::folder_part(&current.identity);
    let earlier = format!("240:{part}");
    let snapshot = location(
        mounted.join("Snapshot").to_str().unwrap(),
        &format!("fs-0000000000000001:{part}"),
        None,
    );
    let store = store_in_temp("removed-identity");
    let home = store.path().parent().unwrap().to_owned();
    let id = store
        .open_project(&location(&current.path, &earlier, None), None)
        .unwrap();
    store.remove_project(&id).unwrap();
    let open = || {
        let saved = store.reserved_project_folders().unwrap();
        store.refresh_folders(&snapshot.refreshed_lookalikes(&saved)).unwrap();
        let opened = store.open_project(&snapshot, None);
        let hidden = store.hidden_projects().unwrap().remove(0);
        (opened, hidden.folder_identities[&current.path].0.clone())
    };
    let away = mounted.join("Away");
    fs::rename(&book, &away).unwrap();
    let (refused, identity) = open();
    assert!(refused.is_err());
    assert_eq!(identity, earlier);
    std::os::unix::fs::symlink(&away, &book).unwrap();
    assert!(open().0.is_err());
    fs::remove_file(&book).unwrap();
    fs::create_dir(&book).unwrap();
    assert!(open().0.is_err());
    fs::remove_dir(&book).unwrap();
    fs::rename(&away, &book).unwrap();
    let (opened, identity) = open();
    assert_eq!(identity, current.identity);
    let opened = opened.unwrap();
    assert_ne!(opened, id);
    let listed = store.projects().unwrap();
    assert_eq!(listed.iter().map(|p| &p.id).collect::<Vec<_>>(), [&opened]);
    store.close().unwrap();
    fs::remove_dir_all(home).unwrap();
    fs::remove_dir_all(mounted).unwrap();
}

#[test]
fn the_folder_scan_never_waits_on_a_removed_project() {
    let store = store_in_temp("removed-scan");
    let home = store.path().parent().unwrap().to_owned();
    let open = |number: u32| {
        let folder = location(&format!("/share/{number}"), &format!("41:{number}:9"), None);
        store.open_project(&folder, None).unwrap()
    };
    for number in 1..4 {
        store.remove_project(&open(number)).unwrap();
    }
    let listed = open(4);
    assert_eq!(store.project_paths().unwrap().into_keys().collect::<Vec<_>>(), [listed]);
    store.close().unwrap();
    fs::remove_dir_all(home).unwrap();
}

#[test]
fn an_update_keeps_the_folder_checks_saved_with_queued_messages() {
    let store = store_in_temp("earlier-queue");
    let path = store.path().to_owned();
    let folder = location("/work/Book", "2050:5:9", Some(2050));
    let checked = serde_json::to_string(&earlier_digest(&folder)).unwrap();
    store
        .conn
        .execute_batch(&format!(
            "INSERT INTO meta(key,value) VALUES ('queued_folder:checked','{checked}'),('queued_folder:unchecked','null');
             UPDATE meta SET value='55' WHERE key='schema_version';"
        ))
        .unwrap();
    store.close().unwrap();
    let store = Store::open(&path, 2).unwrap();
    let Some(crate::store::QueuedFolder::Checked(saved)) = store.queued_folder("checked").unwrap() else {
        panic!("the queued message lost its folder check");
    };
    let matches = |identity| {
        let now = location("/work/Book", identity, Some(2050));
        saved.matches(&FolderFingerprint::checked(&[now]))
    };
    assert!(matches("2050:5:9"));
    assert!(!matches("2050:5:10"));
    assert!(store.queued_folder("unchecked").unwrap() == Some(crate::store::QueuedFolder::Unchecked));
    store.close().unwrap();
    fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[test]
fn a_restored_folder_is_not_missing_when_the_project_already_lists_its_current_identity() {
    let store = store_in_temp("restored-twice");
    let path = store.path().to_owned();
    let named = "fs-00000000000000a1:5:9";
    let book = location("/work/Book", "41:5:9", None);
    let project = store.open_project(&book, None).unwrap();
    store
        .conn
        .execute(
            "INSERT INTO project_folders(project,path,identity,main) VALUES (?1,'/work/Other',?2,0)",
            [&project, named],
        )
        .unwrap();
    store
        .conn
        .execute("UPDATE project_folders SET missing=1 WHERE path=?1", [&book.path])
        .unwrap();
    let request: RecoverProjectFolder = serde_json::from_value(serde_json::json!({
        "project":project,"path":book.path,"identity":book.identity,"action":{"kind":"try-again"},
    }))
    .unwrap();
    let recovered = RecoveredFolder {
        folder: location(&book.path, named, Some(42)),
        refreshed: Vec::new(),
        enclosing: Vec::new(),
        working: BTreeMap::new(),
    };
    store.recover_project_folder(&request, &recovered, &[], 2).unwrap();
    let missing: bool = store
        .conn
        .query_row(
            "SELECT missing FROM project_folders WHERE path=?1",
            [&book.path],
            |row| row.get(0),
        )
        .unwrap();
    assert!(!missing);
    store.close().unwrap();
    fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[test]
fn locating_a_moved_folder_keeps_the_actions_that_run_in_it() {
    let store = store_in_temp("moved-actions");
    let path = store.path().to_owned();
    let project = store
        .open_project(&location("/work/Book", "41:5:9", None), None)
        .unwrap();
    let scripts = serde_json::json!([
        {"id":"scale","name":"Scale maps","command":"make maps","folder":"/work/art"},
        {"id":"check","name":"Check maps","command":"make check","folder":"/work/art"},
        {"id":"pdf","name":"Build PDF","command":"make pdf","folder":"/work/Book"},
        {"id":"tests","name":"Run tests","command":"make tests"},
    ]);
    store
        .conn
        .execute(
            "INSERT INTO project_folders(project,path,identity,main) VALUES (?1,'/work/art','41:5:10',0)",
            [&project],
        )
        .unwrap();
    store
        .conn
        .execute(
            "UPDATE projects SET scripts=?2 WHERE id=?1",
            [&project, &scripts.to_string()],
        )
        .unwrap();
    let before = store.action_project(&project).unwrap();
    let request: RecoverProjectFolder = serde_json::from_value(serde_json::json!({
        "project":project,"path":"/work/art","identity":"41:5:10",
        "action":{"kind":"locate","path":"/work/pictures"},
    }))
    .unwrap();
    let recovered = RecoveredFolder {
        folder: location("/work/pictures", "41:5:10", None),
        refreshed: Vec::new(),
        enclosing: Vec::new(),
        working: BTreeMap::new(),
    };
    store.recover_project_folder(&request, &recovered, &[], 2).unwrap();
    let after = store.action_project(&project).unwrap();
    let folders: Vec<_> = after.scripts.iter().map(|script| script.folder.as_deref()).collect();
    assert_eq!(
        folders,
        [Some("/work/pictures"), Some("/work/pictures"), Some("/work/Book"), None]
    );
    assert!(after.scripts.iter().all(|script| after.root(script).is_ok()));
    assert_ne!(before.revision().unwrap(), after.revision().unwrap());
    store.close().unwrap();
    fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[test]
fn a_branch_is_reserved_once_while_its_source_folder_takes_its_current_identity() {
    let store = store_in_temp("branch-reserved");
    let path = store.path().to_owned();
    let project = store
        .open_project(&location("/work/Book", "41:5:9", None), None)
        .unwrap();
    let copy = |key: &str, identity: &str| {
        let copy: ProjectCopy = serde_json::from_value(serde_json::json!({
            "id":format!("copy-{key}"),"project":project,"key":key,"start":"current",
            "source":{"path":"/work/Book","identity":identity},
            "working":{"path":format!("/copies/{key}"),"identity":format!("1:2:{key}")},
            "git":{"branch":"edition","revision":"a1"},
            "created_at":4,"files":0,"bytes":0,"exclusions":[],
        }))
        .unwrap();
        let request = CreateProjectCopy {
            project: project.clone(),
            key: key.into(),
            folder: None,
            start: copy.start.clone(),
            branch: Some("edition".into()),
            exclude: Vec::new(),
        };
        store.save_copy(&request, &copy)
    };
    copy("3", "41:5:9").unwrap();
    store
        .conn
        .execute("UPDATE project_folders SET identity='fs-00000000000000a1:5:9'", [])
        .unwrap();
    let refused = copy("4", "fs-00000000000000a1:5:9").unwrap_err();
    assert!(refused.message().contains("already uses this branch"), "{refused:?}");
    store.close().unwrap();
    fs::remove_dir_all(path.parent().unwrap()).unwrap();
}
