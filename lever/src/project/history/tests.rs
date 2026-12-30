use super::*;
use crowbar_protocol::lever::DirectoryIdentity;
use git2::{Repository, Signature};
use std::fs;
use std::os::unix::fs::symlink;
use std::os::unix::net::UnixListener;

const UNHURRIED: TimeLimits = TimeLimits::UNHURRIED;

impl TimeLimits {
    pub(crate) const UNHURRIED: Self = Self {
        capture: Duration::from_secs(3600),
        hash: Duration::from_secs(3600),
        compare: Duration::from_secs(3600),
    };
}

struct Project {
    outer: PathBuf,
    root: PathBuf,
    scope: Scope,
}

fn folder(path: &Path) -> Folder {
    Folder {
        path: path.to_str().unwrap().to_owned(),
        identity: DirectoryIdentity::at(path).unwrap().0,
    }
}

fn capture(scope: &Scope, registered: &[String]) -> Snapshot {
    super::capture(scope, registered, UNHURRIED)
}

fn compare(before: Snapshot, after: Snapshot) -> Comparison {
    super::compare(&before, &after, UNHURRIED)
}

impl Comparison {
    pub(crate) fn group_change_for_test(scope: &Scope, path: &Path) -> Self {
        let before = capture(scope, &[]);
        assert!(super::compare(&before, &before, UNHURRIED).project_unchanged());
        crate::project::entries::group_fixture::change(path);
        let after = capture(scope, &[]);
        assert!(before.covers_project() && after.covers_project());
        assert_ne!(before.groups, after.groups);
        assert_eq!(before.modes, after.modes);
        assert_eq!(before.folders, after.folders);
        compare(before, after)
    }
}

impl Project {
    fn new() -> Self {
        let outer = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("lever-history-{}", crate::sys::random_hex(8)));
        let root = outer.join("book");
        fs::create_dir_all(&root).unwrap();
        Self {
            outer,
            scope: Scope {
                cwd: root.to_str().unwrap().to_owned(),
                folders: vec![folder(&root)],
                excluded: BTreeSet::new(),
                excluded_identities: BTreeSet::new(),
            },
            root,
        }
    }

    fn write(&self, path: &str, contents: impl AsRef<[u8]>) {
        let target = self.root.join(path);
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        fs::write(target, contents).unwrap();
    }

    fn capture(&self) -> Snapshot {
        capture(&self.scope, &[])
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.outer);
    }
}

#[test]
fn a_turn_keeps_the_net_edits_and_no_binary_contents() {
    let p = Project::new();
    p.write("chapters/04.txt", "keep\noriginal\n");
    p.write("intro", "before");
    p.write("old", "removed\n");
    let before = p.capture();
    p.write("chapters/04.txt", "intermediate");
    p.write("intro", "temporary");
    p.write("chapters/04.txt", "keep\nfinal\n");
    p.write("intro", "before");
    p.write("map.bin", b"\0image");
    p.write("new", "");
    fs::remove_file(p.root.join("old")).unwrap();
    let after = p.capture();
    assert!(after.files[Path::new("map.bin")].text().is_none());
    p.write("chapters/04.txt", "from the next turn");
    let result = compare(before, after);
    assert!(!result.incomplete);
    let changes: Vec<_> = result
        .files
        .iter()
        .map(|(f, _)| (f.path.as_str(), f.kind, f.detail))
        .collect();
    assert_eq!(
        changes,
        [
            ("chapters/04.txt", ChangeKind::Modified, ChangeDetail::Text),
            ("map.bin", ChangeKind::Added, ChangeDetail::Binary),
            ("new", ChangeKind::Added, ChangeDetail::Text),
            ("old", ChangeKind::Deleted, ChangeDetail::Text),
        ]
    );
    assert_eq!(
        result.files[0].1.as_deref(),
        Some("@@ -1,2 +1,2 @@\n keep\n-original\n+final\n")
    );
    assert!(result.files[1].1.is_none());
    assert_eq!(result.files[2].1.as_deref(), Some(EMPTY_FILE_DIFF));
    assert!(result.files[3].1.as_deref().unwrap().contains("-removed"));
}

#[test]
fn watcher_startup_and_cleanup_do_not_count_as_project_edits() {
    let p = Project::new();
    let scratch = format!("claude-{}", crate::sys::current_uid());
    let empty = p.capture();
    for (id, contents) in [("0123456789ab", "0"), ("fedcba987654", "1"), ("123456789012", "")] {
        p.write(&format!("{scratch}/fswatch-probe-{id}/probe"), contents);
    }
    let started = compare(empty, p.capture());
    assert!(!started.incomplete && started.files.is_empty());
    let before = p.capture();
    fs::remove_dir_all(p.root.join(scratch)).unwrap();
    let finished = compare(before, p.capture());
    assert!(!finished.incomplete && finished.files.is_empty());
}

