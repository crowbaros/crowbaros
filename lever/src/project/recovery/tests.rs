mod copy_starts;
pub(super) mod staging;

use super::keep::{Book, Change, insert_file, keep};
use super::restore::{Swapped, put_back};
use super::*;
use crate::project::Folder;
use crate::project::history::{Holding, Snapshot};
use crowbar_protocol::lever::DirectoryIdentity;
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::sync::Arc;

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";
const UNHURRIED: TimeLimits = TimeLimits::new(Duration::from_secs(600), Duration::from_secs(600));

#[test]
fn concurrent_copies_can_all_open_the_first_recovery_database() {
    let kit = Kit::new();
    kit.write("page", "original");
    let start = std::sync::Barrier::new(4);
    std::thread::scope(|scope| {
        for index in 0..4 {
            let kit = &kit;
            let start = &start;
            scope.spawn(move || {
                start.wait();
                let mut book = kit.keeper.open().unwrap();
                let point = format!("c-{index}:snapshot");
                assert!(book.point(&point).unwrap().is_none());
                let mut snapshot = history::capture(&kit.scope, &[], UNHURRIED);
                book.save_start(&Start {
                    point,
                    project: "p".into(),
                    at: 1,
                    scope: kit.scope.clone(),
                    large: snapshot.take_large(),
                    snapshot: Arc::new(snapshot),
                })
                .unwrap();
                let mode: String = book
                    .conn
                    .query_row("PRAGMA journal_mode", [], |row| row.get(0))
                    .unwrap();
                assert_eq!(mode, "wal");
            });
        }
    });
    let book = kit.book();
    for index in 0..4 {
        assert!(book.point(&format!("c-{index}:snapshot")).unwrap().is_some());
    }
}

struct Kit {
    outer: PathBuf,
    root: PathBuf,
    scope: Scope,
    keeper: Keeper,
    reported: Reported,
    registered: Vec<String>,
}

fn folder(path: &Path) -> Folder {
    Folder {
        path: path.to_str().unwrap().to_owned(),
        identity: DirectoryIdentity::at(path).unwrap().0,
    }
}

impl Kit {
    fn new() -> Self {
        let outer = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("lever-recovery-{}", crate::sys::random_hex(8)));
        let root = outer.join("book");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(outer.join("state")).unwrap();
        Self {
            scope: Scope {
                cwd: root.to_str().unwrap().to_owned(),
                folders: vec![folder(&root)],
                excluded: BTreeSet::new(),
                excluded_identities: BTreeSet::new(),
            },
            keeper: Keeper::start(&outer.join("state")).unwrap().0,
            reported: Reported::default(),
            registered: Vec::new(),
            root,
            outer,
        }
    }

    fn write(&self, path: &str, contents: impl AsRef<[u8]>) {
        let target = self.root.join(path);
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        fs::write(target, contents).unwrap();
    }

    fn read(&self, path: &str) -> Option<Vec<u8>> {
        fs::read(self.root.join(path)).ok()
    }

    fn text(&self, path: &str) -> String {
        String::from_utf8(self.read(path).unwrap()).unwrap()
    }

    fn full(&self, path: &str) -> String {
        self.root.join(path).to_str().unwrap().to_owned()
    }

    fn begin(&self, point: &str) -> Arc<Snapshot> {
        let mut snapshot = history::capture(&self.scope, &[], UNHURRIED);
        let large = snapshot.take_large();
        let snapshot = Arc::new(snapshot);
        assert!(self.keeper.save_start(Start {
            point: point.into(),
            project: "p".into(),
            at: 1,
            scope: self.scope.clone(),
            snapshot: snapshot.clone(),
            large,
        }));
        snapshot
    }

    fn end(&self, point: &str, before: &Snapshot) {
        let holding = Holding {
            large: true,
            earlier: Some(before),
        };
        let after = history::capture_holding(&self.scope, &[], UNHURRIED, holding);
        assert!(self.keeper.save_end(point.into(), Ending::new(before, after)));
    }

    /// One turn whose harness reports each file it is given.
    fn turn(&mut self, edits: &[(&str, Option<&[u8]>)]) {
        let before = self.begin("point");
        for (path, contents) in edits {
            match contents {
                Some(contents) => self.write(path, contents),
                None => fs::remove_file(self.root.join(path)).unwrap(),
            }
            self.reported.own.insert(self.full(path));
        }
        self.end("point", &before);
    }

    fn restart(&mut self) {
        assert!(self.keeper.settled());
        self.keeper = Keeper::start(&self.outer.join("state")).unwrap().0;
    }

    fn job(&self, restore: Option<&str>, act: Act) -> RecoveryJob {
        RecoveryJob {
            keeper: self.keeper.clone(),
            settlement: Default::default(),
            thread: "t".into(),
            turn: 1,
            project: "p".into(),
            selection: RecoveryScope::Turn,
            members: vec![Member {
                point: "point".into(),
                task: None,
                scope: self.scope.clone(),
                thread: "t".into(),
                turn: 1,
                reports: {
                    let reported = self.reported.clone();
                    Arc::new(move |_| Ok(reported.clone()))
                },
            }],
            incomplete: false,
            restore: restore.map(str::to_owned),
            registered: self.registered.clone(),
            act,
            now: 2,
        }
    }

    fn preview_of(&self, restore: Option<&str>) -> RecoveryPreview {
        match self.job(restore, Act::Preview).run().unwrap() {
            Recovery::Preview(preview) => *preview,
            Recovery::Done(_) => panic!("a preview changed files"),
        }
    }

    fn two_turns(&self) -> RecoveryJob {
        let mut job = self.job(None, Act::Preview);
        job.turn = 0;
        job.selection = RecoveryScope::Thread;
        job.members.insert(
            0,
            Member {
                point: "second".into(),
                turn: 2,
                ..job.members[0].clone()
            },
        );
        job
    }

    fn three_turns(&self) -> RecoveryJob {
        let mut job = self.two_turns();
        job.members.insert(
            0,
            Member {
                point: "third".into(),
                turn: 3,
                ..job.members[0].clone()
            },
        );
        job
    }

    fn preview(&self) -> RecoveryPreview {
        self.preview_of(None)
    }

    fn try_restore(&self, seen: &RecoveryPreview, include: &[&str]) -> Result<Recovery, ProjectError> {
        self.job(
            seen.restore.as_deref(),
            Act::Restore {
                digest: seen.digest.clone(),
                include: include.iter().map(|path| (*path).to_owned()).collect(),
            },
        )
        .run()
    }

    fn restore(&self, seen: &RecoveryPreview, include: &[&str]) -> RecoveredFiles {
        match self.try_restore(seen, include).unwrap() {
            Recovery::Done(done) => *done,
            Recovery::Preview(_) => panic!("the preview was out of date"),
        }
    }

    fn book(&self) -> Book {
        self.keeper.open().unwrap()
    }

    fn interrupted_step(&self, book: &Book, path: &str, temporary: &str, swapped: bool) {
        let places = Places::open(&self.root, &self.scope, &[&self.scope], &[]).unwrap();
        let mut place = places.place(path, None).ok().flatten().unwrap();
        place.identify_swap(temporary, swapped);
        place.save_step(book, "stopped", path);
    }

    fn holds_no_temporary_file(&self) -> bool {
        self.holds_no_temporary_file_in("")
    }

    fn holds_no_temporary_file_in(&self, folder: &str) -> bool {
        fs::read_dir(self.root.join(folder)).unwrap().all(|entry| {
            !entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".crowbar-restore")
        })
    }
}

impl Drop for Kit {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.outer);
    }
}

fn outcomes(preview: &RecoveryPreview) -> Vec<(&str, RecoveryOutcome, Option<RecoveryConflict>)> {
    preview
        .files
        .iter()
        .map(|file| (file.path.as_str(), file.outcome, file.conflict))
        .collect()
}

#[test]
fn a_document_an_image_and_uncommitted_work_come_back_after_a_restart() {
    for git in [false, true] {
        let mut kit = Kit::new();
        if git {
            git2::Repository::init(&kit.root).unwrap();
        }
        let long = "a long line of the draft\n".repeat(40_000);
        kit.write("chapter.txt", "uncommitted draft\n");
        kit.write("long.txt", &long);
        kit.write("art/cover.png", PNG);
        kit.write("run.sh", "#!/bin/sh\n");
        fs::set_permissions(kit.root.join("run.sh"), fs::Permissions::from_mode(0o750)).unwrap();
        kit.write("untouched", "same\n");
        kit.turn(&[
            ("chapter.txt", Some(b"rewritten\n")),
            ("long.txt", Some(b"cut\n")),
            ("art/cover.png", Some(b"\x89PNG\0other")),
            ("run.sh", None),
            ("extra/new.txt", Some(b"new\n")),
        ]);
        kit.restart();
        let seen = kit.preview();
        assert!(!seen.incomplete);
        assert_eq!(seen.folders, [kit.root.to_str().unwrap()]);
        assert_eq!(seen.files.len(), 5);
        assert!(seen.files.iter().all(|file| file.outcome == RecoveryOutcome::Restores));
        assert_eq!(kit.text("chapter.txt"), "rewritten\n");
        let done = kit.restore(&seen, &[]);
        assert_eq!((done.restored.len(), done.left.len()), (5, 0));
        assert_eq!(kit.text("chapter.txt"), "uncommitted draft\n");
        assert_eq!(kit.text("long.txt"), long);
        assert_eq!(kit.read("art/cover.png").unwrap(), PNG);
        assert_eq!(kit.read("extra/new.txt"), None);
        let mode = fs::metadata(kit.root.join("run.sh")).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o750);
        assert!(kit.holds_no_temporary_file());
        kit.restart();
        let undo = kit.preview_of(done.restore.as_deref());
        assert_eq!(kit.restore(&undo, &[]).restored.len(), 5);
        assert_eq!(kit.text("chapter.txt"), "rewritten\n");
        assert_eq!(kit.text("extra/new.txt"), "new\n");
        assert_eq!(kit.read("run.sh"), None);
    }
}

