mod folders;

use super::*;
use crowbar_fs::FileTarget;
use std::os::unix::fs::MetadataExt;

fn applied(kit: &Kit, action: Act) -> IntegrationReceipt {
    let View::Receipt(receipt) = kit.run(action) else {
        panic!()
    };
    assert_eq!(receipt.state, IntegrationState::Applied);
    receipt
}

fn recovery(kit: &Kit, point: &str) -> Act {
    let preview = kit.review(point).1;
    assert!(preview.digest.is_some(), "{preview:?}");
    Act::Recover {
        point: point.into(),
        preview: preview.digest.unwrap(),
    }
}

#[test]
fn a_complete_integration_keeps_undo_history_without_recording_the_copy_for_removal() {
    let mut kit = Kit::new(&[("page", b"earlier")], 1);
    kit.edit(0, "page", "proposed");
    let before = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let saved = applied(&kit, kit.all());
    assert!(saved.at >= before);
    kit.restart();
    let book = kit.keeper.open().unwrap();
    assert!(!book.conn.table_exists(None, "copy_applications").unwrap());
    assert_eq!(book.point(&saved.point).unwrap().unwrap().at, saved.at);
    let (receipt, _, current) = kit.review(&saved.point);
    assert!(current);
    assert_eq!(receipt.at, saved.at);
    assert_eq!(kit.recover(&saved.point).state, IntegrationState::Recovered);
    assert_eq!(fs::read(kit.root.join("page")).unwrap(), b"earlier");
    assert_eq!(fs::read(kit.copy(0).join("page")).unwrap(), b"proposed");
}

#[test]
fn an_editor_save_keeps_the_later_paragraph_and_its_access_after_recovery() {
    let mut kit = Kit::new(&[("guide", b"a\nb\nc\nd\ne\n")], 1);
    kit.edit(0, "guide", "A\nb\nc\nd\ne\n");
    let point = applied(&kit, kit.all()).point;
    let path = kit.root.join("guide");
    let old = fs::File::open(&path).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
    FileTarget::inspect(&path)
        .unwrap()
        .write(b"A\nb\nc\nd\nmine\n")
        .unwrap();
    let saved = fs::metadata(&path).unwrap();
    assert_ne!(old.metadata().unwrap().ino(), saved.ino());
    kit.restart();
    let (receipt, preview, current) = kit.review(&point);
    assert!(preview.digest.is_some(), "{preview:?}");
    assert_eq!(receipt.state, IntegrationState::Applied);
    assert!(!current);
    assert!(preview.files[0].detail.contains("-A\n+a"));
    assert_eq!(fs::read(&path).unwrap(), b"A\nb\nc\nd\nmine\n");
    assert_eq!(kit.recover(&point).state, IntegrationState::Recovered);
    assert_eq!(fs::read(&path).unwrap(), b"a\nb\nc\nd\nmine\n");
    let recovered = fs::metadata(&path).unwrap();
    assert_eq!(recovered.mode() & 0o777, 0o640);
    assert_eq!(recovered.gid(), saved.gid());
}

fn separate_applications(earliest_first: bool) {
    let mut kit = Kit::new(&[("guide", b"a\nb\nc\nd\ne\n")], 1);
    kit.edit(0, "guide", "A\nb\nc\nd\nE\n");
    let apply_line = |line| {
        let change = kit
            .compare()
            .changes
            .into_iter()
            .find(|change| change.line == Some(line))
            .unwrap();
        applied(&kit, kit.apply(vec![change.id])).point
    };
    let a = apply_line(1);
    let b = apply_line(5);
    let path = kit.root.join("guide");
    assert_eq!(fs::read(&path).unwrap(), b"A\nb\nc\nd\nE\n");
    let (first, second, intermediate) = if earliest_first {
        (a, b, b"a\nb\nc\nd\nE\n")
    } else {
        (b, a, b"A\nb\nc\nd\ne\n")
    };
    for (point, bytes) in [(first, intermediate), (second, b"a\nb\nc\nd\ne\n")] {
        kit.restart();
        let preview = kit.review(&point).1;
        assert!(preview.digest.is_some(), "{preview:?}");
        assert_eq!(kit.recover(&point).state, IntegrationState::Recovered);
        assert_eq!(fs::read(&path).unwrap(), bytes);
    }
}

