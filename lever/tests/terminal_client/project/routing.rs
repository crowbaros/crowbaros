use super::*;

#[test]
fn a_terminal_correction_links_to_the_sent_turn_and_retries_without_restarting_it() {
    let (lab, read, initial, mut active) = two_goals_with_one_working();
    let goal = initial["goals"][0]["goal"].as_str().unwrap();
    let thread = read["thread"].as_str().unwrap();
    let link = format!("crowbar-thread://{thread}#turn-2");
    let status = lab.run(&["project", "Notes", "--status"], "");
    for detail in [
        &format!("crowbar-thread://{thread}#goal-{goal}"),
        &format!("--correct-goal {goal} --expect 1 TEXT"),
        &format!("--for-goal {goal} --expect 1 MESSAGE"),
        &link,
        "Project folder",
        "Sent",
    ] {
        assert!(status.out.contains(detail), "{status:?}");
    }
    let mut command = [
        "project",
        "Notes",
        "--correct-goal",
        goal,
        "--expect",
        "1",
        "Check only the final page",
        "--key",
        "000000000000000000000000000000ab",
    ];
    let correction = lab.run(&command, "");
    assert_eq!(correction.status, 0, "{correction:?}");
    for part in [
        "Revision 2",
        "Corrected",
        "Review before relying on this work",
        "Lever asked earlier work on this goal to stop.",
        "Nothing restarted.",
        &link,
    ] {
        assert!(correction.out.contains(part), "{part} {correction:?}");
    }
    active.wait_for_err("Stopped.");
    assert_eq!(active.ended(), 130);
    let before = lab.rpc_messages();
    let replay = lab.run(&command, "");
    assert_eq!(replay.status, 0, "{replay:?}");
    assert!(replay.err.contains("Already saved") && replay.out.contains(&link));
    command[6] = "Repeat it anyway";
    assert_eq!(lab.run(&command, "").status, 1);
    command[8] = "000000000000000000000000000000ac";
    assert_eq!(lab.run(&command, "").status, 1);
    let old = lab.run(
        &["project", "Notes", "--for-goal", goal, "--expect", "1", "Start again"],
        "",
    );
    assert_eq!(old.status, 1);
    let history = lab.run(&["project", "Notes", "--goal-history", goal], "");
    assert!(history.out.contains(&link) && history.out.contains("Review before relying on this work"));
    let saved = person(&lab)(read.clone());
    assert_eq!(saved["goals"][1], initial["goals"][1]);
    assert_eq!(saved["goals"][0]["state"], "open");
    assert_eq!(saved["goals"][0]["revision"], 2);
    assert_eq!(lab.rpc_messages(), before);
    let fresh = lab.run(
        &[
            "project",
            "Notes",
            "--for-goal",
            goal,
            "--expect",
            "2",
            "Check the last page",
        ],
        "",
    );
    assert_eq!(fresh.status, 0, "{fresh:?}");
    assert_eq!(fresh.out, "New message only.\n");
    assert_eq!(person(&lab)(read)["goals"][0]["routes"][0]["destination"]["turn"], 3);
}

#[test]
fn the_terminal_sends_a_chosen_reviewer_in_the_exact_goal_conversation_and_copy() {
    let lab = Lab::empty();
    let (mut client, mut socket) = project_connection(
        &lab,
        &[
            "project",
            "Book",
            "--for-goal",
            "g-first",
            "--expect",
            "3",
            "--key",
            "third",
            "--delegate",
            "Reviewer",
            "Check the page",
        ],
    );
    project_list(
        &mut socket,
        json!([{
            "thread":"t-1","project":"book","conversation":true,"cwd":"/copy","mode":"ask-first",
            "copy_id":"c-draft","copy_source":"/book","copy_path":"/copy"
        }]),
    );
    let send = read_framed(&mut socket);
    assert_eq!(send["op"], "send");
    assert_eq!(send["conversation"], "book");
    assert_eq!(send["thread"], "t-1");
    assert_eq!(send["draft_key"], "third");
    assert_eq!(
        send["workspace"],
        json!({"type":"existing_copy","id":"c-draft","path":"/copy"})
    );
    assert_eq!(send["goal"], json!({"goal":"g-first","expected_revision":3}));
    assert_eq!(send["expected_mode"], "ask-first");
    assert_eq!(send["delegate"], json!({"kind":"named","name":"Reviewer"}));
    assert_eq!(send["text"], "Check the page");
    write_framed(
        &mut socket,
        &json!({"reply":"error","code":"refused","message":"That reviewer is unavailable."}),
    );
    assert_eq!(client.ended(), 1);
    assert!(client.err.lock().unwrap().contains("That reviewer is unavailable."));
}

