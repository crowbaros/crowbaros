use super::*;
use serde_json::{Value, json};

const THREAD: &str = "thread";
const UNKNOWN: &str = "Could not check Activity. Try again.";
const FINISHED: &str = "This work has finished. Refresh Activity.";

fn fixture() -> (Service, PathBuf, Log) {
    let (mut service, dir) = test_service("recovery");
    let mut log = Log::open(dir.join("lever.log")).unwrap();
    service
        .store
        .create_discovered_thread(THREAD, "Draft", "/tmp", "inst", "Stub", "session", "ask-first", 1, 1)
        .unwrap();
    let root = dir.join("groups");
    fs::create_dir(&root).unwrap();
    fs::write(root.join("cgroup.procs"), "").unwrap();
    service.set_cgroup_root_for_test(root, &mut log);
    (service, dir, log)
}

fn recover(service: &mut Service, root: PathBuf, log: &mut Log) {
    let mut next = crate::cgroup::CgroupManager::init(root, log);
    let owners = service.store.project_action_owners().unwrap();
    service
        .store
        .recover_groups(|saved| next.recover_work(&owners, saved))
        .unwrap();
    service.set_cgroups(next);
}

fn inspect(service: &mut Service, log: &mut Log, query: Value) -> Value {
    let request = json!({"op":"inspect-activity","request":1,"query":query});
    service.handle_request(1, true, false, &request, log).reply.unwrap()["report"].clone()
}

fn preview(service: &mut Service, log: &mut Log) -> Value {
    inspect(service, log, json!({"action":"preview","thread":THREAD}))
}

fn confirm(service: &mut Service, log: &mut Log, seen: &Value) -> Value {
    inspect(
        service,
        log,
        json!({"action":"stop","thread":THREAD,"preview":seen["preview"]}),
    )
}

fn check_unknown(service: &mut Service, log: &mut Log) {
    let (row, _) = thread_activity(service, None);
    assert!(row.retired && row.working);
    assert!(service.processes_using_copy(THREAD));
    assert_eq!(preview(service, log), json!({"view":"unavailable","reason":UNKNOWN}));
    assert!(!service.stop_process_group(THREAD));
}

fn check_finished(service: &mut Service, log: &mut Log) {
    assert_eq!(preview(service, log)["reason"], FINISHED);
    let (row, _) = thread_activity(service, None);
    assert!(!row.retired && !row.working);
    assert!(!service.processes_using_copy(THREAD));
}

#[test]
fn machine_activity_keeps_unverified_work_visible_after_repeated_recovery() {
    let (mut service, dir, mut log) = fixture();
    let group = service.prepare_work_group(THREAD).unwrap().unwrap();
    fs::write(group.join("cgroup.kill"), "").unwrap();
    for _ in 0..2 {
        recover(&mut service, dir.join("groups"), &mut log);
        check_unknown(&mut service, &mut log);
        assert!(thread_activity(&service, None).0.processes.is_empty());
        assert!(fs::read(group.join("cgroup.kill")).unwrap().is_empty());
    }
    fs::write(group.join("cgroup.events"), "populated 1\n").unwrap();
    let seen = preview(&mut service, &mut log);
    assert_eq!(seen["view"], "preview", "{seen}");
    assert!(seen["targets"][0]["background_processes"].is_null(), "{seen}");
    fs::remove_file(group.join("cgroup.events")).unwrap();
    let refused = confirm(&mut service, &mut log, &seen);
    assert_eq!(refused["view"], "unavailable", "{refused}");
    assert!(fs::read(group.join("cgroup.kill")).unwrap().is_empty());
    fs::write(group.join("cgroup.events"), "populated 0\n").unwrap();
    check_finished(&mut service, &mut log);
    fs::remove_dir_all(dir).unwrap();
}

fn replace(dir: &Path, group: &Path, populated: bool) {
    fs::write(group.join("cgroup.events"), "populated 1\n").unwrap();
    fs::rename(group, dir.join("prior")).unwrap();
    fs::create_dir(group).unwrap();
    fs::write(
        group.join("cgroup.events"),
        format!("populated {}\n", u8::from(populated)),
    )
    .unwrap();
    fs::write(group.join("cgroup.procs"), "").unwrap();
    fs::write(group.join("cgroup.kill"), "").unwrap();
}

