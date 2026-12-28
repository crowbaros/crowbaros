use super::*;

fn follow_up(work: &mut Working, thread: &str, child: &str, turn: u64, image: bool) -> Value {
    let (copy, folder) = work.copy_of(child);
    let brief = if image {
        "Draw the map"
    } else {
        "Explain the route without changing files"
    };
    let assignment = with("fake", &json!({"continue_child":child,"brief":brief}));
    let again = receipt(&work.passes_on(thread, &format!("follow-{turn}"), &assignment));
    let task = &again["tasks"][0];
    assert_eq!(task["child"], child, "{again}");
    assert_eq!(task["copy"]["copy_id"], copy, "{again}");
    assert!(task["task"].is_string(), "{again}");
    work.prompt_in(child, turn).unwrap();
    if image {
        draw_map(work, child, &folder);
    }
    work.done(child, turn);
    let observed = compared_turn(work, child, turn);
    let expected = if image {
        json!([{"path":"map.ppm","kind":"added","detail":"binary"}])
    } else {
        json!([])
    };
    assert_eq!(observed["files"], expected, "{observed}");
    task["task"].clone()
}

pub(super) fn preview(pair: &mut Pair, project: &Value, goal: &Value, copy: &str, paths: &[&str]) -> (Value, Value) {
    preview_copies(pair, project, goal, &[copy], paths)
}

fn preview_copies(pair: &mut Pair, project: &Value, goal: &Value, copies: &[&str], paths: &[&str]) -> (Value, Value) {
    let request = |action| json!({"op":"integrate-copies","project":project,"goal":goal,"action":action});
    let compared = by_person(pair, &request(json!({"type":"compare","copies":copies})));
    assert_eq!(compared["type"], "compared", "{compared}");
    assert_eq!(compared["incomplete"], false, "{compared}");
    let selected: Vec<_> = compared["changes"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|change| paths.contains(&change["path"].as_str().unwrap()))
        .map(|change| &change["id"])
        .collect();
    assert_eq!(selected.len(), paths.len(), "{compared}");
    let shown = by_person(
        pair,
        &request(json!({"type":"preview","copies":copies,"selected":selected})),
    );
    assert_eq!(shown["type"], "preview", "{shown}");
    let apply = request(json!({"type":"apply","copies":copies,"selected":selected,"preview":shown["digest"]}));
    (shown, apply)
}

fn apply_one(pair: &mut Pair, project: &Value, goal: &Value, copy: &str, file: &str) -> Value {
    let (shown, request) = preview(pair, project, goal, copy, &[file]);
    assert!(shown["digest"].is_string(), "{shown}");
    let saved = by_person(pair, &request);
    assert_eq!(saved["state"], "applied", "{saved}");
    assert_eq!(saved["written"], json!([file]), "{saved}");
    assert_eq!(saved["selected"].as_array().unwrap().len(), 1, "{saved}");
    assert_eq!(saved["selected"][0]["path"], file, "{saved}");
    saved
}

fn recover(pair: &mut Pair, receipt: &Value) -> Value {
    let project = &receipt["project"];
    let point = &receipt["point"];
    let review = by_person(
        pair,
        &json!({"op":"integrate-copies","project":project,
        "action":{"type":"review","point":point}}),
    );
    assert!(review["recovery"]["digest"].is_string(), "{review}");
    let back = by_person(
        pair,
        &json!({"op":"integrate-copies","project":project,
        "action":{"type":"recover","point":point,"preview":review["recovery"]["digest"]}}),
    );
    assert_eq!(back["state"], "recovered", "{back}");
    back
}

#[test]
fn goal_integration_verifying_the_selected_chapter_leaves_the_unselected_image_proposed() {
    let (mut work, thread) = linked(&MemoryKeyring::unlocked());
    let goal = work.text("SELECT goal FROM goal_turns WHERE thread=?1 AND turn=2", &thread);
    fs::write(work.pair.project.join("text"), "start\nsame\nlast\n").unwrap();
    let mut assignment = proposed();
    assignment["files"] = json!(["text", "map.ppm"]);
    let (child, _) = work.child_of(&thread, "book", &assignment);
    let (copy, folder) = work.copy_of(&child);
    draw_map(&mut work, &child, &folder);
    report(&mut work, &child, Path::new(&folder));
    let (mut work, _, saved, check) = ready_with_file(
        (work, thread, goal, child),
        "text",
        json!([{"id":"proof","name":"Proof","command":"grep -qx 'from task' text && test ! -e map.ppm"}]),
    );
    let pair = &mut work.pair;
    assert_eq!(saved["written"], json!(["text"]), "{saved}");
    assert_eq!(saved["selected"].as_array().unwrap().len(), 1, "{saved}");
    verify(pair, &saved, &check);
    assert_eq!(fs::read(Path::new(&folder).join("map.ppm")).unwrap(), IMAGE);
    assert!(!pair.project.join("map.ppm").exists());
    let owner = json!({"goal":saved["goal"]["goal"],"expected_revision":1});
    let (shown, _) = preview(pair, &saved["project"], &owner, &copy, &["map.ppm"]);
    assert!(shown["digest"].is_string(), "{shown}");
    assert_eq!(proposals(pair, &saved, 1), [copy]);
}

