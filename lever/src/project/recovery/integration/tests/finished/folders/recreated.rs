use super::*;
use crate::project::recovery::tests::staging::{self, Stop};

fn interrupt(kit: &Kit, point: &str, at: Stop) {
    let job = kit.job(recovery(kit, point));
    staging::interrupt(at);
    let stopped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let mut calls = 0;
        let _ = job.run(|| {
            calls += 1;
            if calls == 2 {
                staging::reached(Stop::Staged);
            }
            true
        });
    }));
    staging::next_write(None);
    assert!(stopped.is_err());
}

fn retry_nested(at: Stop) {
    let (mut kit, point) = missing_ancestors();
    let docs = kit.root.join("docs");
    let part = docs.join("part");
    interrupt(&kit, &point, at);
    assert_eq!(fs::metadata(&part).unwrap().mode() & 0o7777, 0o700);
    if at == Stop::Created {
        for entry in fs::read_dir(&part).unwrap() {
            fs::rename(entry.unwrap().path(), kit.state.join("unconfirmed")).unwrap();
        }
    } else {
        assert_eq!(fs::read_dir(&part).unwrap().count(), 2);
    }
    kit.restart();
    let (saved, preview, _) = kit.review(&point);
    assert!(saved.restored.is_empty());
    assert!(preview.digest.is_some(), "{preview:?}");
    assert_eq!(kit.recover(&point).state, IntegrationState::Recovered);
    assert_eq!(fs::read(part.join("a")).unwrap(), b"one");
    assert_eq!(fs::read(part.join("b")).unwrap(), b"two");
    assert_eq!(fs::metadata(&docs).unwrap().mode() & 0o7777, 0o710);
    assert_eq!(fs::metadata(&part).unwrap().mode() & 0o7777, 0o750);
}

#[test]
fn a_restart_during_creation_can_retry_both_nested_deletions() {
    retry_nested(Stop::Created);
}

#[test]
fn a_restart_after_staging_can_retry_both_nested_deletions() {
    retry_nested(Stop::Staged);
}

#[test]
fn a_retry_after_staging_still_restores_the_saved_parent_permissions() {
    let (mut kit, point) = deletion();
    let docs = kit.root.join("docs");
    fs::remove_dir(&docs).unwrap();
    interrupt(&kit, &point, Stop::Staged);
    kit.restart();
    assert_eq!(kit.recover(&point).state, IntegrationState::Recovered);
    assert_eq!(fs::metadata(&docs).unwrap().mode() & 0o7777, 0o750);
}

#[test]
fn a_restart_after_one_write_restores_access_to_the_shared_and_unwritten_folders() {
    let mut kit = Kit::new(&[("docs/a", b"one"), ("docs/part/b", b"two")], 1);
    let docs = kit.root.join("docs");
    let part = docs.join("part");
    fs::set_permissions(&docs, fs::Permissions::from_mode(0o710)).unwrap();
    fs::set_permissions(&part, fs::Permissions::from_mode(0o750)).unwrap();
    fs::remove_dir_all(kit.copy(0).join("docs")).unwrap();
    let point = applied(&kit, kit.all()).point;
    fs::remove_dir(&part).unwrap();
    fs::remove_dir(&docs).unwrap();
    interrupt(&kit, &point, Stop::Written);
    kit.restart();
    assert_eq!(kit.review(&point).0.restored, ["docs/a"]);
    assert_eq!(fs::metadata(&docs).unwrap().mode() & 0o7777, 0o710);
    fs::write(docs.join("a"), "later").unwrap();
    assert_eq!(kit.recover(&point).state, IntegrationState::Recovered);
    assert_eq!(fs::read(docs.join("a")).unwrap(), b"later");
    assert_eq!(fs::read(part.join("b")).unwrap(), b"two");
    assert_eq!(fs::metadata(&part).unwrap().mode() & 0o7777, 0o750);
}

#[test]
fn moving_a_staged_tree_keeps_its_empty_subfolder_in_the_new_location() {
    let (kit, point) = missing_ancestors();
    let docs = kit.root.join("docs");
    let away = kit.state.join("away");
    let mut calls = 0;
    let result = kit.job(recovery(&kit, &point)).run(|| {
        calls += 1;
        if calls == 2 {
            fs::rename(&docs, &away).unwrap();
        }
        true
    });
    assert!(result.is_err());
    assert!(!docs.exists());
    assert_eq!(fs::read_dir(away.join("part")).unwrap().count(), 0);
    assert_eq!(fs::metadata(away.join("part")).unwrap().mode() & 0o7777, 0o700);
}

