use super::*;

fn leave_server_before_next_message(queued: bool) {
    use crate::common::{change_harness_settings, write_script};
    let dir = TempDir::new();
    let work = dir.0.join("work");
    fs::create_dir(&work).unwrap();
    fs::write(work.join("probe.py"), LISTENER).unwrap();
    let release = work.join("release");
    let script = write_script(
        &dir.0,
        &json!({"turns":[
            {"match":"serve","steps":[
                {"kind":"spawn","pid_file":dir.0.join("job"),"command":format!("cd '{}' && exec python3 probe.py", work.display())},
                {"kind":"await_file","path":release},
                {"kind":"text","text":"Serving."}]},
            {"match":"next","steps":[{"kind":"text","text":"Next."}]}
        ]}),
    );
    let lever = RunningLever::start_with_stub(&dir.0, my_uid(), &script, None, Some(1500));
    let mut peer = handshake(&lever.person);
    let (thread, _) = crate::common::send(&mut peer, None, "serve");
    wait_until("the listener to start", || listening(&work));
    if queued {
        let sent = call(&mut peer, json!({"op":"send","thread":thread,"text":"next"}));
        assert_eq!(sent["reply"], "queued", "{sent}");
    } else {
        change_harness_settings(&dir.0, &lever);
    }
    fs::write(&release, "").unwrap();
    let events = turn_events(&mut peer, &thread, if queued { 2 } else { 1 });
    assert_eq!(text_of(&events), if queued { "Next." } else { "Serving." });
    std::thread::sleep(Duration::from_secs(2));
    let saved = resume(&mut peer, &thread);
    let up = listening(&work);
    fs::write(work.join("finish"), "").unwrap();
    let port = fs::read_to_string(work.join("port")).unwrap();
    let first = &saved["turns"][0]["acts"];
    assert_eq!(first[0]["title"], format!("Server on port {port}"), "{first}");
    assert_eq!(first[0]["state"], "background");
    assert!(up && saved["working"] == true);
    if queued {
        assert_eq!(saved["turns"][1]["acts"], json!([]));
    }
    wait_until("the original server to finish", || {
        resume(&mut peer, &thread)["turns"][0]["acts"][0]["state"] != "background"
    });
    let reason = if queued {
        "after idle timeout"
    } else {
        "after harness settings changed"
    };
    wait_until("the idle harness to retire", || lever.log_text().contains(reason));
}

#[test]
fn a_queued_message_preserves_the_earlier_turns_server() {
    leave_server_before_next_message(true);
}

#[test]
fn changed_settings_wait_for_the_post_turn_scan_and_the_server_it_finds() {
    leave_server_before_next_message(false);
}

#[test]
fn stop_ends_a_child_even_if_it_never_binds_a_socket() {
    let dir = TempDir::new();
    let lever = start(&dir.0);
    let work = dir.0.join("work");
    let mut peer = handshake(&lever.person);
    let thread = prepare_listener(&mut peer, &work);
    let pid = read_pid_file(&work.join("child"));
    assert_eq!(call(&mut peer, json!({"op":"stop","thread":thread}))["reply"], "ok");
    wait_within(Duration::from_secs(6), "the child to end before it listens", || {
        !alive(pid)
    });
    assert_eq!(resume(&mut peer, &thread)["working"], false);
}

#[test]
fn an_immediate_message_after_stop_never_inherits_the_interrupted_turns_children() {
    for all in [false, true] {
        let dir = TempDir::new();
        let pid = dir.0.join("child");
        let script = crate::common::write_script(
            &dir.0,
            &json!({"turns":[
                {"match":"start","stall":true,"steps":[
                    {"kind":"spawn","pid_file":pid,"command":"exec sleep 30"},
                    {"kind":"text","text":"Working."}]},
                {"match":"again","steps":[{"kind":"text","text":"Again."}]}
            ]}),
        );
        let lever = RunningLever::start_with_stub(&dir.0, my_uid(), &script, None, None);
        let mut peer = handshake(&lever.person);
        let (thread, turn) = crate::common::send(&mut peer, None, "start");
        read_until(&mut peer, |event| event["event"] == "text");
        let child = read_pid_file(&pid);
        assert!(alive(child));
        let stop = if all {
            json!({"op":"stop-all"})
        } else {
            json!({"op":"stop","thread":thread})
        };
        assert_eq!(call(&mut peer, stop)["reply"], "ok");
        assert_eq!(
            turn_events(&mut peer, &thread, turn).last().unwrap()["event"],
            "stopped"
        );
        let (_, next) = crate::common::send(&mut peer, Some(&thread), "again");
        assert_eq!(text_of(&turn_events(&mut peer, &thread, next)), "Again.");
        wait_within(Duration::from_secs(3), "the interrupted turn's child to stop", || {
            !alive(child)
        });
    }
}

#[test]
fn stop_and_stop_all_reach_only_the_children_that_survived_an_idle_harness() {
    stop_surviving_children(None);
    if let Some(group) = crate::thread_processes::DelegatedCgroupGuard::try_create() {
        stop_surviving_children(Some(&group.root));
    }
}

