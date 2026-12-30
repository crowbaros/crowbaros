use super::*;
use std::fs;
use std::path::PathBuf;

const FIRST: &str = "01010101-0000-4000-8000-010101010101";
const SECOND: &str = "02020202-0000-4000-8000-020202020202";

fn session(dir: &Path, cwd: &Path, id: &str) -> PathBuf {
    let key = cwd.to_str().unwrap().replace(|c: char| !c.is_ascii_alphanumeric(), "-");
    let project = dir.join("projects").join(key);
    fs::create_dir_all(&project).unwrap();
    project.join(format!("{id}.jsonl"))
}

fn dialogue(cwd: &Path, id: &str, question: &str, answer: &str) -> String {
    let prompt = json!({
        "type":"user","sessionId":id,"cwd":cwd,"uuid":"prompt","parentUuid":null,"isSidechain":false,
        "timestamp":"2026-11-27T05:16:54.415Z","message":{"role":"user","content":question}
    });
    let response = json!({
        "type":"assistant","sessionId":id,"cwd":cwd,"uuid":"reply","parentUuid":"prompt","isSidechain":false,
        "timestamp":"2026-11-27T05:17:56.000Z","message":{"role":"assistant","model":"sonnet",
        "content":[{"type":"text","text":answer}]}
    });
    format!("{prompt}\n{response}\n")
}

fn list(peer: &mut UnixStream, count: usize) -> Vec<Value> {
    let mut rows = Vec::new();
    common::wait_until("the expected terminal threads", || {
        let reply = call(peer, json!({"op":"list"}));
        rows.clone_from(reply["threads"].as_array().unwrap());
        assert!(rows.len() <= count, "{rows:?}");
        rows.len() == count
    });
    rows
}

#[test]
fn a_cut_short_file_is_reported_alone_and_appears_when_repaired() {
    let dir = TempDir::new();
    let config = dir.0.join("account");
    let book = dir.0.join("book");
    let map = dir.0.join("map");
    fs::create_dir(&book).unwrap();
    fs::create_dir(&map).unwrap();
    let good = session(&config, &book, FIRST);
    let bad = session(&config, &map, SECOND);
    let valid = dialogue(&book, FIRST, "Read this", "A private answer");
    let title = json!({"type":"custom-title","customTitle":"Book draft","sessionId":FIRST});
    fs::write(&good, format!("{valid}{title}\n")).unwrap();
    let cut = dialogue(&map, SECOND, "Check the map", "Incomplete response");
    fs::write(&bad, &cut[..cut.len() - 12]).unwrap();
    let (lever, mut peer) = configured_parent(&dir.0, json!({}));
    let rows = list(&mut peer, 1);
    let row = &rows[0];
    assert_eq!(row["title"], "Book draft");
    assert_eq!(row["cwd"], json!(book));
    assert_eq!(row["started"], 1_795_756_614);
    assert_eq!(row["updated"], 1_795_756_676);
    assert_eq!(row["turns"], 0);
    assert_no_claude_internals(row, &[FIRST, SECOND, "A private answer"]);
    common::wait_until("an unreadable session report", || {
        lever.log_text().contains("unreadable")
    });
    let log = lever.log_text();
    for private in [
        FIRST,
        SECOND,
        "Check the map",
        "Incomplete response",
        "A private answer",
    ] {
        assert!(!log.contains(private));
    }

    fs::write(&bad, cut).unwrap();
    let rows = list(&mut peer, 2);
    assert!(
        rows.iter()
            .any(|r| r["title"] == "Check the map" && r["cwd"] == json!(map))
    );
}

#[test]
fn watches_new_and_existing_project_folders_and_only_lists_terminal_roots_on_their_own_instance() {
    let dir = TempDir::new();
    let personal = dir.0.join("personal");
    let work = dir.0.join("work");
    let cwd = dir.0.join("notes");
    fs::create_dir(&cwd).unwrap();
    write_stub_account(&personal, "person@example.org");
    write_stub_account(&work, "work@example.org");
    let script = common::write_script(&dir.0, &json!({}));
    let mut other = claude_instance_json("office", "Office", &script, None, Some(&personal));
    other["env"] = json!({"CLAUDE_CONFIG_DIR":work});
    other["watch_paths"] = json!([personal]);
    let settings = write_claude_settings(
        &dir.0,
        json!([
            claude_instance_json("claude-code", "Personal", &script, None, Some(&personal)),
            other
        ]),
    );
    let first = session(&personal, &cwd, FIRST);
    let folder = first.parent().unwrap();
    let helper = dialogue(&cwd, SECOND, "Native helper", "Private work");
    fs::write(folder.join("agent-helper.jsonl"), &helper).unwrap();
    fs::write(
        folder.join(format!("{SECOND}.jsonl")),
        helper.replace("\"isSidechain\":false", "\"isSidechain\":true"),
    )
    .unwrap();
    let nested = folder.join(FIRST).join("subagents");
    fs::create_dir_all(&nested).unwrap();
    fs::write(nested.join(format!("{SECOND}.jsonl")), &helper).unwrap();
    let lever = RunningLever::start_raw(
        &dir.0,
        my_uid(),
        my_uid(),
        &[
            "--settings".into(),
            settings.display().to_string(),
            "--discovery-debounce-ms".into(),
            "30".into(),
        ],
        &[],
    );
    let mut peer = handshake(&lever.person);
    wait_for_instance_state(&mut peer, "office", "signed-in");
    let mut watcher = handshake(&lever.surface);
    assert_eq!(
        call(&mut watcher, json!({"op":"list", "watch":true}))["threads"],
        json!([])
    );
    for (root, instance, text) in [
        (&personal, "claude-code", "Personal notes"),
        (&work, "office", "Office notes"),
    ] {
        fs::write(
            session(root, &cwd, FIRST),
            dialogue(&cwd, FIRST, text, &format!("Unopened on {instance}")),
        )
        .unwrap();
        let event = read_until(&mut watcher, |v| {
            v["event"] == "thread-changes" && v["threads"][0]["title"] == text
        });
        let row = &event["threads"][0];
        assert_eq!(row["instance"], instance);
        assert_eq!(row["turns"], 0);
        assert_no_claude_internals(&event, &[FIRST, SECOND, "Native helper", "Unopened"]);
    }
    let rows = list(&mut peer, 2);
    assert_ne!(rows[0]["thread"], rows[1]["thread"]);
    for row in &rows {
        let loaded = resume(&mut peer, row["thread"].as_str().unwrap());
        let instance = row["instance"].as_str().unwrap();
        assert_eq!(loaded["turns"][0]["message"], row["title"], "{loaded}");
        assert_eq!(loaded["turns"][0]["answer"], format!("Unopened on {instance}"));
    }
    fs::write(
        session(&work, &cwd, SECOND),
        dialogue(&cwd, SECOND, "A later session", "Another answer"),
    )
    .unwrap();
    assert!(
        list(&mut peer, 3)
            .iter()
            .any(|r| r["title"] == "A later session" && r["instance"] == "office")
    );
}

#[test]
fn discovery_rejects_links_special_files_and_oversize_transcripts_without_reading_their_contents() {
    let dir = TempDir::new();
    let config = dir.0.join("account");
    let cwd = dir.0.join("work");
    fs::create_dir(&cwd).unwrap();
    let file = |n: u8| session(&config, &cwd, &format!("{n:08}-0000-4000-8000-123456789012"));
    let outside = dir.0.join("outside");
    fs::create_dir(&outside).unwrap();
    let link = file(1);
    let sid = link.file_stem().unwrap().to_str().unwrap();
    let private = outside.join(link.file_name().unwrap());
    fs::write(&private, dialogue(&cwd, sid, "Other account", "Not for this thread")).unwrap();
    std::os::unix::fs::symlink(&private, link).unwrap();
    std::os::unix::fs::symlink(outside, config.join("projects/other")).unwrap();
    rustix::fs::mkfifoat(rustix::fs::CWD, file(2), rustix::fs::Mode::RUSR).unwrap();
    fs::File::create(file(3))
        .unwrap()
        .set_len(64 * 1024 * 1024 + 1)
        .unwrap();
    let long = file(4);
    let mut record = dialogue(&cwd, long.file_stem().unwrap().to_str().unwrap(), "Long line", "Reply");
    record.push_str(&" ".repeat(8 * 1024 * 1024 + 1));
    fs::write(&long, record).unwrap();
    fs::write(file(5), dialogue(&cwd, FIRST, "Wrong session", "Not this one")).unwrap();
    fs::write(file(6), "").unwrap();
    fs::write(
        session(&config, &cwd, FIRST),
        dialogue(&cwd, FIRST, "Right session", "Reply"),
    )
    .unwrap();
    let (lever, mut peer) = configured_parent(&dir.0, json!({}));
    assert_eq!(list(&mut peer, 1)[0]["title"], "Right session");
    assert!(lever.log_text().contains("unreadable external session files: 5"));
}