#[test]
fn goal_integration_a_complete_no_edit_follow_up_leaves_no_proposal_in_a_verified_copy() {
    let (mut work, thread, saved, check) = ready_to_check("grep -qx 'from task' text");
    verify(&mut work.pair, &saved, &check);
    let source = &saved["sources"][0];
    let child = source["thread"].as_str().unwrap();
    let next = follow_up(&mut work, &thread, child, 2, false);
    assert_ne!(next, source["task"]);
    let owner = json!({"goal":saved["goal"]["goal"],"expected_revision":1});
    let (shown, _) = preview(
        &mut work.pair,
        &saved["project"],
        &owner,
        source["copy"].as_str().unwrap(),
        &["text"],
    );
    assert!(shown["digest"].is_null(), "{shown}");
    assert_eq!(shown["files"][0]["unchanged"], true, "{shown}");
    let current = inspect(&mut work.pair, &saved);
    assert_eq!(current["verified"], true, "{current}");
    let remaining = proposals(&mut work.pair, &saved, 2);
    assert!(
        remaining.is_empty(),
        "The comparison and preview found no new edits: {remaining:?}"
    );
}

#[test]
fn goal_integration_a_no_edit_follow_up_keeps_an_earlier_unapplied_image_proposed() {
    let (mut work, thread, saved, check) = ready_to_check("grep -qx 'from task' text && test ! -e map.ppm");
    verify(&mut work.pair, &saved, &check);
    let source = &saved["sources"][0];
    let child = source["thread"].as_str().unwrap();
    let copy = source["copy"].as_str().unwrap();
    let with_image = follow_up(&mut work, &thread, child, 2, true);
    let unchanged = follow_up(&mut work, &thread, child, 3, false);
    assert_ne!(with_image, unchanged);
    let owner = json!({"goal":saved["goal"]["goal"],"expected_revision":1});
    let (shown, _) = preview(&mut work.pair, &saved["project"], &owner, copy, &["map.ppm"]);
    assert!(shown["digest"].is_string(), "{shown}");
    assert_eq!(inspect(&mut work.pair, &saved)["verified"], true);
    assert!(!work.pair.project.join("map.ppm").exists());
    assert_eq!(proposals(&mut work.pair, &saved, 3), [copy]);
}

#[test]
fn goal_integration_selecting_the_older_chapter_leaves_the_newer_image_proposed_until_applied() {
    let (mut work, thread, goal, child) = assigned_copy();
    let (copy, folder) = work.copy_of(&child);
    let first = work.task_id(&child);
    let next = follow_up(&mut work, &thread, &child, 2, true);
    assert_ne!(next, first);
    let project = json!(work.text("SELECT project_id FROM threads WHERE id=?1", &thread));
    let owner = json!({"goal":goal,"expected_revision":1});
    let pair = &mut work.pair;
    let chapter = apply_one(pair, &project, &owner, &copy, "text");
    assert_eq!(fs::read(pair.project.join("text")).unwrap(), b"from task\nsame\nlast\n");
    assert!(!pair.project.join("map.ppm").exists());
    assert_eq!(fs::read(Path::new(&folder).join("map.ppm")).unwrap(), IMAGE);
    let partial = proposals(pair, &chapter, 2);
    let image = apply_one(pair, &project, &owner, &copy, "map.ppm");
    assert_ne!(image["point"], chapter["point"]);
    assert_eq!(fs::read(pair.project.join("map.ppm")).unwrap(), IMAGE);
    let (complete, _) = preview(pair, &project, &owner, &copy, &["text", "map.ppm"]);
    assert!(complete["digest"].is_null(), "{complete}");
    assert!(
        complete["files"]
            .as_array()
            .unwrap()
            .iter()
            .all(|file| file["unchanged"] == true)
    );
    let together = proposals(pair, &image, 2);
    let back = recover(pair, &image);
    assert!(!pair.project.join("map.ppm").exists());
    assert_eq!(fs::read(pair.project.join("text")).unwrap(), b"from task\nsame\nlast\n");
    assert_eq!(fs::read(Path::new(&folder).join("map.ppm")).unwrap(), IMAGE);
    let recovered = proposals(pair, &back, 2);
    let (other, _) = work.child_of(&thread, "ending", &proposed());
    let (second, folder) = work.copy_of(&other);
    report_text(
        &mut work,
        &other,
        1,
        Path::new(&folder),
        "from task\nsame\nnew ending\n",
    );
    let latest = apply_one(&mut work.pair, &project, &owner, &second, "text");
    let older = proposals(&mut work.pair, &latest, 3);
    assert_eq!(
        (partial, together, recovered, older),
        (vec![copy.clone()], vec![], vec![copy.clone()], vec![copy]),
        "Only the image remains proposed after selecting the chapter or recovering the image"
    );
}

