mod archive;
mod chosen;
mod moves;
mod notes;
mod search;

use super::*;
use crowbar_lever::channel::PeerProcess;
use rusqlite::Connection;
use serde_json::Value;

#[test]
fn only_the_verified_person_can_read_or_change_capability_settings() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let provider = json!({"id":"images","name":"Images","kind":"openai-images"});
    for request in [
        json!({"op":"capability-status"}),
        json!({"op":"project-capability-status","scope":{"folder":"/work"}}),
        json!({"op":"set-project-capabilities","expected":[],"projects":[]}),
        json!({"op":"add-provider"}),
        json!({"op":"set-capabilities","capabilities":true}),
        json!({"op":"add-provider","provider":provider}),
        json!({"op":"update-provider","provider":provider}),
        json!({"op":"remove-provider","id":"images"}),
        json!({"op":"set-provider-secret","provider":"images","value":"example"}),
        json!({"op":"remove-provider-secret","provider":"images"}),
        json!({"op":"set-capabilities","capabilities":{"image_generation":{"mode":"off"}}}),
    ] {
        for outcome in [
            svc.handle_thread_request(1, true, "t-book", &request, &mut log),
            svc.handle_request_from(2, true, false, None, &request, &mut log),
        ] {
            assert_eq!(outcome.reply.unwrap()["code"], "unauthorized", "{}", request["op"]);
            assert!(outcome.subscribe.is_none() && outcome.broadcasts.is_empty());
        }
    }
    assert_eq!(handle.spawns(), 0);
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn an_unverified_process_cannot_subscribe_to_the_persons_history() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, path) = build_service(&dir, full_capabilities(), None);
    let db = Connection::open(path).unwrap();
    db.execute_batch(
        "INSERT INTO threads (id,harness_instance,harness_name,mode,title,cwd,created_at,updated_at,needs_history)
         VALUES ('t-book','fake','Fake','ask-first','Private draft','/book',1,1,1);",
    )
    .unwrap();
    let stale = PeerProcess {
        pid: std::process::id(),
        start_time: Some(1),
    };
    for person_socket in [false, true] {
        for peer in [Some(stale), None] {
            for request in [
                json!({"op":"list","watch":true,"archived":true}),
                json!({"op":"watch"}),
                json!({"op":"waits","watch":true}),
                json!({"op":"resume","thread":"t-book"}),
                json!({"op":"tasks","thread":"t-book","watch":true}),
                json!({"op":"read-changes","thread":"t-book","turn":1}),
                json!({"op":"read-changes","thread":"t-book","turn":1,"file":0}),
                json!({"op":"send","thread":"t-book","text":"hello"}),
                json!({"op":"send","text":"hello"}),
            ] {
                let outcome = svc.handle_request_from(2, person_socket, false, peer, &request, &mut log);
                assert!(outcome.subscribe.is_none(), "{request}");
                let reply = outcome.reply.unwrap();
                assert_eq!(reply["code"], "refused", "{reply}");
                assert!(!reply.to_string().contains("Private"));
            }
        }
    }
    assert_eq!(handle.spawns(), 0);
    assert!(handle.take_calls().is_empty());
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn watching_the_tasks_of_a_thread_answers_at_once_while_a_resume_waits_for_its_history() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, path) = build_service(&dir, full_capabilities(), None);
    let db = Connection::open(path).unwrap();
    db.execute(
        "INSERT INTO threads (id,harness_instance,harness_name,mode,title,cwd,created_at,updated_at,needs_history,harness_session_id)
         VALUES ('t-book','fake','Fake','ask-first','Draft',?1,1,1,1,'session')",
        [dir.0.to_str().unwrap()],
    )
    .unwrap();
    for (watch, subscribed) in [(true, Some("t-book")), (false, None)] {
        let request = json!({"op":"tasks","thread":"t-book","watch":watch});
        let outcome = svc.handle_request(1, true, false, &request, &mut log);
        assert_eq!(outcome.reply.unwrap()["reply"], "tasks");
        assert_eq!(outcome.subscribe.as_deref(), subscribed);
    }
    assert_eq!(handle.spawns(), 0);
    let resume = svc.handle_request(1, true, false, &json!({"op":"resume","thread":"t-book"}), &mut log);
    assert!(resume.reply.is_none() && resume.subscribe.is_none());
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn a_thread_cannot_obtain_history_or_control_from_a_link_on_either_client_socket() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, path) = build_service(&dir, full_capabilities(), None);
    let db = Connection::open(path).unwrap();
    db.execute_batch(
        "INSERT INTO projects (id, name) VALUES ('p-book','Book'),('p-trip','Trip');
         INSERT INTO threads (id,harness_instance,harness_name,mode,title,cwd,created_at,updated_at,needs_history,project_id,project_state)
         VALUES ('t-book','fake','Fake','ask-first','Private draft','/book',1,1,1,'p-book','matched'),
                ('t-trip','fake','Fake','ask-first','Trip notes','/trip',2,2,0,'p-trip','chosen');",
    )
    .unwrap();
    for person_socket in [false, true] {
        for project in ["p-book", "p-trip", "p-missing"] {
            for (request, message) in [
                (
                    json!({"op":"send","project":project,"cwd":"/book","text":"start"}),
                    "Only the person can manage projects.",
                ),
                (
                    json!({"op":"update-project","project":project,"pinned":true,"icon":"pencil"}),
                    "Only the person can use project controls on this socket.",
                ),
            ] {
                let outcome = svc.handle_thread_request(2, person_socket, "t-trip", &request, &mut log);
                assert!(outcome.subscribe.is_none() && outcome.broadcasts.is_empty());
                let reply = outcome.reply.unwrap();
                assert_eq!(reply["code"], "unauthorized", "{request} {reply}");
                assert_eq!(reply["message"], message);
            }
        }
        for id in ["t-trip", "t-book", "t-missing"] {
            for request in [
                json!({"op":"stop-subagent","thread":id,"subagent":"sub-one","run":1}),
                json!({"op":"steer-subagent","thread":id,"subagent":"sub-one","run":1,"text":"Read it."}),
            ] {
                let outcome = svc.handle_thread_request(2, person_socket, "t-trip", &request, &mut log);
                assert!(outcome.subscribe.is_none() && outcome.broadcasts.is_empty());
                assert_eq!(outcome.reply.unwrap()["code"], "unauthorized", "{request}");
            }
        }
        for id in ["t-book", "t-missing", "crowbar-thread://t-book"] {
            for request in [
                json!({"op":"list","watch":true,"archived":true}),
                json!({"op":"watch"}),
                json!({"op":"waits","watch":true,"thread":id}),
                json!({"op":"resume","thread":id}),
                json!({"op":"read-turns","thread":id,"before":10}),
                json!({"op":"read-text","thread":id,"turn":1,"text":"answer","offset":0}),
                json!({"op":"read-changes","thread":id,"turn":1}),
                json!({"op":"read-changes","thread":id,"turn":1,"file":0}),
                json!({"op":"read-attachment","thread":id,"id":"one"}),
                json!({"op":"tasks","thread":id}),
                json!({"op":"tasks","thread":id,"watch":true}),
                json!({"op":"transcript","thread":id}),
                json!({"op":"commands","thread":id}),
                json!({"op":"delegate-targets","thread":id}),
                json!({"op":"send","thread":id,"text":"hello"}),
                json!({"op":"archive","thread":id}),
                json!({"op":"rename","thread":id,"title":"Other"}),
                json!({"op":"delete","thread":id}),
                json!({"op":"stop","thread":id}),
            ] {
                let outcome = svc.handle_thread_request(2, person_socket, "t-trip", &request, &mut log);
                assert!(outcome.subscribe.is_none(), "{request}");
                let reply = outcome.reply.unwrap();
                assert_eq!(reply["code"], "refused", "{request} {reply}");
                assert_eq!(reply["message"], "This thread is unavailable.", "{request}");
                assert!(!reply.to_string().contains("Private"));
            }
        }
        let outcome = svc.handle_request(1, person_socket, false, &json!({"op":"list","watch":true}), &mut log);
        assert!(outcome.subscribe.is_some());
        let list: Value = outcome.reply.unwrap();
        assert_eq!(list["threads"].as_array().unwrap().len(), 2);
        assert!(list.to_string().contains("Private draft"));
    }
    assert_eq!(handle.spawns(), 0);
    assert!(handle.take_calls().is_empty());
    svc.shutdown(&mut log).unwrap();
}