#[test]
fn recover_the_first_application_then_the_second_on_the_same_file() {
    separate_applications(true);
}

#[test]
fn recover_the_second_application_then_the_first_on_the_same_file() {
    separate_applications(false);
}

#[test]
fn an_overlapping_atomic_save_stays_in_place_and_shows_the_conflict() {
    let kit = Kit::new(&[("page", b"before\n")], 1);
    kit.edit(0, "page", "proposal\n");
    let point = applied(&kit, kit.all()).point;
    let path = kit.root.join("page");
    FileTarget::inspect(&path).unwrap().write(b"mine\n").unwrap();
    let (_, preview, current) = kit.review(&point);
    assert!(!current);
    assert!(preview.digest.is_none());
    assert_eq!(preview.files[0].conflict.as_deref(), Some(CONFLICT));
    assert_eq!(fs::read(&path).unwrap(), b"mine\n");
}

#[test]
fn a_late_identical_atomic_save_expires_recovery_even_after_staging() {
    for at in [1, 2] {
        let kit = Kit::new(&[("a", b"before"), ("b", b"earlier")], 1);
        kit.edit(0, "a", "applied");
        kit.edit(0, "b", "proposal");
        let point = applied(&kit, kit.all()).point;
        let path = kit.root.join("b");
        let mut calls = 0;
        let action = recovery(&kit, &point);
        let result = kit.job(action).run(|| {
            calls += 1;
            if calls == at {
                FileTarget::inspect(&path).unwrap().write(b"proposal").unwrap();
            }
            true
        });
        assert!(calls >= at);
        assert!(result.is_err());
        assert_eq!(fs::read(kit.root.join("a")).unwrap(), b"applied");
        assert_eq!(fs::read(&path).unwrap(), b"proposal");
        assert_eq!(kit.recover(&point).state, IntegrationState::Recovered);
    }
}

#[test]
fn a_substitute_parent_never_receives_a_temporary_copy_of_the_original() {
    use crate::project::recovery::tests::staging;
    use std::os::fd::AsRawFd;
    let kit = Kit::new(&[("a", b"before"), ("docs/page", b"original")], 1);
    kit.edit(0, "a", "first");
    kit.edit(0, "docs/page", "proposal");
    let point = applied(&kit, kit.all()).point;
    let action = recovery(&kit, &point);
    staging::next_write(Some(|file, _| {
        let temp = fs::read_link(format!("/proc/self/fd/{}", file.as_raw_fd()))?;
        let root = temp.parent().unwrap();
        fs::rename(root.join("docs"), root.join("aside"))?;
        fs::create_dir(root.join("docs"))?;
        fs::copy(root.join("aside/page"), root.join("docs/page"))?;
        staging::next_write(Some(|_, _| panic!("staging in a substituted folder")));
        Ok(())
    }));
    let result = kit.job(action).run(|| true);
    staging::next_write(None);
    assert!(result.is_err());
    assert_eq!(fs::read(kit.root.join("a")).unwrap(), b"first");
    for folder in ["docs", "aside"] {
        let path = kit.root.join(folder);
        assert_eq!(fs::read(path.join("page")).unwrap(), b"proposal");
        assert_eq!(fs::read_dir(path).unwrap().count(), 1);
    }
}