fn stop_surviving_children(group: Option<&Path>) {
    let dir = TempDir::new();
    fs::write(dir.0.join("record-pids"), "").unwrap();
    let lever = quick_idle_in(
        &dir.0,
        codex_instance("fixture", "Fixture", &dir.0),
        group.unwrap_or(&dir.0.join("no-cgroups")),
        400,
    );
    let mut peer = handshake(&lever.person);
    let children = ["first", "second", "third"].map(|name| {
        let work = dir.0.join(name);
        let thread = launch_listener(
            &mut peer,
            &work,
            r#"import os, time
from pathlib import Path

Path("child").write_text(str(os.getpid()))
deadline = time.monotonic() + 30
while Path("probe.py").exists() and not Path("finish").exists() and time.monotonic() < deadline:
    time.sleep(0.05)
"#,
        );
        let harness = read_pid_file(&dir.0.join(format!("pids-{thread}")));
        let child = read_pid_file(&work.join("child"));
        (thread, harness, child)
    });
    for (thread, harness, child) in &children {
        wait_until("the harness to retire", || {
            !alive(*harness) && lever.log_text().contains(&format!("for {thread} after idle timeout"))
        });
        assert!(alive(*child));
        if let Some(root) = group {
            assert!(root.join("threads").join(thread).is_dir());
        }
    }
    let [(first, _, a), (second, _, b), (_, _, c)] = children;
    fs::write(dir.0.join("third/finish"), "").unwrap();
    wait_until("the third child to finish on its own", || !alive(c));
    assert_eq!(call(&mut peer, json!({"op":"stop","thread":first}))["reply"], "ok");
    wait_within(Duration::from_secs(4), "the first child to stop", || !alive(a));
    assert!(alive(b));
    assert_eq!(call(&mut peer, json!({"op":"stop-all"}))["stopped"], json!([second]));
    wait_within(Duration::from_secs(4), "the second child to stop", || !alive(b));
    assert_eq!(call(&mut peer, json!({"op":"stop-all"}))["stopped"], json!([]));
    if let Some(root) = group {
        assert!(!root.join("threads").join(first).exists());
        assert!(!root.join("threads").join(second).exists());
    }
}

#[test]
fn copy_review_allows_the_idle_harness_bridge_in_the_copy() {
    remove_with_idle_bridge(false);
}

#[test]
fn retention_allows_the_idle_harness_bridge_in_the_copy() {
    remove_with_idle_bridge(true);
}

fn remove_with_idle_bridge(automatic: bool) {
    use crate::projects::copies::retention::{choose, expire, integrate, wait_removed};

    let dir = TempDir::new();
    let book = dir.0.join("Book");
    fs::create_dir(&book).unwrap();
    fs::write(book.join("text"), "start").unwrap();
    let instance = codex_instance("fixture", "Fixture", &dir.0);
    let lever = quick_idle_in(&dir.0, instance, &dir.0.join("no-cgroups"), 120_000);
    let mut peer = handshake(&lever.person);
    let project = call(&mut peer, json!({"op":"open-project","path":book}))["project"].clone();
    let launched = call(
        &mut peer,
        json!({"op":"launch-thread","project":project,"request_id":"draft","instance":"fixture",
               "title":"Draft","workspace":{"type":"copy"},"message":"Keep the bridge open"}),
    );
    assert_eq!(launched["reply"], "thread-launched", "{launched}");
    let thread = launched["thread_id"].as_str().unwrap();
    wait_until("the copy's turn to finish", || {
        resume(&mut peer, thread)["turns"][0]["state"] == "done"
    });
    let path = Path::new(launched["copy_path"].as_str().unwrap());
    let bridge = read_pid_file(&dir.0.join("idle-bridge"));
    assert_eq!(fs::read_link(format!("/proc/{bridge}/cwd")).unwrap(), path);
    if automatic {
        fs::write(path.join("draft"), "ready").unwrap();
        let point = integrate(&mut peer, &project, &launched["copy_id"], "draft");
        expire(&lever, &point);
        assert!(alive(bridge));
        choose(&mut peer, "forever", "one-day");
        wait_removed(&lever, &launched["copy_id"]);
        assert_eq!(fs::read(book.join("draft")).unwrap(), b"ready");
    } else {
        let review = call(
            &mut peer,
            json!({"op":"review-copies","type":"copy","project":project,"id":launched["copy_id"]}),
        );
        assert_eq!(review["reply"], "copy-review", "{review}");
        assert!(alive(bridge));
        let removed = call(
            &mut peer,
            json!({"op":"remove-copies","confirmation":review["confirmation"]}),
        );
        assert_eq!(removed["reply"], "copies-removed", "{removed}");
    }
    assert!(!path.exists());
    assert_eq!(fs::read(book.join("text")).unwrap(), b"start");
}

#[test]
fn retention_and_manual_removal_wait_for_a_command_that_outlived_its_harness() {
    command_in_expired_copy(None, None);
}

