use super::*;

struct Machines {
    owner: RunningLever,
    visitor: RunningLever,
    route: UnixStream,
    link: LinkedProject,
    offer: ProjectOffer,
    here: TempDir,
    _there: TempDir,
}

impl Machines {
    fn new(fast: bool) -> Self {
        let here = TempDir::new();
        let there = TempDir::new();
        if fast {
            std::fs::write(here.0.join("full"), "").unwrap();
        }
        let owner = start(&here.0);
        let visitor = start(&there.0);
        let pair = pair_machines(&owner, &visitor);
        let root = here.0.join("lever-home/Book");
        let id = project(&owner, &root, None);
        let local = project(&visitor, &there.0.join("lever-home/Pages"), None);
        if fast {
            let mut person = handshake(&owner.person);
            let models = call(&mut person, json!({"op":"models","instance":"fixture","cwd":root}));
            assert_eq!(models["reply"], "models", "{models}");
            let start = json!({"instance":"fixture","model":"fixture","switches":{"fast":true}});
            let saved = call(
                &mut person,
                json!({"op":"set-project-start","project":id,"expected":{},"start":start}),
            );
            assert_eq!(saved["reply"], "project-saved", "{saved}");
        }
        let (route, destination) = share(&owner, &pair, &id);
        let (offer, _) = inspect(&visitor, &destination);
        let link = link(&visitor, &local, &destination, &offer);
        Self {
            owner,
            visitor,
            route,
            link,
            offer,
            here,
            _there: there,
        }
    }

    fn visit(&self, operation: ProjectVisit) -> ProjectReport {
        visit(&self.visitor, &self.link, operation)
    }

    fn launch(&self, key: &str, text: &str) -> ProjectReport {
        self.visit(launch(&self.offer.start, key, text))
    }

    fn reply(&self, target: &OwnedThread, key: &str, text: &str) -> ProjectReport {
        let ProjectReport::Opened { thread, .. } = self.visit(opened(target)) else {
            panic!("missing thread")
        };
        self.visit(ProjectVisit::Reply {
            target: target.clone(),
            expected: thread.start,
            key: key.into(),
            text: text.into(),
        })
    }

    fn finished(&self, target: &OwnedThread, turn: usize) -> Value {
        let mut peer = handshake(&self.owner.person);
        wait_until("the scripted owner turn", || {
            resume(&mut peer, &target.thread)["turns"][turn - 1]["state"] == "done"
        });
        resume(&mut peer, &target.thread)
    }

    fn add_image_provider(&self) -> UnixStream {
        std::fs::write(self.here.0.join("full"), "").unwrap();
        let mut person = handshake(&self.owner.person);
        let added = call(
            &mut person,
            json!({"op":"add-provider","provider":{
                "id":"local","kind":"openai-images","name":"Local","base_url":"http://127.0.0.1:8080","default_model":"illustrator"
            }}),
        );
        assert_eq!(added["reply"], "capability-status", "{added}");
        person
    }

    fn hold_launch(&self) -> (std::path::PathBuf, UnixStream) {
        self.hold(launch(&self.offer.start, "held", "Stop before launch"))
    }

    fn hold(&self, operation: ProjectVisit) -> (std::path::PathBuf, UnixStream) {
        let hold = self.here.0.join("hold-launch-catalog");
        std::fs::write(&hold, &self.link.place.folder).unwrap();
        let mut visitor = handshake(&self.visitor.person);
        frame(Request::Visit {
            link: self.link.clone(),
            operation: Box::new(operation),
        })
        .write_to(&mut visitor)
        .unwrap();
        wait_until("the owner to check its launch catalog", || {
            self.here.0.join("checking-launch-catalog").exists()
        });
        (hold, visitor)
    }