#[test]
fn opening_rechecks_the_original_instance_folder_and_transcript_before_saving_any_turns() {
    let dir = TempDir::new();
    let cwd = dir.0.join("work");
    let other = dir.0.join("other");
    fs::create_dir(&cwd).unwrap();
    fs::create_dir(&other).unwrap();
    let source = session(&dir.0.join("account"), &cwd, FIRST);
    let valid = dialogue(&cwd, FIRST, "Read this", "A private answer");
    fs::write(&source, &valid).unwrap();
    let (lever, mut peer) = configured_parent(&dir.0, json!({}));
    let rows = list(&mut peer, 1);
    let thread = rows[0]["thread"].as_str().unwrap();
    for replacement in [
        format!("{valid}{{"),
        dialogue(&cwd, SECOND, "Another session", "Wrong history"),
        valid.replace("\"isSidechain\":false", "\"isSidechain\":true"),
    ] {
        fs::write(&source, replacement).unwrap();
        let refusal = resume(&mut peer, thread);
        assert_eq!(refusal["reply"], "error", "{refusal}");
        assert_no_claude_internals(&refusal, &[FIRST, SECOND, "A private answer", "Wrong history"]);
        assert_eq!(list(&mut peer, 1)[0]["turns"], 0);
    }
    let replacement = dialogue(&other, FIRST, "Another project", "Wrong history").replace("2026-11-27", "2026-11-28");
    fs::write(&source, replacement).unwrap();
    fs::write(
        session(&dir.0.join("account"), &other, SECOND),
        dialogue(&other, SECOND, "A later write", "Later"),
    )
    .unwrap();
    let rescanned = list(&mut peer, 2);
    let original = rescanned.iter().find(|r| r["thread"] == thread).unwrap();
    assert_eq!(original["title"], "Read this");
    assert_eq!(original["updated"], rows[0]["updated"]);
    assert_eq!(original["cwd"], json!(cwd));
    assert_eq!(original["turns"], 0);
    let refusal = resume(&mut peer, thread);
    assert_eq!(refusal["reply"], "error", "{refusal}");
    assert_no_claude_internals(&refusal, &[FIRST, "Another project", "Wrong history"]);
    fs::write(&source, &valid).unwrap();
    let loaded = resume(&mut peer, thread);
    assert_eq!(loaded["turns"][0]["answer"], "A private answer", "{loaded}");
    assert_eq!(loaded["model"], "sonnet");
    assert_eq!(loaded["turns"].as_array().unwrap().len(), 1);
    fs::remove_file(source).unwrap();
    drop(lever);
    let (_lever, mut peer) = configured_parent(&dir.0, json!({}));
    assert_eq!(resume(&mut peer, thread)["turns"], loaded["turns"]);
    assert!(
        live_log_entries(&dir.0.join("log"))
            .iter()
            .all(|ev| ev["event"] != "spawn" || ev["no_session_persistence"] == true)
    );
}

fn terminal(dir: &Path, cwd: &Path, id: &str, script: Value, prompts: &[&str]) {
    use std::io::{BufRead, BufReader, Write};
    use std::process::{Command, Stdio};
    let mut stub = Command::new(stub_claude_bin())
        .current_dir(cwd)
        .env("HOME", dir)
        .env("CLAUDE_CONFIG_DIR", dir.join("account"))
        .env("CLAUDE_CODE_ENTRYPOINT", "cli")
        .arg("--session-id")
        .arg(id)
        .arg("--script")
        .arg(common::write_script(dir, &script))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = stub.stdin.take().unwrap();
    let mut output = BufReader::new(stub.stdout.take().unwrap()).lines();
    for prompt in prompts {
        let message = json!({"type":"user","message":{"role":"user","content":prompt}});
        writeln!(input, "{message}").unwrap();
        let result = output
            .by_ref()
            .map(|line| serde_json::from_str::<Value>(&line.unwrap()).unwrap())
            .find(|frame| frame["type"] == "result")
            .unwrap();
        assert_eq!(result["is_error"], false);
    }
    drop(input);
    assert!(stub.wait().unwrap().success());
}

#[test]
fn a_terminal_stub_session_imports_acts_and_nested_work_then_continues_under_its_own_uuid() {
    let dir = TempDir::new();
    let cwd = dir.0.join("book");
    let config = dir.0.join("account");
    fs::create_dir(&cwd).unwrap();
    terminal(
        &dir.0,
        &cwd,
        FIRST,
        json!({"rules":[{"contains":"Inspect","steps":[
            {"step":"text","text":"Café"},
            {"step":"tool_call","tool":"Bash","id":"toolu_parent","input":{"command":"ls"},"ask":false,"output":"book.md"},
            {"step":"text","text":"One file.","stream":false},
            {"step":"subagent","task_id":"a112233","tool_use_id":"toolu_agent","description":"Read the draft",
                "prompt":"Check the ending","steps":[
                    {"step":"text","text":"Checking."},
                    {"step":"tool_call","tool":"Read","id":"toolu_child","input":{"file_path":"book.md"},"ask":false,"output":"The end."},
                    {"step":"text","text":"All done."}
                ]},
            {"step":"tool_call","tool":"Read","id":"toolu_failed","input":{"file_path":"notes"},"ask":false,"output":"No notes","is_error":true},
            {"step":"text","text":"Finished."}
        ]}]}),
        &["Inspect the book", "Any concerns?"],
    );
    let path = session(&config, &cwd, FIRST);
    let lines = live_log_entries(&path);
    assert_eq!(lines[0]["entrypoint"], "cli");
    assert_eq!(lines[0]["sessionId"], FIRST);
    assert_eq!(lines[1]["parentUuid"], lines[0]["uuid"]);
    assert!(
        path.parent()
            .unwrap()
            .join(FIRST)
            .join("subagents/agent-a112233.jsonl")
            .is_file()
    );

    let (lever, mut peer) = configured_parent(&dir.0, json!({}));
    let rows = list(&mut peer, 1);
    let thread = rows[0]["thread"].as_str().unwrap();
    assert_eq!(rows[0]["turns"], 0);
    let record = resume(&mut peer, thread);
    let turns = record["turns"].as_array().unwrap();
    assert_eq!(turns.len(), 2, "{record}");
    let first = &turns[0];
    assert_eq!(first["message"], "Inspect the book");
    assert_eq!(first["answer"], "Café\nOne file.\nFinished.");
    let acts = first["acts"].as_array().unwrap();
    assert_eq!(acts.len(), 2, "{record}");
    assert_eq!(acts[0]["title"], "ls");
    assert_eq!(acts[0]["state"], "done");
    assert_eq!(acts[0]["at"], "Café".len());
    assert_eq!(acts[0]["detail"], "book.md");
    assert_eq!(acts[1]["state"], "failed");
    assert_eq!(acts[1]["detail"], "No notes");
    let child = &first["subagents"][0];
    assert_eq!(child["title"], "Read the draft");
    assert_eq!(child["state"], "done");
    assert!(acts[0]["order"].as_u64().unwrap() < child["order"].as_u64().unwrap());
    assert!(child["order"].as_u64().unwrap() < acts[1]["order"].as_u64().unwrap());
    assert_eq!(child["at"], "Café\nOne file.".len());
    assert_eq!(
        child["messages"],
        json!([
            {"role":"prompt","text":"Check the ending"},
            {"role":"answer","text":"Checking.\nAll done."}
        ])
    );
    assert_eq!(child["acts"][0]["title"], "book.md");
    assert_eq!(child["acts"][0]["detail"], "The end.");
    assert_eq!(child["acts"][0]["at"], "Checking.".len());
    assert_eq!(turns[1]["answer"], "Stub reply (prior=1): Any concerns?");
    assert_no_claude_internals(&record, &[FIRST, "toolu_", "a112233", "Subagent completed."]);
    let (sent, n) = send_to(&mut peer, Some(thread), None, "Carry on", &cwd);
    assert_eq!(sent, thread);
    assert_eq!(n, 3);
    let events = turn_events(&mut peer, thread, n);
    assert_eq!(text_of(&events), "Stub reply (prior=2): Carry on", "{events:?}");
    let spawns: Vec<_> = live_log_entries(&dir.0.join("log"))
        .into_iter()
        .filter(|e| e["event"] == "spawn" && e["no_session_persistence"] == false)
        .collect();
    assert_eq!(spawns.len(), 1, "{spawns:?}");
    assert_eq!(spawns[0]["resumed"], true);
    assert_eq!(spawns[0]["session_id"], FIRST);
    assert_eq!(spawns[0]["cwd"], json!(cwd));
    assert_eq!(spawns[0]["claude_config_dir"], json!(config));
    assert_eq!(transcripts(&config), [path]);
    drop(lever);
    let (_lever, mut peer) = configured_parent(&dir.0, json!({}));
    let saved = resume(&mut peer, thread);
    assert_eq!(saved["turns"].as_array().unwrap().len(), 3);
    assert_eq!(saved["turns"][0], *first);
    assert_eq!(list(&mut peer, 1)[0]["thread"], thread);
}

