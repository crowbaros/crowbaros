use super::*;

#[test]
fn goal_alternatives_the_terminal_follows_the_saved_pair_from_status_to_preview() {
    let mut lab = Lab::empty();
    let root = lab.directory.join("home/Notes");
    fs::create_dir_all(&root).unwrap();
    let original = "Opening\nMiddle\nEnding\n";
    fs::write(root.join("chapter"), original).unwrap();
    let ready = lab.directory.join("ready");
    lab.start_lever(
        uid(),
        Some(&json!({
            "models":[{"id":"writer","name":"Writer","efforts":["high"]}],
            "default_model":"writer","modes":true,
            "turns":[
                {"match":"Write the opening","steps":[{"kind":"await_file","path":ready},{"kind":"text","text":"First."}]},
                {"match":"Write the ending","steps":[{"kind":"await_file","path":ready},{"kind":"text","text":"Last."}]},
                {"steps":[{"kind":"text","text":"Ready."}]}
            ]
        })),
    );
    let mut query = person(&lab);
    let opened = query(json!({"op":"open-project","path":root}));
    let project = opened["project"].as_str().unwrap();
    let run_here = |args: &[&str]| {
        let mut client = lab.agent(args);
        client.current_dir(&root);
        let result = Ran::of(run(client, ""));
        assert_eq!(result.status, 0, "{args:?} {result:?}");
        result.out
    };
    run_here(&["project", "Notes", "--mode", "full-access", "Plan the guide"]);
    let thread = only_thread(&lab);
    run_here(&[
        "project",
        "Notes",
        "--add-goal",
        "Compare chapters",
        "--from",
        &thread,
        "1",
    ]);
    let read = json!({"op":"project-goals","version":1,"project":project,"thread":thread});
    let page = query(read.clone());
    let goal = page["goals"][0]["goal"].as_str().unwrap();
    run_here(&[
        "project",
        "Notes",
        "--for-goal",
        goal,
        "--expect",
        "1",
        "Prepare two drafts",
    ]);
    run_here(&["models"]);
    run_here(&["efforts", "writer"]);
    run_here(&[
        "alternatives",
        &thread,
        "2",
        "--harness",
        "opencode",
        "--model",
        "writer",
        "--effort",
        "high",
        "Write the opening",
        "Write the ending",
    ]);
    wait_for("both versions to start", || {
        let messages = lab.rpc_messages();
        messages.contains("Write the opening") && messages.contains("Write the ending")
    });
    let page = query(read.clone());
    let tasks = &page["status"][goal]["tasks"];
    let group = tasks[0]["group"].as_str().unwrap();
    let copies = [0, 1].map(|i| tasks[i]["copy"].as_str().unwrap());
    let review = query(json!({"op":"versions","thread":thread,"group":group}));
    for (i, text) in ["New opening\nMiddle\nEnding\n", "Opening\nMiddle\nNew ending\n"]
        .into_iter()
        .enumerate()
    {
        let path = Path::new(review["versions"][i]["copy"]["copy_path"].as_str().unwrap());
        fs::write(path.join("chapter"), text).unwrap();
    }
    fs::write(ready, "").unwrap();
    let versions = json!({"op":"versions","thread":thread,"group":group});
    wait_for("two choices", || {
        let reply = query(versions.clone());
        (0..2).all(|i| reply["versions"][i]["revision"].is_string())
    });
    let status = || run_here(&["project", project, "--status"]);
    let show = format!("crowbar-agent versions {thread} {group}");
    assert_eq!(status().matches(&show).count(), 1);
    let compared = run_here(&["versions", &thread, group]);
    assert!(
        compared.contains("Compare chapters") && compared.contains("needs a display"),
        "{compared}"
    );
    let digest = compared.split("Review  ").nth(1).unwrap().lines().next().unwrap();
    let saved = run_here(&[
        "versions",
        &thread,
        group,
        "--review",
        digest,
        "--choose",
        tasks[0]["id"].as_str().unwrap(),
        "--choose",
        tasks[1]["id"].as_str().unwrap(),
    ]);
    let command = format!(
        "crowbar-agent integrate {project} {} {} --for-goal {goal} --expect 1",
        copies[0], copies[1]
    );
    assert!(
        saved.contains(&command) && saved.contains("No files were applied"),
        "{saved}"
    );
    assert_eq!(status().matches("Saved choice · turn 1 · goal revision 1").count(), 2);
    let mut args: Vec<_> = command.split_whitespace().skip(1).collect();
    let changes = run_here(&args);
    let edits: Vec<_> = changes
        .lines()
        .filter_map(|line| {
            let (id, rest) = line.split_once("  ")?;
            (id.len() == 24 && rest.contains("Edit chapter")).then_some(id)
        })
        .collect();
    assert_eq!(edits.len(), 2, "{changes}");
    args.extend(["--keep", edits[0], "--keep", edits[1]]);
    let preview = run_here(&args);
    assert!(
        preview.contains("--apply") && preview.contains("Choice 1 · turn 1"),
        "{preview}"
    );
    let chosen = query(versions);
    for output in [&changes, &preview] {
        for row in chosen["versions"].as_array().unwrap() {
            let revision = row["alternative"]["chosen"]["revision"].as_str().unwrap();
            let short = &revision[..12];
            assert!(
                output.contains(&format!("Choice 1 · turn 1 · Version {short}")),
                "{output}"
            );
            assert!(output.contains(&format!("Chosen files  {revision}")), "{output}");
        }
        assert!(!output.contains("\n  Version "), "{output}");
    }
    run_here(&[
        "project",
        project,
        "--correct-goal",
        goal,
        "--expect",
        "1",
        "Preserve the last sentence",
    ]);
    let earlier = run_here(&["versions", &thread, group]);
    assert!(
        earlier.contains("Earlier choice") && !earlier.contains("crowbar-agent integrate"),
        "{earlier}"
    );
    assert!(status().contains("Earlier choice · review again"));
    let digest = earlier.split("Review  ").nth(1).unwrap().lines().next().unwrap();
    run_here(&[
        "versions",
        &thread,
        group,
        "--review",
        digest,
        "--choose",
        tasks[0]["id"].as_str().unwrap(),
        "--choose",
        tasks[1]["id"].as_str().unwrap(),
    ]);
    run_here(&["project", project, "--stop-goal", goal, "--expect", "2"]);
    let stopped = run_here(&["versions", &thread, group]);
    let after_stop = status();
    assert_eq!(query(read.clone())["goals"][0]["state"], "stopped");
    run_here(&["project", project, "--resume-goal", goal, "--expect", "3"]);
    run_here(&["project", project, "--finish-goal", goal, "--expect", "4"]);
    let finished = run_here(&["versions", &thread, group]);
    assert_eq!(query(read)["goals"][0]["state"], "finished");
    for (review, page) in [(stopped, after_stop), (finished, status())] {
        assert!(
            review.contains("Only an open goal") && !review.contains("--choose"),
            "{review}"
        );
        assert_eq!(
            page.matches("Recorded choice · turn 1 · goal revision 2").count(),
            2,
            "{page}"
        );
        assert_eq!(review.matches("Recorded choice · turn 1").count(), 2, "{review}");
        assert!(!page.contains("review again") && !review.contains("changed or unavailable"));
        assert!(!review.contains("crowbar-agent integrate"));
    }
    assert_eq!(fs::read_to_string(root.join("chapter")).unwrap(), original);
}