    fn change_during_launch(&mut self, before: Value, change: Value) {
        std::fs::write(self.here.0.join("full"), "").unwrap();
        std::fs::write(self.here.0.join("second-model"), "").unwrap();
        let mut person = handshake(&self.owner.person);
        let saved = call(&mut person, json!({"op":"set-new-thread","new_thread":before}));
        assert_eq!(saved["reply"], "new-thread", "{saved}");
        self.offer = inspect(&self.visitor, &self.link.destination).0;
        assert_eq!(self.offer.start.instance.as_deref(), Some("fixture"));
        if let Some(mode) = before["mode"].as_str() {
            assert_eq!(self.offer.start.mode.as_deref(), Some(mode));
        }
        let (hold, mut visitor) = self.hold_launch();
        let saved = call(&mut person, change.clone());
        std::fs::remove_file(hold).unwrap();
        assert!(
            matches!(saved["reply"].as_str(), Some("new-thread" | "last-pick")),
            "{saved}"
        );
        let frame = read_until(&mut visitor, |v| v.get("reply").is_some());
        let ServerMessage::Reply(Reply::LinkedProject(answer)) = serde_json::from_value(frame.clone()).unwrap() else {
            panic!("expected the visitor's report: {frame}")
        };
        assert!(
            matches!(*answer, Answer::Visited { response, .. } if matches!(*response, ProjectReport::Unavailable { .. })),
            "reviewed {:?}, change {change}, got {frame}",
            self.offer.start
        );
        assert!(matches!(self.visit(resolve("held")), ProjectReport::Unknown { .. }));
        assert!(threads(&self.owner).is_empty() && threads(&self.visitor).is_empty());
    }
}

#[test]
fn clearing_read_only_during_harness_selection_cannot_give_a_linked_launch_unrestricted_access() {
    Machines::new(false).change_during_launch(
        json!({"instance":"fixture","mode":"read-only"}),
        json!({"op":"set-new-thread","new_thread":{}}),
    );
}

#[test]
fn changing_an_inherited_model_effort_or_switch_during_harness_selection_requires_a_fresh_launch() {
    for after in [
        json!({"instance":"fixture","model":"basic"}),
        json!({"instance":"fixture","model":"fixture","effort":"high"}),
        json!({"instance":"fixture","model":"fixture","switches":{"fast":true}}),
    ] {
        Machines::new(false).change_during_launch(
            json!({"instance":"fixture","model":"fixture"}),
            json!({"op":"set-new-thread","new_thread":after}),
        );
    }
    Machines::new(false).change_during_launch(
        json!({}),
        json!({"op":"set-last-pick","last_pick":{"instance":"fixture","model":"basic"}}),
    );
}

#[test]
fn an_unconfirmed_exchange_warns_that_the_owner_may_still_accept_the_message_and_to_check_the_receipt() {
    let mut machines = Machines::new(false);
    machines.owner.kill_and_wait();
    let start = &machines.offer.start;
    for operation in [
        launch(start, "first", "Check the chapter"),
        ProjectVisit::Reply {
            target: OwnedThread {
                place: machines.link.place.clone(),
                thread: "original".into(),
            },
            expected: start.clone(),
            key: "second".into(),
            text: "Read again".into(),
        },
        resolve("first"),
    ] {
        let ProjectReport::Unavailable { reason } = machines.visit(operation) else {
            panic!("expected an unconfirmed exchange")
        };
        assert!(reason.contains("may still") && reason.contains("receipt"), "{reason}");
    }
    assert!(threads(&machines.visitor).is_empty());
}