#[test]
fn the_digest_includes_changed_files_beyond_the_first_page() {
    let mut kit = Kit::new();
    let names: Vec<_> = (0..=MAX_FILES).map(|i| format!("{i:05}")).collect();
    let edits: Vec<_> = names
        .iter()
        .map(|name| (name.as_str(), Some(b"added".as_slice())))
        .collect();
    kit.turn(&edits);
    let first = kit.preview();
    assert_eq!(first.more, 1);
    kit.write(names.last().unwrap(), "by someone else");
    let next = kit.preview();
    assert_eq!(first.files, next.files);
    assert_ne!(first.digest, next.digest);
    let Recovery::Preview(stale) = kit.try_restore(&first, &[]).unwrap() else {
        panic!("stale preview applied");
    };
    assert!(stale.stale);
    assert_eq!(kit.text(&names[0]), "added");
}

#[test]
#[ignore = "measure a full preview on an idle worker"]
fn preview_ten_thousand_changes_with_five_hundred_ignore_rules() {
    let mut kit = Kit::new();
    let names = (0..10_000).map(|i| format!("part/{i:05}")).collect::<Vec<_>>();
    for name in &names {
        kit.write(name, "before\n");
    }
    let edits = names
        .iter()
        .map(|name| (name.as_str(), Some(b"after\n".as_slice())))
        .collect::<Vec<_>>();
    kit.turn(&edits);
    kit.restart();
    let mut rules = (0..499).map(|i| format!("notes-{i}\n")).collect::<String>();
    rules.push_str("part/00000\n");
    for ignore in ["", &rules] {
        kit.write(".gitignore", ignore);
        let start = std::time::Instant::now();
        let seen = kit.preview();
        let elapsed = start.elapsed();
        eprintln!("10,000 files, {} rules, {elapsed:?}", ignore.lines().count());
        assert!(!seen.incomplete);
        assert_eq!(seen.files.len() + seen.more as usize, names.len());
        assert_eq!(
            seen.files[0].path,
            if ignore.is_empty() { "part/00000" } else { "part/00001" }
        );
        assert!(seen.files.iter().all(|file| file.outcome == RecoveryOutcome::Restores));
        assert!(elapsed < Duration::from_secs(5), "{elapsed:?}");
    }
}

#[test]
fn a_large_turn_saved_by_a_slow_writer_comes_back_whole_after_a_restart() {
    const PAGES: usize = 135;
    let large = |last: u8| {
        let mut bytes = vec![0; 700 * 1024];
        bytes.push(last);
        bytes
    };
    let mut kit = Kit::new();
    let names: Vec<_> = (0..PAGES).map(|number| format!("part/{number:03}")).collect();
    let mode_of = |number: usize| [0o600, 0o644, 0o750][number % 3];
    let mode = |kit: &Kit, name: &str| fs::metadata(kit.root.join(name)).unwrap().permissions().mode() & 0o777;
    for (number, name) in names.iter().enumerate() {
        kit.write(name, format!("before {}\n", number % 7));
        fs::set_permissions(kit.root.join(name), fs::Permissions::from_mode(mode_of(number))).unwrap();
    }
    for (name, last) in [("same.bin", 1), ("edited.bin", 1), ("gone.bin", 1), ("map.bin", 2)] {
        kit.write(name, large(last));
    }
    assert!(kit.keeper.settled());
    let keeper = kit.keeper.clone();
    let writing = keeper.restoring.lock().unwrap();
    assert!(keeper.prune(BTreeSet::from(["point".into()])));
    let before = kit.begin("point");
    for (number, name) in names.iter().enumerate() {
        kit.write(name, format!("after! {}\n", number % 7));
    }
    kit.write("edited.bin", large(3));
    kit.write("map.bin", large(1));
    kit.write("copy.bin", large(3));
    fs::remove_file(kit.root.join("gone.bin")).unwrap();
    kit.end("point", &before);
    drop(before);
    assert!(kit.book().point("point").unwrap().is_none());
    drop(writing);
    kit.restart();

    let everything = names
        .iter()
        .map(String::as_str)
        .chain(["edited.bin", "map.bin", "copy.bin", "gone.bin"]);
    let everything: Vec<_> = everything.collect();
    kit.reported.own = everything.iter().map(|name| kit.full(name)).collect();
    let seen = kit.preview();
    assert!(!seen.incomplete);
    assert_eq!(seen.files.len(), PAGES + 4);
    let done = kit.restore(&seen, &[]);
    assert_eq!((done.restored.len(), done.left.len()), (PAGES + 4, 0));
    for (number, name) in names.iter().enumerate() {
        assert_eq!(kit.text(name), format!("before {}\n", number % 7));
        assert_eq!(mode(&kit, name), mode_of(number));
    }
    for (name, last) in [("same.bin", 1), ("edited.bin", 1), ("gone.bin", 1), ("map.bin", 2)] {
        assert_eq!(kit.read(name).unwrap(), large(last));
    }
    assert_eq!(kit.read("copy.bin"), None);

    kit.restart();
    let undo = kit.preview_of(done.restore.as_deref());
    assert_eq!(kit.restore(&undo, &[]).restored.len(), PAGES + 4);
    for (number, name) in names.iter().enumerate() {
        assert_eq!(kit.text(name), format!("after! {}\n", number % 7));
        assert_eq!(mode(&kit, name), mode_of(number));
    }
    for (name, last) in [("edited.bin", 3), ("map.bin", 1), ("copy.bin", 3)] {
        assert_eq!(kit.read(name).unwrap(), large(last));
    }
    assert_eq!(kit.read("gone.bin"), None);
}

#[test]
fn later_edits_stay_and_edits_that_meet_or_have_no_known_author_are_conflicts() {
    let mut kit = Kit::new();
    let page = |first: &str, last: &str| format!("{first}\ntwo\nthree\nfour\n{last}\n");
    kit.write("apart", page("one", "five"));
    kit.write("same-line", page("one", "five"));
    kit.write("image", PNG);
    kit.write("command", "before\n");
    kit.write("shared", "before\n");
    kit.write("undone", "before\n");
    kit.turn(&[
        ("apart", Some(page("turn", "five").as_bytes())),
        ("same-line", Some(page("turn", "five").as_bytes())),
        ("image", Some(b"\0turn")),
        ("command", Some(b"after\n")),
        ("shared", Some(b"after\n")),
        ("undone", Some(b"after\n")),
    ]);
    kit.reported.own.remove(&kit.full("command"));
    let other = BTreeSet::from(["t-other".to_owned()]);
    kit.reported.during.insert(kit.full("shared"), other.clone());
    kit.reported.since.insert(kit.full("apart"), other);
    kit.write("apart", page("turn", "later"));
    kit.write("same-line", page("later", "five"));
    kit.write("image", b"\0later");
    kit.write("undone", "before\n");
    kit.write("unrelated", "mine\n");
    let seen = kit.preview();
    let conflict = |path, why| (path, RecoveryOutcome::Conflict, Some(why));
    assert_eq!(
        outcomes(&seen),
        [
            ("apart", RecoveryOutcome::KeepsLaterEdits, None),
            conflict("command", RecoveryConflict::Unattributed),
            conflict("shared", RecoveryConflict::Shared),
            conflict("image", RecoveryConflict::ChangedSince),
            conflict("same-line", RecoveryConflict::ChangedSince),
            ("undone", RecoveryOutcome::Unchanged, None),
        ]
    );
    assert_eq!(seen.files[0].threads, ["t-other"]);
    for refused in ["image", "same-line", "unrelated", "../state/recovery.db"] {
        assert!(
            matches!(kit.try_restore(&seen, &[refused]), Err(ProjectError::Invalid(_))),
            "{refused}"
        );
    }
    assert_eq!(kit.text("apart"), page("turn", "later"));
    assert_eq!(kit.restore(&seen, &["command"]).restored, ["apart", "command"]);
    assert_eq!(kit.text("apart"), page("one", "later"));
    assert_eq!(kit.text("command"), "before\n");
    assert_eq!(kit.text("shared"), "after\n");
    assert_eq!(kit.text("same-line"), page("later", "five"));
    assert_eq!(kit.read("image").unwrap(), b"\0later");
    assert_eq!(kit.text("unrelated"), "mine\n");
}

#[test]
fn a_preview_that_is_out_of_date_changes_nothing_and_comes_back_as_it_is_now() {
    let mut kit = Kit::new();
    kit.write("a", "before\n");
    kit.write("b", "before\n");
    kit.turn(&[("a", Some(b"after\n")), ("b", Some(b"after\n"))]);
    let seen = kit.preview();
    assert_eq!(seen, kit.preview());
    kit.write("b", "mine\n");
    let Recovery::Preview(now) = kit.try_restore(&seen, &[]).unwrap() else {
        panic!("a stale preview changed files");
    };
    assert!(now.stale);
    assert_eq!(kit.text("a"), "after\n");
    assert_eq!(kit.text("b"), "mine\n");
    let done = kit.restore(&now, &[]);
    assert_eq!(done.restored, ["a"]);
    let undo = kit.preview_of(done.restore.as_deref());
    kit.restore(&undo, &[]);
    assert!(
        matches!(kit.try_restore(&now, &[]), Ok(Recovery::Preview(_))),
        "the restores a preview names count too"
    );
}

#[test]
fn a_turn_that_never_ended_restores_only_what_the_person_names() {
    let mut kit = Kit::new();
    kit.write("a", "before\n");
    kit.write("b", "before\n");
    kit.write("c", "before\n");
    kit.begin("point");
    kit.write("a", "after\n");
    kit.write("new", "after\n");
    kit.write("b", "after\n");
    kit.reported
        .since
        .insert(kit.full("b"), BTreeSet::from(["t-other".to_owned()]));
    kit.restart();
    let seen = kit.preview();
    let conflict = |path, why| (path, RecoveryOutcome::Conflict, Some(why));
    assert_eq!(
        outcomes(&seen),
        [
            conflict("a", RecoveryConflict::Interrupted),
            conflict("new", RecoveryConflict::Interrupted),
            conflict("b", RecoveryConflict::ChangedSince),
        ]
    );
    assert!(kit.restore(&seen, &[]).restored.is_empty());
    assert_eq!(kit.restore(&seen, &["a", "new"]).restored, ["a", "new"]);
    assert_eq!(kit.text("a"), "before\n");
    assert_eq!(kit.read("new"), None);
    assert_eq!(kit.text("b"), "after\n");
}

