mod folders;

use super::*;
use crate::project::recovery::tests::staging::{self, Stop};
use std::io::Write;
use std::os::unix::fs::MetadataExt;

fn history(kit: &Kit) -> IntegrationReceipt {
    let View::History { mut receipts, .. } = kit.run(Act::History { before: None }) else {
        panic!()
    };
    assert_eq!(receipts.len(), 1);
    receipts.remove(0)
}

fn stop(kit: &Kit, action: Act, at: Stop) {
    let job = kit.job(action);
    staging::interrupt(at);
    let stopped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let _ = job.run(|| true);
    }));
    assert!(stopped.is_err());
}

fn interrupted_path(kit: &Kit) -> String {
    kit.keeper
        .open()
        .unwrap()
        .conn
        .query_row(
            "SELECT f.temporary FROM files f JOIN points p ON p.id=f.point
         WHERE f.after AND f.temporary IS NOT NULL ORDER BY p.number DESC,f.path LIMIT 1",
            [],
            |row| row.get(0),
        )
        .unwrap()
}

fn stop_before_journal(kit: &Kit, action: Act) -> Book {
    let book = kit.keeper.open().unwrap();
    book.conn
        .execute_batch(
            "CREATE TRIGGER stop_before_journal BEFORE UPDATE OF written ON restore_steps
         BEGIN SELECT RAISE(FAIL,'interrupted'); END;",
        )
        .unwrap();
    assert!(kit.job(action).run(|| true).is_err());
    book.conn.execute_batch("DROP TRIGGER stop_before_journal;").unwrap();
    book
}

fn check_after_remount(delete: bool, recover: bool) {
    let mut kit = Kit::new(&[("a", b"original"), ("b", b"other")], 1);
    if delete {
        fs::remove_file(kit.copy(0).join("a")).unwrap();
    } else {
        kit.edit(0, "a", "proposed");
    }
    kit.edit(0, "b", "second");
    let action = if recover {
        let View::Receipt(applied) = kit.run(kit.all()) else {
            panic!()
        };
        Act::Recover {
            preview: kit.review(&applied.point).1.digest.unwrap(),
            point: applied.point,
        }
    } else {
        kit.all()
    };
    let book = stop_before_journal(&kit, action);
    let first = kit.root.join("a");
    if recover {
        assert_eq!(fs::read(&first).unwrap(), b"original");
        fs::write(&first, "proposed").unwrap();
    } else if delete {
        assert!(!first.exists());
    } else {
        assert_eq!(fs::read(&first).unwrap(), b"proposed");
    }
    staging::another_mount();
    drop(book);
    kit.restart();
    let point = history(&kit).point;
    let (receipt, preview, _) = kit.review(&point);
    if recover {
        assert_eq!(receipt.restored, ["a"]);
        assert_eq!(preview.files[0].path, "b");
    } else {
        assert_eq!(receipt.written, ["a"]);
        assert_eq!(receipt.left, ["b"]);
        assert_eq!(preview.files[0].path, "a");
    }
    assert_eq!(preview.files.len(), 1);
    assert_eq!(kit.recover(&point).state, IntegrationState::Recovered);
    assert_eq!(
        fs::read_to_string(&first).unwrap(),
        if recover { "proposed" } else { "original" }
    );
    assert_eq!(fs::read(kit.root.join("b")).unwrap(), b"other");
    assert_eq!(fs::read_dir(&kit.root).unwrap().count(), 2);
}

#[test]
fn a_remount_between_the_exchange_and_the_record_keeps_the_only_backup() {
    check_after_remount(false, false);
}

#[test]
fn a_remount_between_the_deletion_and_the_record_keeps_the_only_backup() {
    check_after_remount(true, false);
}

#[test]
fn a_remount_during_recovery_does_not_replay_a_finished_swap() {
    check_after_remount(false, true);
}

