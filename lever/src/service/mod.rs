//! Lever's core service controller: owns the SQLite thread store, per-thread
//! harness processes and control groups, active turns across
//! concurrent threads, discovery, catalog caching, and Lever's wire messages.

mod action_worker;
mod capabilities;
mod captures;
mod catalog;
mod closing;
mod command_process;
mod compaction;
mod coords;
mod decisions;
mod decode;
mod delegate_access;
mod delegation;
mod discovery;
mod dispatch;
mod events;
mod fulcrum_link;
mod goal_account;
mod harness_gone;
mod harness_io;
mod idle_windows;
mod instance_resolve;
mod instances;
mod journal;
mod later;
mod lifecycle;
mod machine_events;
mod mcp_tools;
mod notices;
mod ops;
mod own_act;
mod projects;
mod proposed;
mod queue;
mod record;
mod record_parts;
mod requests;
mod retry;
mod root_asks;
mod secrets;
mod share_audit_state;
mod share_cards;
mod share_ledger;
mod shared_pictures;
mod shares;
mod sides;
mod slots;
mod socket;
mod starts;
mod stop;
mod subagents;
mod suggestions;
mod system_copy;
mod terminal;
#[cfg(any(test, feature = "test-support"))]
mod test_support;
mod thread_access;
mod thread_recordings;
mod titles;
mod trees;
mod turns;
mod videos;
mod waits;
mod wake;
mod wire;
mod workspace;