#[test]
fn linked_launch_leaves_a_project_switch_unused_when_the_inherited_model_does_not_offer_it() {
    let mut machines = Machines::new(false);
    std::fs::write(machines.here.0.join("second-model"), "").unwrap();
    let mut person = handshake(&machines.owner.person);
    let models = call(
        &mut person,
        json!({"op":"models","instance":"fixture","cwd":machines.link.place.folder}),
    );
    assert_eq!(models["reply"], "models", "{models}");
    let choice = json!({"instance":"fixture","switches":{"fast":true}});
    let saved = call(
        &mut person,
        json!({"op":"set-project-start","project":machines.link.place.project,"expected":{},"start":choice}),
    );
    assert_eq!(saved["reply"], "project-saved", "{saved}");
    let saved = call(
        &mut person,
        json!({"op":"set-new-thread","new_thread":{"instance":"fixture","model":"basic"}}),
    );
    assert_eq!(saved["reply"], "new-thread", "{saved}");
    machines.offer = inspect(&machines.visitor, &machines.link.destination).0;
    assert_eq!(machines.offer.start.switches.get("fast"), Some(&true));
    let result = machines.launch("unused", "Check this page");
    let ProjectReport::Accepted { target, start, .. } = &result else {
        panic!("{result:?}")
    };
    assert_eq!(start.model.as_deref(), Some("basic"));
    assert!(start.switches.is_empty());
    let record = machines.finished(target, 1);
    assert!(record["switches"]["fast"].is_null());
}

#[test]
fn linked_launch_requiring_images_rechecks_the_image_harness_after_catalog_selection() {
    let machines = Machines::new(false);
    std::fs::write(machines.here.0.join("full"), "").unwrap();
    let program = machines.here.0.join("illustrator");
    std::os::unix::fs::symlink(crate::common::built_example("crowbar-stub-image"), &program).unwrap();
    let mut person = handshake(&machines.owner.person);
    let saved = call(
        &mut person,
        json!({"op":"update-instance","instance":{
            "id":"builtin-antigravity","kind":"antigravity","name":"Illustrator","enabled":true,"program":program,"args":["acp"]
        }}),
    );
    assert_eq!(saved["reply"], "instance", "{saved}");
    let probe = json!({"op":"check-instances","id":"builtin-antigravity"});
    call(&mut person, probe.clone());
    check_withdrawn_images(&machines, &mut person, true, |person| {
        std::fs::remove_file(program).unwrap();
        call(person, probe);
    });
}

#[test]
fn linked_launch_requiring_images_rechecks_the_folder_restriction_after_catalog_selection() {
    for alias in [true, false] {
        let machines = Machines::new(false);
        let mut person = machines.add_image_provider();
        let restricted = machines.here.0.join("restricted");
        std::fs::create_dir(&restricted).unwrap();
        let projects = json!([{"folder":restricted,"image_generation":{"mode":"off"}}]);
        let saved = call(
            &mut person,
            json!({"op":"set-project-capabilities","expected":[],"projects":projects}),
        );
        assert_eq!(saved["project_capabilities"], projects, "{saved}");
        check_withdrawn_images(&machines, &mut person, alias, |_| {
            std::fs::remove_dir(&restricted).unwrap();
            if alias {
                std::os::unix::fs::symlink(&machines.link.place.folder, &restricted).unwrap();
            }
        });
    }
}

