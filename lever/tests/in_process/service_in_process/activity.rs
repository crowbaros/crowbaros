use super::*;
use crowbar_protocol::lever::{ActivityReport, ActivityState, Reply, activity_summary};
use serde_json::Value;

pub(super) fn read(svc: &mut Service, log: &mut Log, peer: u64, query: Value) -> ActivityReport {
    let frame = json!({"op":"inspect-activity","request":peer,"query":query});
    let out = svc.handle_request(peer, peer % 2 == 1, false, &frame, log);
    let end = std::time::Instant::now() + LIMIT;
    let message = out.reply.unwrap_or_else(|| {
        loop {
            if let Some(reply) = svc.on_wake(log).replies.into_iter().find(|reply| reply.peer_id == peer) {
                break reply.message;
            }
            assert!(std::time::Instant::now() < end);
            std::thread::yield_now();
        }
    });
    let Reply::ActivityReport { request, report } = serde_json::from_value(message.clone()).unwrap() else {
        panic!("{message}");
    };
    assert_eq!(request, peer);
    report
}

#[test]
fn machine_activity_rebuilds_the_same_owners_for_a_new_peer_and_counts_work_once() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, db, child) = assigned_turn(&dir);
    let new = |svc: &mut Service, log: &mut Log, session: &str| {
        let thread = svc
            .handle_request(7, true, false, &json!({"op":"send","text":"Inspect"}), log)
            .reply
            .unwrap()["thread"]
            .as_str()
            .unwrap()
            .to_owned();
        drive_init_and_session(svc, &handle, log, &thread, session, "ask-first");
        thread
    };
    let other = new(&mut svc, &mut log, "s-other");
    let ungrouped = new(&mut svc, &mut log, "s-home");
    db.execute_batch(
        "INSERT INTO projects (id,name) VALUES ('p-book','Book'),('p-trip','Trip');
         UPDATE threads SET project_id='p-book',project_state='chosen';",
    )
    .unwrap();
    db.execute("UPDATE threads SET project_id='p-trip' WHERE id=?1", [&other])
        .unwrap();
    db.execute(
        "UPDATE threads SET project_id=NULL,project_state='pending' WHERE id=?1",
        [&ungrouped],
    )
    .unwrap();
    let request = ask_from_task_helper(&mut svc, &handle, &mut log, &child);
    for peer in [11, 12] {
        let ActivityReport::Machine { threads, .. } = read(&mut svc, &mut log, peer, json!({"action":"read"})) else {
            panic!();
        };
        assert_eq!(
            activity_summary(&threads),
            "2 working · 1 waiting · 1 finished · 1 request"
        );
        let row = |id: &str| threads.iter().find(|t| t.thread == id).unwrap();
        assert_eq!(row(&child).parent.as_deref(), Some("parent"));
        assert_eq!(row(&child).project.as_deref(), Some("p-book"));
        assert_eq!(row(&other).project.as_deref(), Some("p-trip"));
        assert_eq!(row(&ungrouped).project, None);
        assert_eq!(row(&child).helpers[0].title, "Check");
        assert_eq!(row(&child).requests[0].target.identity().1, request.as_str().unwrap());
        assert!(row(&child).processes.is_empty());
        assert_eq!(row("parent").state(), ActivityState::Finished);
        assert!(row("parent").can_stop());
        assert!(!serde_json::to_string(&threads).unwrap().contains("Run check"));
    }
    svc.shutdown(&mut log).unwrap();
}

fn preview(svc: &mut Service, log: &mut Log, thread: &str) -> (String, Vec<crowbar_protocol::lever::StopTarget>) {
    let result = read(svc, log, 10, json!({"action":"preview","thread":thread}));
    let ActivityReport::Preview { preview, targets } = result else {
        panic!("{result:?}")
    };
    (preview, targets)
}