const CANNOT_READ: &str = "This thread is unavailable. If the person wants you to read a thread outside this project, the main session can ask them with request_thread.";

struct History {
    svc: Service,
    handle: FakeHarnessHandle,
    log: Log,
    db: Connection,
    caller: String,
    target: String,
    auth: String,
    token: String,
    dir: TempDir,
}

impl History {
    fn start() -> Self {
        Self::with_caller_in("Current")
    }

    fn with_caller_in(folder: &str) -> Self {
        Self::in_folders(folder, "Manual/Pictures")
    }

    fn in_folders(folder: &str, target_folder: &str) -> Self {
        let dir = TempDir::new();
        let nested = dir.0.join("Manual/Pictures");
        let alias = dir.0.join("Current");
        std::fs::create_dir_all(&nested).unwrap();
        std::os::unix::fs::symlink(&nested, &alias).unwrap();
        if target_folder == "Manual/Link" {
            std::os::unix::fs::symlink(&nested, dir.0.join(target_folder)).unwrap();
        }
        let (mut svc, handle, mut log, path) = build_service(&dir, full_capabilities(), None);
        let mut start = |cwd: &PathBuf, name: &str| {
            let request = json!({"op":"send","text":name,"cwd":cwd});
            let sent = svc.handle_request(1, true, false, &request, &mut log).reply.unwrap();
            let thread = sent["thread"].as_str().unwrap().to_owned();
            drive_init_and_session(&mut svc, &handle, &mut log, &thread, name, "ask-first");
            thread
        };
        let caller_dir = dir.0.join(folder);
        std::fs::create_dir_all(&caller_dir).unwrap();
        let caller = start(&caller_dir, "Caller");
        let target = start(&dir.0.join(target_folder), "Private draft");
        let (auth, token) = mcp_credentials(&handle, &caller);
        let db = Connection::open(path).unwrap();
        handle.take_calls();
        Self {
            svc,
            handle,
            log,
            db,
            caller,
            target,
            auth,
            token,
            dir,
        }
    }

