use super::super::compare::{Contents, MAX_TEXTS, Now, Tree, compare, digest, read_folder};
use super::super::eligible::{MAX_TEXT, Reason};
use super::super::index::{Entry, FileEntry, Identity, Index};
use super::super::*;
use super::fixture::{Fixture, fingerprint, put, set_mode};
use crate::error::ErrorKind;
use crowbar_ipc::root_helper::AppliedFileRule;
use proptest::prelude::*;
use std::cell::Cell;
use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::{MetadataExt, symlink};

type Files = BTreeMap<PathBuf, (u32, Vec<u8>)>;

struct Held<'a> {
    before: &'a [Vec<u8>],
    after: &'a Files,
}

impl Contents for Held<'_> {
    fn before(&self, file: &FileEntry) -> std::io::Result<Box<dyn Read>> {
        Ok(Box::new(std::io::Cursor::new(
            self.before[file.kept.unwrap() as usize].clone(),
        )))
    }

    fn after(&self, path: &Path, _: Identity) -> Result<Box<dyn Read>, Reason> {
        Ok(Box::new(std::io::Cursor::new(self.after[path].1.clone())))
    }
}

fn folders(files: &Files) -> impl Iterator<Item = PathBuf> + '_ {
    files
        .keys()
        .flat_map(|path| path.ancestors().skip(1))
        .filter(|path| !path.as_os_str().is_empty())
        .map(Path::to_owned)
}

fn compared(before: &Files, after: &Files, times: i64) -> Vec<SystemCopyChange> {
    compared_until(before, after, times, &|| false).unwrap()
}

fn compared_until(
    before: &Files,
    after: &Files,
    times: i64,
    cancelled: &dyn Fn() -> bool,
) -> Result<Vec<SystemCopyChange>, ActionError> {
    let identity = |bytes: &[u8], changed| Identity {
        inode: 1,
        size: bytes.len() as u64,
        changed: (changed, 0),
    };
    let mut index: Index = folders(before)
        .map(|path| (path, Entry::Folder { mode: 0o755 }))
        .collect();
    for (number, (path, (mode, bytes))) in before.iter().enumerate() {
        let file = FileEntry {
            mode: *mode,
            identity: identity(bytes, 0),
            kept: Some(number as u64),
            fixed: None,
        };
        index.insert(path.clone(), Entry::File(file));
    }
    let folder = Now::Folder {
        mode: 0o755,
        attributes: false,
    };
    let mut tree: Tree = folders(after).map(|path| (path, folder.clone())).collect();
    for (path, (mode, bytes)) in after {
        let now = Now::File {
            mode: *mode,
            identity: identity(bytes, times),
        };
        tree.insert(path.clone(), now);
    }
    let kept: Vec<_> = before.values().map(|(_, bytes)| bytes.clone()).collect();
    compare(&index, &tree, &Held { before: &kept, after }, &Watch::new(cancelled))
}

fn files() -> impl Strategy<Value = Files> {
    let path = "(etc|etc/a|etc/b|usr)/[fgh]{1,2}";
    let text = prop_oneof![
        4 => "[a-c\\n\\t é]{0,6}".prop_map(String::into_bytes),
        1 => prop::collection::vec(any::<u8>(), 1..4),
    ];
    let mode = prop::sample::select(vec![0o644, 0o644, 0o644, 0o755, 0o600, 0o4755]);
    prop::collection::btree_map(path.prop_map(PathBuf::from), (mode, text), 0..10)
}

