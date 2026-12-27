use super::repository::{at, delegate, git, put};
use super::*;
use proptest::prelude::*;

struct Review {
    fixture: Fixture,
    initial: ProjectCopy,
    fix: CreateProjectCopy,
    first: String,
    base: String,
}

impl Review {
    fn new() -> Self {
        Self::with_source(|_| {})
    }

    fn with_source(prepare: impl FnOnce(&Path)) -> Self {
        let fixture = Fixture::repository();
        let root = &fixture.source;
        put(root, ".gitignore", "/target/\n");
        let base = fixture.commit("base");
        prepare(root);
        put(root, "page", "first");
        put(root, "old", "old");
        let first = fixture.commit("change");
        let mut ask = request();
        ask.compare_with = Some(base.clone());
        let initial = fixture.made(&ask, delegate(root)).unwrap();
        put(at(&initial), "target/output", "built");
        put(root, "page", "fixed");
        put(root, "notes/new", "new");
        fs::remove_file(root.join("old")).unwrap();
        let mut fix = request();
        fix.start = CopyStart::Revision(fixture.commit("fix"));
        Self {
            fixture,
            initial,
            fix,
            first,
            base,
        }
    }

    fn update(&self, permit: impl FnOnce() -> Result<()>, accepted: bool) -> Result<ProjectCopy> {
        let (review, journal) = update(
            &self.fix,
            delegate(&self.fixture.source),
            &self.fixture.state,
            (&self.fixture.cancel, Instant::now() + TIME_LIMIT),
            &self.initial,
            permit,
        )?;
        let copy = review.copy.clone();
        if accepted {
            review.accept();
        }
        drop(review);
        journal.finish();
        Ok(copy)
    }

    fn original(&self) {
        let root = at(&self.initial);
        assert_eq!(git(root, &["rev-parse", "HEAD"]), self.first);
        assert_eq!(git(root, &["rev-parse", "lever-start"]), self.first);
        assert_eq!(git(root, &["rev-parse", "lever-base"]), self.base);
        assert_eq!(git(root, &["for-each-ref", "refs/lever-previous"]), "");
        assert_eq!(fs::read(root.join("target/output")).unwrap(), b"built");
        assert_eq!(fs::read(root.join("old")).unwrap(), b"old");
        assert!(!root.join("notes").exists());
        assert!(!root.join(".git/index.lock").exists());
    }
}

#[test]
fn an_unrecorded_update_restores_files_index_and_comparison_commits_and_can_be_retried() {
    let review = Review::new();
    let root = at(&review.initial);
    git(root, &["gc", "--quiet"]);
    let index = fs::read(root.join(".git/index")).unwrap();
    review.update(|| Ok(()), false).unwrap();
    review.original();
    assert_eq!(fs::read(root.join("page")).unwrap(), b"first");
    assert_eq!(fs::read(root.join(".git/index")).unwrap(), index);
    assert_eq!(git(root, &["status", "--porcelain"]), "");
    let updated = review.update(|| Ok(()), true).unwrap();
    assert_eq!(updated.working, review.initial.working);
    assert_eq!(git(root, &["rev-parse", "lever-previous"]), review.first);
    assert_eq!(git(root, &["rev-parse", "lever-base"]), review.base);
    assert_eq!(fs::read(root.join("page")).unwrap(), b"fixed");
    assert_eq!(git(root, &["status", "--porcelain"]), "");
}

#[test]
fn reading_status_while_the_task_is_pending_cannot_leave_the_fix_staged_after_a_refusal() {
    let review = Review::new();
    let root = at(&review.initial);
    let index = fs::read(root.join(".git/index")).unwrap();
    let (pending, journal) = update(
        &review.fix,
        delegate(&review.fixture.source),
        &review.fixture.state,
        (&review.fixture.cancel, Instant::now() + TIME_LIMIT),
        &review.initial,
        || Ok(()),
    )
    .unwrap();
    assert_eq!(git(root, &["status", "--porcelain"]), "");
    drop(pending);
    journal.finish();
    review.original();
    assert_eq!(git(root, &["diff", "--cached", "--name-only"]), "");
    assert_eq!(fs::read(root.join(".git/index")).unwrap(), index);
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(12))]

    #[test]
    fn an_edit_made_after_inspection_always_survives(data in prop::collection::vec(any::<u8>(), 0..1024)) {
        prop_assume!(data.as_slice() != b"first");
        let review = Review::new();
        let page = at(&review.initial).join("page");
        let result = review.update(|| {
            fs::write(&page, &data)?;
            Ok(())
        }, true);
        prop_assert!(result.is_err());
        review.original();
        prop_assert_eq!(fs::read(page).unwrap(), data);
    }
}

