mod delegates;
mod forks;
mod ownership;
mod recovery;
mod sides;

use super::*;
use crate::projects::copies::{git, repo};
use std::os::unix::fs::symlink;

fn set_limits(peer: &mut UnixStream, old: &Value, new: &Value) {
    let saved = call(
        peer,
        json!({"op":"set-project-delegation","expected":old,"projects":new}),
    );
    assert_eq!(saved["reply"], "ok", "{saved}");
}

fn launch_copy_parent(
    dir: &Path,
    instances: Vec<Value>,
    shelf: &Path,
    root: &Path,
) -> (RunningLever, UnixStream, String, String, PathBuf) {
    fs::create_dir_all(shelf).unwrap();
    repo(root);
    fs::write(dir.join("full"), "").unwrap();
    let lever = start_with_instances(dir, instances);
    let mut peer = handshake(&lever.person);
    open(&mut peer, shelf);
    let project = open(&mut peer, root);
    let (parent, path) = launch_in_copy(&mut peer, &project);
    (lever, peer, project, parent, path)
}

fn launch_in_copy(peer: &mut UnixStream, project: &str) -> (String, PathBuf) {
    let receipt = call(
        peer,
        request(json!({
            "project": project,
            "request_id": "copy-parent",
            "instance": "fixture",
            "workspace": {"type": "copy", "branch": "edition"},
            "message": "Inspect the copy"
        })),
    );
    assert_eq!(receipt["reply"], "thread-launched", "{receipt}");
    let parent = receipt["thread_id"].as_str().unwrap().to_owned();
    let path = PathBuf::from(receipt["copy_path"].as_str().unwrap());
    finished(peer, &parent);
    (parent, path)
}

fn turn_done(peer: &mut UnixStream, thread: &str, turn: usize) -> Value {
    wait_until("the child turn to settle", || {
        resume(peer, thread)["turns"]
            .as_array()
            .and_then(|turns| turns.get(turn - 1))
            .is_some_and(|t| t["state"] != "working")
    });
    resume(peer, thread)["turns"][turn - 1].clone()
}

fn turn_count(peer: &mut UnixStream, thread: &str) -> usize {
    resume(peer, thread)["turns"].as_array().unwrap().len()
}

fn copies(peer: &mut UnixStream, project: &str) -> Vec<Value> {
    let result = call(peer, json!({"op":"project-copies","project":project}));
    assert_eq!(result["reply"], "project-copies", "{result}");
    result["copies"].as_array().unwrap().clone()
}

fn prepared(peer: &mut UnixStream, project: &str) -> Value {
    let reply = call(
        peer,
        json!({"op":"create-project-copy","project":project,"key":"draft"}),
    );
    assert_eq!(reply["reply"], "project-copy", "{reply}");
    reply["copy"].clone()
}

fn copy_path(copy: &Value) -> &Path {
    Path::new(copy["working"]["path"].as_str().unwrap())
}

fn assert_unowned(lever: &RunningLever, thread: &str) {
    let db = rusqlite::Connection::open(lever.database()).unwrap();
    let owner: Option<String> = db
        .query_row("SELECT copy_id FROM threads WHERE id=?1", [thread], |r| r.get(0))
        .unwrap();
    assert!(owner.is_none());
}