fn octal(file: &SystemCopyFile) -> u32 {
    u32::from_str_radix(&file.mode, 8).unwrap()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]
    #[test]
    fn applying_what_is_reported_makes_the_system_what_the_copy_is(before in files(), after in files()) {
        let changes = compared(&before, &after, 5);
        let mut applied = before.clone();
        for change in changes.iter().filter(|change| change.can_be_applied()) {
            let path = PathBuf::from(change.path.strip_prefix('/').unwrap());
            let side = |file: &Option<SystemCopyFile>| {
                file.as_ref().map(|file| (octal(file), file.text.clone().into_bytes()))
            };
            prop_assert_eq!(applied.get(&path).cloned(), side(&change.before));
            prop_assert_ne!(&change.before, &change.after);
            match side(&change.after) {
                Some(file) => applied.insert(path, file),
                None => applied.remove(&path),
            };
        }
        let explained = |path: &Path| {
            changes.iter().any(|change| {
                !change.can_be_applied() && path.starts_with(change.path.strip_prefix('/').unwrap())
            })
        };
        for path in applied.keys().chain(after.keys()) {
            prop_assert!(applied.get(path) == after.get(path) || explained(path), "{}", path.display());
        }
        for change in &changes {
            prop_assert_eq!(change.reason.is_some(), change.before.is_none() && change.after.is_none());
            prop_assert!(change.can_be_applied() <= change.path.starts_with("/etc/"));
        }
    }

    #[test]
    fn a_copy_nobody_changed_reports_nothing(before in files(), times in any::<i64>()) {
        let etc: Files = before.into_iter().filter(|(path, _)| path.starts_with("etc")).collect();
        prop_assert_eq!(compared(&etc, &etc, times), Vec::new());
    }

    #[test]
    fn the_digest_names_what_can_be_applied_and_nothing_else(
        before in files(), after in files(), other in files(), turn in 0_usize..10,
    ) {
        let changes = compared(&before, &after, 5);
        let name = digest(&changes).unwrap();
        prop_assert_eq!(&digest(&compared(&before, &after, 9)).unwrap(), &name);
        let applied = |changes: &[SystemCopyChange]| -> Vec<_> {
            changes.iter().filter(|change| change.can_be_applied()).cloned().collect()
        };
        let mut turned = applied(&changes);
        let places = turned.len().max(1);
        turned.rotate_left(turn % places);
        prop_assert_eq!(&digest(&turned).unwrap(), &name);
        let others = compared(&before, &other, 5);
        prop_assert_eq!(digest(&others).unwrap() == name, applied(&others) == applied(&changes));
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(12))]
    #[test]
    fn the_pages_together_are_every_change_and_each_fits_a_reply(
        sizes in prop::collection::vec(0_usize..(32 << 10), 0..24),
    ) {
        let changes: Vec<_> = sizes.iter().enumerate().map(|(number, size)| SystemCopyChange {
            path: format!("/etc/{number:03}"),
            change: SystemCopyChangeKind::Added,
            before: None,
            after: Some(SystemCopyFile { mode: "0644".into(), text: "\n".repeat(*size) }),
            reason: None,
            holds: None,
        }).collect();
        let (mut from, mut read) = (Some(0), Vec::new());
        while let Some(start) = from {
            let page = page(changes.clone(), start).unwrap();
            prop_assert!(serde_json::to_string_pretty(&page).unwrap().len() < 256 << 10);
            prop_assert_eq!(&page.digest, &digest(&changes).unwrap());
            prop_assert_eq!(page.can_be_applied, changes.len());
            prop_assert!(page.next.is_none_or(|next| next > start));
            from = page.next;
            read.extend(page.changes);
        }
        prop_assert_eq!(read, changes);
    }
}

#[test]
fn stopping_a_comparison_at_any_point_answers_nothing() {
    let files = |text: &str| -> Files {
        (0..4)
            .map(|number| {
                (
                    format!("etc/{number}").into(),
                    (0o644, text.repeat(200 << 10).into_bytes()),
                )
            })
            .collect()
    };
    let (before, after) = (files("a"), files("a"));
    let mut stops = 0_u32;
    loop {
        let left = Cell::new(stops);
        let stop = || {
            let now = left.get();
            left.set(now.saturating_sub(1));
            now == 0
        };
        match compared_until(&before, &after, 5, &stop) {
            Ok(changes) => break assert_eq!(changes, Vec::new()),
            Err(error) => assert_eq!(error.kind, ErrorKind::Unavailable),
        }
        stops += 1;
    }
    assert!(stops >= 16, "{stops}");
}

#[test]
fn the_text_of_all_changes_is_bounded_and_the_rest_say_why() {
    let before = Files::from([("etc/zzz".into(), (0o644, Vec::new()))]);
    let mut after = before.clone();
    after.extend((0..300).map(|number| {
        (
            format!("etc/{number:03}").into(),
            (0o644, vec![b'a'; MAX_TEXT as usize]),
        )
    }));
    let changes = compared(&before, &after, 5);
    let fit = MAX_TEXTS / MAX_TEXT as usize;
    assert_eq!(changes.iter().take_while(|change| change.can_be_applied()).count(), fit);
    assert!(
        changes[fit..]
            .iter()
            .all(|change| change.reason.as_deref() == Some(Reason::TooMuch.text()))
    );
}

