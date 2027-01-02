use super::repository::{at, delegate, git, put};
use super::{Fixture, ProjectCopy, folder, fs, request, symlink};
use crate::project::copies::removal::{self, Approved, Inspection, Outcome, Plan};
use crowbar_protocol::lever::{CopyReview, CopyWork, ReviewCopies, ReviewedCopy};
use proptest::prelude::*;
use std::path::Path;

pub(in crate::project::copies) fn made(fixture: &Fixture) -> ProjectCopy {
    fixture.made(&request(), folder(&fixture.source)).unwrap()
}

pub(super) fn plan(copies: &[&ProjectCopy]) -> Plan {
    let rows = copies
        .iter()
        .map(|copy| ReviewedCopy {
            chosen: None,
            copy: (*copy).clone(),
            used_by: None,
            group: None,
            bytes: None,
            work: CopyWork::Unchecked,
            blocked: None,
        })
        .collect();
    let review = CopyReview {
        target: ReviewCopies::Group { group: "group".into() },
        copies: rows,
        before: None,
        confirmation: None,
        discard: false,
    };
    Plan {
        review,
        users: vec![vec![]; copies.len()],
        parents: vec![],
        used: vec![false; copies.len()],
        prepared_only: Default::default(),
    }
}

fn inspect(review: CopyReview) -> Inspection {
    use crate::project::copies::removal::{Check, inspect};
    inspect(review, &Check::new(&[]), |_| None)
}

pub(in crate::project::copies) fn remove(approved: &[Approved]) -> Vec<Outcome> {
    removal::remove(approved, &[])
}

fn checked(copy: &ProjectCopy) -> ReviewedCopy {
    let Inspection { mut review, .. } = inspect(plan(&[copy]).review);
    let row = review.copies.remove(0);
    assert_eq!(row.blocked, None);
    row
}

pub(in crate::project::copies) fn approved(copies: &[&ProjectCopy]) -> Vec<Approved> {
    let plan = plan(copies);
    let inspection = inspect(plan.review.clone());
    assert!(
        inspection.review.copies.iter().all(|row| row.blocked.is_none()),
        "{inspection:?}"
    );
    plan.approved(&inspection.seals).unwrap()
}

pub(super) fn work(copy: &ProjectCopy) -> (Vec<String>, Vec<String>) {
    match checked(copy).work {
        CopyWork::Clean => (vec![], vec![]),
        CopyWork::Unique {
            edits,
            paths,
            commits,
            revisions,
        } => {
            assert_eq!((edits, commits), (paths.len() as u64, revisions.len() as u64));
            (paths, revisions)
        }
        other => panic!("{other:?}"),
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(24))]
    #[test]
    fn a_plain_file_is_unique_unless_its_contents_and_executable_bit_exist_in_the_project(
        original in proptest::option::of(prop::collection::vec(any::<u8>(), 0..100)),
        bytes in prop::collection::vec(any::<u8>(), 0..100),
        same in any::<bool>(),
        executable in any::<bool>()
    ) {
        use std::os::unix::fs::PermissionsExt;
        let fixture = Fixture::new();
        let copy = made(&fixture);
        let contents = if same { original.as_ref().unwrap_or(&bytes) } else { &bytes };
        if let Some(original) = &original {
            put(&fixture.source, "extra", original);
        }
        put(at(&copy), "extra", contents);
        if executable {
            fs::set_permissions(at(&copy).join("extra"), fs::Permissions::from_mode(0o755)).unwrap();
        }
        let expected = original.as_ref() != Some(contents) || executable;
        prop_assert_eq!(checked(&copy).work.unique(), expected);
        let approved = approved(&[&copy]);
        put(at(&copy), "late", &bytes);
        prop_assert!(matches!(remove(&approved).as_slice(), [Outcome::Kept(_)]));
        prop_assert_eq!(fs::read(at(&copy).join("late")).unwrap(), bytes);
        prop_assert_eq!(fs::read(fixture.source.join("extra")).ok(), original);
    }
}

#[test]
fn a_link_in_a_copy_is_named_and_only_the_link_goes() {
    let fixture = Fixture::new();
    let copy = made(&fixture);
    symlink(&fixture.source, at(&copy).join("outside")).unwrap();
    assert_eq!(work(&copy).0, ["outside"]);
    assert!(matches!(remove(&approved(&[&copy])).as_slice(), [Outcome::Removed]));
    fixture.empty();
}

