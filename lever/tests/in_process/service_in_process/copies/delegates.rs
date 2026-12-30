use super::*;
use crowbar_lever::probe::{InstanceProber, ProbeResult};
use crowbar_lever::settings::{LeverSettings, SettingsManager};
use crowbar_protocol::lever::{DirectoryIdentity, HarnessInstanceConfig, InstanceState, QueuedState};
use std::path::Path;

fn delegate_catalog() -> ModelCatalog {
    let mut catalog = one_model_catalog("org/neon-8");
    catalog.models[0].name = "Neon 8".into();
    catalog.models[0].provider = Some(("gem".into(), "Gemini".into()));
    catalog.modes = [
        "read-only+never",
        "plan",
        "ask-first",
        "workspace-write",
        "unrestricted",
    ]
    .map(str::to_owned)
    .into();
    catalog.efforts.insert("org/neon-8".into(), effort_options("high"));
    catalog
}

fn effort_options(id: &str) -> Vec<EffortOption> {
    vec![EffortOption {
        id: id.into(),
        name: id.to_uppercase(),
    }]
}

fn finish_checks(svc: &mut Service, log: &mut Log, idle: usize) {
    let deadline = Instant::now() + LIMIT;
    while svc.wait_poll_fds().len() > idle {
        let wake = svc.on_wake(log);
        assert!(wake.replies.is_empty(), "{:?}", wake.replies[0].message);
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    }
}

fn delete_thread(svc: &mut Service, handle: &FakeHarnessHandle, log: &mut Log, thread: &str) {
    if let Some(reply) = request(svc, log, 1, &json!({"op":"delete","thread":thread})) {
        assert_eq!(reply["reply"], "deleted", "{reply}");
        return;
    }
    handle.push_event(HarnessEvent::SessionDeleted {
        thread_id: thread.into(),
        result: Ok(()),
    });
    let replies = svc.on_harness_readable(log).replies;
    assert!(replies.iter().any(|r| r.message["reply"] == "deleted"));
}

/// Waits until the look at a thread's files that began after `before` is done
/// and only has to be collected.
fn wait_for_capture(svc: &Service, before: &[std::os::fd::RawFd]) {
    let new = svc.wait_poll_fds().into_iter().find(|fd| !before.contains(fd));
    let fd = new.expect("Lever looks at the copy before it sends the prompt");
    let mut fds = [libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    }];
    let limit = LIMIT.as_millis() as i32;
    assert_eq!(crowbar_lever::sys::poll(&mut fds, limit).unwrap(), 1);
}

fn wait_for_workers(svc: &Service, idle: usize, count: usize) {
    let fds = svc.wait_poll_fds();
    assert_eq!(
        fds.len(),
        idle + count,
        "expected {count} worker fds above {idle} idle fds, got {}",
        fds.len()
    );
    let targets = &fds[idle..];
    for &fd in targets {
        let mut pfd = [libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        }];
        assert_eq!(crowbar_lever::sys::poll(&mut pfd, LIMIT.as_millis() as i32).unwrap(), 1);
        assert_ne!(pfd[0].revents & (libc::POLLIN | libc::POLLHUP), 0);
    }
}

fn reply_for(svc: &mut Service, log: &mut Log, peer: u64, op: &Value) -> Value {
    request(svc, log, peer, op).unwrap_or_else(|| project_reply(svc, log, peer))
}

fn project_replies(svc: &mut Service, log: &mut Log, count: usize) -> Vec<crowbar_lever::service::PeerReply> {
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut replies = svc.on_harness_readable(log).replies;
    while replies.len() < count {
        replies.extend(svc.on_wake(log).replies);
        assert!(
            Instant::now() < deadline,
            "received {} of {count} replies",
            replies.len()
        );
        std::thread::yield_now();
    }
    replies.sort_by_key(|r| r.peer_id);
    assert_eq!(replies.len(), count);
    replies
}

fn read_copy_catalog(svc: &mut Service, handle: &FakeHarnessHandle, log: &mut Log, cwd: &Path) {
    let idle = svc.wait_poll_fds().len();
    assert!(request(svc, log, 1, &json!({"op":"models","cwd":cwd})).is_none());
    finish_checks(svc, log, idle);
    if handle
        .take_calls()
        .iter()
        .any(|call| matches!(call, RecordedCall::Spawn { .. }))
    {
        handle.push_event(HarnessEvent::Initialized);
        assert!(svc.on_harness_readable(log).replies.is_empty());
        finish_checks(svc, log, idle);
    }
    handle.push_event(HarnessEvent::ModelsProbed {
        cwd: cwd.to_str().unwrap().into(),
        result: Ok(delegate_catalog()),
    });
    assert_eq!(project_replies(svc, log, 1)[0].message["reply"], "models");
}

struct CopyDelegateEnv {
    state: TempDir,
    root: TempDir,
    svc: Service,
    handle: FakeHarnessHandle,
    log: Log,
    db_path: PathBuf,
    project: String,
    copy_id: String,
    copy_path: PathBuf,
    parent: String,
}

impl CopyDelegateEnv {
    fn new() -> Self {
        Self::in_mode("read-only+never", |_| {})
    }

    fn in_mode(mode: &str, prepare: impl FnOnce(&Path)) -> Self {
        let state = TempDir::new();
        let root = TempDir::new();
        prepare(&root.0);
        let config = HarnessConfig {
            kind: HarnessKind::Codex,
            ..fake_config()
        };
        let (mut svc, handle, mut log, db_path) = build_with_config(&state, full_capabilities(), None, config);
        let project = open(&mut svc, &mut log, &root).as_str().unwrap().to_owned();
        let created = reply_for(
            &mut svc,
            &mut log,
            1,
            &json!({"op":"create-project-copy","project":project,"key":"work"}),
        );
        assert_eq!(created["reply"], "project-copy", "{created}");
        let copy_id = created["copy"]["id"].as_str().unwrap().to_owned();
        let copy_path = PathBuf::from(created["copy"]["working"]["path"].as_str().unwrap());
        read_copy_catalog(&mut svc, &handle, &mut log, &copy_path);
        let launched = reply_for(
            &mut svc,
            &mut log,
            1,
            &json!({
                "op": "launch-thread",
                "project": project,
                "instance": "fake",
                "workspace": {"type": "existing_copy", "id": copy_id},
                "message": "Work in copy",
                "mode": mode,
                "model": "org/neon-8",
                "effort": "high",
                "request_id": "parent"
            }),
        );
        assert_eq!(launched["reply"], "thread-launched", "{launched}");
        let parent = launched["thread_id"].as_str().unwrap().to_owned();
        drive_harness_start(&mut svc, &mut log, &parent);
        handle.set_session_mode("parent-sess", mode);
        handle.set_session_model("parent-sess", "org/neon-8");
        handle.set_session_effort(
            "parent-sess",
            EffortSelector {
                current: "high".into(),
                options: effort_options("high"),
            },
        );
        handle.push_event(HarnessEvent::Initialized);
        svc.on_harness_readable(&mut log);
        handle.push_event(HarnessEvent::SessionReady {
            thread_id: parent.clone(),
            session_id: "parent-sess".into(),
            afresh: false,
            catalog: Some(delegate_catalog()),
            current_model: Some("org/neon-8".into()),
        });
        svc.on_harness_readable(&mut log);
        let idle = svc.wait_poll_fds().len();
        svc.on_wake(&mut log);
        finish_checks(&mut svc, &mut log, idle);
        handle.push_event(HarnessEvent::AccessChanged {
            source: None,
            thread_id: parent.clone(),
            session_id: Some("parent-sess".into()),
            mode: mode.into(),
            configured: if mode == "read-only+never" { "read-only" } else { mode }.into(),
        });
        svc.on_harness_readable(&mut log);
        wait_for_project_prompt(&mut svc, &handle, &mut log, &parent, 1);
        handle.take_calls();
        Self {
            state,
            root,
            svc,
            handle,
            log,
            db_path,
            project,
            copy_id,
            copy_path,
            parent,
        }
    }

