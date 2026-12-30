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
    assert!(!application.still_applied(&kit.keeper, source, &kit.plan.registered));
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
    assert!(!applications[0].still_applied(&kit.keeper, &kit.plan.sources[0], &kit.plan.registered));
}
