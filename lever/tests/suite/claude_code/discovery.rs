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
    watcher.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    assert_eq!(
        call(&mut watcher, json!({"op":"list", "watch":true}))["threads"],
        json!([])
    );
    for (root, instance, text) in [
        (&personal, "claude-code", "Personal notes"),
        (&work, "office", "Office notes"),
    ] {
        fs::write(session(root, &cwd, FIRST), dialogue(&cwd, FIRST, text, "Unopened")).unwrap();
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
