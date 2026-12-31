use super::*;

#[test]
fn a_side_in_a_managed_copy_cannot_message_its_parent_after_source_access_changes() {
    for (direct, working) in [(false, true), (true, false), (true, true)] {
        let dir = TempDir::new();
        let root = dir.0.join("Book");
        repo(&root);
        let desk = dir.0.join("Desk");
        fs::create_dir(&desk).unwrap();
        let manager = manager_with_groups(&dir.0);
        let lever = start_with_manager(&dir.0, &manager.socket, vec![codex_instance("desk", "Desk", &desk)]);
        let mut person = handshake(&lever.person);
        let mut drawer = handshake(&lever.surface);
        let project = open(&mut person, &root);
        let parent = if direct {
            let copy = prepared(&mut person, &project);
            send_in_mode(&mut person, copy_path(&copy), "unrestricted", "Inspect the book")
        } else {
            launch_in_copy(&mut person, &project).0
        };
        if working {
            assert_eq!(follow(&mut person, &parent, "wait")["turn"], 2);
            wait_for_text(&mut person, &parent);
        }
        let tell = json!({"name":"send_thread","arguments":{"thread_id":parent,"message":"Wait for the dates."}});
        fs::write(dir.0.join("tool-calls"), json!([tell]).to_string()).unwrap();
        fs::write(dir.0.join("bridge-apart"), "").unwrap();
        let saved = resume(&mut person, &parent);
        let mut question = ask(&project, &saved, 1, "Use the review tools");
        if direct {
            question["source"]["project"] = Value::Null;
        }
        let side = beside(&mut drawer, question);
        wait_until("the bridge to start", || dir.0.join("bridge-up").exists());
        real_client::place_in_group(&thread_groups(&dir.0), &side);
        set_limits(&mut person, &json!([]), &json!([{"folder":root,"allowed":["desk"]}]));
        fs::write(dir.0.join("placed"), "").unwrap();
        let replies = &tool_results(&mut drawer, &side, 1)["replies"];
        assert!(replies[0]["error"].is_string(), "{replies}");
        let saved = resume(&mut person, &parent);
        if !working {
            assert_eq!(saved["turns"].as_array().unwrap().len(), 1);
            continue;
        }
        assert_eq!(saved["turns"][1]["state"], "working");
        assert!(saved["turns"][1]["steers"].as_array().is_none_or(Vec::is_empty));
        stop(&mut person, &parent);
    }
}

#[test]
fn a_queued_message_to_the_parent_in_a_managed_copy_keeps_its_destination_through_promotion() {
    let mut delivered = Vec::new();
    for change in ["unchanged", "limits", "branch", "promote", "archive"] {
        let dir = TempDir::new();
        let root = dir.0.join("Book");
        repo(&root);
        let desk = dir.0.join("Desk");
        fs::create_dir(&desk).unwrap();
        let manager = manager_with_groups(&dir.0);
        let lever = start_with_manager(&dir.0, &manager.socket, vec![codex_instance("desk", "Desk", &desk)]);
        let mut person = handshake(&lever.person);
        let mut drawer = handshake(&lever.surface);
        let project = open(&mut person, &root);
        let (parent, path) = launch_in_copy(&mut person, &project);
        fs::write(dir.0.join("record-parent"), "").unwrap();
        assert_eq!(follow(&mut person, &parent, "until released")["turn"], 2);
        wait_until("the parent prompt", || !prompts(&dir.0).is_empty());
        let tell = json!({"name":"send_thread","arguments":{
            "thread_id":parent,"message":"Check the dates.","delivery":"queue"
        }});
        fs::write(dir.0.join("tool-calls"), json!([tell]).to_string()).unwrap();
        fs::write(dir.0.join("bridge-apart"), "").unwrap();
        let side = beside(
            &mut drawer,
            ask(&project, &resume(&mut person, &parent), 1, "Use the review tools"),
        );
        wait_until("the bridge to start", || dir.0.join("bridge-up").exists());
        real_client::place_in_group(&thread_groups(&dir.0), &side);
        fs::write(dir.0.join("placed"), "").unwrap();
        let replies = &tool_results(&mut drawer, &side, 1)["replies"];
        assert_eq!(replies[0]["delivered"], "queued", "{change}: {replies}");
        match change {
            "limits" => set_limits(&mut person, &json!([]), &json!([{"folder":root,"allowed":["desk"]}])),
            "branch" => {
                git(&path, &["switch", "-c", "other"]);
            }
            "promote" => {
                let reply = call(&mut drawer, json!({"op":"promote-side","thread":side,"parent":parent}));
                assert_eq!(reply["reply"], "ok", "{reply}");
            }
            "archive" => {
                let reply = call(&mut drawer, json!({"op":"archive","thread":side,"archived":true}));
                assert_eq!(reply["reply"], "archived", "{reply}");
            }
            _ => {}
        }
        fs::write(dir.0.join(format!("release-{parent}")), "").unwrap();
        let delivery = read_until(&mut person, |frame| {
            frame["event"] == "queued" && frame["thread"] == parent && frame["state"] != "queued"
        });
        if delivery["state"] == "dropped" {
            assert_eq!(turn_count(&mut person, &parent), 2);
        } else {
            assert_eq!(delivery["state"], "sent", "{change}: {delivery}");
            assert_eq!(turn_done(&mut person, &parent, 3)["state"], "done");
            let message = format!(
                "Message from [Side](crowbar-thread://{side}), opened alongside this thread:\n\nCheck the dates."
            );
            assert_eq!(resume(&mut person, &parent)["turns"][2]["message"], message);
            delivered.push(change);
        }
    }
    assert_eq!(delivered, ["unchanged", "promote", "archive"]);
}