#[test]
fn cleanup_after_creation_leaves_an_unconfirmed_file_or_an_empty_substitute_alone() {
    for moved in [false, true] {
        let (mut kit, point) = missing_ancestors();
        let part = kit.root.join("docs/part");
        staging::next_write(Some(|_, _| Ok(())));
        interrupt(&kit, &point, Stop::Created);
        let name = fs::read_dir(&part).unwrap().next().unwrap().unwrap().file_name();
        let away = kit.state.join("away");
        if moved {
            fs::rename(&part, &away).unwrap();
            fs::create_dir(&part).unwrap();
            fs::set_permissions(&part, fs::Permissions::from_mode(0o700)).unwrap();
        }
        let file = if moved { &away } else { &part }.join(&name);
        fs::write(&file, "mine").unwrap();
        let id = DirectoryIdentity::at(&part).unwrap();
        kit.restart();
        let (saved, preview, _) = kit.review(&point);
        assert!(preview.digest.is_none());
        assert_eq!(DirectoryIdentity::at(&part).unwrap(), id);
        assert_eq!(fs::read(&file).unwrap(), b"mine");
        if !moved {
            assert!(saved.left.contains(&format!("docs/part/{}", name.to_str().unwrap())));
        }
    }
}

fn siblings() -> (Kit, String) {
    let kit = Kit::new(&[("docs/a", b"one"), ("docs/b", b"two")], 1);
    fs::remove_dir_all(kit.copy(0).join("docs")).unwrap();
    let point = applied(&kit, kit.all()).point;
    let docs = kit.root.join("docs");
    fs::remove_dir(&docs).unwrap();
    fs::create_dir(&docs).unwrap();
    (kit, point)
}

#[test]
fn unrelated_contents_after_staging_hold_a_deletion_until_the_folder_is_empty_again() {
    let (mut kit, point) = deletion();
    let docs = kit.root.join("docs");
    fs::remove_dir(&docs).unwrap();
    fs::create_dir(&docs).unwrap();
    let mut calls = 0;
    let result = kit.job(recovery(&kit, &point)).run(|| {
        calls += 1;
        if calls == 2 {
            fs::write(docs.join("notes"), "mine").unwrap();
        }
        true
    });
    assert_eq!(fs::read(docs.join("notes")).unwrap(), b"mine");
    assert!(!docs.join("page").exists());
    assert!(result.is_err());
    kit.restart();
    assert!(kit.review(&point).1.digest.is_none());
    fs::rename(docs.join("notes"), kit.state.join("notes")).unwrap();
    assert_eq!(kit.recover(&point).state, IntegrationState::Recovered);
}

#[test]
fn only_the_verified_temporary_and_installed_siblings_can_occupy_a_recreated_parent() {
    for late in [false, true] {
        let (mut kit, point) = siblings();
        let docs = kit.root.join("docs");
        let mut calls = 0;
        let View::Receipt(saved) = kit
            .job(recovery(&kit, &point))
            .run(|| {
                calls += 1;
                if late && calls == 3 {
                    fs::write(docs.join("notes"), "mine").unwrap();
                }
                true
            })
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(fs::read(docs.join("a")).unwrap(), b"one");
        if late {
            assert_eq!(saved.state, IntegrationState::Interrupted);
            assert_eq!(saved.restored, ["docs/a"]);
            assert!(!docs.join("b").exists());
            assert_eq!(fs::read(docs.join("notes")).unwrap(), b"mine");
            fs::rename(docs.join("notes"), kit.state.join("notes")).unwrap();
            kit.restart();
            assert_eq!(kit.recover(&point).state, IntegrationState::Recovered);
        } else {
            assert_eq!(saved.state, IntegrationState::Recovered);
        }
        assert_eq!(fs::read(docs.join("b")).unwrap(), b"two");
    }
}

#[test]
fn a_replacement_at_a_siblings_staging_name_blocks_the_first_write_too() {
    let (kit, point) = siblings();
    let docs = kit.root.join("docs");
    let mut calls = 0;
    let mut replaced = PathBuf::new();
    let result = kit.job(recovery(&kit, &point)).run(|| {
        calls += 1;
        if calls == 2 {
            replaced = fs::read_dir(&docs)
                .unwrap()
                .map(|entry| entry.unwrap().path())
                .find(|path| path.to_str().unwrap().ends_with("-1"))
                .unwrap();
            let held = kit.state.join("held");
            fs::rename(&replaced, &held).unwrap();
            fs::copy(held, &replaced).unwrap();
        }
        true
    });
    assert!(!docs.join("a").exists());
    assert!(!docs.join("b").exists());
    assert_eq!(fs::read(&replaced).unwrap(), b"two");
    assert!(result.is_err());
}

