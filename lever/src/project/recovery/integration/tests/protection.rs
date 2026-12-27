use super::*;
use crate::project::recovery::tests::staging;
use std::os::unix::fs::MetadataExt;

fn held(preview: &IntegrationPreview, path: &str) {
    assert!(preview.digest.is_none(), "{preview:?}");
    assert!(
        preview.files.iter().any(|file| {
            file.path == path
                && file
                    .conflict
                    .as_ref()
                    .is_some_and(|reason| reason.contains(".gitignore"))
        }),
        "{preview:?}"
    );
}

#[test]
fn choosing_just_the_first_hunk_cannot_make_the_rules_hide_themselves() {
    let before = b"foo\n# separator\nbar\n";
    let kit = Kit::new(&[(".gitignore", before)], 1);
    kit.edit(0, ".gitignore", ".gitignore\n# separator\n!.gitignore\n");
    let edits = kit.compare().changes;
    assert_eq!(edits.len(), 2);
    held(&kit.preview(&[edits[0].id.clone()]), ".gitignore");
    let View::Receipt(applied) = kit.run(kit.all()) else {
        panic!()
    };
    assert_eq!(applied.state, IntegrationState::Applied);
    assert_eq!(kit.recover(&applied.point).state, IntegrationState::Recovered);
    assert_eq!(fs::read(kit.root.join(".gitignore")).unwrap(), before);
}

#[test]
fn rules_from_one_copy_cannot_hide_a_chosen_file_from_another() {
    let kit = Kit::new(&[("docs/.gitignore", b"foo\n"), ("docs/page", b"start")], 2);
    kit.edit(0, "docs/.gitignore", "page\n");
    kit.edit(1, "docs/page", "proposal");
    let edits = kit.compare().changes;
    assert_eq!(edits.len(), 2);
    let selected: Vec<_> = edits.into_iter().map(|edit| edit.id).collect();
    held(&kit.preview(&selected), "docs/page");
    assert!(
        kit.job(Act::Apply {
            copies: kit.copies(),
            selected,
            preview: "forged".into(),
        })
        .run(|| true)
        .is_err()
    );
    assert_eq!(fs::read(kit.root.join("docs/page")).unwrap(), b"start");
    assert_eq!(fs::read(kit.root.join("docs/.gitignore")).unwrap(), b"foo\n");
}

#[test]
fn later_ignore_edits_cannot_combine_with_recovery_to_hide_the_file() {
    let kit = Kit::new(&[(".gitignore", b"foo\n# separator\nbar\n")], 1);
    kit.edit(0, ".gitignore", "foo\n# separator\n!.gitignore\n");
    let View::Receipt(applied) = kit.run(kit.all()) else {
        panic!()
    };
    let later = b".gitignore\n# separator\n!.gitignore\n";
    fs::write(kit.root.join(".gitignore"), later).unwrap();
    held(&kit.review(&applied.point).1, ".gitignore");
    assert_eq!(fs::read(kit.root.join(".gitignore")).unwrap(), later);
}

fn uncovered(name: &str, present: bool) {
    let mut kit = Kit::new(&[("chapter", b"before")], 1);
    kit.edit(0, "chapter", "after");
    let View::Receipt(applied) = kit.run(kit.all()) else {
        panic!()
    };
    let path = kit.root.join(name);
    let create = |value: &str| {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, value).unwrap();
    };
    if present {
        create("before");
    }
    let (mut check, mut run) = checking(&kit, &applied);
    check.record(&run, &applied.destination).unwrap();
    run.status = Status::Succeeded;
    run.exit_code = Some(0);
    check.record(&run, &applied.destination).unwrap();
    create("later");
    kit.restart();
    let snapshot = history::capture(&scope(&applied.destination), &kit.plan.registered, LOOK_LIMITS);
    assert!(!snapshot.is_partial());
    assert!(!snapshot.files.contains_key(Path::new(name)));
    assert!(snapshot.skipped.is_empty());
    let View::Review {
        receipt,
        current,
        check_current,
        ..
    } = kit.run(Act::Review { point: applied.point })
    else {
        panic!()
    };
    assert!(current);
    assert!(!check_current, "{name}");
    let saved = receipt.check.as_ref().unwrap();
    assert_eq!(saved.status, Status::Succeeded);
    assert_eq!(saved.files.is_none(), present);
    if present {
        assert!(receipt.outcome().contains("incomplete file coverage"));
    }
}

#[test]
fn an_excluded_build_file_cannot_certify_the_check_after_an_edit() {
    uncovered("BUILD", true);
}

#[test]
fn a_generated_directory_cannot_certify_the_check_after_an_edit() {
    uncovered("node_modules/dependency", true);
}

#[test]
fn a_protected_input_is_missing_coverage_without_becoming_part_of_turn_history() {
    uncovered(".env", true);
}

#[test]
fn adding_an_excluded_input_after_a_check_also_invalidates_it() {
    uncovered("file.pem", false);
}

