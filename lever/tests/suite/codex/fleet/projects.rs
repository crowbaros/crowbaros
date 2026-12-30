mod owner;

use super::*;
use crowbar_protocol::lever::{
    FleetProjectCall, LinkedProject, LinkedProjectReply as Answer, LinkedProjectRequest as Request, OwnedThread,
    ProjectOffer, ProjectPreferences, ProjectReport, ProjectStart, ProjectVisit, TurnState,
};
use std::path::Path;

pub(super) fn project(machine: &RunningLever, folder: &Path, origin: Option<&str>) -> String {
    std::fs::create_dir_all(folder).unwrap();
    if let Some(url) = origin {
        git2::Repository::init(folder).unwrap().remote("origin", url).unwrap();
    }
    let mut person = handshake(&machine.person);
    let reply = call(&mut person, json!({"op":"open-project","path":folder}));
    assert_eq!(reply["reply"], "project-saved", "{reply}");
    reply["project"].as_str().unwrap().to_owned()
}

pub(super) fn share(machine: &RunningLever, pair: &FleetPair, project: &str) -> (UnixStream, FleetDestination) {
    let mut control = handshake(&machine.person);
    let action = FleetRequest::ShareProject {
        pair: pair.clone(),
        project: project.into(),
        listen: loopback(),
    };
    let FleetReply::SharingProject {
        pair: selected,
        project: shared,
        address,
    } = request(&mut control, action)
    else {
        panic!("missing project route")
    };
    assert_eq!(&selected, pair);
    assert_eq!(shared, project);
    assert!(address.ip().is_loopback());
    write(&mut control, FleetRequest::Wait {});
    (
        control,
        FleetDestination {
            pair: pair.reversed(),
            address,
        },
    )
}

fn frame(action: Request) -> ClientRequest {
    ClientRequest::LinkedProject(Box::new(action))
}

pub(super) fn ask(machine: &RunningLever, action: Request) -> Result<Answer, String> {
    let mut person = handshake(&machine.person);
    frame(action).write_to(&mut person).unwrap();
    loop {
        let reply: ServerMessage = crowbar_ipc::frames::read_frame(&mut person, 512 * 1024).unwrap();
        match reply {
            ServerMessage::Reply(Reply::LinkedProject(result)) => return Ok(*result),
            ServerMessage::Reply(Reply::Error { message, .. }) => return Err(message),
            ServerMessage::Reply(_) => panic!("expected a linked project reply"),
            ServerMessage::Event(_) => (),
        }
    }
}

pub(super) fn inspect(machine: &RunningLever, destination: &FleetDestination) -> (ProjectOffer, Vec<String>) {
    let Answer::Inspected { offer, suggestions } = ask(
        machine,
        Request::Inspect {
            destination: destination.clone(),
        },
    )
    .unwrap() else {
        panic!("missing offer")
    };
    assert_eq!(offer.place.owner, destination.pair.peer.id);
    (offer, suggestions)
}

pub(super) fn link(
    machine: &RunningLever,
    local: &str,
    destination: &FleetDestination,
    offer: &ProjectOffer,
) -> LinkedProject {
    let action = Request::Link {
        local: local.into(),
        destination: destination.clone(),
        place: offer.place.clone(),
    };
    let Answer::Linked { link } = ask(machine, action).unwrap() else {
        panic!("missing link")
    };
    assert_eq!(link.place, offer.place);
    assert_eq!(link.local, local);
    assert_eq!(link.destination, *destination);
    link
}

fn visit(machine: &RunningLever, link: &LinkedProject, operation: ProjectVisit) -> ProjectReport {
    let action = Request::Visit {
        link: link.clone(),
        operation: Box::new(operation.clone()),
    };
    let Answer::Visited {
        link: visited,
        response,
    } = ask(machine, action).unwrap()
    else {
        panic!("missing result")
    };
    assert_eq!(visited, *link);
    assert!(operation.accepts(&link.place, &response), "{response:?}");
    *response
}

fn launch(start: &ProjectStart, key: &str, text: &str) -> ProjectVisit {
    ProjectVisit::Launch {
        key: key.into(),
        text: text.into(),
        expected: start.clone(),
        require_images: false,
    }
}