#[test]
fn an_older_deletion_below_a_surviving_empty_ancestor_recreates_the_missing_folder_privately() {
    let mut kit = Kit::new(&[("docs/part/page", b"original"), ("docs/part/title", b"heading")], 1);
    let docs = kit.root.join("docs");
    let part = docs.join("part");
    fs::set_permissions(&docs, fs::Permissions::from_mode(0o710)).unwrap();
    fs::remove_dir_all(kit.copy(0).join("docs")).unwrap();
    let point = applied(&kit, kit.all()).point;
    fs::remove_dir(&part).unwrap();
    kit.keeper
        .open()
        .unwrap()
        .conn
        .execute("DELETE FROM restore_access", [])
        .unwrap();
    kit.restart();
    fs::write(docs.join("notes"), "mine").unwrap();
    assert!(kit.review(&point).1.digest.is_none());
    fs::rename(docs.join("notes"), kit.state.join("notes")).unwrap();
    interrupt(&kit, &point, Stop::Written);
    kit.restart();
    assert_eq!(kit.review(&point).0.restored, ["docs/part/page"]);
    assert_eq!(kit.recover(&point).state, IntegrationState::Recovered);
    assert_eq!(fs::read(part.join("page")).unwrap(), b"original");
    assert_eq!(fs::read(part.join("title")).unwrap(), b"heading");
    assert_eq!(fs::metadata(&docs).unwrap().mode() & 0o7777, 0o710);
    assert_eq!(fs::metadata(&part).unwrap().mode() & 0o7777, 0o700);
}

fn separate_folders() -> (Kit, String) {
    let kit = Kit::new(&[("docs/a", b"one"), ("other/b", b"two")], 1);
    for path in ["docs", "other"] {
        fs::remove_dir_all(kit.copy(0).join(path)).unwrap();
    }
    let point = applied(&kit, kit.all()).point;
    for path in ["docs", "other"] {
        fs::remove_dir(kit.root.join(path)).unwrap();
    }
    (kit, point)
}

#[test]
fn replacing_a_recreated_folder_after_its_write_holds_the_next_folder() {
    let (kit, point) = separate_folders();
    let docs = kit.root.join("docs");
    let other = kit.root.join("other");
    fs::create_dir(&docs).unwrap();
    fs::create_dir(&other).unwrap();
    let away = kit.state.join("away");
    let mut calls = 0;
    let View::Receipt(saved) = kit
        .job(recovery(&kit, &point))
        .run(|| {
            calls += 1;
            if calls == 3 {
                fs::rename(&docs, &away).unwrap();
                fs::create_dir(&docs).unwrap();
                fs::copy(away.join("a"), docs.join("a")).unwrap();
                fs::write(docs.join("notes"), "mine").unwrap();
            }
            true
        })
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(saved.state, IntegrationState::Interrupted);
    assert_eq!(saved.restored, ["docs/a"]);
    assert!(!other.join("b").exists());
    assert_eq!(fs::read(away.join("a")).unwrap(), b"one");
    assert_eq!(fs::read(docs.join("a")).unwrap(), b"one");
    assert_eq!(fs::read(docs.join("notes")).unwrap(), b"mine");
}

#[test]
fn a_stop_during_creation_leaves_no_temporary_name_for_an_unstarted_folder() {
    let (mut kit, point) = separate_folders();
    interrupt(&kit, &point, Stop::Created);
    assert!(!kit.root.join("other").exists());
    for entry in fs::read_dir(kit.root.join("docs")).unwrap() {
        fs::rename(entry.unwrap().path(), kit.state.join("unconfirmed")).unwrap();
    }
    kit.restart();
    let (saved, preview, _) = kit.review(&point);
    assert!(saved.left.is_empty(), "{:?}", saved.left);
    assert!(preview.digest.is_some(), "{preview:?}");
    assert!(kit.recover(&point).left.is_empty());
    assert_eq!(fs::read(kit.root.join("docs/a")).unwrap(), b"one");
    assert_eq!(fs::read(kit.root.join("other/b")).unwrap(), b"two");
}

fn delete_one(kit: &Kit, path: &str) -> String {
    let selected = kit
        .compare()
        .changes
        .into_iter()
        .find(|change| change.path == path)
        .unwrap();
    applied(kit, kit.apply(vec![selected.id])).point
}