    fn same_project(&self) {
        self.db
            .execute_batch(
                "INSERT INTO projects (id, name) VALUES ('p-one','Manual'),('p-two','Manual');
             UPDATE threads SET project_state='chosen',project_id='p-one';",
            )
            .unwrap();
    }

    fn invoke(&mut self, request: Value) -> Value {
        let outcome = self.svc.handle_request(2, false, true, &request, &mut self.log);
        assert!(outcome.subscribe.is_none());
        outcome.reply.unwrap()
    }

    fn call(&mut self, tool: &str, arguments: Value) -> Value {
        self.invoke(json!({"op":"mcp-call","auth":self.auth,"session":self.token,"tool":tool,"arguments":arguments}))
    }

    fn start_make_project(&mut self, path: &str) -> Option<Value> {
        let folder = self.dir.0.join(path);
        let request = json!({"op":"mcp-call","auth":self.auth,"session":self.token,"tool":"make_project",
            "arguments":{"place":folder.parent().unwrap(),"name":folder.file_name().unwrap().to_str().unwrap()}});
        self.svc.handle_request(2, false, true, &request, &mut self.log).reply
    }

    fn make_project(&mut self, path: &str) -> Value {
        self.start_make_project(path)
            .unwrap_or_else(|| project_reply(&mut self.svc, &mut self.log, 2))
    }

    fn list(&mut self, arguments: Value) -> Value {
        payload(self.call("list_threads", arguments))
    }

    fn person(&mut self, request: Value) -> Value {
        self.svc
            .handle_request(1, true, false, &request, &mut self.log)
            .reply
            .unwrap_or_else(|| project_reply(&mut self.svc, &mut self.log, 1))
    }

    fn project(&mut self, request: Value) -> Value {
        let reply = self.person(request);
        assert_eq!(reply["reply"], "project-saved", "{reply}");
        reply["project"].clone()
    }