#[test]
fn a_commit_made_during_preparation_keeps_the_branch_and_the_worktree() {
    let review = Review::new();
    let root = at(&review.initial);
    let mut local = String::new();
    let result = review.update(
        || {
            put(root, "page", "mine");
            git(root, &["commit", "-qam", "mine"]);
            local = git(root, &["rev-parse", "HEAD"]);
            Ok(())
        },
        true,
    );
    assert!(result.unwrap_err().message().contains("different commit"));
    assert_eq!(git(root, &["rev-parse", "HEAD"]), local);
    assert_eq!(fs::read(root.join("page")).unwrap(), b"mine");
    assert_eq!(git(root, &["status", "--porcelain"]), "");
}

#[test]
fn a_replaced_ignored_folder_cannot_redirect_an_incoming_file() {
    let mut review = Review::new();
    let root = at(&review.initial);
    let outside = review.fixture.root.join("elsewhere");
    fs::create_dir(&outside).unwrap();
    put(&outside, "answer", "mine");
    put(&review.fixture.source, "target/answer", "tracked");
    review.fix.start = CopyStart::Revision(review.fixture.commit("track a file in target"));
    let result = review.update(
        || {
            fs::rename(root.join("target"), root.join("build"))?;
            symlink(&outside, root.join("target"))?;
            Ok(())
        },
        true,
    );
    assert!(result.is_err());
    assert_eq!(fs::read(outside.join("answer")).unwrap(), b"mine");
    assert_eq!(fs::read(root.join("build/output")).unwrap(), b"built");
    assert_eq!(fs::read(root.join("page")).unwrap(), b"first");
    assert_eq!(git(root, &["rev-parse", "HEAD"]), review.first);
}

#[test]
fn a_tracked_directory_can_become_a_file_and_back_without_losing_ignored_output() {
    let mut review = Review::new();
    review.initial = review.update(|| Ok(()), true).unwrap();
    let root = at(&review.initial);
    let source = &review.fixture.source;
    fs::remove_dir_all(source.join("notes")).unwrap();
    put(source, "notes", "single page");
    fs::remove_file(source.join("page")).unwrap();
    put(source, "page/first", "part one");
    review.fix.start = CopyStart::Revision(review.fixture.commit("reorganize"));
    put(root, "notes/cache", "mine");
    put(root, ".git/info/exclude", "notes/cache\n");
    assert!(review.update(|| Ok(()), true).is_err());
    assert_eq!(fs::read(root.join("notes/cache")).unwrap(), b"mine");
    fs::remove_file(root.join("notes/cache")).unwrap();
    review.update(|| Ok(()), false).unwrap();
    assert_eq!(fs::read(root.join("notes/new")).unwrap(), b"new");
    assert_eq!(fs::read(root.join("page")).unwrap(), b"fixed");
    let next = review.update(|| Ok(()), true).unwrap();
    assert_eq!(fs::read(root.join("notes")).unwrap(), b"single page");
    assert_eq!(fs::read(root.join("page/first")).unwrap(), b"part one");
    assert_eq!(fs::read(root.join("target/output")).unwrap(), b"built");
    assert_eq!(git(at(&next), &["status", "--porcelain"]), "");
}

#[test]
fn a_retry_of_the_same_fix_keeps_the_comparison_and_a_removed_crate_leaves_no_directory() {
    let mut review = Review::new();
    review.initial = review.update(|| Ok(()), true).unwrap();
    let root = at(&review.initial);
    let repeated = review.update(|| Ok(()), true).unwrap();
    assert_eq!(
        repeated.git.as_ref().unwrap().previous_revision.as_ref(),
        Some(&review.first)
    );
    assert_eq!(git(root, &["rev-parse", "lever-previous"]), review.first);
    fs::remove_dir_all(review.fixture.source.join("notes")).unwrap();
    review.fix.start = CopyStart::Revision(review.fixture.commit("remove the last file"));
    review.update(|| Ok(()), false).unwrap();
    assert_eq!(fs::read(root.join("notes/new")).unwrap(), b"new");
    review.update(|| Ok(()), true).unwrap();
    assert!(!root.join("notes").exists());
}

#[test]
fn unfinished_work_in_the_update_journal_blocks_launch_and_refresh() {
    let review = Review::new();
    let root = at(&review.initial);
    put(root, ".git/lever-update/0", "unsaved");
    assert!(
        verify_launch(&review.initial)
            .unwrap_err()
            .message()
            .contains("interrupted")
    );
    assert!(
        review
            .update(|| Ok(()), true)
            .unwrap_err()
            .message()
            .contains("interrupted")
    );
    assert_eq!(fs::read(root.join(".git/lever-update/0")).unwrap(), b"unsaved");
    review.original();
}