fn interrupted_sharing() -> (Kit, String, String) {
    let kit = Kit::new(&[("docs/part/a", b"one"), ("docs/part/b", b"two")], 1);
    let docs = kit.root.join("docs");
    let part = docs.join("part");
    fs::set_permissions(&docs, fs::Permissions::from_mode(0o710)).unwrap();
    fs::set_permissions(&part, fs::Permissions::from_mode(0o750)).unwrap();
    fs::remove_dir_all(kit.copy(0).join("docs")).unwrap();
    let a = delete_one(&kit, "docs/part/a");
    let b = delete_one(&kit, "docs/part/b");
    fs::remove_dir(&part).unwrap();
    fs::remove_dir(&docs).unwrap();
    let book = kit.keeper.open().unwrap();
    book.conn
        .execute_batch(
            "CREATE TRIGGER stop_sharing BEFORE INSERT ON restore_recreated
             BEGIN SELECT RAISE(ABORT, 'interrupted'); END;",
        )
        .unwrap();
    assert!(kit.job(recovery(&kit, &a)).run(|| true).is_err());
    assert_eq!(fs::metadata(&part).unwrap().mode() & 0o7777, 0o750);
    assert_eq!(fs::metadata(&docs).unwrap().mode() & 0o7777, 0o700);
    book.conn.execute_batch("DROP TRIGGER stop_sharing").unwrap();
    (kit, a, b)
}

#[test]
fn restarting_between_opening_a_folder_and_sharing_it_finishes_both_steps() {
    let (mut kit, a, b) = interrupted_sharing();
    kit.restart();
    assert_eq!(kit.review(&a).0.state, IntegrationState::Recovered);
    let docs = kit.root.join("docs");
    let part = docs.join("part");
    assert_eq!(fs::metadata(&docs).unwrap().mode() & 0o7777, 0o710);
    assert_eq!(fs::metadata(&part).unwrap().mode() & 0o7777, 0o750);
    assert_eq!(kit.recover(&b).state, IntegrationState::Recovered);
    assert_eq!(fs::read(part.join("a")).unwrap(), b"one");
    assert_eq!(fs::read(part.join("b")).unwrap(), b"two");
}

#[test]
fn resuming_does_not_open_or_share_a_folder_whose_access_someone_changed() {
    let (mut kit, a, b) = interrupted_sharing();
    let docs = kit.root.join("docs");
    let part = docs.join("part");
    fs::set_permissions(&part, fs::Permissions::from_mode(0o711)).unwrap();
    kit.restart();
    kit.review(&a);
    assert_eq!(fs::metadata(&part).unwrap().mode() & 0o7777, 0o711);
    assert_eq!(fs::metadata(&docs).unwrap().mode() & 0o7777, 0o700);
    assert!(kit.review(&b).1.digest.is_none());
    assert_eq!(fs::read(part.join("a")).unwrap(), b"one");
    assert!(!part.join("b").exists());
}

fn separate_receipts(same_origin: bool) {
    let mut kit = Kit::new(&[("docs/a", b"one"), ("docs/b", b"two")], 1);
    let docs = kit.root.join("docs");
    fs::remove_dir_all(kit.copy(0).join("docs")).unwrap();
    let a = delete_one(&kit, "docs/a");
    if !same_origin {
        let old = kit.state.join("original");
        fs::rename(&docs, &old).unwrap();
        fs::create_dir(&docs).unwrap();
        fs::rename(old.join("b"), docs.join("b")).unwrap();
    }
    let b = delete_one(&kit, "docs/b");
    fs::remove_dir(&docs).unwrap();
    assert_eq!(kit.recover(&a).state, IntegrationState::Recovered);
    kit.restart();
    let (_, preview, current) = kit.review(&b);
    assert!(!current);
    if !same_origin {
        assert!(preview.digest.is_none());
        assert!(!docs.join("b").exists());
        return;
    }
    assert!(preview.digest.is_some(), "{preview:?}");
    let away = kit.state.join("away");
    fs::rename(&docs, &away).unwrap();
    fs::create_dir(&docs).unwrap();
    fs::copy(away.join("a"), docs.join("a")).unwrap();
    assert!(kit.review(&b).1.digest.is_none());
    fs::rename(&docs, kit.state.join("other")).unwrap();
    fs::rename(&away, &docs).unwrap();
    fs::write(docs.join("a"), "later").unwrap();
    assert_eq!(kit.recover(&b).state, IntegrationState::Recovered);
    assert_eq!(fs::read(docs.join("a")).unwrap(), b"later");
    assert_eq!(fs::read(docs.join("b")).unwrap(), b"two");
}

#[test]
fn two_receipts_can_recover_siblings_only_in_the_same_verified_folder() {
    separate_receipts(true);
    separate_receipts(false);
}
