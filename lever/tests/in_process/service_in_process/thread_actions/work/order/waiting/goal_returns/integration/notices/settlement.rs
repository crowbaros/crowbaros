use super::*;

fn interrupt_index_swap(pair: &mut Pair, request: &Value) -> (String, PathBuf) {
    let journal = rusqlite::Connection::open(pair._dir.0.join("state/recovery.db")).unwrap();
    journal
        .execute_batch(
            "CREATE TRIGGER stop_after_swap BEFORE UPDATE OF written ON restore_steps
         WHEN NEW.path='index' AND NEW.written BEGIN SELECT RAISE(ABORT,'full'); END;",
        )
        .unwrap();
    let failed = by_person(pair, request);
    assert_eq!(failed["reply"], "error", "{failed}");
    journal.execute_batch("DROP TRIGGER stop_after_swap;").unwrap();
    let (parent, temporary): (String, String) = journal
        .query_row(
            "SELECT p.parent,f.temporary FROM points p JOIN files f ON p.id=f.point
         JOIN restore_steps s ON s.point=p.id AND s.path=f.path
         WHERE f.path='index' AND f.after AND p.staged AND NOT p.ended
           AND NOT s.written AND s.original IS NOT NULL AND f.temporary IS NOT NULL",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert!(temporary.starts_with(".crowbar-restore-"));
    (parent, pair.project.join(temporary))
}

fn expect_cleanup(pair: &mut Pair, saved: &Value, residual: &Path, request: &Value) -> Value {
    assert!(residual.is_file());
    let (settled, notices) = write_and_watch(pair, request);
    assert!(!residual.exists(), "The displaced file was not released: {settled}");
    let later = inspect(pair, saved);
    assert_eq!(later["current"], true, "{later}");
    assert_eq!(later["check_current"], false, "{later}");
    assert_eq!(later["verified"], false, "{later}");
    let (again, repeated) = write_and_watch(pair, request);
    assert_eq!(again["reply"], settled["reply"], "{again}");
    let edited = |event: &Broadcast| event.thread_id == "@projects" && event.message["event"] == "files-edited";
    assert!(!repeated.iter().any(edited), "A second read changed no files");
    assert!(
        notices.iter().any(edited),
        "A verified file disappeared during settlement without a project-wide notice: {:?}",
        notices.iter().map(|event| &event.message).collect::<Vec<_>>()
    );
    settled
}

#[test]
fn goal_integration_review_releasing_a_displaced_file_invalidates_another_goals_pass() {
    let (mut work, _, saved, call) = ready_to_check("grep -qx 'from task' text && grep -qx revised index");
    let pair = &mut work.pair;
    let index = pair.project.join("index");
    fs::write(&index, "original\n").unwrap();
    let project = &saved["project"];
    let made = by_person(
        pair,
        &json!({"op":"create-project-copy","project":project,"key":"index"}),
    );
    assert_eq!(made["reply"], "project-copy", "{made}");
    let copy = &made["copy"];
    let folder = Path::new(copy["working"]["path"].as_str().unwrap());
    fs::write(folder.join("index"), "revised\n").unwrap();
    let apply = selection(pair, project, &Value::Null, &copy["id"]);
    let (point, residual) = interrupt_index_swap(pair, &apply);
    let history = by_person(
        pair,
        &json!({"op":"integrate-copies","project":project,"action":{"type":"history"}}),
    );
    let interrupted = &history["receipts"][0];
    assert_eq!(interrupted["point"], point, "{history}");
    assert_eq!(interrupted["state"], "interrupted", "{history}");
    assert!(interrupted["goal"].is_null(), "{history}");
    assert_eq!(fs::read(&index).unwrap(), b"revised\n");
    assert_eq!(fs::read(&residual).unwrap(), b"original\n");
    verify(pair, &saved, &call);
    let review = json!({"op":"integrate-copies","project":project,"action":{"type":"review","point":point}});
    let settled = expect_cleanup(pair, &saved, &residual, &review);
    assert_eq!(settled["receipt"]["written"], json!(["index"]), "{settled}");
    assert_eq!(fs::read(index).unwrap(), b"revised\n");
}

fn interrupted_turn_restore() -> (Working, Value, Value, PathBuf) {
    let (mut work, _, saved, call) = ready_to_check("grep -qx 'from task' text && test ! -e index");
    let index = add_index_in_another_turn(&mut work);
    let pair = &mut work.pair;
    let request = json!({"op":"preview-recovery-point","thread":pair.target,"turn":1});
    let preview = by_person(pair, &request);
    assert!(preview["digest"].is_string(), "{preview}");
    let restore = json!({"op":"restore-recovery-point","thread":pair.target,"turn":1,"digest":preview["digest"]});
    let (_, residual) = interrupt_index_swap(pair, &restore);
    assert!(!index.exists());
    assert_eq!(fs::read(&residual).unwrap(), b"An entry in the index\n");
    verify(pair, &saved, &call);
    (work, saved, request, residual)
}

#[test]
fn goal_integration_a_turn_preview_releasing_a_displaced_file_invalidates_another_goals_pass() {
    let (mut work, saved, request, residual) = interrupted_turn_restore();
    let settled = expect_cleanup(&mut work.pair, &saved, &residual, &request);
    assert_eq!(settled["reply"], "recovery-preview", "{settled}");
    assert!(!work.pair.project.join("index").exists());
}

#[test]
fn goal_integration_a_disconnected_turn_preview_still_reports_the_file_it_released() {
    let (mut work, saved, request, residual) = interrupted_turn_restore();
    let pair = &mut work.pair;
    let previewer = 42;
    let pending = pair
        .service
        .handle_request(previewer, true, false, &request, &mut pair.log);
    assert!(pending.reply.is_none(), "{:?}", pending.reply);
    pair.service.on_peer_gone(previewer);
    let deadline = Instant::now() + LIMIT;
    loop {
        let effects = pair.service.on_wake(&mut pair.log);
        assert!(effects.replies.iter().all(|reply| reply.peer_id != previewer));
        if effects.broadcasts.iter().any(|event| {
            event.thread_id == "@projects"
                && event.message["event"] == "files-edited"
                && event.message["thread"] == pair.target
        }) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "The other client did not hear about the cleanup"
        );
        std::thread::yield_now();
    }
    assert!(!residual.exists());
    assert!(!pair.project.join("index").exists());
    let later = inspect(pair, &saved);
    assert_eq!(later["current"], true, "{later}");
    assert_eq!(later["check_current"], false, "{later}");
    assert_eq!(later["verified"], false, "{later}");
}
