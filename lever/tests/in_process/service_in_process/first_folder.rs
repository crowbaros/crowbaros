use super::*;
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

const KEY: &str = "0123456789abcdef0123456789abcdef";

struct Desk {
    state: TempDir,
    home: TempDir,
    svc: Service,
    harness: FakeHarnessHandle,
    log: Log,
    database: PathBuf,
}

impl Desk {
    fn new() -> Self {
        let state = TempDir::new();
        let (svc, harness, log, database) = build_service(&state, full_capabilities(), None);
        Self {
            home: TempDir::new(),
            state,
            svc,
            harness,
            log,
            database,
        }
    }

    fn ask(&mut self, peer: u64, request: &Value) -> Option<Value> {
        self.svc
            .handle_request(peer, false, false, request, &mut self.log)
            .reply
    }

    fn call(&mut self, request: &Value) -> Value {
        match self.ask(1, request) {
            Some(reply) => reply,
            None => project_reply(&mut self.svc, &mut self.log, 1),
        }
    }

    fn folder(&self, name: &str) -> PathBuf {
        let folder = self.home.0.join(name);
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("text"), "original").unwrap();
        folder
    }

    fn open(&mut self, folder: &Path) -> String {
        let saved = self.call(&json!({"op":"open-project","path":folder}));
        saved["project"].as_str().unwrap().to_owned()
    }

    fn copy(&mut self, request: Value) -> Value {
        let mut request = request;
        request["op"] = json!("create-project-copy");
        let reply = self.call(&request);
        assert_eq!(reply["reply"], "project-copy", "{reply}");
        reply["copy"].clone()
    }

    fn visit(&mut self, project: &str) -> Value {
        let reply = self.call(&json!({"op":"check-work-folder","project":project}));
        assert_eq!(reply["reply"], "work-folder", "{reply}");
        reply
    }

    fn threads(&mut self) -> Vec<Value> {
        self.call(&json!({"op":"list"}))["threads"].as_array().unwrap().clone()
    }

    fn start(&mut self, thread: &str, session: &str, mode: &str) {
        drive_init_and_session(&mut self.svc, &self.harness, &mut self.log, thread, session, mode);
    }

    fn work_in(&mut self, folder: &Path, text: &str, mode: &str) -> String {
        let sent = self.call(&json!({"op":"send","text":text,"cwd":folder,"mode":mode}));
        let thread = sent["thread"].as_str().unwrap_or_else(|| panic!("{sent}")).to_owned();
        self.start(&thread, &format!("s-{thread}"), mode);
        thread
    }
}

fn first(project: &str, folder: &Path, workspace: Value) -> Value {
    json!({"op":"send","draft_key":KEY,"text":"Check the ending","project":project,"cwd":folder,
        "workspace":workspace,"mode":"full-access"})
}

fn git(root: &Path, args: &[&str]) {
    let done = Command::new("git")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.org")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.org")
        .current_dir(root)
        .args(args)
        .output()
        .unwrap();
    assert!(
        done.status.success(),
        "{args:?} {}",
        String::from_utf8_lossy(&done.stderr)
    );
}

#[test]
fn a_first_message_works_only_in_the_copy_it_chose_and_keeps_it_across_a_restart() {
    let mut desk = Desk::new();
    let folder = desk.folder("Book");
    fs::write(folder.join(".env"), "secret").unwrap();
    let project = desk.open(&folder);
    let copy = desk.copy(json!({"project":project,"key":"draft"}));
    let id = copy["id"].as_str().unwrap();
    let working = copy["working"]["path"].as_str().unwrap();
    let request = first(&project, &folder, json!({"type":"existing_copy","id":id}));
    assert!(desk.ask(1, &request).is_none());
    let sent = project_reply(&mut desk.svc, &mut desk.log, 1);
    assert_eq!(sent["reply"], "sent", "{sent}");
    let thread = sent["thread"].as_str().unwrap().to_owned();
    let row = &desk.threads()[0];
    assert_eq!(row["cwd"], working);
    assert_eq!(row["project"], json!(project));
    assert_eq!((&row["copy_id"], &row["copy_source"]), (&json!(id), &json!(folder)));

    let listed = desk.call(&json!({"op":"project-copies","project":project}));
    assert_eq!(
        listed["copies"][0]["used_by"],
        json!({"thread":thread,"title":"Check the ending"})
    );
    let mut second = request.clone();
    second["draft_key"] = json!("a".repeat(32));
    let refused = desk.call(&second);
    assert!(
        refused["message"].as_str().unwrap().contains("already uses this copy"),
        "{refused}"
    );
    assert_eq!(desk.threads().len(), 1);

    desk.start(&thread, "s-copy", "full-access");
    wait_for_project_prompt(&mut desk.svc, &desk.harness, &mut desk.log, &thread, 1);
    assert_eq!(fs::read(folder.join("text")).unwrap(), b"original");

    let Desk { state, svc, .. } = desk;
    drop(svc);
    let (mut svc, _, mut log, _) = build_service(&state, full_capabilities(), None);
    let settled = svc.handle_request(1, false, false, &json!({"op":"resolve-draft","key":KEY}), &mut log);
    assert_eq!(settled.reply.unwrap()["thread"], json!(thread));
    let list = svc
        .handle_request(1, false, false, &json!({"op":"list"}), &mut log)
        .reply
        .unwrap();
    assert_eq!(list["threads"][0]["copy_id"], json!(id));
}