#[test]
fn retention_and_manual_removal_wait_for_a_command_after_lever_restarts() {
    command_in_expired_copy(Some(libc::SIGTERM), None);
}

#[test]
fn retention_and_manual_removal_wait_for_a_command_after_lever_restarts_with_cgroups() {
    if let Some(group) = crate::thread_processes::DelegatedCgroupGuard::try_create() {
        command_in_expired_copy(Some(libc::SIGTERM), Some(&group.root));
    }
}

#[test]
fn retention_and_manual_removal_wait_for_a_command_after_lever_crashes() {
    command_in_expired_copy(Some(libc::SIGKILL), None);
}

#[test]
fn copy_review_waits_for_a_command_left_in_the_copy_when_the_thread_moves() {
    let dir = TempDir::new();
    let book = dir.0.join("Book");
    fs::create_dir(&book).unwrap();
    fs::write(book.join("text"), "start").unwrap();
    let lever = quick_idle(&dir.0, codex_instance("fixture", "Fixture", &dir.0));
    let mut peer = handshake(&lever.person);
    let project = call(&mut peer, json!({"op":"open-project","path":book}))["project"].clone();
    let launched = call(
        &mut peer,
        json!({"op":"launch-thread","project":project,"request_id":"draft","instance":"fixture",
               "title":"Draft","workspace":{"type":"copy"},"message":"Check the text"}),
    );
    assert_eq!(launched["reply"], "thread-launched", "{launched}");
    let thread = launched["thread_id"].as_str().unwrap();
    wait_until("the copy's turn to finish", || {
        resume(&mut peer, thread)["turns"][0]["state"] == "done"
    });
    let path = Path::new(launched["copy_path"].as_str().unwrap());
    let projects = call(&mut peer, json!({"op":"projects"}));
    let folders = &projects["projects"][0]["folder_identities"];
    let marker = dir.0.join(format!("leave-command-{thread}"));
    fs::write(&marker, "").unwrap();
    let moved = call(
        &mut peer,
        json!({"op":"move-to-project","thread":thread,"turns":1,
               "from":{"project":project,"cwd":path,"folder_identity":folders},
               "to":{"project":project,"cwd":book,"folder_identity":folders[book.to_str().unwrap()]}}),
    );
    assert_eq!(moved["reply"], "project-saved", "{moved}");
    let command = read_pid_file(&dir.0.join(format!("child-{thread}")));
    let request = json!({"op":"review-copies","type":"copy","project":project,"id":launched["copy_id"]});
    let review = call(&mut peer, request.clone());
    assert_eq!(fs::read_link(format!("/proc/{command}/cwd")).unwrap(), path);
    fs::remove_file(marker).unwrap();
    wait_until("the command to finish", || !alive(command));
    assert_eq!(review["code"], "refused", "{review}");
    assert!(review["message"].as_str().unwrap().contains("command"), "{review}");
    assert_eq!(call(&mut peer, request)["reply"], "copy-review");
}