#[test]
fn the_whole_group_is_kept_if_one_member_changed_or_was_replaced() {
    let fixture = Fixture::new();
    let first = made(&fixture);
    let second = made(&fixture);
    let entries = approved(&[&first, &second]);
    let saved = fixture.root.join("save");
    fs::rename(at(&second), &saved).unwrap();
    for replacement in ["folder", "link", "file"] {
        match replacement {
            "folder" => put(at(&second), "mine", "mine"),
            "link" => symlink(&fixture.source, at(&second)).unwrap(),
            _ => fs::write(at(&second), "mine").unwrap(),
        }
        let check = inspect(plan(&[&second]).review);
        assert!(check.review.copies[0].blocked.as_ref().unwrap().contains("replaced"));
        assert!(
            remove(&entries)
                .iter()
                .all(|outcome| matches!(outcome, Outcome::Kept(_)))
        );
        assert_eq!(fs::read(at(&first).join("page")).unwrap(), b"original");
        assert_eq!(fs::read(saved.join("page")).unwrap(), b"original");
        assert_eq!(fs::read(fixture.source.join("page")).unwrap(), b"original");
        match replacement {
            "folder" => {
                assert_eq!(fs::read(at(&second).join("mine")).unwrap(), b"mine");
                fs::remove_dir_all(at(&second)).unwrap();
            }
            _ => fs::remove_file(at(&second)).unwrap(),
        }
    }
    fs::rename(&saved, at(&second)).unwrap();
    put(at(&second), "page", "finished later");
    assert!(
        remove(&entries)
            .iter()
            .all(|outcome| matches!(outcome, Outcome::Kept(_)))
    );
    assert_eq!(fs::read(at(&second).join("page")).unwrap(), b"finished later");
    assert!(
        remove(&approved(&[&first, &second]))
            .iter()
            .all(|outcome| matches!(outcome, Outcome::Removed))
    );
    fixture.empty();
}

#[test]
fn an_erased_group_member_stays_removed_if_another_changed_before_restart() {
    let fixture = Fixture::new();
    let first = made(&fixture);
    let second = made(&fixture);
    let entries = approved(&[&first, &second]);
    assert!(matches!(remove(&entries[..1]).as_slice(), [Outcome::Removed]));
    put(at(&second), "page", "late work");
    assert!(matches!(
        remove(&entries).as_slice(),
        [Outcome::Removed, Outcome::Kept(_)]
    ));
    assert!(!at(&first).exists());
    assert_eq!(fs::read(at(&second).join("page")).unwrap(), b"late work");
}

#[test]
fn a_missing_folder_clears_only_while_gone_and_interrupted_steps_resume_by_exact_identity() {
    for phase in ["missing", "review"] {
        let fixture = Fixture::new();
        let copy = made(&fixture);
        let entries = approved(&[&copy]);
        let nonce = &entries[0].removal.nonce;
        let staged = at(&copy).with_file_name(format!(".{phase}-{nonce}"));
        fs::rename(at(&copy), &staged).unwrap();
        if phase == "missing" {
            assert_eq!(checked(&copy).work, CopyWork::Missing);
            let was_missing = approved(&[&copy]);
            fs::rename(&staged, at(&copy)).unwrap();
            assert!(matches!(remove(&was_missing).as_slice(), [Outcome::Kept(_)]));
            assert!(at(&copy).join("page").exists());
            fs::remove_dir_all(at(&copy)).unwrap();
            assert!(matches!(remove(&was_missing).as_slice(), [Outcome::Removed]));
        } else {
            assert!(matches!(remove(&entries).as_slice(), [Outcome::Removed]));
        }
        assert!(matches!(remove(&entries).as_slice(), [Outcome::Removed]));
        fixture.empty();
    }
}

fn save(root: &Path, name: &str) -> String {
    git(root, &["add", "-A"]);
    git(root, &["commit", "-q", "-m", name]);
    git(root, &["rev-parse", "HEAD"])
}