#[test]
fn deferred_private_input_checks_the_copy_and_applies_source_limits_to_side() {
    use std::os::unix::fs::DirBuilderExt;

    let mut deliveries = Vec::new();
    for change in ["none", "branch", "limits", "direct", "direct idle", "direct branch"] {
        let dir = TempDir::new();
        let runtime = TempDir(Path::new("/dev/shm").join(dir.0.file_name().unwrap()));
        fs::DirBuilder::new().mode(0o700).create(&runtime.0).unwrap();
        let root = dir.0.join("Book");
        repo(&root);
        let desk = dir.0.join("Desk");
        fs::create_dir(&desk).unwrap();
        let manager = manager_with_groups(&dir.0);
        let lever = start_with_manager_env(
            &dir.0,
            &manager.socket,
            vec![codex_instance("desk", "Desk", &desk)],
            &[("XDG_RUNTIME_DIR", runtime.0.to_str().unwrap())],
        );
        let mut peer = handshake(&lever.person);
        let mut drawer = handshake(&lever.surface);
        let project = open(&mut peer, &root);
        let (recipient, path) = if change.starts_with("direct") {
            let copy = prepared(&mut peer, &project);
            let path = copy_path(&copy);
            (
                send_in_mode(&mut peer, path, "unrestricted", "Inspect the copy"),
                path.to_owned(),
            )
        } else {
            let receipt = call(
                &mut peer,
                request(json!({"project":project,"instance":"fixture","mode":"unrestricted",
                "workspace":{"type":"copy","branch":"edition"},"message":"Inspect the copy"})),
            );
            let parent = receipt["thread_id"].as_str().unwrap();
            let path = PathBuf::from(receipt["copy_path"].as_str().unwrap());
            finished(&mut peer, parent);
            let side = beside(
                &mut drawer,
                ask(&project, &resume(&mut peer, parent), 1, "Look at the dates"),
            );
            (side, path)
        };
        resume(&mut drawer, &recipient);
        assert_eq!(finished(&mut peer, &recipient)["mode"], "unrestricted");
        fs::write(dir.0.join("bridge-apart"), "").unwrap();
        assert_eq!(follow(&mut drawer, &recipient, "Wait for an example field")["turn"], 2);
        wait_until("the bridge to start", || dir.0.join("bridge-up").exists());
        assert_eq!(
            fs::read_to_string(dir.0.join("access")).unwrap(),
            "dangerFullAccess/never"
        );
        real_client::place_in_group(&thread_groups(&dir.0), &recipient);
        fs::write(dir.0.join("placed"), "").unwrap();
        let waiting = read_until(&mut drawer, |event| {
            event["thread"] == recipient && matches!(event["event"].as_str(), Some("text" | "done" | "failed"))
        });
        assert_eq!(waiting["text"], "waiting", "{waiting}");
        let card = &resume(&mut peer, &recipient)["turns"][1]["requests"][0];
        assert_eq!(card["state"], "waiting");
        if change == "direct idle" {
            steer(&mut peer, &recipient, "Finish");
            assert_eq!(turn_done(&mut peer, &recipient, 2)["state"], "done");
        }
        match change {
            "branch" | "direct branch" => {
                git(&path, &["switch", "-c", "other"]);
            }
            "limits" | "direct" | "direct idle" => {
                set_limits(&mut peer, &json!([]), &json!([{"folder":root,"allowed":["desk"]}]));
            }
            _ => {}
        }
        let accepted = call(
            &mut peer,
            json!({"op":"answer-secret","thread":recipient,"request":card["request"],
            "values":{"secret":"example-field"}}),
        );
        assert_eq!(accepted["reply"], "ok", "{accepted}");
        let answer = |peer: &mut UnixStream| resume(peer, &recipient)["turns"][1]["requests"][0]["answer"].clone();
        wait_until("a final receipt for the example", || {
            matches!(
                answer(&mut peer).as_str(),
                Some("undelivered" | "provided" | "access_changed")
            )
        });
        let receipt = answer(&mut peer);
        if receipt == "undelivered" {
            let folder = runtime.0.join("crowbar-lever/secrets").join(&recipient);
            assert!(fs::read_dir(folder).unwrap().next().is_none());
        }
        assert!(!resume(&mut peer, &recipient).to_string().contains("example-field"));
        deliveries.push((change, dir.0.join("received-example-field").exists(), receipt));
        if change == "direct idle" {
            assert_eq!(turn_done(&mut peer, &recipient, 3)["state"], "done");
        } else {
            assert_eq!(turn_count(&mut peer, &recipient), 2);
            stop(&mut peer, &recipient);
        }
    }
    assert_eq!(
        deliveries,
        [
            ("none", true, json!("provided")),
            ("branch", false, json!("undelivered")),
            ("limits", false, json!("undelivered")),
            ("direct", true, json!("provided")),
            ("direct idle", false, json!("provided")),
            ("direct branch", false, json!("undelivered")),
        ]
    );
}