fn check_with_review(returned: bool) {
    let mut kit = Kit::new(&[("docs/page", b"before")], 1);
    kit.edit(0, "docs/page", "proposal");
    let receipt = applied(&kit, kit.all());
    let (mut check, mut run) = checking(&kit, &receipt);
    check.record(&run, &receipt.destination).unwrap();
    let docs = kit.root.join("docs");
    let away = kit.state.join("away");
    fs::rename(&docs, &away).unwrap();
    let (held, preview, current) = kit.review(&receipt.point);
    assert!(!current);
    assert!(preview.digest.is_none());
    assert_eq!(held.left, ["docs/page"]);
    assert_eq!(held.check.unwrap().status, Status::Starting);
    if returned {
        fs::rename(&away, &docs).unwrap();
    }
    run.status = Status::Succeeded;
    run.exit_code = Some(0);
    let mut unrelated = run.clone();
    unrelated.run_id = "different".into();
    assert!(check.record(&unrelated, &receipt.destination).is_err());
    let finished = check.record(&run, &receipt.destination);
    kit.restart();
    let View::Review {
        receipt: saved,
        current,
        check_current,
        ..
    } = kit.run(Act::Review {
        point: receipt.point.clone(),
    })
    else {
        panic!()
    };
    let outcome = saved.check.unwrap();
    assert_eq!(outcome.run, run.run_id);
    assert_eq!(
        outcome.status,
        if returned { Status::Succeeded } else { Status::Failed }
    );
    assert_eq!(outcome.exit_code, Some(0));
    assert_eq!(outcome.changed, !returned);
    assert_eq!(finished.is_ok(), returned);
    assert_eq!(current, returned);
    assert_eq!(check_current, returned);
    assert_eq!(saved.state, IntegrationState::Applied);
    assert_eq!(held.state, IntegrationState::Applied);
    if !returned {
        fs::rename(&away, &docs).unwrap();
        kit.restart();
        let (saved, preview, current) = kit.review(&receipt.point);
        assert!(current);
        assert!(preview.digest.is_some());
        assert_eq!(saved.check.unwrap(), outcome);
    }
}

#[test]
fn a_review_during_a_temporary_move_keeps_the_matching_check_outcome() {
    check_with_review(true);
}

#[test]
fn a_review_while_the_folder_is_away_records_the_changed_result_when_the_check_finishes() {
    check_with_review(false);
}

#[test]
fn a_substituted_folder_cannot_certify_or_start_a_check_even_with_the_same_bytes() {
    let kit = Kit::new(&[("docs/page", b"before")], 1);
    kit.edit(0, "docs/page", "proposal");
    let receipt = applied(&kit, kit.all());
    let (mut check, run) = checking(&kit, &receipt);
    let docs = kit.root.join("docs");
    let away = kit.state.join("away");
    fs::rename(&docs, &away).unwrap();
    fs::create_dir(&docs).unwrap();
    fs::copy(away.join("page"), docs.join("page")).unwrap();
    assert!(check.record(&run, &receipt.destination).is_err());
    let (held, preview, current) = kit.review(&receipt.point);
    assert!(!current);
    assert!(preview.digest.is_none());
    assert!(held.check.is_none());
    assert_eq!(held.state, IntegrationState::Applied);
    assert_eq!(held.left, ["docs/page"]);
    let View::History { receipts, .. } = kit.run(Act::History { before: None }) else {
        panic!()
    };
    assert_eq!(receipts[0].state, IntegrationState::Applied);
    assert!(receipts[0].left.is_empty());
}

#[test]
fn an_added_file_with_changed_group_stays_protected_even_without_a_separate_group_record() {
    let mut kit = Kit::new(&[("src", b"before")], 1);
    kit.edit(0, "added", "proposal");
    let point = applied(&kit, kit.all()).point;
    let path = kit.root.join("added");
    kit.keeper
        .open()
        .unwrap()
        .conn
        .execute("DELETE FROM restore_groups", [])
        .unwrap();
    crate::project::entries::group_fixture::change(&path);
    kit.restart();
    let (_, preview, current) = kit.review(&point);
    assert!(!current);
    assert!(preview.digest.is_none());
    assert!(preview.files[0].conflict.as_ref().unwrap().contains("group"));
    assert_eq!(fs::read(path).unwrap(), b"proposal");
}