#[test]
fn a_restore_that_cannot_write_every_file_changes_none() {
    let mut kit = Kit::new();
    kit.write("a", "before\n");
    kit.write("locked/b", "before\n");
    kit.write("gone/deep/c", "before\n");
    kit.turn(&[
        ("a", Some(b"after\n")),
        ("gone/deep/c", None),
        ("locked/b", Some(b"after\n")),
    ]);
    fs::remove_dir_all(kit.root.join("gone")).unwrap();
    let locked = kit.root.join("locked");
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o500)).unwrap();
    let seen = kit.preview();
    let failed = kit.try_restore(&seen, &[]);
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o700)).unwrap();
    if rustix::process::geteuid().is_root() {
        return;
    }
    assert!(matches!(failed, Err(ProjectError::Filesystem(_))));
    assert_eq!(kit.text("a"), "after\n");
    assert_eq!(kit.text("locked/b"), "after\n");
    assert!(!kit.root.join("gone").exists());
    assert!(kit.holds_no_temporary_file());
    assert!(kit.preview().restores.is_empty());
    assert_eq!(kit.restore(&seen, &[]).restored.len(), 3);
    assert_eq!(kit.text("gone/deep/c"), "before\n");
}

#[test]
fn a_restore_that_stopped_partway_is_cleaned_up_without_losing_an_edit() {
    let kit = Kit::new();
    let entry = |text: &str| Entry {
        digest: Sha256::digest(text).into(),
        mode: 0o600,
    };
    kit.begin("point");
    assert!(kit.keeper.settled());
    let book = kit.book();
    let files = [
        ("staged", Some("old"), Some("new"), Some("old"), Some("new")),
        ("swapped", Some("old"), Some("new"), Some("new"), Some("old")),
        ("swapped-restricted", Some("old"), Some("new"), Some("new"), Some("old")),
        ("swapped-edited", Some("old"), Some("new"), Some("mine"), None),
        ("raced", Some("old"), Some("new"), Some("new"), Some("mine")),
        ("removed", Some("old"), None, None, Some("old")),
        ("removed-raced", Some("old"), None, None, Some("mine")),
        ("waiting", Some("old"), None, Some("old"), None),
        ("unclear", Some("old"), Some("new"), Some("mine"), Some("theirs")),
        ("done", Some("old"), Some("new"), Some("new"), None),
        ("blocked/a", Some("old"), Some("new"), Some("new"), Some("old")),
    ];
    keep::NewPoint {
        id: "stopped",
        project: "p",
        parent: Some("point"),
        at: 2,
        scope: &kit.scope,
        missing: BTreeSet::new(),
        partial: false,
        stopped: false,
    }
    .insert(&book.conn)
    .unwrap();
    for (path, before, after, now, beside) in files {
        let temporary = format!(".crowbar-restore-{}", path.replace('/', "-"));
        insert_file(&book.conn, "stopped", false, path, before.map(entry), None).unwrap();
        insert_file(&book.conn, "stopped", true, path, after.map(entry), Some(&temporary)).unwrap();
        for text in before.into_iter().chain(after) {
            keep(&book.conn, &entry(text).digest, text.as_bytes()).unwrap();
        }
        for (name, text) in [
            (PathBuf::from(path), now),
            (Path::new(path).with_file_name(&temporary), beside),
        ] {
            if let Some(text) = text {
                kit.write(name.to_str().unwrap(), text);
                fs::set_permissions(kit.root.join(&name), fs::Permissions::from_mode(0o600)).unwrap();
            }
        }
        kit.interrupted_step(&book, path, &temporary, !matches!(path, "waiting" | "staged"));
    }
    let displaced = kit.root.join(".crowbar-restore-swapped-restricted");
    fs::set_permissions(displaced, fs::Permissions::from_mode(0o400)).unwrap();
    kit.write("mine", "never touched");
    git2::Repository::init(kit.root.join("blocked")).unwrap();
    book.conn
        .execute("UPDATE points SET staged=1 WHERE id='stopped'", [])
        .unwrap();
    drop(book);
    let seen = kit.preview();
    let restored: Vec<_> = kit
        .book()
        .changes("stopped")
        .unwrap()
        .into_iter()
        .map(|change| change.path)
        .collect();
    assert_eq!(
        restored,
        ["blocked/a", "done", "removed", "swapped", "swapped-edited", "unclear"]
    );
    kit.book().retain_within(0, 0).unwrap();
    assert!(
        kit.book().point("point").unwrap().is_some(),
        "an unfinished restore needs its turn"
    );
    let undo = kit.preview_of(Some("stopped"));
    assert!(undo.files.iter().all(|file| restored.contains(&file.path)), "{undo:?}");
    assert!(seen.restores[0].interrupted);
    fs::rename(kit.root.join("blocked/.git"), kit.outer.join("moved.git")).unwrap();
    assert!(kit.preview().restores[0].interrupted);
    assert!(kit.holds_no_temporary_file_in("blocked"));
    let restricted = "swapped-restricted";
    let mode = fs::metadata(kit.root.join(restricted)).unwrap().permissions().mode();
    assert_eq!((kit.text(restricted).as_str(), mode & 0o777), ("old", 0o400));
    for (path, _, _, now, beside) in files.into_iter().filter(|file| file.0 != restricted) {
        if path == "blocked/a" {
            continue;
        }
        let expected = if path.contains("raced") { beside } else { now };
        assert_eq!(kit.read(path).as_deref(), expected.map(str::as_bytes), "{path}");
        let temporary = kit.read(&format!(".crowbar-restore-{path}"));
        assert_eq!(temporary.is_some(), path == "unclear", "{path}");
    }
}

#[test]
fn a_restore_that_stopped_while_staging_never_touches_the_files() {
    let kit = Kit::new();
    kit.begin("point");
    assert!(kit.keeper.settled());
    let book = kit.book();
    keep::NewPoint {
        id: "stopped",
        project: "p",
        parent: Some("point"),
        at: 2,
        scope: &kit.scope,
        missing: BTreeSet::new(),
        partial: false,
        stopped: false,
    }
    .insert(&book.conn)
    .unwrap();
    let after = Some(found("before\n").entry);
    insert_file(&book.conn, "stopped", false, "a", Some(found("after\n").entry), None).unwrap();
    insert_file(&book.conn, "stopped", true, "a", after, Some(".crowbar-restore-a")).unwrap();
    insert_file(
        &book.conn,
        "stopped",
        true,
        "nested/b",
        after,
        Some(".crowbar-restore-b"),
    )
    .unwrap();
    kit.write("a", "before\n");
    kit.write(".crowbar-restore-a", "bef");
    keep(&book.conn, &found("before\n").entry.digest, b"before\n").unwrap();
    kit.interrupted_step(&book, "a", ".crowbar-restore-a", false);
    kit.write("nested/b", "before\n");
    kit.write("nested/.crowbar-restore-b", "mine");
    let preview = kit.preview();
    assert!(preview.restores.is_empty());
    assert!(
        preview
            .not_covered
            .iter()
            .any(|path| path == "nested/.crowbar-restore-b")
    );
    assert_eq!(kit.text("a"), "before\n");
    assert_eq!(kit.text("nested/b"), "before\n");
    assert_eq!(kit.text("nested/.crowbar-restore-b"), "mine");
    assert!(kit.holds_no_temporary_file());
}

#[test]
fn a_private_folder_comes_back_private_and_a_full_disk_after_the_swap_is_not_called_unchanged() {
    let mut kit = Kit::new();
    kit.write("private/deep/a", "before\n");
    fs::set_permissions(kit.root.join("private"), fs::Permissions::from_mode(0o750)).unwrap();
    fs::set_permissions(kit.root.join("private/deep"), fs::Permissions::from_mode(0o500)).unwrap();
    let before = kit.begin("point");
    fs::set_permissions(kit.root.join("private/deep"), fs::Permissions::from_mode(0o700)).unwrap();
    fs::remove_dir_all(kit.root.join("private")).unwrap();
    kit.reported.own.insert(kit.full("private/deep/a"));
    kit.end("point", &before);
    let seen = kit.preview();
    kit.book()
        .conn
        .execute_batch(
            "CREATE TRIGGER full BEFORE UPDATE OF ended ON points WHEN NEW.parent IS NOT NULL AND NEW.ended=1
             BEGIN SELECT RAISE(FAIL,'full'); END",
        )
        .unwrap();
    assert_eq!(kit.restore(&seen, &[]).restored, ["private/deep/a"]);
    let mode = |path: &str| fs::metadata(kit.root.join(path)).unwrap().permissions().mode() & 0o777;
    assert_eq!((mode("private"), mode("private/deep")), (0o750, 0o500));
    kit.book().conn.execute_batch("DROP TRIGGER full").unwrap();
    assert_eq!(kit.preview().restores.len(), 1);
    fs::set_permissions(kit.root.join("private/deep"), fs::Permissions::from_mode(0o700)).unwrap();
}

#[test]
fn an_unfinished_turn_is_compared_in_the_folders_it_began_in() {
    let mut kit = Kit::new();
    kit.write("sub/a", "before\n");
    kit.scope.cwd = kit.full("sub");
    kit.begin("point");
    fs::remove_dir_all(kit.root.join("sub")).unwrap();
    kit.write("new", "after\n");
    let other = kit.outer.join("library");
    fs::create_dir(&other).unwrap();
    fs::write(other.join("unrelated"), "mine").unwrap();
    kit.scope.folders.push(folder(&other));
    kit.registered = kit.scope.folders.iter().map(|folder| folder.identity.clone()).collect();
    let seen = kit.preview();
    let paths: Vec<_> = seen.files.iter().map(|file| file.path.as_str()).collect();
    assert_eq!((paths, seen.incomplete), (vec!["new", "sub/a"], false));
}

#[test]
fn old_points_wait_for_a_restore_to_finish() {
    let kit = Kit::new();
    kit.begin("point");
    assert!(kit.keeper.settled());
    let restoring = kit.keeper.restoring.lock().unwrap();
    assert!(kit.keeper.prune(BTreeSet::new()));
    std::thread::sleep(Duration::from_millis(50));
    assert!(kit.book().point("point").unwrap().is_some());
    drop(restoring);
    assert!(kit.keeper.settled());
    assert!(kit.book().point("point").unwrap().is_none());
}