#[test]
fn ignored_builds_charge_disk_space_but_edits_and_staged_work_are_named() {
    let fixture = Fixture::repository();
    put(&fixture.source, ".gitignore", "target/\n");
    put(&fixture.source, "target/tracked", "initial");
    fixture.commit("start");
    let copy = made(&fixture);
    let root = at(&copy);
    let before = checked(&copy);
    assert_eq!(before.work, CopyWork::Clean);
    put(root, "target/build", vec![99_u8; 256 * 1024]);
    let after = checked(&copy);
    assert_eq!(after.work, CopyWork::Clean);
    assert!(after.bytes.unwrap() > before.bytes.unwrap());
    put(root, "target/tracked", "changed");
    put(root, "page", "staged");
    git(root, &["add", "page"]);
    put(root, "page", "original");
    put(root, "untracked", "new");
    assert_eq!(work(&copy).0, ["page", "target/tracked", "untracked"]);
    assert!(matches!(remove(&approved(&[&copy])).as_slice(), [Outcome::Removed]));
    fixture.empty();
}

#[test]
fn detached_packed_and_abandoned_commits_are_unique_until_reachable_in_the_project() {
    let fixture = Fixture::repository();
    let original = fixture.commit("start");
    let copy = made(&fixture);
    let root = at(&copy);
    put(root, "page", "mine");
    let first = save(root, "first");
    git(root, &["branch", "saved"]);
    git(root, &["switch", "-q", "--detach", &original]);
    put(root, "page", "elsewhere");
    let second = save(root, "second");
    git(root, &["reset", "--hard", &original]);
    git(root, &["repack", "-ad"]);
    let mut commits = vec![first.clone(), second.clone()];
    commits.sort();
    assert_eq!(work(&copy), (vec![], commits));
    git(&fixture.source, &["fetch", "-q", root.to_str().unwrap(), "saved:kept"]);
    assert_eq!(work(&copy), (vec![], vec![second]));
    git(&fixture.source, &["branch", "-D", "kept"]);
    assert!(work(&copy).1.contains(&first));
}

#[test]
fn a_shallow_project_can_switch_branches_and_amend_without_losing_its_copys_history() {
    let fixture = Fixture::repository();
    fixture.commit("outside the clone");
    let boundary = fixture.commit("last included");
    let project = fixture.root.join("shallow");
    let url = format!("file://{}", fixture.source.display());
    git(&fixture.root, &["clone", "-q", "--depth=1", &url, "shallow"]);
    assert_eq!(git(&project, &["rev-parse", "--is-shallow-repository"]), "true");
    git(&project, &["switch", "-qc", "topic"]);
    put(&project, "page", "only on topic");
    let original = save(&project, "on topic");
    let copy = fixture.made(&request(), folder(&project)).unwrap();
    let clean = approved(&[&copy]);
    git(&project, &["switch", "-q", "main"]);
    assert_eq!(work(&copy), (vec![], vec![]));
    put(&project, ".git/shallow.lock", "");
    assert!(inspect(plan(&[&copy]).review).review.copies[0].blocked.is_some());
    fs::remove_file(project.join(".git/shallow.lock")).unwrap();
    git(&project, &["switch", "-q", "topic"]);
    git(&project, &["commit", "-q", "--amend", "-m", "replacement"]);
    assert_eq!(work(&copy), (vec![], vec![original]));
    assert!(matches!(remove(&clean).as_slice(), [Outcome::Kept(_)]));
    let shallow = project.join(".git/shallow");
    assert_eq!(fs::read_to_string(&shallow).unwrap().trim(), boundary);
    fs::remove_file(shallow).unwrap();
    assert!(inspect(plan(&[&copy]).review).review.copies[0].blocked.is_some());
}

#[test]
fn a_pending_project_reference_cannot_make_a_copys_only_commit_safe_to_discard() {
    let fixture = Fixture::repository();
    fixture.commit("start");
    let copy = made(&fixture);
    let root = at(&copy);
    put(root, "page", "unique");
    let id = save(root, "only here");
    git(&fixture.source, &["fetch", "-q", root.to_str().unwrap(), "HEAD"]);
    assert_eq!(work(&copy).1, std::slice::from_ref(&id));
    put(&fixture.source, ".git/refs/heads/topic.lock", format!("{id}\n"));
    let check = inspect(plan(&[&copy]).review);
    assert!(check.review.copies[0].blocked.is_some(), "{check:?}");
    fs::remove_file(fixture.source.join(".git/refs/heads/topic.lock")).unwrap();
    assert_eq!(work(&copy).1, [id]);
}

