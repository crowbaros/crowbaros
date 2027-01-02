use super::*;

fn readers_with_refusal(has_role: bool, count: usize) -> Working {
    let reader = as_reviewer(asking::asks("opencode", "files-only"), has_role);
    let mut work = failed_group_in(&vec![reader; count], true);
    std::fs::write(work.pair.project.join("text"), "original").unwrap();
    copies::repository(&work.pair.project);
    let held = refuse_reader(&mut work, has_role, None, false);
    let first = replacing(&work, 0, 0, json!({}));
    check_reader_limit(&work, &held, first["replaces_task"].as_str().unwrap());
    work
}

fn move_reader(work: &mut Working, at: usize) -> String {
    let other = replacing(work, 0, at, named(asking::asks("opencode", "files-only"), "researcher"));
    let moved = other["replaces_task"].as_str().unwrap().to_owned();
    approve_choices(work, "move", &[other], None);
    moved
}

#[test]
fn a_separate_move_keeps_its_limit_when_a_refusal_loses_two_other_readers() {
    for has_role in [true, false] {
        for turn in [2, 3] {
            let mut work = readers_with_refusal(has_role, 3);
            let moved = move_reader(&mut work, 1);
            replace_with_writer(&mut work, has_role, 0, 0);
            let bad = as_reviewer(with("opencode", &json!({"files":["text"]})), has_role);
            let held = approve_pair(
                &mut work,
                "fresh",
                [named(asking::assign("fake"), "researcher"), bad],
                1,
            );
            if turn == 3 {
                finish_report(&mut work, 2);
            }
            replace_with_writer(&mut work, has_role, 0, 2);
            finish_report(&mut work, turn);
            check_default(&mut work, has_role, "files-only");
            check_reader_limit(&work, &held, &moved);
        }
    }
}

#[test]
fn an_open_writer_card_survives_the_transfer_of_an_identical_readers_limit() {
    for has_role in [true, false] {
        for count in [2, 3] {
            let mut work = readers_with_refusal(has_role, count);
            let writer = replacing(
                &work,
                0,
                count - 1,
                as_reviewer(asking::asks("opencode", "parent"), has_role),
            );
            let card = teammate_card(&mut work.pair, &[writer, named(asking::assign("fake"), "researcher")]);
            move_reader(&mut work, 0);
            if count == 3 {
                replace_with_writer(&mut work, has_role, 0, 1);
            }
            assert_eq!(work.pair.answer(&card, "once")["reply"], "ok");
            let given = asking::receipt(&project_reply(&mut work.pair.service, &mut work.pair.log, TOOL + 1));
            assert_eq!(given["tasks"][0]["access"], "parent", "{given}");
        }
    }
}

#[test]
fn a_move_beside_a_refusal_transfers_its_limit_to_the_remaining_reader() {
    for has_role in [true, false] {
        let reader = as_reviewer(asking::asks("opencode", "files-only"), has_role);
        let mut work = failed_group_in(&[reader.clone(), reader], true);
        std::fs::write(work.pair.project.join("text"), "original").unwrap();
        copies::repository(&work.pair.project);
        let other = replacing(&work, 0, 1, named(asking::asks("opencode", "files-only"), "researcher"));
        let bad = as_reviewer(with("opencode", &json!({"files":["text"]})), has_role);
        let sibling = replacing(&work, 0, 0, bad);
        let reader_id = sibling["replaces_task"].as_str().unwrap().to_owned();
        let named_refusal = approve_pair(&mut work, "move-and-refuse", [other, sibling], 1);
        let fresh = refuse_reader(&mut work, has_role, None, false);
        for refusal in [&named_refusal, &fresh] {
            check_reader_limit(&work, refusal, &reader_id);
        }
        replace_with_writer(&mut work, has_role, 0, 0);
        for report in 2..=4 {
            finish_report(&mut work, report);
        }
        for refusal in [&named_refusal, &fresh] {
            assert_eq!(
                work.text("SELECT CAST(replaced_turn AS TEXT) FROM tasks WHERE id=?1", refusal),
                "2"
            );
        }
        check_default(&mut work, has_role, "parent");
    }
}

#[test]
fn a_fresh_refusal_beside_a_writer_cannot_restore_an_already_transferred_limit() {
    for has_role in [true, false] {
        let mut work = readers_with_refusal(has_role, 3);
        move_reader(&mut work, 0);
        let writer = replacing(&work, 0, 1, as_reviewer(asking::asks("opencode", "parent"), has_role));
        let bad = as_reviewer(with("opencode", &json!({"files":["text"]})), has_role);
        approve_pair(&mut work, "writer-and-refusal", [writer, bad], 1);
        replace_with_writer(&mut work, has_role, 0, 2);
        for report in 2..=5 {
            finish_report(&mut work, report);
        }
        check_default(&mut work, has_role, "parent");
    }
}