#[test]
fn an_interrupted_or_refused_save_keeps_the_points_that_were_there() {
    let mut kit = Kit::new();
    kit.write("a", "before\n");
    kit.turn(&[("a", Some(b"after\n"))]);
    assert!(kit.keeper.settled());
    let snapshot = {
        kit.write("large", vec![b'x'; 400 * 1024]);
        history::capture(&kit.scope, &[], UNHURRIED)
    };
    let start = |point: &str| Start {
        point: point.into(),
        project: "p".into(),
        at: 3,
        scope: kit.scope.clone(),
        snapshot: Arc::new(history::capture(&kit.scope, &[], UNHURRIED)),
        large: BTreeMap::new().into_iter().collect(),
    };
    assert_eq!(snapshot.files.len(), 2);
    let mut book = kit.book();
    let pages: i64 = book.conn.query_row("PRAGMA page_count", [], |row| row.get(0)).unwrap();
    book.conn.pragma_update(None, "max_page_count", pages + 8).unwrap();
    assert!(matches!(book.save_start(&start("full")), Err(ProjectError::Storage(_))));
    let mut book = kit.book();
    book.free = |_| Some(1024);
    let low = book.save_start(&start("low")).unwrap_err();
    assert!(low.message().contains("too little free space"));
    assert!(book.point("full").unwrap().is_none() && book.point("low").unwrap().is_none());
    assert_eq!(kit.restore(&kit.preview(), &[]).restored, ["a"]);
}

#[test]
fn a_folder_that_is_away_replaced_or_no_longer_the_projects_is_refused() {
    let mut kit = Kit::new();
    kit.write("a", "before\n");
    kit.turn(&[("a", Some(b"after\n"))]);
    let seen = kit.preview();
    let away = kit.outer.join("away");
    fs::rename(&kit.root, &away).unwrap();
    assert!(kit.try_restore(&seen, &[]).is_err());
    fs::create_dir(&kit.root).unwrap();
    kit.write("a", "after\n");
    assert!(kit.try_restore(&seen, &[]).is_err());
    assert_eq!(kit.text("a"), "after\n");
    fs::remove_dir_all(&kit.root).unwrap();
    fs::rename(&away, &kit.root).unwrap();
    let folders = std::mem::take(&mut kit.scope.folders);
    assert!(kit.try_restore(&seen, &[]).is_err());
    kit.scope.folders = folders;
    assert_eq!(kit.restore(&seen, &[]).restored, ["a"]);
}

#[test]
fn recovery_does_not_follow_links_or_enter_another_project_or_repository() {
    let mut kit = Kit::new();
    for path in ["link/a", "other/a", "excluded/a", "repository/a", "bare/a"] {
        kit.write(path, "before\n");
    }
    let after: Option<&[u8]> = Some(b"after\n");
    kit.turn(&[
        ("link/a", after),
        ("other/a", after),
        ("excluded/a", after),
        ("repository/a", after),
        ("bare/a", after),
    ]);
    let outside = kit.outer.join("outside");
    fs::rename(kit.root.join("link"), &outside).unwrap();
    symlink(&outside, kit.root.join("link")).unwrap();
    git2::Repository::init(kit.root.join("repository")).unwrap();
    git2::Repository::init_bare(kit.root.join("bare")).unwrap();
    kit.registered.push(folder(&kit.root.join("other")).identity);
    kit.scope.excluded.insert(kit.root.join("excluded"));
    let seen = kit.preview();
    assert_eq!(seen.files.len(), 5);
    assert!(
        seen.files
            .iter()
            .all(|file| file.conflict == Some(RecoveryConflict::Unavailable))
    );
    assert!(kit.restore(&seen, &[]).restored.is_empty());
    assert_eq!(fs::read(outside.join("a")).unwrap(), b"after\n");
}

#[test]
fn a_file_ignored_since_and_a_root_that_became_a_repository_are_left_alone() {
    let mut kit = Kit::new();
    kit.write("settings", "one\ntwo\nthree\n");
    kit.write("part/deep/a", "before\n");
    kit.write("HEAD", "before\n");
    kit.turn(&[
        ("settings", Some(b"turn\ntwo\nthree\n")),
        ("part/deep/a", Some(b"after\n")),
        ("HEAD", Some(b"after\n")),
    ]);
    let first = kit.preview();
    kit.write(".gitignore", "settings\n");
    kit.write("part/.gitignore", "deep\n");
    kit.write("settings", "turn\ntwo\nthree\nlocal words\n");
    let seen = kit.preview();
    let left_out = |path| (path, RecoveryOutcome::Conflict, Some(RecoveryConflict::Unavailable));
    assert_eq!(
        outcomes(&seen),
        [
            ("HEAD", RecoveryOutcome::Restores, None),
            left_out("part/deep/a"),
            left_out("settings"),
        ]
    );
    git2::Repository::init_bare(&kit.root).unwrap();
    kit.write("HEAD", "after\n");
    for seen in [&first, &seen] {
        assert!(kit.try_restore(seen, &[]).is_err());
    }
    assert_eq!(kit.text("HEAD"), "after\n");
}

#[test]
fn clean_up_stays_inside_the_project_as_it_is_now() {
    let mut kit = Kit::new();
    kit.begin("point");
    assert!(kit.keeper.settled());
    let book = kit.book();
    keep::NewPoint {
        id: "stopped",
        project: "p",
        parent: Some("point"),
        at: 2,
        scope: &kit.scope,
        missing: BTreeSet::new(),
        partial: false,
        stopped: false,
    }
    .insert(&book.conn)
    .unwrap();
    let (old, new) = (Some(found("old").entry), Some(found("new").entry));
    insert_file(&book.conn, "stopped", false, "nested/a", old, None).unwrap();
    insert_file(&book.conn, "stopped", true, "nested/a", new, Some(".crowbar-restore-a")).unwrap();
    let staged = "UPDATE points SET staged=1 WHERE id='stopped'";
    book.conn.execute(staged, []).unwrap();
    for (path, text) in [("nested/a", "new"), ("nested/.crowbar-restore-a", "mine")] {
        kit.write(path, text);
        fs::set_permissions(kit.root.join(path), fs::Permissions::from_mode(0o600)).unwrap();
    }
    kit.interrupted_step(&book, "nested/a", ".crowbar-restore-a", true);
    let nested = folder(&kit.root.join("nested")).identity;
    kit.registered.push(nested);
    kit.restart();
    assert!(kit.preview().restores[0].interrupted);
    assert_eq!(kit.text("nested/a"), "new");
    assert_eq!(kit.text("nested/.crowbar-restore-a"), "mine");
    kit.registered.clear();
    kit.preview();
    assert_eq!(kit.text("nested/a"), "mine");
}

#[test]
fn files_that_can_go_back_come_first_when_there_are_too_many_to_list() {
    let mut kit = Kit::new();
    let write_many = |kit: &Kit, text: &str| {
        for number in 0..=MAX_FILES {
            kit.write(&format!("many/{number:04}"), text);
        }
    };
    write_many(&kit, "before\n");
    kit.write("z", "before\n");
    let before = kit.begin("point");
    write_many(&kit, "after\n");
    kit.write("z", "after\n");
    kit.reported.own.insert(kit.full("z"));
    kit.end("point", &before);
    assert!(kit.keeper.settled());
    write_many(&kit, "later\n");
    let seen = kit.preview();
    let first = seen.files[0].path.as_str();
    assert_eq!((first, seen.files.len(), seen.more), ("z", MAX_FILES, 2));
    assert_eq!(kit.restore(&seen, &[]).restored, ["z"]);
}

#[test]
fn a_new_ignore_rule_counts_also_where_the_folder_is_gone_and_new_coverage_needs_a_new_preview() {
    let mut kit = Kit::new();
    kit.write("notes/deep/draft.txt", "before\n");
    kit.turn(&[("notes/deep/draft.txt", None)]);
    fs::remove_dir_all(kit.root.join("notes")).unwrap();
    let seen = kit.preview();
    assert_eq!(
        outcomes(&seen),
        [("notes/deep/draft.txt", RecoveryOutcome::Restores, None)]
    );
    kit.write(".gitignore", "*.txt\n");
    assert!(matches!(kit.try_restore(&seen, &[]), Ok(Recovery::Preview(now)) if now.stale));
    assert!(!kit.root.join("notes").exists());

    let kit = Kit::new();
    kit.write(".gitignore", "local\n");
    kit.write("a", "before\n");
    kit.begin("point");
    kit.write("a", "after\n");
    let seen = kit.preview();
    kit.write("local", "x");
    assert!(matches!(kit.try_restore(&seen, &["a"]), Ok(Recovery::Preview(now)) if now.stale));
    assert_eq!(kit.text("a"), "after\n");
}

#[test]
fn what_is_left_out_is_named_and_sensitive_contents_are_never_kept() {
    let mut kit = Kit::new();
    kit.write(".gitignore", "drafts\n");
    kit.write("drafts/idea", "ignored words\n");
    kit.write(".env", "SECRET=1\n");
    kit.write("a", "before\n");
    symlink("a", kit.root.join("link")).unwrap();
    kit.turn(&[("a", Some(b"after\n"))]);
    let seen = kit.preview();
    assert_eq!(seen.not_covered, ["drafts", "link"]);
    let book = kit.book();
    for hidden in ["ignored words\n", "SECRET=1\n"] {
        assert!(!book.has(&Sha256::digest(hidden).into()).unwrap());
    }
    let mode = fs::metadata(Keeper::file(&kit.outer.join("state")))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
}

#[test]
fn one_preview_reuses_rules_only_within_their_folder_and_reads_them_again_before_writing() {
    let mut kit = Kit::new();
    git2::Repository::init(&kit.root).unwrap();
    for path in ["a/keep.txt", "a/hide.txt", "b/keep.txt", "b/local", "c/page"] {
        kit.write(path, "before");
    }
    kit.turn(&[
        ("a/keep.txt", Some(b"after")),
        ("a/hide.txt", Some(b"after")),
        ("b/keep.txt", Some(b"after")),
        ("b/local", Some(b"after")),
        ("c/page", Some(b"after")),
    ]);
    kit.write(".git/info/exclude", "local\n");
    kit.write(".gitignore", "*.txt\n");
    kit.write("a/.gitignore", "!keep.txt\n");
    kit.write("c/.gitignore", "[\n");
    let preview = kit.preview();
    assert_eq!(preview.files[0].path, "a/keep.txt");
    assert_eq!(preview.files[0].outcome, RecoveryOutcome::Restores);
    assert!(
        preview.files[1..]
            .iter()
            .all(|file| file.conflict == Some(RecoveryConflict::Unavailable))
    );
    kit.write("a/.gitignore", "");
    let Recovery::Preview(next) = kit.try_restore(&preview, &[]).unwrap() else {
        panic!("a change to a nested rule must invalidate the preview");
    };
    assert!(
        next.stale
            && next
                .files
                .iter()
                .all(|file| file.conflict == Some(RecoveryConflict::Unavailable))
    );
    assert_eq!(kit.text("a/keep.txt"), "after");
}

