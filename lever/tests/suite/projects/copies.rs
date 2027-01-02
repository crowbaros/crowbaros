mod integration;
pub(crate) mod removal;
pub(crate) mod storage;

use super::folders::open;
use crate::common::*;
use serde_json::{Value, json};
use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Command, Output};
use std::time::{Duration, Instant};

fn create(peer: &mut UnixStream, request: &Value) -> Value {
    let reply = ask_lever(peer, request.clone());
    assert_eq!(reply["reply"], "project-copy", "{reply}");
    reply["copy"].clone()
}

fn working(copy: &Value) -> &Path {
    Path::new(copy["working"]["path"].as_str().unwrap())
}

fn listed(peer: &mut UnixStream, project: &Value) -> Vec<Value> {
    let reply = ask_lever(peer, json!({"op":"project-copies","project":project}));
    assert_eq!(reply["reply"], "project-copies", "{reply}");
    reply["copies"].as_array().unwrap().clone()
}

fn excluded(copy: &Value, reason: &str) -> u64 {
    copy["exclusions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["reason"] == reason)
        .unwrap_or_else(|| panic!("missing {reason} in {copy}"))["count"]
        .as_u64()
        .unwrap()
}

fn git_output(root: &Path, args: &[&str]) -> Output {
    Command::new("git")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.org")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.org")
        .env("GIT_AUTHOR_DATE", "2001-01-01T12:00:00Z")
        .env("GIT_COMMITTER_DATE", "2001-01-01T12:00:00Z")
        .current_dir(root)
        .args(args)
        .output()
        .unwrap()
}

pub(crate) fn git(root: &Path, args: &[&str]) -> String {
    let out = git_output(root, args);
    assert!(
        out.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim_end().to_owned()
}

pub(crate) fn repo(root: &Path) -> String {
    fs::create_dir_all(root).unwrap();
    git(root, &["init", "-b", "main"]);
    fs::write(root.join("text"), "original").unwrap();
    fs::write(root.join("remove"), "old").unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "first"]);
    git(root, &["rev-parse", "HEAD"])
}

#[test]
fn ordinary_copy_is_private_and_retries_preserve_new_work_across_a_restart() {
    let dir = TempDir::new();
    let source = dir.0.join("Book");
    fs::create_dir_all(source.join("pages")).unwrap();
    fs::write(source.join("pages/text"), "draft").unwrap();
    fs::write(source.join("setup"), "exit 1").unwrap();
    fs::set_permissions(source.join("setup"), fs::Permissions::from_mode(0o755)).unwrap();
    let mut lever = RunningLever::start(&dir.0, my_uid(), my_uid());
    let mut person = handshake(&lever.person);
    let project = open(&mut person, &source);
    let request = json!({"op":"create-project-copy","project":project,"key":"draft"});
    let copy = create(&mut person, &request);
    assert_eq!(copy["project"], project);
    assert_eq!(copy["key"], "draft");
    assert_eq!(copy["start"], "current");
    assert!(copy["git"].is_null());
    assert!(copy["id"].as_str().unwrap().starts_with("c-"));
    assert_eq!(copy["source"]["path"], json!(source));
    assert_ne!(copy["source"]["identity"], copy["working"]["identity"]);
    assert_eq!(copy["files"], 2);
    assert_eq!(copy["bytes"], 11);
    let path = working(&copy);
    assert_eq!(path, lever.state.join("copies").join(copy["id"].as_str().unwrap()));
    assert_eq!(path.metadata().unwrap().mode() & 0o7777, 0o700);
    assert_eq!(path.join("setup").metadata().unwrap().mode() & 0o7777, 0o700);
    assert_eq!(fs::read(path.join("pages/text")).unwrap(), b"draft");
    fs::write(path.join("pages/text"), "unique").unwrap();
    assert_eq!(fs::read(source.join("pages/text")).unwrap(), b"draft");
    assert_eq!(create(&mut person, &request), copy);
    assert_eq!(ask_lever(&mut person, json!({"op":"list"}))["threads"], json!([]));
    lever.signal(libc::SIGTERM);
    assert!(lever.wait().success());
    let restarted = RunningLever::start(&dir.0, my_uid(), my_uid());
    let mut drawer = handshake(&restarted.surface);
    assert_eq!(create(&mut drawer, &request), copy);
    let mut different = request.clone();
    different["exclude"] = json!(["setup"]);
    assert_eq!(ask_lever(&mut drawer, different)["code"], "invalid-request");
    assert_eq!(
        listed(&mut drawer, &project),
        vec![json!({"copy":copy,"source_available":true,"working_available":true})]
    );
    assert_eq!(fs::read(path.join("pages/text")).unwrap(), b"unique");
    assert_eq!(ask_lever(&mut drawer, json!({"op":"list"}))["threads"], json!([]));
}

#[test]
fn retrying_a_recorded_copy_publishes_only_its_original_staging_folder() {
    let dir = TempDir::new();
    let source = dir.0.join("Book");
    fs::create_dir(&source).unwrap();
    fs::write(source.join("page"), "draft").unwrap();
    let mut lever = RunningLever::start(&dir.0, my_uid(), my_uid());
    let mut peer = handshake(&lever.person);
    let project = open(&mut peer, &source);
    let request = json!({"op":"create-project-copy","project":project,"key":"draft"});
    let copy = create(&mut peer, &request);
    lever.kill_and_wait();
    let path = working(&copy);
    let staged = path.with_file_name(format!(".preparing-{}", copy["id"].as_str().unwrap()));
    fs::rename(path, &staged).unwrap();
    fs::write(staged.join("unique"), "keep").unwrap();
    fs::write(source.join("page"), "new").unwrap();
    let restarted = RunningLever::start(&dir.0, my_uid(), my_uid());
    let mut peer = handshake(&restarted.person);
    let mut other = request.clone();
    other["exclude"] = json!(["page"]);
    assert_eq!(ask_lever(&mut peer, other)["code"], "invalid-request");
    assert!(!path.exists());
    assert_eq!(create(&mut peer, &request), copy);
    assert!(!staged.exists());
    assert_eq!(fs::read(path.join("unique")).unwrap(), b"keep");
    assert_eq!(fs::read(path.join("page")).unwrap(), b"draft");
    assert_eq!(fs::read(source.join("page")).unwrap(), b"new");
    assert_eq!(listed(&mut peer, &project).len(), 1);
}

#[test]
fn a_copy_that_was_being_removed_when_lever_was_killed_is_made_anew_or_whole() {
    const PAGES: usize = 1500;
    let dir = TempDir::new();
    let source = dir.0.join("Book");
    let away = dir.0.join("Away");
    fs::create_dir(&source).unwrap();
    for n in 0..PAGES {
        fs::write(source.join(n.to_string()), "page").unwrap();
    }
    let copies = dir.0.join("state/copies");
    let entries = |path: &Path| fs::read_dir(path).map_or(0, Iterator::count);
    let staged = |prefix: &str| {
        let found = fs::read_dir(&copies).ok()?.flatten().map(|entry| entry.path());
        found
            .into_iter()
            .find(|path| path.file_name().unwrap().to_string_lossy().starts_with(prefix))
    };
    let published = || {
        let found = fs::read_dir(&copies).into_iter().flatten().flatten();
        found
            .filter(|entry| !entry.file_name().to_string_lossy().starts_with('.'))
            .count()
    };
    for round in 0..4 {
        let mut lever = RunningLever::start(&dir.0, my_uid(), my_uid());
        assert_eq!(lever.state.join("copies"), copies);
        let mut peer = handshake(&lever.person);
        let project = open(&mut peer, &source);
        let request = json!({"op":"create-project-copy","project":project,"key":round.to_string()});
        write_frame(&mut peer, &request).unwrap();
        let end = Instant::now() + Duration::from_secs(100);
        while staged(".preparing-").is_none() && published() == round {
            assert!(Instant::now() < end, "no copy was prepared");
        }
        fs::rename(&source, &away).unwrap();
        let end = Instant::now() + Duration::from_secs(1);
        while Instant::now() < end && staged(".").is_some_and(|path| entries(&path) >= PAGES) {}
        lever.kill_and_wait();
        fs::rename(&away, &source).unwrap();
        let restarted = RunningLever::start(&dir.0, my_uid(), my_uid());
        let mut peer = handshake(&restarted.person);
        let copy = create(&mut peer, &request);
        assert_eq!(copy["files"], PAGES);
        assert_eq!(entries(working(&copy)), PAGES);
    }
}

#[test]
fn current_git_work_preserves_the_index_edits_deletions_and_untracked_files() {
    let dir = TempDir::new();
    let source = dir.0.join("Book");
    let head = repo(&source);
    fs::write(source.join("text"), "staged").unwrap();
    git(&source, &["add", "text"]);
    fs::write(source.join("text"), "edited").unwrap();
    fs::remove_file(source.join("remove")).unwrap();
    fs::write(source.join("idea"), "new").unwrap();
    let status = git(&source, &["status", "--porcelain"]);
    let index = fs::read(source.join(".git/index")).unwrap();
    let lever = RunningLever::start(&dir.0, my_uid(), my_uid());
    let mut peer = handshake(&lever.person);
    let project = open(&mut peer, &source);
    let copy = create(
        &mut peer,
        &json!({"op":"create-project-copy","project":project,"key":"one","branch":"try/one"}),
    );
    let path = working(&copy);
    assert_eq!(
        copy["git"],
        json!({"branch":"try/one","source_branch":"main","source_revision":head,"base_revision":head})
    );
    assert_eq!(copy["exclusions"], json!([]));
    assert_eq!(git(path, &["branch", "--show-current"]), "try/one");
    assert_eq!(git(path, &["rev-parse", "HEAD"]), head);
    assert_eq!(git(path, &["show", ":text"]), "staged");
    assert_eq!(git(path, &["status", "--porcelain"]), status);
    assert_eq!(fs::read(path.join("text")).unwrap(), b"edited");
    assert_eq!(fs::read(path.join("idea")).unwrap(), b"new");
    assert!(!path.join("remove").exists());
    assert_eq!(fs::read(source.join(".git/index")).unwrap(), index);
    assert_eq!(git(&source, &["status", "--porcelain"]), status);
    assert_eq!(git(&source, &["branch", "--format=%(refname)"]), "refs/heads/main");
}