fn observed(dir: &Path) -> Vec<Value> {
    fs::read_to_string(dir.join("observed-folders"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[test]
fn image_generation_checks_the_copy_and_its_original_folder_for_the_thread() {
    let dir = TempDir::new();
    let root = dir.0.join("Book");
    fs::create_dir(&root).unwrap();
    let lever = start(&dir.0);
    let mut person = handshake(&lever.person);
    let project = open(&mut person, &root);
    let receipt = call(
        &mut person,
        request(json!({"project":project,"instance":"fixture","workspace":{"type":"copy"}})),
    );
    assert_eq!(receipt["reply"], "thread-launched", "{receipt}");
    let source_limit = json!({"folder":root,"image_generation":{"mode":"off"}});
    let copy_limit = json!({"folder":receipt["cwd"],"image_generation":{"mode":"allow","harnesses":["fixture"]}});
    let saved = call(
        &mut person,
        json!({"op":"set-project-capabilities","expected":[],"projects":[source_limit,copy_limit]}),
    );
    assert_eq!(saved["reply"], "capability-status", "{saved}");
    let query = json!({"op":"project-capability-status","scope":{"thread":receipt["thread_id"]},"instance":"fixture"});
    let route = call(&mut person, query.clone());
    assert_eq!(route["reply"], "project-capability-status", "{route}");
    assert_eq!(route["folder"], receipt["cwd"]);
    assert_eq!(route["inherited"], json!([source_limit]));
    assert_eq!(route["effective"], json!({"mode":"off"}));
    assert_eq!(route["state"], "off");
    assert!(route.get("resolved").is_none());
    fs::rename(&root, dir.0.join("original")).unwrap();
    fs::create_dir(&root).unwrap();
    let denied = call(&mut person, query);
    assert_eq!(denied["code"], "project-error", "{denied}");
}

#[test]
fn a_launch_in_a_copy_can_name_the_commit_to_compare_with() {
    let dir = TempDir::new();
    let root = dir.0.join("Book");
    let first = repo(&root);
    fs::write(root.join("text"), "second").unwrap();
    git(&root, &["commit", "-am", "second"]);
    let lever = start(&dir.0);
    let mut person = handshake(&lever.person);
    let project = open(&mut person, &root);
    let launch = |commit: &str| {
        request(json!({"project":project,"instance":"fixture",
            "workspace":{"type":"copy","compare_with":commit}}))
    };
    let refused = call(&mut person, launch(&first[..7]));
    assert_eq!(refused["code"], "invalid-request", "{refused}");
    let launched = call(&mut person, launch(&first));
    assert_eq!(launched["reply"], "thread-launched", "{launched}");
    let path = Path::new(launched["cwd"].as_str().unwrap());
    assert_eq!(git(path, &["diff", "--name-only", "lever-base", "HEAD"]), "text");
    assert_eq!(copies(&mut person, &project).len(), 1);
}

#[test]
fn ordinary_launch_uses_the_chosen_root_and_probes_opens_and_prompts_in_the_copy() {
    let dir = TempDir::new();
    let book = dir.0.join("Book");
    let notes = dir.0.join("Notes");
    fs::create_dir(&book).unwrap();
    fs::create_dir(&notes).unwrap();
    fs::write(dir.0.join("record-folders"), "").unwrap();
    fs::write(book.join("text"), "book").unwrap();
    fs::write(notes.join("text"), "local edits").unwrap();
    fs::write(notes.join("private"), "skip").unwrap();
    fs::write(notes.join(".env"), "omit").unwrap();
    let mut lever = start(&dir.0);
    let mut peer = handshake(&lever.surface);
    let project = open(&mut peer, &book);
    let added = call(
        &mut peer,
        json!({"op":"add-project-folder","project":project,"path":notes}),
    );
    assert_eq!(added["reply"], "project-saved", "{added}");
    let args = request(
        json!({"project":"Book","request_id":"once","instance":"fixture","title":"Notes review",
        "workspace":{"type":"copy","folder":notes,"exclude":["private"]},"message":"Check the notes"}),
    );
    let receipt = call(&mut peer, args.clone());
    assert_eq!(receipt["reply"], "thread-launched", "{receipt}");
    assert_eq!(receipt["project_id"], project);
    assert_eq!(receipt["copy_start"], "current");
    assert_eq!(receipt["copy_source"], json!(notes));
    assert_eq!(receipt["cwd"], receipt["copy_path"]);
    assert_eq!(receipt["copy_exclusions"], json!({"requested":1,"sensitive":1}));
    let id = receipt["thread_id"].as_str().unwrap();
    let path = Path::new(receipt["copy_path"].as_str().unwrap());
    assert_eq!(
        path,
        lever.state.join("copies").join(receipt["copy_id"].as_str().unwrap())
    );
    assert!(!path.join("private").exists());
    assert!(!path.join(".env").exists());
    assert_eq!(fs::read_to_string(path.join("text")).unwrap(), "local edits");
    let record = finished(&mut peer, id);
    assert_eq!(record["title"], "Notes review");
    assert_eq!(record["turns"][0]["message"], "Check the notes");
    assert!(record["turns"][0].get("changes").is_none(), "{record}");
    let db = rusqlite::Connection::open(lever.database()).unwrap();
    let captured: i64 = db
        .query_row("SELECT count(*) FROM turn_changes", [], |r| r.get(0))
        .unwrap();
    assert_eq!(captured, 0);
    for view in [&record, &list(&mut peer)[0]] {
        for field in ["copy_id", "copy_path", "cwd", "copy_source"] {
            assert_eq!(view[field], receipt[field], "{view}");
        }
    }
    let folders = observed(&dir.0);
    assert!(folders.contains(&json!(["config/read", null, path])), "{folders:?}");
    for method in ["thread/start", "turn/start"] {
        assert!(folders.contains(&json!([method, id, path])), "{folders:?}");
    }
    assert!(
        folders.iter().all(|f| f[2] != json!(notes) && f[2] != json!(book)),
        "{folders:?}"
    );
    fs::write(path.join("text"), "unique work").unwrap();
    fs::write(notes.join("text"), "intervening edit").unwrap();
    lever.kill_and_wait();
    let restarted = start(&dir.0);
    let mut peer = handshake(&restarted.person);
    let same = call(&mut peer, args.clone());
    assert_eq!(same["thread_id"], id, "{same}");
    assert_eq!(same["title"], "Notes review");
    assert_eq!(same["state"], "done");
    assert_eq!(same["copy_path"], receipt["copy_path"]);
    let mut conflict = args.clone();
    conflict["workspace"]["folder"] = json!(book);
    assert_eq!(call(&mut peer, conflict)["reply"], "error");
    assert_eq!(copies(&mut peer, &project).len(), 1);
    assert_eq!(list(&mut peer).len(), 1);
    assert_eq!(observed(&dir.0), folders);
    assert_eq!(call(&mut peer, json!({"op":"delete","thread":id}))["reply"], "deleted");
    assert_eq!(call(&mut peer, args)["reply"], "error");
    let existing = request(json!({"project":project,"workspace":{"type":"existing_copy","path":path}}));
    let recovered = call(&mut peer, existing.clone());
    assert_eq!(recovered["reply"], "thread-launched", "{recovered}");
    assert_eq!(recovered["copy_id"], receipt["copy_id"]);
    assert_ne!(recovered["thread_id"], receipt["thread_id"]);
    assert_eq!(call(&mut peer, existing)["reply"], "error");
    assert_eq!(fs::read_to_string(path.join("text")).unwrap(), "unique work");
    assert_eq!(fs::read_to_string(notes.join("text")).unwrap(), "intervening edit");
    assert_eq!(fs::read_to_string(book.join("text")).unwrap(), "book");
}

#[test]
fn git_launch_preserves_current_work_and_clean_starts_without_modifying_the_original() {
    let dir = TempDir::new();
    let root = dir.0.join("Book");
    let original = repo(&root);
    git(&root, &["branch", "edition"]);
    git(&root, &["update-ref", "refs/remotes/origin/main", &original]);
    git(
        &root,
        &["symbolic-ref", "refs/remotes/origin/HEAD", "refs/remotes/origin/main"],
    );
    fs::write(root.join("text"), "next").unwrap();
    git(&root, &["commit", "-am", "next"]);
    fs::write(root.join("text"), "staged").unwrap();
    git(&root, &["add", "text"]);
    fs::write(root.join("text"), "unstaged").unwrap();
    fs::write(root.join("draft"), "current").unwrap();
    let before = git(&root, &["status", "--porcelain"]);
    let refs = git(&root, &["show-ref"]);
    let lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    let project = open(&mut peer, &root);
    for (options, text) in [
        (json!({"type":"copy","branch":"trial"}), "unstaged"),
        (json!({"type":"copy","base_ref":"HEAD","branch":"new"}), "next"),
        (json!({"type":"copy","start":{"revision":original}}), "original"),
        (json!({"type":"copy","base_ref":"edition"}), "original"),
        (json!({"type":"copy","start_from_origin":true}), "original"),
    ] {
        let reply = call(
            &mut peer,
            request(json!({"cwd":root,"workspace":options,"message":"Review"})),
        );
        assert_eq!(reply["reply"], "thread-launched", "{reply}");
        let id = reply["thread_id"].as_str().unwrap();
        let path = Path::new(reply["cwd"].as_str().unwrap());
        assert_eq!(finished(&mut peer, id)["copy_branch"], reply["copy_branch"]);
        assert_eq!(reply["copy_branch"], git(path, &["branch", "--show-current"]));
        assert_eq!(fs::read_to_string(path.join("text")).unwrap(), text);
        if text == "unstaged" {
            assert_eq!(reply["copy_branch"], "trial");
            assert_eq!(git(path, &["show", ":text"]), "staged");
            assert!(path.join("draft").exists());
            git(path, &["commit", "-am", "unique"]);
            let tip = git(path, &["rev-parse", "HEAD"]);
            assert_eq!(call(&mut peer, json!({"op":"delete","thread":id}))["reply"], "deleted");
            assert_eq!(git(path, &["rev-parse", "HEAD"]), tip);
        } else {
            assert!(!path.join("draft").exists());
            assert!(git(path, &["status", "--porcelain"]).is_empty());
        }
    }
    for options in [
        json!({"type":"copy","branch":"trial"}),
        json!({"type":"copy","branch":"main"}),
        json!({"type":"copy","base_ref":"absent"}),
        json!({"type":"copy","base_ref":"HEAD","start_from_origin":true}),
    ] {
        let denied = call(
            &mut peer,
            request(json!({"project":project,"workspace":options,"message":"Never"})),
        );
        assert_eq!(denied["reply"], "error", "{denied}");
    }
    assert_eq!(copies(&mut peer, &project).len(), 5);
    assert_eq!(list(&mut peer).len(), 4);
    assert_eq!(git(&root, &["status", "--porcelain"]), before);
    assert_eq!(git(&root, &["show-ref"]), refs);
}

#[test]
fn existing_copy_requires_the_project_exact_path_both_identities_and_no_other_owner() {
    let dir = TempDir::new();
    let book = dir.0.join("Book");
    let other = dir.0.join("Other");
    fs::create_dir(&book).unwrap();
    fs::create_dir(&other).unwrap();
    let lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    let project = open(&mut peer, &book);
    let other_project = open(&mut peer, &other);
    let copy = prepared(&mut peer, &project);
    let path = copy_path(&copy);
    let id = &copy["id"];
    let alias = dir.0.join("alias");
    symlink(path, &alias).unwrap();
    for args in [
        json!({"project":project,"workspace":{"type":"existing_copy","path":book}}),
        json!({"project":project,"workspace":{"type":"existing_copy","path":alias}}),
        json!({"project":project,"workspace":{"type":"existing_copy","path":other.join(id.as_str().unwrap())}}),
        json!({"project":project,"workspace":{"type":"existing_copy","id":id,"path":path}}),
        json!({"project":other_project,"workspace":{"type":"existing_copy","id":id}}),
        json!({"cwd":other,"workspace":{"type":"existing_copy","path":path}}),
    ] {
        let denied = call(&mut peer, request(args));
        assert_eq!(denied["reply"], "error", "{denied}");
    }
    let launch = request(json!({"project":project,"workspace":{"type":"existing_copy","id":id},"request_id":"use"}));
    for affected in [path, book.as_path()] {
        let saved = dir.0.join("saved");
        fs::rename(affected, &saved).unwrap();
        assert_eq!(call(&mut peer, launch.clone())["reply"], "error");
        symlink(&saved, affected).unwrap();
        assert_eq!(call(&mut peer, launch.clone())["reply"], "error");
        fs::remove_file(affected).unwrap();
        fs::create_dir(affected).unwrap();
        assert_eq!(call(&mut peer, launch.clone())["reply"], "error");
        fs::remove_dir(affected).unwrap();
        fs::rename(&saved, affected).unwrap();
    }
    assert!(list(&mut peer).is_empty());
    assert!(!dir.0.join("opened").exists());
    let idle = call(&mut peer, launch.clone());
    assert_eq!(idle["reply"], "thread-launched", "{idle}");
    assert_eq!(idle["copy_id"], *id);
    assert_eq!(idle, call(&mut peer, launch.clone()));
    let archive = |archived: bool| json!({"op":"archive","thread":idle["thread_id"],"archived":archived});
    assert_eq!(call(&mut peer, archive(true))["reply"], "archived");
    assert_eq!(call(&mut peer, launch.clone())["reply"], "error");
    let second = request(json!({"project":project,"workspace":{"type":"existing_copy","id":id}}));
    assert_eq!(call(&mut peer, second)["reply"], "error");
    assert_eq!(call(&mut peer, archive(false))["reply"], "archived");
    assert_eq!(idle, call(&mut peer, launch.clone()));
    fs::rename(path, dir.0.join("old")).unwrap();
    fs::create_dir(path).unwrap();
    assert_eq!(call(&mut peer, launch)["reply"], "error");
    let page = copies(&mut peer, &project);
    assert_eq!(page.len(), 1);
    assert_eq!(page[0]["working_available"], false);
    assert_eq!(list(&mut peer).len(), 1);
}

#[test]
fn a_direct_thread_can_undo_a_move_until_another_thread_claims_the_copy() {
    let dir = TempDir::new();
    let root = dir.0.join("Book");
    fs::create_dir(&root).unwrap();
    let lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    let project = open(&mut peer, &root);
    let copy = prepared(&mut peer, &project);
    let path = copy_path(&copy);
    let direct = send_in_mode(&mut peer, path, "read-only", "Read draft");
    let from = json!({"project":null,"cwd":path});
    let to = json!({"project":null,"cwd":dir.0});
    let movement = json!({"op":"move-to-project","thread":direct,"turns":1,"from":from,"to":to});
    let undo = json!({"op":"move-to-project","thread":direct,"turns":1,"from":to,"to":from});
    let moved = call(&mut peer, movement.clone());
    assert_eq!(moved["reply"], "project-saved", "{moved}");
    let restored = call(&mut peer, undo.clone());
    assert_eq!(restored["reply"], "project-saved", "{restored}");
    let record = resume(&mut peer, &direct);
    assert_eq!(record["cwd"], json!(path));
    assert_eq!(record["copy_id"], copy["id"]);
    assert_unowned(&lever, &direct);
    assert_eq!(call(&mut peer, movement)["reply"], "project-saved");
    let claim = request(json!({"project":project,"workspace":{"type":"existing_copy","id":copy["id"]}}));
    let claimed = call(&mut peer, claim);
    assert_eq!(claimed["copy_id"], copy["id"], "{claimed}");
    let alias = dir.0.join("Alias");
    symlink(path, &alias).unwrap();
    fs::create_dir(path.join("Notes")).unwrap();
    for cwd in [path, &alias, &alias.join("Notes")] {
        let mut denied = undo.clone();
        denied["to"]["cwd"] = json!(cwd);
        assert_eq!(call(&mut peer, denied)["code"], "project-error");
    }
    assert_eq!(resume(&mut peer, &direct)["cwd"], json!(dir.0));
}

#[test]
fn project_folder_recovery_cannot_move_a_project_inside_a_claimed_copy() {
    let dir = TempDir::new();
    let root = dir.0.join("Book");
    let edition = dir.0.join("Edition");
    fs::create_dir(&root).unwrap();
    fs::create_dir(&edition).unwrap();
    let lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    let id = open(&mut peer, &root);
    let project = open(&mut peer, &edition);
    let direct = send_in_mode(&mut peer, &edition, "read-only", "Read edition");
    wait_for_project(&mut peer, &direct, &project);
    let copy = prepared(&mut peer, &id);
    let path = copy_path(&copy);
    let launch = request(json!({"project":id,"workspace":{"type":"existing_copy","id":copy["id"]}}));
    assert_eq!(call(&mut peer, launch)["copy_id"], copy["id"]);
    let nested = path.join("Notes");
    fs::create_dir(&nested).unwrap();
    let identity = |path: &Path| crowbar_protocol::lever::DirectoryIdentity::at(path).unwrap();
    for target in [path, &nested] {
        let change = json!({"op":"recover-project-folder","project":project,
            "path":edition,"identity":identity(&edition),
            "action":{"kind":"change","path":target,"identity":identity(target)}});
        let refused = call(&mut peer, change);
        assert_eq!(refused["code"], "project-error", "{refused}");
        assert_eq!(resume(&mut peer, &direct)["cwd"], json!(edition));
    }
}

#[test]
fn moving_out_of_a_managed_copy_releases_it_and_undo_requires_the_same_available_copy() {
    let dir = TempDir::new();
    let root = dir.0.join("Book");
    let edition = dir.0.join("Edition");
    fs::create_dir(&root).unwrap();
    fs::create_dir(&edition).unwrap();
    let lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    let project = open(&mut peer, &root);
    let destination = open(&mut peer, &edition);
    let copy = prepared(&mut peer, &project);
    let path = copy_path(&copy);
    fs::write(path.join("draft"), "unique work").unwrap();
    let launch =
        request(json!({"project":project,"request_id":"opening","workspace":{"type":"existing_copy","id":copy["id"]}}));
    let idle = call(&mut peer, launch.clone());
    assert_eq!(idle["copy_id"], copy["id"], "{idle}");
    let id = idle["thread_id"].as_str().unwrap();
    let projects = call(&mut peer, json!({"op":"projects"}));
    let identities = |id: &str| {
        projects["projects"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["id"] == id)
            .unwrap()["folder_identities"]
            .clone()
    };
    let from = json!({"project":project,"cwd":path,"folder_identity":identities(&project)});
    let to = json!({"project":destination,"cwd":edition,"folder_identity":identities(&destination)[edition.to_str().unwrap()]});
    let movement = json!({"op":"move-to-project","thread":id,"turns":0,"from":from,"to":to});
    let undo = json!({"op":"move-to-project","thread":id,"turns":0,"from":to,"to":from});
    let moved = call(&mut peer, movement.clone());
    assert_eq!(moved["reply"], "project-saved", "{moved}");
    let record = resume(&mut peer, id);
    assert_eq!(record["cwd"], json!(edition));
    assert!(record.get("copy_id").is_none(), "{record}");
    assert_eq!(call(&mut peer, launch.clone())["reply"], "error");
    let old = dir.0.join("saved");
    fs::rename(path, &old).unwrap();
    fs::create_dir(path).unwrap();
    assert_eq!(call(&mut peer, undo.clone())["code"], "project-error");
    fs::remove_dir(path).unwrap();
    fs::rename(&old, path).unwrap();
    let restored = call(&mut peer, undo.clone());
    assert_eq!(restored["reply"], "project-saved", "{restored}");
    assert_eq!(resume(&mut peer, id)["copy_id"], copy["id"]);
    assert_eq!(call(&mut peer, launch.clone()), idle);
    assert_eq!(call(&mut peer, movement)["reply"], "project-saved");
    let mut other = launch;
    other["request_id"] = json!("another");
    let claimed = call(&mut peer, other);
    assert_eq!(claimed["copy_id"], copy["id"], "{claimed}");
    assert_ne!(claimed["thread_id"], id);
    assert_eq!(call(&mut peer, undo)["code"], "project-error");
    let sent = call(
        &mut peer,
        json!({"op":"send","thread":id,"text":"Continue the edition"}),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
    let continued = finished(&mut peer, id);
    assert_eq!(continued["cwd"], json!(edition));
    wait_for_project(&mut peer, id, &destination);
    assert_eq!(fs::read(path.join("draft")).unwrap(), b"unique work");
    assert!(!edition.join("draft").exists());
}

#[test]
fn an_existing_copy_with_a_direct_thread_becomes_available_only_after_the_thread_moves() {
    let dir = TempDir::new();
    let root = dir.0.join("Book");
    fs::create_dir(&root).unwrap();
    let lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    let project = open(&mut peer, &root);
    let copy = prepared(&mut peer, &project);
    let path = copy_path(&copy);
    fs::write(path.join("draft"), "unique work").unwrap();
    let launch =
        request(json!({"project":project,"request_id":"use","workspace":{"type":"existing_copy","id":copy["id"]}}));
    let move_to_root = |thread: &str| json!({"op":"make-project","thread":thread,"path":root});
    let nested = path.join("Notes");
    fs::create_dir(&nested).unwrap();
    let alias = dir.0.join("Reader");
    symlink(path, &alias).unwrap();
    for cwd in [path, &nested, &alias, &alias.join("Notes")] {
        let direct = send_in_mode(&mut peer, cwd, "read-only", "Read draft");
        let denied = call(&mut peer, launch.clone());
        assert_eq!(denied["reply"], "error", "{denied}");
        assert_eq!(call(&mut peer, move_to_root(&direct))["reply"], "project-made");
    }
    assert_eq!(list(&mut peer).len(), 4);
    let accepted = call(&mut peer, launch.clone());
    assert_eq!(accepted["copy_id"], copy["id"], "{accepted}");
    let id = accepted["thread_id"].as_str().unwrap();
    assert_eq!(call(&mut peer, move_to_root(id))["reply"], "project-made");
    let moved = resume(&mut peer, id);
    assert_eq!(moved["cwd"], json!(root));
    assert!(moved.get("copy_id").is_none());
    assert_eq!(call(&mut peer, launch.clone())["reply"], "error");
    let mut recover = launch;
    recover["request_id"] = json!("recover");
    let recovered = call(&mut peer, recover);
    assert_eq!(recovered["copy_id"], copy["id"], "{recovered}");
    assert_ne!(recovered["thread_id"], id);
    assert_eq!(fs::read(path.join("draft")).unwrap(), b"unique work");
    assert!(!root.join("draft").exists());
}

pub(super) fn approval(peer: &mut UnixStream, title: &str, shown: &[&str]) -> Value {
    let card = read_until(peer, |v| {
        (v["event"] == "request" && v["state"] == "waiting") || matches!(v["event"].as_str(), Some("failed" | "done"))
    });
    assert_eq!(card["title"], title, "{card}");
    let detail = card["detail"].as_str().unwrap();
    for text in shown {
        assert!(detail.contains(text), "missing {text} in {detail}");
    }
    assert!(!detail.contains("request_id"));
    card["request"].clone()
}

pub(super) fn answer(peer: &mut UnixStream, parent: &str, card: &Value, choice: &str) -> Value {
    call(
        peer,
        json!({"op":"answer","thread":parent,"request":card,"answer":choice}),
    )
}

#[test]
fn a_limited_caller_needs_permission_to_prepare_and_to_start_in_the_actual_copy() {
    for action in [
        "decline-preparation",
        "decline-launch",
        "replace",
        "occupy",
        "stop",
        "approve",
    ] {
        let dir = TempDir::new();
        let root = dir.0.join("Book");
        repo(&root);
        fs::write(root.join(".env"), "skip").unwrap();
        fs::write(root.join("draft"), "omit").unwrap();
        let lever = start(&dir.0);
        let mut peer = handshake(&lever.person);
        let mut person = handshake(&lever.surface);
        let project = open(&mut peer, &root);
        let parent = send_in_mode(&mut peer, &root, "workspace-write", "Private conversation");
        let named = call(
            &mut person,
            json!({"op":"rename","thread":parent,"title":"Book review"}),
        );
        assert_eq!(named["reply"], "ok", "{named}");
        wait_for_project(&mut person, &parent, &project);
        let args = json!({"project":project,"workspace":{"type":"copy","branch":"proof","exclude":["draft"]},
            "message":"Read page one","request_id":"check","instance":"fixture","mode":"read-only","effort":"high"});
        let mut n = send_calls(&dir.0, &mut peer, &parent, json!([launch(args.clone())]));
        let card = approval(
            &mut peer,
            "Prepare a separate project copy?",
            &[
                root.to_str().unwrap(),
                "Current work",
                "New branch    proof",
                "Exclude    draft",
                "Read page one",
            ],
        );
        assert!(copies(&mut person, &project).is_empty());
        assert!(!lever.state.join("copies").exists());
        if action == "decline-preparation" {
            assert_eq!(answer(&mut person, &parent, &card, "no")["reply"], "ok");
            assert!(tool_results(&mut peer, &parent, n)["replies"][0]["error"].is_string());
            assert!(!lever.state.join("copies").exists());
            assert_eq!(list(&mut person).len(), 1);
            continue;
        }
        assert_eq!(answer(&mut person, &parent, &card, "once")["reply"], "ok");
        let mut card = approval(
            &mut peer,
            "Start an independent thread?",
            &[
                root.to_str().unwrap(),
                "Git branch    proof",
                "sensitive names",
                "requested exclusions",
                "Fixture (fixture)",
                "Effort    high",
                "read-only",
                "Read page one",
            ],
        );
        let page = copies(&mut person, &project);
        assert_eq!(page.len(), 1);
        let copy = &page[0]["copy"];
        let path = copy_path(copy);
        let requests = resume(&mut person, &parent);
        assert!(requests.to_string().contains(path.to_str().unwrap()), "{requests}");
        assert_eq!(list(&mut person).len(), 1);
        fs::write(path.join("unique"), "keep").unwrap();
        match action {
            "decline-launch" => {
                assert_eq!(answer(&mut person, &parent, &card, "no")["reply"], "ok");
                assert!(tool_results(&mut peer, &parent, n)["replies"][0]["error"].is_string());
                assert_eq!(list(&mut person).len(), 1);
                n = send_calls(&dir.0, &mut peer, &parent, json!([launch(args.clone())]));
                card = approval(
                    &mut peer,
                    "Start an independent thread?",
                    &[path.to_str().unwrap(), "Read page one"],
                );
            }
            "occupy" => {
                let alias = dir.0.join("Reader");
                symlink(path, &alias).unwrap();
                let direct = call(&mut person, json!({"op":"send","cwd":alias,"text":"Check this copy"}));
                assert_eq!(direct["reply"], "error", "{direct}");
                fs::remove_file(&alias).unwrap();
                symlink(&root, &alias).unwrap();
                send_in_mode(&mut person, &alias, "read-only", "Check the original");
                fs::remove_file(&alias).unwrap();
                symlink(path, &alias).unwrap();
            }
            "replace" => {
                fs::rename(path, dir.0.join("saved")).unwrap();
                fs::create_dir(path).unwrap();
            }
            "stop" => {
                assert_eq!(call(&mut person, json!({"op":"stop","thread":parent}))["reply"], "ok");
                assert_eq!(answer(&mut person, &parent, &card, "once")["reply"], "error");
                turn_events(&mut peer, &parent, n);
                assert_eq!(list(&mut person).len(), 1);
                assert_eq!(fs::read(path.join("unique")).unwrap(), b"keep");
                continue;
            }
            _ => {}
        }
        assert_eq!(answer(&mut person, &parent, &card, "once")["reply"], "ok");
        let replies = tool_results(&mut peer, &parent, n);
        let receipt = &replies["replies"][0];
        if action == "occupy" {
            assert!(receipt["error"].is_string(), "{replies}");
            assert_eq!(list(&mut person).len(), 2);
            assert_eq!(fs::read(path.join("unique")).unwrap(), b"keep");
        } else if action == "replace" {
            assert!(receipt["error"].is_string(), "{replies}");
            assert_eq!(list(&mut person).len(), 1);
            assert_eq!(fs::read(dir.0.join("saved/unique")).unwrap(), b"keep");
        } else {
            assert_eq!(receipt["copy_id"], copy["id"], "{replies}");
            let record = finished(&mut person, receipt["thread_id"].as_str().unwrap());
            assert_eq!(record["turns"][0]["origin"], "launch");
            assert_eq!(record["turns"][0]["message"], args["message"]);
            assert_eq!(record["turns"][0]["sender"]["thread"], parent);
            assert_eq!(record["turns"][0]["sender"]["title"], "Book review");
            assert!(!record.to_string().contains("Private conversation"));
            assert_eq!(fs::read(path.join("unique")).unwrap(), b"keep");
        }
        assert_eq!(copies(&mut person, &project).len(), 1);
    }
}

#[test]
fn a_copy_is_a_project_member_with_its_own_session_and_retry_scope_even_after_restart() {
    let dir = TempDir::new();
    let root = dir.0.join("Book");
    repo(&root);
    let (mut lever, mut peer, parent) = delegate_parent_in(&dir.0, Vec::new(), &root);
    let project = open(&mut peer, &root);
    wait_for_project(&mut peer, &parent, &project);
    let private = dir.0.join("Other");
    fs::create_dir(&private).unwrap();
    let other = open(&mut peer, &private);
    let args = json!({"project":project,"request_id":"retry","workspace":{"type":"copy"},"message":"Read chapter one"});
    let first = send_calls(
        &dir.0,
        &mut peer,
        &parent,
        json!([
            {"name":"launch_thread","caller":"worker","arguments":args},
            launch(json!({"project":other,"workspace":{"type":"copy"}})),
            launch(args.clone()),launch(args.clone())
        ]),
    );
    let result = tool_results(&mut peer, &parent, first);
    let replies = &result["replies"];
    assert!(replies[0]["error"].is_string(), "{result}");
    assert!(replies[1]["error"].is_string(), "{result}");
    assert!(!result.to_string().contains("Other"));
    let receipt = &replies[2];
    assert_eq!(receipt["project_id"], project, "{result}");
    assert_eq!(receipt["copy_id"], replies[3]["copy_id"]);
    let id = receipt["thread_id"].as_str().unwrap();
    assert_ne!(id, parent);
    let record = finished(&mut peer, id);
    assert!(!record.to_string().contains("Private parent question"));
    assert!(record.get("parent").is_none());
    assert_eq!(copies(&mut peer, &project).len(), 1);
    assert!(copies(&mut peer, &other).is_empty());
    lever.kill_and_wait();
    let restarted = start(&dir.0);
    let mut peer = handshake(&restarted.person);
    let n = send_calls(
        &dir.0,
        &mut peer,
        &parent,
        json!([
            launch(args.clone()),
            {"name":"list_threads","arguments":{}},
            {"name":"read_thread","arguments":{"thread_id":id}}
        ]),
    );
    let result = tool_results(&mut peer, &parent, n);
    let replies = &result["replies"];
    assert_eq!(replies[0]["thread_id"], id, "{result}");
    let row = replies[1]["threads"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["thread_id"] == id)
        .unwrap();
    for view in [&replies[0], row, &replies[2]] {
        for field in [
            "copy_path",
            "copy_id",
            "copy_source",
            "copy_branch",
            "project_id",
            "cwd",
        ] {
            assert_eq!(view[field], receipt[field], "{field} on {view}");
        }
    }
    assert_eq!(replies[2]["turns"][0]["message"], "Read chapter one");
    let n = send_calls(&dir.0, &mut peer, id, json!([launch(args)]));
    let result = tool_results(&mut peer, id, n);
    let next = &result["replies"][0];
    assert_eq!(next["project_id"], project, "{result}");
    assert_ne!(next["copy_id"], receipt["copy_id"]);
    assert_ne!(next["thread_id"], id);
    finished(&mut peer, next["thread_id"].as_str().unwrap());
    assert_eq!(copies(&mut peer, &project).len(), 2);
    assert_eq!(list(&mut peer).len(), 3);
}

#[test]
fn sending_and_stopping_between_copies_require_the_original_folders_branch_and_allowances() {
    let dir = TempDir::new();
    let fulcrum = manager_with_allowances(&dir.0);
    let book = dir.0.join("Book");
    let shelf = dir.0.join("Shelf");
    let notes = shelf.join("Notes");
    fs::create_dir(&book).unwrap();
    repo(&notes);
    fs::write(dir.0.join("record-folders"), "").unwrap();
    let lever = start_with_manager(&dir.0, &fulcrum.socket, Vec::new());
    let mut peer = handshake(&lever.person);
    let project = open(&mut peer, &book);
    let saved = call(
        &mut peer,
        json!({"op":"add-project-folder","project":project,"path":notes}),
    );
    assert_eq!(saved["reply"], "project-saved", "{saved}");
    let caller = call(
        &mut peer,
        request(json!({"project":project,"workspace":{"type":"copy"},"instance":"fixture","message":"Index"})),
    );
    assert_eq!(caller["mode"], "unrestricted", "{caller}");
    let parent = caller["thread_id"].as_str().unwrap();
    finished(&mut peer, parent);
    let args = json!({"project":project,"request_id":"chapter",
        "workspace":{"type":"copy","folder":notes,"branch":"edition"}});
    let n = send_calls(&dir.0, &mut peer, parent, json!([launch(args.clone())]));
    let receipt = tool_results(&mut peer, parent, n)["replies"][0].clone();
    assert_eq!(receipt["state"], "idle", "{receipt}");
    assert_eq!(receipt["copy_source"], json!(notes));
    assert_ne!(receipt["cwd"], caller["cwd"]);
    let target = receipt["thread_id"].as_str().unwrap();
    let path = Path::new(receipt["cwd"].as_str().unwrap());
    fs::write(path.join("draft"), "keep").unwrap();
    let send = json!({"name":"send_thread","arguments":{"thread_id":target,"message":"wait"}});
    let stop = json!({"name":"stop_thread","arguments":{"thread_id":target}});
    let refused = |peer: &mut UnixStream, allowance| {
        let n = send_calls(&dir.0, peer, parent, json!([send, stop]));
        let replies = tool_results(peer, parent, n);
        assert_eq!(replies["replies"].as_array().unwrap().len(), 2);
        for reply in replies["replies"].as_array().unwrap() {
            let reason = reply["error"].as_str().unwrap_or_else(|| panic!("{reply}"));
            assert_eq!(reason.contains("Fulcrum"), allowance, "{reply}");
            assert!(!reply.to_string().contains(target));
        }
    };
    fulcrum.state.lock().unwrap().thread_allowances = Some(false);
    refused(&mut peer, true);
    fulcrum.state.lock().unwrap().thread_allowances = Some(true);
    for folder in [&shelf, path] {
        let limits = json!([{"folder":folder,"allowed":[]}]);
        let saved = call(
            &mut peer,
            json!({"op":"set-project-delegation","expected":[],"projects":limits}),
        );
        assert_eq!(saved["reply"], "ok", "{saved}");
        refused(&mut peer, false);
        let reset = call(
            &mut peer,
            json!({"op":"set-project-delegation","expected":limits,"projects":[]}),
        );
        assert_eq!(reset["reply"], "ok", "{reset}");
    }
    assert_eq!(resume(&mut peer, target)["turns"], json!([]));
    let n = send_calls(&dir.0, &mut peer, parent, json!([send]));
    let result = tool_results(&mut peer, parent, n);
    assert_eq!(result["replies"][0]["delivered"], "started", "{result}");
    wait_until("the turn in the Git copy", || {
        resume(&mut peer, target)["turns"][0]["answer"] == "waiting"
    });
    git(path, &["switch", "-c", "other"]);
    refused(&mut peer, false);
    assert_eq!(resume(&mut peer, target)["turns"][0]["state"], "working");
    git(path, &["switch", "edition"]);
    let n = send_calls(&dir.0, &mut peer, parent, json!([stop, launch(args)]));
    let result = tool_results(&mut peer, parent, n);
    assert_eq!(result["replies"][0]["stopped"], true, "{result}");
    assert_eq!(result["replies"][1]["thread_id"], target, "{result}");
    wait_until("the copy turn to stop", || {
        resume(&mut peer, target)["turns"][0]["state"] == "stopped"
    });
    assert_eq!(resume(&mut peer, target)["turns"].as_array().unwrap().len(), 1);
    assert!(observed(&dir.0).contains(&json!(["turn/start", target, path])));
    assert_eq!(fs::read(path.join("draft")).unwrap(), b"keep");
    assert!(!notes.join("draft").exists());
    assert_eq!(copies(&mut peer, &project).len(), 2);
}

#[test]
fn a_saved_git_launch_finishes_publication_on_retry_without_rebuilding_the_copy() {
    let dir = TempDir::new();
    let root = dir.0.join("Book");
    repo(&root);
    let mut lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    let project = open(&mut peer, &root);
    let hold = dir.0.join("hold-launch-catalog");
    fs::write(&hold, "copy").unwrap();
    fs::write(dir.0.join("record-parent"), "").unwrap();
    let work = request(json!({"project":project,"request_id":"chapter","message":"Read once",
        "workspace":{"type":"copy","branch":"proof"}}));
    write_frame(&mut peer, &work).unwrap();
    wait_until("the recorded launch", || dir.0.join("checking-launch-catalog").exists());
    let copy = copies(&mut handshake(&lever.surface), &project)[0]["copy"].clone();
    let path = copy_path(&copy);
    lever.kill_and_wait();
    fs::remove_file(hold).unwrap();
    let staged = path.with_file_name(format!(".preparing-{}", copy["id"].as_str().unwrap()));
    fs::rename(path, &staged).unwrap();
    fs::write(staged.join("unique"), "keep").unwrap();
    fs::write(root.join("text"), "later").unwrap();

    let restarted = start(&dir.0);
    let mut peer = handshake(&restarted.person);
    let saved = dir.0.join("saved");
    let refused = |peer: &mut UnixStream| {
        let result = call(peer, work.clone());
        assert_eq!(result["reply"], "error", "{result}");
        assert!(list(peer).is_empty());
        assert!(!dir.0.join("opened").exists());
        assert!(!dir.0.join("parent-prompts").exists());
        assert_eq!(copies(peer, &project)[0]["copy"], copy);
    };
    fs::rename(&staged, &saved).unwrap();
    fs::create_dir(&staged).unwrap();
    fs::write(staged.join("other"), "replacement").unwrap();
    refused(&mut peer);
    assert_eq!(fs::read(staged.join("other")).unwrap(), b"replacement");
    fs::remove_dir_all(&staged).unwrap();
    symlink(&saved, &staged).unwrap();
    refused(&mut peer);
    fs::remove_file(&staged).unwrap();
    fs::rename(&saved, &staged).unwrap();
    fs::rename(&root, &saved).unwrap();
    fs::create_dir(&root).unwrap();
    refused(&mut peer);
    fs::remove_dir(&root).unwrap();
    fs::rename(&saved, &root).unwrap();
    git(&staged, &["switch", "-c", "other"]);
    refused(&mut peer);
    git(&staged, &["switch", "proof"]);
    fs::create_dir(path).unwrap();
    fs::write(path.join("other"), "occupied").unwrap();
    refused(&mut peer);
    assert_eq!(fs::read(path.join("other")).unwrap(), b"occupied");
    fs::remove_dir_all(path).unwrap();
    assert_eq!(fs::read(staged.join("unique")).unwrap(), b"keep");

    let mut second = handshake(&restarted.surface);
    write_frame(&mut peer, &work).unwrap();
    write_frame(&mut second, &work).unwrap();
    let receipt = read_until(&mut peer, |v| v.get("reply").is_some());
    let retry = read_until(&mut second, |v| v.get("reply").is_some());
    assert_eq!(receipt["copy_id"], copy["id"], "{receipt}");
    assert_eq!(receipt["copy_branch"], "proof");
    let id = receipt["thread_id"].as_str().unwrap();
    assert_eq!(retry["thread_id"], id, "{retry}");
    finished(&mut peer, id);
    assert_eq!(call(&mut peer, work)["thread_id"], id);
    assert_eq!(copies(&mut peer, &project).len(), 1);
    assert_eq!(list(&mut peer).len(), 1);
    assert!(!staged.exists());
    assert_eq!(git(path, &["branch", "--show-current"]), "proof");
    assert_eq!(fs::read(path.join("text")).unwrap(), b"original");
    assert_eq!(fs::read(path.join("unique")).unwrap(), b"keep");
    assert_eq!(fs::read(root.join("text")).unwrap(), b"later");
    assert_eq!(
        fs::read_to_string(dir.0.join("parent-prompts")).unwrap(),
        "[\"Read once\"]\n"
    );
}

#[test]
fn a_published_copy_survives_a_stop_disconnect_or_restart_before_the_receipt() {
    for action in ["stop", "disconnect", "restart"] {
        let dir = TempDir::new();
        let root = dir.0.join("Book");
        fs::create_dir(&root).unwrap();
        fs::write(root.join("text"), "original").unwrap();
        fs::write(dir.0.join("record-parent"), "").unwrap();
        let mut lever = start(&dir.0);
        let mut peer = handshake(&lever.person);
        let mut watcher = handshake(&lever.surface);
        let project = open(&mut peer, &root);
        let db = rusqlite::Connection::open(lever.database()).unwrap();
        db.execute("UPDATE projects SET default_workspace='copy' WHERE id=?1", [&project])
            .unwrap();
        let hold = dir.0.join("hold-launch-catalog");
        fs::write(&hold, "copy").unwrap();
        let work =
            request(json!({"project":project,"request_id":"prepare","message":"Once only","instance":"fixture"}));
        write_frame(&mut peer, &work).unwrap();
        wait_until("the copy catalog", || dir.0.join("checking-launch-catalog").exists());
        let page = copies(&mut watcher, &project);
        assert_eq!(page.len(), 1);
        let copy = &page[0]["copy"];
        let path = copy_path(copy);
        let mut changed = work.clone();
        changed["message"] = json!("Never send");
        assert_eq!(call(&mut watcher, changed)["reply"], "error");
        assert!(list(&mut watcher).is_empty());
        match action {
            "stop" => {
                let stopped = call(&mut watcher, json!({"op":"stop-all"}));
                assert!(stopped["stopped"].as_array().unwrap().is_empty(), "{stopped}");
                let cancelled = read_until(&mut peer, |v| v.get("reply").is_some());
                assert!(
                    cancelled["message"].as_str().unwrap().contains("stopped"),
                    "{cancelled}"
                );
            }
            "disconnect" => drop(peer),
            _ => {}
        }
        lever.kill_and_wait();
        fs::remove_file(hold).unwrap();
        assert!(!dir.0.join("opened").exists());
        fs::write(path.join("text"), "unique work").unwrap();
        fs::write(root.join("text"), "later").unwrap();
        db.execute("UPDATE projects SET default_workspace='root' WHERE id=?1", [&project])
            .unwrap();
        drop(db);
        let restarted = start(&dir.0);
        let mut peer = handshake(&restarted.person);
        assert!(list(&mut peer).is_empty());
        let receipt = call(&mut peer, work.clone());
        assert_eq!(receipt["copy_id"], copy["id"], "{action}: {receipt}");
        let id = receipt["thread_id"].as_str().unwrap();
        finished(&mut peer, id);
        assert_eq!(call(&mut peer, work)["thread_id"], id);
        assert_eq!(copies(&mut peer, &project).len(), 1);
        assert_eq!(list(&mut peer).len(), 1);
        assert_eq!(fs::read(path.join("text")).unwrap(), b"unique work");
        assert_eq!(fs::read(root.join("text")).unwrap(), b"later");
        assert_eq!(
            fs::read_to_string(dir.0.join("parent-prompts")).unwrap(),
            "[\"Once only\"]\n"
        );
    }
}

#[test]
fn enclosing_source_and_copy_limits_apply_together_during_selection_and_again_at_the_first_prompt() {
    let dir = TempDir::new();
    let shelf = dir.0.join("Shelf");
    let root = shelf.join("Book");
    let desk = dir.0.join("desk");
    fs::create_dir_all(&root).unwrap();
    fs::create_dir(&desk).unwrap();
    fs::write(dir.0.join("record-parent"), "").unwrap();
    fs::write(dir.0.join("record-folders"), "").unwrap();
    let instances = vec![codex_instance("desk", "Desk", &desk)];
    let mut lever = start_with_instances(&dir.0, instances);
    let mut peer = handshake(&lever.person);
    let project = open(&mut peer, &root);
    let copy = prepared(&mut peer, &project);
    let path = copy_path(&copy);
    let restricted = json!([{"folder":shelf,"allowed":["fixture"]},{"folder":path,"allowed":["desk"]}]);
    let limit = |peer: &mut UnixStream, old: &Value, new: &Value| {
        let saved = call(
            peer,
            json!({"op":"set-project-delegation","expected":old,"projects":new}),
        );
        assert_eq!(saved["reply"], "ok", "{saved}");
    };
    limit(&mut peer, &json!([]), &restricted);
    let workspace = json!({"type":"existing_copy","id":copy["id"]});
    for instance in ["fixture", "desk"] {
        let denied = call(
            &mut peer,
            request(json!({"project":project,"workspace":workspace,"instance":instance})),
        );
        assert_eq!(denied["reply"], "error", "{denied}");
    }
    let denied = call(
        &mut peer,
        request(json!({"project":project,"workspace":{"type":"copy"},"instance":"desk"})),
    );
    assert_eq!(denied["reply"], "error", "{denied}");
    assert_eq!(copies(&mut peer, &project).len(), 1);
    assert!(!dir.0.join("observed-folders").exists());
    let narrow = json!([{"folder":shelf,"allowed":["desk","fixture"]},{"folder":path,"allowed":["fixture"]}]);
    limit(&mut peer, &restricted, &narrow);
    let idle = call(
        &mut peer,
        request(json!({"project":project,"workspace":workspace,"model":"fixture"})),
    );
    assert_eq!(idle["instance"], "fixture", "{idle}");
    assert_eq!(idle["cwd"], json!(path));
    let id = idle["thread_id"].as_str().unwrap();
    limit(&mut peer, &narrow, &restricted);
    lever.kill_and_wait();
    let restarted = RunningLever::start_raw(
        &dir.0,
        my_uid(),
        my_uid(),
        &["--settings".into(), dir.0.join("settings.json").display().to_string()],
        &[],
    );
    let mut peer = handshake(&restarted.person);
    let sent = call(&mut peer, json!({"op":"send","thread":id,"text":"Do not send"}));
    assert_eq!(sent["reply"], "sent", "{sent}");
    let events = turn_events(&mut peer, id, 1);
    assert_eq!(events.last().unwrap()["event"], "failed", "{events:?}");
    assert!(!dir.0.join("parent-prompts").exists());
}

#[test]
fn replacing_the_copy_source_or_git_branch_at_session_open_withholds_the_prompt() {
    for action in ["copy", "source", "branch", "enclosing", "session"] {
        let dir = TempDir::new();
        let shelf = dir.0.join("Shelf");
        let root = shelf.join("Book");
        fs::create_dir(&shelf).unwrap();
        repo(&root);
        fs::write(dir.0.join("record-parent"), "").unwrap();
        fs::write(dir.0.join("hold-open"), "").unwrap();
        let lever = start(&dir.0);
        let mut peer = handshake(&lever.person);
        open(&mut peer, &shelf);
        let project = open(&mut peer, &root);
        let work = request(
            json!({"project":project,"request_id":"once","mode":"read-only","message":"Do not send","workspace":{"type":"copy"}}),
        );
        let receipt = call(&mut peer, work.clone());
        assert_eq!(receipt["reply"], "thread-launched", "{receipt}");
        let path = Path::new(receipt["copy_path"].as_str().unwrap());
        let id = receipt["thread_id"].as_str().unwrap();
        wait_until("the copy session opening", || dir.0.join("opened").exists());
        let saved = dir.0.join("original");
        match action {
            "branch" => {
                git(path, &["switch", "-c", "other"]);
            }
            "session" => fs::write(dir.0.join("other-folder"), "").unwrap(),
            _ => {
                let location = match action {
                    "copy" => path,
                    "source" => &root,
                    _ => &shelf,
                };
                fs::rename(location, &saved).unwrap();
                fs::create_dir(location).unwrap();
                if action == "enclosing" {
                    fs::rename(saved.join("Book"), &root).unwrap();
                }
            }
        }
        fs::remove_file(dir.0.join("hold-open")).unwrap();
        wait_until("a withheld copy prompt", || {
            resume(&mut peer, id)["turns"][0]["state"] != "working"
        });
        let record = resume(&mut peer, id);
        assert_eq!(record["turns"][0]["state"], "failed", "{action}: {record}");
        assert!(!dir.0.join("parent-prompts").exists());
        let retry = call(&mut peer, work);
        if action == "session" {
            assert_eq!(retry["state"], "failed", "{retry}");
        } else {
            assert_eq!(retry["reply"], "error", "{retry}");
        }
        assert_eq!(copies(&mut peer, &project).len(), 1);
        assert_eq!(list(&mut peer).len(), 1);
    }
}

#[test]
fn a_copy_follow_up_goes_on_with_the_access_codex_still_allows() {
    let dir = TempDir::new();
    let root = dir.0.join("Book");
    fs::create_dir(&root).unwrap();
    fs::write(dir.0.join("full"), "").unwrap();
    fs::write(dir.0.join("record-parent"), "").unwrap();
    let lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    let project = open(&mut peer, &root);
    let first = request(json!({"project":project, "message":"Read chapter one", "workspace":{"type":"copy"}}));
    let receipt = call(&mut peer, first);
    assert_eq!(receipt["mode"], "unrestricted", "{receipt}");
    let id = receipt["thread_id"].as_str().unwrap();
    finished(&mut peer, id);
    fs::write(dir.0.join("tighten-before-prompt"), "").unwrap();
    let sent = call(&mut peer, json!({"op":"send","thread":id,"text":"Check chapter two"}));
    assert_eq!(sent["turn"], 2, "{sent}");
    let events = turn_events(&mut peer, id, 2);
    assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");
    assert_eq!(resume(&mut peer, id)["mode"], "read-only");
    assert_eq!(fs::read_to_string(dir.0.join("access")).unwrap(), "readOnly/on-request");
}

#[test]
fn a_resumed_copy_rechecks_its_branch_before_delivering_a_follow_up() {
    let dir = TempDir::new();
    let root = dir.0.join("Book");
    repo(&root);
    fs::write(dir.0.join("record-parent"), "").unwrap();
    fs::write(dir.0.join("record-folders"), "").unwrap();
    let mut lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    let project = open(&mut peer, &root);
    let work = request(json!({"project":project,"workspace":{"type":"copy","branch":"edition"},
        "request_id":"chapter","message":"Read the chapter"}));
    let receipt = call(&mut peer, work.clone());
    assert_eq!(receipt["reply"], "thread-launched", "{receipt}");
    let id = receipt["thread_id"].as_str().unwrap();
    let path = Path::new(receipt["copy_path"].as_str().unwrap());
    finished(&mut peer, id);
    lever.kill_and_wait();
    fs::write(path.join("draft"), "keep").unwrap();
    let opened = dir.0.join("opened");
    let hold = dir.0.join("hold-open");
    fs::remove_file(&opened).unwrap();
    fs::write(&hold, "").unwrap();
    let restarted = start(&dir.0);
    let mut peer = handshake(&restarted.person);
    let follow_up = json!({"op":"send","thread":id,"text":"Read the ending"});
    let sent = call(&mut peer, follow_up.clone());
    assert_eq!(sent["turn"], 2, "{sent}");
    wait_until("the saved session to reopen", || opened.exists());
    assert!(observed(&dir.0).contains(&json!(["thread/resume", id, path])));
    git(path, &["switch", "-c", "other"]);
    fs::remove_file(hold).unwrap();
    let events = turn_events(&mut peer, id, 2);
    assert_eq!(events.last().unwrap()["event"], "failed", "{events:?}");
    let held = resume(&mut peer, id);
    assert_eq!(held["mode"], receipt["mode"], "{events:?}");
    let prompts = dir.0.join("parent-prompts");
    assert_eq!(fs::read_to_string(&prompts).unwrap(), "[\"Read the chapter\"]\n");
    assert_eq!(call(&mut peer, work.clone())["reply"], "error");
    git(path, &["switch", "edition"]);
    assert_eq!(call(&mut peer, work)["thread_id"], id);
    let sent = call(&mut peer, follow_up);
    assert_eq!(sent["turn"], 3, "{sent}");
    let events = turn_events(&mut peer, id, 3);
    assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");
    assert_eq!(
        fs::read_to_string(prompts).unwrap(),
        "[\"Read the chapter\"]\n[\"Read the ending\"]\n"
    );
    assert_eq!(fs::read(path.join("draft")).unwrap(), b"keep");
    assert!(!root.join("draft").exists());
    assert_eq!(copies(&mut peer, &project).len(), 1);
}

#[test]
fn later_turns_keep_the_copy_across_a_harness_handoff_and_require_the_same_folder() {
    let dir = TempDir::new();
    let root = dir.0.join("Book");
    fs::create_dir(&root).unwrap();
    let script = dir.0.join("acp.json");
    fs::write(
        &script,
        json!({"modes":false,"models":[{"id":"other-model","name":"Other"}],
        "default_model":"other-model","turns":[{"steps":[{"kind":"text","text":"other answer"}]}]})
        .to_string(),
    )
    .unwrap();
    let instance = json!({"id":"other","kind":"acp","name":"Other","enabled":true,
        "program":crate::common::stub_bin(),"args":["--script",script]});
    let lever = start_with_instances(&dir.0, vec![instance]);
    let mut peer = handshake(&lever.person);
    let project = open(&mut peer, &root);
    let receipt = call(
        &mut peer,
        request(json!({"project":project,"workspace":{"type":"copy"},
        "message":"Read the draft","instance":"fixture"})),
    );
    assert_eq!(receipt["reply"], "thread-launched", "{receipt}");
    let id = receipt["thread_id"].as_str().unwrap();
    let path = Path::new(receipt["cwd"].as_str().unwrap());
    finished(&mut peer, id);
    let moved = call(
        &mut peer,
        json!({"op":"set-model","thread":id,"instance":"other","model":"other-model"}),
    );
    assert_eq!(moved["reply"], "model-set", "{moved}");
    let choice = call(&mut peer, json!({"op":"set-mode","thread":id,"mode":"ask-first"}));
    assert_eq!(choice["reply"], "mode-set", "{choice}");
    let sent = call(&mut peer, json!({"op":"send","thread":id,"text":"Continue writing"}));
    assert_eq!(sent["reply"], "sent", "{sent}");
    let events = turn_events(&mut peer, id, 2);
    assert_eq!(text_of(&events), "other answer", "{events:?}");
    let record = resume(&mut peer, id);
    assert_eq!(record["cwd"], json!(path));
    assert_eq!(record["copy_id"], receipt["copy_id"]);
    let saved = dir.0.join("saved");
    fs::rename(path, &saved).unwrap();
    fs::create_dir(path).unwrap();
    let follow_up = json!({"op":"send","thread":id,"text":"Read the ending"});
    let denied = call(&mut peer, follow_up.clone());
    assert_eq!(denied["code"], "project-error", "{denied}");
    let held = resume(&mut peer, id);
    assert_eq!(held["copy_id"], receipt["copy_id"], "{held}");
    assert_eq!(held["turns"], record["turns"]);
    fs::remove_dir(path).unwrap();
    fs::rename(saved, path).unwrap();
    let sent = call(&mut peer, follow_up);
    assert_eq!(sent["turn"], 3, "{sent}");
    let events = turn_events(&mut peer, id, 3);
    assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");
    assert!(text_of(&events).contains("Read the ending"), "{events:?}");
}

#[test]
fn failed_copy_choices_do_not_start_work_and_a_published_copy_remains_recoverable() {
    let dir = TempDir::new();
    let root = dir.0.join("Book");
    fs::create_dir(&root).unwrap();
    let lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    let project = open(&mut peer, &root);
    let invalid = request(json!({"project":project,"workspace":{"type":"copy"},"instance":"absent"}));
    let denied = call(&mut peer, invalid);
    assert_eq!(denied["reply"], "error", "{denied}");
    assert!(copies(&mut peer, &project).is_empty());
    let request_id = "retry";
    let unsupported = request(
        json!({"project":project,"workspace":{"type":"copy"},"instance":"fixture",
        "model":"no-such-model","request_id":request_id,"message":"Withheld"}),
    );
    for _ in 0..2 {
        let denied = call(&mut peer, unsupported.clone());
        assert_eq!(denied["code"], "invalid-model", "{denied}");
        assert_eq!(copies(&mut peer, &project).len(), 1);
    }
    assert!(list(&mut peer).is_empty());
    assert!(!dir.0.join("opened").exists());
    let page = copies(&mut peer, &project);
    let id = &page[0]["copy"]["id"];
    let path = copy_path(&page[0]["copy"]);
    fs::write(path.join("unique"), "keep").unwrap();
    let mut changed = unsupported;
    changed["model"] = json!("fixture");
    assert_eq!(call(&mut peer, changed)["reply"], "error");
    let recovered = call(
        &mut peer,
        request(json!({"project":project,"workspace":{"type":"existing_copy","id":id},
        "request_id":"new","message":"Read this copy"})),
    );
    assert_eq!(recovered["copy_id"], *id, "{recovered}");
    finished(&mut peer, recovered["thread_id"].as_str().unwrap());
    assert_eq!(fs::read(path.join("unique")).unwrap(), b"keep");
    assert!(!root.join("unique").exists());
}

#[test]
fn stopping_the_caller_before_the_copy_catalog_finishes_leaves_one_recoverable_copy() {
    let dir = TempDir::new();
    let root = dir.0.join("Book");
    fs::create_dir(&root).unwrap();
    let (lever, mut peer, parent) = delegate_parent_in(&dir.0, Vec::new(), &root);
    let project = open(&mut peer, &root);
    wait_for_project(&mut peer, &parent, &project);
    let mut watcher = handshake(&lever.person);
    let hold = dir.0.join("hold-launch-catalog");
    fs::write(&hold, "copy").unwrap();
    let calls = json!([launch(
        json!({"project":project,"request_id":"once","workspace":{"type":"copy"},"message":"Start once"})
    )]);
    let n = send_calls(&dir.0, &mut peer, &parent, calls.clone());
    wait_until("the independent copy catalog", || {
        dir.0.join("checking-launch-catalog").exists()
    });
    let page = copies(&mut watcher, &project);
    assert_eq!(page.len(), 1);
    let stop = call(&mut watcher, json!({"op":"stop","thread":parent}));
    assert_eq!(stop["reply"], "ok", "{stop}");
    turn_events(&mut peer, &parent, n);
    fs::remove_file(hold).unwrap();
    assert_eq!(list(&mut watcher).len(), 1);
    let n = send_calls(&dir.0, &mut peer, &parent, calls);
    let replies = tool_results(&mut peer, &parent, n);
    let receipt = &replies["replies"][0];
    assert_eq!(receipt["copy_id"], page[0]["copy"]["id"], "{replies}");
    finished(&mut watcher, receipt["thread_id"].as_str().unwrap());
    assert_eq!(copies(&mut watcher, &project).len(), 1);
    assert_eq!(list(&mut watcher).len(), 2);
}

#[test]
fn a_first_message_stopped_after_a_restart_can_be_sent_again() {
    for project in [false, true] {
        let dir = TempDir::mounted();
        let root = dir.0.join("lever-home/Book");
        fs::create_dir_all(&root).unwrap();
        let mut lever = start(&dir.0);
        let mut peer = handshake(&lever.person);
        let destination = if project {
            json!({"project":open(&mut peer, &root),"instance":"fixture"})
        } else {
            json!({"plain_talk":true,"instance":"fixture"})
        };
        let receipt = call(&mut peer, request(destination));
        assert_eq!(receipt["reply"], "thread-launched", "{receipt}");
        let thread = receipt["thread_id"].as_str().unwrap();
        lever.kill_and_wait();

        let lever = start(&dir.0);
        let mut peer = handshake(&lever.person);
        let mut watcher = handshake(&lever.person);
        let sent = call(&mut peer, json!({"op":"send","thread":thread,"text":"wait"}));
        assert_eq!(sent["turn"], 1, "{sent}");
        read_until(&mut peer, |event| event["turn"] == 1 && event["text"] == "waiting");
        assert_eq!(call(&mut watcher, json!({"op":"stop","thread":thread}))["reply"], "ok");
        wait_until("the first turn to stop", || {
            resume(&mut watcher, thread)["turns"][0]["state"] == "stopped"
        });
        let mut again = handshake(&lever.person);
        let sent = call(&mut again, json!({"op":"send","thread":thread,"text":"Continue"}));
        assert_eq!(sent["turn"], 2, "{sent}");
        let events = turn_events(&mut again, thread, 2);
        assert_eq!(events.last().unwrap()["event"], "done", "{project} {events:?}");
    }
}
