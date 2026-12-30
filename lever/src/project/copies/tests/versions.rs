use super::repository::{at, delegate, git, put};
use super::*;
use proptest::prelude::*;
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;

struct Version {
    copy: ProjectCopy,
    start: version::Basis,
}

impl Version {
    fn new(copy: ProjectCopy) -> Self {
        let start = version::start(&copy, Instant::now() + TIME_LIMIT).unwrap();
        Self { copy, start }
    }

    fn root(&self) -> &Path {
        at(&self.copy)
    }

    fn check(&self, until: Instant) -> std::result::Result<String, version::Unverified> {
        version::revision(&self.copy, until, &self.start.paths)
    }

    fn revision(&self) -> String {
        self.check(Instant::now() + TIME_LIMIT).unwrap()
    }
}

fn made(fixture: &Fixture, key: &str) -> Version {
    let mut spec = request();
    spec.key = key.to_owned();
    Version::new(fixture.made(&spec, delegate(&fixture.source)).unwrap())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(16))]
    #[test]
    fn revisions_depend_on_the_bytes_and_mode_independently_of_the_copy_name(
        contents in prop::collection::vec(any::<u8>(), 1..2048),
        index in any::<usize>(),
    ) {
        let fixture = Fixture::new();
        put(&fixture.source, "a/b", &contents);
        let first = made(&fixture, "first");
        let next = made(&fixture, "next");
        let before = first.revision();
        prop_assert_eq!(&first.start.revision, &before);
        prop_assert_eq!(&next.start.revision, &before);
        prop_assert_eq!(&next.revision(), &before);
        let mut edited = contents.clone();
        edited[index % contents.len()] ^= 1;
        let path = next.root().join("a/b");
        let mut recheck = version::Recheck::new(&next.copy, &next.start.paths, &before);
        prop_assert!(recheck.current());
        fs::write(&path, edited).unwrap();
        prop_assert_ne!(&next.revision(), &before);
        prop_assert!(!recheck.current());
        fs::write(&path, &contents).unwrap();
        prop_assert_eq!(&next.revision(), &before);
        prop_assert!(recheck.current());
        let permissions = fs::metadata(&path).unwrap().permissions();
        fs::set_permissions(&path, fs::Permissions::from_mode(permissions.mode() ^ 0o100)).unwrap();
        prop_assert_ne!(&next.revision(), &before);
        prop_assert!(!recheck.current());
        prop_assert_eq!(first.revision(), before);
        prop_assert_eq!(fs::read(fixture.source.join("a/b")).unwrap(), contents);
    }
}

#[test]
fn version_rechecks_notice_an_immediate_same_length_rewrite_with_the_original_modification_time() {
    let fixture = Fixture::new();
    let copy = made(&fixture, "edits");
    let path = copy.root().join("latest");
    fs::write(&path, "one").unwrap();
    let original = fs::metadata(&path).unwrap().modified().unwrap();
    let before = copy.revision();
    let mut recheck = version::Recheck::new(&copy.copy, &copy.start.paths, &before);
    assert!(recheck.current());
    fs::write(&path, "two").unwrap();
    File::open(&path).unwrap().set_modified(original).unwrap();
    assert_ne!(copy.revision(), before);
    assert!(!recheck.current());
}

#[test]
fn version_recheck_ignored_settings_outside_the_git_snapshot_count_at_admission_and_afterwards() {
    let fixture = Fixture::repository();
    let local = ".claude/settings.local.json";
    put(&fixture.source, ".gitignore", ".claude/*.local.json\n");
    fixture.commit("first");
    put(&fixture.source, local, "initial limits");
    for start in [CopyStart::Current, CopyStart::Revision("HEAD".into())] {
        let spec = CreateProjectCopy { start, ..request() };
        let copy = Version::new(fixture.made(&spec, delegate(&fixture.source)).unwrap());
        let root = copy.root();
        assert_eq!(fs::read(root.join(local)).unwrap(), b"initial limits");
        assert!(!git(root, &["ls-tree", "-r", "--name-only", "lever-start"]).contains(local));
        assert!(git(root, &["ls-files", local]).is_empty());
        let initial = &copy.start.revision;
        assert_eq!(&copy.revision(), initial);
        put(root, local, "revised limits");
        let changed = version::start(&copy.copy, Instant::now() + TIME_LIMIT).unwrap();
        assert_ne!(&changed.revision, initial);
        assert_ne!(&copy.revision(), initial);
        fs::remove_file(root.join(local)).unwrap();
        symlink(fixture.source.join(local), root.join(local)).unwrap();
        assert!(copy.check(Instant::now() + TIME_LIMIT).is_err());
    }
}