#[test]
fn an_additional_folder_obeys_explicit_sensitive_generated_ignore_and_link_exclusions() {
    let dir = TempDir::new();
    let primary = dir.0.join("Book");
    let art = dir.0.join("Art");
    fs::create_dir(&primary).unwrap();
    fs::write(primary.join("original"), "only in primary").unwrap();
    for folder in ["images", "build", ".ssh", "out", "nested/.git", "private"] {
        fs::create_dir_all(art.join(folder)).unwrap();
    }
    for name in [
        ".env",
        ".env.local",
        ".ssh/config",
        "client.pem",
        "server.KEY",
        "build/image",
        "out/log",
        "private/note",
        "nested/.git/config",
        "images/skip",
        "images/keep",
        "other.tmp",
        "important.tmp",
    ] {
        fs::write(art.join(name), name).unwrap();
    }
    fs::write(art.join(".gitignore"), "out/\n*.tmp\n!important.tmp\n").unwrap();
    fs::write(art.join("images/.gitignore"), "/skip\n").unwrap();
    symlink(&primary, art.join("escape")).unwrap();
    symlink("images/keep", art.join("alias")).unwrap();
    fs::hard_link(primary.join("original"), art.join("hard-link")).unwrap();
    rustix::fs::mkfifoat(rustix::fs::CWD, art.join("fifo"), rustix::fs::Mode::RUSR).unwrap();
    let lever = RunningLever::start(&dir.0, my_uid(), my_uid());
    let mut peer = handshake(&lever.surface);
    let project = open(&mut peer, &primary);
    let request = json!({"op":"create-project-copy","project":project,"folder":art,"key":"art","exclude":["private"]});
    assert_eq!(ask_lever(&mut peer, request.clone())["code"], "invalid-request");
    assert_eq!(
        ask_lever(
            &mut peer,
            json!({"op":"add-project-folder","project":project,"path":art})
        )["project"],
        project
    );
    let copy = create(&mut peer, &request);
    assert_eq!(copy["source"]["path"], json!(art));
    assert_eq!(copy["requested_exclusions"], json!(["private"]));
    let path = working(&copy);
    for name in [
        "original",
        ".env",
        ".env.local",
        ".ssh",
        "client.pem",
        "server.KEY",
        "build",
        "private",
        "out",
        "nested/.git",
        "images/skip",
        "other.tmp",
        "escape",
        "alias",
        "hard-link",
        "fifo",
    ] {
        assert!(path.join(name).symlink_metadata().is_err(), "{name}");
    }
    assert_eq!(fs::read(path.join("images/keep")).unwrap(), b"images/keep");
    assert_eq!(fs::read(path.join("important.tmp")).unwrap(), b"important.tmp");
    for (reason, count) in [
        ("sensitive", 5),
        ("generated", 1),
        ("requested", 1),
        ("git-metadata", 1),
        ("ignored", 3),
        ("link", 3),
        ("special", 1),
    ] {
        assert_eq!(excluded(&copy, reason), count, "{reason}");
    }
    assert!(
        copy["exclusions"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r["examples"].as_array().unwrap().len() <= 3)
    );
    assert_eq!(fs::read(primary.join("original")).unwrap(), b"only in primary");
}

#[test]
fn missing_or_replaced_roots_and_working_folders_are_reported_without_recreating_them() {
    let dir = TempDir::new();
    let source = dir.0.join("Book");
    fs::create_dir(&source).unwrap();
    let lever = RunningLever::start(&dir.0, my_uid(), my_uid());
    let mut peer = handshake(&lever.person);
    let project = open(&mut peer, &source);
    let request = json!({"op":"create-project-copy","project":project,"key":"draft"});
    let copy = create(&mut peer, &request);
    let path = working(&copy);
    fs::write(path.join("notes"), "keep").unwrap();
    let away = dir.0.join("Moved");
    fs::rename(&source, &away).unwrap();
    assert_eq!(listed(&mut peer, &project)[0]["source_available"], false);
    assert_eq!(ask_lever(&mut peer, request.clone())["code"], "project-error");
    assert!(!source.exists());
    fs::create_dir(&source).unwrap();
    assert_eq!(
        ask_lever(
            &mut peer,
            json!({"op":"create-project-copy","project":project,"key":"next"})
        )["code"],
        "project-error"
    );
    assert_eq!(listed(&mut peer, &project)[0]["source_available"], false);
    fs::remove_dir(&source).unwrap();
    symlink(&away, &source).unwrap();
    assert_eq!(ask_lever(&mut peer, request.clone())["code"], "project-error");
    fs::remove_file(&source).unwrap();
    fs::rename(&away, &source).unwrap();
    fs::rename(path, &away).unwrap();
    let refused = ask_lever(&mut peer, request.clone());
    assert_eq!(refused["code"], "project-error");
    assert_eq!(
        refused["message"],
        format!(
            "The files of this copy are gone. Put them back in {}, or use a new key to make another copy.",
            path.display()
        )
    );
    assert!(!path.exists());
    fs::create_dir(path).unwrap();
    fs::write(path.join("other"), "replacement").unwrap();
    assert_eq!(ask_lever(&mut peer, request)["code"], "project-error");
    assert_eq!(
        listed(&mut peer, &project),
        vec![json!({"copy":copy,"source_available":true,"working_available":false})]
    );
    assert_eq!(fs::read(away.join("notes")).unwrap(), b"keep");
    assert_eq!(fs::read(path.join("other")).unwrap(), b"replacement");
}

#[test]
fn wrong_choices_and_failed_recording_publish_no_partial_copy() {
    let dir = TempDir::new();
    let source = dir.0.join("Book");
    fs::create_dir(&source).unwrap();
    fs::write(source.join("notes"), "keep").unwrap();
    let lever = RunningLever::start(&dir.0, my_uid(), my_uid());
    let mut peer = handshake(&lever.person);
    let project = open(&mut peer, &source);
    let request = json!({"op":"create-project-copy","project":project,"key":"draft"});
    for (field, value) in [
        ("key", json!("")),
        ("key", json!("k".repeat(129))),
        ("start", json!("remote-default")),
        ("start", json!({"revision":"HEAD"})),
        ("branch", json!("new")),
        ("exclude", json!(["../escape"])),
        ("exclude", json!(["/absolute"])),
        ("exclude", json!(["a/./b"])),
        ("exclude", json!(vec!["private"; 33])),
        ("exclude", json!(["p".repeat(4097)])),
        ("destination", json!(source)),
        ("setup", json!("exit 1")),
    ] {
        let mut bad = request.clone();
        bad[field] = value;
        assert_eq!(ask_lever(&mut peer, bad.clone())["code"], "invalid-request", "{bad}");
    }
    for bad in [
        json!({"op":"cancel-project-copy","project":project,"key":""}),
        json!({"op":"cancel-project-copy","project":project,"key":"k".repeat(129)}),
        json!({"op":"project-copies","project":project,"id":"i".repeat(129)}),
        json!({"op":"project-copies","project":project,"before":"\n"}),
    ] {
        assert_eq!(ask_lever(&mut peer, bad)["code"], "invalid-request");
    }
    let db = rusqlite::Connection::open(lever.database()).unwrap();
    refuse_writes(&db, "INSERT ON project_copies");
    assert_eq!(ask_lever(&mut peer, request.clone())["code"], "storage-error");
    assert!(listed(&mut peer, &project).is_empty());
    assert_eq!(fs::read_dir(lever.state.join("copies")).unwrap().count(), 0);
    assert_eq!(fs::read(source.join("notes")).unwrap(), b"keep");
    db.execute_batch("DROP TRIGGER refused").unwrap();
    let copy = create(&mut peer, &request);
    assert_eq!(fs::read(working(&copy).join("notes")).unwrap(), b"keep");
}

