use super::*;

fn ready(pair: &Pair, previous: &[i32]) {
    let now = pair.service.wait_poll_fds();
    let mut workers = now.into_iter().filter(|fd| !previous.contains(fd));
    let mut waiting = [libc::pollfd {
        fd: workers.next().expect("worker to report back"),
        events: libc::POLLIN,
        revents: 0,
    }];
    assert!(workers.next().is_none());
    assert_eq!(
        crowbar_lever::sys::poll(&mut waiting, LIMIT.as_millis() as i32).unwrap(),
        1
    );
    assert_eq!(waiting[0].revents & libc::POLLNVAL, 0);
}

fn idle(versions: &mut Versions) -> Vec<i32> {
    versions.work.compared(&versions.thread, 3);
    versions.work.pair.service.wait_poll_fds()
}

fn reach_final_copy_check(versions: &mut Versions) -> Vec<i32> {
    let (selected, preview) = versions.preview(1);
    assert_eq!(preview["files"].as_array().unwrap().len(), 1, "{preview}");
    let apply = json!({"op":"integrate-copies","project":versions.project,
        "goal":{"goal":versions.goal,"expected_revision":1},
        "action":{"type":"apply","copies":versions.copies(),"selected":selected,"preview":preview["digest"]}});
    let idle = idle(versions);
    let pair = &mut versions.work.pair;
    let start = pair.service.handle_request(40, true, false, &apply, &mut pair.log);
    assert_eq!(start.reply, None);
    let deadline = Instant::now() + LIMIT;
    while pair.count("goal_integrations") == 0 {
        ready(pair, &idle);
        let wake = pair.service.on_wake(&mut pair.log);
        assert!(wake.replies.iter().all(|reply| reply.peer_id != 40));
        assert!(
            Instant::now() < deadline,
            "Apply did not link the destination to the goal"
        );
    }
    ready(pair, &idle);
    idle
}

fn change_during_scan(kind: &str, after_authorization: bool) {
    let mut versions = Versions::returned(false);
    let folder = Path::new(versions.group["tasks"][1]["copy"]["copy_path"].as_str().unwrap());
    fs::write(folder.join("z-figure"), "a".repeat(512 * 1024)).unwrap();
    versions.saved();
    let idle = reach_final_copy_check(&mut versions);
    let mut request = json!({"op":"change-goal","version":1,"project":versions.project,"thread":versions.thread,
        "key":format!("{:032x}",2),"change":{"kind":kind,"goal":versions.goal,"expected_revision":1}});
    if kind != "stop" {
        request["change"]["text"] = json!("Keep the whole chapter as it is.");
    }
    let pair = &mut versions.work.pair;
    let wake = pair.service.on_wake(&mut pair.log);
    assert!(wake.replies.iter().all(|reply| reply.peer_id != 40));
    let release = after_authorization.then(|| {
        ready(pair, &idle);
        pair.service.hold_write_authorization_for_test()
    });
    let changed = pair
        .service
        .handle_request(41, true, false, &request, &mut pair.log)
        .reply
        .unwrap();
    assert_eq!(changed["goal"]["revision"], 2, "{changed}");
    assert_eq!(changed["goal"]["change"], kind, "{changed}");
    assert_eq!(fs::read_to_string(pair.project.join("text")).unwrap(), ORIGINAL);
    if let Some(release) = release {
        release();
    }
    let receipt = project_reply(&mut pair.service, &mut pair.log, 40);
    assert_eq!(
        receipt["state"], "unchanged",
        "{kind} left writes to {}",
        receipt["written"]
    );
    assert_eq!(receipt["written"], json!([]));
    assert_eq!(fs::read_to_string(pair.project.join("text")).unwrap(), ORIGINAL);
}

#[test]
fn goal_alternatives_stop_during_the_final_copy_check_leaves_the_project_untouched() {
    change_during_scan("stop", false);
    change_during_scan("stop", true);
}

#[test]
fn goal_alternatives_correcting_the_instructions_during_the_final_copy_check_withdraws_apply() {
    change_during_scan("correct", false);
    change_during_scan("correct", true);
}

#[test]
fn goal_alternatives_editing_the_instructions_during_the_final_copy_check_withdraws_apply() {
    change_during_scan("edit", false);
    change_during_scan("edit", true);
}

fn hold_grant(versions: &mut Versions) -> impl FnOnce() + use<> {
    versions.saved();
    let idle = reach_final_copy_check(versions);
    let pair = &mut versions.work.pair;
    let wake = pair.service.on_wake(&mut pair.log);
    assert!(wake.replies.iter().all(|reply| reply.peer_id != 40));
    ready(pair, &idle);
    pair.service.hold_write_authorization_for_test()
}

fn expect_withdrawn(pair: &mut Pair, release: impl FnOnce()) {
    assert_eq!(fs::read_to_string(pair.project.join("text")).unwrap(), ORIGINAL);
    release();
    let receipt = project_reply(&mut pair.service, &mut pair.log, 40);
    assert_eq!(receipt["state"], "unchanged", "wrote {}", receipt["written"]);
    assert_eq!(receipt["written"], json!([]));
    assert_eq!(receipt["left"], json!(["text"]));
    assert_eq!(fs::read_to_string(pair.project.join("text")).unwrap(), ORIGINAL);
}