fn edit_ending(work: &mut Working, thread: &str, child: &str) {
    let (copy, folder) = work.copy_of(child);
    let assignment = with("fake", &json!({"continue_child":child}));
    let next = receipt(&work.passes_on(thread, "last-line", &assignment));
    assert_eq!(next["tasks"][0]["copy"]["copy_id"], copy, "{next}");
    work.prompt_in(child, 2).unwrap();
    report_text(work, child, 2, Path::new(&folder), "from task\nsame\nnew ending\n");
}

#[test]
fn goal_integration_selecting_two_edits_in_one_file_accounts_for_each_edit_separately() {
    let (mut work, thread, goal, child) = assigned_copy();
    let (copy, _) = work.copy_of(&child);
    edit_ending(&mut work, &thread, &child);
    let project = work.text("SELECT project_id FROM threads WHERE id=?1", &thread);
    let request = |action| {
        json!({"op":"integrate-copies","project":project,
        "goal":{"goal":goal,"expected_revision":1},"action":action})
    };
    let pair = &mut work.pair;
    for line in [1, 3] {
        let compared = by_person(pair, &request(json!({"type":"compare","copies":[copy]})));
        let changes = compared["changes"].as_array().unwrap();
        assert_eq!(changes.len(), 2, "{compared}");
        let selected = json!([changes.iter().find(|edit| edit["line"] == line).unwrap()["id"]]);
        let preview = by_person(
            pair,
            &request(json!({"type":"preview","copies":[copy],"selected":selected})),
        );
        assert!(preview["digest"].is_string(), "{preview}");
        let applied = by_person(
            pair,
            &request(json!({"type":"apply","copies":[copy],
            "selected":selected,"preview":preview["digest"]})),
        );
        assert_eq!(applied["written"], json!(["text"]), "{applied}");
        let remaining = proposals(pair, &applied, 2);
        if line == 1 {
            assert_eq!(remaining, [copy.as_str()]);
            assert_eq!(fs::read(pair.project.join("text")).unwrap(), b"from task\nsame\nlast\n");
        } else {
            assert!(remaining.is_empty(), "{remaining:?}");
            assert_eq!(
                fs::read(pair.project.join("text")).unwrap(),
                b"from task\nsame\nnew ending\n"
            );
        }
    }
}

#[test]
fn goal_integration_an_earlier_application_cannot_hide_a_new_copy_version_or_a_missing_edit() {
    for revise_copy in [true, false] {
        let (mut work, thread, goal, child) = assigned_copy();
        let (copy, folder) = work.copy_of(&child);
        let project = json!(work.text("SELECT project_id FROM threads WHERE id=?1", &thread));
        let owner = json!({"goal":goal,"expected_revision":1});
        let chapter = apply_one(&mut work.pair, &project, &owner, &copy, "text");
        assert!(proposals(&mut work.pair, &chapter, 1).is_empty());
        follow_up(&mut work, &thread, &child, 2, true);
        let pair = &mut work.pair;
        if revise_copy {
            fs::write(Path::new(&folder).join("text"), "updated\nsame\nlast\n").unwrap();
        } else {
            fs::write(pair.project.join("text"), "start\nsame\nlast\n").unwrap();
        }
        let map = apply_one(pair, &project, &owner, &copy, "map.ppm");
        let (shown, _) = preview(pair, &project, &owner, &copy, &["text"]);
        assert!(
            shown["digest"].is_string() || shown["files"][0]["conflict"].is_string(),
            "{shown}"
        );
        assert_eq!(inspect(pair, &map)["receipt"]["other_applications"][&copy], "applied");
        assert_eq!(proposals(pair, &map, 2), [copy]);
    }
}

