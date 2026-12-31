use super::*;

const MESSAGE: &str = "Read the prepared book";

fn launch(project: &Value) -> Value {
    json!({"op":"launch-thread","project":project,"instance":"claude-code","model":"sonnet",
        "mode":"ask-first","workspace":{"type":"copy"},"request_id":"new-book","message":MESSAGE})
}

fn prompts(dir: &Path) -> usize {
    transcripts(&dir.join("account"))
        .into_iter()
        .map(|path| {
            fs::read_to_string(path)
                .unwrap()
                .lines()
                .filter(|line| {
                    let row: Value = serde_json::from_str(line).unwrap();
                    row["type"] == "user" && row["message"]["content"] == MESSAGE
                })
                .count()
        })
        .sum()
}

fn review(dir: &Path, peer: &mut UnixStream, args: &Value) -> (String, std::path::PathBuf) {
    let response = call(peer, args.clone());
    assert_eq!(response["reply"], "error", "{response}");
    let detail = response["message"].as_str().unwrap();
    let saved = project(peer);
    let copies = saved["copies"].as_array().unwrap();
    assert_eq!(copies.len(), 1);
    let path = Path::new(copies[0]["path"].as_str().unwrap());
    assert!(detail.contains(path.to_str().unwrap()), "{detail}");
    assert!(detail.contains(copies[0]["folder"].as_str().unwrap()), "{detail}");
    if let Some(branch) = copies[0]["branch"].as_str() {
        assert!(detail.contains(&format!("Git branch    {branch}")), "{detail}");
    }
    assert!(detail.contains("trust"), "{detail}");
    let thread = detail
        .lines()
        .find_map(|line| line.strip_prefix("New thread    "))
        .unwrap_or_else(|| panic!("{detail}"));
    simulated_action_group(&dir.join("groups"), saved["id"].as_str().unwrap(), thread);
    let grants = saved["scripts"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|script| {
            script["run_on_copy_create"] == true
                && script["folder"].as_str().is_none_or(|folder| folder == saved["path"])
        })
        .map(|script| {
            assert!(detail.contains(script["command"].as_str().unwrap()), "{detail}");
            json!({"script_id":script["id"],"command":script["command"],"copy_path":path})
        })
        .collect::<Vec<_>>();
    let approved = call(
        peer,
        json!({"op":"update-project","project":saved["id"],
        "expected_revision":saved["revision"],"trusted_setup":grants}),
    );
    assert_eq!(approved["reply"], "project-updated", "{approved}");
    assert_eq!(prompts(dir), 0);
    (thread.to_owned(), path.to_path_buf())
}

fn restart(dir: &Path) -> (RunningLever, UnixStream) {
    configured_parent_with_args(
        dir,
        json!({"version":"2.1.345"}),
        &["--cgroup-dir".into(), dir.join("groups").display().to_string()],
    )
}

fn wait_for_done(peer: &mut UnixStream, thread: &str) {
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        let record = resume(peer, thread);
        let turns = record["turns"].as_array().unwrap();
        if turns.first().is_some_and(|turn| turn["state"] == "done") {
            assert_eq!(turns.len(), 1);
            assert_eq!(turns[0]["message"], MESSAGE);
            return;
        }
        assert!(std::time::Instant::now() < deadline, "{record}");
        std::thread::sleep(Duration::from_millis(15));
    }
}

#[test]
fn a_new_copy_requires_exact_trust_then_runs_once_in_the_reserved_group_before_turn_one() {
    let dir = TempDir::new();
    let command =
        r#"pwd; printf '%s' "$CROWBAR_THREAD_ID" >> runs; printf ready; while [ ! -f go ]; do sleep 0.02; done"#;
    let (mut lever, mut peer, _, action) = launch_with_actions(&dir.0, "ask-first", json!([]), command);
    let args = launch(&action["project"]);
    let (thread, path) = review(&dir.0, &mut peer, &args);
    assert!(!path.join("runs").exists());
    let mut watcher = watch(&lever);
    write_frame(&mut peer, &args).unwrap();
    let event = script_event(&mut watcher, "starting");
    assert_eq!(event["thread_id"], thread);
    assert_eq!(event["setup"], true);
    assert_eq!(event["cwd"], json!(path));
    let progress = read_until(&mut watcher, |v| {
        v["event"] == "project-script" && v["stdout"].as_str().is_some_and(|s| s.contains("ready"))
    });
    assert_eq!(progress["status"], "running");
    assert_eq!(prompts(&dir.0), 0);
    assert_eq!(fs::read_to_string(path.join("runs")).unwrap(), thread);
    let mut another = handshake(&lever.person);
    assert_eq!(call(&mut another, args.clone())["reply"], "error");
    assert_eq!(prompts(&dir.0), 0);
    fs::write(path.join("go"), "").unwrap();
    let success = script_event(&mut watcher, "succeeded");
    assert_eq!(success["stdout"], format!("{}\nready", path.display()));
    let launched = read_until(&mut peer, |v| v.get("reply").is_some());
    assert_eq!(launched["reply"], "thread-launched", "{launched}");
    assert_eq!(launched["turn"], 1);
    assert_eq!(launched["thread_id"], thread);
    assert_eq!(launched["copy_path"], json!(path));
    wait_for_done(&mut peer, &thread);
    assert_eq!(prompts(&dir.0), 1);
    assert_eq!(call(&mut another, args.clone())["thread_id"], thread);
    lever.kill_and_wait();
    let (_lever, mut peer) = restart(&dir.0);
    assert_eq!(call(&mut peer, args)["thread_id"], thread);
    assert_eq!(project(&mut peer)["copies"].as_array().unwrap().len(), 1);
    assert_eq!(prompts(&dir.0), 1);
    assert_eq!(fs::read_to_string(path.join("runs")).unwrap(), thread);
    assert!(!dir.0.join("work/runs").exists());
}