#[test]
fn an_ignored_folder_only_keeps_its_tracked_file_usable() {
    let kit = Kit::new();
    let repository = git2::Repository::init(&kit.root).unwrap();
    kit.write(".gitignore", "private/\n");
    kit.write("private/tracked", "tracked\n");
    kit.write("private/untracked", "untracked\n");
    kit.write("private/deep/untracked", "untracked deeper\n");
    let mut index = repository.index().unwrap();
    index.add_path(Path::new(".gitignore")).unwrap();
    index.add_path(Path::new("private/tracked")).unwrap();
    index.write().unwrap();

    let places = Places::open(&kit.root, &kit.scope, &[&kit.scope], &[]).unwrap();
    assert!(!places.ignored("private/tracked", &[]).unwrap());
    assert!(places.ignored("private/untracked", &[]).unwrap());
    assert!(places.ignored("private/deep/untracked", &[]).unwrap());
    assert!(matches!(places.look("private/untracked"), Now::Unusable));
    assert!(!places.stays_visible(
        "private/untracked",
        &[Wanted {
            path: ".gitignore".into(),
            now: None,
            then: Some(found("private/\n")),
        }],
    ));
}

#[test]
fn an_unreadable_git_index_does_not_hide_visible_recovery_files() {
    let kit = Kit::new();
    git2::Repository::init(&kit.root).unwrap();
    kit.write("visible", "visible\n");
    fs::write(kit.root.join(".git/index"), b"not an index").unwrap();

    let places = Places::open(&kit.root, &kit.scope, &[&kit.scope], &[]).unwrap();
    assert!(matches!(places.look("visible"), Now::File(_)));
}

#[test]
fn points_go_with_their_turns_and_only_the_newest_are_kept_within_the_limits() {
    let kit = Kit::new();
    for number in 0..5 {
        kit.write("a", vec![b'a' + number; 1000]);
        kit.begin(&format!("point-{number}"));
    }
    assert!(kit.keeper.settled());
    let book = kit.book();
    let points = || -> Vec<bool> {
        (0..5)
            .map(|number| book.point(&format!("point-{number}")).unwrap().is_some())
            .collect()
    };
    let contents = || -> i64 {
        book.conn
            .query_row("SELECT count(*) FROM contents", [], |row| row.get(0))
            .unwrap()
    };
    book.retain_within(4, 1 << 20).unwrap();
    assert_eq!((points(), contents()), (vec![false, true, true, true, true], 4));
    book.retain_within(4, 2500).unwrap();
    assert_eq!((points(), contents()), (vec![false, false, false, true, true], 2));
    book.retain_within(4, 10).unwrap();
    assert_eq!((points(), contents()), (vec![false, false, false, false, true], 1));
    kit.keeper.prune(BTreeSet::new());
    assert!(kit.keeper.settled());
    assert_eq!((points(), contents()), (vec![false; 5], 0));
}

fn found(text: &str) -> Found {
    Found {
        group: None,
        bytes: text.into(),
        entry: Entry {
            digest: Sha256::digest(text).into(),
            mode: 0o600,
        },
    }
}

#[test]
fn a_file_whose_folder_moves_away_before_the_swap_is_left_alone() {
    let mut kit = Kit::new();
    kit.write("part/a", "before\n");
    kit.turn(&[("part/a", Some(b"after\n"))]);
    assert!(kit.keeper.settled());
    let point = kit.book().point("point").unwrap().unwrap();
    let places = Places::open(point.base().unwrap(), &point.scope, &[&kit.scope], &[]).unwrap();
    fs::set_permissions(kit.root.join("part/a"), fs::Permissions::from_mode(0o600)).unwrap();
    let restore = Restore {
        id: "moved".into(),
        project: "p",
        parent: "point",
        at: 2,
        scope: &point.scope,
        folders: BTreeMap::new(),
        wanted: vec![Wanted {
            path: "part/a".into(),
            now: Some(found("after\n")),
            then: Some(found("before\n")),
        }],
    };
    let mut staged = Vec::new();
    let mut book = kit.book();
    restore.record(&mut book, None).unwrap();
    assert!(restore.stage(&book, &places, &mut Vec::new(), &mut staged).is_ok());
    let outside = kit.outer.join("outside");
    fs::rename(kit.root.join("part"), &outside).unwrap();
    kit.write("part/a", "after\n");
    assert_eq!(
        restore
            .swap(&book, &places, 0, &staged[0], &AtomicBool::new(false))
            .ok(),
        Some(Swapped::Left)
    );
    assert_eq!(fs::read(outside.join("a")).unwrap(), b"after\n");
    assert_eq!(kit.text("part/a"), "after\n");
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 1);
}

#[test]
fn a_folder_swapped_for_a_link_does_not_pass_its_permissions_on() {
    let kit = Kit::new();
    let places = Places::open(&kit.root, &kit.scope, &[&kit.scope], &[]).unwrap();
    let restore = Restore {
        id: "made".into(),
        project: "p",
        parent: "point",
        at: 2,
        scope: &kit.scope,
        folders: BTreeMap::from([("part".to_owned(), 0o755)]),
        wanted: vec![Wanted {
            path: "part/a".into(),
            now: None,
            then: Some(found("before\n")),
        }],
    };
    let mut made = Vec::new();
    kit.begin("point");
    assert!(kit.keeper.settled());
    let mut book = kit.book();
    restore.record(&mut book, None).unwrap();
    assert!(restore.stage(&book, &places, &mut made, &mut Vec::new()).is_ok());
    let private = kit.outer.join("private");
    fs::write(&private, "mine").unwrap();
    fs::set_permissions(&private, fs::Permissions::from_mode(0o600)).unwrap();
    fs::rename(kit.root.join("part"), kit.outer.join("moved")).unwrap();
    symlink(&private, kit.root.join("part")).unwrap();
    restore.open_up(&made);
    let mode = fs::metadata(&private).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
}

#[test]
fn a_second_edit_at_the_moment_of_a_swap_is_never_removed() {
    let kit = Kit::new();
    let point = Point {
        id: "point".into(),
        at: 1,
        parent: None,
        scope: kit.scope.clone(),
        missing: BTreeSet::new(),
        partial: false,
        stopped: false,
        staged: false,
        ended: true,
    };
    let places = Places::open(point.base().unwrap(), &point.scope, &[&kit.scope], &[]).unwrap();
    let written = Some(found("before\n").entry);
    for (now, expected) in [
        ("before\n", (Swapped::Left, "first save\n", None)),
        (
            "second save\n",
            (Swapped::Beside, "second save\n", Some("first save\n")),
        ),
    ] {
        kit.write("a", now);
        kit.write("beside", "first save\n");
        for path in ["a", "beside"] {
            fs::set_permissions(kit.root.join(path), fs::Permissions::from_mode(0o600)).unwrap();
        }
        let mut place = places.place("a", None).ok().flatten().unwrap();
        place.identify_swap("beside", true);
        let (swapped, text, beside) = expected;
        assert_eq!(put_back(&place, "beside".as_ref(), written), swapped);
        assert_eq!(kit.text("a"), text);
        assert_eq!(kit.read("beside").as_deref(), beside.map(str::as_bytes));
    }
}

#[test]
fn permissions_changed_since_stay_and_a_file_already_back_is_left_alone() {
    let mut kit = Kit::new();
    kit.write("private", "before\n");
    kit.write("lines", "one\ntwo\nthree\nfour\n");
    kit.turn(&[
        ("private", Some(b"after\n")),
        ("lines", Some(b"turn\ntwo\nthree\nfour\n")),
    ]);
    let private = kit.root.join("private");
    fs::set_permissions(&private, fs::Permissions::from_mode(0o600)).unwrap();
    kit.write("lines", "one\ntwo\nthree\nlater\n");
    let seen = kit.preview();
    assert_eq!(
        outcomes(&seen),
        [
            ("private", RecoveryOutcome::Restores, None),
            ("lines", RecoveryOutcome::Unchanged, None)
        ]
    );
    assert_eq!(kit.restore(&seen, &[]).restored, ["private"]);
    assert_eq!(kit.text("private"), "before\n");
    assert_eq!(fs::metadata(&private).unwrap().permissions().mode() & 0o777, 0o600);
}

#[test]
fn permissions_that_the_turn_changed_go_back_also_when_later_edits_stay() {
    let mut kit = Kit::new();
    let mode = |path: &Path, mode| fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    for (path, since) in [("run", None), ("closed", Some(0o700))] {
        kit.write(path, "one\ntwo\nthree\n");
        mode(&kit.root.join(path), 0o755);
        let before = kit.begin(path);
        kit.write(path, "turn\ntwo\nthree\n");
        mode(&kit.root.join(path), 0o644);
        kit.reported.own.insert(kit.full(path));
        kit.end(path, &before);
        kit.write(path, "turn\ntwo\nlater\n");
        if let Some(since) = since {
            mode(&kit.root.join(path), since);
        }
        let job = |act| {
            let mut job = kit.job(None, act);
            job.members[0].point = path.into();
            job
        };
        let Recovery::Preview(seen) = job(Act::Preview).run().unwrap() else {
            panic!("a preview changed files");
        };
        assert_eq!(outcomes(&seen), [(path, RecoveryOutcome::KeepsLaterEdits, None)]);
        let include = BTreeSet::new();
        let digest = seen.digest;
        assert!(job(Act::Restore { digest, include }).run().is_ok());
        assert_eq!(kit.text(path), "one\ntwo\nlater\n");
        let now = fs::metadata(kit.root.join(path)).unwrap().permissions().mode();
        assert_eq!(now & 0o777, since.unwrap_or(0o755));
    }
}

#[test]
fn a_name_that_is_not_text_is_left_out_and_the_rest_is_kept() {
    use std::os::unix::ffi::OsStrExt;
    let mut kit = Kit::new();
    fs::write(kit.root.join(std::ffi::OsStr::from_bytes(b"caf\xe9")), "x").unwrap();
    kit.write("a", "before\n");
    kit.turn(&[("a", Some(b"after\n"))]);
    let seen = kit.preview();
    assert!(seen.incomplete);
    assert_eq!(seen.not_covered, ["caf\u{fffd}"]);
    assert_eq!(kit.restore(&seen, &[]).restored, ["a"]);
}