#[test]
fn machine_activity_stop_follows_the_same_helper_after_a_title_arrives() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, _db, child) = assigned_turn(&dir);
    handle.push_event(task_helper(&child, "working"));
    svc.on_harness_readable(&mut log);
    let (before, scope) = preview(&mut svc, &mut log, &child);
    assert_eq!(scope[0].helpers, 1);
    handle.push_event(HarnessEvent::SubagentUpdated {
        thread_id: child.clone(),
        harness_subagent_id: "helper".into(),
        title: Some("Check references".into()),
        state: None,
        error: None,
        launch: Some(Default::default()),
    });
    svc.on_harness_readable(&mut log);
    let ActivityReport::Machine { threads, .. } = read(&mut svc, &mut log, 11, json!({"action":"read"})) else {
        panic!();
    };
    let row = threads.iter().find(|row| row.thread == child).unwrap();
    assert_eq!(row.helpers[0].title, "Check references");
    let confirm = json!({"action":"stop","thread":child,"preview":before});
    assert_eq!(
        read(&mut svc, &mut log, 12, confirm),
        ActivityReport::Stopped { thread: child }
    );
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn machine_activity_stop_uses_the_project_identity_when_its_name_changes() {
    let dir = TempDir::new();
    let (mut svc, _handle, mut log, db, child) = assigned_turn(&dir);
    db.execute_batch(
        "INSERT INTO projects (id,name) VALUES ('p-book','Book'),('p-trip','Trip');
         INSERT INTO project_folders(project,path,identity,main) VALUES ('p-book','/book','book',1),('p-trip','/trip','trip',1);
         UPDATE threads SET project_id='p-book',project_state='chosen';",
    )
    .unwrap();
    let name = |svc: &mut Service, log: &mut Log| {
        let ActivityReport::Machine { threads, .. } = read(svc, log, 11, json!({"action":"read"})) else {
            panic!();
        };
        threads
            .into_iter()
            .find(|row| row.thread == child)
            .unwrap()
            .project_name
            .unwrap()
    };
    assert_eq!(name(&mut svc, &mut log), "Book");
    let (before, _) = preview(&mut svc, &mut log, &child);
    db.execute("UPDATE projects SET name='Library' WHERE id='p-book'", [])
        .unwrap();
    assert_eq!(name(&mut svc, &mut log), "Library");
    let (after, _) = preview(&mut svc, &mut log, &child);
    assert_eq!(before, after);
    db.execute("UPDATE projects SET name='Library' WHERE id='p-trip'", [])
        .unwrap();
    db.execute("UPDATE threads SET project_id='p-trip' WHERE id=?1", [&child])
        .unwrap();
    assert_eq!(name(&mut svc, &mut log), "Library");
    assert_ne!(before, preview(&mut svc, &mut log, &child).0);
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn machine_activity_rechecks_the_queue_before_a_scoped_stop_and_leaves_siblings_alone() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, db, child) = assigned_turn(&dir);
    db.execute_batch("UPDATE task_groups SET delivery='collecting'")
        .unwrap();
    let sibling = svc
        .handle_request(2, true, false, &json!({"op":"send","text":"Other"}), &mut log)
        .reply
        .unwrap()["thread"]
        .as_str()
        .unwrap()
        .to_owned();
    drive_init_and_session(&mut svc, &handle, &mut log, &sibling, "s-other", "ask-first");
    db.execute(
        "INSERT INTO tasks (id,effort,at,seq,person_chose,group_id,position,instance,model,cwd,access,limited_to,state,created_at,child_thread,child_turn)
         VALUES ('second','high',0,1,0,'group',1,'fake','example','/tmp','read-only','files-only','working',3,?1,1)", [&sibling]
    ).unwrap();
    handle.take_calls();
    let (_, tree) = preview(&mut svc, &mut log, "parent");
    assert_eq!(tree.len(), 3);
    assert_eq!(tree[0].thread, "parent");
    let (before, _) = preview(&mut svc, &mut log, &child);
    assert!(task_cancellations(&handle).is_empty());
    let queue = json!({"op":"send","thread":child,"text":"Follow up"});
    assert_eq!(
        svc.handle_request(2, true, false, &queue, &mut log).reply.unwrap()["reply"],
        "queued"
    );
    let confirm = |token: &str| json!({"action":"stop","thread":child,"preview":token});
    assert!(matches!(
        read(&mut svc, &mut log, 11, confirm(&before)),
        ActivityReport::Unavailable { .. }
    ));
    assert!(task_cancellations(&handle).is_empty());
    let (after, scope) = preview(&mut svc, &mut log, &child);
    assert_eq!(scope.len(), 1);
    assert_eq!(scope[0].queued, 1);
    assert_eq!(
        read(&mut svc, &mut log, 11, confirm(&after)),
        ActivityReport::Stopped { thread: child.clone() }
    );
    assert_eq!(task_cancellations(&handle), ["s-review"]);
    finish_turn(&mut svc, &handle, &mut log, &child, 1);
    let ActivityReport::Machine { threads, .. } = read(&mut svc, &mut log, 12, json!({"action":"read"})) else {
        panic!()
    };
    assert_eq!(
        activity_summary(&threads),
        "1 working · 0 waiting · 2 finished · 0 requests"
    );
    assert!(!threads.iter().find(|row| row.thread == child).unwrap().queued);
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn machine_activity_promotion_invalidates_a_parent_preview_and_preserves_the_live_thread_once() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, db, child) = assigned_turn(&dir);
    handle.take_calls();
    let (token, targets) = preview(&mut svc, &mut log, "parent");
    assert_eq!(targets.len(), 2);
    db.execute(
        "INSERT INTO promotions(child_thread,folder_id,parent_thread,parent_turn,group_id,task_id,instance,model,effort,cwd,access,limited_to,child_turn)
         SELECT id,'folder','parent',1,'group','check','fake','example','high',cwd,'read-only','files-only',1 FROM threads WHERE id=?1",
        [&child],
    ).unwrap();
    let confirm = json!({"action":"stop","thread":"parent","preview":token});
    assert!(matches!(
        read(&mut svc, &mut log, 15, confirm),
        ActivityReport::Unavailable { .. }
    ));
    let ActivityReport::Machine { threads, .. } = read(&mut svc, &mut log, 16, json!({"action":"read"})) else {
        panic!()
    };
    assert_eq!(
        activity_summary(&threads),
        "1 working · 0 waiting · 1 finished · 0 requests"
    );
    assert!(threads.iter().all(|row| row.parent.is_none()));
    assert!(task_cancellations(&handle).is_empty());
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn project_budgets_use_the_saved_owner_on_first_send_and_refresh_live_settings() {
    use std::fs;
    let dir = TempDir::new();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let base = dir.0.join("groups");
    fs::create_dir(&base).unwrap();
    fs::write(base.join("cgroup.procs"), "").unwrap();
    svc.set_cgroup_root_for_test(base.clone(), &mut log);
    let mut projects = Vec::new();
    for name in ["Books", "Travel"] {
        let folder = dir.0.join(name);
        fs::create_dir(&folder).unwrap();
        let open = json!({"op":"open-project","path":folder});
        assert!(svc.handle_request(1, true, false, &open, &mut log).reply.is_none());
        let project = project_reply(&mut svc, &mut log, 1)["project"]
            .as_str()
            .unwrap()
            .to_owned();
        let group = base.join("threads/.projects").join(&project);
        fs::create_dir_all(&group).unwrap();
        for (file, value) in [
            ("cpu.max", "max 100000"),
            ("memory.max", "max"),
            ("cgroup.events", "populated 0"),
            ("cgroup.procs", ""),
        ] {
            fs::write(group.join(file), value).unwrap();
        }
        projects.push((folder, project, group));
    }
    let settings = json!({"resources":{"cpu_percent":{"default":{"maximum":75},"projects":{(projects[1].1.clone()):{"maximum":125}}},
        "memory_mib":{"default":{"maximum":128}}}});
    let save = |svc: &mut Service, log: &mut Log, previous: &Value, next: &Value| {
        let set = json!({"op":"set-delegation","expected":previous,"delegation":next});
        let reply = svc.handle_request(1, true, false, &set, log).reply.unwrap();
        assert_eq!(reply["reply"], "ok", "{reply}");
    };
    save(&mut svc, &mut log, &json!({}), &settings);
    for ((folder, project, group), quota) in projects.iter().zip(["75000", "125000"]) {
        let send = json!({"op":"send","text":"Inspect","cwd":folder,"project":project});
        let sent = svc
            .handle_request(1, true, false, &send, &mut log)
            .reply
            .unwrap_or_else(|| project_reply(&mut svc, &mut log, 1));
        let thread = sent["thread"].as_str().unwrap_or_else(|| panic!("{sent}"));
        drive_init_and_session(&mut svc, &handle, &mut log, thread, project, "ask-first");
        wait_for_project_prompt(&mut svc, &handle, &mut log, thread, 1);
        let (auth, session) = mcp_credentials(&handle, thread);
        fs::write(group.join("memory.current"), "1048576\n").unwrap();
        let request = json!({"op":"mcp-call","auth":auth,"session":session,"tool":"work_limits","arguments":{}});
        let limits = svc.handle_request(2, false, true, &request, &mut log).reply.unwrap();
        assert_eq!(limits["ok"], true, "{limits}");
        let payload: Value = serde_json::from_str(limits["text"].as_str().unwrap()).unwrap();
        let shared = &payload["shared_project"];
        let percent = quota.parse::<u64>().unwrap() / 1000;
        assert_eq!(shared["budget"]["cpu_percent"]["maximum"], percent);
        assert_eq!(shared["budget"]["memory_mib"]["maximum"], 128);
        assert_eq!(shared["memory_remaining_bytes"], 127 * 1024 * 1024);
        assert_eq!(shared["cpu_applied"], true);
        assert_eq!(shared["memory_applied"], true);
        assert!(payload.get("deadline").is_none());
        assert!(handle.calls().iter().any(|call| matches!(call, RecordedCall::SendPrompt {thread_id,context:Some(text),..} if thread_id==thread && text.contains(&format!("CPU {percent}%")) && text.contains("No deadline"))));
        assert!(group.join(thread).is_dir());
        assert!(!base.join("threads").join(thread).exists());
        assert_eq!(
            fs::read_to_string(group.join("cpu.max")).unwrap(),
            format!("{quota} 100000\n")
        );
        assert_eq!(fs::read_to_string(group.join("memory.max")).unwrap(), "134217728\n");
    }
    let ActivityReport::Machine {
        threads,
        projects: measured,
    } = read(&mut svc, &mut log, 3, json!({"action":"read"}))
    else {
        panic!()
    };
    assert_eq!(threads.len(), 2);
    assert_eq!(measured.len(), 2);
    assert!(
        measured
            .iter()
            .all(|report| report.cpu_applied == Some(true) && report.memory_applied == Some(true))
    );
    save(&mut svc, &mut log, &settings, &json!({}));
    for (_, _, group) in projects {
        assert_eq!(fs::read_to_string(group.join("cpu.max")).unwrap(), "max 100000\n");
        assert_eq!(fs::read_to_string(group.join("memory.max")).unwrap(), "max\n");
    }
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn machine_activity_replaces_usage_for_the_matching_session_and_keeps_it_out_of_stop_scope() {
    use crowbar_protocol::lever::{ActivityUsage, ReportedTokens, UsageAmount};
    let dir = TempDir::new();
    let (mut svc, handle, mut log, db) = build_service(&dir, full_capabilities(), None);
    let reply = svc
        .handle_request(1, true, false, &json!({"op":"send","text":"Review"}), &mut log)
        .reply
        .unwrap();
    let thread = reply["thread"].as_str().unwrap();
    drive_init_and_session(&mut svc, &handle, &mut log, thread, "s-book", "ask-first");
    let usage = |svc: &mut Service, log: &mut Log| {
        let ActivityReport::Machine { threads, .. } = read(svc, log, 11, json!({"action":"read"})) else {
            panic!()
        };
        assert_eq!(threads.len(), 1);
        threads[0].usage.clone()
    };
    let tokens = |session: &str, n| HarnessEvent::Usage {
        session_id: session.into(),
        usage: ActivityUsage {
            tokens: Some(ReportedTokens::Result(n)),
            ..Default::default()
        },
    };
    let before = preview(&mut svc, &mut log, thread);
    handle.push_events([
        tokens("s-elsewhere", 100),
        HarnessEvent::ContextUsage {
            session_id: "s-book".into(),
            usage: Some(crowbar_lever::harness::ContextUsage {
                used: 200,
                window: 1000,
                compact_at: Some(900),
            }),
        },
    ]);
    svc.on_harness_readable(&mut log);
    assert!(usage(&mut svc, &mut log).is_unknown());
    let cost = HarnessEvent::Usage {
        session_id: "s-book".into(),
        usage: ActivityUsage {
            session_cost: UsageAmount::new(0.0325, "EUR"),
            ..Default::default()
        },
    };
    handle.push_events([
        tokens("s-book", 230),
        cost.clone(),
        cost,
        tokens("s-book", 75),
        tokens("s-book", 75),
    ]);
    svc.on_harness_readable(&mut log);
    assert_eq!(preview(&mut svc, &mut log, thread), before);
    let report = usage(&mut svc, &mut log);
    assert_eq!(report.tokens, Some(ReportedTokens::Result(75)));
    assert_eq!(report.session_cost, UsageAmount::new(0.0325, "EUR"));
    assert_eq!(report.result_estimate, None);
    finish_turn(&mut svc, &handle, &mut log, thread, 1);
    svc.shutdown(&mut log).unwrap();
    let (mut reopened, _, mut log, _) = build_service(&dir, full_capabilities(), None);
    assert_eq!(usage(&mut reopened, &mut log), report);
    let stored = rusqlite::Connection::open(db).unwrap();
    stored
        .execute("UPDATE threads SET harness_session_id=NULL WHERE id=?1", [thread])
        .unwrap();
    assert!(usage(&mut reopened, &mut log).is_unknown());
    reopened.shutdown(&mut log).unwrap();
}

#[test]
fn machine_activity_work_limits_are_read_only_and_bound_to_the_callers_turn() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, db) = build_service(&dir, full_capabilities(), None);
    let sent = svc
        .handle_request(1, true, false, &json!({"op":"send","text":"Review"}), &mut log)
        .reply
        .unwrap();
    let thread = sent["thread"].as_str().unwrap();
    drive_init_and_session(&mut svc, &handle, &mut log, thread, "session-one", "ask-first");
    wait_for_project_prompt(&mut svc, &handle, &mut log, thread, 1);
    let (auth, session) = mcp_credentials(&handle, thread);
    let db = rusqlite::Connection::open(db).unwrap();
    db.execute(
        "UPDATE turns SET created_at=?1 WHERE thread_id=?2",
        rusqlite::params![unix_now() - 90, thread],
    )
    .unwrap();
    let call = |svc: &mut Service, log: &mut Log, arguments: Value| {
        let frame = json!({"op":"mcp-call","auth":auth,"session":session,"tool":"work_limits","arguments":arguments});
        svc.handle_request(2, false, true, &frame, log).reply.unwrap()
    };
    let reply = call(&mut svc, &mut log, json!({}));
    assert_eq!(reply["ok"], true, "{reply}");
    let limits: Value = serde_json::from_str(reply["text"].as_str().unwrap()).unwrap();
    assert_eq!(limits["turn"], 1);
    assert!(limits["elapsed_seconds"].as_u64().unwrap() >= 90);
    assert!(limits.get("deadline").is_none());
    assert!(limits["shared_project"].is_null());
    assert!(limits["resumption"].as_str().unwrap().contains("new message"));
    assert!(!limits.to_string().contains(thread));
    assert_eq!(call(&mut svc, &mut log, json!({"thread":"another"}))["ok"], false);
    assert_eq!(call(&mut svc, &mut log, json!({"stop":true}))["ok"], false);
    finish_turn(&mut svc, &handle, &mut log, thread, 1);
    assert_ne!(call(&mut svc, &mut log, json!({}))["ok"], true);
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn project_budgets_keep_current_turn_helpers_in_place_when_a_matching_project_opens() {
    next_turn_in_new_project(true);
}

