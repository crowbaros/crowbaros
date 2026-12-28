use super::*;
use crate::project::entries::group_fixture;
use std::time::Duration;

fn limited(hash_only: bool) {
    let capture = if hash_only {
        Duration::from_secs(30)
    } else {
        Duration::ZERO
    };
    history::NEXT_LIMITS.set(Some(history::TimeLimits::new(capture, Duration::ZERO)));
}

fn verify(start: impl FnOnce(&Path), finish: impl FnOnce(&Path), edited: bool) {
    let mut kit = Kit::new(
        &[("page", b"original"), ("one/source", b"one"), ("two/image", b"\0image")],
        1,
    );
    kit.edit(0, "page", "proposal");
    let View::Receipt(applied) = kit.run(kit.all()) else {
        panic!()
    };
    let (mut check, mut run) = checking(&kit, &applied);
    start(&kit.root);
    check.record(&run, &applied.destination).unwrap();
    finish(&kit.root);
    run.status = Status::Succeeded;
    run.exit_code = Some(0);
    let saved = check.record(&run, &applied.destination);
    kit.restart();
    let View::Review {
        receipt,
        check_current,
        current,
        ..
    } = kit.run(Act::Review { point: applied.point })
    else {
        panic!()
    };
    let check = receipt.check.as_ref().unwrap();
    assert!(current);
    assert!(!check_current);
    assert_eq!(check.changed, edited, "{check:?}");
    assert_eq!(saved.is_err(), edited);
    assert_eq!(check.exit_code, Some(0));
    assert!(check.files.is_none());
    if edited {
        assert_eq!(check.status, Status::Failed);
    } else {
        assert_eq!(check.status, Status::Succeeded);
        assert!(receipt.outcome().contains("incomplete file coverage"));
    }
}

#[test]
fn excluded_output_exhausting_the_entry_budget_does_not_mean_source_files_disappeared() {
    verify(
        |_| {},
        |root| {
            for name in ["one", "two"] {
                let folder = root.join(name);
                for n in 0..16_384 {
                    fs::write(folder.join(format!("{n}.pyc")), []).unwrap();
                }
            }
        },
        false,
    );
}

#[test]
fn a_cold_scan_cannot_claim_a_new_file_when_the_next_scan_has_more_time() {
    verify(|_| limited(false), |_| {}, false);
}

#[test]
fn a_shorter_finishing_scan_cannot_claim_deletions() {
    verify(|_| {}, |_| limited(false), false);
}

#[test]
fn a_hash_deadline_at_either_end_leaves_the_success_unverified() {
    verify(|_| limited(true), |_| {}, false);
    verify(|_| {}, |_| limited(true), false);
}

#[test]
fn a_new_hard_link_keeps_the_comparison_incomplete() {
    let kit = Kit::new(&[("page", b"original")], 1);
    fs::hard_link(kit.copy(0).join("page"), kit.copy(0).join("alias")).unwrap();
    assert!(kit.compare().incomplete);
}

#[test]
fn ignored_output_does_not_make_a_comparison_incomplete() {
    let kit = Kit::new(&[("page", b"original")], 1);
    fs::write(
        kit.copy(0).join(".gitignore"),
        "output.log
",
    )
    .unwrap();
    fs::write(kit.copy(0).join("output.log"), b"ignored").unwrap();
    assert!(!kit.compare().incomplete);
}

#[test]
fn temporary_loss_of_coverage_cannot_claim_a_deletion() {
    verify(
        |_| {},
        |root| fs::hard_link(root.join("one/source"), root.join("alias")).unwrap(),
        false,
    );
}

#[test]
fn shared_coverage_still_detects_contents_access_and_presence_during_a_partial_scan() {
    for edit in 0..10 {
        verify(
            |_| limited(true),
            |root| {
                let file = root.join("one/source");
                let folder = root.join("one");
                match edit {
                    0 => fs::write(file, "two").unwrap(),
                    1 => group_fixture::change(&file),
                    2 => group_fixture::change(&folder),
                    3 | 4 => {
                        let path = if edit == 3 { file } else { folder };
                        let mode = fs::metadata(&path).unwrap().permissions().mode();
                        fs::set_permissions(path, fs::Permissions::from_mode(mode ^ 0o040)).unwrap();
                    }
                    5 => fs::remove_file(file).unwrap(),
                    6 => fs::write(folder.join("new"), "added").unwrap(),
                    7 => fs::create_dir(folder.join("new")).unwrap(),
                    8 => {
                        let mode = fs::metadata(&folder).unwrap().permissions().mode();
                        fs::set_permissions(folder, fs::Permissions::from_mode(mode ^ 0o1000)).unwrap();
                    }
                    _ => {
                        let other = folder.join("other");
                        fs::copy(&file, &other).unwrap();
                        fs::rename(other, file).unwrap();
                    }
                }
                limited(true);
            },
            true,
        );
    }
}
