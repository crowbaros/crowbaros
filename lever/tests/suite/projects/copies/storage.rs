use super::*;
use std::collections::BTreeSet;

pub(crate) fn storage(peer: &mut UnixStream) -> Value {
    let reply = ask_lever(peer, json!({"op":"copy-storage"}));
    assert_eq!(reply["reply"], "copy-storage", "{reply}");
    assert_eq!(reply["incomplete"], false, "{reply}");
    reply
}

pub(crate) fn allocated(copies: &Path) -> u64 {
    fn visit(path: &Path, seen: &mut BTreeSet<(u64, u64)>) -> u64 {
        let meta = fs::symlink_metadata(path).unwrap();
        if !seen.insert((meta.dev(), meta.ino())) {
            return 0;
        }
        let mut bytes = meta.blocks() * 512;
        if meta.is_dir() {
            for entry in fs::read_dir(path).unwrap() {
                bytes += visit(&entry.unwrap().path(), seen);
            }
        }
        bytes
    }
    visit(copies, &mut BTreeSet::new()) - copies.metadata().unwrap().blocks() * 512
}

pub(crate) fn integrate(peer: &mut UnixStream, project: &Value, id: &Value, path: &str) -> Value {
    let invoke = |peer: &mut UnixStream, action: Value| {
        ask_lever(peer, json!({"op":"integrate-copies","project":project,"action":action}))
    };
    let changes = invoke(peer, json!({"type":"compare","copies":[id]}));
    let chosen = changes["changes"]
        .as_array()
        .unwrap_or_else(|| panic!("{changes}"))
        .iter()
        .find(|edit| edit["path"] == path)
        .unwrap_or_else(|| panic!("{changes}"));
    let selected = json!([chosen["id"]]);
    let preview = invoke(peer, json!({"type":"preview","copies":[id],"selected":selected}));
    let receipt = invoke(
        peer,
        json!({"type":"apply","copies":[id],"selected":selected,"preview":preview["digest"]}),
    );
    assert_eq!(receipt["state"], "applied", "{receipt}");
    receipt["point"].clone()
}

fn backdate_integration(lever: &RunningLever, point: &Value) {
    let mut db = rusqlite::Connection::open(lever.state.join("recovery.db")).unwrap();
    let tx = db.transaction().unwrap();
    let point = point.as_str().unwrap();
    assert_eq!(
        tx.execute(
            "UPDATE integrations SET receipt=json_set(receipt,'$.at',unixepoch()-8*86400) WHERE point=?1",
            [point],
        )
        .unwrap(),
        1
    );
    assert_eq!(
        tx.execute(
            "UPDATE points SET at=(SELECT receipt->>'$.at' FROM integrations WHERE point=?1)
             WHERE id=?1 OR parent=?1",
            [point],
        )
        .unwrap(),
        2
    );
    tx.commit().unwrap();
}

fn wait_removed(lever: &RunningLever, id: &Value) {
    let db = rusqlite::Connection::open(lever.database()).unwrap();
    let id = id.as_str().unwrap();
    wait_until("the copy removal to be recorded", || {
        db.query_row(
            "SELECT json_extract(setup,'$') IS 'removed' FROM project_copies WHERE id=?1",
            [id],
            |row| row.get::<_, bool>(0),
        )
        .unwrap()
    });
}

#[test]
fn neither_client_can_schedule_copy_removal() {
    let dir = TempDir::new();
    let lever = RunningLever::start(&dir.0, my_uid(), my_uid());
    let settings = dir.0.join("lever-settings.json");
    let saved = fs::read(&settings).unwrap();
    for socket in [&lever.surface, &lever.person] {
        let mut client = handshake(socket);
        let request = json!({"op":"set-copy-retention","expected":"forever","retention":"one-day"});
        let reply = ask_lever(&mut client, request);
        assert_eq!(reply["reply"], "error", "{reply}");
        let snapshot = ask_lever(&mut client, json!({"op":"instances"}));
        assert_eq!(snapshot["reply"], "instances", "{snapshot}");
        assert!(snapshot.get("copy_retention").is_none(), "{snapshot}");
    }
    assert_eq!(fs::read(settings).unwrap(), saved);
}