#[test]
fn a_side_in_a_managed_copy_can_tell_the_parent_once_only_while_the_copy_matches() {
    for changed in [false, true] {
        let dir = TempDir::new();
        let root = dir.0.join("Book");
        repo(&root);
        let manager = manager_with_groups(&dir.0);
        let lever = start_with_manager(&dir.0, &manager.socket, Vec::new());
        let mut person = handshake(&lever.person);
        let mut drawer = handshake(&lever.surface);
        let project = open(&mut person, &root);
        let (parent, path) = launch_in_copy(&mut person, &project);
        let tell = json!({"name":"send_thread","arguments":{"thread_id":parent,"message":"Wait for the dates."}});
        fs::write(dir.0.join("tool-calls"), json!([tell, tell]).to_string()).unwrap();
        fs::write(dir.0.join("bridge-apart"), "").unwrap();
        let side = beside(
            &mut drawer,
            ask(&project, &resume(&mut person, &parent), 1, "Use the review tools"),
        );
        wait_until("the bridge to start", || dir.0.join("bridge-up").exists());
        real_client::place_in_group(&thread_groups(&dir.0), &side);
        if changed {
            git(&path, &["switch", "-c", "other"]);
        }
        fs::write(dir.0.join("placed"), "").unwrap();
        let replies = &tool_results(&mut drawer, &side, 1)["replies"];
        if changed {
            assert!(
                replies[0]["error"].is_string() && replies[1]["error"].is_string(),
                "{replies}"
            );
            assert_eq!(turn_count(&mut person, &parent), 1);
        } else {
            assert_eq!(replies[0]["delivered"], "started", "{replies}");
            assert_eq!(replies[1]["delivered"], "already", "{replies}");
            assert_eq!(turn_done(&mut person, &parent, 2)["state"], "done");
            assert_eq!(turn_count(&mut person, &parent), 2);
        }
    }
}