    fn matched(&mut self, condition: &str) {
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        let sql = format!("SELECT count(*) FROM threads WHERE project_state='matched' AND {condition}");
        while self.db.query_row(&sql, [], |row| row.get::<_, i64>(0)).unwrap() != 2 {
            assert!(std::time::Instant::now() < deadline, "missing membership {condition}");
            self.svc.on_wake(&mut self.log);
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn check_hidden(&mut self) {
        let list = self.list(json!({"include_archived":true}));
        assert_eq!(list["total"], 1);
        assert_eq!(list["threads"].as_array().unwrap().len(), 1);
        assert_eq!(list["threads"][0]["thread_id"], self.caller);
        assert_eq!(list["has_more"], false);
        assert!(list.get("next_cursor").is_none());
        assert!(!list.to_string().contains(&self.target));
        assert!(!list.to_string().contains("Private"));
        let missing = self.call("read_thread", json!({"thread_id":"t-absent"}));
        assert_eq!(missing["ok"], false);
        assert_eq!(missing["text"], CANNOT_READ);
        let waited = self.call("wait_thread", json!({"thread_id":self.target, "timeout_ms":0}));
        assert_eq!(waited["ok"], false);
        assert_eq!(waited["text"], "This thread is unavailable.");
        for args in [
            json!({"thread_id":self.target}),
            json!({"thread_id":self.target,"view":"activity","turn":1,"text_offset":4,"max_chars":5}),
            json!({"thread_id":self.target,"before_turn":2,"limit":1}),
            json!({"thread_id":format!("crowbar-thread://{}", self.target)}),
        ] {
            assert_eq!(self.call("read_thread", args), missing);
        }
    }

    fn check_visible(&mut self) -> Value {
        let list = self.list(json!({"limit":1}));
        assert_eq!(list["total"], 2);
        assert_eq!(list["has_more"], true);
        let cursor = list["next_cursor"].clone();
        let page = self.list(json!({"cursor":cursor}));
        assert_eq!(page["total"], 2);
        assert_eq!(page["has_more"], false);
        let rows = [&list["threads"][0], &page["threads"][0]];
        assert!(rows.iter().any(|r| r["thread_id"] == self.caller));
        assert!(
            rows.iter()
                .any(|r| r["thread_id"] == self.target && r["title"] == "Private draft" && r["turns"] == 1)
        );
        let excerpt = payload(self.call("read_thread", json!({"thread_id":self.target,"turn":1,"max_chars":4})));
        assert_eq!(excerpt["turns"][0]["message"], "Priv");
        assert_eq!(excerpt["next_text_offset"], 4);
        let full = payload(self.call("read_thread", json!({"thread_id":self.target,"view":"activity"})));
        assert_eq!(full["title"], "Private draft");
        assert_eq!(full["turns"][0]["message"], "Private draft");
        cursor
    }
}

fn payload(reply: Value) -> Value {
    assert_eq!(reply["ok"], true, "{reply}");
    serde_json::from_str(reply["text"].as_str().unwrap()).unwrap()
}

#[test]
fn shared_paths_require_a_known_project_and_overlapping_roots_require_two_matching_choices() {
    for same_choice in [true, false] {
        let mut h = History::start();
        let all = h.person(json!({"op":"list"}));
        assert_eq!(all["threads"].as_array().unwrap().len(), 2);
        h.check_hidden();
        let own = payload(h.call("read_thread", json!({})));
        assert_eq!(own["thread_id"], h.caller);
        let outer = h.project(json!({"op":"open-project","path":h.dir.0.join("Manual")}));
        h.matched("project_id IS NOT NULL");
        let cursor = h.check_visible();
        let inner = h.project(json!({"op":"open-project","path":h.dir.0.join("Current")}));
        assert_ne!(outer, inner);
        h.matched("project_choices IS NOT NULL");
        h.check_hidden();
        let stale = h.list(json!({"cursor":cursor}));
        assert_eq!(stale["threads"], json!([]));
        assert_eq!(stale["total"], 1);
        h.project(json!({"op":"choose-project","thread":h.caller,"project":outer}));
        h.check_hidden();
        let choice = if same_choice { &outer } else { &inner };
        h.project(json!({"op":"choose-project","thread":h.target,"project":choice}));
        if same_choice {
            h.check_visible();
        } else {
            h.check_hidden();
        }
        assert_eq!(h.handle.spawns(), 2);
        assert!(h.handle.take_calls().is_empty());
        h.svc.shutdown(&mut h.log).unwrap();
    }
}

#[test]
fn make_project_cannot_resolve_overlaps_or_override_a_persons_choice_through_an_alias() {
    for choice in ["undecided", "outer", "none"] {
        let mut h = History::start();
        let outer = h.project(json!({"op":"open-project","path":h.dir.0.join("Manual")}));
        let inner = h.project(json!({"op":"open-project","path":h.dir.0.join("Manual/Pictures")}));
        h.matched("project_choices IS NOT NULL");
        h.project(json!({"op":"choose-project","thread":h.target,"project":inner}));
        if choice != "undecided" {
            let owner = (choice == "outer").then_some(outer);
            h.project(json!({"op":"choose-project","thread":h.caller,"project":owner}));
        }
        let before = h.person(json!({"op":"list"}));
        for path in ["Current", "Manual/Pictures"] {
            let reply = h.make_project(path);
            assert_eq!(reply["ok"], false, "{choice} {path} {reply}");
            assert_eq!(h.person(json!({"op":"list"})), before);
            h.check_hidden();
        }
        assert!(h.handle.take_calls().is_empty());
        h.svc.shutdown(&mut h.log).unwrap();
    }
}

#[test]
fn make_project_checks_for_overlaps_and_a_persons_choice_before_creating_a_folder() {
    let mut h = History::start();
    let outer = h.project(json!({"op":"open-project","path":h.dir.0.join("Manual")}));
    h.matched("project_id IS NOT NULL");
    let proposed = "Current/Proposed";
    assert_eq!(h.make_project(proposed)["ok"], false);
    assert!(!h.dir.0.join(proposed).exists());
    h.project(json!({"op":"open-project","path":h.dir.0.join("Current")}));
    h.matched("project_choices IS NOT NULL");
    assert_eq!(h.make_project("Separate")["ok"], false);
    assert!(!h.dir.0.join("Separate").exists());
    h.project(json!({"op":"choose-project","thread":h.caller,"project":null}));
    assert_eq!(h.make_project("Separate")["ok"], false);
    assert!(!h.dir.0.join("Separate").exists());
    h.project(json!({"op":"choose-project","thread":h.target,"project":outer}));
    h.check_hidden();
    h.svc.shutdown(&mut h.log).unwrap();
}

#[test]
fn making_a_redirected_alias_a_project_cannot_replace_the_chosen_owner() {
    let mut h = History::start();
    let outer = h.project(json!({"op":"open-project","path":h.dir.0.join("Manual")}));
    h.project(json!({"op":"open-project","path":h.dir.0.join("Current")}));
    h.matched("project_choices IS NOT NULL");
    h.project(json!({"op":"choose-project","thread":h.caller,"project":outer}));
    let alias = h.dir.0.join("Current");
    let elsewhere = h.dir.0.join("Elsewhere");
    std::fs::create_dir(&elsewhere).unwrap();
    std::fs::remove_file(&alias).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &alias).unwrap();
    let before = h.person(json!({"op":"list"}));
    for path in ["Current", "Elsewhere"] {
        assert_eq!(h.make_project(path)["ok"], false);
        assert_eq!(h.person(json!({"op":"list"})), before);
    }
    h.check_hidden();
    h.svc.shutdown(&mut h.log).unwrap();
}

#[test]
fn make_project_leaves_existing_unregistered_folders_to_the_person() {
    for (caller, path) in [("Work", "Manual"), ("Current", "Current"), ("Work", "Manual/Pictures")] {
        let mut h = History::with_caller_in(caller);
        h.check_hidden();
        let before = h.person(json!({"op":"list"}));
        let reply = h.make_project(path);
        assert_eq!(reply["ok"], false, "{caller} {path} {reply}");
        assert!(reply["text"].as_str().unwrap().contains("open the folder"));
        assert_eq!(h.person(json!({"op":"projects"}))["projects"], json!([]));
        assert_eq!(h.person(json!({"op":"list"})), before);
        h.check_hidden();
        assert!(h.handle.take_calls().is_empty());
        h.svc.shutdown(&mut h.log).unwrap();
    }
}

#[test]
fn make_project_cannot_recreate_another_threads_missing_folder() {
    for archived in [false, true] {
        let mut h = History::with_caller_in("Work");
        if archived {
            finish_turn(&mut h.svc, &h.handle, &mut h.log, &h.target, 1);
            assert_eq!(h.person(json!({"op":"archive","thread":h.target}))["reply"], "archived");
        }
        let folder = h.dir.0.join("Manual/Pictures");
        std::fs::remove_dir(&folder).unwrap();
        let reply = h.make_project("Manual/Pictures");
        assert_eq!(reply["ok"], false, "{reply}");
        assert!(!folder.exists());
        assert_eq!(h.person(json!({"op":"projects"}))["projects"], json!([]));
        h.check_hidden();
        h.svc.shutdown(&mut h.log).unwrap();
    }
}

#[test]
fn make_project_protects_missing_working_folders_through_aliases_and_missing_parents() {
    for (saved, proposed) in [
        ("Current", "Manual/Pictures"),
        ("Manual/Pictures/../../Current", "Manual/Pictures"),
        ("Manual/Pictures", "Guide/Pictures"),
        ("Current", "Guide/Pictures/Print"),
        ("Current", "Manual"),
    ] {
        let mut h = History::in_folders("Work", saved);
        std::os::unix::fs::symlink("Manual", h.dir.0.join("Guide")).unwrap();
        std::fs::remove_dir(h.dir.0.join("Manual/Pictures")).unwrap();
        if proposed == "Manual" {
            std::fs::remove_dir(h.dir.0.join("Manual")).unwrap();
        }
        let before = h.person(json!({"op":"list"}));
        let reply = h.make_project(proposed);
        assert_eq!(reply["ok"], false, "{saved} {proposed} {reply}");
        assert!(!h.dir.0.join("Manual/Pictures").exists());
        assert!(!h.dir.0.join(proposed).exists());
        assert_eq!(h.person(json!({"op":"projects"}))["projects"], json!([]));
        assert_eq!(h.person(json!({"op":"list"})), before);
        h.check_hidden();
        h.svc.shutdown(&mut h.log).unwrap();
    }
}

#[test]
fn make_project_can_create_a_similarly_named_sibling_of_a_missing_working_folder() {
    for saved in ["Current", "Manual/Pictures/.."] {
        let mut h = History::in_folders("Manual", saved);
        std::fs::remove_dir(h.dir.0.join("Manual/Pictures")).unwrap();
        let reply = h.make_project("Manual/Picturesque");
        assert_eq!(reply["ok"], true, "{saved} {reply}");
        assert!(h.dir.0.join("Manual/Picturesque").is_dir());
        assert!(!h.dir.0.join("Manual/Pictures").exists());
        h.svc.shutdown(&mut h.log).unwrap();
    }
}

#[test]
fn make_project_rechecks_saved_working_folders_before_registering_a_new_root() {
    let mut h = History::with_caller_in("Work");
    let alias = h.dir.0.join("Shortcut");
    std::os::unix::fs::symlink("New", &alias).unwrap();
    assert!(h.start_make_project("New").is_none());
    h.db.execute(
        "INSERT INTO threads (id,harness_instance,harness_name,mode,title,cwd,created_at,updated_at) VALUES ('t-late','fake','Fake','ask-first','Private notes',?1,1,1)",
        [alias.to_str().unwrap()],
    )
    .unwrap();
    let before = h.person(json!({"op":"list"}));
    let reply = project_reply(&mut h.svc, &mut h.log, 2);
    assert_eq!(reply["ok"], false, "{reply}");
    let message = reply["text"].as_str().unwrap();
    assert!(message.contains("open the folder"), "{message}");
    assert!(message.contains("left the thread in place"), "{message}");
    assert!(h.dir.0.join("New").is_dir());
    assert_eq!(h.person(json!({"op":"projects"}))["projects"], json!([]));
    assert_eq!(h.person(json!({"op":"list"})), before);
    h.check_hidden();
    let opened = h.project(json!({"op":"open-project","path":alias}));
    assert_eq!(h.person(json!({"op":"projects"}))["projects"][0]["id"], opened);
    h.check_hidden();
    h.svc.shutdown(&mut h.log).unwrap();
}

#[test]
fn make_project_cannot_register_a_parent_of_another_project() {
    let mut h = History::with_caller_in("Work");
    let root = h.dir.0.join("Manual/Pictures");
    let project = h.project(json!({"op":"open-project","path":root}));
    h.matched("project_choices IS NULL");
    h.check_hidden();
    let projects = h.person(json!({"op":"projects"}));
    let before = h.person(json!({"op":"list"}));
    assert_eq!(h.make_project("Manual")["ok"], false);
    assert_eq!(h.person(json!({"op":"projects"})), projects);
    assert_eq!(h.person(json!({"op":"list"})), before);
    assert_eq!(projects["projects"][0]["id"], project);
    h.check_hidden();
    h.svc.shutdown(&mut h.log).unwrap();
}

#[test]
fn make_project_cannot_join_an_unrelated_project_or_choose_between_its_nested_roots() {
    let mut h = History::start();
    let shelf = h.dir.0.join("Shelf");
    let nested = shelf.join("Book");
    std::fs::create_dir_all(&nested).unwrap();
    std::os::unix::fs::symlink(&nested, h.dir.0.join("Shortcut")).unwrap();
    h.project(json!({"op":"open-project","path":nested}));
    h.matched("project_id IS NULL");
    assert_eq!(h.make_project("Shortcut")["ok"], false);
    h.project(json!({"op":"open-project","path":shelf}));
    h.matched("project_id IS NULL");
    assert_eq!(h.make_project("Shortcut")["ok"], false);
    h.check_hidden();
    finish_turn(&mut h.svc, &h.handle, &mut h.log, &h.target, 1);
    let made = h.person(json!({"op":"make-project","thread":h.target,"path":h.dir.0.join("Shortcut")}));
    assert_eq!(made["reply"], "project-made", "{made}");
    let list = h.person(json!({"op":"list"}));
    let moved = list["threads"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["thread"] == h.target)
        .unwrap();
    assert!(moved["project"].is_null());
    assert_eq!(moved["project_choices"].as_array().unwrap().len(), 2);
    h.check_hidden();
    h.svc.shutdown(&mut h.log).unwrap();
}

#[test]
fn make_project_checks_the_bridge_token_even_when_the_harness_names_a_live_session() {
    let mut h = History::start();
    let (_, other_token) = mcp_credentials(&h.handle, &h.target);
    let request = json!({"op":"mcp-call","auth":h.auth,"session":other_token,"meta_session":"Caller",
        "tool":"make_project","arguments":{"place":h.dir.0,"name":"Separate"}});
    let reply = h
        .svc
        .handle_request(2, false, true, &request, &mut h.log)
        .reply
        .unwrap_or_else(|| project_reply(&mut h.svc, &mut h.log, 2));
    assert_eq!(reply["ok"], false, "{reply}");
    assert!(!h.dir.0.join("Separate").exists());
    h.check_hidden();
    h.svc.shutdown(&mut h.log).unwrap();
}

#[test]
fn making_a_new_project_during_a_turn_retires_the_old_session() {
    let mut h = History::start();
    h.check_hidden();
    let made = h.make_project("New");
    assert_eq!(made["ok"], true, "{made}");
    for (tool, args) in [
        ("list_threads", json!({})),
        ("read_thread", json!({"thread_id":h.target})),
        ("wait_thread", json!({"thread_id":h.target,"timeout_ms":0})),
    ] {
        let reply = h.call(tool, args);
        assert_eq!(reply["ok"], false, "{reply}");
    }
    assert_eq!(h.make_project("Second")["ok"], false);
    assert!(!h.dir.0.join("Second").exists());
    let retired: bool =
        h.db.query_row(
            "SELECT harness_session_id IS NULL AND needs_handoff AND project_id IS NOT NULL
             AND EXISTS(SELECT 1 FROM ignored_sessions WHERE thread_id=?1 AND harness_session_id='Caller')
         FROM threads WHERE id=?1",
            [&h.caller],
            |r| r.get(0),
        )
        .unwrap();
    assert!(retired);
    finish_turn(&mut h.svc, &h.handle, &mut h.log, &h.caller, 1);
    let sent = h.person(json!({"op":"send","thread":h.caller,"text":"Continue"}));
    assert_eq!(sent["turn"], 2);
    let calls = h.handle.take_calls();
    assert!(calls.iter().any(|c| matches!(c,
        RecordedCall::DetachSession { thread_id, .. } if thread_id == &h.caller
    )));
    assert!(calls.iter().any(|c| matches!(
        c,
        RecordedCall::EnsureSession {
            existing_session_id: None,
            ..
        }
    )));
    h.svc.shutdown(&mut h.log).unwrap();
}

#[test]
fn making_an_inferred_project_again_does_not_claim_it_for_the_person() {
    let mut h = History::start();
    h.project(json!({"op":"open-project","path":h.dir.0.join("Current")}));
    h.matched("project_id IS NOT NULL");
    assert_eq!(h.make_project("Current")["ok"], true);
    h.check_visible();
    h.project(json!({"op":"open-project","path":h.dir.0.join("Manual")}));
    h.matched("project_choices IS NOT NULL");
    h.check_hidden();
    assert!(h.handle.take_calls().is_empty());
    h.svc.shutdown(&mut h.log).unwrap();
}

#[test]
fn the_person_promoting_a_subfolder_retires_a_session_with_the_enclosing_projects_history() {
    let mut h = History::start();
    h.project(json!({"op":"open-project","path":h.dir.0.join("Manual")}));
    h.matched("project_id IS NOT NULL");
    h.check_visible();
    finish_turn(&mut h.svc, &h.handle, &mut h.log, &h.target, 1);
    let made = h.person(json!({"op":"make-project","thread":h.target,"path":h.dir.0.join("Manual/Pictures")}));
    assert_eq!(made["reply"], "project-made", "{made}");
    assert!(h.handle.take_calls().iter().any(|call| matches!(call,
        RecordedCall::DetachSession { thread_id, .. } if thread_id == &h.target
    )));
    h.check_hidden();
    h.svc.shutdown(&mut h.log).unwrap();
}

#[test]
fn both_ends_are_rechecked_even_when_the_project_names_and_working_folders_match() {
    let mut h = History::start();
    h.same_project();
    let cursor = h.check_visible();
    for thread in [h.caller.clone(), h.target.clone()] {
        for change in [
            "project_id='p-two'",
            "project_id=NULL",
            "project_state='pending'",
            "project_state='unavailable'",
            "project_state='opening'",
            "project_choices='p-one,p-two'",
        ] {
            h.db.execute(&format!("UPDATE threads SET {change} WHERE id=?1"), [&thread])
                .unwrap();
            h.check_hidden();
            let stale = h.list(json!({"cursor":cursor}));
            assert_eq!(stale["total"], 1);
            assert_eq!(stale["threads"], json!([]));
            h.db.execute(
                "UPDATE threads SET project_id='p-one',project_state='chosen',project_choices=NULL WHERE id=?1",
                [&thread],
            )
            .unwrap();
        }
    }
    h.check_visible();
    assert!(h.handle.take_calls().is_empty());
    h.svc.shutdown(&mut h.log).unwrap();
}

#[test]
fn archive_restore_and_pending_deletion_recheck_old_ids_cursors_and_text_offsets() {
    for delete in [false, true] {
        let mut h = History::start();
        h.same_project();
        finish_turn(&mut h.svc, &h.handle, &mut h.log, &h.target, 1);
        let cursor = h.check_visible();
        if delete {
            let request = json!({"op":"delete","thread":h.target});
            let outcome = h.svc.handle_request(1, true, false, &request, &mut h.log);
            assert!(outcome.reply.is_none());
            h.check_hidden();
            h.handle.push_event(HarnessEvent::SessionDeleted {
                thread_id: h.target.clone(),
                result: Ok(()),
            });
            let effects = h.svc.on_harness_readable(&mut h.log);
            assert!(effects.replies.iter().any(|r| r.message["reply"] == "deleted"));
        } else {
            let archived = h.person(json!({"op":"archive","thread":h.target}));
            assert_eq!(archived["reply"], "archived");
        }
        h.check_hidden();
        let stale = h.list(json!({"cursor":cursor,"include_archived":true}));
        assert_eq!(stale["total"], 1);
        assert_eq!(stale["threads"], json!([]));
        let all = h.person(json!({"op":"list","archived":true}));
        assert_eq!(all["threads"].as_array().unwrap().len(), if delete { 1 } else { 2 });
        if !delete {
            let saved = h.person(json!({"op":"read-text","thread":h.target,"turn":1,"text":"message","offset":0}));
            assert!(saved.to_string().contains("Private draft"), "{saved}");
            h.person(json!({"op":"archive","thread":h.target,"archived":false}));
            h.check_visible();
        }
        h.svc.shutdown(&mut h.log).unwrap();
    }
}

#[test]
fn history_needs_the_live_bridge_turn_and_subagent_that_asked() {
    let mut h = History::start();
    h.same_project();
    let caller = h.caller.clone();
    let (other_auth, other_token) = mcp_credentials(&h.handle, &h.target);
    let helper = "native-helper";
    h.handle.register_subagent(helper, None);
    let event = |state: &str| HarnessEvent::SubagentUpdated {
        thread_id: caller.clone(),
        harness_subagent_id: helper.into(),
        title: Some("Inspector".into()),
        state: Some(state.into()),
        error: None,
        launch: None,
    };
    h.handle.push_event(event("working"));
    h.svc.on_harness_readable(&mut h.log);
    for tool in ["read_thread", "list_threads"] {
        let args = if tool == "read_thread" {
            json!({"thread_id":h.target})
        } else {
            json!({})
        };
        for (auth, token, meta) in [
            ("invalid", h.token.as_str(), None),
            (&other_auth, &h.token, None),
            (&h.auth, &other_token, Some("Caller")),
            (&h.auth, &h.token, Some("Private draft")),
        ] {
            let request =
                json!({"op":"mcp-call","auth":auth,"session":token,"meta_session":meta,"tool":tool,"arguments":args});
            let reply = h
                .svc
                .handle_request(2, false, true, &request, &mut h.log)
                .reply
                .unwrap();
            assert_eq!(reply["ok"], false);
            assert!(!reply.to_string().contains("Private"));
        }
        let reply = h.invoke(
            json!({"op":"mcp-call","auth":h.auth,"session":h.token,"meta_session":helper,"tool":tool,"arguments":args}),
        );
        assert!(payload(reply).to_string().contains("Private draft"));
    }
    h.handle.push_event(event("done"));
    h.svc.on_harness_readable(&mut h.log);
    let request = json!({"op":"mcp-call","auth":h.auth,"session":h.token,"meta_session":helper,"tool":"list_threads"});
    assert_eq!(h.invoke(request)["ok"], false);
    h.check_visible();
    let stopped = h.person(json!({"op":"stop","thread":h.caller}));
    assert_eq!(stopped["reply"], "ok");
    assert_eq!(h.call("list_threads", json!({}))["ok"], false);
    assert_eq!(h.call("read_thread", json!({"thread_id":h.target}))["ok"], false);
    h.svc.shutdown(&mut h.log).unwrap();
}

#[test]
fn a_live_turn_does_not_transfer_to_a_replacement_session() {
    let mut h = History::start();
    h.same_project();
    h.check_visible();
    h.handle.push_event(HarnessEvent::SessionReady {
        thread_id: h.caller.clone(),
        session_id: "replacement".into(),
        afresh: false,
        catalog: None,
        current_model: None,
    });
    h.svc.on_harness_readable(&mut h.log);
    for session in ["Caller", "replacement"] {
        let req = json!({"op":"mcp-call","auth":h.auth,"session":h.token,"meta_session":session,
                         "tool":"read_thread","arguments":{"thread_id":h.target}});
        assert_eq!(h.invoke(req)["ok"], false);
    }
    assert_eq!(h.call("list_threads", json!({}))["ok"], false);
    h.svc.shutdown(&mut h.log).unwrap();
}

#[test]
fn an_assignment_never_becomes_a_route_to_project_history_even_when_independent() {
    let mut h = History::start();
    h.same_project();
    h.check_visible();
    h.db.execute(
        "INSERT INTO task_groups(id,folder_id,parent_thread,parent_turn,caller_key,request_hash,created_at)
         VALUES ('group','folder',?1,1,'job','hash',1)",
        [&h.caller],
    )
    .unwrap();
    h.db.execute(
        "INSERT INTO tasks(id,effort,at,seq,person_chose,group_id,position,instance,model,cwd,access,limited_to,state,created_at,child_thread,child_turn)
         SELECT 'task','high',0,1,0,'group',0,'fake','example',cwd,'read-only','commands','working',1,id,1 FROM threads WHERE id=?1",
        [&h.target],
    )
    .unwrap();
    let (auth, token) = mcp_credentials(&h.handle, &h.target);
    let check = |h: &mut History| {
        h.check_hidden();
        for (tool, args) in [
            (
                "make_project",
                json!({"place":h.dir.0.join("Manual"),"name":"Pictures"}),
            ),
            ("read_thread", json!({"thread_id":h.caller})),
            ("wait_thread", json!({"thread_id":h.caller,"timeout_ms":0})),
            ("read_thread", json!({})),
            ("list_threads", json!({})),
        ] {
            let reply = h.invoke(json!({"op":"mcp-call","auth":auth,"session":token,"tool":tool,"arguments":args}));
            assert_eq!(reply["ok"], false, "{reply}");
            assert!(!reply.to_string().contains(&h.caller));
        }
    };
    check(&mut h);
    h.db.execute_batch("UPDATE tasks SET state='done',ended_at=2").unwrap();
    check(&mut h);
    h.db.execute(
        "INSERT INTO promotions(child_thread,folder_id,parent_thread,parent_turn,group_id,task_id,instance,model,effort,cwd,access,limited_to,child_turn)
         SELECT id,'folder',?2,1,'group','task','fake','example','high',cwd,'read-only','commands',1 FROM threads WHERE id=?1",
        [&h.target, &h.caller],
    ).unwrap();
    h.db.execute_batch("DELETE FROM tasks; DELETE FROM task_groups")
        .unwrap();
    check(&mut h);
    assert!(h.handle.take_calls().is_empty());
    h.svc.shutdown(&mut h.log).unwrap();
}

#[test]
fn a_move_keeps_the_old_session_out_of_history_until_the_harness_lets_go() {
    let mut h = History::start();
    h.project(json!({"op":"open-project","path":h.dir.0.join("Manual")}));
    h.matched("project_id IS NOT NULL");
    h.check_visible();
    let (auth, token) = mcp_credentials(&h.handle, &h.target);
    let request = json!({"op":"mcp-call","auth":auth,"session":token,"tool":"make_project",
                         "arguments":{"place":h.dir.0,"name":"Manual"}});
    let outcome = h.svc.handle_request(3, false, true, &request, &mut h.log);
    let moved = outcome
        .reply
        .unwrap_or_else(|| project_reply(&mut h.svc, &mut h.log, 3));
    assert_eq!(moved["ok"], true, "{moved}");
    h.check_hidden();
    let old = json!({"op":"mcp-call","auth":auth,"session":token,"tool":"list_threads","arguments":{}});
    assert_eq!(h.invoke(old.clone())["ok"], false);
    finish_turn(&mut h.svc, &h.handle, &mut h.log, &h.target, 1);
    assert_eq!(h.invoke(old.clone())["ok"], false);
    let next = h.person(json!({"op":"send","thread":h.target,"text":"Continue here"}));
    assert_eq!(next["turn"], 2);
    assert!(h.handle.take_calls().iter().any(|call| matches!(call,
        RecordedCall::DetachSession { thread_id, .. } if thread_id == &h.target
    )));
    h.handle.set_session_mode("new", "ask-first");
    h.handle.push_event(HarnessEvent::SessionReady {
        thread_id: h.target.clone(),
        session_id: "new".into(),
        afresh: false,
        catalog: None,
        current_model: None,
    });
    h.svc.on_harness_readable(&mut h.log);
    assert_eq!(h.invoke(old)["ok"], false);
    assert_eq!(h.list(json!({}))["total"], 2);
    let saved = payload(h.call("read_thread", json!({"thread_id":h.target,"turn":1})));
    assert_eq!(saved["turns"][0]["message"], "Private draft");
    finish_turn(&mut h.svc, &h.handle, &mut h.log, &h.target, 2);
    let moved = h.person(json!({"op":"make-project","thread":h.target,"path":h.dir.0.join("Elsewhere")}));
    assert_eq!(moved["reply"], "project-made", "{moved}");
    h.check_hidden();
    h.svc.shutdown(&mut h.log).unwrap();
}