#[test]
fn the_digest_of_one_change_is_what_it_has_always_been() {
    let before = Files::from([("etc/motd".into(), (0o644, b"welcome\n".to_vec()))]);
    let after = Files::from([("etc/motd".into(), (0o644, b"hello\n".to_vec()))]);
    let whole = r#"{"version":1,"changes":[{"path":"/etc/motd","before":{"mode":"0644","text":"welcome\n"},"after":{"mode":"0644","text":"hello\n"}}]}"#;
    use sha2::{Digest, Sha256};
    assert_eq!(
        digest(&compared(&before, &after, 5)).unwrap(),
        format!("{:x}", Sha256::digest(whole))
    );
}

fn reasons(found: &SystemCopyChanges) -> Vec<(&str, SystemCopyChangeKind, Option<&str>, Option<u64>)> {
    found
        .changes
        .iter()
        .map(|change| {
            (
                change.path.as_str(),
                change.change,
                change.reason.as_deref(),
                change.holds,
            )
        })
        .collect()
}

#[test]
fn each_change_in_a_real_copy_is_given_whole_or_with_its_reason() {
    use SystemCopyChangeKind::{Added, Changed, Removed};
    let fixture = Fixture::new();
    let system = fixture.system();
    put(system, "etc/locked", "secret");
    set_mode(system.join("etc/locked"), 0o000);
    put(system, "etc/two", "names");
    fs::hard_link(system.join("etc/two"), system.join("etc/names")).unwrap();
    put(system, "etc/old/one", "1");
    symlink("motd", system.join("etc/link")).unwrap();
    let before = fingerprint(system);
    let id = fixture.create();
    let root = fixture.root_of(&id);
    put(&root, "etc/motd", "hello\n");
    fs::write(root.join("etc/hosts"), fs::read(system.join("etc/hosts")).unwrap()).unwrap();
    set_mode(root.join("etc/conf.d/limits"), 0o755);
    put(&root, "etc/issue", "new\n");
    put(&root, "etc/passwd", "changed\n");
    put(&root, "etc/cache.bin", [1, 159]);
    put(&root, "etc/locked", "a guess");
    put(&root, "etc/two", "other");
    put(&root, "etc/fresh/file", "text");
    put(&root, "etc/large", "a".repeat(33 << 10));
    put(&root, "etc/open", "text");
    set_mode(root.join("etc/open"), 0o666);
    fs::remove_dir_all(root.join("etc/old")).unwrap();
    fs::remove_file(root.join("etc/link")).unwrap();
    symlink("/outside", root.join("etc/link")).unwrap();
    put(&root, "usr/share/doc", "edited\n");
    put(&root, "var/log/messages", "a new log\n");
    let found = fixture.changes(&id);
    let because = |reason: Reason| Some(reason.text());
    let rule = |rule: AppliedFileRule| Some(rule.text());
    assert_eq!(
        reasons(&found),
        [
            ("/etc/cache.bin", Changed, rule(AppliedFileRule::NotText), None),
            ("/etc/conf.d/limits", Changed, None, None),
            ("/etc/fresh", Added, because(Reason::Folder), Some(1)),
            ("/etc/issue", Added, None, None),
            ("/etc/large", Added, rule(AppliedFileRule::Large), None),
            ("/etc/link", Changed, because(Reason::Link), None),
            ("/etc/locked", Added, because(Reason::LeftOut), None),
            ("/etc/motd", Changed, None, None),
            ("/etc/old", Removed, because(Reason::Folder), Some(1)),
            ("/etc/open", Added, rule(AppliedFileRule::Mode), None),
            ("/etc/passwd", Changed, rule(AppliedFileRule::Protected), None),
            ("/etc/two", Changed, rule(AppliedFileRule::Names), None),
            ("/usr/share/doc", Changed, rule(AppliedFileRule::OutsideEtc), None),
            ("/var/log/messages", Added, rule(AppliedFileRule::OutsideEtc), None),
        ]
    );
    assert_eq!((found.can_be_applied, found.cannot_be_applied), (3, 11));
    let file = |mode: &str, text: &str| {
        Some(SystemCopyFile {
            mode: mode.into(),
            text: text.into(),
        })
    };
    let motd = &found.changes[7];
    assert_eq!(
        (&motd.before, &motd.after),
        (&file("0644", "welcome\n"), &file("0644", "hello\n"))
    );
    let limits = &found.changes[1];
    assert_eq!(
        (&limits.before, &limits.after),
        (&file("0644", "open 10\nshut 20\n"), &file("0755", "open 10\nshut 20\n"))
    );
    assert_eq!(
        (&found.changes[3].before, &found.changes[3].after),
        (&None, &file("0644", "new\n"))
    );
    assert_eq!(fingerprint(system), before);
}