fn command_in_expired_copy(restart: Option<libc::c_int>, group: Option<&Path>) {
    use crate::projects::copies::retention::{choose, expire, integrate, wait_removed};

    let dir = TempDir::new();
    let book = dir.0.join("Book");
    fs::create_dir(&book).unwrap();
    fs::write(book.join("text"), "start").unwrap();
    fs::write(dir.0.join("record-pids"), "").unwrap();
    let mut instance = codex_instance("fixture", "Fixture", &dir.0);
    let fallback = dir.0.join("no-cgroups");
    let groups = group.unwrap_or(&fallback);
    let mut lever = quick_idle_in(&dir.0, instance.clone(), groups, 120_000);
    let mut peer = handshake(&lever.person);
    let project = call(&mut peer, json!({"op":"open-project","path":book}))["project"].clone();
    let mut copies = ["one", "two"].map(|key| {
        let launch = call(
            &mut peer,
            json!({"op":"launch-thread","project":project,"request_id":key,
                "instance":"fixture","title":key,"workspace":{"type":"copy"},"message":"Check the text"}),
        );
        assert_eq!(launch["reply"], "thread-launched", "{launch}");
        let thread = launch["thread_id"].as_str().unwrap();
        wait_until("the copy's turn to finish", || {
            resume(&mut peer, thread)["turns"][0]["state"] == "done"
        });
        let path = Path::new(launch["copy_path"].as_str().unwrap());
        fs::write(path.join(key), key).unwrap();
        let point = integrate(&mut peer, &project, &launch["copy_id"], key);
        expire(&lever, &point);
        launch
    });
    copies.sort_by(|a, b| a["copy_id"].as_str().cmp(&b["copy_id"].as_str()));
    let [busy, control] = copies;
    let thread = busy["thread_id"].as_str().unwrap();
    let path = Path::new(busy["copy_path"].as_str().unwrap());
    let request = json!({"op":"review-copies","type":"copy","project":project,"id":busy["copy_id"]});
    let review = call(&mut peer, request.clone());
    assert_eq!(review["copies"][0]["work"], "clean", "{review}");
    let harness = read_pid_file(&dir.0.join(format!("pids-{thread}")));
    let marker = dir.0.join(format!("leave-command-{thread}"));
    fs::write(&marker, "").unwrap();
    instance["env"] = json!({"TAG":"changed"});
    let changed = call(&mut peer, json!({"op":"update-instance","instance":instance}));
    assert_eq!(changed["reply"], "instance", "{changed}");
    let command = read_pid_file(&dir.0.join(format!("child-{thread}")));
    wait_until("the idle harness to exit", || !alive(harness));
    assert!(alive(command));
    if let Some(signal) = restart {
        let before = call(&mut peer, request.clone());
        assert_eq!(before["code"], "refused", "{before}");
        lever.signal(signal);
        assert_eq!(lever.wait().success(), signal == libc::SIGTERM);
        lever = quick_idle_in(&dir.0, instance, groups, 120_000);
        peer = handshake(&lever.person);
        assert!(alive(command));
        if let Some(root) = group {
            let leaf = root
                .join("threads/.projects")
                .join(project.as_str().unwrap())
                .join(thread);
            let members = fs::read_to_string(leaf.join("cgroup.procs")).unwrap();
            assert!(members.lines().any(|pid| pid.parse() == Ok(command)));
        }
    }
    assert_eq!(fs::read_link(format!("/proc/{command}/cwd")).unwrap(), path);
    choose(&mut peer, "forever", "one-day");
    wait_removed(&lever, &control["copy_id"]);
    let kept = path.is_dir();
    let removal = if restart.is_some() {
        call(&mut peer, request.clone())
    } else {
        call(
            &mut peer,
            json!({"op":"remove-copies","confirmation":review["confirmation"]}),
        )
    };
    assert!(alive(command));
    if restart.is_some() {
        fs::remove_file(marker).unwrap();
    } else {
        assert_eq!(call(&mut peer, json!({"op":"stop","thread":thread}))["reply"], "ok");
    }
    wait_until("the command to end", || !alive(command));
    assert!(kept, "retention removed the running command's working folder");
    assert_eq!(removal["code"], "refused", "{removal}");
    assert!(removal["message"].as_str().unwrap().contains("command"), "{removal}");
    assert!(path.is_dir());
    wait_until("the copy to be free again", || {
        call(&mut peer, request.clone())["reply"] == "copy-review"
    });
    choose(&mut peer, "one-day", "seven-days");
    wait_removed(&lever, &busy["copy_id"]);
    assert!(!path.exists());
}

fn start_second(peer: &mut UnixStream, work: &Path, thread: &str) -> u32 {
    fs::write(work.join("probe.py"), LISTENER).unwrap();
    let _ = fs::remove_file(work.join("server"));
    let sent = call(
        peer,
        json!({"op":"send","thread":thread,"instance":"fixture","cwd":work,"text":"prepare a listener"}),
    );
    assert_eq!(sent["turn"], 2);
    turn_events(peer, thread, 2);
    let pid = read_pid_file(&work.join("server"));
    wait_until("the second listener", || {
        resume(peer, thread)["turns"][1]["acts"][0]["state"] == "background"
    });
    pid
}

fn stop_first(script: &str) {
    let dir = TempDir::new();
    let lever = start(&dir.0);
    let work = dir.0.join("work");
    let mut peer = handshake(&lever.person);
    let thread = launch_listener(&mut peer, &work, script);
    let first = read_pid_file(&work.join("server"));
    wait_until("the first server", || {
        resume(&mut peer, &thread)["turns"][0]["acts"][0]["state"] == "background"
    });
    let first_port: u16 = fs::read_to_string(work.join("port")).unwrap().parse().unwrap();
    let second = start_second(&mut peer, &work, &thread);
    assert_ne!(first, second);
    assert_eq!(
        call(&mut peer, json!({"op":"stop","thread":thread,"turn":1}))["reply"],
        "ok"
    );
    wait_within(
        Duration::from_secs(9),
        "the earlier server and every worker to stop",
        || {
            !alive(first)
                && TcpStream::connect((Ipv4Addr::LOCALHOST, first_port)).is_err()
                && resume(&mut peer, &thread)["turns"][0]["acts"][0]["detail"] == "Stopped."
        },
    );
    let saved = resume(&mut peer, &thread);
    assert!(alive(second) && listening(&work), "{saved}");
    assert_eq!(saved["working"], true);
    assert_eq!(saved["turns"][1]["acts"].as_array().unwrap().len(), 1);
    assert_eq!(saved["turns"][1]["acts"][0]["state"], "background");
    assert_eq!(call(&mut peer, json!({"op":"stop","thread":thread}))["reply"], "ok");
    wait_until("the remaining server to stop", || !alive(second));
}

#[test]
fn stopping_an_earlier_turn_leaves_a_later_listener_in_the_same_thread_running() {
    stop_first(LISTENER);
}

#[test]
fn a_server_that_ignores_term_cannot_take_another_turn_down_with_it() {
    stop_first(&format!(
        "import signal\nsignal.signal(signal.SIGTERM, signal.SIG_IGN)\n{LISTENER}"
    ));
}