fn check_withdrawn_images(
    machines: &Machines,
    person: &mut UnixStream,
    folders_available: bool,
    withdraw: impl FnOnce(&mut UnixStream),
) {
    let limits = json!([{"folder":machines.link.place.folder,"allowed":["fixture"]}]);
    let saved = call(
        person,
        json!({"op":"set-project-delegation","expected":[],"projects":limits}),
    );
    assert_eq!(saved["reply"], "ok", "{saved}");
    let status = json!({"op":"project-capability-status","scope":{"folder":machines.link.place.folder}});
    let ready = call(person, status.clone());
    assert_eq!(ready["state"], "ready", "{ready}");
    let (offer, _) = inspect(&machines.visitor, &machines.link.destination);
    assert_eq!(offer.start.instance.as_deref(), Some("fixture"));
    let (hold, mut visitor) = machines.hold(ProjectVisit::Launch {
        key: "illustrated".into(),
        expected: offer.start,
        text: "Illustrate this page".into(),
        require_images: true,
    });
    withdraw(person);
    let unavailable = call(person, status);
    if folders_available {
        assert_eq!(unavailable["reply"], "project-capability-status", "{unavailable}");
        assert_ne!(unavailable["state"], "ready", "{unavailable}");
    } else {
        assert_eq!(unavailable["code"], "project-error", "{unavailable}");
        assert!(
            unavailable["message"]
                .as_str()
                .unwrap()
                .contains("image generation limits"),
            "{unavailable}"
        );
    }
    std::fs::remove_file(hold).unwrap();
    let frame = read_until(&mut visitor, |v| v.get("reply").is_some());
    let ServerMessage::Reply(Reply::LinkedProject(answer)) = serde_json::from_value(frame.clone()).unwrap() else {
        panic!("expected the visitor's report: {frame}")
    };
    assert!(
        matches!(*answer, Answer::Visited { response, .. } if matches!(&*response, ProjectReport::Unavailable { reason } if reason.contains("Image generation"))),
        "{frame}"
    );
    assert!(matches!(
        machines.visit(resolve("illustrated")),
        ProjectReport::Unknown { .. }
    ));
    assert!(threads(&machines.owner).is_empty() && threads(&machines.visitor).is_empty());
    let plain = machines.launch("text-only", "Read this page");
    assert!(matches!(&plain, ProjectReport::Accepted { .. }), "{plain:?}");
}

#[test]
fn linked_launch_requiring_images_needs_writable_access_even_when_the_folder_has_a_provider() {
    let machines = Machines::new(false);
    let mut person = machines.add_image_provider();
    let route = call(
        &mut person,
        json!({"op":"project-capability-status","scope":{"folder":machines.link.place.folder}}),
    );
    assert_eq!(route["resolved"]["provider"], "local", "{route}");
    let saved = call(
        &mut person,
        json!({"op":"set-new-thread","new_thread":{"instance":"fixture","mode":"read-only"}}),
    );
    assert_eq!(saved["reply"], "new-thread", "{saved}");
    let (offer, _) = inspect(&machines.visitor, &machines.link.destination);
    assert_eq!(offer.start.mode.as_deref(), Some("read-only"));
    let result = machines.visit(ProjectVisit::Launch {
        key: "read-only-images".into(),
        expected: offer.start,
        text: "Illustrate this page".into(),
        require_images: true,
    });
    assert!(
        matches!(&result, ProjectReport::Unavailable { reason } if reason.contains("writable")),
        "{result:?}"
    );
    assert!(matches!(
        machines.visit(resolve("read-only-images")),
        ProjectReport::Unknown { .. }
    ));
    assert!(threads(&machines.owner).is_empty() && threads(&machines.visitor).is_empty());
    let (unchanged, _) = inspect(&machines.visitor, &machines.link.destination);
    assert_eq!(unchanged.start.mode.as_deref(), Some("read-only"));
    let restored = call(&mut person, json!({"op":"set-new-thread","new_thread":{}}));
    assert_eq!(restored["reply"], "new-thread", "{restored}");
    let (writable, _) = inspect(&machines.visitor, &machines.link.destination);
    let accepted = machines.visit(ProjectVisit::Launch {
        key: "writable-images".into(),
        expected: writable.start,
        text: "Illustrate this page".into(),
        require_images: true,
    });
    assert!(matches!(&accepted, ProjectReport::Accepted { .. }), "{accepted:?}");
}

#[test]
fn the_confirmed_switch_reaches_the_harness_and_the_saved_receipt() {
    let machines = Machines::new(true);
    assert_eq!(machines.offer.start.switches.get("fast"), Some(&true));
    let accepted = machines.launch("speed", "Which speed?");
    let ProjectReport::Accepted { target, start, .. } = &accepted else {
        panic!("{accepted:?}")
    };
    let record = machines.finished(target, 1);
    let receipt = machines.visit(resolve("speed"));
    assert_eq!(record["turns"][0]["answer"], "priority", "{accepted:?} {receipt:?}");
    assert_eq!(record["switches"]["fast"], true);
    assert_eq!(start.switches.get("fast"), Some(&true));
    assert!(
        matches!(receipt, ProjectReport::Accepted { start: saved, target: thread, .. }
        if &saved == start && &thread == target)
    );
    assert!(threads(&machines.visitor).is_empty());
}