#[test]
fn a_snapshot_of_uncommitted_work_is_only_unique_if_the_project_loses_it() {
    let fixture = Fixture::repository();
    fixture.commit("start");
    put(&fixture.source, "page", "before");
    put(&fixture.source, "notes", "my notes");
    let copy = made(&fixture);
    assert_eq!(checked(&copy).work, CopyWork::Clean);
    fs::remove_file(fixture.source.join("notes")).unwrap();
    put(&fixture.source, "page", "original");
    assert_eq!(work(&copy), (vec!["notes".into(), "page".into()], vec![]));
}

#[test]
fn only_the_recorded_start_snapshot_is_exempt_and_its_files_are_still_protected() {
    for unborn in [false, true] {
        let fixture = Fixture::repository();
        if !unborn {
            fixture.commit("start");
        }
        put(&fixture.source, "draft", "early text");
        let copy = fixture.made(&request(), delegate(&fixture.source)).unwrap();
        let root = at(&copy);
        let start = git(root, &["rev-parse", "lever-start"]);
        assert_eq!(
            copy.git.as_ref().unwrap().start_revision.as_deref(),
            Some(start.as_str())
        );
        assert_eq!(checked(&copy).work, CopyWork::Clean);
        fs::remove_file(fixture.source.join("draft")).unwrap();
        fs::remove_file(root.join("draft")).unwrap();
        assert_eq!(work(&copy), (vec!["draft".to_owned()], vec![]));
        put(root, "another", "other");
        let abandoned = save(root, "The files this copy started with");
        git(root, &["update-ref", "refs/lever-start", &abandoned]);
        assert_eq!(work(&copy).1, [abandoned]);
        assert!(matches!(remove(&approved(&[&copy])).as_slice(), [Outcome::Removed]));
        fixture.empty();
    }
}

#[test]
fn a_copy_made_before_start_revisions_were_recorded_keeps_its_unidentified_snapshot() {
    let fixture = Fixture::repository();
    fixture.commit("start");
    put(&fixture.source, "notes", "initial draft");
    let copy = fixture.made(&request(), delegate(&fixture.source)).unwrap();
    let start = git(at(&copy), &["rev-parse", "lever-start"]);
    let mut stored = serde_json::to_value(&copy).unwrap();
    stored["git"].as_object_mut().unwrap().remove("start_revision").unwrap();
    let old = serde_json::from_value(stored).unwrap();
    assert_eq!(work(&old).1, [start]);
    assert_eq!(checked(&copy).work, CopyWork::Clean);
    fs::remove_file(fixture.source.join("notes")).unwrap();
    assert_eq!(work(&old).0, ["notes"]);
}

#[test]
fn an_ignored_read_only_build_directory_can_be_removed() {
    use std::os::unix::fs::PermissionsExt;
    let fixture = Fixture::repository();
    put(&fixture.source, ".gitignore", "/out/\n");
    fixture.commit("start");
    let copy = made(&fixture);
    put(at(&copy), "out/mod/file", "built");
    fs::set_permissions(at(&copy).join("out/mod"), fs::Permissions::from_mode(0o555)).unwrap();
    assert_eq!(checked(&copy).work, CopyWork::Clean);
    assert!(matches!(remove(&approved(&[&copy])).as_slice(), [Outcome::Removed]));
    fixture.empty();
}

#[test]
fn hooks_written_in_a_copy_need_a_discard_decision_including_edits_to_the_sample() {
    let fixture = Fixture::repository();
    fixture.commit("start");
    let copy = made(&fixture);
    let root = at(&copy);
    assert_eq!(work(&copy), (vec![], vec![]));
    let hooks = [
        ".git/hooks/README.sample",
        ".git/hooks/helpers/check",
        ".git/hooks/pre-commit",
    ];
    for hook in hooks {
        put(root, hook, "local script");
    }
    assert_eq!(work(&copy).0, hooks);
    put(&fixture.source, hooks[2], "local script");
    assert_eq!(work(&copy).0, hooks[..2]);
}