#[test]
fn storage_counts_what_remains_even_outside_the_list() {
    let readme = fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("README.md")).unwrap();
    let example = readme
        .split('`')
        .filter_map(|sample| serde_json::from_str::<Value>(sample).ok())
        .find(|request| request["op"] == "copy-storage")
        .expect("Missing copy-storage example");
    let dir = TempDir::new();
    let book = dir.0.join("Book");
    repo(&book);
    let mut lever = RunningLever::start(&dir.0, my_uid(), my_uid());
    let mut peer = handshake(&lever.person);
    let mut drawer = handshake(&lever.surface);
    let empty = ask_lever(&mut peer, example.clone());
    assert_eq!(empty["reply"], "copy-storage");
    assert_eq!(empty["incomplete"], false);
    assert!(empty.get("retention").is_none(), "{empty}");
    assert_eq!(empty["bytes"], 0);
    assert_eq!(ask_lever(&mut drawer, example)["reply"], "error");
    let project = open(&mut peer, &book);
    let make = |key| json!({"op":"create-project-copy","project":project,"key":key});
    let copy = create(&mut peer, &make("draft"));
    let missing = create(&mut peer, &make("missing"));
    fs::remove_dir_all(working(&missing)).unwrap();
    let backups = working(&copy).join(".git/lever-update");
    fs::create_dir(&backups).unwrap();
    fs::write(backups.join("text"), "saved for review").unwrap();
    let copies = lever.state.join("copies");
    let prepared = copies.join(".preparing-c-000000000001");
    fs::create_dir(&prepared).unwrap();
    fs::write(prepared.join("unrecorded"), vec![3; 32_768]).unwrap();
    fs::hard_link(prepared.join("unrecorded"), working(&copy).join("linked")).unwrap();
    symlink(&book, prepared.join("elsewhere")).unwrap();
    let unrecorded = copies.join(".review-00000000000000000000000000000000");
    fs::create_dir(&unrecorded).unwrap();
    fs::write(unrecorded.join("page"), "unapproved").unwrap();
    let before = storage(&mut peer);
    assert_eq!(before["copies"], 1, "{before}");
    assert_eq!(before["bytes"], allocated(&copies));
    assert_eq!(before["prepared"], 1);
    assert_eq!(before["removing"], 1);
    assert_eq!(before["review_updates"], 1);
    lever.kill_and_wait();
    let lever = RunningLever::start(&dir.0, my_uid(), my_uid());
    let mut peer = handshake(&lever.person);
    assert_eq!(storage(&mut peer), before);
    assert_eq!(fs::read(unrecorded.join("page")).unwrap(), b"unapproved");
    assert_eq!(fs::read(backups.join("text")).unwrap(), b"saved for review");
    assert_eq!(fs::read(prepared.join("unrecorded")).unwrap(), vec![3; 32_768]);
    assert_eq!(fs::read_link(prepared.join("elsewhere")).unwrap(), book);
    fs::write(working(&copy).join("new"), vec![9; 64_000]).unwrap();
    assert_eq!(storage(&mut peer)["bytes"], allocated(&copies));
}

fn drafts<const N: usize>(peer: &mut UnixStream, project: &Value) -> [Value; N] {
    std::array::from_fn(|n| {
        create(
            peer,
            &json!({"op":"create-project-copy","project":project,"key":format!("copy-{n}")}),
        )
    })
}

fn apply_file(peer: &mut UnixStream, copy: &Value, name: &str) {
    fs::write(working(copy).join(name), name).unwrap();
    integrate(peer, &copy["project"], &copy["id"], name);
}

