use super::repository::{at, delegate, git, put};
use super::*;
use proptest::prelude::*;
use std::os::unix::fs::PermissionsExt;

fn made(fixture: &Fixture, key: &str) -> ProjectCopy {
    let mut spec = request();
    spec.key = key.to_owned();
    fixture.made(&spec, delegate(&fixture.source)).unwrap()
}

fn revision(copy: &ProjectCopy) -> String {
    version::revision(copy, Instant::now() + TIME_LIMIT, false).unwrap()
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
        let before = revision(&first);
        prop_assert_eq!(&revision(&next), &before);
        let mut edited = contents.clone();
        edited[index % contents.len()] ^= 1;
        let path = at(&next).join("a/b");
        fs::write(&path, edited).unwrap();
        prop_assert_ne!(&revision(&next), &before);
        fs::write(&path, &contents).unwrap();
        prop_assert_eq!(&revision(&next), &before);
        let permissions = fs::metadata(&path).unwrap().permissions();
        fs::set_permissions(&path, fs::Permissions::from_mode(permissions.mode() ^ 0o100)).unwrap();
        prop_assert_ne!(&revision(&next), &before);
        prop_assert_eq!(revision(&first), before);
        prop_assert_eq!(fs::read(fixture.source.join("a/b")).unwrap(), contents);
    }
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
        let copy = fixture.made(&spec, delegate(&fixture.source)).unwrap();
        let root = at(&copy);
        assert_eq!(fs::read(root.join(local)).unwrap(), b"initial limits");
        assert!(!git(root, &["ls-tree", "-r", "--name-only", "lever-start"]).contains(local));
        assert!(git(root, &["ls-files", local]).is_empty());
        let basis = || version::revision(&copy, Instant::now() + TIME_LIMIT, true).unwrap();
        let initial = basis();
        assert_eq!(revision(&copy), initial);
        put(root, local, "revised limits");
        assert_ne!(basis(), initial);
        assert_ne!(revision(&copy), initial);
        fs::remove_file(root.join(local)).unwrap();
        symlink(fixture.source.join(local), root.join(local)).unwrap();
        assert!(version::revision(&copy, Instant::now() + TIME_LIMIT, false).is_err());
    }
}

#[test]
fn version_recheck_ordinary_ignores_skip_new_output_but_cannot_hide_a_copied_folder() {
    let fixture = Fixture::new();
    put(&fixture.source, "chapter/page", "copied");
    put(&fixture.source, ".gitignore", "artifacts/\n");
    let copy = made(&fixture, "ordinary");
    let root = at(&copy);
    let initial = revision(&copy);
    put(root, "artifacts/debug/output", "generated");
    assert_eq!(revision(&copy), initial);
    put(root, ".gitignore", "artifacts/\nchapter/\n");
    let ignored = revision(&copy);
    assert_ne!(ignored, initial);
    put(root, "chapter/page", "edited");
    assert_ne!(revision(&copy), ignored);
    fs::remove_file(root.join("chapter/page")).unwrap();
    fs::remove_dir(root.join("chapter")).unwrap();
    symlink(&fixture.source, root.join("chapter")).unwrap();
    assert!(version::revision(&copy, Instant::now() + TIME_LIMIT, false).is_err());
}

#[test]
fn version_review_excludes_ignored_output_but_counts_tracked_files_under_ignored_directories() {
    let fixture = Fixture::repository();
    put(&fixture.source, ".gitignore", "/target/\n/node_modules/\n");
    put(&fixture.source, "target/kept/page", "tracked");
    fixture.commit("with tracked file");
    let copy = made(&fixture, "ignored");
    let root = at(&copy);
    let before = revision(&copy);
    put(root, "target/debug/deps/app", "compiled");
    fs::hard_link(root.join("target/debug/deps/app"), root.join("target/debug/app")).unwrap();
    fs::create_dir_all(root.join("node_modules/.bin")).unwrap();
    symlink(&fixture.source, root.join("node_modules/.bin/check")).unwrap();
    assert_eq!(revision(&copy), before);
    put(root, "target/debug/deps/app", "rebuilt");
    assert_eq!(revision(&copy), before);
    put(root, "target/kept/page", "revised");
    assert_ne!(revision(&copy), before);
    fs::remove_file(root.join("target/kept/page")).unwrap();
    symlink(fixture.source.join("page"), root.join("target/kept/page")).unwrap();
    assert!(version::revision(&copy, Instant::now() + TIME_LIMIT, false).is_err());
    fs::remove_file(root.join("target/kept/page")).unwrap();
    fs::remove_dir(root.join("target/kept")).unwrap();
    symlink(&fixture.source, root.join("target/kept")).unwrap();
    assert!(version::revision(&copy, Instant::now() + TIME_LIMIT, false).is_err());
}

