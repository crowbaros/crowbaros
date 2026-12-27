use super::*;
use crate::project::entries::group_fixture;

fn applied() -> (Kit, IntegrationReceipt) {
    let kit = Kit::new(
        &[
            ("page", b"original"),
            ("source", b"source"),
            (".gitignore", b"output/\n"),
        ],
        1,
    );
    kit.edit(0, "page", "proposal");
    let View::Receipt(receipt) = kit.run(kit.all()) else {
        panic!()
    };
    assert_eq!(receipt.state, IntegrationState::Applied);
    (kit, receipt)
}

fn check_files(path: &str, before: bool, after: bool, edit: bool) {
    let (mut kit, applied) = applied();
    let output = kit.root.join(path);
    let create = |bytes: &[u8]| {
        fs::create_dir_all(output.parent().unwrap()).unwrap();
        fs::write(&output, bytes).unwrap();
    };
    if before {
        create(b"old");
    }
    let (mut check, mut run) = checking(&kit, &applied);
    check.record(&run, &applied.destination).unwrap();
    if after {
        create(b"new");
    } else {
        fs::remove_file(&output).unwrap();
        fs::remove_dir(output.parent().unwrap()).unwrap();
    }
    if edit {
        fs::write(kit.root.join("source"), "new source").unwrap();
    }
    run.status = Status::Succeeded;
    run.exit_code = Some(0);
    let recorded = check.record(&run, &applied.destination);
    kit.restart();
    let View::Review {
        receipt,
        current,
        check_current,
        ..
    } = kit.run(Act::Review { point: applied.point })
    else {
        panic!()
    };
    let saved = receipt.check.as_ref().unwrap();
    assert_eq!(saved.changed, edit, "{path} {saved:?}");
    assert_eq!(recorded.is_err(), edit);
    assert!(current);
    assert!(!check_current);
    assert_eq!(saved.exit_code, Some(0));
    if edit {
        assert_eq!(saved.status, Status::Failed);
    } else {
        assert_eq!(saved.status, Status::Succeeded);
        assert!(saved.files.is_none());
        assert!(receipt.outcome().contains("incomplete file coverage"));
    }
}

#[test]
fn creating_build_output_keeps_a_success_without_certifying_the_project() {
    check_files("target/out", false, true, false);
}

#[test]
fn removing_build_output_keeps_the_gap_in_starting_coverage() {
    check_files("build/out", true, false, false);
}

#[test]
fn ignored_output_does_not_invalidate_a_successful_check() {
    check_files("output/log", false, true, false);
}

#[test]
fn an_excluded_input_cannot_hide_an_unselected_source_rewrite() {
    check_files(".env", true, true, true);
}

#[test]
fn ignored_output_cannot_hide_an_unselected_source_rewrite() {
    check_files("output/log", true, true, true);
}

fn passing(kit: &Kit, applied: &IntegrationReceipt) {
    let (mut check, mut run) = checking(kit, applied);
    check.record(&run, &applied.destination).unwrap();
    run.status = Status::Succeeded;
    run.exit_code = Some(0);
    check.record(&run, &applied.destination).unwrap();
    assert!(matches!(
        kit.run(Act::Review {
            point: applied.point.clone()
        }),
        View::Review {
            current: true,
            check_current: true,
            ..
        }
    ));
}

#[test]
fn a_new_group_on_a_selected_file_invalidates_both_the_result_and_the_check() {
    let (mut kit, applied) = applied();
    passing(&kit, &applied);
    group_fixture::change(&kit.root.join("page"));
    kit.restart();
    let View::Review {
        current,
        check_current,
        recovery,
        ..
    } = kit.run(Act::Review { point: applied.point })
    else {
        panic!()
    };
    assert!(recovery.files[0].conflict.as_ref().unwrap().contains("group"));
    assert!(!current);
    assert!(!check_current);
}

