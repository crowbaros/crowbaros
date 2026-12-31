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
        Some(crate::harness::HarnessConfig {
            id: "opencode".into(),
            name: "OpenCode".into(),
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
    service.handle_mcp_set_wait(
        "thread",
        1,
        &json!({"on":"notification_arrived","repeat":true}),
        &mut log,
    );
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
            assert_eq!(service.lift_waits("thread", WaitLift::Message, log).len(), 1);
            assert_eq!(service.later_wait_came(id, unix_now()), None, "{reason}");
        }
    });
}

fn saved_event_after_error(check: impl FnOnce(&mut Service, &mut Log, &str, rusqlite::Connection)) {
    with_wait(|service, log, id| {
        let event = json!({"event":"notification_arrived","title":"Proof ready"});
        assert_eq!(service.later_wait_has_event(id, event.clone(), log).len(), 1);
        check(
            service,
            log,
            id,
            rusqlite::Connection::open(service.store.path()).unwrap(),
        );
        let (_, pending) = service.look_at_later_waits(log);
        assert_eq!(pending, [id]);
        assert_eq!(
            service.store.wait(id).unwrap().unwrap().pending,
            Some(event.to_string())
        );
    });
}

#[test]
fn goal_continuation_a_failed_waits_read_on_restart_keeps_a_saved_event() {
    saved_event_after_error(|service, log, _, db| {
        service.later = LaterWaits::default();
        assert_eq!(service.later_next_timeout(|_| false), None);
        db.execute("UPDATE waits SET fired = x'00'", []).unwrap();
        service.load_later_waits(log);
        assert!(service.later.live.is_empty());
        assert_eq!(service.later_next_timeout(|_| false), Some(START_RETRY));
        db.execute("UPDATE waits SET fired = '[]'", []).unwrap();
    });
}

#[test]
fn goal_continuation_wait_watch_requires_a_complete_first_read() {
    saved_event_after_error(|service, log, _, db| {
        service.later = LaterWaits::default();
        db.execute("UPDATE waits SET fired = x'00'", []).unwrap();
        let partial = service.handle_waits(Some("other"), false, log);
        assert!(partial.reply.unwrap().refusal_code().is_none());
        let failed = service.handle_waits(Some("other"), true, log);
        assert!(failed.subscribe.is_none());
        assert_eq!(failed.reply.unwrap().refusal_code(), Some(&ErrorCode::StorageError));
        db.execute("UPDATE waits SET fired = '[]'", []).unwrap();
        let restored = service.handle_waits(Some("thread"), true, log);
        assert_eq!(restored.subscribe.as_deref(), Some(WAITS_SUBSCRIPTION));
        assert!(restored.reply.unwrap().refusal_code().is_none());
    });
}

#[test]
fn goal_continuation_a_partial_wait_read_does_not_lift_passed_events() {
    with_wait(|service, log, id| {
        service
            .store
            .begin_turn(
                "other",
                Some(NewThread {
                    project: None,
                    title: "Check the proof",
                    cwd: "/tmp",
                    harness_instance: "opencode",
                    harness_name: "OpenCode",
                    mode: "full-access",
                }),
                "Check the proof",
                None,
                1,
            )
            .unwrap();
        let mut record = service.store.wait(id).unwrap().unwrap();
        record.thread_id = "other".into();
        record.id = "again".into();
        service.store.insert_wait(&record).unwrap();
        record.repeat = false;
        record.id = "exit".into();
        record.kind = "process_exited".into();
        record.spec = json!({"pid":std::process::id(),"start_time":0,"note":"Check"}).to_string();
        service.store.insert_wait(&record).unwrap();
        record.id = "once".into();
        record.kind = "time".into();
        record.spec = json!({"note":"Check"}).to_string();
        record.next_at = Some(unix_now() - 60);
        service.store.insert_wait(&record).unwrap();
        service.hold_waits_for_stop(Some("other"), log).unwrap();
        service.later = LaterWaits::default();
        let db = rusqlite::Connection::open(service.store.path()).unwrap();
        db.execute("UPDATE waits SET fired=x'00' WHERE id=?1", [id]).unwrap();
        service.lift_waits("other", WaitLift::Message, log);
        db.execute("UPDATE waits SET fired='[]' WHERE id=?1", [id]).unwrap();
        let (_, pending) = service.look_at_later_waits(log);
        for id in ["exit", "once"] {
            let passed = service.store.wait(id).unwrap().unwrap();
            assert_eq!(passed.held.as_deref(), Some(HELD_PASSED), "{id}");
            assert!(passed.pending.is_none());
        }
        assert!(pending.is_empty());
        assert!(service.store.wait("again").unwrap().unwrap().held.is_none());
        assert!(service.later.live.contains_key("again"));
    });
}

