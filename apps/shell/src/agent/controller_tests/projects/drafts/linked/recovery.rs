use super::*;

fn opened(thread: LinkedThread) -> ProjectReport {
    ProjectReport::Opened {
        thread: Box::new(thread),
        turns: Vec::new(),
        before: None,
    }
}

fn list(start: ProjectStart, threads: Vec<LinkedThread>) -> ProjectReport {
    ProjectReport::Threads {
        start,
        threads,
        next: None,
    }
}

fn unavailable() -> ProjectReport {
    ProjectReport::Unavailable {
        reason: "Owner unavailable".into(),
    }
}

fn open(ctrl: &mut AgentController) {
    let (serial, _) = request(&pick(ctrl, Pick::Open("older".into())));
    quiet(&report(ctrl, serial, opened(thread())));
}

fn accepted(ctrl: &mut AgentController, serial: u64, key: String, turn: u64) {
    let row = LinkedThread {
        turn: Some(turn),
        ..thread()
    };
    let effects = report(
        ctrl,
        serial,
        ProjectReport::Accepted {
            key,
            target: row.target.clone(),
            turn,
            start: choices(),
            state: TurnState::Done,
        },
    );
    let (serial, read) = request(&effects);
    assert_eq!(
        read,
        Request::Visit {
            link: link(),
            operation: Box::new(Operation::Open {
                target: row.target.clone(),
                before: None
            }),
        }
    );
    quiet(&report(ctrl, serial, opened(row)));
    quiet(&pick(ctrl, Pick::Back));
}

#[test]
fn reconciling_an_offline_reply_leaves_the_new_thread_composer_and_local_drafts_intact() {
    for pending in [None, Some("A separate new thread")] {
        let mut ctrl = restored();
        act(&mut ctrl, ThreadAction::NewInProject("one".into()));
        ctrl.handle_intent(AgentIntent::DraftChanged("Private local work".into()));
        visit(&mut ctrl);
        if let Some(text) = pending {
            quiet(&pick(&mut ctrl, Pick::Compose));
            quiet(&pick(&mut ctrl, Pick::Edit(text.into())));
            quiet(&pick(&mut ctrl, Pick::Back));
        }
        open(&mut ctrl);
        quiet(&pick(&mut ctrl, Pick::Compose));
        quiet(&pick(&mut ctrl, Pick::Edit("A reply".into())));
        let drafts = archive(&pick(&mut ctrl, Pick::Send));
        let key = drafts
            .linked
            .iter()
            .find_map(|d| d.submitted.as_ref())
            .unwrap()
            .key
            .clone();
        let (serial, _) = request(&stored(&mut ctrl, &key, true));
        quiet(&report(&mut ctrl, serial, unavailable()));
        quiet(&pick(&mut ctrl, Pick::Back));
        quiet(&pick(&mut ctrl, Pick::Back));
        let (serial, _) = request(&pick(&mut ctrl, Pick::Open("older".into())));
        quiet(&report(&mut ctrl, serial, unavailable()));
        assert_eq!(view(&ctrl).composer().unwrap().target(), Some(&thread().target));
        let (serial, resolve) = request(&pick(&mut ctrl, Pick::Resolve));
        assert_eq!(
            resolve,
            Request::Visit {
                link: link(),
                operation: Box::new(Operation::Resolve { key: key.clone() }),
            }
        );
        accepted(&mut ctrl, serial, key, 2);
        let (serial, _) = request(&pick(&mut ctrl, Pick::Search));
        quiet(&report(&mut ctrl, serial, list(choices(), vec![thread()])));
        quiet(&pick(&mut ctrl, Pick::Compose));
        let peer = view(&ctrl).composer().expect("New thread on Writer opens a composer");
        assert!(peer.target().is_none());
        assert_eq!(peer.start(), Some(&choices()));
        let drafts = &ctrl.project().linked.drafts;
        assert_eq!(drafts.len(), usize::from(pending.is_some()));
        assert_eq!(peer.draft(drafts).map(|d| d.text.as_str()), pending);
        assert_eq!(ctrl.current_draft(), "Private local work");
    }
}

