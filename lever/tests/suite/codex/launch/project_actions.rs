use super::*;

#[test]
fn only_the_verified_main_session_can_change_or_run_actions_in_the_callers_project() {
    let dir = TempDir::new();
    let book = dir.0.join("Book");
    let other = dir.0.join("Other");
    fs::create_dir(&book).unwrap();
    fs::create_dir(&other).unwrap();
    let (_lever, mut peer, parent) = review_parent_in(&dir.0, Vec::new(), &book);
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
