use super::*;

fn assigned(keyring: &std::sync::Arc<MemoryKeyring>) -> Versions {
    let (mut work, thread) = linked(keyring);
    let project = work.text("SELECT project_id FROM threads WHERE id=?1", &thread);
    let goal = work.text("SELECT goal FROM goal_turns WHERE thread=?1 AND turn=2", &thread);
    fs::write(work.pair.project.join("text"), ORIGINAL).unwrap();
    let group = receipt(&work.calls_tool(&thread, "delegate", alternatives("first")));
    for task in group["tasks"].as_array().unwrap() {
        work.opens(task["child"].as_str().unwrap(), 1, MODEL);
    }
    Versions {
        work,
        thread,
        project,
        goal,
        group,
    }
}

fn preview_one(versions: &mut Versions, copy: &Value) -> Value {
    let linked = versions.integrate(1, json!({"type":"compare","copies":[copy]}));
    assert_eq!(linked["type"], "compared", "{linked}");
    let change = &linked["changes"][0];
    assert_eq!(change["copy"], *copy, "{linked}");
    let shown = versions.integrate(1, json!({"type":"preview","copies":[copy],"selected":[change["id"]]}));
    assert!(shown["digest"].is_string(), "{shown}");
    assert_eq!(shown["sources"], linked["sources"]);
    versions.original();
    shown
}

fn refused_comparison(versions: &mut Versions, action: &Value) -> String {
    let explicit = versions.integrate(1, action.clone());
    let inferred = by_person(
        &mut versions.work.pair,
        &json!({"op":"integrate-copies","project":versions.project,"action":action}),
    );
    for reply in [&explicit, &inferred] {
        assert_eq!(reply["reply"], "error", "{reply}");
    }
    assert_eq!(explicit["message"], inferred["message"]);
    explicit["message"].as_str().unwrap().into()
}

#[test]
fn goal_alternatives_a_successful_revision_can_be_compared_while_interrupted_work_holds_removal() {
    let keyring = MemoryKeyring::unlocked();
    let mut versions = assigned(&keyring);
    let tasks = versions.group["tasks"].clone();
    for i in [0, 1] {
        versions.work.done(tasks[i]["child"].as_str().unwrap(), 1);
    }
    let last = &tasks[2];
    let child = last["child"].as_str().unwrap();
    let path = Path::new(last["copy"]["copy_path"].as_str().unwrap()).join("text");
    fs::write(&path, "Unfinished").unwrap();
    versions.work = versions.work.restart_as(|store, harness, fulcrum, dir, log| {
        let mut service = serve_two(
            store,
            harness,
            fulcrum.sock.clone(),
            &dir.0,
            configured(&dir.0),
            &keyring,
        );
        catalog::settle_instances(&mut service, log);
        service
    });
    let held = versions.review();
    assert_eq!(held["versions"][2]["assigned"], "interrupted", "{held}");
    assert_eq!(versions.choose(&held, &[2])["reply"], "error");
    let sent = person(
        &mut versions.work.pair,
        &json!({"op":"send","thread":child,"text":"Finish the ending."}),
    );
    assert_eq!(sent["turn"], 2, "{sent}");
    assert!(versions.work.opens(child, 2, MODEL).contains("Finish the ending."));
    fs::write(&path, "Finished").unwrap();
    versions.work.finishes(child, 2);
    let revised = versions.review();
    let saved = versions.choose(&revised, &[2]);
    assert_eq!(saved["versions"][2]["alternative"]["chosen"]["turn"], 2, "{saved}");
    let preview = preview_one(&mut versions, &last["copy"]["copy_id"]);
    assert_eq!(preview["sources"][0]["version"]["chosen"]["turn"], 2);
    let remove = json!({"op":"review-copies","type":"task","task":last["task"]});
    let removal = by_person(&mut versions.work.pair, &remove);
    assert_eq!(removal["reply"], "error", "{removal}");
    assert!(removal.get("confirmation").is_none());
    let sent = person(
        &mut versions.work.pair,
        &json!({"op":"send","thread":child,"text":"Try one more ending."}),
    );
    assert_eq!(sent["turn"], 3, "{sent}");
    versions.work.prompt_in(child, 3).unwrap();
    let compare = json!({"type":"compare","copies":[last["copy"]["copy_id"]]});
    assert_eq!(versions.integrate(1, compare.clone())["reply"], "error");
    versions.work.finishes(child, 3);
    let stale = refused_comparison(&mut versions, &compare);
    let latest = versions.review();
    let cleared = versions.choose(&latest, &[]);
    assert_eq!(cleared["reply"], "versions", "{cleared}");
    let unchosen = refused_comparison(&mut versions, &compare);
    assert_eq!(
        [stale, unchosen],
        [
            "The goal, versions or your choice changed. Compare the versions again.",
            "Compare versions and save your choice for the current goal before choosing changes.",
        ]
    );
    let saved = versions.choose(&cleared, &[2]);
    assert_eq!(saved["versions"][2]["alternative"]["chosen"]["turn"], 3, "{saved}");
    let preview = preview_one(&mut versions, &last["copy"]["copy_id"]);
    assert_eq!(preview["sources"][0]["version"]["chosen"]["turn"], 3);
    assert_eq!(by_person(&mut versions.work.pair, &remove), removal);
    versions.original();
    assert_eq!(fs::read(&path).unwrap(), b"Finished");
}

