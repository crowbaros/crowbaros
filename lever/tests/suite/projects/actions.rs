use super::folders::open;
use crate::common::*;
use serde_json::{Value, json};
use std::fs;
use std::os::unix::net::UnixStream;

fn list(peer: &mut UnixStream) -> Value {
    let page = ask_lever(peer, json!({"op":"list-projects"}));
    assert_eq!(page["reply"], "project-list", "{page}");
    page["projects"].clone()
}

fn save(peer: &mut UnixStream, request: Value) -> Value {
    let reply = ask_lever(peer, request);
    assert_eq!(reply["reply"], "project-updated", "{reply}");
    assert!(reply["revision"].is_string());
    reply["revision"].clone()
}

fn build() -> Value {
    json!({"id":"pdf","name":"Build PDF","command":"printf draft > built","icon":"book","run_on_copy_create":true})
}

#[test]
fn opening_and_saving_actions_is_inert_and_discovery_pages_only_registered_projects() {
    let dir = TempDir::new();
    let book = dir.0.join("Drafts/Book");
    let other = dir.0.join("Published/Book");
    let art = dir.0.join("Pictures");
    for folder in [&book, &other, &art] {
        fs::create_dir_all(folder).unwrap();
    }
    fs::write(book.join("setup"), "touch unwanted").unwrap();
    fs::write(book.join(".git"), "gitdir: elsewhere").unwrap();
    fs::write(book.join("project.json"), json!({"scripts":[build()]}).to_string()).unwrap();
    let mut lever = RunningLever::start(&dir.0, my_uid(), my_uid());
    let mut peer = handshake(&lever.person);
    let mut drawer = handshake(&lever.surface);
    let id = open(&mut peer, &book);
    let second = open(&mut peer, &other);
    assert_eq!(
        ask_lever(&mut peer, json!({"op":"add-project-folder","project":id,"path":art}))["project"],
        id
    );
    assert_eq!(list(&mut peer)[1]["scripts"], json!([]));
    assert_eq!(
        ask_lever(&mut peer, json!({"op":"update-project","project":"Book","pinned":true}))["reply"],
        "error"
    );
    let watching = ask_lever(&mut drawer, json!({"op":"projects","watch":true}));
    assert_eq!(watching["projects"].as_array().unwrap().len(), 2);
    let scripts =
        json!([build(),{"id":"test","name":"Run tests","command":"pwd","folder":art,"run_on_copy_create":false}]);
    let revision = save(
        &mut peer,
        json!({"op":"update-project","project":id,"name":"Manuscript","pinned":true,"scripts":scripts}),
    );
    let event = read_until(&mut drawer, |f| f["event"] == "projects");
    assert_eq!(event["projects"][0]["name"], "Manuscript");
    let shown = ask_lever(&mut drawer, json!({"op":"list-projects","limit":1}));
    let page = ask_lever(&mut peer, json!({"op":"list-projects","limit":1}));
    let first = &page["projects"][0];
    let mut without_trust = first.clone();
    without_trust.as_object_mut().unwrap().remove("trusted_setup");
    assert_eq!(shown["projects"], json!([without_trust]));
    assert_eq!(first["id"], id);
    assert_eq!(first["name"], "Manuscript");
    assert_eq!(first["pinned"], true);
    assert_eq!(first["path"], json!(book));
    assert_eq!(first["folders"], json!([art]));
    assert_eq!(first["exists_on_disk"], true);
    assert_eq!(first["is_git_repo"], true);
    assert_eq!(first["defaults"], json!({}));
    assert_eq!(first["default_workspace"], "root");
    assert_eq!(first["scripts"], scripts);
    assert_eq!(first["trusted_setup"], json!([]));
    assert_eq!(first["revision"], revision);
    assert_eq!(first["thread_count"], 0);
    assert_eq!(page["cursor"], 1);
    let next = ask_lever(
        &mut peer,
        json!({"op":"list-projects","limit":1,"cursor":page["cursor"]}),
    );
    assert_eq!(next["projects"][0]["id"], second);
    assert!(next.get("cursor").is_none());
    for query in [
        json!({"op":"list-projects","search":"pICTures"}),
        json!({"op":"list-projects","search":"Manu"}),
        json!({"op":"list-projects","search":id}),
        json!({"op":"list-projects","pinned_only":true}),
    ] {
        assert_eq!(ask_lever(&mut peer, query)["projects"], json!([first]));
    }
    assert_eq!(open(&mut peer, &book), id);
    assert_eq!(list(&mut peer)[0], *first);
    assert!(!book.join("built").exists() && !book.join("unwanted").exists());
    lever.signal(libc::SIGTERM);
    assert!(lever.wait().success());
    let lever = RunningLever::start(&dir.0, my_uid(), my_uid());
    let mut peer = handshake(&lever.person);
    assert_eq!(list(&mut peer)[0], *first);
    fs::rename(&book, dir.0.join("original")).unwrap();
    fs::create_dir(&book).unwrap();
    let gone = &list(&mut peer)[0];
    assert_eq!(gone["exists_on_disk"], false);
    assert_eq!(gone["is_git_repo"], false);
    assert_eq!(gone["pinned"], true);
    let mixed = ask_lever(
        &mut peer,
        json!({"op":"update-project","project":id,"expected_revision":gone["revision"],"name":"Mixed","scripts":[]}),
    );
    assert_eq!(mixed["code"], "refused", "{mixed}");
    assert_eq!(
        mixed["message"],
        "The project, folder or access changed. Check the destination and try again."
    );
    save(
        &mut peer,
        json!({"op":"update-project","project":id,"name":"Shelved","pinned":false,"icon":"pencil"}),
    );
    let projects = list(&mut peer);
    let relabeled = projects.as_array().unwrap().iter().find(|p| p["id"] == id).unwrap();
    assert_eq!(relabeled["name"], "Shelved");
    assert_eq!(relabeled["pinned"], false);
    let shown = ask_lever(&mut peer, json!({"op":"projects"}));
    let shown = shown["projects"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == id)
        .unwrap();
    assert_eq!(shown["icon"], "pencil");
    assert_eq!(relabeled["scripts"], first["scripts"]);
    assert_eq!(relabeled["exists_on_disk"], false);
}

