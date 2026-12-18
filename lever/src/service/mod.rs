//! Lever's core service controller: owns the SQLite thread store, per-thread
//! harness processes and control groups, active turns across
//! concurrent threads, discovery, catalog caching, and Lever's wire messages.

mod action_worker;
mod captures;
mod catalog;
mod compaction;
mod coords;
mod decode;
mod delegation;
mod discovery;
mod dispatch;
mod events;
mod fulcrum_link;
mod harness_gone;
mod harness_io;
mod instance_resolve;
mod instances;
mod journal;
mod later;
mod lifecycle;
mod machine_events;
mod mcp_tools;
mod ops;
mod own_act;
mod projects;
mod queue;
mod record;
mod record_parts;
mod requests;
mod root_asks;
mod share_audit_state;
mod share_cards;
mod share_ledger;
mod shares;
mod slots;
mod socket;
mod starts;
mod stop;
mod subagents;
mod suggestions;
mod terminal;
#[cfg(any(test, feature = "test-support"))]
mod test_support;
mod thread_access;
mod titles;
mod trees;
mod turns;
mod waits;
mod wake;
mod wire;

pub use captures::sweep_stale_captures_dir;
pub use discovery::DEFAULT_DISCOVERY_DEBOUNCE;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::factory::ProductionHarnessFactory;
    use crate::log::Log;
    use crate::store::Store;
    use std::time::Duration;

    #[test]
    fn recorded_recovery_waits_for_an_active_turn_without_a_harness_slot() {
        let dir = std::env::temp_dir().join(format!("crowbar-lever-service-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("lever.sqlite");
        let now = wire::unix_now();
        let db = rusqlite::Connection::open(&db_path).unwrap();
        Store::open(&db_path, now).unwrap();
        db.execute(
            "INSERT INTO threads (id, title, cwd, created_at, updated_at) VALUES ('thread', 'Thread', '/', ?1, ?1)",
            [now],
        )
        .unwrap();
        drop(db);

        let store = Store::open(&db_path, now).unwrap();
        let mut service = Service::new(
            store,
            None,
            Box::new(ProductionHarnessFactory),
            None,
            None,
            dir.join("tool.sock"),
            Duration::from_secs(1),
            Duration::from_secs(1),
            Duration::from_secs(1),
            Duration::from_secs(1),
        );
        let db = rusqlite::Connection::open(&db_path).unwrap();
        db.execute(
            "INSERT INTO turns (thread_id, turn_number, message, state, created_at) VALUES ('thread', 1, 'Message', 'working', ?1)",
            [now],
        )
        .unwrap();
        drop(db);
        let meta = service.store.thread_meta("thread").unwrap().unwrap();
        service.turns.begin_working_turn(
            "thread".to_string(),
            turns::WorkingTurn::harness(1, meta, turns::TurnDispatch::WaitingForSession),
        );
        assert!(service.slot_has_active_work(&HarnessKey::Thread("thread".to_string())));
        let mut log = Log::open(dir.join("lever.log")).unwrap();

        assert!(service.recover_recorded_thread("thread", &mut log).is_empty());
        let db = rusqlite::Connection::open(&db_path).unwrap();
        assert_eq!(
            db.query_row("SELECT state FROM turns WHERE thread_id='thread'", [], |row| row
                .get::<_, String>(0))
                .unwrap(),
            "working"
        );
        assert_eq!(
            service
                .journal
                .take_recorded_recoveries()
                .into_iter()
                .collect::<Vec<_>>(),
            ["thread"]
        );
        service.turns.take_working_turn("thread");
        let broadcasts = service.recover_recorded_thread("thread", &mut log);
        assert_eq!(broadcasts.len(), 1);
        let db = rusqlite::Connection::open(&db_path).unwrap();
        assert_eq!(
            db.query_row("SELECT state FROM turns WHERE thread_id='thread'", [], |row| row
                .get::<_, String>(0))
                .unwrap(),
            "interrupted"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn recorded_recovery_retries_after_a_storage_failure() {
        let dir = std::env::temp_dir().join(format!("crowbar-lever-retry-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("lever.sqlite");
        let now = wire::unix_now();
        let store = Store::open(&db_path, now).unwrap();
        let mut service = Service::new(
            store,
            None,
            Box::new(ProductionHarnessFactory),
            None,
            None,
            dir.join("tool.sock"),
            Duration::from_secs(1),
            Duration::from_secs(1),
            Duration::from_secs(1),
            Duration::from_secs(1),
        );
        let db = rusqlite::Connection::open(&db_path).unwrap();
        db.execute(
            "INSERT INTO threads (id, title, cwd, created_at, updated_at) VALUES ('thread', 'Thread', '/', ?1, ?1)",
            [now],
        )
        .unwrap();
        db.execute(
            "INSERT INTO turns (thread_id, turn_number, message, state, created_at) VALUES ('thread', 1, 'Message', 'working', ?1)",
            [now],
        )
        .unwrap();
        db.execute_batch(
            "CREATE TRIGGER deny_interrupt BEFORE UPDATE OF state ON turns
             WHEN NEW.state='interrupted' BEGIN SELECT RAISE(ABORT, 'busy'); END;",
        )
        .unwrap();
        drop(db);
        let mut log = Log::open(dir.join("lever.log")).unwrap();
        assert!(service.recover_recorded_thread("thread", &mut log).is_empty());
        assert_eq!(service.journal.retry_wait(), Some(journal::UNSAVED_RETRY));

        let db = rusqlite::Connection::open(&db_path).unwrap();
        db.execute_batch("DROP TRIGGER deny_interrupt").unwrap();
        drop(db);
        let effects = service.wake(&mut log);
        assert_eq!(effects.broadcasts.len(), 1);
        let db = rusqlite::Connection::open(&db_path).unwrap();
        assert_eq!(
            db.query_row("SELECT state FROM turns WHERE thread_id='thread'", [], |row| row
                .get::<_, String>(0))
                .unwrap(),
            "interrupted"
        );
        assert_eq!(service.journal.retry_wait(), None);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn recorded_recovery_preserves_an_unsaved_turn_ending() {
        let dir = std::env::temp_dir().join(format!("crowbar-lever-unsaved-recovery-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("lever.sqlite");
        let now = wire::unix_now();
        let store = Store::open(&db_path, now).unwrap();
        let mut service = Service::new(
            store,
            None,
            Box::new(ProductionHarnessFactory),
            None,
            None,
            dir.join("tool.sock"),
            Duration::from_secs(1),
            Duration::from_secs(1),
            Duration::from_secs(1),
            Duration::from_secs(1),
        );
        let db = rusqlite::Connection::open(&db_path).unwrap();
        db.execute(
            "INSERT INTO threads (id, title, cwd, created_at, updated_at) VALUES ('thread', 'Thread', '/', ?1, ?1)",
            [now],
        )
        .unwrap();
        db.execute(
            "INSERT INTO turns (thread_id, turn_number, message, state, created_at) VALUES ('thread', 1, 'Message', 'working', ?1)",
            [now],
        )
        .unwrap();
        db.execute_batch(
            "CREATE TRIGGER deny_end BEFORE UPDATE OF state ON turns
             WHEN NEW.state='done' BEGIN SELECT RAISE(ABORT, 'busy'); END;",
        )
        .unwrap();
        drop(db);
        service
            .journal
            .push_turn_ending("thread", 1, crowbar_protocol::lever::TurnState::Done, None);
        let mut log = Log::open(dir.join("lever.log")).unwrap();
        assert!(service.recover_recorded_thread("thread", &mut log).is_empty());
        let db = rusqlite::Connection::open(&db_path).unwrap();
        assert_eq!(
            db.query_row("SELECT state FROM turns WHERE thread_id='thread'", [], |row| row
                .get::<_, String>(0))
                .unwrap(),
            "working"
        );
        db.execute_batch("DROP TRIGGER deny_end").unwrap();
        drop(db);
        assert!(service.recover_recorded_thread("thread", &mut log).is_empty());
        let db = rusqlite::Connection::open(&db_path).unwrap();
        assert_eq!(
            db.query_row("SELECT state FROM turns WHERE thread_id='thread'", [], |row| row
                .get::<_, String>(0))
                .unwrap(),
            "done"
        );
        service.wake(&mut log);
        assert_eq!(service.journal.retry_wait(), None);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn recorded_recovery_finishes_an_assigned_child_turn() {
        let dir = std::env::temp_dir().join(format!("crowbar-lever-assigned-recovery-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("lever.sqlite");
        let now = wire::unix_now();
        let store = Store::open(&db_path, now).unwrap();
        let mut service = Service::new(
            store,
            None,
            Box::new(ProductionHarnessFactory),
            None,
            None,
            dir.join("tool.sock"),
            Duration::from_secs(1),
            Duration::from_secs(1),
            Duration::from_secs(1),
            Duration::from_secs(1),
        );
        let db = rusqlite::Connection::open(&db_path).unwrap();
        db.execute_batch(&format!(
            "INSERT INTO threads (id,title,cwd,created_at,updated_at) VALUES
                ('parent','Parent','/',{now},{now}), ('child','Child','/',{now},{now});
             INSERT INTO turns (thread_id,turn_number,message,state,created_at) VALUES
                ('parent',1,'Parent message','done',{now}), ('child',1,'Message','working',{now});
             INSERT INTO task_groups (id,parent_thread,parent_turn,caller_key,request_hash,created_at)
                VALUES ('group','parent',1,'caller','hash',{now});
             INSERT INTO tasks (id,group_id,position,instance,model,cwd,access,state,created_at,ended_at,child_thread,child_turn)
                VALUES ('task','group',0,'instance','model','/','read-only','working',{now},NULL,'child',1);"
        ))
        .unwrap();
        drop(db);
        let mut log = Log::open(dir.join("lever.log")).unwrap();
        assert_eq!(service.recover_recorded_thread("child", &mut log).len(), 1);
        assert_eq!(service.journal.retry_wait(), Some(journal::UNSAVED_RETRY));
        let effects = service.wake(&mut log);
        assert!(effects.broadcasts.iter().any(|broadcast| matches!(
            &broadcast.message,
            crate::channel::EventFrame::Event(event) if matches!(**event, crowbar_protocol::lever::Event::Task { .. })
        )));
        assert_eq!(service.journal.retry_wait(), None);
        let db = rusqlite::Connection::open(&db_path).unwrap();
        assert!(
            db.query_row("SELECT ended_at IS NOT NULL FROM tasks WHERE id='task'", [], |row| row
                .get::<_, bool>(
                0
            ))
            .unwrap()
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn recorded_recovery_preserves_an_unsaved_subagent_ending() {
        let dir = std::env::temp_dir().join(format!("crowbar-lever-unsaved-subagent-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("lever.sqlite");
        let now = wire::unix_now();
        let store = Store::open(&db_path, now).unwrap();
        let mut service = Service::new(
            store,
            None,
            Box::new(ProductionHarnessFactory),
            None,
            None,
            dir.join("tool.sock"),
            Duration::from_secs(1),
            Duration::from_secs(1),
            Duration::from_secs(1),
            Duration::from_secs(1),
        );
        let db = rusqlite::Connection::open(&db_path).unwrap();
        db.execute(
            "INSERT INTO threads (id,title,cwd,created_at,updated_at) VALUES ('thread','Thread','/',?1,?1)",
            [now],
        )
        .unwrap();
        db.execute(
            "INSERT INTO turns (thread_id,turn_number,message,state,created_at,ended_at) VALUES ('thread',1,'Message','done',?1,?1)",
            [now],
        )
        .unwrap();
        db.execute(
            "INSERT INTO subagents (id,thread_id,turn_number,harness_session_id,title,state,created_at,seq) VALUES
                ('sub','thread',1,'session','Helper','working',?1,1),
                ('stale','thread',1,'stale-session','Stale helper','working',?1,2)",
            [now],
        )
        .unwrap();
        db.execute_batch(
            "CREATE TRIGGER deny_subagent_end BEFORE UPDATE OF state ON subagents
             WHEN NEW.state='done' BEGIN SELECT RAISE(ABORT, 'busy'); END;",
        )
        .unwrap();
        drop(db);
        service
            .journal
            .push_subagent_ending("thread", "sub", crowbar_protocol::lever::SubagentState::Done, None);
        let mut log = Log::open(dir.join("lever.log")).unwrap();
        assert!(service.recover_recorded_thread("thread", &mut log).is_empty());
        let db = rusqlite::Connection::open(&db_path).unwrap();
        assert_eq!(
            db.query_row("SELECT state FROM subagents WHERE id='sub'", [], |row| row
                .get::<_, String>(0))
                .unwrap(),
            "working"
        );
        db.execute_batch("DROP TRIGGER deny_subagent_end").unwrap();
        drop(db);
        let effects = service.wake(&mut log);
        assert!(effects.broadcasts.iter().any(|broadcast| matches!(
            &broadcast.message,
            crate::channel::EventFrame::Event(event) if matches!(**event, crowbar_protocol::lever::Event::Subagent { .. })
        )));
        let db = rusqlite::Connection::open(&db_path).unwrap();
        assert_eq!(
            db.query_row("SELECT state FROM subagents WHERE id='sub'", [], |row| row
                .get::<_, String>(0))
                .unwrap(),
            "done"
        );
        assert_eq!(
            db.query_row("SELECT state FROM subagents WHERE id='stale'", [], |row| row
                .get::<_, String>(0))
                .unwrap(),
            "interrupted"
        );
        assert_eq!(service.journal.retry_wait(), None);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn recorded_recovery_finishes_an_assigned_stale_subagent() {
        let dir = std::env::temp_dir().join(format!("crowbar-lever-assigned-subagent-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("lever.sqlite");
        let now = wire::unix_now();
        let store = Store::open(&db_path, now).unwrap();
        let mut service = Service::new(
            store,
            None,
            Box::new(ProductionHarnessFactory),
            None,
            None,
            dir.join("tool.sock"),
            Duration::from_secs(1),
            Duration::from_secs(1),
            Duration::from_secs(1),
            Duration::from_secs(1),
        );
        let db = rusqlite::Connection::open(&db_path).unwrap();
        db.execute_batch(&format!(
            "INSERT INTO threads (id,title,cwd,created_at,updated_at) VALUES
                ('parent','Parent','/',{now},{now}), ('child','Child','/',{now},{now});
             INSERT INTO turns (thread_id,turn_number,message,state,created_at,ended_at) VALUES
                ('parent',1,'Parent message','done',{now},{now}), ('child',1,'Message','done',{now},{now});
             INSERT INTO subagents (id,thread_id,turn_number,harness_session_id,title,state,created_at,seq)
                VALUES ('sub','child',1,'session','Helper','working',{now},1);
             INSERT INTO task_groups (id,parent_thread,parent_turn,caller_key,request_hash,created_at)
                VALUES ('group','parent',1,'caller','hash',{now});
             INSERT INTO tasks (id,group_id,position,instance,model,cwd,access,state,created_at,ended_at,child_thread,child_turn)
                VALUES ('task','group',0,'instance','model','/','read-only','working',{now},NULL,'child',1);"
        ))
        .unwrap();
        drop(db);
        let mut log = Log::open(dir.join("lever.log")).unwrap();
        assert_eq!(service.recover_recorded_thread("child", &mut log).len(), 1);
        assert_eq!(service.journal.retry_wait(), Some(journal::UNSAVED_RETRY));
        let effects = service.wake(&mut log);
        assert!(effects.broadcasts.iter().any(|broadcast| matches!(
            &broadcast.message,
            crate::channel::EventFrame::Event(event) if matches!(**event, crowbar_protocol::lever::Event::Task { .. })
        )));
        assert_eq!(service.journal.retry_wait(), None);
        let db = rusqlite::Connection::open(&db_path).unwrap();
        assert_eq!(
            db.query_row("SELECT state FROM subagents WHERE id='sub'", [], |row| row
                .get::<_, String>(0))
                .unwrap(),
            "interrupted"
        );
        assert_eq!(
            db.query_row(
                "SELECT state FROM tasks WHERE id='task' AND ended_at IS NOT NULL",
                [],
                |row| row.get::<_, String>(0)
            )
            .unwrap(),
            "done"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn probe_ready_returns_deferred_recovery_broadcasts() {
        let dir = std::env::temp_dir().join(format!("crowbar-lever-probe-recovery-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("lever.sqlite");
        let now = wire::unix_now();
        let service_store = Store::open(&db_path, now).unwrap();
        let mut service = Service::new(
            service_store,
            None,
            Box::new(ProductionHarnessFactory),
            None,
            None,
            dir.join("tool.sock"),
            Duration::from_secs(1),
            Duration::from_secs(1),
            Duration::from_secs(1),
            Duration::from_secs(1),
        );
        service.defer_broadcast(wire::Broadcast {
            thread_id: "thread".into(),
            message: crowbar_protocol::lever::Event::Activity {
                working: Vec::new(),
                waiting: Vec::new(),
            }
            .into(),
        });
        let mut log = Log::open(dir.join("lever.log")).unwrap();
        let effects = service.probe_ready(&mut log);
        assert!(effects.broadcasts.iter().any(|broadcast| {
            broadcast.thread_id == "thread"
                && matches!(
                    &broadcast.message,
                    crate::channel::EventFrame::Event(event) if matches!(**event, crowbar_protocol::lever::Event::Activity { .. })
                )
        }));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn probe_ready_orders_deferred_broadcasts_before_saved_query_events() {
        let dir = std::env::temp_dir().join(format!("crowbar-lever-probe-order-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("lever.sqlite");
        let now = wire::unix_now();
        let service_store = Store::open(&db_path, now).unwrap();
        let mut service = Service::new(
            service_store,
            None,
            Box::new(ProductionHarnessFactory),
            None,
            None,
            dir.join("tool.sock"),
            Duration::from_secs(1),
            Duration::from_secs(1),
            Duration::from_secs(1),
            Duration::from_secs(1),
        );
        let db = rusqlite::Connection::open(&db_path).unwrap();
        db.execute(
            "INSERT INTO threads (id,title,cwd,created_at,updated_at) VALUES ('thread','Thread','/',?1,?1)",
            [now],
        )
        .unwrap();
        drop(db);
        service.defer_broadcast(wire::Broadcast {
            thread_id: "thread".into(),
            message: crowbar_protocol::lever::Event::Activity {
                working: Vec::new(),
                waiting: Vec::new(),
            }
            .into(),
        });
        service.wait_for_saved_catalog(
            SendClient {
                peer_id: 1,
                caller: SendCaller::Person,
                from_surface: false,
            },
            crowbar_protocol::lever::ClientRequest::SetEffort {
                thread: "thread".into(),
                effort: None,
            },
        );
        let mut log = Log::open(dir.join("lever.log")).unwrap();
        let effects = service.probe_ready(&mut log);
        let activity = effects
            .broadcasts
            .iter()
            .position(|broadcast| {
                matches!(
                    &broadcast.message,
                    crate::channel::EventFrame::Event(event) if matches!(**event, crowbar_protocol::lever::Event::Activity { .. })
                )
            })
            .unwrap();
        let thread_updated = effects
            .broadcasts
            .iter()
            .position(|broadcast| {
                matches!(
                    &broadcast.message,
                    crate::channel::EventFrame::Event(event) if matches!(**event, crowbar_protocol::lever::Event::ThreadUpdated { .. })
                )
            })
            .unwrap();
        assert!(activity < thread_updated);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn explicit_cancel_forgets_registered_checks_and_rejects_conflicting_requests() {
        let dir = std::env::temp_dir().join(format!(
            "crowbar-lever-cancel-opening-{}-{}",
            std::process::id(),
            crate::sys::random_hex(6)
        ));
        let root = dir.join("root");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("text"), "original").unwrap();
        let db_path = dir.join("lever.sqlite");
        let store = Store::open(&db_path, wire::unix_now()).unwrap();
        let mut service = Service::new(
            store,
            Some(crate::harness::HarnessConfig {
                id: "fake".into(),
                name: "Fake".into(),
                program: "fake-harness".into(),
                args: Vec::new(),
                env: Vec::new(),
                watch_paths: Vec::new(),
                kind: crowbar_protocol::lever::HarnessKind::Acp,
            }),
            Box::new(ProductionHarnessFactory),
            None,
            None,
            dir.join("tool.sock"),
            Duration::from_secs(1),
            Duration::from_secs(1),
            Duration::from_secs(1),
            Duration::from_secs(1),
        );
        let mut log = Log::open(dir.join("lever.log")).unwrap();
        let pid = std::process::id();
        let person = crate::channel::PeerProcess {
            pid,
            start_time: crate::sys::start_time(pid),
        };
        let open = serde_json::json!({"op":"open-project","path":root});
        assert!(
            service
                .handle_request_from(1, true, false, Some(person), &open, &mut log)
                .reply
                .is_none()
        );
        let deadline = Instant::now() + Duration::from_secs(3);
        let project = loop {
            let effects = service.on_wake(&mut log);
            if let Some(reply) = effects.replies.into_iter().find(|r| r.peer_id == 1) {
                assert_eq!(reply.message["reply"], "project-saved", "{}", reply.message);
                break reply.message["project"].as_str().unwrap().to_owned();
            }
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        };
        let args = crowbar_protocol::lever::LaunchThread {
            project: Some(project.clone()),
            cwd: None,
            create_folder: false,
            plain_talk: false,
            workspace: Some(crowbar_protocol::lever::LaunchWorkspace::Copy(Box::default())),
            title: None,
            message: None,
            instance: None,
            model: None,
            effort: None,
            mode: None,
            request_id: Some("race-cancel".into()),
        };
        let mut mismatched = args.clone();
        mismatched.title = Some("Different".into());

        assert!(service.handle_launch(1, args.clone(), None).reply.is_none());
        assert!(service.handle_launch(2, args.clone(), None).reply.is_none());
        let mismatch_reply = service.handle_launch(5, mismatched.clone(), None).reply.unwrap();
        assert_eq!(
            serde_json::to_value(&mismatch_reply).unwrap()["code"],
            "invalid-request"
        );

        let deadline = Instant::now() + Duration::from_secs(3);
        let (f1, r1) = loop {
            let mut ready = service.checked_projects();
            if let Some(idx) = ready.iter().position(|(peer, _, _)| *peer == Some(1)) {
                let (_, check, result) = ready.remove(idx);
                if let instances::ProjectCheck::Launch { folders, .. } = check {
                    break (folders, result);
                }
            }
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        };

        assert!(service.checked_launch(1, &f1, &r1, &mut log).reply.is_none());

        let cancel = serde_json::json!({"op":"cancel-project-copy","project":project,"key":"race-cancel"});
        let cancelled = service
            .handle_request_from(3, true, false, Some(person), &cancel, &mut log)
            .reply
            .unwrap();
        assert_eq!(cancelled["reply"], "ok", "{cancelled}");

        let mut replies = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(3);
        while replies.len() < 2 {
            replies.extend(service.on_wake(&mut log).replies);
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(replies.len(), 2);
        assert_eq!(
            replies.iter().find(|r| r.peer_id == 1).unwrap().message["code"],
            "cancelled"
        );
        assert_eq!(
            replies.iter().find(|r| r.peer_id == 2).unwrap().message["code"],
            "cancelled"
        );
        assert!(service.checked_projects().is_empty());
        let db = rusqlite::Connection::open(&db_path).unwrap();
        let counts: (i64, i64) = db
            .query_row(
                "SELECT (SELECT count(*) FROM project_copies), (SELECT count(*) FROM threads)",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(counts, (0, 0));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn retry_arriving_during_replacement_folder_check_never_switches_to_root_default() {
        let dir = std::env::temp_dir().join(format!(
            "crowbar-lever-replacement-root-{}-{}",
            std::process::id(),
            crate::sys::random_hex(6)
        ));
        let root = dir.join("root");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("text"), "original").unwrap();
        let db_path = dir.join("lever.sqlite");
        let store = Store::open(&db_path, wire::unix_now()).unwrap();
        let mut service = Service::new(
            store,
            Some(crate::harness::HarnessConfig {
                id: "fake".into(),
                name: "Fake".into(),
                program: "fake-harness".into(),
                args: Vec::new(),
                env: Vec::new(),
                watch_paths: Vec::new(),
                kind: crowbar_protocol::lever::HarnessKind::Acp,
            }),
            Box::new(ProductionHarnessFactory),
            None,
            None,
            dir.join("tool.sock"),
            Duration::from_secs(1),
            Duration::from_secs(1),
            Duration::from_secs(1),
            Duration::from_secs(1),
        );
        let mut log = Log::open(dir.join("lever.log")).unwrap();
        let pid = std::process::id();
        let person = crate::channel::PeerProcess {
            pid,
            start_time: crate::sys::start_time(pid),
        };
        let open = serde_json::json!({"op":"open-project","path":root});
        assert!(
            service
                .handle_request_from(1, true, false, Some(person), &open, &mut log)
                .reply
                .is_none()
        );
        let deadline = Instant::now() + Duration::from_secs(3);
        let project = loop {
            let effects = service.on_wake(&mut log);
            if let Some(reply) = effects.replies.into_iter().find(|r| r.peer_id == 1) {
                assert_eq!(reply.message["reply"], "project-saved", "{}", reply.message);
                break reply.message["project"].as_str().unwrap().to_owned();
            }
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        };
        let db = rusqlite::Connection::open(&db_path).unwrap();
        db.execute(
            "UPDATE projects SET default_workspace='copy' WHERE id=?1",
            [project.as_str()],
        )
        .unwrap();
        let args = crowbar_protocol::lever::LaunchThread {
            project: Some(project.clone()),
            cwd: None,
            create_folder: false,
            plain_talk: false,
            workspace: None,
            title: None,
            message: None,
            instance: None,
            model: None,
            effort: None,
            mode: None,
            request_id: Some("replace-copy".into()),
        };

        assert!(service.handle_launch(1, args.clone(), None).reply.is_none());
        let deadline = Instant::now() + Duration::from_secs(3);
        while service.pending_copy_key(&project).is_none() {
            assert!(service.on_wake(&mut log).replies.is_empty());
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }

        db.execute(
            "UPDATE projects SET default_workspace='root' WHERE id=?1",
            [project.as_str()],
        )
        .unwrap();
        service.on_peer_gone(1);
        assert!(service.handle_launch(2, args.clone(), None).reply.is_none());

        let deadline = Instant::now() + Duration::from_secs(3);
        while service.pending_copy_key(&project).is_some() {
            for completion in service.advance_copies(&mut log) {
                if let instances::CopyCompletion::RetryLaunch(peer) = completion {
                    assert!(service.retry_launch_after_copy(peer).reply.is_none());
                }
            }
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }

        assert!(service.handle_launch(3, args.clone(), None).reply.is_none());

        let mut checks = std::collections::HashMap::new();
        let deadline = Instant::now() + Duration::from_secs(3);
        while checks.len() < 2 {
            for (peer, check, result) in service.checked_projects() {
                if let (Some(peer), instances::ProjectCheck::Launch { folders, .. }) = (peer, check) {
                    checks.insert(peer, (folders, result));
                }
            }
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }

        let (f3, r3) = checks.remove(&3).unwrap();
        assert!(service.checked_launch(3, &f3, &r3, &mut log).reply.is_none());
        assert!(service.pending_copy_key(&project).is_some());

        let (f2, r2) = checks.remove(&2).unwrap();
        assert!(service.checked_launch(2, &f2, &r2, &mut log).reply.is_none());

        let copies: i64 = db
            .query_row("SELECT count(*) FROM threads", [], |row| row.get(0))
            .unwrap();
        assert_eq!(copies, 0);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn explicit_cancel_by_key_also_cancels_in_flight_agent_launch_retries() {
        let dir = std::env::temp_dir().join(format!(
            "crowbar-lever-agent-cancel-{}-{}",
            std::process::id(),
            crate::sys::random_hex(6)
        ));
        let root = dir.join("root");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("text"), "original").unwrap();
        let db_path = dir.join("lever.sqlite");
        let store = Store::open(&db_path, wire::unix_now()).unwrap();
        let mut service = Service::new(
            store,
            Some(crate::harness::HarnessConfig {
                id: "fake".into(),
                name: "Fake".into(),
                program: "fake-harness".into(),
                args: Vec::new(),
                env: Vec::new(),
                watch_paths: Vec::new(),
                kind: crowbar_protocol::lever::HarnessKind::Acp,
            }),
            Box::new(ProductionHarnessFactory),
            None,
            None,
            dir.join("tool.sock"),
            Duration::from_secs(1),
            Duration::from_secs(1),
            Duration::from_secs(1),
            Duration::from_secs(1),
        );
        let mut log = Log::open(dir.join("lever.log")).unwrap();
        let pid = std::process::id();
        let person = crate::channel::PeerProcess {
            pid,
            start_time: crate::sys::start_time(pid),
        };
        let open = serde_json::json!({"op":"open-project","path":root});
        assert!(
            service
                .handle_request_from(1, true, false, Some(person), &open, &mut log)
                .reply
                .is_none()
        );
        let deadline = Instant::now() + Duration::from_secs(3);
        let project = loop {
            let effects = service.on_wake(&mut log);
            if let Some(reply) = effects.replies.into_iter().find(|r| r.peer_id == 1) {
                assert_eq!(reply.message["reply"], "project-saved", "{}", reply.message);
                break reply.message["project"].as_str().unwrap().to_owned();
            }
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        };
        let args = crowbar_protocol::lever::LaunchThread {
            project: Some(project.clone()),
            cwd: None,
            create_folder: false,
            plain_talk: false,
            workspace: Some(crowbar_protocol::lever::LaunchWorkspace::Copy(Box::default())),
            title: None,
            message: None,
            instance: None,
            model: None,
            effort: None,
            mode: None,
            request_id: Some("agent-cancel".into()),
        };
        let mut mismatched = args.clone();
        mismatched.title = Some("Conflict".into());
        let copy_req = crowbar_protocol::lever::CreateProjectCopy {
            project: project.clone(),
            key: "launch-agentkey123456".into(),
            folder: Some(root.to_string_lossy().into_owned()),
            start: crowbar_protocol::lever::CopyStart::Current,
            branch: None,
            exclude: Vec::new(),
        };
        let intent = crate::store::CopyLaunch {
            caller: Some("t-caller".into()),
            request: args.clone(),
        };
        assert!(service.create_project_copy(10, copy_req, Some(intent)).reply.is_none());
        let key = service.pending_copy_key(&project).unwrap().to_owned();
        assert_eq!(key, "launch-agentkey123456");

        let cancelled = service
            .cancel_copy(&project, &key)
            .expect("agent copy job should cancel");
        assert_eq!(
            cancelled.launch.as_ref().and_then(|l| l.caller.as_deref()),
            Some("t-caller")
        );
        assert_eq!(
            cancelled.launch.as_ref().and_then(|l| l.request.request_id.as_deref()),
            Some("agent-cancel")
        );
        let _ = std::fs::remove_dir_all(dir);
    }
}
#[cfg(any(test, feature = "test-support"))]
pub use test_support::{Broadcast, Effects, PeerReply, RequestOutcome};
pub use wire::{DRAWER_LIST_SUBSCRIPTION, THREAD_LIST_SUBSCRIPTION, names_a_thread, unix_now};

use action_worker::{ActionInvocationRequest, PendingActions, refresh_actions_catalog};
use captures::CaptureCoordinator;
use catalog::CatalogState;
use discovery::DiscoveryCoordinator;
use fulcrum_link::FulcrumLink;
use journal::WriteBehindJournal;
use mcp_tools::McpTools;
use record::{Recorded, Recorder};
use share_cards::ShareCards;
use shares::short_app_label;
use turns::{TurnDispatch, TurnTracker};
use wire::store_failed;

use crate::actions::ActionCatalog;
use crate::cgroup::CgroupManager;
use crate::fulcrum;
use crate::harness::{Harness, HarnessFactory};
use crate::keyring::Keyring;
use crate::log::{Event, Log};
use crate::mcp::McpServerSpec;
use crate::probe::InstanceProber;
use crate::settings::SettingsManager;
use crate::store::Store;
use crowbar_protocol::lever::{SHARE_KIND_DISPLAY, SHARE_KIND_USE_DISPLAY, SHARE_KIND_USE_WINDOW, SHARE_KIND_WINDOW};
use std::os::fd::RawFd;
use std::path::{Path, PathBuf};
use std::task::Poll;
use std::time::{Duration, Instant};

/// Default time an idle thread's harness process stays running after its last
/// active turn, subagent, or waiting request ends (2 minutes).
pub const DEFAULT_IDLE_TIMEOUT: Duration = Duration::from_secs(2 * 60);
/// Default time a harness has to end a turn after Lever asks it to stop.
pub const DEFAULT_STOP_TIMEOUT: Duration = Duration::from_secs(5);
/// How long the harness says nothing in a turn it began itself before Lever
/// takes that turn as done. ACP gives such a turn no end of its own.
pub const DEFAULT_WAKE_QUIET: Duration = Duration::from_secs(10);
/// Minimum interval between background reconnect attempts to Fulcrum's agent
/// socket when Lever started ahead of Fulcrum or dropped the socket fail-closed.
const FULCRUM_RECONNECT_INTERVAL: Duration = Duration::from_secs(2);
/// Short timeout for non-critical proactive reconnect attempts to Fulcrum.
const FULCRUM_RECONNECT_TIMEOUT: Duration = Duration::from_millis(100);

/// Identifies which live harness process a slot belongs to.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum HarnessKey {
    /// Dedicated harness process for one thread (runs in `threads/<thread_id>`).
    Thread(String),
    /// Utility harness process for non-thread catalog queries (`models`,
    /// `efforts`, `commands`) and deleting sessions of idle threads, scoped
    /// to one harness instance ID.
    Probe(String),
    /// A process that writes one thread's title and is no thread's. It is never among the service's harness slots.
    Title(u64),
}

impl HarnessKey {
    pub fn thread_id(&self) -> Option<&str> {
        match self {
            Self::Thread(tid) => Some(tid.as_str()),
            Self::Probe(_) | Self::Title(_) => None,
        }
    }

    pub fn probe_instance_id(&self) -> Option<&str> {
        match self {
            Self::Probe(id) => Some(id.as_str()),
            Self::Thread(_) | Self::Title(_) => None,
        }
    }
}

/// Pollable stdio descriptors for one running harness process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HarnessPollFd {
    pub key: HarnessKey,
    pub stdout_fd: Option<RawFd>,
    pub stdin_fd: Option<RawFd>,
}

#[derive(Debug, PartialEq, Eq)]
enum RequestSender {
    Person,
    Thread(String),
    Unknown,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SendCaller {
    Person,
    Thread,
    Action { steer_only: bool, deadline: Instant },
}

#[derive(Clone, Copy)]
struct SendClient {
    peer_id: u64,
    caller: SendCaller,
    from_surface: bool,
}

pub struct Service {
    store: Store,
    instances: instances::InstanceCoordinator,
    fulcrum: FulcrumLink,
    captures: CaptureCoordinator,
    harnesses: slots::HarnessSlots,
    harness_factory: Box<dyn HarnessFactory>,
    next_harness_gen: u64,
    cgroups: CgroupManager,
    /// Where a thread's own files are kept, one directory a thread, such as
    /// the profile of a Chromium it starts. Lever removes a
    /// thread's directory when the thread is deleted.
    thread_files: Option<PathBuf>,
    idle_timeout: Duration,
    stop_timeout: Duration,
    wake_quiet: Duration,
    /// Lever is applying a batch of what a harness sent.
    in_harness_batch: bool,
    turns: TurnTracker,
    discovery: DiscoveryCoordinator,
    catalog: CatalogState,
    journal: WriteBehindJournal,
    mcp: McpTools,
    actions: ActionCatalog,
    peers: dispatch::PeerState,
    /// Maximum wait before an unanswered inline Share card expires.
    share_request_timeout: Duration,
    /// Serialized in-flight `foot` terminal read and bounded wait queue (#529).
    terminal_reads: terminal::TerminalReadTracker,
    /// In-turn event gathering and active `wait` tool calls (#590).
    waits: waits::WaitCoordinator,
    /// Waits that outlast their turn, and schedules (#592).
    later: later::LaterWaits,
    /// A thread's acts as root waiting on the person's ask (#566).
    root_asks: root_asks::RootAskCoordinator,
    /// Non-blocking worker invocations for non-root OS actions (`crowbar`), so
    /// long-running actions (downloads or recipes waiting on a Fulcrum ask)
    /// never stall Lever's event loop.
    pending_actions: PendingActions,
    /// Lever's bridge from the accessibility bus to Fulcrum's trees (#530).
    trees: trees::TreeBridgeState,
    /// The runs that write threads' titles.
    titles: titles::TitleCoordinator,
}

struct ServiceTiming {
    idle_timeout: Duration,
    stop_timeout: Duration,
    wake_quiet: Duration,
}

impl Service {
    /// Constructs Lever's production service backed by a watched
    /// [`SettingsManager`] (`~/.config/crowbaros/lever.json`), a non-blocking
    /// [`InstanceProber`], and a [`Keyring`].
    #[expect(
        clippy::too_many_arguments,
        reason = "public service constructor accepts injected OS ports and settings"
    )]
    pub fn with_settings(
        store: Store,
        mut settings_mgr: SettingsManager,
        harness_factory: Box<dyn HarnessFactory>,
        prober: Box<dyn InstanceProber>,
        keyring: std::sync::Arc<dyn Keyring>,
        fulcrum_wayland_socket: Option<PathBuf>,
        tool_socket: PathBuf,
        idle_timeout: Duration,
        stop_timeout: Duration,
        wake_quiet: Duration,
        discovery_debounce: Duration,
    ) -> Self {
        let legacy_free = store.free_hosted_models().unwrap_or(false);
        settings_mgr.apply_legacy_free_models_if_no_file(legacy_free);
        if let Ok(legacy_mode) = store.default_mode() {
            settings_mgr.apply_legacy_default_mode_if_no_file(&legacy_mode);
        }
        let last_pick = store.last_pick().unwrap_or_default();
        let instances = instances::InstanceCoordinator::new(settings_mgr, prober, keyring, last_pick, true, true);
        let mut svc = Self::build(
            store,
            instances,
            harness_factory,
            DiscoveryCoordinator::new_empty(discovery_debounce),
            fulcrum_wayland_socket,
            tool_socket,
            ServiceTiming {
                idle_timeout,
                stop_timeout,
                wake_quiet,
            },
        );
        svc.reconcile_discovery();
        svc.set_auto_titles(true);
        svc
    }

    fn build(
        store: Store,
        instances: instances::InstanceCoordinator,
        harness_factory: Box<dyn HarnessFactory>,
        discovery: DiscoveryCoordinator,
        fulcrum_wayland_socket: Option<PathBuf>,
        tool_socket: PathBuf,
        timing: ServiceTiming,
    ) -> Self {
        let ServiceTiming {
            idle_timeout,
            stop_timeout,
            wake_quiet,
        } = timing;
        let mut captures = CaptureCoordinator::default();
        let fulcrum = FulcrumLink::new(fulcrum_wayland_socket);
        if fulcrum.is_configured() {
            let _ = captures.ensure_worker();
        }
        let settings = instances.settings_error().is_none().then(|| instances.settings());
        let mut catalog = CatalogState::restore(&store, settings);
        if settings.is_some() && !instances.checking() {
            for inst in instances.settings().enabled_instances() {
                let version = instances.probe_of(&inst.id).and_then(|p| p.version.as_deref());
                let _ = catalog.verify(&store, inst, version);
            }
        }
        Self {
            store,
            instances,
            fulcrum,
            captures,
            harnesses: slots::HarnessSlots::default(),
            harness_factory,
            next_harness_gen: 0,
            cgroups: CgroupManager::disabled(),
            thread_files: None,
            idle_timeout,
            stop_timeout,
            wake_quiet,
            in_harness_batch: false,
            turns: TurnTracker::default(),
            discovery,
            catalog,
            journal: WriteBehindJournal::default(),
            mcp: McpTools::new(tool_socket),
            actions: ActionCatalog::new(None),
            peers: dispatch::PeerState::default(),
            share_request_timeout: shares::SHARE_REQUEST_TIMEOUT,
            terminal_reads: terminal::TerminalReadTracker::default(),
            waits: waits::WaitCoordinator::default(),
            later: later::LaterWaits::default(),
            root_asks: root_asks::RootAskCoordinator::default(),
            pending_actions: PendingActions::default(),
            trees: trees::TreeBridgeState::default(),
            titles: titles::TitleCoordinator::default(),
        }
    }

    /// The `seq` of the last event Lever sent, which a part of a thread's
    /// record read now reflects.
    pub fn event_seq(&self) -> u64 {
        self.peers.event_seq()
    }

    /// The `seq` the next event Lever sends carries.
    pub fn next_event_seq(&self) -> u64 {
        self.peers.next_event_seq()
    }

    /// The tool servers Lever hands a thread's harness.
    fn mcp_servers_for_thread(&mut self, thread_id: &str) -> Vec<McpServerSpec> {
        let perms = self.actions.permission_specs();
        self.mcp.servers_for_thread(thread_id, perms)
    }

    /// Whether Lever has seen this instance offer a provider's Models.
    fn instance_provider_models_seen(&self, instance_id: &str) -> bool {
        self.store.instance_provider_models_seen(instance_id).unwrap_or(false)
    }

    /// Whether a thread has an act as root waiting on the person.
    fn has_root_ask(&self, thread_id: &str) -> bool {
        self.root_asks.has_work_for_thread(thread_id)
    }

    fn waiting_on_person(&self, thread: &str) -> bool {
        self.fulcrum.waiting_on_person(thread) || self.recorded().waiting_on_person(thread)
    }

    /// What Lever polls to hear the root helper answer an ask.
    fn root_ask_wake_fd(&self) -> Option<RawFd> {
        self.root_asks.wake_fd()
    }

    /// The threads that have an act as root waiting on the person, on its
    /// way or kept for a root helper that is not there yet.
    fn root_ask_thread_ids(&self) -> Vec<String> {
        self.root_asks
            .thread_ids()
            .chain(
                self.store
                    .root_asks()
                    .unwrap_or_default()
                    .into_iter()
                    .map(|r| r.thread_id),
            )
            .collect()
    }

    /// Withdraws every act as root of `thread_id`: the root helper cancels
    /// each ask with Fulcrum, nothing runs, and a tool that waits is told.
    fn withdraw_root_asks(&mut self, thread_id: &str, why: &str, log: &mut Log) {
        for (record, peer, running) in self.root_asks.withdraw_thread(thread_id) {
            if let Err(err) = self.store.forget_root_ask(&record.id) {
                let _ = log.write(
                    Event::Error,
                    &format!("could not forget a withdrawn act as root: {err}"),
                );
            }
            if let Some(peer_id) = peer {
                self.peers.keep_reply(wire::PeerReply {
                    peer_id,
                    message: wire::mcp_result(
                        false,
                        if running {
                            format!("{why} The act as root had begun with the person's yes: a command is ended, and a software, power, or snapshot change finishes. Its result will not come: {}.", record.title)
                        } else {
                            format!("{why} The act as root was withdrawn, and nothing ran: {}.", record.title)
                        },
                        None,
                    ),
                    subscribe: None,
                });
            }
        }
        // Also purge unstarted DB rows queued for an unavailable root helper so they do not run after Stop.
        if let Err(err) = self.store.forget_root_asks_of(thread_id) {
            let _ = log.write(
                Event::Error,
                &format!("could not forget a thread's acts as root: {err}"),
            );
        }
    }

    /// What a share of `target` is called in a thread's record: a window by
    /// its app and title, as the thread last saw them or as Fulcrum has them.
    fn resolve_share_request_label(&mut self, _thread_id: &str, kind: &str, target: Option<&str>) -> Option<String> {
        let target = target?;
        match kind {
            SHARE_KIND_DISPLAY | SHARE_KIND_USE_DISPLAY => Some(target.to_string()),
            SHARE_KIND_WINDOW | SHARE_KIND_USE_WINDOW => {
                let norm_target = fulcrum::normalize_window_id(target);
                let win = self.fetch_fulcrum_snapshot().and_then(|s| {
                    s.windows
                        .into_iter()
                        .find(|w| fulcrum::normalize_window_id(&w.id) == norm_target)
                });
                if let Some(win) = win {
                    let app = short_app_label(&win.app_id);
                    let title = win.title.trim();
                    if !app.is_empty() && !title.is_empty() && !title.eq_ignore_ascii_case(app) {
                        return Some(format!("{app} — {title}"));
                    }
                    if !title.is_empty() {
                        return Some(title.to_string());
                    }
                    if !app.is_empty() {
                        return Some(app.to_string());
                    }
                }
                Some(target.to_string())
            }
            _ => None,
        }
    }

    /// Reconciles per-instance discovery watchers/runners against the current
    /// settings file.
    fn reconcile_discovery(&mut self) {
        self.discovery.reconcile(&self.instances);
    }

    /// Resumes any discovery scan that was skipped while `instance_id`'s
    /// keyring secrets were locked.
    fn resume_deferred_discovery_for(&mut self, instance_id: &str) {
        self.discovery.resume_deferred_for(instance_id);
    }

    /// Whether a thread's history is being read from its harness.
    fn loading_history(&self, thread_id: &str) -> bool {
        self.discovery.is_loading_history(thread_id)
    }

    /// Whether anything of a thread, or of an instance's probe, still needs
    /// the harness process in this slot.
    fn slot_has_active_work(&self, key: &HarnessKey) -> bool {
        self.turns.has_active_work_for(key)
            || key.thread_id().is_some_and(|tid| {
                self.terminal_reads.has_work_for_thread(tid)
                    || self.captures.has_work_for_thread(tid)
                    || self.waits.has_work_for_thread(tid)
                    || self.pending_actions.has_work_for_thread(tid)
            })
            || self.catalog.has_active_work_for(key)
            || self.discovery.has_active_work_for(key)
            || self
                .harnesses
                .harness(key)
                .is_some_and(|h| h.probing_models() || h.has_pending_events())
    }

    /// Starts the idle clock of each harness nothing needs, and stops it for
    /// each that something does.
    fn refresh_idle_timers(&mut self) {
        for key in self.harnesses.keys() {
            let active = self.slot_has_active_work(&key);
            self.harnesses.note_active(&key, active);
        }
    }

    /// The harness processes Lever has running, a title's run among them:
    /// what ending another harness's processes, or reaping orphans, must
    /// leave alone.
    fn active_harness_pids(&self, exclude: Option<&HarnessKey>) -> Vec<u32> {
        self.harnesses
            .pids_except(exclude)
            .chain(self.titles.run_pids())
            .collect()
    }

    fn classify_sender(&self, peer: Option<crate::channel::PeerProcess>) -> RequestSender {
        let Some(peer) = peer else {
            return RequestSender::Unknown;
        };
        request_sender(peer.start_time, crate::sys::start_time(peer.pid), || {
            self.cgroups.thread_id_for_pid(peer.pid)
        })
    }

    fn request_from_thread(&self) -> bool {
        matches!(
            self.peers.request_sender(),
            Some(RequestSender::Thread(_) | RequestSender::Unknown)
        )
    }

    /// The Share cards that wait, and what the threads were shown, with the
    /// replies kept for the tools that wait on them.
    fn share_cards(&mut self) -> ShareCards<'_> {
        ShareCards::new(&mut self.turns, &mut self.peers)
    }

    /// Records one Agent input act (including exact typed text for `type`) in
    /// Lever's SQLite thread record and broadcasts it to subscribed peers.
    fn record_input_act(
        &mut self,
        thread_id: &str,
        turn: u64,
        subagent_id: Option<&str>,
        op: &shares::PendingInputOp,
        ok: bool,
        error_text: Option<&str>,
    ) -> Vec<wire::Broadcast> {
        let win_label = self
            .resolve_share_request_label(thread_id, SHARE_KIND_USE_WINDOW, Some(op.window_id()))
            .unwrap_or_else(|| op.window_id().to_string());
        let (title, detail) = shares::format_input_act_record(op, &win_label, error_text);
        let call_id = format!("input-{}", crate::sys::random_hex(6));
        let state = if ok {
            crowbar_protocol::lever::ActState::Done
        } else {
            crowbar_protocol::lever::ActState::Failed
        };
        self.record().own_act(
            thread_id,
            turn,
            subagent_id,
            own_act::OwnAct {
                call_id: &call_id,
                kind: "input",
                title: &title,
                state: &state,
                detail: detail.as_deref(),
            },
        )
    }

    /// Keeps a reply for a peer other than the one whose request is in hand,
    /// to go once that request is answered or Lever next wakes.
    fn reply_later(&mut self, reply: wire::PeerReply) {
        self.peers.keep_reply(reply);
    }

    /// As [`Self::reply_later`], for each of `replies`.
    fn reply_later_all(&mut self, replies: impl IntoIterator<Item = wire::PeerReply>) {
        self.peers.keep_replies(replies);
    }

    /// Cancels the captures and the actions a turn still has on their way,
    /// and tells each tool that waits on one why.
    fn cancel_turn_work(&mut self, thread_id: &str, turn: u64, capture_why: &str, action_why: &str) {
        self.captures.cancel_for_turn(thread_id, Some(turn), capture_why);
        let cancelled_actions = self.pending_actions.cancel_for_turn(thread_id, Some(turn), action_why);
        self.reply_later_all(cancelled_actions);
    }

    /// A thread's record as it is to be read.
    fn recorded(&self) -> Recorded<'_> {
        Recorded::new(&self.store, &self.journal, &self.turns)
    }

    /// The in-turn waits, with a thread's record to read beside them.
    fn waits_beside_record(&mut self) -> (&mut waits::WaitCoordinator, Recorded<'_>) {
        (&mut self.waits, Recorded::new(&self.store, &self.journal, &self.turns))
    }

    /// What writes a thread's record.
    fn record(&mut self) -> Recorder<'_> {
        Recorder::new(&self.store, &mut self.journal, &mut self.turns)
    }

    pub(super) fn recover_recorded_thread(&mut self, thread_id: &str, log: &mut Log) -> Vec<wire::Broadcast> {
        let key = HarnessKey::Thread(thread_id.to_owned());
        if self.slot_has_active_work(&key) {
            self.journal.keep_recorded_recovery(thread_id);
            return Vec::new();
        }
        self.record().interrupt_recorded_thread(thread_id, log)
    }

    fn finish_tasks(&mut self, log: &mut Log) -> Vec<wire::Broadcast> {
        Recorder::new(&self.store, &mut self.journal, &mut self.turns).finish_tasks(
            |thread| {
                self.harnesses
                    .harness(&HarnessKey::Thread(thread.to_owned()))
                    .is_some_and(Harness::has_pending_events)
            },
            log,
        )
    }

    /// Configures per-thread control group management (called by `crowbar-lever`
    /// at startup).
    pub fn set_cgroups(&mut self, cgroups: CgroupManager) {
        self.cgroups = cgroups;
    }

    fn pending_share_alias(&self, target: &str) -> Option<String> {
        self.turns.shares().alias(target)
    }

    fn check_thread_allowances(&mut self, caller: &str, target: &str) -> Option<crate::wayland::AllowanceCheck> {
        self.fulcrum
            .check_allowances(caller, target, self.pending_share_alias(target))
    }

    fn thread_allowance_wait(&self, check: &crate::wayland::AllowanceCheck) -> Duration {
        self.fulcrum.allowance_wait(check)
    }

    fn poll_thread_allowances(&mut self, check: &crate::wayland::AllowanceCheck) -> std::task::Poll<bool> {
        self.drain_fulcrum_events();
        self.fulcrum.poll_allowances(check)
    }

    /// Takes what Fulcrum sent on Lever's own connection, and notes whether
    /// that connection went or came back.
    fn drain_fulcrum_events(&mut self) {
        self.fulcrum.drain_events();
        self.sync_fulcrum_wayland_generation();
    }

    /// Whether Fulcrum says the desktop is locked.
    fn desktop_locked(&self) -> bool {
        self.fulcrum.is_desktop_locked()
    }

    /// What ends each time Fulcrum or a wait woke Lever: the idle clocks are
    /// set, and the effects leave with the change in what works and waits,
    /// and with the replies kept for other peers.
    fn settle(&mut self, mut effects: wire::Effects) -> wire::Effects {
        self.refresh_idle_timers();
        effects.broadcasts.extend(self.turns.activity_changed());
        effects.replies.extend(self.drain_peer_replies());
        effects
    }

    pub(super) fn fetch_fulcrum_snapshot(&mut self) -> Option<fulcrum::DesktopContext> {
        let snap = self.fulcrum.fetch_snapshot(fulcrum::SNAPSHOT_TIMEOUT);
        self.sync_fulcrum_wayland_generation();
        snap
    }

    /// Runs `f` against `thread_id`'s Wayland socket (or an ephemeral socket
    /// when `key != thread_id`, such as a `"pending:..."` alias).
    pub(super) fn with_thread_wayland_socket<T>(
        &mut self,
        thread_id: &str,
        key: &str,
        f: impl FnOnce(&Path) -> Result<T, fulcrum::FulcrumError>,
    ) -> Result<T, fulcrum::FulcrumError> {
        let (path, ephemeral_id) = if key == thread_id {
            let Some(res) = self.fulcrum.ensure_thread_socket(thread_id, fulcrum::SNAPSHOT_TIMEOUT) else {
                return Err(fulcrum::FulcrumError::Unavailable(
                    "Fulcrum is not configured.".to_string(),
                ));
            };
            (res.map_err(fulcrum::FulcrumError::Unavailable)?, None)
        } else {
            let Some(res) = self.fulcrum.create_ephemeral_socket(key, fulcrum::SNAPSHOT_TIMEOUT) else {
                return Err(fulcrum::FulcrumError::Unavailable(
                    "Fulcrum is not configured.".to_string(),
                ));
            };
            let (id, p) = res.map_err(fulcrum::FulcrumError::Unavailable)?;
            (p, Some(id))
        };
        self.sync_fulcrum_wayland_generation();
        let res = f(&path);
        if let Some(id) = ephemeral_id {
            self.fulcrum.destroy_ephemeral_socket(id);
            self.sync_fulcrum_wayland_generation();
        }
        res
    }

    /// The thread's own Fulcrum Wayland socket, made if it has none yet: the
    /// `WAYLAND_DISPLAY` of its harness and of every `crowbar` it runs. `None`
    /// when Lever has no Fulcrum connection or Fulcrum made no socket, which
    /// is logged.
    pub(super) fn thread_wayland_socket(&mut self, thread_id: &str, log: &mut Log) -> Option<PathBuf> {
        match self
            .fulcrum
            .ensure_thread_socket(thread_id, fulcrum::SNAPSHOT_TIMEOUT)?
        {
            Ok(path) => Some(path),
            Err(err) => {
                let _ = log.write(
                    Event::Error,
                    &format!("could not create Wayland socket for {thread_id}: {err}"),
                );
                None
            }
        }
    }

    fn poll_thread_display(&mut self, thread_id: &str, log: &mut Log) -> Poll<Option<PathBuf>> {
        let display = self.fulcrum.poll_thread_socket(thread_id);
        self.sync_fulcrum_wayland_generation();
        display.map(|result| {
            result.unwrap_or_else(|err| {
                let _ = log.write(
                    Event::Error,
                    &format!("could not create Wayland socket for {thread_id}: {err}"),
                );
                None
            })
        })
    }

    fn cancel_thread_socket_request(&mut self, thread_id: &str) {
        self.fulcrum.cancel_socket_request(thread_id);
    }

    fn next_held_start_wait(&self) -> Option<Duration> {
        self.harnesses
            .held_starts()
            .map(|tid| self.fulcrum.socket_wait(tid))
            .min()
    }

    fn take_released_holds(&mut self) -> Vec<(String, slots::Held)> {
        self.harnesses
            .take_released(|tid| self.fulcrum.socket_wait(tid).is_zero())
    }

    /// Marks running per-thread harnesses stale whenever Fulcrum's Wayland
    /// manager connection dropped or reconnected (e.g. Fulcrum restarted), so
    /// harnesses pick up fresh `WAYLAND_DISPLAY` sockets once idle.
    pub(super) fn sync_fulcrum_wayland_generation(&mut self) {
        if self.fulcrum.take_reconnected() {
            self.captures.clear_sessions();
            self.trees.on_fulcrum_reconnected();
            self.waits.on_fulcrum_reconnected();
            self.harnesses.mark_thread_slots_env_stale();
        }
    }

    fn defer_broadcast(&mut self, broadcast: wire::Broadcast) {
        self.peers.keep_broadcasts([broadcast]);
    }

    fn defer_broadcasts(&mut self, broadcasts: impl IntoIterator<Item = wire::Broadcast>) {
        self.peers.keep_broadcasts(broadcasts);
    }

    fn take_deferred_broadcasts(&mut self) -> Vec<wire::Broadcast> {
        self.peers.take_broadcasts()
    }

    /// Drains any deferred peer replies queued by a request handler (such as
    /// `answer-share` or `stop` unblocking a paused MCP tool peer).
    fn drain_peer_replies(&mut self) -> Vec<wire::PeerReply> {
        self.peers.take_replies()
    }

    pub fn fulcrum_wayland_fd(&self) -> Option<RawFd> {
        self.fulcrum.fd()
    }

    pub fn fulcrum_wayland_wants_write(&mut self) -> bool {
        self.fulcrum.wants_write()
    }

    pub fn capture_worker_fd(&self) -> Option<RawFd> {
        self.captures.fd()
    }

    pub fn actions_watcher_fd(&self) -> Option<RawFd> {
        self.actions.watcher_fd()
    }

    /// Refreshes the OS action catalog on demand and marks running harnesses
    /// stale whenever the catalog changes so OpenCode permission rules update
    /// once idle.
    pub(super) fn refresh_actions(&mut self) -> bool {
        refresh_actions_catalog(&mut self.actions, &mut self.harnesses)
    }

    /// Handles an `inotify` event on the `crowbar` command binary, reloading
    /// its action catalog and marking running harnesses stale so permissions
    /// refresh once idle.
    pub fn on_actions_changed(&mut self, log: &mut Log) {
        let had_tools = !self.actions.tools().is_empty();
        match self.actions.on_watcher_readable() {
            Ok(true) => {
                let count = self.actions.tools().len();
                let _ = log.write(
                    Event::Harness,
                    &format!("reloaded {count} OS action tool(s) from crowbar describe"),
                );
                self.harnesses.mark_all_env_stale();
            }
            Ok(false) => {}
            Err(err) => {
                if had_tools {
                    self.harnesses.mark_all_env_stale();
                }
                let _ = log.write(Event::Error, &format!("could not reload crowbar actions: {err}"));
            }
        }
    }

    /// Attempts to re-establish Lever's persistent Wayland manager connection
    /// to Fulcrum when configured and currently disconnected.
    pub(super) fn maybe_reconnect_fulcrum(&mut self, force: bool) {
        self.fulcrum
            .reconnect_if_needed(FULCRUM_RECONNECT_TIMEOUT, FULCRUM_RECONNECT_INTERVAL, force);
        self.sync_fulcrum_wayland_generation();
    }

    fn next_fulcrum_reconnect(&self) -> Option<Duration> {
        self.fulcrum.next_reconnect_wait(FULCRUM_RECONNECT_INTERVAL)
    }

    /// How long until a `HarnessStarted` turn may be taken as done once quiet,
    /// returning `None` while any act, waiting request, subagent, or terminal
    /// read still holds it.
    fn harness_turn_quiet_in(&self, tid: &str, active: &turns::WorkingTurn) -> Option<Duration> {
        if self.terminal_reads.has_work_for_turn(tid, active.turn)
            || self.captures.has_work_for_turn(tid, active.turn)
            || self.waits.has_work_for_turn(tid, active.turn)
            || self.root_asks.has_work_for_turn(tid, active.turn)
            || self.pending_actions.has_work_for_turn(tid, active.turn)
        {
            return None;
        }
        self.turns.harness_turn_quiet_in(tid, active, self.wake_quiet)
    }

    /// The turns a harness began that were asked to stop, have said nothing
    /// since, and have nothing of theirs still on its way.
    fn harness_turns_stopped_and_quiet(&self) -> Vec<(String, u64)> {
        // Quiet HarnessStarted turns with no active work after Stop end as stopped without killing the harness.
        let mut stopped_quiet: Vec<(String, u64)> = self
            .turns
            .working_turns()
            .filter(|(tid, t)| {
                let TurnDispatch::HarnessStarted {
                    last_heard, open_acts, ..
                } = &t.dispatch
                else {
                    return false;
                };
                // Scope hold checks to `t.turn` so work on older turns (with their own stop timers) does not block.
                t.stop_asked
                    .is_some_and(|asked| asked.elapsed() >= self.stop_timeout && *last_heard <= asked)
                    && open_acts.is_empty()
                    && !self
                        .turns
                        .waiting_requests()
                        .any(|w| &w.thread_id == *tid && w.turn == t.turn)
                    && !self
                        .turns
                        .shares()
                        .waiting_shares()
                        .any(|w| &w.thread_id == *tid && w.turn == t.turn)
                    && !self.terminal_reads.has_work_for_turn(tid, t.turn)
                    && !self.captures.has_work_for_turn(tid, t.turn)
                    && !self.waits.has_work_for_turn(tid, t.turn)
                    && !self.pending_actions.has_work_for_turn(tid, t.turn)
                    && !self
                        .turns
                        .working_subagents()
                        .any(|s| &s.thread_id == *tid && s.turn == t.turn)
            })
            .map(|(tid, t)| (tid.clone(), t.turn))
            .collect();
        stopped_quiet.sort();
        stopped_quiet
    }

    /// The turns that were asked to stop and have not within the time a
    /// harness has to.
    fn turns_overdue_to_stop(&self) -> Vec<(String, u64)> {
        let mut overdue: Vec<(String, u64)> = self
            .turns
            .working_turns()
            .filter(|(_, t)| t.stop_asked.is_some_and(|asked| asked.elapsed() >= self.stop_timeout))
            .map(|(tid, t)| (tid.clone(), t.turn))
            .collect();
        overdue.sort();
        overdue
    }

    /// The turns a harness began that have been quiet for as long as Lever
    /// waits before it takes such a turn as done.
    fn harness_turns_gone_quiet(&self) -> Vec<(String, u64)> {
        let mut quiet: Vec<(String, u64)> = self
            .turns
            .working_turns()
            .filter(|(tid, active)| {
                self.harness_turn_quiet_in(tid, active)
                    .is_some_and(|left| left.is_zero())
            })
            .map(|(tid, active)| (tid.clone(), active.turn))
            .collect();
        quiet.sort();
        quiet
    }

    /// The threads with a subagent that was asked to stop and has not within
    /// the time a harness has to.
    fn threads_overdue_to_stop_a_subagent(&self) -> Vec<String> {
        let mut overdue_subagent_threads: Vec<String> = self
            .turns
            .working_subagents()
            .filter(|s| s.stop_asked.is_some_and(|asked| asked.elapsed() >= self.stop_timeout))
            .map(|s| s.thread_id.clone())
            .collect();
        overdue_subagent_threads.sort();
        overdue_subagent_threads.dedup();
        overdue_subagent_threads
    }

    /// Whether a harness, or a title's run, has read what Lever has yet to
    /// apply.
    fn harness_events_pending(&self) -> bool {
        self.harnesses.any_pending_events() || self.titles.has_pending_events()
    }

    /// The soonest of what the service keeps itself and waits on: an end the
    /// store has yet to take, a Stop or a change of mode a harness has yet to
    /// answer, a turn a harness began going quiet, the next discovery, a
    /// Share card, a terminal read, an in-turn wait, an act as root, the next
    /// try at Fulcrum, and a title's run.
    fn own_next_wait(&self) -> Option<Duration> {
        let retry = self.recorded().retry_wait();
        let stop = self
            .turns
            .working_turns()
            .filter_map(|(_, t)| t.stop_asked)
            .chain(self.turns.working_subagents().filter_map(|s| s.stop_asked))
            .map(|asked| self.stop_timeout.saturating_sub(asked.elapsed()))
            .chain(self.catalog.min_mode_wait(self.stop_timeout))
            .min();
        let quiet = self
            .turns
            .working_turns()
            .filter_map(|(tid, active)| self.harness_turn_quiet_in(tid, active))
            .min();
        let discovery = self.discovery.next_wait(Instant::now());
        let share_timeout = self.turns.shares().next_request_timeout(self.share_request_timeout);
        let terminal_timeout = self.terminal_reads.next_timeout();
        let wait_timeout = self.waits.next_timeout();
        let root_ask_timeout = self.root_asks.next_timeout();
        let fulcrum_reconnect = self.next_fulcrum_reconnect();
        let title_timeout = self.titles.next_timeout();
        [
            retry,
            stop,
            quiet,
            discovery,
            share_timeout,
            terminal_timeout,
            wait_timeout,
            root_ask_timeout,
            fulcrum_reconnect,
            title_timeout,
        ]
        .into_iter()
        .flatten()
        .min()
    }

    /// The change in what works and waits, when there is one since Lever
    /// last told its peers.
    fn activity_changed(&mut self) -> Option<wire::Broadcast> {
        self.turns.activity_changed()
    }

    /// Whether a Share card waits on the person.
    fn any_share_waits(&self) -> bool {
        self.turns.shares().any_share_waits()
    }

    /// Cancels the captures and the actions a peer that is gone still had
    /// on their way.
    fn cancel_peer_work(&mut self, peer_id: u64, why: &str) {
        self.captures.cancel_for_peer(peer_id, why);
        self.pending_actions.cancel_peer(peer_id);
    }

    fn disconnected_tools(&mut self) -> Vec<u64> {
        self.mcp.take_disconnected()
    }

    /// Forgets what the service kept to answer a peer that is gone.
    fn forget_peer(&mut self, peer_id: u64) {
        self.mcp.disconnect(peer_id);
        self.catalog.on_peer_gone(peer_id);
        self.turns.on_peer_gone(peer_id);
        self.discovery.on_peer_gone(peer_id);
        self.instances.on_peer_gone(peer_id);
    }

    /// Stops the worker that takes captures off Lever's loop.
    fn stop_capture_worker(&mut self) {
        self.captures.shutdown();
    }

    /// Closes Lever's connection to Fulcrum, which takes back every
    /// allowance kept in memory and every thread's socket at once.
    fn close_fulcrum(&mut self) {
        self.fulcrum.shutdown();
    }

    /// Saves what the record has yet to take, marks what still works or
    /// waits as closed, and closes the store.
    fn close_record(mut self, log: &mut Log) -> Result<(), String> {
        // Flush pending endings before marking remaining working/waiting state closed so shutdown leaves SQLite consistent.
        self.record().save_endings();
        if let Err(err) = self
            .store
            .interrupt_all_working(unix_now())
            .and_then(|_| self.store.withdraw_all_waiting())
        {
            store_failed(log, &err);
        }
        self.record().save_endings();
        self.store.close()
    }
}

fn request_sender(
    started_at_connect: Option<u64>,
    started_now: Option<u64>,
    owner: impl FnOnce() -> Option<String>,
) -> RequestSender {
    match (started_at_connect, started_now) {
        (Some(then), Some(now)) if then == now => owner().map_or(RequestSender::Person, RequestSender::Thread),
        _ => RequestSender::Unknown,
    }
}

#[cfg(test)]
mod sender_tests {
    use super::{RequestSender, request_sender};

    #[test]
    fn only_the_process_that_connected_and_is_in_no_thread_counts_as_the_person() {
        assert_eq!(request_sender(Some(7), Some(7), || None), RequestSender::Person);
        assert_eq!(
            request_sender(Some(7), Some(7), || Some("work".into())),
            RequestSender::Thread("work".into())
        );
        for (then, now) in [(Some(7), None), (Some(7), Some(9)), (None, Some(7))] {
            assert_eq!(request_sender(then, now, || None), RequestSender::Unknown);
            assert_eq!(
                request_sender(then, now, || Some("work".into())),
                RequestSender::Unknown
            );
        }
    }
}