#[test]
fn a_changed_copy_is_checked_again_before_the_prompt_and_nothing_goes_to_the_original() {
    let mut desk = Desk::new();
    let folder = desk.folder("Book");
    let project = desk.open(&folder);
    let copy = desk.copy(json!({"project":project,"key":"draft"}));
    let working = PathBuf::from(copy["working"]["path"].as_str().unwrap());
    let sent = desk.call(&first(
        &project,
        &folder,
        json!({"type":"existing_copy","id":copy["id"]}),
    ));
    let thread = sent["thread"].as_str().unwrap().to_owned();
    fs::rename(&working, working.with_extension("away")).unwrap();
    fs::create_dir(&working).unwrap();
    desk.start(&thread, "s-copy", "full-access");
    let deadline = Instant::now() + Duration::from_secs(3);
    let failed = loop {
        desk.svc.on_wake(&mut desk.log);
        let record = desk.call(&json!({"op":"resume","thread":thread}));
        if record["turns"][0]["state"] == "failed" {
            break record;
        }
        assert!(Instant::now() < deadline, "{record}");
        std::thread::sleep(Duration::from_millis(1));
    };
    assert_eq!(failed["cwd"], json!(working));
    assert!(
        !desk
            .harness
            .calls()
            .iter()
            .any(|call| matches!(call, RecordedCall::SendPrompt { .. }))
    );
}

#[test]
fn a_draft_can_only_start_where_it_was_sent_and_a_refusal_starts_nothing() {
    let mut desk = Desk::new();
    let folder = desk.folder("Book");
    let art = desk.folder("Art");
    let project = desk.open(&folder);
    let added = desk.call(&json!({"op":"add-project-folder","project":project,"path":art}));
    assert_eq!(added["reply"], "project-saved", "{added}");
    let copy = desk.copy(json!({"project":project,"key":"art","folder":art}));
    assert_eq!(copy["source"]["path"], json!(art));
    let existing = json!({"type":"existing_copy","id":copy["id"]});
    let elsewhere = desk.home.0.join("Elsewhere");
    fs::create_dir(&elsewhere).unwrap();
    let mut keyless = first(&project, &art, existing.clone());
    keyless.as_object_mut().unwrap().remove("draft_key");
    for (request, says) in [
        (first(&project, &folder, existing.clone()), "another project folder"),
        (first(&project, &art, json!({"type":"copy"})), "create-project-copy"),
        (
            first(&project, &art, json!({"type":"existing_copy","id":"c-missing"})),
            "managed copy",
        ),
        (
            first(&project, &elsewhere, json!({"type":"root"})),
            "registered folders",
        ),
        (keyless, "draft key"),
        (first(&project, &art, Value::Null), "no longer matches"),
    ] {
        let refused = desk.call(&request);
        assert_eq!(refused["reply"], "error", "{request} {refused}");
        assert!(refused["message"].as_str().unwrap().contains(says), "{refused}");
    }
    assert!(desk.threads().is_empty());
    assert_eq!(desk.harness.spawns(), 0);

    let sent = desk.call(&first(&project, &art, json!({"type":"root"})));
    assert_eq!(sent["reply"], "sent", "{sent}");
    let row = desk.threads().remove(0);
    assert_eq!((&row["cwd"], &row["project"]), (&json!(art), &json!(project)));
}