fn resolve(key: &str) -> ProjectVisit {
    ProjectVisit::Resolve { key: key.into() }
}

fn search(text: &str) -> ProjectVisit {
    ProjectVisit::Threads {
        query: text.into(),
        offset: 0,
    }
}

fn opened(target: &OwnedThread) -> ProjectVisit {
    ProjectVisit::Open {
        target: target.clone(),
        before: None,
    }
}

fn threads(machine: &RunningLever) -> Vec<Value> {
    call(&mut handshake(&machine.person), json!({"op":"list"}))["threads"]
        .as_array()
        .unwrap()
        .clone()
}

#[test]
fn every_linked_project_guide_example_uses_the_live_contract() {
    let examples: Vec<_> = include_str!("../../../../linked-projects.md")
        .split("```json\n")
        .skip(1)
        .map(|block| serde_json::from_str::<Value>(block.split_once("```").unwrap().0).unwrap())
        .collect();
    let [profile, request, response, start_thread, receipt] = examples.as_slice() else {
        panic!("Cover every linked project example")
    };
    let choices = ProjectPreferences::read(&profile.to_string()).unwrap();
    assert_eq!(&serde_json::to_value(choices).unwrap(), profile);
    assert_eq!(
        &serde_json::to_value(frame(Request::Links { local: None })).unwrap(),
        request
    );
    let reply = Reply::LinkedProject(Box::new(Answer::Links {
        links: vec![],
        pairs: vec![],
    }));
    assert_eq!(&serde_json::to_value(reply).unwrap(), response);
    let directory = TempDir::new();
    let lever = start(&directory.0);
    let mut person = handshake(&lever.person);
    assert_eq!(&call(&mut person, request.clone()), response);

    let expected = ProjectStart {
        instance: Some("fixture".into()),
        mode: Some("read-only".into()),
        ..Default::default()
    };
    for (example, operation) in [
        (start_thread, launch(&expected, "page-1", "Check the last page")),
        (receipt, resolve("page-1")),
    ] {
        assert_eq!(&serde_json::to_value(&operation).unwrap(), example);
        assert_eq!(
            serde_json::from_value::<ProjectVisit>(example.clone()).unwrap(),
            operation
        );
    }
}

