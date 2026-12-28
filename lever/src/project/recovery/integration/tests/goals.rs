use super::*;
use crowbar_protocol::lever::GoalState;

const FIRST: &[u8] = b"P6\n1 1\n255\n\xff\0\0";
const SECOND: &[u8] = b"P6\n1 1\n255\n\0\0\xff";
const ORIGINAL: &[u8] = b"P6\n1 1\n255\n\0\xff\0";

fn book() -> Kit {
    let mut kit = Kit::new(
        &[
            ("chapter.txt", b"One\nTwo\nThree\nFour\nFive\n"),
            ("cover.ppm", ORIGINAL),
            ("references", b"source"),
        ],
        2,
    );
    kit.plan.goal = Some(Box::new(IntegrationGoal {
        thread: "t-book".into(),
        goal: "g-book".into(),
        revision: 1,
        current_revision: 1,
        state: GoalState::Open,
        text: "Check the book".into(),
        done_when: Some("Chapter and cover agree".into()),
        stop_when: Some("Wait before publication".into()),
    }));
    kit.edit(0, "chapter.txt", "First\nTwo\nThree\nFour\nFive\n");
    kit.edit(1, "cover.ppm", SECOND);
    fs::write(kit.root.join("chapter.txt"), "One\nTwo\nThree\nFour\nMine\n").unwrap();
    kit
}

#[test]
fn an_incomplete_source_keeps_file_attribution_for_a_complete_source() {
    let mut kit = Kit::new(&[("chapter.txt", b"One\nTwo\n"), ("map.ppm", b"old")], 2);
    kit.plan.goal = Some(Box::new(IntegrationGoal {
        thread: "t-book".into(),
        goal: "g-book".into(),
        revision: 1,
        current_revision: 1,
        state: GoalState::Open,
        text: "Check the book".into(),
        done_when: None,
        stop_when: None,
    }));
    kit.edit(0, "chapter.txt", "Shared\nTwo\n");
    fs::hard_link(kit.copy(0).join("map.ppm"), kit.copy(0).join("alias")).unwrap();
    kit.edit(1, "chapter.txt", "Shared\nTwo\n");
    kit.edit(1, "map.ppm", "new");

    let View::Receipt(receipt) = kit.run(kit.all()) else {
        panic!()
    };
    let book = Book::open(&Keeper::file(&kit.state)).unwrap();
    let encoded: String = book
        .conn
        .query_row(
            "SELECT receipt->'$.copy_edits' FROM integrations WHERE point=?1",
            [&receipt.point],
            |row| row.get(0),
        )
        .unwrap();
    let edits: serde_json::Value = serde_json::from_str(&encoded).unwrap();
    let first = &edits[kit.plan.sources[0].copy.id.as_str()];
    assert_eq!(first["pending"], true, "{edits}");
    assert!(!first["contributed"].as_array().unwrap().is_empty(), "{edits}");
    assert_eq!(edits[kit.plan.sources[1].copy.id.as_str()]["pending"], false, "{edits}");
}

fn inspect(kit: &Kit, point: &str, expected: (bool, bool, bool)) -> IntegrationReceipt {
    let action = Act::Inspect { point: point.into() };
    let View::Inspection {
        receipt,
        current,
        check_current,
        verified,
    } = kit.job(action).perform(|_| panic!()).unwrap().result
    else {
        panic!()
    };
    assert_eq!((current, check_current, verified), expected);
    assert_eq!(receipt.point, point);
    assert_eq!(receipt.goal, kit.plan.goal);
    assert!(receipt.selected.iter().all(|edit| edit.detail.is_empty()));
    assert!(!serde_json::to_string(&receipt).unwrap().contains("private output"));
    receipt
}