#[test]
fn a_side_in_a_managed_copy_checks_both_folders_before_using_a_draft_or_steering() {
    let dir = TempDir::new();
    let shelf = dir.0.join("Shelf");
    let root = shelf.join("Book");
    let desk = dir.0.join("Desk");
    fs::create_dir(&desk).unwrap();
    let (lever, mut peer, project, parent, path) =
        launch_copy_parent(&dir.0, vec![codex_instance("desk", "Desk", &desk)], &shelf, &root);
    let mut drawer = handshake(&lever.surface);
    let saved = resume(&mut peer, &parent);
    let question = ask(&project, &saved, 1, "wait");
    let mut rules = json!([]);
    for folder in [&shelf, &root, &path] {
        let denied = json!([{"folder":folder,"allowed":["desk"]}]);
        set_limits(&mut peer, &rules, &denied);
        rules = denied;
        let refusal = call(&mut drawer, question.clone());
        assert_eq!(refusal["code"], "refused", "{refusal}");
        assert_eq!(refusal["request"], question["draft_key"]);
        assert_eq!(list(&mut drawer).len(), 1);
    }
    let allowed = json!([{"folder":shelf,"allowed":["fixture","desk"]},{"folder":path,"allowed":["fixture"]}]);
    set_limits(&mut peer, &rules, &allowed);
    git(&path, &["switch", "-c", "other"]);
    let refused = call(&mut drawer, question.clone());
    assert_eq!(refused["code"], "project-error", "{refused}");
    assert_eq!(list(&mut drawer).len(), 1);
    git(&path, &["switch", "edition"]);
    let side = beside(&mut drawer, question);
    wait_for_text(&mut drawer, &side);
    let child = resume(&mut peer, &side);
    assert_eq!(child["side"]["context"], "handoff");
    assert_eq!(child["mode"], saved["mode"]);
    assert_eq!(child["copy_branch"], "edition");
    let denied = json!([{"folder":shelf,"allowed":["desk"]},{"folder":path,"allowed":["fixture"]}]);
    set_limits(&mut peer, &allowed, &denied);
    let wrong_harness = follow(&mut peer, &side, "Withhold this");
    assert_eq!(wrong_harness["code"], "refused", "{wrong_harness}");
    set_limits(&mut peer, &denied, &allowed);
    git(&path, &["switch", "other"]);
    let wrong_copy = follow(&mut peer, &side, "Withhold this too");
    assert_eq!(wrong_copy["code"], "project-error", "{wrong_copy}");
    git(&path, &["switch", "edition"]);
    steer(&mut peer, &side, "Go ahead");
    assert_eq!(turn_done(&mut peer, &side, 1)["state"], "done");
    set_limits(&mut peer, &allowed, &denied);
    let no_follow = follow(&mut peer, &side, "Withhold next turn");
    assert_eq!(no_follow["code"], "refused", "{no_follow}");
    assert_eq!(turn_count(&mut peer, &side), 1);
    set_limits(&mut peer, &denied, &allowed);
    assert_eq!(follow(&mut peer, &side, "Continue")["turn"], 2);
    assert_eq!(turn_done(&mut peer, &side, 2)["state"], "done");
    assert_eq!(turn_count(&mut peer, &parent), 1);
}

#[test]
fn a_side_in_a_managed_copy_withholds_the_first_prompt_if_access_or_identity_changes_while_opening() {
    for change in ["source limits", "copy branch", "source folder", "copy folder"] {
        let dir = TempDir::new();
        let shelf = dir.0.join("Shelf");
        let root = shelf.join("Book");
        let desk = dir.0.join("Desk");
        fs::create_dir(&desk).unwrap();
        let (lever, mut peer, project, parent, path) =
            launch_copy_parent(&dir.0, vec![codex_instance("desk", "Desk", &desk)], &shelf, &root);
        let mut drawer = handshake(&lever.surface);
        let question = ask(&project, &resume(&mut peer, &parent), 1, "Withhold this");
        fs::remove_file(dir.0.join("opened")).unwrap();
        fs::write(dir.0.join("record-parent"), "").unwrap();
        let hold = dir.0.join("hold-open");
        fs::write(&hold, "").unwrap();
        let side = beside(&mut drawer, question);
        wait_until("the Side session to open", || dir.0.join("opened").exists());
        match change {
            "source limits" => set_limits(&mut peer, &json!([]), &json!([{"folder":root,"allowed":["desk"]}])),
            "copy branch" => {
                git(&path, &["switch", "-c", "other"]);
            }
            _ => {
                let original = if change == "source folder" { &root } else { &path };
                fs::rename(original, dir.0.join("saved")).unwrap();
                fs::create_dir(original).unwrap();
            }
        }
        fs::remove_file(hold).unwrap();
        let turn = turn_done(&mut peer, &side, 1);
        assert_eq!(turn["state"], "failed", "{change}: {turn}");
        assert!(!dir.0.join("parent-prompts").exists(), "{change}");
        assert_eq!(turn_count(&mut peer, &parent), 1);
    }
}