#[test]
fn old_integrations_and_unmerged_copies_survive_settings_reload_and_restart() {
    let dir = TempDir::new();
    let book = dir.0.join("Book");
    fs::create_dir(&book).unwrap();
    let mut lever = RunningLever::start(&dir.0, my_uid(), my_uid());
    let mut peer = handshake(&lever.person);
    let project = open(&mut peer, &book);
    let [applied, unmerged] = drafts(&mut peer, &project);
    fs::write(working(&unmerged).join("notes"), "only here").unwrap();
    fs::write(working(&applied).join("page"), "shared").unwrap();
    let point = integrate(&mut peer, &project, &applied["id"], "page");
    backdate_integration(&lever, &point);
    let total = storage(&mut peer);
    assert_eq!(total["copies"], 2, "{total}");
    let settings = dir.0.join("lever-settings.json");
    let saved = fs::read(&settings).unwrap();
    let mut obsolete: Value = serde_json::from_slice(&saved).unwrap();
    obsolete["version"] = json!(7);
    obsolete["copy_retention"] = json!("one-day");
    let obsolete = serde_json::to_vec(&obsolete).unwrap();
    let replace = |data: &[u8]| {
        let temp = settings.with_extension("tmp");
        fs::write(&temp, data).unwrap();
        fs::rename(temp, &settings).unwrap();
    };
    let check = |peer: &mut UnixStream, reply: Value| {
        assert!(
            reply["settings_error"]
                .as_str()
                .is_some_and(|s| s.contains("copy_retention")),
            "{reply}"
        );
        assert!(reply.get("copy_retention").is_none(), "{reply}");
        let edit = ask_lever(peer, json!({"op":"set-new-thread","new_thread":{}}));
        assert_eq!(edit["code"], "settings-error", "{edit}");
        assert_eq!(fs::read(&settings).unwrap(), obsolete);
        assert_eq!(storage(peer), total);
        assert_eq!(listed(peer, &project).len(), 2);
        assert_eq!(fs::read(working(&unmerged).join("notes")).unwrap(), b"only here");
        assert_eq!(fs::read(working(&applied).join("page")).unwrap(), b"shared");
    };
    let previous = ask_lever(&mut peer, json!({"op":"instances"}));
    let mut watcher = handshake(&lever.person);
    assert_eq!(ask_lever(&mut watcher, json!({"op":"watch"}))["reply"], "activity");
    replace(&obsolete);
    let event = read_until(&mut watcher, |frame| frame["event"] == "instances");
    assert_eq!(event["instances"], previous["instances"]);
    check(&mut peer, event);
    lever.kill_and_wait();

    let lever = RunningLever::start_raw(
        &dir.0,
        my_uid(),
        my_uid(),
        &["--settings".into(), settings.display().to_string()],
        &[],
    );
    let mut peer = handshake(&lever.person);
    let snapshot = ask_lever(&mut peer, json!({"op":"instances"}));
    assert!(
        snapshot["instances"]
            .as_array()
            .is_some_and(|instances| instances.iter().all(|instance| instance["enabled"] == false)),
        "{snapshot}"
    );
    check(&mut peer, snapshot);
    assert_eq!(ask_lever(&mut peer, json!({"op":"watch"}))["reply"], "activity");
    replace(&saved);
    let repaired = read_until(&mut peer, |frame| {
        frame["event"] == "instances" && frame["settings_error"].is_null()
    });
    assert!(repaired.get("copy_retention").is_none(), "{repaired}");
    assert_eq!(storage(&mut peer), total);
    let edit = ask_lever(&mut peer, json!({"op":"set-new-thread","new_thread":{}}));
    assert_eq!(edit["reply"], "new-thread", "{edit}");
}

#[test]
fn review_distinguishes_a_staged_or_committed_result_from_an_edit() {
    let dir = TempDir::new();
    let book = dir.0.join("Book");
    repo(&book);
    let lever = RunningLever::start(&dir.0, my_uid(), my_uid());
    let mut peer = handshake(&lever.person);
    let project = open(&mut peer, &book);
    let [committed, staged, changed] = drafts(&mut peer, &project);
    apply_file(&mut peer, &committed, "committed");
    apply_file(&mut peer, &changed, "changed");
    fs::write(book.join("changed"), "revised while committing").unwrap();
    git(&book, &["add", "committed", "changed"]);
    git(&book, &["commit", "-m", "Keep the result with a revision"]);
    apply_file(&mut peer, &staged, "staged");
    git(&book, &["add", "staged"]);
    let revision = git(&book, &["rev-parse", "HEAD"]);
    for copy in [&committed, &staged] {
        removal::remove_clean(&mut peer, &project, &copy["id"]);
        assert!(!working(copy).exists());
    }
    let review = removal::review(&mut peer, &project, &changed["id"]);
    assert_eq!(
        review["copies"][0]["work"]["unique"]["paths"],
        json!(["changed"]),
        "{review}"
    );
    assert_eq!(removal::confirm(&mut peer, &review)["discard"], true);
    assert_eq!(fs::read(working(&changed).join("changed")).unwrap(), b"changed");
    assert_eq!(git(&book, &["rev-parse", "HEAD"]), revision);
    assert_eq!(git(&book, &["show", "HEAD:committed"]), "committed");
    assert_eq!(git(&book, &["show", "HEAD:changed"]), "revised while committing");
    assert_eq!(git(&book, &["show", ":staged"]), "staged");
}