#[test]
fn older_device_numbers_can_identify_a_swap_but_never_authorize_cleanup() {
    for deleted in [false, true] {
        let mut kit = Kit::new(&[("page", b"before"), ("waiting", b"unchanged")], 1);
        let page = kit.root.join("page");
        fs::set_permissions(&page, fs::Permissions::from_mode(0o600)).unwrap();
        if deleted {
            fs::remove_file(kit.copy(0).join("page")).unwrap();
        } else {
            kit.edit(0, "page", "after");
        }
        kit.edit(0, "waiting", "later");
        let book = stop_before_journal(&kit, kit.all());
        let moved = interrupted_path(&kit);
        let pending = moved.strip_suffix("-0").unwrap().to_owned() + "-1";
        book.conn
            .execute_batch(
                "UPDATE restore_steps SET
             original=CAST(x'5a00000000000000'||substr(original,1,8) AS BLOB),
             created=CAST(x'5a00000000000000'||substr(created,1,8) AS BLOB);
             DELETE FROM restore_groups;
             DELETE FROM restore_folders;",
            )
            .unwrap();
        drop(book);
        kit.restart();
        let point = history(&kit).point;
        let (receipt, recovery, _) = kit.review(&point);
        assert_eq!(receipt.written, ["page"]);
        assert_eq!(receipt.state, IntegrationState::Interrupted);
        assert!(receipt.left.contains(&moved));
        assert!(receipt.left.contains(&pending));
        assert!(receipt.left.iter().any(|path| path == "waiting"));
        assert_eq!(recovery.files.len(), 1);
        assert_eq!(kit.recover(&point).state, IntegrationState::Recovered);
        assert_eq!(fs::read(page).unwrap(), b"before");
        assert_eq!(fs::read(kit.root.join("waiting")).unwrap(), b"unchanged");
        assert_eq!(fs::read(kit.root.join(moved)).unwrap(), b"before");
        assert_eq!(fs::read(kit.root.join(pending)).unwrap(), b"later");
    }
}

#[test]
fn a_remount_discards_only_the_proven_pending_staged_file() {
    let mut kit = Kit::new(&[("chapter", b"original")], 1);
    kit.edit(0, "chapter", "proposal");
    let job = kit.job(kit.all());
    let stopped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let mut first = true;
        let _ = job.run(|| {
            assert!(std::mem::take(&mut first));
            true
        });
    }));
    assert!(stopped.is_err());
    let staged = kit.root.join(interrupted_path(&kit));
    assert_eq!(fs::read(&staged).unwrap(), b"proposal");
    staging::another_mount();
    kit.restart();
    assert_eq!(kit.review(&history(&kit).point).0.state, IntegrationState::Unchanged);
    assert!(!staged.exists());
    assert_eq!(fs::read(kit.root.join("chapter")).unwrap(), b"original");
}

#[test]
fn a_crash_before_staging_ownership_is_saved_cannot_silently_leave_an_empty_file() {
    let mut kit = Kit::new(&[("chapter", b"original")], 1);
    kit.edit(0, "chapter", "proposal");
    stop(&kit, kit.all(), Stop::Created);
    let name = interrupted_path(&kit);
    let path = kit.root.join(&name);
    let before = fs::metadata(&path).ok().map(|meta| meta.ino());
    kit.restart();
    let receipt = kit.review(&history(&kit).point).0;
    assert!(receipt.written.is_empty());
    assert_eq!(fs::read(kit.root.join("chapter")).unwrap(), b"original");
    if let Some(inode) = before {
        assert_eq!(fs::metadata(&path).unwrap().ino(), inode);
        assert!(receipt.left.contains(&name), "{receipt:?}");
    } else {
        assert!(!path.exists());
    }
}

#[test]
fn an_unconfirmed_empty_file_with_the_same_name_is_kept_and_reported_across_restarts() {
    let mut kit = Kit::new(&[("chapter", b"original")], 1);
    kit.edit(0, "chapter", "proposal");
    stop(&kit, kit.all(), Stop::Created);
    let name = interrupted_path(&kit);
    let path = kit.root.join(&name);
    if path.exists() {
        fs::remove_file(&path).unwrap();
    }
    fs::write(&path, "").unwrap();
    let held = fs::File::open(&path).unwrap();
    kit.restart();
    let receipt = kit.review(&history(&kit).point).0;
    assert!(receipt.left.contains(&name), "{receipt:?}");
    assert!(receipt.kept_notice().unwrap().contains("other edits"));
    assert!(receipt.outcome().contains("review kept files"));
    assert_eq!(fs::metadata(&path).unwrap().ino(), held.metadata().unwrap().ino());
    kit.restart();
    assert!(history(&kit).left.contains(&name));
}