#[test]
fn a_folder_closed_in_the_copy_hides_what_it_holds_and_loses_nothing() {
    let fixture = Fixture::new();
    let id = fixture.create();
    let closed = fixture.root_of(&id).join("etc/conf.d");
    for mode in [0o000, 0o600, 0o300] {
        set_mode(&closed, mode);
        let found = fixture.changes(&id);
        set_mode(&closed, 0o755);
        let reason = Some(Reason::Unreadable.text());
        assert_eq!(
            reasons(&found),
            [("/etc/conf.d", SystemCopyChangeKind::Changed, reason, None)],
            "{mode:o}"
        );
    }
}

#[test]
fn what_a_folder_that_cannot_be_searched_holds_cannot_be_read() {
    let fixture = Fixture::new();
    let id = fixture.create();
    let folder = fixture.root_of(&id).join("etc/conf.d");
    let held = File::open(&folder).unwrap();
    set_mode(&folder, 0o600);
    let mut tree = Tree::new();
    let read = read_folder(
        (&held, vec!["limits".into()]),
        Path::new("etc/conf.d"),
        0,
        &Watch::new(&|| false),
        &mut tree,
    );
    set_mode(&folder, 0o755);
    read.unwrap();
    let nothing = Files::new();
    let contents = Held {
        before: &[],
        after: &nothing,
    };
    let changes = compare(&Index::new(), &tree, &contents, &Watch::new(&|| false)).unwrap();
    let because: Vec<_> = changes
        .iter()
        .map(|change| (change.path.as_str(), change.reason.as_deref()))
        .collect();
    assert_eq!(because, [("/etc/conf.d/limits", Some(Reason::Unreadable.text()))]);
}

#[test]
fn a_change_to_the_root_folder_itself_is_reported() {
    let fixture = Fixture::new();
    let id = fixture.create();
    let root = fixture.root_of(&id);
    let changed = [("/", SystemCopyChangeKind::Changed, Some(Reason::Folder.text()), None)];
    set_mode(&root, 0o700);
    assert_eq!(reasons(&fixture.changes(&id)), changed);
    set_mode(&root, 0o755);
    assert_eq!(reasons(&fixture.changes(&id)), []);
    rustix::fs::setxattr(&root, "user.note", b"text", rustix::fs::XattrFlags::empty()).unwrap();
    assert_eq!(reasons(&fixture.changes(&id)), changed);
}

#[test]
fn a_file_of_another_group_cannot_be_applied() {
    let fixture = Fixture::new();
    let motd = fixture.system().join("etc/motd");
    let own = fs::metadata(fixture.system()).unwrap().gid();
    let other = rustix::process::getgroups()
        .unwrap()
        .into_iter()
        .find(|group| group.as_raw() != own && rustix::fs::chown(&motd, None, Some(*group)).is_ok());
    if other.is_none() {
        writeln!(std::io::stderr(), "SKIPPED another group: this account has only one").unwrap();
        return;
    }
    let id = fixture.create();
    put(&fixture.root_of(&id), "etc/motd", "hello\n");
    let found = fixture.changes(&id);
    assert_eq!(
        reasons(&found),
        [(
            "/etc/motd",
            SystemCopyChangeKind::Changed,
            Some(AppliedFileRule::Owner.text()),
            None
        )]
    );
}

#[test]
fn attributes_set_in_a_copy_are_never_dropped_in_silence() {
    use SystemCopyChangeKind::{Added, Changed};
    let fixture = Fixture::new();
    let id = fixture.create();
    let root = fixture.root_of(&id);
    put(&root, "etc/hosts", "edited\n");
    put(&root, "etc/issue", "new\n");
    for path in ["etc/motd", "etc/hosts", "etc/issue", "etc/conf.d", "usr/share"] {
        rustix::fs::setxattr(root.join(path), "user.note", b"text", rustix::fs::XattrFlags::empty()).unwrap();
    }
    let because = |reason: Reason| Some(reason.text());
    let rule = |rule: AppliedFileRule| Some(rule.text());
    assert_eq!(
        reasons(&fixture.changes(&id)),
        [
            ("/etc/conf.d", Changed, because(Reason::Folder), None),
            ("/etc/hosts", Changed, rule(AppliedFileRule::Attributes), None),
            ("/etc/issue", Added, rule(AppliedFileRule::Attributes), None),
            ("/etc/motd", Changed, rule(AppliedFileRule::Attributes), None),
            ("/usr/share", Changed, rule(AppliedFileRule::OutsideEtc), None),
        ]
    );
}