#[test]
fn the_shell_changes_a_projects_labels_and_never_its_actions_trust_or_starting_choices() {
    let dir = TempDir::new();
    let book = dir.0.join("Book");
    fs::create_dir(&book).unwrap();
    let lever = RunningLever::start(&dir.0, my_uid(), my_uid());
    let mut peer = handshake(&lever.person);
    let mut drawer = handshake(&lever.surface);
    let id = open(&mut peer, &book);
    let revision = save(
        &mut peer,
        json!({"op":"update-project","project":id,"scripts":[build()]}),
    );
    let before = list(&mut peer);
    for change in [
        json!({"scripts":[]}),
        json!({"scripts":[{"id":"other","name":"Other","command":"touch other"}]}),
        json!({"trusted_setup":[]}),
        json!({"defaults":{}}),
        json!({"name":"Mixed","scripts":[build()]}),
        json!({"pinned":true,"defaults":{"mode":"full-access"}}),
    ] {
        let mut request = json!({"op":"update-project","project":id,"expected_revision":revision});
        request
            .as_object_mut()
            .unwrap()
            .extend(change.as_object().unwrap().clone());
        let refused = ask_lever(&mut drawer, request.clone());
        assert_eq!(refused["code"], "unauthorized", "{request} {refused}");
        assert!(
            refused["message"].as_str().unwrap().contains("Lever Settings"),
            "{refused}"
        );
        assert_eq!(list(&mut peer), before, "{request}");
    }
    save(
        &mut drawer,
        json!({"op":"update-project","project":id,"name":"Manuscript","pinned":true,"icon":"pencil"}),
    );
    let after = &list(&mut peer)[0];
    assert_eq!(after["name"], "Manuscript");
    assert_eq!(after["pinned"], true);
    assert_eq!(after["scripts"], json!([build()]));
}

#[test]
fn a_project_saved_from_an_old_view_is_refused_with_its_own_code_and_words_for_the_person() {
    let dir = TempDir::new();
    let book = dir.0.join("Book");
    fs::create_dir(&book).unwrap();
    let lever = RunningLever::start(&dir.0, my_uid(), my_uid());
    let mut peer = handshake(&lever.person);
    let id = open(&mut peer, &book);
    save(
        &mut peer,
        json!({"op":"update-project","project":id,"scripts":[build()]}),
    );
    for change in [
        json!({"op":"update-project","project":id,"scripts":[]}),
        json!({"op":"update-project","project":id,"expected_revision":"old","scripts":[]}),
        json!({"op":"update-project","project":id,"expected_revision":"old","name":"Other"}),
    ] {
        let refused = ask_lever(&mut peer, change);
        assert_eq!(refused["code"], "project-changed", "{refused}");
        assert_eq!(
            refused["message"],
            "The project changed, so nothing was saved. Check its actions and try again."
        );
    }
    assert_eq!(list(&mut peer)[0]["scripts"], json!([build()]));
}

