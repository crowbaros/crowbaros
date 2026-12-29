use super::*;
use crowbar_protocol::lever::DirectoryIdentity;

fn appendix(project: &mut Project, dir: &Path) -> (Value, PathBuf) {
    let folder = dir.join("Appendix");
    fs::create_dir(&folder).unwrap();
    let saved = call(&mut project.peer, json!({"op":"open-project","path":folder}));
    assert_eq!(saved["reply"], "project-saved", "{saved}");
    (saved["project"].clone(), folder)
}

#[test]
fn goal_handoff_boundary_an_ordinary_thread_keeps_unrelated_history_and_can_still_request_a_review() {
    let dir = TempDir::new();
    let other = TempDir::new();
    let mut project = Project::new(&dir.0, receiver(&other.0));
    let atlas = Atlas::keep(&mut project, false);
    let reader = ordinary_thread(&mut project.peer, &project.project, &project.folder);
    atlas.change(&mut project, Change::Forget);
    let turn = send_calls(
        &dir.0,
        &mut project.peer,
        &reader,
        json!([read(json!({"turn":1})), give("review", &["Private review"])]),
    );
    let result = tool_results(&mut project.peer, &reader, turn);
    let opening = &result["replies"][0]["turns"][0];
    assert_eq!(opening["message"], ORDINARY);
    assert_eq!(opening["answer"], "answered");
    let task = &result["replies"][1]["tasks"][0];
    assert!(task["child"].is_string(), "{result}");
    let results = report(&mut project.peer, &reader, turn);
    assert_eq!(results[0]["id"], task["task"]);
    assert_eq!(results[0]["answer"], "Independent answer");
    atlas.private(&fs::read_to_string(dir.0.join("reviews")).unwrap());
    assert_eq!(resume(&mut project.peer, &reader)["turns"][1]["answer"], ENTRY);
}

#[test]
fn goal_handoff_boundary_choosing_a_thread_shares_its_history_but_not_another_projects_notes() {
    let dir = TempDir::new();
    let other = TempDir::new();
    let mut project = Project::new(&dir.0, receiver(&other.0));
    let (outside, folder) = appendix(&mut project, &dir.0);
    let kept = call(
        &mut project.peer,
        json!({"op":"keep-note","project":outside,"draft":{"kind":"fact","text":ENTRY}}),
    );
    assert_eq!(kept["reply"], "note-kept", "{kept}");
    let target = ordinary_thread(&mut project.peer, &outside, &folder);
    move_parent(&mut project, &dir.0, &other.0);
    let opening = read(json!({"thread_id":target,"turn":1}));
    let turn = send_calls(
        &other.0,
        &mut project.peer,
        &project.parent,
        json!([
            opening,
            {"name":"request_thread","arguments":{"reason":"Review the draft","search":"draft"}},
            opening,
            activity(&target, 2),
            detail(&target, 2)
        ]),
    );
    let event = read_until(&mut project.peer, |v| {
        (v["event"] == "request" && v["state"] == "waiting") || matches!(v["event"].as_str(), Some("failed" | "done"))
    });
    assert_eq!(event["kind"], "request_thread", "{event}");
    let allowed = call(
        &mut handshake(&project.lever.person),
        json!({"op":"answer","thread":project.parent,"request":event["request"],
               "answer":"once","responses":{"thread":target}}),
    );
    assert_eq!(allowed["reply"], "ok", "{allowed}");
    let result = tool_results(&mut project.peer, &project.parent, turn);
    let replies = &result["replies"];
    assert!(replies[0]["error"].is_string(), "{result}");
    assert_eq!(replies[1]["thread_id"], target, "{result}");
    assert_eq!(replies[2]["turns"][0]["message"], ORDINARY);
    assert_eq!(replies[2]["turns"][0]["answer"], "answered");
    assert_eq!(replies[3]["turns"][0]["message"], QUESTION);
    assert_eq!(replies[4]["turns"][0]["turn"], 2);
    let next = send_calls(&other.0, &mut project.peer, &project.parent, json!([opening]));
    let denied = tool_results(&mut project.peer, &project.parent, next);
    assert!(denied["replies"][0]["error"].is_string(), "{denied}");
    assert_eq!(resume(&mut project.peer, &target)["turns"][1]["answer"], ENTRY);
    assert!(!result.to_string().contains(PART), "{result}");
}

#[test]
fn goal_handoff_boundary_the_original_reader_must_still_have_access_when_a_plan_reopens() {
    let dir = TempDir::new();
    let other = TempDir::new();
    let mut project = Project::new(&dir.0, receiver(&other.0));
    let atlas = Atlas::keep(&mut project, false);
    let reader = ordinary_thread(&mut project.peer, &project.project, &project.folder);
    let (outside, folder) = appendix(&mut project, &dir.0);
    move_parent(&mut project, &dir.0, &other.0);
    let turn = send_calls(
        &other.0,
        &mut project.peer,
        &project.parent,
        json!([
            activity(&reader, 2),
            {"name":"set_wait","arguments":{"on":"time","in_minutes":60,"note":ENTRY}}
        ]),
    );
    let result = tool_results(&mut project.peer, &project.parent, turn);
    assert_eq!(result["replies"][0]["turns"][0]["answer"], ENTRY, "{result}");
    let wait = &result["replies"][1];
    assert_eq!(wait["note"], ENTRY, "{wait}");
    let place = |project: &Value, folder: &Path| json!({"project":project,"cwd":folder,"folder_identity":DirectoryIdentity::at(folder).unwrap()});
    let moved = call(
        &mut handshake(&project.lever.surface),
        json!({"op":"move-to-project","thread":reader,"turns":2,
               "from":place(&project.project, &project.folder),"to":place(&outside, &folder)}),
    );
    assert_eq!(moved["reply"], "project-saved", "{moved}");
    assert_eq!(moved["project"], outside);
    waits::restart(&mut project, &dir.0, &other.0, 0);
    assert_eq!(resume(&mut project.peer, &reader)["turns"][1]["answer"], ENTRY);
    let listed = call(&mut project.peer, json!({"op":"waits"}));
    let saved = &listed["waits"][0];
    assert_eq!(saved["wait"], wait["wait"]);
    assert_eq!(saved["held"], "goal-note", "{saved}");
    assert!(saved["note"].is_null());
    atlas.private(&listed.to_string());
}