#[test]
fn local_tags_and_branches_keep_their_copies_even_when_the_commit_is_in_the_project() {
    let dir = TempDir::new();
    let book = dir.0.join("Book");
    repo(&book);
    let lever = RunningLever::start(&dir.0, my_uid(), my_uid());
    let mut peer = handshake(&lever.person);
    let project = open(&mut peer, &book);
    let [tag, packed, branch, dangling] = drafts(&mut peer, &project);
    for (copy, name) in [
        (&tag, "notes"),
        (&packed, "packed"),
        (&branch, "branch"),
        (&dangling, "dangling"),
    ] {
        apply_file(&mut peer, copy, name);
    }
    git(working(&tag), &["tag", "-a", "draft", "-m", "only in this copy"]);
    git(working(&packed), &["tag", "saved"]);
    git(working(&packed), &["pack-refs", "--all", "--prune"]);
    git(working(&branch), &["branch", "local"]);
    git(working(&dangling), &["tag", "-a", "draft", "-m", "unreferenced notes"]);
    let object = git(working(&dangling), &["rev-parse", "draft"]);
    git(working(&dangling), &["tag", "-d", "draft"]);
    assert!(working(&tag).is_dir());
    assert_eq!(
        git(working(&tag), &["tag", "-l", "--format=%(contents)"]),
        "only in this copy"
    );
    assert_eq!(git(working(&packed), &["tag", "-l"]), "saved");
    assert_eq!(
        git(
            working(&branch),
            &["branch", "--list", "--format=%(refname:short)", "local"]
        ),
        "local"
    );
    assert!(git(&book, &["tag", "-l"]).is_empty());
    assert!(git(working(&dangling), &["cat-file", "tag", &object]).contains("unreferenced notes"));
    for (copy, path) in [
        (&tag, ".git/refs/tags/draft"),
        (&packed, ".git/packed-refs"),
        (&branch, ".git/refs/heads/local"),
        (&dangling, ".git/objects"),
    ] {
        let review = removal::review(&mut peer, &project, &copy["id"]);
        assert!(
            review["copies"][0]["work"]["unique"]["paths"]
                .as_array()
                .is_some_and(|paths| paths.contains(&json!(path))),
            "{review}"
        );
        let discard = removal::confirm(&mut peer, &review);
        assert_eq!(discard["discard"], true, "{discard}");
        assert!(working(copy).is_dir());
        assert_eq!(removal::confirm(&mut peer, &discard)["reply"], "copies-removed");
        assert!(!working(copy).exists());
    }
}

#[test]
fn removal_requires_a_separate_decision_for_local_git_settings_patches_and_unreferenced_objects() {
    let dir = TempDir::new();
    let book = dir.0.join("Book");
    repo(&book);
    let mut lever = RunningLever::start(&dir.0, my_uid(), my_uid());
    let mut peer = handshake(&lever.person);
    let project = open(&mut peer, &book);
    let [notes, patch, message, object, missing, ready] = drafts(&mut peer, &project);
    let branch = git(working(&notes), &["branch", "--show-current"]);
    let key = format!("branch.{branch}.description");
    git(working(&notes), &["config", "--local", &key, "my branch notes"]);
    for (copy, name) in [
        (&notes, "notes"),
        (&patch, "patch"),
        (&message, "message"),
        (&object, "object"),
        (&missing, "missing"),
        (&ready, "control"),
    ] {
        apply_file(&mut peer, copy, name);
    }
    let queue = working(&patch).join(".git/rebase-apply");
    fs::create_dir(&queue).unwrap();
    fs::write(queue.join("0001"), "unapplied patch").unwrap();
    let draft = working(&message).join(".git/COMMIT_EDITMSG");
    fs::write(&draft, "draft message").unwrap();
    let path = working(&object).join("new");
    fs::write(&path, "abandoned draft").unwrap();
    git(working(&object), &["add", "new"]);
    let blob = git(working(&object), &["rev-parse", ":new"]);
    git(working(&object), &["reset", "--", "new"]);
    fs::remove_file(path).unwrap();
    git(working(&ready), &["update-index", "--refresh"]);
    lever.kill_and_wait();
    let db = rusqlite::Connection::open(lever.state.join("recovery.db")).unwrap();
    assert_eq!(
        db.execute(
            "DELETE FROM copy_git_starts WHERE point GLOB ?1",
            [format!("{}:*", missing["id"].as_str().unwrap())]
        )
        .unwrap(),
        1
    );
    drop(db);
    let lever = RunningLever::start(&dir.0, my_uid(), my_uid());
    let mut peer = handshake(&lever.person);
    removal::remove_clean(&mut peer, &project, &ready["id"]);
    assert_eq!(listed(&mut peer, &project).len(), 5);
    assert_eq!(git(working(&notes), &["config", "--local", &key]), "my branch notes");
    assert_eq!(fs::read(queue.join("0001")).unwrap(), b"unapplied patch");
    assert_eq!(fs::read(draft).unwrap(), b"draft message");
    assert_eq!(git(working(&object), &["cat-file", "blob", &blob]), "abandoned draft");
    for (copy, path) in [
        (&notes, ".git/config"),
        (&patch, ".git/rebase-apply/0001"),
        (&message, ".git/COMMIT_EDITMSG"),
        (&object, ".git/objects"),
        (&missing, ".git"),
    ] {
        let review = removal::review(&mut peer, &project, &copy["id"]);
        assert_eq!(
            review["copies"][0]["work"]["unique"]["paths"],
            json!([path]),
            "{review}"
        );
        assert_eq!(removal::confirm(&mut peer, &review)["discard"], true, "{review}");
        assert!(working(copy).is_dir());
    }
}

