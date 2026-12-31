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
    let (row, _) = thread_activity(service, None);
    assert!(!row.retired && !row.working);
    assert!(!service.processes_using_copy(THREAD));
    assert_eq!(preview(service, log)["reason"], FINISHED);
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
    check_finished(&mut service, &mut log);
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
    for archived in [false, true] {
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
        for populated in [0, 1] {
            fs::write(group.join("cgroup.events"), format!("populated {populated}\n")).unwrap();
            assert_eq!(confirm(&mut service, &mut log, &seen)["view"], "unavailable");
            assert!(!service.recorded().stop_stands(THREAD));
        }
        fs::remove_file(group.join("cgroup.events")).unwrap();
        let stopped = confirm(&mut service, &mut log, &seen);
        assert_eq!(stopped["view"], "stopped", "{stopped}");
        assert!(service.recorded().stop_stands(THREAD));
        assert!(!service.recorded().stop_stands("child"));
        assert!(service.processes_using_copy("child"));
        assert!(fs::read(group.join("cgroup.kill")).unwrap().is_empty());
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