#[test]
fn stop_ends_every_worker_sharing_the_first_turns_socket() {
    stop_first(
        r#"import os, socket, time
from pathlib import Path

s = socket.socket()
s.bind(("127.0.0.1", 0))
s.listen()
Path("port").write_text(str(s.getsockname()[1]))
def worker():
    if not os.fork():
        deadline = time.monotonic() + 40
        while time.monotonic() < deadline and Path("probe.py").exists():
            time.sleep(0.05)
        os._exit(0)
worker()
worker()
Path("server").write_text(str(os.getpid()))
deadline = time.monotonic() + 40
while time.monotonic() < deadline and Path("probe.py").exists():
    if os.waitpid(-1, os.WNOHANG)[0]:
        worker()
    time.sleep(0.05)
"#,
    );
}

#[test]
fn a_server_keeps_one_act_as_it_adds_a_port_and_workers_and_closes_a_socket() {
    let dir = TempDir::new();
    let lever = start(&dir.0);
    let work = dir.0.join("work");
    let mut peer = handshake(&lever.person);
    let thread = launch_listener(
        &mut peer,
        &work,
        r#"import os, socket, time
from pathlib import Path

def until(name):
    deadline = time.monotonic() + 30
    while not Path(name).exists() and Path("probe.py").exists() and time.monotonic() < deadline:
        time.sleep(0.02)

u = socket.socket(socket.AF_UNIX)
u.bind("private.sock")
u.listen()
until("add")
s = socket.socket()
s.bind(("127.0.0.1", 0))
s.listen()
Path("port").write_text(str(s.getsockname()[1]))
until("fork")
if not os.fork():
    Path("worker").touch()
    until("end-worker")
    os._exit(0)
os.wait()
s.close()
Path("closed").touch()
until("finish")
"#,
    );
    let local = "Server on a local socket";
    wait_until("the first socket", || {
        resume(&mut peer, &thread)["turns"][0]["acts"][0]["title"] == local
    });
    let initial = resume(&mut peer, &thread)["turns"][0]["acts"][0]["act"].clone();
    fs::write(work.join("add"), "").unwrap();
    wait_until("the second socket", || listening(&work));
    let tcp = format!("Server on port {}", fs::read_to_string(work.join("port")).unwrap());
    for (step, ready, title) in [("fork", "worker", tcp.as_str()), ("end-worker", "closed", local)] {
        fs::write(work.join(step), "").unwrap();
        wait_until("the new socket state", || work.join(ready).exists());
        wait_within(Duration::from_secs(5), "the server title to follow the socket", || {
            let saved = resume(&mut peer, &thread);
            let acts = saved["turns"][0]["acts"].as_array().unwrap();
            assert_eq!(acts.len(), 1, "{acts:?}");
            assert_eq!(acts[0]["act"], initial);
            assert_eq!(acts[0]["state"], "background");
            acts[0]["title"] == title
        });
    }
    fs::write(work.join("finish"), "").unwrap();
    wait_until("the server to end", || resume(&mut peer, &thread)["working"] == false);
}

#[test]
fn stop_beside_the_latest_command_leaves_a_wait_and_an_earlier_server_alone() {
    let dir = TempDir::new();
    let lever = start(&dir.0);
    let work = dir.0.join("work");
    let mut peer = handshake(&lever.person);
    let thread = launch_listener(&mut peer, &work, LISTENER);
    let first = read_pid_file(&work.join("server"));
    wait_until("the earlier listener", || resume(&mut peer, &thread)["working"] == true);
    let request = |text| json!({"op":"send","thread":thread,"instance":"fixture","cwd":work,"text":text});
    assert_eq!(call(&mut peer, request("set a wait"))["turn"], 2);
    let ask = read_until(&mut peer, |event| event["event"] == "request");
    assert_eq!(ask["title"], "set_wait");
    let answer = json!({"op":"answer","thread":thread,"request":ask["request"],"answer":"once"});
    assert_eq!(call(&mut peer, answer)["reply"], "ok");
    assert_eq!(text_of(&turn_events(&mut peer, &thread, 2)), "scheduled");
    let waits = |peer: &mut UnixStream| call(peer, json!({"op":"waits"}))["waits"].clone();
    let before = waits(&mut peer);
    assert_eq!(before.as_array().unwrap().len(), 1);
    fs::remove_file(work.join("server")).unwrap();
    assert_eq!(call(&mut peer, request("prepare a listener"))["turn"], 3);
    turn_events(&mut peer, &thread, 3);
    let last = read_pid_file(&work.join("server"));
    wait_until("the latest server", || {
        resume(&mut peer, &thread)["turns"][2]["acts"][0]["state"] == "background"
    });
    let act = resume(&mut peer, &thread)["turns"][2]["acts"][0]["act"].clone();
    for malformed in [
        json!({"op":"stop","thread":thread,"act":act}),
        json!({"op":"stop-command","thread":thread,"act":act,"turn":3}),
        json!({"op":"stop-command","thread":thread,"act":"missing"}),
        json!({"op":"stop-command","thread":"elsewhere","act":act}),
    ] {
        assert_eq!(call(&mut peer, malformed)["reply"], "error");
    }
    let stop = json!({"op":"stop-command","thread":thread,"act":act});
    assert_eq!(call(&mut peer, stop.clone())["reply"], "ok");
    wait_until("the latest server to end", || {
        !alive(last) && resume(&mut peer, &thread)["turns"][2]["acts"][0]["state"] == "stopped"
    });
    let saved = resume(&mut peer, &thread);
    assert_eq!(call(&mut peer, stop)["reply"], "error");
    assert_eq!(waits(&mut peer), before);
    assert_eq!(saved["turns"][2]["acts"][0]["detail"], "Stopped.");
    assert!(alive(first) && saved["turns"][0]["acts"][0]["state"] == "background");
    assert_eq!(call(&mut peer, json!({"op":"stop","thread":thread}))["reply"], "ok");
    wait_until("the earlier server to end", || !alive(first));
}