#[test]
fn an_edit_made_while_a_file_is_swapped_in_is_put_straight_back() {
    let mut kit = Kit::new();
    kit.write("a", "before\n");
    kit.write("b", "before\n");
    kit.turn(&[("a", Some(b"after\n")), ("b", None)]);
    assert!(kit.keeper.settled());
    let mut book = kit.book();
    let point = book.point("point").unwrap().unwrap();
    let places = Places::open(point.base().unwrap(), &point.scope, &[&kit.scope], &[]).unwrap();
    kit.write("a", "typed just now\n");
    kit.write("b", "typed just now\n");
    let done = Restore {
        id: "raced".into(),
        project: "p",
        parent: "point",
        at: 2,
        scope: &point.scope,
        folders: BTreeMap::new(),
        wanted: vec![
            Wanted {
                path: "a".into(),
                now: Some(found("after\n")),
                then: Some(found("before\n")),
            },
            Wanted {
                path: "b".into(),
                now: None,
                then: Some(found("before\n")),
            },
        ],
    }
    .run(&mut book, &places, None)
    .unwrap();
    assert_eq!((done.restored.len(), done.left), (0, vec!["a".into(), "b".into()]));
    assert_eq!(kit.text("a"), "typed just now\n");
    assert_eq!(kit.text("b"), "typed just now\n");
    assert!(kit.holds_no_temporary_file());
    let left: Vec<Change> = book.changes("raced").unwrap();
    assert!(left.is_empty());
}

#[test]
fn selective_undo_describes_the_combined_effect_of_a_thread_including_a_later_deletion() {
    let mut kit = Kit::new();
    kit.write("page", "before");
    kit.write("map", "old map");
    kit.turn(&[("page", Some(b"between")), ("map", None)]);
    let between = kit.begin("second");
    fs::remove_file(kit.root.join("page")).unwrap();
    kit.write("map", "new map");
    kit.end("second", &between);
    kit.restart();
    let job = kit.two_turns();
    let Recovery::Preview(seen) = job.clone().run().unwrap() else {
        panic!()
    };
    assert_eq!(seen.files[0].path, "map");
    assert_eq!(seen.files[0].kind, ChangeKind::Modified, "{seen:?}");
    assert_eq!(seen.files[1].path, "page");
    assert_eq!(seen.files[1].kind, ChangeKind::Deleted);
    assert_eq!(seen.restore_count(), 2);
    let mut put_back = job.clone();
    put_back.act = Act::Restore {
        digest: seen.digest,
        include: BTreeSet::new(),
    };
    let Recovery::Done(done) = put_back.run().unwrap() else {
        panic!()
    };
    assert_eq!(done.restored, ["map", "page"]);
    assert_eq!(kit.text("map"), "old map");
    assert_eq!(kit.text("page"), "before");
    let Recovery::Preview(again) = job.run().unwrap() else {
        panic!()
    };
    assert!(
        again
            .files
            .iter()
            .all(|file| file.outcome == RecoveryOutcome::Unchanged),
        "{again:?}"
    );
}

#[test]
fn selective_undo_keeps_every_later_replacement_or_deletion_of_a_single_line() {
    let mut kit = Kit::new();
    let states = [None, Some("first\n"), Some("second\n"), Some("third\n")];
    let cases = (0..256)
        .map(|i: usize| {
            let versions: [_; 4] = std::array::from_fn(|n| states[(i >> (n * 2)) & 3]);
            (format!("page-{i:03}"), versions)
        })
        .collect::<Vec<_>>();
    let set = |index: usize| {
        for (path, versions) in &cases {
            if let Some(text) = versions[index] {
                kit.write(path, text);
            } else if kit.root.join(path).exists() {
                fs::remove_file(kit.root.join(path)).unwrap();
            }
        }
    };
    set(0);
    for (point, version) in [("point", 1), ("second", 2)] {
        let before = kit.begin(point);
        set(version);
        kit.end(point, &before);
    }
    set(3);
    kit.reported.own = cases.iter().map(|(path, _)| kit.full(path)).collect();
    kit.restart();
    let mut job = kit.two_turns();
    let Recovery::Preview(seen) = job.clone().run().unwrap() else {
        panic!()
    };
    for (path, versions) in &cases {
        let [start, middle, end, current] = *versions;
        let expected = if start == middle && middle == end {
            None
        } else if start == end || current == start {
            Some(RecoveryOutcome::Unchanged)
        } else if current == end {
            Some(RecoveryOutcome::Restores)
        } else {
            Some(RecoveryOutcome::Conflict)
        };
        let file = seen.files.iter().find(|f| f.path == *path);
        assert_eq!(file.map(|f| f.outcome), expected, "{path} {versions:?}");
        assert_eq!(kit.read(path).as_deref(), current.map(str::as_bytes));
    }
    job.act = Act::Restore {
        digest: seen.digest,
        include: BTreeSet::new(),
    };
    let Recovery::Done(done) = job.run().unwrap() else {
        panic!()
    };
    assert!(done.left.is_empty(), "{done:?}");
    for (path, [start, _, end, current]) in cases {
        let expected = if current == end { start } else { current };
        assert_eq!(kit.read(&path).as_deref(), expected.map(str::as_bytes), "{path}");
    }
}

#[test]
fn selective_undo_recreates_a_deleted_folder_with_the_modes_from_the_turn_that_removed_it() {
    let mut kit = Kit::new();
    let parent = kit.root.join("private");
    let child = parent.join("pages");
    kit.write("private/pages/a", "mine");
    kit.write("unrelated", "old");
    fs::set_permissions(&parent, fs::Permissions::from_mode(0o755)).unwrap();
    fs::set_permissions(&child, fs::Permissions::from_mode(0o700)).unwrap();
    kit.turn(&[("unrelated", Some(b"edited"))]);
    fs::set_permissions(&parent, fs::Permissions::from_mode(0o700)).unwrap();
    fs::set_permissions(&child, fs::Permissions::from_mode(0o750)).unwrap();
    let between = kit.begin("second");
    fs::remove_dir_all(&parent).unwrap();
    kit.reported.own.insert(kit.full("private/pages/a"));
    kit.end("second", &between);
    kit.restart();
    let mut job = kit.two_turns();
    let Recovery::Preview(seen) = job.clone().run().unwrap() else {
        panic!()
    };
    assert_eq!(seen.restore_count(), 2);
    job.act = Act::Restore {
        digest: seen.digest,
        include: BTreeSet::new(),
    };
    let Recovery::Done(done) = job.run().unwrap() else {
        panic!()
    };
    assert_eq!(done.restored, ["private/pages/a", "unrelated"]);
    assert_eq!(kit.text("private/pages/a"), "mine");
    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!((mode(&parent), mode(&child)), (0o700, 0o750));
}

#[test]
fn selective_undo_recreates_folders_with_only_the_permissions_shared_by_the_responsible_turns() {
    let mut kit = Kit::new();
    let parent = kit.root.join("private");
    kit.write("private/a", "mine");
    fs::set_permissions(&parent, fs::Permissions::from_mode(0o700)).unwrap();
    let before = kit.begin("point");
    fs::remove_dir_all(&parent).unwrap();
    kit.write("private/a", "draft");
    fs::set_permissions(&parent, fs::Permissions::from_mode(0o755)).unwrap();
    kit.reported.own.insert(kit.full("private/a"));
    kit.end("point", &before);
    let between = kit.begin("second");
    fs::remove_dir_all(&parent).unwrap();
    kit.end("second", &between);
    kit.restart();
    let mut job = kit.two_turns();
    let Recovery::Preview(seen) = job.clone().run().unwrap() else {
        panic!()
    };
    job.act = Act::Restore {
        digest: seen.digest,
        include: BTreeSet::new(),
    };
    let Recovery::Done(done) = job.run().unwrap() else {
        panic!()
    };
    assert_eq!(done.restored, ["private/a"]);
    assert_eq!(kit.text("private/a"), "mine");
    assert_eq!(fs::metadata(parent).unwrap().permissions().mode() & 0o777, 0o700);
}

#[test]
fn selective_undo_respects_a_later_edit_even_when_it_matches_an_intermediate_version() {
    let mut kit = Kit::new();
    let names = ["choice", "interleaved", "separate", "returned"];
    for name in names {
        kit.write(name, "original\ngap\nnotes\n");
    }
    kit.turn(&names.map(|name| (name, Some(b"draft\ngap\nnotes\n".as_slice()))));
    kit.write("interleaved", "draft\ngap\nmine\n");
    let between = kit.begin("second");
    for name in names {
        kit.write(name, "published\ngap\nnotes\n");
    }
    kit.write("interleaved", "published\ngap\nmine\n");
    kit.end("second", &between);
    kit.restart();
    kit.write("choice", "draft\ngap\nnotes\n");
    kit.write("interleaved", "draft\ngap\nmine\n");
    kit.write("separate", "published\ngap\nmine\n");
    kit.write("returned", "original\ngap\nmine\n");
    let job = kit.two_turns();
    let Recovery::Preview(seen) = job.clone().run().unwrap() else {
        panic!()
    };
    assert_eq!(
        outcomes(&seen),
        [
            ("separate", RecoveryOutcome::KeepsLaterEdits, None),
            (
                "choice",
                RecoveryOutcome::Conflict,
                Some(RecoveryConflict::ChangedSince)
            ),
            (
                "interleaved",
                RecoveryOutcome::Conflict,
                Some(RecoveryConflict::ChangedSince)
            ),
            ("returned", RecoveryOutcome::Unchanged, None),
        ]
    );
    let mut put_back = job.clone();
    put_back.act = Act::Restore {
        digest: seen.digest,
        include: BTreeSet::new(),
    };
    let Recovery::Done(done) = put_back.run().unwrap() else {
        panic!()
    };
    assert_eq!(done.restored, ["separate"]);
    assert_eq!(kit.text("choice"), "draft\ngap\nnotes\n");
    assert_eq!(kit.text("interleaved"), "draft\ngap\nmine\n");
    for name in ["separate", "returned"] {
        assert_eq!(kit.text(name), "original\ngap\nmine\n");
    }
    let Recovery::Preview(again) = job.run().unwrap() else {
        panic!()
    };
    assert!(!again.can_restore(), "{again:?}");
}