#[test]
fn a_late_write_through_the_displaced_handle_has_its_exact_path_on_the_receipt() {
    for recover in [false, true] {
        let mut kit = Kit::new(&[("docs/chapter", b"original")], 1);
        kit.edit(0, "docs/chapter", "proposal");
        let action = if recover {
            let View::Receipt(applied) = kit.run(kit.all()) else {
                panic!()
            };
            Act::Recover {
                preview: kit.review(&applied.point).1.digest.unwrap(),
                point: applied.point,
            }
        } else {
            kit.all()
        };
        let path = kit.root.join("docs/chapter");
        let mut writer = fs::OpenOptions::new().write(true).open(&path).unwrap();
        stop(&kit, action, Stop::Written);
        writer.write_all(b"someone's later edit").unwrap();
        writer.sync_all().unwrap();
        let beside = format!("docs/{}", interrupted_path(&kit));
        kit.restart();
        let point = history(&kit).point;
        let (receipt, _, _) = kit.review(&point);
        assert_eq!(fs::read(kit.root.join(&beside)).unwrap(), b"someone's later edit");
        assert_eq!(receipt.left, [beside.as_str()]);
        assert!(receipt.kept_notice().unwrap().contains("other edits"));
        assert_eq!(receipt.written, ["docs/chapter"]);
        if recover {
            assert_eq!(receipt.restored, ["docs/chapter"]);
        } else {
            assert_eq!(receipt.state, IntegrationState::Interrupted);
        }
        kit.restart();
        assert_eq!(history(&kit).left, [beside.as_str()]);
        if !recover {
            assert_eq!(kit.recover(&point).state, IntegrationState::Recovered);
        }
        assert_eq!(fs::read(&path).unwrap(), b"original");
        assert_eq!(fs::read(kit.root.join(&beside)).unwrap(), b"someone's later edit");
        assert_eq!(kit.review(&point).0.left, [beside]);
    }
}

#[test]
fn a_missing_swap_folder_holds_cleanup_and_only_unconfirmed_swaps_stay_open() {
    for written in [false, true] {
        let mut kit = Kit::new(&[("docs/page", b"original")], 1);
        kit.edit(0, "docs/page", "proposal");
        if written {
            stop(&kit, kit.all(), Stop::Written);
        } else {
            stop_before_journal(&kit, kit.all());
        }
        let docs = kit.root.join("docs");
        let aside = kit.state.join("aside");
        let saved = interrupted_path(&kit);
        fs::rename(&docs, &aside).unwrap();
        kit.restart();
        let point = history(&kit).point;
        let held = |kit: &Kit| {
            let (receipt, preview, current) = kit.review(&point);
            assert!(!current);
            assert_eq!(receipt.state, IntegrationState::Interrupted);
            assert_eq!(receipt.written.iter().any(|path| path == "docs/page"), written);
            assert!(receipt.left.contains(&format!("docs/{saved}")));
            assert!(preview.digest.is_none());
            assert_eq!(preview.files.len(), 1);
            assert!(preview.files[0].conflict.is_some());
            let book = kit.keeper.open().unwrap();
            let apply = book.point(&format!("apply-{point}")).unwrap().unwrap();
            assert_eq!(apply.ended, written);
            let saved_result = history(kit);
            assert_eq!(saved_result.state, IntegrationState::Interrupted);
            assert!(saved_result.left.contains(&format!("docs/{saved}")));
        };
        held(&kit);
        assert_eq!(interrupted_path(&kit), saved);
        assert_eq!(fs::read(aside.join("page")).unwrap(), b"proposal");
        assert_eq!(fs::read(aside.join(&saved)).unwrap(), b"original");
        fs::create_dir(&docs).unwrap();
        fs::write(docs.join("page"), "other folder").unwrap();
        held(&kit);
        assert_eq!(fs::read(docs.join("page")).unwrap(), b"other folder");
        assert_eq!(interrupted_path(&kit), saved);
        fs::rename(&docs, kit.state.join("other")).unwrap();
        fs::rename(&aside, &docs).unwrap();
        kit.restart();
        let (receipt, recovery, _) = kit.review(&point);
        assert_eq!(receipt.written, ["docs/page"]);
        assert!(recovery.digest.is_some());
        assert!(!docs.join(saved).exists());
        assert_eq!(kit.recover(&point).state, IntegrationState::Recovered);
        assert_eq!(fs::read(docs.join("page")).unwrap(), b"original");
    }
}
