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

#[test]
fn a_missing_or_retired_reply_can_be_copied_and_discarded_locally_when_the_thread_is_gone() {
    for retired in [true, false] {
        let mut ctrl = restored();
        act(&mut ctrl, ThreadAction::NewInProject("one".into()));
        ctrl.handle_intent(AgentIntent::DraftChanged("Private local work".into()));
        visit(&mut ctrl);
        open(&mut ctrl);
        let (_, key) = submission(&mut ctrl);
        let (serial, _) = request(&stored(&mut ctrl, &key, true));
        quiet(&report(&mut ctrl, serial, unavailable()));
        for action in [Pick::CopyDraft, Pick::ReviewDiscard, Pick::DiscardDraft] {
            let effects = pick(&mut ctrl, action);
            quiet(&effects);
            assert!(!effects.iter().any(|e| matches!(e, AgentEffect::Copy(_))));
        }
        let (serial, _) = request(&pick(&mut ctrl, Pick::Resolve));
        let receipt = if retired {
            ProjectReport::Retired { key: key.clone() }
        } else {
            ProjectReport::Unknown { key: key.clone() }
        };
        quiet(&report(&mut ctrl, serial, receipt));
        let (serial, _) = request(&pick(&mut ctrl, Pick::Revise));
        quiet(&report(&mut ctrl, serial, unavailable()));
        let original = ctrl.project().linked.drafts.clone();
        assert_eq!(original[0].submitted.as_ref().unwrap().key, key);
        let copied = pick(&mut ctrl, Pick::CopyDraft);
        quiet(&copied);
        assert!(
            copied
                .iter()
                .any(|e| matches!(e, AgentEffect::Copy(text) if text == "Read the last page"))
        );
        quiet(&pick(&mut ctrl, Pick::DiscardDraft));
        quiet(&pick(&mut ctrl, Pick::ReviewDiscard));
        quiet(&pick(&mut ctrl, Pick::Send));
        quiet(&pick(&mut ctrl, Pick::Back));
        assert_eq!(ctrl.project().linked.drafts, original);
        assert_eq!(view(&ctrl).composer().unwrap().target(), Some(&thread().target));
        quiet(&pick(&mut ctrl, Pick::ReviewDiscard));
        let discarded = pick(&mut ctrl, Pick::DiscardDraft);
        quiet(&discarded);
        assert!(archive(&discarded).linked.is_empty());
        assert!(view(&ctrl).composer().is_none());
        assert_eq!(ctrl.current_draft(), "Private local work");
    }
}

#[test]
fn an_empty_send_never_creates_a_launch_or_reply_draft() {
    for reply in [false, true] {
        let mut ctrl = restored();
        visit(&mut ctrl);
        if reply {
            open(&mut ctrl);
        }
        quiet(&pick(&mut ctrl, Pick::Compose));
        quiet(&pick(&mut ctrl, Pick::Send));
        assert_eq!(view(&ctrl).error.as_deref(), Some("Write a message to send."));
        quiet(&pick(&mut ctrl, Pick::Back));
        assert!(ctrl.project().linked.drafts.is_empty());
    }
}

#[test]
fn toggling_the_last_image_requirement_off_removes_only_an_empty_draft() {
    let mut ctrl = restored();
    visit(&mut ctrl);
    quiet(&pick(&mut ctrl, Pick::Compose));
    for text in ["Keep this", ""] {
        quiet(&pick(&mut ctrl, Pick::Edit(text.into())));
        quiet(&pick(&mut ctrl, Pick::Images));
        let drafts = &ctrl.project().linked.drafts;
        assert_eq!(drafts.len(), 1);
        assert!(drafts[0].require_images);
        assert_eq!(drafts[0].text, text);
        let effects = pick(&mut ctrl, Pick::Images);
        quiet(&effects);
        let saved = archive(&effects);
        assert_eq!(saved.linked.len(), usize::from(!text.is_empty()));
        assert!(saved.linked.iter().all(|d| !d.require_images && d.text == text));
    }
}

#[test]
fn linked_search_keeps_the_first_page_and_retries_the_same_offset_after_more_fails() {
    let mut ctrl = restored();
    visit(&mut ctrl);
    let (serial, _) = request(&pick(&mut ctrl, Pick::Search));
    let first = ProjectReport::Threads {
        start: choices(),
        threads: vec![thread()],
        next: Some(1),
    };
    quiet(&report(&mut ctrl, serial, first));
    let (serial, more) = request(&pick(&mut ctrl, Pick::More));
    quiet(&report(&mut ctrl, serial, unavailable()));
    let LinkedPage::Threads(peer) = &view(&ctrl).page else {
        panic!()
    };
    assert_eq!(peer.rows, [thread()]);
    assert!(view(&ctrl).error.as_ref().unwrap().contains("incomplete"));
    let (serial, retry) = request(&pick(&mut ctrl, Pick::More));
    assert_eq!(more, retry);
    let mut second = thread();
    second.target.thread = "next".into();
    quiet(&report(&mut ctrl, serial, list(choices(), vec![second.clone()])));
    let LinkedPage::Threads(peer) = &view(&ctrl).page else {
        panic!()
    };
    assert_eq!(peer.rows, [thread(), second]);
    assert!(view(&ctrl).error.is_none());
}

