use super::super::build::EMPTY;
use super::super::isolation::COVERED;
use super::super::store::{MAX_COPIES, MAX_COPIES_OF_A_THREAD, Store, lock_soon_with};
use super::super::*;
use super::fixture::{Fixture, changes, discard, fingerprint, put, scratch, set_mode};
use crate::error::ErrorKind;
use proptest::prelude::*;
use rustix::fs::{FlockOperation, flock};
use rustix::io::Errno;
use std::cell::Cell;
use std::fs;
use std::io::Write;
use std::os::unix::fs::{PermissionsExt, symlink};

fn left_empty(path: &Path) -> bool {
    EMPTY
        .iter()
        .any(|empty| path.starts_with(empty) && path != Path::new(empty))
}

type Made = (String, u8, u32, String);

fn holds_what_this_account_can_read(entries: Vec<Made>) -> Result<(), TestCaseError> {
    let fixture = Fixture::new();
    let system = fixture.system();
    let mut modes = Vec::new();
    for (path, kind, mode, text) in entries {
        let path = system.join(path);
        let below_a_link = path
            .ancestors()
            .skip(1)
            .take_while(|above| *above != system)
            .any(Path::is_symlink);
        if below_a_link || fs::create_dir_all(path.parent().unwrap()).is_err() {
            continue;
        }
        let made = match kind {
            0 => fs::create_dir(&path),
            1 => symlink(fixture.dir.path().join("outside"), &path),
            _ => fs::write(&path, text),
        };
        if made.is_ok() && !path.is_symlink() {
            modes.push((path, mode));
        }
    }
    modes.sort();
    for (path, mode) in modes.iter().rev() {
        set_mode(path, *mode);
    }
    let before = fingerprint(system);
    let made = fixture.copies.create(&|| false).unwrap();
    prop_assert_eq!(&fingerprint(system), &before);

    let copy = fingerprint(&fixture.root_of(&made.id));
    let unreadable = |mode: u32| {
        let needed = if mode & 0o170_000 == 0o040_000 { 0o500 } else { 0o400 };
        mode & 0o170_000 != 0o120_000 && mode & needed != needed
    };
    let expected: Vec<_> = before
        .iter()
        .filter(|(path, (mode, ..))| !left_empty(path) && !unreadable(*mode))
        .map(|(path, (mode, _, _, bytes))| (path.clone(), *mode, bytes.clone()))
        .collect();
    let held: Vec<_> = copy
        .iter()
        .filter(|(path, _)| path.as_path() != Path::new("dev"))
        .map(|(path, (mode, _, _, bytes))| (path.clone(), *mode, bytes.clone()))
        .collect();
    prop_assert_eq!(held, expected);
    let refused = before
        .iter()
        .filter(|(path, (mode, ..))| !left_empty(path) && unreadable(*mode))
        .count();
    prop_assert_eq!(made.left_out.unreadable, refused as u64);
    prop_assert_eq!(made.holds, copy.len() as u64);
    let found = fixture.changes(&made.id);
    prop_assert_eq!(found.changes, Vec::new());
    discard(&fixture.copies, &made.id).unwrap();
    prop_assert_eq!(&fingerprint(system), &before);
    prop_assert_eq!(fixture.left_in_store(), Vec::<String>::new());
    for (path, _) in modes {
        set_mode(path, 0o700);
    }
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]
    #[test]
    fn a_copy_holds_what_this_account_can_read_outside_the_folders_left_empty(
        entries in prop::collection::vec((
            "(etc|usr|opt|home|run|tmp|root|boot|var|var/log|var/tmp|var/cache|var/cache/xbps|var/logs)(/[ab]){1,3}",
            0_u8..4,
            prop::sample::select(vec![0o644, 0o600, 0o755, 0o555, 0o444, 0o000]),
            "[a-c]{0,6}",
        ), 0..24),
    ) {
        holds_what_this_account_can_read(entries)?;
    }
}

#[test]
fn a_copy_holds_links_that_name_the_same_folder() {
    let entries = [("var/tmp/b", 1), ("boot/a", 1), ("var/tmp/b/b", 0), ("boot/a/b/a", 0)]
        .map(|(path, kind)| (path.to_owned(), kind, 0o644, String::new()))
        .to_vec();
    holds_what_this_account_can_read(entries).unwrap();
}