#[test]
fn sending_to_an_unopened_session_imports_before_continuing_and_lever_sessions_stay_single() {
    let dir = TempDir::new();
    let cwd = dir.0.join("work");
    fs::create_dir(&cwd).unwrap();
    let config = dir.0.join("account");
    let (lever, mut peer) =
        configured_parent_with_args(&dir.0, json!({}), &["--discovery-debounce-ms".into(), "30".into()]);
    let (own, n) = send_to(&mut peer, None, Some("claude-code"), "Lever started this", &cwd);
    turn_events(&mut peer, &own, n);
    let own_files = transcripts(&config);
    assert_eq!(own_files.len(), 1);
    let own_file = &own_files[0];
    assert_eq!(live_log_entries(own_file)[0]["entrypoint"], "crowbar-lever");
    let own_contents = fs::read_to_string(own_file).unwrap();
    let marker = own_contents.replace(own_file.file_stem().unwrap().to_str().unwrap(), SECOND);
    fs::write(session(&config, &cwd, SECOND), marker).unwrap();
    fs::write(own_file, own_contents.replace("crowbar-lever", "cli")).unwrap();
    terminal(&dir.0, &cwd, FIRST, json!({}), &["Outside Lever"]);
    let rows = list(&mut peer, 2);
    let thread = rows.iter().find(|r| r["title"] == "Outside Lever").unwrap()["thread"]
        .as_str()
        .unwrap();
    assert_ne!(thread, own);
    let (_, n) = send_to(&mut peer, Some(thread), None, "Continue", &cwd);
    assert_eq!(n, 2);
    assert_eq!(
        text_of(&turn_events(&mut peer, thread, n)),
        "Stub reply (prior=1): Continue"
    );
    assert_eq!(resume(&mut peer, thread)["turns"][0]["message"], "Outside Lever");
    drop(lever);
    let (_lever, mut peer) = configured_parent(&dir.0, json!({}));
    let rows = list(&mut peer, 2);
    assert!(rows.iter().any(|r| r["thread"] == own && r["turns"] == 1));
    assert!(rows.iter().any(|r| r["thread"] == thread && r["turns"] == 2));
}

fn start_instance(dir: &Path, instance: Value) -> (RunningLever, UnixStream) {
    let settings = write_claude_settings(dir, json!([instance]));
    let lever = RunningLever::start_raw(
        dir,
        my_uid(),
        my_uid(),
        &[
            "--settings".into(),
            settings.display().to_string(),
            "--discovery-debounce-ms".into(),
            "30".into(),
        ],
        &[],
    );
    let mut peer = handshake(&lever.person);
    wait_for_instance_state(&mut peer, "claude-code", "signed-in");
    (lever, peer)
}

#[test]
fn discovery_and_resume_resolve_the_same_account_under_the_instances_home() {
    for (configured, explicit, expected) in [
        (None, None, ".claude"),
        (Some("~/work"), None, "work"),
        (Some("/ignored"), Some("team/one"), "team/one"),
        (None, Some("~/team/two"), "team/two"),
        (Some("/ignored"), Some(""), ".claude"),
    ] {
        let dir = TempDir::new();
        let home = dir.0.join("profile");
        let cwd = dir.0.join("work");
        let config = home.join(expected);
        fs::create_dir(&cwd).unwrap();
        write_stub_account(&config, "example@example.org");
        fs::write(
            session(&config, &cwd, FIRST),
            dialogue(&cwd, FIRST, "Right account", "History"),
        )
        .unwrap();
        let script = common::write_script(&dir.0, &json!({}));
        let mut instance = claude_instance_json("claude-code", "Claude Code", &script, None, configured.map(Path::new));
        instance["env"] = json!({"HOME":home});
        if let Some(value) = explicit {
            instance["env"]["CLAUDE_CONFIG_DIR"] = json!(value);
        }
        let (_lever, mut peer) = start_instance(&dir.0, instance);
        let rows = list(&mut peer, 1);
        let thread = rows[0]["thread"].as_str().unwrap();
        let (_, n) = send_to(&mut peer, Some(thread), None, "Follow up", &cwd);
        assert_eq!(n, 2);
        let events = turn_events(&mut peer, thread, n);
        assert_eq!(text_of(&events), "Stub reply (prior=1): Follow up", "{events:?}");
    }
}

#[test]
fn changing_an_instances_account_cannot_replace_an_unopened_sessions_title_or_history() {
    let dir = TempDir::new();
    let cwd = dir.0.join("notes");
    fs::create_dir(&cwd).unwrap();
    let original = dir.0.join("account");
    let other = dir.0.join("other");
    fs::write(
        session(&original, &cwd, FIRST),
        dialogue(&cwd, FIRST, "Original notes", "First account"),
    )
    .unwrap();
    let (lever, mut peer) = configured_parent(&dir.0, json!({}));
    let rows = list(&mut peer, 1);
    let thread = rows[0]["thread"].as_str().unwrap();
    drop(lever);

    write_stub_account(&other, "other@example.org");
    fs::write(
        session(&other, &cwd, FIRST),
        dialogue(&cwd, FIRST, "Private notes", "Different account"),
    )
    .unwrap();
    fs::write(
        session(&other, &cwd, SECOND),
        dialogue(&cwd, SECOND, "Other session", "Another reply"),
    )
    .unwrap();
    let script = common::write_script(&dir.0, &json!({}));
    let instance = claude_instance_json("claude-code", "Claude Code", &script, None, Some(&other));
    let (lever, mut peer) = start_instance(&dir.0, instance);
    let rows = list(&mut peer, 2);
    let saved = rows.iter().find(|row| row["thread"] == thread).unwrap();
    assert_eq!(saved["title"], "Original notes");
    let reply = resume(&mut peer, thread);
    assert_eq!(reply["reply"], "error", "{reply}");
    assert_no_claude_internals(&reply, &[FIRST, "Private notes", "Different account"]);
    drop(lever);

    let (_lever, mut peer) = configured_parent(&dir.0, json!({}));
    assert_eq!(resume(&mut peer, thread)["turns"][0]["answer"], "First account");
}