#[test]
fn a_complete_merge_keeps_the_only_standalone_version_of_a_git_edit() {
    let dir = TempDir::new();
    let book = dir.0.join("Book");
    repo(&book);
    fs::write(book.join("text"), "One\nTwo\nThree\nFour\nFive\n").unwrap();
    git(&book, &["commit", "-am", "Give both edits room"]);
    let lever = RunningLever::start(&dir.0, my_uid(), my_uid());
    let mut peer = handshake(&lever.person);
    let project = open(&mut peer, &book);
    let [draft] = drafts(&mut peer, &project);
    let standalone = "Draft\nTwo\nThree\nFour\nFive\n";
    fs::write(working(&draft).join("text"), standalone).unwrap();
    fs::write(book.join("text"), "One\nTwo\nThree\nFour\nOther\n").unwrap();
    integrate(&mut peer, &project, &draft["id"], "text");
    assert_eq!(
        fs::read_to_string(book.join("text")).unwrap(),
        "Draft\nTwo\nThree\nFour\nOther\n"
    );
    assert_eq!(fs::read_to_string(working(&draft).join("text")).unwrap(), standalone);
    let review = removal::review(&mut peer, &project, &draft["id"]);
    assert_eq!(review["copies"][0]["work"]["unique"]["paths"], json!(["text"]));
    git(
        working(&draft),
        &["config", "--local", "branch.draft.description", "my notes"],
    );
    let review = removal::review(&mut peer, &project, &draft["id"]);
    let discard = removal::confirm(&mut peer, &review);
    assert_eq!(discard["discard"], true, "{discard}");
    for step in [&review, &discard] {
        let work = &step["copies"][0]["work"]["unique"];
        assert_eq!(work["edits"], 2, "{work}");
        assert_eq!(work["paths"], json!([".git/config", "text"]), "{work}");
    }
    assert!(working(&draft).exists());
    assert_eq!(removal::confirm(&mut peer, &discard)["reply"], "copies-removed");
    assert!(!working(&draft).exists());
}

