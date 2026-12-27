mod recreated;

use super::*;
use crate::project::entries::group_fixture;

fn deletion() -> (Kit, String) {
    let kit = Kit::new(&[("docs/page", b"original")], 1);
    fs::set_permissions(kit.root.join("docs"), fs::Permissions::from_mode(0o750)).unwrap();
    fs::set_permissions(kit.root.join("docs/page"), fs::Permissions::from_mode(0o640)).unwrap();
    fs::remove_file(kit.copy(0).join("docs/page")).unwrap();
    let receipt = applied(&kit, kit.all());
    assert_eq!(receipt.written, ["docs/page"]);
    assert!(!kit.root.join("docs/page").exists());
    (kit, receipt.point)
}

fn recover_deleted(recreated: bool) {
    let (mut kit, point) = deletion();
    let docs = kit.root.join("docs");
    let original = fs::File::open(&docs).unwrap();
    fs::remove_dir(&docs).unwrap();
    let replacement = recreated.then(|| {
        fs::create_dir(&docs).unwrap();
        fs::set_permissions(&docs, fs::Permissions::from_mode(0o700)).unwrap();
        DirectoryIdentity::at(&docs).unwrap()
    });
    kit.restart();
    let action = recovery(&kit, &point);
    assert_eq!(docs.exists(), recreated);
    assert!(!docs.join("page").exists());
    let View::Receipt(saved) = kit.run(action) else {
        panic!()
    };
    assert_eq!(saved.state, IntegrationState::Recovered);
    assert_eq!(saved.restored, ["docs/page"]);
    assert_eq!(fs::read(docs.join("page")).unwrap(), b"original");
    let folder = fs::metadata(&docs).unwrap();
    let page = fs::metadata(docs.join("page")).unwrap();
    assert_eq!(page.mode() & 0o777, 0o640);
    assert_eq!(page.gid(), original.metadata().unwrap().gid());
    assert_eq!(folder.gid(), original.metadata().unwrap().gid());
    assert_eq!(folder.mode() & 0o7777, if recreated { 0o700 } else { 0o750 });
    if let Some(id) = replacement {
        assert_eq!(DirectoryIdentity::at(&docs).unwrap(), id);
    }
    kit.restart();
    assert_eq!(kit.review(&point).0.state, IntegrationState::Recovered);
}

#[test]
fn a_deleted_file_recovers_with_the_removed_folder_and_its_access() {
    recover_deleted(false);
}

#[test]
fn older_completed_deletions_without_folder_permissions_recreate_only_private_folders() {
    for has_step in [true, false] {
        let (mut kit, point) = deletion();
        let docs = kit.root.join("docs");
        fs::remove_dir(&docs).unwrap();
        let book = kit.keeper.open().unwrap();
        book.conn.execute("DELETE FROM restore_access", []).unwrap();
        if !has_step {
            book.conn.execute("DELETE FROM restore_steps", []).unwrap();
            book.conn
                .execute(
                    "UPDATE files SET temporary='old-name' WHERE point=?1 AND after",
                    [format!("apply-{point}")],
                )
                .unwrap();
        }
        drop(book);
        kit.restart();
        assert_eq!(kit.recover(&point).state, IntegrationState::Recovered);
        assert_eq!(fs::read(docs.join("page")).unwrap(), b"original");
        assert_eq!(fs::metadata(&docs).unwrap().mode() & 0o777, 0o700);
        assert_eq!(fs::metadata(docs.join("page")).unwrap().mode() & 0o777, 0o640);
    }
}

#[test]
fn a_deleted_file_recovers_in_a_recreated_empty_folder_without_changing_its_access() {
    recover_deleted(true);
}

fn missing_ancestors() -> (Kit, String) {
    let kit = Kit::new(&[("docs/part/a", b"one"), ("docs/part/b", b"two")], 1);
    let docs = kit.root.join("docs");
    let part = docs.join("part");
    fs::set_permissions(&docs, fs::Permissions::from_mode(0o710)).unwrap();
    fs::set_permissions(&part, fs::Permissions::from_mode(0o750)).unwrap();
    fs::remove_dir_all(kit.copy(0).join("docs")).unwrap();
    let point = applied(&kit, kit.all()).point;
    fs::remove_dir(&part).unwrap();
    fs::remove_dir(&docs).unwrap();
    (kit, point)
}