    fn assign_delegate(&mut self, key: &str, session_id: &str) -> (String, String) {
        let assigned = reply_for(
            &mut self.svc,
            &mut self.log,
            1,
            &json!({"op":"delegate","thread":self.parent,"turn":1,"key":key,"assignments":[
                {"instance":"fake","model":"org/neon-8","effort":"high","brief":"Check copy.","access":"commands"}]}),
        );
        assert_eq!(assigned["reply"], "delegated", "{assigned}");
        let child = assigned["tasks"][0]["child"].as_str().unwrap().to_owned();
        let task = assigned["tasks"][0]["task"].as_str().unwrap().to_owned();
        self.open_session(&child, session_id, "read-only+never");
        (child, task)
    }

    fn open_session(&mut self, child: &str, session_id: &str, mode: &str) {
        self.start_harness(child);
        self.session_ready(child, session_id, mode);
    }

    fn start_harness(&mut self, child: &str) {
        drive_harness_start(&mut self.svc, &mut self.log, child);
        self.handle.push_event(HarnessEvent::Initialized);
        self.svc.on_harness_readable(&mut self.log);
    }

    fn session_ready(&mut self, child: &str, session_id: &str, mode: &str) {
        self.handle.set_session_mode(session_id, mode);
        self.handle.set_session_model(session_id, "org/neon-8");
        self.handle.set_session_effort(
            session_id,
            EffortSelector {
                current: "high".into(),
                options: effort_options("high"),
            },
        );
        self.handle.take_calls();
        self.handle.push_event(HarnessEvent::SessionReady {
            thread_id: child.into(),
            session_id: session_id.into(),
            afresh: false,
            catalog: Some(delegate_catalog()),
            current_model: Some("org/neon-8".into()),
        });
        self.svc.on_harness_readable(&mut self.log);
    }

    fn start_delegate_prompt(&mut self, child: &str) {
        self.svc.on_wake(&mut self.log);
        let deadline = Instant::now() + LIMIT;
        let mut calls = self.handle.take_calls();
        while !calls
            .iter()
            .any(|call| matches!(call, RecordedCall::SendPrompt { thread_id, .. } if thread_id == child))
        {
            assert!(
                Instant::now() < deadline,
                "expected SendPrompt for {child}, got {calls:?}, resume={}",
                reply_for(&mut self.svc, &mut self.log, 1, &json!({"op":"resume","thread":child}))
            );
            std::thread::sleep(Duration::from_millis(1));
            let wake = self.svc.on_wake(&mut self.log);
            assert!(wake.replies.is_empty(), "{:?}", wake.replies[0].message);
            calls.extend(self.handle.take_calls());
        }
    }
}

fn dir_identity(path: &Path) -> DirectoryIdentity {
    DirectoryIdentity::at(path).unwrap()
}

fn recover_req(project: &str, from: &Path, to: &Path) -> Value {
    json!({
        "op": "recover-project-folder",
        "project": project,
        "path": from,
        "identity": dir_identity(from),
        "action": {
            "kind": "change",
            "path": to,
            "identity": dir_identity(to)
        }
    })
}