fn child_change_after_grant(promote: bool) {
    for index in [0, 1] {
        let mut versions = Versions::returned(false);
        let release = hold_grant(&mut versions);
        let task = &versions.group["tasks"][index];
        let child = task["child"].as_str().unwrap();
        let copy = Path::new(task["copy"]["copy_path"].as_str().unwrap()).join("text");
        let original = fs::read(&copy).unwrap();
        if promote {
            versions.work.child = child.into();
            let promoted = versions.work.promote();
            assert_eq!(promoted["reply"], "ok", "{promoted}");
        } else {
            let sent = person(
                &mut versions.work.pair,
                &json!({"op":"send","thread":child,"text":"Read this ending without editing it."}),
            );
            assert_eq!(sent["turn"], 2, "{sent}");
            versions.work.prompt_in(child, 2).unwrap();
            versions.work.finishes(child, 2);
        }
        assert_eq!(fs::read(&copy).unwrap(), original);
        expect_withdrawn(&mut versions.work.pair, release);
        assert_eq!(fs::read(copy).unwrap(), original);
    }
}

#[test]
fn goal_alternatives_promoting_either_chosen_child_withdraws_a_granted_write() {
    child_change_after_grant(true);
}

#[test]
fn goal_alternatives_a_new_turn_without_edits_in_either_chosen_child_withdraws_a_granted_write() {
    child_change_after_grant(false);
}

#[test]
fn goal_alternatives_continuing_a_chosen_assignment_withdraws_a_granted_write() {
    let mut versions = Versions::returned(false);
    let release = hold_grant(&mut versions);
    let child = versions.group["tasks"][1]["child"].as_str().unwrap();
    let work = &mut versions.work;
    let send = json!({"op":"send","thread":versions.thread,"conversation":versions.project,"draft_key":"read-again",
        "expected_mode":FULL,"workspace":{"type":"root","folder":work.pair.project},
        "goal":{"goal":versions.goal,"expected_revision":1},"text":"Have the second writer check the ending again."});
    let sent = by_person(&mut work.pair, &send);
    assert_eq!(sent["turn"], 4, "{sent}");
    work.prompt_in(&versions.thread, 4).unwrap();
    let assignment = with(
        "fake",
        &json!({"continue_child":child,"brief":"Read the ending without edits."}),
    );
    let given = receipt(&work.passes_on(&versions.thread, "read-again", &assignment));
    assert_eq!(given["tasks"][0]["child"], child);
    work.prompt_in(child, 2).unwrap();
    work.done(child, 2);
    expect_withdrawn(&mut work.pair, release);
}

#[test]
fn goal_alternatives_archiving_the_parent_withdraws_a_granted_recovery() {
    let mut versions = Versions::returned(false);
    versions.saved();
    let (selected, preview) = versions.preview(1);
    let applied = versions.integrate(
        1,
        json!({"type":"apply","copies":versions.copies(),
        "selected":selected,"preview":preview["digest"]}),
    );
    assert_eq!(applied["state"], "applied", "{applied}");
    let review = versions.integrate(1, json!({"type":"review","point":applied["point"]}));
    assert!(review["recovery"]["digest"].is_string(), "{review}");
    let request = json!({"op":"integrate-copies","project":versions.project,
        "goal":{"goal":versions.goal,"expected_revision":1},
        "action":{"type":"recover","point":applied["point"],"preview":review["recovery"]["digest"]}});
    let pair = &mut versions.work.pair;
    let file = pair.project.join("text");
    let saved = fs::read(&file).unwrap();
    assert_ne!(saved, ORIGINAL.as_bytes());
    let idle = idle(&mut versions);
    let pair = &mut versions.work.pair;
    let start = pair.service.handle_request(40, true, false, &request, &mut pair.log);
    assert_eq!(start.reply, None);
    ready(pair, &idle);
    let wake = pair.service.on_wake(&mut pair.log);
    assert!(wake.replies.iter().all(|reply| reply.peer_id != 40));
    ready(pair, &idle);
    let wake = pair.service.on_wake(&mut pair.log);
    assert!(wake.replies.iter().all(|reply| reply.peer_id != 40));
    ready(pair, &idle);
    let release = pair.service.hold_write_authorization_for_test();
    archive(&mut versions.work, &versions.thread, true);
    release();
    let pair = &mut versions.work.pair;
    let reply = project_reply(&mut pair.service, &mut pair.log, 40);
    assert_eq!(fs::read(file).unwrap(), saved, "{reply}");
    assert_eq!(reply["reply"], "error", "{reply}");
}

#[test]
fn goal_alternatives_archiving_the_child_or_parent_withdraws_a_granted_write() {
    for parent in [false, true] {
        let mut versions = Versions::returned(false);
        let release = hold_grant(&mut versions);
        let child = versions.group["tasks"][1]["child"].as_str().unwrap();
        archive(&mut versions.work, if parent { &versions.thread } else { child }, true);
        expect_withdrawn(&mut versions.work.pair, release);
    }
}

