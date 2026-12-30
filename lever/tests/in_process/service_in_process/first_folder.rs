use super::*;
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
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
        Self::with_config(fake_config())
    }

    fn with_config(config: HarnessConfig) -> Self {
        let state = TempDir::new();
        let (svc, harness, log, database) = build_with_config(&state, full_capabilities(), None, config);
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

    fn offer(&mut self, instance: &str, cwd: &str, model: &str) {
        self.harness.take_calls();
        let read = json!({"op":"models","instance":instance,"cwd":cwd});
        assert!(self.ask(3, &read).is_none());
        let (_, reply) = self.answer_models(3, Some(model));
        assert_eq!(reply["reply"], "models", "{reply}");
    }

    fn answer_models(&mut self, peer: u64, model: Option<&str>) -> (Vec<String>, Value) {
        let catalog = model.map(|model| {
            let mut catalog = one_model_catalog(model);
            catalog.efforts.insert(model.into(), vec![high()]);
            catalog
        });
        self.answer_catalog(peer, catalog)
    }

    fn answer_catalog(&mut self, peer: u64, catalog: Option<ModelCatalog>) -> (Vec<String>, Value) {
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut told = 0;
        let mut read = Vec::new();
        loop {
            assert!(Instant::now() < deadline, "no reply for {peer}, read {read:?}");
            let calls = self.harness.calls();
            for call in &calls[told..] {
                match call {
                    RecordedCall::Spawn { .. } => self.harness.push_event(HarnessEvent::Initialized),
                    RecordedCall::ProbeModels { cwd } => {
                        read.push(cwd.clone());
                        self.harness.push_event(HarnessEvent::ModelsProbed {
                            cwd: cwd.clone(),
                            result: catalog.clone().ok_or_else(|| "no answer".to_owned()),
                        });
                    }
                    RecordedCall::ProbeEfforts { cwd, model } => self.harness.push_event(HarnessEvent::EffortsProbed {
                        target: EffortTarget::new(cwd.clone(), model.clone()),
                        result: Ok(vec![high()]),
                    }),
                    _ => {}
                }
            }
            told = calls.len();
            let replies = self.svc.on_harness_readable(&mut self.log).replies;
            let woken = self.svc.on_wake(&mut self.log).replies;
            if let Some(reply) = replies.into_iter().chain(woken).find(|reply| reply.peer_id == peer) {
                return (read, reply.message);
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn add_codex(&mut self) {
        let add = json!({"op":"add-instance","instance":{"id":"review-codex","name":"Codex","kind":"codex",
            "program":"/bin/true"}});
        let added = self
            .svc
            .handle_request(1, true, false, &add, &mut self.log)
            .reply
            .unwrap();
        assert_eq!(added["reply"], "instance", "{added}");
        catalog::settle_instances(&mut self.svc, &mut self.log);
        self.harness.send_models_to_the_asker();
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
    let link = desk.home.0.join("Link");
    std::os::unix::fs::symlink(&folder, &link).unwrap();
    for named in [link, folder.join("")] {
        let refused = desk.call(&first(&project, &named, Value::Null));
        assert!(
            refused["message"]
                .as_str()
                .unwrap_or_default()
                .contains("separate copies"),
            "{named:?} {refused}"
        );
    }
    assert!(desk.threads().is_empty());
    let sent = desk.call(&first(&project, &folder, json!({"type":"root"})));
    assert_eq!(sent["reply"], "sent", "{sent}");
}

#[test]
fn limits_on_the_original_folder_hold_in_its_copy() {
    for linked in [false, true] {
        let mut desk = Desk::new();
        let folder = desk.folder("Book");
        let link = desk.home.0.join("Link");
        std::os::unix::fs::symlink(&folder, &link).unwrap();
        let project = desk.open(&folder);
        let copy = desk.copy(json!({"project":project,"key":"draft"}));
        let request = first(&project, &folder, json!({"type":"existing_copy","id":copy["id"]}));
        let mut expected = json!([]);
        for (allowed, code) in [(json!([]), "refused"), (json!(["fake"]), "")] {
            let rules = json!([{"folder":if linked { &link } else { &folder },"allowed":allowed}]);
            let set = json!({"op":"set-project-delegation","expected":expected,"projects":rules});
            let saved = desk
                .svc
                .handle_request(1, true, false, &set, &mut desk.log)
                .reply
                .unwrap_or_else(|| project_reply(&mut desk.svc, &mut desk.log, 1));
            assert_eq!(saved["reply"], "ok", "{saved}");
            expected = rules;
            let answer = desk.call(&request);
            if code.is_empty() {
                assert_eq!(answer["reply"], "sent", "{answer}");
                continue;
            }
            assert_eq!(answer["code"], code, "{answer}");
            let says = answer["message"].as_str().unwrap();
            assert!(says.contains("not allowed in this project"), "{answer}");
            assert!(desk.threads().is_empty());
            let listed = desk.call(&json!({"op":"project-copies","project":project}));
            assert!(listed["copies"][0].get("used_by").is_none());
        }
    }
}

fn high() -> EffortOption {
    EffortOption {
        id: "high".into(),
        name: "High".into(),
    }
}

fn codex(access: &str) -> Value {
    json!({"kind":"exact","access":access,"instance":"review-codex","model":"gpt-5.4","effort":"high"})
}

#[test]
fn opencode_project_auto_gives_a_first_message_delegate_the_displayed_full_access() {
    let mut desk = Desk::with_config(HarnessConfig {
        kind: HarnessKind::OpenCode,
        ..fake_config()
    });
    let folder = desk.folder("Book");
    let project = desk.open(&folder);
    desk.add_codex();
    desk.offer("review-codex", folder.to_str().unwrap(), "gpt-5.4");
    let start = json!({"instance":"fake","mode":"auto"});
    let save = json!({"op":"set-project-start","project":project,"expected":{},"start":start});
    let saved = desk
        .svc
        .handle_request(1, true, false, &save, &mut desk.log)
        .reply
        .unwrap_or_else(|| project_reply(&mut desk.svc, &mut desk.log, 1));
    assert_eq!(saved["reply"], "project-saved", "{saved}");
    let sent = desk.call(&json!({"op":"send","project":project,"cwd":folder,"draft_key":KEY,
        "text":"Review the parser","expected_start":start,
        "delegate":codex("parent")}));
    assert_eq!(sent["reply"], "sent", "{sent}");
    assert_eq!(desk.threads()[0]["mode"], "full-access");
}

#[test]
fn a_first_message_in_a_copy_names_a_delegate_with_the_access_of_its_thread() {
    let mut desk = Desk::new();
    let folder = desk.folder("Book");
    let project = desk.open(&folder);
    let copy = desk.copy(json!({"project":project,"key":"draft"}));
    let working = copy["working"]["path"].as_str().unwrap().to_owned();
    desk.add_codex();
    desk.offer("review-codex", folder.to_str().unwrap(), "gpt-5.4");
    let list = |desk: &mut Desk, cwd: &str| {
        let query = json!({"op":"delegate-targets","cwd":cwd,"instance":"review-codex",
            "parent_instance":"review-codex","parent_mode":"unrestricted"});
        let reply = desk.call(&query);
        assert_eq!(reply["reply"], "delegate-targets", "{reply}");
        reply["targets"][0].clone()
    };
    let in_folder = list(&mut desk, folder.to_str().unwrap());
    assert_eq!(
        (&in_folder["status"], &in_folder["access"], &in_folder["mode"]),
        (&json!("available"), &json!("parent"), &json!("unrestricted")),
        "{in_folder}"
    );
    let mut request = first(&project, &folder, json!({"type":"existing_copy","id":copy["id"]}));
    request["instance"] = json!("review-codex");
    request["mode"] = json!("unrestricted");
    request["delegate"] = codex("parent");
    desk.harness.take_calls();
    assert!(desk.ask(1, &request).is_none());
    let (read, sent) = desk.answer_models(1, Some("gpt-5.4"));
    assert_eq!(read, std::slice::from_ref(&working));
    assert_eq!(sent["reply"], "sent", "{sent}");
    let in_copy = list(&mut desk, &working);
    for field in ["status", "access", "mode", "allows", "why", "models"] {
        assert_eq!(in_copy.get(field), in_folder.get(field), "{in_copy}");
    }
    let saved: String = rusqlite::Connection::open(&desk.database)
        .unwrap()
        .query_row(
            "SELECT t.cwd||' '||u.delegate FROM threads t JOIN turns u ON u.thread_id=t.id",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(
        saved.starts_with(&working) && saved.contains("\"access\":\"parent\""),
        "{saved}"
    );
}

#[test]
fn a_first_message_in_a_copy_waits_for_the_models_its_delegate_offers_there() {
    let named = json!({"kind":"named","name":"review-codex/gpt-5.4/high"});
    for (offered, delegate, starts) in [
        (Some("gpt-5.4"), codex("commands"), true),
        (Some("gpt-5.4"), named, true),
        (Some("another"), codex("commands"), false),
        (None, codex("commands"), false),
    ] {
        let mut desk = Desk::new();
        let folder = desk.folder("Book");
        let project = desk.open(&folder);
        desk.add_codex();
        desk.offer("review-codex", folder.to_str().unwrap(), "gpt-5.4");
        let copy = desk.copy(json!({"project":project,"key":"draft"}));
        let working = copy["working"]["path"].as_str().unwrap().to_owned();
        let mut request = first(&project, &folder, json!({"type":"existing_copy","id":copy["id"]}));
        request["instance"] = json!("review-codex");
        request["mode"] = json!("unrestricted");
        request["delegate"] = delegate.clone();
        desk.harness.take_calls();
        assert!(desk.ask(1, &request).is_none());
        let (read, reply) = desk.answer_models(1, offered);
        assert!(read.contains(&working), "{read:?}");
        if !starts {
            assert_eq!(reply["code"], "refused", "{reply}");
            assert_eq!(reply["request"], KEY, "{reply}");
            assert!(desk.threads().is_empty());
            continue;
        }
        assert_eq!(reply["reply"], "sent", "{delegate} {reply}");
        let thread = reply["thread"].as_str().unwrap().to_owned();
        desk.start(&thread, "s-parent", "unrestricted");
        desk.harness.push_event(HarnessEvent::AccessChanged {
            source: None,
            thread_id: thread.clone(),
            session_id: Some("s-parent".into()),
            mode: "unrestricted".into(),
            configured: "unrestricted".into(),
        });
        desk.svc.on_harness_readable(&mut desk.log);
        let give = json!({"op":"delegate","thread":thread,"turn":1,"key":"one","assignments":[{"instance":"review-codex",
            "model":"gpt-5.4","effort":"high","access":"commands","brief":"Check the ending"}]});
        let given = desk.svc.handle_request(4, true, false, &give, &mut desk.log).reply;
        let given = given.unwrap_or_else(|| project_reply(&mut desk.svc, &mut desk.log, 4));
        assert_eq!(given["reply"], "delegated", "{given}");
        assert!(given["tasks"][0]["child"].is_string(), "{given}");
    }
}

#[test]
fn a_shared_folder_lists_the_chosen_projects_role_for_the_first_message() {
    let mut desk = Desk::new();
    let folder = desk.folder("Book");
    let other = desk.folder("Magazine");
    let project = desk.open(&folder);
    let second = desk.open(&other);
    let added = desk.call(&json!({"op":"add-project-folder","project":second,"path":folder}));
    assert_eq!(added["reply"], "project-saved", "{added}");
    desk.add_codex();
    let home = TempDir::new();
    desk.svc.use_agent_home_for_test(home.0.clone());
    let path = format!("project/{project}/roles/reviewer.md");
    let request = json!({"op":"agent-home","action":"edit","path":path,"text":"Review the ending."});
    let saved = desk
        .svc
        .handle_request(1, true, false, &request, &mut desk.log)
        .reply
        .unwrap_or_else(|| project_reply(&mut desk.svc, &mut desk.log, 1));
    assert_eq!(saved["result"], "saved", "{saved}");
    desk.offer("review-codex", folder.to_str().unwrap(), "first");
    let mut query = json!({"op":"delegate-targets","cwd":folder,"instance":"review-codex",
        "parent_instance":"review-codex","parent_mode":"unrestricted"});
    let selected = |reply: &Value| {
        assert_eq!(reply["reply"], "delegate-targets", "{reply}");
        reply["saved"]["roles"]["review-codex"]
            .as_array()
            .unwrap()
            .iter()
            .find(|role| role["name"] == "reviewer")
            .unwrap()
            .clone()
    };
    assert!(selected(&desk.call(&query))["source"].is_null());
    query["project"] = json!(project);
    let listed = desk.call(&query);
    let role = selected(&listed);
    assert_eq!(role["source"]["selected"], path);
    query["project"] = json!(second);
    assert!(selected(&desk.call(&query))["source"].is_null());
    query["project"] = json!(project);
    query["cwd"] = json!(other);
    assert_eq!(desk.call(&query)["code"], "project-error");
    query["thread"] = json!("existing");
    assert_eq!(desk.call(&query)["code"], "invalid-request");
    let mut request = first(&project, &folder, json!({"type":"root","folder":folder}));
    request["instance"] = json!("review-codex");
    request["mode"] = json!("unrestricted");
    request["delegate"] = json!({"kind":"saved","choice":{"members":[{
        "role":"reviewer","source":path,"blob":role["blob"],"access":"commands",
        "target":{"instance":"review-codex","model":"first","effort":"high"}
    }]}});
    let sent = desk.call(&request);
    assert_eq!(sent["reply"], "sent", "{sent}");
}

#[test]
fn a_team_in_a_new_copy_uses_the_project_role_and_checks_effort_for_every_selected_model() {
    let mut desk = Desk::new();
    let folder = desk.folder("Book");
    let project = desk.open(&folder);
    desk.add_codex();
    let home = TempDir::new();
    desk.svc.use_agent_home_for_test(home.0.clone());
    let path = format!("project/{project}/roles/reviewer.md");
    let mut save = |path: &str, text: &str| {
        let request = json!({"op":"agent-home","action":"edit","path":path,"text":text});
        let saved = desk
            .svc
            .handle_request(1, true, false, &request, &mut desk.log)
            .reply
            .unwrap_or_else(|| project_reply(&mut desk.svc, &mut desk.log, 1));
        assert_eq!(saved["result"], "saved", "{saved}");
        saved["revision"].clone()
    };
    save("global/roles/reviewer.md", "Review the figures.");
    let revision = save(&path, "Review the ending.");
    let copy = desk.copy(json!({"project":project,"key":"draft"}));
    let working = copy["working"]["path"].as_str().unwrap();
    let mut request = first(&project, &folder, json!({"type":"existing_copy","id":copy["id"]}));
    request["instance"] = json!("review-codex");
    request["mode"] = json!("unrestricted");
    let pick = |role: &str, model: &str| {
        json!({
            "role": role, "access":"commands",
            "target":{"instance":"review-codex","model":model,"effort":"high"}
        })
    };
    let mut reviewer = pick("reviewer", "second");
    reviewer["source"] = json!(path);
    let listed = desk.call(&json!({"op":"delegate-targets","cwd":working,"instance":"review-codex",
        "parent_instance":"review-codex","parent_mode":"unrestricted"}));
    reviewer["blob"] = listed["saved"]["roles"]["review-codex"]
        .as_array()
        .unwrap()
        .iter()
        .find(|role| role["name"] == "reviewer")
        .unwrap()["blob"]
        .clone();
    request["delegate"] = json!({"kind":"saved","choice":{"team":"second-look",
        "members":[pick("researcher","first"),reviewer]}});
    let mut catalog = one_model_catalog("first");
    catalog.models.extend(one_model_catalog("second").models);
    desk.harness.take_calls();
    assert!(desk.ask(1, &request).is_none());
    let (_, sent) = desk.answer_catalog(1, Some(catalog));
    assert_eq!(sent["reply"], "sent", "{sent}");
    let mut probed = desk
        .harness
        .calls()
        .into_iter()
        .filter_map(|call| {
            if let RecordedCall::ProbeEfforts { cwd, model } = call {
                assert_eq!(cwd, working);
                Some(model)
            } else {
                None
            }
        })
        .collect::<Vec<_>>();
    probed.sort();
    assert_eq!(probed, ["first", "second"]);
    let chapter = desk.folder("Book/Chapter");
    for cwd in [working, folder.to_str().unwrap(), chapter.to_str().unwrap()] {
        let choices = desk.call(&json!({"op":"delegate-targets","cwd":cwd,"instance":"review-codex",
            "parent_instance":"review-codex","parent_mode":"unrestricted"}));
        let saved = &choices["saved"];
        assert_eq!(saved["revision"], revision, "{choices}");
        let offer = saved["roles"]["review-codex"]
            .as_array()
            .unwrap()
            .iter()
            .find(|role| role["name"] == "reviewer")
            .unwrap();
        assert_eq!(offer["source"]["selected"], path);
        assert_eq!(offer["source"]["shadowed"][0]["path"], "global/roles/reviewer.md");
    }
}

#[test]
fn a_first_message_that_waits_for_models_is_stopped_with_the_rest_and_forgotten_with_its_client() {
    for leaves in [false, true] {
        let mut desk = Desk::new();
        let folder = desk.folder("Book");
        let project = desk.open(&folder);
        desk.add_codex();
        let copy = desk.copy(json!({"project":project,"key":"draft"}));
        let mut request = first(&project, &folder, json!({"type":"existing_copy","id":copy["id"]}));
        request["delegate"] = codex("commands");
        desk.harness.take_calls();
        assert!(desk.ask(1, &request).is_none());
        let deadline = Instant::now() + Duration::from_secs(3);
        while !desk
            .harness
            .calls()
            .iter()
            .any(|call| matches!(call, RecordedCall::Spawn { .. }))
        {
            assert!(Instant::now() < deadline);
            assert!(desk.svc.on_wake(&mut desk.log).replies.is_empty());
            std::thread::sleep(Duration::from_millis(1));
        }
        if leaves {
            desk.svc.on_peer_gone(1);
        } else {
            assert_eq!(desk.ask(2, &json!({"op":"stop-all"})).unwrap()["reply"], "ok");
            let stopped = project_reply(&mut desk.svc, &mut desk.log, 1);
            assert_eq!(stopped["code"], "refused", "{stopped}");
            assert_eq!(stopped["request"], KEY, "{stopped}");
        }
        assert!(
            desk.ask(3, &json!({"op":"models","instance":"review-codex","cwd":folder}))
                .is_none()
        );
        desk.answer_models(3, Some("gpt-5.4"));
        assert!(desk.threads().is_empty());
    }
}

#[test]
fn a_copy_is_held_exactly_when_a_first_message_there_is_refused() {
    for (caller, held) in [("", false), ("another-thread", true)] {
        let mut desk = Desk::new();
        let folder = desk.folder("Book");
        let project = desk.open(&folder);
        let copy = desk.copy(json!({"project":project,"key":"draft"}));
        let id = copy["id"].as_str().unwrap();
        rusqlite::Connection::open(&desk.database)
            .unwrap()
            .execute(
                "INSERT INTO launch_requests(caller,request_id,digest,preparing_copy) VALUES (?1,'refused',x'',?2)",
                [caller, id],
            )
            .unwrap();
        let listed = desk.call(&json!({"op":"project-copies","project":project}));
        assert_eq!(listed["copies"][0]["held"] == true, held, "{listed}");
        let sent = desk.call(&first(&project, &folder, json!({"type":"existing_copy","id":id})));
        assert_eq!(sent["reply"] == "error", held, "{sent}");
    }
}

#[test]
fn a_folder_names_a_thread_that_works_around_it_but_not_one_that_works_at_home() {
    let mut desk = Desk::new();
    let all = desk.folder("Mono");
    let folder = desk.folder("Mono/app");
    desk.folder("Mono/apple");
    let project = desk.open(&folder);
    desk.work_in(&all.join("apple"), "Fix the name", "full-access");
    desk.work_in(&all, "Only look", "plan");
    desk.work_in(
        &PathBuf::from(std::env::var("HOME").unwrap()),
        "Tidy my notes",
        "full-access",
    );
    assert!(desk.visit(&project).get("writers").is_none());
    let writer = desk.work_in(&all, "Rework everything", "full-access");
    assert_eq!(
        desk.visit(&project)["writers"],
        json!([{"thread":writer,"title":"Rework everything","count":0,"around":true}])
    );
}

#[test]
fn a_folder_names_a_thread_whose_work_outlives_its_turn_until_that_ends() {
    fn command(thread: &str, state: &str) -> HarnessEvent {
        HarnessEvent::Act {
            thread_id: thread.to_owned(),
            harness_call_id: "check".into(),
            is_new: state == "working",
            kind: Some("command".into()),
            title: Some("cargo fmt".into()),
            state: Some(state.into()),
            detail: None,
        }
    }
    type Work = fn(&str, &str) -> HarnessEvent;
    let kinds: [(Work, &[&str]); 2] = [(command, &["working", "background"]), (task_helper, &["working"])];
    for (work, states) in kinds {
        let mut desk = Desk::new();
        let folder = desk.folder("Book");
        let project = desk.open(&folder);
        let writer = desk.work_in(&folder, "Format it all", "full-access");
        let mut events: Vec<_> = states.iter().map(|state| work(&writer, state)).collect();
        events.push(HarnessEvent::FilesEdited {
            thread_id: writer.clone(),
            paths: vec!["text".into()],
        });
        desk.harness.push_events(events);
        desk.svc.on_harness_readable(&mut desk.log);
        finish_turn(&mut desk.svc, &desk.harness, &mut desk.log, &writer, 1);
        assert_eq!(
            desk.visit(&project)["writers"],
            json!([{"thread":writer,"title":"Format it all","files":["text"],"count":1}])
        );
        desk.harness.push_event(work(&writer, "done"));
        desk.svc.on_harness_readable(&mut desk.log);
        assert!(desk.visit(&project).get("writers").is_none());
    }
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
fn watchers_hear_once_that_a_turn_changed_a_file() {
    let mut desk = Desk::new();
    let folder = desk.folder("Book");
    let writer = desk.work_in(&folder, "Fix the ending", "full-access");
    let heard = |desk: &mut Desk, files: &[&str]| {
        desk.harness.push_event(HarnessEvent::FilesEdited {
            thread_id: writer.clone(),
            paths: files.iter().map(PathBuf::from).collect(),
        });
        let effects = desk.svc.on_harness_readable(&mut desk.log);
        effects.broadcasts.iter().map(|b| b.message.clone()).collect::<Vec<_>>()
    };
    let edited = json!({"event":"files-edited","thread":writer});
    assert_eq!(heard(&mut desk, &["one.md", "two.md"]), std::slice::from_ref(&edited));
    assert!(heard(&mut desk, &["two.md"]).is_empty());
    assert_eq!(heard(&mut desk, &["two.md", "three.md"]), [edited]);
    let elsewhere = desk.folder("Elsewhere");
    desk.work_in(&elsewhere, "Somewhere else", "full-access");
    assert!(heard(&mut desk, &["two.md"]).is_empty());
}

#[test]
fn a_folder_names_the_files_changed_through_links_to_it() {
    let mut desk = Desk::new();
    let folder = desk.folder("Book");
    fs::create_dir(folder.join("chapters")).unwrap();
    let elsewhere = desk.folder("Elsewhere");
    fs::write(elsewhere.join("mine"), "").unwrap();
    let link = desk.home.0.join("BookLink");
    std::os::unix::fs::symlink(&folder, &link).unwrap();
    std::os::unix::fs::symlink(folder.join("text"), elsewhere.join("shared")).unwrap();
    std::os::unix::fs::symlink(&elsewhere, folder.join("out")).unwrap();
    let project = desk.open(&folder);
    let away = desk.work_in(&elsewhere, "From elsewhere", "full-access");
    let linked = desk.work_in(&link, "In the link", "full-access");
    let deleted = link.join("chapters/gone/deleted.md");
    for (thread, paths) in [
        (&away, vec![elsewhere.join("mine"), elsewhere.join("shared"), deleted]),
        (&linked, vec![link.join("text"), folder.join("text"), "new.md".into()]),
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
        .map_or(&[][..], Vec::as_slice)
        .iter()
        .map(|row| (row["thread"].as_str().unwrap(), &row["files"], &row["count"]))
        .collect();
    assert_eq!(
        named,
        [
            (away.as_str(), &json!(["chapters/gone/deleted.md", "text"]), &json!(2)),
            (linked.as_str(), &json!(["new.md", "text"]), &json!(2)),
        ],
        "{seen}"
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
    assert_eq!(desk.ask(1, &json!({"op":"projects"})).unwrap()["reply"], "projects");
    assert!(
        desk.ask(1, &json!({"op":"check-work-folder","project":project}))
            .is_none()
    );
    assert_eq!(project_reply(&mut desk.svc, &mut desk.log, 1)["reply"], "work-folder");
    let cancel = json!({"op":"cancel-project-copy","project":project,"key":"draft"});
    assert_eq!(desk.ask(2, &cancel).unwrap()["reply"], "ok");
    assert_eq!(project_reply(&mut desk.svc, &mut desk.log, 9)["code"], "cancelled");
    assert!(!busy(&desk));
    assert_eq!(fs::read(folder.join("text")).unwrap(), b"original");
    let listed = desk.call(&json!({"op":"project-copies","project":project}));
    assert_eq!(listed["copies"], json!([]));
}

#[test]
fn a_shared_window_goes_with_a_first_message_in_a_copy_and_the_copy_is_checked_again_after_the_capture() {
    for replaced in [false, true] {
        let mut desk = Desk::new();
        let fulcrum = FakeShareFulcrum::start(&desk.state.0);
        fulcrum.set_window_capture(
            "0x1",
            json!({"reply":"capture","kind":"window","id":"0x1","app_id":"com.crowbaros.Editor","title":"notes.md",
                "width":640,"height":480,"scale":120,"mime":"image/png","bytes":68,
                "data_base64":"iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg=="}),
        );
        let state = TempDir::new();
        let (svc, harness, log, _) = build_service_with_fulcrum(&state, full_capabilities(), fulcrum.sock.clone());
        (desk.svc, desk.harness, desk.log) = (svc, harness, log);
        let folder = desk.folder("Book");
        let project = desk.open(&folder);
        let copy = desk.copy(json!({"project":project,"key":"draft"}));
        let working = PathBuf::from(copy["working"]["path"].as_str().unwrap());
        fulcrum.grant_visual("pending:first", "window", "0x1", "once");
        let mut request = first(&project, &folder, json!({"type":"existing_copy","id":copy["id"]}));
        request["shares"] = json!([{"kind":"window","scope":"once","target":"0x1","share_thread":"pending:first"}]);
        assert!(desk.ask(1, &request).is_none());
        let deadline = Instant::now() + Duration::from_secs(5);
        while desk.svc.capture_worker_fd().is_none() || !capture_ready(&desk.svc, 10) {
            assert!(desk.svc.on_wake(&mut desk.log).replies.is_empty());
            assert!(Instant::now() < deadline);
        }
        if replaced {
            fs::rename(&working, working.with_extension("away")).unwrap();
            fs::create_dir(&working).unwrap();
        }
        assert!(desk.svc.on_capture_ready(&mut desk.log).replies.is_empty());
        let reply = project_reply(&mut desk.svc, &mut desk.log, 1);
        if replaced {
            assert_eq!(
                (&reply["reply"], &reply["request"]),
                (&json!("error"), &json!(KEY)),
                "{reply}"
            );
            assert!(desk.threads().is_empty());
        } else {
            assert_eq!(reply["reply"], "sent", "{reply}");
            assert_eq!(desk.threads()[0]["copy_id"], copy["id"]);
        }
    }
}