struct ReadyVersion(&'static str);

impl InstanceProber for ReadyVersion {
    fn quick_probe(&self, _: &HarnessInstanceConfig) -> ProbeResult {
        ProbeResult {
            confirmed_by: None,
            account: None,
            installed: true,
            state: InstanceState::Ready,
            version: None,
            signed_in_as: None,
            state_detail: None,
            sensitive_env_set: Vec::new(),
            keyring_locked: false,
            keyring_probed: true,
        }
    }

    fn probe(&self, instance: &HarnessInstanceConfig) -> ProbeResult {
        ProbeResult {
            version: Some(self.0.into()),
            ..self.quick_probe(instance)
        }
    }
}

fn restart_service(state: &TempDir) -> (Service, FakeHarnessHandle, Log) {
    let instance: HarnessInstanceConfig =
        serde_json::from_value(json!({"id":"fake","kind":"codex","name":"Fake","program":"fake-harness"})).unwrap();
    let settings = LeverSettings {
        instances: vec![instance],
        ..Default::default()
    };
    let handle = FakeHarnessHandle::new(full_capabilities());
    let mut svc = Service::with_settings(
        Store::open(&state.0.join("lever.db"), unix_now()).unwrap(),
        SettingsManager::in_memory(settings),
        Box::new(handle.factory()),
        Box::new(ReadyVersion("0.118.0")),
        crowbar_lever::keyring::MemoryKeyring::unlocked(),
        None,
        state.0.join("tool.sock"),
        DEFAULT_IDLE_TIMEOUT,
        DEFAULT_STOP_TIMEOUT,
        DEFAULT_WAKE_QUIET,
        DEFAULT_DISCOVERY_DEBOUNCE,
    );
    let mut log = Log::open(state.0.join("lever.log")).unwrap();
    super::super::catalog::settle_instances(&mut svc, &mut log);
    (svc, handle, log)
}

#[test]
fn a_launch_keeps_the_quotes_of_its_message_so_slash_words_in_it_stay_plain() {
    let mut env = CopyDelegateEnv::new();
    let db = rusqlite::Connection::open(&env.db_path).unwrap();
    for has_quotes in [true, false] {
        let key = format!("copy-{has_quotes}");
        let prepare = json!({"op":"create-project-copy","project":env.project,"key":key});
        let created = reply_for(&mut env.svc, &mut env.log, 1, &prepare);
        let folder = Path::new(created["copy"]["working"]["path"].as_str().unwrap());
        read_copy_catalog(&mut env.svc, &env.handle, &mut env.log, folder);
        let mut launch = json!({"op":"launch-thread","project":env.project,"instance":"fake","mode":"read-only+never",
            "model":"org/neon-8","effort":"high","workspace":{"type":"existing_copy","id":created["copy"]["id"]},
            "message":"> Run /review first\n\nWhy?","request_id":format!("quotes-{has_quotes}")});
        if has_quotes {
            launch["has_quotes"] = json!(true);
        }
        let launched = reply_for(&mut env.svc, &mut env.log, 1, &launch);
        assert_eq!(launched["reply"], "thread-launched", "{launched}");
        let marked: i64 = db
            .query_row(
                "SELECT COUNT(*) FROM turns t JOIN meta m ON m.key='turn_quotes:'||t.id WHERE t.thread_id=?1",
                [launched["thread_id"].as_str().unwrap()],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(marked, i64::from(has_quotes));
    }
}

#[test]
fn recover_project_folder_race_refuses_in_flight_assign_prompt_steer_destination_and_automatic() {
    let mut env = CopyDelegateEnv::new();
    let moved = TempDir::new();
    let recover = recover_req(&env.project, &env.root.0, &moved.0);
    let restore = recover_req(&env.project, &moved.0, &env.root.0);

    let idle = env.svc.wait_poll_fds().len();
    assert!(request(&mut env.svc, &mut env.log, 10, &recover).is_none());
    assert!(
        request(
            &mut env.svc,
            &mut env.log,
            11,
            &json!({"op":"delegate-targets","thread":env.parent,"instance":"fake"}),
        )
        .is_none()
    );
    wait_for_workers(&env.svc, idle, 2);
    let replies = env.svc.on_wake(&mut env.log).replies;
    assert_eq!(replies.len(), 2);
    assert_eq!(
        replies.iter().find(|r| r.peer_id == 10).unwrap().message["reply"],
        "project-saved"
    );
    assert_eq!(
        replies.iter().find(|r| r.peer_id == 11).unwrap().message["targets"][0]["status"],
        "project-unavailable"
    );
    assert_eq!(
        reply_for(&mut env.svc, &mut env.log, 1, &restore)["reply"],
        "project-saved"
    );

    let idle = env.svc.wait_poll_fds().len();
    assert!(request(&mut env.svc, &mut env.log, 10, &recover).is_none());
    assert!(
        request(
            &mut env.svc,
            &mut env.log,
            11,
            &json!({"op":"delegate","thread":env.parent,"turn":1,"key":"race-assign","assignments":[
                {"instance":"fake","model":"org/neon-8","effort":"high","brief":"Race assign","access":"commands"}]}),
        )
        .is_none()
    );
    wait_for_workers(&env.svc, idle, 2);
    let replies = env.svc.on_wake(&mut env.log).replies;
    assert_eq!(replies.len(), 2);
    assert_eq!(
        replies.iter().find(|r| r.peer_id == 10).unwrap().message["reply"],
        "project-saved"
    );
    assert_eq!(
        replies.iter().find(|r| r.peer_id == 11).unwrap().message["code"],
        "refused"
    );
    assert_eq!(
        reply_for(&mut env.svc, &mut env.log, 1, &restore)["reply"],
        "project-saved"
    );

    let (steer_child, _) = env.assign_delegate("race-steer", "rev-steer");
    env.start_delegate_prompt(&steer_child);
    let idle = env.svc.wait_poll_fds().len();
    assert!(request(&mut env.svc, &mut env.log, 10, &recover).is_none());
    assert!(
        request(
            &mut env.svc,
            &mut env.log,
            11,
            &json!({"op":"send","thread":steer_child,"text":"Steer during recovery race"}),
        )
        .is_none()
    );
    wait_for_workers(&env.svc, idle, 2);
    let replies = env.svc.on_wake(&mut env.log).replies;
    assert_eq!(replies.len(), 2);
    assert_eq!(
        replies.iter().find(|r| r.peer_id == 10).unwrap().message["reply"],
        "project-saved"
    );
    assert_eq!(
        replies.iter().find(|r| r.peer_id == 11).unwrap().message["code"],
        "refused"
    );
    assert!(
        !env.handle
            .take_calls()
            .iter()
            .any(|call| matches!(call, RecordedCall::Steer { .. }))
    );
    assert_eq!(
        reply_for(&mut env.svc, &mut env.log, 1, &restore)["reply"],
        "project-saved"
    );
    assert_eq!(
        reply_for(
            &mut env.svc,
            &mut env.log,
            1,
            &json!({"op":"stop","thread":steer_child})
        )["reply"],
        "ok"
    );
    finish_turn(&mut env.svc, &env.handle, &mut env.log, &steer_child, 1);
    env.svc.on_wake(&mut env.log);
    finish_checks(&mut env.svc, &mut env.log, idle);

    let settled = idle;
    let (prompt_child, _) = env.assign_delegate("race-prompt", "rev-prompt");
    let idle = env.svc.wait_poll_fds().len();
    env.svc.on_wake(&mut env.log);
    wait_for_workers(&env.svc, idle, 1);
    {
        let db = rusqlite::Connection::open(&env.db_path).unwrap();
        assert_eq!(
            db.execute(
                "UPDATE project_folders SET path=?1,identity=?2 WHERE project=?3",
                rusqlite::params![moved.0.to_str().unwrap(), dir_identity(&moved.0).0, env.project],
            )
            .unwrap(),
            1
        );
    }
    env.svc.on_wake(&mut env.log);
    assert!(
        !env.handle
            .take_calls()
            .iter()
            .any(|call| matches!(call, RecordedCall::SendPrompt { thread_id, .. } if thread_id == &prompt_child))
    );
    let failed_record = reply_for(
        &mut env.svc,
        &mut env.log,
        1,
        &json!({"op":"resume","thread":prompt_child}),
    );
    assert_eq!(failed_record["turns"][0]["state"], "failed", "{failed_record}");
    {
        let db = rusqlite::Connection::open(&env.db_path).unwrap();
        assert_eq!(
            db.execute(
                "UPDATE project_folders SET path=?1,identity=?2 WHERE project=?3",
                rusqlite::params![env.root.0.to_str().unwrap(), dir_identity(&env.root.0).0, env.project],
            )
            .unwrap(),
            1
        );
    }

    finish_turn(&mut env.svc, &env.handle, &mut env.log, &env.parent, 1);
    env.svc.on_wake(&mut env.log);

    let idle = env.svc.wait_poll_fds().len();
    assert!(request(&mut env.svc, &mut env.log, 10, &recover).is_none());
    assert!(
        request(
            &mut env.svc,
            &mut env.log,
            11,
            &json!({"op":"send","thread":env.parent,"text":"Destination during recovery race"}),
        )
        .is_none()
    );
    wait_for_workers(&env.svc, idle, 2);
    let replies = env.svc.on_wake(&mut env.log).replies;
    assert_eq!(replies.len(), 2);
    assert_eq!(
        replies.iter().find(|r| r.peer_id == 10).unwrap().message["reply"],
        "project-saved"
    );
    assert_eq!(
        replies.iter().find(|r| r.peer_id == 11).unwrap().message["code"],
        "project-error"
    );
    assert_eq!(
        reply_for(&mut env.svc, &mut env.log, 1, &restore)["reply"],
        "project-saved"
    );

    let turn2 = reply_for(
        &mut env.svc,
        &mut env.log,
        1,
        &json!({"op":"send","thread":env.parent,"text":"Person turn in copy"}),
    );
    assert_eq!(turn2["reply"], "sent", "{turn2}");
    let turn2_num = turn2["turn"].as_u64().unwrap();
    env.handle.push_event(HarnessEvent::AccessChanged {
        source: None,
        thread_id: env.parent.clone(),
        session_id: Some("parent-sess".into()),
        mode: "read-only+never".into(),
        configured: "read-only".into(),
    });
    env.svc.on_harness_readable(&mut env.log);
    env.handle.set_decline_steer(true);
    let queued = reply_for(
        &mut env.svc,
        &mut env.log,
        1,
        &json!({"op":"send","thread":env.parent,"text":"Queued before recovery race"}),
    );
    assert_eq!(queued["reply"], "queued", "{queued}");
    let queued_id = queued["queued"].as_str().unwrap().to_owned();
    finish_checks(&mut env.svc, &mut env.log, settled);
    let store = Store::open(&env.db_path, unix_now()).unwrap();
    store
        .finish_turn(&env.parent, turn2_num, &TurnState::Done, None, unix_now())
        .unwrap();
    drop(store);
    let CopyDelegateEnv {
        state,
        root,
        project,
        db_path,
        parent,
        ..
    } = env;
    let (mut svc, handle, mut log) = restart_service(&state);
    let idle = svc.wait_poll_fds().len();
    svc.on_wake(&mut log);
    assert_eq!(svc.wait_poll_fds().len(), idle + 1);
    assert!(request(&mut svc, &mut log, 10, &recover_req(&project, &root.0, &moved.0)).is_none());
    wait_for_workers(&svc, idle, 2);
    let replies = svc.on_wake(&mut log).replies;
    assert_eq!(replies.len(), 1);
    assert_eq!(replies[0].peer_id, 10);
    assert_eq!(replies[0].message["reply"], "project-saved");
    finish_checks(&mut svc, &mut log, idle);
    assert_eq!(handle.spawns(), 0);
    assert_eq!(svc.poll_timeout_ms(), -1);
    let store = Store::open(&db_path, unix_now()).unwrap();
    let remaining = store.queued_of(&parent, true).unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].0, turn2_num);
    assert_eq!(remaining[0].1.id, queued_id);
    assert_eq!(remaining[0].1.state, QueuedState::Queued);
    let latest = store.latest_turn(&parent).unwrap().unwrap();
    assert_eq!(latest.0, turn2_num);
    assert_eq!(latest.1, TurnState::Done);
}

