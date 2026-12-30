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

#[test]
fn goal_alternatives_cannot_clear_the_choice_as_its_final_write_is_authorized() {
    let mut versions = Versions::returned(false);
    let saved = versions.saved();
    let (selected, preview) = versions.preview(1);
    let apply = json!({"op":"integrate-copies","project":versions.project,
        "goal":{"goal":versions.goal,"expected_revision":1},
        "action":{"type":"apply","copies":versions.copies(),"selected":selected,"preview":preview["digest"]}});
    let clear = json!({"op":"versions","thread":versions.thread,"group":versions.group["group"],
        "review":saved["review"],"selected":[]});
    let pair = &mut versions.work.pair;
    let idle = pair.service.wait_poll_fds();
    let start = pair.service.handle_request(40, true, false, &apply, &mut pair.log);
    assert_eq!(start.reply, None);
    let deadline = Instant::now() + LIMIT;
    while pair.count("goal_integrations") == 0 {
        let wake = pair.service.on_wake(&mut pair.log);
        assert!(wake.replies.iter().all(|reply| reply.peer_id != 40));
        assert!(
            Instant::now() < deadline,
            "Apply did not link the destination to the goal"
        );
        std::thread::yield_now();
    }
    ready(pair, &idle);
    let applying = pair.service.wait_poll_fds();
    let start = pair.service.handle_request(41, true, false, &clear, &mut pair.log);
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
        "Clear succeeded on the same wake as authorization: {answer}"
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
