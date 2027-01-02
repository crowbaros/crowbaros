use super::*;
use crate::harness::HarnessFactory;
use crate::service::RequestSender;
use crate::sys;
use crowbar_protocol::lever::{ActivityThread, HarnessKind, ProjectResources, Reply};
use std::fs;
use std::io::{BufRead, BufReader};
use std::os::fd::AsRawFd;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

mod recovery;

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

fn group_child(group: u32) -> std::process::Child {
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};

    Command::new("cat")
        .process_group(i32::try_from(group).unwrap())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap()
}

#[test]
fn machine_activity_a_pending_stop_defers_an_unverified_group() {
    use std::os::unix::process::ExitStatusExt;

    if !sys::in_reaper_test() {
        return;
    }
    let (mut service, dir) = test_service("unverified-stop");
    let pass = sys::cleanup_pass();
    sys::descendants(std::process::id());
    let mut leader = group_child(0);
    let group = (leader.id(), sys::start_time(leader.id()).unwrap());
    let mut worker = group_child(group.0);
    let handle = sys::GroupHandle::capture(group.0, group.1).unwrap();
    assert!(leader.wait().unwrap().success());
    service.cgroups.record_fallback_process("thread", group.0, group.1);
    service.cgroups.retire("thread", None);
    assert!(service.cgroups.group_current(group).is_err());
    assert!(sys::group_needs_recheck(group.0, group.1, &[]));
    let candidates = service.cgroups.groups_to_recheck("thread", &[]);
    drop(pass);
    service.harnesses.retired_stops.insert(
        group,
        RetiredStop {
            thread: "thread".into(),
            next: Some(Instant::now()),
            delay: Duration::from_millis(10),
        },
    );
    let now = Instant::now();
    service.recheck_retired_stops(now);
    let retained = service.cgroups.tracks_fallback("thread", group);
    let ending = service.cgroups.ending_processes_for("thread");
    let retry = service.harnesses.retired_stops.get(&group).and_then(|stop| stop.next);
    let alive = worker.try_wait().unwrap().is_none();
    service.cgroups.remember_group(group, Some(handle));
    service.recheck_retired_stops(now + Duration::from_secs(1));
    let status = worker.wait().unwrap();
    fs::remove_dir_all(dir).unwrap();
    assert!(candidates.is_empty());
    assert!(retained && !ending);
    assert!(alive && retry.is_some_and(|at| at > now));
    assert_eq!(status.signal(), Some(libc::SIGKILL));
    assert!(service.harnesses.retired_stops.is_empty());
}

#[test]
fn machine_activity_keeps_an_unverified_group_visible_without_authorizing_stop() {
    if !sys::in_reaper_test() {
        return;
    }
    let (mut service, dir) = test_service("unverified-group");
    let mut leader = group_child(0);
    let group = leader.id();
    let birth = sys::start_time(group).unwrap();
    let mut worker = group_child(group);
    assert!(leader.wait().unwrap().success());
    service.cgroups.record_fallback_process("thread", group, birth);
    service.cgroups.retire("thread", None);
    let (row, _) = thread_activity(&service, None);
    let used = service.processes_using_copy("thread");
    let stopped = service.stop_process_group("thread");
    let alive = worker.wait().unwrap().success();
    fs::remove_dir_all(dir).unwrap();
    assert!(used && alive && !stopped, "{used} {alive} {stopped} {row:?}");
    assert!(row.processes.is_empty());
    assert!(row.retired && row.working, "{row:?}");
}

fn idle_replacement(service: &mut Service) -> std::process::Child {
    let live = sys::spawn_harness("cat", &[], &[], &[]).unwrap();
    let mut stub = StubHarness::new(None).0;
    stub.pid = Some(live.id());
    stub.started = Some(sys::start_time(live.id()).unwrap());
    let key = HarnessKey::Thread("thread".into());
    service
        .harnesses
        .slots
        .insert(key.clone(), managed("instance", stub, false, false));
    service.sync_fallback_pid(&key);
    live
}

#[test]
fn machine_activity_rechecking_an_exit_preserves_an_unverified_group_beside_a_new_session() {
    if !sys::in_reaper_test() {
        return;
    }
    let (mut service, dir) = test_service("unverified-copy");
    let mut leader = group_child(0);
    let group = leader.id();
    let birth = sys::start_time(group).unwrap();
    let mut worker = group_child(group);
    assert!(leader.wait().unwrap().success());
    service.cgroups.record_fallback_process("thread", group, birth);
    service.cgroups.retire("thread", None);
    assert!(service.processes_using_copy("thread"));
    let mut live = idle_replacement(&mut service);
    service.retired_child_exited("thread");
    let kept = service.cgroups.retired("thread");
    let protected = service.processes_using_copy("thread");
    let owner = service.cgroups.thread_id_for_pid(worker.id());
    let alive = worker.wait().unwrap().success();
    service.retired_child_exited("thread");
    let released = !service.cgroups.retired("thread") && !service.processes_using_copy("thread");
    assert!(live.wait().unwrap().success());
    fs::remove_dir_all(dir).unwrap();
    assert!(kept && protected && alive, "{kept} {protected} {alive}");
    assert_eq!(owner, None);
    assert!(released);
}

#[test]
fn machine_activity_a_reused_group_cannot_inherit_a_pending_stop_after_the_leader_exits() {
    if !sys::in_reaper_test() {
        return;
    }
    let (mut service, dir) = test_service("reused-group");
    let mut leader = group_child(0);
    let group = leader.id();
    let birth = sys::start_time(group).unwrap();
    let mut worker = group_child(group);
    service.cgroups.record_fallback_process("thread", group, birth - 1);
    service.cgroups.retire("thread", None);
    service.harnesses.retired_stops.insert(
        (group, birth - 1),
        RetiredStop {
            thread: "thread".into(),
            next: Some(Instant::now()),
            delay: Duration::from_millis(10),
        },
    );
    service.cgroups.record_fallback_process("thread", group, birth);
    assert!(leader.wait().unwrap().success());
    let (visible, stopping) = service.wait_processes("thread", None, &[]);
    let selected = service.stopping_process("thread", worker.id());
    service.recheck_retired_stops(Instant::now());
    let survived = worker.wait().unwrap().success();
    fs::remove_dir_all(dir).unwrap();
    assert!(survived);
    assert_eq!(visible, [worker.id()]);
    assert!(!selected && stopping.is_empty());
    assert!(service.harnesses.retired_stops.is_empty());
}

fn finish_held_trees(service: &mut Service) {
    until(|| {
        let pass = sys::cleanup_pass();
        service.advance_fallback_kills(pass.began);
        service.harnesses.held_kills.is_empty()
    });
}

#[test]
fn one_cleanup_pass_never_stops_a_replacement_through_a_stale_harness() {
    if !sys::in_reaper_test() {
        return;
    }
    for (deferred, known) in [(false, true), (true, true), (false, false), (true, false)] {
        let (mut service, dir) = test_service("reused-harness");
        let mut leader = group_child(0);
        let group = leader.id();
        let birth = sys::start_time(group).unwrap();
        let mut worker = group_child(group);
        if !deferred {
            service.cgroups.record_fallback_process("earlier", group, birth - 1);
        }
        service.cgroups.record_fallback_process("current", group, birth);
        assert!(leader.wait().unwrap().success());
        let mut old = StubHarness::new(None).0;
        old.pid = Some(group);
        old.started = Some(if known { birth - 1 } else { 0 });
        let earlier = HarnessKey::Thread("earlier".into());
        service
            .harnesses
            .slots
            .insert(earlier.clone(), managed("instance", old, false, false));
        let protected = service.thread_harness_identity("earlier").0;
        let current = HarnessKey::Thread("current".into());
        let mut keep = service.active_harness_pids(Some(&current));
        service.forget_thread_group_if_gone(&current, &keep);
        let owner = service.cgroups.thread_id_for_pid(worker.id());
        if deferred {
            let _pass = sys::cleanup_pass();
            let mut log = Log::open(dir.join("lever.log")).unwrap();
            service.reap_exited_slot(&earlier, &mut log);
        } else {
            let old = service.harnesses.slots.remove(&earlier).unwrap();
            service.kill_harness(old.harness, None, &mut keep);
        }
        let pending = !service.harnesses.held_kills.is_empty();
        finish_held_trees(&mut service);
        let status = worker.wait().unwrap();
        fs::remove_dir_all(dir).unwrap();
        assert_eq!(protected, None);
        assert_eq!(owner.as_deref(), Some("current"));
        assert!(
            status.success() && !pending && keep.is_empty(),
            "deferred={deferred}, known={known}, {status}, {keep:?}"
        );
    }
}

#[test]
fn one_cleanup_pass_forgets_a_replaced_harness_group_only_after_its_last_worker_exits() {
    if !sys::in_reaper_test() {
        return;
    }
    for (reaped, survivor, retired) in [
        (false, false, false),
        (false, true, false),
        (true, true, false),
        (true, false, false),
        (false, false, true),
        (true, false, true),
    ] {
        let (mut service, dir) = test_service("replaced-groups");
        let mut log = Log::open(dir.join("lever.log")).unwrap();
        let key = HarnessKey::Thread("book".into());
        let mut first = group_child(0);
        let old = (first.id(), sys::start_time(first.id()).unwrap());
        let worker = survivor.then(|| group_child(old.0));
        let mut next = group_child(0);
        let current = (next.id(), sys::start_time(next.id()).unwrap());
        let mut stub = StubHarness::new(None).0;
        stub.pid = Some(current.0);
        stub.started = Some(current.1);
        service
            .harnesses
            .slots
            .insert(key.clone(), managed("instance", stub, false, false));
        service.cgroups.record_fallback_process("book", old.0, old.1);
        if retired {
            service.cgroups.retire("book", None);
        }
        if reaped {
            assert!(first.wait().unwrap().success());
            service.sync_fallback_pid(&key);
            service.harvest_reaped_orphans();
        } else {
            service.sync_fallback_pid(&key);
            let stdout = first.stdout.take().unwrap();
            drop(first.stdin.take());
            service
                .harnesses
                .depart(&key, "instance", vec![Departing::new(first, stdout)]);
            until(|| {
                service.advance_departures(&mut log);
                service.harnesses.departures.is_empty()
            });
        }
        let kept = service.cgroups.tracks_fallback("book", old);
        if let Some(mut child) = worker {
            let pid = child.id();
            drop(child.stdin.take());
            until(|| {
                service.harvest_reaped_orphans();
                sys::pid_is_dead(pid)
            });
        }
        assert!(next.wait().unwrap().success());
        fs::remove_dir_all(dir).unwrap();
        assert_eq!(kept, survivor);
        assert!(!service.cgroups.tracks_fallback("book", old));
        assert!(service.cgroups.tracks_fallback("book", current));
        assert!(!service.cgroups.retired("book"));
    }
}