#[test]
fn steer_refuses_when_delegate_harness_process_cwd_leaves_the_copy() {
    let mut env = CopyDelegateEnv::new();
    let other = TempDir::new();
    let (child, _) = env.assign_delegate("proc-cwd", "rev-proc");
    env.handle.set_session_process_cwd(&child, env.copy_path.clone());
    env.start_delegate_prompt(&child);

    env.handle.set_session_process_cwd(&child, other.0.clone());
    let refused = reply_for(
        &mut env.svc,
        &mut env.log,
        1,
        &json!({"op":"send","thread":child,"text":"Steer after process chdir"}),
    );
    assert_eq!(refused["code"], "refused", "{refused}");
    assert!(
        !env.handle
            .take_calls()
            .iter()
            .any(|call| matches!(call, RecordedCall::Steer { .. }))
    );

    env.handle.set_session_process_cwd(&child, env.copy_path.clone());
    let idle = env.svc.wait_poll_fds().len();
    assert!(
        request(
            &mut env.svc,
            &mut env.log,
            1,
            &json!({"op":"send","thread":child,"text":"Steer back in copy"}),
        )
        .is_none()
    );
    wait_for_workers(&env.svc, idle, 1);
    let saved = &env.svc.on_wake(&mut env.log).replies[0].message;
    assert_eq!(saved["state"], "steering", "{saved}");
    assert!(
        env.handle
            .take_calls()
            .iter()
            .any(|call| matches!(call, RecordedCall::Steer { thread_id, text, .. } if thread_id == &child && text == "Steer back in copy"))
    );
}

#[test]
fn queued_copy_followup_settles_as_changed_when_copy_row_disappears_during_automatic_check() {
    let mut env = CopyDelegateEnv::new();
    let (child, task) = env.assign_delegate("auto-del", "rev-auto");
    env.start_delegate_prompt(&child);
    finish_turn(&mut env.svc, &env.handle, &mut env.log, &child, 1);
    env.svc.on_wake(&mut env.log);
    assert_eq!(
        reply_for(
            &mut env.svc,
            &mut env.log,
            1,
            &json!({"op":"promote","thread":child,"task":task})
        )["reply"],
        "ok"
    );
    finish_turn(&mut env.svc, &env.handle, &mut env.log, &env.parent, 1);
    env.svc.on_wake(&mut env.log);
    assert_eq!(
        reply_for(
            &mut env.svc,
            &mut env.log,
            1,
            &json!({"op":"archive","thread":env.parent,"archived":true})
        )["reply"],
        "archived"
    );
    delete_thread(&mut env.svc, &env.handle, &mut env.log, &env.parent);

    let turn2 = reply_for(
        &mut env.svc,
        &mut env.log,
        1,
        &json!({"op":"send","thread":child,"text":"Active turn 2"}),
    );
    assert_eq!(turn2["reply"], "sent", "{turn2}");
    env.handle.set_decline_steer(true);
    let queued = reply_for(
        &mut env.svc,
        &mut env.log,
        1,
        &json!({"op":"send","thread":child,"text":"Queued while copy deleted"}),
    );
    assert_eq!(queued["reply"], "queued", "{queued}");
    let queued_id = queued["queued"].as_str().unwrap().to_owned();
    let store = Store::open(&env.db_path, unix_now()).unwrap();
    store
        .finish_turn(&child, 2, &TurnState::Done, None, unix_now())
        .unwrap();
    drop(store);
    let CopyDelegateEnv {
        state,
        db_path,
        copy_id,
        ..
    } = env;
    let (mut svc, handle, mut log) = restart_service(&state);
    let idle = svc.wait_poll_fds().len();
    svc.on_wake(&mut log);
    let started = svc.wait_poll_fds().len() - idle;
    assert!(started >= 1);
    wait_for_workers(&svc, idle, started);
    {
        let db = rusqlite::Connection::open(&db_path).unwrap();
        assert_eq!(
            db.execute("DELETE FROM project_copies WHERE id=?1", [&copy_id])
                .unwrap(),
            1
        );
    }
    svc.on_wake(&mut log);
    finish_checks(&mut svc, &mut log, idle);
    assert_eq!(handle.spawns(), 0);
    assert_eq!(svc.poll_timeout_ms(), -1);
    let store = Store::open(&db_path, unix_now()).unwrap();
    let remaining = store.queued_of(&child, true).unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].0, 2);
    assert_eq!(remaining[0].1.id, queued_id);
    assert_eq!(remaining[0].1.state, QueuedState::Queued);
    let latest = store.latest_turn(&child).unwrap().unwrap();
    assert_eq!(latest.0, 2);
    assert_eq!(latest.1, TurnState::Done);
}

#[test]
fn promoted_managed_copy_child_refuses_steer_when_copy_is_reserved() {
    let mut env = CopyDelegateEnv::new();
    let settled = env.svc.wait_poll_fds().len();
    let (child, task) = env.assign_delegate("promoted-res", "rev-res");
    env.start_delegate_prompt(&child);
    finish_turn(&mut env.svc, &env.handle, &mut env.log, &child, 1);
    env.svc.on_wake(&mut env.log);
    assert_eq!(
        reply_for(
            &mut env.svc,
            &mut env.log,
            1,
            &json!({"op":"promote","thread":child,"task":task})
        )["reply"],
        "ok"
    );
    finish_turn(&mut env.svc, &env.handle, &mut env.log, &env.parent, 1);
    env.svc.on_wake(&mut env.log);
    assert_eq!(
        reply_for(
            &mut env.svc,
            &mut env.log,
            1,
            &json!({"op":"archive","thread":env.parent,"archived":true})
        )["reply"],
        "archived"
    );
    delete_thread(&mut env.svc, &env.handle, &mut env.log, &env.parent);

    env.handle.take_calls();
    let turn2 = reply_for(
        &mut env.svc,
        &mut env.log,
        1,
        &json!({"op":"send","thread":child,"text":"Second turn in copy"}),
    );
    assert_eq!(turn2["reply"], "sent", "{turn2}");
    env.handle.push_event(HarnessEvent::Initialized);
    env.svc.on_harness_readable(&mut env.log);
    env.handle.set_session_mode("rev-res", "read-only+never");
    env.handle.set_session_model("rev-res", "org/neon-8");
    env.handle.set_session_effort(
        "rev-res",
        EffortSelector {
            current: "high".into(),
            options: effort_options("high"),
        },
    );
    env.handle.take_calls();
    env.handle.push_event(HarnessEvent::SessionReady {
        thread_id: child.clone(),
        session_id: "rev-res".into(),
        afresh: false,
        catalog: Some(delegate_catalog()),
        current_model: Some("org/neon-8".into()),
    });
    env.svc.on_harness_readable(&mut env.log);
    env.start_delegate_prompt(&child);
    {
        let db = rusqlite::Connection::open(&env.db_path).unwrap();
        db.execute(
            "INSERT INTO launch_requests(caller,request_id,digest,preparing_copy) VALUES ('other','req-1','dig-1',?1)",
            [&env.copy_id],
        )
        .unwrap();
    }
    let refused = reply_for(
        &mut env.svc,
        &mut env.log,
        1,
        &json!({"op":"send","thread":child,"text":"Steer while copy reserved"}),
    );
    assert_eq!(refused["code"], "refused", "{refused}");
    assert!(
        !env.handle
            .take_calls()
            .iter()
            .any(|call| matches!(call, RecordedCall::Steer { .. }))
    );
    {
        let db = rusqlite::Connection::open(&env.db_path).unwrap();
        db.execute("DELETE FROM launch_requests WHERE caller='other'", [])
            .unwrap();
    }
    finish_checks(&mut env.svc, &mut env.log, settled);
    let idle = env.svc.wait_poll_fds().len();
    assert!(
        request(
            &mut env.svc,
            &mut env.log,
            1,
            &json!({"op":"send","thread":child,"text":"Steer after reservation cleared"}),
        )
        .is_none()
    );
    wait_for_workers(&env.svc, idle, 1);
    let saved = &env.svc.on_wake(&mut env.log).replies[0].message;
    assert_eq!(saved["state"], "steering", "{saved}");
    assert!(
        env.handle
            .take_calls()
            .iter()
            .any(|call| matches!(call, RecordedCall::Steer { thread_id, text, .. } if thread_id == &child && text == "Steer after reservation cleared"))
    );
}

