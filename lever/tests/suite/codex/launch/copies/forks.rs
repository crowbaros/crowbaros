use super::*;

fn fork(peer: &mut UnixStream, thread: &str, key: &str) -> String {
    let saved = call(peer, json!({"op":"fork-thread","thread":thread,"key":key}));
    assert_eq!(saved["reply"], "forked", "{saved}");
    saved["thread"].as_str().unwrap().to_owned()
}

fn choose(thread: &str, copy: &Value, original: bool) -> Value {
    json!({"op":"choose-fork-copy","thread":thread,"project":copy["project"],"copy":copy["id"],"original":original})
}

fn existing(copy: &Value) -> Value {
    request(json!({"project":copy["project"],"workspace":{"type":"existing_copy","id":copy["id"]}}))
}

#[test]
fn upgrading_a_fork_receipt_keeps_its_history_without_displacing_a_copy_owner_or_replaying_setup() {
    let dir = TempDir::new();
    let root = dir.0.join("Book");
    fs::create_dir(&root).unwrap();
    let mut lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    let project = open(&mut peer, &root);
    let source = send_in_mode(&mut peer, &root, "read-only", "First draft");
    let child = fork(&mut peer, &source, "revise");
    let copy = prepared(&mut peer, &project);
    let receipt = call(&mut peer, existing(&copy));
    let owner = receipt["thread_id"].as_str().unwrap();
    lever.kill_and_wait();
    let db = rusqlite::Connection::open(lever.state.join("lever.sqlite")).unwrap();
    db.execute_batch(
        "ALTER TABLE thread_forks DROP COLUMN folder_identity;
         ALTER TABLE thread_forks DROP COLUMN folder_fingerprint;
         ALTER TABLE thread_forks ADD COLUMN copy_id TEXT;
         UPDATE thread_forks SET copy_id=(SELECT id FROM project_copies);
         UPDATE project_copies SET setup=NULL;
         UPDATE threads SET cwd=(SELECT json_extract(details,'$.working.path') FROM project_copies)
            WHERE id IN (SELECT thread_id FROM thread_forks);
         UPDATE meta SET value='38' WHERE key='schema_version';",
    )
    .unwrap();
    for _ in 0..2 {
        let mut restarted = start(&dir.0);
        let mut peer = handshake(&restarted.person);
        assert_eq!(fork(&mut peer, &source, "revise"), child);
        let saved = resume(&mut peer, &child);
        assert_eq!(saved["turns"][0]["message"], "First draft");
        assert!(saved["fork"].get("copy").is_none() && saved.get("copy_id").is_none());
        assert_eq!(resume(&mut peer, owner)["copy_id"], copy["id"]);
        assert_eq!(call(&mut peer, choose(&child, &copy, false))["reply"], "error");
        let sent = call(&mut peer, json!({"op":"send","thread":child,"text":"Do not enter"}));
        assert_eq!(sent["code"], "project-error", "{sent}");
        let (_, turn) = send(&mut peer, Some(owner), "Continue here");
        assert_eq!(text_of(&turn_events(&mut peer, owner, turn)), "answered");
        let setup: String = db
            .query_row("SELECT setup FROM project_copies", [], |r| r.get(0))
            .unwrap();
        assert_eq!(setup, r#""used""#);
        restarted.kill_and_wait();
    }
}

#[test]
fn upgrading_a_fork_receipt_keeps_an_unclaimed_copy_reserved_for_that_fork() {
    let dir = TempDir::new();
    let root = dir.0.join("Book");
    fs::create_dir(&root).unwrap();
    let mut lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    let project = open(&mut peer, &root);
    let source = send_in_mode(&mut peer, &root, "read-only", "First draft");
    let child = fork(&mut peer, &source, "revise");
    let second = fork(&mut peer, &source, "again");
    let copy = prepared(&mut peer, &project);
    lever.kill_and_wait();
    let db = rusqlite::Connection::open(lever.state.join("lever.sqlite")).unwrap();
    db.execute_batch(
        "ALTER TABLE thread_forks DROP COLUMN folder_identity;
         ALTER TABLE thread_forks DROP COLUMN folder_fingerprint;
         ALTER TABLE thread_forks ADD COLUMN copy_id TEXT;
         UPDATE thread_forks SET copy_id=(SELECT id FROM project_copies);
         UPDATE threads SET cwd=(SELECT json_extract(details,'$.working.path') FROM project_copies)
            WHERE id IN (SELECT thread_id FROM thread_forks);
         UPDATE meta SET value='38' WHERE key='schema_version';",
    )
    .unwrap();
    let (owner, other) = if child < second {
        (&child, &second)
    } else {
        (&second, &child)
    };
    for _ in 0..2 {
        let mut restarted = start(&dir.0);
        let mut peer = handshake(&restarted.person);
        let saved = resume(&mut peer, owner);
        assert_eq!(saved["copy_id"], copy["id"], "{saved}");
        assert_eq!(saved["turns"][0]["message"], "First draft");
        assert!(resume(&mut peer, other).get("copy_id").is_none());
        assert_eq!(call(&mut peer, existing(&copy))["reply"], "error");
        assert_eq!(call(&mut peer, choose(other, &copy, false))["reply"], "error");
        restarted.kill_and_wait();
    }
}

#[test]
fn a_fork_cannot_take_a_reserved_copy_or_the_copy_of_an_archived_launch() {
    let dir = TempDir::new();
    let root = dir.0.join("Book");
    fs::create_dir(&root).unwrap();
    let lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    let project = open(&mut peer, &root);
    let source = send_in_mode(&mut peer, &root, "read-only", "First draft");
    let child = fork(&mut peer, &source, "revise");
    let failed = request(
        json!({"project":project,"request_id":"reserved","workspace":{"type":"copy"},
        "model":"no-such-model","instance":"fixture"}),
    );
    assert_eq!(call(&mut peer, failed)["code"], "invalid-model");
    let copy = &copies(&mut peer, &project)[0]["copy"];
    let choice = choose(&child, copy, false);
    assert_eq!(call(&mut peer, choice.clone())["reply"], "error");
    let launched = call(&mut peer, existing(copy));
    assert_eq!(launched["copy_id"], copy["id"], "{launched}");
    let owner = launched["thread_id"].as_str().unwrap();
    assert_eq!(
        call(&mut peer, json!({"op":"archive","thread":owner,"archived":true}))["reply"],
        "archived"
    );
    assert_eq!(call(&mut peer, choice.clone())["reply"], "error");
    assert_eq!(resume(&mut peer, &child)["cwd"], json!(root));
    assert_eq!(
        call(&mut peer, json!({"op":"delete","thread":owner}))["reply"],
        "deleted"
    );
    assert_eq!(call(&mut peer, choice)["reply"], "fork-folder");
    assert_eq!(
        call(&mut peer, json!({"op":"archive","thread":child,"archived":true}))["reply"],
        "archived"
    );
    assert_eq!(call(&mut peer, existing(copy))["reply"], "error");
    assert_eq!(
        call(&mut peer, json!({"op":"delete","thread":child}))["reply"],
        "deleted"
    );
    assert_eq!(call(&mut peer, existing(copy))["copy_id"], copy["id"]);
}

#[test]
fn a_fork_checks_for_direct_users_including_aliases_and_claims_the_copy_only_once() {
    let dir = TempDir::new();
    let root = dir.0.join("Book");
    fs::create_dir_all(root.join("Notes")).unwrap();
    let lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    let project = open(&mut peer, &root);
    let source = send_in_mode(&mut peer, &root, "read-only", "First draft");
    let child = fork(&mut peer, &source, "revise");
    let copy = prepared(&mut peer, &project);
    let path = copy_path(&copy);
    let alias = dir.0.join("Alias");
    symlink(path, &alias).unwrap();
    let choice = choose(&child, &copy, false);
    for cwd in [path, &path.join("Notes"), &alias, &alias.join("Notes")] {
        let reader = send_in_mode(&mut peer, cwd, "read-only", "Read this");
        assert_eq!(call(&mut peer, choice.clone())["reply"], "error");
        assert_eq!(resume(&mut peer, &child)["cwd"], json!(root));
        assert_eq!(
            call(&mut peer, json!({"op":"delete","thread":reader}))["reply"],
            "deleted"
        );
    }
    let mut watcher = handshake(&lever.surface);
    call(&mut watcher, json!({"op":"list","watch":true}));
    let selected = call(&mut peer, choice.clone());
    assert_eq!(selected["reply"], "fork-folder", "{selected}");
    let changes = read_until(&mut watcher, |event| {
        event["event"] == "thread-changes"
            && event["threads"].as_array().is_some_and(|rows| {
                rows.iter()
                    .any(|row| row["thread"] == child && row["cwd"] == json!(path))
            })
    });
    let all = list(&mut peer);
    for rows in [changes["threads"].as_array().unwrap(), &all] {
        let row = rows.iter().find(|row| row["thread"] == child).unwrap();
        assert_eq!(row["copy_id"], copy["id"]);
        assert_eq!(row["copy_path"], json!(path));
        assert_eq!(row["copy_source"], json!(root));
        assert_eq!(row["fork"]["copy"], copy["id"]);
    }
    assert_eq!(call(&mut peer, choice), selected);
    assert_eq!(call(&mut peer, existing(&copy))["reply"], "error");
    let original = choose(&child, &copy, true);
    let released = call(&mut peer, original.clone());
    assert_eq!(released["cwd"], json!(root));
    assert_eq!(call(&mut peer, original), released);
    let updated = resume(&mut peer, &child);
    assert!(updated.get("copy_id").is_none() && updated["fork"].get("copy").is_none());
    assert_eq!(call(&mut peer, existing(&copy))["copy_id"], copy["id"]);
}

#[test]
fn a_fork_of_a_launch_in_a_copy_starts_in_the_registered_source_folder() {
    let dir = TempDir::new();
    let book = dir.0.join("Book");
    let notes = dir.0.join("Notes");
    fs::create_dir(&book).unwrap();
    fs::create_dir(&notes).unwrap();
    let lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    let project = open(&mut peer, &book);
    let added = call(
        &mut peer,
        json!({"op":"add-project-folder","project":project,"path":notes}),
    );
    assert_eq!(added["reply"], "project-saved", "{added}");
    let launched = call(
        &mut peer,
        request(json!({"project":project,"message":"Check notes","workspace":{"type":"copy","folder":notes}})),
    );
    let source = launched["thread_id"].as_str().unwrap();
    finished(&mut peer, source);
    let child = fork(&mut peer, source, "follow");
    let saved = resume(&mut peer, &child);
    wait_for_project(&mut peer, &child, &project);
    assert_eq!(saved["cwd"], json!(notes));
    assert!(saved.get("copy_id").is_none() && saved["fork"].get("copy").is_none());
    let other_root = prepared(&mut peer, &project);
    assert_eq!(call(&mut peer, choose(&child, &other_root, false))["reply"], "error");
    let (_, turn) = send(&mut peer, Some(&child), "Continue here");
    assert_eq!(text_of(&turn_events(&mut peer, &child, turn)), "answered");
    assert_eq!(resume(&mut peer, source)["copy_id"], launched["copy_id"]);
}

#[test]
fn undo_reclaims_only_the_forks_checked_copy_and_reports_the_current_folder_after_restart() {
    let dir = TempDir::new();
    let root = dir.0.join("Book");
    repo(&root);
    fs::write(dir.0.join("with-forks"), "").unwrap();
    let mut lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    let project = open(&mut peer, &root);
    let source = send_in_mode(&mut peer, &root, "read-only", "First draft");
    let child = fork(&mut peer, &source, "revise");
    let copy = prepared(&mut peer, &project);
    let path = copy_path(&copy);
    fs::write(path.join("draft"), "keep").unwrap();
    let select = choose(&child, &copy, false);
    let branch = copy["git"]["branch"].as_str().unwrap();
    git(path, &["switch", "-c", "other"]);
    assert_eq!(call(&mut peer, select.clone())["reply"], "error");
    git(path, &["switch", branch]);
    assert_eq!(call(&mut peer, select)["reply"], "fork-folder");
    let identity = &copy["source"]["identity"];
    let from = json!({"project":project,"cwd":path,"folder_identity":{(root.to_str().unwrap()):identity}});
    let to = json!({"project":project,"cwd":root,"folder_identity":identity});
    let movement = json!({"op":"move-to-project","thread":child,"turns":1,"from":from,"to":to});
    let undo = json!({"op":"move-to-project","thread":child,"turns":1,"from":to,"to":from});
    let receipt = json!({"op":"fork-thread","thread":source,"key":"revise"});
    let moved = call(&mut peer, movement.clone());
    assert_eq!(moved["reply"], "project-saved", "{moved}");
    assert!(call(&mut peer, receipt.clone())["origin"].get("copy").is_none());
    lever.kill_and_wait();
    fs::write(dir.0.join("foreign-folder"), "").unwrap();
    fs::write(dir.0.join("record-parent"), "").unwrap();
    let restarted = start(&dir.0);
    let mut peer = handshake(&restarted.person);
    let saved = dir.0.join("old-copies");
    let copies = path.parent().unwrap();
    fs::rename(copies, &saved).unwrap();
    fs::create_dir(copies).unwrap();
    let moved_path = saved.join(path.file_name().unwrap());
    fs::rename(&moved_path, path).unwrap();
    assert_eq!(call(&mut peer, undo.clone())["code"], "project-error");
    fs::rename(path, &moved_path).unwrap();
    fs::remove_dir(copies).unwrap();
    fs::rename(&saved, copies).unwrap();
    git(path, &["switch", "other"]);
    assert_eq!(call(&mut peer, undo.clone())["code"], "project-error");
    git(path, &["switch", branch]);
    let restored = call(&mut peer, undo.clone());
    assert_eq!(restored["reply"], "project-saved", "{restored}");
    assert_eq!(call(&mut peer, receipt)["origin"]["copy"], copy["id"]);
    let record = resume(&mut peer, &child);
    assert_eq!(record["copy_id"], copy["id"]);
    assert_eq!(record["copy_branch"], branch);
    assert_eq!(call(&mut peer, movement)["reply"], "project-saved");
    let other = call(&mut peer, existing(&copy));
    assert_eq!(other["copy_id"], copy["id"], "{other}");
    assert_eq!(call(&mut peer, undo)["code"], "project-error");
    let (_, turn) = send(&mut peer, Some(&child), "Continue in the book");
    let events = turn_events(&mut peer, &child, turn);
    assert_eq!(text_of(&events), "answered", "{events:?}");
    let prompts = fs::read_to_string(dir.0.join("parent-prompts")).unwrap();
    assert!(prompts.contains("<thread-history>") && prompts.contains("First draft"));
    assert!(prompts.contains(root.to_str().unwrap()) && !prompts.contains(path.to_str().unwrap()));
    assert_eq!(resume(&mut peer, &child)["cwd"], json!(root));
    assert_eq!(fs::read(path.join("draft")).unwrap(), b"keep");
}

#[test]
fn choosing_a_copy_for_a_fork_cannot_bypass_setup_review_or_enable_automatic_setup_on_reuse() {
    let dir = TempDir::new();
    let root = dir.0.join("Book");
    fs::create_dir(&root).unwrap();
    let lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    let project = open(&mut peer, &root);
    let source = send_in_mode(&mut peer, &root, "read-only", "First draft");
    let child = fork(&mut peer, &source, "revise");
    let script = json!({"id":"build","name":"Build","command":"printf built > built","run_on_copy_create":true});
    let saved = call(
        &mut peer,
        json!({"op":"update-project","project":project,"scripts":[script]}),
    );
    assert_eq!(saved["reply"], "project-updated", "{saved}");
    let pending = request(json!({"project":project,"workspace":{"type":"copy"},"mode":"unrestricted"}));
    assert_eq!(call(&mut peer, pending)["reply"], "error");
    let review = &copies(&mut peer, &project)[0]["copy"];
    assert_eq!(call(&mut peer, choose(&child, review, false))["reply"], "error");
    let copy = prepared(&mut peer, &project);
    let path = copy_path(&copy);
    let trusted = call(
        &mut peer,
        json!({"op":"update-project","project":project,"expected_revision":saved["revision"],
        "trusted_setup":[{"script_id":"build","command":script["command"],"copy_path":path}]}),
    );
    assert_eq!(trusted["reply"], "project-updated", "{trusted}");
    for original in [false, true] {
        let reply = call(&mut peer, choose(&child, &copy, original));
        assert_eq!(reply["reply"], "fork-folder", "{reply}");
    }
    let mut launch = existing(&copy);
    launch["mode"] = json!("unrestricted");
    let opened = call(&mut peer, launch);
    assert_eq!(opened["copy_id"], copy["id"], "{opened}");
    assert!(!path.join("built").exists());
}

#[test]
fn a_fork_in_a_copy_hands_off_the_pinned_history_once_and_rechecks_its_branch_on_resume() {
    let dir = TempDir::new();
    let root = dir.0.join("Book");
    repo(&root);
    fs::write(dir.0.join("with-forks"), "").unwrap();
    fs::write(dir.0.join("record-folders"), "").unwrap();
    let mut lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    let project = open(&mut peer, &root);
    let source = send_in_mode(&mut peer, &root, "read-only", "First draft");
    let child = fork(&mut peer, &source, "revise");
    let copy = prepared(&mut peer, &project);
    let path = copy_path(&copy);
    assert_eq!(call(&mut peer, choose(&child, &copy, false))["reply"], "fork-folder");
    let (_, turn) = send(&mut peer, Some(&source), "Later correction");
    assert_eq!(text_of(&turn_events(&mut peer, &source, turn)), "answered");
    fs::write(dir.0.join("record-parent"), "").unwrap();
    let (_, turn) = send(&mut peer, Some(&child), "Continue here");
    let events = turn_events(&mut peer, &child, turn);
    assert_eq!(text_of(&events), "answered", "{events:?}");
    assert_eq!(resume(&mut peer, &child)["fork"]["native"], false);
    let sessions = observed(&dir.0);
    for method in ["thread/start", "turn/start"] {
        assert!(sessions.contains(&json!([method, child, path])), "{sessions:?}");
    }
    let prompts = dir.0.join("parent-prompts");
    let first = fs::read_to_string(&prompts).unwrap();
    assert!(first.contains("<thread-history>") && first.contains("First draft"));
    assert!(first.contains(path.to_str().unwrap()) && !first.contains("Later correction"));
    lever.kill_and_wait();
    let opened = dir.0.join("opened");
    let hold = dir.0.join("hold-open");
    fs::remove_file(&opened).unwrap();
    fs::write(&hold, "").unwrap();
    let restarted = start(&dir.0);
    let mut peer = handshake(&restarted.person);
    let (_, turn) = send(&mut peer, Some(&child), "Read again");
    wait_until("the fork session reopening", || opened.exists());
    assert!(observed(&dir.0).contains(&json!(["thread/resume", child, path])));
    git(path, &["switch", "-c", "other"]);
    fs::remove_file(hold).unwrap();
    let events = turn_events(&mut peer, &child, turn);
    assert_eq!(events.last().unwrap()["event"], "failed", "{events:?}");
    assert_eq!(fs::read_to_string(&prompts).unwrap(), first);
    git(path, &["switch", copy["git"]["branch"].as_str().unwrap()]);
    let (_, turn) = send(&mut peer, Some(&child), "Read again");
    assert_eq!(text_of(&turn_events(&mut peer, &child, turn)), "answered");
    assert_eq!(
        fs::read_to_string(prompts).unwrap(),
        format!("{first}[\"Read again\"]\n")
    );
}

#[test]
fn a_fork_withholds_the_first_prompt_if_the_copy_source_branch_or_limits_do_not_match() {
    for action in ["copy", "source", "branch", "source limit", "copy limit"] {
        let dir = TempDir::new();
        let shelf = dir.0.join("Shelf");
        let root = shelf.join("Book");
        let desk = dir.0.join("desk");
        fs::create_dir(&shelf).unwrap();
        fs::create_dir(&desk).unwrap();
        repo(&root);
        let lever = start_with_instances(&dir.0, vec![codex_instance("desk", "Desk", &desk)]);
        let mut peer = handshake(&lever.person);
        let project = open(&mut peer, &root);
        let source = send_in_mode(&mut peer, &root, "read-only", "First draft");
        let child = fork(&mut peer, &source, "revise");
        let copy = prepared(&mut peer, &project);
        let path = copy_path(&copy);
        assert_eq!(call(&mut peer, choose(&child, &copy, false))["reply"], "fork-folder");
        let opened = dir.0.join("opened");
        let hold = dir.0.join("hold-open");
        fs::remove_file(&opened).unwrap();
        fs::write(dir.0.join("record-parent"), "").unwrap();
        let limited = matches!(action, "source limit" | "copy limit");
        if limited {
            let folder = if action == "source limit" { &shelf } else { path };
            let saved = call(
                &mut peer,
                json!({"op":"set-project-delegation","expected":[],"projects":[{"folder":folder,"allowed":["desk"]}]}),
            );
            assert_eq!(saved["reply"], "ok", "{saved}");
        } else {
            fs::write(&hold, "").unwrap();
        }
        let (_, turn) = send(&mut peer, Some(&child), "Do not deliver");
        if !limited {
            wait_until("the fork session opening", || opened.exists());
            if action == "branch" {
                git(path, &["switch", "-c", "other"]);
            } else {
                let changed = if action == "source" { &root } else { path };
                fs::rename(changed, dir.0.join("saved")).unwrap();
                fs::create_dir(changed).unwrap();
            }
            fs::remove_file(hold).unwrap();
        }
        let events = turn_events(&mut peer, &child, turn);
        assert_eq!(events.last().unwrap()["event"], "failed", "{action} {events:?}");
        assert!(!dir.0.join("parent-prompts").exists(), "{action}");
        assert_eq!(resume(&mut peer, &child)["copy_id"], copy["id"]);
    }
}
