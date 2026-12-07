//! Per-thread harness process and control group tests (ADR 0050, #547, #427).

use crate::common;

use common::*;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::io::Write;
use std::os::unix::fs::MetadataExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

fn direct_children(pid: u32) -> Vec<u32> {
    std::fs::read_to_string(format!("/proc/{pid}/task/{pid}/children"))
        .unwrap_or_default()
        .split_whitespace()
        .filter_map(|p| p.parse().ok())
        .collect()
}

fn stub_harness_children(lever_pid: u32) -> Vec<u32> {
    direct_children(lever_pid)
        .into_iter()
        .filter(|&pid| {
            std::fs::read(format!("/proc/{pid}/cmdline"))
                .ok()
                .is_some_and(|raw| String::from_utf8_lossy(&raw).contains("crowbar-stub-harness"))
        })
        .collect()
}

fn proc_state(pid: u32) -> Option<char> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let after = stat.rfind(')')?;
    stat[after + 1..].trim_start().chars().next()
}

fn proc_cgroup_path(pid: u32) -> Option<String> {
    let content = std::fs::read_to_string(format!("/proc/{pid}/cgroup")).ok()?;
    content
        .lines()
        .find_map(|line| line.strip_prefix("0::").map(str::to_string))
}

fn read_pid_file(path: &Path) -> u32 {
    wait_until(&format!("pid file {}", path.display()), || {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|s| s.trim().parse::<u32>().ok())
            .is_some()
    });
    std::fs::read_to_string(path).unwrap().trim().parse().unwrap()
}