#[test]
fn a_copy_has_every_folder_a_command_needs_and_only_its_owner_reaches_it() {
    let fixture = Fixture::new();
    fs::remove_dir(fixture.system().join("tmp")).unwrap();
    symlink("var", fixture.system().join("tmp")).unwrap();
    let id = fixture.create();
    for name in COVERED {
        let meta = fixture.root_of(&id).join(name).symlink_metadata().unwrap();
        assert!(meta.is_dir(), "{name}");
    }
    for folder in [fixture.copies.store.clone(), fixture.copies.store.join(&id)] {
        assert_eq!(folder.metadata().unwrap().permissions().mode() & 0o777, 0o700);
    }
    set_mode(&fixture.copies.store, 0o755);
    assert_eq!(
        fixture.copies.create(&|| false).unwrap_err().kind,
        ErrorKind::PermissionDenied
    );
}

#[test]
fn a_disk_that_cannot_share_blocks_is_refused_and_keeps_nothing() {
    let refusing: [Share; 4] = [
        |_, _| Err(Errno::OPNOTSUPP),
        |_, _| Err(Errno::XDEV),
        |_, _| Err(Errno::INVAL),
        |_, _| Err(Errno::IO),
    ];
    for share in refusing {
        let mut fixture = Fixture::new();
        fixture.copies.share = share;
        let error = fixture.copies.create(&|| false).unwrap_err();
        assert!(
            matches!(error.kind, ErrorKind::Unavailable | ErrorKind::IoError),
            "{error}"
        );
        assert_eq!(fixture.left_in_store(), Vec::<String>::new());
    }
}

#[test]
fn a_real_copy_shares_its_blocks_or_says_the_disk_cannot() {
    let mut fixture = Fixture::new();
    fixture.copies.share = |to, from| ioctl_ficlone(to, from);
    match fixture.copies.create(&|| false) {
        Ok(made) => assert_eq!(
            fs::read(fixture.root_of(&made.id).join("etc/motd")).unwrap(),
            b"welcome\n"
        ),
        Err(error) => {
            assert_eq!(error.kind, ErrorKind::Unavailable, "{error}");
            assert_eq!(fixture.left_in_store(), Vec::<String>::new());
            writeln!(std::io::stderr(), "SKIPPED sharing blocks: this disk cannot").unwrap();
        }
    }
}

#[test]
fn stopping_a_create_at_any_point_leaves_no_copy() {
    let fixture = Fixture::new();
    let system = fingerprint(fixture.system());
    let mut stops = 0_u32;
    loop {
        let left = Cell::new(stops);
        let result = fixture.copies.create(&|| {
            let now = left.get();
            left.set(now.saturating_sub(1));
            now == 0
        });
        if let Ok(made) = result {
            assert_eq!(fixture.left_in_store(), [made.id]);
            break;
        }
        assert_eq!(fixture.left_in_store(), Vec::<String>::new());
        stops += 1;
    }
    assert!(stops > 10, "{stops}");
    assert_eq!(fingerprint(fixture.system()), system);
}

#[test]
fn stopping_a_discard_at_any_point_leaves_a_whole_copy_or_what_the_next_one_clears() {
    let fixture = Fixture::new();
    let own = fixture.thread("t-one");
    let mut stops = 0_u32;
    loop {
        let id = own.create(&|| false).unwrap().id;
        let left = Cell::new(stops);
        let stopped = own.discard(&SystemCopyDiscardArgs { id: id.clone() }, &|| {
            let now = left.get();
            left.set(now.saturating_sub(1));
            now == 0
        });
        if fixture.left_in_store().is_empty() {
            stopped.unwrap();
            break;
        }
        let stopped = stopped.unwrap_err();
        assert_eq!(stopped.kind, ErrorKind::Unavailable, "{stopped}");
        let list = own.list().unwrap();
        assert_eq!((list.copies, list.unfinished), (Vec::new(), vec![id.clone()]));
        discard(&own, &id).unwrap();
        assert_eq!(fixture.left_in_store(), Vec::<String>::new());
        stops += 1;
    }
    assert!(stops > 10, "{stops}");
}

#[test]
fn what_an_interrupted_create_or_discard_left_is_no_copy_and_is_cleared() {
    for end in [".new", ".gone"] {
        for by_discard in [false, true] {
            let fixture = Fixture::new();
            let id = fixture.create();
            let left = format!("{id}{end}");
            fs::rename(fixture.copies.store.join(&id), fixture.copies.store.join(&left)).unwrap();
            assert_eq!(fixture.copies.list().unwrap().copies, Vec::new());
            assert_eq!(changes(&fixture.copies, &id).unwrap_err().kind, ErrorKind::InvalidInput);
            assert_eq!(
                changes(&fixture.copies, &left).unwrap_err().kind,
                ErrorKind::InvalidInput
            );
            if by_discard {
                discard(&fixture.copies, &id).unwrap();
                assert_eq!(fixture.left_in_store(), Vec::<String>::new());
            } else {
                let next = fixture.create();
                assert_eq!(fixture.left_in_store(), [next.as_str()]);
                fs::create_dir(fixture.copies.store.join(&left)).unwrap();
                discard(&fixture.copies, &next).unwrap();
                assert_eq!(fixture.left_in_store(), Vec::<String>::new());
            }
        }
    }
}