#[test]
fn goal_integration_recovering_an_older_selection_restores_only_its_proposal() {
    recover_chapter(false);
}

#[test]
fn goal_integration_reselecting_an_unchanged_chapter_cannot_hide_its_later_recovery() {
    recover_chapter(true);
}

fn recover_chapter(reselect: bool) {
    let (mut work, thread, goal, child) = assigned_copy();
    let (copy, _) = work.copy_of(&child);
    let project = json!(work.text("SELECT project_id FROM threads WHERE id=?1", &thread));
    let owner = json!({"goal":goal,"expected_revision":1});
    let chapter = apply_one(&mut work.pair, &project, &owner, &copy, "text");
    follow_up(&mut work, &thread, &child, 2, true);
    let pair = &mut work.pair;
    let map = if reselect {
        let (shown, request) = preview(pair, &project, &owner, &copy, &["text", "map.ppm"]);
        assert!(shown["digest"].is_string(), "{shown}");
        let files = shown["files"].as_array().unwrap();
        assert!(
            files
                .iter()
                .any(|file| file["path"] == "text" && file["unchanged"] == true),
            "{shown}"
        );
        assert!(
            files
                .iter()
                .any(|file| file["path"] == "map.ppm" && file["unchanged"] == false),
            "{shown}"
        );
        let applied = by_person(pair, &request);
        assert_eq!(applied["state"], "applied", "{applied}");
        assert_eq!(applied["selected"].as_array().unwrap().len(), 2, "{applied}");
        assert_eq!(applied["written"], json!(["map.ppm"]), "{applied}");
        applied
    } else {
        apply_one(pair, &project, &owner, &copy, "map.ppm")
    };
    assert_ne!(map["point"], chapter["point"]);
    assert!(proposals(pair, &map, 2).is_empty());
    recover(pair, &chapter);
    assert_eq!(fs::read(pair.project.join("map.ppm")).unwrap(), IMAGE);
    assert_eq!(fs::read(pair.project.join("text")).unwrap(), b"start\nsame\nlast\n");
    let later = inspect(pair, &map);
    assert_eq!(later["receipt"]["state"], "applied", "{later}");
    assert_eq!(later["current"], !reselect, "{later}");
    let (pending, _) = preview(pair, &project, &owner, &copy, &["text"]);
    assert!(pending["digest"].is_string(), "{pending}");
    assert_eq!(pending["files"][0]["unchanged"], false, "{pending}");
    assert_eq!(proposals(pair, &map, 2), [copy.as_str()]);
    let reapplied = apply_one(pair, &project, &owner, &copy, "text");
    assert_ne!(reapplied["point"], chapter["point"]);
    assert_ne!(reapplied["point"], map["point"]);
    assert_eq!(fs::read(pair.project.join("text")).unwrap(), b"from task\nsame\nlast\n");
    assert_eq!(fs::read(pair.project.join("map.ppm")).unwrap(), IMAGE);
    assert!(proposals(pair, &reapplied, 2).is_empty());
}

#[test]
fn goal_integration_writing_a_later_hunk_does_not_reapply_the_first_hunk() {
    recover_first_line(false);
}

#[test]
fn goal_integration_reselecting_a_copy_whose_edit_is_present_depends_on_its_first_application() {
    recover_first_line(true);
}

fn recover_first_line(separate_copy: bool) {
    let (mut work, thread, goal, child) = assigned_copy();
    let (copy, _) = work.copy_of(&child);
    let project = json!(work.text("SELECT project_id FROM threads WHERE id=?1", &thread));
    let owner = json!({"goal":goal,"expected_revision":1});
    let first = apply_one(&mut work.pair, &project, &owner, &copy, "text");
    let second = if separate_copy {
        let (other, _) = work.child_of(&thread, "ending", &proposed());
        let (second, folder) = work.copy_of(&other);
        report_text(
            &mut work,
            &other,
            1,
            Path::new(&folder),
            "from task\nsame\nnew ending\n",
        );
        Some(second)
    } else {
        edit_ending(&mut work, &thread, &child);
        None
    };
    let mut copies = vec![copy.as_str()];
    copies.extend(second.as_deref());
    let pair = &mut work.pair;
    let (shown, request) = preview_copies(pair, &project, &owner, &copies, &["text", "text"]);
    assert!(shown["digest"].is_string(), "{shown}");
    let applied = by_person(pair, &request);
    assert_eq!(applied["state"], "applied", "{applied}");
    assert_eq!(applied["written"], json!(["text"]), "{applied}");
    assert_eq!(applied["sources"].as_array().unwrap().len(), copies.len(), "{applied}");
    assert_eq!(applied["selected"].as_array().unwrap().len(), 2, "{applied}");
    assert_eq!(
        fs::read(pair.project.join("text")).unwrap(),
        b"from task\nsame\nnew ending\n"
    );
    assert!(proposals(pair, &applied, 2).is_empty());
    recover(pair, &first);
    assert_eq!(
        fs::read(pair.project.join("text")).unwrap(),
        b"start\nsame\nnew ending\n"
    );
    assert_eq!(proposals(pair, &applied, 2), [copy]);
}