#[test]
fn the_persons_label_edits_sent_together_all_apply() {
    let dir = TempDir::new();
    let book = dir.0.join("Book");
    fs::create_dir(&book).unwrap();
    let lever = RunningLever::start(&dir.0, my_uid(), my_uid());
    let mut peer = handshake(&lever.person);
    let id = open(&mut peer, &book);
    for change in [
        json!({"op":"update-project","project":id,"name":"Manuscript"}),
        json!({"op":"update-project","project":id,"pinned":true}),
        json!({"op":"update-project","project":id,"icon":"pencil"}),
    ] {
        write_frame(&mut peer, &change).unwrap();
    }
    for _ in 0..3 {
        let reply = read_until(&mut peer, |f| f.get("reply").is_some());
        assert_eq!(reply["reply"], "project-updated", "{reply}");
    }
    let shown = ask_lever(&mut peer, json!({"op":"projects"}));
    assert_eq!(shown["projects"][0]["name"], "Manuscript");
    assert_eq!(shown["projects"][0]["pinned"], true);
    assert_eq!(shown["projects"][0]["icon"], "pencil");
}

#[test]
fn migration_and_independent_preference_saves_preserve_each_other_and_reject_stale_edits() {
    let dir = TempDir::new();
    let book = dir.0.join("Book");
    fs::create_dir(&book).unwrap();
    let script = write_script(
        &dir.0,
        &json!({"modes":true,"models":[{"id":"writer","name":"Writer","efforts":["high"]}],"default_model":"writer"}),
    );
    let start = || RunningLever::start_with_stub(&dir.0, my_uid(), &script, None, None);
    let mut lever = start();
    let mut peer = handshake(&lever.person);
    let id = open(&mut peer, &book);
    assert_eq!(
        ask_lever(&mut peer, json!({"op":"models","cwd":book}))["reply"],
        "models"
    );
    let defaults = json!({"model":"writer"});
    assert_eq!(
        ask_lever(
            &mut peer,
            json!({"op":"set-project-start","project":id,"expected":{},"start":defaults})
        )["reply"],
        "project-saved"
    );
    lever.signal(libc::SIGTERM);
    assert!(lever.wait().success());
    let db = rusqlite::Connection::open(lever.state.join("lever.sqlite")).unwrap();
    db.execute_batch(
        "ALTER TABLE projects DROP COLUMN pinned;
                      ALTER TABLE projects DROP COLUMN scripts;
                      ALTER TABLE projects DROP COLUMN trusted_setup;
                      ALTER TABLE project_copies DROP COLUMN setup;
                      UPDATE meta SET value='35' WHERE key='schema_version';",
    )
    .unwrap();
    drop(db);
    let lever = start();
    let mut peer = handshake(&lever.person);
    let original = &list(&mut peer)[0];
    assert_eq!(original["id"], id);
    assert_eq!(original["pinned"], false);
    assert_eq!(original["defaults"], defaults);
    assert_eq!(original["trusted_setup"], json!([]));
    let saved = save(
        &mut peer,
        json!({"op":"update-project","project":"Book","scripts":[build()]}),
    );
    assert_ne!(original["revision"], saved);
    let stale = json!({"op":"update-project","project":id,"expected_revision":saved,"scripts":[],"defaults":{}});
    assert_eq!(
        ask_lever(
            &mut peer,
            json!({"op":"set-project-start","project":id,"expected":defaults,"start":{}})
        )["reply"],
        "project-saved"
    );
    assert_eq!(ask_lever(&mut peer, stale)["reply"], "error");
    let current = &list(&mut peer)[0];
    assert_eq!(current["defaults"], json!({}));
    assert_eq!(current["scripts"], json!([build()]));
    assert_eq!(
        ask_lever(&mut peer, json!({"op":"models","cwd":book}))["reply"],
        "models"
    );
    let revision = save(
        &mut peer,
        json!({"op":"update-project","project":id,"expected_revision":current["revision"],"defaults":defaults}),
    );
    assert_eq!(
        ask_lever(&mut peer, json!({"op":"projects"}))["projects"][0]["start"],
        defaults
    );
    assert_eq!(
        ask_lever(
            &mut peer,
            json!({"op":"update-project","project":id,"expected_revision":revision,"defaults":{"model":"unknown"},"scripts":[]})
        )["reply"],
        "error"
    );
    assert_eq!(list(&mut peer)[0]["revision"], revision);
    fs::rename(&book, dir.0.join("shelved")).unwrap();
    let reset = save(
        &mut peer,
        json!({"op":"update-project","project":id,"expected_revision":revision,"defaults":{}}),
    );
    let unavailable = &list(&mut peer)[0];
    assert_eq!(unavailable["revision"], reset);
    assert_eq!(unavailable["defaults"], json!({}));
    assert_eq!(unavailable["scripts"], json!([build()]));
    assert_eq!(unavailable["exists_on_disk"], false);
}