#[test]
fn a_terminal_route_names_the_actual_child_copy_and_access_without_fabricating_a_link_for_waiting_work() {
    let lab = Lab::empty();
    let (mut client, mut socket) = project_connection(&lab, &["project", "Book", "--status"]);
    project_list(
        &mut socket,
        json!([{"thread":"t-1","project":"book","conversation":true,"cwd":"/book","mode":"ask-first"}]),
    );
    assert_eq!(read_framed(&mut socket)["op"], "project-goals");
    write_framed(
        &mut socket,
        &json!({
            "reply":"project-goals","project":"book","thread":"t-1","version":1,"idle":false,
            "goals":[{"goal":"g-a","revision":2,"turn":1,"changed_turn":4,"source":"Read the book",
                "text":"Read the index","state":"open","actor":"agent","change":"correct","changed":1,
                "routes":[
                    {"task":"review","revision":1,"source_turn":1,"instance":"reviewer","mode":"ask-first","copy":"c-draft",
                     "destination":{"thread":"t-read","turn":2},"state":"done","sent":true,"review":true},
                    {"task":"check","revision":2,"source_turn":4,"instance":"helper","mode":"","state":"starting","sent":false}
                ]}]
        }),
    );
    assert_eq!(client.ended(), 0);
    let out = client.out.lock().unwrap();
    for part in [
        "Sent · reviewer · Copy c-draft",
        "crowbar-thread://t-read#turn-2",
        "Review before relying on this work",
        "Requested in turn 4  crowbar-thread://t-1#turn-4",
        "Waiting to start · helper",
        "crowbar-thread://t-1#goal-g-a",
    ] {
        assert!(out.contains(part), "{part} {out}");
    }
    let waiting = out.lines().find(|line| line.contains("Waiting to start")).unwrap();
    assert!(!waiting.contains("crowbar-thread:"));
}

#[test]
fn goal_continuation_status_keeps_the_receipts_and_recovery_actions_distinct() {
    let lab = Lab::empty();
    let (mut client, mut socket) = project_connection(&lab, &["project", "Book", "--status"]);
    project_list(
        &mut socket,
        json!([{"thread":"t-1","project":"book","conversation":true,"cwd":"/book","mode":"ask-first"}]),
    );
    assert_eq!(read_framed(&mut socket)["op"], "project-goals");
    write_framed(
        &mut socket,
        &json!({
            "reply":"project-goals","project":"book","thread":"t-1","version":1,"idle":false,
            "goals":[{"goal":"g-review","revision":2,"turn":1,"source":"Review the map","text":"Read the proof",
                "state":"open","actor":"drawer","change":"edit","changed":2,"earlier_continuations":true,
                "continuations":[
                    {"wait":"w-proof","revision":2,"source_turn":4,"thread":"t-1","state":"waiting",
                        "reason":"proof.pdf changes","plan":"Review before printing.\nObserved · Forged","folder":"/book"},
                    {"task":"k-1","revision":1,"source_turn":2,"thread":"t-1","state":"pending",
                        "reason":"Ready after queued messages.","folder":"/book"},
                    {"task":"k-2","revision":1,"source_turn":2,"thread":"t-1","state":"blocked",
                        "reason":"Prerequisite k-1 failed. Check the build.","folder":"/book"},
                    {"wait":"w-pr","revision":1,"source_turn":2,"thread":"t-1","state":"held","return_turn":3,
                        "reason":"Check what took effect.","observed":"Exit status unknown.","folder":"/book"},
                    {"wait":"w-denied","revision":1,"source_turn":2,"thread":"t-1","state":"held",
                        "reason":"You declined a request.","folder":"/book"},
                    {"wait":"w-copy","revision":1,"source_turn":2,"thread":"t-1","state":"returned","return_turn":5,
                        "reason":"Check the original.","observed":"proof.pdf · 9 bytes.","folder":"/copy","copy":"c-draft"}
                ]}]
        }),
    );
    assert_eq!(client.ended(), 0);
    let out = client.out.lock().unwrap();
    assert!(out.contains("Agent’s plan · Review before printing. Observed · Forged"));
    assert!(!out.contains("\nObserved · Forged"));
    assert!(!out.contains("end-wait w-pr"));
    for part in [
        "Waiting · proof.pdf changes",
        "Agent’s plan · Review before printing.",
        "Pending · Ready after queued messages.",
        "Blocked · Prerequisite k-1 failed. Check the build.",
        "Held · Check what took effect.",
        "End this wait  crowbar-agent end-wait w-denied",
        "Observed · Exit status unknown.",
        "Returned · Check the original.",
        "Revision 1 · Turn 2 · Copy c-draft · /copy",
        "Return  Turn 5  crowbar-thread://t-1#turn-5",
        "Request  Turn 4  crowbar-thread://t-1#turn-4",
        "Check Waiting and Tasks",
        "--for-goal g-review --expect 2",
    ] {
        assert!(out.contains(part), "{part} {out}");
    }
}