#[test]
fn files_alongside_a_watcher_probe_and_similar_names_still_have_diffs() {
    let p = Project::new();
    let uid = crate::sys::current_uid();
    let scratch = format!("tmp/claude-{uid}");
    let probe = format!("{scratch}/fswatch-probe-abcdef012345");
    let mut files = vec![
        format!("{probe}/notes"),
        format!("{scratch}/fswatch-probe-ABCDEF012345/probe"),
        format!("{scratch}/src/fswatch-probe-abcdef012345/probe"),
        format!("{scratch}/fswatch-probe-9876543210ab/probe/nested"),
        format!("tmp/claude-{}/fswatch-probe-abcdef012345/probe", uid.wrapping_add(1)),
        format!("{scratch}/fswatch-probe-123/probe"),
        format!("{scratch}/fswatch-probe-abcdef01234g/probe"),
        format!("{scratch}/fswatch-probe-abcdef0123456/probe"),
        "src/fswatch-probe-abcdef012345/probe".into(),
        "fswatch-probe-notes.txt".into(),
    ];
    files.sort();
    p.write(&format!("{probe}/probe"), "1");
    let before = p.capture();
    fs::remove_file(p.root.join(&probe).join("probe")).unwrap();
    for path in &files {
        p.write(path, "1");
    }
    let result = compare(before, p.capture());
    assert!(!result.incomplete);
    let changed = result.files.iter().map(|(file, _)| &file.path).collect::<Vec<_>>();
    assert_eq!(changed, files.iter().collect::<Vec<_>>());
}

#[test]
fn another_accounts_probe_in_the_same_directory_is_not_ours() {
    let uid = crate::sys::current_uid();
    let path = PathBuf::from(format!("claude-{uid}/fswatch-probe-abcdef012345/probe"));
    assert!(watcher_probe(&path, uid.wrapping_add(1), b"1").is_none());
}

#[test]
fn real_content_at_a_watcher_probe_path_still_counts_as_an_edit() {
    let p = Project::new();
    let path = format!("claude-{}/fswatch-probe-111111111111/probe", crate::sys::current_uid());
    for contents in ["x", "10", "the user's work", "1\n", "0\n"] {
        p.write(&path, "1");
        let before = p.capture();
        p.write(&path, contents);
        let changed = compare(before, p.capture());
        let before = p.capture();
        p.write(&path, "1");
        let restored = compare(before, p.capture());
        for result in [changed, restored] {
            assert!(!result.incomplete);
            assert_eq!(result.files.len(), 1);
            assert_eq!(result.files[0].0.path, path);
            assert_eq!(result.files[0].0.kind, ChangeKind::Modified);
            assert!(result.files[0].1.as_ref().unwrap().contains(contents));
        }
    }
}

fn scan_with_no_text_left<'a>(p: &'a Project, holding: Holding<'a>) -> Scan<'a> {
    Scan {
        holding,
        scope: &p.scope,
        registered: &[],
        others: HashSet::new(),
        base: &p.root,
        track_project: true,
        snapshot: Snapshot::default(),
        tracked: BTreeSet::new(),
        tracked_root: PathBuf::new(),
        ignores: Ignores::default(),
        entries: 0,
        paths: 0,
        read: 0,
        hashed: 0,
        hash_left: UNHURRIED.hash,
        text: MAX_TEXT,
        deadline: Instant::now() + UNHURRIED.capture,
    }
}

#[test]
fn a_full_text_budget_does_not_turn_watcher_activity_into_a_change() {
    let p = Project::new();
    let path = format!("claude-{}/fswatch-probe-111111111111/probe", crate::sys::current_uid());
    let mut before = Snapshot::default();
    for state in ["", "0", "1"] {
        p.write(&path, state);
        let mut scan = scan_with_no_text_left(&p, ALL);
        scan.folder(&p.root, &p.scope.folders[0]).unwrap();
        assert_eq!(scan.read, state.len());
        assert_eq!(scan.text, MAX_TEXT);
        let result = compare(before, scan.snapshot);
        assert!(!result.incomplete && result.files.is_empty());
        before = p.capture();
    }
}

#[test]
fn a_tracked_file_matching_ignore_rules_is_still_read() {
    let p = Project::new();
    let repo = Repository::init(&p.root).unwrap();
    repo.set_head("refs/heads/main").unwrap();
    p.write(".gitignore", "notes.log\n");
    p.write("notes.log", "draft");
    let mut index = repo.index().unwrap();
    index.add_path(Path::new("notes.log")).unwrap();
    index.write().unwrap();
    let snapshot = p.capture();
    assert!(snapshot.files.contains_key(Path::new("notes.log")));
    assert!(!snapshot.ignored.contains(Path::new("notes.log")));
}

#[test]
fn an_ignored_folder_only_admits_its_tracked_files() {
    let p = Project::new();
    let repo = Repository::init(&p.root).unwrap();
    repo.set_head("refs/heads/main").unwrap();
    p.write(".gitignore", "private/\n");
    p.write("private/tracked", "kept");
    p.write("private/untracked", "hidden");
    let mut index = repo.index().unwrap();
    index.add_path(Path::new("private/tracked")).unwrap();
    index.write().unwrap();
    let snapshot = p.capture();
    assert!(snapshot.files.contains_key(Path::new("private/tracked")));
    assert!(!snapshot.files.contains_key(Path::new("private/untracked")));
    assert!(snapshot.ignored.contains(Path::new("private/untracked")));
}

