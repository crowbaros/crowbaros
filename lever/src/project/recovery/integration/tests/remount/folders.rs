use super::*;

fn apply(kit: &Kit) -> IntegrationReceipt {
    let View::Receipt(saved) = kit.run(kit.all()) else {
        panic!()
    };
    saved
}

fn recover(kit: &Kit, point: &str) -> Act {
    Act::Recover {
        preview: kit.review(point).1.digest.unwrap(),
        point: point.to_owned(),
    }
}

fn replace(kit: &Kit) {
    let docs = kit.root.join("docs");
    let aside = kit.state.join("aside");
    fs::rename(&docs, &aside).unwrap();
    fs::create_dir(&docs).unwrap();
    for entry in fs::read_dir(aside).unwrap() {
        let entry = entry.unwrap();
        fs::copy(entry.path(), docs.join(entry.file_name())).unwrap();
    }
}

fn bring_back(kit: &Kit) {
    fs::rename(kit.root.join("docs"), kit.state.join("other")).unwrap();
    fs::rename(kit.state.join("aside"), kit.root.join("docs")).unwrap();
}

fn only(kit: &Kit, point: &str, path: &str) -> IntegrationReceipt {
    let (receipt, preview, current) = kit.review(point);
    assert!(!current);
    assert_eq!(receipt.state, IntegrationState::Interrupted);
    assert!(preview.digest.is_some(), "{preview:?}");
    assert_eq!(preview.files.len(), 1);
    assert_eq!(preview.files[0].path, path);
    receipt
}

#[test]
fn stopping_the_first_addition_never_reports_an_unstarted_temporary_file() {
    let mut kit = Kit::new(&[("page", b"original")], 1);
    kit.edit(0, "new1/a", "first");
    kit.edit(0, "new2/b", "second");
    stop(&kit, kit.all(), Stop::Created);
    assert!(!kit.root.join("new2").exists());
    kit.restart();
    let point = history(&kit).point;
    let receipt = kit.review(&point).0;
    assert_eq!(receipt.state, IntegrationState::Unchanged);
    assert!(receipt.written.is_empty());
    assert!(
        !receipt
            .left
            .iter()
            .any(|path| path.starts_with("new2/.crowbar-restore-")),
        "{:?}",
        receipt.left
    );
    assert!(!kit.root.join("new2").exists());
    assert_eq!(fs::read(kit.root.join("page")).unwrap(), b"original");
}

#[test]
fn a_recorded_recovery_deletion_can_finish_after_its_empty_folder_is_removed() {
    let mut kit = Kit::new(&[("src", b"original")], 1);
    kit.edit(0, "src", "updated");
    kit.edit(0, "new/page", "added");
    let point = apply(&kit).point;
    stop(&kit, recover(&kit, &point), Stop::Written);
    let new = kit.root.join("new");
    assert!(!new.join("page").exists());
    fs::remove_file(new.join(interrupted_path(&kit))).unwrap();
    fs::remove_dir(&new).unwrap();
    kit.restart();
    assert_eq!(only(&kit, &point, "src").restored, ["new/page"]);
    assert_eq!(kit.recover(&point).state, IntegrationState::Recovered);
    assert_eq!(fs::read(kit.root.join("src")).unwrap(), b"original");
    assert!(!new.exists());
}

#[test]
fn replacing_a_folder_before_staging_finished_cannot_leave_an_open_swap() {
    let mut kit = Kit::new(&[("docs/page", b"original")], 1);
    kit.edit(0, "docs/page", "updated");
    let job = kit.job(kit.all());
    staging::interrupt_write();
    let stopped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let _ = job.run(|| true);
    }));
    assert!(stopped.is_err());
    let temp = interrupted_path(&kit);
    replace(&kit);
    fs::write(kit.root.join("docs").join(&temp), "later").unwrap();
    kit.restart();
    let point = history(&kit).point;
    let (receipt, preview, _) = kit.review(&point);
    assert_eq!(receipt.state, IntegrationState::Unchanged);
    assert!(receipt.written.is_empty());
    assert!(receipt.left.contains(&format!("docs/{temp}")));
    assert!(preview.digest.is_none());
    assert_eq!(fs::read(kit.root.join("docs/page")).unwrap(), b"original");
    assert_eq!(fs::read(kit.root.join("docs").join(&temp)).unwrap(), b"later");
    assert!(kit.state.join("aside").join(&temp).exists());
}

