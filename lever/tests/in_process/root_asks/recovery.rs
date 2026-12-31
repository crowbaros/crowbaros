use super::*;
use std::os::unix::net::UnixListener;

fn no_question(dir: &TempDir) {
    let later = dir.0.join("later.sock");
    let helper = UnixListener::bind(&later).unwrap();
    helper.set_nonblocking(true).unwrap();
    for _ in 0..2 {
        let (mut svc, _, mut log) = service(&dir.0, &later);
        svc.on_wake(&mut log);
        assert_eq!(helper.accept().unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
        assert_eq!(kept_root_asks(&dir.0), 0);
    }
}

#[test]
fn archiving_with_an_unsaved_withdrawal_cannot_restore_a_personal_question() {
    let dir = parked_question();
    let db = rusqlite::Connection::open(dir.0.join("lever.db")).unwrap();
    let thread: String = db
        .query_row("SELECT thread_id FROM root_asks", [], |row| row.get(0))
        .unwrap();
    let (mut svc, _, mut log) = service(&dir.0, &dir.0.join("away.sock"));
    svc.on_wake(&mut log);
    db.execute_batch(
        "CREATE TRIGGER hold_withdrawal BEFORE DELETE ON root_asks BEGIN SELECT RAISE(ABORT,'full'); END;",
    )
    .unwrap();
    let archive = json!({"op":"archive","thread":thread,"archived":true});
    let reply = svc.handle_request(1, true, false, &archive, &mut log).reply.unwrap();
    let archived: bool = db
        .query_row("SELECT archived FROM threads WHERE id=?1", [&thread], |r| r.get(0))
        .unwrap();
    assert!(archived, "{reply}");
    drop(svc);
    db.execute_batch("DROP TRIGGER hold_withdrawal").unwrap();
    assert_eq!(kept_root_asks(&dir.0), 1);
    no_question(&dir);
}

fn parked_side() -> (TempDir, rusqlite::Connection) {
    let dir = parked_question();
    let db = rusqlite::Connection::open(dir.0.join("lever.db")).unwrap();
    db.execute_batch(
        "INSERT INTO threads(id,title,cwd,harness_instance,harness_name,mode,created_at,updated_at)
         SELECT 'parent','Parent',cwd,harness_instance,harness_name,mode,created_at,updated_at FROM threads;
         INSERT INTO thread_sides(child,parent,parent_turn,instance,cwd)
         SELECT id,'parent',1,harness_instance,cwd FROM threads WHERE id<>'parent';",
    )
    .unwrap();
    (dir, db)
}

#[test]
fn an_attached_side_cannot_restore_a_question_outside_its_parents_access() {
    for change in [
        "UPDATE threads SET archived=1 WHERE id='parent'",
        "DELETE FROM threads WHERE id='parent'",
        "UPDATE threads SET cwd='/elsewhere' WHERE id='parent'",
        "UPDATE threads SET mode='plan' WHERE id='parent'",
    ] {
        let (dir, db) = parked_side();
        db.execute_batch(change).unwrap();
        no_question(&dir);
    }
}

#[test]
fn an_independent_side_can_restore_a_question_after_its_parent_is_deleted() {
    let (dir, db) = parked_side();
    db.execute_batch("UPDATE thread_sides SET independent=1; DELETE FROM threads WHERE id='parent'")
        .unwrap();
    let later = dir.0.join("later.sock");
    let helper = FakeRootHelper::spawn(&later, |_| Answer::No);
    let (mut svc, _, mut log) = service(&dir.0, &later);
    svc.on_wake(&mut log);
    helper.wait_for_requests(1);
}

#[test]
fn a_side_retries_a_parked_question_after_its_link_can_be_read() {
    let (dir, db) = parked_side();
    let later = dir.0.join("later.sock");
    let socket = UnixListener::bind(&later).unwrap();
    socket.set_nonblocking(true).unwrap();
    db.execute_batch("UPDATE thread_sides SET chosen=x'ff'").unwrap();
    let (mut svc, _, mut log) = service(&dir.0, &later);
    svc.on_wake(&mut log);
    assert_eq!(socket.accept().unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
    assert_eq!(kept_root_asks(&dir.0), 1);
    db.execute_batch("UPDATE thread_sides SET chosen=NULL").unwrap();
    svc.retry_parked_questions_for_test();
    svc.on_wake(&mut log);
    socket.accept().unwrap();
}