#[test]
fn a_project_that_starts_in_copies_waits_for_a_choice() {
    let mut desk = Desk::new();
    let folder = desk.folder("Book");
    let project = desk.open(&folder);
    assert!(desk.visit(&project).get("copy_by_default").is_none());
    rusqlite::Connection::open(&desk.database)
        .unwrap()
        .execute("UPDATE projects SET default_workspace='copy'", [])
        .unwrap();
    assert_eq!(desk.visit(&project)["copy_by_default"], true);
    let refused = desk.call(&first(&project, &folder, Value::Null));
    assert!(
        refused["message"].as_str().unwrap().contains("separate copies"),
        "{refused}"
    );
    assert_eq!(refused["request"], KEY);
    assert!(desk.threads().is_empty());
    let sent = desk.call(&first(&project, &folder, json!({"type":"root"})));
    assert_eq!(sent["reply"], "sent", "{sent}");
}

#[test]
fn limits_on_the_original_folder_hold_in_its_copy() {
    let mut desk = Desk::new();
    let folder = desk.folder("Book");
    let project = desk.open(&folder);
    let copy = desk.copy(json!({"project":project,"key":"draft"}));
    let rules = json!([{"folder":folder,"allowed":[]}]);
    let set = json!({"op":"set-project-delegation","expected":[],"projects":rules});
    let saved = desk.svc.handle_request(1, true, false, &set, &mut desk.log).reply;
    assert!(saved.is_none_or(|reply| reply["reply"] == "ok"));
    project_reply(&mut desk.svc, &mut desk.log, 1);
    let refused = desk.call(&first(
        &project,
        &folder,
        json!({"type":"existing_copy","id":copy["id"]}),
    ));
    assert_eq!(refused["code"], "refused", "{refused}");
    assert!(
        refused["message"]
            .as_str()
            .unwrap()
            .contains("not allowed in this project"),
        "{refused}"
    );
    assert!(desk.threads().is_empty());
    let listed = desk.call(&json!({"op":"project-copies","project":project}));
    assert!(listed["copies"][0].get("used_by").is_none());
}

#[test]
fn a_folder_names_the_threads_that_can_change_it_and_the_files_lever_knows_of() {
    let mut desk = Desk::new();
    let folder = desk.folder("Book");
    let inside = folder.join("chapters");
    fs::create_dir(&inside).unwrap();
    let elsewhere = desk.folder("Elsewhere");
    let project = desk.open(&folder);
    assert!(desk.visit(&project).get("writers").is_none());

    let writer = desk.work_in(&inside, "Fix the ending", "full-access");
    desk.work_in(&folder, "Only look", "plan");
    let away = desk.work_in(&elsewhere, "Somewhere else", "full-access");
    let seen = desk.visit(&project);
    assert_eq!(
        seen["writers"],
        json!([{"thread":writer,"title":"Fix the ending","count":0}]),
        "{seen}"
    );

    for (thread, paths) in [
        (&writer, vec![PathBuf::from("two.md"), "/outside/note".into()]),
        (&away, vec![folder.join("text")]),
    ] {
        desk.harness.push_event(HarnessEvent::FilesEdited {
            thread_id: thread.clone(),
            paths,
        });
        desk.svc.on_harness_readable(&mut desk.log);
    }
    let seen = desk.visit(&project);
    let named: Vec<_> = seen["writers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            (
                row["thread"].as_str().unwrap(),
                row["files"].clone(),
                row["count"].clone(),
            )
        })
        .collect();
    assert_eq!(
        named,
        [
            (writer.as_str(), json!(["chapters/two.md"]), json!(1)),
            (away.as_str(), json!(["text"]), json!(1)),
        ]
    );

    fs::rename(&folder, desk.home.0.join("Moved")).unwrap();
    let missing = desk.call(&json!({"op":"check-work-folder","project":project}));
    assert_eq!(missing["code"], "project-error", "{missing}");
}

#[test]
fn only_a_git_folder_offers_git_starts() {
    let mut desk = Desk::new();
    let plain = desk.folder("Notes");
    let project = desk.open(&plain);
    assert!(desk.visit(&project).get("git").is_none());

    let folder = desk.folder("Code");
    git(&folder, &["init", "-b", "main"]);
    let project = desk.open(&folder);
    assert_eq!(
        desk.visit(&project)["git"],
        json!({"branch":"main","committed":false,"branches":[]})
    );
    git(&folder, &["add", "."]);
    git(&folder, &["commit", "-m", "first"]);
    git(&folder, &["branch", "edition/two"]);
    git(&folder, &["branch", "spare"]);
    git(&folder, &["pack-refs", "--all"]);
    git(&folder, &["branch", "later"]);
    git(&folder, &["update-ref", "refs/remotes/origin/trunk", "HEAD"]);
    git(
        &folder,
        &["symbolic-ref", "refs/remotes/origin/HEAD", "refs/remotes/origin/trunk"],
    );
    assert_eq!(
        desk.visit(&project)["git"],
        json!({"branch":"main","committed":true,"branches":["edition/two","later","main","spare"],
            "remote_default":"origin/trunk"})
    );
}