#[test]
fn selective_undo_keeps_a_choice_between_turns_even_when_a_third_turn_edits_a_different_line() {
    let mut kit = Kit::new();
    kit.write("page", "original\ngap\nnotes\n");
    kit.write("other", "old");
    kit.turn(&[("page", Some(b"draft\ngap\nnotes\n")), ("other", Some(b"new"))]);
    let before = kit.begin("second");
    kit.write("page", "published\ngap\nnotes\n");
    kit.end("second", &before);
    kit.write("page", "draft\ngap\nnotes\n");
    let between = kit.begin("third");
    kit.write("page", "draft\ngap\nfinished\n");
    kit.end("third", &between);
    kit.restart();
    let mut job = kit.three_turns();
    let Recovery::Preview(seen) = job.clone().run().unwrap() else {
        panic!()
    };
    assert_eq!(
        outcomes(&seen),
        [
            ("other", RecoveryOutcome::Restores, None),
            ("page", RecoveryOutcome::Conflict, Some(RecoveryConflict::ChangedSince)),
        ]
    );
    job.act = Act::Restore {
        digest: seen.digest,
        include: BTreeSet::new(),
    };
    let Recovery::Done(done) = job.run().unwrap() else {
        panic!()
    };
    assert_eq!(done.restored, ["other"]);
    assert_eq!(kit.text("other"), "old");
    assert_eq!(kit.text("page"), "draft\ngap\nfinished\n");
}

#[test]
fn selective_undo_preserves_every_intervening_choice_of_a_line_before_a_separate_edit() {
    let mut kit = Kit::new();
    let versions = ["first", "second", "third"];
    let cases: Vec<_> = (0usize..3usize.pow(4))
        .map(|n| {
            let lines: [_; 4] = std::array::from_fn(|i| versions[n / 3usize.pow(i as u32) % 3]);
            (format!("page-{n:02}"), lines)
        })
        .collect();
    let write = |version: usize, notes: &str| {
        for (name, lines) in &cases {
            kit.write(name, format!("{}\ngap\n{notes}\n", lines[version]));
        }
    };
    write(0, "notes");
    for (point, index) in [("point", 1), ("second", 2)] {
        let before = kit.begin(point);
        write(index, "notes");
        kit.end(point, &before);
    }
    write(3, "notes");
    let before = kit.begin("third");
    write(3, "finished");
    kit.end("third", &before);
    kit.reported.own = cases.iter().map(|(name, _)| kit.full(name)).collect();
    kit.restart();
    let mut job = kit.three_turns();
    let Recovery::Preview(seen) = job.clone().run().unwrap() else {
        panic!()
    };
    job.act = Act::Restore {
        digest: seen.digest,
        include: BTreeSet::new(),
    };
    let Recovery::Done(done) = job.run().unwrap() else {
        panic!()
    };
    assert!(done.left.is_empty());
    for (name, lines @ [original, _, last, choice]) in cases {
        let keep = if choice == last { original } else { choice };
        let conflict = choice != last && choice != original && original != last;
        let notes = if conflict { "finished" } else { "notes" };
        assert_eq!(kit.text(&name), format!("{keep}\ngap\n{notes}\n"), "{lines:?}");
    }
}

#[test]
fn selective_undo_keeps_a_private_mode_between_turns_even_when_it_matches_an_earlier_mode() {
    let mut kit = Kit::new();
    let paths = ["person", "later", "agent"];
    let chmod = |path, mode| fs::set_permissions(kit.root.join(path), fs::Permissions::from_mode(mode)).unwrap();
    for path in paths {
        kit.write(path, "original");
        chmod(path, 0o644);
    }
    for (point, text, mode) in [("point", "draft", 0o600), ("second", "published", 0o644)] {
        let before = kit.begin(point);
        for path in paths {
            kit.write(path, text);
            chmod(path, mode);
        }
        kit.end(point, &before);
    }
    chmod("person", 0o600);
    chmod("later", 0o600);
    let between = kit.begin("third");
    for path in paths {
        kit.write(path, "finished");
    }
    kit.end("third", &between);
    chmod("later", 0o640);
    kit.reported.own = paths.map(|path| kit.full(path)).into();
    kit.restart();
    let mut job = kit.three_turns();
    let Recovery::Preview(seen) = job.clone().run().unwrap() else {
        panic!()
    };
    assert_eq!(seen.restore_count(), 3, "{seen:?}");
    job.act = Act::Restore {
        digest: seen.digest,
        include: BTreeSet::new(),
    };
    let Recovery::Done(done) = job.run().unwrap() else {
        panic!()
    };
    assert_eq!(done.restored, ["agent", "later", "person"]);
    for (path, expected) in paths.into_iter().zip([0o600, 0o640, 0o644]) {
        assert_eq!(kit.text(path), "original");
        assert_eq!(
            fs::metadata(kit.root.join(path)).unwrap().permissions().mode() & 0o777,
            expected,
            "{path}"
        );
    }
}

#[test]
fn selective_undo_puts_back_a_private_mode_when_the_third_turn_returned_the_original_text() {
    let mut kit = Kit::new();
    let names = ["private", "later", "untouched"];
    let chmod = |path, mode| fs::set_permissions(kit.root.join(path), fs::Permissions::from_mode(mode)).unwrap();
    for name in names {
        kit.write(name, "original");
        chmod(name, 0o644);
    }
    for (point, text) in [("point", "draft"), ("second", "published")] {
        let before = kit.begin(point);
        for name in names {
            kit.write(name, text);
        }
        kit.end(point, &before);
    }
    chmod("private", 0o600);
    chmod("later", 0o600);
    let between = kit.begin("third");
    for name in names {
        kit.write(name, "original");
        chmod(name, 0o644);
    }
    kit.end("third", &between);
    chmod("later", 0o640);
    kit.reported.own = names.map(|name| kit.full(name)).into();
    kit.restart();
    let mut job = kit.three_turns();
    let Recovery::Preview(seen) = job.clone().run().unwrap() else {
        panic!()
    };
    assert_eq!(
        outcomes(&seen),
        [
            ("private", RecoveryOutcome::Restores, None),
            ("later", RecoveryOutcome::Unchanged, None),
            ("untouched", RecoveryOutcome::Unchanged, None),
        ]
    );
    job.act = Act::Restore {
        digest: seen.digest,
        include: BTreeSet::new(),
    };
    let Recovery::Done(done) = job.run().unwrap() else {
        panic!()
    };
    assert_eq!(done.restored, ["private"]);
    for (name, mode) in names.into_iter().zip([0o600, 0o640, 0o644]) {
        assert_eq!(kit.text(name), "original");
        assert_eq!(
            fs::metadata(kit.root.join(name)).unwrap().permissions().mode() & 0o777,
            mode
        );
    }
}