fn idle(mut args: Value) -> Value {
    args.as_object_mut().unwrap().remove("message");
    args
}

fn reopen(copy: &Path, project: &Value) -> Value {
    let mut args = idle(launch(project));
    args["workspace"] = json!({"type":"existing_copy","path":copy});
    args["request_id"] = json!("inspect");
    args
}

#[test]
fn an_idle_copy_runs_all_reviewed_steps_in_order_and_stays_idle_on_reuse() {
    let dir = TempDir::new();
    let (mut lever, mut peer, _, action) = launch_with_actions(&dir.0, "ask-first", json!([]), "printf first >> order");
    let original = project(&mut peer);
    let updated = call(
        &mut peer,
        json!({
            "op":"update-project","project":action["project"],"expected_revision":original["revision"],
            "scripts":[original["scripts"][0],
                {"id":"skip","name":"Manual only","command":"printf skipped >> order"},
                {"id":"build","name":"Build","command":"printf second >> order","run_on_copy_create":true}]
        }),
    );
    assert_eq!(updated["reply"], "project-updated", "{updated}");
    let args = idle(launch(&action["project"]));
    let (thread, path) = review(&dir.0, &mut peer, &args);
    let existing = reopen(&path, &action["project"]);
    let launched = call(&mut peer, existing.clone());
    assert_eq!(launched["thread_id"], thread, "{launched}");
    assert_eq!(launched["state"], "idle");
    assert!(launched.get("turn").is_none());
    assert_eq!(resume(&mut peer, &thread)["turns"], json!([]));
    assert_eq!(fs::read(path.join("order")).unwrap(), b"firstsecond");
    assert_eq!(call(&mut peer, existing.clone())["thread_id"], thread);
    assert_eq!(call(&mut peer, args)["reply"], "error");
    lever.kill_and_wait();
    let (_lever, mut peer) = restart(&dir.0);
    assert_eq!(call(&mut peer, existing)["thread_id"], thread);
    assert_eq!(fs::read(path.join("order")).unwrap(), b"firstsecond");
    assert_eq!(resume(&mut peer, &thread)["turns"], json!([]));
    assert!(!dir.0.join("work/order").exists());
}

#[test]
fn a_copy_keeps_its_actions_trust_and_setup_across_a_restart() {
    let dir = TempDir::mounted();
    let (mut lever, mut peer, _, action) = launch_with_actions(&dir.0, "ask-first", json!([]), "printf x >> runs");
    let args = launch(&action["project"]);
    let (thread, path) = review(&dir.0, &mut peer, &args);
    let trusted = project(&mut peer)["trusted_setup"].clone();
    lever.kill_and_wait();

    let (mut lever, mut peer) = restart(&dir.0);
    let listed = project(&mut peer);
    assert_eq!(listed["copies"][0]["path"], json!(path), "{listed}");
    assert_eq!(listed["trusted_setup"], trusted, "{listed}");
    let run = |revision: &Value| {
        json!({"op":"run-project-script","project":action["project"],"script_id":"tests",
            "copy_path":path,"expected_revision":revision})
    };
    let ran = call(&mut peer, run(&listed["revision"]));
    assert_eq!(ran["reply"], "project-script", "{ran}");
    assert_eq!(ran["cwd"], json!(path));
    let launched = call(&mut peer, args);
    assert_eq!(launched["thread_id"], thread, "{launched}");
    wait_for_done(&mut peer, &thread);
    assert_eq!(fs::read(path.join("runs")).unwrap(), b"x");
    let saved = call(
        &mut peer,
        json!({"op":"update-project","project":action["project"],
            "expected_revision":listed["revision"],"trusted_setup":trusted}),
    );
    assert_eq!(saved["reply"], "project-updated", "{saved}");
    assert_eq!(project(&mut peer)["trusted_setup"], trusted);

    fs::rename(&path, dir.0.join("original")).unwrap();
    fs::create_dir(&path).unwrap();
    let replaced = project(&mut peer);
    assert_eq!(replaced["copies"], json!([]));
    assert_eq!(replaced["trusted_setup"], json!([]));
    assert_eq!(call(&mut peer, run(&replaced["revision"]))["reply"], "error");
    assert!(!path.join("runs").exists());
    lever.kill_and_wait();
}