#[test]
fn a_path_at_the_start_of_a_message_is_ordinary_text_for_launches_and_replies() {
    let machines = Machines::new(false);
    let first = "/etc/hosts looks wrong";
    let launch = machines.launch("path", first);
    let ProjectReport::Accepted { target, .. } = launch else {
        panic!("{launch:?}")
    };
    machines.finished(&target, 1);
    let second = "  /work/Book/chapter needs a title";
    let reply = machines.reply(&target, "next", second);
    assert!(
        matches!(&reply, ProjectReport::Accepted { target: owner, turn: 2, .. } if owner == &target),
        "{reply:?}"
    );
    let record = machines.finished(&target, 2);
    assert_eq!(record["turns"][0]["message"], first);
    assert_eq!(record["turns"][1]["message"].as_str().unwrap().trim(), second.trim());
    assert!(threads(&machines.visitor).is_empty());
}

#[test]
fn unsupported_messages_explain_what_to_edit_and_never_create_a_turn() {
    let machines = Machines::new(false);
    let ProjectReport::Accepted { target, .. } = machines.launch("first", "Check the headings") else {
        panic!("missing first turn")
    };
    machines.finished(&target, 1);
    let mut errors = Vec::new();
    for (name, text, hint) in [
        ("command", "  /fast on", "slash command"),
        ("control", "Chapter\u{7}two", "control"),
        ("direction", "Chapter\u{202e}two", "direction"),
    ] {
        let launch = format!("launch-{name}");
        let reply = format!("reply-{name}");
        for (key, response) in [
            (&launch, machines.launch(&launch, text)),
            (&reply, machines.reply(&target, &reply, text)),
        ] {
            let ProjectReport::Unavailable { reason } = response else {
                panic!("{key}: {response:?}")
            };
            assert!(!reason.contains(text));
            if !reason.to_lowercase().contains(hint) {
                errors.push((key.clone(), reason));
            }
            assert!(matches!(machines.visit(resolve(key)), ProjectReport::Unknown { .. }));
        }
    }
    assert_eq!(threads(&machines.owner).len(), 1);
    assert_eq!(machines.finished(&target, 1)["turns"].as_array().unwrap().len(), 1);
    assert!(threads(&machines.visitor).is_empty());
    assert!(errors.is_empty(), "{errors:?}");
}

#[test]
fn a_reply_reports_a_waiting_request_without_revealing_the_question() {
    let machines = Machines::new(false);
    let mut person = handshake(&machines.owner.person);
    let sent = call(
        &mut person,
        json!({"op":"send","project":machines.link.place.project,
        "cwd":machines.link.place.folder,"instance":"fixture","text":"Review questions"}),
    );
    let target = OwnedThread {
        place: machines.link.place.clone(),
        thread: sent["thread"].as_str().unwrap().into(),
    };
    assert_eq!(waiting(&mut person)["kind"], "question");
    let ProjectReport::Opened { thread, turns, .. } = machines.visit(opened(&target)) else {
        panic!("missing waiting thread")
    };
    assert!(thread.waiting && turns.is_empty());
    let answer = machines.reply(&target, "waiting", "Do not answer the question");
    let ProjectReport::Unavailable { reason } = answer else {
        panic!("{answer:?}")
    };
    assert!(!reason.contains("Which draft") && !reason.contains("Which section"));
    assert!(matches!(
        machines.visit(resolve("waiting")),
        ProjectReport::Unknown { .. }
    ));
    assert_eq!(
        resume(&mut person, &target.thread)["turns"].as_array().unwrap().len(),
        1
    );
    assert!(
        reason.contains("request") && reason.contains("owning machine"),
        "{reason}"
    );
}