#[test]
fn the_check_must_cover_the_destination_and_the_current_goal_even_after_restart() {
    let mut kit = book();
    assert_eq!(kit.compare().goal, kit.plan.goal);
    let apply = kit.all();
    let View::Receipt(applied) = kit.run(apply.clone()) else {
        panic!()
    };
    let point = &applied.point;
    assert_eq!(applied.state, IntegrationState::Applied);
    assert_eq!(applied.sources.len(), 2);
    assert_eq!(
        fs::read(kit.root.join("chapter.txt")).unwrap(),
        b"First\nTwo\nThree\nFour\nMine\n"
    );
    assert_eq!(fs::read(kit.root.join("cover.ppm")).unwrap(), SECOND);
    assert!(inspect(&kit, point, (true, false, false)).check.is_none());
    let (mut check, mut run) = checking(&kit, &applied);
    assert!(check.record(&run, &kit.plan.sources[0].copy.working).is_err());
    check.record(&run, &applied.destination).unwrap();
    inspect(&kit, point, (true, false, false));
    run.status = Status::Succeeded;
    run.exit_code = Some(0);
    check.goal_revision = Some(2);
    assert!(check.record(&run, &applied.destination).is_err());
    check.goal_revision = Some(1);
    check.record(&run, &applied.destination).unwrap();
    assert!(check.record(&run, &applied.destination).is_err());
    kit.restart();
    let saved = inspect(&kit, point, (true, true, true));
    assert_eq!(saved.destination_outcome(true, true), "Verified in project");
    assert!(kit.job(apply).run(|| true).is_err());
    let goal = kit.plan.goal.as_mut().unwrap();
    goal.current_revision = 2;
    goal.done_when = Some("Check the references too".into());
    let saved = inspect(&kit, point, (true, true, false));
    assert_eq!(saved.check.unwrap().goal_revision, Some(1));
    let (mut check, mut run) = checking(&kit, &applied);
    run.run_id = "failed".into();
    check.record(&run, &applied.destination).unwrap();
    run.status = Status::Failed;
    run.exit_code = Some(1);
    check.record(&run, &applied.destination).unwrap();
    let saved = inspect(&kit, point, (true, true, false));
    assert_eq!(saved.check.unwrap().status, Status::Failed);
    assert_eq!(saved.earlier_checks.len(), 1);
    run.run_id = "retry".into();
    run.status = Status::Starting;
    run.exit_code = None;
    check.record(&run, &applied.destination).unwrap();
    run.status = Status::Succeeded;
    run.exit_code = Some(0);
    check.record(&run, &applied.destination).unwrap();
    let View::Review { receipt, verified, .. } = kit.run(Act::Review { point: point.clone() }) else {
        panic!()
    };
    assert!(verified);
    assert_eq!(receipt.goal.unwrap().revision, 1);
    assert_eq!(receipt.check.unwrap().goal_revision, Some(2));
    fs::write(kit.root.join("references"), "later").unwrap();
    inspect(&kit, point, (true, false, false));
    fs::write(kit.root.join("cover.ppm"), FIRST).unwrap();
    inspect(&kit, point, (false, false, false));
    let (_, recovery, current) = kit.review(point);
    assert!(!current && recovery.digest.is_none());
    assert!(
        recovery
            .files
            .iter()
            .any(|file| file.path == "cover.ppm" && file.conflict.is_some())
    );
    assert_eq!(fs::read(kit.root.join("cover.ppm")).unwrap(), FIRST);
    assert_eq!(fs::read(kit.copy(1).join("cover.ppm")).unwrap(), SECOND);
}

#[test]
fn conflicting_images_have_no_apply_token_and_a_preview_cannot_move_to_a_different_goal() {
    let mut kit = book();
    kit.edit(0, "cover.ppm", FIRST);
    let changes = kit.compare().changes;
    let all: Vec<_> = changes.iter().map(|change| change.id.clone()).collect();
    let conflict = kit.preview(&all);
    assert!(conflict.digest.is_none());
    assert!(
        conflict
            .files
            .iter()
            .any(|file| file.path == "cover.ppm" && file.conflict.is_some())
    );
    let chosen = changes
        .iter()
        .filter(|change| change.path == "chapter.txt" || change.copy == kit.copies()[1])
        .map(|change| change.id.clone())
        .collect();
    let apply = kit.apply(chosen);
    let original = kit.plan.goal.clone();
    kit.plan.goal.as_mut().unwrap().goal = "other".into();
    assert!(kit.job(apply.clone()).perform(|_| panic!()).is_err());
    kit.plan.goal = original.clone();
    kit.plan.goal.as_mut().unwrap().revision = 2;
    kit.plan.goal.as_mut().unwrap().current_revision = 2;
    assert!(kit.job(apply.clone()).perform(|_| panic!()).is_err());
    kit.plan.goal = None;
    assert!(kit.job(apply.clone()).perform(|_| panic!()).is_err());
    kit.plan.goal = original;
    let mut linked = false;
    assert!(
        kit.job(apply)
            .perform(|point| {
                if point.is_some() {
                    linked = true;
                    return false;
                }
                true
            })
            .is_err()
    );
    assert!(linked);
    assert_eq!(
        fs::read(kit.root.join("chapter.txt")).unwrap(),
        b"One\nTwo\nThree\nFour\nMine\n"
    );
    assert_eq!(fs::read(kit.root.join("cover.ppm")).unwrap(), ORIGINAL);
    assert_eq!(fs::read(kit.copy(0).join("cover.ppm")).unwrap(), FIRST);
    assert_eq!(fs::read(kit.copy(1).join("cover.ppm")).unwrap(), SECOND);
}

