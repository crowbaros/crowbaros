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