#[test]
fn copy_pages_and_lookup_are_bounded_and_scoped_to_the_selected_project() {
    let dir = TempDir::new();
    let source = dir.0.join("Book");
    let other = dir.0.join("Other");
    fs::create_dir(&source).unwrap();
    fs::create_dir(&other).unwrap();
    let lever = RunningLever::start(&dir.0, my_uid(), my_uid());
    let mut peer = handshake(&lever.surface);
    let project = open(&mut peer, &source);
    let second = open(&mut peer, &other);
    let copies = (0..17)
        .map(|i| {
            create(
                &mut peer,
                &json!({"op":"create-project-copy","project":project,"key":i.to_string()}),
            )
        })
        .collect::<Vec<_>>();
    let page = ask_lever(&mut peer, json!({"op":"project-copies","project":project}));
    assert_eq!(page["copies"].as_array().unwrap().len(), 16);
    assert_eq!(page["before"], copies[1]["id"]);
    assert_eq!(page["copies"][0]["copy"], copies[16]);
    let tail = ask_lever(
        &mut peer,
        json!({"op":"project-copies","project":project,"before":page["before"]}),
    );
    assert!(tail["before"].is_null());
    assert_eq!(tail["copies"].as_array().unwrap().len(), 1);
    assert_eq!(tail["copies"][0]["copy"], copies[0]);
    let id = &copies[3]["id"];
    let single = ask_lever(&mut peer, json!({"op":"project-copies","project":project,"id":id}));
    assert_eq!(single["copies"].as_array().unwrap().len(), 1);
    assert_eq!(single["copies"][0]["copy"], copies[3]);
    for bad in [
        json!({"op":"project-copies","project":second,"id":id}),
        json!({"op":"project-copies","project":second,"before":id}),
        json!({"op":"project-copies","project":project,"id":id,"before":id}),
        json!({"op":"project-copies","project":"unknown"}),
    ] {
        assert_eq!(ask_lever(&mut peer, bad)["code"], "invalid-request");
    }
}