#[test]
fn version_recheck_ordinary_ignores_skip_new_output_but_cannot_hide_a_copied_folder() {
    let fixture = Fixture::new();
    let raw = OsStr::from_bytes(b"chapter/draft-\xff");
    put(&fixture.source, "chapter/page", "copied");
    put(&fixture.source, raw, "another page");
    put(&fixture.source, ".gitignore", "artifacts/\n");
    let copy = made(&fixture, "ordinary");
    let root = copy.root();
    let initial = copy.revision();
    put(root, "artifacts/debug/output", "generated");
    assert_eq!(copy.revision(), initial);
    put(root, ".gitignore", "artifacts/\nchapter/\n");
    let ignored = copy.revision();
    assert_ne!(ignored, initial);
    put(root, "chapter/page", "edited");
    let edited = copy.revision();
    assert_ne!(edited, ignored);
    put(root, raw, "more edits");
    assert_ne!(copy.revision(), edited);
    fs::remove_file(root.join(raw)).unwrap();
    fs::hard_link(root.join("chapter/page"), root.join("artifacts/link")).unwrap();
    assert!(copy.check(Instant::now() + TIME_LIMIT).is_err());
    fs::remove_file(root.join("artifacts/link")).unwrap();
    fs::remove_file(root.join("chapter/page")).unwrap();
    fs::remove_dir(root.join("chapter")).unwrap();
    symlink(&fixture.source, root.join("chapter")).unwrap();
    assert!(copy.check(Instant::now() + TIME_LIMIT).is_err());
}

#[test]
fn version_review_excludes_ignored_output_but_counts_tracked_files_under_ignored_directories() {
    let fixture = Fixture::repository();
    put(&fixture.source, ".gitignore", "/target/\n/node_modules/\n");
    put(&fixture.source, "target/kept/page", "tracked");
    fixture.commit("with tracked file");
    let copy = made(&fixture, "ignored");
    let root = copy.root();
    let before = copy.revision();
    put(root, "target/debug/deps/app", "compiled");
    fs::hard_link(root.join("target/debug/deps/app"), root.join("target/debug/app")).unwrap();
    fs::create_dir_all(root.join("node_modules/.bin")).unwrap();
    symlink(&fixture.source, root.join("node_modules/.bin/check")).unwrap();
    assert_eq!(copy.revision(), before);
    put(root, "target/debug/deps/app", "rebuilt");
    assert_eq!(copy.revision(), before);
    put(root, "target/kept/page", "revised");
    assert_ne!(copy.revision(), before);
    fs::remove_file(root.join("target/kept/page")).unwrap();
    symlink(fixture.source.join("page"), root.join("target/kept/page")).unwrap();
    assert!(copy.check(Instant::now() + TIME_LIMIT).is_err());
    fs::remove_file(root.join("target/kept/page")).unwrap();
    fs::remove_dir(root.join("target/kept")).unwrap();
    symlink(&fixture.source, root.join("target/kept")).unwrap();
    assert!(copy.check(Instant::now() + TIME_LIMIT).is_err());
}

#[test]
fn version_review_keeps_the_start_and_committed_paths_even_after_they_leave_the_index() {
    let fixture = Fixture::repository();
    fixture.commit("first");
    put(&fixture.source, "notes/draft", "in the starting files");
    let copy = made(&fixture, "start");
    let root = copy.root();
    git(root, &["rm", "--cached", "page"]);
    put(root, ".gitignore", "page\nnotes/\n");
    let before = copy.revision();
    put(root, "page", "still in the commit");
    let revised = copy.revision();
    assert_ne!(revised, before);
    put(root, "notes/draft", "edited after starting");
    assert_ne!(copy.revision(), revised);
}