#[test]
fn shared_missing_ancestors_are_made_once_with_their_own_permissions() {
    let (mut kit, point) = missing_ancestors();
    let docs = kit.root.join("docs");
    let part = docs.join("part");
    kit.restart();
    let saved = kit.recover(&point);
    assert_eq!(saved.state, IntegrationState::Recovered);
    assert_eq!(saved.restored, ["docs/part/a", "docs/part/b"]);
    assert_eq!(fs::read(part.join("a")).unwrap(), b"one");
    assert_eq!(fs::read(part.join("b")).unwrap(), b"two");
    assert_eq!(fs::metadata(&docs).unwrap().mode() & 0o7777, 0o710);
    assert_eq!(fs::metadata(&part).unwrap().mode() & 0o7777, 0o750);
}

#[test]
fn a_stopped_recovery_can_finish_in_the_folders_it_created_without_replaying_a_write() {
    use crate::project::recovery::tests::staging::{self, Stop};
    for stopped in [false, true] {
        let (mut kit, point) = missing_ancestors();
        let docs = kit.root.join("docs");
        let part = docs.join("part");
        let job = kit.job(recovery(&kit, &point));
        if stopped {
            staging::interrupt(Stop::Written);
            let interrupted = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
                let _ = job.run(|| true);
            }));
            assert!(interrupted.is_err());
        } else {
            let mut calls = 0;
            let View::Receipt(saved) = job
                .run(|| {
                    calls += 1;
                    calls < 3
                })
                .unwrap()
            else {
                panic!()
            };
            assert_eq!(saved.state, IntegrationState::Interrupted);
        }
        kit.restart();
        let (saved, preview, _) = kit.review(&point);
        assert_eq!(saved.restored, ["docs/part/a"]);
        assert_eq!(fs::metadata(&docs).unwrap().mode() & 0o7777, 0o710);
        assert_eq!(fs::metadata(&part).unwrap().mode() & 0o7777, 0o750);
        assert!(preview.digest.is_some(), "{preview:?}");
        assert_eq!(preview.files.len(), 1);
        assert_eq!(preview.files[0].path, "docs/part/b");
        fs::write(part.join("a"), "later").unwrap();
        assert_eq!(kit.recover(&point).state, IntegrationState::Recovered);
        assert_eq!(fs::read(part.join("a")).unwrap(), b"later");
        assert_eq!(fs::read(part.join("b")).unwrap(), b"two");
    }
}

#[test]
fn a_folder_moved_after_the_first_swap_stays_private_and_keeps_the_completed_write() {
    let (kit, point) = missing_ancestors();
    let docs = kit.root.join("docs");
    let away = kit.state.join("away");
    let mut calls = 0;
    let View::Receipt(saved) = kit
        .job(recovery(&kit, &point))
        .run(|| {
            calls += 1;
            if calls == 3 {
                fs::rename(&docs, &away).unwrap();
                fs::create_dir_all(docs.join("part")).unwrap();
                fs::write(docs.join("part/b"), "mine").unwrap();
            }
            true
        })
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(saved.state, IntegrationState::Interrupted);
    assert_eq!(saved.restored, ["docs/part/a"]);
    assert_eq!(fs::read(away.join("part/a")).unwrap(), b"one");
    assert_eq!(fs::metadata(&away).unwrap().mode() & 0o7777, 0o700);
    assert_eq!(fs::metadata(away.join("part")).unwrap().mode() & 0o7777, 0o700);
    assert_eq!(fs::read(docs.join("part/b")).unwrap(), b"mine");
    assert!(!away.join("part/b").exists());
    assert!(!docs.join("part/a").exists());
}

#[test]
fn a_removed_addition_and_its_parent_are_already_absent() {
    let mut kit = Kit::new(&[("src", b"first")], 1);
    kit.edit(0, "new/page", "proposal");
    let point = applied(&kit, kit.all()).point;
    fs::remove_file(kit.root.join("new/page")).unwrap();
    fs::remove_dir(kit.root.join("new")).unwrap();
    kit.restart();
    let (saved, preview, current) = kit.review(&point);
    assert_eq!(saved.state, IntegrationState::Applied);
    assert!(saved.left.is_empty());
    assert!(!current);
    assert!(preview.digest.is_none());
    assert_eq!(preview.files.len(), 1);
    assert!(preview.files[0].unchanged);
    assert!(preview.files[0].conflict.is_none());
    assert!(!kit.root.join("new").exists());
}

