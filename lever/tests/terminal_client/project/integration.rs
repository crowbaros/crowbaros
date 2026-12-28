use super::*;

#[test]
fn goal_integration_terminal_status_tracks_the_edits_left_in_a_continued_copy() {
    let mut lab = Lab::empty();
    let root = lab.directory.join("home/Notes");
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("chapter"), "North\n").unwrap();
    let chapter = lab.directory.join("chapter-ready");
    let image = lab.directory.join("image-ready");
    lab.start_lever(
        uid(),
        Some(&json!({
            "models":[{"id":"writer","name":"Writer","efforts":["high"]}],
            "default_model":"writer","modes":true,
            "turns":[
                {"match":"Draw the coast","steps":[{"kind":"await_file","path":image},{"kind":"text","text":"Drawn."}]},
                {"match":"Revise the route","steps":[{"kind":"await_file","path":chapter},{"kind":"text","text":"Revised."}]},
                {"steps":[{"kind":"text","text":"Ready."}]}
            ]
        })),
    );
    let mut query = person(&lab);
    let project = query(json!({"op":"open-project","path":root}))["project"].clone();
    let command = |args: &[&str]| {
        let mut client = lab.agent(args);
        client.current_dir(&root);
        let result = Ran::of(run(client, ""));
        assert_eq!(result.status, 0, "{args:?}: {result:?}");
        result.out
    };
    command(&["project", "Notes", "--mode", "full-access", "Plan the guide"]);
    let thread = only_thread(&lab);
    command(&[
        "project",
        "Notes",
        "--add-goal",
        "Check the guide",
        "--from",
        &thread,
        "1",
    ]);
    let read = json!({"op":"project-goals","version":1,"project":project,"thread":thread});
    let page = query(read.clone());
    let goal = page["goals"][0]["goal"].as_str().unwrap();
    command(&[
        "project",
        "Notes",
        "--for-goal",
        goal,
        "--expect",
        "1",
        "Prepare the guide",
    ]);
    command(&["models"]);
    command(&["efforts", "writer"]);
    let give = |option: &str, value: &str, brief: &str| {
        command(&[
            "delegate",
            &thread,
            "2",
            "--harness",
            "opencode",
            "--model",
            "writer",
            "--effort",
            "high",
            option,
            value,
            brief,
        ]);
        wait_for(brief, || lab.rpc_messages().contains(brief));
    };
    give("--copy", "current", "Revise the route");
    let page = query(json!({"op":"review-copies","type":"project","project":project}));
    let source = &page["copies"][0]["copy"];
    let copy = source["id"].as_str().unwrap();
    let folder = Path::new(source["working"]["path"].as_str().unwrap());
    let page = query(read.clone());
    let child = page["status"][goal]["tasks"][0]["child"]["thread"]
        .as_str()
        .unwrap_or_else(|| panic!("{page}"));
    let finish = |query: &mut dyn FnMut(Value) -> Value, turn: u64, path: Option<&str>| {
        wait_for("the task and its comparison", || {
            let page = query(read.clone());
            let task = &page["status"][goal]["tasks"][0];
            task["state"] == "done"
                && task["copy"] == copy
                && task["child"]["turn"] == turn
                && query(json!({"op":"read-changes","thread":child,"turn":turn}))["files"].is_array()
        });
        let changes = query(json!({"op":"read-changes","thread":child,"turn":turn}));
        let paths: Vec<_> = changes["files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|file| file["path"].as_str().unwrap())
            .collect();
        assert_eq!(paths, path.into_iter().collect::<Vec<_>>(), "{changes}");
    };
    fs::write(folder.join("chapter"), "South\n").unwrap();
    fs::write(chapter, "").unwrap();
    finish(&mut query, 1, Some("chapter"));
    give("--child", child, "Draw the coast");
    let blue = b"P6\n1 1\n255\n\0\0\xff";
    fs::write(folder.join("map.ppm"), blue).unwrap();
    fs::write(image, "").unwrap();
    finish(&mut query, 2, Some("map.ppm"));
    let apply = |query: &mut dyn FnMut(Value) -> Value, file: &str| {
        let compared = query(json!({"op":"integrate-copies","project":project,
            "goal":{"goal":goal,"expected_revision":1},"action":{"type":"compare","copies":[copy]}}));
        assert_eq!(compared["type"], "compared", "{compared}");
        let change = compared["changes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|change| change["path"] == file)
            .unwrap();
        let mut args = vec![
            "integrate",
            "Notes",
            copy,
            "--for-goal",
            goal,
            "--expect",
            "1",
            "--keep",
            change["id"].as_str().unwrap(),
        ];
        let preview = command(&args);
        args.extend(["--apply", preview.split("--apply ").nth(1).unwrap().trim()]);
        assert!(command(&args).contains("Applied · no project check"));
    };
    let proposals = || {
        let status = command(&["project", "Notes", "--status"]);
        assert!(
            status
                .lines()
                .any(|line| line.contains("From copy") && line.contains(copy)),
            "{status}"
        );
        status
            .lines()
            .filter(|line| line.contains("Proposed in copy") && line.contains(copy))
            .count()
    };
    apply(&mut query, "chapter");
    assert_eq!(fs::read(root.join("chapter")).unwrap(), b"South\n");
    assert!(!root.join("map.ppm").exists());
    assert_eq!(fs::read(folder.join("map.ppm")).unwrap(), blue);
    let partial = proposals();
    apply(&mut query, "map.ppm");
    assert_eq!(fs::read(root.join("map.ppm")).unwrap(), blue);
    let applied = proposals();
    give("--child", child, "Explain the route without editing");
    finish(&mut query, 3, None);
    assert_eq!((partial, applied, proposals()), (1, 0, 0));
}

#[test]
fn goal_integration_in_a_plain_folder_keeps_the_selected_document_and_image_distinct_from_a_check() {
    let lab = books();
    let mut query = person(&lab);
    let root = lab.directory.join("home/Notes");
    let original = b"P6\n1 1\n255\n\0\xff\0";
    let chosen = b"P6\n1 1\n255\n\0\0\xff";
    fs::write(root.join("map.ppm"), original).unwrap();
    fs::write(root.join("guide.txt"), "North\nVia town\nTo the coast\n").unwrap();
    let opened = query(json!({"op":"open-project","path":root}));
    let project = opened["project"].as_str().unwrap();
    assert_eq!(lab.run(&["project", project, "Plan the guide"], "").status, 0);
    let thread = only_thread(&lab);
    let add = lab.run(
        &[
            "project",
            project,
            "--add-goal",
            "Check the guide",
            "--from",
            &thread,
            "1",
            "--stop-when",
            "Wait before publishing",
        ],
        "",
    );
    assert_eq!(add.status, 0, "{add:?}");
    let page = query(json!({"op":"project-goals","version":1,"project":project,"thread":thread}));
    let goal = page["goals"][0]["goal"].as_str().unwrap();
    let messages = lab.rpc_messages();
    let [guide, map] = ["guide", "map"].map(|key| {
        let made = query(json!({"op":"create-project-copy","project":project,"key":key}));
        assert_eq!(made["reply"], "project-copy", "{made}");
        made["copy"].clone()
    });
    fs::write(
        Path::new(guide["working"]["path"].as_str().unwrap()).join("guide.txt"),
        "South\nVia town\nTo the coast\n",
    )
    .unwrap();
    fs::write(
        Path::new(map["working"]["path"].as_str().unwrap()).join("map.ppm"),
        chosen,
    )
    .unwrap();
    fs::write(root.join("guide.txt"), "North\nVia town\nTo the sea\n").unwrap();
    let copies = [guide["id"].as_str().unwrap(), map["id"].as_str().unwrap()];
    let mut args = vec![
        "integrate",
        project,
        copies[0],
        copies[1],
        "--for-goal",
        goal,
        "--expect",
        "1",
    ];
    let proposed = lab.run(&args, "");
    assert_eq!(proposed.status, 0, "{proposed:?}");
    assert!(proposed.out.contains("Proposed in copies") && proposed.out.contains("Wait before publishing"));
    let view = query(
        json!({"op":"integrate-copies","project":project,"goal":{"goal":goal,"expected_revision":1},
        "action":{"type":"compare","copies":copies}}),
    );
    let edits = view["changes"].as_array().unwrap();
    assert_eq!(edits.len(), 2);
    for edit in edits {
        let id = edit["id"].as_str().unwrap();
        assert!(proposed.out.contains(id));
        args.extend(["--keep", id]);
    }
    let preview = lab.run(&args, "");
    assert_eq!(preview.status, 0, "{preview:?}");
    assert_eq!(fs::read(root.join("map.ppm")).unwrap(), original);
    let digest = preview.out.split("--apply ").nth(1).unwrap().trim();
    args.extend(["--apply", digest]);
    let applied = lab.run(&args, "");
    assert_eq!(applied.status, 0, "{applied:?}");
    assert!(applied.out.contains("Applied · no project check"));
    assert_ne!(lab.run(&args, "").status, 0);
    assert_eq!(fs::read(root.join("map.ppm")).unwrap(), chosen);
    assert_eq!(
        fs::read(root.join("guide.txt")).unwrap(),
        b"South\nVia town\nTo the sea\n"
    );
    let saved = query(json!({"op":"integrate-copies","project":project,"action":{"type":"history"}}));
    assert_eq!(saved["receipts"].as_array().unwrap().len(), 1);
    let point = saved["receipts"][0]["point"].as_str().unwrap();
    let current = lab.run(&["project", project, "--status"], "");
    assert_eq!(current.status, 0, "{current:?}");
    for text in [
        "Applied · no project check",
        "Wait before publishing",
        point,
        copies[0],
        copies[1],
        "pull request",
    ] {
        assert!(current.out.contains(text), "{text}: {current:?}");
    }
    assert!(!current.out.contains("Verified in project"));
    let reviewed = lab.run(&["integration", project, point], "");
    assert!(
        reviewed.out.contains("Recovery preview") && reviewed.out.contains("--recover"),
        "{reviewed:?}"
    );
    assert_eq!(lab.rpc_messages(), messages);
}

#[test]
fn goal_integration_by_project_name_checks_the_resolved_project_and_exact_run() {
    for saved in ["a-this", "a-earlier"] {
        let lab = Lab::empty();
        let (mut client, mut peer) = project_connection(
            &lab,
            &[
                "integration",
                "Book",
                "i-book",
                "--for-goal",
                "g-one",
                "--expect",
                "2",
                "--check",
                "proof",
                "--revision",
                "actions",
            ],
        );
        let goal = json!({"goal":"g-one","expected_revision":2});
        assert_eq!(
            read_framed(&mut peer),
            json!({"op":"integrate-copies","project":"Book","goal":goal,
            "action":{"type":"check","point":"i-book","script":"proof","revision":"actions"}})
        );
        write_framed(
            &mut peer,
            &json!({"reply":"project-script","project":"p-book",
            "run_id":"a-this","script_id":"proof","name":"Proof","command":"check","cwd":"/book",
            "setup":false,"status":"succeeded","exit_code":0,"elapsed_ms":4,"stdout":"","stderr":"",
            "stdout_truncated":false,"stderr_truncated":false,"stdout_omitted_bytes":0,"stderr_omitted_bytes":0}),
        );
        assert_eq!(
            read_framed(&mut peer),
            json!({"op":"integrate-copies","project":"p-book","goal":goal,
            "action":{"type":"inspect","point":"i-book"}})
        );
        write_framed(
            &mut peer,
            &json!({"reply":"copy-integration","type":"inspection","current":true,
            "check_current":true,"verified":true,"receipt":{"project":"p-book","point":"i-book",
            "goal":{"goal":"g-one","revision":1,"current_revision":2,"thread":"t-1","text":"Check the book","state":"open"},
            "destination":{"path":"/book","identity":"root"},"destination_revision":"saved","at":1,"sources":[],
            "selected":[],"written":["book.txt"],"left":[],"other_acts":0,"state":"applied",
            "check":{"goal_revision":2,"script":"proof","name":"Proof","run":saved,"at":2,
                "status":"succeeded","exit_code":0,"revision":"actions","files":"files","changed":false}}}),
        );
        assert_eq!(client.ended(), 0);
        let out = client.out.lock().unwrap();
        assert_eq!(out.contains("Verified in project"), saved == "a-this", "{out}");
        assert_eq!(out.contains("Couldn’t verify"), saved != "a-this", "{out}");
    }
}

#[test]
fn goal_integration_status_uses_only_a_current_project_inspection_even_when_a_child_test_passed() {
    for (current, checked_for, verified) in [(true, 2, true), (false, 2, false), (true, 1, false)] {
        let lab = Lab::empty();
        let (mut client, mut peer) = project_connection(&lab, &["project", "Book", "--status"]);
        project_list(
            &mut peer,
            json!([{"thread":"t-1","project":"book","conversation":true,"cwd":"/book","mode":"ask-first"}]),
        );
        assert_eq!(read_framed(&mut peer)["op"], "project-goals");
        write_framed(
            &mut peer,
            &json!({"reply":"project-goals","project":"book","thread":"t-1","version":1,"idle":true,
            "goals":[{"goal":"g-one","revision":2,"turn":1,"source":"Read","text":"Check the book",
                "state":"open","actor":"terminal","change":"edit","changed":2}],
            "status":{"g-one":{"kind":"review","next":"Review","integration":{"point":"i-one","revision":1},
                "check":{"thread":"t-child","turn":1,"id":"child-check","state":"done"}}}}),
        );
        assert_eq!(
            read_framed(&mut peer),
            json!({"op":"integrate-copies","project":"book",
            "goal":{"goal":"g-one","expected_revision":2},"action":{"type":"inspect","point":"i-one"}})
        );
        write_framed(
            &mut peer,
            &json!({"reply":"copy-integration","type":"inspection","current":current,
            "check_current":current,"verified":verified,"receipt":{"project":"book","point":"i-one",
            "goal":{"goal":"g-one","revision":1,"current_revision":2,"thread":"t-1","text":"Check the book","state":"open"},
            "destination":{"path":"/book","identity":"root"},"destination_revision":"saved","at":1,"sources":[],
            "selected":[],"written":["book.txt"],"left":[],"other_acts":0,"state":"applied",
            "check":{"goal_revision":checked_for,"script":"proof","name":"Proof","run":"a-run","at":2,
                "status":"succeeded","exit_code":0,"revision":"r","files":"files","changed":false}}}),
        );
        assert_eq!(client.ended(), 0);
        let out = client.out.lock().unwrap();
        assert!(
            out.contains("child-check") && out.contains("a-run") && out.contains("i-one"),
            "{out}"
        );
        assert_eq!(out.contains("Verified in project"), verified, "{out}");
    }
}

#[test]
fn goal_integration_status_distinguishes_the_applied_source_from_another_proposal() {
    status_of_copies("applied", "Applied · no project check");
}

#[test]
fn goal_integration_status_keeps_the_copy_available_as_a_proposal_after_recovery() {
    status_of_copies("recovered", "Recovered");
}

#[test]
fn goal_integration_status_keeps_the_copy_available_when_the_selection_changed_nothing() {
    status_of_copies("unchanged", "No files changed");
}

#[test]
fn goal_integration_terminal_status_shows_a_newer_proposal_alongside_a_verified_selection() {
    continued_status("k-first", 1);
}

#[test]
fn goal_integration_terminal_status_lists_each_proposal_once_and_omits_already_applied_tasks() {
    continued_status("k-next", 0);
}

fn continued_status(applied: &str, proposals: usize) {
    let lab = Lab::empty();
    let (mut client, mut peer) = project_connection(&lab, &["project", "Book", "--status"]);
    project_list(
        &mut peer,
        json!([{"thread":"t-1","project":"book","conversation":true,"cwd":"/book","mode":"ask-first"}]),
    );
    assert_eq!(read_framed(&mut peer)["op"], "project-goals");
    write_framed(
        &mut peer,
        &json!({"reply":"project-goals","project":"book","thread":"t-1","version":1,"idle":true,
        "goals":[{"goal":"g-one","revision":1,"turn":1,"source":"Read","text":"Check the book",
            "state":"open","actor":"terminal","change":"add","changed":1}],
        "status":{"g-one":{"kind":"review","next":"Review","integration":{"point":"i-one","revision":1},"tasks":[
            {"id":"k-next","group":"again","thread":"t-1","turn":2,"state":"done","copy":"c-map",
                "child":{"thread":"t-copy","turn":2}},
            {"id":"k-left-2","group":"again","thread":"t-1","turn":2,"state":"done","copy":"c-left",
                "child":{"thread":"t-left","turn":2}},
            {"id":"k-first","group":"first","thread":"t-1","turn":2,"state":"done","copy":"c-map",
                "child":{"thread":"t-copy","turn":1}},
            {"id":"k-left-1","group":"first","thread":"t-1","turn":2,"state":"done","copy":"c-left",
                "child":{"thread":"t-left","turn":1}}
        ]}}}),
    );
    assert_eq!(
        read_framed(&mut peer)["action"],
        json!({"type":"inspect","point":"i-one"})
    );
    write_framed(
        &mut peer,
        &json!({"reply":"copy-integration","type":"inspection","current":true,
        "check_current":true,"verified":true,"receipt":{"project":"book","point":"i-one",
        "goal":{"goal":"g-one","revision":1,"current_revision":1,"thread":"t-1","text":"Check the book","state":"open"},
        "destination":{"path":"/book","identity":"root"},"destination_revision":"saved","at":1,
        "sources":[{"copy":"c-map","folder":{"path":"/copies/map","identity":"copy"},
            "start":"initial","task":applied,"thread":"t-copy","revision":"saved"}],
        "fully_selected_tasks":{"c-map":applied},
        "selected":[],"written":["map"],"left":[],"other_acts":0,"state":"applied",
        "check":{"goal_revision":1,"script":"proof","name":"Proof","run":"a-run","at":2,
            "status":"succeeded","exit_code":0,"revision":"r","files":"files","changed":false}}}),
    );
    assert_eq!(client.ended(), 0);
    let out = client.out.lock().unwrap();
    assert!(out.contains("Verified in project") && out.contains("a-run"), "{out}");
    assert!(
        out.lines()
            .any(|line| line.contains("From copy") && line.contains("c-map")),
        "{out}"
    );
    let count = |id: &str| {
        out.lines()
            .filter(|line| line.contains("Proposed in copy") && line.contains(id))
            .count()
    };
    assert_eq!(count("c-left"), 1, "{out}");
    assert_eq!(count("c-map"), proposals, "{out}");
}

fn status_of_copies(state: &str, outcome: &str) {
    let lab = Lab::empty();
    let (mut client, mut peer) = project_connection(&lab, &["project", "Book", "--status"]);
    project_list(
        &mut peer,
        json!([{"thread":"t-1","project":"book","conversation":true,"cwd":"/book","mode":"ask-first"}]),
    );
    assert_eq!(read_framed(&mut peer)["op"], "project-goals");
    write_framed(
        &mut peer,
        &json!({"reply":"project-goals","project":"book","thread":"t-1","version":1,"idle":true,
        "goals":[{"goal":"g-one","revision":1,"turn":1,"source":"Read","text":"Check the book",
            "state":"open","actor":"terminal","change":"add","changed":1}],
        "status":{"g-one":{"kind":"review","next":"Review","integration":{"point":"i-one","revision":1},"tasks":[
            {"id":"k-used","group":"group","thread":"t-1","turn":1,"state":"done","copy":"c-used"},
            {"id":"k-early","group":"group","thread":"t-1","turn":1,"state":"done","copy":"c-early"},
            {"id":"k-part","group":"group","thread":"t-1","turn":1,"state":"done","copy":"c-part"},
            {"id":"k-left","group":"group","thread":"t-1","turn":1,"state":"done","copy":"c-left"},
            {"id":"k-new","group":"again","thread":"t-1","turn":2,"state":"done","copy":"c-unknown",
                "child":{"thread":"t-unknown","turn":2},"changed_files":1},
            {"id":"k-active","group":"now","thread":"t-1","turn":2,"state":"working","copy":"c-active"},
            {"id":"k-start","group":"now","thread":"t-1","turn":2,"state":"starting","copy":"c-start"},
            {"id":"k-empty","group":"now","thread":"t-1","turn":2,"state":"done","copy":"c-empty","changed_files":0}
        ],"more_tasks":true}}}),
    );
    let inspect = read_framed(&mut peer);
    assert_eq!(
        inspect["action"],
        json!({"type":"inspect","point":"i-one"}),
        "{inspect}"
    );
    let written = if state == "unchanged" {
        json!([])
    } else {
        json!(["map"])
    };
    let restored = if state == "recovered" {
        json!(["map"])
    } else {
        json!([])
    };
    write_framed(
        &mut peer,
        &json!({"reply":"copy-integration","type":"inspection","current":state == "applied",
        "check_current":false,"verified":false,"receipt":{"project":"book","point":"i-one",
        "goal":{"goal":"g-one","revision":1,"current_revision":1,"thread":"t-1","text":"Check the book","state":"open"},
        "destination":{"path":"/book","identity":"root"},"destination_revision":"saved","at":1,
        "sources":[{"copy":"c-used","folder":{"path":"/copies/map","identity":"copy"},
            "start":"initial","task":"k-used","revision":"saved"}],
        "other_applications":{"c-early":"applied","c-part":"interrupted","c-hidden":"applied","c-unknown":"applied"},
        "other_application_tasks":{"c-early":"k-early","c-part":"k-part"},
        "more_applications":true,
        "fully_selected_tasks":{"c-used":"k-used","c-early":"k-early","c-part":"k-part"},
        "selected":[{"copy":"c-used","id":"edit","path":"map","kind":"modified","detail":"-A\n+B\n"}],
        "written":written,"restored":restored,"left":[],"other_acts":0,"state":state}}),
    );
    assert_eq!(client.ended(), 0);
    let out = client.out.lock().unwrap();
    assert!(out.contains(outcome) && !out.contains("Verified in project"), "{out}");
    assert!(
        out.lines()
            .any(|line| line.contains("From copy") && line.contains("c-used")),
        "{out}"
    );
    let proposal = |id: &str| {
        out.lines()
            .any(|line| line.contains(id) && line.to_lowercase().contains("proposed"))
    };
    assert!(proposal("c-left"), "The other copy was never applied: {out}");
    assert!(proposal("c-unknown"), "{out}");
    assert!(out.contains("Check project history for earlier selections"), "{out}");
    assert!(
        !proposal("c-active") && !proposal("c-start") && !proposal("c-empty"),
        "{out}"
    );
    assert!(out.contains("Check earlier copies"), "{out}");
    assert_eq!(proposal("c-used"), state != "applied", "{out}");
    assert!(!proposal("c-early") && !proposal("c-part"), "{out}");
    assert!(out.contains("Applied in another selection · copy c-early"), "{out}");
    assert!(out.contains("Interrupted selection · copy c-part"), "{out}");
    assert!(!out.contains("c-hidden"), "{out}");
}