#[test]
fn goal_integration_the_same_edit_in_two_copies_depends_on_the_application_that_wrote_it() {
    let (mut work, thread, goal, first) = assigned_copy();
    let (chapter, _) = work.copy_of(&first);
    let mut assignment = proposed();
    assignment["files"] = json!(["text", "map.ppm"]);
    let (second, _) = work.child_of(&thread, "illustrated", &assignment);
    let (illustrated, folder) = work.copy_of(&second);
    draw_map(&mut work, &second, &folder);
    report(&mut work, &second, Path::new(&folder));
    let project = json!(work.text("SELECT project_id FROM threads WHERE id=?1", &thread));
    let owner = json!({"goal":goal,"expected_revision":1});
    let pair = &mut work.pair;
    let text = apply_one(pair, &project, &owner, &chapter, "text");
    assert_eq!(proposals(pair, &text, 2), std::slice::from_ref(&illustrated));
    let (shown, request) = preview(pair, &project, &owner, &illustrated, &["text", "map.ppm"]);
    assert!(shown["digest"].is_string(), "{shown}");
    let map = by_person(pair, &request);
    assert_eq!(map["state"], "applied", "{map}");
    assert_eq!(map["written"], json!(["map.ppm"]), "{map}");
    let (same, _) = preview(pair, &project, &owner, &illustrated, &["text", "map.ppm"]);
    assert!(same["digest"].is_null(), "{same}");
    assert!(
        same["files"]
            .as_array()
            .unwrap()
            .iter()
            .all(|file| file["unchanged"] == true),
        "{same}"
    );
    let current = proposals(pair, &map, 2);
    assert!(current.is_empty(), "{current:?}");
    recover(pair, &text);
    let mut both = [chapter, illustrated];
    both.sort();
    assert_eq!(proposals(pair, &map, 2), both);
    assert_eq!(fs::read(pair.project.join("text")).unwrap(), b"start\nsame\nlast\n");
    assert_eq!(fs::read(pair.project.join("map.ppm")).unwrap(), IMAGE);
}

#[test]
fn goal_integration_a_receipt_with_only_selections_cannot_prove_an_edit_was_applied() {
    let (mut work, thread, goal, child) = assigned_copy();
    let (copy, _) = work.copy_of(&child);
    let project = json!(work.text("SELECT project_id FROM threads WHERE id=?1", &thread));
    let owner = json!({"goal":goal,"expected_revision":1});
    let pair = &mut work.pair;
    let applied = apply_one(pair, &project, &owner, &copy, "text");
    assert!(proposals(pair, &applied, 1).is_empty());
    let journal = rusqlite::Connection::open(pair._dir.0.join("state/recovery.db")).unwrap();
    let point = applied["point"].as_str().unwrap();
    let raw: String = journal
        .query_row(
            "SELECT receipt->'$.copy_edits' FROM integrations WHERE point=?1",
            [point],
            |row| row.get(0),
        )
        .unwrap();
    let mut edits: Value = serde_json::from_str(&raw).unwrap();
    let record = edits[&copy].as_object_mut().unwrap();
    if let Some(versions) = record.remove("contributed") {
        record.insert("selected".into(), versions);
    }
    assert!(record["selected"].is_array());
    assert_eq!(
        journal
            .execute(
                "UPDATE integrations SET receipt=json_set(receipt,'$.copy_edits',json(?2)) WHERE point=?1",
                [point, &edits.to_string()],
            )
            .unwrap(),
        1
    );
    drop(journal);
    assert_eq!(inspect(pair, &applied)["current"], true);
    assert_eq!(proposals(pair, &applied, 1), [copy]);
}
