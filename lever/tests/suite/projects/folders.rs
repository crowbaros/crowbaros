use crate::common::mounted::{other_mount, parts};
use crate::common::*;
use crowbar_protocol::lever::DirectoryIdentity;
use serde_json::{Value, json};
use std::fs;
use std::os::unix::fs::symlink;
use std::os::unix::net::UnixStream;
use std::path::Path;

pub(super) fn open(peer: &mut UnixStream, folder: &Path) -> Value {
    let reply = ask_lever(peer, json!({"op":"open-project","path":folder}));
    assert_eq!(reply["reply"], "project-saved", "{reply}");
    assert!(reply["project"].is_string());
    reply["project"].clone()
}

fn threads(peer: &mut UnixStream) -> Vec<Value> {
    ask_lever(peer, json!({"op":"list","archived":true}))["threads"]
        .as_array()
        .unwrap()
        .clone()
}

#[test]
fn project_edits_follow_the_id_and_reach_both_clients_without_touching_the_folder() {
    let dir = TempDir::new();
    let folder = dir.0.join("lever-home/Book");
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("page"), "Original").unwrap();
    let mut lever = RunningLever::start(&dir.0, my_uid(), my_uid());
    let mut drawer = handshake(&lever.surface);
    let mut person = handshake(&lever.person);
    let id = open(&mut drawer, &folder);
    let other = dir.0.join("lever-home/Notes");
    fs::create_dir_all(&other).unwrap();
    let notes = open(&mut person, &other);
    let watch = json!({"op":"projects","watch":true});
    let original = ask_lever(&mut person, watch.clone())["projects"].clone();
    assert_eq!(ask_lever(&mut drawer, watch)["projects"], original);
    for change in [
        json!({"op":"update-project","project":id}),
        json!({"op":"update-project","project":id,"name":"  ","pinned":true}),
        json!({"op":"update-project","project":id,"name":"a\nb"}),
        json!({"op":"update-project","project":id,"name":"é".repeat(65)}),
        json!({"op":"update-project","project":id,"icon":"../../path"}),
        json!({"op":"update-project","project":"p-gone","pinned":true}),
    ] {
        let reply = ask_lever(&mut drawer, change);
        assert_eq!(reply["reply"], "error", "{reply}");
    }
    assert_eq!(ask_lever(&mut person, json!({"op":"projects"}))["projects"], original);
    let update = json!({"op":"update-project","project":id,"name":"Notes","pinned":true,"icon":"pencil"});
    assert_eq!(ask_lever(&mut drawer, update)["reply"], "project-updated");
    let mut expected = original.clone();
    expected[0]["name"] = json!("Notes");
    expected[0]["pinned"] = json!(true);
    expected[0]["icon"] = json!("pencil");
    for peer in [&mut person, &mut drawer] {
        let event = read_until(peer, |frame| frame["event"] == "projects");
        assert_eq!(event["projects"], expected);
        assert_eq!(event["projects"][1]["id"], notes);
    }
    lever.signal(libc::SIGTERM);
    assert!(lever.wait().success());
    let restarted = RunningLever::start(&dir.0, my_uid(), my_uid());
    let mut client = handshake(&restarted.person);
    assert_eq!(ask_lever(&mut client, json!({"op":"projects"}))["projects"], expected);
    let reset = json!({"op":"update-project","project":id,"pinned":false,"icon":"folder"});
    assert_eq!(ask_lever(&mut client, reset)["reply"], "project-updated");
    let mut renamed = original;
    renamed[0]["name"] = json!("Notes");
    assert_eq!(ask_lever(&mut client, json!({"op":"projects"}))["projects"], renamed);
    assert!(threads(&mut client).is_empty());
    assert_eq!(fs::read_to_string(folder.join("page")).unwrap(), "Original");
}

#[test]
fn projects_open_without_a_model_and_survive_aliases_extra_folders_and_restart() {
    let dir = TempDir::new();
    let home = dir.0.join("lever-home");
    let first = home.join("drafts/Book");
    let second = home.join("published/Book");
    let art = home.join("Images");
    let sub = first.join("Chapters");
    fs::create_dir_all(&sub).unwrap();
    fs::create_dir_all(&art).unwrap();
    fs::create_dir_all(second.parent().unwrap()).unwrap();
    fs::write(first.join(".git"), "gitdir: elsewhere").unwrap();
    fs::write(first.join("text"), "original").unwrap();
    symlink(&first, home.join("alias")).unwrap();
    let mut lever = RunningLever::start(&dir.0, my_uid(), my_uid());
    let mut drawer = handshake(&lever.surface);
    let mut person = handshake(&lever.person);
    let initial = ask_lever(&mut drawer, json!({"op":"projects","watch":true}));
    assert_eq!(initial["projects"], json!([]));
    assert_eq!(initial["home"], home.to_str().unwrap());
    let browse = ask_lever(&mut drawer, json!({"op":"list-dirs","path":"~/alias/Chapters"}));
    assert_eq!(browse["repository"], first.to_str().unwrap());
    assert!(!second.exists());
    assert_eq!(
        ask_lever(&mut drawer, json!({"op":"open-project","path":second}))["code"],
        "project-error"
    );
    assert!(!second.exists());
    let id = open(&mut person, &first);
    let event = read_until(&mut drawer, |f| f["event"] == "projects");
    assert_eq!(event["projects"][0]["id"], id);
    assert_eq!(open(&mut drawer, &home.join("alias")), id);
    for _ in 0..2 {
        assert_eq!(
            ask_lever(&mut drawer, json!({"op":"add-project-folder","project":id,"path":art}))["project"],
            id
        );
    }
    assert_eq!(open(&mut drawer, &art), id);
    let created = ask_lever(&mut drawer, json!({"op":"open-project","path":second,"create":true}));
    assert_eq!(created["reply"], "project-saved");
    assert_ne!(id, created["project"]);
    assert!(second.is_dir());
    assert_eq!(
        ask_lever(&mut drawer, json!({"op":"open-project","path":second,"create":true}))["code"],
        "project-error"
    );
    assert!(threads(&mut person).is_empty());
    assert_eq!(fs::read_to_string(first.join("text")).unwrap(), "original");
    assert_eq!(fs::read_dir(&first).unwrap().count(), 3);
    assert_eq!(fs::read_dir(&art).unwrap().count(), 0);
    let saved = ask_lever(&mut person, json!({"op":"projects"}));
    let identity = |path: &Path| DirectoryIdentity::at(path).unwrap();
    assert_eq!(
        saved["projects"],
        json!([
            {"id":id,"name":"Book","primary":first,"folders":[art],
             "folder_identities":{(first.to_str().unwrap()):identity(&first),(art.to_str().unwrap()):identity(&art)}},
            {"id":created["project"],"name":"Book","primary":second,
             "folder_identities":{(second.to_str().unwrap()):identity(&second)}}
        ])
    );
    lever.signal(libc::SIGTERM);
    assert!(lever.wait().success());
    let restarted = RunningLever::start(&dir.0, my_uid(), my_uid());
    let mut drawer = handshake(&restarted.surface);
    assert_eq!(ask_lever(&mut drawer, json!({"op":"projects"})), saved);
    fs::rename(&first, home.join("original")).unwrap();
    assert_eq!(
        ask_lever(&mut drawer, json!({"op":"open-project","path":first,"create":true}))["code"],
        "project-error"
    );
    assert!(!first.exists());
    fs::create_dir(&first).unwrap();
    assert_eq!(
        ask_lever(&mut drawer, json!({"op":"open-project","path":first}))["code"],
        "project-error"
    );
    assert_eq!(ask_lever(&mut drawer, json!({"op":"projects"})), saved);
    assert!(threads(&mut drawer).is_empty());
}