#[test]
fn only_reproducible_filtered_commits_are_exempt_across_refused_and_accepted_updates() {
    use super::removal::work;
    let mut review = Review::with_source(|root| symlink("page", root.join("alias")).unwrap());
    let root = at(&review.initial).to_owned();
    let first = git(&root, &["rev-parse", "HEAD"]);
    assert_ne!(first, review.first);
    assert_eq!(work(&review.initial), (vec![], vec![]));
    review.update(|| Ok(()), false).unwrap();
    let refused = work(&review.initial);
    review.initial = review.update(|| Ok(()), true).unwrap();
    let accepted = work(&review.initial);
    let second = git(&root, &["rev-parse", "HEAD"]);
    put(&review.fixture.source, "page", "fixed again");
    review.fix.start = CopyStart::Revision(review.fixture.commit("second fix"));
    review.initial = review.update(|| Ok(()), true).unwrap();
    git(&root, &["repack", "-ad"]);
    let again = work(&review.initial);
    assert_eq!([refused, accepted, again], std::array::from_fn(|_| (vec![], vec![])));
    let message = format!("Project copy of {} with exclusions", review.first);
    put(&root, "page", "a reviewer's own idea");
    git(&root, &["commit", "-qam", &message]);
    let own = git(&root, &["rev-parse", "HEAD"]);
    assert_eq!(work(&review.initial).1, std::slice::from_ref(&own));
    let tip = review.initial.git.as_ref().unwrap().base_revision.clone().unwrap();
    git(&review.fixture.source, &["reset", "--hard", &review.base]);
    let mut expected = vec![first, second, tip, own];
    expected.sort();
    assert_eq!(work(&review.initial).1, expected);
}

#[test]
fn neither_the_message_nor_the_tree_alone_proves_lever_made_a_filtered_commit() {
    use super::removal::work;
    let mut review = Review::with_source(|root| {
        put(root, "kept/subfolder/file", "included");
        put(root, "omitted/subfolder/file", "omitted");
        fs::create_dir(root.join("only-links")).unwrap();
        symlink("../page", root.join("only-links/page")).unwrap();
    });
    let mut initial = request();
    initial.start = CopyStart::Revision(review.first.clone());
    initial.exclude = vec!["omitted".into()];
    review.fix.exclude.clone_from(&initial.exclude);
    review.initial = review.fixture.made(&initial, delegate(&review.fixture.source)).unwrap();
    let updated = review.update(|| Ok(()), true).unwrap();
    let root = at(&updated);
    assert_eq!(work(&updated), (vec![], vec![]));
    let repo = git2::Repository::open(root).unwrap();
    let prior = repo
        .find_reference("refs/lever-previous")
        .unwrap()
        .peel_to_commit()
        .unwrap();
    let author = prior.author();
    let other = git2::Signature::new("Reviewer", "reviewer@example.org", &prior.time()).unwrap();
    let message = prior.message_raw().unwrap();
    let new = repo.head().unwrap().peel_to_tree().unwrap();
    let wrong_tree = repo.commit(None, &author, &author, message, &new, &[]).unwrap();
    let wrong_author = repo
        .commit(None, &other, &author, message, &prior.tree().unwrap(), &[])
        .unwrap();
    let mut expected = vec![wrong_tree.to_string(), wrong_author.to_string()];
    expected.sort();
    assert_eq!(work(&updated), (vec![], expected));
}

#[test]
fn removing_a_returning_reviewers_copy_counts_only_the_work_it_keeps_alone() {
    use super::removal::{approved, work};
    use crate::project::copies::removal::{Outcome, remove};

    let review = Review::new();
    let updated = review.update(|| Ok(()), true).unwrap();
    let root = at(&updated);
    assert_eq!(work(&updated), (vec![], vec![]));
    let clean = approved(&[&updated]);
    put(root, "page", "my alternative");
    assert_eq!(work(&updated), (vec!["page".into()], vec![]));
    git(root, &["commit", "-qam", "alternative"]);
    let revision = git(root, &["rev-parse", "HEAD"]);
    assert_eq!(work(&updated), (vec![], vec![revision]));
    assert!(matches!(remove(&clean).as_slice(), [Outcome::Kept(_)]));
    assert_eq!(fs::read(root.join("page")).unwrap(), b"my alternative");
    assert_eq!(fs::read(root.join("target/output")).unwrap(), b"built");
    assert_eq!(fs::read(review.fixture.source.join("page")).unwrap(), b"fixed");
}