#[test]
fn goal_alternatives_an_independent_thread_can_offer_its_copy_only_as_a_new_personal_selection() {
    for chosen in [true, false] {
        let mut versions = Versions::returned(false);
        let first = versions.group["tasks"][0].clone();
        let review = versions.review();
        let selected = if chosen { vec![0] } else { vec![1] };
        assert_eq!(versions.choose(&review, &selected)["reply"], "versions");
        let child = first["child"].as_str().unwrap();
        versions.work.child = child.into();
        let promoted = versions.work.promote();
        assert_eq!(promoted["reply"], "ok", "{promoted}");
        let sent = person(
            &mut versions.work.pair,
            &json!({"op":"send","thread":child,"text":"Separate request"}),
        );
        assert_eq!(sent["turn"], 2, "{sent}");
        versions.work.prompt_in(child, 2).unwrap();
        let path = Path::new(first["copy"]["copy_path"].as_str().unwrap()).join("text");
        fs::write(&path, "Independent change").unwrap();
        versions.work.finishes(child, 2);
        let detached = versions.review();
        let row = &detached["versions"][0];
        assert!(row["blocked"].as_str().unwrap().contains("independent"));
        assert!(row.get("latest").is_none());
        assert_eq!(versions.choose(&detached, &[0])["reply"], "error");
        let shown = preview_one(&mut versions, &first["copy"]["copy_id"]);
        assert!(shown["sources"][0].get("version").is_none());
        assert!(
            shown["files"][0]["detail"]
                .as_str()
                .unwrap()
                .contains("Independent change")
        );
        assert_eq!(versions.review(), detached);
        let saved = versions.choose(&detached, &[1]);
        assert_eq!(saved["reply"], "versions", "{saved}");
        let mixed = versions.compare(1);
        assert_eq!(mixed["type"], "compared", "{mixed}");
        assert!(mixed["sources"][0].get("version").is_none());
        assert_eq!(
            mixed["sources"][1]["version"]["chosen"],
            saved["versions"][1]["alternative"]["chosen"]
        );
        assert_eq!(fs::read(path).unwrap(), b"Independent change");
    }
}

#[test]
fn goal_alternatives_an_older_group_remains_available_after_nine_later_assignments() {
    let mut versions = assigned(&MemoryKeyring::unlocked());
    let work = &mut versions.work;
    for task in versions.group["tasks"].as_array().unwrap() {
        work.done(task["child"].as_str().unwrap(), 1);
    }
    for i in 0..9 {
        let (child, _) = work.child_of(&versions.thread, &format!("later-{i}"), &assign("fake"));
        work.done(&child, 1);
    }
    let query = json!({"op":"project-goals","version":1,
        "project":versions.project,"thread":versions.thread});
    let page = by_person(&mut work.pair, &query);
    let status = &page["status"][&versions.goal];
    let tasks = status["tasks"].as_array().unwrap();
    assert_eq!(tasks.len(), 8);
    assert_eq!(status["more_tasks"], true);
    assert!(tasks.iter().all(|task| task["group"] != versions.group["group"]));
    let mut groups = vec![json!({"thread":versions.thread,"turn":2,"group":versions.group["group"]})];
    assert_eq!(status["version_groups"], json!(groups));
    for i in 1..=8 {
        let mut pair = alternatives(&format!("pair-{i}"));
        pair["assignments"].as_array_mut().unwrap().pop();
        let next = receipt(&work.calls_tool(&versions.thread, "delegate", pair));
        for task in next["tasks"].as_array().unwrap() {
            let child = task["child"].as_str().unwrap();
            work.opens(child, 1, MODEL);
            work.done(child, 1);
        }
        groups.push(json!({"thread":versions.thread,"turn":2,"group":next["group"]}));
        let page = by_person(&mut work.pair, &query);
        let visible = &page["status"][&versions.goal];
        let newest = groups.iter().rev().take(8).collect::<Vec<_>>();
        assert_eq!(visible["version_groups"], json!(newest));
        assert_eq!(
            visible.get("more_version_groups"),
            (groups.len() > 8).then_some(&Value::Bool(true))
        );
    }
    assert_eq!(versions.review()["group"], versions.group["group"]);
}