#[test]
fn malformed_or_oversized_edits_never_replace_saved_actions() {
    let dir = TempDir::new();
    let book = dir.0.join("Book");
    fs::create_dir(&book).unwrap();
    let lever = RunningLever::start(&dir.0, my_uid(), my_uid());
    let mut peer = handshake(&lever.person);
    let id = open(&mut peer, &book);
    let revision = save(
        &mut peer,
        json!({"op":"update-project","project":id,"scripts":[build()]}),
    );
    for change in [
        json!({}),
        json!({"name":"   "}),
        json!({"name":"a\nb"}),
        json!({"name":"a\u{202e}b"}),
        json!({"name":null}),
        json!({"scripts":null}),
        json!({"default_workspace":"copy"}),
        json!({"scripts":[build(),build()]}),
        json!({"scripts":[{"name":"Incomplete","command":"pwd"}]}),
        json!({"scripts":[{"id":"x","name":"Other","command":"pwd","folder":dir.0}]}),
        json!({"scripts":[{"id":"x","name":"Other","command":"pwd\ntrue"}]}),
        json!({"scripts":[{"id":"x","name":"Other","command":"a".repeat(4097)}]}),
        json!({"scripts":vec![build();17]}),
        json!({"scripts":[],"trusted_setup":[]}),
    ] {
        let mut request = json!({"op":"update-project","project":id,"expected_revision":revision});
        request
            .as_object_mut()
            .unwrap()
            .extend(change.as_object().unwrap().clone());
        assert_eq!(ask_lever(&mut peer, request)["reply"], "error", "{change}");
    }
    for bad in [
        json!({"op":"list-projects","limit":0}),
        json!({"op":"list-projects","limit":17}),
        json!({"op":"list-projects","cursor":-1}),
        json!({"op":"list-projects","search":"s".repeat(257)}),
        json!({"op":"update-project","project":id,"scripts":[]}),
    ] {
        assert_eq!(ask_lever(&mut peer, bad)["reply"], "error");
    }
    assert_eq!(list(&mut peer)[0]["revision"], revision);
}

#[test]
fn discovery_in_a_harness_is_scoped_to_its_verified_owner_and_omits_personal_grants() {
    let dir = TempDir::new();
    let book = dir.0.join("Book");
    let other = dir.0.join("Other");
    fs::create_dir_all(&book).unwrap();
    fs::create_dir_all(&other).unwrap();
    let script = write_script(
        &dir.0,
        &json!({"turns":[{"steps":[{"kind":"mcp_call","id":"find","tool":"list_projects","arguments":{},"reply":"{mcp_result}"}]}]}),
    );
    let lever = RunningLever::start_with_stub(&dir.0, my_uid(), &script, None, None);
    let mut peer = handshake(&lever.person);
    let book_id = open(&mut peer, &book);
    let other_id = open(&mut peer, &other);
    save(
        &mut peer,
        json!({"op":"update-project","project":book_id,"scripts":[build()]}),
    );
    save(
        &mut peer,
        json!({"op":"update-project","project":other_id,"pinned":true}),
    );
    let mut lookup = |req| {
        let sent = ask_lever(&mut peer, req);
        assert_eq!(sent["reply"], "sent", "{sent}");
        let events = turn_events(&mut peer, sent["thread"].as_str().unwrap(), 1);
        let text = text_of(&events);
        serde_json::from_str::<Value>(&text).unwrap_or_else(|_| panic!("{events:?}"))
    };
    let home = lookup(json!({"op":"send","text":"Home"}));
    assert_eq!(home, json!({"projects":[]}));
    let page = lookup(json!({"op":"send","cwd":book,"project":book_id,"text":"Book"}));
    assert_eq!(page["projects"].as_array().unwrap().len(), 1);
    assert_eq!(page["projects"][0]["id"], book_id);
    assert_eq!(page["projects"][0]["thread_count"], 1);
    assert_eq!(page["projects"][0]["scripts"], json!([build()]));
    assert!(page["projects"][0].get("trusted_setup").is_none());
    assert!(!page.to_string().contains(other_id.as_str().unwrap()));
}