#[test]
fn opening_a_clone_refuses_a_replacement_until_the_original_folder_returns() {
    let dir = TempDir::new();
    let home = dir.0.join("lever-home");
    let target = home.join("Book");
    let moved = home.join("Original");
    fs::create_dir_all(&target).unwrap();
    fs::write(target.join("text"), "original").unwrap();
    let identity = DirectoryIdentity::at(&target).unwrap();
    let request = json!({"op":"open-project","path":target,"expected_identity":identity});
    let mut lever = RunningLever::start(&dir.0, my_uid(), my_uid());
    let mut drawer = handshake(&lever.surface);
    fs::rename(&target, &moved).unwrap();
    fs::create_dir(&target).unwrap();
    fs::write(target.join("text"), "replacement").unwrap();
    for _ in 0..2 {
        let refused = ask_lever(&mut drawer, request.clone());
        assert_eq!(refused["code"], "project-error");
        assert!(refused["message"].as_str().unwrap().contains("cloned folder"));
        assert!(!refused.to_string().contains(&identity.0));
        assert_eq!(ask_lever(&mut drawer, json!({"op":"projects"}))["projects"], json!([]));
    }
    assert_eq!(fs::read_to_string(moved.join("text")).unwrap(), "original");
    assert_eq!(fs::read_to_string(target.join("text")).unwrap(), "replacement");
    fs::rename(&target, home.join("Replacement")).unwrap();
    let mut create = request.clone();
    create["create"] = json!(true);
    assert_eq!(ask_lever(&mut drawer, create)["code"], "project-error");
    assert!(!target.exists());
    symlink(&moved, &target).unwrap();
    assert_eq!(ask_lever(&mut drawer, request.clone())["code"], "project-error");
    assert_eq!(target.read_link().unwrap(), moved);
    assert_eq!(ask_lever(&mut drawer, json!({"op":"projects"}))["projects"], json!([]));
    fs::remove_file(&target).unwrap();
    fs::rename(&moved, &target).unwrap();
    let saved = ask_lever(&mut drawer, request.clone());
    assert_eq!(saved["reply"], "project-saved");
    assert!(!saved.to_string().contains(&identity.0));
    assert_eq!(ask_lever(&mut drawer, request.clone()), saved);
    let projects = ask_lever(&mut drawer, json!({"op":"projects"}));
    assert_eq!(
        projects["projects"],
        json!([{"id":saved["project"],"name":"Book","primary":target,
                "folder_identities":{(target.to_str().unwrap()):identity}}])
    );
    assert!(threads(&mut drawer).is_empty());
    lever.signal(libc::SIGTERM);
    assert!(lever.wait().success());
    let restarted = RunningLever::start(&dir.0, my_uid(), my_uid());
    let mut drawer = handshake(&restarted.surface);
    assert_eq!(ask_lever(&mut drawer, json!({"op":"projects"})), projects);
    assert_eq!(ask_lever(&mut drawer, request), saved);
    assert_eq!(ask_lever(&mut drawer, json!({"op":"projects"})), projects);
    assert!(threads(&mut drawer).is_empty());
}

