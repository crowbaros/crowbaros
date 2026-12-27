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
        let fixture = Fixture::repository();
        let root = &fixture.source;
        put(root, ".gitignore", "/target/\n");
        let base = fixture.commit("base");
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