#[test]
fn a_new_group_on_a_dependency_invalidates_only_the_check() {
    let (mut kit, applied) = applied();
    passing(&kit, &applied);
    group_fixture::change(&kit.root.join("source"));
    kit.restart();
    assert!(matches!(
        kit.run(Act::Review { point: applied.point }),
        View::Review {
            current: true,
            check_current: false,
            ..
        }
    ));
}

#[test]
fn a_new_group_on_a_later_file_stops_the_first_swap() {
    for recover in [false, true] {
        let kit = Kit::new(&[("a", b"before"), ("b", b"before")], 1);
        kit.edit(0, "a", "after");
        kit.edit(0, "b", "after");
        let action = if recover {
            let View::Receipt(saved) = kit.run(kit.all()) else {
                panic!()
            };
            Act::Recover {
                preview: kit.review(&saved.point).1.digest.unwrap(),
                point: saved.point,
            }
        } else {
            kit.all()
        };
        let mut calls = 0;
        let _ = kit.job(action).run(|| {
            calls += 1;
            if calls == 2 {
                group_fixture::change(&kit.root.join("b"));
            }
            true
        });
        assert!(calls >= 2);
        for path in ["a", "b"] {
            assert_eq!(
                fs::read_to_string(kit.root.join(path)).unwrap(),
                if recover { "after" } else { "before" }
            );
        }
    }
}

#[test]
fn old_fingerprints_without_a_group_stay_reviewable_but_cannot_claim_current() {
    for destination in [false, true] {
        let (mut kit, applied) = applied();
        passing(&kit, &applied);
        let folder = &applied.destination;
        let root = scope(folder);
        let head = compare::head(folder).unwrap();
        let snapshot = history::capture(&root, &kit.plan.registered, LOOK_LIMITS);
        let files: BTreeMap<_, _> = snapshot
            .files
            .iter()
            .map(|(path, file)| (path, file.digest()))
            .collect();
        let old = if destination {
            let places = Places::for_integration(&root, &kit.plan.registered).unwrap();
            fingerprint((&head, BTreeMap::from([("page", places.look("page").entry())])))
        } else {
            fingerprint((head, files, &snapshot.modes, &snapshot.folders))
        };
        let key = if destination {
            "$.destination_revision"
        } else {
            "$.check.files"
        };
        kit.keeper
            .open()
            .unwrap()
            .conn
            .execute(
                "UPDATE integrations SET receipt=json_set(receipt,?1,?2) WHERE point=?3",
                params![key, old, applied.point],
            )
            .unwrap();
        kit.restart();
        let View::Review {
            current,
            check_current,
            recovery,
            ..
        } = kit.run(Act::Review {
            point: applied.point.clone(),
        })
        else {
            panic!()
        };
        assert_eq!(current, !destination);
        assert!(!check_current);
        assert!(recovery.digest.is_some());
        assert_eq!(kit.recover(&applied.point).state, IntegrationState::Recovered);
    }
}

#[test]
fn new_files_use_the_group_of_the_destination_even_in_new_folders() {
    let kit = Kit::new(&[("page", b"original")], 1);
    kit.edit(0, "new/nested/page", "proposal");
    let View::Receipt(receipt) = kit.run(kit.all()) else {
        panic!()
    };
    passing(&kit, &receipt);
    group_fixture::change(&kit.root.join("new/nested/page"));
    let (_, recovery, current) = kit.review(&receipt.point);
    assert!(recovery.files[0].conflict.as_ref().unwrap().contains("group"));
    assert!(!current);
}

#[test]
fn a_group_only_source_change_expires_its_selection_before_apply() {
    let kit = Kit::new(&[("page", b"original")], 1);
    kit.edit(0, "page", "proposal");
    let action = kit.all();
    group_fixture::change(&kit.copy(0).join("page"));
    assert!(kit.job(action).run(|| true).is_err());
    assert_eq!(fs::read(kit.root.join("page")).unwrap(), b"original");
}