#[test]
fn removal_review_names_git_notes_alongside_files_hooks_and_commits_before_discard() {
    let dir = TempDir::new();
    let book = dir.0.join("Book");
    repo(&book);
    let lever = RunningLever::start(&dir.0, my_uid(), my_uid());
    let mut peer = handshake(&lever.person);
    let project = open(&mut peer, &book);
    let [draft] = drafts(&mut peer, &project);
    let path = working(&draft);
    fs::write(path.join("scratch"), "untracked").unwrap();
    git(path, &["config", "--local", "branch.draft.description", "unique notes"]);
    for i in 0..8 {
        fs::write(path.join(format!(".git/hooks/draft-{i}")), "hook").unwrap();
    }
    let review = removal::review(&mut peer, &project, &draft["id"]);
    let discard = removal::confirm(&mut peer, &review);
    assert_eq!(discard["discard"], true, "{discard}");
    for step in [&review, &discard] {
        let work = &step["copies"][0]["work"]["unique"];
        assert_eq!(work["edits"], 10, "{work}");
        let paths = work["paths"].as_array().unwrap();
        assert_eq!(paths.len(), 6);
        assert_eq!(paths[0], ".git/config");
        assert_eq!(paths[3], "scratch");
        assert_eq!(paths[5], ".git/hooks/draft-3");
    }
    fs::write(path.join("text"), "only on this branch").unwrap();
    git(path, &["commit", "-am", "Save my draft"]);
    let head = git(path, &["rev-parse", "HEAD"]);
    assert_eq!(removal::confirm(&mut peer, &discard)["reply"], "error");
    let review = removal::review(&mut peer, &project, &draft["id"]);
    let discard = removal::confirm(&mut peer, &review);
    assert_eq!(discard["discard"], true, "{discard}");
    for step in [&review, &discard] {
        let work = &step["copies"][0]["work"]["unique"];
        assert_eq!(work["commits"], 1, "{work}");
        assert_eq!(work["revisions"], json!([head]));
        assert!(
            work["paths"].as_array().unwrap().contains(&json!(".git/config")),
            "{work}"
        );
    }
    assert_eq!(fs::read(path.join("scratch")).unwrap(), b"untracked");
}

#[test]
fn removal_review_shares_examples_between_git_and_the_persons_uncommitted_files() {
    let dir = TempDir::new();
    let book = dir.0.join("Book");
    repo(&book);
    let lever = RunningLever::start(&dir.0, my_uid(), my_uid());
    let mut peer = handshake(&lever.person);
    let project = open(&mut peer, &book);
    let [draft] = drafts(&mut peer, &project);
    let path = working(&draft);
    fs::write(path.join("text"), "first draft").unwrap();
    git(path, &["commit", "-am", "Draft"]);
    fs::write(path.join("text"), "more work").unwrap();
    git(path, &["stash", "push", "-m", "Later"]);
    fs::write(path.join("notes.md"), "my notes").unwrap();
    let review = removal::review(&mut peer, &project, &draft["id"]);
    let discard = removal::confirm(&mut peer, &review);
    assert_eq!(discard["discard"], true, "{discard}");
    for step in [&review, &discard] {
        let work = &step["copies"][0]["work"]["unique"];
        assert!(work["commits"].as_u64().unwrap() > 0);
        assert!(work["edits"].as_u64().unwrap() > 6);
        let paths = work["paths"].as_array().unwrap();
        assert_eq!(paths.len(), 6);
        assert!(paths[0].as_str().unwrap().starts_with(".git/"));
        assert!(paths.contains(&json!("notes.md")), "{work}");
    }
    assert_eq!(fs::read(path.join("notes.md")).unwrap(), b"my notes");
}

#[test]
fn removal_review_counts_every_hook_once_past_the_git_name_limit() {
    let dir = TempDir::new();
    let book = dir.0.join("Book");
    repo(&book);
    let lever = RunningLever::start(&dir.0, my_uid(), my_uid());
    let mut peer = handshake(&lever.person);
    let project = open(&mut peer, &book);
    let [draft] = drafts(&mut peer, &project);
    let path = working(&draft);
    fs::write(path.join("scratch"), "untracked").unwrap();
    let mut hooks = 0;
    for count in [120, 127, 128, 129, 130] {
        for i in hooks..count {
            fs::write(path.join(format!(".git/hooks/{i:03}")), "hook").unwrap();
        }
        hooks = count;
        let review = removal::review(&mut peer, &project, &draft["id"]);
        let discard = removal::confirm(&mut peer, &review);
        assert_eq!(discard["discard"], true, "{discard}");
        for step in [&review, &discard] {
            let work = &step["copies"][0]["work"]["unique"];
            assert_eq!(work["edits"], count + 1, "{work}");
            assert_eq!(work["paths"][0], ".git/hooks/000", "{work}");
            assert_eq!(work["paths"][3], "scratch", "{work}");
            assert_eq!(work["paths"][5], ".git/hooks/004", "{work}");
        }
    }
    fs::write(path.join(".git/hooks/README.sample"), "my script").unwrap();
    git(path, &["config", "--local", "branch.draft.description", "local notes"]);
    let review = removal::review(&mut peer, &project, &draft["id"]);
    let work = &review["copies"][0]["work"]["unique"];
    assert_eq!(work["edits"], hooks + 3, "{work}");
    assert_eq!(work["paths"][0], ".git/config", "{work}");
    assert_eq!(fs::read(path.join("scratch")).unwrap(), b"untracked");
}