#[test]
fn revoking_a_pair_during_harness_selection_withdraws_the_launch_while_the_person_socket_stays_open() {
    let mut machines = Machines::new(false);
    let (hold, mut visitor) = machines.hold_launch();
    let mut person = handshake(&machines.owner.person);
    let preview = json!({"op":"preview-project-archive","project":machines.link.place.project});
    let checking = call(&mut person, preview.clone());
    assert_eq!(checking["reply"], "error", "{checking}");
    assert!(
        checking["message"].as_str().unwrap().contains("in progress"),
        "{checking}"
    );
    revoke(&machines.owner, &machines.link.destination.pair.reversed());
    assert!(read(&mut machines.route).is_err());
    std::fs::remove_file(hold).unwrap();
    let catalog = call(
        &mut person,
        json!({"op":"models","instance":"fixture","cwd":machines.link.place.folder}),
    );
    assert_eq!(catalog["reply"], "models", "{catalog}");
    wait_until("the owner to settle every pending launch in the project", || {
        call(&mut person, preview.clone())["reply"] == "project-archive-preview"
    });
    let owned = threads(&machines.owner);
    assert!(owned.is_empty(), "work started after revocation: {owned:?}");
    assert!(threads(&machines.visitor).is_empty());
    let FleetReply::List { pairs, .. } = request(&mut machines.route, FleetRequest::List {}) else {
        panic!("the person socket should remain usable")
    };
    assert!(pairs.is_empty());
    let frame = read_until(&mut visitor, |v| v.get("reply").is_some());
    let ServerMessage::Reply(Reply::LinkedProject(answer)) = serde_json::from_value(frame.clone()).unwrap() else {
        panic!("expected the visitor's report: {frame}")
    };
    assert!(
        matches!(*answer, Answer::Visited { response, .. } if matches!(*response, ProjectReport::Unavailable { .. })),
        "{frame}"
    );
}

#[test]
fn stop_all_during_harness_selection_refuses_the_visitor_without_closing_the_project_route() {
    let mut machines = Machines::new(false);
    let (hold, mut visitor) = machines.hold_launch();
    let mut surface = handshake(&machines.owner.surface);
    let stopped = call(&mut surface, json!({"op":"stop-all"}));
    std::fs::remove_file(hold).unwrap();
    assert_eq!(stopped["stopped"], json!([]), "{stopped}");
    let catalog = call(
        &mut surface,
        json!({"op":"models","instance":"fixture","cwd":machines.link.place.folder}),
    );
    assert_eq!(catalog["reply"], "models", "{catalog}");
    machines.route.set_nonblocking(true).unwrap();
    loop {
        match crate::common::read_frame(&mut machines.route) {
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => break,
            Ok(event) if event.get("event").is_some() => (),
            other => panic!("unexpected answer on the owner's share-project route: {other:?}"),
        }
    }
    let frame = read_until(&mut visitor, |v| v.get("reply").is_some());
    let ServerMessage::Reply(Reply::LinkedProject(answer)) = serde_json::from_value(frame.clone()).unwrap() else {
        panic!("expected the visitor's report: {frame}")
    };
    let Answer::Visited { response, .. } = *answer else {
        panic!("{frame}")
    };
    assert!(
        matches!(*response, ProjectReport::Unavailable { reason } if reason.contains("stopped")),
        "{frame}"
    );
    assert!(matches!(machines.visit(resolve("held")), ProjectReport::Unknown { .. }));
    assert!(threads(&machines.owner).is_empty() && threads(&machines.visitor).is_empty());
    let ProjectReport::Accepted { target, .. } = machines.launch("held", "Stop before launch") else {
        panic!("missing launch after Stop")
    };
    machines.finished(&target, 1);
    assert_eq!(threads(&machines.owner).len(), 1);
}
