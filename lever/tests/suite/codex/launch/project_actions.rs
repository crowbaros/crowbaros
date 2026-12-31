use super::*;
use crate::claude_code::project_actions::simulated_action_group;

#[test]
fn only_the_verified_main_session_can_change_or_run_actions_in_the_callers_project() {
    let dir = TempDir::new();
    let book = dir.0.join("Book");
    let other = dir.0.join("Other");
    fs::create_dir(&book).unwrap();
    fs::create_dir(&other).unwrap();
    let (_lever, mut peer, parent) = delegate_parent_in(&dir.0, Vec::new(), &book);
    let project = open(&mut peer, &book);
    let private = open(&mut peer, &other);
    wait_for_project(&mut peer, &parent, &project);
    let change = json!({"project":project,"scripts":[{"id":"print","name":"Print","command":"printf page > result"}]});
    let run = json!({"project":project,"script_id":"print"});
    let n = send_calls(
        &dir.0,
        &mut peer,
        &parent,
        json!([
            {"name":"update_project","arguments":change,"caller":"absent"},
            {"name":"update_project","arguments":change,"caller":"worker"},
            {"name":"update_project","arguments":change},
            {"name":"run_project_script","arguments":run,"caller":"absent"},
            {"name":"run_project_script","arguments":run,"caller":"worker"},
            {"name":"list_projects","arguments":{}},
            {"name":"update_project","arguments":{"project":private,"pinned":true}},
            {"name":"update_project","arguments":{"project":"p-unknown","pinned":true}},
            {"name":"list_projects","arguments":{"search":"Other"}}
        ]),
    );
    let result = tool_results(&mut peer, &parent, n);
    for tool in ["list_projects", "update_project", "run_project_script"] {
        assert!(result["tools"].as_array().unwrap().contains(&json!(tool)), "{result}");
    }
    let replies = &result["replies"];
    for index in [0, 1, 3, 4, 6, 7] {
        assert!(replies[index]["error"].is_string(), "{replies}");
    }
    assert_eq!(replies[2]["project"], project, "{result}");
    let rows = replies[5]["projects"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["id"], project);
    assert_eq!(rows[0]["scripts"][0]["command"], change["scripts"][0]["command"]);
    assert_eq!(rows[0]["scripts"][0]["run_on_copy_create"], false);
    assert_eq!(rows[0]["revision"], replies[2]["revision"]);
    assert!(rows[0].get("trusted_setup").is_none());
    assert_eq!(replies[6], replies[7]);
    assert_eq!(replies[8], json!({"projects":[]}));
    assert!(!result.to_string().contains(&private));
    assert!(!book.join("result").exists());
}

#[test]
fn plan_and_read_only_sessions_can_look_up_actions_and_workspace_limits_survive_a_run_request() {
    for (mode, text) in [
        ("read-only", "Read the book"),
        ("unrestricted", "/plan on"),
        ("workspace-write", "Edit the book"),
    ] {
        let dir = TempDir::new();
        let book = dir.0.join("Book");
        fs::create_dir(&book).unwrap();
        let lever = start(&dir.0);
        let mut peer = handshake(&lever.person);
        let project = open(&mut peer, &book);
        let saved = call(
            &mut peer,
            json!({"op":"update-project","project":project,"scripts":[{"id":"print","name":"Print","command":"printf page > result"}]}),
        );
        assert_eq!(saved["reply"], "project-updated", "{saved}");
        let parent = send_in_mode(&mut peer, &book, mode, text);
        wait_for_project(&mut peer, &parent, &project);
        let mut calls = vec![
            json!({"name":"list_projects","arguments":{}}),
            json!({"name":"run_project_script","arguments":{"project":project,"script_id":"print"}}),
        ];
        let reason = if mode == "workspace-write" {
            "restrictions"
        } else {
            calls.push(json!({"name":"update_project","arguments":{"project":project,"pinned":true}}));
            "read-only"
        };
        let n = send_calls(&dir.0, &mut peer, &parent, Value::Array(calls));
        let result = tool_results(&mut peer, &parent, n);
        let replies = result["replies"].as_array().unwrap();
        assert_eq!(replies[0]["projects"][0]["id"], project, "{mode} {result}");
        for reply in &replies[1..] {
            assert!(
                reply["error"].as_str().is_some_and(|s| s.contains(reason)),
                "{mode} {result}"
            );
        }
        assert_eq!(
            call(&mut peer, json!({"op":"list-projects"}))["projects"][0]["revision"],
            saved["revision"]
        );
        assert!(!book.join("result").exists());
    }
}