#[test]
fn tracked_ignored_files_are_loaded_relative_to_each_project_folder() {
    let mut p = Project::new();
    let first = p.root.join("first");
    let second = p.root.join("second");
    fs::create_dir_all(&first).unwrap();
    fs::create_dir_all(&second).unwrap();
    let first_repo = Repository::init(&first).unwrap();
    let second_repo = Repository::init(&second).unwrap();
    first_repo.set_head("refs/heads/main").unwrap();
    second_repo.set_head("refs/heads/main").unwrap();
    for root in [&first, &second] {
        fs::write(root.join(".gitignore"), "*.log\n").unwrap();
        fs::write(root.join("notes.log"), b"tracked").unwrap();
        fs::write(root.join("private.log"), b"untracked").unwrap();
    }
    let mut first_index = first_repo.index().unwrap();
    first_index.add_path(Path::new("notes.log")).unwrap();
    first_index.write().unwrap();
    let mut second_index = second_repo.index().unwrap();
    second_index.add_path(Path::new("notes.log")).unwrap();
    second_index.write().unwrap();
    p.scope.cwd = first.to_str().unwrap().to_owned();
    p.scope.folders = vec![folder(&first), folder(&second)];
    let snapshot = p.capture();
    assert!(snapshot.files.contains_key(Path::new("first/notes.log")));
    assert!(snapshot.files.contains_key(Path::new("second/notes.log")));
    assert!(!snapshot.files.contains_key(Path::new("first/private.log")));
    assert!(!snapshot.files.contains_key(Path::new("second/private.log")));
}

#[test]
fn goal_integration_git_state_can_expire_a_check_without_a_content_diff() {
    let p = Project::new();
    let repo = Repository::init(&p.root).unwrap();
    repo.set_head("refs/heads/main").unwrap();
    p.write("chapter", "original\n");
    let before = p.capture();
    assert!(super::compare(&before, &p.capture(), UNHURRIED).project_unchanged());
    let mut index = repo.index().unwrap();
    index.add_path(Path::new("chapter")).unwrap();
    index.write().unwrap();
    let staged = p.capture();
    repo.set_head("refs/heads/proof").unwrap();
    let switched = p.capture();
    fs::write(repo.path().join("index.lock"), "").unwrap();
    let locked = p.capture();
    for (start, end) in [
        (&before, &staged),
        (&staged, &switched),
        (&switched, &locked),
        (&locked, &locked),
    ] {
        let result = super::compare(start, end, UNHURRIED);
        assert!(!result.incomplete && result.files.is_empty());
        assert!(!result.project_unchanged());
    }
}

#[test]
fn a_dirty_worktree_is_its_own_baseline_and_the_index_and_branch_are_untouched() {
    let p = Project::new();
    let repo = Repository::init(&p.root).unwrap();
    let mut index = repo.index().unwrap();
    p.write("chapter", "committed\n");
    index.add_path(Path::new("chapter")).unwrap();
    let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
    let author = Signature::now("Test", "test@example.org").unwrap();
    let head = repo
        .commit(Some("HEAD"), &author, &author, "first", &tree, &[])
        .unwrap();
    p.write("chapter", "staged\n");
    index.add_path(Path::new("chapter")).unwrap();
    index.write().unwrap();
    p.write("chapter", "unstaged\n");
    p.write("notes", "untracked\n");
    p.write(".git/info/exclude", "local\n");
    let read_index = || fs::read(repo.path().join("index")).unwrap();
    let staged = read_index();
    let branch = fs::read(repo.path().join("HEAD")).unwrap();
    let before = p.capture();
    let unchanged = compare(p.capture(), p.capture());
    assert!(!unchanged.incomplete && unchanged.files.is_empty());
    p.write("chapter", "rewritten\n");
    p.write("local", "ignored");
    let result = compare(before, p.capture());
    assert!(!result.incomplete);
    assert_eq!(result.files.len(), 1);
    assert_eq!(result.files[0].0.path, "chapter");
    assert!(result.files[0].1.as_deref().unwrap().contains("-unstaged\n+rewritten"));
    assert_eq!(repo.head().unwrap().target(), Some(head));
    assert_eq!(fs::read(repo.path().join("HEAD")).unwrap(), branch);
    assert_eq!(read_index(), staged);
    assert_eq!(fs::read(p.root.join("chapter")).unwrap(), b"rewritten\n");
    assert_eq!(fs::read(p.root.join("notes")).unwrap(), b"untracked\n");
    let linked = p.outer.join("linked");
    repo.worktree("draft", &linked, None).unwrap();
    let scope = Scope {
        cwd: linked.to_str().unwrap().to_owned(),
        folders: vec![folder(&linked)],
        excluded: BTreeSet::new(),
        excluded_identities: BTreeSet::new(),
    };
    let before = capture(&scope, &[]);
    fs::write(linked.join("chapter"), "linked change").unwrap();
    fs::write(linked.join("local"), "ignored").unwrap();
    let result = compare(before, capture(&scope, &[]));
    assert!(!result.incomplete);
    assert_eq!(result.files.len(), 1);
    assert_eq!(result.files[0].0.path, "chapter");
}

