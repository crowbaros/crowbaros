use super::*;

pub(super) fn review(peer: &mut UnixStream, project: &Value, id: &Value) -> Value {
    let request = json!({"op":"review-copies","type":"copy","project":project,"id":id});
    let reply = ask_lever(peer, request);
    assert_eq!(reply["reply"], "copy-review", "{reply}");
    assert!(reply["confirmation"].is_string(), "{reply}");
    assert_eq!(reply["discard"], false, "{reply}");
    reply
}

pub(super) fn confirm(peer: &mut UnixStream, review: &Value) -> Value {
    ask_lever(
        peer,
        json!({"op":"remove-copies","confirmation":review["confirmation"]}),
    )
}

#[test]
fn one_confirmation_for_clean_or_missing_copies_and_a_separate_decision_for_the_named_work() {
    let dir = TempDir::new();
    let source = dir.0.join("Book");
    fs::create_dir(&source).unwrap();
    fs::write(source.join("text"), "draft").unwrap();
    let lever = RunningLever::start(&dir.0, my_uid(), my_uid());
    let mut person = handshake(&lever.person);
    let mut drawer = handshake(&lever.surface);
    let project = open(&mut person, &source);
    let make = |key| json!({"op":"create-project-copy","project":project,"key":key});
    let first = create(&mut person, &make("first"));
    let second = create(&mut person, &make("second"));
    let gone = create(&mut person, &make("gone"));
    fs::remove_dir_all(working(&gone)).unwrap();
    fs::write(working(&first).join("notes"), "precious").unwrap();
    let list = json!({"op":"review-copies","type":"project","project":project});
    let page = ask_lever(&mut person, list.clone());
    assert_eq!(page["reply"], "copy-review", "{page}");
    assert!(page.get("confirmation").is_none(), "{page}");
    let rows = page["copies"].as_array().unwrap();
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0]["work"], "missing");
    assert_eq!(rows[1]["work"], "clean");
    assert!(rows[1]["bytes"].as_u64().unwrap() > 0);
    assert_eq!(rows[2]["work"]["unique"]["paths"], json!(["notes"]));
    for choice in [
        json!({"op":"remove-copies","confirmation":"yes","id":first["id"]}),
        json!({"op":"remove-copies","confirmation":"invented"}),
        json!({"op":"remove-copies","confirmation":true}),
        json!({"op":"review-copies","type":"copy","project":project,"id":first["id"],"path":source}),
    ] {
        assert_eq!(ask_lever(&mut drawer, choice)["reply"], "error");
        assert!(working(&first).exists());
    }
    for copy in [&second, &gone] {
        let decision = review(&mut drawer, &project, &copy["id"]);
        let result = confirm(&mut person, &decision);
        assert_eq!(result["reply"], "copies-removed", "{result}");
        assert_eq!(result["copies"], json!([copy["id"]]));
        assert!(!working(copy).exists());
        assert_eq!(confirm(&mut drawer, &decision)["reply"], "error");
    }
    let ask = review(&mut drawer, &project, &first["id"]);
    let discard = confirm(&mut drawer, &ask);
    assert_eq!(discard["discard"], true, "{discard}");
    assert_ne!(discard["confirmation"], ask["confirmation"]);
    assert_eq!(confirm(&mut drawer, &ask)["reply"], "error");
    fs::write(working(&first).join("notes"), "new work").unwrap();
    let refused = confirm(&mut drawer, &discard);
    assert_eq!(refused["reply"], "error", "{refused}");
    assert_eq!(fs::read(working(&first).join("notes")).unwrap(), b"new work");
    let ask = review(&mut person, &project, &first["id"]);
    let discard = confirm(&mut person, &ask);
    assert_eq!(discard["copies"][0]["work"]["unique"]["paths"], json!(["notes"]));
    assert_eq!(confirm(&mut person, &discard)["reply"], "copies-removed");
    assert!(!working(&first).exists());
    assert_eq!(ask_lever(&mut drawer, list)["copies"], json!([]));
    assert!(listed(&mut person, &project).is_empty());
    assert_eq!(ask_lever(&mut person, make("first"))["reply"], "error");
    assert_eq!(fs::read(source.join("text")).unwrap(), b"draft");
}

#[test]
fn a_failed_settlement_is_recovered_at_startup_without_adopting_a_replacement_or_an_old_review() {
    let dir = TempDir::new();
    let source = dir.0.join("Book");
    fs::create_dir(&source).unwrap();
    fs::write(source.join("text"), "draft").unwrap();
    let mut lever = RunningLever::start(&dir.0, my_uid(), my_uid());
    let mut person = handshake(&lever.person);
    let project = open(&mut person, &source);
    let make = |key| json!({"op":"create-project-copy","project":project,"key":key});
    let removed = create(&mut person, &make("gone"));
    let kept = create(&mut person, &make("kept"));
    let old = review(&mut person, &project, &kept["id"]);
    let decision = review(&mut person, &project, &removed["id"]);
    let db = rusqlite::Connection::open(lever.database()).unwrap();
    db.execute_batch(
        "CREATE TRIGGER interrupt BEFORE UPDATE OF setup ON project_copies
        WHEN json_extract(new.setup,'$')='removed' BEGIN SELECT RAISE(ABORT,'hold'); END;",
    )
    .unwrap();
    assert_eq!(confirm(&mut person, &decision)["reply"], "error");
    assert!(!working(&removed).exists());
    lever.kill_and_wait();
    db.execute_batch("DROP TRIGGER interrupt;").unwrap();
    let pending = || {
        db.query_row(
            "SELECT count(*) FROM project_copies WHERE json_extract(setup,'$.removing') IS NOT NULL",
            [],
            |r| r.get::<_, i64>(0),
        )
        .unwrap()
    };
    assert_eq!(pending(), 1);
    let restarted = RunningLever::start(&dir.0, my_uid(), my_uid());
    let mut person = handshake(&restarted.person);
    let deadline = Instant::now() + Duration::from_secs(10);
    while pending() != 0 {
        assert!(Instant::now() < deadline, "the saved removal did not settle");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(listed(&mut person, &project).len(), 1);
    assert_eq!(confirm(&mut person, &old)["reply"], "error");
    let checked = review(&mut person, &project, &kept["id"]);
    fs::rename(working(&kept), dir.0.join("Saved")).unwrap();
    symlink(&source, working(&kept)).unwrap();
    assert_eq!(confirm(&mut person, &checked)["reply"], "error");
    assert_eq!(fs::read_link(working(&kept)).unwrap(), source);
    assert_eq!(fs::read(source.join("text")).unwrap(), b"draft");
    assert_eq!(fs::read(dir.0.join("Saved/text")).unwrap(), b"draft");
}