#[test]
fn ignored_dependency_builds_can_hold_submodules_but_must_keep_external_worktrees() {
    let fixture = Fixture::repository();
    put(&fixture.source, ".gitignore", "/build/\n");
    fixture.commit("start");
    let copy = made(&fixture);
    let root = at(&copy);
    let library = root.join("build/_deps/lib-src");
    let source = fixture.source.to_str().unwrap();
    git(root, &["clone", "-q", source, library.to_str().unwrap()]);
    git(
        &library,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            "-q",
            source,
            "dep",
        ],
    );
    assert!(library.join(".git/modules/dep/HEAD").exists());
    for branch in [
        "objects",
        "refs",
        "worktrees/topic",
        "worktrees/example/commondir",
        "worktrees/example/gitdir",
        "nested/objects/topic",
        "nested/refs/topic",
        "nested/worktrees/example/0",
        "nested/worktrees/example/commondir",
        "nested/worktrees/example/gitdir",
    ] {
        git(&library.join("dep"), &["branch", branch]);
    }
    git(
        &library.join("dep"),
        &["-c", "core.preferSymlinkRefs=true", "switch", "-qc", "preferred"],
    );
    assert!(library.join(".git/modules/dep/HEAD").is_symlink());
    assert_eq!(git(root, &["status", "--porcelain"]), "");
    assert_eq!(work(&copy), (vec![], vec![]));
    let decision = approved(&[&copy]);
    let other = fixture.root.join("external");
    git(
        &library.join("dep"),
        &["worktree", "add", "-q", "--detach", other.to_str().unwrap()],
    );
    put(&other, "page", "private change");
    let commit = save(&other, "local work");
    let check = inspect(plan(&[&copy]).review);
    assert!(
        check.review.copies[0]
            .blocked
            .as_ref()
            .is_some_and(|s| s.contains("worktree"))
    );
    assert!(matches!(remove(&decision).as_slice(), [Outcome::Kept(_)]));
    assert_eq!(git(&other, &["rev-parse", "HEAD"]), commit);
    assert_eq!(git(&other, &["show", "HEAD:page"]), "private change");
}

#[test]
fn an_external_worktree_needs_the_bare_repository_in_an_ignored_build_cache() {
    let fixture = Fixture::repository();
    put(&fixture.source, ".gitignore", "/build/\n");
    fixture.commit("start");
    let copy = made(&fixture);
    let root = at(&copy);
    let cache = root.join("build/worktrees");
    git(
        root,
        &[
            "clone",
            "--bare",
            "-q",
            fixture.source.to_str().unwrap(),
            cache.to_str().unwrap(),
        ],
    );
    let decision = approved(&[&copy]);
    let linked = fixture.root.join("external");
    git(&cache, &["worktree", "add", "-q", "--detach", linked.to_str().unwrap()]);
    put(&linked, "page", "private work");
    let commit = save(&linked, "only in this worktree");
    assert_eq!(git(root, &["status", "--porcelain"]), "");
    let protected = || {
        let check = inspect(plan(&[&copy]).review);
        assert!(
            check.review.copies[0]
                .blocked
                .as_ref()
                .is_some_and(|s| s.contains("worktree")),
            "{check:?}"
        );
        assert_eq!(git(&linked, &["show", "HEAD:page"]), "private work");
    };
    protected();
    for name in ["objects", "refs"] {
        fs::create_dir(root.join("build").join(name)).unwrap();
    }
    protected();
    for name in ["objects", "refs"] {
        fs::remove_dir(root.join("build").join(name)).unwrap();
    }
    fs::rename(cache.join("HEAD"), cache.join("saved")).unwrap();
    protected();
    fs::rename(cache.join("saved"), cache.join("HEAD")).unwrap();
    let registration = cache.join("worktrees/external");
    let alias = commit.to_ascii_uppercase();
    symlink("../..", registration.join(&alias)).unwrap();
    let pointer = if registration.join(&commit).is_symlink() {
        &commit
    } else {
        &alias
    };
    put(&registration, "commondir", format!("{pointer}\n"));
    protected();
    fs::rename(registration.join(&alias), registration.join(format!("{alias} "))).unwrap();
    put(&registration, "commondir", format!("{pointer} \n"));
    protected();
    put(&registration, "commondir", "../..\n");
    fs::remove_file(registration.join(format!("{alias} "))).unwrap();
    for name in ["objects", "refs"] {
        let original = cache.join(name);
        let saved = root.join("build").join(format!("saved-{name}"));
        fs::rename(&original, &saved).unwrap();
        symlink(&saved, &original).unwrap();
        protected();
        fs::remove_file(&original).unwrap();
        fs::rename(&saved, &original).unwrap();
    }
    for (name, saved, target) in [
        ("worktrees/external", "admin/external", "../admin/external"),
        ("worktrees", "layout", "layout"),
    ] {
        let original = cache.join(name);
        let saved = cache.join(saved);
        fs::create_dir_all(saved.parent().unwrap()).unwrap();
        fs::rename(&original, &saved).unwrap();
        symlink(target, &original).unwrap();
        protected();
        fs::remove_file(&original).unwrap();
        fs::rename(&saved, &original).unwrap();
    }
    assert!(matches!(remove(&decision).as_slice(), [Outcome::Kept(_)]));
    assert_eq!(git(&linked, &["rev-parse", "HEAD"]), commit);
    assert_eq!(git(&linked, &["show", "HEAD:page"]), "private work");
}