#[test]
fn two_threads_get_two_harnesses_and_each_action_reaches_the_right_one() {
    let dir = TempDir::new();
    let rpc_log = dir.0.join("rpc.jsonl");
    let script = write_script(
        &dir.0,
        &json!({
            "steering": true,
            "modes": true,
            "turns": [
                {
                    "match": "alpha",
                    "steps": [
                        { "kind": "text", "text": "A-start. " },
                        { "kind": "await_steer", "text": "A-steered:{steer}" }
                    ]
                },
                {
                    "match": "beta",
                    "steps": [
                        { "kind": "ask", "id": "req-b", "title": "echo beta", "raw_input": { "command": "echo beta" }, "output": "beta" },
                        { "kind": "text", "text": "B-after-ask." }
                    ],
                    "stall": true
                },
                {
                    "match": "check-mode",
                    "steps": [{ "kind": "text", "text": "A-done." }]
                }
            ]
        }),
    );

    let mut lever = RunningLever::start_with_stub(&dir.0, my_uid(), &script, Some(&rpc_log), None);
    let mut peer_a = handshake(&lever.person);
    let mut peer_b = handshake(&lever.person);
    let mut admin = handshake(&lever.person);

    // Start both threads concurrently.
    let (thread_a, turn_a1) = send(&mut peer_a, None, "alpha");
    read_until(&mut peer_a, |f| f["event"] == "text" && f["thread"] == thread_a);

    let (thread_b, turn_b1) = send(&mut peer_b, None, "beta");
    let req_b = read_until(&mut peer_b, |f| f["event"] == "request" && f["thread"] == thread_b);

    // Two active threads => two distinct harness processes under Lever.
    let kids = stub_harness_children(lever.pid());
    assert_eq!(
        kids.len(),
        2,
        "two working threads must have two harness processes: {kids:?}"
    );
    assert_ne!(kids[0], kids[1]);

    // Steer thread A -> reaches only thread A, leaving thread B waiting on its request.
    let steer_reply = ask_lever(
        &mut admin,
        json!({ "op": "send", "thread": thread_a, "text": "focus-a" }),
    );
    assert_eq!(
        steer_reply,
        json!({ "reply": "steered", "thread": thread_a, "turn": turn_a1 })
    );
    let a_events = turn_events(&mut peer_a, &thread_a, turn_a1);
    assert_eq!(text_of(&a_events), "A-steered:focus-a");
    assert_eq!(a_events.last().unwrap()["event"], "done");

    // Answer thread B's permission request -> thread B progresses and stalls.
    assert_eq!(
        ask_lever(
            &mut admin,
            json!({
                "op": "answer",
                "thread": thread_b,
                "request": req_b["request"],
                "answer": "once"
            })
        ),
        json!({ "reply": "ok" })
    );
    read_until(&mut peer_b, |f| {
        f["event"] == "text" && f["thread"] == thread_b && f["text"] == "B-after-ask."
    });

    // Mode change on thread A reaches thread A's session, not thread B's.
    assert_eq!(
        ask_lever(
            &mut admin,
            json!({ "op": "set-mode", "thread": thread_a, "mode": "full-access" })
        )["reply"],
        "mode-set"
    );
    let (_, turn_a2) = send(&mut peer_a, Some(&thread_a), "check-mode");
    let a2_events = turn_events(&mut peer_a, &thread_a, turn_a2);
    assert_eq!(text_of(&a2_events), "A-done.");

    // Stop thread B -> stops only thread B.
    assert_eq!(
        ask_lever(&mut admin, json!({ "op": "stop", "thread": thread_b })),
        json!({ "reply": "ok" })
    );
    read_until(&mut peer_b, |f| {
        f["event"] == "stopped" && f["thread"] == thread_b && f["turn"] == turn_b1
    });

    // Verify each thread's record and RPC routing.
    let rec_a = resume(&mut peer_a, &thread_a);
    let rec_b = resume(&mut peer_b, &thread_b);
    assert_eq!(rec_a["mode"], "full-access");
    assert_eq!(rec_b["mode"], "ask-first");
    assert_eq!(rec_a["turns"][0]["answer"], "A-start. A-steered:focus-a");
    assert_eq!(rec_a["turns"][1]["answer"], "A-done.");
    assert_eq!(rec_b["turns"][0]["state"], "stopped");
    assert_eq!(rec_b["turns"][0]["answer"], "B-after-ask.");

    // Check RPC traffic: thread A and thread B have distinct session IDs, and
    // steer/mode went only to A's session while cancel went only to B's session.
    let sent = rpc_sent(&rpc_log);
    let session_of = |text: &str| -> String {
        sent.iter()
            .find(|m| {
                m["method"] == "session/prompt"
                    && m["params"]["prompt"]
                        .as_array()
                        .is_some_and(|p| p.iter().any(|b| b["text"].as_str() == Some(text)))
            })
            .unwrap()["params"]["sessionId"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let sid_a = session_of("alpha");
    let sid_b = session_of("beta");
    assert_ne!(sid_a, sid_b);
    assert!(
        sent.iter()
            .filter(|m| m["method"] == "_session/steering")
            .all(|m| m["params"]["sessionId"] == sid_a)
    );
    assert!(
        sent.iter()
            .filter(|m| m["method"] == "session/set_config_option" && m["params"]["value"] == "build")
            .all(|m| m["params"]["sessionId"] == sid_a)
    );
    assert!(
        sent.iter()
            .filter(|m| m["method"] == "session/cancel")
            .all(|m| m["params"]["sessionId"] == sid_b)
    );

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn idle_thread_harness_stops_while_other_stays_alive_and_next_message_picks_up_session() {
    let dir = TempDir::new();
    let rpc_log = dir.0.join("rpc.jsonl");
    let script = write_script(
        &dir.0,
        &json!({
            "turns": [
                { "match": "quick-1", "steps": [{ "kind": "text", "text": "First answer." }] },
                { "match": "quick-2", "steps": [{ "kind": "text", "text": "Second answer." }] },
                { "match": "stay-busy", "steps": [{ "kind": "text", "text": "Busy." }], "stall": true }
            ]
        }),
    );

    let mut lever = RunningLever::start_with_stub(&dir.0, my_uid(), &script, Some(&rpc_log), Some(300));
    let mut peer = handshake(&lever.person);

    // Thread B stays busy so its harness remains alive.
    let (thread_b, _) = send(&mut peer, None, "stay-busy");
    read_until(&mut peer, |f| f["event"] == "text" && f["thread"] == thread_b);
    let kids_b = stub_harness_children(lever.pid());
    assert_eq!(kids_b.len(), 1);
    let pid_b = kids_b[0];

    // Thread A completes turn 1 on a second harness.
    let (thread_a, turn_a1) = send(&mut peer, None, "quick-1");
    assert_eq!(text_of(&turn_events(&mut peer, &thread_a, turn_a1)), "First answer.");
    let kids_both = stub_harness_children(lever.pid());
    assert_eq!(
        kids_both.len(),
        2,
        "both harnesses live right after A finishes: {kids_both:?}"
    );
    let pid_a1 = *kids_both.iter().find(|&&p| p != pid_b).unwrap();

    // Thread A's idle harness stops after the idle timeout while Thread B's stays alive.
    wait_until("thread A's idle harness to stop and be reaped", || {
        !alive(pid_a1) && stub_harness_children(lever.pid()) == vec![pid_b]
    });
    assert!(alive(pid_b), "busy thread B's harness must stay alive");

    // Next message on Thread A starts a new harness, loads Thread A's session,
    // and keeps history intact with no fresh-session note.
    let (_, turn_a2) = send(&mut peer, Some(&thread_a), "quick-2");
    assert_eq!(text_of(&turn_events(&mut peer, &thread_a, turn_a2)), "Second answer.");
    let kids_after = stub_harness_children(lever.pid());
    assert_eq!(kids_after.len(), 2);
    let pid_a2 = *kids_after.iter().find(|&&p| p != pid_b).unwrap();
    assert_ne!(pid_a2, pid_a1, "a new harness process must serve the resumed thread");

    let rec_a = resume(&mut peer, &thread_a);
    assert_eq!(rec_a["turns"].as_array().unwrap().len(), 2);
    assert_eq!(rec_a["turns"][0]["answer"], "First answer.");
    assert_eq!(rec_a["turns"][1]["answer"], "Second answer.");
    assert_eq!(rec_a["turns"][1]["notes"], json!([]), "session/load picked up intact");

    let sent = rpc_sent(&rpc_log);
    let loads: Vec<&Value> = sent.iter().filter(|m| m["method"] == "session/load").collect();
    assert_eq!(loads.len(), 1, "expected one session/load on pick-up: {loads:?}");

    // Cleanly stop B and verify everything stops once idle.
    assert_eq!(
        ask_lever(&mut peer, json!({ "op": "stop", "thread": thread_b })),
        json!({ "reply": "ok" })
    );
    read_until(&mut peer, |f| f["event"] == "stopped" && f["thread"] == thread_b);
    wait_until("all idle harnesses to stop", || {
        ask_lever(&mut peer, json!({ "op": "status" }))["harness_started"] == false
    });

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn archive_delete_and_unexpected_exit_end_every_process_and_reap_orphans() {
    let dir = TempDir::new();
    let keep_child_pid = dir.0.join("keep_child.pid");
    let arch_child_pid = dir.0.join("arch_child.pid");
    let arch_det_pid = dir.0.join("arch_det.pid");
    let del_det_pid = dir.0.join("del_det.pid");
    let crash_child_pid = dir.0.join("crash_child.pid");
    let crash_det_pid = dir.0.join("crash_det.pid");

    let script = write_script(
        &dir.0,
        &json!({
            "delete_session": true,
            "turns": [
                {
                    "match": "keep-working",
                    "steps": [
                        { "kind": "spawn", "pid_file": keep_child_pid.to_str().unwrap() },
                        { "kind": "text", "text": "Keep alive." }
                    ],
                    "stall": true
                },
                {
                    "match": "archive-me",
                    "steps": [
                        { "kind": "spawn", "pid_file": arch_child_pid.to_str().unwrap() },
                        { "kind": "spawn", "pid_file": arch_det_pid.to_str().unwrap(), "detach": true },
                        { "kind": "text", "text": "Running before archive." }
                    ],
                    "stall": true
                },
                {
                    "match": "delete-me",
                    "steps": [
                        { "kind": "spawn", "pid_file": del_det_pid.to_str().unwrap(), "detach": true },
                        { "kind": "text", "text": "Left a background helper." }
                    ]
                },
                {
                    "match": "crash-me",
                    "steps": [
                        { "kind": "spawn", "pid_file": crash_child_pid.to_str().unwrap() },
                        { "kind": "spawn", "pid_file": crash_det_pid.to_str().unwrap(), "detach": true },
                        { "kind": "text", "text": "About to crash." }
                    ],
                    "crash": true
                }
            ]
        }),
    );

    let mut lever = RunningLever::start_with_stub(&dir.0, my_uid(), &script, None, None);
    let mut peer = handshake(&lever.person);

    // Survivor thread stays working with its own child process throughout.
    let (keep_thread, _) = send(&mut peer, None, "keep-working");
    read_until(&mut peer, |f| f["event"] == "text" && f["thread"] == keep_thread);
    let keep_child = read_pid_file(&keep_child_pid);
    assert!(alive(keep_child));
    let keep_harness = stub_harness_children(lever.pid())[0];

    // 1. Archive ends the thread's harness, direct child, and detached grandchild.
    let (arch_thread, _) = send(&mut peer, None, "archive-me");
    read_until(&mut peer, |f| f["event"] == "text" && f["thread"] == arch_thread);
    let arch_child = read_pid_file(&arch_child_pid);
    let arch_det = read_pid_file(&arch_det_pid);
    assert!(alive(arch_child) && alive(arch_det));
    assert_eq!(
        ask_lever(&mut peer, json!({ "op": "archive", "thread": arch_thread }))["reply"],
        "archived"
    );
    wait_until("archived thread's processes to die", || {
        !alive(arch_child) && !alive(arch_det)
    });
    assert!(alive(keep_harness) && alive(keep_child), "other thread untouched");

    // 2. Delete ends an idle thread's harness and any detached process it started.
    let (del_thread, del_turn) = send(&mut peer, None, "delete-me");
    assert_eq!(
        text_of(&turn_events(&mut peer, &del_thread, del_turn)),
        "Left a background helper."
    );
    let del_det = read_pid_file(&del_det_pid);
    assert!(alive(del_det));
    assert_eq!(
        ask_lever(&mut peer, json!({ "op": "delete", "thread": del_thread }))["reply"],
        "deleted"
    );
    wait_until("deleted thread's background process to die", || !alive(del_det));
    assert!(alive(keep_harness) && alive(keep_child), "other thread untouched");

    // 3. Unexpected harness exit ends all its child/grandchild processes and reaps
    //    orphans immediately without waiting for another Lever request (#427).
    let (crash_thread, crash_turn) = send(&mut peer, None, "crash-me");
    let crash_events = turn_events(&mut peer, &crash_thread, crash_turn);
    assert_eq!(crash_events.last().unwrap()["event"], "interrupted", "{crash_events:?}");
    let crash_child = read_pid_file(&crash_child_pid);
    let crash_det = read_pid_file(&crash_det_pid);
    wait_until("crashed harness's children and orphans to die and be reaped", || {
        !alive(crash_child)
            && !alive(crash_det)
            && proc_state(crash_child).is_none()
            && proc_state(crash_det).is_none()
            && direct_children(lever.pid())
                .into_iter()
                .all(|pid| proc_state(pid) != Some('Z'))
    });
    assert!(alive(keep_harness) && alive(keep_child), "other thread untouched");

    // Stop survivor cleanly.
    assert_eq!(
        ask_lever(&mut peer, json!({ "op": "stop", "thread": keep_thread })),
        json!({ "reply": "ok" })
    );
    read_until(&mut peer, |f| f["event"] == "stopped" && f["thread"] == keep_thread);

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn external_session_started_by_hand_is_listed_and_its_process_is_not_moved_or_ended() {
    let dir = TempDir::new();
    let store_dir = dir.0.join("harness-store");
    let sessions_file = store_dir.join("sessions.json");
    let cwd = dir.0.join("project");
    std::fs::create_dir_all(&cwd).unwrap();
    std::fs::create_dir_all(&store_dir).unwrap();
    std::fs::write(
        &sessions_file,
        serde_json::to_vec_pretty(&json!([{
            "session_id": "ses_hand_terminal",
            "cwd": cwd.to_str().unwrap(),
            "title": "Started in terminal",
            "history": [
                { "kind": "user_text", "text": "hi from terminal" },
                { "kind": "text", "text": "hello from terminal" }
            ]
        }]))
        .unwrap(),
    )
    .unwrap();

    // Represent the person's terminal-started harness process running independently.
    let mut external_cmd = Command::new("/bin/sleep");
    external_cmd.arg("60");
    // SAFETY: `setpgid(0, 0)` is async-signal-safe.
    unsafe {
        external_cmd.pre_exec(|| {
            libc::setpgid(0, 0);
            Ok(())
        });
    }
    let mut external_proc = external_cmd.spawn().expect("spawn external process");
    let external_pid = external_proc.id();
    let cgroup_before = proc_cgroup_path(external_pid);

    let script = write_script(
        &dir.0,
        &json!({
            "list_sessions": true,
            "delete_session": true,
            "sessions_file": sessions_file.to_str().unwrap()
        }),
    );
    let extra: Vec<String> = vec![
        "--harness".into(),
        STUB_BIN.into(),
        "--harness-name".into(),
        "Stub".into(),
        "--harness-arg".into(),
        "--script".into(),
        "--harness-arg".into(),
        script.to_str().unwrap().into(),
        "--harness-watch".into(),
        store_dir.to_str().unwrap().into(),
        "--discovery-debounce-ms".into(),
        "40".into(),
    ];
    let mut lever = RunningLever::start_with_extra(&dir.0, my_uid(), my_uid(), &extra);
    let mut watcher = handshake(&lever.surface);
    write_frame(&mut watcher, &json!({ "op": "list", "watch": true })).unwrap();
    let initial = read_frame(&mut watcher).unwrap();
    let ext_thread = if let Some(tid) = initial["threads"]
        .as_array()
        .and_then(|a| a.first())
        .and_then(|t| t["thread"].as_str())
    {
        tid.to_string()
    } else {
        let frame = read_until(&mut watcher, |f| {
            f["event"] == "threads" && f["threads"].as_array().is_some_and(|a| !a.is_empty())
        });
        frame["threads"][0]["thread"].as_str().unwrap().to_string()
    };

    let mut admin = handshake(&lever.person);
    assert_eq!(
        ask_lever(&mut admin, json!({ "op": "archive", "thread": ext_thread }))["reply"],
        "archived"
    );
    assert_eq!(
        ask_lever(&mut admin, json!({ "op": "delete", "thread": ext_thread }))["reply"],
        "deleted"
    );

    // The external process was neither moved nor ended.
    assert!(alive(external_pid), "external process must still run");
    assert_eq!(proc_cgroup_path(external_pid), cgroup_before);

    let _ = external_proc.kill();
    let _ = external_proc.wait();
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn unavailable_cgroup_logs_reason_and_still_runs_each_thread_on_its_own_harness() {
    let dir = TempDir::new();
    let missing_cg = dir.0.join("no-such-cgroup-root");
    let det_pid_file = dir.0.join("fallback_det.pid");
    let script = write_script(
        &dir.0,
        &json!({
            "turns": [
                {
                    "match": "one",
                    "steps": [
                        { "kind": "spawn", "pid_file": det_pid_file.to_str().unwrap(), "detach": true },
                        { "kind": "text", "text": "One." }
                    ],
                    "stall": true
                },
                {
                    "match": "two",
                    "steps": [{ "kind": "text", "text": "Two." }],
                    "stall": true
                }
            ]
        }),
    );
    let stub_log = dir.0.join("stub.log");
    let extra = stub_args(&script, &stub_log, &["--cgroup-dir", missing_cg.to_str().unwrap()]);
    let mut lever = RunningLever::start_with_extra(&dir.0, my_uid(), my_uid(), &extra);

    // Lever writes this line after it starts listening, so wait for it.
    let missing = missing_cg.display().to_string();
    let explains = |log: &str| log.contains("control group") && log.contains(&missing);
    let deadline = Instant::now() + Duration::from_secs(5);
    while !explains(&lever.log_text()) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    let log = lever.log_text();
    assert!(
        explains(&log),
        "log must explain why the control group could not be used: {log}"
    );

    let mut peer = handshake(&lever.person);
    let (t1, _) = send(&mut peer, None, "one");
    read_until(&mut peer, |f| f["event"] == "text" && f["thread"] == t1);
    let (t2, _) = send(&mut peer, None, "two");
    read_until(&mut peer, |f| f["event"] == "text" && f["thread"] == t2);

    assert_eq!(
        stub_harness_children(lever.pid()).len(),
        2,
        "each thread still gets its own harness process without a control group"
    );
    let det_pid = read_pid_file(&det_pid_file);
    assert!(alive(det_pid));

    // Archiving t1 kills t1's fallback process group while leaving t2 alive.
    assert_eq!(
        ask_lever(&mut peer, json!({ "op": "archive", "thread": t1 }))["reply"],
        "archived"
    );
    wait_until("fallback group process to die", || !alive(det_pid));
    assert_eq!(stub_harness_children(lever.pid()).len(), 1);

    assert_eq!(
        ask_lever(&mut peer, json!({ "op": "stop", "thread": t2 })),
        json!({ "reply": "ok" })
    );
    read_until(&mut peer, |f| f["event"] == "stopped" && f["thread"] == t2);

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

struct DelegatedCgroupGuard {
    root: PathBuf,
    lever_leaf: PathBuf,
}

impl DelegatedCgroupGuard {
    /// Tries to create a temporary delegated cgroup root beside our own cgroup
    /// leaf when the environment delegates cgroup v2 to the current account
    /// (e.g. systemd session or Base). Returns `None` in environments without
    /// writable delegated cgroup v2.
    fn try_create() -> Option<Self> {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let rel = proc_cgroup_path(std::process::id())?;
        let trimmed = rel.trim_start_matches('/');
        if trimmed.is_empty() {
            return None;
        }
        let own = PathBuf::from("/sys/fs/cgroup").join(trimmed);
        let parent = own.parent()?;
        let uid = my_uid();
        let meta = std::fs::metadata(parent).ok()?;
        if meta.uid() != uid {
            return None;
        }
        // Check that moving from `own` to a sibling under `parent` is permitted.
        std::fs::OpenOptions::new()
            .write(true)
            .open(own.join("cgroup.procs"))
            .ok()?;
        std::fs::OpenOptions::new()
            .write(true)
            .open(parent.join("cgroup.procs"))
            .ok()?;

        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let root = parent.join(format!("crowbar-lever-test-{}-{n}", std::process::id()));
        let lever_leaf = root.join("lever");
        let _ = std::fs::remove_dir(&lever_leaf);
        let _ = std::fs::remove_dir(&root);
        std::fs::create_dir(&root).ok()?;
        if std::fs::create_dir(&lever_leaf).is_err() {
            let _ = std::fs::remove_dir(&root);
            return None;
        }
        Some(Self { root, lever_leaf })
    }
}

fn remove_cgroup_tree(dir: &Path) {
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                remove_cgroup_tree(&path);
            }
        }
    }
    let _ = std::fs::remove_dir(dir);
}

impl Drop for DelegatedCgroupGuard {
    fn drop(&mut self) {
        let kill_file = self.root.join("cgroup.kill");
        let _ = std::fs::write(&kill_file, "1\n");
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            remove_cgroup_tree(&self.root);
            if !self.root.exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

fn start_lever_in_cgroup(dir: &Path, cgroup: &DelegatedCgroupGuard, script: &Path) -> RunningLever {
    let state = dir.join("state");
    let surface_dir = dir.join("surface-dir");
    let person_dir = dir.join("person-dir");
    std::fs::create_dir_all(&surface_dir).unwrap();
    let surface = surface_dir.join("surface");
    let person = person_dir.join("person");
    let uid = my_uid();

    let settings_path = dir.join("lever-settings.json");
    std::fs::write(
        &settings_path,
        serde_json::to_vec(&json!({
            "version": 1,
            "instances": [{
                "id": "opencode",
                "kind": "opencode",
                "name": "Stub",
                "accent": "#8a7a6a",
                "enabled": true,
                "program": STUB_BIN,
                "args": ["--script", script.to_str().unwrap()],
            }]
        }))
        .unwrap(),
    )
    .unwrap();

    let mut cmd = Command::new(BIN);
    cmd.args([
        "--state",
        state.to_str().unwrap(),
        "--surface-socket",
        surface.to_str().unwrap(),
        "--shell-uid",
        &uid.to_string(),
        "--person-socket",
        person.to_str().unwrap(),
        "--person-uid",
        &uid.to_string(),
        "--cgroup-dir",
        cgroup.root.to_str().unwrap(),
        "--settings",
        settings_path.to_str().unwrap(),
    ]);
    let home = dir.join("lever-home");
    cmd.env("HOME", &home)
        .env("XDG_CONFIG_HOME", home.join(".config"))
        .env("XDG_DATA_HOME", home.join(".local/share"))
        .env("XDG_RUNTIME_DIR", dir.join("runtime"))
        .env_remove("DBUS_SESSION_BUS_ADDRESS");
    for key in [
        "OPENCODE_CONFIG",
        "OPENCODE_CONFIG_DIR",
        "OPENCODE_CONFIG_CONTENT",
        "OPENCODE_DB",
    ] {
        cmd.env_remove(key);
    }

    let procs_file = std::fs::OpenOptions::new()
        .write(true)
        .open(cgroup.lever_leaf.join("cgroup.procs"))
        .expect("open lever leaf cgroup.procs");
    // SAFETY: only async-signal-safe `write(2)` runs in `pre_exec`.
    unsafe {
        use std::os::unix::io::AsRawFd;
        let procs_fd = procs_file.as_raw_fd();
        cmd.pre_exec(move || {
            let mut written = 0;
            let bytes = b"0\n";
            while written < bytes.len() {
                let n = libc::write(procs_fd, bytes[written..].as_ptr().cast(), bytes.len() - written);
                if n < 0 {
                    let err = std::io::Error::last_os_error();
                    if err.kind() == std::io::ErrorKind::Interrupted {
                        continue;
                    }
                    return Err(err);
                }
                written += n as usize;
            }
            Ok(())
        });
    }

    let child: Child = cmd
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn crowbar-lever inside delegated cgroup");
    drop(procs_file);

    let mut running = RunningLever {
        child: Some(child),
        state,
        surface,
        person,
    };
    running.wait_for_sockets();
    running
}

#[test]
fn real_cgroup_v2_isolates_each_threads_process_tree_and_kills_it_on_archive_or_crash() {
    let Some(cg) = DelegatedCgroupGuard::try_create() else {
        let _ = writeln!(
            std::io::stderr(),
            "skipping real cgroup v2 test: no writable delegated cgroup v2 parent in this environment"
        );
        return;
    };

    let dir = TempDir::new();
    let a_child_file = dir.0.join("a_child.pid");
    let a_det_file = dir.0.join("a_det.pid");
    let b_child_file = dir.0.join("b_child.pid");
    let b_det_file = dir.0.join("b_det.pid");
    let script = write_script(
        &dir.0,
        &json!({
            "turns": [
                {
                    "match": "thread-a",
                    "steps": [
                        { "kind": "spawn", "pid_file": a_child_file.to_str().unwrap() },
                        { "kind": "spawn", "pid_file": a_det_file.to_str().unwrap(), "detach": true },
                        { "kind": "text", "text": "A working." }
                    ],
                    "stall": true
                },
                {
                    "match": "thread-b",
                    "steps": [
                        { "kind": "spawn", "pid_file": b_child_file.to_str().unwrap() },
                        { "kind": "spawn", "pid_file": b_det_file.to_str().unwrap(), "detach": true },
                        { "kind": "text", "text": "B working." }
                    ],
                    "stall": true
                }
            ]
        }),
    );

    let mut lever = start_lever_in_cgroup(&dir.0, &cg, &script);
    assert!(
        cg.root.join("threads").is_dir(),
        "Lever must create threads/ under its delegated cgroup root"
    );

    let mut peer = handshake(&lever.person);
    let (thread_a, _) = send(&mut peer, None, "thread-a");
    read_until(&mut peer, |f| f["event"] == "text" && f["thread"] == thread_a);
    let a_child = read_pid_file(&a_child_file);
    let a_det = read_pid_file(&a_det_file);

    let (thread_b, _) = send(&mut peer, None, "thread-b");
    read_until(&mut peer, |f| f["event"] == "text" && f["thread"] == thread_b);
    let b_child = read_pid_file(&b_child_file);
    let b_det = read_pid_file(&b_det_file);

    let harnesses: BTreeSet<u32> = stub_harness_children(lever.pid()).into_iter().collect();
    assert_eq!(harnesses.len(), 2, "two harness processes: {harnesses:?}");

    let expected_a_suffix = format!("/threads/{thread_a}");
    let expected_b_suffix = format!("/threads/{thread_b}");
    let subtree = crowbar_ipc::cgroup::cgroup_path_from_dir(&cg.root)
        .expect("delegated test cgroup root maps to cgroup v2 subtree path");

    // Lever itself runs in `<subtree>/lever`, and this test process runs
    // outside Lever's subtree: neither maps to a thread.
    assert_eq!(
        crowbar_ipc::cgroup::thread_id_for_pid_under(lever.pid(), &subtree).unwrap(),
        None,
        "Lever's own leaf must not map to a thread"
    );
    assert_eq!(
        crowbar_ipc::cgroup::thread_id_for_pid_under(std::process::id(), &subtree).unwrap(),
        None,
        "non-thread process outside Lever's subtree must not map to a thread"
    );

    // Every process of thread A (harness, child, detached grandchild) lives in
    // thread A's cgroup and not thread B's; same for thread B.
    let harness_a = *harnesses
        .iter()
        .find(|&&pid| proc_cgroup_path(pid).is_some_and(|p| p.ends_with(&expected_a_suffix)))
        .expect("thread A harness in thread A cgroup");
    let harness_b = *harnesses
        .iter()
        .find(|&&pid| proc_cgroup_path(pid).is_some_and(|p| p.ends_with(&expected_b_suffix)))
        .expect("thread B harness in thread B cgroup");
    assert_ne!(harness_a, harness_b);

    for pid in [harness_a, a_child, a_det] {
        let path = proc_cgroup_path(pid).expect("thread A cgroup path");
        assert!(path.ends_with(&expected_a_suffix), "pid {pid} in {path}");
        assert!(!path.ends_with(&expected_b_suffix), "pid {pid} in {path}");
        assert_eq!(
            crowbar_ipc::cgroup::thread_id_for_pid_under(pid, &subtree)
                .unwrap()
                .as_deref(),
            Some(thread_a.as_str()),
            "shared parser must map thread A process {pid} back to {thread_a}"
        );
    }
    for pid in [harness_b, b_child, b_det] {
        let path = proc_cgroup_path(pid).expect("thread B cgroup path");
        assert!(path.ends_with(&expected_b_suffix), "pid {pid} in {path}");
        assert!(!path.ends_with(&expected_a_suffix), "pid {pid} in {path}");
        assert_eq!(
            crowbar_ipc::cgroup::thread_id_for_pid_under(pid, &subtree)
                .unwrap()
                .as_deref(),
            Some(thread_b.as_str()),
            "shared parser must map thread B process {pid} back to {thread_b}"
        );
    }

    // A process placed in a nested subgroup under thread A's cgroup still
    // resolves back to thread A via the shared parser.
    let nested_dir = cg.root.join("threads").join(&thread_a).join("nested");
    std::fs::create_dir(&nested_dir).expect("create nested subgroup under thread A");
    let mut nested_proc = Command::new("/bin/sleep").arg("60").spawn().expect("spawn nested proc");
    let nested_pid = nested_proc.id();
    let move_result = std::fs::write(nested_dir.join("cgroup.procs"), format!("{nested_pid}\n"));
    let nested_parsed = move_result
        .as_ref()
        .ok()
        .map(|()| crowbar_ipc::cgroup::thread_id_for_pid_under(nested_pid, &subtree));
    let _ = nested_proc.kill();
    let _ = nested_proc.wait();
    let remove_deadline = Instant::now() + Duration::from_millis(500);
    let remove_result = loop {
        match std::fs::remove_dir(&nested_dir) {
            Ok(()) => break Ok(()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => break Ok(()),
            Err(_) if Instant::now() < remove_deadline => std::thread::sleep(Duration::from_millis(10)),
            Err(err) => break Err(err),
        }
    };
    move_result.expect("move process into nested subgroup");
    remove_result.expect("remove nested subgroup before archiving thread A");
    let nested_tid = nested_parsed
        .expect("parse nested subgroup /proc/<pid>/cgroup")
        .expect("read nested subgroup /proc/<pid>/cgroup");
    assert_eq!(
        nested_tid.as_deref(),
        Some(thread_a.as_str()),
        "nested subgroup under thread A must still map to {thread_a}"
    );

    // Archiving thread A kills its entire cgroup and removes its directory while
    // leaving thread B's cgroup and processes alive.
    assert_eq!(
        ask_lever(&mut peer, json!({ "op": "archive", "thread": thread_a }))["reply"],
        "archived"
    );
    wait_until("thread A cgroup and processes to end", || {
        !alive(harness_a) && !alive(a_child) && !alive(a_det) && !cg.root.join("threads").join(&thread_a).exists()
    });
    for pid in [harness_b, b_child, b_det] {
        assert!(alive(pid), "thread B process {pid} must remain alive");
    }

    // Killing thread B's harness directly (unexpected crash) causes Lever to kill
    // thread B's cgroup, ending both its child and detached grandchild.
    // SAFETY: `harness_b` is a child of this test's Lever.
    assert_eq!(unsafe { libc::kill(harness_b as libc::pid_t, libc::SIGKILL) }, 0);
    read_until(&mut peer, |f| f["event"] == "interrupted" && f["thread"] == thread_b);
    wait_until("thread B cgroup and processes to end after crash", || {
        !alive(b_child) && !alive(b_det) && !cg.root.join("threads").join(&thread_b).exists()
    });

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn archiving_a_thread_with_queued_messages_drops_them_and_spawns_no_new_harness() {
    let dir = TempDir::new();
    let script = write_script(
        &dir.0,
        &json!({
            "turns": [
                {
                    "match": "first",
                    "steps": [{ "kind": "text", "text": "Stalling." }],
                    "stall": true
                },
                {
                    "match": "queued-followup",
                    "steps": [{ "kind": "text", "text": "Should never run." }]
                }
            ]
        }),
    );

    let mut lever = RunningLever::start_with_stub(&dir.0, my_uid(), &script, None, None);
    let mut peer = handshake(&lever.person);
    let mut admin = handshake(&lever.person);

    let (thread, _) = send(&mut peer, None, "first");
    read_until(&mut peer, |f| f["event"] == "text" && f["thread"] == thread);

    // Steering is not supported by this script, so the second message queues.
    let queued = ask_lever(
        &mut admin,
        json!({ "op": "send", "thread": thread, "text": "queued-followup" }),
    );
    assert_eq!(queued["reply"], "queued", "{queued}");

    // Archiving drops queued messages, ends the harness, and spawns no new one.
    assert_eq!(
        ask_lever(&mut admin, json!({ "op": "archive", "thread": thread }))["reply"],
        "archived"
    );
    assert_eq!(
        ask_lever(&mut admin, json!({ "op": "status" }))["harness_started"],
        false
    );
    assert!(
        stub_harness_children(lever.pid()).is_empty(),
        "no harness process may remain or respawn after archiving a thread with queued messages"
    );
    let rec = resume(&mut admin, &thread);
    assert_eq!(rec["turns"].as_array().unwrap().len(), 1, "{rec}");
    assert_eq!(rec["turns"][0]["state"], "interrupted", "{rec}");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_deleted_threads_own_files_go_with_it_and_an_archived_ones_stay() {
    let dir = TempDir::new();
    let files = dir.0.join("threads");
    let script = write_script(
        &dir.0,
        &json!({ "turns": [ { "match": "", "steps": [ { "kind": "text", "text": "ok" } ] } ] }),
    );
    let extra: Vec<String> = vec![
        "--harness".into(),
        STUB_BIN.into(),
        "--harness-name".into(),
        "Stub".into(),
        "--harness-arg".into(),
        "--script".into(),
        "--harness-arg".into(),
        script.to_str().unwrap().into(),
        "--thread-files".into(),
        files.to_str().unwrap().into(),
    ];
    let lever = RunningLever::start_with_extra(&dir.0, my_uid(), my_uid(), &extra);
    let mut peer = handshake(&lever.person);

    let (gone, gone_turn) = send(&mut peer, None, "first");
    turn_events(&mut peer, &gone, gone_turn);
    let (kept, kept_turn) = send(&mut peer, None, "second");
    turn_events(&mut peer, &kept, kept_turn);
    // What a thread's Chromium leaves: a profile in the thread's directory.
    for thread in [&gone, &kept] {
        let profile = files.join(thread).join("chromium/Default");
        std::fs::create_dir_all(&profile).unwrap();
        std::fs::write(profile.join("Cookies"), b"a sign-in").unwrap();
    }
    std::fs::write(files.join("not-a-thread"), b"left alone").unwrap();

    assert_eq!(
        ask_lever(&mut peer, json!({ "op": "archive", "thread": gone }))["reply"],
        "archived"
    );
    assert!(
        files.join(&gone).join("chromium/Default/Cookies").exists(),
        "archiving keeps a thread's files"
    );

    assert_eq!(
        ask_lever(&mut peer, json!({ "op": "delete", "thread": gone }))["reply"],
        "deleted"
    );
    assert!(!files.join(&gone).exists(), "deleting a thread removes its files");
    assert!(
        files.join(&kept).join("chromium/Default/Cookies").exists(),
        "another thread's files stay"
    );
    assert_eq!(std::fs::read(files.join("not-a-thread")).unwrap(), b"left alone");
}