#[test]
fn lever_answers_and_cancels_while_a_large_copy_is_prepared() {
    let mut desk = Desk::new();
    let folder = desk.folder("Book");
    for part in 0..40 {
        let part = folder.join(format!("part-{part}"));
        fs::create_dir(&part).unwrap();
        for page in 0..100 {
            fs::write(part.join(format!("page-{page}")), "page").unwrap();
        }
    }
    let project = desk.open(&folder);
    let start = json!({"op":"create-project-copy","project":project,"key":"draft"});
    assert!(desk.ask(9, &start).is_none());
    let busy = |desk: &Desk| fs::read_dir(desk.state.0.join("copies")).is_ok_and(|mut rows| rows.next().is_some());
    let deadline = Instant::now() + Duration::from_secs(3);
    while !busy(&desk) {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }
    let asked = Instant::now();
    assert_eq!(desk.ask(1, &json!({"op":"projects"})).unwrap()["reply"], "projects");
    assert!(
        desk.ask(1, &json!({"op":"check-work-folder","project":project}))
            .is_none()
    );
    assert_eq!(project_reply(&mut desk.svc, &mut desk.log, 1)["reply"], "work-folder");
    assert!(asked.elapsed() < Duration::from_secs(1), "{:?}", asked.elapsed());
    let cancel = json!({"op":"cancel-project-copy","project":project,"key":"draft"});
    assert_eq!(desk.ask(2, &cancel).unwrap()["reply"], "ok");
    assert_eq!(project_reply(&mut desk.svc, &mut desk.log, 9)["code"], "cancelled");
    assert!(!busy(&desk));
    assert_eq!(fs::read(folder.join("text")).unwrap(), b"original");
    let listed = desk.call(&json!({"op":"project-copies","project":project}));
    assert_eq!(listed["copies"], json!([]));
}

#[test]
fn a_full_disk_leaves_no_copy_and_says_what_to_do() {
    const HERE: &str = "CROWBAR_LEVER_TEST_SMALL_DISK";
    if std::env::var_os(HERE).is_some() {
        let mut desk = Desk::new();
        let copies = desk.state.0.join("copies");
        fs::create_dir(&copies).unwrap();
        let mounted = Command::new("mount")
            .args(["-t", "tmpfs", "-o", "size=1m,mode=700", "tmpfs"])
            .arg(&copies)
            .status();
        assert!(mounted.unwrap().success());
        for git_folder in [false, true] {
            let folder = desk.folder(if git_folder { "Code" } else { "Book" });
            let noise: Vec<u8> = (0..3_u32 << 18)
                .flat_map(|n| n.wrapping_mul(2_654_435_761).to_le_bytes())
                .collect();
            fs::write(folder.join("large"), &noise).unwrap();
            if git_folder {
                git(&folder, &["init", "-b", "main"]);
                git(&folder, &["add", "."]);
                git(&folder, &["commit", "-m", "first"]);
            }
            let project = desk.open(&folder);
            let start = json!({"op":"create-project-copy","project":project,"key":"draft"});
            let failed = desk.call(&start);
            assert_eq!(failed["code"], "project-error", "{failed}");
            assert!(
                failed["message"].as_str().unwrap().contains("not enough free space"),
                "{failed}"
            );
            assert_eq!(fs::read_dir(&copies).unwrap().count(), usize::from(git_folder));
            let listed = desk.call(&json!({"op":"project-copies","project":project}));
            assert_eq!(listed["copies"], json!([]));
            assert_eq!(fs::read(folder.join("large")).unwrap(), noise);
            let smaller = json!({"project":project,"key":"smaller","exclude":["large"]});
            if !git_folder {
                assert_eq!(desk.copy(smaller)["files"], 1);
            }
        }
        assert!(desk.threads().is_empty());
        fs::write(std::env::var_os(HERE).unwrap(), "").unwrap();
        return;
    }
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
}