#[test]
fn history_skips_sensitive_generated_ignored_linked_and_out_of_scope_files() {
    let mut p = Project::new();
    p.scope.excluded.insert(p.root.join("another-project"));
    p.write(".gitignore", "/private/\nlogs/*\n!logs/visible\n");
    p.write("chapters/.gitignore", "/local\n");
    let before = p.capture();
    for name in [
        ".env.local",
        "creDentials.JSON",
        ".ssh/config",
        "token.key",
        "node_modules/a",
        "target/debug/b",
        ".lab/runs",
        "private/file",
        "logs/log",
        "chapters/local",
        "another-project/tag",
        "nested/.git/HEAD",
        "nested/note",
    ] {
        p.write(name, "hidden");
    }
    let hidden = p.outer.join("other");
    fs::write(&hidden, "outside").unwrap();
    symlink(&hidden, p.root.join("link")).unwrap();
    symlink(&p.outer, p.root.join("cycle")).unwrap();
    fs::hard_link(&hidden, p.root.join("hard")).unwrap();
    let _socket = UnixListener::bind(p.root.join("socket")).unwrap();
    p.write("logs/visible", "allowed");
    let after = p.capture();
    assert_eq!(after.files.len(), 3);
    let result = compare(before, after);
    assert!(!result.incomplete);
    assert_eq!(result.files.len(), 1);
    assert_eq!(result.files[0].0.path, "logs/visible");
}

#[test]
fn a_new_ignore_rule_hides_a_path_in_both_directions() {
    let p = Project::new();
    p.write("folder/changed", "personal");
    let before = p.capture();
    p.write(".gitignore", "folder/\n");
    let ignored = p.capture();
    fs::remove_file(p.root.join(".gitignore")).unwrap();
    let revealed = compare(ignored, p.capture());
    assert!(revealed.incomplete);
    assert_eq!(revealed.files.len(), 1);
    assert_eq!(revealed.files[0].0.path, ".gitignore");
    p.write(".gitignore", "folder/\n");
    let hidden = compare(p.capture(), before);
    assert!(hidden.incomplete);
    assert_eq!(hidden.files.len(), 1);
    assert_eq!(hidden.files[0].0.path, ".gitignore");
}

#[test]
fn a_replaced_folder_and_unreadable_rules_never_turn_missing_data_into_a_deletion() {
    let p = Project::new();
    p.write("chapter", "original");
    let before = p.capture();
    let private = p.outer.join("ignore");
    fs::write(&private, "chapter").unwrap();
    symlink(&private, p.root.join(".gitignore")).unwrap();
    let later = p.capture();
    assert!(later.files.is_empty());
    let ignored = compare(before, later);
    assert!(ignored.incomplete && ignored.files.is_empty());
    fs::remove_file(p.root.join(".gitignore")).unwrap();
    let before = p.capture();
    fs::rename(&p.root, p.outer.join("saved")).unwrap();
    p.write("chapter", "replacement");
    p.write("other", "new");
    let replaced = compare(before, p.capture());
    assert!(replaced.incomplete && replaced.files.is_empty());
}

#[test]
fn an_ignored_tracked_file_replaced_by_a_folder_is_not_traversed() {
    let p = Project::new();
    let repository = Repository::init(&p.root).unwrap();
    p.write(".gitignore", "ignored\n");
    p.write("ignored", "tracked");
    let mut index = repository.index().unwrap();
    index.add_path(Path::new(".gitignore")).unwrap();
    index.add_path(Path::new("ignored")).unwrap();
    index.write().unwrap();
    fs::remove_file(p.root.join("ignored")).unwrap();
    p.write("ignored/untracked", "hidden");

    let snapshot = p.capture();
    assert!(snapshot.ignored.contains(Path::new("ignored")));
    assert!(!snapshot.files.contains_key(Path::new("ignored/untracked")));
}

#[test]
fn an_unreadable_git_index_keeps_visible_project_files_in_the_capture() {
    let p = Project::new();
    Repository::init(&p.root).unwrap();
    p.write("visible", "kept");
    fs::write(p.root.join(".git/index"), b"not an index").unwrap();

    let snapshot = p.capture();
    assert!(snapshot.files.contains_key(Path::new("visible")));
    assert!(snapshot.git_heads.is_none());
}

