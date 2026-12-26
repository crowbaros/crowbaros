use super::*;
use crate::factory::ProductionHarnessFactory;
use crate::store::{NewThread, Store};

fn with_wait(check: impl FnOnce(&mut Service, &mut Log, &str)) {
    let dir = std::env::temp_dir().join(format!("crowbar-later-{}", sys::random_hex(10)));
    std::fs::create_dir(&dir).unwrap();
    let mut log = Log::open(dir.join("lever.log")).unwrap();
    let store = Store::open(&dir.join("lever.sqlite"), 1).unwrap();
    store
        .begin_turn(
            "thread",
            Some(NewThread {
                project: None,
                title: "Watch the build",
                cwd: "/tmp",
                harness_instance: "opencode",
                harness_name: "OpenCode",
                mode: "full-access",
            }),
            "Set a wait",
            None,
            1,
        )
        .unwrap();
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
    service.handle_mcp_set_wait("thread", &json!({"on":"notification_arrived","repeat":true}), &mut log);
    let id = service.store.waits(None).unwrap().remove(0).id;
    check(&mut service, &mut log, &id);
    drop(service);
    drop(log);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn lifting_a_hold_drops_a_match_even_if_the_wait_could_not_be_read() {
    with_wait(|service, log, id| {
        let db = rusqlite::Connection::open(service.store.path()).unwrap();
        for reason in [HELD_FOR_TOO_OFTEN, schedule::HELD_FOR_STOP] {
            if reason == schedule::HELD_FOR_STOP {
                service.hold_waits_for_stop(Some("thread"), log).unwrap();
            } else {
                service.store.hold_wait(id, reason, unix_now()).unwrap();
            }
            db.execute("UPDATE waits SET fired = x'00'", []).unwrap();
            assert!(service.store.wait(id).is_err());
            let event = json!({"event":"notification_arrived", "title":"While held"});
            assert!(service.later_wait_has_event(id, event, log).is_empty());
            db.execute("UPDATE waits SET fired = '[]'", []).unwrap();
            assert_eq!(service.lift_waits("thread", log).len(), 1);
            assert_eq!(service.later_wait_came(id, unix_now()), None, "{reason}");
        }
    });
}

#[test]
fn replacing_a_pending_match_changes_the_record_without_repeating_the_notice() {
    with_wait(|service, log, id| {
        let first = json!({"event":"notification_arrived", "title":"First"});
        let last = json!({"event":"notification_arrived", "title":"Last"});
        assert_eq!(service.later_wait_has_event(id, first, log).len(), 1);
        assert!(service.later_wait_has_event(id, last.clone(), log).is_empty());
        assert_eq!(service.store.wait(id).unwrap().unwrap().pending, Some(last.to_string()));
    });
}

#[test]
fn a_clock_correction_does_not_defer_a_pending_event_until_the_old_clock_catches_up() {
    with_wait(|service, _, id| {
        let mut record = service.store.wait(id).unwrap().unwrap();
        record.fired = vec![unix_now() + 7200];
        let before = Instant::now();
        service.watch_later_wait(&record);
        let ready = service.later.live[id].event_ready_at;
        assert!(ready >= before + Duration::from_secs(60));
        assert!(ready <= Instant::now() + Duration::from_secs(60));
    });
}

#[test]
fn lifting_a_rate_hold_also_clears_the_recovered_delay_but_lifting_stop_keeps_it() {
    for reason in [schedule::HELD_FOR_STOP, HELD_FOR_TOO_OFTEN] {
        with_wait(|service, log, id| {
            let db = rusqlite::Connection::open(service.store.path()).unwrap();
            let last = unix_now() + 7200;
            let times = (0..12).rev().map(|i| last - 60 * i).collect::<Vec<_>>();
            db.execute("UPDATE waits SET fired = ?1", [serde_json::to_string(&times).unwrap()])
                .unwrap();
            let record = service.store.hold_wait(id, reason, last + 60).unwrap().unwrap();
            service.watch_later_wait(&record);
            let deadline = service.later.live[id].event_ready_at;
            assert!(deadline > Instant::now());
            assert_eq!(service.lift_waits("thread", log).len(), 1);
            let ready = service.later.live[id].event_ready_at;
            let fired = service.store.wait(id).unwrap().unwrap().fired;
            if reason == HELD_FOR_TOO_OFTEN {
                assert!(fired.is_empty());
                assert!(ready <= Instant::now());
            } else {
                assert_eq!(fired, times);
                assert_eq!(ready, deadline);
            }
        });
    }
}

#[test]
fn one_batch_gives_the_first_notification_to_a_single_wait_and_the_last_to_a_repeating_wait() {
    with_wait(|service, log, repeat| {
        service.handle_mcp_set_wait("thread", &json!({"on":"notification_arrived"}), log);
        for app in ["First", "Middle", "Last"] {
            service.handle_notified(app, log);
        }
        service.look_at_later_waits(log);
        let waits = service.store.waits(None).unwrap();
        assert_eq!(waits.len(), 2);
        for wait in waits {
            let event: Value = serde_json::from_str(&wait.pending.unwrap()).unwrap();
            let expected = if wait.id == repeat { "Last" } else { "First" };
            assert_eq!(event["notification"]["app"], expected);
        }
    });
}