#[test]
fn queued_side_messages_in_a_managed_copy_check_the_original_limits_at_dispatch() {
    let dir = TempDir::new();
    let shelf = dir.0.join("Shelf");
    let root = shelf.join("Book");
    let desk = dir.0.join("Desk");
    fs::create_dir(&desk).unwrap();
    let (lever, mut peer, project, parent, _) =
        launch_copy_parent(&dir.0, vec![codex_instance("desk", "Desk", &desk)], &shelf, &root);
    let mut drawer = handshake(&lever.surface);
    fs::write(dir.0.join("record-parent"), "").unwrap();
    let side = beside(
        &mut drawer,
        ask(&project, &resume(&mut peer, &parent), 1, "until released"),
    );
    wait_until("the Side prompt", || !prompts(&dir.0).is_empty());
    assert!(prompts(&dir.0)[0][0].contains("You share the parent’s managed copy."));
    let queue = |peer: &mut UnixStream, text: &str| {
        let saved = follow(peer, &side, text);
        assert_eq!(saved["reply"], "queued", "{saved}");
        if saved["state"] != "queued" {
            let settled = read_until(peer, |event| {
                event["queued"] == saved["queued"]
                    && !matches!(event["state"].as_str(), Some("steering" | "confirming"))
            });
            assert_eq!(settled["state"], "queued", "{settled}");
        }
    };
    queue(&mut peer, "Do not send");
    let denied = json!([{"folder":root,"allowed":["desk"]}]);
    set_limits(&mut peer, &json!([]), &denied);
    let release = dir.0.join(format!("release-{side}"));
    fs::write(&release, "").unwrap();
    assert_eq!(turn_done(&mut peer, &side, 1)["state"], "done");
    assert_eq!(turn_done(&mut peer, &side, 2)["state"], "failed");
    assert_eq!(prompts(&dir.0).len(), 1);
    set_limits(&mut peer, &denied, &json!([]));
    assert_eq!(follow(&mut peer, &side, "until released again")["turn"], 3);
    wait_until("the next Side prompt", || prompts(&dir.0).len() == 2);
    queue(&mut peer, "Continue");
    fs::write(release, "").unwrap();
    assert_eq!(turn_done(&mut peer, &side, 4)["state"], "done");
    assert_eq!(prompts(&dir.0)[2], ["Continue"]);
}

#[test]
fn tightening_access_stops_wider_side_work_in_a_managed_copy_and_promotion_keeps_the_limit() {
    let dir = TempDir::new();
    let shelf = dir.0.join("Shelf");
    let root = shelf.join("Book");
    let (lever, mut peer, project, parent, path) = launch_copy_parent(&dir.0, Vec::new(), &shelf, &root);
    let mut drawer = handshake(&lever.surface);
    let side = beside(&mut drawer, ask(&project, &resume(&mut peer, &parent), 1, "wait"));
    wait_for_text(&mut drawer, &side);
    assert_eq!(follow(&mut peer, &parent, "tighten")["turn"], 2);
    assert_eq!(turn_done(&mut peer, &parent, 2)["state"], "done");
    assert_eq!(turn_done(&mut peer, &side, 1)["state"], "stopped");
    let wider = call(&mut peer, json!({"op":"set-mode","thread":side,"mode":"unrestricted"}));
    assert_eq!(wider["code"], "invalid-mode", "{wider}");
    let promote = call(&mut peer, json!({"op":"promote-side","thread":side,"parent":parent}));
    assert_eq!(promote["reply"], "ok", "{promote}");
    let own = resume(&mut drawer, &side);
    assert_eq!(own["mode"], "read-only");
    assert_eq!(own["cwd"], json!(path));
    assert_eq!(follow(&mut peer, &side, "Continue")["turn"], 2);
    assert_eq!(turn_done(&mut peer, &side, 2)["state"], "done");
    assert_eq!(fs::read_to_string(dir.0.join("access")).unwrap(), "readOnly/on-request");
}