#[test]
fn an_unreadable_index_in_one_folder_does_not_hide_tracked_files_in_another() {
    let p = Project::new();
    Repository::init(&p.root).unwrap();
    fs::write(p.root.join(".git/index"), b"not an index").unwrap();

    let healthy = p.outer.join("healthy");
    fs::create_dir_all(&healthy).unwrap();
    let repository = Repository::init(&healthy).unwrap();
    fs::write(healthy.join(".gitignore"), "private/\n").unwrap();
    fs::create_dir_all(healthy.join("private")).unwrap();
    fs::write(healthy.join("private/tracked"), "tracked").unwrap();
    let mut index = repository.index().unwrap();
    index.add_path(Path::new(".gitignore")).unwrap();
    index.add_path(Path::new("private/tracked")).unwrap();
    index.write().unwrap();

    let mut scope = p.scope.clone();
    scope.folders.push(folder(&healthy));
    let snapshot = super::capture(&scope, &[], UNHURRIED);
    assert!(snapshot.files.contains_key(Path::new("healthy/private/tracked")));
    assert!(snapshot.git_heads.is_none());
}

#[test]
fn a_nested_project_can_read_its_own_files_without_reading_another_project_inside_it() {
    let mut p = Project::new();
    p.write("chapter", "working copy");
    p.write("moved/notes", "separate");
    let moved = p.root.join("moved");
    let mut identities = [
        folder(&p.outer).identity,
        folder(&p.root).identity,
        folder(&moved).identity,
    ];
    identities.sort();
    let snapshot = capture(&p.scope, &identities);
    assert!(!snapshot.incomplete);
    assert_eq!(snapshot.files.len(), 1);
    assert_eq!(snapshot.files[Path::new("chapter")].text(), Some("working copy"));
    p.scope.cwd = moved.to_str().unwrap().into();
    let snapshot = capture(&p.scope, &identities);
    assert!(snapshot.stopped && snapshot.files.is_empty());
}

#[test]
fn registered_folders_share_a_path_prefix_and_nested_roots_are_checked_independently() {
    let mut p = Project::new();
    let nested = p.root.join("pictures");
    let spare = p.outer.join("notes");
    fs::create_dir(&nested).unwrap();
    fs::create_dir(&spare).unwrap();
    p.scope.folders.extend([folder(&nested), folder(&spare)]);
    let before = p.capture();
    p.write("page", "first");
    p.write("pictures/page", "second");
    fs::write(spare.join("page"), "third").unwrap();
    let result = compare(before, p.capture());
    assert!(!result.incomplete);
    assert_eq!(
        result.files.iter().map(|(f, _)| f.path.as_str()).collect::<Vec<_>>(),
        ["book/page", "book/pictures/page", "notes/page"]
    );
    let before = p.capture();
    fs::rename(nested, p.outer.join("old")).unwrap();
    p.write("pictures/page", "replacement");
    let replaced = compare(before, p.capture());
    assert!(replaced.incomplete && replaced.files.is_empty());
}

#[test]
fn large_files_use_a_digest_and_bounded_comparisons_report_their_limits() {
    let p = Project::new();
    p.write("large", vec![b'x'; MAX_TEXT_FILE + 1]);
    let baseline = p.capture();
    assert!(baseline.files[Path::new("large")].text().is_none());
    let unchanged = compare(baseline, p.capture());
    assert!(!unchanged.incomplete && unchanged.files.is_empty());
    let before = p.capture();
    p.write("large", vec![b'y'; MAX_TEXT_FILE + 1]);
    let modified = compare(before, p.capture());
    assert!(modified.incomplete);
    assert_eq!(modified.files[0].0.detail, ChangeDetail::Unavailable);
    let before = p.capture();
    File::create(p.root.join("large"))
        .unwrap()
        .set_len((MAX_FILE + 1) as u64)
        .unwrap();
    let over_limit = compare(before, p.capture());
    assert!(over_limit.incomplete && over_limit.files.is_empty());
}

#[test]
fn streamed_files_distinguish_binary_data_after_a_text_header_from_split_unicode() {
    let p = Project::new();
    let before = p.capture();
    let mut bytes = vec![b'x'; MAX_TEXT_FILE + 1];
    bytes[MAX_TEXT_FILE] = 0xff;
    p.write("image.bin", bytes);
    let binary = compare(before, p.capture());
    assert!(!binary.incomplete);
    assert_eq!(binary.files[0].0.detail, ChangeDetail::Binary);
    assert!(binary.files[0].1.is_none());
    fs::remove_file(p.root.join("image.bin")).unwrap();
    let before = p.capture();
    let mut bytes = vec![b'x'; MAX_TEXT_FILE + 1];
    bytes[4095..4097].copy_from_slice("\u{85}".as_bytes());
    p.write("map.bin", bytes);
    let control = compare(before, p.capture());
    assert_eq!(control.files[0].0.detail, ChangeDetail::Binary);
    assert!(!control.incomplete);
    fs::remove_file(p.root.join("map.bin")).unwrap();
    let paragraph = "船".repeat(1500);
    p.write("page", &paragraph);
    assert_eq!(p.capture().files[Path::new("page")].text(), Some(paragraph.as_str()));
    let pages = "船".repeat(MAX_TEXT_FILE / 3 + 1);
    p.write("pages", &pages);
    let snapshot = p.capture();
    let Contents::Digest(hash) = &snapshot.files[Path::new("pages")] else {
        panic!("split Unicode was treated as binary");
    };
    assert_eq!(*hash, Contents::Text(pages.into()).digest());
}