#[test]
fn clean_choices_read_packed_local_objects_without_running_project_code_or_fetching() {
    let dir = TempDir::new();
    let source = dir.0.join("Book");
    let first = repo(&source);
    git(&source, &["branch", "first"]);
    git(&source, &["update-ref", "refs/remotes/origin/trunk", &first]);
    git(
        &source,
        &["symbolic-ref", "refs/remotes/origin/HEAD", "refs/remotes/origin/trunk"],
    );
    fs::write(source.join("text"), "second").unwrap();
    fs::write(source.join("setup"), "#!/bin/sh\ntouch ran\n").unwrap();
    fs::set_permissions(source.join("setup"), fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(source.join(".gitattributes"), "text filter=trap\n").unwrap();
    git(&source, &["add", "."]);
    git(&source, &["commit", "-m", "second"]);
    let head = git(&source, &["rev-parse", "HEAD"]);
    git(&source, &["gc", "--quiet"]);
    fs::write(source.join("text"), "later edit").unwrap();
    fs::write(source.join("untracked"), "idea").unwrap();
    git(&source, &["config", "filter.trap.smudge", "./setup"]);
    git(&source, &["config", "filter.trap.clean", "./setup"]);
    git(&source, &["config", "core.hooksPath", "hooks"]);
    git(&source, &["config", "remote.origin.url", "file:///nonexistent"]);
    fs::create_dir(source.join("hooks")).unwrap();
    fs::copy(source.join("setup"), source.join("hooks/post-checkout")).unwrap();
    let config = fs::read(source.join(".git/config")).unwrap();
    let before = git(&source, &["show-ref"]);
    let lever = RunningLever::start(&dir.0, my_uid(), my_uid());
    let mut peer = handshake(&lever.person);
    let project = open(&mut peer, &source);
    for (start, revision, branch, text) in [
        (json!({"revision":"HEAD"}), &head, json!("main"), "second"),
        (json!({"branch":"first"}), &first, json!("first"), "original"),
        (json!({"revision":first}), &first, Value::Null, "original"),
        (json!("remote-default"), &first, json!("origin/trunk"), "original"),
    ] {
        let request = json!({"op":"create-project-copy","project":project,"start":start,"key":start.to_string()});
        let copy = create(&mut peer, &request);
        assert_eq!(copy["start"], start);
        assert_eq!(copy["exclusions"], json!([]));
        assert_eq!(copy["git"]["source_branch"], branch);
        assert_eq!(copy["git"]["base_revision"], revision.as_str());
        assert_eq!(copy["git"]["source_revision"], revision.as_str());
        let path = working(&copy);
        assert!(copy["git"]["branch"].as_str().unwrap().starts_with("lever/c-"));
        assert_eq!(git(path, &["branch", "--show-current"]), copy["git"]["branch"]);
        assert_eq!(git(path, &["rev-parse", "HEAD"]), *revision);
        assert_eq!(git(path, &["status", "--porcelain"]), "");
        assert_eq!(git(path, &["rev-list", "--count", "HEAD"]), "1");
        git(path, &["fsck", "--no-dangling"]);
        assert_eq!(fs::read_to_string(path.join("text")).unwrap(), text);
        assert!(!path.join("untracked").exists());
        assert!(!path.join("ran").exists());
        assert!(!path.join(".git/hooks/post-checkout").exists());
        assert!(!path.join(".git/lever-source").exists());
        let private = fs::read_to_string(path.join(".git/config")).unwrap();
        for setting in ["hooksPath", "filter", "remote", "nonexistent", "setup"] {
            assert!(!private.contains(setting));
        }
        if revision == &head {
            assert_eq!(path.join("setup").metadata().unwrap().mode() & 0o7777, 0o700);
        }
    }
    assert!(!source.join("ran").exists());
    assert_eq!(fs::read(source.join(".git/config")).unwrap(), config);
    assert_eq!(git(&source, &["show-ref"]), before);
    assert_eq!(fs::read(source.join("text")).unwrap(), b"later edit");
}

#[test]
fn linked_git_worktrees_keep_unique_changes_and_excluded_objects_out_of_the_copy() {
    let dir = TempDir::new();
    let main = dir.0.join("Book");
    let source = dir.0.join("Linked");
    let original = repo(&main);
    git(&main, &["worktree", "add", "-b", "next", source.to_str().unwrap()]);
    fs::create_dir(source.join("target")).unwrap();
    fs::create_dir(source.join("private")).unwrap();
    for name in [".env", "target/cache", "private/.env", "private/draft", "keep", "extra"] {
        fs::write(source.join(name), name).unwrap();
    }
    symlink("../Book/text", source.join("link")).unwrap();
    fs::write(source.join(".gitignore"), "keep\n*.bak\n").unwrap();
    git(&source, &["add", "-f", "."]);
    git(
        &source,
        &[
            "update-index",
            "--add",
            "--cacheinfo",
            &format!("160000,{original},vendor"),
        ],
    );
    git(&source, &["commit", "-m", "tracked exclusions"]);
    let revision = git(&source, &["rev-parse", "HEAD"]);
    let objects =
        ["private/.env", "private/draft", "link"].map(|name| git(&source, &["rev-parse", &format!("HEAD:{name}")]));
    fs::create_dir_all(source.join("vendor")).unwrap();
    fs::write(source.join("vendor/extra"), "from submodule").unwrap();
    fs::write(source.join("keep"), "manual edit").unwrap();
    fs::write(source.join("note.bak"), "ignored").unwrap();
    fs::write(source.join("local"), "excluded").unwrap();
    fs::write(main.join(".git/info/exclude"), "local\n").unwrap();
    fs::write(source.join(".env"), "edited").unwrap();
    git(&source, &["add", ".env"]);
    let staged = git(&source, &["rev-parse", ":.env"]);
    git(&source, &["rm", "extra"]);
    let before = git(&main, &["worktree", "list", "--porcelain"]);
    let index = git(&source, &["ls-files", "--stage"]);
    let lever = RunningLever::start(&dir.0, my_uid(), my_uid());
    let mut peer = handshake(&lever.person);
    let project = open(&mut peer, &source);
    for start in [json!("current"), json!({"revision":"HEAD"})] {
        let copy = create(
            &mut peer,
            &json!({"op":"create-project-copy","project":project,"key":start.to_string(),"start":start,"exclude":["private"]}),
        );
        let path = working(&copy);
        assert_eq!(copy["git"]["source_branch"], "next");
        assert_eq!(copy["git"]["source_revision"], revision);
        assert_ne!(copy["git"]["base_revision"], revision);
        assert_eq!(copy["git"]["base_revision"], git(path, &["rev-parse", "HEAD"]));
        assert_eq!(
            git(path, &["worktree", "list", "--porcelain"]).lines().next(),
            Some(format!("worktree {}", path.display()).as_str())
        );
        for reason in ["requested", "link", "submodule"] {
            assert_eq!(excluded(&copy, reason), 1);
        }
        assert!(!copy["exclusions"].to_string().contains("private/"));
        for name in [".env", "target/cache"] {
            assert_eq!(fs::read_to_string(path.join(name)).unwrap(), name);
        }
        for name in ["private", "link", "vendor", "local", "note.bak"] {
            assert!(path.join(name).symlink_metadata().is_err(), "{name}");
        }
        for object in objects.iter().chain([&staged, &revision, &original]) {
            assert!(!git_output(path, &["cat-file", "-e", object]).status.success());
        }
        assert!(!path.join(".git/objects/info/alternates").exists());
        git(path, &["fsck", "--no-dangling"]);
        if start == "current" {
            assert_eq!(excluded(&copy, "ignored"), 2);
            assert_eq!(excluded(&copy, "sensitive-edit"), 1);
            assert_eq!(fs::read(path.join("keep")).unwrap(), b"manual edit");
            assert_eq!(git(path, &["status", "--porcelain"]), "D  extra\n M keep");
        } else {
            assert_eq!(fs::read(path.join("keep")).unwrap(), b"keep");
            assert_eq!(git(path, &["status", "--porcelain"]), "");
        }
    }
    assert_eq!(git(&main, &["worktree", "list", "--porcelain"]), before);
    assert_eq!(git(&source, &["ls-files", "--stage"]), index);
    assert_eq!(fs::read(source.join(".env")).unwrap(), b"edited");
}

#[test]
fn a_copy_takes_a_commit_to_compare_with_and_keeps_committed_files_whatever_their_names() {
    let dir = TempDir::new();
    let source = dir.0.join("Book");
    let first = repo(&source);
    for name in ["secrets/tests.rs", "build/run.sh", ".env"] {
        fs::create_dir_all(source.join(name).parent().unwrap()).unwrap();
        fs::write(source.join(name), "committed").unwrap();
    }
    git(&source, &["add", "-f", "."]);
    git(&source, &["commit", "-m", "second"]);
    let second = git(&source, &["rev-parse", "HEAD"]);
    fs::write(source.join(".env"), "private").unwrap();
    fs::write(source.join("secrets/mine"), "private").unwrap();
    let lever = RunningLever::start(&dir.0, my_uid(), my_uid());
    let mut peer = handshake(&lever.surface);
    let project = open(&mut peer, &source);
    let request = json!({"op":"create-project-copy","project":project,"key":"compare","compare_with":first});
    let copy = create(&mut peer, &request);
    let path = working(&copy);
    assert_eq!(
        copy["git"]["compared"],
        json!({"source_revision":first,"revision":first})
    );
    assert_eq!(copy["git"]["base_revision"], second);
    assert_eq!(git(path, &["rev-parse", "lever-base"]), first);
    assert_eq!(
        git(path, &["diff", "--name-only", "lever-base", "HEAD"]),
        ".env\nbuild/run.sh\nsecrets/tests.rs"
    );
    assert_eq!(git(path, &["status", "--porcelain"]), "");
    for name in ["secrets/tests.rs", "build/run.sh", ".env"] {
        assert_eq!(fs::read(path.join(name)).unwrap(), b"committed", "{name}");
    }
    assert!(!path.join("secrets/mine").exists());
    for (reason, name) in [("sensitive", "secrets/mine"), ("sensitive-edit", ".env")] {
        let row = json!({"reason":reason,"count":1,"examples":[name]});
        assert!(copy["exclusions"].as_array().unwrap().contains(&row), "{copy}");
    }
    assert_eq!(create(&mut peer, &request), copy);
    for (key, id) in [
        ("compare", second.as_str()),
        ("short", &first[..10]),
        ("missing", "0123456789012345678901234567890123456789"),
    ] {
        let mut other = request.clone();
        other["key"] = json!(key);
        other["compare_with"] = json!(id);
        assert_eq!(ask_lever(&mut peer, other)["code"], "invalid-request", "{key}");
    }
    assert_eq!(listed(&mut peer, &project).len(), 1);
}

#[test]
fn a_bad_or_unavailable_revision_and_conflicting_branch_never_fall_back_to_the_original() {
    let dir = TempDir::new();
    let source = dir.0.join("Book");
    repo(&source);
    let lever = RunningLever::start(&dir.0, my_uid(), my_uid());
    let mut peer = handshake(&lever.person);
    let project = open(&mut peer, &source);
    let request = json!({"op":"create-project-copy","project":project,"key":"one","branch":"draft"});
    for (field, value) in [
        ("start", json!("remote-default")),
        ("start", json!({"branch":"missing"})),
        ("start", json!({"branch":"../../config"})),
        ("start", json!({"revision":"HEAD~1"})),
        ("start", json!({"revision":"0123456789012345678901234567890123456789"})),
        ("branch", json!("main")),
        ("branch", json!("-cmd")),
        ("branch", json!("a..b")),
        ("branch", json!("refs/heads/old")),
    ] {
        let mut bad = request.clone();
        bad[field] = value;
        assert_eq!(ask_lever(&mut peer, bad.clone())["reply"], "error", "{bad}");
    }
    assert!(listed(&mut peer, &project).is_empty());
    assert_eq!(fs::read_dir(lever.state.join("copies")).unwrap().count(), 0);
    let copy = create(&mut peer, &request);
    let mut conflict = request.clone();
    conflict["key"] = json!("two");
    assert_eq!(ask_lever(&mut peer, conflict)["code"], "invalid-request");
    assert_eq!(listed(&mut peer, &project).len(), 1);
    fs::write(working(&copy).join("extra"), "unique").unwrap();
    git(working(&copy), &["add", "."]);
    git(working(&copy), &["commit", "-m", "local work"]);
    assert_eq!(create(&mut peer, &request), copy);
    assert_eq!(git(working(&copy), &["show", "HEAD:extra"]), "unique");
    assert!(!source.join("extra").exists());
    assert_eq!(git(&source, &["status", "--porcelain"]), "");
}

#[test]
fn git_metadata_links_and_alternates_do_not_redirect_a_copy_to_another_location() {
    for name in ["HEAD", "index", "objects", "loose", "pack", "alternates", "gitdir"] {
        let dir = TempDir::new();
        let source = dir.0.join("Book");
        let head = repo(&source);
        let gitdir = source.join(".git");
        let elsewhere = dir.0.join("other");
        match name {
            "alternates" => {
                fs::write(gitdir.join("objects/info/alternates"), "/nonexistent\n").unwrap();
            }
            "gitdir" => {
                fs::rename(&gitdir, &elsewhere).unwrap();
                fs::write(&gitdir, format!("gitdir: {}\n", elsewhere.display())).unwrap();
            }
            _ => {
                let path = match name {
                    "loose" => gitdir.join("objects").join(&head[..2]).join(&head[2..]),
                    "pack" => {
                        git(&source, &["gc", "--quiet"]);
                        gitdir.join("objects/pack")
                    }
                    _ => gitdir.join(name),
                };
                fs::rename(&path, &elsewhere).unwrap();
                symlink(&elsewhere, &path).unwrap();
            }
        }
        let lever = RunningLever::start(&dir.0, my_uid(), my_uid());
        let mut peer = handshake(&lever.person);
        let project = open(&mut peer, &source);
        let reply = ask_lever(
            &mut peer,
            json!({"op":"create-project-copy","project":project,"key":"draft"}),
        );
        assert_eq!(reply["code"], "project-error", "{name}: {reply}");
        assert!(listed(&mut peer, &project).is_empty());
        assert_eq!(fs::read_dir(lever.state.join("copies")).unwrap().count(), 0);
        assert_eq!(fs::read(source.join("text")).unwrap(), b"original");
    }
}

#[test]
fn conflicts_and_incomplete_indexes_require_a_deliberate_clean_start() {
    let dir = TempDir::new();
    let source = dir.0.join("Book");
    repo(&source);
    git(&source, &["switch", "-c", "other"]);
    fs::write(source.join("text"), "one").unwrap();
    git(&source, &["commit", "-am", "other"]);
    git(&source, &["switch", "main"]);
    fs::write(source.join("text"), "two").unwrap();
    git(&source, &["commit", "-am", "main"]);
    assert!(!git_output(&source, &["merge", "other"]).status.success());
    let index = fs::read(source.join(".git/index")).unwrap();
    let lever = RunningLever::start(&dir.0, my_uid(), my_uid());
    let mut peer = handshake(&lever.person);
    let project = open(&mut peer, &source);
    let current = json!({"op":"create-project-copy","project":project,"key":"draft"});
    assert_eq!(ask_lever(&mut peer, current.clone())["code"], "project-error");
    assert!(listed(&mut peer, &project).is_empty());
    let mut clean = current.clone();
    clean["start"] = json!({"revision":"HEAD"});
    let copy = create(&mut peer, &clean);
    assert_eq!(fs::read(working(&copy).join("text")).unwrap(), b"two");
    assert_eq!(fs::read(source.join(".git/index")).unwrap(), index);
    git(&source, &["merge", "--abort"]);
    fs::write(source.join("idea"), "unfinished").unwrap();
    git(&source, &["add", "--intent-to-add", "idea"]);
    let current = json!({"op":"create-project-copy","project":project,"key":"unfinished"});
    assert_eq!(ask_lever(&mut peer, current)["code"], "project-error");
    assert_eq!(listed(&mut peer, &project).len(), 1);
}

#[test]
fn a_repository_without_a_commit_keeps_staged_and_untracked_work() {
    let dir = TempDir::new();
    let source = dir.0.join("Book");
    fs::create_dir(&source).unwrap();
    git(&source, &["init", "-b", "main"]);
    fs::write(source.join("idea"), "initial").unwrap();
    git(&source, &["add", "idea"]);
    fs::write(source.join("idea"), "edited").unwrap();
    fs::write(source.join("note"), "untracked").unwrap();
    let lever = RunningLever::start(&dir.0, my_uid(), my_uid());
    let mut peer = handshake(&lever.person);
    let project = open(&mut peer, &source);
    let copy = create(
        &mut peer,
        &json!({"op":"create-project-copy","project":project,"key":"current"}),
    );
    assert!(copy["git"]["source_revision"].is_null() && copy["git"]["base_revision"].is_null());
    assert_eq!(copy["git"]["source_branch"], "main");
    assert_eq!(git(working(&copy), &["show", ":idea"]), "initial");
    assert_eq!(
        git(working(&copy), &["status", "--porcelain"]),
        git(&source, &["status", "--porcelain"])
    );
    assert_eq!(
        ask_lever(
            &mut peer,
            json!({"op":"create-project-copy","project":project,"key":"clean","start":{"revision":"HEAD"}})
        )["code"],
        "invalid-request"
    );
}

#[test]
fn private_directories_and_git_administration_cannot_be_selected_as_ordinary_source_folders() {
    let dir = TempDir::new();
    let home = dir.0.join("lever-home");
    let secret = home.join(".ssh/nested");
    let source = dir.0.join("Book");
    let bare = dir.0.join("Archive.git");
    fs::create_dir_all(&secret).unwrap();
    fs::create_dir(&bare).unwrap();
    git(&bare, &["init", "--bare", "-b", "main"]);
    repo(&source);
    let lever = RunningLever::start(&dir.0, my_uid(), my_uid());
    let mut peer = handshake(&lever.person);
    let refused = ask_lever(&mut peer, json!({"op":"open-project","path":home}));
    assert_eq!(refused["code"], "project-error");
    for folder in [&secret, &lever.state, &source.join(".git/objects"), &bare] {
        let project = open(&mut peer, folder);
        let reply = ask_lever(
            &mut peer,
            json!({"op":"create-project-copy","project":project,"key":"protected"}),
        );
        assert_eq!(reply["reply"], "error", "{folder:?}: {reply}");
        assert!(listed(&mut peer, &project).is_empty());
    }
    fs::rename(&bare, source.join("archive")).unwrap();
    let project = open(&mut peer, &source);
    let copy = create(
        &mut peer,
        &json!({"op":"create-project-copy","project":project,"key":"work"}),
    );
    assert_eq!(excluded(&copy, "git-metadata"), 1);
    assert!(!working(&copy).join("archive").exists());
}

#[test]
fn tracked_files_below_ignored_directories_survive_and_an_index_lock_stops_only_current_work() {
    let dir = TempDir::new();
    let source = dir.0.join("Book");
    repo(&source);
    fs::create_dir_all(source.join("old/figures")).unwrap();
    fs::write(source.join("old/figures/one"), "image").unwrap();
    git(&source, &["add", "old"]);
    git(&source, &["commit", "-m", "old image"]);
    fs::write(source.join(".gitignore"), "old/\n").unwrap();
    fs::write(source.join("old/figures/one"), "edited").unwrap();
    fs::write(source.join("old/figures/two"), "ignored").unwrap();
    let lock = source.join(".git/index.lock");
    fs::write(&lock, "pending").unwrap();
    let lever = RunningLever::start(&dir.0, my_uid(), my_uid());
    let mut peer = handshake(&lever.person);
    let project = open(&mut peer, &source);
    let current = json!({"op":"create-project-copy","project":project,"key":"current"});
    assert_eq!(ask_lever(&mut peer, current.clone())["code"], "project-error");
    let clean = create(
        &mut peer,
        &json!({"op":"create-project-copy","project":project,"key":"clean","start":{"revision":"HEAD"}}),
    );
    assert_eq!(fs::read(working(&clean).join("old/figures/one")).unwrap(), b"image");
    assert_eq!(fs::read(&lock).unwrap(), b"pending");
    fs::remove_file(lock).unwrap();
    let copy = create(&mut peer, &current);
    assert_eq!(fs::read(working(&copy).join("old/figures/one")).unwrap(), b"edited");
    assert!(!working(&copy).join("old/figures/two").exists());
    assert_eq!(excluded(&copy, "ignored"), 1);
}

#[test]
fn a_project_opened_again_after_a_restart_keeps_its_identity_and_takes_its_first_copy() {
    let dir = TempDir::new();
    let source = dir.0.join("Book");
    fs::create_dir(&source).unwrap();
    fs::write(source.join("text"), "draft").unwrap();
    let mut lever = RunningLever::start(&dir.0, my_uid(), my_uid());
    let mut peer = handshake(&lever.person);
    let project = open(&mut peer, &source);
    lever.signal(libc::SIGTERM);
    assert!(lever.wait().success());
    let restarted = RunningLever::start(&dir.0, my_uid(), my_uid());
    let mut peer = handshake(&restarted.person);
    assert_eq!(open(&mut peer, &source), project);
    assert!(listed(&mut peer, &project).is_empty());
    let copy = create(
        &mut peer,
        &json!({"op":"create-project-copy","project":project,"key":"draft"}),
    );
    assert_eq!(copy["project"], project);
    assert_eq!(fs::read(working(&copy).join("text")).unwrap(), b"draft");
    assert_eq!(listed(&mut peer, &project)[0]["copy"], copy);
}

#[test]
fn databases_with_other_names_and_the_work_beside_them_are_never_touched() {
    let dir = TempDir::new();
    let source = dir.0.join("Book");
    fs::create_dir(&source).unwrap();
    fs::write(source.join("text"), "draft").unwrap();
    let script = write_script(&dir.0, &json!({"turns":[{"chunks":["Done."]}]}));
    let threads = dir.0.join("thread-files");
    let stub = Stub::new(&script).lever_args(&["--thread-files", threads.to_str().unwrap()]);
    let start = || stub.start(&dir.0, my_uid());
    let ask = |project: &Value| json!({"op":"create-project-copy","project":project,"key":"draft"});

    let mut lever = start();
    let mut peer = handshake(&lever.person);
    let project = open(&mut peer, &source);
    let copy = create(&mut peer, &ask(&project));
    let (thread, turn) = send(&mut peer, None, "Read the draft");
    turn_events(&mut peer, &thread, turn);
    let mut left = vec![
        working(&copy).join("text"),
        working(&copy).join("new page"),
        lever.state.join("attachments").join(&thread).join("page.png"),
        lever.state.join("limited-homes").join(&thread).join("session"),
        lever.state.join("review-homes").join(&thread).join("session"),
        threads.join(&thread).join("profile"),
    ];
    for path in &left {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "not saved anywhere else").unwrap();
    }
    lever.kill_and_wait();
    let database = lever.database();
    let current = database.file_name().unwrap().to_str().unwrap();
    let (version, fingerprint) = current
        .strip_prefix("lever-v")
        .and_then(|rest| rest.strip_suffix(".sqlite"))
        .and_then(|rest| rest.split_once('-'))
        .unwrap();
    let version: u32 = version.parse().unwrap();
    for kind in ["", "-wal", "-shm"] {
        let saved = lever.state.join(format!("{current}{kind}"));
        assert!(fs::metadata(&saved).unwrap().len() > 0, "{kind}");
        for name in [
            "lever.sqlite".to_owned(),
            format!("lever-v{}-{fingerprint}.sqlite", version - 1),
            format!("lever-v{}-{fingerprint}.sqlite", version + 1),
            format!("lever-v{version}-0a1b2c3d.sqlite"),
        ] {
            let other = lever.state.join(format!("{name}{kind}"));
            fs::copy(&saved, &other).unwrap();
            fs::set_permissions(&other, fs::Permissions::from_mode(0o640)).unwrap();
            left.push(other);
        }
        fs::remove_file(saved).unwrap();
    }
    let look = || {
        left.iter()
            .map(|path| {
                let found = fs::metadata(path).unwrap();
                let same = (found.ino(), found.mode(), found.mtime(), found.mtime_nsec());
                (path, same, fs::read(path).unwrap())
            })
            .collect::<Vec<_>>()
    };
    let before = look();

    let mut lever = start();
    let mut peer = handshake(&lever.person);
    assert_eq!(ask_lever(&mut peer, json!({"op":"list"}))["threads"], json!([]));
    assert_eq!(ask_lever(&mut peer, json!({"op":"projects"}))["projects"], json!([]));
    let again = open(&mut peer, &source);
    let later = create(&mut peer, &ask(&again));
    assert_ne!(working(&later), working(&copy));
    let (kept, turn) = send(&mut peer, None, "Read it again");
    turn_events(&mut peer, &kept, turn);
    let (passing, turn) = send(&mut peer, None, "Read it once");
    turn_events(&mut peer, &passing, turn);
    let deleted = ask_lever(&mut peer, json!({"op":"delete","thread":passing}));
    assert_eq!(deleted["reply"], "deleted", "{deleted}");
    lever.signal(libc::SIGTERM);
    assert!(lever.wait().success());
    assert!(look() == before);

    let lever = start();
    let mut peer = handshake(&lever.person);
    let threads = ask_lever(&mut peer, json!({"op":"list"}))["threads"].clone();
    assert_eq!(threads.as_array().unwrap().len(), 1, "{threads}");
    assert_eq!(threads[0]["thread"], kept);
    assert_eq!(listed(&mut peer, &again)[0]["copy"], later);
    assert!(look() == before);
}