#[test]
fn returning_from_the_first_launch_shows_the_opened_row_only_in_unfiltered_results() {
    for query in ["excluded", ""] {
        let mut ctrl = restored();
        visit(&mut ctrl);
        quiet(&pick(&mut ctrl, Pick::Input(query.into())));
        let (serial, _) = request(&pick(&mut ctrl, Pick::Search));
        quiet(&report(&mut ctrl, serial, list(choices(), vec![])));
        let (_, key) = submission(&mut ctrl);
        let (serial, _) = request(&stored(&mut ctrl, &key, true));
        accepted(&mut ctrl, serial, key, 1);
        let LinkedPage::Threads(peer) = &view(&ctrl).page else {
            panic!()
        };
        assert_eq!(peer.searched.as_deref(), Some(query));
        assert_eq!(peer.rows, if query.is_empty() { vec![thread()] } else { Vec::new() });
        if query.is_empty() {
            open(&mut ctrl);
        }
    }
}

fn revise(reply: bool) {
    let mut ctrl = restored();
    visit(&mut ctrl);
    if reply {
        open(&mut ctrl);
    }
    let (_, key) = submission(&mut ctrl);
    let (serial, _) = request(&stored(&mut ctrl, &key, true));
    quiet(&report(&mut ctrl, serial, unavailable()));
    let (serial, _) = request(&pick(&mut ctrl, Pick::Resolve));
    quiet(&report(&mut ctrl, serial, ProjectReport::Unknown { key: key.clone() }));
    let original = ctrl.project().linked.drafts.clone();
    let (serial, refresh) = request(&pick(&mut ctrl, Pick::Revise));
    let expected = if reply {
        Operation::Open {
            target: thread().target,
            before: None,
        }
    } else {
        Operation::Threads {
            query: String::new(),
            offset: 0,
        }
    };
    assert_eq!(
        refresh,
        Request::Visit {
            link: link(),
            operation: Box::new(expected)
        }
    );
    quiet(&pick(&mut ctrl, Pick::Send));
    quiet(&report(&mut ctrl, serial, unavailable()));
    assert!(view(&ctrl).error.is_some());
    assert_eq!(ctrl.project().linked.drafts, original);
    let (serial, retry) = request(&pick(&mut ctrl, Pick::Revise));
    assert_eq!(retry, refresh);
    let fresh = ProjectStart {
        instance: Some("editor".into()),
        model: Some("fixture/other".into()),
        mode: Some("read-only".into()),
        ..Default::default()
    };
    let response = if reply {
        opened(LinkedThread {
            start: fresh.clone(),
            ..thread()
        })
    } else {
        list(fresh.clone(), Vec::new())
    };
    quiet(&report(&mut ctrl, serial, response));
    let peer = view(&ctrl).composer().unwrap();
    assert_eq!(peer.start(), Some(&fresh));
    let draft = peer.draft(&ctrl.project().linked.drafts).unwrap();
    assert!(draft.submitted.is_none());
    assert_eq!(draft.text, "Read the last page");
    quiet(&pick(&mut ctrl, Pick::Edit("Read chapter three".into())));
    let effects = pick(&mut ctrl, Pick::Send);
    quiet(&effects);
    let saved = archive(&effects);
    let sent = saved.linked[0].submitted.as_ref().unwrap();
    assert_ne!(sent.key, key);
    assert_eq!(sent.expected, fresh);
    let (_, command) = request(&stored(&mut ctrl, &sent.key, true));
    let key = sent.key.clone();
    let text = "Read chapter three".into();
    let operation = if reply {
        Operation::Reply {
            key,
            text,
            target: thread().target,
            expected: fresh,
        }
    } else {
        Operation::Launch {
            key,
            text,
            expected: fresh,
            require_images: false,
        }
    };
    assert_eq!(
        command,
        Request::Visit {
            link: link(),
            operation: Box::new(operation)
        }
    );
}

#[test]
fn editing_a_launch_as_new_checks_the_current_owner_choices_before_replacing_the_key() {
    revise(false);
}

#[test]
fn editing_a_reply_as_new_checks_the_current_thread_choices_before_replacing_the_key() {
    revise(true);
}
