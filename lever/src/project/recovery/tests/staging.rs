use super::*;
use std::cell::Cell;
use std::io::{Error, ErrorKind, Write};
use std::sync::atomic::{AtomicBool, Ordering};

type Fault = fn(&mut fs::File, &[u8]) -> std::io::Result<()>;

thread_local! {
    static NEXT_WRITE: Cell<Option<Fault>> = const { Cell::new(None) };
    static INHERIT_ANOTHER_GROUP: Cell<bool> = const { Cell::new(false) };
    static MOUNT: Cell<u64> = const { Cell::new(0) };
    static INTERRUPT: Cell<Option<Stop>> = const { Cell::new(None) };
    static CANCEL_AT_SWAP: Cell<Option<Arc<AtomicBool>>> = const { Cell::new(None) };
}

pub(in crate::project::recovery) fn cancel_at_swap(cancelled: Arc<AtomicBool>) {
    CANCEL_AT_SWAP.set(Some(cancelled));
}

pub(in crate::project::recovery) fn read_staged_file() {
    if let Some(cancelled) = CANCEL_AT_SWAP.take() {
        cancelled.store(true, Ordering::Release);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::project::recovery) enum Stop {
    Created,
    Staged,
    Written,
}

pub(in crate::project::recovery) fn interrupt(at: Stop) {
    INTERRUPT.set(Some(at));
}

pub(in crate::project::recovery) fn reached(at: Stop) {
    if INTERRUPT.get() == Some(at) {
        INTERRUPT.set(None);
        panic!("interrupted at {at:?}");
    }
}

pub(in crate::project::recovery) fn inherit_another_group(on: bool) {
    INHERIT_ANOTHER_GROUP.set(on);
}

pub(in crate::project::recovery) fn inherited(actual: u32) -> u32 {
    if INHERIT_ANOTHER_GROUP.get() {
        actual ^ 1
    } else {
        actual
    }
}

pub(in crate::project::recovery) fn before_write(output: &mut fs::File, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(fault) = NEXT_WRITE.take() {
        fault(output, bytes)?;
    }
    Ok(())
}

pub(in crate::project::recovery) fn needs_name() -> bool {
    NEXT_WRITE.get().is_some()
}

pub(in crate::project::recovery) fn next_write(fault: Option<Fault>) {
    NEXT_WRITE.set(fault);
}

pub(in crate::project::recovery) fn short_write() {
    NEXT_WRITE.set(Some(|output, bytes| {
        output.write_all(&bytes[..bytes.len() / 2])?;
        Err(Error::from(ErrorKind::StorageFull))
    }));
}

pub(in crate::project::recovery) fn interrupt_write() {
    NEXT_WRITE.set(Some(|_, _| panic!("interrupted during staging")));
}

pub(in crate::project::recovery) fn attribute_next() {
    NEXT_WRITE.set(Some(|output, _| {
        rustix::fs::fsetxattr(output, "user.note", b"test", rustix::fs::XattrFlags::empty())?;
        Ok(())
    }));
}

#[test]
fn a_short_write_during_turn_recovery_leaves_no_file_beside_the_original() {
    let mut kit = Kit::new();
    kit.write("chapter", "the earlier chapter");
    kit.turn(&[("chapter", Some(b"revised"))]);
    let seen = kit.preview();
    short_write();
    assert!(kit.try_restore(&seen, &[]).is_err());
    assert_eq!(kit.text("chapter"), "revised");
    assert!(kit.holds_no_temporary_file());
    assert!(kit.preview().restores.is_empty());
    assert_eq!(kit.restore(&seen, &[]).restored, ["chapter"]);
}

#[test]
fn a_collision_with_an_identical_replacement_does_not_authorize_unlinking_it() {
    use std::os::fd::AsRawFd;
    let mut kit = Kit::new();
    kit.write("chapter", "earlier");
    fs::set_permissions(kit.root.join("chapter"), fs::Permissions::from_mode(0o600)).unwrap();
    kit.turn(&[("chapter", Some(b"revised"))]);
    let seen = kit.preview();
    NEXT_WRITE.set(Some(|output, bytes| {
        let path = fs::read_link(format!("/proc/self/fd/{}", output.as_raw_fd()))?;
        fs::remove_file(&path)?;
        fs::write(&path, bytes)?;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
        Err(Error::from(ErrorKind::StorageFull))
    }));
    assert!(kit.try_restore(&seen, &[]).is_err());
    assert_eq!(kit.text("chapter"), "revised");
    assert!(!kit.holds_no_temporary_file());
}

#[test]
fn turn_recovery_can_still_restore_a_file_edited_in_place_with_an_origin_attribute() {
    let mut kit = Kit::new();
    kit.write("page", "before");
    rustix::fs::setxattr(
        kit.root.join("page"),
        "user.xdg.origin.url",
        b"https://example.org",
        rustix::fs::XattrFlags::empty(),
    )
    .unwrap();
    kit.turn(&[("page", Some(b"after"))]);
    assert_eq!(kit.restore(&kit.preview(), &[]).restored, ["page"]);
    assert_eq!(kit.text("page"), "before");
}

#[test]
fn a_copy_start_and_concurrent_pruning_cannot_lose_shared_contents() {
    let kit = Kit::new();
    kit.write("page", "shared");
    let snapshot = kit.begin("turn");
    assert!(kit.keeper.settled());
    let mut book = kit.book();
    book.free = |folder| {
        let other = rusqlite::Connection::open(Keeper::file(folder)).unwrap();
        other.busy_timeout(Duration::ZERO).unwrap();
        if let Err(err) = other.execute_batch(
            "PRAGMA foreign_keys=ON; BEGIN IMMEDIATE;
             DELETE FROM points WHERE id='turn';
             DELETE FROM contents WHERE NOT EXISTS (SELECT 1 FROM files WHERE digest=contents.digest);
             COMMIT;",
        ) {
            assert_eq!(err.sqlite_error_code(), Some(rusqlite::ErrorCode::DatabaseBusy));
        }
        None
    };
    book.save_start(&Start {
        point: "c-kept:base".into(),
        project: "p".into(),
        at: 2,
        scope: kit.scope.clone(),
        snapshot,
        large: Default::default(),
    })
    .unwrap();
    let first = book.starting("c-kept:base").unwrap();
    assert_eq!(book.contents(&first["page"].digest).unwrap().unwrap(), b"shared");
}

#[test]
fn reopening_an_interrupted_write_recognizes_its_own_prefix_and_preserves_a_replacement() {
    use std::os::fd::AsRawFd;
    for replace in [false, true] {
        let mut kit = Kit::new();
        kit.write("chapter", "earlier");
        kit.turn(&[("chapter", Some(b"revised"))]);
        let seen = kit.preview();
        NEXT_WRITE.set(Some(if replace {
            |output, bytes| {
                let path = fs::read_link(format!("/proc/self/fd/{}", output.as_raw_fd()))?;
                fs::remove_file(&path)?;
                fs::write(path, &bytes[..3])?;
                panic!()
            }
        } else {
            |output, bytes| {
                output.write_all(&bytes[..3])?;
                panic!()
            }
        }));
        let stopped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = kit.try_restore(&seen, &[]);
        }));
        assert!(stopped.is_err());
        kit.restart();
        assert!(kit.preview().restores.is_empty());
        assert_eq!(kit.text("chapter"), "revised");
        assert_eq!(kit.holds_no_temporary_file(), !replace);
    }
}