#[test]
fn project_budgets_leave_lingering_work_alone_and_explain_how_to_retry() {
    next_turn_in_new_project(false);
}

pub(super) fn wait_for_match(svc: &mut Service, log: &mut Log, db: &rusqlite::Connection, thread: &str, project: &str) {
    let deadline = std::time::Instant::now() + LIMIT;
    while !db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM threads WHERE id=?1 AND project_id=?2 AND project_choices IS NULL AND project_state='matched')",
            [thread, project],
            |row| row.get::<_, bool>(0),
        )
        .unwrap()
    {
        assert!(std::time::Instant::now() < deadline);
        svc.on_wake(log);
        std::thread::yield_now();
    }
}

fn next_turn_in_new_project(group_empties: bool) {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    let dir = TempDir::new();
    let (mut svc, handle, mut log, db) = build_service(&dir, full_capabilities(), None);
    let root = dir.0.join("groups");
    fs::create_dir(&root).unwrap();
    fs::write(root.join("cgroup.procs"), "").unwrap();
    svc.set_cgroup_root_for_test(root.clone(), &mut log);
    let folder = dir.0.join("Book");
    fs::create_dir(&folder).unwrap();
    let bin = dir.0.join("crowbar");
    fs::write(&bin, r#"#!/bin/sh
if [ "$1" = appearance ]; then
    cat
else
    echo '{"schema_version":1,"actions":[{"thing":"appearance","act":"get","summary":"Read","description":"Read","mutates":false,"needs_root":false,"input_schema":{"type":"object","properties":{}}}]}'
fi
"#).unwrap();
    fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
    svc.set_crowbar_bin_for_test(bin);
    let send = json!({"op":"send","cwd":folder,"text":"Inspect"});
    let sent = svc
        .handle_request(1, true, false, &send, &mut log)
        .reply
        .unwrap_or_else(|| project_reply(&mut svc, &mut log, 1));
    let thread = sent["thread"].as_str().unwrap();
    drive_init_and_session(&mut svc, &handle, &mut log, thread, "s-book", "ask-first");
    wait_for_project_prompt(&mut svc, &handle, &mut log, thread, 1);
    let (auth, session) = mcp_credentials(&handle, thread);
    let group = root.join("threads").join(thread);
    fs::write(group.join("cgroup.procs"), "").unwrap();
    fs::write(group.join("cgroup.events"), "populated 1\n").unwrap();
    let open = json!({"op":"open-project","path":folder});
    let opened = svc
        .handle_request(1, true, false, &open, &mut log)
        .reply
        .unwrap_or_else(|| project_reply(&mut svc, &mut log, 1));
    let id = opened["project"].as_str().unwrap();
    let db = rusqlite::Connection::open(db).unwrap();
    wait_for_match(&mut svc, &mut log, &db, thread, id);
    let request = json!({"op":"mcp-call","auth":auth,"session":session,"tool":"appearance_get","arguments":{}});
    let result = svc
        .handle_request(2, false, true, &request, &mut log)
        .reply
        .unwrap_or_else(|| project_reply(&mut svc, &mut log, 2));
    assert_eq!(result["ok"], true, "{result}");
    assert_eq!(result["text"], "{}");
    assert!(!group.with_file_name(".projects").join(id).join(thread).exists());
    assert!(!fs::read_to_string(group.join("cgroup.procs")).unwrap().is_empty());
    fs::write(group.join("cgroup.procs"), "").unwrap();
    fs::write(group.join("cgroup.kill"), "").unwrap();
    finish_turn(&mut svc, &handle, &mut log, thread, 1);
    let send = json!({"op":"send","thread":thread,"cwd":folder,"text":"Inspect again"});
    let sent = svc
        .handle_request(1, true, false, &send, &mut log)
        .reply
        .unwrap_or_else(|| project_reply(&mut svc, &mut log, 1));
    assert_eq!(sent["reply"], "sent", "{sent}");
    assert_eq!(sent["turn"], 2);
    let state = || {
        db.query_row(
            "SELECT state, error FROM turns WHERE thread_id=?1 AND turn_number=2",
            [thread],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?)),
        )
        .unwrap()
    };
    let project_group = group.with_file_name(".projects").join(id).join(thread);
    svc.on_wake(&mut log);
    assert_eq!(state(), ("working".into(), None));
    assert!(!project_group.exists());
    assert!(fs::read(group.join("cgroup.kill")).unwrap().is_empty());
    let deadline = std::time::Instant::now() + LIMIT;
    if !group_empties {
        while state().0 == "working" {
            assert!(
                std::time::Instant::now() < deadline,
                "still waiting for the previous group"
            );
            std::thread::sleep(Duration::from_millis(5));
            svc.on_wake(&mut log);
        }
        let (status, error) = state();
        assert_eq!(status, "failed");
        let message = error.unwrap();
        assert!(
            message.contains("earlier project") && message.contains("stop"),
            "{message}"
        );
        assert!(!project_group.exists());
        assert!(fs::read(group.join("cgroup.kill")).unwrap().is_empty());
    }
    fs::write(group.join("cgroup.events"), "populated 0\n").unwrap();
    if group_empties {
        while !project_group.exists() {
            assert!(
                std::time::Instant::now() < deadline,
                "Turn did not start after the previous group emptied"
            );
            std::thread::sleep(Duration::from_millis(5));
            svc.on_wake(&mut log);
        }
        assert_eq!(state(), ("working".into(), None));
        assert!(fs::read(group.join("cgroup.kill")).unwrap().is_empty());
    } else {
        let retry = svc
            .handle_request(1, true, false, &send, &mut log)
            .reply
            .unwrap_or_else(|| project_reply(&mut svc, &mut log, 1));
        assert_eq!(retry["reply"], "sent", "{retry}");
        assert_eq!(retry["turn"], 3);
        drive_harness_start(&mut svc, &mut log, thread);
        assert!(project_group.exists());
    }
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn machine_activity_reaches_a_working_grandchild_across_an_archived_link() {
    let dir = TempDir::new();
    let (mut svc, _, mut log, db, child) = assigned_turn(&dir);
    db.execute_batch(
        "INSERT INTO threads(id,harness_instance,harness_name,mode,title,cwd,created_at,updated_at)
         VALUES ('root','fake','Fake','ask-first','Notes','/tmp',1,1);
         INSERT INTO thread_sides(child,parent,parent_turn,instance,cwd)
         VALUES ('parent','root',1,'fake','/tmp');
         UPDATE threads SET archived=1 WHERE id='parent';",
    )
    .unwrap();
    let ActivityReport::Machine { threads, .. } = read(&mut svc, &mut log, 5, json!({"action":"read"})) else {
        panic!()
    };
    assert_eq!(threads.len(), 2);
    assert!(threads.iter().find(|r| r.thread == "root").unwrap().attached_work);
    let (_, targets) = preview(&mut svc, &mut log, "root");
    assert_eq!(
        targets.iter().map(|row| row.thread.as_str()).collect::<Vec<_>>(),
        ["root", child.as_str()]
    );
    svc.shutdown(&mut log).unwrap();
}