#[test]
fn setup_trust_names_the_exact_saved_command_and_copy_and_never_follows_a_replacement() {
    let dir = TempDir::new();
    let book = dir.0.join("Book");
    let art = dir.0.join("Pictures");
    fs::create_dir(&book).unwrap();
    fs::create_dir(&art).unwrap();
    let mut lever = RunningLever::start(&dir.0, my_uid(), my_uid());
    let mut peer = handshake(&lever.person);
    let id = open(&mut peer, &book);
    assert_eq!(
        ask_lever(&mut peer, json!({"op":"add-project-folder","project":id,"path":art}))["project"],
        id
    );
    let script = build();
    let saved = save(
        &mut peer,
        json!({"op":"update-project","project":id,"scripts":[script]}),
    );
    let copy = ask_lever(
        &mut peer,
        json!({"op":"create-project-copy","project":id,"key":"first"}),
    );
    let path = &copy["copy"]["working"]["path"];
    assert!(path.is_string(), "{copy}");
    let destination = std::path::Path::new(path.as_str().unwrap());
    let trust = |revision: &Value, command: &Value, target: &Value| json!({"op":"update-project","project":id,"expected_revision":revision,"trusted_setup":[{"script_id":"pdf","command":command,"copy_path":target}]});
    for invalid in [
        trust(&saved, &json!("true"), path),
        trust(&saved, &script["command"], &json!(book)),
        trust(&saved, &script["command"], &json!(art)),
        trust(&saved, &script["command"], &json!(destination.join("."))),
    ] {
        assert_eq!(ask_lever(&mut peer, invalid)["reply"], "error");
    }
    let exact = trust(&saved, &script["command"], path);
    let revision = save(&mut peer, exact.clone());
    assert_ne!(revision, saved);
    assert_eq!(list(&mut peer)[0]["trusted_setup"], exact["trusted_setup"]);
    assert!(!destination.join("built").exists());
    lever.signal(libc::SIGTERM);
    assert!(lever.wait().success());
    let lever = RunningLever::start(&dir.0, my_uid(), my_uid());
    let mut peer = handshake(&lever.person);
    let mut drawer = handshake(&lever.surface);
    let saved = &list(&mut peer)[0];
    assert_eq!(saved["trusted_setup"], exact["trusted_setup"]);
    assert!(list(&mut drawer)[0].get("trusted_setup").is_none());
    assert_eq!(saved["copies"][0]["path"], *path);
    assert_eq!(saved["copies"][0]["folder"], json!(book));
    let mut revision = revision;
    for (field, value) in [
        ("command", json!("printf other > built")),
        ("folder", json!(art)),
        ("run_on_copy_create", json!(false)),
    ] {
        let mut replacement = script.clone();
        replacement[field] = value;
        let edited = save(
            &mut peer,
            json!({"op":"update-project","project":id,"expected_revision":revision,"scripts":[replacement]}),
        );
        assert_eq!(list(&mut peer)[0]["trusted_setup"], json!([]));
        let reverted = save(
            &mut peer,
            json!({"op":"update-project","project":id,"expected_revision":edited,"scripts":[script]}),
        );
        assert_eq!(list(&mut peer)[0]["trusted_setup"], json!([]));
        revision = save(&mut peer, trust(&reverted, &script["command"], path));
    }
    fs::rename(destination, dir.0.join("preserved")).unwrap();
    fs::create_dir(destination).unwrap();
    let replaced = &list(&mut peer)[0];
    assert_eq!(replaced["copies"], json!([]));
    assert_eq!(replaced["trusted_setup"], json!([]));
    assert_eq!(
        ask_lever(&mut peer, trust(&revision, &script["command"], path))["reply"],
        "error"
    );
    assert!(!destination.join("built").exists());
    fs::rename(&book, dir.0.join("shelved")).unwrap();
    let revoked = save(
        &mut peer,
        json!({"op":"update-project","project":id,"expected_revision":revision,"trusted_setup":[]}),
    );
    assert_ne!(revoked, revision);
    fs::rename(dir.0.join("shelved"), &book).unwrap();
    fs::remove_dir(destination).unwrap();
    fs::rename(dir.0.join("preserved"), destination).unwrap();
    let restored = &list(&mut peer)[0];
    assert_eq!(restored["copies"][0]["path"], *path);
    assert_eq!(restored["trusted_setup"], json!([]));
    assert_eq!(restored["revision"], revoked);
}
