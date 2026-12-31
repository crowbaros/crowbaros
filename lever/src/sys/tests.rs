use super::*;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

#[test]
fn the_reaper_and_the_harness_stop_leave_a_workers_child_alone() {
    let mut cmd = Command::new("sh");
    cmd.args(["-c", "exit 7"]);
    let mut child = WorkerChild::spawn(cmd).unwrap();
    let pid = child.child().id();
    let deadline = Instant::now() + Duration::from_secs(5);
    while process_state(pid) != Some('Z') && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(process_state(pid), Some('Z'));
    reap_orphans(&[]);
    assert!(!live_of_harness(u32::MAX, 0, &[]).contains(&pid));
    let status = child.finish(Duration::from_secs(1)).unwrap();
    assert_eq!(status.code(), Some(7));
}

#[test]
fn the_reaper_leaves_a_child_lever_started_for_its_own_wait() {
    let mut child = Command::new("sh").args(["-c", "exit 5"]).spawn().unwrap();
    let pid = child.id();
    let deadline = Instant::now() + Duration::from_secs(5);
    while process_state(pid) != Some('Z') && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(process_state(pid), Some('Z'));
    assert!(!reap_orphans_with_info(&[]).iter().any(|r| r.pid == pid));
    assert_eq!(child.wait().unwrap().code(), Some(5));
}

#[test]
fn a_running_workers_child_is_not_the_harnesss() {
    let mut cmd = Command::new("sleep");
    cmd.arg("5");
    let mut child = WorkerChild::spawn(cmd).unwrap();
    let pid = child.child().id();
    assert!(!live_of_harness(u32::MAX, 0, &[]).contains(&pid));
    child.finish(Duration::from_millis(10));
}