fn lines(rows: &[Value]) -> String {
    rows.iter().map(Value::to_string).collect::<Vec<_>>().join("\n")
}

#[test]
fn custom_commands_with_replies_start_turns_and_local_commands_do_not() {
    let dir = TempDir::new();
    let config = dir.0.join("account");
    let cwd = dir.0.join("work");
    fs::create_dir(&cwd).unwrap();
    let command = "<command-message>review</command-message>\n<command-name>/review</command-name>\n<command-args>src/main.rs</command-args>";
    let local = "<command-name>/clear</command-name><command-args></command-args>";
    for (id, mixed) in [(FIRST, true), (SECOND, false)] {
        let msg = |role: &str, content: Value| json!({"type":role,"cwd":cwd,"sessionId":id,"message":{"role":role,"content":content}});
        let mut expansion = msg("user", json!("Private expansion"));
        expansion["isMeta"] = json!(true);
        let mut rows = vec![
            msg("user", json!(command)),
            expansion.clone(),
            msg(
                "assistant",
                json!([
                    {"type":"tool_use","name":"Read","id":"toolu_review","input":{"file_path":"src/main.rs"}}
                ]),
            ),
            msg(
                "user",
                json!([{"type":"tool_result","tool_use_id":"toolu_review","content":"Source"}]),
            ),
            msg("assistant", json!("Reviewed.")),
        ];
        if mixed {
            rows.extend([
                msg("user", json!(local)),
                msg("user", json!("<local-command-stdout>Cleared</local-command-stdout>")),
                msg("user", json!("A regular question")),
                msg("assistant", json!("Answer.")),
                msg("user", json!([{"type":"text","text":"<command-name>/team:check</command-name><command-message>team:check</command-message><command-args> docs </command-args>"}])),
                expansion,
                msg("assistant", json!("Checked.")),
                msg("user", json!(local)),
            ]);
        }
        fs::write(session(&config, &cwd, id), lines(&rows)).unwrap();
    }
    let local_id = "03030303-0000-4000-8000-030303030303";
    fs::write(
        session(&config, &cwd, local_id),
        json!({"type":"user","cwd":cwd,"sessionId":local_id,"message":{"role":"user","content":local}}).to_string(),
    )
    .unwrap();
    let (_lever, mut peer) = configured_parent(&dir.0, json!({}));
    let rows = list(&mut peer, 2);
    let mut counts = Vec::new();
    for row in rows {
        assert_eq!(row["title"], "/review src/main.rs");
        let record = resume(&mut peer, row["thread"].as_str().unwrap());
        let turns = record["turns"].as_array().unwrap();
        counts.push(turns.len());
        assert_eq!(turns[0]["message"], "/review src/main.rs");
        assert_eq!(turns[0]["answer"], "Reviewed.");
        assert_eq!(turns[0]["acts"][0]["detail"], "Source");
        if turns.len() == 3 {
            assert_eq!(turns[1]["message"], "A regular question");
            assert_eq!(turns[1]["answer"], "Answer.");
            assert_eq!(turns[2]["message"], "/team:check docs");
            assert_eq!(turns[2]["answer"], "Checked.");
        }
        assert_no_claude_internals(&record, &["Private expansion", "<command-", "/clear", "Cleared"]);
    }
    counts.sort_unstable();
    assert_eq!(counts, [1, 3]);
}

#[test]
fn parallel_results_stay_with_their_call_and_only_visible_content_reaches_the_thread() {
    let dir = TempDir::new();
    let cwd = dir.0.join("sample");
    fs::create_dir(&cwd).unwrap();
    let path = session(&dir.0.join("account"), &cwd, FIRST);
    let msg = |role: &str, content: Value| json!({"type":role,"cwd":cwd,"sessionId":FIRST,"message":{"role":role,"content":content}});
    let mut meta = msg("user", json!("Hidden context"));
    meta["isMeta"] = json!(true);
    let mut side = msg("assistant", json!("Other agent"));
    side["isSidechain"] = json!(true);
    let mut parent = msg("user", json!("Helper input"));
    parent["parentToolUseId"] = json!("toolu_launcher");
    let mut compact = msg("user", json!("Summary for the model"));
    compact["isCompactSummary"] = json!(true);
    let visible = lines(&[
        meta,
        parent,
        compact,
        msg(
            "user",
            json!("<local-command-caveat>Internal command</local-command-caveat>"),
        ),
        msg(
            "user",
            json!("<command-name>/clear</command-name><command-args></command-args>"),
        ),
        msg(
            "user",
            json!([
                {"type":"text","text":"Compare these<shared-clipboard>Private clipboard</shared-clipboard>"},
                {"type":"image","source":{"type":"base64","data":"Private image"}},
                {"type":"document","source":{"type":"base64","data":"Private document"}}
            ]),
        ),
        side,
        msg(
            "assistant",
            json!([
                {"type":"thinking","thinking":"Private thought","signature":"private signature"},
                {"type":"tool_use","id":"toolu_one","name":"Read","input":{"file_path":"one"}},
                {"type":"tool_use","id":"toolu_two","name":"Read","input":{"file_path":"two"}},
                {"type":"tool_use","id":"toolu_three","name":"Bash","input":{"command":"pwd"}},
                {"type":"tool_use","id":"toolu_ask","name":"AskUserQuestion","input":{"questions":["Private question"]}}
            ]),
        ),
        msg(
            "user",
            json!([
                {"type":"tool_result","tool_use_id":"toolu_two","content":"Missing","is_error":true},
                {"type":"tool_result","tool_use_id":"toolu_one","content":[
                    {"type":"text","text":"Hello<shared-window>Private window</shared-window>"},
                    {"type":"image","source":{"data":"Hidden output"}}]},
                {"type":"tool_result","tool_use_id":"unknown","content":"Unrelated output"}
            ]),
        ),
        msg("assistant", json!("Only one file.")),
        json!({"type":"summary","summary":"An old summary"}),
        json!({"type":"ai-title","aiTitle":"Compare two documents","sessionId":FIRST}),
    ]);
    fs::write(path, visible).unwrap();
    let (_lever, mut peer) = configured_parent(&dir.0, json!({}));
    let rows = list(&mut peer, 1);
    assert_eq!(rows[0]["title"], "Compare two documents");
    let saved = resume(&mut peer, rows[0]["thread"].as_str().unwrap());
    assert_eq!(saved["turns"].as_array().unwrap().len(), 1, "{saved}");
    let turn = &saved["turns"][0];
    assert_eq!(turn["message"], "Compare these\n[Image]\n[Document]");
    assert_eq!(turn["answer"], "Only one file.");
    let acts = turn["acts"].as_array().unwrap();
    assert_eq!(acts.len(), 3, "{saved}");
    assert_eq!(acts[0]["detail"], "Hello");
    assert_eq!(acts[0]["state"], "done");
    assert_eq!(acts[1]["detail"], "Missing");
    assert_eq!(acts[1]["state"], "failed");
    assert_eq!(acts[2]["state"], "failed");
    assert_no_claude_internals(
        &saved,
        &[
            FIRST,
            "toolu_",
            "Private",
            "private signature",
            "Hidden",
            "Unrelated",
            "Other agent",
            "Helper input",
        ],
    );
}