#[test]
fn a_tracked_bare_repository_fixture_without_a_worktree_registration_can_go() {
    use crowbar_protocol::lever::CopyStart;
    let fixture = Fixture::repository();
    let sample = fixture.source.join("fixtures/book.git");
    put(&sample, "HEAD", "ref: refs/heads/main\n");
    put(&sample, "objects/info/list", "test data");
    put(&sample, "refs/heads/main", "test reference");
    put(&sample, "worktrees/example/data", "test file");
    let mut ask = request();
    ask.start = CopyStart::Revision(fixture.commit("tracked example"));
    let copy = fixture.made(&ask, folder(&fixture.source)).unwrap();
    assert!(at(&copy).join("fixtures/book.git/worktrees/example/data").exists());
    assert_eq!(checked(&copy).work, CopyWork::Clean);
    assert!(matches!(remove(&approved(&[&copy])).as_slice(), [Outcome::Removed]));
    assert_eq!(fs::read(sample.join("worktrees/example/data")).unwrap(), b"test file");
}

#[test]
fn a_repository_that_isnt_build_output_keeps_its_submodules() {
    for path in [".git/modules/lib/HEAD", "library/.git/modules/lib/HEAD"] {
        let fixture = Fixture::repository();
        fixture.commit("start");
        let copy = made(&fixture);
        put(at(&copy), path, "ref: refs/heads/main\n");
        let check = inspect(plan(&[&copy]).review);
        assert!(
            check.review.copies[0]
                .blocked
                .as_ref()
                .is_some_and(|s| s.contains("submodule"))
        );
    }
}

#[test]
fn a_linked_git_hook_is_named_and_its_target_is_kept() {
    let fixture = Fixture::repository();
    fixture.commit("start");
    let copy = made(&fixture);
    let hook = ".git/hooks/pre-commit";
    fs::create_dir_all(at(&copy).join(".git/hooks")).unwrap();
    symlink(fixture.source.join("page"), at(&copy).join(hook)).unwrap();
    assert_eq!(work(&copy).0, [hook]);
    assert!(matches!(remove(&approved(&[&copy])).as_slice(), [Outcome::Removed]));
    assert_eq!(fs::read(fixture.source.join("page")).unwrap(), b"original");
}

#[test]
fn a_linked_worktree_created_in_a_plain_copy_keeps_its_repository() {
    let fixture = Fixture::new();
    let copy = made(&fixture);
    let root = at(&copy);
    git(root, &["init", "-q"]);
    save(root, "start");
    let approved = approved(&[&copy]);
    let linked = fixture.root.join("another");
    git(root, &["worktree", "add", "-q", "--detach", linked.to_str().unwrap()]);
    let check = inspect(plan(&[&copy]).review);
    assert!(
        check.review.copies[0]
            .blocked
            .as_ref()
            .is_some_and(|reason| reason.contains("worktree"))
    );
    assert!(matches!(remove(&approved).as_slice(), [Outcome::Kept(_)]));
    assert_eq!(git(&linked, &["show", "HEAD:page"]), "original");
}

#[test]
fn a_linked_worktree_outside_the_copy_still_needs_its_git_folder() {
    let fixture = Fixture::repository();
    fixture.commit("start");
    let copy = made(&fixture);
    let decision = approved(&[&copy]);
    let other = fixture.root.join("another");
    git(
        at(&copy),
        &["worktree", "add", "-q", "--detach", other.to_str().unwrap()],
    );
    put(&other, "draft", "a branch of my own");
    let check = inspect(plan(&[&copy]).review);
    assert!(check.review.copies[0].blocked.as_ref().unwrap().contains("worktree"));
    assert!(matches!(remove(&decision).as_slice(), [Outcome::Kept(_)]));
    assert_eq!(git(&other, &["show", "HEAD:page"]), "original");
    assert_eq!(fs::read(other.join("draft")).unwrap(), b"a branch of my own");
}