#[test]
fn launch_prompt_revalidates_copy_across_recover_project_folder_race() {
    let state = TempDir::new();
    let root = TempDir::new();
    let moved = TempDir::new();
    let config = HarnessConfig {
        kind: HarnessKind::Codex,
        ..fake_config()
    };
    let (mut svc, handle, mut log, db_path) = build_with_config(&state, full_capabilities(), None, config);
    let project = open(&mut svc, &mut log, &root).as_str().unwrap().to_owned();
    let created = reply_for(
        &mut svc,
        &mut log,
        1,
        &json!({"op":"create-project-copy","project":project,"key":"launch-race"}),
    );
    assert_eq!(created["reply"], "project-copy", "{created}");
    let copy_id = created["copy"]["id"].as_str().unwrap().to_owned();
    let copy_path = PathBuf::from(created["copy"]["working"]["path"].as_str().unwrap());
    read_copy_catalog(&mut svc, &handle, &mut log, &copy_path);
    let launched = reply_for(
        &mut svc,
        &mut log,
        1,
        &json!({
            "op": "launch-thread",
            "project": project,
            "instance": "fake",
            "workspace": {"type": "existing_copy", "id": copy_id},
            "message": "Launch prompt race",
            "mode": "read-only+never",
            "model": "org/neon-8",
            "effort": "high",
            "request_id": "launch-race"
        }),
    );
    assert_eq!(launched["reply"], "thread-launched", "{launched}");
    let thread = launched["thread_id"].as_str().unwrap().to_owned();
    drive_harness_start(&mut svc, &mut log, &thread);
    handle.set_session_mode("launch-sess", "read-only+never");
    handle.set_session_model("launch-sess", "org/neon-8");
    handle.set_session_effort(
        "launch-sess",
        EffortSelector {
            current: "high".into(),
            options: effort_options("high"),
        },
    );
    handle.push_event(HarnessEvent::Initialized);
    svc.on_harness_readable(&mut log);
    handle.take_calls();
    let before = svc.wait_poll_fds();
    handle.push_event(HarnessEvent::SessionReady {
        thread_id: thread.clone(),
        session_id: "launch-sess".into(),
        afresh: false,
        catalog: Some(delegate_catalog()),
        current_model: Some("org/neon-8".into()),
    });
    svc.on_harness_readable(&mut log);

    wait_for_capture(&svc, &before);
    let idle = before.len();
    svc.on_wake(&mut log);
    wait_for_workers(&svc, idle, 1);
    {
        let db = rusqlite::Connection::open(&db_path).unwrap();
        assert_eq!(
            db.execute(
                "UPDATE project_folders SET path=?1,identity=?2 WHERE project=?3",
                rusqlite::params![moved.0.to_str().unwrap(), dir_identity(&moved.0).0, project],
            )
            .unwrap(),
            1
        );
    }
    svc.on_wake(&mut log);
    finish_checks(&mut svc, &mut log, idle);
    assert!(
        !handle
            .take_calls()
            .iter()
            .any(|call| matches!(call, RecordedCall::SendPrompt { thread_id, .. } if thread_id == &thread))
    );
    let store = Store::open(&db_path, unix_now()).unwrap();
    let latest = store.latest_turn(&thread).unwrap().unwrap();
    assert_eq!(latest.0, 1);
    assert_eq!(latest.1, TurnState::Failed);
}

