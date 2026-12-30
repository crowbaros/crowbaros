use super::*;
use crate::harness::HarnessFactory;
use crate::sys;
use crowbar_protocol::lever::{HarnessKind, Reply};
use std::fs;
use std::io::{BufRead, BufReader};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

fn until(mut condition: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !condition() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn detached_commands<const N: usize>(service: &mut Service, thread: &str, script: &str, dir: &Path) -> [u32; N] {
    let start = format!(
        r#"n=0
while [ "$n" -lt {N} ]; do
    sh -c 'while [ ! -e "$WORK/adopted" ]; do sleep 0.01; done; {script}' >/dev/null &
    echo $!
    n=$((n+1))
done"#
    );
    let mut harness = sys::spawn_harness(
        "sh",
        &["-c".into(), start],
        &[("WORK".into(), dir.to_str().unwrap().into())],
        &[],
    )
    .unwrap();
    service
        .cgroups
        .record_fallback_process(thread, harness.id(), sys::start_time(harness.id()).unwrap());
    let mut lines = BufReader::new(harness.stdout.take().unwrap()).lines();
    let children = std::array::from_fn(|_| lines.next().unwrap().unwrap().parse().unwrap());
    harness.wait().unwrap();
    fs::write(dir.join("adopted"), "").unwrap();
    children
}

fn finish(service: &mut Service, log: &mut Log) {
    until(|| {
        if let Some(wait) = service.next_departure_wait() {
            std::thread::sleep(wait);
        }
        service.frames_on_wake(log);
        assert!(sys::take_process_scans_for_test() <= 1);
        service.next_departure_wait().is_none()
    });
}

const FORK: &str = r#"while [ ! -e "$WORK/start" ]; do sleep 0.01; done
setsid sleep 30 & echo $! > "$WORK/child"; wait"#;

fn fork_after_scan(dir: &Path, parent: u32) -> u32 {
    sys::take_process_scans_for_test();
    sys::descendants(parent);
    fs::write(dir.join("start"), "").unwrap();
    let mut child = 0;
    until(|| {
        child = fs::read_to_string(dir.join("child"))
            .ok()
            .and_then(|s| s.trim().parse().ok())
            .unwrap_or(0);
        child != 0 && sys::process_group(child) == Some(child)
    });
    child
}

fn check_reaped(service: &mut Service, log: &mut Log, parent: u32, child: u32) {
    assert_eq!(sys::take_process_scans_for_test(), 1);
    finish(service, log);
    let deadline = Instant::now() + Duration::from_secs(1);
    while (!sys::pid_is_dead(parent) || !sys::pid_is_dead(child)) && Instant::now() < deadline {
        service.harvest_reaped_orphans();
        std::thread::sleep(Duration::from_millis(5));
    }
    let alive = [parent, child].map(|pid| !sys::pid_is_dead(pid));
    for (pid, running) in [parent, child].into_iter().zip(alive) {
        if running {
            sys::signal_pid(pid, libc::SIGKILL);
        }
    }
    assert_eq!(alive, [false, false], "parent or late child survived");
}

#[test]
fn one_cleanup_pass_holds_a_retired_command_until_its_new_group_can_be_seen() {
    if !sys::in_reaper_test() {
        return;
    }
    sys::disable_child_lists_for_test();
    let (mut service, dir) = test_service("retired-command");
    let mut log = Log::open(dir.join("lever.log")).unwrap();
    let [parent] = detached_commands(&mut service, "thread", FORK, &dir);
    service.cgroups.prune_fallback_groups("thread", &[]);
    assert!(service.stop_process_group("thread"));
    let pass = sys::cleanup_pass();
    let child = fork_after_scan(&dir, parent);
    service.end_thread_slot("thread", "on thread archive", &mut log);
    drop(pass);
    check_reaped(&mut service, &mut log, parent, child);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn one_cleanup_pass_defers_a_retired_command_that_cannot_stop() {
    if !sys::in_reaper_test() {
        return;
    }
    let (mut service, dir) = test_service("retired-refusal");
    let mut log = Log::open(dir.join("lever.log")).unwrap();
    let [command] = detached_commands(&mut service, "thread", "exec sleep 30", &dir);
    service.cgroups.prune_fallback_groups("thread", &[]);
    sys::REFUSE_SIGNALS_TO.set(Some(command));
    let pass = sys::cleanup_pass();
    service.end_thread_slot("thread", "on Stop", &mut log);
    drop(pass);
    let pending = service.harnesses.held_kills.len();
    assert!(sys::take_process_scans_for_test() <= 1);
    finish(&mut service, &mut log);
    sys::REFUSE_SIGNALS_TO.set(None);
    sys::signal_pid(command, libc::SIGKILL);
    until(|| {
        service.harvest_reaped_orphans();
        sys::pid_is_dead(command)
    });
    assert_eq!(sys::REFUSED_STOPS.get(), 1);
    assert_eq!(pending, 1);
    fs::remove_dir_all(dir).unwrap();
}

fn prepare_lazy_harness(service: &mut Service, dir: &Path, log: &mut Log, script: &str) -> PathBuf {
    let root = dir.join("groups");
    fs::create_dir(&root).unwrap();
    fs::write(root.join("cgroup.procs"), "").unwrap();
    service.cgroups = crate::cgroup::CgroupManager::init(root, log);
    let group = service.cgroups.prepare_thread_group("thread", log).unwrap();
    let program = dir.join("fixture");
    fs::write(&program, format!("#!/bin/sh\n{script}\n")).unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
    let config = HarnessConfig {
        id: "instance".into(),
        name: "Fixture".into(),
        program: program.to_str().unwrap().into(),
        args: Vec::new(),
        env: ["HOME", "WORK"]
            .map(|key| (key.into(), dir.to_str().unwrap().into()))
            .into(),
        watch_paths: Vec::new(),
        kind: HarnessKind::ClaudeCode,
    };
    let options = HarnessLaunchOptions {
        thread_id: Some("thread".into()),
        cgroup_dir: Some(group.clone()),
        ..Default::default()
    };
    let mut slot = managed("instance", StubHarness::new(None).0, false, false);
    slot.harness = ProductionHarnessFactory.spawn(&config, options).unwrap();
    assert!(slot.harness.pid().is_none());
    slot.in_cgroup = slot.harness.is_in_cgroup();
    assert!(slot.in_cgroup);
    service
        .harnesses
        .slots
        .insert(HarnessKey::Thread("thread".into()), slot);
    group
}

fn launch(service: &mut Service, dir: &Path) -> (u32, bool) {
    let harness = service.thread_harness_mut("thread").unwrap();
    harness.ensure_session("thread", 1, dir.to_str().unwrap(), None, &[]);
    let started = (harness.pid().unwrap(), harness.is_in_cgroup());
    service.sync_fallback_pid(&HarnessKey::Thread("thread".into()));
    started
}

#[test]
fn one_cleanup_pass_keeps_the_group_reserved_for_a_lazy_harness_after_a_bridge_exits() {
    if !sys::in_reaper_test() {
        return;
    }
    let (mut service, dir) = test_service("lazy-bridge");
    let mut log = Log::open(dir.join("lever.log")).unwrap();
    let group = prepare_lazy_harness(&mut service, &dir, &mut log, "exec cat");
    let [bridge] = detached_commands(&mut service, "thread", "printf crowbar-lever > /proc/self/comm", &dir);
    service.cgroups.retire("thread");
    until(|| {
        service.harvest_reaped_orphans();
        sys::pid_is_dead(bridge)
    });
    assert!(!service.cgroups.retired("thread"));
    let procs = group.join("cgroup.procs");
    if group.exists() {
        fs::write(&procs, "").unwrap();
    }
    let (_, placed) = launch(&mut service, &dir);
    let written = fs::read_to_string(&procs).ok();
    service.stop_harness_slot(&HarnessKey::Thread("thread".into()), "after idle timeout", &mut log);
    service.finish_departures(&mut log);
    fs::remove_dir_all(dir).unwrap();
    assert!(placed);
    assert_eq!(written.as_deref(), Some("0\n"));
}

#[test]
fn one_cleanup_pass_uses_the_actual_placement_of_a_lazy_harness() {
    if !sys::in_reaper_test() {
        return;
    }
    sys::disable_child_lists_for_test();
    let (mut service, dir) = test_service("lazy-fallback");
    let mut log = Log::open(dir.join("lever.log")).unwrap();
    prepare_lazy_harness(&mut service, &dir, &mut log, FORK);
    let (parent, placed) = launch(&mut service, &dir);
    assert!(!placed);
    assert_eq!(service.cgroups.thread_id_for_pid(parent).as_deref(), Some("thread"));
    let pass = sys::cleanup_pass();
    let child = fork_after_scan(&dir, parent);
    service.end_thread_slot("thread", "on Stop", &mut log);
    drop(pass);
    check_reaped(&mut service, &mut log, parent, child);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn one_cleanup_pass_preserves_another_threads_exit_during_a_deferred_kill() {
    if !sys::in_reaper_test() {
        return;
    }
    sys::disable_child_lists_for_test();
    let (mut service, dir) = test_service("other-exit");
    let mut log = Log::open(dir.join("lever.log")).unwrap();
    let mut first = sys::spawn_harness("cat", &[], &[], &[]).unwrap();
    let pid = first.id();
    let pass = sys::cleanup_pass();
    let tree = sys::HeldTree::begin(pid, sys::start_time(pid).unwrap(), &[]).unwrap();
    service.harnesses.held_kills.push(tree);
    drop(pass);
    let other = pending_exit(&mut service, &dir);
    until(|| {
        service.advance_departures(&mut log);
        service.harnesses.held_kills.is_empty()
    });
    let _ = first.wait();
    check_exit(&mut service, other);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn one_cleanup_pass_preserves_another_threads_exit_while_stopping_a_harness() {
    if !sys::in_reaper_test() {
        return;
    }
    let (mut service, dir) = test_service("other-while-stopping");
    let mut log = Log::open(dir.join("lever.log")).unwrap();
    prepare_lazy_harness(&mut service, &dir, &mut log, "exec cat");
    launch(&mut service, &dir);
    let other = pending_exit(&mut service, &dir);
    let pass = sys::cleanup_pass();
    service.end_thread_slot("thread", "on Stop", &mut log);
    drop(pass);
    check_exit(&mut service, other);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn one_cleanup_pass_attributes_every_exit_before_forgetting_a_retired_group() {
    if !sys::in_reaper_test() {
        return;
    }
    let (mut service, dir) = test_service("final-exits");
    let children = detached_commands::<2>(&mut service, "other", "exit 17", &dir);
    service.cgroups.retire("other");
    for &child in &children {
        let pending = sys::PidFd::open(child).unwrap();
        until(|| pending.has_exited());
    }
    service.harvest_reaped_orphans();
    assert!(!service.cgroups.retired("other"));
    for child in children {
        check_exit(&mut service, child);
    }
    fs::remove_dir_all(dir).unwrap();
}

fn pending_exit(service: &mut Service, dir: &Path) -> u32 {
    let [other] = detached_commands(service, "other", "exit 17", dir);
    let pending = sys::PidFd::open(other).unwrap();
    until(|| pending.has_exited());
    other
}

fn check_exit(service: &mut Service, other: u32) {
    let request = serde_json::json!({"on":"process_exited", "pid":other, "timeout_ms":0});
    let reply = service
        .handle_mcp_wait_tool(1, "other", 1, None, &request)
        .reply
        .unwrap();
    let Some(Reply::McpResult { ok, text, .. }) = reply.as_reply() else {
        panic!("expected a wait reply");
    };
    assert!(*ok, "{text}");
    let event: serde_json::Value = serde_json::from_str(text).unwrap();
    assert_eq!(event["process"]["pid"], other);
    assert_eq!(event["process"]["exit_code"], 17);
}