#[test]
fn hashing_that_runs_out_of_time_leaves_large_files_out_and_still_reports_text_edits() {
    let p = Project::new();
    p.write("large", vec![b'x'; MAX_TEXT_FILE + 1]);
    p.write("other", vec![b'x'; MAX_TEXT_FILE + 1]);
    for hash in [Duration::ZERO, Duration::from_nanos(1)] {
        p.write("page", "first\n");
        let before = p.capture();
        assert!(!before.incomplete);
        p.write("page", "second\n");
        let after = super::capture(&p.scope, &[], TimeLimits { hash, ..UNHURRIED });
        assert!(after.incomplete && !after.stopped);
        assert_eq!(after.skipped, ["large", "other"].map(PathBuf::from).into());
        let result = compare(before, after);
        assert!(result.incomplete);
        assert_eq!(result.files.len(), 1);
        assert_eq!(result.files[0].0.path, "page");
        assert_eq!(result.files[0].1.as_deref(), Some("@@ -1 +1 @@\n-first\n+second\n"));
    }
}

#[test]
fn a_capture_that_runs_out_of_time_is_incomplete_and_reports_no_deletion() {
    let p = Project::new();
    p.write("page", "text");
    let before = p.capture();
    let capture = Duration::ZERO;
    let after = super::capture(&p.scope, &[], TimeLimits { capture, ..UNHURRIED });
    assert!(after.stopped && after.files.is_empty());
    let result = compare(before, after);
    assert!(result.incomplete && result.files.is_empty());
}

#[test]
fn a_comparison_that_runs_out_of_time_is_incomplete() {
    let p = Project::new();
    let before = p.capture();
    p.write("page", "text");
    let compare = Duration::ZERO;
    let result = super::compare(&before, &p.capture(), TimeLimits { compare, ..UNHURRIED });
    assert!(result.incomplete && result.files.is_empty());
}

#[test]
fn the_diff_budget_counts_each_line_once_for_all_line_endings() {
    for ending in ["\r\n", "\n", "\r"] {
        let text = ending.repeat(MAX_DIFF_LINES);
        let diff = |body: String| {
            difference(
                None,
                Some(&Contents::Text(body.into())),
                MAX_DIFF,
                Instant::now() + UNHURRIED.compare,
            )
        };
        assert!(diff(text.clone()).is_some(), "{ending:?}");
        assert!(diff(text + "x").is_none(), "{ending:?}");
    }
}

#[test]
fn change_and_diff_budgets_apply_to_utf8_and_many_small_files() {
    let p = Project::new();
    let before = p.capture();
    for n in 0..MAX_CHANGES + 1 {
        p.write(
            &format!("page-{n:03}"),
            if n < 5 {
                "日".repeat(MAX_DIFF / 3 + 1)
            } else {
                String::new()
            },
        );
    }
    let result = compare(before, p.capture());
    assert!(result.incomplete);
    assert_eq!(result.files.len(), MAX_CHANGES);
    assert!(result.files[0].1.as_ref().unwrap().ends_with(TRUNCATED_DIFF));
    assert!(
        result
            .files
            .iter()
            .all(|(_, d)| d.as_ref().is_none_or(|d| d.len() <= MAX_DIFF))
    );
    assert!(
        result
            .files
            .iter()
            .filter_map(|(_, d)| d.as_ref())
            .map(String::len)
            .sum::<usize>()
            <= MAX_DIFFS
    );
    assert_eq!(result.files[4].0.detail, ChangeDetail::Unavailable);
}

#[test]
fn a_later_capture_shares_equal_text_and_holds_only_large_contents_that_changed() {
    let p = Project::new();
    p.write("same", "page\n");
    p.write("edited", "first\n");
    p.write("same.bin", vec![0; MAX_TEXT_FILE + 1]);
    p.write("edited.bin", vec![1; MAX_TEXT_FILE + 1]);
    let before = p.capture();
    p.write("edited", "other\n");
    p.write("edited.bin", vec![2; MAX_TEXT_FILE + 1]);
    p.write("copy.bin", vec![0; MAX_TEXT_FILE + 1]);
    let holding = |large| Holding {
        large,
        earlier: Some(&before),
    };
    let after = capture_holding(&p.scope, &[], UNHURRIED, holding(true));
    let shared = |path: &str| {
        let text = |snapshot: &Snapshot| snapshot.files[Path::new(path)].text().unwrap().as_ptr();
        text(&before) == text(&after)
    };
    assert!(shared("same") && !shared("edited"));
    let changed: BTreeSet<_> = ["edited.bin", "copy.bin"]
        .map(|path| after.files[Path::new(path)].digest())
        .into();
    assert_eq!(after.large.keys().copied().collect::<BTreeSet<_>>(), changed);
    let unkept = capture_holding(&p.scope, &[], UNHURRIED, holding(false));
    assert!(unkept.large.is_empty());
    assert!(!unkept.incomplete && unkept.files.len() == after.files.len());
}