#[test]
fn capture_send_in_managed_copy_passes_and_revalidates_checked_copy_across_recover_race() {
    let window_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";
    let state = TempDir::new();
    let root = TempDir::new();
    let moved = TempDir::new();
    let fulcrum = FakeShareFulcrum::start(&state.0);
    fulcrum.set_window_capture(
        "0x1",
        json!({
            "reply": "capture",
            "kind": "window",
            "id": "0x1",
            "app_id": "com.crowbaros.Editor",
            "title": "notes.md",
            "width": 1280,
            "height": 800,
            "scale": 120,
            "mime": "image/png",
            "bytes": 68,
            "data_base64": window_b64
        }),
    );
    let mut caps = full_capabilities();
    caps.supports_prompt_images = true;
    let config = HarnessConfig {
        kind: HarnessKind::Codex,
        ..fake_config()
    };
    let db_path = state.0.join("lever.db");
    let log_path = state.0.join("lever.log");
    let tool_sock = state.0.join("tool.sock");
    let store = Store::open(&db_path, unix_now()).unwrap();
    let mut log = Log::open(log_path).unwrap();
    let handle = FakeHarnessHandle::new(caps);
    let mut svc = Service::new(
        store,
        Some(config),
        Box::new(handle.factory()),
        None,
        Some(fulcrum.sock.clone()),
        tool_sock,
        DEFAULT_IDLE_TIMEOUT,
        DEFAULT_STOP_TIMEOUT,
        DEFAULT_WAKE_QUIET,
        DEFAULT_DISCOVERY_DEBOUNCE,
    );
    let runtime_dir = state.0.join("runtime");
    fs::create_dir_all(&runtime_dir).unwrap();
    svc.set_capture_runtime_dir_for_test(runtime_dir);

    let project = open(&mut svc, &mut log, &root).as_str().unwrap().to_owned();
    let created = reply_for(
        &mut svc,
        &mut log,
        1,
        &json!({"op":"create-project-copy","project":project,"key":"capture-copy"}),
    );
    assert_eq!(created["reply"], "project-copy", "{created}");
    let copy_id = created["copy"]["id"].as_str().unwrap().to_owned();
    let copy_path = PathBuf::from(created["copy"]["working"]["path"].as_str().unwrap());
    read_copy_catalog(&mut svc, &handle, &mut log, &copy_path);
    let launched = reply_for(
        &mut svc,
        &mut log,
        1,
        &json!({
            "op": "launch-thread",
            "project": project,
            "instance": "fake",
            "workspace": {"type": "existing_copy", "id": copy_id},
            "message": "Work in copy",
            "mode": "read-only+never",
            "model": "org/neon-8",
            "effort": "high",
            "request_id": "capture-parent"
        }),
    );
    assert_eq!(launched["reply"], "thread-launched", "{launched}");
    let parent = launched["thread_id"].as_str().unwrap().to_owned();
    drive_harness_start(&mut svc, &mut log, &parent);
    handle.set_session_mode("parent-sess", "read-only+never");
    handle.set_session_model("parent-sess", "org/neon-8");
    handle.set_session_effort(
        "parent-sess",
        EffortSelector {
            current: "high".into(),
            options: effort_options("high"),
        },
    );
    handle.push_event(HarnessEvent::Initialized);
    svc.on_harness_readable(&mut log);
    let idle = svc.wait_poll_fds().len();
    handle.push_event(HarnessEvent::SessionReady {
        thread_id: parent.clone(),
        session_id: "parent-sess".into(),
        afresh: false,
        catalog: Some(delegate_catalog()),
        current_model: Some("org/neon-8".into()),
    });
    svc.on_harness_readable(&mut log);
    svc.on_wake(&mut log);
    finish_checks(&mut svc, &mut log, idle);
    handle.push_event(HarnessEvent::AccessChanged {
        source: None,
        thread_id: parent.clone(),
        session_id: Some("parent-sess".into()),
        mode: "read-only+never".into(),
        configured: "read-only".into(),
    });
    svc.on_harness_readable(&mut log);
    finish_turn(&mut svc, &handle, &mut log, &parent, 1);
    svc.on_wake(&mut log);
    finish_checks(&mut svc, &mut log, idle);
    handle.take_calls();

    fulcrum.grant_visual(&parent, "window", "0x1", "allowance");
    let share_send = json!({
        "op": "send",
        "thread": parent,
        "text": "Inspect the shared window",
        "shares": [{ "kind": "window", "scope": "allowance", "target": "0x1" }]
    });

    let idle = svc.wait_poll_fds().len();
    let immediate = svc
        .handle_request_from(11, false, false, Some(person()), &share_send, &mut log)
        .reply;
    assert!(immediate.is_none(), "{immediate:?}");
    wait_for_workers(&svc, idle, 1);
    assert!(svc.on_wake(&mut log).replies.is_empty());
    assert!(capture_ready(&svc, 30_000));
    let capture_effects = svc.on_capture_ready(&mut log);
    assert!(capture_effects.replies.is_empty());
    wait_for_workers(&svc, idle, 1);
    let replies = svc.on_wake(&mut log).replies;
    assert_eq!(replies.len(), 1);
    assert_eq!(replies[0].peer_id, 11);
    assert_eq!(replies[0].message["reply"], "sent", "{}", replies[0].message);
    assert_eq!(replies[0].message["turn"], 2);
    svc.on_wake(&mut log);
    finish_checks(&mut svc, &mut log, idle);
    handle.push_event(HarnessEvent::AccessChanged {
        source: None,
        thread_id: parent.clone(),
        session_id: Some("parent-sess".into()),
        mode: "read-only+never".into(),
        configured: "read-only".into(),
    });
    svc.on_harness_readable(&mut log);
    assert!(handle.take_calls().iter().any(|call| {
        matches!(call, RecordedCall::SendPrompt { thread_id, turn: 2, images, .. } if thread_id == &parent && images.len() == 1)
    }));
    finish_turn(&mut svc, &handle, &mut log, &parent, 2);
    svc.on_wake(&mut log);
    finish_checks(&mut svc, &mut log, idle);

    let idle = svc.wait_poll_fds().len();
    let immediate = svc
        .handle_request_from(12, false, false, Some(person()), &share_send, &mut log)
        .reply;
    assert!(immediate.is_none(), "{immediate:?}");
    wait_for_workers(&svc, idle, 1);
    assert!(svc.on_wake(&mut log).replies.is_empty());
    assert!(capture_ready(&svc, 30_000));
    assert!(request(&mut svc, &mut log, 10, &recover_req(&project, &root.0, &moved.0)).is_none());
    let capture_effects = svc.on_capture_ready(&mut log);
    assert!(capture_effects.replies.is_empty());
    wait_for_workers(&svc, idle, 2);
    let replies = svc.on_wake(&mut log).replies;
    assert_eq!(replies.len(), 2);
    assert_eq!(
        replies.iter().find(|r| r.peer_id == 10).unwrap().message["reply"],
        "project-saved"
    );
    assert_eq!(
        replies.iter().find(|r| r.peer_id == 12).unwrap().message["code"],
        "project-error"
    );
    assert!(
        !handle
            .take_calls()
            .iter()
            .any(|call| matches!(call, RecordedCall::SendPrompt { thread_id, turn: 3, .. } if thread_id == &parent))
    );
    let store = Store::open(&db_path, unix_now()).unwrap();
    let latest = store.latest_turn(&parent).unwrap().unwrap();
    assert_eq!(latest.0, 2);
    assert_eq!(latest.1, TurnState::Done);
}

#[test]
fn symlink_alias_and_sibling_traversal_refuse_automatic_delivery_in_copy() {
    for is_symlink in [true, false] {
        let state = TempDir::new();
        let root = TempDir::new();
        let config = HarnessConfig {
            kind: HarnessKind::Codex,
            ..fake_config()
        };
        let (mut svc, handle, mut log, db_path) = build_with_config(&state, full_capabilities(), None, config);
        let project = open(&mut svc, &mut log, &root).as_str().unwrap().to_owned();
        let created = reply_for(
            &mut svc,
            &mut log,
            1,
            &json!({"op":"create-project-copy","project":project,"key":"auto-alias"}),
        );
        assert_eq!(created["reply"], "project-copy", "{created}");
        let copy_id = created["copy"]["id"].as_str().unwrap().to_owned();
        let copy_path = PathBuf::from(created["copy"]["working"]["path"].as_str().unwrap());
        let direct_path = if is_symlink {
            let alias = state.0.join("Alias");
            std::os::unix::fs::symlink(&copy_path, &alias).unwrap();
            alias
        } else {
            let sibling_parent = state.0.join("other");
            fs::create_dir_all(&sibling_parent).unwrap();
            sibling_parent.join("..").join("copies").join(&copy_id)
        };
        read_copy_catalog(&mut svc, &handle, &mut log, &direct_path);
        let sent = reply_for(
            &mut svc,
            &mut log,
            1,
            &json!({"op":"send","cwd":direct_path,"mode":"read-only+never","model":"org/neon-8","effort":"high","text":"Direct start"}),
        );
        assert_eq!(sent["reply"], "sent", "{sent}");
        let thread = sent["thread"].as_str().unwrap().to_owned();
        drive_harness_start(&mut svc, &mut log, &thread);
        handle.set_session_mode("direct-sess", "read-only+never");
        handle.set_session_model("direct-sess", "org/neon-8");
        handle.set_session_effort(
            "direct-sess",
            EffortSelector {
                current: "high".into(),
                options: effort_options("high"),
            },
        );
        handle.push_event(HarnessEvent::Initialized);
        svc.on_harness_readable(&mut log);
        handle.push_event(HarnessEvent::SessionReady {
            thread_id: thread.clone(),
            session_id: "direct-sess".into(),
            afresh: false,
            catalog: Some(delegate_catalog()),
            current_model: Some("org/neon-8".into()),
        });
        svc.on_harness_readable(&mut log);
        handle.push_event(HarnessEvent::AccessChanged {
            source: None,
            thread_id: thread.clone(),
            session_id: Some("direct-sess".into()),
            mode: "read-only+never".into(),
            configured: "read-only".into(),
        });
        svc.on_harness_readable(&mut log);
        finish_turn(&mut svc, &handle, &mut log, &thread, 1);
        svc.on_wake(&mut log);

        let refused_send = reply_for(
            &mut svc,
            &mut log,
            1,
            &json!({"op":"send","thread":thread,"text":"Blocked followup"}),
        );
        assert_eq!(refused_send["code"], "project-error", "{refused_send}");

        {
            let db = rusqlite::Connection::open(&db_path).unwrap();
            db.execute(
                "INSERT INTO queued(id,thread_id,turn_number,text,from_surface,from_person,had_shares,state,created_at)
                 VALUES ('q-alias',?1,1,'Queued alias send',1,1,0,'queued',?2)",
                rusqlite::params![thread, unix_now()],
            )
            .unwrap();
        }
        drop(svc);
        let (mut svc, handle, mut log) = restart_service(&state);
        let idle = svc.wait_poll_fds().len();
        svc.on_wake(&mut log);
        assert_eq!(svc.wait_poll_fds().len(), idle + 1);
        wait_for_workers(&svc, idle, 1);
        svc.on_wake(&mut log);
        finish_checks(&mut svc, &mut log, idle);
        assert_eq!(handle.spawns(), 0);
        assert_eq!(svc.poll_timeout_ms(), -1);
        let store = Store::open(&db_path, unix_now()).unwrap();
        let remaining = store.queued_of(&thread, true).unwrap();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].1.id, "q-alias");
        assert_eq!(remaining[0].1.state, QueuedState::Queued);
        let latest = store.latest_turn(&thread).unwrap().unwrap();
        assert_eq!(latest.0, 1);
        assert_eq!(latest.1, TurnState::Done);
    }
}