#[test]
fn broken_and_unrelated_helpers_cannot_replace_a_siblings_history() {
    let dir = TempDir::new();
    let cwd = dir.0.join("work");
    fs::create_dir(&cwd).unwrap();
    let path = session(&dir.0.join("account"), &cwd, FIRST);
    let helpers = path.parent().unwrap().join(FIRST).join("subagents");
    fs::create_dir_all(&helpers).unwrap();
    let mut records =
        vec![json!({"type":"user","sessionId":FIRST,"cwd":cwd,"message":{"role":"user","content":"Ask four helpers"}})];
    for id in ["oversized", "right", "broken", "other"] {
        records.push(json!({"type":"assistant","sessionId":FIRST,"message":{"role":"assistant","content":[
            {"type":"tool_use","id":format!("toolu_{id}"),"name":"Task","input":{"description":id,"prompt":format!("Ask {id}")}}
        ]}}));
        let mut message = json!({"type":"user","sessionId":FIRST,"message":{"role":"user","content":[
            {"type":"tool_result","tool_use_id":format!("toolu_{id}"),"content":[
                {"type":"text","text":format!("Fallback for {id}")},
                {"type":"text","text":format!("agentId: agent_{id} (for resuming this agent)")}
            ]}
        ]}});
        if id == "right" {
            fs::write(
                helpers.join("agent-agent_right.meta.json"),
                r#"{"toolUseId":"toolu_right"}"#,
            )
            .unwrap();
        } else {
            message["toolUseResult"] = json!({"agentId":format!("agent_{id}"),"content":[
                {"type":"text","text":format!("Fallback for {id}")}
            ]});
        }
        records.push(message);
        let mut child = json!({"type":"assistant","sessionId":FIRST,"isSidechain":true,"agentId":format!("agent_{id}"),
            "message":{"role":"assistant","content":format!("Nested answer for {id}")}});
        if id == "other" {
            child["sessionId"] = json!(SECOND);
        }
        if id == "oversized" {
            child["message"]["content"] = json!([
                {"type":"text","text":"Oversized child"},
                {"type":"tool_use","id":"x".repeat(1024 * 1024),"name":"Read","input":{"file_path":"book"}}
            ]);
        }
        let tail = if id == "broken" { "\n{" } else { "" };
        fs::write(
            helpers.join(format!("agent-agent_{id}.jsonl")),
            format!("{child}{tail}"),
        )
        .unwrap();
    }
    fs::write(
        helpers.join("agent-orphan.meta.json"),
        r#"{"toolUseId":"toolu_right","parentAgentId":"agent_right"}"#,
    )
    .unwrap();
    fs::write(
        helpers.join("agent-orphan.jsonl"),
        dialogue(&cwd, FIRST, "Other task", "Orphan"),
    )
    .unwrap();
    fs::write(&path, lines(&records)).unwrap();
    let (_lever, mut peer) = configured_parent(&dir.0, json!({}));
    let rows = list(&mut peer, 1);
    let saved = resume(&mut peer, rows[0]["thread"].as_str().unwrap());
    let parent = &saved["turns"][0];
    assert_eq!(parent["answer"], "");
    let children = parent["subagents"].as_array().unwrap();
    assert_eq!(children.len(), 4, "{saved}");
    for (i, expected) in [
        "Fallback for oversized",
        "Nested answer for right",
        "Fallback for broken",
        "Fallback for other",
    ]
    .iter()
    .enumerate()
    {
        assert_eq!(&children[i]["messages"][1]["text"], expected);
    }
    assert_no_claude_internals(&saved, &[FIRST, SECOND, "Orphan", "agent_", "agentId:", "toolu_"]);
}

#[test]
fn an_unreadable_copy_cannot_block_a_valid_session_and_two_project_histories_never_mix() {
    let dir = TempDir::new();
    let cfg = dir.0.join("account");
    let left = dir.0.join("left");
    let right = dir.0.join("right");
    for cwd in [&left, &right] {
        fs::create_dir(cwd).unwrap();
        fs::write(
            session(&cfg, cwd, SECOND),
            dialogue(cwd, SECOND, "Both projects", "Ambiguous"),
        )
        .unwrap();
    }
    fs::write(
        session(&cfg, &left, FIRST),
        dialogue(&left, FIRST, "Left", "One account"),
    )
    .unwrap();
    fs::write(session(&cfg, &right, FIRST), "{").unwrap();
    let (lever, mut peer) = configured_parent(&dir.0, json!({}));
    let rows = list(&mut peer, 1);
    assert_eq!(rows[0]["title"], "Left");
    assert!(lever.log_text().contains("unreadable"));
    let loaded = resume(&mut peer, rows[0]["thread"].as_str().unwrap());
    assert_eq!(loaded["turns"][0]["answer"], "One account", "{loaded}");
    assert_no_claude_internals(&loaded, &["Ambiguous"]);
}

#[test]
fn a_result_for_parallel_helpers_needs_an_unambiguous_link_to_each_child_file() {
    let dir = TempDir::new();
    let cwd = dir.0.join("work");
    fs::create_dir(&cwd).unwrap();
    let path = session(&dir.0.join("account"), &cwd, FIRST);
    let helpers = path.parent().unwrap().join(FIRST).join("subagents");
    fs::create_dir_all(&helpers).unwrap();
    for (agent, call, name) in [
        ("a100", "toolu_left", "alice"),
        ("a200", "toolu_right", "bob"),
        ("a300", "toolu_right", "carol"),
        ("a400", "toolu_east", "dana"),
    ] {
        fs::write(
            helpers.join(format!("agent-{agent}.meta.json")),
            json!({"toolUseId":call}).to_string(),
        )
        .unwrap();
        fs::write(
            helpers.join(format!("agent-{agent}.jsonl")),
            json!({
                "type":"assistant","sessionId":FIRST,"agentId":agent,"isSidechain":true,
                "message":{"role":"assistant","content":format!("Answer from {name}")}
            })
            .to_string(),
        )
        .unwrap();
    }
    fs::write(&path, lines(&[
        json!({"type":"user","sessionId":FIRST,"cwd":cwd,"message":{"role":"user","content":"Separate tasks"}}),
        json!({"type":"assistant","sessionId":FIRST,"message":{"role":"assistant","content":[
            {"type":"tool_use","id":"toolu_left","name":"Agent","input":{"description":"Left","prompt":"Go left"}},
            {"type":"tool_use","id":"toolu_right","name":"Agent","input":{"description":"Right","prompt":"Go right"}},
            {"type":"tool_use","id":"toolu_up","name":"Agent","input":{"description":"Up","prompt":"Go up"}},
            {"type":"tool_use","id":"toolu_down","name":"Agent","input":{"description":"Down","prompt":"Go down"}},
            {"type":"tool_use","id":"toolu_east","name":"Agent","input":{"description":"East","prompt":"Go east"}},
            {"type":"tool_use","id":"toolu_west","name":"Agent","input":{"description":"West","prompt":"Go west"}}
        ]}}),
        json!({"type":"user","sessionId":FIRST,"toolUseResult":{"agentId":"a100","toolUseId":"toolu_left","content":"Left only"},
            "message":{"role":"user","content":[
                {"type":"tool_result","tool_use_id":"toolu_right","content":"Result for right"},
                {"type":"tool_result","tool_use_id":"toolu_left","content":"Result for left"}
            ]}}),
        json!({"type":"user","sessionId":FIRST,"toolUseResult":{"agentId":"a100","content":"Unlinked result"},
            "message":{"role":"user","content":[
                {"type":"tool_result","tool_use_id":"toolu_up","content":"Result for up"},
                {"type":"tool_result","tool_use_id":"toolu_down","content":"Result for down"}
            ]}}),
        json!({"type":"user","sessionId":FIRST,"toolUseResult":{"agentId":"a400","toolUseId":"toolu_west","content":"West only"},
            "message":{"role":"user","content":[
                {"type":"tool_result","tool_use_id":"toolu_east","content":"Result for east a400"},
                {"type":"tool_result","tool_use_id":"toolu_west","content":"Result for west"}
            ]}})
    ])).unwrap();
    let (_lever, mut peer) = configured_parent(&dir.0, json!({}));
    let rows = list(&mut peer, 1);
    let record = resume(&mut peer, rows[0]["thread"].as_str().unwrap());
    let helpers = &record["turns"][0]["subagents"];
    assert_eq!(helpers[0]["messages"][1]["text"], "Answer from alice");
    assert_eq!(helpers[1]["messages"][1]["text"], "Result for right");
    assert_eq!(helpers[2]["messages"][1]["text"], "Result for up");
    assert_eq!(helpers[3]["messages"][1]["text"], "Result for down");
    assert_eq!(helpers[4]["messages"][1]["text"], "Result for east [redacted]");
    assert_eq!(helpers[5]["messages"][1]["text"], "West only");
    assert_no_claude_internals(&record, &["Answer from dana"]);
}