fn moved_original(kit: &Kit) -> super::super::restore::Place {
    kit.write("page", "before");
    let target = kit.root.join("page");
    fs::set_permissions(&target, fs::Permissions::from_mode(0o600)).unwrap();
    kit.begin("point");
    assert!(kit.keeper.settled());
    let mut book = kit.book();
    let places = Places::open(&kit.root, &kit.scope, &[&kit.scope], &[]).unwrap();
    let restore = Restore {
        id: "cut".into(),
        project: "p",
        parent: "point",
        at: 2,
        scope: &kit.scope,
        folders: BTreeMap::new(),
        wanted: vec![Wanted {
            path: "page".into(),
            now: Some(found("before")),
            then: None,
        }],
    };
    restore.record(&mut book, None).unwrap();
    let mut staged = Vec::new();
    assert!(restore.stage(&book, &places, &mut Vec::new(), &mut staged).is_ok());
    book.conn
        .execute("UPDATE points SET staged=1 WHERE id='cut'", [])
        .unwrap();
    fs::rename(target, kit.root.join(".crowbar-restore-cut-0")).unwrap();
    staged.pop().unwrap()
}

#[test]
fn a_late_edit_to_the_displaced_file_is_kept_beside_the_result() {
    let kit = Kit::new();
    let place = moved_original(&kit);
    let name = ".crowbar-restore-cut-0";
    kit.write(name, "later");
    assert_eq!(
        place.release_original(name.as_ref(), found("before").entry).ok(),
        Some(Swapped::DoneBeside)
    );
    assert_eq!(kit.text(name), "later");
}