#[test]
fn goal_continuation_a_failed_archive_check_keeps_a_saved_event() {
    saved_event_after_error(|service, log, id, db| {
        db.execute("UPDATE threads SET archived = x'00'", []).unwrap();
        assert!(service.recorded().archived("thread").is_err());
        assert!(
            service
                .prepare_later_turn(id, &HashSet::new(), &mut Vec::new(), log)
                .is_none()
        );
        assert!(service.later.pending.contains(id));
        assert!(service.later_next_timeout(|_| false).is_some_and(|t| t <= START_RETRY));
        db.execute("UPDATE threads SET archived = 0", []).unwrap();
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
            assert_eq!(service.lift_waits("thread", WaitLift::Message, log).len(), 1);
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
        service.handle_mcp_set_wait("thread", 1, &json!({"on":"notification_arrived"}), log);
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

fn use_zone(service: &mut Service, name: &str) {
    let path = service.store.path().with_file_name("localtime");
    let link = path.with_extension("new");
    std::os::unix::fs::symlink(
        std::path::Path::new(crowbar_ipc::time_zone::ZONEINFO_DIR).join(name),
        &link,
    )
    .unwrap();
    std::fs::rename(link, &path).unwrap();
    service.later.clock.localtime = path;
}

fn tool_wait(outcome: RequestOutcome) -> Value {
    let reply = serde_json::to_value(outcome.reply.unwrap()).unwrap();
    assert_eq!(reply["ok"], true, "{reply}");
    serde_json::from_str(reply["text"].as_str().unwrap()).unwrap()
}

#[test]
fn set_and_list_waits_use_the_local_clock_and_reread_the_saved_format() {
    use crowbar_protocol::time_format::{SavedTimeFormat, TimeFormat};
    with_wait(|service, log, _| {
        use_zone(service, "Etc/GMT+4");
        let home = service.store.path().with_file_name("home");
        service.set_wait_home(&home);
        let note = "Read the report.\nTell me about errors.";
        let calendar = tool_wait(service.handle_mcp_set_wait(
            "thread",
            1,
            &json!({
                "on":"time", "at":"09:30", "weekdays":["friday","monday"], "note":note
            }),
            log,
        ));
        assert_eq!(calendar["what"], "9:30 AM on Mon, Fri");
        assert_eq!(
            calendar["calendar"],
            json!({"hour":9,"minute":30,"weekdays":["monday","friday"]})
        );
        assert_eq!(calendar["repeat"], true);
        assert_eq!(calendar["note"], note);
        let at = unix_now().div_euclid(86_400) * 86_400 + 86_400 + 19 * 3600 + 7 * 60;
        let once = tool_wait(service.handle_mcp_set_wait("thread", 1, &json!({"on":"time","at":at,"note":note}), log));
        assert!(once["what"].as_str().unwrap().starts_with("At 3:07 PM on "), "{once}");
        assert!(once.get("calendar").is_none());
        let interval = tool_wait(service.handle_mcp_set_wait(
            "thread",
            1,
            &json!({"on":"time","every_minutes":1440,"note":note}),
            log,
        ));
        assert_eq!(interval["what"], "Every 24 hours");
        let path = crowbar_fs::person_config_dir(&home).join(SavedTimeFormat::FILE_NAME);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        for (version, calendar_label, once_label) in [
            (SavedTimeFormat::SCHEMA, "09:30 on Mon, Fri", "At 15:07 on "),
            (SavedTimeFormat::SCHEMA + 1, "9:30 AM on Mon, Fri", "At 3:07 PM on "),
        ] {
            let settings = serde_json::to_vec(&SavedTimeFormat {
                schema_version: version,
                format: TimeFormat::TwentyFourHour,
            })
            .unwrap();
            std::fs::write(&path, &settings).unwrap();
            let list = tool_wait(service.handle_mcp_list_waits("thread", 1, log));
            let waits = &list["waits"];
            assert_eq!(waits[1]["what"], calendar_label);
            assert_eq!(waits[1]["calendar"], calendar["calendar"]);
            assert_eq!(waits[1]["next"], calendar["next"]);
            assert_eq!(waits[1]["note"], note);
            assert!(waits[2]["what"].as_str().unwrap().starts_with(once_label), "{waits}");
            assert_eq!(waits[3]["what"], "Every 24 hours");
            assert_eq!(waits[3]["next"], interval["next"]);
            assert_eq!(std::fs::read(&path).unwrap(), settings);
        }
    });
}

#[test]
fn a_running_service_retargets_the_clock_in_both_directions_and_consumes_a_date_only_once() {
    with_wait(|service, log, _| {
        use_zone(service, "UTC");
        let wait = tool_wait(service.handle_mcp_set_wait(
            "thread",
            1,
            &json!({
                "on":"time", "at":"09:00", "note":"Check the report."
            }),
            log,
        ));
        let id = wait["wait"].as_str().unwrap();
        let morning = schedule::parse_rfc3339("2024-03-11T12:30Z").unwrap();
        let due = morning + 1800;
        for (name, at) in [
            ("America/New_York", due),
            ("America/Los_Angeles", due + 3 * 3600),
            ("America/New_York", due),
        ] {
            use_zone(service, name);
            let changed = service.refresh_wait_clock(morning, log);
            assert_eq!(changed.len(), 1);
            let event = serde_json::to_value(&changed[0].message).unwrap();
            assert_eq!(event["wait"]["next"], at);
            assert_eq!(event["wait"]["what"], "9:00 AM every day");
            assert!(service.refresh_wait_clock(morning, log).is_empty());
            assert_eq!(service.store.wait(id).unwrap().unwrap().next_at, Some(at));
            assert!(service.later_wait_came(id, at - 1).is_none());
        }
        let event = service.later_wait_came(id, due).unwrap();
        assert_eq!(event["date"], "2024-03-11");
        assert_eq!(service.later_wait_has_event(id, event, log).len(), 1);
        assert!(service.later_wait_came(id, due).is_none());
        use_zone(service, "America/Los_Angeles");
        assert!(service.refresh_wait_clock(due, log).is_empty());
        let mut record = service.store.wait(id).unwrap().unwrap();
        let pending = record.clone();
        advance_time(&mut record, due, &service.later.clock).unwrap();
        let next = due + 3 * 3600 + 86_400;
        assert_eq!(record.next_at, Some(next));
        assert!(service.store.begin_wait_turn(&record, "Read the report.", due).is_err());
        assert_eq!(service.store.wait(id).unwrap().unwrap(), pending);
        service
            .store
            .finish_turn("thread", 1, &TurnState::Done, None, due)
            .unwrap();
        service.store.begin_wait_turn(&record, "Read the report.", due).unwrap();
        let saved = service.store.wait(id).unwrap().unwrap();
        assert_eq!(saved.turns, 1);
        assert_eq!(saved.spec, record.spec);
        assert_eq!(saved.next_at, Some(next));
        assert!(saved.pending.is_none());
        service.later = LaterWaits::default();
        use_zone(service, "America/New_York");
        service.load_later_waits(log);
        service.refresh_wait_clock(morning - 86_400, log);
        assert_eq!(service.store.wait(id).unwrap().unwrap().next_at, Some(due + 86_400));
        assert!(service.later_wait_came(id, due).is_none());
        assert!(service.later_wait_came(id, due + 86_400).is_some());
    });
}

#[test]
fn lifting_stop_discards_missed_calendar_days_and_keeps_the_same_note_and_weekdays() {
    with_wait(|service, log, _| {
        use_zone(service, "UTC");
        let wait = tool_wait(service.handle_mcp_set_wait(
            "thread",
            1,
            &json!({
                "on":"time", "at":"09:00", "weekdays":["monday"], "note":"Check the report."
            }),
            log,
        ));
        service.hold_waits_for_stop(Some("thread"), log).unwrap();
        let id = wait["wait"].as_str().unwrap();
        let mut held = service.store.wait(id).unwrap().unwrap();
        let next = held.next_at.unwrap();
        held.next_at = Some(next - 21 * 86_400);
        service.store.set_wait_schedule(&held).unwrap();
        service.lift_waits("thread", WaitLift::Message, log);
        let lifted = service.store.wait(id).unwrap().unwrap();
        assert_eq!(lifted.next_at, Some(next));
        assert_eq!(lifted.turns, 0);
        assert!(lifted.held.is_none() && lifted.pending.is_none());
        assert_eq!(wait_note(&lifted).unwrap(), "Check the report.");
        assert_eq!(service.later.label(&lifted), "9:00 AM on Mon");
    });
}

#[test]
fn a_restart_in_another_zone_keeps_one_missed_time_on_its_original_weekday() {
    with_wait(|service, log, _| {
        use_zone(service, "UTC");
        let wait = tool_wait(service.handle_mcp_set_wait(
            "thread",
            1,
            &json!({
                "on":"time", "at":"09:00", "weekdays":["monday"], "note":"Read the weekly report."
            }),
            log,
        ));
        let id = wait["wait"].as_str().unwrap();
        let first = wait["next"].as_i64().unwrap();
        let now = first + 16 * 86_400;
        service.later = LaterWaits::default();
        use_zone(service, "Etc/GMT+4");
        let installed = rustix::fs::Timespec {
            tv_sec: now,
            tv_nsec: 0,
        };
        rustix::fs::utimensat(
            rustix::fs::CWD,
            &service.later.clock.localtime,
            &rustix::fs::Timestamps {
                last_access: installed,
                last_modification: installed,
            },
            rustix::fs::AtFlags::SYMLINK_NOFOLLOW,
        )
        .unwrap();
        service.load_later_waits(log);
        service.refresh_wait_clock(now, log);
        let local_due = first + 4 * 3600;
        let mut record = service.store.wait(id).unwrap().unwrap();
        assert_eq!(record.next_at, Some(local_due));
        let event = service.later_wait_came(id, now).unwrap();
        assert_eq!(event["at"], local_due);
        record.pending = Some(event.to_string());
        advance_time(&mut record, now, &service.later.clock).unwrap();
        assert_eq!(record.next_at, Some(local_due + 21 * 86_400));
    });
}

#[test]
fn a_time_that_passes_before_the_new_zone_is_noticed_still_comes() {
    for restart in [false, true] {
        with_wait(|service, log, _| {
            use_zone(service, "Etc/GMT+3");
            let due = (unix_now().div_euclid(60) + 2) * 60;
            let time = format!("{:02}:{:02}", due / 3600 % 24, due / 60 % 60);
            let wait = tool_wait(service.handle_mcp_set_wait(
                "thread",
                1,
                &json!({"on":"time","at":time,"note":"Read the report."}),
                log,
            ));
            let id = wait["wait"].as_str().unwrap();
            assert_eq!(wait["next"], due + 3 * 3600);
            service.refresh_wait_clock(due - 10, log);
            if restart {
                service.later = LaterWaits::default();
            }
            use_zone(service, "UTC");
            if restart {
                use std::os::unix::fs::MetadataExt;
                let installed = std::fs::symlink_metadata(&service.later.clock.localtime)
                    .unwrap()
                    .mtime();
                let created = installed + 1;
                assert!(created < due);
                rusqlite::Connection::open(service.store.path())
                    .unwrap()
                    .execute(
                        "UPDATE waits SET created_at = ?1 WHERE id = ?2",
                        rusqlite::params![created, id],
                    )
                    .unwrap();
            }
            service.load_later_waits(log);
            service.refresh_wait_clock(due + 20, log);
            let mut record = service.store.wait(id).unwrap().unwrap();
            assert_eq!(record.next_at, Some(due));
            let event = service.later_wait_came(id, due + 20).unwrap();
            assert_eq!(event["at"], due);
            record.pending = Some(event.to_string());
            advance_time(&mut record, due + 20, &service.later.clock).unwrap();
            assert_eq!(record.next_at, Some(due + 86_400));
        });
    }
}

#[test]
fn one_time_reminders_follow_the_zone_in_archive_previews_and_end_notices_before_the_next_poll() {
    with_wait(|service, log, _| {
        let project = service
            .store
            .open_project(
                &crate::project::Folder {
                    path: "/work/Book".into(),
                    identity: "1:2:3".into(),
                },
                None,
            )
            .unwrap();
        rusqlite::Connection::open(service.store.path())
            .unwrap()
            .execute(
                "UPDATE threads SET project_id=?1, project_state='chosen' WHERE id='thread'",
                [&project],
            )
            .unwrap();
        use_zone(service, "UTC");
        let at = unix_now().div_euclid(86_400) * 86_400 + 86_400 + 19 * 3600;
        let wait = tool_wait(service.handle_mcp_set_wait(
            "thread",
            1,
            &json!({"on":"time","at":at,"note":"Read the report."}),
            log,
        ));
        assert!(wait["what"].as_str().unwrap().starts_with("At 7:00 PM on "));
        use_zone(service, "Etc/GMT+4");
        let preview = serde_json::to_value(service.preview_project_archive(&project, None).reply.unwrap()).unwrap();
        let name = preview["schedule_names"][0].as_str().unwrap();
        let record = service.store.wait(wait["wait"].as_str().unwrap()).unwrap().unwrap();
        let ended = service.end_later_wait(record, "ended", log).unwrap();
        let event = serde_json::to_value(&ended[0].message).unwrap();
        assert!(
            name.contains("At 3:00 PM on ") && event["wait"]["what"].as_str().unwrap().starts_with("At 3:00 PM on "),
            "{name} {event}"
        );
    });
}

#[test]
fn a_date_matched_before_a_write_failure_keeps_its_due_time_through_a_zone_change() {
    with_wait(|service, log, _| {
        use_zone(service, "UTC");
        let when = unix_now() + 3600;
        let time = format!("{:02}:{:02}", when / 3600 % 24, when / 60 % 60);
        let wait = tool_wait(service.handle_mcp_set_wait(
            "thread",
            1,
            &json!({"on":"time","at":time,"note":"Read the report."}),
            log,
        ));
        let id = wait["wait"].as_str().unwrap();
        let due = wait["next"].as_i64().unwrap();
        service.refresh_wait_clock(due, log);
        let event = service.later_wait_came(id, due).unwrap();
        let db = rusqlite::Connection::open(service.store.path()).unwrap();
        db.execute_batch(
            "CREATE TRIGGER refuse_event BEFORE UPDATE OF pending ON waits BEGIN SELECT RAISE(ABORT, 'full'); END;",
        )
        .unwrap();
        assert!(service.later_wait_has_event(id, event.clone(), log).is_empty());
        assert!(service.store.wait(id).unwrap().unwrap().pending.is_none());
        db.execute_batch("DROP TRIGGER refuse_event").unwrap();
        use_zone(service, "Etc/GMT+4");
        service.refresh_wait_clock(due + 90, log);
        let retry = service.later_wait_came(id, due + 90).unwrap();
        assert_eq!(retry, event);
        assert_eq!(service.later_wait_has_event(id, retry, log).len(), 1);
        let mut record = service.store.wait(id).unwrap().unwrap();
        assert_eq!(record.next_at, Some(due));
        assert_eq!(record.pending, Some(event.to_string()));
        advance_time(&mut record, due + 90, &service.later.clock).unwrap();
        assert_eq!(record.next_at, Some(due + 4 * 3600 + 86_400));
    });
}

#[test]
fn lifting_stop_with_an_unreadable_zone_keeps_the_first_local_time_after_the_message() {
    with_wait(|service, log, _| {
        use_zone(service, "Etc/GMT+4");
        let due = (unix_now().div_euclid(60) + 60) * 60;
        let time = format!("{:02}:{:02}", (due / 3600 + 20) % 24, due / 60 % 60);
        let wait = tool_wait(service.handle_mcp_set_wait(
            "thread",
            1,
            &json!({"on":"time", "at":time, "note":"Read the report."}),
            log,
        ));
        assert_eq!(wait["next"], due);
        let id = wait["wait"].as_str().unwrap();
        service.hold_waits_for_stop(Some("thread"), log).unwrap();
        let mut held = service.store.wait(id).unwrap().unwrap();
        held.next_at = Some(due - 86_400);
        service.store.set_wait_schedule(&held).unwrap();
        service.later = LaterWaits::default();
        service.later.clock.localtime = service.store.path().to_owned();
        service.lift_waits("thread", WaitLift::Message, log);
        let lifted = service.store.wait(id).unwrap().unwrap();
        assert!(lifted.held.is_none());
        assert_eq!(lifted.spec, held.spec);
        assert_eq!(lifted.next_at, held.next_at);
        assert!(service.later_wait_came(id, due - 1).is_none());
        service.later = LaterWaits::default();
        use_zone(service, "Etc/GMT+4");
        service.load_later_waits(log);
        service.refresh_wait_clock(due + 20, log);
        assert_eq!(service.store.wait(id).unwrap().unwrap().next_at, Some(due));
        assert_eq!(service.later_wait_came(id, due + 20).unwrap()["at"], due);
    });
}

#[test]
fn a_skipped_date_in_the_new_zone_does_not_hide_the_following_missed_weekday() {
    with_wait(|service, log, _| {
        use_zone(service, "UTC");
        let wait = tool_wait(service.handle_mcp_set_wait(
            "thread",
            1,
            &json!({"on":"time", "at":"09:00", "weekdays":["friday"], "note":"Read the report."}),
            log,
        ));
        let id = wait["wait"].as_str().unwrap();
        let mut record = service.store.wait(id).unwrap().unwrap();
        record.next_at = schedule::parse_rfc3339("2011-12-30T09:00Z");
        service.store.set_wait_schedule(&record).unwrap();
        let now = schedule::parse_rfc3339("2012-01-10T00:00Z").unwrap();
        use_zone(service, "Pacific/Apia");
        service.refresh_wait_clock(now, log);
        let mut record = service.store.wait(id).unwrap().unwrap();
        assert_eq!(record.next_at, schedule::parse_rfc3339("2012-01-05T19:00Z"));
        let event = service.later_wait_came(id, now).unwrap();
        assert_eq!(event["date"], "2012-01-06");
        record.pending = Some(event.to_string());
        advance_time(&mut record, now, &service.later.clock).unwrap();
        assert_eq!(record.next_at, schedule::parse_rfc3339("2012-01-12T19:00Z"));
    });
}

#[test]
fn an_unreadable_zone_leaves_fixed_times_running_and_defers_only_calendar_times() {
    with_wait(|service, log, _| {
        use_zone(service, "Etc/GMT+4");
        let ids = [
            json!({"on":"time", "in_minutes":10, "note":"Check the build."}),
            json!({"on":"time", "every_minutes":60, "note":"Check the log."}),
            json!({"on":"time", "at":"09:00", "note":"Check the inbox."}),
        ]
        .map(|args| {
            let wait = tool_wait(service.handle_mcp_set_wait("thread", 1, &args, log));
            let id = wait["wait"].as_str().unwrap().to_owned();
            let mut record = service.store.wait(&id).unwrap().unwrap();
            record.next_at = Some(unix_now() - 100);
            service.store.set_wait_schedule(&record).unwrap();
            id
        });
        service
            .store
            .finish_turn("thread", 1, &TurnState::Done, None, unix_now())
            .unwrap();
        service.later.clock.localtime = service.store.path().to_owned();
        service.refresh_wait_clock(unix_now(), log);
        let next = service.later_next_timeout(|_| false);
        let (_, ready) = service.look_at_later_waits(log);
        assert_eq!(ready.len(), 2);
        assert_eq!(next, Some(Duration::ZERO));
        assert!(!ready.contains(&ids[2]));
        for id in &ids[..2] {
            assert!(ready.contains(id));
            let turn = service
                .prepare_later_turn(id, &HashSet::new(), &mut Vec::new(), log)
                .unwrap();
            assert!(turn.text.contains("Local time is unavailable."), "{}", turn.text);
            let event: Value =
                serde_json::from_str(turn.text.lines().find(|line| line.starts_with('{')).unwrap()).unwrap();
            assert!(event["late_by_seconds"].as_i64().unwrap() >= 100);
            assert_eq!(event.get("time"), Some(&Value::Null));
            assert_eq!(event.get("now"), Some(&Value::Null));
            if turn.record.repeat {
                assert_eq!(turn.record.next_at.unwrap() - event["at"].as_i64().unwrap(), 3600);
            }
        }
        service.look_at_later_waits(log);
        let entries = std::fs::read_to_string(service.store.path().with_file_name("lever.log")).unwrap();
        assert_eq!(entries.matches("could not read the machine's time zone").count(), 1);
        use_zone(service, "Etc/GMT+4");
        assert!(service.look_at_later_waits(log).1.contains(&ids[2]));
    });
}

#[test]
fn setting_fixed_times_does_not_require_a_zone() {
    with_wait(|service, log, _| {
        service.later.clock.localtime = service.store.path().to_owned();
        let once = tool_wait(service.handle_mcp_set_wait(
            "thread",
            1,
            &json!({"on":"time","in_minutes":10,"note":"Send the summary."}),
            log,
        ));
        assert_eq!(once["what"], "Local time unavailable");
        let interval = tool_wait(service.handle_mcp_set_wait(
            "thread",
            1,
            &json!({"on":"time","every_minutes":60,"note":"Review the log."}),
            log,
        ));
        assert!(interval["next"].is_i64());
        let daily = service.handle_mcp_set_wait(
            "thread",
            1,
            &json!({"on":"time","at":"09:00","note":"Review the log."}),
            log,
        );
        assert_eq!(serde_json::to_value(daily.reply.unwrap()).unwrap()["ok"], false);
    });
}

#[test]
fn a_stop_lifted_before_a_missed_reminder_cannot_erase_it_when_moving_east() {
    for held_days in [0, 1, 7] {
        with_wait(|service, log, _| {
            use_zone(service, "Etc/GMT+5");
            let wait = tool_wait(service.handle_mcp_set_wait(
                "thread",
                1,
                &json!({"on":"time", "at":"09:00", "note":"Read the report."}),
                log,
            ));
            let id = wait["wait"].as_str().unwrap();
            let yesterday = (unix_now().div_euclid(86_400) - 1) * 86_400;
            let utc = |hour: i64| yesterday + hour * 3600;
            let held = held_days * 86_400;
            rusqlite::Connection::open(service.store.path())
                .unwrap()
                .execute(
                    "UPDATE waits SET created_at=?1, next_at=?2 WHERE id=?3",
                    rusqlite::params![utc(11) - held, utc(14) - held, id],
                )
                .unwrap();
            service
                .store
                .hold_wait(id, schedule::HELD_FOR_STOP, utc(11) - held + 30 * 60)
                .unwrap();
            service.store.lift_waits("thread", utc(12)).unwrap();
            service.later = LaterWaits::default();
            use_zone(service, "UTC");
            service.load_later_waits(log);
            let now = utc(14) + 35 * 60;
            service.refresh_wait_clock(now, log);
            assert_eq!(service.store.wait(id).unwrap().unwrap().next_at, Some(utc(9)));
            service.later = LaterWaits::default();
            use_zone(service, "UTC");
            service.load_later_waits(log);
            service.refresh_wait_clock(now, log);
            let mut record = service.store.wait(id).unwrap().unwrap();
            assert_eq!(record.next_at, Some(utc(9)));
            let event = service.later_wait_came(id, now).unwrap();
            assert_eq!(event["at"], utc(9));
            record.pending = Some(event.to_string());
            advance_time(&mut record, now, &service.later.clock).unwrap();
            assert_eq!(record.next_at, Some(utc(9) + 86_400));
        });
    }
}

#[test]
fn a_new_local_time_that_passes_under_stop_stays_skipped_even_if_the_zone_was_unreadable() {
    with_wait(|service, log, _| {
        use_zone(service, "Etc/GMT+4");
        let due = (unix_now().div_euclid(60) + 20) * 60;
        let time = format!("{:02}:{:02}", due / 3600 % 24, due / 60 % 60);
        let wait = tool_wait(service.handle_mcp_set_wait(
            "thread",
            1,
            &json!({"on":"time","at":time,"note":"Check the report."}),
            log,
        ));
        let id = wait["wait"].as_str().unwrap();
        assert_eq!(wait["next"], due + 4 * 3600);
        service.hold_waits_for_stop(Some("thread"), log).unwrap();
        use_zone(service, "UTC");
        service.store.lift_waits("thread", due + 30).unwrap();
        service.later = LaterWaits::default();
        service.later.clock.localtime = service.store.path().with_file_name("localtime");
        service.load_later_waits(log);
        service.refresh_wait_clock(due + 60, log);
        assert_eq!(service.store.wait(id).unwrap().unwrap().next_at, Some(due + 86_400));
        assert!(service.later_wait_came(id, due + 60).is_none());
        assert_eq!(service.later_wait_came(id, due + 86_400).unwrap()["at"], due + 86_400);
    });
}

#[test]
fn a_schedule_write_error_cannot_leave_the_thread_held_or_deliver_a_time_that_passed_under_stop() {
    for calendar in [true, false] {
        for restart in [false, true] {
            with_wait(|service, log, event_id| {
                use_zone(service, "UTC");
                let now = unix_now();
                let future = (now.div_euclid(60) + 12) * 60;
                let time = format!("{:02}:{:02}", future / 3600 % 24, future / 60 % 60);
                let args = if calendar {
                    json!({"on":"time","at":time,"note":"Check the log."})
                } else {
                    json!({"on":"time","at":future,"every_minutes":30,"note":"Check the log."})
                };
                let wait = tool_wait(service.handle_mcp_set_wait("thread", 1, &args, log));
                let timer = wait["wait"].as_str().unwrap();
                assert_eq!(wait["next"], future);
                service.refresh_wait_clock(now, log);
                service.store.set_waits_stopped(Some("thread"), true).unwrap();
                service.hold_waits_for_stop(Some("thread"), log).unwrap();
                let mut saved = service.store.wait(timer).unwrap().unwrap();
                saved.next_at = Some(future - if calendar { 86_400 } else { 1800 });
                service.store.set_wait_schedule(&saved).unwrap();
                let db = rusqlite::Connection::open(service.store.path()).unwrap();
                db.execute_batch(
                    "CREATE TRIGGER refuse_next BEFORE UPDATE OF next_at ON waits BEGIN SELECT RAISE(ABORT, 'full'); END;",
                ).unwrap();
                service.lift_waits("thread", WaitLift::Message, log);
                assert!(service.store.waits_allowed("thread").unwrap());
                if restart {
                    service.later = LaterWaits::default();
                    use_zone(service, "UTC");
                }
                assert!(service.look_at_later_waits(log).1.is_empty());
                assert!(service.store.wait(timer).unwrap().unwrap().pending.is_none());
                assert_eq!(service.later_next_timeout(|_| false), Some(START_RETRY));
                db.execute_batch("DROP TRIGGER refuse_next").unwrap();
                assert!(service.look_at_later_waits(log).1.is_empty());
                let event = service.store.wait(event_id).unwrap().unwrap();
                let saved = service.store.wait(timer).unwrap().unwrap();
                assert_eq!((&event.held, &saved.held), (&None, &None));
                assert_eq!(saved.next_at, Some(future));
                let change = json!({"event":"notification_arrived","title":"After release"});
                assert_eq!(service.later_wait_has_event(event_id, change, log).len(), 1);
                assert_eq!(service.later_wait_came(timer, future).unwrap()["at"], future);
            });
        }
    }
}

#[test]
fn a_failed_release_keeps_the_thread_and_its_waits_stopped_together() {
    with_wait(|service, log, id| {
        service.store.set_waits_stopped(Some("thread"), true).unwrap();
        service.hold_waits_for_stop(Some("thread"), log).unwrap();
        let db = rusqlite::Connection::open(service.store.path()).unwrap();
        db.execute_batch(
            "CREATE TRIGGER refuse_release BEFORE UPDATE OF lifted_at ON waits BEGIN SELECT RAISE(ABORT, 'full'); END;",
        )
        .unwrap();
        assert!(service.lift_waits("thread", WaitLift::Message, log).is_empty());
        assert_eq!(
            service.store.wait(id).unwrap().unwrap().held.as_deref(),
            Some(schedule::HELD_FOR_STOP)
        );
        assert!(!service.store.waits_allowed("thread").unwrap());
        assert!(service.later.stopped.contains("thread"));
        db.execute_batch("DROP TRIGGER refuse_release").unwrap();
        assert_eq!(service.lift_waits("thread", WaitLift::Message, log).len(), 1);
        assert!(service.store.waits_allowed("thread").unwrap());
        assert!(service.store.wait(id).unwrap().unwrap().held.is_none());
        assert!(!service.later.stopped.contains("thread"));
    });
}

#[test]
fn an_interrupted_release_does_not_delay_an_independent_calendar_match() {
    with_wait(|service, log, _| {
        use_zone(service, "UTC");
        let now = unix_now();
        let [interval, calendar] = [
            json!({"on":"time","every_minutes":30,"note":"Check the log."}),
            json!({"on":"time","at":"09:00","note":"Check the report."}),
        ]
        .map(|args| {
            let wait = tool_wait(service.handle_mcp_set_wait("thread", 1, &args, log));
            let id = wait["wait"].as_str().unwrap().to_owned();
            let mut record = service.store.wait(&id).unwrap().unwrap();
            record.next_at = Some(now - 60);
            service.store.set_wait_schedule(&record).unwrap();
            id
        });
        service
            .store
            .hold_wait(&interval, HELD_FOR_TOO_OFTEN, now - 120)
            .unwrap();
        let db = rusqlite::Connection::open(service.store.path()).unwrap();
        db.execute_batch(
            "CREATE TRIGGER refuse_next BEFORE UPDATE OF next_at ON waits BEGIN SELECT RAISE(ABORT, 'full'); END;",
        )
        .unwrap();
        service.lift_waits("thread", WaitLift::Message, log);
        let (_, due) = service.look_at_later_waits(log);
        assert_eq!(due, [calendar]);
        assert!(service.store.wait(&interval).unwrap().unwrap().pending.is_none());
    });
}