#[test]
fn linked_receipt_survives_a_lost_answer_restart_and_colliding_thread_ids() {
    let a = TempDir::new();
    let b = TempDir::new();
    let mut owner = start(&a.0);
    let mut visitor = start(&b.0);
    let pair = pair_machines(&owner, &visitor);
    let root = a.0.join("lever-home/Book");
    let id = project(&owner, &root, Some("git@example.org:editor/book.git"));
    let local = project(
        &visitor,
        &b.0.join("lever-home/Manuscript"),
        Some("https://example.org/editor/book.git"),
    );
    let wrong = project(&visitor, &b.0.join("lever-home/Ordinary"), None);
    let (route, destination) = share(&owner, &pair, &id);
    let (offer, suggestions) = inspect(&visitor, &destination);
    assert_eq!(offer.place.project, id);
    assert_eq!(offer.place.folder, root.to_str().unwrap());
    assert_eq!(suggestions, std::slice::from_ref(&local));
    assert!(!serde_json::to_string(&offer).unwrap().contains("example.org"));
    let mistake = link(&visitor, &wrong, &destination, &offer);
    assert!(
        ask(
            &visitor,
            Request::Link {
                local: local.clone(),
                destination: destination.clone(),
                place: offer.place.clone()
            }
        )
        .is_err()
    );
    ask(&visitor, Request::Unlink { link: mistake }).unwrap();
    let saved = link(&visitor, &local, &destination, &offer);
    let first = launch(&offer.start, "chapter-1", "Study the lighthouse");
    assert!(threads(&visitor).is_empty());
    assert!(threads(&owner).is_empty());
    assert!(matches!(
        visit(&visitor, &saved, resolve("chapter-1")),
        ProjectReport::Unknown { .. }
    ));
    let mut disconnected = handshake(&visitor.person);
    frame(Request::Visit {
        link: saved.clone(),
        operation: Box::new(first.clone()),
    })
    .write_to(&mut disconnected)
    .unwrap();
    wait_until("the owner to accept the turn", || !threads(&owner).is_empty());
    drop(disconnected);
    let ProjectReport::Accepted {
        target,
        turn,
        start: choices,
        ..
    } = visit(&visitor, &saved, resolve("chapter-1"))
    else {
        panic!("missing launch receipt")
    };
    assert_eq!(turn, 1);
    assert_eq!(target.place, offer.place);
    assert_eq!(choices.instance.as_deref(), Some("fixture"));
    assert_eq!(choices.model.as_deref(), Some("fixture"));
    assert_eq!(choices.mode.as_deref(), Some("workspace-write+automatic"));
    assert!(threads(&visitor).is_empty());
    unrelated_thread(&visitor, &target.thread);
    let mut local_peer = handshake(&visitor.person);
    let unrelated = resume(&mut local_peer, &target.thread);
    assert_eq!(unrelated["turns"], json!([]));
    let mut person = handshake(&owner.person);
    wait_until("the owner's first turn", || {
        resume(&mut person, &target.thread)["turns"][0]["state"] != "working"
    });
    let accepted = visit(&visitor, &saved, first.clone());
    assert!(
        matches!(&accepted,ProjectReport::Accepted {target:found,turn:1,state:TurnState::Done,..} if found==&target),
        "{accepted:?}"
    );
    assert!(matches!(
        visit(&visitor, &saved, launch(&offer.start, "chapter-1", "Other message")),
        ProjectReport::Unavailable { .. }
    ));
    let ProjectReport::Threads { threads: results, .. } = visit(&visitor, &saved, search("LIGHTHOUSE")) else {
        panic!("missing search results")
    };
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].target, target);
    let ProjectReport::Opened { thread, turns, .. } = visit(&visitor, &saved, opened(&target)) else {
        panic!("missing owned thread")
    };
    assert_eq!(turns.len(), 1);
    assert_eq!(turns[0].message, "Study the lighthouse");
    assert_eq!(thread.start.mode, choices.mode);
    assert_eq!(thread.start.instance, choices.instance);
    assert_eq!(thread.start.model, choices.model);
    assert_eq!(thread.start.effort.as_deref(), Some("high"));
    let answer = ProjectVisit::Reply {
        key: "chapter-2".into(),
        target: target.clone(),
        expected: thread.start,
        text: "Review chapter two".into(),
    };
    let result = visit(&visitor, &saved, answer.clone());
    assert!(
        matches!(&result,ProjectReport::Accepted {target:found,turn:2,..} if found==&target),
        "{result:?}"
    );
    wait_until("both turns and their file comparisons to finish", || {
        let record = resume(&mut person, &target.thread);
        let turns = record["turns"].as_array().unwrap();
        turns.len() == 2
            && turns
                .iter()
                .all(|turn| turn["state"] == "done" && turn["changes"].is_object())
    });
    let record = resume(&mut person, &target.thread);
    assert_eq!(record["turns"].as_array().unwrap().len(), 2);
    assert_eq!(record["turns"][1]["message"], "Review chapter two");
    assert_eq!(resume(&mut local_peer, &target.thread)["turns"], unrelated["turns"]);
    let connection = rusqlite::Connection::open(owner.database()).unwrap();
    for table in ["task_groups", "tasks", "project_conversations"] {
        let count = connection
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| row.get::<_, i64>(0))
            .unwrap();
        assert_eq!(count, 0, "{table}");
    }
    drop(connection);
    drop(route);
    owner.kill_and_wait();
    assert!(
        matches!(visit(&visitor,&saved,search("review")),ProjectReport::Unavailable {reason} if reason.contains("incomplete"))
    );
    assert!(matches!(
        visit(&visitor, &saved, launch(&offer.start, "offline", "Wait for the owner")),
        ProjectReport::Unavailable { .. }
    ));
    assert_eq!(threads(&visitor).len(), 1);
    visitor.kill_and_wait();
    let visitor = start(&b.0);
    let Answer::Links { links, .. } = ask(&visitor, Request::Links { local: None }).unwrap() else {
        panic!("lost link")
    };
    assert_eq!(links, [saved]);
    let owner = start(&a.0);
    let (_control, destination) = share(&owner, &pair, &id);
    let (restored, ..) = inspect(&visitor, &destination);
    assert_eq!(restored.place, offer.place);
    let saved = link(&visitor, &local, &destination, &restored);
    assert_eq!(visit(&visitor, &saved, resolve("chapter-1")), accepted);
    assert_eq!(visit(&visitor, &saved, first), accepted);
    assert!(matches!(
        visit(&visitor, &saved, answer),
        ProjectReport::Accepted { turn: 2, .. }
    ));
    assert!(matches!(
        visit(&visitor, &saved, resolve("offline")),
        ProjectReport::Unknown { .. }
    ));
    assert_eq!(threads(&owner).len(), 1);
    let mut person = handshake(&owner.person);
    assert_eq!(resume(&mut person, &target.thread)["turns"], record["turns"]);
    assert_eq!(
        call(&mut person, json!({"op":"delete","thread":target.thread}))["reply"],
        "deleted"
    );
    assert!(matches!(
        visit(&visitor, &saved, resolve("chapter-1")),
        ProjectReport::Retired { .. }
    ));
    assert!(matches!(
        visit(
            &visitor,
            &saved,
            launch(&offer.start, "chapter-1", "Study the lighthouse")
        ),
        ProjectReport::Retired { .. }
    ));
    assert!(threads(&owner).is_empty());
}

