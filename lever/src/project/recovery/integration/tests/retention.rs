use super::*;

fn applied(kit: &Kit) -> Application {
    let View::Receipt(receipt) = kit.run(kit.all()) else {
        panic!()
    };
    assert_eq!(receipt.state, IntegrationState::Applied);
    let mut applications = kit.keeper.copy_applications("").unwrap();
    assert_eq!(applications.len(), 1);
    let application = applications.pop().unwrap();
    assert!(application.matches_copy(&kit.keeper, &kit.plan.sources[0], &kit.plan.registered));
    application
}

#[test]
fn a_delayed_worker_starts_the_retention_period_when_the_application_succeeds() {
    let kit = Kit::new(&[("page", b"start")], 1);
    kit.edit(0, "page", "proposed");
    let job = kit.job(kit.all());
    let before = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    assert!(job.at < before - 86_400);
    let View::Receipt(receipt) = job.run(|| true).unwrap() else {
        panic!()
    };
    assert_eq!(receipt.state, IntegrationState::Applied);
    let application = kit.keeper.copy_applications("").unwrap().pop().unwrap();
    assert!(application.at >= before, "retention started at {}", application.at);
    assert_eq!(application.at, receipt.at);
    assert!(application.matches_copy(&kit.keeper, &kit.plan.sources[0], &kit.plan.registered));
}

#[test]
fn a_copy_needs_the_same_owner_turn_and_complete_saved_files_even_after_restart() {
    let mut kit = Kit::new(&[("page", b"start")], 1);
    kit.edit(0, "page", "proposed");
    let application = applied(&kit);
    kit.restart();
    let source = &kit.plan.sources[0];
    let matches = |source| application.matches_copy(&kit.keeper, source, &kit.plan.registered);
    assert!(matches(source));
    let mut detached = source.clone();
    detached.thread = None;
    assert!(!matches(&detached));
    let mut later = source.clone();
    later.turn_watermark += 1;
    assert!(!matches(&later));
    let book = kit.keeper.open().unwrap();
    assert!(
        book.conn
            .execute(
                "UPDATE contents SET data=x'00' WHERE digest IN (
             SELECT digest FROM files WHERE after=0 AND point IN (SELECT id FROM points WHERE parent IS NOT NULL))",
                []
            )
            .unwrap()
            > 0
    );
    assert!(!matches(source));
    assert!(
        application
            .hold_result(&kit.keeper, source, &kit.plan.registered)
            .is_none()
    );
}

#[test]
fn inconsistent_recovery_evidence_prevents_automatic_removal() {
    for damage in [
        "DELETE FROM files WHERE after=0 AND point LIKE 'apply-%'",
        "UPDATE integrations SET receipt=json_set(receipt,'$.selected[0].id','other')",
        "UPDATE points SET at=at-1 WHERE id LIKE 'apply-%'",
        "UPDATE points SET partial=1 WHERE id LIKE 'i-%'",
        "UPDATE points SET interrupted=1 WHERE id LIKE 'apply-%'",
        "UPDATE points SET project='elsewhere' WHERE id IN (SELECT start FROM copy_applications)",
        "UPDATE points SET at=at+1 WHERE id IN (SELECT start FROM copy_applications)",
        "UPDATE points SET interrupted=1 WHERE id IN (SELECT start FROM copy_applications)",
        "UPDATE points SET staged=1 WHERE id IN (SELECT start FROM copy_applications)",
        "UPDATE points SET staged=1 WHERE id LIKE 'i-%'",
        "DELETE FROM files WHERE point IN (SELECT start FROM copy_applications) AND path='page'",
    ] {
        let kit = Kit::new(&[("page", b"start")], 1);
        kit.edit(0, "page", "proposed");
        let application = applied(&kit);
        let book = kit.keeper.open().unwrap();
        assert_eq!(book.conn.execute(damage, []).unwrap(), 1);
        assert!(
            !application.matches_copy(&kit.keeper, &kit.plan.sources[0], &kit.plan.registered),
            "{damage}"
        );
        assert!(
            application
                .hold_result(&kit.keeper, &kit.plan.sources[0], &kit.plan.registered)
                .is_none(),
            "{damage}"
        );
        assert_eq!(fs::read(kit.copy(0).join("page")).unwrap(), b"proposed");
    }
}