#[test]
fn a_listener_launched_by_a_helper_after_the_parent_finishes_stays_with_the_helper() {
    let dir = TempDir::new();
    let lever = quick_idle(&dir.0, codex_instance("fixture", "Fixture", &dir.0));
    let work = dir.0.join("work");
    fs::create_dir(&work).unwrap();
    fs::write(work.join("probe.py"), LISTENER).unwrap();
    let mut peer = handshake(&lever.person);
    let sent = call(
        &mut peer,
        json!({"op":"send","instance":"fixture","cwd":work,"text":"let a helper serve"}),
    );
    let thread = sent["thread"].as_str().unwrap();
    assert_eq!(text_of(&turn_events(&mut peer, thread, 1)), "Working.");
    let inspect = |peer: &mut UnixStream| {
        let response = call(
            peer,
            json!({"op":"inspect-activity","request":7,"query":{"action":"read"}}),
        );
        let rows = response["report"]["threads"].as_array().unwrap();
        assert_eq!(rows.len(), 1, "{response}");
        assert_eq!(rows[0]["thread"], thread);
        rows[0].clone()
    };
    std::thread::sleep(Duration::from_millis(500));
    let active = inspect(&mut peer);
    assert_eq!(active["helpers"].as_array().unwrap().len(), 1, "{active}");
    let owner = &active["helpers"][0];
    assert_eq!(owner["turn"], 1);
    assert!(owner["id"].is_string());
    fs::write(work.join("launch"), "").unwrap();
    wait_until("the helper to start the server", || listening(&work));
    std::thread::sleep(Duration::from_secs(2));
    let saved = resume(&mut peer, thread);
    let serving = inspect(&mut peer);
    let pid = read_pid_file(&work.join("server"));
    fs::write(work.join("finish"), "").unwrap();
    let jobs: Vec<_> = serving["processes"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|process| process["pid"] == pid)
        .collect();
    let [job] = jobs.as_slice() else { panic!("{serving}") };
    assert_eq!(job["role"], "command", "{serving}");
    assert_eq!(job["helper"], owner["id"]);
    assert_eq!(job["turn"], owner["turn"]);
    assert_eq!(serving["helpers"], json!([]), "{serving}");
    let helper = &saved["turns"][0]["subagents"][0];
    let acts = &helper["acts"];
    assert_eq!(helper["state"], "done");
    assert_eq!(acts[0]["state"], "done", "{acts}");
    assert_eq!(acts[1]["state"], "background", "{acts}");
    assert_eq!(saved["turns"][0]["acts"], json!([]));
    assert_eq!(saved["working"], true);
    wait_until("the helper's listener to end", || {
        let ended = resume(&mut peer, thread);
        let job = &ended["turns"][0]["subagents"][0]["acts"][1];
        job["state"] == "failed" && job["detail"] == "Ended with exit code 7." && ended["working"] == false
    });
    let ended = inspect(&mut peer);
    assert_eq!(ended["working"], false, "{ended}");
    assert_eq!(ended["helpers"], json!([]));
    assert!(
        ended["processes"]
            .as_array()
            .unwrap()
            .iter()
            .all(|process| process["pid"] != pid)
    );
}