#[test]
fn current_work_never_silently_loses_ignore_rules_from_a_hard_link() {
    let dir = TempDir::new();
    let source = dir.0.join("Book");
    repo(&source);
    fs::write(source.join("draft"), "local").unwrap();
    let rules = dir.0.join("ignore");
    fs::write(&rules, "draft\n").unwrap();
    fs::hard_link(&rules, source.join(".gitignore")).unwrap();
    let lever = RunningLever::start(&dir.0, my_uid(), my_uid());
    let mut peer = handshake(&lever.person);
    let project = open(&mut peer, &source);
    let start = json!({"op":"create-project-copy","project":project,"key":"draft"});
    let failed = ask_lever(&mut peer, start.clone());
    assert_eq!(failed["code"], "project-error", "{failed}");
    assert!(listed(&mut peer, &project).is_empty());
    assert_eq!(fs::read_dir(lever.state.join("copies")).unwrap().count(), 0);
    assert_eq!(fs::read(&rules).unwrap(), b"draft\n");
    assert_eq!(fs::read(source.join("draft")).unwrap(), b"local");
    fs::remove_file(rules).unwrap();
    let copy = create(&mut peer, &start);
    assert!(!working(&copy).join("draft").exists());
    assert_eq!(excluded(&copy, "ignored"), 1);
}