#[test]
fn linked_draft_keeps_the_reviewed_choices_during_a_local_disconnect() {
    let mut ctrl = restored();
    visit(&mut ctrl);
    quiet(&pick(&mut ctrl, Pick::Compose));
    quiet(&pick(&mut ctrl, Pick::Edit("Keep this".into())));
    quiet(&ctrl.handle_event(AgentEvent::Disconnected));
    assert_eq!(view(&ctrl).composer().unwrap().start(), Some(&choices()));
    assert_eq!(ctrl.project().linked.drafts[0].text, "Keep this");
    assert!(view(&ctrl).error.as_ref().unwrap().contains("offline"));
}

#[test]
fn linked_search_after_reconnecting_keeps_the_warning_without_claiming_lever_is_offline() {
    let mut ctrl = restored();
    visit(&mut ctrl);
    quiet(&ctrl.handle_event(AgentEvent::Disconnected));
    assert!(view(&ctrl).error.as_ref().unwrap().contains("offline"));
    let _ = ctrl.handle_event(connected(true));
    open(&mut ctrl);
    quiet(&pick(&mut ctrl, Pick::Back));
    let warning = view(&ctrl).error.as_ref().unwrap();
    assert!(
        warning.contains("incomplete") && !warning.contains("offline"),
        "{warning}"
    );
    let (serial, _) = request(&pick(&mut ctrl, Pick::Search));
    quiet(&report(&mut ctrl, serial, list(choices(), vec![thread()])));
    assert!(view(&ctrl).error.is_none());
}

#[test]
fn a_failed_search_stays_incomplete_through_draft_navigation_until_a_successful_refresh() {
    for query in ["", "chapter"] {
        let mut ctrl = restored();
        visit(&mut ctrl);
        quiet(&pick(&mut ctrl, Pick::Compose));
        quiet(&pick(&mut ctrl, Pick::Edit("Keep my draft".into())));
        quiet(&pick(&mut ctrl, Pick::Back));
        quiet(&pick(&mut ctrl, Pick::Input(query.into())));
        let (serial, _) = request(&pick(&mut ctrl, Pick::Search));
        quiet(&report(&mut ctrl, serial, list(choices(), vec![])));
        let (serial, _) = request(&pick(&mut ctrl, Pick::Search));
        quiet(&report(&mut ctrl, serial, unavailable()));
        let warning = view(&ctrl).error.clone().unwrap();
        assert!(warning.contains("incomplete"));
        quiet(&pick(&mut ctrl, Pick::Compose));
        quiet(&pick(&mut ctrl, Pick::Back));
        let LinkedPage::Threads(peer) = &view(&ctrl).page else {
            panic!()
        };
        assert_eq!(peer.query, query);
        assert!(peer.searched.is_none() && peer.start.is_none() && peer.next.is_none());
        assert_eq!(view(&ctrl).error.as_ref(), Some(&warning));
        let (serial, _) = request(&pick(&mut ctrl, Pick::Search));
        quiet(&report(&mut ctrl, serial, list(choices(), vec![])));
        let LinkedPage::Threads(peer) = &view(&ctrl).page else {
            panic!()
        };
        assert_eq!(peer.searched.as_deref(), Some(query));
        assert!(view(&ctrl).error.is_none());
        assert_eq!(ctrl.project().linked.drafts[0].text, "Keep my draft");
    }
}

#[test]
fn reopening_a_retained_result_after_an_offline_page_does_not_claim_lever_is_still_offline() {
    let mut ctrl = restored();
    visit(&mut ctrl);
    let (serial, _) = request(&pick(&mut ctrl, Pick::Search));
    let first = ProjectReport::Threads {
        start: choices(),
        threads: vec![thread()],
        next: Some(1),
    };
    quiet(&report(&mut ctrl, serial, first));
    quiet(&ctrl.handle_event(AgentEvent::Disconnected));
    let (serial, _) = request(&pick(&mut ctrl, Pick::More));
    quiet(&ctrl.handle_event(AgentEvent::LinkedProject {
        serial,
        outcome: Err("Lever is offline. Try again when it reconnects.".into()),
    }));
    assert!(view(&ctrl).error.as_ref().unwrap().contains("offline"));
    let _ = ctrl.handle_event(connected(true));
    open(&mut ctrl);
    quiet(&pick(&mut ctrl, Pick::Back));
    let warning = view(&ctrl).error.as_ref().unwrap();
    assert!(
        warning.contains("incomplete") && !warning.contains("offline"),
        "{warning}"
    );
}