#[test]
fn failed_launch_setup_keeps_unique_work_reports_both_streams_and_requires_deliberate_recovery() {
    let dir = TempDir::new();
    let command = "printf draft >> work; printf report; printf problem >&2; exit 7";
    let (mut lever, mut peer, _, action) = launch_with_actions(&dir.0, "ask-first", json!([]), command);
    let args = launch(&action["project"]);
    let (thread, path) = review(&dir.0, &mut peer, &args);
    let mut watcher = watch(&lever);
    let failed = call(&mut peer, args.clone());
    assert_eq!(failed["reply"], "error", "{failed}");
    for expected in ["Run tests", "report", "problem", "7", path.to_str().unwrap(), "kept"] {
        assert!(failed["message"].as_str().unwrap().contains(expected), "{failed}");
    }
    let event = script_event(&mut watcher, "failed");
    assert_eq!(event["thread_id"], thread);
    assert_eq!(event["exit_code"], 7);
    assert_eq!(event["stderr"], "problem");
    assert_eq!(event["stdout"], "report");
    assert_eq!(call(&mut peer, args.clone())["reply"], "error");
    assert_eq!(
        call(&mut peer, json!({"op":"list"}))["threads"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    lever.kill_and_wait();
    let (_lever, mut peer) = restart(&dir.0);
    let retry = call(&mut peer, args.clone());
    assert_eq!(retry["reply"], "error", "{retry}");
    assert!(retry["message"].as_str().unwrap().contains("7"), "{retry}");
    let recover = reopen(&path, &action["project"]);
    let mut unsafe_retry = recover.clone();
    unsafe_retry["message"] = json!(MESSAGE);
    assert_eq!(call(&mut peer, unsafe_retry)["reply"], "error");
    let launched = call(&mut peer, recover);
    assert_eq!(launched["state"], "idle", "{launched}");
    assert_eq!(launched["copy_path"], json!(path));
    let removed = call(&mut peer, json!({"op":"delete","thread":launched["thread_id"]}));
    assert_eq!(removed["reply"], "deleted", "{removed}");
    let closed = call(&mut peer, args);
    assert_eq!(closed["reply"], "error", "{closed}");
    assert_eq!(prompts(&dir.0), 0);
    assert_eq!(fs::read(path.join("work")).unwrap(), b"draft");
    assert!(!dir.0.join("work/work").exists());
}

#[test]
fn a_long_failed_setup_shows_its_end_to_the_person_the_drawer_and_the_agent() {
    let dir = TempDir::new();
    let steps = json!([bridge_launch("launch"),{"step":"text","text":"Done"}]);
    let (lever, mut peer, parent, prepared) = launch_with_actions(&dir.0, "full-access", steps, LONG_FAILURE);
    let mut drawer = watch(&lever);
    let mut person = handshake(&lever.person);
    let mut args = launch(&prepared["project"]);
    args["request_id"] = json!("by-hand");
    review(&dir.0, &mut person, &args);
    let failed = call(&mut person, args);
    assert_eq!(failed["reply"], "error", "{failed}");
    let run = script_event(&mut drawer, "failed");
    shows_the_end_of_both_streams(&run, 32 * 1024);
    let [out, err] = ["stdout", "stderr"].map(|stream| run[stream].as_str().unwrap().trim_end());
    let both = format!("\nStandard output\n{out}\n\nStandard error\n{err}");
    let said = failed["message"].as_str().unwrap();
    assert!(said.trim_end().ends_with(&both), "{said}");

    let (_, turn) = send_to(&mut peer, Some(&parent), None, "Run the action", &dir.0.join("work"));
    let card = next_card(&mut peer);
    let thread = card["detail"]
        .as_str()
        .unwrap()
        .lines()
        .find_map(|line| line.strip_prefix("New thread    "))
        .unwrap();
    simulated_action_group(&dir.0.join("groups"), prepared["project"].as_str().unwrap(), thread);
    answer(&mut person, &parent, &card, "once");
    let events = turn_events(&mut peer, &parent, turn);
    assert_eq!(calls(&dir.0), json!([["launch", false]]), "{events:?}");
    let act = events
        .iter()
        .rev()
        .find(|event| event["event"] == "act" && event["state"] == "failed")
        .unwrap();
    let detail = act["detail"].as_str().unwrap();
    assert!(detail.starts_with("Setup failed."), "{detail}");
    assert!(detail.len() < 10_000, "{}", detail.len());
    let (_, streams) = detail.split_once("\nStandard output\n").unwrap();
    let (out, err) = streams.split_once("\nStandard error\n").unwrap();
    let left_out = |text: &str| {
        let marker = text.lines().find(|line| line.starts_with('[')).unwrap();
        let digits: String = marker.chars().filter(char::is_ascii_digit).collect();
        digits.parse::<u64>().unwrap()
    };
    let run = json!({"stdout":out,"stdout_omitted_bytes":left_out(out),"stdout_truncated":true,
        "stderr":format!("{err}\n"),"stderr_omitted_bytes":left_out(err),"stderr_truncated":true});
    shows_the_end_of_both_streams(&run, 5_000);
    assert_eq!(prompts(&dir.0), 0);
}

fn answer(person: &mut UnixStream, thread: &str, card: &Value, choice: &str) {
    let reply = call(
        person,
        json!({"op":"answer","thread":thread,"request":card["request"],"answer":choice}),
    );
    assert_eq!(reply["reply"], "ok", "{reply}");
}

fn next_card(peer: &mut UnixStream) -> Value {
    let card = read_until(peer, |v| {
        (v["event"] == "request" && v["state"] == "waiting") || matches!(v["event"].as_str(), Some("done" | "failed"))
    });
    assert_eq!(card["event"], "request", "{card}");
    card
}

fn bridge_launch(id: &str) -> Value {
    let mut args = launch(&json!("work"));
    args.as_object_mut().unwrap().remove("op");
    action(id, "launch_thread", args)
}

#[test]
fn launch_thread_needs_person_review_even_in_full_access_and_never_reuses_one_time_trust() {
    for mode in ["ask-first", "full-access"] {
        let dir = TempDir::new();
        let command = r#"printf '%s' "$CROWBAR_THREAD_ID" >> runs"#;
        let steps = json!([bridge_launch("launch"),bridge_launch("retry"),{"step":"text","text":"Done"}]);
        let (lever, mut peer, parent, _) = launch_with_actions(&dir.0, mode, steps, command);
        let mut person = handshake(&lever.person);
        let (_, turn) = send_to(&mut peer, Some(&parent), None, "Run the action", &dir.0.join("work"));
        if mode == "ask-first" {
            let prepare = next_card(&mut peer);
            assert_eq!(prepare["title"], "Prepare a separate project copy?");
            let status = call(&mut person, json!({"op":"remote-status"}));
            assert_eq!(status["prompts"][&parent][0]["request"], prepare["request"]);
            assert!(!prepare["detail"].as_str().unwrap().contains(command));
            assert_eq!(project(&mut person)["copies"], json!([]));
            answer(&mut person, &parent, &prepare, "once");
        }
        let card = next_card(&mut peer);
        assert_eq!(card["title"], "Start an independent thread?", "{card}");
        assert!(
            card["answers"].to_string().contains("Trust setup and start once"),
            "{card}"
        );
        let status = call(&mut person, json!({"op":"remote-status"}));
        assert_eq!((&status["prompts"], &status["desktop"]), (&json!({}), &json!([parent])));
        let saved = project(&mut person);
        let path = Path::new(saved["copies"][0]["path"].as_str().unwrap());
        let detail = card["detail"].as_str().unwrap();
        for value in [
            command,
            path.to_str().unwrap(),
            MESSAGE,
            "Run tests",
            "outside the copy",
        ] {
            assert!(detail.contains(value), "{detail}");
        }
        let thread = detail
            .lines()
            .find_map(|line| line.strip_prefix("New thread    "))
            .unwrap();
        simulated_action_group(&dir.0.join("groups"), saved["id"].as_str().unwrap(), thread);
        assert_eq!(prompts(&dir.0), 0);
        assert!(!path.join("runs").exists());
        answer(&mut person, &parent, &card, "once");
        let events = turn_events(&mut peer, &parent, turn);
        assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");
        assert_eq!(calls(&dir.0), json!([["launch", true], ["retry", true]]), "{events:?}");
        wait_for_done(&mut person, thread);
        assert_eq!(prompts(&dir.0), 1);
        assert_eq!(fs::read_to_string(path.join("runs")).unwrap(), thread);
        assert!(!dir.0.join("work/runs").exists());
        assert_eq!(project(&mut person)["trusted_setup"], json!([]));
        assert_eq!(project(&mut person)["copies"].as_array().unwrap().len(), 1);
    }
}

#[test]
fn declining_setup_or_changing_the_reviewed_action_or_copy_prevents_execution_and_turn_one() {
    for change in ["decline", "command", "copy"] {
        let dir = TempDir::new();
        let steps = json!([bridge_launch("launch"),{"step":"text","text":"Done"}]);
        let (lever, mut peer, parent, _) = launch_with_actions(&dir.0, "full-access", steps, "printf old > runs");
        let mut person = handshake(&lever.person);
        let (_, turn) = send_to(&mut peer, Some(&parent), None, "Run the action", &dir.0.join("work"));
        let card = next_card(&mut peer);
        let saved = project(&mut person);
        let path = Path::new(saved["copies"][0]["path"].as_str().unwrap());
        let detail = card["detail"].as_str().unwrap();
        let thread = detail
            .lines()
            .find_map(|line| line.strip_prefix("New thread    "))
            .unwrap();
        simulated_action_group(&dir.0.join("groups"), saved["id"].as_str().unwrap(), thread);
        let preserved = dir.0.join("kept");
        if change == "command" {
            let updated = call(
                &mut person,
                json!({"op":"update-project","project":saved["id"],"expected_revision":saved["revision"],
                "scripts":[{"id":"tests","name":"Run tests","command":"printf changed > runs","run_on_copy_create":true}]}),
            );
            assert_eq!(updated["reply"], "project-updated", "{updated}");
        } else if change == "copy" {
            fs::rename(path, &preserved).unwrap();
            fs::create_dir(path).unwrap();
        }
        answer(
            &mut person,
            &parent,
            &card,
            if change == "decline" { "no" } else { "once" },
        );
        let events = turn_events(&mut peer, &parent, turn);
        assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");
        assert_eq!(calls(&dir.0), json!([["launch", false]]), "{events:?}");
        assert_eq!(prompts(&dir.0), 0);
        assert!(!path.join("runs").exists());
        assert!(!preserved.join("runs").exists());
        if change == "decline" {
            assert_eq!(call(&mut person, reopen(path, &saved["id"]))["reply"], "error");
        }
        assert!(!dir.0.join("work/runs").exists());
        assert_eq!(
            call(&mut person, json!({"op":"list"}))["threads"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
    }
}

#[test]
fn stopping_or_losing_a_launch_during_setup_keeps_the_copy_and_never_replays_after_restart() {
    for stop in ["run", "thread", "all", "disconnect", "restart"] {
        let dir = TempDir::new();
        let command = "printf once >> runs; printf ready; exec sleep 4";
        let (mut lever, mut peer, _, action) = launch_with_actions(&dir.0, "ask-first", json!([]), command);
        let args = launch(&action["project"]);
        let (thread, path) = review(&dir.0, &mut peer, &args);
        let mut person = handshake(&lever.person);
        let mut watcher = watch(&lever);
        write_frame(&mut peer, &args).unwrap();
        let progress = read_until(&mut watcher, |v| {
            v["event"] == "project-script" && v["stdout"] == "ready"
        });
        let id = &progress["run_id"];
        let request = match stop {
            "run" => Some(json!({"op":"cancel-project-script","run_id":id})),
            "thread" => Some(json!({"op":"stop","thread":thread})),
            "all" => Some(json!({"op":"stop-all"})),
            "disconnect" => {
                peer.shutdown(std::net::Shutdown::Both).unwrap();
                None
            }
            _ => None,
        };
        if let Some(request) = request {
            let reply = call(&mut person, request);
            assert_eq!(reply["reply"], "ok", "{stop}: {reply}");
            let refused = read_until(&mut peer, |v| v.get("reply").is_some());
            assert_eq!(refused["reply"], "error", "{stop}: {refused}");
            assert!(refused["message"].as_str().unwrap().contains("kept"), "{refused}");
        }
        if stop != "restart" {
            assert_eq!(script_event(&mut watcher, "stopped")["run_id"], *id);
            assert_eq!(call(&mut person, args.clone())["reply"], "error");
        }
        lever.kill_and_wait();
        let (_lever, mut peer) = restart(&dir.0);
        let retry = call(&mut peer, args);
        assert_eq!(retry["reply"], "error", "{stop}: {retry}");
        assert!(retry["message"].as_str().unwrap().contains("kept"), "{retry}");
        assert_eq!(prompts(&dir.0), 0);
        assert_eq!(fs::read(path.join("runs")).unwrap(), b"once");
        assert_eq!(project(&mut peer)["copies"].as_array().unwrap().len(), 1);
        assert_eq!(
            call(&mut peer, json!({"op":"list"}))["threads"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert!(!dir.0.join("work/runs").exists());
    }
}

#[test]
fn a_copy_without_a_launch_key_refuses_direct_starts_during_setup() {
    direct_during_setup(false);
}

#[test]
fn a_copy_without_a_launch_key_refuses_direct_starts_after_a_crash() {
    direct_during_setup(true);
}

fn direct_during_setup(restart_first: bool) {
    let dir = TempDir::new();
    let command = "mkdir Part; printf once >> runs; printf ready; exec sleep 5";
    let (mut lever, mut peer, _, action) = launch_with_actions(&dir.0, "ask-first", json!([]), command);
    let mut args = launch(&action["project"]);
    args.as_object_mut().unwrap().remove("request_id");
    let (thread, path) = review(&dir.0, &mut peer, &args);
    let mut start = reopen(&path, &action["project"]);
    start.as_object_mut().unwrap().remove("request_id");
    let mut watcher = watch(&lever);
    write_frame(&mut peer, &start).unwrap();
    read_until(&mut watcher, |v| {
        v["event"] == "project-script" && v["stdout"] == "ready"
    });
    let events = dir
        .0
        .join("groups/threads/.projects")
        .join(action["project"].as_str().unwrap())
        .join(&thread)
        .join("project-action/cgroup.events");
    let mut person = if restart_first {
        lever.kill_and_wait();
        fs::write(&events, "populated 1\n").unwrap();
        let restarted = restart(&dir.0);
        lever = restarted.0;
        restarted.1
    } else {
        handshake(&lever.person)
    };
    let alias = dir.0.join("Alias");
    std::os::unix::fs::symlink(&path, &alias).unwrap();
    for cwd in [&path, &alias, &alias.join("Part")] {
        let direct = call(
            &mut person,
            json!({"op":"send","cwd":cwd,"instance":"claude-code",
                "mode":"ask-first","model":"sonnet","text":MESSAGE}),
        );
        assert_eq!(direct["reply"], "error", "{restart_first}: {direct}");
        assert!(direct["message"].as_str().unwrap().contains("direct start"), "{direct}");
    }
    let recover = reopen(&path, &action["project"]);
    assert_eq!(call(&mut person, recover.clone())["reply"], "error");
    if restart_first {
        fs::write(&events, "populated 0\n").unwrap();
        assert_eq!(call(&mut person, recover)["state"], "idle");
    } else {
        assert_eq!(call(&mut person, json!({"op":"stop","thread":thread}))["reply"], "ok");
        assert_eq!(script_event(&mut watcher, "stopped")["thread_id"], thread);
    }
    assert_eq!(fs::read(path.join("runs")).unwrap(), b"once");
    assert_eq!(prompts(&dir.0), 0);
    lever.kill_and_wait();
}

#[test]
fn an_interrupted_copy_waits_for_the_setup_group_to_empty_before_recovery() {
    let dir = TempDir::new();
    let command = "printf once >> runs; printf ready; exec sleep 4";
    let (mut lever, mut peer, _, action) = launch_with_actions(&dir.0, "ask-first", json!([]), command);
    let args = launch(&action["project"]);
    let (thread, path) = review(&dir.0, &mut peer, &args);
    let mut watcher = watch(&lever);
    write_frame(&mut peer, &args).unwrap();
    read_until(&mut watcher, |v| {
        v["event"] == "project-script" && v["stdout"] == "ready"
    });
    lever.kill_and_wait();
    let events = dir
        .0
        .join("groups/threads/.projects")
        .join(action["project"].as_str().unwrap())
        .join(&thread)
        .join("project-action/cgroup.events");
    fs::write(&events, "populated 1\n").unwrap();
    let kill = events.with_file_name("cgroup.kill");
    assert_eq!(fs::read(&kill).unwrap(), b"");
    let (_lever, mut person) = restart(&dir.0);
    assert_eq!(fs::read(&kill).unwrap(), b"1\n");
    let recover = reopen(&path, &action["project"]);
    for status in ["populated 1\n", "frozen 0\n"] {
        fs::write(&events, status).unwrap();
        let refused = call(&mut person, recover.clone());
        assert_eq!(refused["reply"], "error", "{refused}");
        assert!(
            refused["message"].as_str().unwrap().contains("control group"),
            "{refused}"
        );
    }
    fs::remove_file(&events).unwrap();
    assert_eq!(call(&mut person, recover.clone())["reply"], "error");
    fs::write(&events, "populated 0\nfrozen 0\n").unwrap();
    let opened = call(&mut person, recover.clone());
    assert_eq!(opened["state"], "idle", "{opened}");
    assert_eq!(call(&mut person, recover), opened);
    assert_eq!(prompts(&dir.0), 0);
    assert_eq!(fs::read(path.join("runs")).unwrap(), b"once");
}

#[test]
fn setup_honors_the_target_mode_and_limits_on_both_the_source_and_the_copy() {
    for restriction in ["plan", "source", "copy"] {
        let dir = TempDir::new();
        let (_lever, mut peer, _, action) = launch_with_actions(&dir.0, "ask-first", json!([]), "printf run > report");
        let args = launch(&action["project"]);
        let (_, path) = review(&dir.0, &mut peer, &args);
        let mut restricted = reopen(&path, &action["project"]);
        if restriction == "plan" {
            restricted["mode"] = json!("plan");
        } else {
            let folder = if restriction == "copy" {
                path.parent().unwrap().to_path_buf()
            } else {
                dir.0.join("work")
            };
            let result = call(
                &mut peer,
                json!({"op":"set-project-delegation","expected":[],
                "projects":[{"folder":folder,"allowed":[]}]}),
            );
            assert_eq!(result["reply"], "ok", "{result}");
        }
        let denied = call(&mut peer, restricted);
        assert_eq!(denied["reply"], "error", "{restriction}: {denied}");
        assert!(!path.join("report").exists());
        assert!(!dir.0.join("work/report").exists());
        assert_eq!(prompts(&dir.0), 0);
    }
}

#[test]
fn a_change_to_the_approved_project_or_access_during_setup_stops_before_the_next_step_or_message() {
    for change in ["trust", "settings", "destination"] {
        let dir = TempDir::new();
        let wait = "printf ready; while [ ! -f go ]; do sleep 0.02; done";
        let (lever, mut peer, _, action) = launch_with_actions(&dir.0, "ask-first", json!([]), wait);
        let original = project(&mut peer);
        let updated = call(
            &mut peer,
            json!({
                "op":"update-project","project":action["project"],"expected_revision":original["revision"],
                "scripts":[original["scripts"][0],{"id":"build","name":"Build","command":"printf ran > report","run_on_copy_create":true}]
            }),
        );
        assert_eq!(updated["reply"], "project-updated", "{updated}");
        let args = launch(&action["project"]);
        let (_, path) = review(&dir.0, &mut peer, &args);
        let mut person = handshake(&lever.person);
        let mut watcher = watch(&lever);
        write_frame(&mut peer, &args).unwrap();
        read_until(&mut watcher, |v| {
            v["event"] == "project-script" && v["stdout"] == "ready"
        });
        let preserved = dir.0.join("kept");
        let cwd = match change {
            "trust" => {
                let saved = project(&mut person);
                let cleared = call(
                    &mut person,
                    json!({"op":"update-project","project":saved["id"],
                    "expected_revision":saved["revision"],"trusted_setup":[]}),
                );
                assert_eq!(cleared["reply"], "project-updated", "{cleared}");
                &path
            }
            "settings" => {
                fs::write(dir.0.join("lever-settings.json"), b"{").unwrap();
                &path
            }
            _ => {
                fs::rename(&path, &preserved).unwrap();
                fs::create_dir(&path).unwrap();
                &preserved
            }
        };
        fs::write(cwd.join("go"), "").unwrap();
        let denied = read_until(&mut peer, |v| v.get("reply").is_some());
        assert_eq!(denied["reply"], "error", "{change}: {denied}");
        assert!(!path.join("report").exists());
        assert!(!preserved.join("report").exists());
        assert!(!dir.0.join("work/report").exists());
        assert_eq!(prompts(&dir.0), 0);
        assert_eq!(
            call(&mut person, json!({"op":"list"}))["threads"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
    }
}

#[test]
fn git_setup_sees_local_edits_and_refuses_a_changed_branch_without_touching_the_source() {
    use crate::projects::copies::{git, repo};
    for switch in [false, true] {
        let dir = TempDir::new();
        let root = dir.0.join("work");
        repo(&root);
        fs::write(root.join("text"), "local edit").unwrap();
        fs::write(root.join("draft"), "untracked").unwrap();
        let original = git(&root, &["status", "--porcelain"]);
        let command = "cat text draft > report; printf prepared > text";
        let (_lever, mut peer, _, action) = launch_with_actions(&dir.0, "ask-first", json!([]), command);
        let mut args = launch(&action["project"]);
        args["workspace"]["branch"] = json!("proof");
        let (thread, path) = review(&dir.0, &mut peer, &args);
        assert_eq!(git(&path, &["branch", "--show-current"]), "proof");
        if switch {
            let reviewed = project(&mut peer);
            git(&path, &["switch", "-c", "alternative"]);
            let stale = project(&mut peer);
            assert_eq!(stale["copies"], json!([]));
            assert_eq!(stale["trusted_setup"], json!([]));
            let denied = call(
                &mut peer,
                json!({"op":"update-project","project":reviewed["id"],
                "expected_revision":reviewed["revision"],"trusted_setup":reviewed["trusted_setup"]}),
            );
            assert_eq!(denied["reply"], "error", "{denied}");
        }
        let reply = call(&mut peer, args);
        if switch {
            assert_eq!(reply["reply"], "error", "{reply}");
            assert!(reply["message"].as_str().unwrap().contains("branch"), "{reply}");
            assert!(!path.join("report").exists());
            assert_eq!(fs::read(path.join("text")).unwrap(), b"local edit");
            assert_eq!(prompts(&dir.0), 0);
        } else {
            assert_eq!(reply["thread_id"], thread, "{reply}");
            wait_for_done(&mut peer, &thread);
            assert_eq!(reply["copy_branch"], "proof");
            assert_eq!(fs::read(path.join("report")).unwrap(), b"local edituntracked");
            assert_eq!(fs::read(path.join("text")).unwrap(), b"prepared");
            assert_eq!(prompts(&dir.0), 1);
        }
        assert_eq!(git(&root, &["status", "--porcelain"]), original);
        assert_eq!(git(&root, &["branch", "--show-current"]), "main");
        assert!(!root.join("report").exists());
        assert_eq!(fs::read(root.join("text")).unwrap(), b"local edit");
    }
}

#[test]
fn an_agent_cannot_start_setup_in_another_root_when_its_own_folder_excludes_it() {
    let dir = TempDir::new();
    let work = dir.0.join("work");
    let extra = dir.0.join("notes");
    fs::create_dir(&extra).unwrap();
    let mut request = bridge_launch("launch");
    request["arguments"]["workspace"]["folder"] = json!(extra);
    let steps = json!([request,{"step":"text","text":"Done"}]);
    let (lever, mut peer, parent, action) = launch_with_actions(&dir.0, "full-access", steps, "printf wrong > runs");
    let mut person = handshake(&lever.person);
    let id = &action["project"];
    let (_, turn) = send_to(&mut peer, Some(&parent), None, "Start working", &work);
    assert_eq!(turn_events(&mut peer, &parent, turn).last().unwrap()["event"], "done");
    assert_eq!(
        call(
            &mut person,
            json!({"op":"add-project-folder","project":id,"path":extra})
        )["reply"],
        "project-saved"
    );
    let saved = project(&mut person);
    let edit = call(
        &mut person,
        json!({"op":"update-project","project":id,"expected_revision":saved["revision"],
        "scripts":[{"id":"create","name":"Prepare","command":"printf prepared > runs","folder":extra,"run_on_copy_create":true}]}),
    );
    assert_eq!(edit["reply"], "project-updated", "{edit}");
    let restricted = call(
        &mut person,
        json!({"op":"set-project-delegation","expected":[],"projects":[{"folder":work,"allowed":[]}]}),
    );
    assert_eq!(restricted["reply"], "ok", "{restricted}");
    let (_, turn) = send_to(&mut peer, Some(&parent), None, "Run the action", &work);
    let result = read_until(&mut peer, |event| {
        event["thread"] == parent
            && event["turn"] == turn
            && matches!(event["event"].as_str(), Some("request" | "done" | "failed"))
    });
    assert_eq!(result["event"], "done", "{result}");
    assert_eq!(calls(&dir.0), json!([["launch", false]]));
    assert_eq!(project(&mut person)["copies"], json!([]));
    assert!(!extra.join("runs").exists());
    assert!(!work.join("runs").exists());
    assert_eq!(prompts(&dir.0), 0);
}

#[test]
fn stopping_the_calling_turn_stops_its_copy_setup_before_an_independent_thread_exists() {
    let dir = TempDir::new();
    let steps = json!([bridge_launch("start"),{"step":"text","text":"Done"}]);
    let command = "printf once >> runs; echo $$ > setup-pid; printf ready; exec sleep 8";
    let (mut lever, mut peer, parent, _) = launch_with_actions(&dir.0, "full-access", steps, command);
    let mut person = handshake(&lever.person);
    let mut watcher = watch(&lever);
    let (_, turn) = send_to(&mut peer, Some(&parent), None, "Run the action", &dir.0.join("work"));
    let card = next_card(&mut peer);
    let detail = card["detail"].as_str().unwrap();
    let thread = detail
        .lines()
        .find_map(|line| line.strip_prefix("New thread    "))
        .unwrap();
    assert_ne!(thread, parent);
    simulated_action_group(
        &dir.0.join("groups"),
        project(&mut person)["id"].as_str().unwrap(),
        thread,
    );
    answer(&mut person, &parent, &card, "once");
    let running = read_until(&mut watcher, |v| {
        v["event"] == "project-script" && v["stdout"] == "ready"
    });
    assert_eq!(running["thread_id"], thread);
    let project = project(&mut person);
    let path = Path::new(project["copies"][0]["path"].as_str().unwrap());
    let pid = fs::read_to_string(path.join("setup-pid"))
        .unwrap()
        .trim()
        .parse::<u32>()
        .unwrap();
    let group = dir
        .0
        .join("groups/threads/.projects")
        .join(project["id"].as_str().unwrap())
        .join(thread)
        .join("project-action");
    fs::write(group.join("cgroup.procs"), format!("{pid}\n")).unwrap();
    let inspect = |query: Value| json!({"op":"inspect-activity","request":8,"query":query});
    let machine = call(&mut person, inspect(json!({"action":"read"})));
    let activity = &machine["report"];
    assert_eq!(activity["threads"].as_array().unwrap().len(), 1);
    let setup = &activity["projects"][0]["setups"][0];
    assert_eq!(setup["thread"], thread, "{activity}");
    assert_eq!(setup["caller"], parent);
    assert_eq!(setup["run"], running["run_id"]);
    assert_eq!(setup["processes"][0]["pid"], pid);
    assert_eq!(setup["processes"][0]["project"], project["id"]);
    assert_eq!(setup["processes"][0]["role"], "project-action");
    let preview = call(&mut person, inspect(json!({"action":"preview","thread":parent})));
    let target = &preview["report"]["targets"][0];
    assert_eq!(target["turn"], turn);
    assert_eq!(target["setups"][0]["thread"], thread);
    assert_eq!(target["setups"][0]["run"], running["run_id"]);
    let recover = reopen(path, &project["id"]);
    assert_eq!(call(&mut person, recover.clone())["reply"], "error");
    let reply = call(&mut person, json!({"op":"stop","thread":parent,"turn":turn}));
    assert_eq!(reply["reply"], "ok", "{reply}");
    let stopped = script_event(&mut watcher, "stopped");
    assert_eq!(stopped["run_id"], running["run_id"]);
    assert_eq!(fs::read(path.join("runs")).unwrap(), b"once");
    assert!(resume(&mut person, thread)["reply"] == "error");
    assert_eq!(
        call(&mut person, json!({"op":"list"}))["threads"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(prompts(&dir.0), 0);
    assert!(!dir.0.join("work/runs").exists());
    lever.kill_and_wait();
    let (_lever, mut person) = restart(&dir.0);
    let mut with_prompt = recover.clone();
    with_prompt["message"] = json!(MESSAGE);
    assert_eq!(call(&mut person, with_prompt)["reply"], "error");
    let mut without_key = recover.clone();
    without_key.as_object_mut().unwrap().remove("request_id");
    assert_eq!(call(&mut person, without_key)["reply"], "error");
    let opened = call(&mut person, recover.clone());
    assert_eq!(opened["state"], "idle", "{opened}");
    assert_eq!(opened["copy_path"], json!(path));
    assert_eq!(call(&mut person, recover), opened);
    assert_eq!(fs::read(path.join("runs")).unwrap(), b"once");
    assert_eq!(prompts(&dir.0), 0);
}

#[test]
fn a_refused_setup_leaves_its_copy_available_for_a_retry() {
    let dir = TempDir::new();
    let (lever, mut peer, _, mut action) = launch_with_actions(&dir.0, "ask-first", json!([]), "exec sleep 30");
    let args = launch(&action["project"]);
    let (thread, _) = review(&dir.0, &mut peer, &args);
    action["expected_revision"] = project(&mut peer)["revision"].clone();
    check_worker_refusal(&dir.0, &lever, &mut peer, action, args, &thread);
    assert_eq!(prompts(&dir.0), 0);
}

#[test]
fn failing_to_record_the_setup_attempt_releases_its_unused_destination() {
    let dir = TempDir::new();
    let (lever, mut peer, _, action) = launch_with_actions(&dir.0, "ask-first", json!([]), "printf ran > report");
    let args = launch(&action["project"]);
    let (thread, path) = review(&dir.0, &mut peer, &args);
    let db = rusqlite::Connection::open(lever.database()).unwrap();
    db.execute_batch(
        "CREATE TRIGGER skip_attempt BEFORE UPDATE OF setup ON project_copies BEGIN SELECT RAISE(IGNORE); END",
    )
    .unwrap();
    let refused = call(&mut peer, args);
    assert_eq!(refused["reply"], "error", "{refused}");
    assert!(
        refused["message"].as_str().unwrap().contains("setup changed"),
        "{refused}"
    );
    assert!(!path.join("report").exists());
    assert_eq!(prompts(&dir.0), 0);
    let copy = db
        .query_row(
            "SELECT json_extract(value,'$.copy') FROM meta WHERE key='process_group:'||?1",
            [thread],
            |row| row.get::<_, Option<String>>(0),
        )
        .unwrap();
    assert_eq!(copy, None, "the rejected setup attempt kept its destination");
}