#[test]
fn replacing_a_submodule_with_ordinary_work_preserves_both_staged_and_later_edits() {
    let dir = TempDir::new();
    let source = dir.0.join("Book");
    let original = repo(&source);
    git(
        &source,
        &[
            "update-index",
            "--add",
            "--cacheinfo",
            &format!("160000,{original},vendor"),
        ],
    );
    git(&source, &["commit", "-m", "submodule"]);
    git(&source, &["rm", "--cached", "vendor"]);
    fs::create_dir_all(source.join("vendor")).unwrap();
    fs::write(source.join("vendor/note"), "staged").unwrap();
    git(&source, &["add", "vendor"]);
    fs::write(source.join("vendor/note"), "revised").unwrap();
    let lever = RunningLever::start(&dir.0, my_uid(), my_uid());
    let mut peer = handshake(&lever.person);
    let project = open(&mut peer, &source);
    let copy = create(
        &mut peer,
        &json!({"op":"create-project-copy","project":project,"key":"book"}),
    );
    assert_eq!(fs::read(working(&copy).join("vendor/note")).unwrap(), b"revised");
    assert_eq!(git(working(&copy), &["show", ":vendor/note"]), "staged");
}

#[test]
fn both_local_ignore_files_honor_the_first_rule_after_a_byte_order_mark() {
    let dir = TempDir::new();
    let source = dir.0.join("Book");
    repo(&source);
    fs::write(source.join(".gitignore"), "\u{feff}private.txt\n").unwrap();
    fs::write(source.join(".git/info/exclude"), "\u{feff}local.json\n").unwrap();
    fs::write(source.join("private.txt"), "private").unwrap();
    fs::write(source.join("local.json"), "local").unwrap();
    let lever = RunningLever::start(&dir.0, my_uid(), my_uid());
    let mut peer = handshake(&lever.person);
    let project = open(&mut peer, &source);
    let copy = create(
        &mut peer,
        &json!({"op":"create-project-copy","project":project,"key":"book"}),
    );
    assert!(!working(&copy).join("private.txt").exists());
    assert!(!working(&copy).join("local.json").exists());
    assert_eq!(excluded(&copy, "ignored"), 2);
}

#[test]
fn an_ignored_file_replacing_a_tracked_directory_stays_out() {
    let dir = TempDir::new();
    let source = dir.0.join("Book");
    repo(&source);
    fs::create_dir(source.join("cache")).unwrap();
    fs::write(source.join("cache/note"), "tracked").unwrap();
    git(&source, &["add", "cache"]);
    git(&source, &["commit", "-m", "note"]);
    fs::remove_dir_all(source.join("cache")).unwrap();
    fs::write(source.join("cache"), "local only").unwrap();
    fs::write(source.join(".gitignore"), "cache\n").unwrap();
    let lever = RunningLever::start(&dir.0, my_uid(), my_uid());
    let mut peer = handshake(&lever.person);
    let project = open(&mut peer, &source);
    let copy = create(
        &mut peer,
        &json!({"op":"create-project-copy","project":project,"key":"book"}),
    );
    assert!(!working(&copy).join("cache").exists());
    assert_eq!(git(working(&copy), &["show", ":cache/note"]), "tracked");
    assert_eq!(excluded(&copy, "ignored"), 1);
}

#[test]
fn a_symlink_in_place_of_ignore_rules_stops_current_work_without_following_it() {
    let dir = TempDir::new();
    let source = dir.0.join("Book");
    repo(&source);
    fs::write(source.join("draft"), "local").unwrap();
    fs::write(dir.0.join("rules"), "draft\n").unwrap();
    symlink("../rules", source.join(".gitignore")).unwrap();
    let lever = RunningLever::start(&dir.0, my_uid(), my_uid());
    let mut peer = handshake(&lever.person);
    let project = open(&mut peer, &source);
    let reply = ask_lever(
        &mut peer,
        json!({"op":"create-project-copy","project":project,"key":"book"}),
    );
    assert_eq!(reply["code"], "project-error", "{reply}");
    assert!(listed(&mut peer, &project).is_empty());
    assert_eq!(fs::read_dir(lever.state.join("copies")).unwrap().count(), 0);
}

#[test]
fn local_clones_with_shared_loose_or_packed_objects_get_an_independent_store() {
    for packed in [false, true] {
        let dir = TempDir::new();
        let upstream = dir.0.join("Book");
        let source = dir.0.join("Draft");
        let head = repo(&upstream);
        if packed {
            git(&upstream, &["gc", "--quiet"]);
        }
        git(&dir.0, &["clone", "--local", "Book", "Draft"]);
        let objects = source.join(".git/objects");
        let linked = if packed {
            fs::read_dir(objects.join("pack"))
                .unwrap()
                .find_map(|entry| {
                    let path = entry.unwrap().path();
                    (path.extension().is_some_and(|ext| ext == "pack")).then_some(path)
                })
                .unwrap()
        } else {
            objects.join(&head[..2]).join(&head[2..])
        };
        assert!(linked.metadata().unwrap().nlink() > 1);
        let lever = RunningLever::start(&dir.0, my_uid(), my_uid());
        let mut peer = handshake(&lever.person);
        let project = open(&mut peer, &source);
        for start in [json!("current"), json!({"revision":"HEAD"})] {
            let copy = create(
                &mut peer,
                &json!({"op":"create-project-copy","project":project,"key":start.to_string(),"start":start}),
            );
            let path = working(&copy);
            assert_eq!(git(path, &["rev-parse", "HEAD"]), head);
            assert_eq!(git(path, &["status", "--porcelain"]), "");
            assert_eq!(
                path.join(".git/objects")
                    .join(&head[..2])
                    .join(&head[2..])
                    .metadata()
                    .unwrap()
                    .nlink(),
                1
            );
        }
    }
}

#[test]
fn branch_prefixes_are_not_conflicts_for_a_separate_repository() {
    for packed in [false, true] {
        let dir = TempDir::new();
        let source = dir.0.join("Book");
        repo(&source);
        git(&source, &["branch", "lever"]);
        git(&source, &["branch", "feature/one"]);
        if packed {
            git(&source, &["pack-refs", "--all"]);
        }
        let lever = RunningLever::start(&dir.0, my_uid(), my_uid());
        let mut peer = handshake(&lever.person);
        let project = open(&mut peer, &source);
        let base = json!({"op":"create-project-copy","project":project,"key":"default"});
        let default = create(&mut peer, &base);
        assert!(default["git"]["branch"].as_str().unwrap().starts_with("lever/"));
        for branch in ["main/try", "feature"] {
            let mut request = base.clone();
            request["key"] = json!(branch);
            request["start"] = json!({"branch":branch});
            assert_eq!(ask_lever(&mut peer, request.clone())["code"], "invalid-request");
            request["start"] = json!("current");
            request["branch"] = json!(branch);
            let copy = create(&mut peer, &request);
            assert_eq!(git(working(&copy), &["branch", "--show-current"]), branch);
        }
    }
}

#[test]
fn current_work_keeps_the_owners_unstaged_change_to_the_executable_bit() {
    let dir = TempDir::new();
    let source = dir.0.join("Book");
    repo(&source);
    fs::set_permissions(source.join("text"), fs::Permissions::from_mode(0o755)).unwrap();
    git(&source, &["commit", "-am", "executable"]);
    fs::set_permissions(source.join("text"), fs::Permissions::from_mode(0o655)).unwrap();
    let change = git(&source, &["diff", "--summary"]);
    assert!(change.contains("100755 => 100644 text"), "{change}");
    let lever = RunningLever::start(&dir.0, my_uid(), my_uid());
    let mut peer = handshake(&lever.person);
    let project = open(&mut peer, &source);
    let copy = create(
        &mut peer,
        &json!({"op":"create-project-copy","project":project,"key":"book"}),
    );
    assert_eq!(git(working(&copy), &["diff", "--summary"]), change);
    assert_eq!(git(working(&copy), &["diff", "--cached", "--summary"]), "");
}

#[test]
fn ignore_patterns_match_literal_braces_and_keep_the_files_named_inside_them() {
    let dir = TempDir::new();
    let source = dir.0.join("Book");
    repo(&source);
    fs::write(
        source.join(".gitignore"),
        "report{draft,final}.txt\nescaped\\{x,y\\}\nclass[{}]\nleading[-[:digit:]]\ntrailing[[:alpha:]-]\nranges[a-cA-C0-9_-]\n",
    )
    .unwrap();
    fs::write(source.join(".git/info/exclude"), "copy{a,b}\nnumber[[:digit:]{}]\n").unwrap();
    let ignored = [
        "report{draft,final}.txt",
        "copy{a,b}",
        "escaped{x,y}",
        "class{",
        "class}",
        "number}",
        "number5",
        "leading-",
        "leading5",
        "trailing-",
        "trailingb",
        "rangesC",
        "ranges8",
        "ranges-",
    ];
    let kept = [
        "reportdraft.txt",
        "reportfinal.txt",
        "copya",
        "copyb",
        "escapedx",
        "leadingb",
        "trailing5",
        "rangesD",
        "class\\",
        "number\\",
    ];
    for name in ignored.into_iter().chain(kept) {
        fs::write(source.join(name), name).unwrap();
        assert_eq!(
            git_output(&source, &["check-ignore", "-q", name]).status.success(),
            ignored.contains(&name),
            "{name}"
        );
    }
    let lever = RunningLever::start(&dir.0, my_uid(), my_uid());
    let mut peer = handshake(&lever.person);
    let project = open(&mut peer, &source);
    let copy = create(
        &mut peer,
        &json!({"op":"create-project-copy","project":project,"key":"book"}),
    );
    for name in ignored.into_iter().chain(kept) {
        assert_eq!(working(&copy).join(name).exists(), kept.contains(&name), "{name}");
    }
    assert_eq!(excluded(&copy, "ignored"), ignored.len() as u64);
}