#[test]
fn a_different_command_or_replacement_folder_cannot_inherit_a_verified_result() {
    let mut kit = book();
    kit.plan.project.scripts.push(crowbar_protocol::lever::ProjectScript {
        id: "book".into(),
        name: "Check book".into(),
        command: "check".into(),
        folder: None,
        icon: None,
        run_on_copy_create: false,
    });
    let View::Receipt(applied) = kit.run(kit.all()) else {
        panic!()
    };
    let (mut check, mut run) = checking(&kit, &applied);
    check.record(&run, &applied.destination).unwrap();
    run.status = Status::Succeeded;
    run.exit_code = Some(0);
    check.record(&run, &applied.destination).unwrap();
    let point = &applied.point;
    inspect(&kit, point, (true, true, true));
    kit.plan.project.scripts[0].command = "different".into();
    inspect(&kit, point, (true, false, false));
    kit.plan.project.scripts[0].command = run.command.clone();
    let moved = kit.state.join("moved");
    fs::rename(&kit.root, &moved).unwrap();
    fs::create_dir(&kit.root).unwrap();
    for name in ["chapter.txt", "cover.ppm", "references"] {
        fs::copy(moved.join(name), kit.root.join(name)).unwrap();
    }
    inspect(&kit, point, (false, false, false));
    assert!(kit.job(Act::Review { point: point.clone() }).run(|| panic!()).is_err());
    run.status = Status::Starting;
    run.exit_code = None;
    run.run_id = "replacement".into();
    assert!(check.record(&run, &applied.destination).is_err());
    for folder in [&kit.root, &moved] {
        assert_eq!(fs::read(folder.join("cover.ppm")).unwrap(), SECOND);
        assert_eq!(
            fs::read(folder.join("chapter.txt")).unwrap(),
            b"First\nTwo\nThree\nFour\nMine\n"
        );
    }
}

#[test]
fn an_interrupted_selection_is_linked_before_the_first_write_and_inspection_never_replays_it() {
    let mut kit = book();
    let apply = kit.all();
    let mut saved = None;
    let mut writes = 0;
    let job = kit.job(apply.clone());
    let stopped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = job.perform(|point| {
            if let Some(point) = point {
                assert_eq!(
                    fs::read(kit.root.join("chapter.txt")).unwrap(),
                    b"One\nTwo\nThree\nFour\nMine\n"
                );
                saved = Some(point.to_owned());
            } else if saved.is_some() {
                writes += 1;
                assert_eq!(writes, 1);
            }
            true
        });
    }));
    assert!(stopped.is_err());
    assert_eq!(writes, 2);
    let point = saved.unwrap();
    kit.restart();
    let first = inspect(&kit, &point, (false, false, false));
    assert_eq!(first.state, IntegrationState::Interrupted);
    assert_eq!(inspect(&kit, &point, (false, false, false)), first);
    assert!(kit.job(apply).run(|| true).is_err());
    assert_eq!(fs::read(kit.root.join("cover.ppm")).unwrap(), ORIGINAL);
    assert_eq!(
        fs::read(kit.root.join("chapter.txt")).unwrap(),
        b"First\nTwo\nThree\nFour\nMine\n"
    );
    let (review, _, current) = kit.review(&point);
    assert!(!current);
    assert_eq!(review.written, ["chapter.txt"]);
    assert_eq!(review.left, ["cover.ppm"]);
    assert_eq!(kit.recover(&point).restored, ["chapter.txt"]);
    assert_eq!(
        fs::read(kit.root.join("chapter.txt")).unwrap(),
        b"One\nTwo\nThree\nFour\nMine\n"
    );
    assert_eq!(fs::read(kit.copy(1).join("cover.ppm")).unwrap(), SECOND);
}