#[test]
fn machine_activity_does_not_take_an_empty_replacement_for_the_original_group() {
    let (mut service, dir, mut log) = fixture();
    let group = service.prepare_work_group(THREAD).unwrap().unwrap();
    replace(&dir, &group, false);
    check_unknown(&mut service, &mut log);
    for _ in 0..2 {
        recover(&mut service, dir.join("groups"), &mut log);
        check_unknown(&mut service, &mut log);
        assert!(service.prepare_work_group(THREAD).is_err());
    }
    recover(&mut service, dir.join("missing"), &mut log);
    check_unknown(&mut service, &mut log);
    assert_eq!(
        fs::read_to_string(dir.join("prior/cgroup.events")).unwrap(),
        "populated 1\n"
    );
    assert!(fs::read(group.join("cgroup.kill")).unwrap().is_empty());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn machine_activity_rechecks_a_displaced_group_before_the_next_restart() {
    let (mut service, dir, mut log) = fixture();
    let group = service.prepare_work_group(THREAD).unwrap().unwrap();
    replace(&dir, &group, true);
    recover(&mut service, dir.join("groups"), &mut log);
    check_unknown(&mut service, &mut log);
    fs::rename(&group, dir.join("other")).unwrap();
    let scan = service.inspect_processes();
    check_finished(&mut service, &mut log);
    assert!(!scan.placements().current());
    fs::create_dir(&group).unwrap();
    fs::write(group.join("cgroup.events"), "populated 1\n").unwrap();
    check_finished(&mut service, &mut log);
    recover(&mut service, dir.join("groups"), &mut log);
    check_finished(&mut service, &mut log);
    assert!(service.prepare_work_group(THREAD).is_err());
    fs::write(group.join("cgroup.events"), "populated 0\n").unwrap();
    assert_eq!(service.prepare_work_group(THREAD).unwrap(), Some(group));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn machine_activity_keeps_confirmed_absence_through_lost_access_and_replacement() {
    let (mut service, dir, mut log) = fixture();
    let group = service.prepare_work_group(THREAD).unwrap().unwrap();
    fs::rename(&group, dir.join("old")).unwrap();
    recover(&mut service, dir.join("groups"), &mut log);
    check_finished(&mut service, &mut log);
    for _ in 0..2 {
        recover(&mut service, dir.join("missing"), &mut log);
        check_finished(&mut service, &mut log);
    }
    fs::create_dir(&group).unwrap();
    fs::write(group.join("cgroup.events"), "populated 1\n").unwrap();
    fs::write(group.join("cgroup.kill"), "").unwrap();
    for _ in 0..2 {
        recover(&mut service, dir.join("groups"), &mut log);
        check_finished(&mut service, &mut log);
        assert!(service.cgroups.thread_dir(THREAD).is_none());
        assert!(service.prepare_work_group(THREAD).is_err());
        assert!(!service.stop_process_group(THREAD));
        assert!(fs::read(group.join("cgroup.kill")).unwrap().is_empty());
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn machine_activity_an_incomplete_recovery_marker_cannot_authorize_a_group_or_prove_it_gone() {
    for marker in [json!({"absent":true}), json!({"vacant":true})] {
        let (mut service, dir, mut log) = fixture();
        let group = service.prepare_work_group(THREAD).unwrap().unwrap();
        fs::write(group.join("cgroup.events"), "populated 1\n").unwrap();
        fs::write(group.join("cgroup.kill"), "").unwrap();
        let db = rusqlite::Connection::open(dir.join("lever.sqlite")).unwrap();
        db.execute(
            "UPDATE meta SET value=json_patch(json_remove(value,'$.absent','$.vacant'),?1)
             WHERE key='process_group:thread'",
            [marker.to_string()],
        )
        .unwrap();
        for _ in 0..2 {
            recover(&mut service, dir.join("groups"), &mut log);
            check_unknown(&mut service, &mut log);
            assert!(service.prepare_work_group(THREAD).is_err());
            assert!(fs::read(group.join("cgroup.kill")).unwrap().is_empty());
        }
        fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn machine_activity_keeps_a_retired_worker_when_a_child_exits_during_an_unreadable_scan() {
    if !sys::in_reaper_test() {
        return;
    }
    let (mut service, dir, mut log) = fixture();
    let group = service.prepare_work_group(THREAD).unwrap().unwrap();
    fs::write(group.join("cgroup.kill"), "").unwrap();
    let mut worker = sys::spawn_harness("cat", &[], &[], &[]).unwrap();
    let procs = group.join("cgroup.procs");
    fs::write(&procs, worker.id().to_string()).unwrap();
    let session = service.prepare_work_group(THREAD).unwrap().unwrap();
    assert_eq!(session.parent(), Some(group.as_path()));
    service
        .cgroups
        .note_spawn_placement_failed(THREAD, &std::io::Error::other("unavailable"), &mut log);
    let mut leader = sys::spawn_harness("cat", &[], &[], &[]).unwrap();
    service
        .cgroups
        .record_fallback_process(THREAD, leader.id(), sys::start_time(leader.id()).unwrap());
    let (mut harness, _) = StubHarness::new(None);
    harness.pid = Some(leader.id());
    harness.session = Some("session".into());
    service.harnesses.slots.insert(
        HarnessKey::Thread(THREAD.into()),
        managed("inst", harness, false, false),
    );
    let seen = preview(&mut service, &mut log);
    assert_eq!(seen["targets"][0]["background_processes"], 1, "{seen}");
    fs::remove_file(&procs).unwrap();
    service.retired_child_exited(THREAD);
    check_unknown(&mut service, &mut log);
    fs::write(&procs, worker.id().to_string()).unwrap();
    assert!(
        !service
            .cgroups
            .session_child_pids(THREAD, leader.id(), &[])
            .contains(&worker.id())
    );
    assert_eq!(preview(&mut service, &mut log), seen);
    assert!(service.stop_process_group(THREAD));
    drop(worker.stdin.take());
    drop(leader.stdin.take());
    worker.wait().unwrap();
    leader.wait().unwrap();
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn machine_activity_can_stop_a_parent_without_stopping_an_unverified_child() {
    use crate::service::turns::{TurnDispatch, WorkingTurn};
    for (archived, populated) in [(false, 0), (false, 1), (true, 0), (true, 1)] {
        let (mut service, dir, mut log) = fixture();
        service
            .store
            .create_discovered_thread("child", "Notes", "/tmp", "inst", "Stub", "notes", "ask-first", 1, 1)
            .unwrap();
        let db = rusqlite::Connection::open(dir.join("lever.sqlite")).unwrap();
        db.execute_batch(
            "INSERT INTO thread_sides(child,parent,parent_turn,instance,cwd,independent)
            VALUES('child','thread',1,'inst','/tmp',0)",
        )
        .unwrap();
        db.execute("UPDATE threads SET archived=?1 WHERE id='child'", [archived])
            .unwrap();
        let group = service.prepare_work_group("child").unwrap().unwrap();
        fs::write(group.join("cgroup.kill"), "").unwrap();
        recover(&mut service, dir.join("groups"), &mut log);
        assert_eq!(preview(&mut service, &mut log)["reason"], UNKNOWN);
        service.store.begin_harness_turn(THREAD, "Notes", 2).unwrap();
        let meta = service.store.thread_meta(THREAD).unwrap().unwrap();
        service.turns.begin_working_turn(
            THREAD.into(),
            WorkingTurn::harness(1, meta, TurnDispatch::WaitingForInit),
        );
        let seen = preview(&mut service, &mut log);
        assert_eq!(seen["view"], "preview", "{seen}");
        assert_eq!(seen["targets"].as_array().unwrap().len(), 1);
        let target: crowbar_protocol::lever::StopTarget = serde_json::from_value(seen["targets"][0].clone()).unwrap();
        assert_eq!(target.thread, THREAD);
        assert_eq!(target.effects(), "Turn 1");
        fs::write(group.join("cgroup.events"), format!("populated {populated}\n")).unwrap();
        assert_eq!(confirm(&mut service, &mut log, &seen)["view"], "unavailable");
        assert!(!service.recorded().stop_stands(THREAD));
        fs::remove_file(group.join("cgroup.events")).unwrap();
        let stopped = if populated == 0 {
            assert_eq!(confirm(&mut service, &mut log, &seen)["view"], "unavailable");
            let current = preview(&mut service, &mut log);
            confirm(&mut service, &mut log, &current)
        } else {
            confirm(&mut service, &mut log, &seen)
        };
        assert_eq!(stopped["view"], "stopped", "{stopped}");
        assert!(service.recorded().stop_stands(THREAD));
        assert!(!service.recorded().stop_stands("child"));
        assert_eq!(service.processes_using_copy("child"), populated != 0);
        assert!(fs::read(group.join("cgroup.kill")).unwrap().is_empty());
        fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn machine_activity_stop_reaches_only_a_verified_session_when_earlier_work_is_uncertain() {
    if !sys::in_reaper_test() {
        return;
    }
    for (all, scheduling) in [(false, false), (true, false), (false, true)] {
        let (mut service, dir, mut log) = fixture();
        let group = service.prepare_work_group(THREAD).unwrap().unwrap();
        let mut earlier = sys::spawn_harness("cat", &[], &[], &[]).unwrap();
        fs::write(group.join("cgroup.procs"), earlier.id().to_string()).unwrap();
        fs::write(group.join("cgroup.kill"), "").unwrap();
        fs::write(group.join("cgroup.events"), "populated 1\n").unwrap();
        let session = service.prepare_work_group(THREAD).unwrap().unwrap();
        let mut leader = sys::spawn_harness("cat", &[], &[], &[]).unwrap();
        let (mut harness, _) = StubHarness::new(None);
        harness.pid = Some(leader.id());
        harness.session = Some("session".into());
        harness.scheduling = scheduling;
        service.harnesses.slots.insert(
            HarnessKey::Thread(THREAD.into()),
            managed("inst", harness, false, false),
        );
        service.begin_process_tracking(THREAD, 1);
        let mut child = sys::spawn_harness("cat", &[], &[], &[]).unwrap();
        fs::write(
            session.join("cgroup.procs"),
            format!("{}\n{}\n", leader.id(), child.id()),
        )
        .unwrap();
        fs::write(session.join("cgroup.kill"), "").unwrap();
        fs::write(session.join("cgroup.events"), "populated 1\n").unwrap();
        let seen = preview(&mut service, &mut log);
        assert_eq!(seen["view"], "preview", "{seen}");
        fs::remove_file(group.join("cgroup.procs")).unwrap();
        assert_eq!(confirm(&mut service, &mut log, &seen)["view"], "unavailable");
        assert!(fs::read(session.join("cgroup.kill")).unwrap().is_empty());
        assert!(service.session_processes_to_stop(THREAD));
        let stop = if all {
            json!({"op":"stop-all"})
        } else {
            json!({"op":"stop","thread":THREAD})
        };
        let reply = service.handle_request(1, true, false, &stop, &mut log).reply.unwrap();
        let parent_signal = fs::read(group.join("cgroup.kill")).unwrap();
        let current_signal = fs::read(session.join("cgroup.kill")).unwrap();
        drop(earlier.stdin.take());
        drop(leader.stdin.take());
        assert!(earlier.wait().unwrap().success());
        leader.wait().unwrap();
        if all {
            assert_eq!(reply["stopped"], json!([THREAD]));
        } else {
            assert_eq!(reply["reply"], "ok", "{reply}");
        }
        assert!(parent_signal.is_empty());
        assert_eq!(current_signal, b"1\n", "{stop}, scheduling={scheduling}");
        assert!(service.thread_harness(THREAD).is_none());
        fs::write(group.join("cgroup.procs"), "").unwrap();
        fs::write(session.join("cgroup.procs"), child.id().to_string()).unwrap();
        let seen = preview(&mut service, &mut log);
        assert_eq!(seen["targets"][0]["background_processes"], 1, "{seen}");
        assert!(service.processes_using_copy(THREAD));
        assert!(service.stop_process_group(THREAD));
        assert_eq!(service.helper_group(THREAD).unwrap().as_ref(), Some(&group));
        drop(child.stdin.take());
        child.wait().unwrap();
        fs::write(session.join("cgroup.events"), "populated 0\n").unwrap();
        fs::write(group.join("cgroup.events"), "populated 0\n").unwrap();
        service.retired_child_exited(THREAD);
        assert!(!service.cgroups.retired(THREAD));
        check_finished(&mut service, &mut log);
        fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn machine_activity_end_wait_spares_unverified_work_after_session_placement_fails() {
    if !sys::in_reaper_test() {
        return;
    }
    let (mut service, dir, mut log) = fixture();
    let group = service.prepare_work_group(THREAD).unwrap().unwrap();
    fs::write(group.join("cgroup.kill"), "").unwrap();
    fs::write(group.join("cgroup.events"), "populated 1\n").unwrap();
    let session = service.prepare_work_group(THREAD).unwrap().unwrap();
    assert_eq!(session.parent(), Some(group.as_path()));
    service
        .cgroups
        .note_spawn_placement_failed(THREAD, &std::io::Error::other("unavailable"), &mut log);
    fs::remove_file(group.join("cgroup.events")).unwrap();
    let mut leader = sys::spawn_harness("cat", &[], &[], &[]).unwrap();
    service
        .cgroups
        .record_fallback_process(THREAD, leader.id(), sys::start_time(leader.id()).unwrap());
    let (mut harness, _) = StubHarness::new(None);
    harness.pid = Some(leader.id());
    harness.scheduled = Some(Arc::new(
        serde_json::from_value(json!({
            "wait":"w-scheduled","thread":THREAD,"on":"session","what":"Check the index"
        }))
        .unwrap(),
    ));
    service.harnesses.slots.insert(
        HarnessKey::Thread(THREAD.into()),
        managed("inst", harness, false, false),
    );
    assert!(matches!(
        service.retirement(THREAD),
        crate::cgroup::EarlierWork::Unverified
    ));
    let ended = service
        .handle_request(1, true, false, &json!({"op":"end-wait","wait":"w-scheduled"}), &mut log)
        .reply
        .unwrap();
    drop(leader.stdin.take());
    leader.wait().unwrap();
    assert_eq!(ended["code"], "working", "{ended}");
    assert!(fs::read(group.join("cgroup.kill")).unwrap().is_empty());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn machine_activity_rejects_a_dangling_link_in_place_of_a_retired_group() {
    let (mut service, dir, mut log) = fixture();
    let group = service.prepare_work_group(THREAD).unwrap().unwrap();
    fs::write(group.join("cgroup.events"), "populated 1\n").unwrap();
    service.cgroups.retire(THREAD, None);
    fs::rename(&group, dir.join("prior")).unwrap();
    std::os::unix::fs::symlink(dir.join("missing-target"), &group).unwrap();
    service.cgroups.prune_fallback_groups(THREAD, &[]);
    check_unknown(&mut service, &mut log);
    assert!(service.cgroups.retired(THREAD));
    assert!(service.prepare_work_group(THREAD).is_err());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn machine_activity_does_not_exclude_a_replacement_session_as_current_work() {
    let (mut service, dir, mut log) = fixture();
    let group = service.prepare_work_group(THREAD).unwrap().unwrap();
    fs::write(group.join("cgroup.procs"), "").unwrap();
    fs::write(group.join("cgroup.events"), "populated 1\n").unwrap();
    let session = service.prepare_work_group(THREAD).unwrap().unwrap();
    assert_eq!(session.parent(), Some(group.as_path()));
    replace(&dir, &session, true);
    check_unknown(&mut service, &mut log);
    assert!(service.helper_group(THREAD).is_err());
    assert!(service.processes_block_end_wait(THREAD));
    assert!(fs::read(session.join("cgroup.kill")).unwrap().is_empty());
    fs::remove_dir_all(dir).unwrap();
}

fn project_leaf(service: &mut Service) -> PathBuf {
    let group = service
        .cgroups
        .prepare_work(THREAD, Some("book"), None)
        .unwrap()
        .unwrap();
    service.record_group(THREAD).unwrap();
    fs::write(group.join("cgroup.events"), "populated 1\n").unwrap();
    fs::write(group.join("cgroup.kill"), "").unwrap();
    group
}

#[test]
fn machine_activity_a_replacement_project_cannot_prove_the_original_leaf_is_gone() {
    let (mut service, dir, mut log) = fixture();
    let group = project_leaf(&mut service);
    let project = group.parent().unwrap();
    fs::rename(project, dir.join("prior")).unwrap();
    fs::create_dir(project).unwrap();
    for _ in 0..2 {
        recover(&mut service, dir.join("groups"), &mut log);
        check_unknown(&mut service, &mut log);
        assert!(service.prepare_work_group(THREAD).is_err());
    }
    assert!(fs::read(dir.join("prior/thread/cgroup.kill")).unwrap().is_empty());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn machine_activity_a_live_vacancy_retires_an_unreadable_identity_before_copy_release() {
    if rustix::process::geteuid().is_root() {
        return;
    }
    for failure in [None, Some("INSERT"), Some("UPDATE")] {
        let (mut service, dir, mut log) = fixture();
        let group = project_leaf(&mut service);
        let project = group.parent().unwrap();
        fs::set_permissions(project, fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(
            fs::symlink_metadata(&group).unwrap_err().kind(),
            std::io::ErrorKind::PermissionDenied
        );
        recover(&mut service, dir.join("groups"), &mut log);
        fs::set_permissions(project, fs::Permissions::from_mode(0o700)).unwrap();
        check_unknown(&mut service, &mut log);
        fs::rename(&group, dir.join("prior")).unwrap();
        let db = rusqlite::Connection::open(dir.join("lever.sqlite")).unwrap();
        if let Some(operation) = failure {
            db.execute_batch(&format!(
                "CREATE TRIGGER refuse_vacancy BEFORE {operation} ON meta
                WHEN NEW.key='process_group:thread' BEGIN SELECT RAISE(IGNORE); END;"
            ))
            .unwrap();
        }
        service.release_drained_copies();
        assert_eq!(service.processes_using_copy(THREAD), failure.is_some());
        db.execute_batch("DROP TRIGGER IF EXISTS refuse_vacancy").unwrap();
        fs::rename(dir.join("prior"), &group).unwrap();
        recover(&mut service, dir.join("groups"), &mut log);
        if failure.is_some() {
            check_unknown(&mut service, &mut log);
        } else {
            check_finished(&mut service, &mut log);
        }
        assert!(service.cgroups.thread_dir(THREAD).is_none());
        assert!(service.prepare_work_group(THREAD).is_err());
        assert!(fs::read(group.join("cgroup.kill")).unwrap().is_empty());
        fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn machine_activity_a_failed_vacancy_write_keeps_the_copy_and_previous_scope() {
    for failure in ["IGNORE", "ABORT,'full'"] {
        let (mut service, dir, mut log) = fixture();
        let group = service.prepare_work_group(THREAD).unwrap().unwrap();
        replace(&dir, &group, true);
        recover(&mut service, dir.join("groups"), &mut log);
        fs::rename(&group, dir.join("other")).unwrap();
        let db = rusqlite::Connection::open(dir.join("lever.sqlite")).unwrap();
        db.execute_batch(&format!(
            "CREATE TRIGGER refuse_vacancy BEFORE INSERT ON meta
            WHEN NEW.key='process_group:thread' BEGIN SELECT RAISE({failure}); END;"
        ))
        .unwrap();
        service.release_drained_copies();
        check_unknown(&mut service, &mut log);
        assert!(service.prepare_work_group(THREAD).is_err());
        db.execute_batch("DROP TRIGGER refuse_vacancy").unwrap();
        check_finished(&mut service, &mut log);
        recover(&mut service, dir.join("missing"), &mut log);
        check_finished(&mut service, &mut log);
        fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn machine_activity_a_missing_leaf_can_be_reclaimed_after_the_new_placement_write_fails() {
    for vacancy in [false, true] {
        let (mut service, dir, mut log) = fixture();
        let group = service.prepare_work_group(THREAD).unwrap().unwrap();
        fs::rename(&group, dir.join("prior")).unwrap();
        let db = rusqlite::Connection::open(dir.join("lever.sqlite")).unwrap();
        db.execute_batch(&format!(
            "CREATE TRIGGER refuse_placement BEFORE INSERT ON meta
            WHEN NEW.key='process_group:thread' AND json_extract(NEW.value,'$.vacant')={}
            BEGIN SELECT RAISE(ABORT,'full'); END;",
            u8::from(vacancy)
        ))
        .unwrap();
        assert!(service.prepare_work_group(THREAD).is_err());
        assert_eq!(group.exists(), !vacancy);
        db.execute_batch("DROP TRIGGER refuse_placement").unwrap();
        if !vacancy {
            fs::write(group.join("cgroup.events"), "populated 0\n").unwrap();
        }
        recover(&mut service, dir.join("groups"), &mut log);
        check_finished(&mut service, &mut log);
        assert_eq!(service.prepare_work_group(THREAD).unwrap(), Some(group));
        fs::remove_dir_all(dir).unwrap();
    }
}

fn attached_group(service: &mut Service, dir: &Path) -> PathBuf {
    let db = rusqlite::Connection::open(dir.join("lever.sqlite")).unwrap();
    db.execute_batch(
        "INSERT INTO projects(id,name) VALUES('book','Book');
         UPDATE threads SET project_id='book', project_state='chosen' WHERE id='thread';",
    )
    .unwrap();
    service.prepare_work_group(THREAD).unwrap().unwrap()
}

fn sibling_after_failed_release() -> (Service, PathBuf, PathBuf, rusqlite::Connection) {
    let (mut service, dir, mut log) = fixture();
    let group = attached_group(&mut service, &dir);
    for path in [group.as_path(), group.parent().unwrap()] {
        fs::write(path.join("cgroup.events"), "populated 1\n").unwrap();
    }
    let db = rusqlite::Connection::open(dir.join("lever.sqlite")).unwrap();
    db.execute_batch(
        "UPDATE meta SET value=json_set(value,'$.copy','draft') WHERE key='process_group:thread';
         CREATE TRIGGER refuse_save BEFORE INSERT ON meta
         WHEN NEW.key='process_group:thread' BEGIN SELECT RAISE(ABORT,'full'); END;",
    )
    .unwrap();
    fail_recovery(&mut service, &dir, &mut log);
    assert!(service.cgroups.action_uses_copy("book", "draft"));
    (service, dir, group, db)
}

#[test]
fn copy_review_a_new_session_records_a_verified_siblings_pending_release() {
    let (mut service, dir, group, db) = sibling_after_failed_release();
    assert!(service.prepare_work_group(THREAD).is_err());
    assert!(service.cgroups.action_uses_copy("book", "draft"));
    db.execute_batch("DROP TRIGGER refuse_save").unwrap();
    let session = service.prepare_work_group(THREAD).unwrap().unwrap();
    assert_eq!(session.parent(), Some(group.as_path()));
    service.release_drained_copies();
    let saved = serde_json::to_value(&service.store.saved_groups().unwrap()[THREAD]).unwrap();
    assert!(saved["copy"].is_null());
    assert!(!service.cgroups.action_uses_copy("book", "draft"));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn copy_review_failed_placement_preserves_the_verified_sibling_after_release() {
    let (mut service, dir, group, db) = sibling_after_failed_release();
    assert!(service.prepare_work_group(THREAD).is_err());
    db.execute_batch("DROP TRIGGER refuse_save").unwrap();
    service.release_drained_copies();
    let saved = serde_json::to_value(&service.store.saved_groups().unwrap()[THREAD]).unwrap();
    assert_eq!(saved["absent"], false, "{saved}");
    assert!(saved["copy"].is_null());
    let mut log = Log::open(dir.join("lever.log")).unwrap();
    recover(&mut service, dir.join("groups"), &mut log);
    assert_eq!(service.cgroups.thread_dir(THREAD).as_ref(), Some(&group));
    let session = service.prepare_work_group(THREAD).unwrap().unwrap();
    assert_eq!(session.parent(), Some(group.as_path()));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn copy_review_a_new_nested_action_records_a_verified_siblings_pending_release() {
    let (mut service, dir, group, db) = sibling_after_failed_release();
    db.execute_batch("DROP TRIGGER refuse_save").unwrap();
    let action = service
        .cgroups
        .action_dir("book", Some(THREAD), "a-next", Some("next"), None)
        .unwrap();
    service.record_group(THREAD).unwrap();
    service.release_drained_copies();
    let saved = serde_json::to_value(&service.store.saved_groups().unwrap()[THREAD]).unwrap();
    assert_eq!(saved["copy"], "next");
    assert_eq!(service.cgroups.thread_dir(THREAD).as_ref(), Some(&group));
    assert!(service.cgroups.action_uses_copy("book", "next"));
    assert!(!service.cgroups.action_uses_copy("book", "draft"));
    drop(action);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn machine_activity_failed_admission_keeps_a_replacement_out_of_the_thread_scope() {
    let (mut service, dir, mut log) = fixture();
    let group = attached_group(&mut service, &dir);
    replace(&dir, &group, true);
    recover(&mut service, dir.join("groups"), &mut log);
    check_unknown(&mut service, &mut log);
    let foreign = group.with_file_name("other");
    fs::create_dir(&foreign).unwrap();
    fs::write(foreign.join("cgroup.events"), "populated 1\n").unwrap();
    fs::remove_dir_all(&group).unwrap();
    assert!(service.prepare_work_group(THREAD).is_err());
    fs::create_dir(&group).unwrap();
    fs::write(group.join("cgroup.events"), "populated 1\n").unwrap();
    assert!(service.cgroups.thread_dir(THREAD).is_none());
    assert!(service.prepare_work_group(THREAD).is_err());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn machine_activity_a_vacant_thread_can_restart_once_the_replacement_leaf_disappears() {
    let (mut service, dir, mut log) = fixture();
    let group = attached_group(&mut service, &dir);
    let project = group.parent().unwrap();
    fs::remove_dir(&group).unwrap();
    recover(&mut service, dir.join("groups"), &mut log);
    check_finished(&mut service, &mut log);
    fs::rename(project, dir.join("prior-project")).unwrap();
    fs::create_dir_all(&group).unwrap();
    fs::write(project.join("cgroup.procs"), "").unwrap();
    fs::write(group.join("cgroup.events"), "populated 1\n").unwrap();
    recover(&mut service, dir.join("groups"), &mut log);
    check_finished(&mut service, &mut log);
    assert!(service.prepare_work_group(THREAD).is_err());
    fs::remove_dir_all(&group).unwrap();
    assert_eq!(service.prepare_work_group(THREAD).unwrap(), Some(group));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn copy_review_a_nested_reservation_waits_for_the_owners_vacancy_write() {
    if rustix::process::geteuid().is_root() {
        return;
    }
    let (mut service, dir, mut log) = fixture();
    let group = project_leaf(&mut service);
    let project = group.parent().unwrap();
    let db = rusqlite::Connection::open(dir.join("lever.sqlite")).unwrap();
    db.execute_batch("UPDATE meta SET value=json_set(value,'$.copy','draft') WHERE key='process_group:thread'")
        .unwrap();
    fs::set_permissions(project, fs::Permissions::from_mode(0o600)).unwrap();
    recover(&mut service, dir.join("groups"), &mut log);
    fs::set_permissions(project, fs::Permissions::from_mode(0o700)).unwrap();
    fs::rename(&group, dir.join("prior")).unwrap();
    db.execute_batch(
        "CREATE TRIGGER refuse_vacancy BEFORE INSERT ON meta
        WHEN NEW.key='process_group:thread' BEGIN SELECT RAISE(IGNORE); END;",
    )
    .unwrap();
    for _ in 0..2 {
        service.release_drained_copies();
        assert!(service.cgroups.action_uses_copy("book", "draft"));
        let saved = service.store.saved_groups().unwrap();
        assert_eq!(serde_json::to_value(&saved[THREAD]).unwrap()["copy"], "draft");
    }
    db.execute_batch("DROP TRIGGER refuse_vacancy").unwrap();
    service.release_drained_copies();
    assert!(!service.cgroups.action_uses_copy("book", "draft"));
    let saved = service.store.saved_groups().unwrap();
    assert!(serde_json::to_value(&saved[THREAD]).unwrap()["copy"].is_null());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn machine_activity_a_failed_first_placement_can_retry_after_idle_removal() {
    let (mut service, dir, _log) = fixture();
    let db = rusqlite::Connection::open(dir.join("lever.sqlite")).unwrap();
    db.execute_batch(
        "CREATE TRIGGER refuse_placement BEFORE INSERT ON meta
        WHEN NEW.key='process_group:thread' BEGIN SELECT RAISE(IGNORE); END;",
    )
    .unwrap();
    assert!(service.prepare_work_group(THREAD).is_err());
    let group = service.cgroups.thread_dir(THREAD).unwrap();
    fs::remove_dir(&group).unwrap();
    db.execute_batch("DROP TRIGGER refuse_placement").unwrap();
    assert_eq!(service.prepare_work_group(THREAD).unwrap(), Some(group));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn machine_activity_a_replacement_project_keeps_the_original_action_copy_reserved() {
    for leaf in [None, Some(0), Some(1)] {
        let (mut service, dir, mut log) = fixture();
        let group = project_leaf(&mut service);
        let project = group.parent().unwrap();
        let db = rusqlite::Connection::open(dir.join("lever.sqlite")).unwrap();
        db.execute_batch("UPDATE meta SET value=json_set(value,'$.copy','draft') WHERE key='process_group:thread'")
            .unwrap();
        fs::rename(project, dir.join("prior")).unwrap();
        fs::create_dir(project).unwrap();
        if let Some(populated) = leaf {
            fs::create_dir(&group).unwrap();
            fs::write(group.join("cgroup.events"), format!("populated {populated}\n")).unwrap();
        }
        recover(&mut service, dir.join("groups"), &mut log);
        check_unknown(&mut service, &mut log);
        let reserved = service.cgroups.action_uses_copy("book", "draft");
        service.release_drained_copies();
        let saved = serde_json::to_value(&service.store.saved_groups().unwrap()[THREAD]).unwrap();
        check_unknown(&mut service, &mut log);
        assert!(reserved, "{leaf:?}");
        assert_eq!(saved["copy"], "draft", "{leaf:?}");
        assert!(service.cgroups.action_uses_copy("book", "draft"));
        fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn machine_activity_saves_vacancy_when_a_recovered_leaf_becomes_readable() {
    for fail in [false, true] {
        let (mut service, dir, mut log) = fixture();
        let group = service.prepare_work_group(THREAD).unwrap().unwrap();
        recover(&mut service, dir.join("groups"), &mut log);
        check_unknown(&mut service, &mut log);
        fs::write(group.join("cgroup.events"), "populated 0\n").unwrap();
        if fail {
            let db = rusqlite::Connection::open(dir.join("lever.sqlite")).unwrap();
            db.execute_batch(
                "CREATE TRIGGER refuse_vacancy BEFORE INSERT ON meta
                WHEN NEW.key='process_group:thread' BEGIN SELECT RAISE(ABORT,'full'); END;",
            )
            .unwrap();
            service.release_drained_copies();
            check_unknown(&mut service, &mut log);
            db.execute_batch("DROP TRIGGER refuse_vacancy").unwrap();
        }
        check_finished(&mut service, &mut log);
        let saved = service.store.saved_groups().unwrap();
        assert_eq!(serde_json::to_value(&saved[THREAD]).unwrap()["vacant"], true);
        recover(&mut service, dir.join("missing"), &mut log);
        check_finished(&mut service, &mut log);
        fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn machine_activity_a_leaf_empty_at_recovery_stays_finished_without_access() {
    for copied in [true, false] {
        let (mut service, dir, mut log) = fixture();
        let group = service.prepare_work_group(THREAD).unwrap().unwrap();
        if copied {
            let db = rusqlite::Connection::open(dir.join("lever.sqlite")).unwrap();
            db.execute(
                "UPDATE meta SET value=json_set(value,'$.copy','draft') WHERE key='process_group:thread'",
                [],
            )
            .unwrap();
        }
        fs::write(group.join("cgroup.events"), "populated 0\n").unwrap();
        recover(&mut service, dir.join("groups"), &mut log);
        check_finished(&mut service, &mut log);
        recover(&mut service, dir.join("missing"), &mut log);
        check_finished(&mut service, &mut log);
        fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn machine_activity_keeps_a_repopulated_group_unresolved_after_saving_its_vacancy() {
    let (mut service, dir, mut log, group) = drained_project_leaf();
    fs::write(group.join("cgroup.events"), "populated 1\n").unwrap();
    for _ in 0..2 {
        check_unknown(&mut service, &mut log);
        assert!(service.cgroups.prepare_work(THREAD, Some("book"), None).is_err());
        assert!(fs::read(group.join("cgroup.kill")).unwrap().is_empty());
        recover(&mut service, dir.join("groups"), &mut log);
    }
    fs::write(group.join("cgroup.events"), "populated 0\n").unwrap();
    check_finished(&mut service, &mut log);
    assert_eq!(
        service.cgroups.prepare_work(THREAD, Some("book"), None).unwrap(),
        Some(group)
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn machine_activity_cleanup_removes_only_the_original_vacant_group() {
    for replaced in [false, true] {
        let (service, dir, _log, group) = drained_project_leaf();
        if replaced {
            fs::rename(&group, dir.join("original")).unwrap();
            fs::create_dir(&group).unwrap();
        } else {
            fs::remove_file(group.join("cgroup.events")).unwrap();
            fs::remove_file(group.join("cgroup.kill")).unwrap();
            fs::create_dir(group.join("session-0123456789abcdef01234567")).unwrap();
        }
        service.cgroups.remove_if_empty(THREAD);
        assert_eq!(group.exists(), replaced);
        fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn machine_activity_a_replacement_after_a_group_drained_cannot_revive_it() {
    for (restart, refuse) in [(false, false), (true, false), (false, true), (true, true)] {
        let (mut service, dir, mut log, group) = drained_project_leaf();
        replace(&dir, &group, true);
        let db = rusqlite::Connection::open(dir.join("lever.sqlite")).unwrap();
        if refuse {
            refuse_group_writes(&db);
        }
        check_finished(&mut service, &mut log);
        db.execute_batch("DROP TRIGGER IF EXISTS refuse_save").unwrap();
        if restart {
            check_finished(&mut service, &mut log);
            recover(&mut service, dir.join("groups"), &mut log);
            check_finished(&mut service, &mut log);
        }
        assert!(service.prepare_work_group(THREAD).is_err());
        assert!(fs::read(group.join("cgroup.kill")).unwrap().is_empty());
        fs::remove_dir_all(&group).unwrap();
        fs::rename(dir.join("prior"), &group).unwrap();
        check_finished(&mut service, &mut log);
        assert!(service.prepare_work_group(THREAD).is_err());
        assert!(fs::read(group.join("cgroup.kill")).unwrap().is_empty());
        fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn machine_activity_a_drained_group_cannot_return_after_confirmed_absence() {
    let (mut service, dir, mut log, group) = drained_project_leaf();
    fs::rename(&group, dir.join("old")).unwrap();
    check_finished(&mut service, &mut log);
    fs::rename(dir.join("old"), &group).unwrap();
    fs::write(group.join("cgroup.events"), "populated 1\n").unwrap();
    check_finished(&mut service, &mut log);
    recover(&mut service, dir.join("groups"), &mut log);
    check_finished(&mut service, &mut log);
    assert!(service.prepare_work_group(THREAD).is_err());
    assert!(fs::read(group.join("cgroup.kill")).unwrap().is_empty());
    fs::remove_dir_all(dir).unwrap();
}

fn drained_project_leaf() -> (Service, PathBuf, Log, PathBuf) {
    let (mut service, dir, mut log) = fixture();
    let group = project_leaf(&mut service);
    fs::write(group.join("cgroup.events"), "populated 0\n").unwrap();
    recover(&mut service, dir.join("groups"), &mut log);
    check_finished(&mut service, &mut log);
    (service, dir, log, group)
}

fn refuse_group_writes(db: &rusqlite::Connection) {
    db.execute_batch(
        "CREATE TRIGGER refuse_save BEFORE INSERT ON meta
         WHEN NEW.key='process_group:thread' BEGIN SELECT RAISE(ABORT,'full'); END;",
    )
    .unwrap();
}

#[test]
fn machine_activity_a_repopulated_group_stays_unresolved_through_lost_access() {
    for refuse in [false, true] {
        let (mut service, dir, mut log, group) = drained_project_leaf();
        let db = rusqlite::Connection::open(dir.join("lever.sqlite")).unwrap();
        if refuse {
            refuse_group_writes(&db);
        }
        fs::write(group.join("cgroup.events"), "populated 1\n").unwrap();
        check_unknown(&mut service, &mut log);
        fs::write(group.join("cgroup.events"), "unavailable\n").unwrap();
        db.execute_batch("DROP TRIGGER IF EXISTS refuse_save").unwrap();
        check_unknown(&mut service, &mut log);
        let saved: bool = db
            .query_row(
                "SELECT json_extract(value,'$.absent') AND NOT json_extract(value,'$.vacant')
                 AND json_extract(value,'$.recovering') IS NULL FROM meta WHERE key='process_group:thread'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(saved);
        recover(&mut service, dir.join("missing"), &mut log);
        check_unknown(&mut service, &mut log);
        fs::write(group.join("cgroup.events"), "populated 0\n").unwrap();
        recover(&mut service, dir.join("groups"), &mut log);
        check_finished(&mut service, &mut log);
        fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn machine_activity_interrupted_recovery_cannot_hide_a_repopulated_group() {
    let (mut service, dir, mut log, group) = drained_project_leaf();
    fs::write(group.join("cgroup.events"), "populated 1\n").unwrap();
    let db = rusqlite::Connection::open(dir.join("lever.sqlite")).unwrap();
    db.execute(
        "UPDATE meta SET value=json_set(value,'$.recovering',1) WHERE key='process_group:thread'",
        [],
    )
    .unwrap();
    recover(&mut service, dir.join("groups"), &mut log);
    check_unknown(&mut service, &mut log);
    assert!(fs::read(group.join("cgroup.kill")).unwrap().is_empty());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn machine_activity_moving_after_vacancy_cleans_only_the_original_session() {
    for replaced in [false, true] {
        let (mut service, dir, _log, group) = drained_project_leaf();
        if replaced {
            replace(&dir, &group, false);
        }
        let session = group.join("session-0123456789abcdef01234567");
        fs::create_dir(&session).unwrap();
        let next = service.cgroups.prepare_work(THREAD, None, None).unwrap().unwrap();
        assert_ne!(next, group);
        assert_eq!(session.exists(), replaced);
        fs::remove_dir_all(dir).unwrap();
    }
}

fn fail_recovery(service: &mut Service, dir: &Path, log: &mut Log) {
    assert!(try_recovery(service, dir, log).is_err());
}

#[test]
fn machine_activity_a_saved_drain_survives_a_failed_replacement_write() {
    for batch in [false, true] {
        let (mut service, dir, mut log, group) = drained_project_leaf();
        fs::rename(&group, dir.join("original")).unwrap();
        fs::create_dir(&group).unwrap();
        fs::write(group.join("cgroup.events"), "populated 0\n").unwrap();
        let db = rusqlite::Connection::open(dir.join("lever.sqlite")).unwrap();
        refuse_group_writes(&db);
        if batch {
            fail_recovery(&mut service, &dir, &mut log);
        } else {
            check_finished(&mut service, &mut log);
        }
        db.execute_batch("DROP TRIGGER refuse_save").unwrap();
        if !batch {
            recover(&mut service, dir.join("groups"), &mut log);
        }
        check_finished(&mut service, &mut log);
        service.prepare_work_group(THREAD).unwrap();
        fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn machine_activity_lost_access_after_a_failed_drain_check_cannot_hide_a_late_worker() {
    for batch in [false, true] {
        let (mut service, dir, mut log, group) = drained_project_leaf();
        let db = rusqlite::Connection::open(dir.join("lever.sqlite")).unwrap();
        refuse_group_writes(&db);
        fs::write(group.join("cgroup.events"), "populated 1\n").unwrap();
        if batch {
            fail_recovery(&mut service, &dir, &mut log);
        } else {
            check_unknown(&mut service, &mut log);
        }
        db.execute_batch("DROP TRIGGER refuse_save").unwrap();
        fs::write(group.join("cgroup.events"), "unavailable\n").unwrap();
        for _ in 0..2 {
            recover(&mut service, dir.join("groups"), &mut log);
            check_unknown(&mut service, &mut log);
        }
        assert!(fs::read(group.join("cgroup.kill")).unwrap().is_empty());
        fs::write(group.join("cgroup.events"), "populated 0\n").unwrap();
        check_finished(&mut service, &mut log);
        fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn machine_activity_a_failed_recovery_remembers_a_replacement_until_it_can_save() {
    for batch in [true, false] {
        for populated in [false, true] {
            let (mut service, dir, mut log, group) = drained_project_leaf();
            let db = rusqlite::Connection::open(dir.join("lever.sqlite")).unwrap();
            if !batch {
                refuse_group_writes(&db);
                fail_recovery(&mut service, &dir, &mut log);
                db.execute_batch("DROP TRIGGER refuse_save").unwrap();
                fs::write(group.join("cgroup.events"), "unavailable\n").unwrap();
                recover(&mut service, dir.join("groups"), &mut log);
                check_unknown(&mut service, &mut log);
            }
            refuse_group_writes(&db);
            replace(&dir, &group, populated);
            if batch {
                fail_recovery(&mut service, &dir, &mut log);
            } else {
                service.release_drained_copies();
            }
            fs::remove_dir_all(&group).unwrap();
            fs::rename(dir.join("prior"), &group).unwrap();
            db.execute_batch("DROP TRIGGER refuse_save").unwrap();
            check_finished(&mut service, &mut log);
            recover(&mut service, dir.join("groups"), &mut log);
            check_finished(&mut service, &mut log);
            assert!(service.prepare_work_group(THREAD).is_err());
            assert!(fs::read(group.join("cgroup.kill")).unwrap().is_empty());
            fs::remove_dir_all(dir).unwrap();
        }
    }
}

#[test]
fn machine_activity_a_healthy_retry_confirms_an_unchanged_drain() {
    let (mut service, dir, mut log, _) = drained_project_leaf();
    let db = rusqlite::Connection::open(dir.join("lever.sqlite")).unwrap();
    refuse_group_writes(&db);
    fail_recovery(&mut service, &dir, &mut log);
    db.execute_batch("DROP TRIGGER refuse_save").unwrap();
    check_finished(&mut service, &mut log);
    service.release_drained_copies();
    recover(&mut service, dir.join("missing"), &mut log);
    check_finished(&mut service, &mut log);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn machine_activity_a_refused_start_after_cleanup_can_retry_after_restart() {
    let (mut service, dir, mut log) = fixture();
    let group = attached_group(&mut service, &dir);
    fs::write(group.join("cgroup.events"), "populated 0\n").unwrap();
    recover(&mut service, dir.join("groups"), &mut log);
    check_finished(&mut service, &mut log);
    fs::rename(&group, dir.join("removed")).unwrap();
    let db = rusqlite::Connection::open(dir.join("lever.sqlite")).unwrap();
    refuse_group_writes(&db);
    assert!(service.prepare_work_group(THREAD).is_err());
    db.execute_batch("DROP TRIGGER refuse_save").unwrap();
    fs::write(group.join("cgroup.events"), "populated 0\n").unwrap();
    recover(&mut service, dir.join("groups"), &mut log);
    check_finished(&mut service, &mut log);
    assert!(service.prepare_work_group(THREAD).unwrap().unwrap().starts_with(&group));
    fs::remove_dir_all(dir).unwrap();
}

fn refused_start_after_drain(interrupted: bool) -> (Service, PathBuf, Log, PathBuf, rusqlite::Connection) {
    let (mut service, dir, mut log) = fixture();
    let group = attached_group(&mut service, &dir);
    fs::write(group.join("cgroup.events"), "populated 0\n").unwrap();
    fs::write(group.join("cgroup.kill"), "").unwrap();
    recover(&mut service, dir.join("groups"), &mut log);
    check_finished(&mut service, &mut log);
    let db = rusqlite::Connection::open(dir.join("lever.sqlite")).unwrap();
    refuse_group_writes(&db);
    if interrupted {
        fail_recovery(&mut service, &dir, &mut log);
    }
    assert!(service.prepare_work_group(THREAD).unwrap_err().contains("full"));
    (service, dir, log, group, db)
}

#[test]
fn machine_activity_a_refused_start_cannot_hide_a_late_worker_after_restart() {
    let (mut service, dir, mut log, group, db) = refused_start_after_drain(false);
    fs::write(group.join("cgroup.events"), "populated 1\n").unwrap();
    service.release_drained_copies();
    assert_ne!(preview(&mut service, &mut log)["reason"], FINISHED);
    assert!(thread_activity(&service, None).0.working);
    db.execute_batch("DROP TRIGGER refuse_save").unwrap();
    recover(&mut service, dir.join("missing"), &mut log);
    check_unknown(&mut service, &mut log);
    assert!(fs::read(group.join("cgroup.kill")).unwrap().is_empty());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn machine_activity_a_refused_start_keeps_an_interrupted_drain_pending() {
    let (mut service, dir, mut log, _, db) = refused_start_after_drain(true);
    db.execute_batch("DROP TRIGGER refuse_save").unwrap();
    service.release_drained_copies();
    recover(&mut service, dir.join("missing"), &mut log);
    check_finished(&mut service, &mut log);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn machine_activity_a_refused_start_can_retire_a_drain_when_the_group_is_replaced() {
    let (mut service, dir, mut log, group, db) = refused_start_after_drain(false);
    replace(&dir, &group, false);
    db.execute_batch("DROP TRIGGER refuse_save").unwrap();
    check_finished(&mut service, &mut log);
    assert_eq!(service.prepare_work_group(THREAD).unwrap(), Some(group));
    fs::remove_dir_all(dir).unwrap();
}

fn interrupted_drain(batch: bool) -> (Service, PathBuf, Log, PathBuf, rusqlite::Connection) {
    let (mut service, dir, mut log, group) = drained_project_leaf();
    let db = rusqlite::Connection::open(dir.join("lever.sqlite")).unwrap();
    refuse_group_writes(&db);
    fail_recovery(&mut service, &dir, &mut log);
    if !batch {
        db.execute_batch("DROP TRIGGER refuse_save").unwrap();
        fs::write(group.join("cgroup.events"), "unavailable\n").unwrap();
        recover(&mut service, dir.join("groups"), &mut log);
        check_unknown(&mut service, &mut log);
        refuse_group_writes(&db);
    }
    (service, dir, log, group, db)
}

fn interrupted_vacancy(batch: bool, replaced: bool) {
    let (mut service, dir, mut log, group, db) = interrupted_drain(batch);
    if replaced {
        replace(&dir, &group, false);
    } else {
        fs::write(group.join("cgroup.events"), "populated 0\n").unwrap();
    }
    if batch {
        fail_recovery(&mut service, &dir, &mut log);
    } else {
        service.release_drained_copies();
    }
    check_unknown(&mut service, &mut log);
    db.execute_batch("DROP TRIGGER refuse_save").unwrap();
    service.release_drained_copies();
    check_finished(&mut service, &mut log);
    recover(&mut service, dir.join("missing"), &mut log);
    check_finished(&mut service, &mut log);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn machine_activity_an_interrupted_drain_waits_for_a_saved_vacancy() {
    for batch in [true, false] {
        interrupted_vacancy(batch, false);
    }
}

#[test]
fn machine_activity_an_interrupted_drain_waits_for_a_saved_replacement() {
    for batch in [false, true] {
        interrupted_vacancy(batch, true);
    }
}

#[test]
fn machine_activity_a_repopulated_group_cannot_be_cleared_by_an_empty_replacement_after_a_failed_save() {
    for batch in [false, true] {
        let (mut service, dir, mut log, group) = drained_project_leaf();
        let db = rusqlite::Connection::open(dir.join("lever.sqlite")).unwrap();
        refuse_group_writes(&db);
        fs::write(group.join("cgroup.events"), "populated 1\n").unwrap();
        if batch {
            fail_recovery(&mut service, &dir, &mut log);
        } else {
            check_unknown(&mut service, &mut log);
        }
        replace(&dir, &group, false);
        db.execute_batch("DROP TRIGGER refuse_save").unwrap();
        recover(&mut service, dir.join("groups"), &mut log);
        check_unknown(&mut service, &mut log);
        assert!(service.prepare_work_group(THREAD).is_err());
        assert!(fs::read(group.join("cgroup.kill")).unwrap().is_empty());
        fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn machine_activity_a_failed_recheck_of_the_same_empty_leaf_cannot_hide_a_late_worker() {
    for restart in [false, true] {
        let (mut service, dir, mut log, group) = drained_project_leaf();
        let db = rusqlite::Connection::open(dir.join("lever.sqlite")).unwrap();
        refuse_group_writes(&db);
        fail_recovery(&mut service, &dir, &mut log);
        db.execute_batch("DROP TRIGGER refuse_save").unwrap();
        fs::write(group.join("cgroup.events"), "unavailable\n").unwrap();
        recover(&mut service, dir.join("groups"), &mut log);
        check_unknown(&mut service, &mut log);
        refuse_group_writes(&db);
        fs::write(group.join("cgroup.events"), "populated 0\n").unwrap();
        service.release_drained_copies();
        check_unknown(&mut service, &mut log);
        fs::write(group.join("cgroup.events"), "populated 1\n").unwrap();
        db.execute_batch("DROP TRIGGER refuse_save").unwrap();
        if restart {
            recover(&mut service, dir.join("groups"), &mut log);
        }
        service.release_drained_copies();
        check_unknown(&mut service, &mut log);
        recover(&mut service, dir.join("missing"), &mut log);
        check_unknown(&mut service, &mut log);
        assert!(fs::read(group.join("cgroup.kill")).unwrap().is_empty());
        fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn machine_activity_an_unreadable_retry_keeps_the_observed_replacement() {
    for retries in 0..=2 {
        let (mut service, dir, mut log, group) = drained_project_leaf();
        let db = rusqlite::Connection::open(dir.join("lever.sqlite")).unwrap();
        refuse_group_writes(&db);
        replace(&dir, &group, true);
        fail_recovery(&mut service, &dir, &mut log);
        fs::remove_dir_all(&group).unwrap();
        fs::rename(dir.join("prior"), &group).unwrap();
        fs::write(group.join("cgroup.events"), "unavailable\n").unwrap();
        fail_recovery(&mut service, &dir, &mut log);
        for _ in 0..retries {
            service.release_drained_copies();
        }
        db.execute_batch("DROP TRIGGER refuse_save").unwrap();
        fs::write(group.join("cgroup.events"), "populated 1\n").unwrap();
        recover(&mut service, dir.join("groups"), &mut log);
        check_finished(&mut service, &mut log);
        assert!(service.prepare_work_group(THREAD).is_err());
        assert!(fs::read(group.join("cgroup.kill")).unwrap().is_empty());
        fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn machine_activity_a_retry_keeps_a_late_worker_after_both_group_writes_fail() {
    for batch in [true, false] {
        let (mut service, dir, mut log, group) = drained_project_leaf();
        let db = rusqlite::Connection::open(dir.join("lever.sqlite")).unwrap();
        refuse_group_writes(&db);
        db.execute_batch(
            "CREATE TRIGGER refuse_observation BEFORE UPDATE ON meta
             WHEN NEW.key='process_group:thread' AND json_extract(NEW.value,'$.absent')=1
             BEGIN SELECT RAISE(ABORT,'full'); END;",
        )
        .unwrap();
        fs::write(group.join("cgroup.events"), "populated 1\n").unwrap();
        if batch {
            fail_recovery(&mut service, &dir, &mut log);
        } else {
            service.release_drained_copies();
        }
        db.execute_batch("DROP TRIGGER refuse_observation").unwrap();
        service.release_drained_copies();
        replace(&dir, &group, false);
        db.execute_batch("DROP TRIGGER refuse_save").unwrap();
        recover(&mut service, dir.join("groups"), &mut log);
        check_unknown(&mut service, &mut log);
        assert!(service.prepare_work_group(THREAD).is_err());
        assert!(fs::read(group.join("cgroup.kill")).unwrap().is_empty());
        fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn machine_activity_a_failed_batch_marks_every_late_worker_before_restart() {
    let (mut service, dir, mut log) = fixture();
    service
        .store
        .create_discovered_thread("other", "Draft", "/tmp", "inst", "Stub", "another", "ask-first", 1, 1)
        .unwrap();
    let groups = [THREAD, "other"].map(|id| {
        let group = service.prepare_work_group(id).unwrap().unwrap();
        fs::write(group.join("cgroup.events"), "populated 0\n").unwrap();
        (id, group)
    });
    recover(&mut service, dir.join("groups"), &mut log);
    service.release_drained_copies();
    for (_, group) in &groups {
        fs::write(group.join("cgroup.events"), "populated 1\n").unwrap();
    }
    let db = rusqlite::Connection::open(dir.join("lever.sqlite")).unwrap();
    db.execute_batch(
        "CREATE TRIGGER skip_observation BEFORE UPDATE ON meta
         WHEN NEW.key GLOB 'process_group:*' AND json_extract(NEW.value,'$.absent')=1
         BEGIN SELECT RAISE(IGNORE); END;
         CREATE TRIGGER refuse_final BEFORE INSERT ON meta
         WHEN NEW.key GLOB 'process_group:*' AND json_extract(NEW.value,'$.recovering') IS NULL
         BEGIN SELECT RAISE(ABORT,'full'); END;",
    )
    .unwrap();
    fail_recovery(&mut service, &dir, &mut log);
    db.execute_batch("DROP TRIGGER skip_observation; DROP TRIGGER refuse_final")
        .unwrap();
    for (id, group) in &groups {
        fs::rename(group, dir.join(id)).unwrap();
        fs::create_dir(group).unwrap();
        fs::write(group.join("cgroup.events"), "populated 0\n").unwrap();
    }
    recover(&mut service, dir.join("groups"), &mut log);
    for (id, _) in &groups {
        assert!(service.processes_using_copy(id), "{id}");
        assert!(service.prepare_work_group(id).is_err(), "{id}");
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn machine_activity_an_unreadable_retry_saves_a_replacement_after_both_writes_failed() {
    for batch in [false, true] {
        let (mut service, dir, mut log, group, db) = interrupted_drain(batch);
        db.execute_batch(
            "CREATE TRIGGER refuse_observation BEFORE UPDATE ON meta
             WHEN NEW.key='process_group:thread' AND json_extract(NEW.value,'$.recovering')=2
             BEGIN SELECT RAISE(ABORT,'full'); END;",
        )
        .unwrap();
        replace(&dir, &group, true);
        if batch {
            fail_recovery(&mut service, &dir, &mut log);
        } else {
            service.release_drained_copies();
        }
        db.execute_batch("DROP TRIGGER refuse_observation; DROP TRIGGER refuse_save")
            .unwrap();
        fs::rename(&group, dir.join("replacement")).unwrap();
        fs::rename(dir.join("prior"), &group).unwrap();
        fs::write(group.join("cgroup.events"), "unavailable\n").unwrap();
        service.release_drained_copies();
        fs::write(group.join("cgroup.events"), "populated 1\n").unwrap();
        recover(&mut service, dir.join("groups"), &mut log);
        check_finished(&mut service, &mut log);
        assert!(service.prepare_work_group(THREAD).is_err());
        assert!(fs::read(group.join("cgroup.kill")).unwrap().is_empty());
        fs::remove_dir_all(dir).unwrap();
    }
}

fn try_recovery(service: &mut Service, dir: &Path, log: &mut Log) -> Result<(), String> {
    let mut groups = crate::cgroup::CgroupManager::init(dir.join("groups"), log);
    let owners = service.store.project_action_owners().unwrap();
    let mut updates = None;
    let result = service.store.recover_groups(|saved| {
        let observed = groups.recover_work(&owners, saved);
        updates = Some((saved.clone(), observed.clone()));
        observed
    });
    if result.is_err() {
        let (before, updates) = updates.unwrap();
        groups.retry_unsaved_vacancies(&before, &service.store.saved_groups().unwrap(), updates);
    }
    service.set_cgroups(groups);
    result
}

fn recovery_sibling(case: &str, blanket: bool) {
    let (mut service, dir, mut log) = fixture();
    service
        .store
        .create_discovered_thread("other", "Draft", "/tmp", "inst", "Stub", "another", "ask-first", 1, 1)
        .unwrap();
    let group = service.prepare_work_group(THREAD).unwrap().unwrap();
    let other = service.prepare_work_group("other").unwrap().unwrap();
    fs::write(other.join("cgroup.events"), "populated 1\n").unwrap();
    fs::write(other.join("cgroup.kill"), "").unwrap();
    if case.starts_with("drained") || case == "interrupted-vacancy" {
        fs::write(group.join("cgroup.events"), "populated 0\n").unwrap();
        recover(&mut service, dir.join("groups"), &mut log);
        service.release_drained_copies();
        let drained = serde_json::to_value(&service.store.saved_groups().unwrap()[THREAD]).unwrap();
        assert!(drained["vacant"] == true && drained["absent"] == false, "{drained}");
        assert!(service.stop_process_group("other"), "control before the fault");
    }
    let db = rusqlite::Connection::open(dir.join("lever.sqlite")).unwrap();
    if case == "interrupted-vacancy" {
        db.execute_batch("UPDATE meta SET value=json_set(value,'$.recovering',2) WHERE key='process_group:thread'")
            .unwrap();
    }
    match case {
        "vanished" => fs::rename(&group, dir.join("gone")).unwrap(),
        "displaced" | "drained-replaced" => replace(&dir, &group, true),
        "drained-refilled" | "interrupted-vacancy" => fs::write(group.join("cgroup.events"), "populated 1\n").unwrap(),
        _ => unreachable!(),
    }
    db.execute_batch(if blanket {
        "CREATE TRIGGER refuse_update BEFORE UPDATE ON meta WHEN NEW.key GLOB 'process_group:*'
         BEGIN SELECT RAISE(ABORT,'full'); END;"
    } else {
        "CREATE TRIGGER refuse_update BEFORE UPDATE ON meta WHEN NEW.key='process_group:thread'
         AND (json_extract(NEW.value,'$.recovering')=2 OR json_extract(NEW.value,'$.absent')=1)
         BEGIN SELECT RAISE(ABORT,'full'); END;"
    })
    .unwrap();
    let first = try_recovery(&mut service, &dir, &mut log);
    assert_eq!(
        first.is_err(),
        blanket || case == "interrupted-vacancy",
        "{case} blanket={blanket}: {first:?}"
    );
    let live = service.stop_process_group("other");
    db.execute_batch("DROP TRIGGER refuse_update").unwrap();
    for _ in 0..3 {
        service.release_drained_copies();
    }
    recover(&mut service, dir.join("groups"), &mut log);
    let stopped = service.stop_process_group("other");
    assert!(live, "{case} blanket={blanket}: sibling lost Stop before restart");
    assert!(
        stopped,
        "{case} blanket={blanket}: sibling is beyond Stop after restart"
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn machine_activity_a_refused_recovery_mark_keeps_a_verified_sibling_across_restart() {
    for case in [
        "vanished",
        "drained-replaced",
        "drained-refilled",
        "interrupted-vacancy",
    ] {
        for blanket in [false, true] {
            recovery_sibling(case, blanket);
        }
    }
}

#[test]
fn machine_activity_a_displaced_group_write_cannot_unplace_a_live_sibling() {
    for blanket in [false, true] {
        recovery_sibling("displaced", blanket);
    }
}

#[test]
fn machine_activity_a_refused_mark_does_not_retain_a_copy_cleared_by_recovery() {
    let (mut service, dir, mut log) = fixture();
    let _group = project_leaf(&mut service);
    let db = rusqlite::Connection::open(dir.join("lever.sqlite")).unwrap();
    db.execute_batch(
        "UPDATE meta SET value=json_set(value,'$.copy','draft','$.absent',json('true'),'$.vacant',json('false'))
         WHERE key='process_group:thread';
         CREATE TRIGGER refuse_update BEFORE UPDATE ON meta WHEN NEW.key GLOB 'process_group:*'
         BEGIN SELECT RAISE(ABORT,'full'); END;",
    )
    .unwrap();
    assert!(try_recovery(&mut service, &dir, &mut log).is_err());
    db.execute_batch("DROP TRIGGER refuse_update").unwrap();
    for _ in 0..3 {
        service.release_drained_copies();
    }
    let saved = serde_json::to_value(&service.store.saved_groups().unwrap()[THREAD]).unwrap();
    assert!(saved.get("copy").is_none(), "db still has copy: {saved}");
    assert!(
        !service.cgroups.action_uses_copy("book", "draft"),
        "copy reservation stuck in memory despite cleared copy in db: {saved}"
    );
    fs::remove_dir_all(dir).unwrap();
}