#[test]
fn targets_checks_copy_when_no_project_folders_remain() {
    let mut env = CopyDelegateEnv::new();
    {
        let db = rusqlite::Connection::open(&env.db_path).unwrap();
        assert_eq!(
            db.execute("UPDATE threads SET copy_id = NULL WHERE id = ?1", [&env.parent])
                .unwrap(),
            1
        );
        db.execute("DELETE FROM project_folders", []).unwrap();
        let remaining_folders: i64 = db
            .query_row("SELECT COUNT(*) FROM project_folders", [], |r| r.get(0))
            .unwrap();
        let owned_copies: i64 = db
            .query_row("SELECT COUNT(*) FROM threads WHERE copy_id IS NOT NULL", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!((remaining_folders, owned_copies), (0, 0));
    }
    let reply = reply_for(
        &mut env.svc,
        &mut env.log,
        1,
        &json!({"op":"delegate-targets","thread":env.parent,"instance":"fake"}),
    );
    assert_eq!(reply["reply"], "delegate-targets", "{reply}");
    assert_eq!(reply["targets"][0]["status"], "project-unavailable", "{reply}");
}

fn repository(root: &Path) {
    fs::write(root.join("text"), "first draft\n").unwrap();
    let repo = git2::Repository::init(root).unwrap();
    repo.set_head("refs/heads/main").unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(Path::new("text")).unwrap();
    index.write().unwrap();
    let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
    let author = git2::Signature::now("Test", "test@example.org").unwrap();
    repo.commit(Some("HEAD"), &author, &author, "first", &tree, &[])
        .unwrap();
}

fn switch(root: &Path, branch: &str) {
    let repo = git2::Repository::open(root).unwrap();
    let tip = repo.head().unwrap().peel_to_commit().unwrap();
    repo.branch(branch, &tip, false).unwrap();
    repo.set_head(&format!("refs/heads/{branch}")).unwrap();
}

fn replace(folder: &Path, aside: &TempDir) {
    fs::rename(folder, aside.0.join("before")).unwrap();
    fs::create_dir(folder).unwrap();
}

impl CopyDelegateEnv {
    fn target(&mut self, giver: &str) -> Value {
        let query = json!({"op":"delegate-targets","thread":giver,"instance":"fake"});
        reply_for(&mut self.svc, &mut self.log, 1, &query)["targets"][0].clone()
    }

    fn gives(&mut self, giver: &str, mode: &str) -> String {
        let child = self.gives_unopened(giver);
        self.start_harness(&child);
        self.opens(&child, mode);
        child
    }

    fn gives_unopened(&mut self, giver: &str) -> String {
        let request = json!({"op":"delegate","thread":giver,"turn":1,"key":"work","assignments":[
            {"instance":"fake","model":"org/neon-8","effort":"high","brief":"Fix the copy.","access":"parent"}]});
        let given = reply_for(&mut self.svc, &mut self.log, 1, &request);
        assert_eq!(given["reply"], "delegated", "{given}");
        let child = given["tasks"][0]["child"].as_str().unwrap_or_else(|| panic!("{given}"));
        child.to_owned()
    }

    fn opens(&mut self, child: &str, mode: &str) {
        self.session_ready(child, child, mode);
        self.handle.push_event(HarnessEvent::AccessChanged {
            source: None,
            thread_id: child.into(),
            session_id: Some(child.into()),
            mode: mode.into(),
            configured: mode.into(),
        });
        self.svc.on_harness_readable(&mut self.log);
    }

    fn briefs(&mut self, child: &str) -> usize {
        let deadline = Instant::now() + LIMIT;
        loop {
            self.svc.on_harness_readable(&mut self.log);
            self.svc.on_wake(&mut self.log);
            let calls = self.handle.calls();
            let sent = calls
                .iter()
                .filter(|call| matches!(call, RecordedCall::SendPrompt { thread_id, .. } if thread_id == child))
                .count();
            let state = "SELECT state FROM turns WHERE thread_id=?1 ORDER BY turn_number DESC LIMIT 1";
            if sent > 0 || self.text(state, child) != "working" {
                return sent;
            }
            assert!(Instant::now() < deadline, "{calls:?}");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn text(&self, query: &str, thread: &str) -> String {
        let db = rusqlite::Connection::open(&self.db_path).unwrap();
        db.query_row(query, [thread], |row| row.get(0)).unwrap()
    }

    fn changes(&mut self, thread: &str) -> Value {
        let read = json!({"op":"read-changes","thread":thread,"turn":1});
        reply_for(&mut self.svc, &mut self.log, 1, &read)["files"].clone()
    }
}

#[test]
fn three_levels_share_a_copy_and_each_has_the_access_of_the_first() {
    for mode in ["unrestricted", "workspace-write"] {
        let mut env = CopyDelegateEnv::in_mode(mode, |_| {});
        let mut giver = env.parent.clone();
        for level in 1..=3 {
            let target = env.target(&giver);
            assert_eq!(
                (&target["access"], &target["mode"], target.get("why")),
                (&json!("parent"), &json!(mode), None),
                "{level} {target}"
            );
            let child = env.gives(&giver, mode);
            assert_eq!(env.briefs(&child), 1, "{level} {mode}");
            let place = env.text("SELECT mode||' '||cwd FROM threads WHERE id=?1", &child);
            assert_eq!(place, format!("{mode} {}", env.copy_path.display()), "{level}");
            giver = child;
        }
    }
}

#[test]
fn an_independent_delegate_still_gives_work_in_the_copy_after_its_owner_is_deleted() {
    let mode = "unrestricted";
    let mut env = CopyDelegateEnv::in_mode(mode, |_| {});
    let owner = env.parent.clone();
    let mut giver = env.gives(&owner, mode);
    assert_eq!(env.briefs(&giver), 1);
    for thread in [&giver, &owner] {
        finish_turn(&mut env.svc, &env.handle, &mut env.log, thread, 1);
        env.svc.on_wake(&mut env.log);
    }
    let task = env.text("SELECT id FROM tasks WHERE child_thread=?1", &giver);
    for (op, reply) in [
        (json!({"op":"promote","thread":giver,"task":task}), "ok"),
        (json!({"op":"archive","thread":owner,"archived":true}), "archived"),
    ] {
        assert_eq!(reply_for(&mut env.svc, &mut env.log, 1, &op)["reply"], reply);
    }
    delete_thread(&mut env.svc, &env.handle, &mut env.log, &owner);
    let sent = json!({"op":"send","thread":giver,"text":"Go on."});
    assert_eq!(reply_for(&mut env.svc, &mut env.log, 1, &sent)["reply"], "sent");
    for level in 1..=2 {
        assert_eq!(env.target(&giver)["access"], "parent", "{level}");
        let child = env.gives(&giver, mode);
        let sent = env.briefs(&child);
        let ended = env.text(
            "SELECT state||' '||coalesce(error,'') FROM turns WHERE thread_id=?1",
            &child,
        );
        assert_eq!((sent, ended.as_str()), (1, "working "), "{level}");
        let place = env.text("SELECT mode||' '||cwd FROM threads WHERE id=?1", &child);
        assert_eq!(place, format!("{mode} {}", env.copy_path.display()), "{level}");
        giver = child;
    }
}

#[test]
fn a_task_that_waited_and_a_continued_child_work_in_the_shared_copy() {
    let mode = "unrestricted";
    let mut env = CopyDelegateEnv::in_mode(mode, |_| {});
    let parent = env.parent.clone();
    let request = |key: &str, extra: &[Value]| {
        let work = extra.iter().map(|extra| {
            let mut work = json!({"instance":"fake","model":"org/neon-8","effort":"high","brief":"Fix the copy."});
            let extra = extra.as_object().unwrap().clone();
            work.as_object_mut().unwrap().extend(extra);
            work
        });
        let work: Vec<_> = work.collect();
        json!({"op":"delegate","thread":parent,"turn":1,"key":key,"assignments":work})
    };
    let both = request("two", &[json!({}), json!({"after":[1]})]);
    let given = reply_for(&mut env.svc, &mut env.log, 1, &both);
    let first = given["tasks"][0]["child"].as_str().unwrap().to_owned();
    env.start_harness(&first);
    env.opens(&first, mode);
    assert_eq!(env.briefs(&first), 1);
    finish_turn(&mut env.svc, &env.handle, &mut env.log, &first, 1);
    let deadline = Instant::now() + LIMIT;
    let started = "SELECT coalesce(max(child_thread),'') FROM tasks WHERE child_thread<>?1";
    while env.text(started, &first).is_empty() {
        assert!(Instant::now() < deadline, "the second task never started");
        env.svc.on_wake(&mut env.log);
        std::thread::sleep(Duration::from_millis(1));
    }
    let second = env.text(started, &first);
    env.start_harness(&second);
    env.opens(&second, mode);
    assert_eq!(env.briefs(&second), 1);
    env.handle.take_calls();
    let again = request("again", &[json!({"continue_child":first})]);
    let given = reply_for(&mut env.svc, &mut env.log, 1, &again);
    assert_eq!(given["tasks"][0]["child"], json!(first), "{given}");
    assert_eq!(env.briefs(&first), 1);
    for child in [&first, &second] {
        let place = env.text("SELECT mode||' '||cwd FROM threads WHERE id=?1", child);
        assert_eq!(place, format!("{mode} {}", env.copy_path.display()));
    }
}

#[test]
fn a_change_of_the_copy_its_branch_its_source_or_the_rules_right_before_a_brief_leaves_it_unsent() {
    let aside = TempDir::new();
    type Change = fn(&mut CopyDelegateEnv, &TempDir);
    let changes: [(&str, Change); 4] = [
        ("folder changed", |env, aside| replace(&env.copy_path, aside)),
        ("folder changed", |env, _| switch(&env.copy_path, "other")),
        ("folder changed", |env, aside| replace(&env.root.0, aside)),
        ("project does not allow delegation", |env, _| {
            let rules = json!([{"folder":env.root.0,"allowed":[]}]);
            let set = json!({"op":"set-project-delegation","expected":[],"projects":rules});
            let saved = env
                .svc
                .handle_request(1, true, false, &set, &mut env.log)
                .reply
                .unwrap_or_else(|| project_reply(&mut env.svc, &mut env.log, 1));
            assert_eq!(saved["reply"], "ok", "{saved}");
        }),
    ];
    for (at, (says, change)) in changes.into_iter().enumerate() {
        for level in [1, 2] {
            let mut env = CopyDelegateEnv::in_mode("unrestricted", repository);
            let mut giver = env.parent.clone();
            for _ in 1..level {
                giver = env.gives(&giver, "unrestricted");
                assert_eq!(env.briefs(&giver), 1);
            }
            let child = env.gives_unopened(&giver);
            env.start_harness(&child);
            let moved = TempDir(aside.0.join(format!("{at}-{level}")));
            fs::create_dir(&moved.0).unwrap();
            change(&mut env, &moved);
            env.opens(&child, "unrestricted");
            assert_eq!(env.briefs(&child), 0, "change {at}, level {level}");
            let ended = env.text("SELECT state||' '||error FROM turns WHERE thread_id=?1", &child);
            assert!(
                ended.starts_with("failed ") && ended.contains(says),
                "change {at}, level {level}: {ended}"
            );
            assert_eq!(
                env.text("SELECT state FROM tasks WHERE child_thread=?1", &child),
                "failed"
            );
        }
    }
}

#[test]
fn what_a_delegate_changes_is_compared_in_the_copy_it_shares_and_not_in_the_project() {
    let mut env = CopyDelegateEnv::in_mode("unrestricted", repository);
    let parent = env.parent.clone();
    let middle = env.gives(&parent, "unrestricted");
    assert_eq!(env.briefs(&middle), 1);
    let child = env.gives(&middle, "unrestricted");
    assert_eq!(env.briefs(&child), 1);
    fs::write(env.copy_path.join("text"), "second draft\n").unwrap();
    fs::write(env.root.0.join("text"), "another hand\n").unwrap();
    fs::write(env.root.0.join("more"), "another hand\n").unwrap();
    for thread in [&child, &middle, &parent] {
        finish_turn(&mut env.svc, &env.handle, &mut env.log, thread, 1);
        let deadline = Instant::now() + LIMIT;
        while thread != &parent && env.changes(thread).is_null() {
            assert!(Instant::now() < deadline, "no changes for {thread}");
            env.svc.on_wake(&mut env.log);
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    for thread in [&child, &middle] {
        assert_eq!(
            env.changes(thread),
            json!([{"path":"text","kind":"modified","detail":"text"}])
        );
    }
    assert!(env.changes(&parent).is_null());
    let listed = reply_for(&mut env.svc, &mut env.log, 1, &json!({"op":"tasks","thread":middle}));
    let overlap = &listed["tasks"][0]["overlaps"][0];
    assert_eq!(
        (&overlap["thread"], &overlap["evidence"], &overlap["files"]),
        (&json!(middle), &json!("unattributed"), &json!(["text"])),
        "{listed}"
    );
}