#[test]
fn a_late_parent_or_file_creation_cannot_use_a_preview_of_a_missing_folder() {
    for at in [0, 1, 2] {
        let (kit, point) = deletion();
        let docs = kit.root.join("docs");
        fs::remove_dir(&docs).unwrap();
        let action = recovery(&kit, &point);
        if at == 0 {
            fs::create_dir(&docs).unwrap();
        }
        let mut calls = 0;
        let result = kit.job(action).run(|| {
            calls += 1;
            if at == calls {
                if at == 1 {
                    fs::create_dir(&docs).unwrap();
                } else {
                    fs::write(docs.join("page"), "mine").unwrap();
                }
                fs::set_permissions(&docs, fs::Permissions::from_mode(0o700)).unwrap();
            }
            true
        });
        assert!(calls >= at);
        assert!(result.is_err());
        if at == 2 {
            assert_eq!(fs::read(docs.join("page")).unwrap(), b"mine");
            assert_eq!(fs::metadata(&docs).unwrap().mode() & 0o7777, 0o700);
        } else {
            assert!(!docs.join("page").exists());
            assert_eq!(kit.recover(&point).state, IntegrationState::Recovered);
        }
    }
}

#[test]
fn moving_a_newly_staged_folder_never_publishes_or_opens_it_up_elsewhere() {
    let (kit, point) = deletion();
    let docs = kit.root.join("docs");
    let moved = kit.state.join("moved");
    fs::remove_dir(&docs).unwrap();
    let action = recovery(&kit, &point);
    let mut calls = 0;
    let result = kit.job(action).run(|| {
        calls += 1;
        if calls == 2 {
            fs::rename(&docs, &moved).unwrap();
            fs::create_dir(&docs).unwrap();
            fs::set_permissions(&docs, fs::Permissions::from_mode(0o711)).unwrap();
        }
        true
    });
    assert!(calls >= 2);
    assert!(result.is_err());
    assert_eq!(fs::read_dir(&moved).unwrap().count(), 0);
    assert_eq!(fs::read_dir(&docs).unwrap().count(), 0);
    assert_eq!(fs::metadata(&moved).unwrap().mode() & 0o7777, 0o700);
    assert_eq!(fs::metadata(&docs).unwrap().mode() & 0o7777, 0o711);
    assert_eq!(kit.recover(&point).state, IntegrationState::Recovered);
}

#[test]
fn a_deletion_cannot_restore_into_a_link_nested_project_or_unrelated_replacement() {
    let (mut kit, point) = deletion();
    let docs = kit.root.join("docs");
    let aside = kit.state.join("away");
    fs::rename(&docs, &aside).unwrap();
    symlink(&aside, &docs).unwrap();
    assert!(kit.review(&point).1.digest.is_none());
    fs::remove_file(&docs).unwrap();
    fs::create_dir(&docs).unwrap();
    kit.plan.registered.push(DirectoryIdentity::at(&docs).unwrap().0);
    assert!(kit.review(&point).1.digest.is_none());
    kit.plan.registered.pop();
    fs::write(docs.join("different"), b"mine").unwrap();
    assert!(kit.review(&point).1.digest.is_none());
    assert_eq!(fs::read(docs.join("different")).unwrap(), b"mine");
    assert!(!docs.join("page").exists());
    assert!(!aside.join("page").exists());
}

#[test]
fn changing_the_recreated_folder_group_after_preview_stops_the_restore() {
    let (kit, point) = deletion();
    let docs = kit.root.join("docs");
    fs::remove_dir(&docs).unwrap();
    fs::create_dir(&docs).unwrap();
    let action = recovery(&kit, &point);
    group_fixture::change(&docs);
    assert!(kit.job(action).run(|| true).is_err());
    assert!(!docs.join("page").exists());
}

#[test]
fn a_stopped_apply_with_a_displaced_original_cannot_restore_in_a_new_empty_folder() {
    use crate::project::recovery::tests::staging::{self, Stop};
    let mut kit = Kit::new(&[("docs/page", b"original")], 1);
    fs::remove_file(kit.copy(0).join("docs/page")).unwrap();
    let job = kit.job(kit.all());
    staging::interrupt(Stop::Written);
    let stopped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let _ = job.run(|| true);
    }));
    assert!(stopped.is_err());
    let docs = kit.root.join("docs");
    let aside = kit.state.join("away");
    fs::rename(&docs, &aside).unwrap();
    fs::create_dir(&docs).unwrap();
    kit.restart();
    let View::History { receipts, .. } = kit.run(Act::History { before: None }) else {
        panic!()
    };
    let (saved, preview, current) = kit.review(&receipts[0].point);
    assert_eq!(saved.state, IntegrationState::Interrupted);
    assert!(saved.left.iter().any(|file| file == "docs/page"));
    assert!(!current);
    assert!(preview.digest.is_none());
    assert_eq!(fs::read_dir(&docs).unwrap().count(), 0);
    let displaced = fs::read_dir(&aside).unwrap().next().unwrap().unwrap().path();
    assert_eq!(fs::read(displaced).unwrap(), b"original");
}