#[test]
fn replacing_a_group_readable_file_never_grants_access_to_a_different_group() {
    for recover in [false, true] {
        let kit = Kit::new(&[("chapter", b"before")], 1);
        let path = kit.root.join("chapter");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
        kit.edit(0, "chapter", "after");
        let apply = kit.all();
        let action = if recover {
            let View::Receipt(applied) = kit.run(apply) else {
                panic!()
            };
            Act::Recover {
                preview: kit.review(&applied.point).1.digest.unwrap(),
                point: applied.point,
            }
        } else {
            apply
        };
        let before = fs::metadata(&path).unwrap();
        let contents = fs::read(&path).unwrap();
        staging::inherit_another_group(true);
        assert_ne!(staging::inherited(before.gid()), before.gid());
        let result = kit.job(action).run(|| true);
        staging::inherit_another_group(false);
        assert_eq!(fs::read(&path).unwrap(), contents);
        assert_eq!(fs::metadata(&path).unwrap().ino(), before.ino());
        let Err(reason) = result else { panic!() };
        assert!(reason.message().contains("group"), "{reason:?}");
    }
}

#[test]
fn a_deleted_file_cannot_be_recovered_under_a_different_group_after_restart() {
    let mut kit = Kit::new(&[("chapter", b"before")], 1);
    let path = kit.root.join("chapter");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
    fs::remove_file(kit.copy(0).join("chapter")).unwrap();
    let View::Receipt(applied) = kit.run(kit.all()) else {
        panic!()
    };
    kit.restart();
    let action = Act::Recover {
        preview: kit.review(&applied.point).1.digest.unwrap(),
        point: applied.point.clone(),
    };
    staging::inherit_another_group(true);
    let result = kit.job(action).run(|| true);
    staging::inherit_another_group(false);
    assert!(!path.exists());
    let Err(reason) = result else { panic!() };
    assert!(reason.message().contains("group"), "{reason:?}");
    assert_eq!(kit.review(&applied.point).0, applied);
    assert_eq!(kit.recover(&applied.point).state, IntegrationState::Recovered);
    assert_eq!(fs::read(&path).unwrap(), b"before");
    assert_eq!(fs::metadata(&path).unwrap().mode() & 0o777, 0o640);
}

#[test]
fn a_late_unselected_ignore_rule_cannot_hide_a_selection_during_the_first_swap() {
    let kit = Kit::new(
        &[
            (".gitignore", b"foo\n"),
            ("docs/.gitignore", b"!page\n"),
            ("docs/page", b"earlier"),
        ],
        2,
    );
    kit.edit(0, ".gitignore", "docs/page\n");
    kit.edit(1, "docs/page", "proposal");
    let action = kit.all();
    let mut calls = 0;
    let _ = kit.job(action).run(|| {
        calls += 1;
        if calls == 2 {
            fs::write(kit.root.join("docs/.gitignore"), "new rule\n").unwrap();
        }
        true
    });
    assert!(calls >= 2);
    assert_eq!(fs::read(kit.root.join(".gitignore")).unwrap(), b"foo\n");
    assert_eq!(fs::read(kit.root.join("docs/.gitignore")).unwrap(), b"new rule\n");
    assert_eq!(fs::read(kit.root.join("docs/page")).unwrap(), b"earlier");
}

#[test]
fn missing_or_changed_group_evidence_holds_the_recovery_for_review() {
    for deleted in [false, true] {
        let mut kit = Kit::new(&[("page", b"before")], 1);
        let path = kit.root.join("page");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
        if deleted {
            fs::remove_file(kit.copy(0).join("page")).unwrap();
        } else {
            kit.edit(0, "page", "after");
        }
        let View::Receipt(saved) = kit.run(kit.all()) else {
            panic!()
        };
        let earlier = kit.review(&saved.point).1.digest.unwrap();
        let sql = if deleted {
            "DELETE FROM restore_groups WHERE path='page'"
        } else {
            "UPDATE restore_groups SET group_id=group_id+1 WHERE path='page'"
        };
        assert_eq!(kit.keeper.open().unwrap().conn.execute(sql, []).unwrap(), 1);
        kit.restart();
        let (receipt, preview, _) = kit.review(&saved.point);
        assert_eq!(receipt, saved);
        assert!(preview.digest.is_none());
        assert!(preview.files[0].conflict.as_ref().unwrap().contains("group"));
        assert!(
            kit.job(Act::Recover {
                point: saved.point,
                preview: earlier
            })
            .run(|| true)
            .is_err()
        );
        assert_eq!(fs::read_to_string(path).ok().as_deref(), (!deleted).then_some("after"));
    }
}

#[test]
fn undoing_nested_rules_retraces_the_safe_intermediate_states() {
    let kit = Kit::new(
        &[
            (".gitignore", b"docs/page\n"),
            ("docs/.gitignore", b"!page\n"),
            ("docs/page", b"earlier"),
        ],
        1,
    );
    kit.edit(0, ".gitignore", "unused\n");
    kit.edit(0, "docs/.gitignore", "temp\n");
    kit.edit(0, "docs/page", "proposal");
    let View::Receipt(applied) = kit.run(kit.all()) else {
        panic!()
    };
    assert_eq!(applied.state, IntegrationState::Applied);
    assert_eq!(applied.written.len(), 3);
    assert_eq!(kit.recover(&applied.point).state, IntegrationState::Recovered);
    assert_eq!(fs::read(kit.root.join(".gitignore")).unwrap(), b"docs/page\n");
    assert_eq!(fs::read(kit.root.join("docs/.gitignore")).unwrap(), b"!page\n");
    assert_eq!(fs::read(kit.root.join("docs/page")).unwrap(), b"earlier");
}