#[test]
fn version_review_keeps_the_start_and_committed_paths_even_after_they_leave_the_index() {
    let fixture = Fixture::repository();
    fixture.commit("first");
    put(&fixture.source, "notes/draft", "in the starting files");
    let copy = made(&fixture, "start");
    let root = at(&copy);
    git(root, &["rm", "--cached", "page"]);
    put(root, ".gitignore", "page\nnotes/\n");
    let before = revision(&copy);
    put(root, "page", "still in the commit");
    let revised = revision(&copy);
    assert_ne!(revised, before);
    put(root, "notes/draft", "edited after starting");
    assert_ne!(revision(&copy), revised);
}

#[test]
fn version_review_respects_nested_ignore_exceptions_and_the_copys_own_exclusions() {
    let fixture = Fixture::repository();
    fixture.commit("first");
    let copy = made(&fixture, "rules");
    let root = at(&copy);
    put(root, ".git/info/exclude", "*.tmp\n");
    put(root, "chapter/.gitignore", "!draft.tmp\n");
    let before = revision(&copy);
    put(root, "chapter/out.tmp", "ignored");
    symlink(&fixture.source, root.join("other.tmp")).unwrap();
    assert_eq!(revision(&copy), before);
    put(root, "chapter/draft.tmp", "keep this");
    let with_draft = revision(&copy);
    assert_ne!(with_draft, before);
    put(root, "chapter/draft.tmp", "revised");
    assert_ne!(revision(&copy), with_draft);
    fs::remove_file(root.join("chapter/.gitignore")).unwrap();
    symlink(&fixture.source, root.join("chapter/.gitignore")).unwrap();
    assert!(version::revision(&copy, Instant::now() + TIME_LIMIT, false).is_err());
}

#[test]
fn version_review_names_an_expired_check_separately_from_unreadable_source() {
    let fixture = Fixture::new();
    let copy = made(&fixture, "one");
    let expired = version::revision(&copy, Instant::now(), false).unwrap_err();
    assert!(expired.message().contains("seconds"), "{}", expired.message());
    symlink(&fixture.source, at(&copy).join("outside")).unwrap();
    let link = version::revision(&copy, Instant::now() + TIME_LIMIT, false).unwrap_err();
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
    let basis = |copy| version::revision(copy, Instant::now() + TIME_LIMIT, true).unwrap();
    assert_ne!(first.git.as_ref().unwrap().branch, second.git.as_ref().unwrap().branch);
    assert_eq!(basis(&first), basis(&second));
    assert_eq!(basis(&first), revision(&second));
    git(at(&second), &["add", "page"]);
    assert_ne!(basis(&first), basis(&second));
    assert_eq!(
        fs::read(at(&first).join("page")).unwrap(),
        fs::read(at(&second).join("page")).unwrap()
    );
    assert_eq!(git(&fixture.source, &["show", ":page"]), "staged");
    git(at(&first), &["update-ref", "refs/lever-start", "HEAD"]);
    assert!(version::revision(&first, Instant::now() + TIME_LIMIT, false).is_err());
}

#[test]
fn the_copy_and_its_review_count_every_directory_and_file_against_the_same_limits() {
    let fixture = Fixture::new();
    let copy = made(&fixture, "one");
    let folder = (0..MAX_DEPTH).fold(at(&copy).to_owned(), |path, _| path.join("d"));
    fs::create_dir_all(&folder).unwrap();
    let check = || version::revision(&copy, Instant::now() + TIME_LIMIT, false);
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
    let check = || version::revision(&copy, Instant::now() + TIME_LIMIT, false);
    assert!(version::revision(&copy, Instant::now(), false).is_err());
    let link = at(&copy).join("external");
    symlink(&fixture.source, &link).unwrap();
    assert!(check().is_err());
    fs::remove_file(&link).unwrap();
    fs::hard_link(fixture.source.join("page"), &link).unwrap();
    assert!(check().is_err());
    fs::remove_file(&link).unwrap();
    assert!(check().is_ok());
    fs::rename(at(&copy), fixture.root.join("aside")).unwrap();
    fs::create_dir(at(&copy)).unwrap();
    assert!(check().is_err());
    assert_eq!(fs::read(fixture.source.join("page")).unwrap(), b"original");
}