#[test]
fn selective_undo_keeps_an_intermediate_choice_across_a_permission_change() {
    let mut kit = Kit::new();
    for path in ["chosen", "unchanged"] {
        kit.write(path, "first");
        fs::set_permissions(kit.root.join(path), fs::Permissions::from_mode(0o640)).unwrap();
    }
    kit.turn(&[("chosen", Some(b"draft")), ("unchanged", Some(b"draft"))]);
    for path in ["chosen", "unchanged"] {
        fs::set_permissions(kit.root.join(path), fs::Permissions::from_mode(0o600)).unwrap();
    }
    let between = kit.begin("second");
    for path in ["chosen", "unchanged"] {
        kit.write(path, "final");
    }
    kit.end("second", &between);
    kit.write("chosen", "draft");
    kit.restart();
    let mut job = kit.two_turns();
    let Recovery::Preview(seen) = job.clone().run().unwrap() else {
        panic!()
    };
    assert_eq!(seen.restore_count(), 1, "{seen:?}");
    assert_eq!(seen.files[1].conflict, Some(RecoveryConflict::ChangedSince));
    job.act = Act::Restore {
        digest: seen.digest,
        include: BTreeSet::new(),
    };
    let Recovery::Done(done) = job.run().unwrap() else {
        panic!()
    };
    assert_eq!(done.restored, ["unchanged"]);
    assert_eq!(kit.text("chosen"), "draft");
    assert_eq!(kit.text("unchanged"), "first");
    for path in ["chosen", "unchanged"] {
        assert_eq!(
            fs::metadata(kit.root.join(path)).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
}

#[test]
fn selective_undo_uses_one_scan_even_when_the_first_look_at_unfinished_turns_was_cut_short() {
    let mut kit = Kit::new();
    kit.write("page", "first");
    kit.begin("point");
    kit.begin("second");
    kit.write("page", "edited");
    kit.restart();
    let job = kit.two_turns();
    history::NEXT_LIMITS.set(Some(TimeLimits::new(Duration::ZERO, Duration::ZERO)));
    let Recovery::Preview(seen) = job.clone().run().unwrap() else {
        panic!()
    };
    assert!(seen.incomplete);
    assert!(seen.files.is_empty(), "{seen:?}");
    let Recovery::Preview(again) = job.run().unwrap() else {
        panic!()
    };
    assert_eq!(
        outcomes(&again),
        [("page", RecoveryOutcome::Conflict, Some(RecoveryConflict::Interrupted))]
    );
}

#[test]
fn selective_undo_names_only_outside_writers_when_group_members_edited_the_same_file_in_turn() {
    let mut kit = Kit::new();
    kit.write("page", "first");
    kit.turn(&[("page", Some(b"second"))]);
    let between = kit.begin("second");
    kit.write("page", "third");
    kit.end("second", &between);
    kit.restart();
    let mut job = kit.two_turns();
    job.selection = RecoveryScope::Group { group: "group".into() };
    job.members[0].thread = "later".into();
    kit.reported
        .since
        .insert(kit.full("page"), BTreeSet::from(["later".into(), "outside".into()]));
    job.members[1].reports = kit.job(None, Act::Preview).members[0].reports.clone();
    let Recovery::Preview(seen) = job.run().unwrap() else {
        panic!()
    };
    assert_eq!(seen.restore_count(), 1);
    assert_eq!(seen.files[0].threads, ["outside"]);
}

fn copies(kit: &mut Kit) -> RecoveryJob {
    copy_edits(kit, None)
}

fn copy_edits(kit: &mut Kit, original: Option<&str>) -> RecoveryJob {
    let mut job = kit.two_turns();
    job.selection = RecoveryScope::Group { group: "pair".into() };
    for (i, member) in job.members.iter_mut().rev().enumerate() {
        let name = format!("copy-{i}");
        let local = format!("{name}/pages");
        let path = format!("{local}/draft");
        let folder_path = kit.root.join(&name);
        fs::create_dir_all(kit.root.join(&local)).unwrap();
        fs::set_permissions(kit.root.join(&local), fs::Permissions::from_mode([0o750, 0o711][i])).unwrap();
        kit.scope.cwd = kit.full(&name);
        kit.scope.folders = vec![folder(&folder_path)];
        if let Some(text) = original {
            kit.write(&path, text);
        }
        let before = kit.begin(&member.point);
        kit.write(&path, "addition");
        kit.end(&member.point, &before);
        kit.reported.own = BTreeSet::from([kit.full(&path)]);
        member.scope = kit.scope.clone();
        member.thread = name;
        member.reports = kit.job(None, Act::Preview).members[0].reports.clone();
    }
    assert!(kit.keeper.settled());
    job
}

#[test]
fn selective_undo_locates_a_displaced_edit_when_a_recovery_point_expires_before_take_back() {
    let mut kit = Kit::new();
    let mut job = copy_edits(&mut kit, Some("original"));
    let Recovery::Preview(seen) = job.clone().run().unwrap() else {
        panic!()
    };
    let mut undo = job.clone();
    undo.act = Act::Restore {
        digest: seen.digest,
        include: BTreeSet::new(),
    };
    let Recovery::Done(done) = undo.run().unwrap() else {
        panic!()
    };
    assert_eq!(done.restored.len(), 2);
    kit.book().retain_within(1, i64::MAX).unwrap();
    assert!(kit.book().point("point").unwrap().is_none());
    assert!(kit.book().point("second").unwrap().is_some());
    let mut take_back = job.clone();
    take_back.restore = done.restore;
    let Recovery::Preview(seen) = take_back.clone().run().unwrap() else {
        panic!()
    };
    assert_eq!(seen.restore_count(), 2);
    take_back.act = Act::Restore {
        digest: seen.digest,
        include: BTreeSet::new(),
    };
    staging::interrupt(staging::Stop::Written);
    let stopped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| take_back.run()));
    assert!(stopped.is_err());
    let beside = fs::read_dir(kit.root.join("copy-0/pages"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| {
            path.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with(".crowbar-restore-")
        })
        .unwrap();
    fs::write(&beside, "mine").unwrap();
    kit.restart();
    job.keeper = kit.keeper.clone();
    let Recovery::Preview(group) = job.clone().run().unwrap() else {
        panic!()
    };
    assert!(group.incomplete);
    assert_eq!(fs::read_to_string(&beside).unwrap(), "mine");
    assert_eq!(group.not_covered.len(), 1, "{group:?}");
    assert_eq!(Path::new(&group.base).join(&group.not_covered[0]), beside);
    let mut parent = job.clone();
    parent.selection = RecoveryScope::Turn;
    parent.members.truncate(1);
    parent.thread.clone_from(&parent.members[0].thread);
    parent.turn = parent.members[0].turn;
    let Recovery::Preview(turn) = parent.run().unwrap() else {
        panic!()
    };
    assert!(turn.not_covered.is_empty(), "{turn:?}");
    fs::rename(kit.root.join("copy-0"), kit.outer.join("saved")).unwrap();
    kit.write("copy-0/pages/draft", "replacement");
    let Recovery::Preview(replaced) = job.run().unwrap() else {
        panic!()
    };
    assert!(replaced.not_covered.is_empty(), "{replaced:?}");
    assert_eq!(replaced.folders, [kit.full("copy-1")]);
    assert_eq!(kit.text("copy-0/pages/draft"), "replacement");
}

#[test]
fn selective_undo_points_to_the_actual_copy_and_folder_of_an_edit_kept_beside_a_restore() {
    kept_beside_in_copy(i64::MAX, i64::MAX);
}

#[test]
fn selective_undo_keeps_the_location_of_a_displaced_edit_through_project_retention() {
    kept_beside_in_copy(1, i64::MAX);
}

#[test]
fn selective_undo_keeps_the_location_of_a_displaced_edit_under_storage_pressure() {
    kept_beside_in_copy(i64::MAX, 0);
}

fn interrupted_copy_undo(kit: &mut Kit) -> RecoveryJob {
    let job = copies(kit);
    let Recovery::Preview(seen) = job.clone().run().unwrap() else {
        panic!()
    };
    assert_eq!(seen.restore_count(), 2, "{seen:?}");
    let mut apply = job.clone();
    apply.act = Act::Restore {
        digest: seen.digest,
        include: BTreeSet::new(),
    };
    staging::interrupt(staging::Stop::Written);
    let stopped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| apply.run()));
    assert!(stopped.is_err());
    job
}

#[test]
fn selective_undo_never_credits_an_unwritten_step_after_a_copy_is_replaced() {
    let mut kit = Kit::new();
    let mut job = interrupted_copy_undo(&mut kit);
    fs::rename(kit.root.join("copy-0"), kit.outer.join("saved")).unwrap();
    kit.write("copy-0/pages/draft", "replacement");
    fs::remove_file(kit.root.join("copy-1/pages/draft")).unwrap();
    kit.restart();
    job.keeper = kit.keeper.clone();
    let Recovery::Preview(group) = job.clone().run().unwrap() else {
        panic!()
    };
    assert!(group.incomplete);
    assert!(group.restores[0].interrupted);
    let mut undo = job.clone();
    undo.restore = Some(group.restores[0].id.clone());
    let Recovery::Preview(seen) = undo.run().unwrap() else {
        panic!()
    };
    assert!(seen.files.is_empty(), "{seen:?}");
    assert_eq!(group.restores[0].files, 0);
    assert_eq!(kit.text("copy-0/pages/draft"), "replacement");
    assert!(kit.read("copy-1/pages/draft").is_none());
    fs::rename(kit.root.join("copy-0"), kit.outer.join("replacement")).unwrap();
    fs::rename(kit.outer.join("saved"), kit.root.join("copy-0")).unwrap();
    let Recovery::Preview(group) = job.run().unwrap() else {
        panic!()
    };
    assert_eq!(group.restores[0].files, 1);
    assert!(kit.holds_no_temporary_file_in("copy-0/pages"));
    assert!(kit.read("copy-1/pages/draft").is_none());
}

#[test]
fn selective_undo_settles_the_written_step_even_when_the_other_copy_is_gone() {
    let mut kit = Kit::new();
    let mut job = interrupted_copy_undo(&mut kit);
    fs::rename(kit.root.join("copy-1"), kit.outer.join("saved")).unwrap();
    kit.restart();
    job.keeper = kit.keeper.clone();
    let Recovery::Preview(group) = job.clone().run().unwrap() else {
        panic!()
    };
    assert!(group.incomplete);
    assert!(group.restores[0].interrupted);
    assert_eq!(group.restores[0].files, 1);
    assert!(kit.holds_no_temporary_file_in("copy-0/pages"));
    job.restore = Some(group.restores[0].id.clone());
    let Recovery::Preview(seen) = job.clone().run().unwrap() else {
        panic!()
    };
    assert_eq!(outcomes(&seen), [("pages/draft", RecoveryOutcome::Restores, None)]);
    job.act = Act::Restore {
        digest: seen.digest,
        include: BTreeSet::new(),
    };
    let Recovery::Done(done) = job.run().unwrap() else {
        panic!()
    };
    assert_eq!(done.restored, ["pages/draft"]);
    assert_eq!(kit.text("copy-0/pages/draft"), "addition");
    assert!(!kit.root.join("copy-1").exists());
}

fn kept_beside_in_copy(points: i64, bytes: i64) {
    let mut kit = Kit::new();
    let mut job = interrupted_copy_undo(&mut kit);
    let path = fs::read_dir(kit.root.join("copy-0/pages"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    assert!(
        path.file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with(".crowbar-restore-")
    );
    fs::write(&path, "mine").unwrap();
    kit.book().retain_within(points, bytes).unwrap();
    kit.restart();
    job.keeper = kit.keeper.clone();
    let Recovery::Preview(group) = job.clone().run().unwrap() else {
        panic!()
    };
    assert_eq!(fs::read_to_string(&path).unwrap(), "mine");
    assert_eq!(group.not_covered.len(), 1);
    assert_eq!(Path::new(&group.base).join(&group.not_covered[0]), path);
    for member in &job.members {
        let mut turn = job.clone();
        turn.selection = RecoveryScope::Turn;
        turn.members = vec![member.clone()];
        turn.thread.clone_from(&member.thread);
        turn.turn = member.turn;
        let Recovery::Preview(seen) = turn.run().unwrap() else {
            panic!()
        };
        if member.thread == "copy-0" {
            assert_eq!(seen.not_covered.len(), 1);
            assert_eq!(Path::new(&seen.base).join(&seen.not_covered[0]), path);
        } else {
            assert!(seen.not_covered.is_empty(), "{seen:?}");
        }
    }
}

#[test]
fn selective_undo_takes_back_a_group_removal_with_each_copys_actual_folder_permissions() {
    let mut kit = Kit::new();
    let mut job = copies(&mut kit);
    let Recovery::Preview(seen) = job.clone().run().unwrap() else {
        panic!()
    };
    let mut apply = job.clone();
    apply.act = Act::Restore {
        digest: seen.digest,
        include: BTreeSet::new(),
    };
    let Recovery::Done(done) = apply.run().unwrap() else {
        panic!()
    };
    assert_eq!(done.restored.len(), 2);
    for path in ["copy-0/pages", "copy-1/pages"] {
        fs::remove_dir(kit.root.join(path)).unwrap();
    }
    kit.restart();
    job.restore = done.restore;
    job.keeper = kit.keeper.clone();
    let Recovery::Preview(seen) = job.clone().run().unwrap() else {
        panic!()
    };
    job.act = Act::Restore {
        digest: seen.digest,
        include: BTreeSet::new(),
    };
    let Recovery::Done(done) = job.run().unwrap() else {
        panic!()
    };
    assert_eq!(done.restored.len(), 2);
    for (path, mode) in [("copy-0/pages", 0o750), ("copy-1/pages", 0o711)] {
        assert_eq!(kit.text(&format!("{path}/draft")), "addition");
        assert_eq!(
            fs::metadata(kit.root.join(path)).unwrap().permissions().mode() & 0o777,
            mode
        );
    }
}