#[test]
fn an_ignored_directory_replacing_a_tracked_file_stays_out() {
    let dir = TempDir::new();
    let source = dir.0.join("Book");
    repo(&source);
    fs::remove_file(source.join("text")).unwrap();
    fs::create_dir(source.join("text")).unwrap();
    fs::write(source.join("text/local"), "local").unwrap();
    fs::write(source.join(".gitignore"), "text/\n").unwrap();
    let lever = RunningLever::start(&dir.0, my_uid(), my_uid());
    let mut peer = handshake(&lever.person);
    let project = open(&mut peer, &source);
    let copy = create(
        &mut peer,
        &json!({"op":"create-project-copy","project":project,"key":"book"}),
    );
    assert!(!working(&copy).join("text").exists());
    assert_eq!(git(working(&copy), &["show", ":text"]), "original");
    assert_eq!(excluded(&copy, "ignored"), 1);
}

#[test]
fn current_work_refuses_ambiguous_ignore_classes_without_publishing_any_files() {
    let dir = TempDir::new();
    let source = dir.0.join("Book");
    repo(&source);
    let lever = RunningLever::start(&dir.0, my_uid(), my_uid());
    let mut peer = handshake(&lever.person);
    let project = open(&mut peer, &source);
    for (rules, pattern, file, ignored) in [
        (".gitignore", r"note[\]{}].txt", "note}.txt", true),
        (".git/info/exclude", r"line[\]].txt", "line].txt", true),
        (".gitignore", "draft[1{a,b}", "draft[1a", false),
        (".gitignore", "[[:a]{x,y}", "a{x,y}", true),
        (".gitignore", "[[:unknown:]]{1,2}", "z1", false),
        (".gitignore", "draft[0-9-_].txt", "draft-.txt", true),
        (".gitignore", "draft[0-9-_].txt", "draftA.txt", false),
        (".git/info/exclude", "x[a-c-e]", "x-", true),
        (".git/info/exclude", "x[a-c-e]", "xd", false),
        (".gitignore", "key[[:alpha:]-b]", "keyc", true),
        (".gitignore", "key[[:alpha:]-b]", "key-", true),
        (".gitignore", "key[[:digit:]-z]", "keyA", false),
        (".gitignore", "key[[:digit:]-z]", "key-", true),
        (".gitignore", "note[é]", "noteé", false),
    ] {
        fs::write(source.join(rules), pattern).unwrap();
        fs::write(source.join(file), "draft").unwrap();
        assert_eq!(
            git_output(&source, &["check-ignore", "-q", file]).status.success(),
            ignored,
            "{pattern}"
        );
        let reply = ask_lever(
            &mut peer,
            json!({"op":"create-project-copy","project":project,"key":"book"}),
        );
        assert_eq!(reply["code"], "project-error", "{pattern}: {reply}");
        assert!(listed(&mut peer, &project).is_empty());
        assert_eq!(fs::read_dir(lever.state.join("copies")).unwrap().count(), 0);
        assert_eq!(fs::read(source.join(file)).unwrap(), b"draft");
        fs::remove_file(source.join(rules)).unwrap();
    }
}