#[test]
fn changing_accounts_after_import_cannot_resume_the_same_session_id_in_another_store() {
    let dir = TempDir::new();
    let cwd = dir.0.join("work");
    fs::create_dir(&cwd).unwrap();
    let original = dir.0.join("account");
    let other = dir.0.join("other");
    fs::write(
        session(&original, &cwd, FIRST),
        dialogue(&cwd, FIRST, "Original", "First answer"),
    )
    .unwrap();
    let (lever, mut peer) = configured_parent(&dir.0, json!({}));
    let rows = list(&mut peer, 1);
    let thread = rows[0]["thread"].as_str().unwrap();
    assert_eq!(resume(&mut peer, thread)["turns"][0]["answer"], "First answer");
    drop(lever);

    write_stub_account(&other, "other@example.org");
    let target = session(&other, &cwd, FIRST);
    let contents = dialogue(&cwd, FIRST, "Other", "Other answer");
    fs::write(&target, &contents).unwrap();
    let script = common::write_script(&dir.0, &json!({}));
    let log = dir.0.join("other-spawns");
    let instance = claude_instance_json("claude-code", "Claude Code", &script, Some(&log), Some(&other));
    let (_lever, mut peer) = start_instance(&dir.0, instance);
    let (_, turn) = send_to(&mut peer, Some(thread), None, "Continue here", &cwd);
    let events = turn_events(&mut peer, thread, turn);
    assert_eq!(events.last().unwrap()["event"], "failed", "{events:?}");
    assert!(
        events
            .iter()
            .any(|event| event.to_string().contains("original Claude Code account folder"))
    );
    assert_eq!(fs::read_to_string(target).unwrap(), contents);
    assert!(
        live_log_entries(&log)
            .iter()
            .all(|e| e["event"] != "spawn" || e["no_session_persistence"] == true)
    );
}

#[test]
fn replay_keeps_literal_prefixes_and_activity_offsets_while_hiding_split_shares() {
    let dir = TempDir::new();
    let cwd = dir.0.join("work");
    fs::create_dir(&cwd).unwrap();
    let path = session(&dir.0.join("account"), &cwd, FIRST);
    let msg = |role: &str, content: Value| json!({"type":role,"cwd":cwd,"sessionId":FIRST,"message":{"role":role,"content":content}});
    fs::write(path, lines(&[
        msg("user", json!([
            {"type":"text","text":"Compare a <"},
            {"type":"text","text":"b<sha"},
            {"type":"text","text":"red-selection>Private selection</sha"},
            {"type":"text","text":"red-selection>"},
            {"type":"image"},
            {"type":"text","text":"Keep <share"}
        ])),
        msg("assistant", json!([
            {"type":"text","text":"Check é <"},
            {"type":"tool_use","name":"Bash","id":"toolu_check","input":{"command":"check"}},
            {"type":"text","text":"b <shar"},
            {"type":"tool_use","name":"Task","id":"toolu_check_task","input":{"description":"Check","prompt":"Inspect"}}
        ])),
        msg("assistant", json!([
            {"type":"text","text":"e"},
            {"type":"text","text":"d-window>Private window</shared-"},
            {"type":"text","text":"window>Finish <shar"}
        ])),
        msg("user", json!([
            {"type":"tool_result","tool_use_id":"toolu_check","content":[
                {"type":"text","text":"Done<shared-"},
                {"type":"text","text":"clipboard>Private result</shared-clipboard>"}
            ]},
            {"type":"tool_result","tool_use_id":"toolu_check_task","content":"Done\n\nagentId: linked"}
        ])),
        msg("user",json!("Next")),
        msg("assistant",json!("Open<shared-tree>Private tree")),
        msg("assistant",json!("Private tail")),
        msg("user",json!("End")),
        msg("assistant",json!("Visible"))
    ])).unwrap();
    let (_lever, mut peer) = configured_parent(&dir.0, json!({}));
    let rows = list(&mut peer, 1);
    let saved = resume(&mut peer, rows[0]["thread"].as_str().unwrap());
    let turn = &saved["turns"][0];
    assert_eq!(turn["message"], "Compare a <\nb\n[Image]\nKeep <share");
    assert_eq!(turn["answer"], "Check é <\nb \nFinish <shar");
    assert_eq!(turn["acts"][0]["at"], "Check é <".len());
    assert_eq!(turn["subagents"][0]["at"], "Check é <\nb ".len());
    assert_eq!(turn["acts"][0]["detail"], "Done");
    assert_eq!(turn["subagents"][0]["messages"][1]["text"], "Done");
    assert_eq!(saved["turns"][1]["answer"], "Open");
    assert_eq!(saved["turns"][2]["answer"], "Visible");
    assert_no_claude_internals(&saved, &["Private", "agentId:", "toolu_", "<shared-"]);
}