#[test]
fn a_crash_between_the_deletion_and_its_journal_update_leaves_proof_in_the_moved_file() {
    let mut kit = Kit::new();
    moved_original(&kit);
    kit.restart();
    let preview = kit.preview();
    assert_eq!(preview.restores.len(), 1);
    assert_eq!(kit.book().changes("cut").unwrap()[0].path, "page");
    assert!(kit.holds_no_temporary_file());
    assert!(kit.read("page").is_none());
}

pub(in crate::project::recovery) fn devices(folder: u64, device: u64) -> (u64, u64) {
    (folder ^ MOUNT.get(), device ^ MOUNT.get())
}

pub(in crate::project::recovery) fn another_mount() {
    MOUNT.set(MOUNT.get() ^ 1);
}

#[test]
fn a_remount_between_a_turn_deletion_and_its_journal_update_keeps_the_backup() {
    let mut kit = Kit::new();
    moved_original(&kit);
    another_mount();
    kit.restart();
    let preview = kit.preview();
    assert_eq!(preview.restores.len(), 1);
    assert_eq!(kit.book().changes("cut").unwrap()[0].path, "page");
    assert!(kit.holds_no_temporary_file());
    assert!(kit.read("page").is_none());
}

#[test]
fn an_old_unidentified_temporary_file_is_reported_even_if_its_bytes_match() {
    for (staged, value) in [(false, ""), (false, "bef"), (true, "before")] {
        let kit = Kit::new();
        kit.write("page", "after");
        kit.begin("point");
        assert!(kit.keeper.settled());
        let mut book = kit.book();
        let restore = Restore {
            id: "legacy".into(),
            project: "p",
            parent: "point",
            at: 2,
            scope: &kit.scope,
            folders: BTreeMap::new(),
            wanted: vec![Wanted {
                path: "page".into(),
                now: Some(found("after")),
                then: Some(found("before")),
            }],
        };
        restore.record(&mut book, None).unwrap();
        book.conn
            .execute("DELETE FROM restore_steps WHERE point='legacy'", [])
            .unwrap();
        book.conn
            .execute("UPDATE points SET staged=?1 WHERE id='legacy'", [staged])
            .unwrap();
        let temporary = ".crowbar-restore-legacy-0";
        kit.write(temporary, value);
        fs::set_permissions(kit.root.join(temporary), fs::Permissions::from_mode(0o600)).unwrap();
        let preview = kit.preview();
        assert_eq!(kit.text(temporary), value);
        assert_eq!(kit.text("page"), "after");
        assert!(preview.not_covered.iter().any(|path| path == temporary));
        assert!(preview.restores.is_empty());
    }
}

#[test]
fn a_group_mismatch_in_one_file_does_not_prevent_the_rest_of_the_turn_from_going_back() {
    let mut kit = Kit::new();
    kit.write("page", "before");
    kit.write("shared/note", "private");
    kit.turn(&[("page", Some(b"after")), ("shared/note", Some(b"revised"))]);
    let earlier = kit.preview();
    crate::project::entries::group_fixture::change(&kit.root.join("shared/note"));
    let seen = kit.preview();
    assert_eq!(
        outcomes(&seen),
        [
            ("page", RecoveryOutcome::Restores, None),
            (
                "shared/note",
                RecoveryOutcome::Conflict,
                Some(RecoveryConflict::Unavailable)
            ),
        ]
    );
    assert_ne!(seen.digest, earlier.digest);
    assert!(kit.try_restore(&seen, &["shared/note"]).is_err());
    assert_eq!(kit.restore(&seen, &[]).restored, ["page"]);
    assert_eq!(kit.text("page"), "before");
    assert_eq!(kit.text("shared/note"), "revised");
    assert!(kit.holds_no_temporary_file_in("shared"));
}

#[test]
fn an_older_turn_deletion_without_either_name_keeps_its_only_undo_record() {
    let mut kit = Kit::new();
    moved_original(&kit);
    fs::remove_file(kit.root.join(".crowbar-restore-cut-0")).unwrap();
    kit.book()
        .conn
        .execute_batch(
            "DELETE FROM files WHERE point='point' AND path='page';
         DELETE FROM restore_steps WHERE point='cut';
         DELETE FROM restore_groups WHERE point='cut';",
        )
        .unwrap();
    kit.restart();
    let preview = kit.preview();
    assert_eq!(preview.restores.len(), 1);
    assert_eq!(preview.restores[0].id, "cut");
    assert!(preview.restores[0].interrupted);
    assert!(kit.read("page").is_none());
    let undo = kit.preview_of(Some("cut"));
    assert_eq!(outcomes(&undo), [("page", RecoveryOutcome::Restores, None)]);
    assert_eq!(kit.restore(&undo, &[]).restored, ["page"]);
    assert_eq!(kit.text("page"), "before");
}