fn lock_of(folder: &Path) -> File {
    let lock = File::create(folder.join("lock")).unwrap();
    flock(&lock, FlockOperation::NonBlockingLockExclusive).unwrap();
    lock
}

#[test]
fn a_copy_another_action_is_removing_is_left_to_it() {
    let fixture = Fixture::new();
    let id = fixture.create();
    let gone = fixture.copies.store.join(format!("{id}.gone"));
    fs::rename(fixture.copies.store.join(&id), &gone).unwrap();
    let lock = lock_of(&gone);
    let next = fixture.create();
    assert!(gone.join(ROOT).join("etc/motd").exists());
    assert_eq!(discard(&fixture.copies, &id).unwrap_err().kind, ErrorKind::Conflict);
    flock(&lock, FlockOperation::Unlock).unwrap();
    discard(&fixture.copies, &next).unwrap();
    assert_eq!(fixture.left_in_store(), Vec::<String>::new());
}

#[test]
fn a_leftover_that_takes_long_to_clear_leaves_an_action_its_own_time() {
    let fixture = Fixture::new();
    let (gone, kept) = (fixture.create(), fixture.create());
    let left = fixture.copies.store.join(format!("{gone}.gone"));
    fs::rename(fixture.copies.store.join(&gone), &left).unwrap();
    for number in 0..600 {
        put(&left, &format!("root/etc/many/{number}"), "");
    }
    let slow = || {
        std::thread::sleep(Duration::from_millis(15));
        false
    };
    fixture.copies.create(&slow).unwrap();
    assert!(left.exists());
    fixture
        .copies
        .discard(&SystemCopyDiscardArgs { id: kept }, &slow)
        .unwrap();
    assert!(left.exists());
}

#[test]
fn a_create_waits_for_a_list_that_is_reading() {
    let fixture = Fixture::new();
    fixture.create();
    let reader = File::open(fixture.copies.store.join("lock")).unwrap();
    flock(&reader, FlockOperation::NonBlockingLockShared).unwrap();
    let began = Instant::now();
    let refused = fixture.copies.create(&|| false).unwrap_err();
    assert_eq!(refused.kind, ErrorKind::Conflict);
    assert!(began.elapsed() >= Duration::from_millis(200), "{:?}", began.elapsed());

    let folder = File::open(&fixture.copies.store).unwrap();
    let mut pauses = 0;
    let lock = lock_soon_with(&folder, OFlags::CREATE, || {
        pauses += 1;
        if pauses == 3 {
            flock(&reader, FlockOperation::Unlock).unwrap();
        }
    })
    .unwrap();
    assert!(lock.is_some());
    assert_eq!(pauses, 3);
    drop(lock);
    fixture.create();
}

#[test]
fn a_thread_clears_only_what_its_own_copies_left() {
    let fixture = Fixture::new();
    let (one, other) = (fixture.thread("t-one"), fixture.thread("t-other"));
    for end in [".new", ".gone"] {
        let id = one.create(&|| false).unwrap().id;
        let left = format!("{id}{end}");
        fs::rename(fixture.copies.store.join(&id), fixture.copies.store.join(&left)).unwrap();
        assert_eq!(discard(&other, &id).unwrap_err().kind, ErrorKind::PermissionDenied);
        assert_eq!(fixture.left_in_store(), [left]);
        discard(&one, &id).unwrap();
        assert_eq!(fixture.left_in_store(), Vec::<String>::new());
    }
}

#[test]
fn copies_made_and_discarded_at_once_do_not_get_in_each_others_way() {
    let fixture = Fixture::new();
    for number in 0..200 {
        put(fixture.system(), &format!("usr/share/many/{number}/file"), "text");
    }
    let refused = |error: ActionError| assert_eq!(error.kind, ErrorKind::Conflict, "{error}");
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                for _ in 0..8 {
                    match fixture.copies.create(&|| false) {
                        Ok(made) => {
                            discard(&fixture.copies, &made.id).unwrap();
                        }
                        Err(error) => refused(error),
                    }
                }
            });
        }
    });
    let last = fixture.create();
    discard(&fixture.copies, &last).unwrap();
    assert_eq!(fixture.left_in_store(), Vec::<String>::new());
}