#[test]
fn a_plain_copy_keeps_the_last_version_of_an_unrelated_file() {
    let dir = TempDir::new();
    let book = dir.0.join("Book");
    fs::create_dir(&book).unwrap();
    fs::write(book.join("other"), "the old version").unwrap();
    let lever = RunningLever::start(&dir.0, my_uid(), my_uid());
    let mut peer = handshake(&lever.person);
    let project = open(&mut peer, &book);
    let [previous, ready] = drafts(&mut peer, &project);
    apply_file(&mut peer, &previous, "page");
    apply_file(&mut peer, &ready, "other");
    removal::remove_clean(&mut peer, &project, &ready["id"]);
    assert_eq!(fs::read(working(&previous).join("other")).unwrap(), b"the old version");
    assert_eq!(fs::read(book.join("other")).unwrap(), b"other");
    let saved = removal::review(&mut peer, &project, &previous["id"]);
    assert_eq!(saved["copies"][0]["work"]["unique"]["paths"], json!(["other"]));
}

#[test]
fn edits_to_generated_and_ignored_files_invalidate_a_removal_review() {
    let dir = TempDir::new();
    let book = dir.0.join("Book");
    repo(&book);
    fs::write(book.join(".gitignore"), "target/\nignored.bin\n").unwrap();
    git(&book, &["add", ".gitignore"]);
    git(&book, &["commit", "-m", "Ignore a build file"]);
    let lever = RunningLever::start(&dir.0, my_uid(), my_uid());
    let mut peer = handshake(&lever.person);
    let project = open(&mut peer, &book);
    let [generated, ignored] = drafts(&mut peer, &project);
    fs::create_dir(working(&generated).join("target")).unwrap();
    fs::write(working(&generated).join("target/notes"), "keep this").unwrap();
    apply_file(&mut peer, &generated, "generated");
    apply_file(&mut peer, &ignored, "ignored");
    fs::write(working(&ignored).join("ignored.bin"), "new work").unwrap();
    for (copy, file) in [(&generated, "target/notes"), (&ignored, "ignored.bin")] {
        let review = removal::review(&mut peer, &project, &copy["id"]);
        let path = working(copy).join(file);
        fs::write(&path, "updated during review").unwrap();
        let refused = removal::confirm(&mut peer, &review);
        assert_eq!(refused["code"], "refused", "{refused}");
        assert_eq!(fs::read(path).unwrap(), b"updated during review");
    }
}

#[test]
fn an_application_never_discards_local_git_history_or_edits_inside_or_outside_the_index() {
    let dir = TempDir::new();
    let book = dir.0.join("Book");
    let head = repo(&book);
    let lever = RunningLever::start(&dir.0, my_uid(), my_uid());
    let mut peer = handshake(&lever.person);
    let project = open(&mut peer, &book);
    let [branch, dangling, staged, unstaged, update, ready] = drafts(&mut peer, &project);
    for (copy, name) in [
        (&branch, "branch"),
        (&dangling, "dangling"),
        (&staged, "staged"),
        (&unstaged, "unstaged"),
        (&update, "update"),
        (&ready, "ready"),
    ] {
        apply_file(&mut peer, copy, name);
    }
    for copy in [&branch, &dangling] {
        fs::write(working(copy).join("text"), "unpublished").unwrap();
        git(working(copy), &["commit", "-am", "only in this copy"]);
    }
    let commit = git(working(&dangling), &["rev-parse", "HEAD"]);
    git(working(&dangling), &["reset", "--hard", &head]);
    fs::write(working(&staged).join("text"), "index only").unwrap();
    git(working(&staged), &["add", "text"]);
    fs::write(working(&staged).join("text"), "original").unwrap();
    fs::write(working(&unstaged).join("text"), "worktree only").unwrap();
    let backup = working(&update).join(".git/lever-update");
    fs::create_dir(&backup).unwrap();
    fs::write(backup.join("text"), "before review").unwrap();

    removal::remove_clean(&mut peer, &project, &ready["id"]);
    assert_eq!(listed(&mut peer, &project).len(), 5);
    assert!(!working(&ready).exists());
    assert_eq!(git(&book, &["rev-parse", "HEAD"]), head);
    assert_eq!(fs::read(book.join("text")).unwrap(), b"original");
    assert_eq!(git(working(&branch), &["show", "HEAD:text"]), "unpublished");
    assert_eq!(
        git(working(&dangling), &["show", &format!("{commit}:text")]),
        "unpublished"
    );
    assert_eq!(git(working(&staged), &["show", ":text"]), "index only");
    assert_eq!(fs::read(working(&unstaged).join("text")).unwrap(), b"worktree only");
    assert_eq!(fs::read(backup.join("text")).unwrap(), b"before review");
    for copy in [&branch, &dangling, &staged, &unstaged] {
        let review = removal::review(&mut peer, &project, &copy["id"]);
        assert!(review["copies"][0]["work"]["unique"].is_object(), "{review}");
    }
    let total = storage(&mut peer);
    assert_eq!(total["review_updates"], 1);
    assert_eq!(total["bytes"], allocated(&lever.state.join("copies")));
}