#[test]
fn version_review_respects_nested_ignore_exceptions_and_the_copys_own_exclusions() {
    let fixture = Fixture::repository();
    fixture.commit("first");
    let copy = made(&fixture, "rules");
    let root = copy.root();
    put(root, ".git/info/exclude", "*.tmp\n");
    put(root, "chapter/.gitignore", "!draft.tmp\n");
    let before = copy.revision();
    let mut recheck = version::Recheck::new(&copy.copy, &copy.start.paths, &before);
    assert!(recheck.current());
    put(root, "chapter/out.tmp", "ignored");
    symlink(&fixture.source, root.join("other.tmp")).unwrap();
    assert_eq!(copy.revision(), before);
    assert!(recheck.current());
    put(root, "chapter/draft.tmp", "keep this");
    let with_draft = copy.revision();
    assert_ne!(with_draft, before);
    assert!(!recheck.current());
    put(root, "chapter/draft.tmp", "revised");
    assert_ne!(copy.revision(), with_draft);
    fs::remove_file(root.join("chapter/.gitignore")).unwrap();
    symlink(&fixture.source, root.join("chapter/.gitignore")).unwrap();
    assert!(copy.check(Instant::now() + TIME_LIMIT).is_err());
}

#[test]
fn version_review_names_an_expired_check_separately_from_unreadable_source() {
    let fixture = Fixture::new();
    let copy = made(&fixture, "one");
    let expired = copy.check(Instant::now()).unwrap_err();
    assert!(expired.message().contains("seconds"), "{}", expired.message());
    symlink(&fixture.source, copy.root().join("outside")).unwrap();
    let link = copy.check(Instant::now() + TIME_LIMIT).unwrap_err();
    assert_ne!(expired.message(), link.message());
}

#[test]
fn a_git_start_compares_the_staged_version_even_when_the_working_files_are_the_same() {
    let fixture = Fixture::repository();
    fixture.commit("first");
    put(&fixture.source, "page", "staged");
    git(&fixture.source, &["add", "page"]);
    put(&fixture.source, "page", "working");
    put(&fixture.source, "idea", "untracked");
    let first = made(&fixture, "one");
    let second = made(&fixture, "two");
    let basis = |version: &Version| {
        version::start(&version.copy, Instant::now() + TIME_LIMIT)
            .unwrap()
            .revision
    };
    assert_ne!(
        first.copy.git.as_ref().unwrap().branch,
        second.copy.git.as_ref().unwrap().branch
    );
    assert_eq!(basis(&first), basis(&second));
    assert_eq!(basis(&first), second.revision());
    let expected = second.revision();
    let mut recheck = version::Recheck::new(&second.copy, &second.start.paths, &expected);
    assert!(recheck.current());
    git(second.root(), &["add", "page"]);
    assert!(!recheck.current());
    assert_ne!(basis(&first), basis(&second));
    assert_eq!(
        fs::read(first.root().join("page")).unwrap(),
        fs::read(second.root().join("page")).unwrap()
    );
    assert_eq!(git(&fixture.source, &["show", ":page"]), "staged");
    git(first.root(), &["update-ref", "refs/lever-start", "HEAD"]);
    assert!(first.check(Instant::now() + TIME_LIMIT).is_err());
}

#[test]
fn the_copy_and_its_review_count_every_directory_and_file_against_the_same_limits() {
    let fixture = Fixture::new();
    let copy = made(&fixture, "one");
    let folder = (0..MAX_DEPTH).fold(copy.root().to_owned(), |path, _| path.join("d"));
    fs::create_dir_all(&folder).unwrap();
    let check = || copy.check(Instant::now() + TIME_LIMIT);
    assert!(check().is_ok());
    fs::write(folder.join("file"), "extra").unwrap();
    assert!(check().is_err());
    let mut visited = Visited {
        entries: MAX_ENTRIES - 1,
        ..Visited::default()
    };
    assert!(visited.visit(Path::new("d")).is_ok());
    assert!(visited.visit(Path::new("d/file")).is_err());
}

#[test]
fn checking_a_version_never_follows_a_link_or_accepts_a_replaced_folder_or_an_expired_scan() {
    let fixture = Fixture::new();
    let copy = made(&fixture, "one");
    let check = || copy.check(Instant::now() + TIME_LIMIT);
    assert!(copy.check(Instant::now()).is_err());
    let link = copy.root().join("external");
    symlink(&fixture.source, &link).unwrap();
    assert!(check().is_err());
    fs::remove_file(&link).unwrap();
    fs::hard_link(fixture.source.join("page"), &link).unwrap();
    assert!(check().is_err());
    fs::remove_file(&link).unwrap();
    assert!(check().is_ok());
    fs::rename(copy.root(), fixture.root.join("aside")).unwrap();
    fs::create_dir(copy.root()).unwrap();
    assert!(check().is_err());
    assert_eq!(fs::read(fixture.source.join("page")).unwrap(), b"original");
}