#[test]
fn only_a_project_route_and_a_saved_link_can_start_work_and_stop_the_same_live_turn() {
    let a = TempDir::new();
    let b = TempDir::new();
    let owner = start(&a.0);
    let visitor = start(&b.0);
    let pair = pair_machines(&owner, &visitor);
    let root = a.0.join("lever-home/Ordinary");
    let local_path = b.0.join("lever-home/Reader");
    let id = project(&owner, &root, None);
    let local = project(&visitor, &local_path, None);
    std::fs::write(root.join("local-only"), "Keep this here").unwrap();
    let (mut control, destination) = share(&owner, &pair, &id);
    assert_eq!(
        report(&visitor, &destination, FleetCall::Pending {}),
        FleetReport::VerificationOnly {}
    );
    let (offer, suggestions) = inspect(&visitor, &destination);
    assert!(offer.repository.is_none() && suggestions.is_empty());
    let operation = launch(&offer.start, "begin", "wait");
    let raw = FleetCall::Project(Box::new(FleetProjectCall::Visit {
        place: offer.place.clone(),
        operation: Box::new(operation.clone()),
    }));
    rejected(&mut handshake(&visitor.person), contact(&destination, raw));
    let forged = LinkedProject {
        local: local.clone(),
        destination: destination.clone(),
        place: offer.place.clone(),
        name: offer.name.clone(),
    };
    let attempt = |link: LinkedProject| Request::Visit {
        link,
        operation: Box::new(operation.clone()),
    };
    assert!(ask(&visitor, attempt(forged.clone())).is_err());
    assert!(threads(&owner).is_empty());
    let saved = link(&visitor, &local, &destination, &offer);
    assert_eq!(saved, forged);
    assert!(!local_path.join("local-only").exists());
    let mut wrong = saved.clone();
    wrong.place.identity.push('0');
    assert!(ask(&visitor, attempt(wrong)).is_err());
    let mut changed = offer.start.clone();
    changed.mode = Some("full-access".into());
    assert!(matches!(
        visit(&visitor, &saved, launch(&changed, "forged", "wait")),
        ProjectReport::Unavailable { .. }
    ));
    let images = ProjectVisit::Launch {
        key: "images".into(),
        text: "A drawing".into(),
        expected: offer.start.clone(),
        require_images: true,
    };
    assert!(
        matches!(visit(&visitor,&saved,images),ProjectReport::Unavailable {reason} if reason.contains("Image generation"))
    );
    assert!(threads(&owner).is_empty());
    let ProjectReport::Accepted { target, turn, .. } = visit(&visitor, &saved, operation.clone()) else {
        panic!("missing launch")
    };
    let mut here = handshake(&owner.person);
    wait_until("the scripted harness to wait", || {
        resume(&mut here, &target.thread)["turns"][0]["answer"]
            .as_str()
            .is_some_and(|s| s.contains("waiting"))
    });
    let (_questions, questions) = route(&owner, &pair, &target.thread);
    assert!(ask(&visitor, Request::Inspect { destination: questions }).is_err());
    let ProjectReport::Opened { thread, .. } = visit(&visitor, &saved, opened(&target)) else {
        panic!("missing thread")
    };
    let reply = ProjectVisit::Reply {
        target: target.clone(),
        key: "busy".into(),
        text: "Do not steer".into(),
        expected: thread.start,
    };
    let busy = visit(&visitor, &saved, reply);
    assert!(
        matches!(&busy, ProjectReport::Unavailable { reason } if reason.contains("working")),
        "{busy:?}"
    );
    assert!(matches!(
        visit(&visitor, &saved, resolve("busy")),
        ProjectReport::Unknown { .. }
    ));
    let stop = |turn| ProjectVisit::Stop {
        target: target.clone(),
        turn,
    };
    assert!(matches!(
        visit(&visitor, &saved, stop(turn + 1)),
        ProjectReport::Unavailable { .. }
    ));
    assert_eq!(resume(&mut here, &target.thread)["turns"][0]["state"], "working");
    assert!(matches!(
        visit(&visitor, &saved, stop(turn)),
        ProjectReport::Stopping { .. }
    ));
    wait_until("the owner to stop", || {
        resume(&mut here, &target.thread)["turns"][0]["state"] == "stopped"
    });
    assert!(matches!(
        visit(&visitor, &saved, resolve("begin")),
        ProjectReport::Accepted {
            state: TurnState::Stopped,
            ..
        }
    ));
    std::fs::rename(&root, a.0.join("moved")).unwrap();
    std::fs::create_dir(&root).unwrap();
    assert!(matches!(
        visit(&visitor, &saved, launch(&offer.start, "replacement", "No work")),
        ProjectReport::Unavailable { .. }
    ));
    assert!(matches!(
        visit(&visitor, &saved, opened(&target)),
        ProjectReport::Unavailable { .. }
    ));
    assert_eq!(threads(&owner).len(), 1);
    revoke(&owner, &pair);
    assert!(read(&mut control).is_err());
    assert!(
        matches!(visit(&visitor,&saved,search("")),ProjectReport::Unavailable {reason} if reason.contains("incomplete"))
    );
    let removed = ask(&visitor, Request::Unlink { link: saved.clone() }).unwrap();
    assert_eq!(removed, Answer::Unlinked { link: saved.clone() });
    assert!(ask(&visitor, attempt(saved)).is_err());
    assert!(threads(&visitor).is_empty());
    assert_eq!(resume(&mut here, &target.thread)["turns"].as_array().unwrap().len(), 1);
}