#[test]
fn terminal_subfolders_are_recognized_and_ambiguous_history_needs_a_choice() {
    let dir = TempDir::new();
    let home = dir.0.join("lever-home");
    let root = home.join("Manual");
    let nested = root.join("Pictures");
    let inside = nested.join("Exports");
    let other = home.join("Manuals");
    fs::create_dir_all(&inside).unwrap();
    fs::create_dir_all(&other).unwrap();
    symlink(&root, home.join("Alias")).unwrap();
    let script = write_script(
        &dir.0,
        &json!({"turns":[{"match":"work","steps":[{"kind":"text","text":"saved"}]}]}),
    );
    let log = dir.0.join("harness.log");
    let mut lever = RunningLever::start_with_stub(&dir.0, my_uid(), &script, Some(&log), None);
    let mut client = handshake(&lever.person);
    let mut drawer = handshake(&lever.surface);
    let first = open(&mut drawer, &root);
    assert!(live_log_entries(&log).is_empty());
    assert!(threads(&mut drawer).is_empty());
    let mut start = |cwd: &Path| {
        let sent = ask_lever(&mut client, json!({"op":"send","cwd":cwd,"text":"work"}));
        assert_eq!(sent["reply"], "sent", "{sent}");
        let thread = sent["thread"].as_str().unwrap();
        assert_eq!(turn_events(&mut client, thread, 1).last().unwrap()["event"], "done");
        thread.to_owned()
    };
    let tid = start(&home.join("Alias/Pictures/Exports"));
    let unrelated = start(&other);
    wait_until("the subfolder's project", || {
        threads(&mut drawer)
            .iter()
            .any(|t| t["thread"] == tid && t["project"] == first)
    });
    let second = open(&mut drawer, &nested);
    wait_until("both possible projects", || {
        threads(&mut drawer).iter().any(|t| {
            t["thread"] == tid
                && t["project"].is_null()
                && t["project_choices"]
                    .as_array()
                    .is_some_and(|choices| choices.len() == 2 && choices.contains(&first) && choices.contains(&second))
        })
    });
    assert_eq!(
        ask_lever(
            &mut drawer,
            json!({"op":"choose-project","thread":tid,"project":"other"})
        )["reply"],
        "error"
    );
    assert_eq!(
        ask_lever(&mut drawer, json!({"op":"choose-project","thread":tid}))["reply"],
        "error"
    );
    assert_eq!(
        ask_lever(&mut drawer, json!({"op":"choose-project","thread":tid,"project":first}))["project"],
        first
    );
    let left_out = start(&inside);
    wait_until("the terminal's choices", || {
        threads(&mut drawer)
            .iter()
            .any(|t| t["thread"] == left_out && t["project_choices"].is_array())
    });
    assert_eq!(
        ask_lever(
            &mut drawer,
            json!({"op":"choose-project","thread":left_out,"project":null})
        )["reply"],
        "project-saved"
    );
    assert_eq!(
        ask_lever(&mut drawer, json!({"op":"archive","thread":tid}))["reply"],
        "archived"
    );
    lever.signal(libc::SIGTERM);
    assert!(lever.wait().success());
    let restarted = RunningLever::start(&dir.0, my_uid(), my_uid());
    let mut client = handshake(&restarted.surface);
    assert_eq!(
        ask_lever(&mut client, json!({"op":"projects"}))["projects"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    let rows = threads(&mut client);
    let row = |id: &str| rows.iter().find(|t| t["thread"] == id).unwrap();
    assert_eq!(row(&tid)["project"], first);
    assert_eq!(row(&tid)["archived"], true);
    assert_eq!(row(&tid)["turns"], 1);
    assert!(row(&unrelated)["project"].is_null());
    assert!(row(&left_out)["project"].is_null());
    assert!(row(&left_out)["project_choices"].is_null());
}

#[test]
fn making_the_current_folder_a_project_preserves_the_session_and_its_history() {
    let dir = TempDir::new();
    let root = dir.0.join("lever-home").join("Manual");
    fs::create_dir_all(&root).unwrap();
    let script = write_script(
        &dir.0,
        &json!({"turns":[{"match":"work","steps":[{"kind":"text","text":"saved"}]}]}),
    );
    let log = dir.0.join("harness.log");
    let lever = RunningLever::start_with_stub(&dir.0, my_uid(), &script, Some(&log), None);
    let mut peer = handshake(&lever.person);
    let sent = ask_lever(&mut peer, json!({"op":"send","cwd":root,"text":"work once"}));
    let thread = sent["thread"].as_str().unwrap();
    assert_eq!(turn_events(&mut peer, thread, 1).last().unwrap()["event"], "done");
    assert!(
        ask_lever(&mut peer, json!({"op":"projects"}))["projects"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let made = ask_lever(&mut peer, json!({"op":"make-project","thread":thread,"path":root}));
    assert_eq!(made["reply"], "project-made");
    assert_eq!(made["created"], false);
    wait_until("the current folder to be a project", || {
        threads(&mut peer)
            .iter()
            .any(|t| t["thread"] == thread && t["project"].is_string())
    });
    let list = ask_lever(&mut peer, json!({"op":"projects"}));
    assert_eq!(list["projects"][0]["primary"], root.to_str().unwrap());
    assert_eq!(threads(&mut peer)[0]["project"], list["projects"][0]["id"]);
    let sent = ask_lever(&mut peer, json!({"op":"send","thread":thread,"text":"work twice"}));
    assert_eq!(sent["reply"], "sent");
    assert_eq!(turn_events(&mut peer, thread, 2).last().unwrap()["event"], "done");
    let prompts = session_ids(&live_log_entries(&log), "session/prompt");
    assert_eq!(prompts.len(), 2);
    assert_eq!(prompts[0], prompts[1]);
    assert_eq!(threads(&mut peer)[0]["turns"], 2);
}

#[test]
fn a_person_is_told_about_an_unusable_parent_before_any_folder_is_made() {
    let dir = TempDir::new();
    let home = dir.0.join("lever-home");
    fs::create_dir_all(home.join("Code")).unwrap();
    fs::write(home.join("file"), "original").unwrap();
    symlink(home.join("Code"), home.join("Shelf")).unwrap();
    let script = write_script(&dir.0, &json!({"turns":[{"steps":[{"kind":"text","text":"saved"}]}]}));
    let lever = RunningLever::start_with_stub(&dir.0, my_uid(), &script, None, None);
    let mut peer = handshake(&lever.person);
    let sent = ask_lever(&mut peer, json!({"op":"send","text":"work"}));
    let thread = sent["thread"].as_str().unwrap();
    assert_eq!(turn_events(&mut peer, thread, 1).last().unwrap()["event"], "done");
    for (parent, reason) in [("~/Missing/Deep", "does not exist"), ("~/file", "is not a folder")] {
        for request in [
            json!({"op":"make-project","thread":thread,"name":"Book","place":parent}),
            json!({"op":"open-project","path":format!("{parent}/Book"),"create":true}),
        ] {
            let refused = ask_lever(&mut peer, request);
            assert_eq!(refused["code"], "project-error", "{refused}");
            assert!(refused["message"].as_str().unwrap().contains(reason), "{refused}");
        }
    }
    assert!(!home.join("Missing").exists());
    let undisplayable = home.join("bad\nparent");
    fs::create_dir(&undisplayable).unwrap();
    symlink(&undisplayable, home.join("Alias")).unwrap();
    for request in [
        json!({"op":"make-project","thread":thread,"name":"Book","place":"~/Alias"}),
        json!({"op":"open-project","path":"~/Alias/Book","create":true}),
    ] {
        let refused = ask_lever(&mut peer, request);
        let reason = "Choose a folder with a displayable path.";
        assert_eq!(refused["message"], reason, "{refused}");
        assert_eq!(fs::read_dir(&undisplayable).unwrap().count(), 0);
    }
    let made = ask_lever(
        &mut peer,
        json!({"op":"make-project","thread":thread,"name":"Book","place":"~/Shelf"}),
    );
    assert_eq!(made["reply"], "project-made", "{made}");
    assert!(home.join("Code/Book").is_dir());
    fs::create_dir(home.join("Code/Work")).unwrap();
    fs::write(home.join("Code/Work/page"), "original").unwrap();
    for request in [
        json!({"op":"make-project","thread":thread,"name":"Work","place":"~/Shelf"}),
        json!({"op":"open-project","path":"~/Shelf/Work","create":true}),
    ] {
        let occupied = ask_lever(&mut peer, request);
        assert_eq!(occupied["code"], "project-error", "{occupied}");
        assert!(
            occupied["message"].as_str().unwrap().contains("already exists"),
            "{occupied}"
        );
    }
    assert_eq!(threads(&mut peer)[0]["cwd"], made["cwd"]);
    let opened = ask_lever(
        &mut peer,
        json!({"op":"make-project","thread":thread,"path":"~/Shelf/Work"}),
    );
    assert_eq!(opened["created"], false, "{opened}");
}

#[test]
fn opening_or_creating_rejects_invalid_paths_without_writing_elsewhere() {
    let dir = TempDir::new();
    let home = dir.0.join("lever-home");
    fs::create_dir_all(&home).unwrap();
    fs::write(home.join("file"), "original").unwrap();
    symlink(home.join("missing"), home.join("dangling")).unwrap();
    let unreadable = home.join("bad\nparent");
    fs::create_dir(&unreadable).unwrap();
    symlink(&unreadable, home.join("alias")).unwrap();
    let lever = RunningLever::start(&dir.0, my_uid(), my_uid());
    let mut peer = handshake(&lever.person);
    for path in [
        "",
        "relative",
        "~/file",
        "~/dangling",
        "~/missing/../Other",
        "~/missing/Other",
        "~/alias/Other",
        "~/bad\nname",
    ] {
        for create in [false, true] {
            let reply = ask_lever(&mut peer, json!({"op":"open-project","path":path,"create":create}));
            assert_eq!(reply["reply"], "error", "{reply}");
        }
    }
    assert!(!home.join("Other").exists());
    assert!(!home.join("missing").exists());
    assert!(!unreadable.join("Other").exists());
    assert_eq!(fs::read_to_string(home.join("file")).unwrap(), "original");
    assert_eq!(ask_lever(&mut peer, json!({"op":"projects"}))["projects"], json!([]));
}

#[test]
fn a_first_explicit_creation_prepares_the_drawers_default_location() {
    let dir = TempDir::new();
    fs::create_dir(dir.0.join("lever-home")).unwrap();
    let lever = RunningLever::start(&dir.0, my_uid(), my_uid());
    let mut peer = handshake(&lever.surface);
    let projects = dir.0.join("lever-home/Projects");
    let path = "~/Projects/Manuscript";
    assert_eq!(
        ask_lever(&mut peer, json!({"op":"open-project","path":path}))["code"],
        "project-error"
    );
    assert!(!projects.exists());
    let created = ask_lever(&mut peer, json!({"op":"open-project","path":path,"create":true}));
    assert_eq!(created["reply"], "project-saved", "{created}");
    assert!(projects.join("Manuscript").is_dir());
    assert_eq!(fs::read_dir(&projects).unwrap().count(), 1);
    assert_eq!(open(&mut peer, &projects.join("Manuscript")), created["project"]);
    assert!(threads(&mut peer).is_empty());
}

#[test]
fn project_starts_check_the_folder_and_model_before_turn_one() {
    let dir = TempDir::new();
    let home = dir.0.join("lever-home");
    let book = home.join("Book");
    let other = home.join("Other");
    fs::create_dir_all(&book).unwrap();
    fs::create_dir_all(&other).unwrap();
    let script = write_script(
        &dir.0,
        &json!({
            "models_only_in":book,
            "models":[{"id":"book/writer","name":"Writer","efforts":["high"]}],
            "default_model":"book/writer",
            "turns":[{"steps":[{"kind":"text","text":"{cwd} {model} {effort}"}]}]
        }),
    );
    let log = dir.0.join("harness.log");
    let lever = RunningLever::start_with_stub(&dir.0, my_uid(), &script, Some(&log), None);
    let mut drawer = handshake(&lever.surface);
    let project = open(&mut drawer, &book);
    let second = open(&mut drawer, &other);
    let send = json!({"op":"send","text":"Read","project":project,"cwd":book,"model":"book/writer","effort":"high"});
    let models = json!({"op":"models","cwd":book});
    let levels = json!({"op":"efforts","cwd":book,"model":"book/writer"});
    assert_eq!(ask_lever(&mut drawer, models.clone())["default"], "book/writer");
    assert_eq!(ask_lever(&mut drawer, levels.clone())["efforts"][0]["id"], "high");
    for (field, choice, code) in [
        ("project", second, "project-error"),
        ("project", json!("missing"), "project-error"),
        ("project", json!(""), "invalid-request"),
        ("cwd", Value::Null, "invalid-request"),
        ("model", json!("other/editor"), "invalid-model"),
        ("effort", json!("unknown"), "invalid-effort"),
    ] {
        let mut attempt = send.clone();
        attempt[field] = choice;
        let result = ask_lever(&mut drawer, attempt);
        assert_eq!(result["code"], code, "{result}");
    }
    let saved = home.join("Saved");
    fs::rename(&book, &saved).unwrap();
    for replace in [false, true] {
        if replace {
            fs::create_dir(&book).unwrap();
        }
        for request in [models.clone(), levels.clone(), send.clone()] {
            let refused = ask_lever(&mut drawer, request);
            assert_eq!(refused["code"], "project-error", "{refused}");
            assert!(refused["message"].as_str().unwrap().contains("folder"));
        }
        assert_eq!(book.exists(), replace);
    }
    assert!(threads(&mut drawer).is_empty());
    assert!(live_log_entries(&log).iter().all(|m| m["method"] != "session/prompt"));
    fs::remove_dir(&book).unwrap();
    fs::rename(saved, &book).unwrap();
    let reply = ask_lever(&mut drawer, send);
    let thread = reply["thread"].as_str().unwrap();
    assert_eq!(reply["turn"], 1);
    let events = turn_events(&mut drawer, thread, 1);
    assert_eq!(
        text_of(&events),
        format!("{} book/writer high", book.display()),
        "{events:?}"
    );
    let rows = threads(&mut drawer);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["project"], project);
    assert_eq!(rows[0]["cwd"], book.to_str().unwrap());
    let refused = ask_lever(
        &mut drawer,
        json!({"op":"send","thread":thread,"text":"again","project":project,"cwd":book}),
    );
    assert_eq!(refused["code"], "invalid-request");
}

#[test]
fn a_replacement_folder_at_the_same_path_cannot_reuse_cached_harness_instructions() {
    let dir = TempDir::new();
    let home = dir.0.join("lever-home");
    let book = home.join("Book");
    let art = home.join("Art");
    fs::create_dir_all(&book).unwrap();
    fs::create_dir_all(&art).unwrap();
    let instructions = |text: &str| {
        let echo = json!({"steps":[{"kind":"text","text":text}]});
        write_script(&dir.0, &json!({"turns":vec![echo; 2]}))
    };
    let script = instructions("Original instructions");
    let lever = RunningLever::start_with_stub(&dir.0, my_uid(), &script, None, None);
    let mut drawer = handshake(&lever.surface);
    let project = open(&mut drawer, &book);
    let other = open(&mut drawer, &art);
    let mut begin = |id: &Value, path: &Path| {
        let sent = ask_lever(&mut drawer, json!({"op":"send","project":id,"cwd":path,"text":"Begin"}));
        let thread = sent["thread"].as_str().unwrap();
        assert_eq!(text_of(&turn_events(&mut drawer, thread, 1)), "Original instructions");
        thread.to_string()
    };
    let moved = begin(&project, &book);
    let untouched = begin(&other, &art);
    let identity = DirectoryIdentity::at(&book).unwrap();
    fs::rename(&book, home.join("Old")).unwrap();
    fs::create_dir(&book).unwrap();
    instructions("Replacement instructions");
    let listing = ask_lever(&mut drawer, json!({"op":"list-dirs","path":book,"exact":true}));
    let saved = ask_lever(
        &mut drawer,
        json!({"op":"recover-project-folder","project":project,
        "path":book,"identity":identity,"action":{"kind":"change","path":book,"identity":listing["identity"]}}),
    );
    assert_eq!(saved["reply"], "project-saved", "{saved}");
    for (thread, expected) in [
        (moved, "Replacement instructions"),
        (untouched, "Original instructions"),
    ] {
        let sent = ask_lever(&mut drawer, json!({"op":"send","thread":thread,"text":"Continue"}));
        assert_eq!(sent["turn"], 2, "{sent}");
        assert_eq!(text_of(&turn_events(&mut drawer, &thread, 2)), expected);
    }
}

#[test]
fn a_move_survives_a_lost_reply_and_only_the_moved_session_receives_the_original_history() {
    let dir = TempDir::new();
    let home = dir.0.join("lever-home");
    let original = home.join("Manuscript");
    let edition = home.join("Edition");
    fs::create_dir_all(&original).unwrap();
    fs::create_dir_all(&edition).unwrap();
    let echo = json!({"steps":[{"kind":"text","text":"{cwd}\n{prompt}"}]});
    let script = write_script(&dir.0, &json!({"turns":vec![echo; 4]}));
    let log = dir.0.join("harness.log");
    let start = || RunningLever::start_with_stub(&dir.0, my_uid(), &script, Some(&log), None);
    let mut lever = start();
    let mut drawer = handshake(&lever.surface);
    let mut watch = handshake(&lever.person);
    let location = |project: Value, path: &Path| {
        json!({
            "project":project,"cwd":path,"folder_identity":DirectoryIdentity::at(path).unwrap()
        })
    };
    let from = location(open(&mut drawer, &original), &original);
    let to = location(open(&mut drawer, &edition), &edition);
    let mut begin = |place: &Value, text: &str| {
        let sent = ask_lever(
            &mut drawer,
            json!({"op":"send","project":place["project"],"cwd":place["cwd"],"text":text}),
        );
        let id = sent["thread"].as_str().unwrap();
        assert_eq!(sent["turn"], 1);
        let answer = text_of(&turn_events(&mut drawer, id, 1));
        assert_eq!(answer.lines().next(), place["cwd"].as_str(), "{answer}");
        assert!(
            answer.contains(text) && !answer.contains("<thread-history>"),
            "{answer}"
        );
        id.to_string()
    };
    let thread = begin(&from, "Private opening. Chosen line. Private ending.");
    let fresh = begin(&to, "Chosen line. Fresh question.");
    assert_ne!(thread, fresh);
    let prompts = stub_prompts(&log);
    assert_eq!(prompts.len(), 2);
    assert!(!prompts[1].contains("Private") && !prompts[1].contains(&thread));
    let listed = ask_lever(&mut watch, json!({"op":"list","watch":true}));
    assert_eq!(listed["threads"].as_array().unwrap().len(), 2);
    let movement = json!({"op":"move-to-project","thread":thread,"turns":1,"from":from,"to":to});
    write_frame(&mut drawer, &movement).unwrap();
    let change = read_until(&mut watch, |event| {
        event["event"] == "thread-changes"
            && event["threads"].as_array().is_some_and(|rows| {
                rows.iter()
                    .any(|row| row["thread"] == thread && row["project"] == to["project"] && row["cwd"] == to["cwd"])
            })
    });
    let updated = change["threads"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["thread"] == thread)
        .unwrap();
    let mut moved = listed["threads"].as_array().unwrap().clone();
    *moved.iter_mut().find(|row| row["thread"] == thread).unwrap() = updated.clone();
    drop(drawer);
    lever.kill_and_wait();

    let restarted = start();
    let mut drawer = handshake(&restarted.surface);
    let destinations = |rows: &[Value]| {
        let mut summary: Vec<_> = rows
            .iter()
            .map(|row| {
                (
                    row["thread"].as_str().unwrap().to_owned(),
                    row["turns"].clone(),
                    row["project"].clone(),
                    row["cwd"].clone(),
                )
            })
            .collect();
        summary.sort_by(|a, b| a.0.cmp(&b.0));
        summary
    };
    assert_eq!(destinations(&threads(&mut drawer)), destinations(&moved));
    assert_eq!(ask_lever(&mut drawer, movement)["code"], "project-error");
    assert_eq!(stub_prompts(&log), prompts);
    let mut follow = |folder: &Path, turn: u64| {
        let sent = ask_lever(&mut drawer, json!({"op":"send","thread":thread,"text":"Continue here"}));
        assert_eq!(sent["thread"], thread);
        assert_eq!(sent["turn"], turn);
        let answer = text_of(&turn_events(&mut drawer, &thread, turn));
        assert_eq!(answer.lines().next(), folder.to_str(), "{answer}");
        assert!(
            answer.contains("<thread-history>") && answer.contains("Private ending."),
            "{answer}"
        );
        assert!(!answer.contains("Fresh question."), "{answer}");
    };
    follow(&edition, 2);
    let leave = json!({"op":"move-to-project","thread":thread,"turns":2,"from":to,"to":{"project":null,"cwd":home}});
    let saved = ask_lever(&mut handshake(&restarted.person), leave);
    assert_eq!(saved["reply"], "project-saved", "{saved}");
    assert!(saved["project"].is_null());
    follow(&home, 3);
    assert_eq!(stub_prompts(&log).len(), 4);
}

#[test]
fn three_independent_first_messages_share_a_folder_while_the_original_keeps_working() {
    let dir = TempDir::new();
    let home = dir.0.join("lever-home");
    let book = home.join("Book");
    let other = home.join("Other");
    fs::create_dir_all(&book).unwrap();
    fs::create_dir_all(&other).unwrap();
    let script = write_script(
        &dir.0,
        &json!({
            "turns":[
                {"match":"original","stall":true,"steps":[{"kind":"text","text":"Working"}]},
                {"steps":[{"kind":"text","text":"{cwd} {prompt}"}]}
            ]
        }),
    );
    let log = dir.0.join("harness.log");
    let lever = RunningLever::start_with_stub(&dir.0, my_uid(), &script, Some(&log), None);
    let mut drawer = handshake(&lever.surface);
    let mut observer = handshake(&lever.person);
    let project = open(&mut drawer, &book);
    let second = open(&mut drawer, &other);
    let shared = ask_lever(
        &mut drawer,
        json!({"op":"add-project-folder","project":second,"path":book}),
    );
    assert_eq!(shared["project"], second);
    let names = ["original", "sources", "ending", "spelling"];
    let mut ids = Vec::new();
    for message in names {
        let reply = ask_lever(
            &mut drawer,
            json!({"op":"send","text":message,"project":project,"cwd":book}),
        );
        let id = reply["thread"].as_str().unwrap();
        assert_eq!(reply["turn"], 1);
        assert!(!ids.iter().any(|previous| previous == id));
        ids.push(id.to_owned());
        let rows = threads(&mut observer);
        let row = rows.iter().find(|t| t["thread"] == id).unwrap();
        assert_eq!(row["project"], project, "{row}");
        assert_eq!(row["cwd"], book.to_str().unwrap());
        assert!(row["project_choices"].is_null() && row["parent"].is_null());
        if message == "original" {
            read_until(&mut drawer, |f| f["thread"] == id && f["event"] == "text");
        } else {
            let events = turn_events(&mut drawer, id, 1);
            let answer = text_of(&events);
            assert!(
                answer.starts_with(book.to_str().unwrap()) && answer.contains(message),
                "{events:?}"
            );
            assert!(names.iter().all(|s| *s == message || !answer.contains(s)), "{answer}");
        }
    }
    for (index, id) in ids.iter().enumerate() {
        let history = resume(&mut observer, id);
        assert_eq!(history["working"], index == 0);
        assert_eq!(history["turns"].as_array().unwrap().len(), 1);
        assert_eq!(history["turns"][0]["message"], names[index]);
    }
    let entries = live_log_entries(&log);
    assert_eq!(entries.iter().filter(|e| e["method"] == "session/prompt").count(), 4);
    assert!(
        entries
            .iter()
            .all(|e| e["method"] != "session/cancel" && e["method"] != "_session/steering")
    );
    assert_eq!(
        ask_lever(&mut drawer, json!({"op":"stop","thread":ids[0]}))["reply"],
        "ok"
    );
}

#[test]
fn two_projects_can_wait_on_the_same_harness_request_without_crossing_answers() {
    let dir = TempDir::new();
    let script = ask_script(&dir.0);
    let log = dir.0.join("stub.log");
    let lever = Stub::opencode(&script).log(&log).start(&dir.0, my_uid());
    let mut drawer = handshake(&lever.surface);
    let mut sender = handshake(&lever.person);
    let mut observer = handshake(&lever.person);
    for peer in [&mut drawer, &mut observer] {
        assert_eq!(ask_lever(peer, json!({"op":"list","watch":true}))["threads"], json!([]));
    }
    let mut requests = Vec::new();
    for name in ["Book", "Music"] {
        let folder = dir.0.join("lever-home").join(name);
        fs::create_dir_all(&folder).unwrap();
        let project = open(&mut sender, &folder);
        let sent = ask_lever(
            &mut sender,
            json!({"op":"send","project":project,"cwd":folder,"text":"please run it","mode":"ask-first"}),
        );
        assert_eq!(sent["reply"], "sent", "{sent}");
        let request = read_until(&mut sender, |f| {
            f["event"] == "request" && f["thread"] == sent["thread"]
        });
        let expected = json!({"thread":sent["thread"],"turn":1,"request":request["request"]});
        for (peer, surface) in [(&mut observer, false), (&mut drawer, true)] {
            let snapshot = read_until(peer, |f| {
                f["event"] == "thread-changes"
                    && f["threads"].as_array().is_some_and(|threads| {
                        threads
                            .iter()
                            .any(|t| t["thread"] == sent["thread"] && t["waiting"] == true)
                    })
            });
            assert_eq!(snapshot["threads"].as_array().unwrap().len(), 1, "{snapshot}");
            let row = snapshot["threads"]
                .as_array()
                .unwrap()
                .iter()
                .find(|t| t["project"] == project)
                .unwrap();
            if surface {
                assert_eq!(row["pending"], json!([{"link":expected,"title":request["title"]}]));
            } else {
                assert!(row.get("pending").is_none());
            }
        }
        requests.push(expected);
    }
    let [first, second] = requests.as_slice() else {
        unreachable!()
    };
    assert_ne!(first["request"], second["request"]);
    assert!(threads(&mut observer).iter().all(|row| row.get("pending").is_none()));
    let open_request = |peer: &mut UnixStream, link: &Value| {
        let reply = ask_lever(peer, json!({"op":"open-request","link":link}));
        assert_eq!(reply["reply"], "request-source", "{reply}");
        assert_eq!(reply["link"], *link);
        reply["source"].clone()
    };
    for (field, wrong) in [
        ("thread", first["thread"].clone()),
        ("turn", json!(2)),
        ("share", json!(true)),
    ] {
        let mut stale = second.clone();
        stale[field] = wrong;
        assert!(open_request(&mut drawer, &stale).is_null());
    }
    let source = open_request(&mut drawer, second);
    assert_eq!(source["thread"], second["thread"]);
    assert_eq!(source["turns"][0]["requests"][0]["request"], second["request"]);
    let answer = |thread: &Value| json!({"op":"answer","thread":thread,"request":second["request"],"answer":"once"});
    assert_eq!(ask_lever(&mut drawer, answer(&first["thread"]))["code"], "no-request");
    assert_eq!(ask_lever(&mut drawer, answer(&second["thread"]))["reply"], "ok");
    read_until(&mut drawer, |f| f["event"] == "done" && f["thread"] == second["thread"]);
    assert_eq!(stub_heard(&log), ["once"]);
    assert!(open_request(&mut drawer, second).is_null());
    let still_waiting = open_request(&mut drawer, first);
    assert_eq!(still_waiting["turns"][0]["requests"][0]["state"], "waiting");
    ask_lever(&mut sender, json!({"op":"stop","thread":first["thread"]}));
    read_until(&mut drawer, |f| f["event"] == "request" && f["state"] == "withdrawn");
    assert!(open_request(&mut drawer, first).is_null());
    assert!(threads(&mut drawer).iter().all(|row| row.get("pending").is_none()));
}

#[test]
fn removing_a_project_updates_both_lists_and_reopening_restores_it() {
    let dir = TempDir::new();
    let book = dir.0.join("lever-home/Book");
    fs::create_dir_all(&book).unwrap();
    fs::write(book.join("page"), "Original").unwrap();
    let mut lever = RunningLever::start(&dir.0, my_uid(), my_uid());
    let mut drawer = handshake(&lever.surface);
    let mut settings = handshake(&lever.person);
    let id = open(&mut drawer, &book);
    let watch = json!({"op":"projects","watch":true});
    let original = ask_lever(&mut drawer, watch.clone())["projects"].clone();
    assert_eq!(ask_lever(&mut settings, watch)["projects"], original);
    let remove = json!({"op":"remove-project","project":id});
    assert_eq!(ask_lever(&mut drawer, remove.clone())["reply"], "ok");
    for peer in [&mut drawer, &mut settings] {
        let event = read_until(peer, |frame| frame["event"] == "projects");
        assert_eq!(event["projects"], json!([]));
    }
    assert_eq!(ask_lever(&mut settings, remove)["reply"], "error");
    lever.signal(libc::SIGTERM);
    assert!(lever.wait().success());
    let restarted = RunningLever::start(&dir.0, my_uid(), my_uid());
    let mut peer = handshake(&restarted.person);
    assert_eq!(ask_lever(&mut peer, json!({"op":"projects"}))["projects"], json!([]));
    assert_eq!(fs::read_to_string(book.join("page")).unwrap(), "Original");
    assert_eq!(open(&mut peer, &book), id);
    assert_eq!(ask_lever(&mut peer, json!({"op":"projects"}))["projects"], original);
}

#[test]
fn missing_folders_leave_both_lists_until_they_return() {
    let dir = TempDir::new();
    let book = dir.0.join("lever-home/Book");
    let notes = dir.0.join("lever-home/Notes");
    let away = dir.0.join("Away");
    fs::create_dir_all(&book).unwrap();
    fs::create_dir_all(&notes).unwrap();
    let lever = RunningLever::start(&dir.0, my_uid(), my_uid());
    let mut drawer = handshake(&lever.surface);
    let mut settings = handshake(&lever.person);
    let id = open(&mut drawer, &book);
    let kept = open(&mut drawer, &notes);
    for peer in [&mut drawer, &mut settings] {
        peer.set_read_timeout(Some(std::time::Duration::from_secs(10))).unwrap();
        assert_eq!(
            ask_lever(peer, json!({"op":"projects","watch":true}))["projects"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
    }
    fs::rename(&book, &away).unwrap();
    for peer in [&mut drawer, &mut settings] {
        let event = read_until(peer, |frame| frame["event"] == "projects");
        assert_eq!(event["projects"].as_array().unwrap().len(), 1);
        assert_eq!(event["projects"][0]["id"], kept);
        assert_eq!(event["hidden"][0]["id"], id);
    }
    assert!(!book.exists());
    fs::rename(&away, &book).unwrap();
    for peer in [&mut drawer, &mut settings] {
        let event = read_until(peer, |frame| frame["event"] == "projects");
        assert_eq!(event["projects"][0]["id"], id);
        assert_eq!(event["projects"][1]["id"], kept);
    }
}

fn save_identity(lever: &RunningLever, identity: &str, hidden: bool) {
    let db = rusqlite::Connection::open(lever.state.join("lever.sqlite")).unwrap();
    db.execute("UPDATE project_folders SET identity=?1, missing=?2", (identity, hidden))
        .unwrap();
    db.execute(
        "UPDATE projects SET visibility=?1",
        [if hidden { "missing" } else { "visible" }],
    )
    .unwrap();
}

#[test]
fn a_project_stays_listed_and_recoverable_after_its_drive_returns_with_another_device_number() {
    for hidden in [false, true] {
        let dir = TempDir::new();
        let drive = TempDir::mounted();
        let book = drive.0.join("Book");
        fs::create_dir(&book).unwrap();
        let mut lever = RunningLever::start(&dir.0, my_uid(), my_uid());
        let project = open(&mut handshake(&lever.surface), &book);
        lever.kill_and_wait();
        let (device, inode, created) = parts(&book);
        let saved = format!("{}:{inode}:{created}", other_mount(device));
        save_identity(&lever, &saved, hidden);

        let restarted = RunningLever::start(&dir.0, my_uid(), my_uid());
        let mut drawer = handshake(&restarted.surface);
        let recover = |action: Value| json!({"op":"recover-project-folder","project":project,"path":book,"identity":saved,"action":action});
        let retried = ask_lever(&mut drawer, recover(json!({"kind":"try-again"})));
        assert_eq!(retried["project"], project, "{retried}");
        save_identity(&lever, &saved, hidden);
        ask_lever(&mut drawer, json!({"op":"projects","watch":true}));
        let mut listed = Value::Null;
        wait_until("the project to take its folder's current identity", || {
            listed = ask_lever(&mut drawer, json!({"op":"projects"}));
            listed["projects"][0]["folder_identities"][book.to_str().unwrap()]
                .as_str()
                .is_some_and(|identity| identity != saved)
        });
        assert_eq!(listed["projects"][0]["id"], project);
        assert!(
            listed.get("hidden").is_none_or(|hidden| hidden == &json!([])),
            "{listed}"
        );
        assert_eq!(open(&mut drawer, &book), project);

        let edition = drive.0.join("Edition");
        fs::rename(&book, &edition).unwrap();
        let located = ask_lever(&mut drawer, recover(json!({"kind":"locate","path":edition})));
        assert_eq!(located["project"], project, "{located}");
        let listed = ask_lever(&mut drawer, json!({"op":"projects"}));
        assert_eq!(listed["projects"][0]["primary"], json!(edition));
    }
}

#[test]
fn a_folder_that_replaced_the_original_or_is_on_another_filesystem_is_still_refused() {
    let dir = TempDir::new();
    let drive = TempDir::mounted();
    let book = drive.0.join("Book");
    fs::create_dir(&book).unwrap();
    let mut lever = RunningLever::start(&dir.0, my_uid(), my_uid());
    let project = open(&mut handshake(&lever.surface), &book);
    lever.kill_and_wait();
    let (device, inode, created) = parts(&book);
    let (mount, disk) = (other_mount(device), 2050);
    for saved in [
        format!("{mount}:{}:{created}", inode + 1),
        format!("{mount}:{inode}:{}", created - 1),
        format!("{mount}:{inode}"),
        format!("{mount}:{inode}:0"),
        format!("{disk}:{inode}:{created}"),
        format!("fs-0000000000000001:{inode}:{created}"),
        format!("later-form:{inode}:{created}"),
        format!("{mount}:{inode}:{created}:later"),
    ] {
        save_identity(&lever, &saved, false);
        let mut restarted = RunningLever::start(&dir.0, my_uid(), my_uid());
        let mut drawer = handshake(&restarted.surface);
        ask_lever(&mut drawer, json!({"op":"projects","watch":true}));
        wait_until("the replaced project to leave the list", || {
            ask_lever(&mut drawer, json!({"op":"projects"}))["projects"] == json!([])
        });
        for (action, reason) in [
            (json!({"kind":"try-again"}), "replaced or redirected"),
            (json!({"kind":"locate","path":book}), "different folder"),
        ] {
            let refused = ask_lever(
                &mut drawer,
                json!({"op":"recover-project-folder","project":project,"path":book,"identity":saved,"action":action}),
            );
            assert_eq!(refused["code"], "project-error", "{saved}: {refused}");
            assert!(refused["message"].as_str().unwrap().contains(reason), "{refused}");
        }
        restarted.kill_and_wait();
    }
}

#[test]
fn a_thread_cannot_move_to_the_folder_it_is_already_in_under_an_earlier_identity() {
    let dir = TempDir::new();
    let drive = TempDir::mounted();
    let book = drive.0.join("Book");
    fs::create_dir(&book).unwrap();
    let script = write_script(&dir.0, &json!({"turns":[{"steps":[{"kind":"text","text":"Read"}]}]}));
    let lever = RunningLever::start_with_stub(&dir.0, my_uid(), &script, None, None);
    let mut person = handshake(&lever.person);
    let project = open(&mut person, &book);
    let sent = ask_lever(
        &mut person,
        json!({"op":"send","project":project,"cwd":book,"text":"Read the chapter"}),
    );
    let thread = sent["thread"].as_str().unwrap();
    turn_events(&mut person, thread, 1);
    let (device, inode, created) = parts(&book);
    let current = DirectoryIdentity::at(&book).unwrap();
    let place = |identity: &str| json!({"project":project,"cwd":book,"folder_identity":identity});
    let earlier = format!("{}:{inode}:{created}", other_mount(device));
    for (from, to) in [(&earlier, &current.0), (&current.0, &earlier), (&current.0, &current.0)] {
        let refused = ask_lever(
            &mut person,
            json!({"op":"move-to-project","thread":thread,"turns":1,"from":place(from),"to":place(to)}),
        );
        assert_eq!(refused["code"], "project-error", "{refused}");
        assert_eq!(refused["message"], "Choose a different destination for this thread.");
    }
}