#[test]
fn fork_and_branch_preserve_project_files_and_can_run_in_a_checked_copy() {
    let dir = TempDir::new();
    let source = dir.0.join("Book");
    let head = repo(&source);
    fs::write(source.join("text"), "editing").unwrap();
    let report_folder = json!({"steps":[{"kind":"text","text":"{cwd}"}]});
    let script = write_script(&dir.0, &json!({"turns":[report_folder,report_folder,report_folder]}));
    let lever = RunningLever::start_with_stub(&dir.0, my_uid(), &script, None, None);
    let mut peer = handshake(&lever.surface);
    let project = open(&mut peer, &source);
    let sent = ask_lever(
        &mut peer,
        json!({"op":"send","text":"Read","project":project,"cwd":source}),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
    let initial = sent["thread"].as_str().unwrap();
    assert_eq!(text_of(&turn_events(&mut peer, initial, 1)), source.to_str().unwrap());
    let state = || {
        [
            git(&source, &["status", "--porcelain"]),
            git(&source, &["branch", "--list"]),
            git(&source, &["worktree", "list"]),
        ]
    };
    let before = state();
    let latest = ask_lever(&mut peer, json!({"op":"fork-thread","thread":initial,"key":"last"}));
    let branch = ask_lever(
        &mut peer,
        json!({"op":"fork-thread","thread":initial,"key":"before",
        "point":{"turn":1,"message":"message"}}),
    );
    assert_eq!(latest["reply"], "forked", "{latest}");
    assert_eq!(branch["reply"], "forked", "{branch}");
    assert_eq!(state(), before);
    assert_eq!(git(&source, &["rev-parse", "HEAD"]), head);
    assert_eq!(fs::read(source.join("text")).unwrap(), b"editing");
    assert!(listed(&mut peer, &project).is_empty());
    let all = ask_lever(&mut peer, json!({"op":"list"}));
    for row in all["threads"].as_array().unwrap() {
        assert_eq!(row["project"], project);
        assert_eq!(row["cwd"], json!(source));
    }
    let copy = create(
        &mut peer,
        &json!({"op":"create-project-copy","project":project,"key":"separate"}),
    );
    let path = working(&copy);
    let after_copy = state();
    let choose = |id: &Value, original| json!({"op":"choose-fork-copy","thread":id,"project":project,"copy":copy["id"],"original":original});
    assert_eq!(ask_lever(&mut peer, choose(&sent["thread"], false))["reply"], "error");
    let child = &latest["thread"];
    for original in [false, true, false] {
        let chosen = ask_lever(&mut peer, choose(child, original));
        assert_eq!(chosen["reply"], "fork-folder", "{chosen}");
        assert_eq!(chosen["cwd"], if original { json!(source) } else { json!(path) });
    }
    let alias = dir.0.join("Alias");
    symlink(path, &alias).unwrap();
    fs::create_dir(path.join("Notes")).unwrap();
    for cwd in [path, &alias, &alias.join("Notes")] {
        let denied = ask_lever(&mut peer, json!({"op":"send","cwd":cwd,"text":"Open separately"}));
        assert_eq!(denied["reply"], "error", "{denied}");
    }
    assert_eq!(ask_lever(&mut peer, choose(child, false))["reply"], "fork-folder");
    let occupied = ask_lever(&mut peer, choose(&branch["thread"], false));
    assert_eq!(occupied["reply"], "error", "{occupied}");
    let owned = resume(&mut peer, child.as_str().unwrap());
    assert_eq!(owned["copy_id"], copy["id"], "{owned}");
    assert_eq!(owned["fork"]["copy"], copy["id"]);
    let again = ask_lever(&mut peer, json!({"op":"fork-thread","thread":initial,"key":"last"}));
    assert_eq!(again["thread"], *child, "{again}");
    assert_eq!(again["origin"]["copy"], copy["id"], "{again}");
    let saved = dir.0.join("saved-copy");
    fs::rename(path, &saved).unwrap();
    fs::create_dir(path).unwrap();
    let rejected = ask_lever(&mut peer, json!({"op":"send","thread":child,"text":"wrong folder"}));
    assert_eq!(rejected["code"], "project-error", "{rejected}");
    assert_eq!(ask_lever(&mut peer, choose(&branch["thread"], false))["reply"], "error");
    fs::remove_dir(path).unwrap();
    fs::rename(&saved, path).unwrap();
    let changed = dir.0.join("saved-source");
    fs::rename(&source, &changed).unwrap();
    fs::create_dir(&source).unwrap();
    let rejected = ask_lever(&mut peer, json!({"op":"send","thread":child,"text":"changed source"}));
    assert_eq!(rejected["code"], "project-error", "{rejected}");
    fs::remove_dir(&source).unwrap();
    fs::rename(&changed, &source).unwrap();
    let child = child.as_str().unwrap();
    let record = resume(&mut peer, child);
    assert_eq!(record["fork"]["copy"], copy["id"]);
    assert_eq!(record["turns"].as_array().unwrap().len(), 1);
    let (_, n) = send(&mut peer, Some(child), "continue");
    assert_eq!(text_of(&turn_events(&mut peer, child, n)), path.to_str().unwrap());
    assert_eq!(ask_lever(&mut peer, choose(&latest["thread"], true))["reply"], "error");
    assert_eq!(resume(&mut peer, initial)["cwd"], json!(source));
    let next = ask_lever(&mut peer, json!({"op":"fork-thread","thread":child,"key":"another"}));
    assert_eq!(next["reply"], "forked", "{next}");
    let next = resume(&mut peer, next["thread"].as_str().unwrap());
    assert_eq!(next["cwd"], json!(source));
    assert!(next.get("copy_id").is_none());
    assert!(next["fork"].get("copy").is_none());
    assert_eq!(state(), after_copy);
}

#[test]
fn only_a_git_folder_offers_git_starts_and_each_one_copies_that_commit() {
    let dir = TempDir::new();
    let plain = dir.0.join("Notes");
    fs::create_dir(&plain).unwrap();
    let code = dir.0.join("Code");
    fs::create_dir(&code).unwrap();
    let lever = RunningLever::start(&dir.0, my_uid(), my_uid());
    let mut drawer = handshake(&lever.surface);
    let project = open(&mut drawer, &plain);
    let visit = |peer: &mut UnixStream, project: &Value| {
        let reply = ask_lever(peer, json!({"op":"check-work-folder","project":project}));
        assert_eq!(reply["reply"], "work-folder", "{reply}");
        reply
    };
    assert!(visit(&mut drawer, &project).get("git").is_none());

    git(&code, &["init", "-b", "main"]);
    let project = open(&mut drawer, &code);
    assert_eq!(
        visit(&mut drawer, &project)["git"],
        json!({"branch":"main","committed":false,"branches":[]})
    );
    repo(&code);
    git(&code, &["branch", "edition/two"]);
    git(&code, &["pack-refs", "--all"]);
    git(&code, &["branch", "later"]);
    git(&code, &["update-ref", "refs/remotes/origin/trunk", "HEAD"]);
    git(
        &code,
        &["symbolic-ref", "refs/remotes/origin/HEAD", "refs/remotes/origin/trunk"],
    );
    fs::write(code.join("text"), "edited").unwrap();
    assert_eq!(
        visit(&mut drawer, &project)["git"],
        json!({"branch":"main","committed":true,"branches":["edition/two","later","main"],
            "remote_default":"origin/trunk"})
    );
    for (key, start, text) in [
        ("now", json!("current"), "edited"),
        ("commit", json!({"revision":"HEAD"}), "original"),
        ("branch", json!({"branch":"edition/two"}), "original"),
        ("remote", json!("remote-default"), "original"),
    ] {
        let copy = create(
            &mut drawer,
            &json!({"op":"create-project-copy","project":project,"key":key,"start":start}),
        );
        assert_eq!(
            fs::read(working(&copy).join("text")).unwrap(),
            text.as_bytes(),
            "{copy}"
        );
    }
    assert_eq!(fs::read(code.join("text")).unwrap(), b"edited");
}

#[test]
fn a_copy_counts_the_repositories_it_left_out_and_not_its_own_git_folder() {
    let dir = TempDir::new();
    let code = dir.0.join("Code");
    repo(&code);
    for nested in ["+one", "+two", "+zed", "vendor"] {
        repo(&code.join(nested));
    }
    let lever = RunningLever::start(&dir.0, my_uid(), my_uid());
    let mut drawer = handshake(&lever.surface);
    let project = open(&mut drawer, &code);
    let copy = create(
        &mut drawer,
        &json!({"op":"create-project-copy","project":project,"key":"draft"}),
    );
    let copy: crowbar_protocol::lever::ProjectCopy = serde_json::from_value(copy).unwrap();
    assert_eq!(
        copy.left_out().collect::<Vec<_>>(),
        ["4 Git folders (+one/.git, +two/.git, +zed/.git, …)"]
    );
}

#[test]
fn a_copy_can_be_cancelled_as_soon_as_its_request_is_out() {
    let dir = TempDir::new();
    let book = dir.0.join("Book");
    for page in 0..2000 {
        let part = book.join(format!("part-{}", page % 20));
        fs::create_dir_all(&part).unwrap();
        fs::write(part.join(format!("page-{page}")), "page").unwrap();
    }
    let lever = RunningLever::start(&dir.0, my_uid(), my_uid());
    let mut drawer = handshake(&lever.surface);
    let project = open(&mut drawer, &book);
    let start = json!({"op":"create-project-copy","project":project,"key":"draft"});
    drawer.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    for _ in 0..10 {
        write_frame(&mut drawer, &start).unwrap();
        let cancel = json!({"op":"cancel-project-copy","project":project,"key":"draft"});
        let stopped = ask_lever(&mut handshake(&lever.surface), cancel);
        assert_eq!(stopped["reply"], "ok", "{stopped}");
        let ended = read_until(&mut drawer, |frame| frame.get("reply").is_some());
        assert_eq!(ended["code"], "cancelled", "{ended}");
        assert!(listed(&mut drawer, &project).is_empty());
    }
    for part in 1..20 {
        fs::remove_dir_all(book.join(format!("part-{part}"))).unwrap();
    }
    for page in 1..100 {
        fs::remove_file(book.join(format!("part-0/page-{}", page * 20))).unwrap();
    }
    create(&mut drawer, &start);
}

#[test]
fn a_lever_killed_while_it_copies_leaves_no_half_copy_after_the_next_start() {
    let dir = TempDir::new();
    let book = dir.0.join("Book");
    for page in 0..500 {
        let part = book.join(format!("part-{}", page % 20));
        fs::create_dir_all(&part).unwrap();
        fs::write(part.join(format!("page-{page}")), "page").unwrap();
    }
    let mut lever = RunningLever::start(&dir.0, my_uid(), my_uid());
    let mut person = handshake(&lever.person);
    let project = open(&mut person, &book);
    let start = |key: &str| json!({"op":"create-project-copy","project":project,"key":key});
    let first = create(&mut person, &start("first"));
    fs::write(working(&first).join("unique"), "keep").unwrap();
    let copies = lever.state.join("copies");
    let names = || -> Vec<String> {
        let found = fs::read_dir(&copies).unwrap();
        found
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect()
    };
    let _callers = ["one", "two", "three"].map(|key| {
        let mut caller = handshake(&lever.surface);
        write_frame(&mut caller, &start(key)).unwrap();
        caller
    });
    let deadline = Instant::now() + Duration::from_secs(30);
    while names().len() < 4 {
        assert!(Instant::now() < deadline, "{:?}", names());
    }
    lever.kill_and_wait();
    let left = names();
    assert!(left.iter().any(|name| name.starts_with(".copying-")), "{left:?}");
    let restarted = RunningLever::start(&dir.0, my_uid(), my_uid());
    while names().iter().any(|name| name.starts_with(".copying-")) {
        assert!(Instant::now() < deadline, "{:?}", names());
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(fs::read(working(&first).join("unique")).unwrap(), b"keep");
    assert_eq!(fs::read_dir(&book).unwrap().count(), 20);
    let callers = ["one", "two", "three"].map(|key| {
        let mut caller = handshake(&restarted.surface);
        caller.set_read_timeout(Some(Duration::from_secs(60))).unwrap();
        write_frame(&mut caller, &start(key)).unwrap();
        caller
    });
    for mut caller in callers {
        let made = read_until(&mut caller, |frame| frame.get("reply").is_some());
        assert_eq!(made["copy"]["files"], 500, "{made}");
    }
    let mut person = handshake(&restarted.person);
    assert_eq!(listed(&mut person, &project).len(), 4);
}

#[test]
fn a_full_disk_leaves_no_copy_and_says_what_to_do() {
    const HERE: &str = "CROWBAR_LEVER_TEST_SMALL_DISK";
    let Some(done) = std::env::var_os(HERE) else {
        let apart = ["--user", "--map-root-user", "--mount"];
        let allowed = Command::new("unshare").args(apart).arg("true").status();
        if !allowed.is_ok_and(|status| status.success()) {
            eprintln!("skipped: this system lets no one mount a small disk without root");
            return;
        }
        let root = TempDir::new();
        let done = root.0.join("done");
        let ended = Command::new("unshare")
            .args(apart)
            .arg(std::env::current_exe().unwrap())
            .args(["--exact", "--nocapture"])
            .arg(std::thread::current().name().unwrap())
            .env(HERE, &done)
            .output()
            .unwrap();
        assert!(done.exists(), "{}", String::from_utf8_lossy(&ended.stderr));
        return;
    };
    let dir = TempDir::new();
    let noise: Vec<u8> = (0..3_u32 << 18)
        .flat_map(|n| n.wrapping_mul(2_654_435_761).to_le_bytes())
        .collect();
    let [book, code] = ["Book", "Code"].map(|name| {
        let folder = dir.0.join(name);
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("large"), &noise).unwrap();
        folder
    });
    fs::write(book.join("text"), "original").unwrap();
    repo(&code);
    let lever = RunningLever::start(&dir.0, my_uid(), my_uid());
    let copies = lever.state.join("copies");
    fs::create_dir_all(&copies).unwrap();
    let mounted = Command::new("mount")
        .args(["-t", "tmpfs", "-o", "size=1m,mode=700", "tmpfs"])
        .arg(&copies)
        .status();
    assert!(mounted.unwrap().success());
    let mut peer = handshake(&lever.surface);
    for folder in [&code, &book] {
        let project = open(&mut peer, folder);
        let start = json!({"op":"create-project-copy","project":project,"key":"draft"});
        let failed = ask_lever(&mut peer, start);
        assert_eq!(failed["code"], "project-error", "{failed}");
        assert!(
            failed["message"].as_str().unwrap().contains("not enough free space"),
            "{failed}"
        );
        assert_eq!(fs::read_dir(&copies).unwrap().count(), 0);
        assert!(listed(&mut peer, &project).is_empty());
        assert_eq!(fs::read(folder.join("large")).unwrap(), noise);
    }
    let project = open(&mut peer, &book);
    let smaller = json!({"op":"create-project-copy","project":project,"key":"smaller","exclude":["large"]});
    assert_eq!(create(&mut peer, &smaller)["files"], 1);
    fs::write(done, "").unwrap();
}