#[test]
fn an_existing_thread_can_be_opened_and_answered_without_revealing_side_or_shared_history() {
    let a = TempDir::new();
    let b = TempDir::new();
    let owner = start(&a.0);
    let visitor = start(&b.0);
    let pair = pair_machines(&owner, &visitor);
    let root = a.0.join("lever-home/Pages");
    let id = project(&owner, &root, None);
    let local = project(&visitor, &b.0.join("lever-home/Other"), None);
    let mut person = handshake(&owner.person);
    let launched = call(
        &mut person,
        json!({"op":"launch-thread","project":id,"message":"Choose the heading"}),
    );
    let thread = launched["thread_id"].as_str().unwrap();
    wait_until("the ordinary owner turn", || {
        resume(&mut person, thread)["turns"][0]["state"] == "done"
    });
    let connection = rusqlite::Connection::open(owner.database()).unwrap();
    connection.execute(
        "INSERT INTO threads(id,title,cwd,harness_instance,harness_name,mode,created_at,updated_at,project_id,project_state)
         SELECT 't-private','Protected side',cwd,harness_instance,harness_name,mode,1,1,project_id,project_state FROM threads WHERE id=?1",[thread]).unwrap();
    connection
        .execute(
            "INSERT INTO thread_sides(child,parent,parent_turn,instance,cwd) VALUES('t-private',?1,1,'fixture',?2)",
            rusqlite::params![thread, root.to_str().unwrap()],
        )
        .unwrap();
    connection
        .execute(
            "INSERT INTO turns(thread_id,turn_number,message,answer,state,created_at,from_person,shares)
                        VALUES(?1,2,'Protected share','Protected attachment','done',1,1,'[]')",
            [thread],
        )
        .unwrap();
    connection
        .execute(
            "INSERT INTO turns(thread_id,turn_number,message,answer,state,created_at,from_person)
         VALUES(?1,3,'Read this','<shared-clipboard>Protected text</shared-clipboard>','done',1,1),
               (?1,4,'Request','Protected decision','done',1,1),
               (?1,5,'Another message','Protected steer','done',1,1)",
            [thread],
        )
        .unwrap();
    connection
        .execute(
            "INSERT INTO requests(id,thread_id,turn_number,kind,title,answers,state,seq)
         VALUES('decision',?1,4,'question','Choose','[]','answered',1)",
            [thread],
        )
        .unwrap();
    connection
        .execute(
            "INSERT INTO steers(thread_id,turn_number,text,at,seq,created_at)
         VALUES(?1,5,'Only here',0,1,1)",
            [thread],
        )
        .unwrap();
    connection.execute(
        "INSERT INTO threads(id,title,cwd,harness_instance,harness_name,mode,created_at,updated_at,project_id,project_state)
         SELECT 't-shared','Protected first message',cwd,harness_instance,harness_name,mode,1,1,project_id,project_state
         FROM threads WHERE id=?1", [thread],
    ).unwrap();
    connection
        .execute(
            "INSERT INTO turns(thread_id,turn_number,message,answer,state,created_at,from_person,shares)
         VALUES('t-shared',1,'Protected first message','Only on this machine','done',1,1,'[]')",
            [],
        )
        .unwrap();
    connection
        .execute(
            "UPDATE threads SET title='Protected summary',title_by='model' WHERE id=?1",
            [thread],
        )
        .unwrap();
    let (_control, destination) = share(&owner, &pair, &id);
    let (offer, _) = inspect(&visitor, &destination);
    let saved = link(&visitor, &local, &destination, &offer);
    assert!(
        matches!(visit(&visitor,&saved,search("Protected")),ProjectReport::Threads {threads,..} if threads.is_empty())
    );
    let side = OwnedThread {
        place: offer.place.clone(),
        thread: "t-private".into(),
    };
    assert!(matches!(
        visit(&visitor, &saved, opened(&side)),
        ProjectReport::Unavailable { .. }
    ));
    connection
        .execute("UPDATE thread_sides SET independent=1 WHERE child='t-private'", [])
        .unwrap();
    drop(connection);
    assert!(matches!(
        visit(&visitor, &saved, opened(&side)),
        ProjectReport::Unavailable { .. }
    ));
    let ProjectReport::Threads { threads: listed, .. } = visit(&visitor, &saved, search("")) else {
        panic!("missing shared list")
    };
    assert_eq!(listed.len(), 2);
    assert!(listed.iter().all(|row| !row.title.contains("Protected")));
    let target = OwnedThread {
        place: offer.place,
        thread: thread.into(),
    };
    let ProjectReport::Opened {
        thread: actual, turns, ..
    } = visit(&visitor, &saved, opened(&target))
    else {
        panic!("missing ordinary thread")
    };
    assert_eq!(turns.len(), 1);
    assert_eq!(turns[0].message, "Choose the heading");
    let reply = ProjectVisit::Reply {
        key: "reply".into(),
        target: target.clone(),
        text: "Use the second heading".into(),
        expected: actual.start,
    };
    let receipt = visit(&visitor, &saved, reply);
    assert!(matches!(receipt,ProjectReport::Accepted {turn:6,target:here,..} if here==target));
    assert!(threads(&visitor).is_empty());
}

fn with_linked_conversation(check: impl FnOnce(&rusqlite::Connection, &RunningLever, &LinkedProject, &OwnedThread)) {
    let a = TempDir::new();
    let b = TempDir::new();
    let owner = start(&a.0);
    let visitor = start(&b.0);
    let pair = pair_machines(&owner, &visitor);
    let project_id = project(&owner, &a.0.join("lever-home/Pages"), None);
    let local = project(&visitor, &b.0.join("lever-home/Other"), None);
    let mut person = handshake(&owner.person);
    let launched = call(
        &mut person,
        json!({"op":"launch-thread","project":project_id,"message":"Choose the heading"}),
    );
    let id = launched["thread_id"].as_str().unwrap();
    wait_until("the ordinary owner turn", || {
        resume(&mut person, id)["turns"][0]["state"] == "done"
    });
    let (_control, destination) = share(&owner, &pair, &project_id);
    let (offer, _) = inspect(&visitor, &destination);
    let saved = link(&visitor, &local, &destination, &offer);
    let target = OwnedThread {
        place: offer.place,
        thread: id.into(),
    };
    let db = rusqlite::Connection::open(owner.database()).unwrap();
    check(&db, &visitor, &saved, &target);
}

#[test]
fn linked_privacy_checks_the_entire_answer_before_sharing_a_turn_or_its_rewritten_title() {
    with_linked_conversation(|db, visitor, saved, target| {
        db.execute(
            "INSERT INTO turns(thread_id,turn_number,message,answer,state,created_at,from_person)
             VALUES(?1,2,'Second message','<shared-clipboard>Protected text</shared-clipboard>','done',2,1)",
            [&target.thread],
        )
        .unwrap();
        db.execute(
            "UPDATE threads SET title='Review protected text',title_by='model' WHERE id=?1",
            [&target.thread],
        )
        .unwrap();
        for prefix in ["", &"a".repeat(8200)] {
            db.execute(
                "UPDATE turns SET answer=?2||answer WHERE thread_id=?1 AND turn_number=2",
                rusqlite::params![target.thread, prefix],
            )
            .unwrap();
            let ProjectReport::Threads { threads, .. } = visit(visitor, saved, search("")) else {
                panic!("missing list")
            };
            let ProjectReport::Opened { thread, turns, .. } = visit(visitor, saved, opened(target)) else {
                panic!("missing thread")
            };
            let ProjectReport::Threads { threads: hits, .. } = visit(visitor, saved, search("Review protected")) else {
                panic!("missing results")
            };
            assert_eq!(threads.len(), 1);
            assert_eq!(
                (&threads[0].title[..], &thread.title[..], hits.len(), turns.len()),
                ("", "", 0, 1)
            );
            assert_eq!(turns[0].message, "Choose the heading");
            assert!(
                matches!(visit(visitor,saved,search("Second message")),ProjectReport::Threads{threads,..} if threads.is_empty())
            );
        }
    });
}

#[test]
fn linked_privacy_reports_working_until_the_last_subagent_finishes_without_offering_to_stop_a_finished_turn() {
    with_linked_conversation(|db, visitor, saved, target| {
        db.execute(
            "INSERT INTO subagents(id,thread_id,turn_number,harness_instance,harness_session_id,title,state,created_at,seq)
             VALUES('sub',?1,1,'fixture','sub-session','Check','working',1,1)",
            [&target.thread],
        ).unwrap();
        let ProjectReport::Threads { threads, .. } = visit(visitor, saved, search("")) else {
            panic!("missing list")
        };
        let ProjectReport::Opened { thread, turns, .. } = visit(visitor, saved, opened(target)) else {
            panic!("missing thread")
        };
        assert_eq!(threads.len(), 1);
        assert_eq!(threads[0], *thread);
        assert!(thread.title.is_empty() && turns.is_empty());
        assert_eq!((thread.state.as_str(), thread.turn), ("working", None));
        assert!(matches!(
            visit(
                visitor,
                saved,
                ProjectVisit::Stop {
                    target: target.clone(),
                    turn: 1
                }
            ),
            ProjectReport::Unavailable { .. }
        ));
        db.execute("UPDATE subagents SET state='done',ended_at=2 WHERE id='sub'", [])
            .unwrap();
        let ProjectReport::Opened { thread, turns, .. } = visit(visitor, saved, opened(target)) else {
            panic!("missing thread")
        };
        assert_eq!((thread.state.as_str(), thread.turn), ("done", Some(1)));
        assert_eq!(turns[0].message, "Choose the heading");
    });
}
