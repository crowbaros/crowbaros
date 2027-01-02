use super::*;

fn approve_after_move(work: &mut Working, moved: &Value, choices: &[Value; 2]) -> Value {
    let first = group_card(work, "work-with-refusal", choices);
    let second = teammate_card(&mut work.pair, std::slice::from_ref(moved));
    let mut approve = |peer, card: &Value, choice: &Value| {
        assert_eq!(work.pair.answer(card, "once")["reply"], "ok");
        let reply = project_reply(&mut work.pair.service, &mut work.pair.log, peer);
        let given = asking::receipt(&reply);
        let child = given["tasks"][0]["child"].as_str().unwrap();
        work.opens(child, 1, choice["model"].as_str().unwrap());
        work.finishes(child, 1);
        given
    };
    approve(TOOL + 1, &second, moved);
    let given = approve(TOOL, &first, &choices[0]);
    assert!(given["tasks"][1]["refusal"].is_string(), "{given}");
    given
}

#[test]
fn a_late_copy_failure_preserves_the_approved_writer_after_a_reader_moves() {
    check_late_failure(true);
}

#[test]
fn a_late_copy_failure_preserves_an_unrelated_replacement_after_a_reader_moves() {
    check_late_failure(false);
}

fn check_late_failure(writer: bool) {
    for has_role in [true, false] {
        let reader = as_reviewer(asking::asks("opencode", "files-only"), has_role);
        let (original, replacement) = if writer {
            (
                reader.clone(),
                as_reviewer(asking::asks("opencode", "parent"), has_role),
            )
        } else {
            (asking::assign("fake"), named(asking::assign("fake"), "researcher"))
        };
        let mut work = failed_group_in(&[original, reader.clone(), reader], true);
        std::fs::write(work.pair.project.join("text"), "original").unwrap();
        copies::repository(&work.pair.project);
        install_copy_tools(&mut work.pair);
        let held = refuse_reader(&mut work, has_role, Some(2), false);
        let moved = replacing(&work, 0, 1, named(asking::asks("opencode", "files-only"), "researcher"));
        let choices = [
            replacing(&work, 0, 0, replacement),
            replacing(&work, 0, 2, invalid_copy(has_role)),
        ];
        let given = approve_after_move(&mut work, &moved, &choices);
        assert_eq!(given["tasks"][0]["access"], "parent", "{given}");
        let failed = &given["tasks"][1];
        assert!(
            failed["refusal"].as_str().unwrap().contains("Commit 0000000"),
            "{given}"
        );
        let source = choices[1]["replaces_task"].as_str().unwrap();
        check_reader_limit(&work, &held, source);
        check_reader_limit(&work, failed["task"].as_str().unwrap(), source);
    }
}

#[test]
fn a_refusal_keeps_the_stricter_reader_displaced_by_another_approval() {
    for has_role in [true, false] {
        let mut work = different_limits(has_role);
        let [strict, other] = [0, 1].map(|at| {
            replacing(
                &work,
                0,
                at,
                named(asking::asks("opencode", "files-only"), "researcher"),
            )
        });
        let missing = as_reviewer(with("opencode", &json!({"files":["text"]})), has_role);
        let given = approve_after_move(&mut work, &strict, &[other, missing]);
        let failed = given["tasks"][1]["task"].as_str().unwrap();
        check_reader_limit(&work, failed, strict["replaces_task"].as_str().unwrap());
        finish_report(&mut work, 2);
        check_default(&mut work, has_role, "files-only");
    }
}

#[test]
fn a_refusal_for_the_remaining_reader_cannot_erase_a_prior_move() {
    for has_role in [true, false] {
        for turn in [2, 3] {
            let reader = as_reviewer(asking::asks("opencode", "files-only"), has_role);
            let mut work = failed_group_in(&[reader.clone(), reader], true);
            std::fs::write(work.pair.project.join("text"), "original").unwrap();
            copies::repository(&work.pair.project);
            let other = replacing(&work, 0, 1, named(asking::asks("opencode", "files-only"), "researcher"));
            let moved = other["replaces_task"].as_str().unwrap().to_owned();
            approve_choices(&mut work, "move", &[other], None);
            refuse_reader(&mut work, has_role, Some(0), false);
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
            replace_with_writer(&mut work, has_role, 0, 0);
            finish_report(&mut work, turn);
            check_default(&mut work, has_role, "files-only");
            check_reader_limit(&work, &held, &moved);
        }
    }
}

#[test]
fn an_open_writer_card_survives_a_move_and_a_separate_replacement() {
    for has_role in [true, false] {
        for last in ["files-only", "commands-with-scratch"] {
            let mut work = failed_readers(has_role, ["files-only", "files-only", last]);
            let held = refuse_reader(&mut work, has_role, None, false);
            let twin = replacing(&work, 0, 0, json!({}));
            check_reader_limit(&work, &held, twin["replaces_task"].as_str().unwrap());
            let writer = replacing(&work, 0, 2, as_reviewer(asking::asks("opencode", "parent"), has_role));
            let card = teammate_card(
                &mut work.pair,
                &[writer.clone(), named(asking::assign("fake"), "researcher")],
            );
            let other = replacing(&work, 0, 1, named(asking::asks("opencode", "files-only"), "researcher"));
            approve_choices(&mut work, "move", &[other], None);
            replace_with_writer(&mut work, has_role, 0, 0);
            assert_eq!(work.pair.answer(&card, "once")["reply"], "ok");
            let given = asking::receipt(&project_reply(&mut work.pair.service, &mut work.pair.log, TOOL + 1));
            assert_eq!(given["tasks"][0]["access"], "parent", "{given}");
            for (index, model) in [writer["model"].as_str().unwrap(), MODEL].into_iter().enumerate() {
                let child = given["tasks"][index]["child"].as_str().unwrap();
                work.opens(child, 1, model);
                work.finishes(child, 1);
            }
            finish_report(&mut work, 2);
            check_default(&mut work, has_role, "parent");
        }
    }
}