fn wait_until_gone(pid: u32) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !matches!(process_state(pid), None | Some('Z' | 'X')) {
        assert!(Instant::now() < deadline, "process {pid} still runs");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn each_harness_and_each_workers_child_leads_a_session_of_its_own() {
    let hold = || {
        let mut cmd = Command::new("sleep");
        cmd.arg("60");
        cmd
    };
    let mut harnesses = [0, 1].map(|_| spawn_harness("sleep", &["60".into()], &[], &[]).unwrap());
    let mut workers = [0, 1].map(|_| WorkerChild::spawn(hold()).unwrap());
    let pids: Vec<u32> = harnesses
        .iter()
        .map(std::process::Child::id)
        .chain(workers.iter_mut().map(|worker| worker.child().id()))
        .collect();
    let families: Vec<_> = pids.iter().map(|&pid| parent_group_session(pid)).collect();
    for harness in &mut harnesses {
        let _ = harness.kill();
        let _ = harness.wait();
    }
    let own = std::process::id();
    assert_eq!(
        families,
        pids.iter().map(|&pid| Some((own, pid, pid))).collect::<Vec<_>>()
    );
}

#[test]
fn killing_one_harness_leaves_another_harness_and_its_children_alive() {
    let mut child_a = spawn_harness("sh", &["-c".into(), "sleep 60 & wait".into()], &[], &[]).unwrap();
    let mut child_b = spawn_harness("sh", &["-c".into(), "sleep 60 & wait".into()], &[], &[]).unwrap();
    let pid_a = child_a.id();
    let pid_b = child_b.id();
    let start_a = start_time(pid_a).unwrap_or(0);
    assert_eq!(process_group(pid_a), Some(pid_a));
    assert_eq!(process_group(pid_b), Some(pid_b));
    let deadline = Instant::now() + Duration::from_secs(20);
    while (descendants(pid_a).is_empty() || descendants(pid_b).is_empty()) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    let desc_a = descendants(pid_a);
    let desc_b = descendants(pid_b);
    assert!(!desc_a.is_empty());
    assert!(!desc_b.is_empty());

    kill_all_of_harness(pid_a, start_a, &[pid_b]);
    let _ = child_a.wait();
    for pid in desc_a {
        wait_until_gone(pid);
    }
    assert!(
        !matches!(process_state(pid_b), None | Some('Z' | 'X')),
        "second harness must remain alive"
    );
    for &pid in &desc_b {
        assert!(
            !matches!(process_state(pid), None | Some('Z' | 'X')),
            "second harness descendant {pid} must remain alive"
        );
    }
    let start_b = start_time(pid_b).unwrap_or(0);
    kill_all_of_harness(pid_b, start_b, &[]);
    let _ = child_b.wait();
}

#[test]
fn one_cleanup_pass_kills_a_harness_with_a_dead_main_thread_and_a_live_worker() {
    use std::io::{BufRead, BufReader};

    if !in_reaper_test() {
        return;
    }
    let mut harness = spawn_harness(
        "python3",
        &[
            "-I".into(),
            "-c".into(),
            "import ctypes, threading, time; worker = threading.Thread(target=time.sleep, args=(30,)); worker.start(); print(worker.native_id, flush=True); ctypes.CDLL(None).pthread_exit(None)".into(),
        ],
        &[],
        &[],
    )
    .unwrap();
    let pid = harness.id();
    let mut line = String::new();
    BufReader::new(harness.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let worker = line.trim().parse().unwrap();
    let started = start_time(pid).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while process_state(pid) != Some('Z') {
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    }
    assert!(has_other_threads(pid));
    assert!(harness.try_wait().unwrap().is_none());
    let mut held = {
        let _pass = cleanup_pass();
        HeldTree::begin(pid, started, &[], |_| true).unwrap()
    };
    while !matches!(process_state(worker), Some('T' | 't')) {
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    }
    let mut checks = 0;
    loop {
        std::thread::sleep(held.next.saturating_duration_since(Instant::now()));
        let _pass = cleanup_pass();
        checks += 1;
        if held.ready(&[], true, |_| true, |_| Ok(true)) {
            held.finish(|_| true);
            break;
        }
        assert!(Instant::now() < deadline);
    }
    let deadline = Instant::now() + Duration::from_secs(1);
    while Instant::now() < deadline && harness.try_wait().unwrap().is_none() {
        std::thread::sleep(Duration::from_millis(5));
    }
    let survived = harness.try_wait().unwrap().is_none();
    if survived {
        harness.kill().unwrap();
    }
    harness.wait().unwrap();
    assert!(!survived, "the worker survived its main thread");
    assert!(checks <= 2, "waited {checks} checks after the worker stopped");
}

#[test]
fn one_cleanup_pass_requires_a_scan_after_the_parent_stops_forking() {
    if !in_reaper_test() {
        return;
    }
    disable_child_lists_for_test();
    for delay in [Duration::ZERO, Duration::from_millis(210)] {
        fork_before_stop(delay);
    }
}

fn fork_before_stop(delay: Duration) {
    use std::io::{BufRead, BufReader, Write};

    let mut harness = spawn_harness(
        "sh",
        &[
            "-c".into(),
            r#"read line; setsid sh -c 'echo $$; exec sleep 30' & kill -STOP $$; wait"#.into(),
        ],
        &[],
        &[],
    )
    .unwrap();
    let pid = harness.id();
    let started = start_time(pid).unwrap();
    REFUSE_SIGNALS_TO.set(Some(pid));
    let mut held = {
        let _pass = cleanup_pass();
        HeldTree::begin(pid, started, &[], |_| true).unwrap()
    };
    REFUSE_SIGNALS_TO.set(None);
    std::thread::sleep(delay.max(held.next.saturating_duration_since(Instant::now())));
    let pass = cleanup_pass();
    assert!(descendants(pid).is_empty());
    writeln!(harness.stdin.as_mut().unwrap(), "go").unwrap();
    let mut line = String::new();
    BufReader::new(harness.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let child = line.trim().parse().unwrap();
    assert_eq!(process_group(child), Some(child));
    let deadline = Instant::now() + Duration::from_secs(5);
    while process_state(pid) != Some('T') {
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    }
    let too_soon = held.ready(&[], true, |_| true, |_| Ok(true));
    drop(pass);
    if !too_soon {
        loop {
            assert!(Instant::now() < deadline);
            std::thread::sleep(held.next.saturating_duration_since(Instant::now()));
            let _pass = cleanup_pass();
            if held.ready(&[], true, |_| true, |_| Ok(true)) {
                break;
            }
        }
    }
    held.finish(|_| true);
    harness.wait().unwrap();
    if too_soon {
        signal_pid(child, libc::SIGKILL);
    }
    wait_until_gone(child);
    reap_orphans(&[]);
    assert!(!too_soon, "the scan after {delay:?} missed the fork before SIGSTOP");
}

#[test]
fn one_cleanup_pass_can_find_stop_and_reap_a_non_utf8_process() {
    use std::io::{BufRead, BufReader};

    if !in_reaper_test() {
        return;
    }
    let mut child = spawn_harness(
        "sh",
        &[
            "-c".into(),
            r#"printf 'x)\377' > /proc/self/comm; echo ready; read line"#.into(),
        ],
        &[],
        &[],
    )
    .unwrap();
    let mut line = String::new();
    BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    assert_eq!(line.trim(), "ready");
    let pid = child.id();
    assert!(std::fs::read(format!("/proc/{pid}/comm")).unwrap().contains(&255));
    let started = start_time(pid).unwrap();
    let _pass = cleanup_pass();
    assert_eq!(live_of_harness(pid, started, &[]), [pid]);
    kill_process_group(pid, started, &[]);
    wait_until_gone(pid);
    let reaped = reap_orphans_with_info(&[]);
    assert_eq!(child.wait().unwrap_err().raw_os_error(), Some(libc::ECHILD));
    assert_eq!(reaped.len(), 1);
    assert_eq!(reaped[0].pid, pid);
    assert_eq!(reaped[0].start_time, Some(started));
    assert_eq!(reaped[0].status.signal, Some(libc::SIGKILL));
}

#[test]
fn one_cleanup_pass_reaps_newly_adopted_children_without_task_child_lists() {
    use std::io::{BufRead, BufReader};

    if !in_reaper_test() {
        return;
    }
    disable_child_lists_for_test();
    let mut protected = spawn_harness("sh", &["-c".into(), "exit 7".into()], &[], &[]).unwrap();
    wait_until_gone(protected.id());
    let mut harness = spawn_harness("sh", &["-c".into(), "sleep 30 & echo $!; wait".into()], &[], &[]).unwrap();
    let mut line = String::new();
    BufReader::new(harness.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let child: u32 = line.trim().parse().unwrap();
    take_process_scans_for_test();
    let _pass = cleanup_pass();
    assert_eq!(descendants(harness.id()), [child]);
    harness.kill().unwrap();
    harness.wait().unwrap();
    signal_pid(child, libc::SIGKILL);
    wait_until_gone(child);
    let reaped = reap_orphans_with_info(&[protected.id()]);
    assert_eq!(protected.wait().unwrap().code(), Some(7));
    assert_eq!(take_process_scans_for_test(), 1);
    assert_eq!(reaped.len(), 1);
    assert_eq!(reaped[0].pid, child);
    assert_eq!(reaped[0].pgrp, Some(harness.id()));
    assert_eq!(reaped[0].status.signal, Some(libc::SIGKILL));
}

#[test]
fn one_cleanup_pass_rechecks_a_harness_before_signalling_it() {
    use std::io::{BufRead, BufReader, Write};

    if !in_reaper_test() {
        return;
    }
    let mut harness = spawn_harness(
        "sh",
        &["-c".into(), "read line; sleep 30 & echo $!; wait".into()],
        &[],
        &[],
    )
    .unwrap();
    let pid = harness.id();
    let started = start_time(pid).unwrap();
    take_process_scans_for_test();
    let pass = cleanup_pass();
    assert!(has_live_in_process_group(pid, started, &[]));
    let mut sibling = spawn_harness("cat", &[], &[], &[]).unwrap();
    let keep = [sibling.id()];
    assert!(has_live_in_process_group(
        sibling.id(),
        start_time(sibling.id()).unwrap(),
        &[]
    ));
    writeln!(harness.stdin.as_mut().unwrap(), "go").unwrap();
    let mut line = String::new();
    BufReader::new(harness.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let child: u32 = line.trim().parse().unwrap();
    assert!(live_of_harness(pid, started, &keep).contains(&child));
    kill_process_group(pid, started + 1, &keep);
    assert!(harness.try_wait().unwrap().is_none());
    kill_all_of_harness(pid, started, &keep);
    harness.wait().unwrap();
    wait_until_gone(child);
    assert!(sibling.try_wait().unwrap().is_none());
    drop(pass);
    assert!(take_process_scans_for_test() <= 1);
    let _next = cleanup_pass();
    assert!(!descendants(std::process::id()).contains(&pid));
    assert_eq!(take_process_scans_for_test(), 1);
    sibling.wait().unwrap();
}

#[test]
fn a_command_given_up_on_is_ended_with_what_it_started_even_when_that_ignores_sigterm() {
    let marker = std::env::temp_dir().join(format!("lever-group-{}", random_hex(4)));
    let path = marker.display();
    for script in [
        format!("sleep 60 >/dev/null & echo $! > {path}; echo started; wait"),
        format!("sh -c 'trap \"\" TERM; echo $$ > {path}; echo started; exec sleep 60' & wait"),
    ] {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", &script]);
        let err = bounded_output(cmd, Duration::from_secs(20), 0).unwrap_err();
        assert_eq!(err, "printed too much", "{script}");
        let grandchild: u32 = std::fs::read_to_string(&marker).unwrap().trim().parse().unwrap();
        std::fs::remove_file(&marker).unwrap();
        wait_until_gone(grandchild);
    }
}

#[test]
fn what_a_command_leaves_behind_when_it_ends_is_ended_too() {
    let marker = std::env::temp_dir().join(format!("lever-group-left-{}", random_hex(4)));
    let mut cmd = Command::new("sh");
    cmd.args([
        "-c",
        &format!("sleep 60 >/dev/null & echo $! > {}; echo done", marker.display()),
    ]);
    let out = bounded_output(cmd, Duration::from_secs(20), 1024).unwrap();
    assert!(out.success);
    let left: u32 = std::fs::read_to_string(&marker).unwrap().trim().parse().unwrap();
    let _ = std::fs::remove_file(&marker);
    wait_until_gone(left);
}

#[test]
fn live_in_process_group_ignores_recycled_pgid() {
    let mut child = spawn_harness_in_cgroup("/bin/sleep", &["30".to_string()], &[], &[], None).unwrap();
    let pid = child.id();
    let real_started = start_time(pid).expect("child start time");
    assert!(has_live_in_process_group(pid, real_started, &[]));
    assert!(!has_live_in_process_group(pid, real_started.saturating_sub(1), &[]));
    assert!(!has_live_in_process_group(pid, real_started.saturating_add(1), &[]));
    assert!(!has_live_in_process_group(pid, 0, &[]));
    let _ = child.kill();
    let _ = child.wait();
}

#[test]
fn live_of_harness_ignores_recycled_pid() {
    let mut child = spawn_harness_in_cgroup("/bin/sleep", &["30".to_string()], &[], &[], None).unwrap();
    let pid = child.id();
    let real_started = start_time(pid).expect("child start time");
    assert!(live_of_harness(pid, real_started, &[]).contains(&pid));
    assert!(live_of_harness(pid, real_started.saturating_sub(1), &[]).is_empty());
    assert!(live_of_harness(pid, real_started.saturating_add(1), &[]).is_empty());
    assert!(live_of_harness(pid, 0, &[]).is_empty());
    let _ = child.kill();
    let _ = child.wait();
}

#[test]
fn pidfd_wakes_on_exit_and_reads_exit_code_and_signal() {
    let mut child = Command::new("sh").args(["-c", "sleep 0.05; exit 42"]).spawn().unwrap();
    let pid = child.id();
    let pidfd = PidFd::open(pid).unwrap();
    assert_eq!(pidfd.pid(), pid);
    let mut pfd = [libc::pollfd {
        fd: pidfd.raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    }];
    let rc = poll(&mut pfd, 20_000).unwrap();
    assert!(rc > 0 && (pfd[0].revents & libc::POLLIN) != 0);
    assert!(pidfd.has_exited());
    let status = pidfd.read_exit_status().expect("exit status readable before reap");
    assert_eq!(status.exit_code, Some(42));
    assert_eq!(status.signal, None);
    let _ = child.wait();

    let mut killed = Command::new("sleep").arg("30").spawn().unwrap();
    let kpid = killed.id();
    let kfd = PidFd::open(kpid).unwrap();
    signal_pid(kpid, libc::SIGTERM);
    let mut kpfd = [libc::pollfd {
        fd: kfd.raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    }];
    let rc = poll(&mut kpfd, 20_000).unwrap();
    assert!(rc > 0 && (kpfd[0].revents & libc::POLLIN) != 0);
    let kstatus = kfd.read_exit_status().expect("signal status readable before reap");
    assert_eq!(kstatus.exit_code, None);
    assert_eq!(kstatus.signal, Some(libc::SIGTERM));
    assert_eq!(signal_label(libc::SIGTERM), Some("SIGTERM"));
    let _ = killed.wait();
}

/// One netlink message holding a `struct proc_event` of kind `what`.
fn proc_event_message(what: u32, data: &[u32]) -> Vec<u8> {
    let len = NLMSG_HEADER_LEN + CN_MSG_HEADER_LEN + PROC_EVENT_DATA_OFFSET + data.len() * 4;
    let mut msg = Vec::new();
    msg.extend_from_slice(&(len as u32).to_ne_bytes());
    msg.extend_from_slice(&[0u8; NLMSG_HEADER_LEN - 4]);
    msg.extend_from_slice(&[0u8; CN_MSG_HEADER_LEN]);
    msg.extend_from_slice(&what.to_ne_bytes());
    msg.extend_from_slice(&[0u8; PROC_EVENT_DATA_OFFSET - 4]);
    for word in data {
        msg.extend_from_slice(&word.to_ne_bytes());
    }
    msg
}

#[test]
fn process_events_are_read_for_processes_and_not_for_their_threads() {
    let mut datagram = Vec::new();
    datagram.extend(proc_event_message(PROC_EVENT_FORK, &[100, 100, 200, 200]));
    datagram.extend(proc_event_message(PROC_EVENT_FORK, &[200, 200, 201, 200]));
    datagram.extend(proc_event_message(PROC_EVENT_EXEC, &[200, 200]));
    datagram.extend(proc_event_message(PROC_EVENT_EXIT, &[201, 200, 0, 17, 100, 100]));
    datagram.extend(proc_event_message(PROC_EVENT_EXIT, &[200, 200, 7 << 8, 17, 100, 100]));
    datagram.extend(proc_event_message(PROC_EVENT_EXIT, &[300, 300, 9, 17, 100, 100]));
    datagram.extend(proc_event_message(0x200, &[200, 200]));
    datagram.extend_from_slice(&proc_event_message(PROC_EVENT_EXIT, &[400, 400, 0, 17])[..40]);

    let mut events = Vec::new();
    parse_proc_events(&datagram, &mut events);
    assert_eq!(
        events,
        vec![
            ProcEvent::Fork {
                parent: 100,
                child: 200
            },
            ProcEvent::Exec { pid: 200 },
            ProcEvent::Exit {
                pid: 200,
                status: ProcessExitStatus {
                    exit_code: Some(7),
                    signal: None
                }
            },
            ProcEvent::Exit {
                pid: 300,
                status: ProcessExitStatus {
                    exit_code: None,
                    signal: Some(libc::SIGKILL)
                }
            },
        ]
    );
}

#[test]
fn civil_date_roundtrips_and_validates_leap_days() {
    assert_eq!(days_from_civil(1970, 1, 1), Some(0));
    assert_eq!(civil_from_days(0), (1970, 1, 1));
    let leap = days_from_civil(2024, 2, 29).unwrap();
    assert_eq!(civil_from_days(leap), (2024, 2, 29));
    assert_eq!(days_from_civil(2025, 2, 29), None);
    assert_eq!(days_from_civil(2025, 4, 31), None);
    assert_eq!(days_from_civil(2025, 1, 0), None);
}

#[test]
fn normalize_lexical_collapses_dot_and_parent_without_disk_access() {
    assert_eq!(normalize_lexical(Path::new("/a/./b/../c")), PathBuf::from("/a/c"));
    assert_eq!(normalize_lexical(Path::new("x/y/../z")), PathBuf::from("x/z"));
}

#[test]
fn a_cancelled_check_starts_no_further_command() {
    use std::os::fd::AsFd;
    let (wake, cancel) = std::os::unix::net::UnixStream::pair().unwrap();
    drop(wake);
    let cmd = Command::new("/nonexistent/fixture");
    let err = bounded_output_until(cmd, Duration::from_secs(1), 1024, Some(cancel.as_fd())).unwrap_err();
    assert_eq!(err, "cancelled");
}

#[test]
fn a_bounded_command_reads_its_input_to_the_end_and_is_held_to_its_limits() {
    let sh = |script: &str| {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", script]);
        cmd
    };
    let long = Duration::from_secs(20);
    let input = vec![b'x'; 4 << 20];
    let exchange = |script, input, wait, most| bounded_exchange_until(sh(script), input, wait, most, None);
    let heard = exchange("cat", Some(input.as_slice()), long, input.len()).unwrap();
    assert!(heard.success && heard.stdout == input);
    assert!(exchange("cat", None, long, 0).unwrap().stdout.is_empty());
    assert!(exchange("cat", Some(input.as_slice()), long, input.len() - 1).is_err());
    let late = exchange(
        "cat > /dev/null; sleep 60",
        Some(b"x".as_slice()),
        Duration::from_millis(50),
        8,
    );
    assert_eq!(late.unwrap_err(), TIMED_OUT);
}