#[test]
fn a_failed_finish_after_canceling_a_new_folder_does_not_block_the_completed_swap() {
    let mut kit = Kit::new(&[("a", b"before")], 1);
    kit.edit(0, "a", "first");
    kit.edit(0, "new/page", "canceled");
    let book = kit.keeper.open().unwrap();
    book.conn
        .execute_batch(
            "CREATE TRIGGER stop_finish BEFORE DELETE ON restore_steps
         BEGIN SELECT RAISE(FAIL,'interrupted'); END;",
        )
        .unwrap();
    let mut calls = 0;
    assert!(
        kit.job(kit.all())
            .run(|| {
                calls += 1;
                calls < 3
            })
            .is_err()
    );
    assert_eq!(calls, 3);
    book.conn.execute_batch("DROP TRIGGER stop_finish;").unwrap();
    drop(book);
    let new = kit.root.join("new");
    if new.exists() {
        fs::remove_dir(&new).unwrap();
    }
    fs::create_dir(&new).unwrap();
    fs::write(new.join("page"), "mine").unwrap();
    kit.restart();
    let point = history(&kit).point;
    let saved = only(&kit, &point, "a");
    assert_eq!(saved.written, ["a"]);
    assert_eq!(saved.left, ["new/page"]);
    assert_eq!(kit.recover(&point).state, IntegrationState::Recovered);
    assert_eq!(fs::read(kit.root.join("a")).unwrap(), b"before");
    assert_eq!(fs::read(new.join("page")).unwrap(), b"mine");
}

fn stop_at_page(kit: &Kit, action: Act, recorded: bool) -> String {
    let book = kit.keeper.open().unwrap();
    if recorded {
        let job = kit.job(action);
        let stopped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
            let mut calls = 0;
            let _ = job.run(|| {
                calls += 1;
                if calls == 3 {
                    staging::interrupt(Stop::Written);
                }
                true
            });
        }));
        assert!(stopped.is_err());
    } else {
        book.conn
            .execute_batch(
                "CREATE TRIGGER stop_page BEFORE UPDATE OF written ON restore_steps WHEN OLD.path='docs/page'
             BEGIN SELECT RAISE(FAIL,'interrupted'); END;",
            )
            .unwrap();
        assert!(kit.job(action).run(|| true).is_err());
        book.conn.execute_batch("DROP TRIGGER stop_page;").unwrap();
    }
    book.conn
        .query_row(
            "SELECT f.temporary FROM files f JOIN points p ON p.id=f.point
         WHERE NOT p.ended AND f.after AND f.path='docs/page'",
            [],
            |row| row.get(0),
        )
        .unwrap()
}