#[test]
fn project_tools_require_the_callers_checked_subfolder_even_when_the_project_is_new() {
    for registered in [false, true] {
        let dir = TempDir::new();
        let book = dir.0.join("Book");
        let chapter = book.join("Chapter");
        let original = book.join("Original");
        fs::create_dir_all(&chapter).unwrap();
        fs::write(dir.0.join("full"), "").unwrap();
        let lever = start(&dir.0);
        let mut peer = handshake(&lever.person);
        let mut person = handshake(&lever.person);
        let project = registered.then(|| open(&mut person, &book));
        let parent = send_in_mode(&mut peer, &chapter, "unrestricted", "Read this chapter");
        if let Some(project) = &project {
            wait_for_project(&mut person, &parent, project);
        }
        let calls = json!([
            {"name":"list_projects","arguments":{}},
            {"name":"update_project","arguments":{"project":"Book","pinned":true}},
            {"name":"run_project_script","arguments":{"project":"Book","script_id":"print"}}
        ]);
        let hold = dir.0.join("hold-check");
        fs::write(&hold, "").unwrap();
        let turn = send_calls(&dir.0, &mut peer, &parent, calls);
        wait_until("the caller's access check", || dir.0.join("checking-parent").exists());
        fs::rename(&chapter, &original).unwrap();
        fs::create_dir(&chapter).unwrap();
        let project = project.unwrap_or_else(|| open(&mut person, &book));
        wait_for_project(&mut person, &parent, &project);
        let saved = call(
            &mut person,
            json!({"op":"update-project","project":project,"scripts":[{"id":"print","name":"Print","command":"printf page > result"}]}),
        );
        assert_eq!(saved["reply"], "project-updated", "{saved}");
        fs::remove_file(hold).unwrap();
        let result = tool_results(&mut peer, &parent, turn);
        let replies = result["replies"].as_array().unwrap();
        assert_eq!(replies.len(), 3);
        for reply in replies {
            assert!(reply["error"].is_string(), "registered={registered} {reply}");
        }
        let page = call(&mut person, json!({"op":"list-projects"}));
        assert_eq!(page["projects"][0]["revision"], saved["revision"]);
        assert!(!book.join("result").exists());
        fs::remove_dir(&chapter).unwrap();
        fs::rename(&original, &chapter).unwrap();
        let turn = send_calls(
            &dir.0,
            &mut peer,
            &parent,
            json!([{"name":"list_projects","arguments":{}}]),
        );
        let result = tool_results(&mut peer, &parent, turn);
        assert_eq!(result["replies"][0]["projects"][0]["id"], project, "{result}");
    }
}

#[test]
fn full_access_runs_saved_actions_and_copy_setup_with_and_without_automatic_review() {
    for (mode, flags) in [
        ("unrestricted", &[] as &[&str]),
        ("unrestricted+automatic", &["reviews-itself"]),
    ] {
        let dir = TempDir::new();
        for flag in flags {
            fs::write(dir.0.join(flag), "").unwrap();
        }
        let groups = thread_groups(&dir.0);
        fs::create_dir(&groups).unwrap();
        fs::write(groups.join("cgroup.procs"), "").unwrap();
        let book = dir.0.join("Book");
        fs::create_dir(&book).unwrap();
        let fulcrum = manager_with_allowances(&dir.0);
        let lever = start_with_manager(&dir.0, &fulcrum.socket, Vec::new());
        let mut peer = handshake(&lever.person);
        let project = open(&mut peer, &book);
        let print = json!({"id":"print","name":"Print","command":"printf page > result","run_on_copy_create":true});
        let saved = call(
            &mut peer,
            json!({"op":"update-project","project":project,"scripts":[print]}),
        );
        assert_eq!(saved["reply"], "project-updated", "{saved}");
        let idle = json!({"project":project,"instance":"fixture","mode":mode,"request_id":"parent"});
        let idle = call(&mut peer, request(idle));
        assert_eq!(idle["reply"], "thread-launched", "{idle}");
        let parent = idle["thread_id"].as_str().unwrap().to_owned();
        simulated_action_group(&groups, &project, &parent);
        let run = json!({"name":"run_project_script","arguments":{"project":project,"script_id":"print"}});
        let n = send_calls(&dir.0, &mut peer, &parent, json!([run]));
        let ran = tool_results(&mut peer, &parent, n)["replies"][0].clone();
        assert_eq!(resume(&mut peer, &parent)["mode"], mode);
        assert_eq!(ran["status"], "succeeded", "{mode} {ran}");
        assert_eq!(fs::read_to_string(book.join("result")).unwrap(), "page");

        let copy = json!({"project":project,"workspace":{"type":"copy"},"mode":mode});
        let n = send_calls(&dir.0, &mut peer, &parent, json!([launch(copy)]));
        let card = copies::approval(&mut peer, "Start an independent thread?", &["printf page > result"]);
        let mut person = handshake(&lever.person);
        assert_eq!(copies::answer(&mut person, &parent, &card, "no")["reply"], "ok");
        assert!(tool_results(&mut peer, &parent, n)["replies"][0]["error"].is_string());
    }
}