pub use captures::sweep_stale_captures_dir;
pub use discovery::DEFAULT_DISCOVERY_DEBOUNCE;
pub(crate) use secrets::sweep_stale_secrets;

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
            "INSERT INTO threads (id, harness_instance, harness_name, mode, title, cwd, created_at, updated_at) VALUES ('thread', 'opencode', 'OpenCode', 'ask-first', 'Thread', '/', ?1, ?1)",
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
            "INSERT INTO threads (id, harness_instance, harness_name, mode, title, cwd, created_at, updated_at) VALUES ('thread', 'opencode', 'OpenCode', 'ask-first', 'Thread', '/', ?1, ?1)",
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
        let ended = serde_json::to_value(&effects.broadcasts[0].message).unwrap();
        assert_eq!(ended["event"], "interrupted");
        assert!(ended["retry"]["ask"].is_string(), "{ended}");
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
    fn an_act_of_levers_own_that_is_not_saved_marks_the_turn_incomplete() {
        let dir = std::env::temp_dir().join(format!("crowbar-lever-lost-act-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let store = Store::open(&dir.join("lever.sqlite"), 1).unwrap();
        let mut turns = turns::TurnTracker::default();
        let mut journal = journal::WriteBehindJournal::default();
        let db = rusqlite::Connection::open(dir.join("lever.sqlite")).unwrap();
        db.execute_batch(
            "INSERT INTO threads (id, harness_instance, harness_name, mode, title, cwd, created_at, updated_at) VALUES ('thread', 'opencode', 'OpenCode', 'ask-first', 'Thread', '/', 1, 1);
             INSERT INTO turns (thread_id, turn_number, message, state, created_at) VALUES ('thread', 1, 'Message', 'failed', 1);
             CREATE TRIGGER refuse BEFORE INSERT ON acts BEGIN SELECT RAISE(ABORT, 'full'); END;",
        )
        .unwrap();
        let act = own_act::OwnAct {
            call_id: "input-1",
            kind: "input",
            title: "Click",
            state: &crowbar_protocol::lever::ActState::Done,
            detail: None,
        };
        let told = record::Recorder::new(&store, &mut journal, &mut turns).own_act("thread", 1, None, act);
        assert!(told.is_empty());
        assert_eq!(journal.retry_wait(), Some(journal::UNSAVED_RETRY));
        journal.flush(&store);
        assert_eq!(journal.retry_wait(), None);
        assert!(store.get_thread("thread").unwrap().unwrap().turns[0].incomplete);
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
            "INSERT INTO threads (id, harness_instance, harness_name, mode, title, cwd, created_at, updated_at) VALUES ('thread', 'opencode', 'OpenCode', 'ask-first', 'Thread', '/', ?1, ?1)",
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
            "INSERT INTO threads (id,harness_instance,harness_name,mode,title,cwd,created_at,updated_at) VALUES
                ('parent','opencode','OpenCode','ask-first','Parent','/',{now},{now}), ('child','opencode','OpenCode','ask-first','Child','/',{now},{now});
             INSERT INTO turns (thread_id,turn_number,message,state,created_at) VALUES
                ('parent',1,'Parent message','done',{now}), ('child',1,'Message','working',{now});
             INSERT INTO task_groups (id,folder_id,parent_thread,parent_turn,caller_key,request_hash,created_at)
                VALUES ('group','folder','parent',1,'caller','hash',{now});
             INSERT INTO tasks (id,effort,at,seq,person_chose,group_id,position,instance,model,cwd,access,limited_to,state,created_at,ended_at,child_thread,child_turn)
                VALUES ('task','high',0,1,0,'group',0,'instance','model','/','read-only','commands','working',{now},NULL,'child',1);"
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
            "INSERT INTO threads (id,harness_instance,harness_name,mode,title,cwd,created_at,updated_at) VALUES ('thread','opencode','OpenCode','ask-first','Thread','/',?1,?1)",
            [now],
        )
        .unwrap();
        db.execute(
            "INSERT INTO turns (thread_id,turn_number,message,state,created_at,ended_at) VALUES ('thread',1,'Message','done',?1,?1)",
            [now],
        )
        .unwrap();
        db.execute(
            "INSERT INTO subagents (id,harness_instance,thread_id,turn_number,harness_session_id,title,state,created_at,seq) VALUES
                ('sub','opencode','thread',1,'session','Helper','working',?1,1),
                ('stale','opencode','thread',1,'stale-session','Stale helper','working',?1,2)",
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
    fn losing_a_stale_subagent_interrupts_the_assignment_and_preserves_the_completed_turn() {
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
            "INSERT INTO threads (id,harness_instance,harness_name,mode,title,cwd,created_at,updated_at) VALUES
                ('parent','opencode','OpenCode','ask-first','Parent','/',{now},{now}), ('child','opencode','OpenCode','ask-first','Child','/',{now},{now});
             INSERT INTO turns (thread_id,turn_number,message,state,created_at,ended_at) VALUES
                ('parent',1,'Parent message','done',{now},{now}), ('child',1,'Message','done',{now},{now});
             INSERT INTO subagents (id,harness_instance,thread_id,turn_number,harness_session_id,title,state,created_at,seq)
                VALUES ('sub','opencode','child',1,'session','Helper','working',{now},1);
             INSERT INTO task_groups (id,folder_id,parent_thread,parent_turn,caller_key,request_hash,created_at)
                VALUES ('group','folder','parent',1,'caller','hash',{now});
             INSERT INTO tasks (id,effort,at,seq,person_chose,group_id,position,instance,model,cwd,access,limited_to,state,created_at,ended_at,child_thread,child_turn)
                VALUES ('task','high',0,1,0,'group',0,'instance','model','/','read-only','commands','working',{now},NULL,'child',1);"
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
        let outcome: (String, String, String, Option<i64>) = db
            .query_row(
                "SELECT t.state, c.state, g.delivery, g.return_turn FROM tasks t
                 JOIN turns c ON c.thread_id=t.child_thread AND c.turn_number=t.child_turn
                 JOIN task_groups g ON g.id=t.group_id
                 WHERE t.id='task' AND t.ended_at IS NOT NULL",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .unwrap();
        assert_eq!(outcome, ("interrupted".into(), "done".into(), "manual".into(), None));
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
            "INSERT INTO threads (id,harness_instance,harness_name,mode,title,cwd,created_at,updated_at) VALUES ('thread','opencode','OpenCode','ask-first','Thread','/',?1,?1)",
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
}
#[cfg(any(test, feature = "test-support"))]
pub use test_support::{Broadcast, Effects, PeerReply, RequestOutcome};
pub use wire::{DRAWER_LIST_SUBSCRIPTION, THREAD_LIST_SUBSCRIPTION, names_a_thread, unix_now};

use action_worker::{
    ActionInvocationRequest, CapturePlace, PendingActions, Sight, ViewedCall, ViewedJob, is_own_tool,
    refresh_actions_catalog, runs_code, share_out,
};
use captures::CaptureCoordinator;
use catalog::CatalogState;
use discovery::DiscoveryCoordinator;
use fulcrum_link::FulcrumLink;
use journal::WriteBehindJournal;
use mcp_tools::{AnswerPlace, McpTools};
use record::{Recorded, Recorder};
use share_audit_state::CaptureId;
use share_cards::ShareCards;
use shares::short_app_label;
use turns::{TurnDispatch, TurnTracker};
use wire::store_failed;

use crate::actions::ActionCatalog;
use crate::cgroup::CgroupManager;
use crate::discovery::DiscoveryWaits;
use crate::fulcrum;
use crate::harness::{Harness, HarnessFactory};
use crate::keyring::Keyring;
use crate::log::{Event, Log};
use crate::probe::InstanceProber;
use crate::settings::SettingsManager;
use crate::store::{ActPlace, Store};
use crowbar_protocol::lever::{
    ActState, SHARE_KIND_DISPLAY, SHARE_KIND_USE_DISPLAY, SHARE_KIND_USE_WINDOW, SHARE_KIND_WINDOW,
};
use std::collections::{BTreeSet, HashMap, HashSet};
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
    /// An ephemeral headless harness process generating one image. It is never among the service's harness slots.
    ImageGen(u64),
}

impl HarnessKey {
    pub fn thread_id(&self) -> Option<&str> {
        match self {
            Self::Thread(tid) => Some(tid.as_str()),
            Self::Probe(_) | Self::Title(_) | Self::ImageGen(_) => None,
        }
    }

    pub fn probe_instance_id(&self) -> Option<&str> {
        match self {
            Self::Probe(id) => Some(id.as_str()),
            Self::Thread(_) | Self::Title(_) | Self::ImageGen(_) => None,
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
    in_harness_batch: Option<BTreeSet<String>>,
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
        discovery_waits: impl Into<DiscoveryWaits>,
    ) -> Self {
        settings_mgr.restore_free_models_if_no_file(store.free_hosted_models().unwrap_or(false));
        if let Ok(Some(mode)) = store.default_mode() {
            settings_mgr.restore_default_mode_if_no_file(&mode);
        }
        let last_pick = store.last_pick().unwrap_or_default();
        let instances = instances::InstanceCoordinator::new(
            settings_mgr,
            prober,
            keyring,
            last_pick,
            true,
            true,
            #[cfg(any(test, feature = "test-support"))]
            harness_factory
                .isolate_stores_for_test()
                .then(|| store.path().with_file_name("home")),
        );
        let mut svc = Self::build(
            store,
            instances,
            harness_factory,
            DiscoveryCoordinator::new_empty(discovery_waits),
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
        let mut service = Self {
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
            in_harness_batch: None,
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
        };
        let _ = service.refresh_report_harnesses();
        service.capabilities().remember_initial_status();
        service.restore_shared_pictures();
        for (side, parent) in service.store.attached_sides().unwrap_or_default() {
            service.turns.remember_side(&side, Some(&parent));
        }
        for delegate in service.store.attached_delegates().unwrap_or_default() {
            service.turns.remember_delegate(delegate);
        }
        service.restore_access_choices();
        service.restore_queued_work();
        service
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

    /// Whether Lever has seen this instance offer a provider's Models.
    fn instance_provider_models_seen(&self, instance_id: &str) -> bool {
        self.store.instance_provider_models_seen(instance_id).unwrap_or(false)
    }

    fn forget_catalogs(&mut self, instance: &str, log: &mut Log) {
        self.catalog.forget_version(instance);
        self.forget_instance_offers(instance, log);
    }

    fn forget_instance_offers(&mut self, instance: &str, log: &mut Log) {
        self.catalog.forget_instance_offers(&self.store, instance, log);
    }

    /// Whether a thread has an act as root waiting on the person.
    fn has_root_ask(&self, thread_id: &str) -> bool {
        self.root_asks.has_work_for_thread(thread_id)
    }

    /// Whether an act as root of the thread's is kept, or whether one is
    /// cannot be read.
    fn may_have_root_ask(&self, thread: &str) -> bool {
        self.store
            .stored_root_ask_threads()
            .map_or(true, |owners| owners.iter().any(|owner| owner == thread))
    }

    fn remote_status(&self) -> crowbar_protocol::lever::RemoteStatus {
        let mut status = crowbar_protocol::lever::RemoteStatus {
            roots: self.fulcrum.asking_threads(),
            shares: self
                .turns
                .shares()
                .waiting_shares()
                .filter(|share| !share.resolving)
                .map(|share| share.thread_id.clone())
                .collect(),
            ..Default::default()
        };
        status.shares.sort_unstable();
        status.shares.dedup();
        for waiting in self.turns.waiting_requests() {
            let place = match waiting.target {
                turns::RequestTarget::Harness(_)
                | turns::RequestTarget::Access
                | turns::RequestTarget::DeferredSecret => Some(AnswerPlace::Phone),
                turns::RequestTarget::Bridge(peer) => self.answer_place(peer).map(|place| {
                    let unnamed = waiting.record.subagent.is_some() && waiting.record.secret.is_none();
                    if unnamed { AnswerPlace::Desktop } else { place }
                }),
            };
            match place {
                Some(AnswerPlace::Phone) => status
                    .prompts
                    .entry(waiting.thread_id.clone())
                    .or_default()
                    .push(wire::request_wire(&waiting.record)),
                Some(AnswerPlace::Desktop) => status.desktop.push(waiting.thread_id.clone()),
                None => {}
            }
        }
        status.desktop.sort_unstable();
        status.desktop.dedup();
        for prompts in status.prompts.values_mut() {
            prompts.sort_unstable_by(|a, b| a.id.cmp(&b.id));
        }
        status
    }

    fn waiting_on_person(&self, thread: &str) -> bool {
        self.fulcrum.waiting_on_person(thread) || self.recorded().waiting_on_person(thread)
    }

    /// What Lever polls to hear of a thread's recording.
    fn recording_wake_fd(&self) -> Option<RawFd> {
        self.captures.recording_wake_fd()
    }

    /// Whether the Agent's surface is there to ask the person in.
    fn has_surface(&self) -> bool {
        self.peers.has_surface()
    }

    fn drawer_shows(&self, thread: &str) -> bool {
        self.peers.drawer_shows(thread)
    }

    /// What Lever polls to hear the root helper answer an ask.
    fn root_ask_wake_fd(&self) -> Option<RawFd> {
        self.root_asks.wake_fd()
    }

    /// The threads that have an act as root waiting on the person, on its
    /// way or kept for a root helper that is not there yet.
    fn root_ask_thread_ids(&mut self, log: &mut Log) -> Vec<String> {
        let stored = self.store.stored_root_ask_threads().unwrap_or_else(|err| {
            let _ = log.write(Event::Error, &format!("could not find the pending desktop asks: {err}"));
            self.record().retry_stop(journal::PendingStop::FindDesktopAsks(None));
            Vec::new()
        });
        self.root_asks.thread_ids().chain(stored).collect()
    }

    /// Withdraws every act as root of `thread_id`: the root helper cancels
    /// each ask with Fulcrum, nothing runs, and a tool that waits is told.
    fn withdraw_root_asks(&mut self, thread_id: &str, why: &str, log: &mut Log) {
        self.withdraw_root_asks_for(thread_id, None, why, log);
        let mut ids = Vec::new();
        match self.store.root_asks_to_stop(thread_id) {
            Ok(asks) if asks.is_empty() => return,
            Ok(asks) => {
                for (id, turn) in asks {
                    ids.push(id);
                    if let Some(turn) = turn {
                        self.desktop_ask_changed(thread_id, turn);
                    }
                }
            }
            Err(err) => {
                let _ = log.write(
                    Event::Error,
                    &format!("could not find the thread's pending desktop asks: {err}"),
                );
                self.record()
                    .retry_stop(journal::PendingStop::FindDesktopAsks(Some(thread_id.into())));
                return;
            }
        }
        if let Err(err) = self.record().stop_desktop_asks(thread_id, &ids) {
            self.record().retry_stop(journal::PendingStop::DesktopAsks {
                thread: thread_id.into(),
                ids,
            });
            let _ = log.write(
                Event::Error,
                &format!("could not forget a thread's acts as root: {err}"),
            );
        }
    }

    fn desktop_ask_changed(&mut self, thread: &str, turn: u64) {
        self.desktop_activity_changed(thread, turn, true);
    }

    fn desktop_activity_changed(&mut self, thread: &str, turn: u64, ask_changed: bool) {
        self.store
            .set_desktop_running(thread, turn, self.root_asks.running_for_turn(thread, turn));
        self.turns.desktop_activity_changed(thread, turn, ask_changed);
    }

    fn desktop_stop_changed(&mut self, thread: &str) {
        self.turns.desktop_stop_changed(thread);
    }

    fn withdraw_root_asks_for(&mut self, thread_id: &str, turn: Option<u64>, why: &str, log: &mut Log) {
        for (record, peer, running) in self.root_asks.withdraw_thread(thread_id, turn) {
            let delegated = serde_json::from_str::<crowbar_ipc::root_helper::RootRequest>(&record.request)
                .is_ok_and(|request| request.delegated_copy().is_some());
            if delegated {
                let _ = self.record_copy_answer(&record, None, log);
            }
            self.desktop_ask_changed(&record.thread_id, record.turn);
            if let Err(err) = self.record().end_desktop_ask(&record.id) {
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
                        if delegated {
                            format!("{why} The selection was withdrawn. Check crowbar system-copy applied for any files already changed.")
                        } else if running {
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

    /// Whether a thread is busy: a turn works on it, or the harness has yet
    /// to answer a change Lever asked of its session. A subagent that works
    /// on does not make it busy: the person may send a message, or change
    /// the Model, mode, or effort, as the harness takes each in the session
    /// its subagents came from. A turn the harness began itself is taken over
    /// by the next message.
    fn thread_busy(&self, thread_id: &str) -> bool {
        self.turns.has_working_turn(thread_id)
            || self.starting_own_turn(thread_id)
            || self.session_change_pending(thread_id)
    }

    fn starting_own_turn(&self, thread_id: &str) -> bool {
        self.own_turn_wait(thread_id) != Some(Duration::ZERO)
    }

    fn own_turn_wait(&self, thread: &str) -> Option<Duration> {
        let Some(harness) = self
            .harnesses
            .harness(&HarnessKey::Thread(thread.to_owned()))
            .filter(|h| h.starting_own_turn())
        else {
            return Some(Duration::ZERO);
        };
        Some(self.wake_quiet.saturating_sub(harness.own_turn_announced()?.elapsed()))
    }

    /// Whether the harness has yet to answer a change Lever asked of a
    /// thread's session, or the thread is being deleted or waiting on
    /// outliving subagents/requests/steers before detaching a pre-move session.
    fn session_change_pending(&self, thread_id: &str) -> bool {
        self.recorded().task_pending(thread_id) || self.session_changes(thread_id)
    }

    fn giver_changes(&self, thread_id: &str) -> bool {
        self.recorded().stop_pending(Some(thread_id)) || self.session_changes(thread_id)
    }

    fn changing_model_or_mode(&self, thread_id: &str) -> bool {
        self.catalog.has_pending_set_model(thread_id) || self.catalog.has_mode_in_flight(thread_id)
    }

    fn session_changes(&self, thread_id: &str) -> bool {
        self.turns.deleting(thread_id)
            || self.turns.report_owns_session(thread_id)
            || self.changing_model_or_mode(thread_id)
            || self.discovery.is_loading_history(thread_id)
            || (!self.turns.has_working_turn(thread_id)
                && self.turns.session_reset_pending(thread_id)
                && self.turns.has_live_session_work(thread_id))
    }

    fn rearm_queued_for_thread(&mut self, thread_id: &str) {
        self.turns.clear_drain_stuck(thread_id);
        self.turns.want_drain(thread_id.to_string());
    }

    fn has_harness_image_work_for_thread(&self, thread_id: &str) -> bool {
        self.titles.has_image_work_for_thread(thread_id)
            || self.mcp.checking_images().any(|(_, tid, _)| tid == thread_id)
    }

    fn active_harness_image_thread_ids(&self) -> Vec<String> {
        let mut threads = self.titles.active_image_thread_ids();
        threads.extend(self.mcp.checking_images().map(|(_, tid, _)| tid.to_owned()));
        threads
    }

    /// Whether anything of a thread, or of an instance's probe, still needs
    /// the harness process in this slot.
    fn slot_has_active_work(&self, key: &HarnessKey) -> bool {
        self.harnesses.session_wait(key).is_some() || self.slot_has_other_work(key)
    }

    fn schedule_recorded(&mut self, key: &HarnessKey) {
        if let Some(thread) = key.thread_id()
            && let Some(harness) = self.harnesses.harness_mut(key)
        {
            let secrets = self.turns.secrets();
            let shares = self.turns.shares();
            harness.schedule_recorded(&|text| {
                requests::can_record_scope(text)
                    && crate::mcp::visible_wait_note(text)
                    && !shares.note_contains_share(thread, text)
                    && !secrets.names_private_file(thread, text)
                    && secrets.redact(thread, text) == text
            });
        }
    }

    fn slot_has_other_work(&self, key: &HarnessKey) -> bool {
        self.slot_has_work_besides_attachment(key) || self.slot_attaching_to_send(key)
    }

    fn slot_attaching_to_send(&self, key: &HarnessKey) -> bool {
        key.thread_id().is_some_and(|tid| self.captures.attaching_to_send(tid))
    }

    fn slot_has_work_besides_attachment(&self, key: &HarnessKey) -> bool {
        self.slot_has_session_work(key)
            || key.thread_id().is_some_and(|tid| {
                self.terminal_reads.has_work_for_thread(tid)
                    || self.captures.has_turn_work_for_thread(tid)
                    || self.waits.has_work_for_thread(tid)
                    || self.pending_actions.has_work_for_thread(tid)
                    || self.has_harness_image_work_for_thread(tid)
            })
            || self.catalog.has_active_work_for(key)
            || self
                .harnesses
                .harness(key)
                .is_some_and(|h| h.probing_models() || h.has_pending_events())
    }

    fn slot_has_session_work(&self, key: &HarnessKey) -> bool {
        self.turns.has_active_work_for(key) || self.discovery.has_active_work_for(key)
    }

    fn slot_report_wait(&self, key: &HarnessKey) -> Option<Duration> {
        if self.harnesses.is_free_models_stale(key) {
            return None;
        }
        let background = self.harnesses.harness(key)?.background_work_changed_at();
        if background.is_none() && !key.thread_id().is_some_and(|tid| self.turns.had_subagent(tid)) {
            return None;
        }
        let quiet = self.harnesses.quiet_for(key).unwrap_or_default();
        let quiet = background.map_or(quiet, |at| quiet.min(at.elapsed()));
        Some(self.wake_quiet.saturating_sub(quiet))
    }

    /// Starts the idle clock of each harness nothing needs, and stops it for
    /// each that something does.
    fn refresh_idle_timers(&mut self) {
        for key in self.harnesses.keys() {
            self.refresh_idle_timer(&key);
        }
    }

    fn refresh_idle_timer(&mut self, key: &HarnessKey) {
        let active = self.harnesses.session_wait(key).is_some()
            || self.slot_has_work_besides_attachment(key)
            || self
                .harnesses
                .harness(key)
                .is_some_and(|h| h.has_background_archive() || h.has_background_work());
        if !active && self.slot_attaching_to_send(key) {
            self.harnesses.hold_for_attachment(key);
        } else {
            self.harnesses.note_active(key, active);
        }
    }

    fn threads_with_unseen_windows(&self) -> BTreeSet<String> {
        self.fulcrum.threads_with_unseen_windows()
    }

    /// The threads whose windows are due to be asked to close, given which
    /// threads keep theirs.
    fn idle_windows_due(&mut self, busy: &BTreeSet<String>) -> Vec<String> {
        let in_turn = self.turns.agents_turns();
        self.fulcrum.idle_windows_due(busy, &in_turn)
    }

    fn ask_idle_windows_to_close(&mut self, thread: &str, log: &mut Log) {
        let count = self.fulcrum.close_idle_windows(thread);
        if count > 0 {
            let _ = log.write(
                Event::Harness,
                &format!("asked {count} unseen window(s) of idle {thread} to close"),
            );
        }
    }

    pub(super) fn next_idle_windows_wait(&self) -> Option<Duration> {
        self.fulcrum.next_idle_windows_wait()
    }

    fn closings(&self) -> &closing::Closings {
        self.fulcrum.closings()
    }

    /// Sets how long windows that were asked to close have before the thread
    /// list says what is waited for, and how long they must be gone.
    #[cfg(any(test, feature = "test-support"))]
    pub fn set_closing_times_for_test(&mut self, tell_after: Duration, gone_for: Duration) {
        self.fulcrum.closings_mut().set_times(tell_after, gone_for);
    }

    /// Sets how long windows may stay open before only the person's answer
    /// ends what waits for them.
    #[cfg(any(test, feature = "test-support"))]
    pub fn set_closing_pause_for_test(&mut self, pause_after: Duration) {
        self.fulcrum.closings_mut().set_pause(pause_after);
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn set_idle_windows_timeout_for_test(&mut self, timeout: Duration) {
        self.fulcrum.set_idle_windows_timeout(timeout);
    }

    /// Gives Fulcrum at least `patience` wherever Lever waits on it for a
    /// connection, a snapshot, a thread's socket or an allowance.
    #[cfg(any(test, feature = "test-support"))]
    pub fn set_fulcrum_patience_for_test(&mut self, patience: Duration) {
        self.fulcrum.set_patience(patience);
    }

    /// The windows that closed while the thread was idle because Lever had
    /// them asked, as `desktop_context` tells the thread's next turn.
    pub(super) fn windows_closed_while_idle(&self, thread: &str) -> &[fulcrum::DesktopWindow] {
        self.fulcrum.windows_closed_while_idle(thread)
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
        let Some(mut process) = crate::sys::LiveProcess::read(peer.pid) else {
            return RequestSender::Unknown;
        };
        let owner = self.cgroups.identified_thread(peer.pid);
        let sender = request_sender(peer.start_time, crate::sys::start_time(peer.pid), owner);
        if sender != RequestSender::Person || !(self.cgroups.ending_processes() || self.harnesses.rechecking_stops()) {
            return sender;
        }
        for _ in 0..64 {
            if process.pid == std::process::id() || process.parent <= 1 {
                return RequestSender::Person;
            }
            if process.parent == std::process::id() {
                return RequestSender::Unknown;
            }
            let Some(parent) = process.verified_parent() else {
                return RequestSender::Unknown;
            };
            match self.cgroups.identified_thread(parent.pid) {
                Ok(Some(thread)) => return RequestSender::Thread(thread),
                Err(_) => return RequestSender::Unknown,
                Ok(None) => {}
            }
            process = parent;
        }
        RequestSender::Unknown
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
        self.placed_input_act(thread_id, turn, subagent_id, op, ok, error_text)
            .map(|(_, event)| event)
            .into_iter()
            .collect()
    }

    /// As [`Self::record_input_act`], with the act's place in the record.
    fn placed_input_act(
        &mut self,
        thread_id: &str,
        turn: u64,
        subagent_id: Option<&str>,
        op: &shares::PendingInputOp,
        ok: bool,
        error_text: Option<&str>,
    ) -> Option<(ActPlace, wire::Broadcast)> {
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
        self.record().placed_own_act(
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
        self.cancel_image_checks(Some(thread_id), Some(turn), None, action_why);
        let cancelled_images = self.titles.cancel_turn_images(thread_id, turn, action_why);
        self.reply_later_all(cancelled_images);
        let cancelled_actions = self.pending_actions.cancel_for_turn(thread_id, Some(turn), action_why);
        self.reply_later_all(cancelled_actions);
    }

    fn prepare_private_message<'a>(
        &self,
        thread: &str,
        mode: &str,
        request: &'a decode::SendRequest,
    ) -> Result<secrets::PrivateMessage<'a>, wire::RequestOutcome> {
        self.turns
            .secrets()
            .prepare_message(thread, mode, &request.text, &request.secrets)
    }

    fn change_secret_target(&mut self, thread: &str, reason: &'static str) {
        self.turns.change_secret_target(thread, reason);
    }

    fn forget_stopped_secrets(&mut self) {
        self.turns.forget_stopped_secrets();
    }

    fn secret_files(&mut self) -> &mut secrets::Secrets {
        self.turns.secrets_mut()
    }

    fn redact_private(&self, thread: &str, text: &str) -> String {
        self.turns.secrets().redact(thread, text).into_owned()
    }

    fn next_secret_expiry(&self) -> Option<Duration> {
        self.turns.secrets().next_expiry()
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

    fn tell_threads_above(&mut self, broadcasts: &mut Vec<wire::Broadcast>, log: &mut Log) {
        self.update_wait_plans(broadcasts, log);
        let above = self.record().rows_above(broadcasts, log);
        broadcasts.extend(above);
    }

    fn record_group(&mut self, owner: &str) -> Result<(), String> {
        let record = Recorder::new(&self.store, &mut self.journal, &mut self.turns);
        self.cgroups
            .record_group(owner, |group| record.save_group(owner, Some(group)))
    }

    fn confirm_group_vacancies(&mut self) {
        let record = Recorder::new(&self.store, &mut self.journal, &mut self.turns);
        self.cgroups
            .confirm_vacancies(|id, group| record.save_vacant_group(id, group));
    }

    fn release_drained_copies(&mut self) {
        self.confirm_group_vacancies();
        let record = Recorder::new(&self.store, &mut self.journal, &mut self.turns);
        self.cgroups
            .release_drained_copies(|owner, copy, kind| record.release_group_copy(owner, copy, kind));
    }

    fn finish_tasks(&mut self, due: &HashSet<String>, log: &mut Log) -> (Vec<wire::Broadcast>, Vec<String>) {
        Recorder::new(&self.store, &mut self.journal, &mut self.turns).finish_tasks(
            |thread| {
                self.harnesses
                    .harness(&HarnessKey::Thread(thread.to_owned()))
                    .is_some_and(Harness::has_pending_events)
            },
            due,
            log,
        )
    }

    fn pending_share_alias(&self, target: &str) -> Option<String> {
        self.turns.shares().alias(target)
    }

    fn flush_retired_allowances(&mut self) {
        for check in self.turns.take_retired_allowances() {
            self.fulcrum.cancel_allowances(check);
        }
    }

    fn check_thread_allowances(&mut self, caller: &str, target: &str) -> Option<crate::wayland::AllowanceCheck> {
        self.flush_retired_allowances();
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

    fn cancel_thread_allowances(&mut self, check: crate::wayland::AllowanceCheck) {
        self.fulcrum.cancel_allowances(check);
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
        effects.broadcasts.extend(self.end_lost_reads());
        effects.broadcasts.extend(self.waits_changed());
        effects.replies.extend(self.drain_peer_replies());
        effects
    }

    pub(super) fn fetch_fulcrum_snapshot(&mut self) -> Option<fulcrum::DesktopContext> {
        let snap = self.fulcrum.fetch_snapshot(fulcrum::SNAPSHOT_TIMEOUT);
        self.sync_fulcrum_wayland_generation();
        snap
    }

    fn desktop_for_thread_action(
        &mut self,
        thread: &str,
        reviewed: bool,
        log: &mut Log,
    ) -> Option<(fulcrum_link::ThreadDisplay, fulcrum::DesktopContext)> {
        if !reviewed {
            self.thread_wayland_socket(thread, log)?;
        }
        let socket = self.fulcrum.thread_display(thread)?;
        let desktop = self.fetch_fulcrum_snapshot()?;
        (self.fulcrum.thread_display(thread)? == socket).then_some((socket, desktop))
    }

    fn project_revision(&self) -> u64 {
        self.instances.project_revision()
    }

    fn project_settings_current(&self, revision: u64) -> bool {
        self.instances.project_settings_current(revision)
    }

    fn operation_socket(&mut self, thread: &str, timeout: Duration) -> Option<Result<PathBuf, String>> {
        self.fulcrum.ensure_thread_socket(thread, timeout)
    }

    /// Runs `f` against `thread_id`'s Wayland socket (or an ephemeral socket
    /// when `key != thread_id`, such as a `"pending:..."` alias).
    pub(super) fn with_thread_wayland_socket<T>(
        &mut self,
        thread_id: &str,
        key: &str,
        f: impl FnOnce(&Path) -> Result<T, fulcrum::FulcrumError>,
    ) -> Result<T, fulcrum::FulcrumError> {
        self.on_thread_socket(thread_id, key, |_, path| f(path))
    }

    pub(super) fn on_thread_socket<T>(
        &mut self,
        thread_id: &str,
        key: &str,
        f: impl FnOnce(&mut Self, &Path) -> Result<T, fulcrum::FulcrumError>,
    ) -> Result<T, fulcrum::FulcrumError> {
        let (path, ephemeral_id) = if key == thread_id {
            let Some(res) = self.operation_socket(thread_id, fulcrum::SNAPSHOT_TIMEOUT) else {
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
        let res = f(self, &path);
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
            .map(|(tid, next)| {
                let socket = self.fulcrum.socket_wait(tid);
                next.map_or(socket, |at| socket.max(at.saturating_duration_since(Instant::now())))
            })
            .min()
    }

    fn take_released_holds(&mut self) -> Vec<(String, slots::Held)> {
        self.harnesses
            .take_released(&self.cgroups, |tid| self.fulcrum.socket_wait(tid).is_zero())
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

    fn restore_shared_pictures(&mut self) {
        if let Ok(saved) = self.store.shared_pictures() {
            self.turns.shares_mut().pictures_mut().restore(saved);
        }
    }

    /// Saves the digests of the pictures shared since the last call. What
    /// could not be saved is tried again with the next.
    fn save_shared_pictures(&mut self) {
        let pictures = self.turns.shares_mut().pictures_mut();
        if !pictures.unsaved().is_empty() && self.store.save_shared_pictures(pictures.unsaved()).is_ok() {
            pictures.saved();
        }
    }

    fn take_deferred_broadcasts(&mut self) -> Vec<wire::Broadcast> {
        self.save_shared_pictures();
        let mut broadcasts = self.peers.take_broadcasts();
        broadcasts.extend(self.take_image_broadcasts());
        broadcasts.extend(self.take_viewed_broadcasts());
        broadcasts
    }

    fn pictures_reported(
        &mut self,
        thread: String,
        subagent: Option<String>,
        call: String,
        images: Vec<crate::harness::ViewedImage>,
    ) {
        if let Ok(Some(act)) = self.recorded().act_of_call(&thread, subagent.as_deref(), &call) {
            let call = ViewedCall { thread, subagent, call };
            if images.is_empty() {
                self.pending_actions.viewed().withdraw(&call);
                self.take_back_pictures(&call, &act);
            }
            self.pending_actions.viewed().hold(call, images);
        }
    }

    fn look_at_reported_pictures(&mut self, thread: &str) {
        for call in self.pending_actions.viewed().held_calls(thread) {
            let act = self
                .recorded()
                .act_of_call(&call.thread, call.subagent.as_deref(), &call.call)
                .ok()
                .flatten();
            if act
                .as_ref()
                .is_some_and(|act| matches!(act.state, ActState::Pending | ActState::Working))
            {
                continue;
            }
            let Some(mut images) = self.pending_actions.viewed().take_held(&call) else {
                continue;
            };
            let Some(act) = act.filter(|act| act.state == ActState::Done) else {
                continue;
            };
            if !self.shows_pictures(&call, &act) {
                self.take_back_pictures(&call, &act);
                continue;
            }
            images.retain(|image| image.data_base64.is_some() || act.kind == "read");
            if images.is_empty() {
                continue;
            }
            let sight = self.sight(thread, act.turn);
            self.pending_actions.viewed().look_at(ViewedJob {
                thread: thread.to_owned(),
                reported: Some(call),
                act,
                images,
                sight,
            });
        }
        self.note_files_sought();
    }

    /// Holds a picture of a window the thread opened for the act the harness
    /// reports for the capture.
    fn hold_capture(&mut self, site: shares::CaptureSite<'_>, data_base64: String) -> CaptureId {
        let place = CapturePlace {
            thread: site.thread_id.to_owned(),
            turn: site.turn,
            subagent: site.subagent_id.map(str::to_owned),
        };
        self.pending_actions.viewed().hold_capture(place, data_base64)
    }

    /// Has an act show pictures Lever captured of windows its thread opened.
    fn show_captures(&mut self, thread: &str, act: ActPlace, images: Vec<crate::harness::ViewedImage>) {
        self.pending_actions.viewed().look_at(ViewedJob {
            thread: thread.to_owned(),
            reported: None,
            act,
            images,
            sight: Sight::default(),
        });
    }

    /// Has an act that took a capture's audit show its picture.
    fn show_capture_of_act(&mut self, thread: &str, harness_call_id: &str, act: ActPlace) {
        let call = (
            thread.to_owned(),
            act.subagent.clone().unwrap_or_default(),
            harness_call_id.to_owned(),
        );
        let Some((id, named)) = self.turns.shares_mut().take_capture_of_act(&call) else {
            return;
        };
        if let Some(image) = self.pending_actions.viewed().take_capture(id, &act, named) {
            self.turns.shares_mut().act_shows_capture(&call);
            self.show_captures(thread, act, vec![image]);
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    fn waiting_captures(&mut self) -> usize {
        self.pending_actions.viewed().waiting_captures()
    }

    /// Gives the captures no act took to the acts of their turn, and agent,
    /// that may have made them, once those no longer work. An act known to have
    /// captured something else gets none. `ended` is a turn that ends now. A
    /// capture no act can show is dropped, unless there is `more_to_hear` of
    /// what the harness said at once or the turn still works, since a
    /// subagent's last act can come after its end.
    fn settle_captures(&mut self, thread: &str, ended: Option<u64>, more_to_hear: bool) {
        for place in self.pending_actions.viewed().capture_places(thread) {
            let turn_works = ended != Some(place.turn)
                && self
                    .turns
                    .working_turn(thread)
                    .is_some_and(|active| active.turn == place.turn);
            let works = match &place.subagent {
                Some(subagent) => self.recorded().working_subagent(subagent).is_some(),
                None => turn_works,
            };
            if works {
                continue;
            }
            let acts: Vec<_> = self
                .recorded()
                .done_acts(thread, place.turn, place.subagent.as_deref())
                .into_iter()
                .filter_map(|(call, act)| {
                    let call = (thread.to_owned(), place.subagent.clone().unwrap_or_default(), call);
                    let may = self.turns.shares().may_have_captured(&call, place.turn);
                    may.then_some((call, act))
                })
                .collect();
            if acts.is_empty() && (more_to_hear || turn_works) {
                continue;
            }
            let captures = self.pending_actions.viewed().take_captures(&place);
            for ((call, act), images) in share_out(acts, captures) {
                self.turns.shares_mut().act_shows_capture(&call);
                self.show_captures(thread, act, images);
            }
        }
    }

    fn shows_pictures(&self, call: &ViewedCall, act: &ActPlace) -> bool {
        let shares = self.turns.shares();
        let key = (
            call.thread.clone(),
            act.subagent.clone().unwrap_or_default(),
            call.call.clone(),
        );
        shares.share_act_call(&key).is_none()
            && !is_own_tool(&act.kind, &act.title)
            && !(runs_code(&act.kind, &act.title) && shares.pictures().shown_by(&call.thread, act.turn))
    }

    /// The only folder a limited session's harness sees, while it runs and after.
    fn limited_sees_only(&self, thread: &str) -> Option<PathBuf> {
        let (instance, folder) = match self.harnesses.limited_folder(thread) {
            Some((instance, folder)) => (instance.to_owned(), folder.to_owned()),
            None => {
                let (_, instance) = self.recorded().read_only_thread(thread).ok()??;
                (instance, self.recorded().meta(thread).ok()??.cwd)
            }
        };
        self.instances
            .settings()
            .instance(&instance)
            .is_some_and(|instance| crate::factory::limited_sees_only_its_folder(instance.kind))
            .then(|| folder.into())
    }

    /// What Lever may look at for a turn of a thread's.
    fn sight(&self, thread: &str, turn: u64) -> Sight {
        let mut refused = self.captures.capture_folders();
        refused.extend(
            self.recorded()
                .state_dir()
                .map(crate::attachments::previews::attachments_root),
        );
        Sight {
            refused,
            folder: self.recorded().meta(thread).ok().flatten().map(|meta| meta.cwd.into()),
            only_beneath: self.limited_sees_only(thread),
            shown_a_share: self.turns.shares().pictures().shown_by(thread, turn),
        }
    }

    /// Removes the pictures an act already shows, after a later word of it
    /// said that they may not be kept. Lever's own captures of the thread's
    /// windows are no harness's to take back.
    fn take_back_pictures(&mut self, call: &ViewedCall, act: &ActPlace) {
        let key = (
            call.thread.clone(),
            act.subagent.clone().unwrap_or_default(),
            call.call.clone(),
        );
        if !self.turns.shares().shows_capture(&key) && self.store.has_viewed_images(act).unwrap_or(true) {
            let act = self.record().viewed_images(&call.thread, act, Vec::new());
            self.defer_broadcasts(act);
        }
    }

    fn supports_system_copy(&self) -> bool {
        self.actions.supports_system_copy()
    }

    fn start_copy_step(
        &mut self,
        child: &str,
        turn: u64,
        step: action_worker::CopyStep,
        tool: &str,
        arguments: serde_json::Value,
        log: &mut Log,
    ) -> Result<(), &'static str> {
        let assignment = self
            .copy_assignment(child, turn)
            .ok_or(action_worker::COPY_UNAVAILABLE)?;
        if assignment.waiting_for_parent
            || matches!(step, action_worker::CopyStep::Create(_)) && self.pending_actions.copy_store_busy()
        {
            self.pending_actions.defer_copy(action_worker::CopyWork {
                thread: child.into(),
                turn,
                step,
                progress: action_worker::CopyProgress::Start {
                    tool: tool.into(),
                    arguments,
                },
            });
            return Ok(());
        }
        let bin = self
            .actions
            .binary()
            .ok_or(action_worker::COPY_UNAVAILABLE)?
            .to_path_buf();
        let action = self
            .actions
            .copy_action(tool)
            .ok_or(action_worker::COPY_UNAVAILABLE)?
            .clone();
        if matches!(step, action_worker::CopyStep::CheckOwner(_)) {
            self.begin_copy_session(child);
        }
        let cgroup_dir = self.cgroups.helper_dir(child).map_err(|err| {
            let _ = log.write(
                Event::Error,
                &format!("could not confirm the experiment’s control group: {err}"),
            );
            action_worker::COPY_UNAVAILABLE
        })?;
        self.pending_actions.spawn(ActionInvocationRequest {
            target: action_worker::ActionTarget::Copy(step),
            thread_id: child.into(),
            turn: Some(turn),
            bin,
            action,
            arguments,
            cgroup_dir,
            wayland_display: None,
        });
        Ok(())
    }

    fn has_pending_act(&self, thread: &str, turn: u64) -> bool {
        self.pending_actions.has_work_for_turn(thread, turn)
    }

    fn pending_actions(&mut self) -> &mut PendingActions {
        &mut self.pending_actions
    }

    fn take_viewed_broadcasts(&mut self) -> Vec<wire::Broadcast> {
        for looked in self.pending_actions.viewed().take_looked_at() {
            let Some(call) = &looked.reported else {
                let act = looked.act;
                if self.recorded().act_stands(&looked.thread, &act) && !looked.seen.is_empty() {
                    let pictures = looked
                        .seen
                        .into_iter()
                        .map(|seen| (seen.position, seen.picture))
                        .collect();
                    let act = self.record().viewed_images(&looked.thread, &act, pictures);
                    self.defer_broadcasts(act);
                }
                continue;
            };
            let Some(act) = self
                .recorded()
                .act_of_call(&call.thread, call.subagent.as_deref(), &call.call)
                .ok()
                .flatten()
                .filter(|act| act.id == looked.act.id)
            else {
                continue;
            };
            let shared = self.turns.shares().pictures();
            let (mut pictures, mut refused) = (Vec::new(), looked.refused);
            if self.shows_pictures(call, &act) {
                for seen in looked.seen {
                    if seen.digests.iter().any(|digest| shared.is_shared(digest)) {
                        refused = true;
                    } else {
                        pictures.push((seen.position, seen.picture));
                    }
                }
            } else {
                refused = true;
            }
            if !pictures.is_empty() {
                let act = self.record().viewed_images(&call.thread, &act, pictures);
                self.defer_broadcasts(act);
            } else if refused {
                self.take_back_pictures(call, &act);
            }
        }
        self.note_files_sought();
        self.peers.take_broadcasts()
    }

    /// Notes whose files the workers still look for, since a private answer is
    /// known until none of its thread's can hold it.
    fn note_files_sought(&mut self) {
        let mut threads: HashSet<String> = self.pending_actions.videos().threads().cloned().collect();
        threads.extend(self.pending_actions.viewed().threads().cloned());
        self.turns.seek_files_of(threads);
    }

    fn take_image_broadcasts(&mut self) -> Vec<wire::Broadcast> {
        let mut broadcasts = Vec::new();
        for record in self.pending_actions.take_image_records() {
            broadcasts.extend(self.record().image_act(record));
        }
        for record in self.titles.take_image_records() {
            broadcasts.extend(self.record().image_act(record));
        }
        broadcasts
    }

    fn await_auto(
        &mut self,
        peer_id: u64,
        bridge: bool,
        prompts: Vec<(String, u64)>,
        outcome: wire::RequestOutcome,
    ) -> wire::RequestOutcome {
        self.peers.await_auto(peer_id, bridge, prompts, outcome)
    }

    /// Drains any deferred peer replies queued by a request handler (such as
    /// `answer-share` or `stop` unblocking a paused MCP tool peer).
    fn drain_peer_replies(&mut self) -> Vec<wire::PeerReply> {
        self.peers.settle_auto_receipts(&self.turns, &self.store);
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
        if self.harnesses.ends_its_own_turns(tid)
            || self.terminal_reads.has_work_for_turn(tid, active.turn)
            || self.captures.has_work_for_turn(tid, active.turn)
            || self.waits.has_work_for_turn(tid, active.turn)
            || self.root_asks.has_work_for_turn(tid, active.turn)
            || self.has_pending_act(tid, active.turn)
            || self.titles.has_image_work_for_turn(tid, active.turn)
            || self
                .mcp
                .checking_images()
                .any(|(_, id, turn)| id == tid && turn == active.turn)
        {
            return None;
        }
        self.turns.harness_turn_quiet_in(tid, active, self.wake_quiet)
    }

    fn note_quiet_reports(&mut self) {
        self.turns
            .note_quiet_reports(self.stop_timeout, |thread| self.harnesses.ends_its_own_turns(thread));
    }

    /// The turns a harness began that were asked to stop, have said nothing
    /// since, and have nothing of theirs still on its way. A
    /// harness that says when its own turns end has yet to say so for these.
    fn harness_turns_stopped_and_quiet(&self) -> Vec<(String, u64)> {
        // Quiet HarnessStarted turns with no active work after Stop end as stopped without killing the harness.
        let mut stopped_quiet: Vec<(String, u64)> = self
            .turns
            .working_turns()
            .filter(|(tid, t)| t.stop_asked.is_some() && self.harness_turn_stopped_and_quiet(tid, t.turn))
            .map(|(tid, t)| (tid.clone(), t.turn))
            .collect();
        stopped_quiet.sort();
        stopped_quiet
    }

    fn harness_turn_stopped_and_quiet(&self, tid: &str, turn: u64) -> bool {
        let Some(t) = self.turns.working_turn(tid).filter(|active| active.turn == turn) else {
            return false;
        };
        let TurnDispatch::HarnessStarted {
            last_heard, open_acts, ..
        } = &t.dispatch
        else {
            return false;
        };
        t.stopped_and_quiet(*last_heard, self.stop_timeout)
            && open_acts.is_empty()
            && !self.harnesses.ends_its_own_turns(tid)
            && !self
                .turns
                .waiting_requests()
                .any(|w| w.thread_id == tid && w.turn == t.turn)
            && !self
                .turns
                .shares()
                .waiting_shares()
                .any(|w| w.thread_id == tid && w.turn == t.turn)
            && !self.terminal_reads.has_work_for_turn(tid, t.turn)
            && !self.captures.has_work_for_turn(tid, t.turn)
            && !self.waits.has_work_for_turn(tid, t.turn)
            && !self.has_pending_act(tid, t.turn)
            && !self.titles.has_image_work_for_turn(tid, t.turn)
            && !self
                .mcp
                .checking_images()
                .any(|(_, id, turn)| id == tid && turn == t.turn)
            && !self
                .turns
                .working_subagents()
                .any(|s| s.thread_id == tid && self.recorded().helper_turn(s) == t.turn)
    }

    fn stop_wait(
        &self,
        thread: &str,
        turn: Option<u64>,
        helper: Option<&str>,
        asked: Option<Instant>,
        latest: &HashMap<String, Instant>,
    ) -> Option<Duration> {
        let asked = asked?;
        let last = latest.get(thread).copied().map_or(asked, |last| last.max(asked));
        let remaining = self.stop_timeout.saturating_sub(last.elapsed());
        if !remaining.is_zero() || self.turns.stop_deadline_ends_harness(thread, turn, helper) {
            return Some(remaining);
        }
        if self.turns.has_unstopped_work(thread, turn.filter(|_| helper.is_none()))
            || self
                .harnesses
                .harness(&HarnessKey::Thread(thread.to_owned()))
                .is_some_and(Harness::scheduling)
        {
            return None;
        }
        self.own_turn_wait(thread)
    }

    fn unrecorded_report_waits(&self, latest: &HashMap<String, Instant>) -> impl Iterator<Item = (&String, Duration)> {
        self.turns.unrecorded_report_stops().filter_map(|(thread, asked)| {
            let wait = self.stop_wait(thread, None, None, Some(asked), latest)?;
            Some((thread, wait))
        })
    }

    fn helper_stop_wait(&self, helper: &turns::WorkingSubagent, latest: &HashMap<String, Instant>) -> Option<Duration> {
        self.stop_wait(
            &helper.thread_id,
            Some(self.recorded().helper_turn(helper)),
            Some(&helper.subagent_id),
            helper.thread_stop(),
            latest,
        )
    }

    /// The turns that were asked to stop and have not within the time a
    /// harness has to.
    fn turns_overdue_to_stop(&self) -> Vec<(String, u64)> {
        let latest = self.turns.latest_stops();
        let mut overdue: Vec<(String, u64)> = self
            .turns
            .working_turns()
            .filter(|(thread, t)| {
                self.stop_wait(thread, Some(t.turn), None, t.stop_time(), &latest) == Some(Duration::ZERO)
            })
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

    /// The harnesses that have not ended a turn of their own that Lever
    /// abandoned, within the time a harness has to stop.
    fn harnesses_overdue_to_stop_their_own_turn(&self) -> Vec<HarnessKey> {
        let latest = self.turns.latest_stops();
        self.harnesses
            .abandoned_turn_waits(self.stop_timeout)
            .filter(|(_, left)| left.is_zero())
            .map(|(key, _)| key.clone())
            .chain(
                self.unrecorded_report_waits(&latest)
                    .filter(|(_, left)| left.is_zero())
                    .map(|(thread, _)| HarnessKey::Thread(thread.clone())),
            )
            .collect()
    }

    /// The threads with a subagent that was asked to stop and has not within
    /// the time a harness has to.
    fn threads_overdue_to_stop_a_subagent(&self) -> Vec<String> {
        let latest = self.turns.latest_stops();
        let mut overdue_subagent_threads: Vec<String> = self
            .turns
            .working_subagents()
            .filter(|s| self.helper_stop_wait(s, &latest) == Some(Duration::ZERO))
            .map(|s| s.thread_id.clone())
            .collect();
        overdue_subagent_threads.sort();
        overdue_subagent_threads.dedup();
        overdue_subagent_threads
    }

    fn commands_overdue_to_stop(&mut self) -> Vec<(String, Option<String>)> {
        self.turns.overdue_commands(self.stop_timeout)
    }

    /// Whether a harness, or a title's run, has read what Lever has yet to
    /// apply.
    fn harness_events_pending(&self) -> bool {
        self.harnesses.any_pending_events() || self.titles.has_pending_events()
    }

    /// The soonest of what the service keeps itself and waits on: an end the
    /// store has yet to take, a Stop or a change of Model or mode a harness has
    /// yet to answer, a turn a harness began going quiet, the next discovery, a
    /// Share card, a terminal read, an in-turn wait, an act as root, the next
    /// try at Fulcrum, and a title's run.
    fn own_next_wait(&self) -> Option<Duration> {
        let retry = self.recorded().retry_wait().or_else(|| {
            self.turns
                .threads_with_deferred_background()
                .next()
                .map(|_| journal::UNSAVED_RETRY)
        });
        let latest = self.turns.latest_stops();
        let stop = self
            .turns
            .working_turns()
            .filter_map(|(thread, t)| self.stop_wait(thread, Some(t.turn), None, t.stop_time(), &latest))
            .chain(
                self.turns
                    .working_subagents()
                    .filter_map(|s| self.helper_stop_wait(s, &latest)),
            )
            .chain(
                self.turns
                    .moved_command_stops(&latest)
                    .map(|asked| self.stop_timeout.saturating_sub(asked.elapsed())),
            )
            .chain(self.unrecorded_report_waits(&latest).map(|(_, left)| left))
            .chain(self.catalog.min_change_wait(self.stop_timeout))
            .chain(
                self.harnesses
                    .abandoned_turn_waits(self.stop_timeout)
                    .map(|(_, left)| left),
            )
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
        let capability_timeout = self.pending_actions.next_capability_timeout();
        let recording_timeout = self.captures.next_recording_timeout();
        [
            retry,
            recording_timeout,
            stop,
            quiet,
            discovery,
            share_timeout,
            terminal_timeout,
            wait_timeout,
            root_ask_timeout,
            fulcrum_reconnect,
            title_timeout,
            capability_timeout,
        ]
        .into_iter()
        .flatten()
        .min()
    }

    /// The change in what works and waits since Lever last told its peers,
    /// and each thread the Agent can no longer read.
    fn activity_changed(&mut self, log: &mut Log) -> Vec<wire::Broadcast> {
        let mut events = self.end_lost_reads();
        events.extend(self.withdraw_ended_searches(log));
        events.extend(self.waits_changed());
        events
    }

    fn end_lost_reads(&mut self) -> Vec<wire::Broadcast> {
        let mut events = self.recheck_search_recipients();
        let lost = self.recorded().lost_reads();
        self.record().remember_places();
        for (thread, target) in lost {
            events.extend(self.record().end_reads(&thread, &target));
        }
        events
    }

    fn waits_changed(&mut self) -> Option<wire::Broadcast> {
        let on_hold = self.recorded().held_until_a_decision();
        self.turns.activity_changed(on_hold)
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
        self.root_asks.cancel_copy_peer(peer_id);
    }

    pub(crate) fn set_person_home(&mut self, home: PathBuf) {
        self.pending_actions.set_person_home(home);
    }

    fn agent_home(&mut self, peer: u64, request: crowbar_protocol::lever::AgentHomeRequest) -> wire::RequestOutcome {
        self.pending_actions.agent_home(peer, request)
    }

    #[cfg(feature = "test-support")]
    fn count_queries_for_test(&self) -> usize {
        self.store.count_queries_for_test()
    }

    fn store_dir(&self) -> Option<PathBuf> {
        self.store.path().parent().map(Path::to_path_buf)
    }

    fn image_gen_wake_fd(&self) -> Option<RawFd> {
        self.titles.image_wake_fd()
    }

    fn image_request_id(&self, requested: Option<&str>) -> Result<String, crate::image_gen::ImageGenError> {
        let id = requested.map_or_else(|| format!("cap-{}", crate::sys::random_hex(6)), str::to_owned);
        if self.pending_actions.has_capability_request(&id) || self.titles.has_native_image_request(&id) {
            return Err(crate::image_gen::ImageGenError::already_exists(
                "A capability request with that ID is already running.",
            ));
        }
        Ok(id)
    }

    fn defer_capability_request(
        &mut self,
        peer_id: u64,
        mut request: crowbar_protocol::lever::GenerateImageRequest,
    ) -> Result<(), crate::image_gen::ImageGenError> {
        request.request_id = Some(self.image_request_id(request.request_id.as_deref())?);
        self.pending_actions.defer_capability(peer_id, request)
    }

    fn take_deferred_capability_requests(&mut self) -> Vec<(u64, crowbar_protocol::lever::GenerateImageRequest)> {
        self.pending_actions.take_deferred_capabilities()
    }

    fn start_image_generation_worker(
        &mut self,
        job: action_worker::CapabilityJob,
    ) -> Result<String, crate::image_gen::ImageGenError> {
        let id = self.image_request_id(job.request.request_id.as_deref())?;
        self.pending_actions.start_image_generation(job, id)
    }

    fn cancel_capability_worker(&mut self, request_id: &str) -> bool {
        if let Some(reply) = self.pending_actions.cancel_capability(request_id) {
            self.peers.keep_reply(reply);
            true
        } else {
            false
        }
    }

    fn cancel_all_capabilities(&mut self) {
        let replies = self.pending_actions.cancel_all_capabilities();
        self.peers.keep_replies(replies);
    }

    fn disconnected_tools(&mut self) -> Vec<u64> {
        self.mcp.take_disconnected()
    }

    /// Forgets what the service kept to answer a peer that is gone.
    fn forget_peer(&mut self, peer_id: u64) {
        self.detach_expired_secret_call(peer_id);
        if let Some(id) = self.mcp.secret_disconnected_id(peer_id) {
            self.secret_files()
                .answer_calls(&id, secrets::CallReply::Refused("The private request was interrupted."));
        }
        if let Some(check) = self.mcp.disconnect(peer_id) {
            self.cancel_thread_allowances(check);
        }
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

    fn schedule_checkpoint(&mut self) {
        self.store.schedule_checkpoint();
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
        self.save_shared_pictures();
        self.store.close()
    }
}

fn request_sender(
    started_at_connect: Option<u64>,
    started_now: Option<u64>,
    owner: std::io::Result<Option<String>>,
) -> RequestSender {
    match (started_at_connect, started_now, owner) {
        (Some(then), Some(now), Ok(thread)) if then == now => {
            thread.map_or(RequestSender::Person, RequestSender::Thread)
        }
        _ => RequestSender::Unknown,
    }
}

#[cfg(test)]
mod sender_tests {
    use super::{RequestSender, request_sender};

    #[test]
    fn only_the_process_that_connected_and_is_in_no_thread_counts_as_the_person() {
        assert_eq!(request_sender(Some(7), Some(7), Ok(None)), RequestSender::Person);
        assert_eq!(
            request_sender(Some(7), Some(7), Ok(Some("work".into()))),
            RequestSender::Thread("work".into())
        );
        assert_eq!(
            request_sender(Some(7), Some(7), Err(std::io::Error::other("No owner"))),
            RequestSender::Unknown
        );
        for (then, now) in [(Some(7), None), (Some(7), Some(9)), (None, Some(7))] {
            assert_eq!(request_sender(then, now, Ok(None)), RequestSender::Unknown);
            assert_eq!(
                request_sender(then, now, Ok(Some("work".into()))),
                RequestSender::Unknown
            );
        }
    }
}