fn missed_folder(recorded: bool) {
    let mut kit = Kit::new(&[("a", b"before"), ("docs/page", b"original")], 1);
    kit.edit(0, "a", "first");
    kit.edit(0, "docs/page", "second");
    let temp = stop_at_page(&kit, kit.all(), recorded);
    replace(&kit);
    let duplicate = kit.root.join("docs").join(&temp);
    let page = kit.root.join("docs/page");
    let held = fs::File::open(&page).unwrap();
    kit.restart();
    let point = history(&kit).point;
    let saved = only(&kit, &point, "a");
    assert_eq!(saved.written.iter().any(|p| p == "docs/page"), recorded);
    assert!(saved.left.iter().any(|p| p == "docs/page"));
    if recorded {
        assert!(saved.left.contains(&format!("docs/{temp}")));
    }
    let partial = kit.recover(&point);
    assert_eq!(partial.state, IntegrationState::Interrupted);
    assert_eq!(partial.restored, ["a"]);
    assert_eq!(fs::read(kit.root.join("a")).unwrap(), b"before");
    assert_eq!(fs::read(&page).unwrap(), b"second");
    assert_eq!(fs::metadata(&page).unwrap().ino(), held.metadata().unwrap().ino());
    assert_eq!(fs::read(&duplicate).unwrap(), b"original");
    fs::write(kit.root.join("a"), "first").unwrap();
    kit.restart();
    assert_eq!(history(&kit).state, IntegrationState::Interrupted);
    bring_back(&kit);
    kit.restart();
    let saved = only(&kit, &point, "docs/page");
    assert_eq!(saved.written, ["a", "docs/page"]);
    assert_eq!(saved.restored, ["a"]);
    assert_eq!(kit.recover(&point).state, IntegrationState::Recovered);
    assert_eq!(fs::read(&page).unwrap(), b"original");
    assert_eq!(fs::read(kit.root.join("a")).unwrap(), b"first");
    assert_eq!(fs::read(kit.state.join("other").join(&temp)).unwrap(), b"original");
}

#[test]
fn a_confirmed_apply_in_a_replaced_folder_leaves_the_other_files_recoverable() {
    missed_folder(true);
}

#[test]
fn an_unconfirmed_swap_in_a_replaced_folder_is_held_while_another_file_goes_back() {
    missed_folder(false);
}

#[test]
fn an_unconfirmed_recovery_waits_only_for_its_own_folder_and_never_replays_finished_steps() {
    let mut kit = Kit::new(&[("docs/page", b"original"), ("src", b"before")], 1);
    kit.edit(0, "docs/page", "updated");
    kit.edit(0, "src", "second");
    let point = apply(&kit).point;
    stop_before_journal(&kit, recover(&kit, &point));
    let docs = kit.root.join("docs");
    let aside = kit.state.join("aside");
    fs::rename(&docs, &aside).unwrap();
    kit.restart();
    let saved = only(&kit, &point, "src");
    assert!(saved.restored.is_empty());
    assert!(saved.left.iter().any(|p| p == "docs/page"));
    let recovered = kit.recover(&point);
    assert_eq!(recovered.state, IntegrationState::Interrupted);
    assert_eq!(recovered.restored, ["src"]);
    assert!(!docs.exists());
    fs::write(kit.root.join("src"), "second").unwrap();
    fs::write(aside.join("page"), "updated").unwrap();
    fs::rename(&aside, &docs).unwrap();
    kit.restart();
    let (saved, preview, _) = kit.review(&point);
    assert_eq!(saved.restored, ["docs/page", "src"]);
    assert_eq!(saved.state, IntegrationState::Recovered);
    assert!(preview.digest.is_none());
    assert_eq!(fs::read(docs.join("page")).unwrap(), b"updated");
    assert_eq!(fs::read(kit.root.join("src")).unwrap(), b"second");
}

#[test]
fn a_replacement_folder_with_identical_bytes_cannot_authorize_a_recovery_deletion() {
    for race in [false, true] {
        let kit = Kit::new(&[("src", b"before")], 1);
        kit.edit(0, "docs/page", "proposal");
        let point = apply(&kit).point;
        let action = recover(&kit, &point);
        if !race {
            replace(&kit);
        }
        let mut calls = 0;
        let _ = kit.job(action).run(|| {
            calls += 1;
            if race && calls == 1 {
                replace(&kit);
            }
            true
        });
        assert_eq!(fs::read(kit.root.join("docs/page")).unwrap(), b"proposal");
        assert_eq!(fs::read(kit.state.join("aside/page")).unwrap(), b"proposal");
        bring_back(&kit);
        assert_eq!(kit.recover(&point).state, IntegrationState::Recovered);
    }
}

