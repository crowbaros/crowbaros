use super::*;

fn held(kit: &Kit) {
    let selected: Vec<_> = kit.compare().changes.into_iter().map(|change| change.id).collect();
    let preview = kit.preview(&selected);
    assert!(preview.digest.is_none(), "{preview:?}");
    assert!(
        preview
            .files
            .iter()
            .any(|file| file.conflict.as_ref().is_some_and(|why| why.contains("Git")))
    );
    assert!(
        kit.job(Act::Apply {
            copies: kit.copies(),
            selected,
            preview: "unconfirmed".into(),
        })
        .run(|| true)
        .is_err()
    );
}

#[test]
fn a_new_head_must_leave_the_destination_accessible_for_recovery() {
    for dir in ["", "docs"] {
        let kit = Kit::new(&[("page", b"before")], 1);
        let path = Path::new(dir).join("HEAD");
        kit.edit(0, path.to_str().unwrap(), "draft");
        for name in ["objects", "refs"] {
            fs::create_dir_all(kit.root.join(dir).join(name)).unwrap();
        }
        held(&kit);
        assert!(!kit.root.join(path).exists());
    }
}

#[test]
fn creating_a_parent_directory_must_not_complete_git_metadata() {
    for (present, missing) in [("objects", "refs"), ("refs", "objects")] {
        let kit = Kit::new(&[("page", b"before")], 1);
        kit.edit(0, &format!("docs/{missing}/page"), "draft");
        let docs = kit.root.join("docs");
        fs::create_dir_all(docs.join(present)).unwrap();
        fs::write(docs.join("HEAD"), "mine").unwrap();
        held(&kit);
        assert_eq!(fs::read(docs.join("HEAD")).unwrap(), b"mine");
        assert!(!docs.join(missing).exists());
    }
}

#[test]
fn two_safe_copies_cannot_complete_git_metadata_together() {
    let kit = Kit::new(&[("page", b"before")], 2);
    kit.edit(0, "HEAD", "draft");
    kit.edit(1, "objects/page", "text");
    kit.edit(1, "refs/page", "text");
    held(&kit);
    assert_eq!(fs::read_dir(&kit.root).unwrap().count(), 1);
}

#[test]
fn new_directories_just_before_the_head_swap_leave_the_project_usable() {
    let kit = Kit::new(&[("page", b"before")], 1);
    kit.edit(0, "HEAD", "draft");
    let action = kit.all();
    let mut calls = 0;
    let _ = kit.job(action).run(|| {
        calls += 1;
        if calls == 2 {
            for dir in ["objects", "refs"] {
                fs::create_dir(kit.root.join(dir)).unwrap();
            }
        }
        true
    });
    assert!(calls >= 2);
    assert!(!kit.root.join("HEAD").exists());
    assert_eq!(fs::read(kit.root.join("page")).unwrap(), b"before");
}

#[test]
fn recovery_cannot_recreate_a_head_that_would_complete_git_metadata() {
    let kit = Kit::new(&[("docs/HEAD", b"draft")], 1);
    fs::remove_file(kit.copy(0).join("docs/HEAD")).unwrap();
    let View::Receipt(saved) = kit.run(kit.all()) else {
        panic!()
    };
    let stale = kit.review(&saved.point).1.digest.unwrap();
    for dir in ["objects", "refs"] {
        fs::create_dir(kit.root.join("docs").join(dir)).unwrap();
    }
    let (_, recovery, _) = kit.review(&saved.point);
    assert!(recovery.digest.is_none());
    assert!(recovery.files[0].conflict.as_ref().unwrap().contains("Git"));
    assert!(
        kit.job(Act::Recover {
            point: saved.point,
            preview: stale
        })
        .run(|| true)
        .is_err()
    );
    assert!(!kit.root.join("docs/HEAD").exists());
}

#[test]
fn adding_a_head_alone_still_allows_recovery() {
    let kit = Kit::new(&[("page", b"before")], 1);
    kit.edit(0, "docs/HEAD", "draft");
    let View::Receipt(saved) = kit.run(kit.all()) else {
        panic!()
    };
    assert_eq!(saved.state, IntegrationState::Applied);
    assert!(kit.review(&saved.point).2);
    assert_eq!(kit.recover(&saved.point).state, IntegrationState::Recovered);
    assert!(!kit.root.join("docs/HEAD").exists());
}