#[test]
fn listing_changes_nothing_and_takes_no_reader_for_a_user() {
    let fixture = Fixture::new();
    let id = fixture.create();
    let folder = fixture.copies.store.join(&id);
    let in_use = || fixture.copies.list().unwrap().copies[0].in_use;
    let before = fingerprint(&fixture.copies.store);
    assert!(!in_use());
    assert_eq!(fingerprint(&fixture.copies.store), before);
    let lock = lock_of(&folder);
    assert!(in_use());
    flock(&lock, FlockOperation::Unlock).unwrap();
    let reader = File::open(folder.join("lock")).unwrap();
    flock(&reader, FlockOperation::NonBlockingLockShared).unwrap();
    assert!(!in_use());
}

#[test]
fn a_new_copy_is_made_in_the_folder_that_was_opened() {
    let fixture = Fixture::new();
    let path = &fixture.copies.store;
    let store = Store::make(path).unwrap();
    let moved = path.with_extension("moved");
    fs::rename(path, &moved).unwrap();
    fs::create_dir(path).unwrap();
    let (id, _) = store.start().unwrap();
    assert_eq!(fixture.left_in_store(), Vec::<String>::new());
    assert!(moved.join(format!("{id}.new")).is_dir());
}

#[test]
fn a_thread_uses_only_its_own_copies_and_the_person_uses_any() {
    let fixture = Fixture::new();
    let (one, other) = (fixture.thread("t-one"), fixture.thread("t-other"));
    let own = one.create(&|| false).unwrap().id;
    let persons = fixture.create();
    let ids = |copies: &SystemCopies| -> Vec<_> {
        copies
            .list()
            .unwrap()
            .copies
            .into_iter()
            .map(|copy| (copy.id, copy.thread))
            .collect()
    };
    assert_eq!(ids(&one), [(own.clone(), Some("t-one".to_owned()))]);
    assert_eq!(ids(&other), []);
    assert_eq!(ids(&fixture.copies).len(), 2);
    for (copies, id) in [(&other, &own), (&one, &persons)] {
        let run = SystemCopyRunArgs {
            id: id.clone(),
            argv: vec!["true".into()],
            cwd: None,
            timeout_seconds: None,
        };
        for error in [
            changes(copies, id).unwrap_err(),
            discard(copies, id).unwrap_err(),
            copies.run(&run, &|| false, &mut |_, _| ()).unwrap_err(),
        ] {
            assert_eq!(error.kind, ErrorKind::PermissionDenied);
        }
    }
    fs::write(fixture.copies.store.join(&own).join(RECORD), "{").unwrap();
    assert_eq!(discard(&one, &own).unwrap_err().kind, ErrorKind::PermissionDenied);
    discard(&fixture.copies, &own).unwrap();
    assert_eq!(ids(&fixture.copies).len(), 1);
}

#[test]
fn the_number_of_copies_is_bounded_for_a_thread_and_for_all() {
    let fixture = Fixture::new();
    for made in 0..MAX_COPIES {
        let thread = fixture.thread(&format!("t-{}", made / MAX_COPIES_OF_A_THREAD));
        thread.create(&|| false).unwrap();
        if made % MAX_COPIES_OF_A_THREAD == MAX_COPIES_OF_A_THREAD - 1 {
            let error = thread.create(&|| false).unwrap_err();
            assert_eq!(error.kind, ErrorKind::Conflict);
            assert!(
                error
                    .message
                    .contains(&format!("{MAX_COPIES_OF_A_THREAD} system copies"))
            );
        }
    }
    let error = fixture.copies.create(&|| false).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Conflict);
    assert!(error.message.contains(&format!("{MAX_COPIES} system copies")));
    assert_eq!(fixture.left_in_store().len(), MAX_COPIES);
}

#[test]
fn a_store_inside_the_system_is_not_copied_into_itself() {
    let mut fixture = Fixture::new();
    fixture.copies.store = fixture.system().join("var/lib/copies");
    let id = fixture.create();
    assert!(!fixture.root_of(&id).join("var/lib/copies").exists());
}

#[test]
fn an_action_takes_only_the_id_of_a_copy() {
    let fixture = Fixture::new();
    let id = fixture.create();
    put(&fixture.copies.store, "notes/kept", "kept");
    for name in ["", ".", "..", "../outside", "notes", "c-", "/etc", "c-0000000/"] {
        assert_eq!(
            discard(&fixture.copies, name).unwrap_err().kind,
            ErrorKind::InvalidInput
        );
    }
    let elsewhere = scratch();
    put(elsewhere.path(), "kept", "kept");
    symlink(elsewhere.path(), fixture.copies.store.join("c-AAAAAAAA")).unwrap();
    discard(&fixture.copies, "c-AAAAAAAA").unwrap_err();
    assert!(elsewhere.path().join("kept").exists());
    let mut expected = ["c-AAAAAAAA".to_owned(), id, "notes".to_owned()];
    expected.sort();
    assert_eq!(fixture.left_in_store(), expected);
}