#[test]
fn a_new_file_with_the_same_contents_and_mode_never_becomes_the_added_file_to_delete() {
    let mut kit = Kit::new(&[("src", b"before")], 1);
    kit.edit(0, "docs/page", "proposal");
    let point = apply(&kit).point;
    let action = recover(&kit, &point);
    let path = kit.root.join("docs/page");
    let aside = kit.state.join("apart");
    fs::rename(&path, &aside).unwrap();
    fs::copy(&aside, &path).unwrap();
    let other = fs::File::open(&path).unwrap();
    assert!(kit.job(action).run(|| true).is_err());
    kit.restart();
    assert!(kit.review(&point).1.digest.is_none());
    assert_eq!(fs::metadata(&path).unwrap().ino(), other.metadata().unwrap().ino());
    fs::rename(&path, kit.state.join("later")).unwrap();
    fs::rename(&aside, &path).unwrap();
    assert_eq!(kit.recover(&point).state, IntegrationState::Recovered);
    assert!(!path.exists());
    assert_eq!(fs::read(kit.state.join("later")).unwrap(), b"proposal");
}

#[test]
fn an_identical_replacement_of_an_edited_file_needs_a_fresh_recovery_preview() {
    let kit = Kit::new(&[("docs/page", b"before")], 1);
    kit.edit(0, "docs/page", "proposal");
    let point = apply(&kit).point;
    let old = recover(&kit, &point);
    let path = kit.root.join("docs/page");
    let aside = kit.state.join("apart");
    fs::rename(&path, &aside).unwrap();
    fs::copy(&aside, &path).unwrap();
    assert!(kit.job(old).run(|| true).is_err());
    assert_eq!(fs::read(&path).unwrap(), b"proposal");
    let (receipt, preview, _) = kit.review(&point);
    assert!(preview.digest.is_some(), "{preview:?}");
    assert!(receipt.left.is_empty());
    assert_eq!(kit.recover(&point).state, IntegrationState::Recovered);
    assert_eq!(fs::read(path).unwrap(), b"before");
    assert_eq!(fs::read(aside).unwrap(), b"proposal");
}

#[test]
fn the_missing_identity_of_an_older_addition_never_authorizes_deleting_a_replacement() {
    let mut kit = Kit::new(&[("src", b"before")], 1);
    kit.edit(0, "added", "proposal");
    kit.edit(0, "src", "updated");
    let point = apply(&kit).point;
    let book = kit.keeper.open().unwrap();
    book.conn.execute("DELETE FROM restore_steps", []).unwrap();
    drop(book);
    kit.restart();
    let (receipt, preview, _) = kit.review(&point);
    assert_eq!(receipt.left, ["added"]);
    assert_eq!(preview.files.len(), 1);
    assert_eq!(preview.files[0].path, "src");
    assert_eq!(kit.recover(&point).state, IntegrationState::Interrupted);
    assert_eq!(fs::read(kit.root.join("added")).unwrap(), b"proposal");
    assert_eq!(fs::read(kit.root.join("src")).unwrap(), b"before");
}

#[test]
fn returning_a_folder_invalidates_a_partial_preview_before_it_can_touch_any_file() {
    let mut kit = Kit::new(&[("a", b"before"), ("docs/page", b"original")], 1);
    kit.edit(0, "a", "first");
    kit.edit(0, "docs/page", "second");
    stop_at_page(&kit, kit.all(), false);
    replace(&kit);
    kit.restart();
    let point = history(&kit).point;
    let old = recover(&kit, &point);
    bring_back(&kit);
    assert!(kit.job(old).run(|| true).is_err());
    assert_eq!(fs::read(kit.root.join("a")).unwrap(), b"first");
    assert_eq!(fs::read(kit.root.join("docs/page")).unwrap(), b"second");
    assert_eq!(kit.recover(&point).state, IntegrationState::Recovered);
}
