use super::*;
use crate::codex::groups::copies::files;
use std::os::unix::fs::PermissionsExt;

fn choices(peer: &mut UnixStream, project: &str, folder: &Path) -> Vec<Value> {
    let reply = call(
        peer,
        json!({"op":"check-work-folder","project":project,"folder":folder}),
    );
    assert_eq!(reply["reply"], "work-folder", "{reply}");
    reply["recovery_points"].as_array().cloned().unwrap_or_default()
}

fn record(peer: &mut UnixStream, project: &str, folder: &Path) -> Value {
    let saved = call(
        peer,
        request(json!({"project":project,"instance":"fixture","title":"First draft",
        "workspace":{"type":"root","folder":folder},"message":"Read this draft"})),
    );
    assert_eq!(saved["reply"], "thread-launched", "{saved}");
    let thread = saved["thread_id"].as_str().unwrap();
    finished(peer, thread);
    let point = json!({"thread":thread,"turn":1});
    wait_until("the recovery point in the folder choices", || {
        choices(peer, project, folder)
            .iter()
            .any(|choice| choice["point"] == point && choice["title"] == "First draft")
    });
    point
}

#[test]
fn recovery_point_launch_uses_only_the_saved_root_and_keeps_later_work_after_restart() {
    let dir = TempDir::new();
    let book = dir.0.join("Book");
    let notes = dir.0.join("Notes");
    fs::create_dir(&book).unwrap();
    fs::create_dir_all(notes.join("pages/empty")).unwrap();
    fs::write(book.join("text"), "other root").unwrap();
    fs::write(notes.join("text"), "notes").unwrap();
    fs::write(notes.join("pages/image"), [0, 1, 255, 2]).unwrap();
    fs::write(notes.join("run"), "test").unwrap();
    fs::set_permissions(notes.join("run"), fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(notes.join(".gitignore"), "ignored\n").unwrap();
    for name in ["ignored", "left-out", "hidden-later", ".env"] {
        fs::write(notes.join(name), "omit").unwrap();
    }
    fs::create_dir(notes.join("target")).unwrap();
    symlink("text", notes.join("link")).unwrap();
    let mut lever = start(&dir.0);
    let mut peer = handshake(&lever.surface);
    let project = open(&mut peer, &book);
    let added = call(
        &mut peer,
        json!({"op":"add-project-folder","project":project,"path":notes}),
    );
    assert_eq!(added["reply"], "project-saved", "{added}");
    let point = record(&mut peer, &project, &book);
    lever.kill_and_wait();
    fs::remove_dir_all(notes.join("pages")).unwrap();
    fs::write(notes.join("text"), "later work").unwrap();
    fs::write(notes.join("later"), "new").unwrap();
    fs::write(notes.join(".gitignore"), "hidden-later\n").unwrap();
    let originals = (files(&book), files(&notes));
    let lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    assert_eq!(choices(&mut peer, &project, &notes)[0]["point"], point);
    let start = json!({"recovery-point":point});
    let args = request(
        json!({"project":project,"request_id":"once","instance":"fixture","message":"Review the notes",
        "workspace":{"type":"copy","folder":notes,"start":start,"exclude":["left-out"]}}),
    );
    let receipt = call(&mut peer, args.clone());
    assert_eq!(receipt["reply"], "thread-launched", "{receipt}");
    assert_eq!(receipt["copy_source"], json!(notes));
    assert_eq!(receipt["copy_start"], start);
    assert_eq!(receipt["cwd"], receipt["copy_path"]);
    assert_eq!(
        receipt["copy_exclusions"],
        json!({"sensitive":1,"ignored":2,"requested":1,"generated":1,"link":1})
    );
    let path = Path::new(receipt["cwd"].as_str().unwrap());
    let record = finished(&mut peer, receipt["thread_id"].as_str().unwrap());
    assert_eq!(record["copy_recovery"], point);
    assert_eq!(
        files(path),
        std::collections::BTreeMap::from([
            ("text".into(), b"notes".to_vec()),
            ("pages/image".into(), vec![0, 1, 255, 2]),
            ("run".into(), b"test".to_vec()),
            (".gitignore".into(), b"ignored\n".to_vec()),
        ])
    );
    assert!(path.join("pages/empty").is_dir());
    assert_eq!(
        fs::metadata(path.join("run")).unwrap().permissions().mode() & 0o777,
        0o700
    );
    fs::write(path.join("text"), "kept in copy").unwrap();
    assert_eq!(call(&mut peer, args)["thread_id"], receipt["thread_id"]);
    assert_eq!(fs::read(path.join("text")).unwrap(), b"kept in copy");
    assert_eq!((files(&book), files(&notes)), originals);
    assert_eq!(copies(&mut peer, &project).len(), 1);
}

#[test]
fn a_recovery_point_launch_interrupted_before_the_receipt_keeps_the_published_copy() {
    let dir = TempDir::new();
    let root = dir.0.join("Book");
    fs::create_dir(&root).unwrap();
    fs::write(root.join("text"), "draft").unwrap();
    let mut lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    let project = open(&mut peer, &root);
    let point = record(&mut peer, &project, &root);
    fs::write(root.join("text"), "later").unwrap();
    let hold = dir.0.join("hold-launch-catalog");
    fs::write(&hold, "copy").unwrap();
    fs::write(dir.0.join("record-parent"), "").unwrap();
    let work = request(
        json!({"project":project,"request_id":"prepare","instance":"fixture","message":"Read once",
        "workspace":{"type":"copy","start":{"recovery-point":point}}}),
    );
    write_frame(&mut peer, &work).unwrap();
    wait_until("the copy catalog", || dir.0.join("checking-launch-catalog").exists());
    let copy = copies(&mut handshake(&lever.surface), &project)[0]["copy"].clone();
    let path = copy_path(&copy);
    assert_eq!(fs::read(path.join("text")).unwrap(), b"draft");
    lever.kill_and_wait();
    fs::remove_file(hold).unwrap();
    fs::write(path.join("text"), "unique work").unwrap();
    let restarted = start(&dir.0);
    let mut peer = handshake(&restarted.person);
    let review = call(
        &mut peer,
        json!({"op":"review-copies","type":"copy","project":project,"id":copy["id"]}),
    );
    assert_eq!(review["reply"], "error", "{review}");
    assert!(review.to_string().contains("launch"), "{review}");
    let receipt = call(&mut peer, work.clone());
    assert_eq!(receipt["copy_id"], copy["id"], "{receipt}");
    assert_eq!(receipt["copy_start"]["recovery-point"], point);
    let id = receipt["thread_id"].as_str().unwrap();
    finished(&mut peer, id);
    assert_eq!(call(&mut peer, work)["thread_id"], id);
    assert_eq!(copies(&mut peer, &project).len(), 1);
    assert_eq!(fs::read(path.join("text")).unwrap(), b"unique work");
    assert_eq!(fs::read(root.join("text")).unwrap(), b"later");
    assert_eq!(
        fs::read_to_string(dir.0.join("parent-prompts")).unwrap(),
        "[\"Read once\"]\n"
    );
}

#[test]
fn an_unpublished_saved_copy_checks_access_on_a_create_retry() {
    retry_saved_publication(false, Retry::Restore);
}

#[test]
fn an_unpublished_saved_copy_checks_access_on_a_launch_retry() {
    retry_saved_publication(true, Retry::Restore);
}

#[test]
fn an_unpublished_saved_copy_keeps_newly_separate_projects_out_on_retry() {
    for launch in [false, true] {
        retry_saved_publication(launch, Retry::Separate);
    }
}

#[test]
fn an_unpublished_saved_copy_checks_ignored_files_in_its_commit_on_retry() {
    for launch in [false, true] {
        retry_saved_publication(launch, Retry::Ignore);
    }
}

#[test]
fn an_unpublished_saved_copy_can_be_reviewed_and_removed_without_publication() {
    for launch in [false, true] {
        retry_saved_publication(launch, Retry::Remove);
    }
}

#[test]
fn an_unpublished_saved_copy_checks_access_after_waiting_for_the_index() {
    for launch in [false, true] {
        retry_saved_publication(launch, Retry::ArchiveDuring);
    }
}

#[test]
fn an_unpublished_saved_copy_checks_project_boundaries_after_waiting_for_the_index() {
    for launch in [false, true] {
        retry_saved_publication(launch, Retry::SeparateDuring);
    }
}

#[test]
fn an_unchanged_retry_keeps_an_ignored_folder_when_its_tracked_file_was_excluded() {
    retry_with_saved_ignores(true);
}

#[test]
fn a_stopped_recovery_launch_stays_unpublished_after_waiting_for_the_index() {
    retry_saved_publication(true, Retry::StopDuring);
}

fn opened(pid: u32, path: &Path) -> bool {
    fs::read_dir(format!("/proc/{pid}/fd"))
        .unwrap()
        .flatten()
        .any(|fd| fs::read_link(fd.path()).is_ok_and(|dir| dir == path))
}

fn remove_stopped(peer: &mut UnixStream, project: &str, copy: &Value, staged: &Path) {
    let review = call(
        peer,
        json!({"op":"review-copies","type":"copy","project":project,"id":copy["id"]}),
    );
    assert_eq!(review["reply"], "copy-review", "{review}");
    let confirm = |decision: &Value| json!({"op":"remove-copies","confirmation":decision["confirmation"]});
    let discard = call(peer, confirm(&review));
    assert_eq!(discard["discard"], true, "{discard}");
    let removed = call(peer, confirm(&discard));
    assert_eq!(removed["reply"], "copies-removed", "{removed}");
    assert!(!staged.exists());
}

#[test]
fn stopping_the_caller_keeps_its_recovery_launch_private_after_waiting_for_the_index() {
    let dir = TempDir::new();
    let root = dir.0.join("Book");
    repo(&root);
    let (mut lever, mut peer, parent) = delegate_parent_in(&dir.0, Vec::new(), &root);
    let mut person = handshake(&lever.person);
    let project = open(&mut person, &root);
    wait_for_project(&mut person, &parent, &project);
    let point = record(&mut person, &project, &root);
    let hold = dir.0.join("hold-launch-catalog");
    fs::write(&hold, "copy").unwrap();
    let work = json!([launch(
        json!({"project":project,"instance":"fixture","request_id":"retry",
        "workspace":{"type":"copy","start":{"recovery-point":point}},"message":"Review"})
    )]);
    let turn = send_calls(&dir.0, &mut peer, &parent, work.clone());
    wait_until("the copy catalog", || dir.0.join("checking-launch-catalog").exists());
    let copy = copies(&mut person, &project)[0]["copy"].clone();
    let path = copy_path(&copy);
    let stop = json!({"op":"stop","thread":parent});
    assert_eq!(call(&mut person, stop.clone())["reply"], "ok");
    turn_events(&mut peer, &parent, turn);
    lever.kill_and_wait();
    fs::remove_file(hold).unwrap();
    let staged = path.with_file_name(format!(".preparing-{}", copy["id"].as_str().unwrap()));
    fs::rename(path, &staged).unwrap();
    fs::write(staged.join("unique"), "keep").unwrap();
    let restarted = start(&dir.0);
    let mut peer = handshake(&restarted.person);
    let mut person = handshake(&restarted.surface);
    let lock = root.join(".git/index.lock");
    fs::write(&lock, "").unwrap();
    let turn = send_calls(&dir.0, &mut peer, &parent, work);
    wait_until("the retry to wait for the source index", || {
        opened(restarted.pid(), &staged) && opened(restarted.pid(), &root.join(".git/objects"))
    });
    assert_eq!(call(&mut person, stop)["reply"], "ok");
    fs::remove_file(lock).unwrap();
    turn_events(&mut peer, &parent, turn);
    wait_until("the retry to let go of the copy", || !opened(restarted.pid(), &staged));
    assert!(!path.exists());
    assert_eq!(fs::read(staged.join("unique")).unwrap(), b"keep");
    assert_eq!(list(&mut person).len(), 2);
    remove_stopped(&mut person, &project, &copy, &staged);
}

#[test]
fn an_expired_recovery_point_stays_unpublished_after_waiting_for_the_index() {
    for launch in [false, true] {
        retry_saved_publication(launch, Retry::ExpireDuring);
    }
}

#[test]
fn an_unchanged_retry_keeps_a_file_ignored_only_in_the_saved_copy() {
    retry_with_saved_ignores(false);
}

fn retry_with_saved_ignores(exclude: bool) {
    let dir = TempDir::new();
    let root = dir.0.join("Book");
    repo(&root);
    fs::create_dir(root.join("docs")).unwrap();
    fs::write(root.join("docs/text"), "saved").unwrap();
    fs::write(root.join(".gitignore"), "docs/\n").unwrap();
    git(&root, &["add", "-f", "docs/text"]);
    let mut lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    let project = open(&mut peer, &root);
    let point = record(&mut peer, &project, &root);
    let mut work = json!({"op":"create-project-copy","project":project,"key":"prepare",
        "start":{"recovery-point":point}});
    if exclude {
        work["exclude"] = json!(["docs/text"]);
    } else {
        fs::remove_dir_all(root.join(".git")).unwrap();
        fs::write(root.join(".gitignore"), "").unwrap();
    }
    let ready = call(&mut peer, work.clone());
    assert_eq!(ready["reply"], "project-copy", "{ready}");
    let copy = &ready["copy"];
    let path = copy_path(copy);
    assert!(path.join("docs").is_dir());
    assert_eq!(path.join("docs/text").is_file(), !exclude);
    lever.kill_and_wait();
    let staged = path.with_file_name(format!(".preparing-{}", copy["id"].as_str().unwrap()));
    fs::rename(path, &staged).unwrap();
    let restarted = start(&dir.0);
    let retry = call(&mut handshake(&restarted.person), work);
    assert_eq!(retry["copy"]["id"], copy["id"], "{retry}");
    assert!(path.join("docs").is_dir());
    assert_eq!(path.join("docs/text").is_file(), !exclude);
    assert_eq!(fs::read(path.join(".gitignore")).unwrap(), b"docs/\n");
    let comparison = call(
        &mut handshake(&restarted.person),
        json!({"op":"integrate-copies","project":project,"action":{"type":"compare","copies":[copy["id"]]}}),
    );
    assert_eq!(comparison["type"], "compared", "{comparison}");
    assert_eq!(comparison["incomplete"], false, "{comparison}");
    assert_eq!(comparison["changes"], json!([]), "{comparison}");
}

enum Retry {
    Restore,
    Separate,
    Ignore,
    Remove,
    ArchiveDuring,
    SeparateDuring,
    StopDuring,
    ExpireDuring,
}

fn retry_saved_publication(launch: bool, retry: Retry) {
    let dir = TempDir::new();
    let root = dir.0.join("Book");
    let nested = root.join("Appendix");
    let waiting = matches!(
        retry,
        Retry::ArchiveDuring | Retry::SeparateDuring | Retry::StopDuring | Retry::ExpireDuring
    );
    if waiting || matches!(retry, Retry::Ignore) {
        repo(&root);
    }
    fs::create_dir_all(&nested).unwrap();
    fs::write(nested.join("text"), "separate").unwrap();
    fs::write(root.join("other"), "another").unwrap();
    fs::write(root.join("text"), "draft").unwrap();
    let mut lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    let project = open(&mut peer, &root);
    let point = record(&mut peer, &project, &root);
    if matches!(retry, Retry::Ignore) {
        fs::write(root.join(".git/info/exclude"), "other\n").unwrap();
    }
    fs::write(root.join("text"), "later").unwrap();
    let start_from = json!({"recovery-point":point});
    let work = if launch {
        request(
            json!({"project":project,"request_id":"prepare","instance":"fixture","message":"Read once",
        "workspace":{"type":"copy","start":start_from}}),
        )
    } else {
        json!({"op":"create-project-copy","project":project,"key":"prepare","start":start_from})
    };
    let hold = dir.0.join("hold-launch-catalog");
    if launch {
        fs::write(&hold, "copy").unwrap();
        fs::write(dir.0.join("record-parent"), "").unwrap();
        write_frame(&mut peer, &work).unwrap();
        wait_until("the copy catalog", || dir.0.join("checking-launch-catalog").exists());
    } else {
        let ready = call(&mut peer, work.clone());
        assert_eq!(ready["reply"], "project-copy", "{ready}");
    }
    let copy = copies(&mut handshake(&lever.surface), &project)[0]["copy"].clone();
    let path = copy_path(&copy);
    let staged = path.with_file_name(format!(".preparing-{}", copy["id"].as_str().unwrap()));
    lever.kill_and_wait();
    if launch {
        fs::remove_file(hold).unwrap();
    }
    fs::rename(path, &staged).unwrap();
    fs::write(staged.join("unique"), "keep").unwrap();
    let restarted = start(&dir.0);
    let mut peer = handshake(&restarted.person);
    let archive = |archived: bool| json!({"op":"archive","thread":point["thread"],"archived":archived});
    assert_eq!(call(&mut peer, archive(true))["reply"], "archived");
    let refused = call(&mut peer, work.clone());
    assert_eq!(refused["reply"], "error", "{refused}");
    assert!(refused.to_string().contains("recovery point"), "{refused}");
    assert!(!path.exists());
    assert_eq!(fs::read(staged.join("unique")).unwrap(), b"keep");
    assert!(!dir.0.join("parent-prompts").exists());
    if matches!(retry, Retry::Remove) {
        let ask = json!({"op":"review-copies","type":"copy","project":project,"id":copy["id"]});
        for changed in [true, false] {
            let review = call(&mut peer, ask.clone());
            assert_eq!(review["reply"], "copy-review", "{review}");
            assert!(
                review["copies"][0]["work"]["unique"]["paths"]
                    .as_array()
                    .unwrap()
                    .contains(&json!("unique"))
            );
            let confirm = |decision: &Value| json!({"op":"remove-copies","confirmation":decision["confirmation"]});
            let discard = call(&mut peer, confirm(&review));
            assert_eq!(discard["discard"], true, "{discard}");
            if changed {
                fs::write(staged.join("unique"), "revised").unwrap();
            }
            let result = call(&mut peer, confirm(&discard));
            if changed {
                assert_eq!(result["reply"], "error", "{result}");
                assert_eq!(fs::read(staged.join("unique")).unwrap(), b"revised");
            } else {
                assert_eq!(result["reply"], "copies-removed", "{result}");
                assert!(!staged.exists());
            }
            assert!(!path.exists());
        }
        if launch {
            assert_eq!(call(&mut peer, archive(false))["reply"], "archived");
            let retired = call(&mut peer, work);
            assert_eq!(retired["reply"], "error", "{retired}");
            assert!(retired.to_string().contains("no longer available"), "{retired}");
            assert!(!dir.0.join("parent-prompts").exists());
        }
        assert_eq!(fs::read(root.join("text")).unwrap(), b"later");
        return;
    }
    assert_eq!(call(&mut peer, archive(false))["reply"], "archived");
    if waiting {
        let mut other = handshake(&restarted.surface);
        let lock = root.join(".git/index.lock");
        fs::write(&lock, "").unwrap();
        write_frame(&mut peer, &work).unwrap();
        wait_until("the retry to wait for the source index", || {
            opened(restarted.pid(), &staged) && opened(restarted.pid(), &root.join(".git/objects"))
        });
        let review = call(
            &mut other,
            json!({"op":"review-copies","type":"copy","project":project,"id":copy["id"]}),
        );
        assert_eq!(review["reply"], "error", "{review}");
        match retry {
            Retry::ArchiveDuring => assert_eq!(call(&mut other, archive(true))["reply"], "archived"),
            Retry::SeparateDuring => assert_ne!(open(&mut other, &nested), project),
            Retry::StopDuring => {
                let stopped = call(&mut other, json!({"op":"stop-all"}));
                assert!(stopped["stopped"].as_array().unwrap().is_empty(), "{stopped}");
            }
            Retry::ExpireDuring => {
                let book = rusqlite::Connection::open(restarted.state.join("recovery.db")).unwrap();
                book.execute_batch("PRAGMA foreign_keys=ON").unwrap();
                assert_eq!(
                    book.execute("DELETE FROM points WHERE project=?1 AND id NOT LIKE 'c-%'", [&project])
                        .unwrap(),
                    1
                );
            }
            _ => unreachable!(),
        }
        fs::remove_file(lock).unwrap();
        let refused = read_until(&mut peer, |v| v.get("reply").is_some());
        wait_until("the retry to let go of the copy", || !opened(restarted.pid(), &staged));
        assert!(!path.exists(), "{refused}");
        assert_eq!(refused["reply"], "error", "{refused}");
        assert_eq!(fs::read(staged.join("unique")).unwrap(), b"keep");
        assert!(!dir.0.join("parent-prompts").exists());
        if matches!(retry, Retry::StopDuring) {
            assert!(refused["message"].as_str().unwrap().contains("stopped"), "{refused}");
            remove_stopped(&mut other, &project, &copy, &staged);
        }
        return;
    }
    match retry {
        Retry::Separate => {
            assert_ne!(open(&mut peer, &nested), project);
        }
        Retry::Ignore => {
            assert_eq!(git(&staged, &["show", "HEAD:Appendix/text"]), "separate");
            fs::remove_file(staged.join("Appendix/text")).unwrap();
            fs::write(root.join(".git/info/exclude"), "Appendix/text\n").unwrap();
        }
        _ => {}
    }
    if matches!(retry, Retry::Separate | Retry::Ignore) {
        let refused = call(&mut peer, work);
        assert_eq!(refused["reply"], "error", "{refused}");
        assert!(refused.to_string().contains("new request"), "{refused}");
        assert!(!path.exists());
        assert_eq!(fs::read(staged.join("unique")).unwrap(), b"keep");
        assert!(!dir.0.join("parent-prompts").exists());
        assert_eq!(fs::read(nested.join("text")).unwrap(), b"separate");
        return;
    }
    let receipt = call(&mut peer, work.clone());
    let id = if launch {
        &receipt["copy_id"]
    } else {
        &receipt["copy"]["id"]
    };
    assert_eq!(id, &copy["id"], "{receipt}");
    assert_eq!(fs::read(path.join("unique")).unwrap(), b"keep");
    assert_eq!(fs::read(path.join("text")).unwrap(), b"draft");
    assert_eq!(fs::read(root.join("text")).unwrap(), b"later");
    if launch {
        finished(&mut peer, receipt["thread_id"].as_str().unwrap());
    }
    assert_eq!(call(&mut peer, archive(true))["reply"], "archived");
    let published = call(&mut peer, work);
    let id = if launch {
        &published["copy_id"]
    } else {
        &published["copy"]["id"]
    };
    assert_eq!(id, &copy["id"], "{published}");
}

#[test]
fn a_recovery_point_survives_an_added_root_without_copying_newly_separate_projects() {
    let dir = TempDir::new();
    let root = dir.0.join("Book");
    let nested = root.join("Appendix");
    let notes = dir.0.join("Notes");
    let other = dir.0.join("Catalog");
    for folder in [&nested, &notes, &other] {
        fs::create_dir_all(folder).unwrap();
        fs::write(folder.join("text"), "outside").unwrap();
    }
    fs::write(root.join("text"), "draft").unwrap();
    let lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    let project = open(&mut peer, &root);
    let point = record(&mut peer, &project, &root);
    fs::write(root.join("text"), "later").unwrap();
    let catalog = open(&mut peer, &other);
    for (owner, path) in [(&project, &notes), (&catalog, &nested)] {
        let added = call(
            &mut peer,
            json!({"op":"add-project-folder","project":owner,"path":path}),
        );
        assert_eq!(added["reply"], "project-saved", "{added}");
    }
    assert_eq!(choices(&mut peer, &project, &root)[0]["point"], point);
    assert!(choices(&mut peer, &project, &notes).is_empty());
    assert!(choices(&mut peer, &catalog, &nested).is_empty());
    let made = call(
        &mut peer,
        json!({"op":"create-project-copy","project":project,"folder":root,
        "key":"earlier","start":{"recovery-point":point}}),
    );
    assert_eq!(made["reply"], "project-copy", "{made}");
    let copy = &made["copy"];
    assert_eq!(
        files(copy_path(copy)),
        std::collections::BTreeMap::from([("text".into(), b"draft".to_vec())])
    );
    assert_eq!(copy["exclusions"][0]["reason"], "not-kept");
    assert_eq!(fs::read(root.join("text")).unwrap(), b"later");
    assert_eq!(fs::read(nested.join("text")).unwrap(), b"outside");
}

#[test]
fn a_recovery_point_is_unavailable_to_another_project_with_the_same_folder_or_after_archiving() {
    let dir = TempDir::new();
    let book = dir.0.join("Book");
    let other = dir.0.join("Other");
    fs::create_dir(&book).unwrap();
    fs::create_dir(&other).unwrap();
    fs::write(book.join("draft"), "saved").unwrap();
    let lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    let project = open(&mut peer, &book);
    let point = record(&mut peer, &project, &book);
    fs::write(book.join("draft"), "later").unwrap();
    let second = open(&mut peer, &other);
    let added = call(
        &mut peer,
        json!({"op":"add-project-folder","project":second,"path":book}),
    );
    assert_eq!(added["reply"], "project-saved", "{added}");
    assert!(choices(&mut peer, &second, &book).is_empty());
    let launch = |owner: &str, start: &Value| {
        request(json!({
            "project":owner,"instance":"fixture","message":"Do not send",
            "workspace":{"type":"copy","folder":book,"start":{"recovery-point":start}}
        }))
    };
    for rejected in [
        launch(&second, &point),
        launch(&project, &json!({"thread":point["thread"],"turn":2})),
    ] {
        let refused = call(&mut peer, rejected);
        assert_eq!(refused["reply"], "error", "{refused}");
        assert!(refused.to_string().contains("recovery point"), "{refused}");
    }
    assert_eq!(
        call(
            &mut peer,
            json!({"op":"archive","thread":point["thread"],"archived":true})
        )["reply"],
        "archived"
    );
    assert!(choices(&mut peer, &project, &book).is_empty());
    let refused = call(&mut peer, launch(&project, &point));
    assert_eq!(refused["reply"], "error", "{refused}");
    assert!(refused.to_string().contains("recovery point"), "{refused}");
    assert!(copies(&mut peer, &project).is_empty());
    assert!(copies(&mut peer, &second).is_empty());
    assert_eq!(fs::read(book.join("draft")).unwrap(), b"later");
    assert_eq!(
        call(
            &mut peer,
            json!({"op":"archive","thread":point["thread"],"archived":false})
        )["reply"],
        "archived"
    );
    assert_eq!(list(&mut peer).len(), 1);
}

#[test]
fn recovery_point_launch_keeps_the_original_folders_current_harness_limits() {
    let dir = TempDir::new();
    let shelf = dir.0.join("Shelf");
    let root = shelf.join("Book");
    let desk = dir.0.join("desk");
    fs::create_dir_all(&root).unwrap();
    fs::create_dir(&desk).unwrap();
    fs::write(root.join("text"), "saved").unwrap();
    let lever = start_with_instances(&dir.0, vec![codex_instance("desk", "Desk", &desk)]);
    let mut peer = handshake(&lever.person);
    let project = open(&mut peer, &root);
    let point = record(&mut peer, &project, &root);
    fs::write(root.join("text"), "later").unwrap();
    let limit = call(
        &mut peer,
        json!({"op":"set-project-delegation","expected":[],
        "projects":[{"folder":shelf,"allowed":["fixture"]}]}),
    );
    assert_eq!(limit["reply"], "ok", "{limit}");
    let workspace = json!({"type":"copy","start":{"recovery-point":point}});
    let denied = call(
        &mut peer,
        request(json!({"project":project,"workspace":workspace,"instance":"desk","message":"Do not send"})),
    );
    assert_eq!(denied["reply"], "error", "{denied}");
    assert!(copies(&mut peer, &project).is_empty());
    let allowed = call(
        &mut peer,
        request(json!({"project":project,"workspace":workspace,"instance":"fixture","message":"Review"})),
    );
    assert_eq!(allowed["reply"], "thread-launched", "{allowed}");
    finished(&mut peer, allowed["thread_id"].as_str().unwrap());
    assert_eq!(
        fs::read(Path::new(allowed["cwd"].as_str().unwrap()).join("text")).unwrap(),
        b"saved"
    );
    assert_eq!(fs::read(root.join("text")).unwrap(), b"later");
}

#[test]
fn recovery_point_git_copy_has_one_clean_commit_with_saved_uncommitted_bytes_and_no_other_objects() {
    let dir = TempDir::new();
    let root = dir.0.join("Book");
    repo(&root);
    fs::write(root.join(".env"), "withheld").unwrap();
    fs::write(root.join(".gitattributes"), "text text eol=lf\n").unwrap();
    git(&root, &["add", "."]);
    git(&root, &["commit", "-m", "second"]);
    fs::write(root.join("text"), "staged").unwrap();
    git(&root, &["add", "text"]);
    fs::write(root.join("text"), "draft\r\n").unwrap();
    fs::write(root.join("idea"), "untracked").unwrap();
    fs::write(root.join("hidden-later"), "private").unwrap();
    fs::create_dir(root.join("module")).unwrap();
    fs::write(root.join("module/page"), "draft").unwrap();
    fs::remove_file(root.join("remove")).unwrap();
    let lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    let project = open(&mut peer, &root);
    let point = record(&mut peer, &project, &root);
    fs::write(root.join(".git/info/exclude"), "text\nhidden-later\n").unwrap();
    fs::remove_dir_all(root.join("module")).unwrap();
    fs::write(root.join("text"), "later").unwrap();
    fs::write(root.join("other"), "another turn").unwrap();
    git(&root, &["add", "."]);
    git(&root, &["commit", "-m", "later"]);
    let head = git(&root, &["rev-parse", "HEAD"]);
    git(
        &root,
        &["update-index", "--add", "--cacheinfo", &format!("160000,{head},module")],
    );
    let before = files(&root);
    let draft = call(
        &mut peer,
        json!({"op":"create-project-copy","project":project,"key":"earlier",
        "branch":"try-again","start":{"recovery-point":point}}),
    );
    assert_eq!(draft["reply"], "project-copy", "{draft}");
    let copy = &draft["copy"];
    let path = copy_path(copy);
    for reason in ["ignored", "submodule", "sensitive"] {
        assert!(
            copy["exclusions"]
                .as_array()
                .unwrap()
                .iter()
                .any(|entry| entry["reason"] == reason && entry["count"] == 1),
            "{copy}"
        );
    }
    assert!(!path.join("module").exists());
    assert!(!path.join("hidden-later").exists());
    assert_eq!(git(path, &["branch", "--show-current"]), "try-again");
    assert_eq!(git(path, &["rev-list", "--all", "--count"]), "1");
    assert_eq!(git(path, &["rev-parse", "HEAD"]), copy["git"]["base_revision"]);
    assert!(git(path, &["status", "--porcelain"]).is_empty());
    assert_eq!(git(path, &["ls-files"]), ".gitattributes\nidea\ntext");
    assert_eq!(fs::read(path.join("text")).unwrap(), b"draft\r\n");
    assert_eq!(git(path, &["show", "HEAD:idea"]), "untracked");
    let objects = git(
        path,
        &["cat-file", "--batch-all-objects", "--batch-check=%(objectname)"],
    );
    for source in ["HEAD", "HEAD:.env", "HEAD:text", "HEAD:other"] {
        assert!(!objects.contains(&git(&root, &["rev-parse", source])));
    }
    let launched = call(
        &mut peer,
        request(json!({"project":project,"instance":"fixture",
        "workspace":{"type":"existing_copy","id":copy["id"]},"message":"Review this revision"})),
    );
    assert_eq!(launched["reply"], "thread-launched", "{launched}");
    assert_eq!(launched["cwd"], json!(path));
    finished(&mut peer, launched["thread_id"].as_str().unwrap());
    assert_eq!(files(&root), before);
}
