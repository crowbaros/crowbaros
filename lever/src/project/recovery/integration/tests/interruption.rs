use super::*;
use crate::project::recovery::tests::staging::short_write;

fn history(kit: &Kit) -> IntegrationReceipt {
    let View::History { mut receipts, .. } = kit.run(Act::History { before: None }) else {
        panic!()
    };
    assert_eq!(receipts.len(), 1);
    receipts.remove(0)
}

fn interrupted(kit: &Kit) {
    let job = kit.job(kit.all());
    let stopped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let mut calls = 0;
        let _ = job.run(|| {
            calls += 1;
            assert!(calls < 3);
            true
        });
    }));
    assert!(stopped.is_err());
}

#[test]
fn another_deletion_or_edit_cannot_be_claimed_by_a_pending_deletion() {
    for later in [None, Some("new work")] {
        let mut kit = Kit::new(&[("a", b"earlier"), ("b", b"independent")], 1);
        kit.edit(0, "a", "copied");
        fs::remove_file(kit.copy(0).join("b")).unwrap();
        interrupted(&kit);
        let b = kit.root.join("b");
        assert_eq!(fs::read(&b).unwrap(), b"independent");
        if let Some(value) = later {
            fs::write(&b, value).unwrap();
        } else {
            fs::remove_file(&b).unwrap();
        }
        kit.restart();
        let point = history(&kit).point;
        let (receipt, recovery, _) = kit.review(&point);
        assert_eq!(receipt.written, ["a"]);
        assert_eq!(receipt.left, ["b"]);
        assert_eq!(recovery.files.len(), 1);
        assert_eq!(kit.recover(&point).restored, ["a"]);
        assert_eq!(fs::read(kit.root.join("a")).unwrap(), b"earlier");
        assert_eq!(fs::read_to_string(&b).ok().as_deref(), later);
    }
}

#[test]
fn a_completed_deletion_is_still_recoverable_after_a_crash() {
    let mut kit = Kit::new(&[("a", b"earlier"), ("b", b"independent")], 1);
    fs::remove_file(kit.copy(0).join("a")).unwrap();
    kit.edit(0, "b", "copied");
    interrupted(&kit);
    assert!(!kit.root.join("a").exists());
    kit.restart();
    let point = history(&kit).point;
    let (receipt, _, _) = kit.review(&point);
    assert_eq!(receipt.written, ["a"]);
    assert_eq!(receipt.left, ["b"]);
    assert_eq!(kit.recover(&point).restored, ["a"]);
    assert_eq!(fs::read(kit.root.join("a")).unwrap(), b"earlier");
    assert_eq!(fs::read(kit.root.join("b")).unwrap(), b"independent");
}

fn no_debris(kit: &Kit) {
    assert!(fs::read_dir(&kit.root).unwrap().all(|file| {
        !file
            .unwrap()
            .file_name()
            .as_encoded_bytes()
            .starts_with(b".crowbar-restore-")
    }));
}

fn unchanged(kit: &mut Kit) {
    kit.restart();
    let (receipt, recovery, current) = kit.review(&history(kit).point);
    assert_eq!(receipt.written, Vec::<String>::new());
    assert!(receipt.outcome().contains("No files changed"), "{receipt:?}");
    assert!(recovery.digest.is_none());
    assert!(!current);
    assert_eq!(history(kit).outcome(), receipt.outcome());
    assert_eq!(fs::read(kit.root.join("page")).unwrap(), b"earlier");
    no_debris(kit);
}

#[test]
fn a_short_write_while_applying_leaves_no_debris_or_pending_recovery() {
    let mut kit = Kit::new(&[("page", b"earlier")], 1);
    kit.edit(0, "page", "new version");
    let apply = kit.all();
    short_write();
    assert!(kit.job(apply).run(|| true).is_err());
    no_debris(&kit);
    unchanged(&mut kit);
}

#[test]
fn an_inherited_attribute_on_the_staged_file_cannot_leave_debris_or_replace_the_original() {
    let mut kit = Kit::new(&[("page", b"earlier")], 1);
    kit.edit(0, "page", "new version");
    let apply = kit.all();
    crate::project::recovery::tests::staging::attribute_next();
    let _ = kit.job(apply).run(|| true);
    no_debris(&kit);
    unchanged(&mut kit);
}

#[test]
fn stopping_before_the_first_swap_has_a_definite_no_change_outcome() {
    let mut kit = Kit::new(&[("page", b"earlier")], 1);
    kit.edit(0, "page", "new version");
    let mut calls = 0;
    let _ = kit.job(kit.all()).run(|| {
        calls += 1;
        calls < 2
    });
    unchanged(&mut kit);
}

#[test]
fn an_unstarted_recovery_keeps_the_applied_result_and_can_be_retried() {
    for stop in [true, false] {
        let mut kit = Kit::new(&[("page", b"earlier")], 1);
        kit.edit(0, "page", "new version");
        let View::Receipt(saved) = kit.run(kit.all()) else {
            panic!()
        };
        let recover = Act::Recover {
            point: saved.point.clone(),
            preview: kit.review(&saved.point).1.digest.unwrap(),
        };
        if !stop {
            short_write();
        }
        let mut calls = 0;
        let _ = kit.job(recover).run(|| {
            calls += 1;
            !stop || calls < 2
        });
        kit.restart();
        let (after, preview, current) = kit.review(&saved.point);
        assert_eq!(saved, after);
        assert!(current);
        assert!(preview.digest.is_some());
        assert_eq!(fs::read(kit.root.join("page")).unwrap(), b"new version");
        no_debris(&kit);
        assert_eq!(kit.recover(&saved.point).state, IntegrationState::Recovered);
        assert_eq!(fs::read(kit.root.join("page")).unwrap(), b"earlier");
    }
}

#[test]
fn a_recovered_result_releases_the_backups_and_keeps_the_receipt() {
    let mut kit = Kit::new(&[("page", b"earlier")], 1);
    kit.edit(0, "page", "new version");
    let View::Receipt(saved) = kit.run(kit.all()) else {
        panic!()
    };
    let count = |kit: &Kit| -> i64 {
        kit.keeper
            .open()
            .unwrap()
            .conn
            .query_row("SELECT count(*) FROM points WHERE parent=?1", [&saved.point], |row| {
                row.get(0)
            })
            .unwrap()
    };
    assert_eq!(count(&kit), 1);
    let receipt = kit.recover(&saved.point);
    kit.restart();
    assert_eq!(receipt.state, IntegrationState::Recovered);
    assert_eq!(kit.review(&saved.point).0, receipt);
    assert_eq!(count(&kit), 0);
}