#[test]
fn replay_redacts_helper_and_launcher_ids_in_nested_text_and_acts() {
    let dir = TempDir::new();
    let cwd = dir.0.join("work");
    fs::create_dir(&cwd).unwrap();
    let path = session(&dir.0.join("account"), &cwd, FIRST);
    let helpers = path.parent().unwrap().join(FIRST).join("subagents");
    fs::create_dir_all(&helpers).unwrap();
    let msg = |role: &str, content: Value| json!({"type":role,"cwd":cwd,"sessionId":FIRST,"message":{"role":role,"content":content}});
    let child = |role: &str, content: Value| {
        let mut row = msg(role, content);
        row["isSidechain"] = json!(true);
        row["agentId"] = json!("agent42");
        row
    };
    fs::write(&path, lines(&[
        msg("user", json!("Review")),
        msg("assistant", json!([
            {"type":"text","text":"Révision toolu_launch"},
            {"type":"tool_use","name":"Agent","id":"toolu_launch","input":{"description":"Review","prompt":"Inspect"}}
        ])),
        msg("user", json!([{"type":"tool_result","tool_use_id":"toolu_launch","content":"agent42 toolu_launch"}])),
        msg("assistant", json!([
            {"type":"text","text":"From agent42, agent43 and toolu_launch."},
            {"type":"tool_use","id":"toolu_parent","name":"Read","input":{"file_path":"notes"}},
            {"type":"text","text":"Done with agent42, toolu_parent."}
        ])),
        msg("user", json!("Repeat")),
        msg("assistant", json!([
            {"type":"tool_use","name":"Agent","id":"toolu_later","input":{"description":"Check","prompt":"Inspect"}},
            {"type":"text","text":"See agent42 and toolu_launch again."}
        ])),
        json!({"type":"user","sessionId":FIRST,"toolUseResult":{"agentId":"agent43"},
            "message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"toolu_later","content":"Checked."}]}})
    ])).unwrap();
    fs::write(
        helpers.join("agent-agent42.meta.json"),
        r#"{"toolUseId":"toolu_launch"}"#,
    )
    .unwrap();
    let raw = "Inspect agent42, toolu_launch and toolu_child";
    fs::write(
        helpers.join("agent-agent42.jsonl"),
        lines(&[
            child(
                "assistant",
                json!([
                    {"type":"text","text":raw},
                    {"type":"tool_use","id":"toolu_child","name":"Bash","input":{"command":raw}}
                ]),
            ),
            child(
                "user",
                json!([{"type":"tool_result","tool_use_id":"toolu_child","content":raw}]),
            ),
        ]),
    )
    .unwrap();
    let (_lever, mut peer) = configured_parent(&dir.0, json!({}));
    let rows = list(&mut peer, 1);
    let saved = resume(&mut peer, rows[0]["thread"].as_str().unwrap());
    let helper = &saved["turns"][0]["subagents"][0];
    let visible = "Inspect [redacted], [redacted] and [redacted]";
    assert_eq!(helper["messages"][1]["text"], visible);
    assert_eq!(helper["acts"][0]["title"], visible);
    assert_eq!(helper["acts"][0]["detail"], visible);
    assert_eq!(helper["acts"][0]["at"], visible.len());
    let before_helper = "Révision [redacted]";
    let before_read = format!("{before_helper}\nFrom [redacted], [redacted] and [redacted].");
    assert_eq!(helper["at"], before_helper.len());
    assert_eq!(saved["turns"][0]["acts"][0]["at"], before_read.len());
    assert_eq!(
        saved["turns"][0]["answer"],
        format!("{before_read}\nDone with [redacted], [redacted].")
    );
    assert_eq!(saved["turns"][1]["answer"], "See [redacted] and [redacted] again.");
    assert_no_claude_internals(&saved, &["agent42", "agent43", "toolu_"]);
}

#[test]
fn even_empty_helper_files_count_toward_the_read_limit() {
    use crowbar_fs::inotify::Inotify;

    let dir = TempDir::new();
    let cwd = dir.0.join("work");
    fs::create_dir(&cwd).unwrap();
    let path = session(&dir.0.join("account"), &cwd, FIRST);
    let helpers = path.parent().unwrap().join(FIRST).join("subagents");
    fs::create_dir_all(&helpers).unwrap();
    let records = [
        json!({"type":"user","sessionId":FIRST,"cwd":cwd,"message":{"role":"user","content":"Review"}}),
        json!({"type":"assistant","sessionId":FIRST,"message":{"role":"assistant","content":[
            {"type":"tool_use","name":"Agent","id":"toolu_check","input":{"description":"Review","prompt":"Check"}}
        ]}}),
        json!({"type":"user","sessionId":FIRST,"toolUseResult":{"agentId":"agent42"},"message":{"role":"user","content":[
            {"type":"tool_result","tool_use_id":"toolu_check","content":"Parent result"}
        ]}}),
    ];
    fs::write(path, lines(&records)).unwrap();
    for n in 0..1050 {
        fs::write(helpers.join(format!("agent-{n}.meta.json")), "").unwrap();
    }
    fs::write(
        helpers.join("agent-agent42.jsonl"),
        json!({
            "type":"assistant","sessionId":FIRST,"agentId":"agent42","isSidechain":true,
            "message":{"role":"assistant","content":"Unverified answer"}
        })
        .to_string(),
    )
    .unwrap();
    let reads = Inotify::new().unwrap();
    reads.add_watch(&helpers, libc::IN_OPEN).unwrap();
    let (_lever, mut peer) = configured_parent(&dir.0, json!({}));
    let rows = list(&mut peer, 1);
    let saved = resume(&mut peer, rows[0]["thread"].as_str().unwrap());
    let opens = reads
        .read(256 * 1024)
        .events
        .into_iter()
        .filter(|event| event.mask & libc::IN_ISDIR == 0)
        .count();
    assert_eq!(opens, 0, "an oversized directory cannot establish unambiguous links");
    assert_eq!(
        saved["turns"][0]["subagents"][0]["messages"][1]["text"],
        "Parent result"
    );
}

#[test]
fn an_explicit_relocation_updates_an_unopened_thread_and_resumes_in_its_new_folder() {
    let dir = TempDir::new();
    let original = dir.0.join("original");
    let moved = dir.0.join("moved");
    let other = dir.0.join("other");
    for folder in [&original, &moved, &other] {
        fs::create_dir(folder).unwrap();
    }
    let config = dir.0.join("account");
    let source = session(&config, &original, FIRST);
    let contents = dialogue(&original, FIRST, "Read the draft", "Draft read");
    let (_lever, mut peer) =
        configured_parent_with_args(&dir.0, json!({}), &["--discovery-debounce-ms".into(), "30".into()]);
    let from = call(&mut peer, json!({"op":"open-project","path":original}))["project"].clone();
    let to = call(&mut peer, json!({"op":"open-project","path":moved}))["project"].clone();
    assert!(from.is_string() && to.is_string() && from != to);
    fs::write(&source, &contents).unwrap();
    let rows = list(&mut peer, 1);
    let thread = rows[0]["thread"].as_str().unwrap();
    common::wait_until("the original automatic project match", || {
        list(&mut peer, 1)[0]["project"] == from
    });
    let marker = json!({"type":"relocated","sessionId":FIRST,"relocatedCwd":moved});
    let title = json!({"type":"custom-title","sessionId":FIRST,"customTitle":"Moved draft"});
    fs::write(&source, format!("{contents}{marker}\n{title}\n")).unwrap();
    fs::write(
        session(&config, &other, SECOND),
        dialogue(&other, SECOND, "A later write", "Later"),
    )
    .unwrap();
    let rows = list(&mut peer, 2);
    let pending = rows.iter().find(|row| row["thread"] == thread).unwrap();
    assert_eq!(pending["cwd"], json!(moved));
    assert_eq!(pending["title"], "Moved draft");
    assert_eq!(pending["turns"], 0);
    common::wait_until("the new automatic project match", || {
        list(&mut peer, 2)
            .iter()
            .any(|row| row["thread"] == thread && row["project"] == to)
    });

    let target = session(&config, &moved, FIRST);
    fs::rename(&source, &target).unwrap();
    let loaded = resume(&mut peer, thread);
    assert_eq!(loaded["turns"][0]["answer"], "Draft read");
    let (_, turn) = send_to(&mut peer, Some(thread), None, "Keep reading", &moved);
    let events = turn_events(&mut peer, thread, turn);
    assert_eq!(text_of(&events), "Stub reply (prior=1): Keep reading");
    let log = live_log_entries(&dir.0.join("log"));
    let launch = log
        .iter()
        .find(|e| e["event"] == "spawn" && e["no_session_persistence"] == false)
        .unwrap();
    assert_eq!(launch["cwd"], json!(moved));
    assert_eq!(launch["session_id"], FIRST);
}

#[test]
fn native_controls_import_keeps_workflow_readers_and_ignores_unrelated_transcripts() {
    let dir = TempDir::new();
    let cwd = dir.0.join("books");
    fs::create_dir(&cwd).unwrap();
    let path = session(&dir.0.join("account"), &cwd, FIRST);
    let folder = path.with_extension("").join("subagents/workflows/wf_01234567-abc");
    fs::create_dir_all(&folder).unwrap();
    let red = "a1000000000000001";
    let blue = "a2000000000000002";
    let message = |role: &str, content: Value| json!({"type":role,"cwd":cwd,"sessionId":FIRST,"message":{"role":role,"content":content}});
    let mut result = message(
        "user",
        json!([{"type":"tool_result","tool_use_id":"toolu_workflow","content":"Workflow running"}]),
    );
    result["toolUseResult"] = json!({"taskId":"w10000000","status":"async_launched","taskType":"local_workflow","workflowName":"Survey","runId":"wf_01234567-abc","transcriptDir":dir.0.join("unrelated")});
    fs::write(&path,lines(&[
        message("user",json!("Review the books.")),
        message("assistant",json!([{"type":"tool_use","id":"toolu_workflow","name":"Workflow","input":{"script":"export const meta = {}"}}])),
        result,
        message("assistant",json!([{"type":"text","text":"One reader finished."}])),
    ])).unwrap();
    fs::write(
        folder.join("journal.jsonl"),
        lines(&[
            json!({"type":"started","label":"Check red","agentId":red}),
            json!({"type":"started","label":"Check blue","agentId":blue}),
            json!({"type":"started","label":"Wrong session","agentId":"a3000000000000003","sessionId":SECOND}),
            json!({"type":"started","label":"Wrong path","agentId":"../hidden"}),
            json!({"type":"failed","agentId":red}),
            json!({"type":"result","agentId":blue,"result":"Found blue.","sessionId":FIRST}),
        ]),
    )
    .unwrap();
    fs::write(
        folder.join(format!("agent-{red}.meta.json")),
        r#"{"stoppedByUser":true}"#,
    )
    .unwrap();
    let child = |role: &str, content: Value| {
        let mut row = message(role, content);
        row["isSidechain"] = json!(true);
        row["agentId"] = json!(blue);
        row
    };
    let mut foreign = child("user", json!("Foreign session"));
    foreign["sessionId"] = json!(SECOND);
    fs::write(folder.join(format!("agent-{blue}.jsonl")),lines(&[
        foreign, child("user",json!("Read blue.")),
        child("assistant",json!([{"type":"text","text":"Checking."},{"type":"tool_use","id":"toolu_read","name":"Read","input":{"file_path":"chapter"}}])),
        child("user",json!([{"type":"tool_result","tool_use_id":"toolu_read","content":"pages"}])),
        child("assistant",json!([{"type":"text","text":"Found blue."}])),
    ])).unwrap();
    let (lever, mut peer) = configured_parent(&dir.0, json!({}));
    let rows = list(&mut peer, 1);
    let thread = rows[0]["thread"].as_str().unwrap();
    let saved = resume(&mut peer, thread);
    let helpers = saved["turns"][0]["subagents"].as_array().unwrap();
    assert_eq!(helpers.len(), 3, "{helpers:?}");
    assert_eq!(helpers[0]["title"], "Survey");
    assert_eq!(helpers[1]["state"], "stopped");
    assert_eq!(helpers[2]["state"], "done");
    for row in &helpers[1..] {
        assert_eq!(row["parent"], helpers[0]["subagent"]);
        assert!(row.get("controls").is_none());
    }
    assert_eq!(helpers[2]["messages"][0]["text"], "Read blue.");
    assert_eq!(helpers[2]["acts"][0]["state"], "done");
    assert_eq!(helpers[2]["acts"][0]["at"], "Checking.".len());
    assert_eq!(helpers[2].to_string().matches("Found blue.").count(), 1);
    let cli = crate::codex::terminal(&dir.0, &lever);
    let (ok, shown) = cli(&["subagent", thread, helpers[2]["subagent"].as_str().unwrap()], "");
    assert!(ok, "{shown}");
    let before = shown.find("Checking.").unwrap();
    let read = shown.find("[act]").unwrap();
    let after = shown.find("Found blue.").unwrap();
    assert!(before < read && read < after, "{shown}");
    assert_no_claude_internals(
        &saved,
        &[
            red,
            blue,
            "Foreign session",
            "export const meta",
            "wf_01234567-abc",
            "Wrong path",
            "Wrong session",
        ],
    );
}

#[test]
fn native_controls_import_uses_a_shared_journal_once_and_only_for_an_explicit_resume() {
    for resumed in [true, false] {
        let dir = TempDir::new();
        let cwd = dir.0.join("books");
        fs::create_dir(&cwd).unwrap();
        let path = session(&dir.0.join("account"), &cwd, FIRST);
        let run = "wf_01234567-abc";
        let folder = path.with_extension("").join("subagents/workflows").join(run);
        fs::create_dir_all(&folder).unwrap();
        let message = |role: &str, content: Value| json!({"type":role,"cwd":cwd,"sessionId":FIRST,"message":{"role":role,"content":content}});
        let mut session = vec![message("user", json!("Check both books."))];
        for name in ["Survey", "Index"] {
            let id = format!("toolu_{name}");
            let mut input = json!({"script":"return 1"});
            if resumed && name == "Index" {
                input["resumeFromRunId"] = json!(run);
            }
            session.push(message(
                "assistant",
                json!([{"type":"tool_use","name":"Workflow","id":id,"input":input}]),
            ));
            let mut result = message(
                "user",
                json!([{"type":"tool_result","tool_use_id":id,"content":"Started"}]),
            );
            result["toolUseResult"] = json!({"taskId":format!("w_{name}"),"status":"async_launched","taskType":"local_workflow","workflowName":name,"runId":run});
            session.push(result);
        }
        session.push(message("assistant", json!("Finished.")));
        fs::write(&path, lines(&session)).unwrap();
        let reader = "a1000000000000001";
        fs::write(
            folder.join("journal.jsonl"),
            lines(&[
                json!({"type":"started","agentId":reader,"label":"Check red"}),
                json!({"type":"started","agentId":reader,"label":"Check red"}),
                json!({"type":"result","agentId":reader,"result":"Checked red."}),
            ]),
        )
        .unwrap();
        let (_lever, mut peer) = configured_parent(&dir.0, json!({}));
        let listed = list(&mut peer, 1);
        let saved = resume(&mut peer, listed[0]["thread"].as_str().unwrap());
        let rows = saved["turns"][0]["subagents"].as_array().unwrap();
        assert_eq!(rows.len(), if resumed { 3 } else { 2 }, "{rows:?}");
        if resumed {
            assert_eq!(rows[2]["parent"], rows[1]["subagent"]);
            assert_eq!(rows[2]["messages"][0]["text"], "Checked red.");
        }
    }
}

#[test]
fn native_controls_an_oversized_reader_id_set_keeps_the_session_and_smaller_readers() {
    use std::io::Write;
    let dir = TempDir::new();
    let cwd = dir.0.join("books");
    fs::create_dir(&cwd).unwrap();
    let path = session(&dir.0.join("account"), &cwd, FIRST);
    let folder = path.with_extension("").join("subagents/workflows/wf_01234567-abc");
    fs::create_dir_all(&folder).unwrap();
    let message = |role: &str, content: Value| json!({"type":role,"cwd":cwd,"sessionId":FIRST,"message":{"role":role,"content":content}});
    let mut result = message(
        "user",
        json!([{"type":"tool_result","tool_use_id":"find","content":"Workflow running"}]),
    );
    result["toolUseResult"] = json!({"taskId":"w10000000","status":"async_launched","taskType":"local_workflow","workflowName":"Survey","runId":"wf_01234567-abc"});
    fs::write(
        &path,
        lines(&[
            message("user", json!("Review the books.")),
            message(
                "assistant",
                json!([{"type":"tool_use","id":"find","name":"Workflow","input":{"script":"return 1"}}]),
            ),
            result,
            message("assistant", json!([{"type":"text","text":"Both readers finished."}])),
        ]),
    )
    .unwrap();
    let large = "a1000000000000001";
    let small = "a2000000000000002";
    fs::write(
        folder.join("journal.jsonl"),
        lines(&[
            json!({"type":"started","label":"Large volume","agentId":large}),
            json!({"type":"result","agentId":large,"result":"Long answer."}),
            json!({"type":"started","label":"Short volume","agentId":small}),
            json!({"type":"result","agentId":small,"result":"Short answer."}),
        ]),
    )
    .unwrap();
    let mut out = std::io::BufWriter::new(fs::File::create(folder.join(format!("agent-{large}.jsonl"))).unwrap());
    for n in 0..4200 {
        let id = format!("toolu_{n:0245}");
        for (role, block) in [
            (
                "assistant",
                json!({"type":"tool_use","name":"Read","id":id,"input":{"file_path":"chapter"}}),
            ),
            ("user", json!({"type":"tool_result","tool_use_id":id,"content":"Page."})),
        ] {
            writeln!(out,"{}",json!({"sessionId":FIRST,"agentId":large,"isSidechain":true,"type":role,"message":{"role":role,"content":[block]}})).unwrap();
        }
    }
    out.flush().unwrap();
    let (_lever, mut peer) = configured_parent(&dir.0, json!({}));
    let rows = list(&mut peer, 1);
    let saved = resume(&mut peer, rows[0]["thread"].as_str().unwrap());
    assert_eq!(saved["reply"], "resumed", "{saved}");
    let helpers = &saved["turns"][0]["subagents"];
    assert_eq!(helpers[0]["title"], "Survey");
    assert_eq!(helpers[1]["title"], "Large volume");
    assert_eq!(helpers[1]["state"], "done");
    assert!(helpers[1]["acts"].as_array().unwrap().is_empty());
    assert_eq!(helpers[2]["messages"][0]["text"], "Short answer.");
}