#[test]
fn a_native_command_lists_its_listener_once_and_never_hides_a_separate_server() {
    use std::os::unix::fs::PermissionsExt;

    for (handed_off, executable) in [(false, false), (true, false), (false, true)] {
        let dir = TempDir::new();
        let work = dir.0.join("work");
        let other = work.join("other");
        fs::create_dir_all(&other).unwrap();
        fs::write(other.join("probe.py"), LISTENER).unwrap();
        let probe = work.join("probe.py");
        fs::write(&probe, format!("#!/usr/bin/env python3\n{LISTENER}")).unwrap();
        if executable {
            fs::set_permissions(&probe, fs::Permissions::from_mode(0o700)).unwrap();
        }
        let lever = start(&dir.0);
        let mut peer = handshake(&lever.person);
        let sent = call(
            &mut peer,
            json!({"op":"send","instance":"fixture","cwd":work,"text":"start two listeners"}),
        );
        let thread = sent["thread"].as_str().unwrap();
        turn_events(&mut peer, thread, 1);
        wait_until("both listeners", || listening(&work) && listening(&other));
        let server = |path: &Path| format!("Server on port {}", fs::read_to_string(path.join("port")).unwrap());
        let independent = server(&other);
        wait_until("the separate server", || {
            let saved = resume(&mut peer, thread);
            saved["turns"][0]["acts"]
                .as_array()
                .unwrap()
                .iter()
                .any(|job| job["title"] == independent)
        });
        let saved = resume(&mut peer, thread);
        let acts = saved["turns"][0]["acts"].as_array().unwrap();
        assert_eq!(acts.len(), 2, "{acts:?}");
        assert_eq!(acts[0]["state"], "background");
        assert_eq!(acts[1]["title"], independent);
        let target = if handed_off {
            let next = call(
                &mut peer,
                json!({"op":"send","thread":thread,"text":"hand off the server"}),
            );
            assert_eq!(next["turn"], 2);
            turn_events(&mut peer, thread, 2);
            wait_until("the surviving listener on its own turn", || {
                resume(&mut peer, thread)["turns"][0]["acts"][2]["state"] == "background"
            });
            let listed = resume(&mut peer, thread);
            assert_eq!(listed["turns"][0]["acts"][2]["title"], server(&work));
            listed["turns"][0]["acts"][2]["act"].clone()
        } else {
            acts[0]["act"].clone()
        };
        let stop = json!({"op":"stop-command","thread":thread,"act":target});
        assert_eq!(call(&mut peer, stop)["reply"], "ok");
        wait_until("the selected listener to stop", || {
            let saved = resume(&mut peer, thread);
            let states = saved["turns"][0]["acts"].as_array().unwrap();
            !listening(&work)
                && states
                    .iter()
                    .any(|job| job["act"] == target && job["state"] == "stopped")
        });
        let saved = resume(&mut peer, thread);
        let states = saved["turns"][0]["acts"].as_array().unwrap();
        assert_eq!(states.len(), 2 + usize::from(handed_off));
        assert_eq!(states[0]["state"], if handed_off { "done" } else { "stopped" });
        assert_eq!(states[1]["state"], "background");
        assert!(listening(&other));
        fs::write(other.join("finish"), "").unwrap();
        wait_until("the other listener to finish", || !listening(&other));
    }
}

#[test]
fn a_follow_up_cannot_take_over_a_process_group_still_stopping() {
    let dir = TempDir::new();
    let lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    fs::write(dir.0.join("ignore-background-stop"), "").unwrap();
    let (thread, turn) = send(&mut peer, None, "leave a command with a child");
    turn_events(&mut peer, &thread, turn);
    let child = read_pid_file(&dir.0.join("child"));
    assert_eq!(call(&mut peer, json!({"op":"stop","thread":thread}))["reply"], "ok");
    wait_until("the harness to receive Stop", || dir.0.join("terminated").exists());
    assert!(alive(child));
    let early = call(&mut peer, json!({"op":"send","thread":thread,"text":"again"}));
    assert_eq!(early["code"], "working", "{early}");
    wait_within(Duration::from_secs(9), "the stopped group to end", || !alive(child));
    let (_, next) = send(&mut peer, Some(&thread), "again");
    assert_eq!(next, 2);
    assert_eq!(text_of(&turn_events(&mut peer, &thread, next)), "answered");
}

#[test]
fn an_unanswered_native_command_stop_never_escalates_to_a_group_stop() {
    let dir = TempDir::new();
    let lever = start(&dir.0);
    let work = dir.0.join("work");
    fs::create_dir(&work).unwrap();
    fs::write(dir.0.join("ignore-background-stop"), "").unwrap();
    let mut peer = handshake(&lever.person);
    let first = call(
        &mut peer,
        json!({"op":"send","instance":"fixture","cwd":work,"text":"leave a command with a child"}),
    );
    let thread = first["thread"].as_str().unwrap();
    turn_events(&mut peer, thread, 1);
    let second = start_second(&mut peer, &work, thread);
    assert_eq!(
        call(&mut peer, json!({"op":"stop","thread":thread,"turn":1}))["reply"],
        "ok"
    );
    wait_until("the harness to receive Stop", || dir.0.join("terminated").exists());
    std::thread::sleep(Duration::from_secs(6));
    let saved = resume(&mut peer, thread);
    assert!(alive(second) && listening(&work));
    assert_eq!(saved["turns"][1]["acts"][0]["state"], "background");
    let command = &saved["turns"][0]["acts"][0];
    assert_eq!(command["state"], "background");
    assert!(
        command["detail"].as_str().unwrap().contains("Stop the thread"),
        "{command}"
    );
    assert_eq!(call(&mut peer, json!({"op":"stop","thread":thread}))["reply"], "ok");
    wait_until("the whole thread to stop", || !alive(second));
}

