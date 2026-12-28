use super::*;

#[test]
fn project_status_distinguishes_refused_work_from_waits_and_shows_the_project_setting() {
    let lab = Lab::empty();
    let (mut client, mut connection) = project_connection(&lab, &["project", "Book", "--status"]);
    project_list(
        &mut connection,
        json!([{"thread":"t-1","project":"book","conversation":true,"cwd":"/book","mode":"ask-first"}]),
    );
    assert_eq!(read_framed(&mut connection)["op"], "project-goals");
    write_framed(
        &mut connection,
        &json!({
            "reply":"project-goals","project":"book","thread":"t-1","version":1,"idle":false,
            "capacity":{"running":1,"waiting":2,"limit":1,"source":"project","tasks":[
                {"parent":"t-2","task":"task-index","purpose":"Read the index"},
                {"parent":"t-1","task":"task-notes","purpose":"Check citations","goal":"g-one","revision":1,
                 "position":1,"waiting_for":"Waiting for a place in this project. Limit of 1 delegate at once."},
                {"parent":"t-1","task":"task-draft","goal":"g-two","revision":2,"waiting_for":"Unlock the keyring to go on."}
            ]},
            "status":{"g-one":{"kind":"waiting","next":"Read the tasks.","tasks":[
                {"id":"task-notes","group":"source-group","thread":"t-1","turn":1,"state":"starting",
                 "purpose":"Check citations","waiting":"Old wait text"}
            ]}},
            "goals":[{"goal":"g-one","revision":1,"turn":1,"source":"Read","text":"Check the references",
                "state":"open","actor":"terminal","change":"add","changed":1,"stop_when":"Before publishing",
                "scope":{"groups":1,"queued":0,"starting":1,"working":0,"waits":0,"reports":0,"background":0},
                "routes":[{"revision":1,"source_turn":1,"task":"task-refused","instance":"reviewer","mode":"",
                    "state":"refused","sent":false}]},
                {"goal":"g-two","revision":2,"turn":1,"source":"Read","text":"Write an ending",
                 "state":"open","actor":"drawer","change":"edit","changed":2,
                 "scope":{"groups":1,"queued":0,"starting":1,"working":0,"waits":0,"reports":0,"background":0}}]
        }),
    );
    assert_eq!(client.ended(), 0);
    let out = client.out.lock().unwrap();
    let mut remaining = out.as_str();
    for text in [
        "Project delegates · 1 running · 2 waiting",
        "Limit 1 · Project setting · Estimated cost unknown",
        "task-index  Read the index · Parent t-2 · Running",
        "Check the references",
        "task-notes  Check citations · Revision 1 · Waiting for a place in this project",
        "Queue position 1",
        "Stop when  Before publishing",
        "task-refused  Revision 1  Refused · Nothing queued · reviewer",
        "Write an ending",
        "task-draft · Revision 2 · Unlock the keyring to go on.",
    ] {
        remaining = remaining
            .split_once(text)
            .unwrap_or_else(|| panic!("missing {text} in {out}"))
            .1;
    }
    assert_eq!(out.matches("Check citations").count(), 1);
    assert!(out.contains("Group source-group"));
    assert!(!out.contains("Old wait text"));
    assert_eq!(out.matches("Queue position").count(), 1);
    assert_eq!(out.matches("Project delegates").count(), 1);
}

#[test]
fn a_stop_between_status_pages_discards_the_outdated_queue_before_printing() {
    let lab = Lab::empty();
    let (mut client, mut connection) = project_connection(&lab, &["project", "Book", "--status"]);
    project_list(
        &mut connection,
        json!([{"thread":"t-1","project":"book","conversation":true,"cwd":"/book","mode":"ask-first"}]),
    );
    let empty = json!({"running":0,"waiting":0,"limit":1,"source":"project","tasks":[]});
    let mut first = json!({"reply":"project-goals","project":"book","thread":"t-1","version":1,"idle":false,"next":32,
        "capacity":{"running":0,"waiting":1,"limit":1,"source":"project","tasks":[
            {"parent":"t-1","task":"task-draft","goal":"g-two","revision":1,"waiting_for":"Waiting on a stale copy"}]},
        "goals":[{"goal":"g-one","revision":1,"turn":1,"source":"Read","text":"Check the references",
        "state":"open","actor":"terminal","change":"add","changed":1}]});
    let second = json!({"reply":"project-goals","project":"book","thread":"t-1","version":1,"idle":true,
        "capacity":empty,"status":{"g-two":{"kind":"stopped","next":"Check what took effect.","tasks":[
            {"id":"task-draft","group":"source-group","thread":"t-1","turn":1,"state":"stopped"}]}},
        "goals":[{"goal":"g-two","revision":2,"turn":1,"source":"Read","text":"Write an ending",
        "state":"stopped","actor":"drawer","change":"stop","changed":2}]});
    for _ in 0..2 {
        let start = read_framed(&mut connection);
        assert_eq!(start["op"], "project-goals");
        assert!(start["after"].is_null());
        write_framed(&mut connection, &first);
        assert_eq!(read_framed(&mut connection)["after"], 32);
        write_framed(&mut connection, &second);
        first["capacity"] = empty.clone();
        first["idle"] = json!(true);
    }
    assert_eq!(client.ended(), 0);
    let out = client.out.lock().unwrap();
    assert!(!out.contains("stale copy"), "{out}");
    assert!(
        out.contains("0 running · 0 waiting") && out.contains("stopped"),
        "{out}"
    );
    assert_eq!(out.matches("Project delegates").count(), 1);
    assert_eq!(out.matches("Check the references").count(), 1);
}