#[test]
fn an_earlier_text_is_not_hashed_to_see_whether_a_large_file_changed() {
    let p = Project::new();
    p.write("page", "page\n");
    let before = p.capture();
    let holding = Holding {
        large: true,
        earlier: Some(&before),
    };
    let mut scan = scan_with_no_text_left(&p, holding);
    scan.folder(&p.root, &p.scope.folders[0]).unwrap();
    let after = scan.snapshot;
    let digest = after.files[Path::new("page")].known_digest().unwrap();
    assert_eq!(after.large[&digest], b"page\n");
    assert!(changed_paths(&before, &after).is_empty());
}

mod sharing {
    use super::*;
    use crate::project::recovery::{Ending, Keeper, Start};
    use proptest::prelude::*;
    use std::os::unix::fs::PermissionsExt;

    #[derive(Clone, Debug)]
    enum Held {
        Nothing,
        Text(u8),
        Binary(u8),
        LargeText(u8),
        LargeBinary(u8),
        Link,
        Unreadable(u8),
    }

    type Tree = Vec<(Held, u32)>;
    type Kept = Vec<(String, Option<[u8; 32]>, u32, Option<Vec<u8>>)>;

    fn paths() -> Vec<String> {
        let probe = format!("claude-{}/fswatch-probe-0123456789ab/probe", crate::sys::current_uid());
        [
            ".gitignore",
            "0",
            "1",
            "a/0",
            "a/page",
            "b/page",
            "run.sh",
            probe.as_str(),
        ]
        .map(str::to_owned)
        .into()
    }

    fn small(variant: u8) -> String {
        match variant {
            0 | 1 => variant.to_string(),
            _ => format!("first\nvariant {variant}\nlast\n"),
        }
    }

    fn large(first: u8, variant: u8) -> Vec<u8> {
        let mut bytes = vec![first; MAX_TEXT_FILE + 1];
        bytes[MAX_TEXT_FILE] = b'0' + variant;
        bytes
    }

    fn tree() -> impl Strategy<Value = Tree> {
        let held = prop_oneof![
            3 => Just(Held::Nothing),
            8 => (0u8..4).prop_map(Held::Text),
            2 => (0u8..2).prop_map(Held::Binary),
            1 => (0u8..2).prop_map(Held::LargeText),
            2 => (0u8..2).prop_map(Held::LargeBinary),
            1 => Just(Held::Link),
            1 => (0u8..2).prop_map(Held::Unreadable),
        ];
        let mode = prop::sample::select(vec![0o600, 0o644, 0o750]);
        prop::collection::vec((held, mode), paths().len())
    }

    fn put(p: &Project, tree: &Tree) {
        for (path, (held, mode)) in paths().iter().zip(tree) {
            let full = p.root.join(path);
            let _ = fs::remove_file(&full);
            match held {
                Held::Nothing => continue,
                Held::Text(variant) | Held::Unreadable(variant) => p.write(path, small(*variant)),
                Held::Binary(variant) => p.write(path, [0, *variant]),
                Held::LargeText(variant) => p.write(path, large(b'x', *variant)),
                Held::LargeBinary(variant) => p.write(path, large(0, *variant)),
                Held::Link => {
                    fs::create_dir_all(full.parent().unwrap()).unwrap();
                    symlink("run.sh", &full).unwrap();
                    continue;
                }
            }
            let mode = if matches!(held, Held::Unreadable(_)) { 0 } else { *mode };
            fs::set_permissions(full, fs::Permissions::from_mode(mode)).unwrap();
        }
    }

    fn stop_after(snapshot: &mut Snapshot, count: Option<usize>) {
        let Some(count) = count else { return };
        let left_out: Vec<_> = snapshot.files.keys().skip(count).cloned().collect();
        for path in left_out {
            snapshot.files.remove(&path);
            snapshot.modes.remove(&path);
            snapshot.groups.remove(&path);
            snapshot.entries.remove(&path);
        }
        snapshot.stopped = true;
        snapshot.stopped_in = Some(PathBuf::new());
    }

    fn kept_by_copying(before: &Snapshot, after: &Snapshot) -> Kept {
        changed_paths(before, after)
            .into_iter()
            .map(|path| {
                let left = after
                    .files
                    .get(path)
                    .filter(|file| !matches!(file, Contents::WatcherProbe(_)));
                let digest = left.map(Contents::digest);
                let bytes = left.map(|file| match file.text() {
                    Some(text) => text.as_bytes().to_vec(),
                    None => after.large[&file.digest()].clone(),
                });
                let mode = left.map_or(0, |_| after.modes[path]);
                (path.to_str().unwrap().to_owned(), digest, mode, bytes)
            })
            .collect()
    }