#[test]
fn recovery_cannot_reverse_an_application_while_its_copy_is_committed_for_erasure() {
    let kit = Kit::new(&[("page", b"start")], 1);
    kit.edit(0, "page", "proposed");
    let application = applied(&kit);
    let source = &kit.plan.sources[0];
    let hold = application
        .hold_result(&kit.keeper, source, &kit.plan.registered)
        .unwrap();
    assert!(kit.keeper.restoring.try_lock().is_err());
    drop(hold);
    assert!(kit.keeper.restoring.try_lock().is_ok());
}

#[test]
fn a_new_partial_application_retires_the_first_even_if_its_files_are_put_back() {
    let kit = Kit::new(&[("page", b"start")], 1);
    kit.edit(0, "page", "proposed");
    let application = applied(&kit);
    kit.edit(0, "second", "more");
    kit.edit(0, "third", "not taken");
    let edit = kit
        .compare()
        .changes
        .into_iter()
        .find(|item| item.path == "second")
        .unwrap();
    let View::Receipt(receipt) = kit.run(kit.apply(vec![edit.id])) else {
        panic!()
    };
    assert_eq!(receipt.state, IntegrationState::Applied);
    assert!(kit.keeper.copy_applications("").unwrap().is_empty());
    fs::remove_file(kit.copy(0).join("second")).unwrap();
    fs::remove_file(kit.copy(0).join("third")).unwrap();
    assert!(!application.matches_copy(&kit.keeper, &kit.plan.sources[0], &kit.plan.registered));
    assert_eq!(fs::read(kit.root.join("second")).unwrap(), b"more");
}

#[test]
fn missing_coverage_or_an_unverified_start_cannot_authorize_cleanup() {
    let kit = Kit::new(&[("page", b"start")], 1);
    kit.edit(0, "page", "proposed");
    kit.edit(0, "node_modules/local", "outside the comparison");
    let View::Receipt(receipt) = kit.run(kit.all()) else {
        panic!()
    };
    assert_eq!(receipt.state, IntegrationState::Applied);
    assert!(kit.keeper.copy_applications("").unwrap().is_empty());

    let kit = Kit::new(&[("page", b"start")], 1);
    kit.edit(0, "page", "proposed");
    let application = applied(&kit);
    kit.keeper
        .open()
        .unwrap()
        .conn
        .execute(
            "UPDATE points SET partial=1 WHERE id=?1",
            [start_id(&kit.plan.sources[0].copy)],
        )
        .unwrap();
    assert!(!application.matches_copy(&kit.keeper, &kit.plan.sources[0], &kit.plan.registered));
}

#[test]
fn a_partial_copy_and_a_complete_copy_keep_separate_evidence_in_one_receipt() {
    let kit = Kit::new(&[("page", b"start")], 2);
    kit.edit(0, "page", "proposed");
    kit.edit(1, "other", "selected");
    kit.edit(1, "draft", "omitted");
    let chosen = kit
        .compare()
        .changes
        .into_iter()
        .filter(|item| item.path != "draft")
        .map(|item| item.id)
        .collect();
    let View::Receipt(receipt) = kit.run(kit.apply(chosen)) else {
        panic!()
    };
    assert_eq!(receipt.state, IntegrationState::Applied);
    let applications = kit.keeper.copy_applications("").unwrap();
    assert_eq!(applications.len(), 1);
    assert_eq!(applications[0].copy, kit.plan.sources[0].copy.id);
    assert!(applications[0].matches_copy(&kit.keeper, &kit.plan.sources[0], &kit.plan.registered));
    assert!(!applications[0].matches_copy(&kit.keeper, &kit.plan.sources[1], &kit.plan.registered));
    fs::write(kit.root.join("page"), "later work").unwrap();
    assert!(
        applications[0]
            .hold_result(&kit.keeper, &kit.plan.sources[0], &kit.plan.registered)
            .is_none()
    );
}