#[test]
fn staged_deletions_tracked_ignored_files_and_changed_source_work_need_a_fresh_review() {
    let fixture = Fixture::repository();
    put(&fixture.source, ".gitignore", "page\n");
    fixture.commit("start");
    let copy = fixture.made(&request(), delegate(&fixture.source)).unwrap();
    let root = at(&copy);
    git(root, &["rm", "--cached", "-q", "page"]);
    assert_eq!(work(&copy).0, ["page"]);
    git(root, &["reset", "-q", "HEAD", "--", "page"]);
    put(root, "draft", "shared");
    put(&fixture.source, "draft", "shared");
    assert_eq!(checked(&copy).work, CopyWork::Clean);
    let reviewed = approved(&[&copy]);
    fs::remove_file(fixture.source.join("draft")).unwrap();
    assert!(matches!(remove(&reviewed).as_slice(), [Outcome::Kept(_)]));
    assert_eq!(fs::read(root.join("draft")).unwrap(), b"shared");
    assert_eq!(work(&copy).0, ["draft"]);
}

#[test]
fn a_link_in_place_of_the_copies_folder_cannot_redirect_a_review_or_removal() {
    let fixture = Fixture::new();
    let copy = made(&fixture);
    let entries = approved(&[&copy]);
    let parent = at(&copy).parent().unwrap();
    let original = fixture.root.join("elsewhere");
    fs::rename(parent, &original).unwrap();
    symlink(&original, parent).unwrap();
    let check = inspect(plan(&[&copy]).review);
    assert!(check.review.copies[0].blocked.is_some());
    assert!(matches!(remove(&entries).as_slice(), [Outcome::Kept(_)]));
    assert_eq!(fs::read(original.join(&copy.id).join("page")).unwrap(), b"original");
    assert_eq!(fs::read_link(parent).unwrap(), original);
}

#[test]
fn a_link_to_other_git_metadata_blocks_inspection_and_keeps_the_entire_copy() {
    let fixture = Fixture::repository();
    fixture.commit("start");
    let copy = made(&fixture);
    let entries = approved(&[&copy]);
    let admin = at(&copy).join(".git");
    let saved = fixture.root.join("saved");
    fs::rename(&admin, &saved).unwrap();
    symlink(fixture.source.join(".git"), &admin).unwrap();
    let check = inspect(plan(&[&copy]).review);
    assert!(check.review.copies[0].blocked.is_some());
    assert!(matches!(remove(&entries).as_slice(), [Outcome::Kept(_)]));
    assert_eq!(fs::read_link(&admin).unwrap(), fixture.source.join(".git"));
    assert_eq!(git(&fixture.source, &["show", "HEAD:page"]), "original");
    assert!(saved.join("HEAD").exists());
}

#[test]
fn disk_use_counts_hard_links_once_and_removal_leaves_links_in_other_folders_alone() {
    let fixture = Fixture::new();
    let copy = made(&fixture);
    let root = at(&copy);
    put(root, "build", vec![7; 64 * 1024]);
    let before = checked(&copy).bytes;
    fs::hard_link(root.join("build"), root.join("another")).unwrap();
    fs::hard_link(root.join("page"), fixture.root.join("keep")).unwrap();
    assert_eq!(checked(&copy).bytes, before);
    assert!(matches!(remove(&approved(&[&copy])).as_slice(), [Outcome::Removed]));
    assert_eq!(fs::read(fixture.root.join("keep")).unwrap(), b"original");
    fixture.empty();
}

#[test]
fn an_interrupted_review_update_keeps_its_only_backups_even_after_removal_was_approved() {
    let fixture = Fixture::repository();
    fixture.commit("start");
    let copy = made(&fixture);
    let decision = approved(&[&copy]);
    put(at(&copy), ".git/lever-update/0", "draft");
    put(at(&copy), ".git/index.lock", "");
    put(at(&copy), ".git/HEAD.lock", "");
    let branch = &copy.git.as_ref().unwrap().branch;
    put(at(&copy), format!(".git/refs/heads/{branch}.lock"), "");
    let check = inspect(plan(&[&copy]).review);
    let blocked = &check.review.copies[0].blocked;
    assert!(
        blocked.as_ref().is_some_and(|reason| reason.contains("review update")),
        "{blocked:?}"
    );
    assert!(matches!(remove(&decision).as_slice(), [Outcome::Kept(_)]));
    assert_eq!(fs::read(at(&copy).join(".git/lever-update/0")).unwrap(), b"draft");
}