    fn kept_in(state: &Path) -> (Kept, bool, BTreeSet<PathBuf>) {
        let conn = rusqlite::Connection::open(Keeper::file(state)).unwrap();
        let rows = conn
            .prepare(
                "SELECT path,f.digest,mode,data FROM files f LEFT JOIN contents c ON c.digest=f.digest
                 WHERE after ORDER BY path",
            )
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        let (partial, missing): (_, String) = conn
            .query_row("SELECT partial,missing FROM points WHERE ended", [], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })
            .unwrap();
        (rows, partial, serde_json::from_str(&missing).unwrap())
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(48))]

        #[test]
        fn sharing_with_the_earlier_snapshot_changes_no_comparison_and_no_recovery_entry(
            trees in (tree(), tree()),
            unedited in prop::collection::vec(any::<bool>(), 8),
            stops in (prop::option::weighted(0.2, 0usize..6), prop::option::weighted(0.2, 0usize..6)),
        ) {
            let (start, mut end) = trees;
            for (place, _) in unedited.iter().enumerate().filter(|(_, same)| **same) {
                end[place] = start[place].clone();
            }
            let p = Project::new();
            let state = p.outer.join("state");
            fs::create_dir(&state).unwrap();
            put(&p, &start);
            let mut before = p.capture();
            stop_after(&mut before, stops.0);
            put(&p, &end);
            let mut plain = p.capture();
            let holding = Holding { large: true, earlier: Some(&before) };
            let mut shared = capture_holding(&p.scope, &[], UNHURRIED, holding);
            let holding = Holding { large: false, earlier: Some(&before) };
            let mut unkept = capture_holding(&p.scope, &[], UNHURRIED, holding);
            for after in [&mut plain, &mut shared, &mut unkept] {
                stop_after(after, stops.1);
            }

            let seen = |snapshot: &Snapshot| -> Vec<_> {
                snapshot
                    .files
                    .iter()
                    .map(|(path, file)| (path.clone(), std::mem::discriminant(file), file.digest()))
                    .collect()
            };
            prop_assert_eq!(seen(&plain), seen(&shared));
            prop_assert_eq!(seen(&plain), seen(&unkept));
            prop_assert!(unkept.large.is_empty());
            prop_assert_eq!(&plain.entries, &shared.entries);
            prop_assert_eq!(&plain.modes, &shared.modes);
            prop_assert_eq!(&plain.folders, &shared.folders);
            prop_assert_eq!(&plain.groups, &shared.groups);
            prop_assert_eq!(&plain.git_heads, &shared.git_heads);
            prop_assert_eq!((&plain.skipped, &plain.ignored), (&shared.skipped, &shared.ignored));
            prop_assert_eq!(plain.is_partial(), shared.is_partial());

            let text_or_digest = |file: &&Contents| !matches!(file, Contents::WatcherProbe(_));
            let changed = changed_paths(&before, &shared);
            for (path, file) in before.files.iter().filter(|(_, file)| text_or_digest(file)) {
                let later = shared.files.get(path).filter(text_or_digest);
                let edited = later.is_some_and(|later| later.digest() != file.digest());
                let covered = before.covers(path) && shared.covers(path);
                prop_assert!(!edited || !covered || changed.contains(path.as_path()), "{path:?} was edited");
            }

            let expected = super::super::compare(&before, &plain, UNHURRIED);
            let found = super::super::compare(&before, &shared, UNHURRIED);
            prop_assert_eq!(&expected.files, &found.files);
            prop_assert_eq!(expected.incomplete, found.incomplete);
            prop_assert_eq!(expected.same_metadata, found.same_metadata);
            prop_assert_eq!(&super::super::compare(&before, &unkept, UNHURRIED).files, &expected.files);
            for path in changed_paths(&before, &shared) {
                let large = shared.files.get(path).and_then(Contents::known_digest);
                prop_assert!(large.is_none_or(|digest| shared.large.contains_key(&digest)), "{path:?}");
            }
            for (file, _) in &found.files {
                let gone = fs::symlink_metadata(p.root.join(&file.path)).is_err();
                prop_assert!(file.kind != ChangeKind::Deleted || (gone && !shared.stopped));
                prop_assert!(file.kind != ChangeKind::Added || !before.stopped);
            }

            let expected = (
                kept_by_copying(&before, &plain),
                before.is_partial() || plain.is_partial(),
                before.skipped.union(&plain.skipped).cloned().collect(),
            );
            let keeper = Keeper::start(&state).unwrap().0;
            let large = before.take_large();
            let before = Arc::new(before);
            let start = Start {
                point: "point".into(),
                project: "p".into(),
                at: 1,
                scope: p.scope.clone(),
                snapshot: before.clone(),
                large,
            };
            prop_assert!(keeper.save_start(start));
            prop_assert!(keeper.save_end("point".into(), Ending::new(&before, shared)));
            prop_assert!(keeper.settled());
            prop_assert_eq!(kept_in(&state), expected);
        }
    }
}