#[test]
fn stopping_one_command_keeps_a_second_on_the_same_turn_running() {
    let dir = TempDir::new();
    let lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    let (thread, turn) = send(&mut peer, None, "leave two commands");
    turn_events(&mut peer, &thread, turn);
    let saved = resume(&mut peer, &thread);
    let act = &saved["turns"][0]["acts"][1]["act"];
    let terminal = promotion::terminal(&dir.0, &lever);
    assert!(terminal(&["stop-command", &thread, act.as_str().unwrap()], "").0);
    wait_until("the selected command to stop", || {
        resume(&mut peer, &thread)["turns"][0]["acts"][1]["detail"] == "Stopped."
    });
    let saved = resume(&mut peer, &thread);
    assert_eq!(saved["working"], true);
    assert_eq!(saved["turns"][0]["acts"][0]["state"], "background");
    let (_, next) = send(&mut peer, Some(&thread), "check the build");
    assert_eq!(text_of(&turn_events(&mut peer, &thread, next)), "Checked.");
    assert_eq!(resume(&mut peer, &thread)["working"], false);
}

#[test]
fn machine_activity_rechecks_an_attached_process_before_it_listens() {
    review_attached_process(false);
}

#[test]
fn machine_activity_keeps_an_unreported_worker_stoppable_after_the_fallback_harness_exits() {
    review_attached_process(true);
}

fn review_attached_process(after_idle: bool) {
    use crowbar_protocol::lever::{ActivityState, ActivityThread};

    let dir = TempDir::new();
    let work = dir.0.join("work");
    fs::create_dir(&work).unwrap();
    fs::write(dir.0.join("with-forks"), "").unwrap();
    fs::write(
        work.join("probe.py"),
        r#"import os, time
from pathlib import Path

Path("child").write_text(str(os.getpid()))
deadline = time.monotonic() + 30
while Path("probe.py").exists() and time.monotonic() < deadline:
    time.sleep(.01)
"#,
    )
    .unwrap();
    fs::write(dir.0.join("record-pids"), "").unwrap();
    let (lever, mut person, parent) = delegate_parent_using(&dir.0, &work, || {
        if after_idle {
            quick_idle(&dir.0, codex_instance("fixture", "Fixture", &dir.0))
        } else {
            start(&dir.0)
        }
    });
    let mut drawer = handshake(&lever.surface);
    let side = call(
        &mut drawer,
        json!({"op":"ask-side","source":{
        "thread":parent,"instance":"fixture","cwd":work,"model":"fixture","effort":"high","project":null},
        "draft_key":format!("{:032x}",1),"text":"prepare a listener after the turn"}),
    );
    let child = side["thread"].as_str().unwrap_or_else(|| panic!("{side}"));
    assert_eq!(text_of(&turn_events(&mut drawer, child, 1)), "Preparing.");
    let sent = call(
        &mut person,
        json!({"op":"send","thread":parent,"text":"until released"}),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
    let mut inspect =
        |query: Value| call(&mut person, json!({"op":"inspect-activity","request":7,"query":query}))["report"].clone();
    let preview = json!({"action":"preview","thread":parent});
    let first = inspect(preview.clone());
    assert_eq!(first["targets"].as_array().unwrap().len(), 1, "{first}");
    if after_idle {
        std::thread::sleep(Duration::from_millis(300));
    }
    fs::write(work.join("launch"), "").unwrap();
    let pid = read_pid_file(&work.join("child"));
    if after_idle {
        let harness = read_pid_file(&dir.0.join(format!("pids-{child}")));
        wait_until("the side to retire without the worker", || {
            !alive(harness) && lever.log_text().contains(&format!("for {child} after idle timeout"))
        });
        assert!(alive(pid));
    }
    let direct = inspect(json!({"action":"preview","thread":child}));
    let updated = inspect(preview);
    let machine = inspect(json!({"action":"read"}));
    let stale = inspect(json!({"action":"stop","thread":parent,"preview":first["preview"]}));
    assert_eq!(stale["view"], "unavailable", "{direct} {updated} {stale}");
    assert!(alive(pid));
    assert_eq!(direct["targets"][0]["thread"], child, "{direct} {updated}");
    if after_idle {
        assert_eq!(direct["targets"][0]["background_processes"], 1, "{direct}");
        assert_eq!(updated["targets"][1]["background_processes"], 1, "{updated}");
    } else {
        assert_eq!(direct["targets"][0]["session_processes"], true, "{direct}");
    }
    assert_eq!(updated["targets"][1]["thread"], child, "{updated}");
    assert_ne!(updated["preview"], first["preview"]);
    let rows: Vec<ActivityThread> = serde_json::from_value(machine["threads"].clone()).unwrap();
    let row = rows.iter().find(|row| row.thread == child).unwrap();
    assert_eq!(row.state(), ActivityState::Finished);
    assert!(row.can_stop(), "{row:?}");
    assert!(row.processes.iter().any(|p| p.pid == pid));
    assert!(rows.iter().find(|row| row.thread == parent).unwrap().attached_work);
    let stopped = inspect(json!({"action":"stop","thread":parent,"preview":updated["preview"]}));
    assert_eq!(stopped["view"], "stopped", "{stopped}");
    wait_until("the reviewed process to end", || !alive(pid));
}