#[test]
fn an_interruption_settles_only_the_approved_removal_and_keeps_the_integration_recoverable() {
    let dir = TempDir::new();
    let book = dir.0.join("Book");
    fs::create_dir(&book).unwrap();
    fs::write(book.join("text"), "start").unwrap();
    let mut lever = RunningLever::start(&dir.0, my_uid(), my_uid());
    let mut peer = handshake(&lever.person);
    let project = open(&mut peer, &book);
    let [copy, kept] = drafts(&mut peer, &project);
    fs::write(working(&kept).join("notes"), "mine").unwrap();
    fs::write(working(&copy).join("text"), "applied").unwrap();
    let point = integrate(&mut peer, &project, &copy["id"], "text");
    fs::write(book.join("later"), "unrelated").unwrap();
    let other = removal::review(&mut peer, &project, &kept["id"]);
    let discard = removal::confirm(&mut peer, &other);
    assert_eq!(discard["discard"], true, "{discard}");
    let decision = removal::review(&mut peer, &project, &copy["id"]);
    let db = rusqlite::Connection::open(lever.database()).unwrap();
    db.execute_batch(
        "CREATE TRIGGER pause BEFORE UPDATE OF setup ON project_copies
         WHEN json_extract(new.setup,'$')='removed' BEGIN SELECT RAISE(ABORT,'hold'); END;",
    )
    .unwrap();
    assert_eq!(removal::confirm(&mut peer, &decision)["reply"], "error");
    assert!(!working(&copy).exists());
    lever.kill_and_wait();
    db.execute_batch("DROP TRIGGER pause").unwrap();
    let mut restarted = RunningLever::start(&dir.0, my_uid(), my_uid());
    let mut peer = handshake(&restarted.person);
    wait_removed(&restarted, &copy["id"]);
    assert_eq!(removal::confirm(&mut peer, &discard)["reply"], "error");
    let total = storage(&mut peer);
    assert_eq!(total["copies"], 1);
    assert_eq!(total["removing"], 0);
    assert_eq!(total["bytes"], allocated(&restarted.state.join("copies")));
    restarted.kill_and_wait();
    let again = RunningLever::start(&dir.0, my_uid(), my_uid());
    let mut peer = handshake(&again.person);
    assert_eq!(storage(&mut peer), total);
    let copies = listed(&mut peer, &project);
    assert_eq!(copies.len(), 1);
    assert_eq!(copies[0]["copy"]["id"], kept["id"]);
    let history = ask_lever(
        &mut peer,
        json!({"op":"integrate-copies","project":project,"action":{"type":"history"}}),
    );
    assert_eq!(history["receipts"][0]["point"], point, "{history}");
    assert_eq!(fs::read(book.join("text")).unwrap(), b"applied");
    let result = ask_lever(
        &mut peer,
        json!({"op":"integrate-copies","project":project,"action":{"type":"review","point":point}}),
    );
    assert_eq!(result["current"], true, "{result}");
    let undo = json!({"type":"recover","point":point,"preview":result["recovery"]["digest"]});
    let done = ask_lever(
        &mut peer,
        json!({"op":"integrate-copies","project":project,"action":undo}),
    );
    assert_eq!(done["state"], "recovered", "{done}");
    assert_eq!(fs::read(book.join("text")).unwrap(), b"start");
    assert_eq!(fs::read(book.join("later")).unwrap(), b"unrelated");
    assert_eq!(fs::read(working(&kept).join("notes")).unwrap(), b"mine");
}