#[test]
fn one_cleanup_pass_a_held_tree_cannot_hide_or_follow_a_reused_group() {
    use std::os::unix::process::ExitStatusExt;

    if !sys::in_reaper_test() {
        return;
    }
    sys::disable_child_lists_for_test();
    let (mut service, dir) = test_service("held-tree-reuse");
    let mut leader = group_child(0);
    let group = leader.id();
    let birth = sys::start_time(group).unwrap();
    let mut held = group_child(group);
    let handle = sys::GroupHandle::capture(group, birth).unwrap();
    assert!(leader.wait().unwrap().success());
    service
        .cgroups
        .record_fallback_group("earlier", (group, birth - 1), Some(handle.clone()));
    {
        let _pass = sys::cleanup_pass();
        service.kill_thread_group("earlier", &[]);
    }
    assert_eq!(service.harnesses.held_kills.len(), 1);
    service
        .cgroups
        .record_fallback_group("current", (group, birth), Some(handle));
    let mut worker = group_child(group);
    let current = HarnessKey::Thread("current".into());
    let keep = service.active_harness_pids(Some(&current));
    service.forget_thread_group_if_gone(&current, &keep);
    let visible = service.cgroups.thread_child_pids("current", None, &[]);
    let borrowed = service.cgroups.pid_belongs_to_thread("current", held.id(), None, &[]);
    service.cgroups.prune_fallback_groups("current", &[group]);
    finish_held_trees(&mut service);
    let status = held.wait().unwrap();
    let survived = worker.wait().unwrap().success();
    fs::remove_dir_all(dir).unwrap();
    assert_eq!(status.signal(), Some(libc::SIGKILL));
    assert!(survived);
    assert_eq!(visible, [worker.id()]);
    assert!(!borrowed && !keep.contains(&group));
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
fn one_cleanup_pass_stop_follows_the_replacement_of_a_retired_command() {
    stop_replacement(Replacement::Stop);
}

#[test]
fn one_cleanup_pass_stop_all_follows_the_replacement_of_a_retired_command() {
    stop_replacement(Replacement::StopAll);
}

#[test]
fn one_cleanup_pass_stop_follows_a_replacement_while_the_harness_is_closing() {
    stop_replacement(Replacement::Closing);
}

#[test]
fn one_cleanup_pass_stop_all_follows_a_replacement_while_the_harness_is_closing() {
    stop_replacement(Replacement::ClosingAll);
}

#[test]
fn one_cleanup_pass_stop_follows_a_second_replacement_during_the_recheck() {
    stop_replacement(Replacement::Twice);
}

#[test]
fn one_cleanup_pass_rechecks_a_hidden_bridge_without_stopping_the_new_harness() {
    stop_replacement(Replacement::Bridge);
}

#[test]
fn one_cleanup_pass_does_not_count_the_closing_harness_as_a_command_during_a_recheck() {
    stop_replacement(Replacement::ClosingBridge);
}

#[test]
fn one_cleanup_pass_retries_a_surviving_group_while_the_old_harness_is_closing() {
    if !sys::in_reaper_test() {
        return;
    }
    let (mut service, dir) = test_service("closing-retry");
    let mut log = Log::open(dir.join("lever.log")).unwrap();
    let child = closing_command(&mut service, &dir, "exec sleep 30");
    let leader = sys::process_group(child).unwrap();
    let exit = sys::PidFd::open(leader).unwrap();
    sys::REFUSE_SIGNALS_TO.set(Some(leader));
    service.kill_thread_group("thread", &[]);
    sys::REFUSE_SIGNALS_TO.set(None);
    let next = service.cgroups.next_fallback_check().unwrap();
    std::thread::sleep(next.saturating_duration_since(Instant::now()));
    let pass = sys::cleanup_pass();
    service.advance_fallback_kills(pass.began);
    drop(pass);
    let until_exit = Instant::now() + Duration::from_millis(500);
    while !exit.has_exited() && Instant::now() < until_exit {
        std::thread::sleep(Duration::from_millis(5));
    }
    let ended = exit.has_exited();
    if !ended {
        sys::signal_pid(leader, libc::SIGKILL);
    }
    service.finish_departures(&mut log);
    service.harvest_reaped_orphans();
    fs::remove_dir_all(dir).unwrap();
    assert!(ended);
}

#[test]
fn one_cleanup_pass_checks_a_late_senders_owner_before_the_first_recheck() {
    stop_replacement(Replacement::Sender);
}

#[test]
fn one_cleanup_pass_keeps_a_replacement_exit_before_the_first_recheck_with_its_stop() {
    stop_replacement(Replacement::Exit);
}

#[test]
fn one_cleanup_pass_refreshes_retired_members_that_exit_before_classification() {
    if !sys::in_reaper_test() {
        return;
    }
    for cgroup in [true, false] {
        let (mut service, dir) = test_service("retired-members");
        let mut log = Log::open(dir.join("lever.log")).unwrap();
        let [parent] = detached_commands(
            &mut service,
            "thread",
            r#"while [ ! -e "$WORK/start" ]; do :; done
sleep 30 & echo $! > "$WORK/child""#,
            &dir,
        );
        let members = cgroup.then(|| {
            let group = prepare_lazy_harness(&mut service, &dir, &mut log, "exec cat");
            let members = group.join("cgroup.procs");
            fs::write(&members, parent.to_string()).unwrap();
            members
        });
        service.cgroups.retire("thread", None);
        sys::take_process_scans_for_test();
        let pass = sys::cleanup_pass();
        let mut child = None;
        let running = crate::cgroup::has_commands(|| {
            let candidates = service.cgroups.earlier_members("thread", None, &[]).pids;
            if child.is_none() {
                assert!(candidates.contains(&parent));
                let pid = replace_after_scan(&dir, parent, "start", "child");
                if let Some(path) = &members {
                    fs::write(path, pid.to_string()).unwrap();
                }
                child = Some(pid);
            }
            candidates
        });
        drop(pass);
        assert!(sys::take_process_scans_for_test() <= 1);
        let child = child.unwrap();
        sys::signal_pid(child, libc::SIGKILL);
        until(|| {
            service.harvest_reaped_orphans();
            sys::pid_is_dead(child)
        });
        fs::remove_dir_all(dir).unwrap();
        assert!(running, "missed replacement, cgroup={cgroup}");
    }
}

#[test]
fn one_cleanup_pass_follows_a_replacement_before_the_liveness_filter() {
    stop_replacement(Replacement::Early);
}

#[test]
fn one_cleanup_pass_keeps_an_unstable_group_after_incomplete_scans() {
    assert!(crate::cgroup::has_commands(|| vec![5_000_000]));
}

#[test]
fn one_cleanup_pass_keeps_a_parent_reaped_exit_out_of_a_later_parked_wait() {
    stop_replacement(Replacement::Parked);
}

#[test]
fn one_cleanup_pass_reaches_the_replacement_at_the_last_recheck() {
    stop_replacement(Replacement::Chain);
}

#[test]
fn one_cleanup_pass_preserves_the_command_exit_when_a_helper_remains() {
    stop_replacement(Replacement::Helper);
}

#[test]
fn one_cleanup_pass_keeps_an_exit_during_pidfd_attachment_out_of_a_new_turn() {
    stop_replacement(Replacement::Attaching);
}

#[test]
fn one_cleanup_pass_keeps_a_reaped_exit_out_of_a_later_kernel_wait() {
    stop_replacement(Replacement::Enumerated);
}

#[test]
fn one_cleanup_pass_recognizes_an_unreaped_exit_in_a_different_session() {
    stop_replacement(Replacement::Zombie);
}

enum Replacement {
    Enumerated,
    Zombie,
    Chain,
    Helper,
    Attaching,
    Early,
    Parked,
    Sender,
    Exit,
    Stop,
    StopAll,
    Closing,
    ClosingAll,
    ClosingBridge,
    Twice,
    Bridge,
}

fn closing_command(service: &mut Service, dir: &Path, script: &str) -> u32 {
    let mut harness = sys::spawn_harness(
        "sh",
        &[
            "-c".into(),
            format!("sh -c '{script}' >/dev/null & echo $!; exec sleep 30"),
        ],
        &[("WORK".into(), dir.to_str().unwrap().into())],
        &[],
    )
    .unwrap();
    let pid = harness.id();
    service
        .cgroups
        .record_fallback_process("thread", pid, sys::start_time(pid).unwrap());
    let mut stdout = harness.stdout.take().unwrap();
    let mut line = String::new();
    BufReader::new(&mut stdout).read_line(&mut line).unwrap();
    until(|| sys::process_command(pid).as_deref() == Some("sleep"));
    drop(harness.stdin.take());
    sys::set_nonblocking(stdout.as_raw_fd()).unwrap();
    service.harnesses.depart(
        &HarnessKey::Thread("thread".into()),
        "instance",
        vec![Departing::new(harness, stdout)],
    );
    line.trim().parse().unwrap()
}

fn replace_after_scan(dir: &Path, parent: u32, gate: &str, output: &str) -> u32 {
    let exit = sys::PidFd::open(parent).unwrap();
    let group = sys::process_group(parent).unwrap();
    sys::descendants(parent);
    fs::write(dir.join(gate), "").unwrap();
    until(|| exit.has_exited());
    let child = fs::read_to_string(dir.join(output)).unwrap().trim().parse().unwrap();
    assert_eq!(sys::process_group(child), Some(group));
    child
}

fn stop_replacement(case: Replacement) {
    if !sys::in_reaper_test() {
        return;
    }
    if !matches!(case, Replacement::Early) {
        sys::disable_child_lists_for_test();
    }
    let (mut service, dir) = test_service("retired-replacement");
    let mut log = Log::open(dir.join("lever.log")).unwrap();
    service
        .store
        .create_discovered_thread(
            "thread",
            "Book",
            "/tmp",
            "instance",
            "OpenCode",
            "book",
            "ask-first",
            1,
            1,
        )
        .unwrap();
    let program = match case {
        Replacement::Parked | Replacement::Attaching | Replacement::Enumerated | Replacement::Zombie => {
            fs::write(
                dir.join("nested.sh"),
                r#"while [ ! -e "$WORK/release" ]; do :; done; exit 17"#,
            )
            .unwrap();
            let prefix = if matches!(case, Replacement::Zombie) {
                "setsid "
            } else {
                ""
            };
            fs::write(
                dir.join("next"),
                format!(
                    r#"{prefix}sh "$WORK/nested.sh" & echo $! > "$WORK/nested"
wait
touch "$WORK/exited"
exec sleep 30"#
                ),
            )
            .unwrap();
            r#"sh "$WORK/next""#
        }
        Replacement::Sender | Replacement::Exit => {
            let nested = if matches!(case, Replacement::Sender) {
                r#"setsid sleep 30 & echo $! > "$WORK/nested"; wait"#
            } else {
                r#"while [ ! -e "$WORK/release" ]; do :; done; exit 17"#
            };
            fs::write(dir.join("next"), nested).unwrap();
            r#"sh "$WORK/next""#
        }
        Replacement::Bridge | Replacement::ClosingBridge => {
            r#"sh -c "printf crowbar-lever > /proc/self/comm; kill -STOP \$\$""#
        }
        Replacement::Chain => {
            for i in 0..5 {
                let script = format!(
                    r#"while [ ! -e "$WORK/again{i}" ]; do :; done
sh "$WORK/next{}" & echo $! > "$WORK/last{i}""#,
                    i + 1
                );
                fs::write(dir.join(format!("next{i}")), script).unwrap();
            }
            fs::write(dir.join("next5"), "exec sleep 30").unwrap();
            r#"sh "$WORK/next0""#
        }
        Replacement::Helper => {
            fs::write(
                dir.join("next"),
                r#"sh -c "printf crowbar-lever > /proc/self/comm; kill -STOP \$\$" & echo $! > "$WORK/helper"
while [ ! -e "$WORK/release" ]; do :; done
exit 17"#,
            )
            .unwrap();
            r#"sh "$WORK/next""#
        }
        Replacement::Twice => {
            fs::write(
                dir.join("next"),
                r#"while [ ! -e "$WORK/again" ]; do sleep 0.01; done
sleep 30 & echo $! > "$WORK/last""#,
            )
            .unwrap();
            r#"sh "$WORK/next""#
        }
        _ => "sleep 30",
    };
    let script = format!(
        r#"while [ ! -e "$WORK/start" ]; do sleep 0.01; done
{program} & echo $! > "$WORK/child""#
    );
    let parent = if matches!(
        case,
        Replacement::Closing | Replacement::ClosingAll | Replacement::ClosingBridge
    ) {
        closing_command(&mut service, &dir, &script)
    } else {
        detached_commands::<1>(&mut service, "thread", &script, &dir)[0]
    };
    service.cgroups.prune_fallback_groups("thread", &[]);
    sys::take_process_scans_for_test();
    let pass = sys::cleanup_pass();
    let child = if matches!(case, Replacement::Early) {
        let work = dir.clone();
        sys::AFTER_HARNESS_SCAN.set(Some(Box::new(move || {
            replace_after_scan(&work, parent, "start", "child");
        })));
        None
    } else {
        Some(replace_after_scan(&dir, parent, "start", "child"))
    };
    let mut replacement = sys::spawn_harness("cat", &[], &[], &[]).unwrap();
    let key = HarnessKey::Thread("thread".into());
    let install = |service: &mut Service| {
        let mut slot = StubHarness::new(None).0;
        slot.pid = Some(replacement.id());
        service
            .cgroups
            .record_fallback_process("thread", replacement.id(), sys::start_time(replacement.id()).unwrap());
        service
            .harnesses
            .slots
            .insert(key.clone(), managed("instance", slot, false, false));
    };
    let bridge = matches!(case, Replacement::Bridge | Replacement::ClosingBridge);
    if bridge {
        until(|| sys::process_command(child.unwrap()).as_deref() == Some("crowbar-lever"));
    }
    if matches!(case, Replacement::Bridge) {
        install(&mut service);
    }
    let stop_all = matches!(case, Replacement::StopAll | Replacement::ClosingAll);
    let reply = if stop_all {
        service.handle_stop_all(&mut log)
    } else {
        service.handle_stop("thread", None, &mut log)
    }
    .reply
    .unwrap();
    drop(pass);
    let child = child.unwrap_or_else(|| fs::read_to_string(dir.join("child")).unwrap().trim().parse().unwrap());
    if matches!(
        case,
        Replacement::Parked | Replacement::Attaching | Replacement::Enumerated | Replacement::Zombie
    ) {
        until(|| fs::read_to_string(dir.join("nested")).is_ok_and(|pid| !pid.trim().is_empty()));
        let nested: u32 = fs::read_to_string(dir.join("nested")).unwrap().trim().parse().unwrap();
        until(|| sys::process_command(nested).as_deref() == Some("sh"));
        service.prime_turn_waits("thread");
        if matches!(case, Replacement::Zombie | Replacement::Enumerated) {
            let classified = if matches!(case, Replacement::Zombie) {
                until(|| sys::process_group(nested) == Some(nested));
                let exit = sys::PidFd::open(nested).unwrap();
                sys::signal_pid(child, libc::SIGSTOP);
                until(|| sys::process_state(child) == Some('T'));
                fs::write(dir.join("release"), "").unwrap();
                until(|| exit.has_exited());
                let result = service.stopping_process("thread", nested);
                sys::signal_pid(child, libc::SIGCONT);
                until(|| dir.join("exited").exists());
                result
            } else {
                service.enumerated_exit_for_test("thread", nested, || {
                    fs::write(dir.join("release"), "").unwrap();
                    until(|| dir.join("exited").exists());
                })
            };
            sys::take_process_scans_for_test();
            finish(&mut service, &mut log);
            replacement.wait().unwrap();
            fs::remove_dir_all(dir).unwrap();
            assert!(classified, "lost the stopping group between enumeration and exit");
            return;
        }
        let request = serde_json::json!({"on":"process_exited","command":"sh","timeout_ms":5000});
        if matches!(case, Replacement::Attaching) {
            let work = dir.clone();
            sys::AFTER_PIDFD_OPEN.set(Some((
                nested,
                Box::new(move || {
                    fs::write(work.join("release"), "").unwrap();
                    until(|| work.join("exited").exists());
                }),
            )));
        }
        let parked = service.handle_mcp_wait_tool(1, "thread", 2, None, &request);
        if matches!(case, Replacement::Parked) {
            fs::write(dir.join("release"), "").unwrap();
        }
        until(|| dir.join("exited").exists());
        let effects = service.process_waits();
        let request = serde_json::json!({"on":"process_exited","pid":nested,"timeout_ms":0});
        let by_pid = service.handle_mcp_wait_tool(2, "thread", 2, None, &request);
        sys::take_process_scans_for_test();
        finish(&mut service, &mut log);
        replacement.wait().unwrap();
        fs::remove_dir_all(dir).unwrap();
        assert!(parked.reply.is_none());
        assert!(
            effects.replies.is_empty(),
            "cleanup exit satisfied a later command wait"
        );
        let Some(Reply::McpResult { ok, text, .. }) = by_pid.reply.as_ref().unwrap().as_reply() else {
            panic!("expected a PID wait reply");
        };
        assert!(*ok, "{text}");
        let event: serde_json::Value = serde_json::from_str(text).unwrap();
        assert_eq!(event["process"]["pid"], nested);
        return;
    }
    if matches!(case, Replacement::Sender) {
        let mut nested = 0;
        until(|| {
            nested = fs::read_to_string(dir.join("nested"))
                .ok()
                .and_then(|s| s.trim().parse().ok())
                .unwrap_or(0);
            nested != 0 && sys::process_group(nested) == Some(nested)
        });
        let sender = service.classify_sender(peer(nested));
        check_reaped(&mut service, &mut log, child, nested);
        replacement.wait().unwrap();
        fs::remove_dir_all(dir).unwrap();
        assert_eq!(sender, RequestSender::Thread("thread".into()));
        return;
    }
    if matches!(case, Replacement::Helper) {
        let mut helper = 0;
        until(|| {
            helper = fs::read_to_string(dir.join("helper"))
                .ok()
                .and_then(|s| s.trim().parse().ok())
                .unwrap_or(0);
            helper != 0 && sys::process_command(helper).as_deref() == Some("crowbar-lever")
        });
        service.prime_turn_waits("thread");
        let exit = sys::PidFd::open(child).unwrap();
        fs::write(dir.join("release"), "").unwrap();
        until(|| exit.has_exited());
        std::thread::sleep(service.next_departure_wait().unwrap());
        service.advance_departures(&mut log);
        service.harvest_reaped_orphans();
        let remained = sys::process_command(helper);
        sys::signal_pid(helper, libc::SIGKILL);
        until(|| {
            service.harvest_reaped_orphans();
            sys::pid_is_dead(helper)
        });
        replacement.wait().unwrap();
        assert_eq!(remained.as_deref(), Some("crowbar-lever"));
        check_no_turn_exit(&mut service, "sh");
        check_exit(&mut service, "thread", child);
        fs::remove_dir_all(dir).unwrap();
        return;
    }
    if matches!(case, Replacement::Exit) {
        service.prime_turn_waits("thread");
        fs::write(dir.join("release"), "").unwrap();
        until(|| {
            service.harvest_reaped_orphans();
            sys::pid_is_dead(child)
        });
        replacement.wait().unwrap();
        check_no_turn_exit(&mut service, "sh");
        check_exit(&mut service, "thread", child);
        fs::remove_dir_all(dir).unwrap();
        return;
    }
    if !matches!(case, Replacement::Bridge) {
        install(&mut service);
    }
    if !bridge {
        if matches!(case, Replacement::Chain) {
            let mut pair = (parent, child);
            for i in 0..5 {
                assert_eq!(sys::take_process_scans_for_test(), 1);
                std::thread::sleep(service.next_departure_wait().unwrap());
                let pass = sys::cleanup_pass();
                let last = replace_after_scan(&dir, pair.1, &format!("again{i}"), &format!("last{i}"));
                service.advance_departures(&mut log);
                drop(pass);
                pair = (pair.1, last);
            }
            check_reaped(&mut service, &mut log, pair.0, pair.1);
        } else if matches!(case, Replacement::Twice) {
            assert_eq!(sys::take_process_scans_for_test(), 1);
            std::thread::sleep(service.next_departure_wait().unwrap());
            let pass = sys::cleanup_pass();
            let last = replace_after_scan(&dir, child, "again", "last");
            service.advance_departures(&mut log);
            drop(pass);
            check_reaped(&mut service, &mut log, child, last);
        } else {
            check_reaped(&mut service, &mut log, parent, child);
        }
    } else {
        assert_eq!(sys::take_process_scans_for_test(), 1);
        finish(&mut service, &mut log);
        let bridge = sys::process_command(child);
        sys::signal_pid(child, libc::SIGKILL);
        until(|| {
            service.harvest_reaped_orphans();
            sys::pid_is_dead(child)
        });
        assert_eq!(bridge.as_deref(), Some("crowbar-lever"));
    }
    assert!(service.harnesses.holds(&key));
    assert!(replacement.try_wait().unwrap().is_none());
    replacement.wait().unwrap();
    if stop_all {
        let crate::channel::ReplyFrame::StoppedAll(result) = reply else {
            panic!("expected a Stop All reply");
        };
        assert_eq!(result.stopped, ["thread"]);
    } else {
        assert!(matches!(reply.as_reply(), Some(Reply::Ok)));
    }
    fs::remove_dir_all(dir).unwrap();
}

pub(super) fn peer(pid: u32) -> Option<crate::channel::PeerProcess> {
    Some(crate::channel::PeerProcess {
        pid,
        start_time: sys::start_time(pid),
    })
}

#[test]
fn one_cleanup_pass_keeps_a_stopped_commands_sender_until_it_exits() {
    if !sys::in_reaper_test() {
        return;
    }
    sys::disable_child_lists_for_test();
    let (mut service, dir) = test_service("pending-sender");
    let mut log = Log::open(dir.join("lever.log")).unwrap();
    let [pid] = detached_commands(&mut service, "thread", "exec sleep 30", &dir);
    let peer = peer(pid);
    let sender = RequestSender::Thread("thread".into());
    assert_eq!(service.classify_sender(peer), sender);
    let pass = sys::cleanup_pass();
    service.end_thread_slot("thread", "on Stop", &mut log);
    let while_held = service.classify_sender(peer);
    assert_eq!(service.harnesses.held_kills.len(), 1);
    assert!(service.cgroups.thread_child_pids("thread", None, &[]).is_empty());
    drop(pass);
    assert!(sys::take_process_scans_for_test() <= 1);
    finish(&mut service, &mut log);
    assert_eq!(while_held, sender);
    assert_eq!(service.classify_sender(peer), RequestSender::Unknown);
    fs::remove_dir_all(dir).unwrap();
}

fn prepare_fallback_projects(service: &mut Service, dir: &Path, log: &mut Log) {
    let root = dir.join("groups");
    fs::create_dir(&root).unwrap();
    fs::write(root.join("cgroup.procs"), "").unwrap();
    service.cgroups = crate::cgroup::CgroupManager::init(root, log);
    for project in ["book", "trip"] {
        let leaf = service
            .cgroups
            .prepare_work(project, Some(project), None)
            .unwrap()
            .unwrap();
        fs::write(leaf.parent().unwrap().join("cpu.stat"), "usage_usec 5000\n").unwrap();
        assert_eq!(service.cgroups.resources(project, None).cpu_ms, Some(5));
    }
    service
        .cgroups
        .note_spawn_placement_failed("thread", &std::io::Error::other("unavailable"), log);
    assert!(
        service
            .cgroups
            .prepare_work("thread", Some("book"), None)
            .unwrap()
            .is_none()
    );
}

fn detached_before_delivery() -> (Service, PathBuf, Log, u32) {
    let (mut service, dir) = test_service("changed-group");
    let mut log = Log::open(dir.join("lever.log")).unwrap();
    prepare_fallback_projects(&mut service, &dir, &mut log);
    service
        .store
        .create_discovered_thread("thread", "Book", "/tmp", "inst", "Stub", "session", "ask-first", 1, 1)
        .unwrap();
    fs::write(
        dir.join("detach"),
        r#"import os, time
while not os.path.exists(os.path.join(os.environ["WORK"], "move")):
    time.sleep(0.005)
os.setsid()
time.sleep(30)
"#,
    )
    .unwrap();
    let [pid] = detached_commands(&mut service, "thread", r#"exec python3 -I "$WORK/detach""#, &dir);
    until(|| sys::process_command(pid).as_deref() == Some("python3"));
    let connected = peer(pid);
    let sender = RequestSender::Thread("thread".into());
    assert_eq!(service.classify_sender(connected), sender);
    sys::REFUSE_SIGNALS_TO.set(Some(pid));
    let pass = sys::cleanup_pass();
    service.end_thread_slot("thread", "on Stop", &mut log);
    drop(pass);
    assert!(sys::take_process_scans_for_test() <= 1);
    assert_eq!(sys::REFUSED_STOPS.get(), 1);
    assert!(
        service
            .cgroups
            .prepare_work("thread", Some("trip"), None)
            .unwrap()
            .is_none()
    );
    fs::write(dir.join("move"), "").unwrap();
    until(|| sys::process_group(pid) == Some(pid));
    service.harvest_reaped_orphans();
    assert_eq!(service.classify_sender(connected), sender);
    (service, dir, log, pid)
}

fn held_command_changes_group() -> (Service, PathBuf, Log, u32) {
    let (mut service, dir, mut log, pid) = detached_before_delivery();
    until(|| {
        if let Some(wait) = service.next_departure_wait() {
            std::thread::sleep(wait);
        }
        service.frames_on_wake(&mut log);
        assert!(sys::take_process_scans_for_test() <= 1);
        service.harnesses.held_kills.is_empty()
    });
    (service, dir, log, pid)
}

#[test]
fn one_cleanup_pass_a_detached_command_stays_stoppable_when_ownership_is_lost_before_delivery() {
    pending_delivery(false);
}

#[test]
fn one_cleanup_pass_a_detached_command_stays_stoppable_when_handles_run_out_before_delivery() {
    pending_delivery(true);
}

fn pending_delivery(no_handles: bool) {
    use rustix::process::{Resource, getrlimit, setrlimit};

    if !sys::in_reaper_test() {
        return;
    }
    let (mut service, dir, mut log, pid) = detached_before_delivery();
    let exit = sys::PidFd::open(pid).unwrap();
    let root = dir.join("groups");
    sys::REFUSE_SIGNALS_TO.set(None);
    let saved = getrlimit(Resource::Nofile);
    if no_handles {
        let mut limited = saved;
        limited.current = Some(0);
        setrlimit(Resource::Nofile, limited).unwrap();
    } else {
        fs::rename(root.join("threads"), root.join("unavailable")).unwrap();
    }
    until(|| {
        if let Some(wait) = service.next_departure_wait() {
            std::thread::sleep(wait);
        }
        let pass = sys::cleanup_pass();
        service.advance_fallback_kills(pass.began);
        assert!(sys::take_process_scans_for_test() <= 1);
        service.harnesses.held_kills.is_empty()
    });
    let pending = service.cgroups.next_fallback_check();
    let alive = !exit.has_exited();
    if no_handles {
        setrlimit(Resource::Nofile, saved).unwrap();
    } else {
        fs::rename(root.join("unavailable"), root.join("threads")).unwrap();
    }
    assert!(service.processes_using_copy("thread"));
    assert!(!service.cgroups.ending_processes_for("trip"));
    let earlier = service.cgroups.earlier_members("thread", None, &[]).pids;
    sys::take_process_scans_for_test();
    finish(&mut service, &mut log);
    let stopped = reap_stopped_command(&mut service, exit);
    fs::remove_dir_all(dir).unwrap();
    assert!(alive && pending.is_some() && stopped, "{alive} {pending:?} {stopped}");
    assert_eq!(earlier, [pid]);
}

#[test]
fn one_cleanup_pass_a_detached_command_transferred_at_delivery_releases_the_old_project() {
    if !sys::in_reaper_test() {
        return;
    }
    let (mut service, dir, _, pid) = detached_before_delivery();
    let exit = sys::PidFd::open(pid).unwrap();
    let other = service.cgroups.thread_dir("trip").unwrap();
    sys::AFTER_PIDFD_OPEN.set(Some((
        pid,
        Box::new(move || {
            fs::write(other.join("cgroup.procs"), format!("{pid}\n")).unwrap();
        }),
    )));
    sys::REFUSE_SIGNALS_TO.set(None);
    until(|| {
        if let Some(wait) = service.next_departure_wait() {
            std::thread::sleep(wait);
        }
        let pass = sys::cleanup_pass();
        service.advance_fallback_kills(pass.began);
        service.harnesses.held_kills.is_empty()
    });
    let retry = service.cgroups.next_fallback_check();
    let retired = service.cgroups.retired("thread");
    let next = service.cgroups.prepare_work("thread", Some("book"), None);
    let owner = service.cgroups.thread_id_for_pid(pid);
    exit.terminate(true).unwrap();
    assert!(reap_stopped_command(&mut service, exit));
    fs::remove_dir_all(dir).unwrap();
    assert!(sys::AFTER_PIDFD_OPEN.take().is_none());
    assert_eq!(owner.as_deref(), Some("trip"));
    assert!(
        retry.is_none() && !retired && next.is_ok(),
        "{retry:?} {retired} {next:?}"
    );
}

fn reap_stopped_command(service: &mut Service, exit: sys::PidFd) -> bool {
    let pid = exit.pid();
    let deadline = Instant::now() + Duration::from_millis(500);
    while !exit.has_exited() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    let stopped = exit.has_exited();
    if !stopped {
        sys::signal_pid(pid, libc::SIGKILL);
    }
    until(|| {
        service.harvest_reaped_orphans();
        sys::pid_is_dead(pid)
    });
    stopped
}

#[test]
fn one_cleanup_pass_releases_a_held_command_that_another_control_group_owns() {
    if !sys::in_reaper_test() {
        return;
    }
    let (mut service, dir, mut log, pid) = held_command_changes_group();
    finish(&mut service, &mut log);
    let exit = sys::PidFd::open(pid).unwrap();
    assert_eq!(service.cgroups.resources("book", None).cpu_ms, None);
    let other = service.cgroups.thread_dir("trip").unwrap();
    fs::write(other.join("cgroup.procs"), format!("{pid}\n")).unwrap();
    service.harvest_reaped_orphans();
    let owner = service.cgroups.thread_id_for_pid(pid);
    let accounting = service.cgroups.resources("book", None).cpu_ms;
    let retired = service.cgroups.retired("thread");
    sys::REFUSE_SIGNALS_TO.set(None);
    exit.terminate(true).unwrap();
    assert!(reap_stopped_command(&mut service, exit));
    assert_eq!(owner.as_deref(), Some("trip"));
    assert_eq!(accounting, Some(5));
    assert!(!retired);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn one_cleanup_pass_keeps_a_detached_command_when_process_details_are_unreadable() {
    use rustix::process::{Resource, getrlimit, setrlimit};

    if !sys::in_reaper_test() {
        return;
    }
    let (mut service, dir, mut log, pid) = held_command_changes_group();
    finish(&mut service, &mut log);
    let exit = sys::PidFd::open(pid).unwrap();
    let before = service.cgroups.earlier_members("thread", None, &[]).pids;
    let saved = getrlimit(Resource::Nofile);
    let mut limited = saved;
    limited.current = Some(0);
    setrlimit(Resource::Nofile, limited).unwrap();
    service.cgroups.forget_reaped_groups();
    setrlimit(Resource::Nofile, saved).unwrap();
    let after = service.cgroups.earlier_members("thread", None, &[]).pids;
    sys::REFUSE_SIGNALS_TO.set(None);
    service.end_thread_slot("thread", "on Stop", &mut log);
    let stopped = reap_stopped_command(&mut service, exit);
    assert_eq!(before, [pid]);
    assert_eq!(after, [pid]);
    assert!(stopped);
    fs::remove_dir_all(dir).unwrap();
}

#[derive(Clone, Copy)]
enum Retry {
    NoHandles,
    UnknownOwner,
    Transferred,
}

#[test]
fn one_cleanup_pass_retries_a_detached_command_after_running_out_of_handles() {
    detached_retry(Retry::NoHandles);
}

#[test]
fn one_cleanup_pass_retries_a_detached_command_after_an_ownership_read_fails() {
    detached_retry(Retry::UnknownOwner);
}

#[test]
fn one_cleanup_pass_a_detached_command_transferred_during_retry_releases_the_old_project() {
    detached_retry(Retry::Transferred);
}

fn detached_retry(at: Retry) {
    use rustix::process::{Resource, getrlimit, setrlimit};

    if !sys::in_reaper_test() {
        return;
    }
    let (mut service, dir, mut log, pid) = held_command_changes_group();
    let exit = sys::PidFd::open(pid).unwrap();
    sys::REFUSE_SIGNALS_TO.set(None);
    let first = service.cgroups.next_fallback_check().unwrap();
    std::thread::sleep(first.saturating_duration_since(Instant::now()));
    let saved = getrlimit(Resource::Nofile);
    let root = dir.join("groups");
    match at {
        Retry::NoHandles => {
            let mut limited = saved;
            limited.current = Some(0);
            setrlimit(Resource::Nofile, limited).unwrap();
        }
        Retry::UnknownOwner => {
            let path = root.clone();
            sys::AFTER_PIDFD_OPEN.set(Some((
                pid,
                Box::new(move || {
                    fs::rename(path.join("threads"), path.join("unavailable")).unwrap();
                }),
            )));
        }
        Retry::Transferred => {
            let other = service.cgroups.thread_dir("trip").unwrap();
            sys::AFTER_PIDFD_OPEN.set(Some((
                pid,
                Box::new(move || {
                    fs::write(other.join("cgroup.procs"), format!("{pid}\n")).unwrap();
                }),
            )));
        }
    }
    service.cgroups.retry_fallback_kills(|_| Vec::new());
    setrlimit(Resource::Nofile, saved).unwrap();
    if matches!(at, Retry::UnknownOwner) {
        fs::rename(root.join("unavailable"), root.join("threads")).unwrap();
    }
    let scans = sys::take_process_scans_for_test();
    let second = service.cgroups.next_fallback_check();
    let retired = service.cgroups.retired("thread");
    let alive = !exit.has_exited();
    let owner = service.cgroups.thread_id_for_pid(pid);
    if matches!(at, Retry::Transferred) {
        exit.terminate(true).unwrap();
    }
    finish(&mut service, &mut log);
    let stopped = reap_stopped_command(&mut service, exit);
    fs::remove_dir_all(dir).unwrap();
    assert!(sys::AFTER_PIDFD_OPEN.take().is_none());
    assert!(scans <= 1);
    assert!(alive);
    if matches!(at, Retry::Transferred) {
        assert_eq!(owner.as_deref(), Some("trip"));
        assert!(second.is_none() && !retired, "{second:?} {retired}");
    } else {
        assert_eq!(owner.as_deref(), Some("thread"));
        assert!(
            second.is_some_and(|next| next > first) && retired && stopped,
            "{second:?} {retired} {stopped}"
        );
    }
}

#[test]
fn one_cleanup_pass_retries_a_held_command_after_its_original_group_disappears() {
    if !sys::in_reaper_test() {
        return;
    }
    let (mut service, dir, mut log, pid) = held_command_changes_group();
    let exit = sys::PidFd::open(pid).unwrap();
    let pending = service.cgroups.next_fallback_check().is_some();
    sys::REFUSE_SIGNALS_TO.set(None);
    finish(&mut service, &mut log);
    let stopped = reap_stopped_command(&mut service, exit);
    assert!(pending && stopped);
    assert!(!service.cgroups.group_may_remain("thread"));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn one_cleanup_pass_keeps_the_sender_when_a_held_command_changes_group() {
    if !sys::in_reaper_test() {
        return;
    }
    let (mut service, dir, mut log, pid) = held_command_changes_group();
    let connected = peer(pid);
    finish(&mut service, &mut log);
    let after = service.classify_sender(connected);
    let count = service.retirement("thread").confirmed().and_then(|(_, count)| count);
    let earlier = service.cgroups.earlier_members("thread", None, &[]).pids;
    let (row, reports) = thread_activity(&service, Some("trip"));
    let listed = service.threads_with_processes().any(|id| id == "thread");
    let exit = sys::PidFd::open(pid).unwrap();
    sys::REFUSE_SIGNALS_TO.set(None);
    let mut inspect = |query| {
        service
            .handle_request(
                1,
                true,
                false,
                &serde_json::json!({"op":"inspect-activity","request":1,"query":query}),
                &mut log,
            )
            .reply
            .unwrap()["report"]
            .clone()
    };
    let preview = inspect(serde_json::json!({"action":"preview","thread":"thread"}));
    let stop = inspect(serde_json::json!({"action":"stop","thread":"thread","preview":preview["preview"]}));
    let stopped = reap_stopped_command(&mut service, exit);
    assert_eq!(count, Some(1), "{preview} {stop} {row:?}");
    assert_eq!(earlier, [pid]);
    assert!(listed && row.retired && row.can_stop());
    assert_eq!(row.processes.len(), 1);
    assert_eq!(row.processes[0].pid, pid);
    assert_eq!(row.processes[0].project.as_deref(), Some("book"));
    assert_eq!(project_cpu(&reports), [("book", None), ("trip", Some(5))]);
    assert_eq!(preview["targets"][0]["background_processes"], 1);
    assert_eq!(stop["view"], "stopped");
    assert!(stopped);
    assert!(!service.cgroups.group_may_remain("thread"));
    assert_eq!(service.cgroups.resources("book", None).cpu_ms, Some(5));
    assert_eq!(after, RequestSender::Thread("thread".into()));
    assert_eq!(service.classify_sender(connected), RequestSender::Unknown);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn machine_activity_checks_placement_before_delivering_a_completed_read() {
    let (mut service, dir) = test_service("activity-move");
    let mut log = Log::open(dir.join("lever.log")).unwrap();
    service
        .store
        .create_discovered_thread("review", "Draft", "/tmp", "inst", "Stub", "session", "ask-first", 1, 1)
        .unwrap();
    service.cgroups.prepare_work("review", Some("book"), None).unwrap();
    for (request, view) in [(1, "unavailable"), (2, "machine")] {
        let read = serde_json::json!({"op":"inspect-activity","request":request,"query":{"action":"read"}});
        assert!(service.handle_request(1, true, false, &read, &mut log).reply.is_none());
        let mut wake: Vec<_> = service
            .peers
            .peer_fds()
            .map(|fd| libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            })
            .collect();
        assert_eq!(sys::poll(&mut wake, 5000).unwrap(), 1);
        if request == 1 {
            assert!(
                !service
                    .cgroups
                    .needs_new_group("review", Some("trip"), Default::default)
            );
        }
        let replies = service.on_wake(&mut log).replies;
        assert_eq!(replies.len(), 1);
        assert_eq!(replies[0].message["request"], request);
        assert_eq!(replies[0].message["report"]["view"], view);
    }
    fs::remove_dir_all(dir).unwrap();
}

fn thread_activity(service: &Service, project: Option<&str>) -> (ActivityThread, Vec<ProjectResources>) {
    let scan = service.inspect_processes();
    let mut rows: [ActivityThread; 1] = serde_json::from_value(serde_json::json!([{
        "thread":"thread","project":project,"title":"Review","outcome":"idle","working":false,
        "waiting":false,"queued":false,"assignments":0,"requests":[],"waits":0,"helpers":[],"processes":[]
    }]))
    .unwrap();
    scan.measure(&mut rows);
    let reports = scan.projects(&rows, None, Vec::new());
    let [row] = rows;
    (row, reports)
}

fn project_cpu(reports: &[ProjectResources]) -> Vec<(&str, Option<u64>)> {
    reports.iter().map(|r| (r.project.as_str(), r.cpu_ms)).collect()
}

#[test]
fn one_cleanup_pass_defers_a_retired_command_that_cannot_stop() {
    if !sys::in_reaper_test() {
        return;
    }
    let (mut service, dir) = test_service("retired-refusal");
    let mut log = Log::open(dir.join("lever.log")).unwrap();
    prepare_fallback_projects(&mut service, &dir, &mut log);
    let [command] = detached_commands(&mut service, "thread", "exec sleep 30", &dir);
    until(|| sys::process_command(command).as_deref() == Some("sleep"));
    service.cgroups.prune_fallback_groups("thread", &[]);
    sys::REFUSE_SIGNALS_TO.set(Some(command));
    let pass = sys::cleanup_pass();
    service.end_thread_slot("thread", "on Stop", &mut log);
    drop(pass);
    let pending = service.harnesses.held_kills.len();
    assert!(sys::take_process_scans_for_test() <= 1);
    assert!(
        service
            .cgroups
            .prepare_work("thread", Some("trip"), None)
            .unwrap()
            .is_none()
    );
    let (stopping, held) = thread_activity(&service, Some("trip"));
    let mut replacement = sys::spawn_harness(
        "sh",
        &["-c".into(), "sleep 30 & echo $!; read line; kill $!; wait".into()],
        &[],
        &[],
    )
    .unwrap();
    let mut line = String::new();
    BufReader::new(replacement.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let fresh: u32 = line.trim().parse().unwrap();
    service
        .cgroups
        .record_fallback_process("thread", replacement.id(), sys::start_time(replacement.id()).unwrap());
    finish(&mut service, &mut log);
    let still_owned = service.classify_sender(peer(command));
    let current = service.cgroups.session_child_pids("thread", replacement.id(), &[]);
    let earlier = service.cgroups.earlier_members("thread", None, &[]).pids;
    let (row, reports) = thread_activity(&service, Some("trip"));
    sys::REFUSE_SIGNALS_TO.set(None);
    sys::signal_pid(command, libc::SIGKILL);
    until(|| {
        service.harvest_reaped_orphans();
        sys::pid_is_dead(command)
    });
    let after = ["book", "trip"].map(|project| service.cgroups.resources(project, None).cpu_ms);
    replacement.wait().unwrap();
    assert_eq!(sys::REFUSED_STOPS.get(), 1);
    assert_eq!(pending, 1);
    assert_eq!(still_owned, RequestSender::Thread("thread".into()));
    assert_eq!(current, [fresh]);
    assert_eq!(earlier, [command]);
    for (pid, project) in [(command, "book"), (fresh, "trip"), (replacement.id(), "trip")] {
        let member = row.processes.iter().find(|process| process.pid == pid).unwrap();
        assert_eq!(member.project.as_deref(), Some(project));
    }
    assert_eq!(stopping.processes.len(), 1);
    assert_eq!(stopping.processes[0].pid, command);
    assert_eq!(stopping.processes[0].project.as_deref(), Some("book"));
    assert_eq!(project_cpu(&held), [("book", None), ("trip", Some(5))]);
    assert_eq!(project_cpu(&reports), [("book", None), ("trip", None)]);
    assert_eq!(after, [Some(5), None]);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn one_cleanup_pass_a_missing_resume_retry_forgets_the_exited_transport_group() {
    if !sys::in_reaper_test() {
        return;
    }
    let (mut service, dir) = test_service("missing-resume");
    let mut log = Log::open(dir.join("lever.log")).unwrap();
    let program = dir.join("fixture");
    fs::write(
        &program,
        "#!/bin/sh\ncase \"$*\" in *--resume*) exit 1;; esac\nexec cat >/dev/null\n",
    )
    .unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
    let config = HarnessConfig {
        id: "instance".into(),
        name: "Fixture".into(),
        program: program.to_str().unwrap().into(),
        args: Vec::new(),
        env: [("CLAUDE_CONFIG_DIR".into(), dir.to_str().unwrap().into())].into(),
        watch_paths: Vec::new(),
        kind: HarnessKind::ClaudeCode,
    };
    let options = HarnessLaunchOptions {
        thread_id: Some("thread".into()),
        ..Default::default()
    };
    let key = HarnessKey::Thread("thread".into());
    let mut slot = managed("instance", StubHarness::new(None).0, false, false);
    slot.harness = ProductionHarnessFactory.spawn(&config, options).unwrap();
    service.harnesses.slots.insert(key.clone(), slot);
    let harness = service.thread_harness_mut("thread").unwrap();
    harness.ensure_session(
        "thread",
        1,
        dir.to_str().unwrap(),
        Some("11111111-1111-4111-8111-111111111111"),
        &[],
    );
    let old = (harness.pid().unwrap(), harness.start_time().unwrap());
    service.sync_fallback_pid(&key);
    assert!(service.cgroups.tracks_fallback("thread", old));
    until(|| {
        service.frames_on_wake(&mut log);
        service.thread_harness("thread").and_then(Harness::pid) != Some(old.0)
    });
    service.sync_fallback_pid(&key);
    let harness = service.thread_harness("thread").unwrap();
    let current = (harness.pid().unwrap(), harness.start_time().unwrap());
    service.frames_on_wake(&mut log);
    assert!(sys::pid_is_dead(old.0));
    assert!(!service.cgroups.tracks_fallback("thread", old));
    assert!(service.cgroups.tracks_fallback("thread", current));
    assert!(!service.cgroups.retired("thread"));
    service.kill_slot(&key, "end of test", &mut log);
    fs::remove_dir_all(dir).unwrap();
}

fn prepare_lazy_harness(service: &mut Service, dir: &Path, log: &mut Log, script: &str) -> PathBuf {
    let root = dir.join("groups");
    fs::create_dir(&root).unwrap();
    fs::write(root.join("cgroup.procs"), "").unwrap();
    service.cgroups = crate::cgroup::CgroupManager::init(root, log);
    let group = service.cgroups.prepare_work("thread", None, None).unwrap().unwrap();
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
    if !started.1
        && let Some(group) = service.cgroups.thread_dir("thread")
        && fs::read_dir(&group).is_ok_and(|mut entries| entries.next().is_none())
    {
        fs::write(group.join("cgroup.events"), "populated 0\n").unwrap();
    }
    service.sync_fallback_pid(&HarnessKey::Thread("thread".into()));
    started
}

#[test]
fn machine_activity_a_failed_start_releases_the_new_session_after_the_last_worker_exits() {
    struct MissingProgram;

    impl HarnessFactory for MissingProgram {
        fn spawn(
            &mut self,
            _: &HarnessConfig,
            options: HarnessLaunchOptions,
        ) -> Result<Box<dyn Harness>, HarnessSpawnError> {
            let session = options.cgroup_dir.unwrap();
            assert!(session.is_dir());
            assert!(session.file_name().unwrap().to_str().unwrap().starts_with("session-"));
            Err(HarnessSpawnError::Missing("Missing fixture".into()))
        }
    }

    let (mut service, dir) = test_service("failed-session");
    let mut log = Log::open(dir.join("lever.log")).unwrap();
    service.harness_factory = Box::new(MissingProgram);
    service
        .store
        .create_discovered_thread(
            "thread",
            "Book",
            "/tmp",
            "instance",
            "OpenCode",
            "book",
            "ask-first",
            1,
            1,
        )
        .unwrap();
    fs::write(dir.join("cgroup.procs"), "").unwrap();
    service.set_cgroup_root_for_test(dir.clone(), &mut log);
    let group = service.prepare_work_group("thread").unwrap().unwrap();
    fs::write(group.join("cgroup.events"), "populated 1\n").unwrap();
    service.cgroups.retire("thread", None);
    let config = HarnessConfig {
        id: "instance".into(),
        name: "Fixture".into(),
        program: dir.join("missing").to_string_lossy().into_owned(),
        args: Vec::new(),
        env: Vec::new(),
        watch_paths: Vec::new(),
        kind: HarnessKind::OpenCode,
    };
    let failure = service
        .ensure_harness_with_config(HarnessKey::Thread("thread".into()), "instance", Some(config), &mut log)
        .unwrap_err();
    assert_eq!(failure.message, "Missing fixture");
    assert!(service.cgroups.retired("thread"));
    fs::write(group.join("cgroup.events"), "populated 0\n").unwrap();
    service.retired_child_exited("thread");
    assert!(service.threads_with_processes().next().is_none());
    assert!(!service.cgroups.retired("thread"));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn one_cleanup_pass_keeps_the_group_reserved_for_a_lazy_harness_after_a_bridge_exits() {
    if !sys::in_reaper_test() {
        return;
    }
    let (mut service, dir) = test_service("lazy-bridge");
    let mut log = Log::open(dir.join("lever.log")).unwrap();
    let group = prepare_lazy_harness(&mut service, &dir, &mut log, "exec cat");
    let procs = group.join("cgroup.procs");
    fs::write(&procs, "").unwrap();
    let [bridge] = detached_commands(&mut service, "thread", "printf crowbar-lever > /proc/self/comm", &dir);
    service.cgroups.retire("thread", None);
    until(|| {
        service.harvest_reaped_orphans();
        sys::pid_is_dead(bridge)
    });
    assert!(!service.cgroups.retired("thread"));
    let (_, placed) = launch(&mut service, &dir);
    let written = fs::read_to_string(&procs).ok();
    service.stop_harness_slot(&HarnessKey::Thread("thread".into()), "after idle timeout", &mut log);
    service.finish_departures(&mut log);
    fs::remove_dir_all(dir).unwrap();
    assert!(placed);
    assert_eq!(written.as_deref(), Some("0\n"));
}

#[test]
fn one_cleanup_pass_stop_of_a_placed_harness_spares_a_child_in_another_control_group() {
    placed_harness_transfer(Some("other"));
}

#[test]
fn one_cleanup_pass_stop_of_a_placed_harness_spares_a_child_outside_the_thread_groups() {
    placed_harness_transfer(None);
}

fn placed_harness_transfer(destination: Option<&str>) {
    if !sys::in_reaper_test() {
        return;
    }
    let (mut service, dir) = test_service("placed-transfer");
    let mut log = Log::open(dir.join("lever.log")).unwrap();
    let group = prepare_lazy_harness(&mut service, &dir, &mut log, FORK);
    fs::write(group.join("cgroup.procs"), "").unwrap();
    let other = service.cgroups.prepare_work("other", None, None).unwrap().unwrap();
    let (parent, placed) = launch(&mut service, &dir);
    assert!(placed);
    let child = fork_after_scan(&dir, parent);
    let exit = sys::PidFd::open(child).unwrap();
    fs::write(group.join("cgroup.procs"), format!("{parent}\n")).unwrap();
    if destination.is_some() {
        fs::write(other.join("cgroup.procs"), format!("{child}\n")).unwrap();
    }
    fs::write(group.join("cgroup.kill"), "").unwrap();
    fs::write(group.join("cgroup.events"), "populated 0\n").unwrap();
    let owner = service.cgroups.thread_id_for_pid(child);
    let (row, _) = thread_activity(&service, None);
    {
        let _pass = sys::cleanup_pass();
        service.end_thread_slot("thread", "on Stop", &mut log);
    }
    until(|| {
        service.harvest_reaped_orphans();
        sys::pid_is_dead(parent)
    });
    let survived = !exit.has_exited() && sys::process_state(child).is_some_and(|s| !matches!(s, 'T' | 't' | 'Z'));
    if !exit.has_exited() {
        exit.terminate(true).unwrap();
    }
    until(|| {
        service.harvest_reaped_orphans();
        sys::pid_is_dead(child)
    });
    let stopped = fs::read(group.join("cgroup.kill")).unwrap();
    fs::remove_dir_all(dir).unwrap();
    assert_eq!(owner.as_deref(), destination);
    assert!(row.processes.iter().all(|p| p.pid != child));
    assert_eq!(stopped, b"1\n");
    assert!(survived, "Stop reached a command in a different thread's control group");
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
    assert_eq!(
        service.classify_sender(peer(parent)),
        RequestSender::Thread("thread".into())
    );
    let pass = sys::cleanup_pass();
    let child = fork_after_scan(&dir, parent);
    let connected = peer(child);
    service.end_thread_slot("thread", "on Stop", &mut log);
    let sender = service.classify_sender(connected);
    let person = service.classify_sender(peer(std::process::id()));
    drop(pass);
    check_reaped(&mut service, &mut log, parent, child);
    assert_eq!(sender, RequestSender::Thread("thread".into()));
    assert_eq!(person, RequestSender::Person);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn one_cleanup_pass_never_classes_a_held_child_in_a_new_session_as_the_person() {
    if !sys::in_reaper_test() {
        return;
    }
    sys::disable_child_lists_for_test();
    let (mut service, dir) = test_service("held-session");
    let mut log = Log::open(dir.join("lever.log")).unwrap();
    prepare_lazy_harness(&mut service, &dir, &mut log, FORK);
    let (parent, placed) = launch(&mut service, &dir);
    assert!(!placed);
    let child = fork_after_scan(&dir, parent);
    let connected = peer(child);
    sys::take_process_scans_for_test();
    let pass = sys::cleanup_pass();
    service.end_thread_slot("thread", "on Stop", &mut log);
    let sender = service.classify_sender(connected);
    drop(pass);
    check_reaped(&mut service, &mut log, parent, child);
    assert_eq!(sender, RequestSender::Thread("thread".into()));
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
    let tree = sys::HeldTree::begin(pid, sys::start_time(pid).unwrap(), &[], |_| true).unwrap();
    service.harnesses.held_kills.push(tree);
    drop(pass);
    let other = pending_exit(&mut service, &dir);
    until(|| {
        service.advance_departures(&mut log);
        service.harnesses.held_kills.is_empty()
    });
    let _ = first.wait();
    check_exit(&mut service, "other", other);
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
    check_exit(&mut service, "other", other);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn one_cleanup_pass_attributes_every_exit_before_forgetting_a_retired_group() {
    if !sys::in_reaper_test() {
        return;
    }
    let (mut service, dir) = test_service("final-exits");
    let children = detached_commands::<2>(&mut service, "other", "exit 17", &dir);
    service.cgroups.retire("other", None);
    for &child in &children {
        let pending = sys::PidFd::open(child).unwrap();
        until(|| pending.has_exited());
    }
    service.harvest_reaped_orphans();
    assert!(!service.cgroups.retired("other"));
    for child in children {
        check_exit(&mut service, "other", child);
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn one_cleanup_pass_keeps_a_survivor_when_the_harness_was_already_stopped() {
    if !sys::in_reaper_test() {
        return;
    }
    let (mut service, dir) = test_service("stopped-survivor");
    let mut log = Log::open(dir.join("lever.log")).unwrap();
    let script = r#"sleep 30 & echo $! > "$WORK/child"; exec sleep 30"#;
    prepare_lazy_harness(&mut service, &dir, &mut log, script);
    let (leader, placed) = launch(&mut service, &dir);
    assert!(!placed);
    until(|| sys::process_command(leader).as_deref() == Some("sleep"));
    let child = fs::read_to_string(dir.join("child")).unwrap().trim().parse().unwrap();
    until(|| sys::process_command(child).as_deref() == Some("sleep"));
    for pid in [leader, child] {
        sys::signal_pid(pid, libc::SIGSTOP);
        until(|| sys::process_state(pid) == Some('T'));
    }
    sys::REFUSE_SIGNALS_TO.set(Some(child));
    sys::take_process_scans_for_test();
    let pass = sys::cleanup_pass();
    service.end_thread_slot("thread", "on Stop", &mut log);
    drop(pass);
    let immediate = service.harnesses.held_kills.is_empty();
    assert!(sys::take_process_scans_for_test() <= 1);
    finish(&mut service, &mut log);
    let count = service.retirement("thread").confirmed().and_then(|(_, count)| count);
    let workers = service.cgroups.earlier_members("thread", None, &[]).pids;
    let stoppable = service.stop_process_group("thread");
    let (row, _) = thread_activity(&service, None);
    sys::REFUSE_SIGNALS_TO.set(None);
    sys::signal_pid(child, libc::SIGKILL);
    until(|| {
        service.harvest_reaped_orphans();
        sys::pid_is_dead(child) && sys::pid_is_dead(leader)
    });
    assert_eq!(count, Some(1), "immediate cleanup: {immediate}");
    assert_eq!(workers, [child]);
    assert!(stoppable);
    assert!(row.retired && row.can_stop());
    assert_eq!(
        row.processes.iter().map(|process| process.pid).collect::<Vec<_>>(),
        [child]
    );
    assert!(!service.cgroups.group_may_remain("thread"));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn one_cleanup_pass_activity_keeps_work_visible_until_the_pending_stop_finishes() {
    if !sys::in_reaper_test() {
        return;
    }
    sys::disable_child_lists_for_test();
    let (mut service, dir) = test_service("pending-activity");
    let mut log = Log::open(dir.join("lever.log")).unwrap();
    prepare_lazy_harness(&mut service, &dir, &mut log, FORK);
    let (parent, placed) = launch(&mut service, &dir);
    assert!(!placed);
    let child = fork_after_scan(&dir, parent);
    let pass = sys::cleanup_pass();
    service.end_thread_slot("thread", "on Stop", &mut log);
    drop(pass);
    let held = service.harnesses.held_kills.len();
    let (row, _) = thread_activity(&service, None);
    let next = service.cgroups.prepare_work("thread", Some("trip"), None);
    sys::take_process_scans_for_test();
    finish(&mut service, &mut log);
    until(|| {
        service.harvest_reaped_orphans();
        sys::pid_is_dead(parent) && sys::pid_is_dead(child)
    });
    service.cgroups.prepare_work("thread", Some("trip"), None).unwrap();
    let (after, _) = thread_activity(&service, Some("trip"));
    fs::remove_dir_all(dir).unwrap();
    assert_eq!(held, 1);
    assert_eq!(next.unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
    assert_eq!(row.processes.len(), 2, "{row:?}");
    assert!(row.processes.iter().any(|p| p.pid == child));
    assert!(
        row.processes
            .iter()
            .any(|p| p.pid == parent && p.role == crowbar_protocol::lever::ProcessRole::Harness)
    );
    assert!(after.processes.is_empty());
}

#[test]
fn one_cleanup_pass_never_reports_the_stopped_harness_as_a_command_exit() {
    if !sys::in_reaper_test() {
        return;
    }
    sys::disable_child_lists_for_test();
    let (mut service, dir) = test_service("harness-exit");
    let mut log = Log::open(dir.join("lever.log")).unwrap();
    prepare_lazy_harness(&mut service, &dir, &mut log, "exec sleep 30");
    let (pid, placed) = launch(&mut service, &dir);
    assert!(!placed);
    stop_before_next_turn(&mut service, &mut log, pid);
    let request = serde_json::json!({"on":"process_exited", "pid":pid, "timeout_ms":0});
    let reply = service
        .handle_mcp_wait_tool(1, "thread", 2, None, &request)
        .reply
        .unwrap();
    assert!(matches!(reply.as_reply(), Some(Reply::McpResult { ok: false, .. })));
    assert!(!service.cgroups.group_may_remain("thread"));
    assert!(!service.cgroups.retired("thread"));
    service.cgroups.prepare_work("thread", Some("trip"), None).unwrap();
    fs::remove_dir_all(dir).unwrap();
}

fn stop_before_next_turn(service: &mut Service, log: &mut Log, pid: u32) {
    sys::take_process_scans_for_test();
    let pass = sys::cleanup_pass();
    service.end_thread_slot("thread", "on Stop", log);
    drop(pass);
    assert!(sys::take_process_scans_for_test() <= 1);
    assert_eq!(service.harnesses.held_kills.len(), 1);
    service.prime_turn_waits("thread");
    assert!(sys::take_process_scans_for_test() <= 1);
    finish(service, log);
    until(|| {
        service.harvest_reaped_orphans();
        sys::pid_is_dead(pid)
    });
}

#[test]
fn one_cleanup_pass_keeps_a_late_command_exit_out_of_the_next_turn() {
    if !sys::in_reaper_test() {
        return;
    }
    sys::disable_child_lists_for_test();
    let (mut service, dir) = test_service("late-command-exit");
    let mut log = Log::open(dir.join("lever.log")).unwrap();
    let script = r#"sh -c 'while [ ! -e "$WORK/release" ]; do sleep 0.01; done; exit 17' &
echo $! > "$WORK/command"
exec sleep 30"#;
    prepare_lazy_harness(&mut service, &dir, &mut log, script);
    let (pid, placed) = launch(&mut service, &dir);
    assert!(!placed);
    until(|| sys::process_command(pid).as_deref() == Some("sleep"));
    let child = fs::read_to_string(dir.join("command")).unwrap().trim().parse().unwrap();
    let pending = sys::PidFd::open(child).unwrap();
    fs::write(dir.join("release"), "").unwrap();
    until(|| pending.has_exited());
    stop_before_next_turn(&mut service, &mut log, pid);
    until(|| {
        service.harvest_reaped_orphans();
        sys::pid_is_dead(child)
    });
    check_no_turn_exit(&mut service, "sh");
    check_exit(&mut service, "thread", child);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn one_cleanup_pass_keeps_a_stop_killed_command_out_of_the_next_turn() {
    if !sys::in_reaper_test() {
        return;
    }
    sys::disable_child_lists_for_test();
    let (mut service, dir) = test_service("killed-command-exit");
    let mut log = Log::open(dir.join("lever.log")).unwrap();
    let [pid] = detached_commands(&mut service, "thread", "exec sleep 30", &dir);
    until(|| sys::process_command(pid).as_deref() == Some("sleep"));
    stop_before_next_turn(&mut service, &mut log, pid);
    check_no_turn_exit(&mut service, "sleep");
    let request = serde_json::json!({"on":"process_exited", "pid":pid, "timeout_ms":0});
    let reply = service
        .handle_mcp_wait_tool(1, "thread", 2, None, &request)
        .reply
        .unwrap();
    let Some(Reply::McpResult { ok: true, text, .. }) = reply.as_reply() else {
        panic!("expected a wait reply");
    };
    let event: serde_json::Value = serde_json::from_str(text).unwrap();
    assert_eq!(event["process"]["pid"], pid);
    assert_eq!(event["process"]["signal"], libc::SIGKILL);
    fs::remove_dir_all(dir).unwrap();
}

fn check_no_turn_exit(service: &mut Service, name: &str) {
    for command in [Some(name), None] {
        let request = serde_json::json!({"on":"process_exited", "command":command, "timeout_ms":0});
        let reply = service
            .handle_mcp_wait_tool(1, "thread", 2, None, &request)
            .reply
            .unwrap();
        let Some(Reply::McpResult { ok, text, .. }) = reply.as_reply() else {
            panic!("expected a wait reply");
        };
        assert!(*ok, "{text}");
        let event: serde_json::Value = serde_json::from_str(text).unwrap();
        assert_eq!(event["timed_out"], true, "{event}");
    }
}

#[test]
fn one_cleanup_pass_keeps_both_exits_when_their_harness_crashes() {
    if !sys::in_reaper_test() {
        return;
    }
    let (mut service, dir) = test_service("crash-exits");
    let mut log = Log::open(dir.join("lever.log")).unwrap();
    let script = r#"for i in 1 2; do
    sh -c 'while [ ! -e "$WORK/adopted" ]; do sleep 0.01; done; exit 17' &
    echo $! >> "$WORK/children"
done
exit 1"#;
    prepare_lazy_harness(&mut service, &dir, &mut log, script);
    let (parent, placed) = launch(&mut service, &dir);
    assert!(!placed);
    let parent_exit = sys::PidFd::open(parent).unwrap();
    until(|| parent_exit.has_exited());
    fs::write(dir.join("adopted"), "").unwrap();
    let children: Vec<u32> = fs::read_to_string(dir.join("children"))
        .unwrap()
        .lines()
        .map(|line| line.parse().unwrap())
        .collect();
    assert_eq!(children.len(), 2);
    for &child in &children {
        let pending = sys::PidFd::open(child).unwrap();
        until(|| pending.has_exited());
    }
    sys::take_process_scans_for_test();
    service.reap_harnesses(&mut log);
    assert!(sys::take_process_scans_for_test() <= 1);
    assert!(service.thread_harness("thread").is_none());
    for child in children {
        check_exit(&mut service, "thread", child);
    }
    fs::remove_dir_all(dir).unwrap();
}

fn pending_exit(service: &mut Service, dir: &Path) -> u32 {
    let [other] = detached_commands(service, "other", "exit 17", dir);
    let pending = sys::PidFd::open(other).unwrap();
    until(|| pending.has_exited());
    other
}

fn check_exit(service: &mut Service, thread: &str, other: u32) {
    let request = serde_json::json!({"on":"process_exited", "pid":other, "timeout_ms":0});
    let reply = service
        .handle_mcp_wait_tool(1, thread, 1, None, &request)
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

#[test]
fn one_cleanup_pass_disowns_a_group_reused_outside_lever_before_its_new_leader_exits() {
    if !sys::in_reaper_test() {
        return;
    }
    for retired in [false, true] {
        let (mut service, dir) = test_service("reused-outside");
        let mut leader = group_child(0);
        let group = leader.id();
        let old = (group, sys::start_time(group).unwrap() - 1);
        let mut worker = group_child(group);
        service.cgroups.record_fallback_process("earlier", old.0, old.1);
        if retired {
            service.cgroups.retire("earlier", None);
        }
        service.harvest_reaped_orphans();
        let kept = service.cgroups.tracks_fallback("earlier", old);
        assert!(leader.wait().unwrap().success());
        let claimed = service.cgroups.claim_fallback(worker.id(), old);
        let visible = service.cgroups.thread_child_pids("earlier", None, &[]);
        assert!(worker.wait().unwrap().success());
        fs::remove_dir_all(dir).unwrap();
        assert!(
            !kept && !claimed && visible.is_empty(),
            "retired={retired} kept={kept} claimed={claimed} visible={visible:?}"
        );
        assert!(!service.cgroups.retired("earlier"));
    }
}

#[test]
fn one_cleanup_pass_a_zombie_leader_still_identifies_its_workers_at_registration() {
    if !sys::in_reaper_test() {
        return;
    }
    let mut leader = group_child(0);
    let group = leader.id();
    let birth = sys::start_time(group).unwrap();
    let mut worker = group_child(group);
    let exit = sys::PidFd::open(group).unwrap();
    drop(leader.stdin.take());
    until(|| exit.has_exited());
    let mut groups = crate::cgroup::CgroupManager::disabled();
    groups.record_fallback_process("book", group, birth);
    assert!(leader.wait().unwrap().success());
    let owner = groups.thread_id_for_pid(worker.id());
    let visible = groups.thread_child_pids("book", None, &[]);
    assert!(worker.wait().unwrap().success());
    assert_eq!(owner.as_deref(), Some("book"));
    assert_eq!(visible, [worker.id()]);
}

#[test]
fn one_cleanup_pass_a_live_harness_keeps_project_usage_unknown_without_a_start_time() {
    if !sys::in_reaper_test() {
        return;
    }
    for known in [true, false] {
        let (mut service, dir) = test_service("unreadable-start");
        let mut log = Log::open(dir.join("lever.log")).unwrap();
        prepare_fallback_projects(&mut service, &dir, &mut log);
        let mut live = sys::spawn_harness("cat", &[], &[], &[]).unwrap();
        let mut stub = StubHarness::new(None).0;
        stub.pid = Some(live.id());
        let birth = if known { sys::start_time(live.id()).unwrap() } else { 0 };
        stub.started = Some(birth);
        let key = HarnessKey::Thread("thread".into());
        service
            .harnesses
            .slots
            .insert(key.clone(), managed("instance", stub, false, false));
        service.sync_fallback_pid(&key);
        let state = |service: &Service| {
            (
                service.cgroups.tracks_fallback("thread", (live.id(), birth)),
                service.cgroups.resources("book", None).cpu_ms,
            )
        };
        let before = state(&service);
        service.harvest_reaped_orphans();
        let after = state(&service);
        drop(live.stdin.take());
        live.wait().unwrap();
        fs::remove_dir_all(dir).unwrap();
        assert_eq!(before, (true, None), "known start time: {known}");
        assert_eq!(after, before, "known start time: {known}");
    }
}

#[test]
fn one_cleanup_pass_a_reaped_session_number_cannot_identify_a_private_group() {
    if !sys::in_reaper_test() {
        return;
    }
    let (mut service, dir) = test_service("private-group");
    let [worker] = detached_commands(
        &mut service,
        "current",
        r#"while [ ! -e "$WORK/finish" ]; do sleep 0.01; done; exit 17"#,
        &dir,
    );
    let process = sys::LiveProcess::read(worker).unwrap();
    assert_eq!(process.group, process.session);
    assert!(sys::pid_is_dead(process.group));
    let old = (process.group, process.started - 1);
    let mut prior = crate::cgroup::CgroupManager::disabled();
    prior.prepare_work("earlier", Some("book"), None).unwrap();
    prior.record_fallback_process("earlier", old.0, old.1);
    let owner = prior.thread_id_for_pid(worker);
    let listed = prior.thread_child_pids("earlier", None, &[]);
    let watching = prior.pid_belongs_to_thread("earlier", worker, None, &[]);
    let selected = prior.claim_fallback(worker, old);
    prior.retire("earlier", None);
    let protected = prior.copy_in_use("earlier", None, &[]);
    let blocked = prior.needs_new_group("earlier", Some("trip"), Default::default);
    let current = service.cgroups.thread_id_for_pid(worker);
    prior.kill_thread_group("earlier", &[]);
    sys::kill_process_group(old.0, old.1, &[]);
    sys::kill_all_of_harness(old.0, old.1, &[]);
    fs::write(dir.join("finish"), "").unwrap();
    until(|| {
        service.harvest_reaped_orphans();
        sys::pid_is_dead(worker)
    });
    assert_eq!(current.as_deref(), Some("current"));
    assert_eq!((owner, listed, watching, selected), (None, vec![], false, false));
    assert!(protected && blocked);
    check_exit(&mut service, "current", worker);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn one_cleanup_pass_keeps_the_unseen_fork_of_a_moved_command_across_its_exit() {
    if !sys::in_reaper_test() {
        return;
    }
    for mode in ["session", "group", "adopted", "stop", "partial", "foreign", "cached"] {
        unseen_fork(mode, ReplacementTiming::None);
    }
}

#[test]
fn one_cleanup_pass_keeps_unresolved_work_when_a_replacement_starts_before_or_after_the_exit() {
    if !sys::in_reaper_test() {
        return;
    }
    unseen_fork("group", ReplacementTiming::BeforeExit);
    unseen_fork("group", ReplacementTiming::AfterExit);
    unseen_fork("partial", ReplacementTiming::BeforeExit);
}

#[test]
fn one_cleanup_pass_keeps_the_unseen_fork_of_a_known_child_after_its_group_leader_exits() {
    if !sys::in_reaper_test() {
        return;
    }
    for mode in ["child-group", "child-session"] {
        unseen_fork(mode, ReplacementTiming::None);
    }
}

#[test]
fn one_cleanup_pass_reports_an_unseen_adopted_childs_exit_while_the_moved_command_is_alive() {
    if !sys::in_reaper_test() {
        return;
    }
    unseen_fork("adopted-exit", ReplacementTiming::None);
}

enum ReplacementTiming {
    None,
    BeforeExit,
    AfterExit,
}

fn start_moved_fork(
    service: &mut Service,
    mode: &str,
    program: &str,
) -> (
    std::process::Child,
    u32,
    std::process::ChildStdin,
    impl FnMut() -> u32 + use<>,
) {
    let mut harness = sys::spawn_harness(
        "python3",
        &["-I".into(), "-c".into(), program.into(), mode.into()],
        &[],
        &[],
    )
    .unwrap();
    let leader = harness.id();
    let started = sys::start_time(leader).unwrap();
    service.cgroups.record_fallback_process("thread", leader, started);
    let mut lines = BufReader::new(harness.stdout.take().unwrap()).lines();
    let mut read_pid = move || lines.next().unwrap().unwrap().parse::<u32>().unwrap();
    let input = harness.stdin.take().unwrap();
    let worker = read_pid();
    let id = (worker, sys::start_time(worker).unwrap());
    assert!(
        !service
            .cgroups
            .needs_new_group("thread", Some("trip"), || crate::cgroup::ProcessOwners {
                commands: std::collections::HashMap::from([(id, (1, None))]),
                ..Default::default()
            })
    );
    (harness, worker, input, read_pid)
}

#[test]
fn one_cleanup_pass_a_second_project_move_keeps_a_fork_before_the_exit_is_collected() {
    if !sys::in_reaper_test() {
        return;
    }
    for mode in ["session", "group"] {
        for during_scan in [false, true] {
            let states = ["harness", "lever"].map(|reaper| second_move_before_exit(reaper, mode, during_scan));
            assert_eq!(
                states,
                [(true, true, true, None); 2],
                "{mode} during scan: {during_scan}"
            );
        }
    }
}

fn second_move_before_exit(reaper: &'static str, mode: &str, during_scan: bool) -> (bool, bool, bool, Option<u64>) {
    let StubServiceHarness { mut service, dir, .. } = test_service_with_stub_factory("move-before-exit");
    let mut log = Log::open(dir.join("lever.log")).unwrap();
    service
        .store
        .create_discovered_thread("thread", "Index", "/tmp", "inst-1", "Stub", "book", "ask-first", 1, 1)
        .unwrap();
    prepare_fallback_projects(&mut service, &dir, &mut log);
    let program = r#"import os, signal, sys
ready, release = os.pipe()
first = os.fork()
if first:
    signal.alarm(30)
    if not os.fork():
        signal.alarm(30)
        os.setpgid(0, 0)
        os.write(release, str(os.getpid()).encode())
        signal.pause()
    os.waitpid(first, 0)
    signal.pause()
if sys.argv[1].startswith("lever") and os.fork():
    os._exit(0)
signal.alarm(30)
os.setpgid(0, 0)
peer = int(os.read(ready, 32))
print(os.getpid(), flush=True)
print(peer, flush=True)
input()
if os.fork():
    os._exit(0)
signal.alarm(30)
if sys.argv[1].endswith("session"):
    os.setsid()
else:
    os.setpgid(0, 0)
print(os.getpid(), flush=True)
signal.pause()
"#;
    let (mut harness, worker, mut input, mut read_pid) =
        start_moved_fork(&mut service, &format!("{reaper}-{mode}"), program);
    let peer = sys::PidFd::open(read_pid()).unwrap();
    let key = HarnessKey::Thread("thread".into());
    let mut stub = StubHarness::new(None).0;
    stub.pid = Some(harness.id());
    stub.started = Some(sys::start_time(harness.id()).unwrap());
    service
        .harnesses
        .slots
        .insert(key.clone(), managed("inst-1", stub, false, false));
    service.harvest_reaped_orphans();
    let (send, child) = std::sync::mpsc::channel();
    let mut fork = move || {
        std::io::Write::write_all(&mut input, b"\n").unwrap();
        send.send(sys::PidFd::open(read_pid()).unwrap()).unwrap();
        until(|| {
            if reaper == "harness" {
                sys::pid_is_dead(worker)
            } else {
                sys::process_state(worker) == Some('Z')
            }
        });
    };
    if during_scan {
        sys::AFTER_HARNESS_SCAN.set(Some(Box::new(fork)));
    } else {
        fork();
    }
    let _ = service.ensure_harness(key.clone(), "inst-1", &mut log);
    assert!(sys::AFTER_HARNESS_SCAN.take().is_none());
    let child = child.try_recv().unwrap();
    service.harvest_reaped_orphans();
    if mode == "group" {
        service.harnesses.slots.remove(&key);
        service.cgroups.retire("thread", Some(harness.id()));
        harness.kill().unwrap();
        harness.wait().unwrap();
        service.frames_on_wake(&mut log);
        assert!(!service.stop_process_group("thread"));
    }
    let reserved = service.processes_using_copy("thread");
    let (row, _) = thread_activity(&service, Some("trip"));
    let cpu = service.cgroups.resources("book", None).cpu_ms;
    assert!(!child.has_exited());
    assert_eq!(service.cgroups.thread_id_for_pid(child.pid()), None);
    if mode == "session" {
        service.harnesses.slots.remove(&key);
        harness.kill().unwrap();
        harness.wait().unwrap();
    }
    child.terminate(true).unwrap();
    assert!(reap_stopped_command(&mut service, child));
    assert!(!service.processes_using_copy("thread"));
    assert!(!peer.has_exited());
    peer.terminate(true).unwrap();
    assert!(reap_stopped_command(&mut service, peer));
    fs::remove_dir_all(dir).unwrap();
    (reserved, row.retired, row.working, cpu)
}

#[test]
fn one_cleanup_pass_keeps_a_moved_survivor_visible_while_the_harness_lives() {
    if !sys::in_reaper_test() {
        return;
    }
    let (mut service, dir) = test_service("live-moved-survivor");
    let mut log = Log::open(dir.join("lever.log")).unwrap();
    prepare_fallback_projects(&mut service, &dir, &mut log);
    let program = r#"import os, signal, sys
ready, release = os.pipe()
worker = os.fork()
signal.alarm(30)
if worker:
    if not os.fork():
        signal.alarm(30)
        os.setpgid(0, 0)
        os.write(release, str(os.getpid()).encode())
        signal.pause()
    os.waitpid(worker, 0)
    signal.pause()
os.setpgid(0, 0)
peer = int(os.read(ready, 32))
print(os.getpid(), flush=True)
print(peer, flush=True)
input()
if os.fork():
    os._exit(0)
signal.alarm(30)
os.setsid()
print(os.getpid(), flush=True)
signal.pause()
"#;
    let (mut harness, worker, mut input, mut read_pid) = start_moved_fork(&mut service, "session", program);
    let peer = sys::PidFd::open(read_pid()).unwrap();
    std::io::Write::write_all(&mut input, b"\n").unwrap();
    let child = sys::PidFd::open(read_pid()).unwrap();
    until(|| sys::pid_is_dead(worker));
    service.frames_on_wake(&mut log);

    let used = service.processes_using_copy("thread");
    let (row, _) = thread_activity(&service, Some("trip"));
    assert!(used, "the moved survivor keeps the copy reserved");
    assert!(row.working, "the moved survivor remains visible");
    assert!(
        service.processes_block_end_wait("thread"),
        "the moved survivor blocks end wait"
    );

    service.cgroups.retire("thread", Some(harness.id()));
    service.kill_thread_group("thread", &[]);
    harness.kill().unwrap();
    harness.wait().unwrap();
    service.frames_on_wake(&mut log);
    let _ = reap_stopped_command(&mut service, child);
    if !peer.has_exited() {
        peer.terminate(true).unwrap();
        assert!(reap_stopped_command(&mut service, peer));
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn one_cleanup_pass_keeps_an_adopted_group_when_the_harness_reaps_the_moved_command() {
    if sys::in_reaper_test() {
        harness_reaps_command("group", true);
        harness_reaps_command("group", false);
    }
}

#[test]
fn one_cleanup_pass_keeps_an_adopted_session_when_the_harness_reaps_the_moved_command() {
    if sys::in_reaper_test() {
        harness_reaps_command("session", true);
        harness_reaps_command("session", false);
    }
}

fn harness_reaps_command(mode: &str, inspect_first: bool) {
    let (mut service, dir) = test_service("harness-reap");
    let mut log = Log::open(dir.join("lever.log")).unwrap();
    prepare_fallback_projects(&mut service, &dir, &mut log);
    let program = r#"import os, signal, sys
ready, release = os.pipe()
worker = os.fork()
signal.alarm(30)
if worker:
    if not os.fork():
        signal.alarm(30)
        os.setpgid(0, 0)
        os.write(release, str(os.getpid()).encode())
        signal.pause()
    os.waitpid(worker, 0)
    signal.pause()
os.setpgid(0, 0)
peer = int(os.read(ready, 32))
print(os.getpid(), flush=True)
print(peer, flush=True)
input()
if os.fork():
    os._exit(0)
signal.alarm(30)
if sys.argv[1] == "session":
    os.setsid()
else:
    os.setpgid(0, 0)
print(os.getpid(), flush=True)
signal.pause()
"#;
    let (mut harness, worker, mut input, mut read_pid) = start_moved_fork(&mut service, mode, program);
    let peer = sys::PidFd::open(read_pid()).unwrap();
    let mut command = std::process::Command::new("cat");
    command.stdin(std::process::Stdio::piped());
    let mut helper = sys::WorkerChild::spawn(command).unwrap();
    std::io::Write::write_all(&mut input, b"\n").unwrap();
    let child = sys::PidFd::open(read_pid()).unwrap();
    until(|| sys::pid_is_dead(worker));
    let (parent, group, session) = sys::parent_group_session(child.pid()).unwrap();
    assert_eq!((parent, group), (std::process::id(), child.pid()));
    assert_eq!(session == child.pid(), mode == "session");
    if inspect_first {
        thread_activity(&service, Some("trip"));
        service.frames_on_wake(&mut log);
    }
    service.cgroups.retire("thread", Some(harness.id()));
    harness.kill().unwrap();
    harness.wait().unwrap();
    service.frames_on_wake(&mut log);
    let used = service.processes_using_copy("thread");
    let (row, _) = thread_activity(&service, Some("trip"));
    let cpu = service.cgroups.resources("book", None).cpu_ms;
    assert_eq!(service.cgroups.thread_id_for_pid(child.pid()), None);
    assert!(!service.stop_process_group("thread"));
    service.kill_thread_group("thread", &[]);
    assert!(!reap_stopped_command(&mut service, child));
    assert!(!service.processes_using_copy("thread"));
    assert_eq!(service.cgroups.resources("book", None).cpu_ms, Some(5));
    assert!(helper.child().try_wait().unwrap().is_none());
    assert!(!peer.has_exited());
    peer.terminate(true).unwrap();
    assert!(reap_stopped_command(&mut service, peer));
    fs::remove_dir_all(dir).unwrap();
    assert_eq!(
        (used, row.retired, row.working, cpu),
        (true, true, true, None),
        "{mode} {inspect_first}"
    );
}

fn moved_fork_worker(
    service: &mut Service,
    log: &mut Log,
    mode: &str,
    program: &str,
) -> (u32, std::process::ChildStdin, impl FnMut() -> u32 + use<>) {
    let (mut harness, worker, input, read_pid) = start_moved_fork(service, mode, program);
    let leader = harness.id();
    let started = sys::start_time(leader).unwrap();
    service.cgroups.retire("thread", Some(leader));
    harness.kill().unwrap();
    harness.wait().unwrap();
    service.frames_on_wake(log);
    if matches!(mode, "original-stay" | "original-split") {
        assert_eq!(sys::process_group(worker), Some(leader));
        assert!(service.cgroups.tracks_fallback("thread", (leader, started)));
        assert!(service.cgroups.group_current((leader, started)).unwrap());
    }
    (worker, input, read_pid)
}

#[test]
fn one_cleanup_pass_keeps_a_grandchild_forked_after_the_scan_saw_its_session_leader_exit() {
    if !sys::in_reaper_test() {
        return;
    }
    unseen_fork("cached-middle", ReplacementTiming::None);
}

#[test]
fn one_cleanup_pass_protects_a_late_fork_in_a_new_group_without_claiming_its_session_peers() {
    if !sys::in_reaper_test() {
        return;
    }
    for mode in ["split-group", "split-session"] {
        unseen_fork(mode, ReplacementTiming::None);
    }
}

#[test]
fn one_cleanup_pass_stops_a_late_fork_only_if_it_stays_in_the_registered_group() {
    if !sys::in_reaper_test() {
        return;
    }
    for mode in ["original-stay", "original-split"] {
        unseen_fork(mode, ReplacementTiming::None);
    }
}

#[test]
fn one_cleanup_pass_keeps_a_late_fork_in_another_group_after_its_wrappers_exit() {
    if !sys::in_reaper_test() {
        return;
    }
    for mode in ["wrapped-session", "wrapped-group"] {
        unseen_fork(mode, ReplacementTiming::None);
    }
}

#[test]
fn one_cleanup_pass_a_late_fork_can_start_its_own_session_before_the_exit_is_observed() {
    if sys::in_reaper_test() {
        for mode in ["new-session", "group-new-session", "cached-new-session"] {
            unseen_fork(mode, ReplacementTiming::None);
        }
    }
}

fn unseen_fork(mode: &str, timing: ReplacementTiming) {
    let (mut service, dir) = test_service("unseen-fork");
    let mut log = Log::open(dir.join("lever.log")).unwrap();
    prepare_fallback_projects(&mut service, &dir, &mut log);
    let program = r#"import os, signal, sys
mode = sys.argv[1]
adopt = mode in ("adopted", "stop", "adopted-exit")
r, w = os.pipe()
peer_fork, request = os.pipe()
worker = os.fork()
if worker == 0:
    signal.alarm(30)
    if mode in ("group", "child-group", "split-group", "wrapped-group", "group-new-session"):
        os.setpgid(0, 0)
    elif mode not in ("original-stay", "original-split"):
        os.setsid()
    os.write(w, b"1")
    input()
    if mode == "cached-middle":
        if os.fork():
            os._exit(0)
        signal.alarm(30)
        os.setpgid(0, 0)
        print(os.getpid(), flush=True)
        input()
    if mode in ("child-group", "child-session", "split-group", "split-session", "wrapped-session"):
        released, hold = os.pipe()
        middle = os.fork()
        if middle:
            print(middle, flush=True)
            input()
            os._exit(0)
        signal.alarm(30)
        os.close(hold)
        os.read(released, 1)
        input()
    if mode == "wrapped-group":
        os.write(request, b"1")
        os.read(r, 1)
    wrappers = {"wrapped-group": 1, "wrapped-session": 2}.get(mode, 0)
    for depth in range(wrappers):
        if os.fork():
            if depth == 0:
                os.read(r, 1)
                os._exit(0)
            signal.pause()
        signal.alarm(30)
        print(os.getpid(), flush=True)
    child = os.fork()
    if child == 0:
        if adopt and os.fork():
            os._exit(0)
        if mode.endswith("new-session"):
            os.setsid()
        elif mode not in ("original-stay", "group", "child-group", "child-session", "cached-middle"):
            os.setpgid(0, 0)
        signal.alarm(30)
        print(os.getpid(), flush=True)
        if wrappers:
            os.write(w, b"4")
        if mode == "adopted-exit":
            os._exit(17)
        signal.pause()
    if wrappers:
        signal.pause()
    if adopt:
        os.waitpid(child, 0)
        input()
    os._exit(0)
os.read(r, 1)
if mode in ("original-stay", "original-split", "split-group", "wrapped-group"):
    peer = os.fork()
    if peer == 0:
        signal.alarm(30)
        os.setpgid(0, 0)
        os.write(w, b"2")
        if mode == "wrapped-group":
            os.read(peer_fork, 1)
            if os.fork() == 0:
                signal.alarm(30)
                os.setpgid(0, 0)
                print(os.getpid(), flush=True)
                os.write(w, b"3")
        signal.pause()
    os.read(r, 1)
print(worker, flush=True)
if mode in ("original-stay", "original-split", "split-group", "wrapped-group"):
    print(peer, flush=True)
os.close(w)
os.read(r, 1)
"#;
    let (worker, mut input, mut read_pid) = moved_fork_worker(&mut service, &mut log, mode, program);
    let peer = matches!(
        mode,
        "original-stay" | "original-split" | "split-group" | "wrapped-group"
    )
    .then(|| sys::PidFd::open(read_pid()).unwrap());
    let replace = |service: &mut Service| {
        service.cgroups.prepare_work("thread", Some("trip"), None).unwrap();
        assert!(service.cgroups.retired("thread"));
        service.cgroups.retire("thread", None);
        idle_replacement(service)
    };
    let mut replacement = matches!(timing, ReplacementTiming::BeforeExit).then(|| replace(&mut service));
    let mut other = mode.ends_with("new-session").then(|| {
        let mut command = std::process::Command::new("cat");
        command.stdin(std::process::Stdio::piped());
        sys::WorkerChild::spawn(command).unwrap()
    });
    let intermediary = (mode == "cached-middle").then(|| {
        std::io::Write::write_all(&mut input, b"\n").unwrap();
        let middle = read_pid();
        until(|| sys::process_state(worker) == Some('Z'));
        middle
    });
    let stale = matches!(mode, "cached" | "cached-middle" | "cached-new-session").then(|| {
        sys::disable_child_lists_for_test();
        let pass = sys::cleanup_pass();
        sys::descendants(std::process::id());
        pass
    });
    std::io::Write::write_all(&mut input, b"\n").unwrap();
    let worker = if matches!(
        mode,
        "child-group" | "child-session" | "split-group" | "split-session" | "wrapped-session"
    ) {
        let middle = read_pid();
        assert_eq!(service.cgroups.thread_id_for_pid(middle).as_deref(), Some("thread"));
        std::io::Write::write_all(&mut input, b"\n").unwrap();
        until(|| sys::live_session(worker).is_none());
        service.frames_on_wake(&mut log);
        assert!(sys::pid_is_dead(worker));
        assert_eq!(service.cgroups.thread_id_for_pid(middle).as_deref(), Some("thread"));
        std::io::Write::write_all(&mut input, b"\n").unwrap();
        middle
    } else {
        worker
    };
    let peer_child = (mode == "wrapped-group").then(|| sys::PidFd::open(read_pid()).unwrap());
    let depth = match mode {
        "wrapped-group" => 1,
        "wrapped-session" => 2,
        _ => 0,
    };
    let wrappers: Vec<_> = (0..depth).map(|_| sys::PidFd::open(read_pid()).unwrap()).collect();
    let child = read_pid();
    if let Some(middle) = intermediary {
        until(|| sys::process_state(middle) == Some('Z'));
    }
    if mode == "adopted-exit" {
        until(|| {
            service.harvest_reaped_orphans();
            sys::pid_is_dead(child)
        });
        assert!(sys::live_session(worker).is_some());
        check_exit(&mut service, "thread", child);
        std::io::Write::write_all(&mut input, b"\n").unwrap();
        until(|| {
            service.harvest_reaped_orphans();
            sys::pid_is_dead(worker)
        });
        fs::remove_dir_all(dir).unwrap();
        return;
    }
    let threads = dir.join("groups/threads");
    let unavailable = dir.join("unavailable");
    if matches!(mode, "adopted" | "stop") {
        until(|| sys::parent_group_session(child).is_some_and(|(parent, _, _)| parent == std::process::id()));
    } else {
        until(|| sys::live_session(worker).is_none());
        if mode == "partial" {
            fs::rename(&threads, &unavailable).unwrap();
        }
        if mode == "foreign" {
            let other = service.cgroups.thread_dir("trip").unwrap();
            fs::write(other.join("cgroup.procs"), format!("{child}\n")).unwrap();
        }
        service.frames_on_wake(&mut log);
        assert!(sys::pid_is_dead(worker));
    }
    for wrapper in wrappers {
        assert_eq!(service.cgroups.thread_id_for_pid(wrapper.pid()), None);
        wrapper.terminate(true).unwrap();
        assert!(reap_stopped_command(&mut service, wrapper));
    }
    drop(stale);
    if matches!(timing, ReplacementTiming::AfterExit) {
        replacement = Some(replace(&mut service));
    }
    if replacement.is_some() {
        service.retired_child_exited("thread");
    }
    let fd = sys::PidFd::open(child).unwrap();
    if mode == "stop" {
        service.kill_thread_group("thread", &[]);
        assert!(reap_stopped_command(&mut service, fd));
        until(|| {
            service.harvest_reaped_orphans();
            sys::pid_is_dead(worker)
        });
        fs::remove_dir_all(dir).unwrap();
        return;
    }
    if mode == "partial" {
        assert!(service.processes_using_copy("thread"));
        assert!(service.retirement("thread").confirmed().is_none());
        let (row, _) = thread_activity(&service, Some("trip"));
        assert!(row.retired && row.working);
        assert_eq!(service.cgroups.thread_id_for_pid(child), None);
        let stoppable = service.stop_process_group("thread");
        if replacement.is_none() {
            service.kill_thread_group("thread", &[]);
        }
        fs::rename(&unavailable, &threads).unwrap();
        assert!(!fd.has_exited());
        assert!(!stoppable, "unreadable command owner");
    }
    let used = service.processes_using_copy("thread");
    let count = service.retirement("thread").confirmed().map(|(_, count)| count);
    let (row, _) = thread_activity(&service, Some("trip"));
    let owner = service.cgroups.thread_id_for_pid(child);
    let cpu = service.cgroups.resources("book", None).cpu_ms;
    let stoppable = service.stop_process_group("thread");
    if let Some(mut live) = replacement {
        assert!(live.wait().unwrap().success());
        service.harnesses.slots.remove(&HarnessKey::Thread("thread".into()));
    }
    service.kill_thread_group("thread", &[]);
    sys::take_process_scans_for_test();
    finish(&mut service, &mut log);
    let stopped = reap_stopped_command(&mut service, fd);
    until(|| {
        service.harvest_reaped_orphans();
        sys::pid_is_dead(worker)
    });
    let expected = match mode {
        "group" | "child-group" | "child-session" | "original-split" | "split-group" | "split-session"
        | "wrapped-group" | "wrapped-session" | "new-session" | "group-new-session" | "cached-new-session" => None,
        "foreign" => Some("trip"),
        _ => Some("thread"),
    };
    let proven = expected == Some("thread");
    assert_eq!(stoppable, proven, "{mode}");
    assert_eq!(owner.as_deref(), expected, "{mode}");
    assert_eq!(used, mode != "foreign", "{mode}");
    assert_eq!(row.retired, used, "{mode}");
    assert_eq!(row.working, expected.is_none(), "{mode}");
    assert_eq!(cpu, (!used).then_some(5), "{mode}");
    assert_eq!(
        count,
        match mode {
            _ if !proven => None,
            "adopted" => Some(Some(2)),
            _ => Some(Some(1)),
        },
        "{mode}"
    );
    let listed = row
        .processes
        .iter()
        .filter(|process| process.pid == child)
        .filter(|process| match mode {
            "original-stay" => process.project_unknown,
            _ => process.project.as_deref() == Some("book"),
        })
        .count();
    assert_eq!(listed, usize::from(proven), "{mode}");
    assert_eq!(stopped, proven, "{mode}");
    if let Some(worker) = other.as_mut() {
        assert!(worker.child().try_wait().unwrap().is_none());
    }
    assert!(!service.processes_using_copy("thread"), "{mode}");
    assert_eq!(service.cgroups.resources("book", None).cpu_ms, Some(5));
    for peer in peer.into_iter().chain(peer_child) {
        assert_eq!(service.cgroups.thread_id_for_pid(peer.pid()), None);
        assert!(!peer.has_exited());
        peer.terminate(true).unwrap();
        assert!(reap_stopped_command(&mut service, peer));
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn one_cleanup_pass_keeps_both_projects_uncertain_after_two_commands_leave_the_same_session() {
    if !sys::in_reaper_test() {
        return;
    }
    let (mut service, dir) = test_service("two-moves");
    let mut log = Log::open(dir.join("lever.log")).unwrap();
    prepare_fallback_projects(&mut service, &dir, &mut log);
    let program = r#"import os, signal
def worker():
    if os.fork():
        return False
    signal.alarm(30)
    os.setpgid(0, 0)
    print(os.getpid(), flush=True)
    return True
start, release = os.pipe()
if worker():
    os.read(start, 1)
    if worker():
        signal.pause()
    os._exit(0)
input()
if worker():
    signal.pause()
input()
os.write(release, b"1")
input()
"#;
    let mut harness = sys::spawn_harness("python3", &["-I".into(), "-c".into(), program.into()], &[], &[]).unwrap();
    let leader = harness.id();
    service
        .cgroups
        .record_fallback_process("thread", leader, sys::start_time(leader).unwrap());
    let mut lines = BufReader::new(harness.stdout.take().unwrap()).lines();
    let mut next_worker = || lines.next().unwrap().unwrap().parse::<u32>().unwrap();
    let mut input = harness.stdin.take().unwrap();
    let mut advance = || std::io::Write::write_all(&mut input, b"\n").unwrap();
    let mut move_thread = |pid, project| {
        let id = (pid, sys::start_time(pid).unwrap());
        assert!(
            !service
                .cgroups
                .needs_new_group("thread", Some(project), || crate::cgroup::ProcessOwners {
                    commands: std::collections::HashMap::from([(id, (1, None))]),
                    ..Default::default()
                })
        );
    };
    let first = next_worker();
    move_thread(first, "trip");
    advance();
    let second = sys::PidFd::open(next_worker()).unwrap();
    move_thread(second.pid(), "later");
    service.cgroups.retire("thread", Some(leader));
    advance();
    let child = sys::PidFd::open(next_worker()).unwrap();
    harness.kill().unwrap();
    harness.wait().unwrap();
    until(|| {
        service.harvest_reaped_orphans();
        sys::pid_is_dead(first)
    });
    let totals = |service: &Service| ["book", "trip"].map(|project| service.cgroups.resources(project, None).cpu_ms);
    let before = totals(&service);
    second.terminate(true).unwrap();
    assert!(reap_stopped_command(&mut service, second));
    let after = totals(&service);
    let reserved = service.processes_using_copy("thread");
    assert!(!child.has_exited());
    child.terminate(true).unwrap();
    assert!(reap_stopped_command(&mut service, child));
    assert_eq!(before, [None, None]);
    assert_eq!(after, [None, None]);
    assert!(reserved);
    assert_eq!(totals(&service), [Some(5), Some(5)]);
    assert!(!service.processes_using_copy("thread"));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn one_cleanup_pass_counts_the_live_sibling_of_an_exiting_adopted_command() {
    if !sys::in_reaper_test() {
        return;
    }
    let (mut service, dir) = test_service("adopted-sibling");
    let mut log = Log::open(dir.join("lever.log")).unwrap();
    prepare_fallback_projects(&mut service, &dir, &mut log);
    let program = r#"import os, signal
r, w = os.pipe()
worker = os.fork()
if worker == 0:
    signal.alarm(30)
    os.setsid()
    os.write(w, b"1")
    input()
    ready, hold = os.pipe()
    middle = os.fork()
    if middle == 0:
        if os.fork():
            os._exit(0)
        signal.alarm(30)
        os.close(hold)
        print(os.getpid(), flush=True)
        os.read(ready, 1)
        os._exit(17)
    os.waitpid(middle, 0)
    input()
    sibling = os.fork()
    if sibling == 0:
        signal.alarm(30)
        os.close(hold)
        print(os.getpid(), flush=True)
        signal.pause()
    os.close(hold)
    input()
    os.kill(sibling, signal.SIGKILL)
    os.waitpid(sibling, 0)
    input()
    os._exit(0)
os.read(r, 1)
print(worker, flush=True)
os.close(w)
os.read(r, 1)
"#;
    let (worker, mut input, mut read_pid) = moved_fork_worker(&mut service, &mut log, "sibling", program);
    let mut advance = || std::io::Write::write_all(&mut input, b"\n").unwrap();
    advance();
    let adopted = read_pid();
    until(|| sys::parent_group_session(adopted).is_some_and(|(parent, _, _)| parent == std::process::id()));
    advance();
    let sibling = read_pid();
    until(|| {
        service.harvest_reaped_orphans();
        sys::pid_is_dead(adopted)
    });
    let counts = |service: &Service| {
        let count = service.retirement("thread").confirmed().map(|(_, count)| count);
        let (row, _) = thread_activity(service, Some("trip"));
        (count, row.working, row.processes.len())
    };
    let both = counts(&service);
    advance();
    until(|| sys::pid_is_dead(sibling));
    let alone = counts(&service);
    advance();
    until(|| {
        service.harvest_reaped_orphans();
        sys::pid_is_dead(worker)
    });
    check_exit(&mut service, "thread", adopted);
    fs::remove_dir_all(dir).unwrap();
    assert_eq!(both, (Some(Some(2)), false, 2));
    assert_eq!(alone, (Some(Some(1)), false, 1));
}

#[test]
fn one_cleanup_pass_keeps_a_moved_commands_split_fork_after_the_harness_exits() {
    if sys::in_reaper_test() {
        surviving_generation("live");
    }
}

#[test]
fn one_cleanup_pass_keeps_the_next_generation_of_an_unresolved_group() {
    if sys::in_reaper_test() {
        surviving_generation("split");
    }
}

#[test]
fn one_cleanup_pass_keeps_a_split_fork_after_two_exits_in_the_original_group() {
    if sys::in_reaper_test() {
        surviving_generation("original");
    }
}

#[test]
fn one_cleanup_pass_keeps_a_split_fork_after_two_exits_in_a_leaderless_group() {
    if sys::in_reaper_test() {
        surviving_generation("leaderless");
    }
}

#[test]
fn one_cleanup_pass_keeps_a_split_fork_across_another_project_move() {
    if sys::in_reaper_test() {
        surviving_generation("move-original");
        surviving_generation("move-before-fork");
        surviving_generation("move-after-fork");
    }
}

#[test]
fn one_cleanup_pass_keeps_a_fork_that_regroups_after_another_project_move() {
    if sys::in_reaper_test() {
        surviving_generation("move-before-fork-regroup");
        surviving_generation("move-after-fork-regroup");
    }
}

#[test]
fn one_cleanup_pass_keeps_an_unverified_child_that_changes_group_after_the_scan() {
    if sys::in_reaper_test() {
        surviving_generation("regroup");
    }
}

#[test]
fn one_cleanup_pass_keeps_an_unverified_child_that_changes_session_after_the_scan() {
    if sys::in_reaper_test() {
        surviving_generation("detach");
        surviving_generation("detach-live");
    }
}

const MOVED_GENERATIONS: &str = r#"import os, signal, sys
mode = sys.argv[1]
fork_first = mode.startswith("move-after-fork")
first = os.fork()
if first:
    signal.alarm(30)
    os.waitpid(first, 0)
    signal.pause()
if mode == "leaderless":
    os.setpgid(0, 0)
if os.fork():
    os._exit(0)
for generation in range(4):
    signal.alarm(30)
    delayed = (generation == 1 and mode in ("regroup", "detach", "detach-live")
               or generation == 2 and mode.endswith("-regroup"))
    if not delayed and (generation == 3 or mode not in ("original", "move-original", "leaderless")):
        os.setpgid(0, 0)
    print(os.getpid(), flush=True)
    if fork_first and generation == 2:
        os.read(released, 1)
    input()
    if delayed:
        if mode.endswith("regroup"):
            os.setpgid(0, 0)
        else:
            os.setsid()
        print(os.getpid(), flush=True)
        input()
    if mode == "leaderless" and generation == 0:
        sibling = os.fork()
        if sibling == 0:
            signal.alarm(30)
            signal.pause()
        print(sibling, flush=True)
    if fork_first and generation == 1:
        released, hold = os.pipe()
        if os.fork():
            input()
            os._exit(0)
        os.close(hold)
    elif os.fork():
        os._exit(0)
"#;

#[test]
fn one_cleanup_pass_keeps_the_earlier_projects_usage_unknown_until_a_held_split_fork_exits() {
    if !sys::in_reaper_test() {
        return;
    }
    let (mut service, dir) = test_service("held-split");
    let mut log = Log::open(dir.join("lever.log")).unwrap();
    prepare_fallback_projects(&mut service, &dir, &mut log);
    let (mut harness, worker, mut input, mut read_pid) = start_moved_fork(&mut service, "live", MOVED_GENERATIONS);
    until(|| sys::parent_group_session(worker).is_some_and(|(parent, _, _)| parent == std::process::id()));
    std::io::Write::write_all(&mut input, b"\n").unwrap();
    let child = sys::PidFd::open(read_pid()).unwrap();
    until(|| {
        service.harvest_reaped_orphans();
        sys::pid_is_dead(worker)
    });
    thread_activity(&service, Some("trip"));
    sys::REFUSE_SIGNALS_TO.set(Some(child.pid()));
    service.kill_thread_group("thread", &[]);
    harness.wait().unwrap();
    service.frames_on_wake(&mut log);
    let held = service
        .cgroups
        .ending_member("thread", sys::LiveProcess::read(child.pid()).unwrap().member());
    let protected = service.processes_using_copy("thread");
    let count = service.retirement("thread").confirmed().map(|(_, count)| count);
    let (row, reports) = thread_activity(&service, Some("trip"));
    let totals = |service: &Service| ["book", "trip"].map(|p| service.cgroups.resources(p, None).cpu_ms);
    let before = totals(&service);
    sys::REFUSE_SIGNALS_TO.set(None);
    child.terminate(true).unwrap();
    assert!(reap_stopped_command(&mut service, child));
    assert!(held && protected);
    assert_eq!(count, Some(Some(1)));
    assert_eq!(row.processes.len(), 1);
    assert!(row.processes[0].project_unknown);
    assert_eq!(before, [None, Some(5)]);
    assert_eq!(project_cpu(&reports), [("book", None), ("trip", Some(5))]);
    assert_eq!(totals(&service), [Some(5), Some(5)]);
    assert!(!service.processes_using_copy("thread"));
    fs::remove_dir_all(dir).unwrap();
}

fn surviving_generation(mode: &str) {
    let (mut service, dir) = test_service("next-generation");
    let mut log = Log::open(dir.join("lever.log")).unwrap();
    prepare_fallback_projects(&mut service, &dir, &mut log);
    let (mut harness, worker, mut input, mut read_pid) = start_moved_fork(&mut service, mode, MOVED_GENERATIONS);
    until(|| sys::parent_group_session(worker).is_some_and(|(parent, _, _)| parent == std::process::id()));
    let leader = harness.id();
    let original = matches!(mode, "original" | "move-original");
    let second_move = mode.starts_with("move-");
    let fork_first = mode.starts_with("move-after-fork");
    let live_harness = matches!(mode, "live" | "detach-live") || second_move && !original;
    if mode == "leaderless" {
        let group = sys::process_group(worker).unwrap();
        until(|| sys::pid_is_dead(group));
    }
    if !second_move || original {
        service.cgroups.retire("thread", Some(leader));
    }
    let retire = |service: &mut Service, log: &mut Log, harness: &mut std::process::Child| {
        harness.kill().unwrap();
        harness.wait().unwrap();
        service.frames_on_wake(log);
    };
    if !live_harness {
        retire(&mut service, &mut log, &mut harness);
    }
    let move_and_retire = |service: &mut Service, log: &mut Log, harness: &mut std::process::Child, count| {
        if second_move {
            assert!(
                !service
                    .cgroups
                    .needs_new_group("thread", Some("later"), Default::default)
            );
            assert_eq!(service.cgroups.placed_project("thread"), Some("later"));
            if live_harness {
                service.cgroups.retire("thread", Some(leader));
            }
        }
        assert_eq!(
            service.retirement("thread").confirmed().map(|(_, count)| count),
            Some(Some(count))
        );
        if live_harness {
            retire(service, log, harness);
        }
    };
    let mut parent = worker;
    let mut protected = Vec::new();
    for generation in 0..3 {
        std::io::Write::write_all(&mut input, b"\n").unwrap();
        let sibling = (generation == 0 && mode == "leaderless").then(|| sys::PidFd::open(read_pid()).unwrap());
        let child = read_pid();
        if generation == 1 && fork_first {
            assert_eq!(sys::parent_group_session(child).unwrap().0, parent);
            move_and_retire(&mut service, &mut log, &mut harness, 2);
            std::io::Write::write_all(&mut input, b"\n").unwrap();
        }
        until(|| {
            service.harvest_reaped_orphans();
            sys::pid_is_dead(parent)
        });
        if let Some(sibling) = sibling {
            assert_eq!(sys::process_group(child), sys::process_group(sibling.pid()));
            sibling.terminate(true).unwrap();
            assert!(reap_stopped_command(&mut service, sibling));
        }
        if generation == 0 && matches!(mode, "regroup" | "detach" | "detach-live")
            || generation == 1 && mode.ends_with("-regroup")
        {
            assert_eq!(sys::process_group(child), Some(parent));
            assert!(service.processes_using_copy("thread"));
            assert_eq!(
                service.cgroups.thread_id_for_pid(child).as_deref(),
                (generation == 0 && live_harness).then_some("thread")
            );
            std::io::Write::write_all(&mut input, b"\n").unwrap();
            assert_eq!(read_pid(), child);
            let (_, group, session) = sys::parent_group_session(child).unwrap();
            assert_eq!(group, child);
            assert_eq!(session == child, mode.starts_with("detach"));
            service.frames_on_wake(&mut log);
            if generation == 0 && live_harness {
                assert!(service.processes_using_copy("thread"));
                assert_eq!(service.cgroups.thread_id_for_pid(child), None);
                retire(&mut service, &mut log, &mut harness);
            }
        } else if generation == 0 && (live_harness || second_move) {
            assert_eq!(service.cgroups.thread_id_for_pid(child).as_deref(), Some("thread"));
            if fork_first {
                parent = child;
                continue;
            }
            move_and_retire(&mut service, &mut log, &mut harness, 1);
        }
        parent = child;
        if original && generation < 2 {
            assert_eq!(sys::process_group(child), Some(leader));
            assert_eq!(service.cgroups.thread_id_for_pid(child).as_deref(), Some("thread"));
            assert!(service.processes_using_copy("thread"));
            assert_eq!(service.cgroups.resources("book", None).cpu_ms, None);
            continue;
        }
        let project = if second_move { "later" } else { "trip" };
        let (row, _) = thread_activity(&service, Some(project));
        protected.push((
            service.processes_using_copy("thread"),
            row.retired,
            row.working,
            service.cgroups.resources("book", None).cpu_ms,
        ));
        assert_eq!(service.cgroups.thread_id_for_pid(child), None);
        assert!(!service.stop_process_group("thread"));
    }
    let exit = sys::PidFd::open(parent).unwrap();
    service.kill_thread_group("thread", &[]);
    assert!(!reap_stopped_command(&mut service, exit));
    assert!(!service.processes_using_copy("thread"));
    assert_eq!(service.cgroups.resources("book", None).cpu_ms, Some(5));
    fs::remove_dir_all(dir).unwrap();
    let expected = if original {
        1
    } else if fork_first {
        2
    } else {
        3
    };
    assert_eq!(protected, vec![(true, true, true, None); expected], "{mode}");
}

#[test]
fn one_cleanup_pass_keeps_a_child_left_in_the_session_its_parent_departed() {
    if sys::in_reaper_test() {
        for mode in ["observed", "recorded"] {
            left_behind(mode);
        }
    }
}

fn left_behind(mode: &str) {
    let (mut service, dir) = test_service("left-behind");
    let mut log = Log::open(dir.join("lever.log")).unwrap();
    prepare_fallback_projects(&mut service, &dir, &mut log);
    let program = r#"import os, signal, sys
first = os.fork()
if first:
    signal.alarm(30)
    os.waitpid(first, 0)
    signal.pause()
if os.fork():
    os._exit(0)
if sys.argv[1] == "observed":
    signal.alarm(30)
    os.setpgid(0, 0)
    print(os.getpid(), flush=True)
    input()
    if os.fork():
        os._exit(0)
signal.alarm(30)
print(os.getpid(), flush=True)
input()
if os.fork():
    os.setsid()
    os._exit(0)
signal.alarm(30)
print(os.getpid(), flush=True)
input()
os.setpgid(0, 0)
print(os.getpid(), flush=True)
signal.pause()
"#;
    let (mut harness, worker, mut input, mut read_pid) = start_moved_fork(&mut service, mode, program);
    until(|| sys::parent_group_session(worker).is_some_and(|(parent, _, _)| parent == std::process::id()));
    service.cgroups.retire("thread", Some(harness.id()));
    let mut advance = |service: &mut Service, parent| {
        std::io::Write::write_all(&mut input, b"\n").unwrap();
        let child = read_pid();
        until(|| {
            service.harvest_reaped_orphans();
            sys::pid_is_dead(parent)
        });
        child
    };
    let parent = if mode == "observed" {
        advance(&mut service, worker)
    } else {
        worker
    };
    let child = sys::PidFd::open(advance(&mut service, parent)).unwrap();
    assert_eq!(sys::parent_group_session(child.pid()).unwrap().2, harness.id());
    harness.kill().unwrap();
    harness.wait().unwrap();
    service.frames_on_wake(&mut log);
    std::io::Write::write_all(&mut input, b"\n").unwrap();
    assert_eq!(read_pid(), child.pid());
    service.frames_on_wake(&mut log);
    let used = service.processes_using_copy("thread");
    let (row, _) = thread_activity(&service, Some("trip"));
    let cpu = service.cgroups.resources("book", None).cpu_ms;
    assert!(!service.stop_process_group("thread"));
    service.kill_thread_group("thread", &[]);
    assert!(!reap_stopped_command(&mut service, child));
    assert!(!service.processes_using_copy("thread"));
    assert_eq!(service.cgroups.resources("book", None).cpu_ms, Some(5));
    fs::remove_dir_all(dir).unwrap();
    assert_eq!(
        (used, row.retired, row.working, cpu),
        (true, true, true, None),
        "{mode}"
    );
}

#[test]
fn one_cleanup_pass_keeps_the_recorded_project_of_a_server_after_it_detaches() {
    if !sys::in_reaper_test() {
        return;
    }
    let (mut service, dir) = test_service("detached-project");
    let mut log = Log::open(dir.join("lever.log")).unwrap();
    prepare_fallback_projects(&mut service, &dir, &mut log);
    let program = r#"import os, signal
first = os.fork()
if first == 0:
    if os.fork():
        os._exit(0)
    signal.alarm(30)
    os.setpgid(0, 0)
    print(os.getpid(), flush=True)
    signal.pause()
signal.alarm(30)
os.waitpid(first, 0)
input()
shell = os.fork()
if shell == 0:
    server = os.fork()
    if server == 0:
        signal.alarm(30)
        go = signal.sigwait
        signal.pthread_sigmask(signal.SIG_BLOCK, [signal.SIGUSR1])
        print(os.getpid(), flush=True)
        go([signal.SIGUSR1])
        os.setsid()
        print(os.getpid(), flush=True)
        signal.pause()
    signal.alarm(30)
    signal.pthread_sigmask(signal.SIG_BLOCK, [signal.SIGUSR2])
    print(os.getpid(), flush=True)
    signal.sigwait([signal.SIGUSR2])
    os._exit(0)
os.waitpid(shell, 0)
signal.pause()
"#;
    let (mut harness, worker, mut input, mut read_pid) = start_moved_fork(&mut service, "server", program);
    until(|| sys::parent_group_session(worker).is_some_and(|(parent, _, _)| parent == std::process::id()));
    std::io::Write::write_all(&mut input, b"\n").unwrap();
    let pair = [read_pid(), read_pid()];
    let (server, shell) = if sys::parent_group_session(pair[0]).unwrap().0 == pair[1] {
        (pair[0], pair[1])
    } else {
        (pair[1], pair[0])
    };
    let (row, _) = thread_activity(&service, Some("trip"));
    let seen = row.processes.iter().find(|p| p.pid == server).unwrap();
    assert_eq!(seen.project.as_deref(), Some("trip"));
    assert!(!seen.project_unknown);
    let ids = [harness.id(), worker, server, shell]
        .into_iter()
        .map(|pid| (pid, sys::start_time(pid).unwrap()))
        .map(|id| (id, (1, None)))
        .collect();
    assert!(!service.cgroups.needs_new_group("thread", Some("book"), || {
        crate::cgroup::ProcessOwners {
            commands: ids,
            ..Default::default()
        }
    }));
    sys::signal_pid(server, libc::SIGUSR1);
    assert_eq!(read_pid(), server);
    sys::signal_pid(shell, libc::SIGUSR2);
    until(|| sys::pid_is_dead(shell));
    service.cgroups.retire("thread", Some(harness.id()));
    service.frames_on_wake(&mut log);
    let (row, reports) = thread_activity(&service, Some("book"));
    assert!(service.processes_using_copy("thread"));
    let seen = row.processes.iter().find(|process| process.pid == server).unwrap();
    assert_eq!(seen.project.as_deref(), Some("trip"));
    assert!(!seen.project_unknown);
    assert!(project_cpu(&reports).contains(&("trip", None)));
    sys::signal_pid(server, libc::SIGTERM);
    until(|| {
        service.harvest_reaped_orphans();
        sys::pid_is_dead(server)
    });
    let worker = sys::PidFd::open(worker).unwrap();
    worker.terminate(true).unwrap();
    assert!(reap_stopped_command(&mut service, worker));
    harness.kill().unwrap();
    harness.wait().unwrap();
    fs::remove_dir_all(dir).unwrap();
}