#[test]
fn goal_handoff_boundary_a_side_can_read_current_notes_and_its_parent_without_sharing_the_side() {
    let dir = TempDir::new();
    let other = TempDir::new();
    let mut project = Project::new(&dir.0, receiver(&other.0));
    let atlas = Atlas::keep(&mut project, true);
    let quote = quoted_turn(&mut project);
    let before = resume(&mut project.peer, &project.parent);
    let mut surface = handshake(&project.lever.surface);
    let page = read(json!({"thread_id":project.parent,"turn":quote}));
    fs::write(
        dir.0.join("tool-calls"),
        json!([page,{"name":"find_notes","arguments":{"search":"atlas"}}]).to_string(),
    )
    .unwrap();
    let asked = call(
        &mut surface,
        json!({
            "op":"ask-side","draft_key":format!("{:032x}",42),"text":"Use the review tools",
            "source":{"thread":project.parent,"instance":"fixture","project":project.project,"cwd":project.folder,
                      "model":before["model"].as_str().unwrap_or(""),"effort":before["effort"].as_str().unwrap_or("")}
        }),
    );
    assert_eq!(asked["reply"], "sent", "{asked}");
    let side = asked["thread"].as_str().unwrap();
    let current = tool_results(&mut surface, side, 1);
    let opening = &current["replies"][0]["turns"][0];
    assert_eq!(opening["message"], QUESTION, "{current}");
    assert_eq!(opening["answer"], ENTRY);
    assert_eq!(current["replies"][1]["notes"][0]["text"], ENTRY);
    let probe = send_calls(
        &dir.0,
        &mut project.peer,
        &project.parent,
        json!([
            read(json!({"thread_id":side})),{"name":"list_threads","arguments":{}}
        ]),
    );
    let parent = tool_results(&mut project.peer, &project.parent, probe);
    assert!(parent["replies"][0]["error"].is_string(), "{parent}");
    assert!(parent["replies"][1]["threads"].is_array(), "{parent}");
    assert!(!parent["replies"][1].to_string().contains(side));
    atlas.change(&mut project, Change::Forget);
    let again = send_calls(&dir.0, &mut surface, side, json!([page, read(json!({"turn":1}))]));
    let hidden = tool_results(&mut surface, side, again);
    assert_eq!(hidden["replies"][0]["turns"][0]["message"], QUESTION, "{hidden}");
    assert_eq!(hidden["replies"][1]["turns"][0]["message"], "Use the review tools");
    assert!(!hidden.to_string().contains(PART));
    assert_eq!(
        resume(&mut project.peer, &project.parent)["turns"][quote as usize - 1]["answer"],
        ENTRY
    );
}

#[test]
fn search_across_projects_never_reveals_a_match_in_an_answer_based_on_another_projects_notes() {
    let dir = TempDir::new();
    let other = TempDir::new();
    let mut project = Project::new(&dir.0, receiver(&other.0));
    let (outside, folder) = appendix(&mut project, &dir.0);
    let kept = call(
        &mut project.peer,
        json!({"op":"keep-note","project":outside,"draft":{"kind":"fact","text":ENTRY}}),
    );
    assert_eq!(kept["reply"], "note-kept", "{kept}");
    let target = ordinary_thread(&mut project.peer, &outside, &folder);
    move_parent(&mut project, &dir.0, &other.0);
    let find = |words: &str| json!({"name":"list_threads","arguments":{"search":words}});
    let turn = send_calls(
        &other.0,
        &mut project.peer,
        &project.parent,
        json!([
            find(PART),
            read(json!({"thread_id":target})),
            find(QUESTION),
            activity(&target, 2),
            detail(&target, 2)
        ]),
    );
    let result = tool_results(&mut project.peer, &project.parent, turn);
    let replies = &result["replies"];
    assert_eq!(replies[0]["threads"], json!([]), "{result}");
    assert_eq!(replies[0]["has_more"], false);
    assert!(replies[0].get("next_cursor").is_none());
    assert!(replies[1]["error"].is_string());
    assert_eq!(replies[2]["threads"][0]["thread_id"], target);
    assert_eq!(replies[3]["turns"][0]["message"], QUESTION);
    assert_eq!(replies[4]["turns"][0]["turn"], 2);
    assert!(!result.to_string().contains(PART), "{result}");
    assert_eq!(resume(&mut project.peer, &target)["turns"][1]["answer"], ENTRY);
}