#[test]
fn goal_alternatives_deleting_a_chosen_child_withdraws_a_granted_write() {
    let mut versions = Versions::returned(false);
    let release = hold_grant(&mut versions);
    let child = versions.group["tasks"][0]["child"].as_str().unwrap();
    let pair = &mut versions.work.pair;
    let deleting = pair.service.handle_request(
        PERSON,
        true,
        false,
        &json!({"op":"delete","thread":child}),
        &mut pair.log,
    );
    assert!(deleting.reply.is_none(), "{:?}", deleting.reply);
    pair.harness.push_event(HarnessEvent::SessionDeleted {
        thread_id: child.into(),
        result: Ok(()),
    });
    pair.service.on_harness_readable(&mut pair.log);
    versions
        .work
        .rows_until(|work| work.text("SELECT count(*)||'' FROM threads WHERE id=?1", child) == "0");
    expect_withdrawn(&mut versions.work.pair, release);
}

#[test]
fn goal_alternatives_an_unchosen_child_can_leave_without_withdrawing_a_granted_write() {
    let mut versions = Versions::returned(true);
    let release = hold_grant(&mut versions);
    versions.work.child = versions.group["tasks"][2]["child"].as_str().unwrap().into();
    assert_eq!(versions.work.promote()["reply"], "ok");
    release();
    let pair = &mut versions.work.pair;
    let receipt = project_reply(&mut pair.service, &mut pair.log, 40);
    assert_eq!(receipt["state"], "applied", "{receipt}");
    assert_eq!(receipt["written"], json!(["text"]));
    assert_eq!(
        fs::read_to_string(pair.project.join("text")).unwrap(),
        "Start\nTwo\nMiddle\nFour\nFive\n"
    );
}

#[test]
fn goal_alternatives_a_closed_connection_withdraws_a_granted_write_during_the_final_copy_check() {
    let mut versions = Versions::returned(false);
    let release = hold_grant(&mut versions);
    let pair = &mut versions.work.pair;
    pair.service.on_peer_gone(40);
    release();
    assert_unchanged_history(versions);
}

#[test]
fn goal_alternatives_shutdown_withdraws_a_granted_write_before_joining_the_worker() {
    let mut versions = Versions::returned(false);
    let release = hold_grant(&mut versions);
    versions.work.pair.service.release_on_shutdown_for_test(release);
    versions.work = versions.work.restart();
    assert_unchanged_history(versions);
}

fn assert_unchanged_history(mut versions: Versions) {
    let pair = &mut versions.work.pair;
    let history = by_person(
        pair,
        &json!({"op":"integrate-copies","project":versions.project,"action":{"type":"history"}}),
    );
    let receipt = &history["receipts"][0];
    assert_eq!(receipt["state"], "unchanged", "wrote {}", receipt["written"]);
    assert_eq!(receipt["written"], json!([]));
    assert_eq!(fs::read_to_string(pair.project.join("text")).unwrap(), ORIGINAL);
}

fn change_choice_during_apply(after_scan: bool) {
    let mut versions = Versions::returned(false);
    let saved = versions.saved();
    let idle = reach_final_copy_check(&mut versions);
    let pair = &mut versions.work.pair;
    let mut choice = json!({"op":"versions","thread":versions.thread,"group":versions.group["group"],
        "review":saved["review"],"selected":[]});
    if after_scan {
        let wake = pair.service.on_wake(&mut pair.log);
        assert!(wake.replies.iter().all(|reply| reply.peer_id != 40));
        ready(pair, &idle);
        choice["selected"] = json!([versions.group["tasks"][1]["task"]]);
    }
    let applying = pair.service.wait_poll_fds();
    let start = pair.service.handle_request(41, true, false, &choice, &mut pair.log);
    assert_eq!(start.reply, None);
    ready(pair, &applying);
    assert_eq!(fs::read_to_string(pair.project.join("text")).unwrap(), ORIGINAL);
    let wake = pair.service.on_wake(&mut pair.log);
    let answer = wake
        .replies
        .into_iter()
        .find(|reply| reply.peer_id == 41)
        .unwrap()
        .message;
    let receipt = project_reply(&mut pair.service, &mut pair.log, 40);
    assert_eq!(receipt["state"], "applied", "{receipt}");
    assert_eq!(
        fs::read_to_string(pair.project.join("text")).unwrap(),
        "Start\nTwo\nMiddle\nFour\nFive\n"
    );
    assert_eq!(
        answer["reply"], "error",
        "The choice changed on the same wake as authorization: {answer}"
    );
    assert!(
        answer["message"]
            .as_str()
            .unwrap()
            .contains("applying changes from this choice")
    );
    assert_eq!(versions.review(), saved);
    let cleared = versions.choose(&saved, &[]);
    assert_eq!(cleared["reply"], "versions", "{cleared}");
    assert!(
        cleared["versions"]
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row["alternative"]["chosen"].is_null())
    );
}

#[test]
fn goal_alternatives_cannot_change_the_choice_on_either_side_of_the_final_copy_check() {
    change_choice_during_apply(false);
    change_choice_during_apply(true);
}
