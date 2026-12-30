use super::*;

fn goal(id: &str, text: &str, state: &str) -> Value {
    json!({"goal":id,"revision":1,"turn":1,"source":"Read","text":text,
        "state":state,"actor":"terminal","change":"add","changed":1})
}

#[test]
fn a_lost_handoff_warns_that_sync_can_send_the_brief_before_offering_the_command() {
    let lab = Lab::empty();
    let (mut client, mut peer) = project_connection(&lab, &["project", "Book", "--status"]);
    project_list(
        &mut peer,
        json!([{"thread":"t-book","project":"book","conversation":true,"cwd":"/book","mode":"ask-first"}]),
    );
    assert_eq!(read_framed(&mut peer)["op"], "project-goals");
    let reply = json!({"reply":"project-goals","project":"book","thread":"t-book","version":1,"idle":false,
        "goals":[goal("g-review","Check the index","open")],
        "status":{"g-review":{"kind":"waiting","next":"Check the assignment.","tasks":[
            {"id":"task-review","group":"group-review","thread":"t-book","turn":2,"state":"working",
                "paired":{"origin":{"id":"A","name":"Reader"},"revision":1,"instance":"fixture",
                    "model":"fixture","effort":"high","access":"commands",
                    "view":{"direction":"outgoing","machine":{"id":"B","name":"Writer"},"thread":"t-owner",
                        "state":"unsent","unconfirmed":true,"handoff":true}}}]}}});
    write_framed(&mut peer, &reply);
    assert_eq!(client.ended(), 0);
    let shown = client.out.lock().unwrap();
    let sync = shown.find("fleet sync t-book task-review IP:PORT").unwrap();
    assert!(!shown.contains("fleet receipt"), "{shown}");
    assert!(
        shown
            .find("Check the owner first. If the brief never arrived, fleet sync can send it.")
            .is_some_and(|warning| warning < sync),
        "{shown}"
    );
}

#[test]
fn goal_status_terminal_ranks_across_pages_and_names_the_same_requests_results_and_sources() {
    let lab = Lab::empty();
    let (mut client, mut peer) = project_connection(&lab, &["project", "Book", "--status"]);
    project_list(
        &mut peer,
        json!([
            {"thread":"t-book","project":"book","conversation":true,"cwd":"/book","mode":"ask-first"},
            {"thread":"t-side","project":"book","title":"Another draft","cwd":"/book","mode":"ask-first"}
        ]),
    );
    let query = read_framed(&mut peer);
    assert_eq!(query["op"], "project-goals");
    assert_eq!(query["thread"], "t-book");
    let reply = json!({"reply":"project-goals","project":"book","thread":"t-book","version":1,"idle":false,
    "next":32, "goals":[
        goal("g-closed","Cover printed","finished"),
        goal("g-review","Check the index","open"),
        goal("g-wait","Check the dates","open")
    ],
    "status":{
        "g-closed":{"kind":"finished","next":"Reopen to continue."},
        "g-review":{"kind":"review","next":"Compare the results.",
            "instruction_turn":4,"decisions":[{"thread":"t-reader","turn":3,"request":"r-choice"}],
            "evidence":[{"kind":"file","state":"stale","path":"proof.pdf","thread":"t-reader","turn":3,"revision":1},
                        {"kind":"note","state":"unavailable","thread":"t-book","turn":2,"revision":1}],
            "result":{"thread":"t-reader","turn":3,"revision":1,"state":"done","excerpt":"Index ready.","task":"task-one"},
            "changes":{"thread":"t-reader","turn":3,"files":2,"incomplete":false},
            "check":{"thread":"t-reader","turn":3,"id":"act-one","state":"failed"}},
        "g-wait":{"kind":"waiting","next":"Waiting for a notification.",
            "wait":{"thread":"t-book","turn":2,"id":"wait-one","what":"New index","held":false}}
    }});
    write_framed(&mut peer, &reply);
    let mut next = query;
    next["after"] = json!(32);
    assert_eq!(read_framed(&mut peer), next);
    let page = json!({"reply":"project-goals","project":"book","thread":"t-book","version":1,"idle":false,
    "goals":[
        goal("g-stopped","Set aside","stopped"),
        goal("g-working","Review the map","open"),
        goal("g-ask","Use the new key","open")
    ],
    "status":{
        "g-stopped":{"kind":"stopped","next":"Check before resuming."},
        "g-working":{"kind":"underway","next":"Follow the map."},
        "g-ask":{"kind":"decision","next":"Open each request.",
            "requests":[{"thread":"t-writer","turn":4,"request":"r-one"},
                        {"thread":"t-writer","turn":4,"request":"r-two","share":true}],
                "desktop_asks":[{"thread":"t-writer","turn":4,"id":"ra-ask"}],
            "tasks":[{"id":"task-key","group":"group-key","thread":"t-book","turn":2,"state":"working",
                "purpose":"Check the key","child":{"thread":"t-writer","turn":4},"copy":"copy-key"}]}
    }});
    write_framed(&mut peer, &page);
    assert_eq!(client.ended(), 0);
    let shown = client.out.lock().unwrap();
    let order = [
        "Use the new key",
        "Check the index",
        "Review the map",
        "Check the dates",
        "Cover printed",
        "Set aside",
    ];
    let places = order.map(|title| shown.find(title).unwrap());
    assert!(places.is_sorted(), "{shown}");
    assert_eq!(shown.matches("r-one").count(), 1);
    assert_eq!(shown.matches("r-two").count(), 1);
    assert_eq!(shown.matches("ra-ask").count(), 1);
    for detail in [
        "Waiting for you",
        "Ready to review",
        "Underway",
        "Open each request.",
        "Index ready.",
        "Lever observed proof.pdf · Stale",
        "Agent read a project note · Unavailable",
        "Your latest message  crowbar-thread://t-book#turn-4",
        "Answered request  r-choice  crowbar-thread://t-reader#turn-3",
        "2 files changed",
        "Test command failed",
        "act-one",
        "task-one",
        "task-key",
        "group-key",
        "copy-key",
        "wait-one",
        "New index",
        "crowbar-thread://t-reader#turn-3-reply",
        "crowbar-thread://t-writer#turn-4",
    ] {
        assert!(shown.contains(detail), "missing {detail} in {shown}");
    }
    assert!(!shown.contains("Another draft"));
}
