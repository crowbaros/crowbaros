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

#[derive(Clone, Copy)]
enum OtherReader {
    Replaced,
    StricterReplaced,
    Moved,
    Standing,
    Absent,
    NamedWriterFirst,
    NamedWriterLast,
    NamedMoved,
    SameCard { named: bool, stricter: bool },
}

#[test]
fn a_moved_retry_narrowed_after_a_fresh_refusal_keeps_its_limit_across_reports() {
    check_narrowed_retry(OtherReader::Replaced);
}

#[test]
fn a_wider_readers_narrowed_retry_still_limits_work_after_a_stricter_reader_is_replaced() {
    check_narrowed_retry(OtherReader::StricterReplaced);
}

#[test]
fn a_narrowed_retry_still_limits_work_when_its_twin_moves() {
    check_narrowed_retry(OtherReader::Moved);
}

#[test]
fn a_narrowed_retry_still_limits_work_while_its_twin_stands() {
    check_narrowed_retry(OtherReader::Standing);
}

#[test]
fn a_narrowed_retry_still_limits_work_without_a_twin() {
    check_narrowed_retry(OtherReader::Absent);
}

#[test]
fn replacing_a_named_reader_ends_its_refusal_before_or_after_a_narrower_retry_moves() {
    check_narrowed_retry(OtherReader::NamedWriterFirst);
    check_narrowed_retry(OtherReader::NamedWriterLast);
}

#[test]
fn moving_a_named_reader_keeps_its_refusals_narrower_grant() {
    check_narrowed_retry(OtherReader::NamedMoved);
}

#[test]
fn moving_a_narrowed_retry_beside_a_writer_keeps_only_the_fresh_refusal() {
    for named in [true, false] {
        for stricter in [true, false] {
            check_narrowed_retry(OtherReader::SameCard { named, stricter });
        }
    }
}

fn writer_for(has_role: bool, task: Value) -> Value {
    let mut writer = as_reviewer(asking::asks("opencode", "parent"), has_role);
    writer["replaces_task"] = task;
    writer
}

fn writer_choices(has_role: bool, task: Value) -> Vec<Value> {
    let mut choices = vec![writer_for(has_role, task)];
    if !has_role {
        choices.push(asking::assign("fake"));
    }
    choices
}

fn give_writer(work: &mut Working, has_role: bool, key: &str, task: Value) {
    approve_choices(work, key, &writer_choices(has_role, task), None);
}

fn moved_retry(has_role: bool, source: usize, other_reader: OtherReader) -> (Working, Value, String, String) {
    let grant = match other_reader {
        OtherReader::Absent => "parent",
        OtherReader::StricterReplaced | OtherReader::SameCard { stricter: true, .. } => "commands",
        _ => "commands-with-scratch",
    };
    moved_retry_with_grant(has_role, source, other_reader, grant)
}

fn prepare_retry_move(work: &mut Working, has_role: bool, source: usize) -> (Value, Value, Value) {
    let [second, third] = [1 - source, 2].map(|at| replacing(work, 0, at, json!({}))["replaces_task"].clone());
    give_writer(work, has_role, "third", third);
    let reader = as_reviewer(asking::asks("opencode", "files-only"), has_role);
    let card = group_card(work, "strict", std::slice::from_ref(&reader));
    let given = allow_group(work, &card);
    let strict = &given["tasks"][0];
    fail(work, strict, reader["model"].as_str().unwrap());
    let choice = replacing(work, 0, source, as_reviewer(asking::assign("opencode"), has_role));
    let given = asking::receipt(&asking::reply(
        &mut work.pair,
        asking::request("retry", std::slice::from_ref(&choice)),
    ));
    let tip = &given["tasks"][0];
    assert_eq!(tip["access"], "files-only", "{given}");
    fail(work, tip, choice["model"].as_str().unwrap());
    (second, strict["task"].clone(), tip["task"].clone())
}

fn moved_retry_with_grant(
    has_role: bool,
    source: usize,
    other_reader: OtherReader,
    grant: &str,
) -> (Working, Value, String, String) {
    use OtherReader::{NamedMoved, NamedWriterFirst, NamedWriterLast};
    let mut grants = ["commands-with-scratch", "commands-with-scratch", "parent"];
    grants[1 - source] = grant;
    let mut work = failed_readers(has_role, grants);
    let original = matches!(
        other_reader,
        NamedMoved | NamedWriterFirst | NamedWriterLast | OtherReader::SameCard { named: true, .. }
    )
    .then_some(1 - source);
    let held = refuse_reader(&mut work, has_role, original, false);
    let (second, strict, tip) = prepare_retry_move(&mut work, has_role, source);
    if matches!(other_reader, NamedWriterFirst) {
        give_writer(&mut work, has_role, "first-writer", second.clone());
    }
    let mut other = named(asking::assign("fake"), "researcher");
    other["replaces_task"] = tip.clone();
    let mut moves = vec![other];
    if matches!(other_reader, OtherReader::SameCard { .. }) {
        moves.push(writer_for(has_role, second.clone()));
    }
    approve_choices(&mut work, "move", &moves, None);
    give_writer(&mut work, has_role, "strict-writer", strict);
    (work, second, held, tip.as_str().unwrap().to_owned())
}

fn check_narrowed_retry(other_reader: OtherReader) {
    use OtherReader::{NamedMoved, NamedWriterFirst, NamedWriterLast};

    let cases: &[(usize, bool)] = match other_reader {
        OtherReader::Absent => &[(0, true)],
        OtherReader::Standing => &[(0, true), (1, true)],
        NamedWriterFirst | OtherReader::SameCard { .. } => &[(0, false), (1, false)],
        NamedWriterLast | NamedMoved | OtherReader::Moved | OtherReader::Replaced | OtherReader::StricterReplaced => {
            &[(0, false), (0, true), (1, true), (1, false)]
        }
    };
    for has_role in [true, false] {
        for &(source, between) in cases {
            let (mut work, second, held, tip) = moved_retry(has_role, source, other_reader);
            let last = if between { 8 } else { 2 };
            for turn in 2..last {
                finish_report(&mut work, turn);
            }
            match other_reader {
                OtherReader::Replaced | OtherReader::StricterReplaced | NamedWriterLast => {
                    give_writer(&mut work, has_role, "last-writer", second);
                }
                OtherReader::Moved | NamedMoved => {
                    let mut moved = named(asking::assign("fake"), "researcher");
                    moved["replaces_task"] = second;
                    approve_choices(&mut work, "move-other", &[moved], None);
                }
                OtherReader::Standing | OtherReader::Absent | NamedWriterFirst | OtherReader::SameCard { .. } => {}
            }
            let end = if matches!(
                other_reader,
                OtherReader::Standing | OtherReader::Absent | OtherReader::SameCard { .. }
            ) {
                7
            } else {
                8
            };
            for turn in last..=end {
                finish_report(&mut work, turn);
            }
            if matches!(
                other_reader,
                NamedWriterFirst | NamedWriterLast | OtherReader::SameCard { named: true, .. }
            ) {
                check_default(&mut work, has_role, "parent");
                assert_eq!(
                    work.text(
                        "SELECT CAST(replaced_turn IS NOT NULL AS TEXT) FROM tasks WHERE id=?1",
                        &held
                    ),
                    "1"
                );
                continue;
            }
            if matches!(other_reader, OtherReader::Standing | OtherReader::Absent) {
                let default = as_reviewer(asking::assign("opencode"), has_role);
                let card = group_card(&mut work, "default", &[default]);
                let given = allow_group(&mut work, &card);
                assert_eq!(given["tasks"][0]["access"], "files-only", "{given}");
            } else {
                check_default(&mut work, has_role, "files-only");
            }
            check_reader_limit(&work, &held, &tip);
        }
    }
}

#[test]
fn an_ended_refusal_does_not_limit_the_writers_retry_on_the_same_turn() {
    for has_role in [false, true] {
        let (mut work, second, held, _) = moved_retry(has_role, 0, OtherReader::NamedWriterLast);
        for turn in 2..8 {
            finish_report(&mut work, turn);
        }
        let choices = writer_choices(has_role, second);
        let card = group_card(&mut work, "last-writer", &choices);
        let given = allow_group(&mut work, &card);
        let replacement = &given["tasks"][0];
        assert_eq!(replacement["access"], "parent", "{given}");
        fail(&mut work, replacement, choices[0]["model"].as_str().unwrap());
        assert_eq!(
            work.text("SELECT CAST(replaced_turn AS TEXT) FROM tasks WHERE id=?1", &held),
            "8"
        );
        let mut retry = as_reviewer(asking::assign("opencode"), has_role);
        retry["replaces_task"] = replacement["task"].clone();
        let reply = asking::reply(&mut work.pair, asking::request("retry-writer", &[retry]));
        assert_eq!(reply["ok"], true, "has_role={has_role}: {reply}");
        assert_eq!(asking::receipt(&reply)["tasks"][0]["access"], "parent", "{reply}");
    }
}

#[test]
fn a_late_copy_refusal_does_not_keep_an_equal_reader_after_the_named_original_is_replaced() {
    check_late_copy(true);
}

#[test]
fn a_late_copy_refusal_does_not_revive_a_moved_retry_or_its_original_before_a_report() {
    check_late_copy(false);
}

fn check_late_copy(standing: bool) {
    for has_role in [true, false] {
        for grant in ["commands-with-scratch", "commands"] {
            for next_report in [2, 8] {
                let (mut work, second, _, _) = moved_retry_with_grant(has_role, 0, OtherReader::NamedWriterLast, grant);
                for turn in 2..next_report {
                    finish_report(&mut work, turn);
                }
                let strict = standing.then(|| {
                    let reader = as_reviewer(asking::asks("opencode", "files-only"), has_role);
                    let card = group_card(&mut work, "standing-strict", std::slice::from_ref(&reader));
                    let given = allow_group(&mut work, &card);
                    let task = &given["tasks"][0];
                    fail(&mut work, task, reader["model"].as_str().unwrap());
                    task["task"].clone()
                });
                let mut late = invalid_copy(has_role);
                late["replaces_task"] = second.clone();
                let second_refusal = approve_pair(
                    &mut work,
                    "second-late",
                    [named(asking::assign("fake"), "researcher"), late],
                    1,
                );
                if let Some(task) = strict {
                    let mut moved = named(asking::assign("fake"), "researcher");
                    moved["replaces_task"] = task;
                    approve_choices(&mut work, "move-standing-strict", &[moved], None);
                }
                give_writer(&mut work, has_role, "last-writer", second);
                let end = if standing { 11 } else { 9 };
                for turn in next_report..=end {
                    finish_report(&mut work, turn);
                }
                check_default(&mut work, has_role, "parent");
                assert_eq!(
                    work.text(
                        "SELECT CAST(person_chose AS TEXT) FROM tasks WHERE id=?1",
                        &second_refusal
                    ),
                    "0"
                );
            }
        }
    }
}

#[test]
fn a_second_named_refusal_on_the_card_ends_with_the_original_before_or_after_reports() {
    for has_role in [true, false] {
        for next_report in [2, 8] {
            let (mut work, second, _, _) = moved_retry(has_role, 0, OtherReader::NamedWriterLast);
            for turn in 2..next_report {
                finish_report(&mut work, turn);
            }
            let mut bad = as_reviewer(with("opencode", &json!({"files":["text"]})), has_role);
            bad["replaces_task"] = second.clone();
            approve_pair(
                &mut work,
                "second-refusal",
                [named(asking::assign("fake"), "researcher"), bad],
                1,
            );
            give_writer(&mut work, has_role, "last-writer", second);
            for turn in next_report..=9 {
                finish_report(&mut work, turn);
            }
            check_default(&mut work, has_role, "parent");
        }
    }
}

#[test]
fn a_second_named_refusal_beside_a_moving_retry_ends_only_when_the_original_is_replaced_in_place() {
    for has_role in [true, false] {
        for late in [false, true] {
            for in_place in [true, false] {
                let mut work = failed_readers(has_role, ["commands-with-scratch", "commands-with-scratch", "parent"]);
                refuse_reader(&mut work, has_role, Some(1), false);
                let (second, strict, tip) = prepare_retry_move(&mut work, has_role, 0);
                give_writer(&mut work, has_role, "strict-writer", strict);
                let mut moved = named(asking::assign("fake"), "researcher");
                moved["replaces_task"] = tip;
                let mut bad = if late {
                    invalid_copy(has_role)
                } else {
                    as_reviewer(with("opencode", &json!({"files":["text"]})), has_role)
                };
                bad["replaces_task"] = second.clone();
                approve_pair(&mut work, "move-and-refuse", [moved, bad], 1);
                if in_place {
                    give_writer(&mut work, has_role, "last-writer", second);
                } else {
                    let mut other = named(asking::assign("fake"), "researcher");
                    other["replaces_task"] = second;
                    approve_choices(&mut work, "move-other", &[other], None);
                }
                for turn in 2..=8 {
                    finish_report(&mut work, turn);
                }
                check_default(&mut work, has_role, if in_place { "parent" } else { "files-only" });
            }
        }
    }
}

#[test]
fn a_failed_move_cannot_take_a_standing_retry_away_from_an_early_refusal() {
    for has_role in [true, false] {
        let mut work = failed_readers(has_role, ["commands-with-scratch", "commands-with-scratch", "parent"]);
        refuse_reader(&mut work, has_role, Some(1), false);
        let (second, strict, tip) = prepare_retry_move(&mut work, has_role, 0);
        give_writer(&mut work, has_role, "strict-writer", strict);
        let mut failed_move = invalid_copy(!has_role);
        failed_move["replaces_task"] = tip.clone();
        let mut bad = as_reviewer(with("opencode", &json!({"files":["text"]})), has_role);
        bad["replaces_task"] = second.clone();
        let choices = [failed_move, bad, named(asking::assign("fake"), "researcher")];
        let card = group_card(&mut work, "failed-move", &choices);
        let given = allow_group(&mut work, &card);
        let tasks = &given["tasks"];
        assert!(
            tasks[0]["refusal"].as_str().unwrap().contains("Commit 0000000"),
            "{given}"
        );
        assert!(tasks[1]["refusal"].is_string(), "{given}");
        let child = tasks[2]["child"].as_str().unwrap();
        work.opens(child, 1, choices[2]["model"].as_str().unwrap());
        work.finishes(child, 1);
        let mut moved = named(asking::assign("fake"), "researcher");
        moved["replaces_task"] = tip;
        approve_choices(&mut work, "move-retry", &[moved], None);
        give_writer(&mut work, has_role, "last-writer", second);
        for turn in 2..=9 {
            finish_report(&mut work, turn);
        }
        check_default(&mut work, has_role, "files-only");
    }
}

#[test]
fn another_refusal_of_the_same_reader_cannot_make_access_depend_on_the_request_key() {
    for has_role in [true, false] {
        for key in ["another-refusal", "second-refusal"] {
            for late in [true, false] {
                let (mut work, second, _, _) = moved_retry(has_role, 0, OtherReader::NamedWriterLast);
                for (key, copy) in [(key, false), ("third-refusal", late)] {
                    let mut bad = if copy {
                        invalid_copy(has_role)
                    } else {
                        as_reviewer(with("opencode", &json!({"files":["text"]})), has_role)
                    };
                    bad["replaces_task"] = second.clone();
                    approve_pair(&mut work, key, [named(asking::assign("fake"), "researcher"), bad], 1);
                }
                give_writer(&mut work, has_role, "last-writer", second);
                for turn in 2..=10 {
                    finish_report(&mut work, turn);
                }
                check_default(&mut work, has_role, "parent");
            }
        }
    }
}

#[test]
fn a_late_refusal_beside_a_moving_retry_compares_readers_with_the_resulting_grant() {
    for has_role in [true, false] {
        check_standing_reader_on_move(has_role, true, true);
    }
}

#[test]
fn a_late_refusal_beside_a_moving_retry_does_not_take_a_wider_grant() {
    for has_role in [true, false] {
        check_standing_reader_on_move(has_role, true, false);
    }
}

#[test]
fn an_early_refusal_beside_a_moving_retry_keeps_an_independent_readers_grant() {
    for has_role in [true, false] {
        check_standing_reader_on_move(has_role, false, false);
    }
}

fn check_standing_reader_on_move(has_role: bool, late: bool, equal: bool) {
    let mut work = failed_readers(has_role, ["commands-with-scratch", "commands-with-scratch", "parent"]);
    refuse_reader(&mut work, has_role, Some(1), false);
    let (second, strict, tip) = prepare_retry_move(&mut work, has_role, 0);
    let other = if equal {
        strict
    } else {
        give_writer(&mut work, has_role, "strict-writer", strict);
        let choices = [
            as_reviewer(asking::asks("opencode", "commands"), has_role),
            asking::assign("fake"),
        ];
        let given = by_person(
            &mut work.pair,
            &json!({"op":"delegate","thread":work.parent,"turn":1,"key":"other","report":"group","assignments":choices}),
        );
        assert!(given["tasks"][0]["refusal"].is_string(), "{given}");
        let child = given["tasks"][1]["child"].as_str().unwrap();
        work.opens(child, 1, choices[1]["model"].as_str().unwrap());
        work.finishes(child, 1);
        given["tasks"][0]["task"].clone()
    };
    let mut moved = named(asking::assign("fake"), "researcher");
    moved["replaces_task"] = tip;
    let mut bad = if late {
        invalid_copy(has_role)
    } else {
        as_reviewer(with("opencode", &json!({"files":["text"]})), has_role)
    };
    bad["replaces_task"] = second.clone();
    let held = approve_pair(&mut work, "move-and-refuse", [moved, bad], 1);
    if equal {
        let mut moved = named(asking::assign("fake"), "researcher");
        moved["replaces_task"] = other;
        approve_choices(&mut work, "move-standing", &[moved], None);
    } else {
        if !late {
            assert_eq!(
                work.text("SELECT value->>'$.kept' FROM meta WHERE key='message_member:'||?1 AND value->>'$.access'='commands'", &held),
                other
            );
        }
        give_writer(&mut work, has_role, "other-writer", other);
    }
    give_writer(&mut work, has_role, "last-writer", second);
    for turn in 2..=if equal { 8 } else { 10 } {
        finish_report(&mut work, turn);
    }
    check_default(&mut work, has_role, "parent");
}

#[test]
fn a_refused_copy_for_a_different_role_keeps_that_roles_own_reader() {
    for has_role in [true, false] {
        let mut work = failed_readers(has_role, ["commands-with-scratch", "commands-with-scratch", "parent"]);
        refuse_reader(&mut work, has_role, Some(1), false);
        let (second, strict, tip) = prepare_retry_move(&mut work, has_role, 0);
        give_writer(&mut work, has_role, "strict-writer", strict);
        let reader = as_reviewer(asking::asks("opencode", "files-only"), !has_role);
        let card = group_card(&mut work, "other-reader", std::slice::from_ref(&reader));
        let given = allow_group(&mut work, &card);
        let other = &given["tasks"][0];
        fail(&mut work, other, reader["model"].as_str().unwrap());
        let mut moved = named(asking::assign("fake"), "researcher");
        moved["replaces_task"] = tip;
        let mut bad = invalid_copy(!has_role);
        bad["replaces_task"] = second.clone();
        let held = approve_pair(&mut work, "move-and-refuse", [moved.clone(), bad], 1);
        moved["replaces_task"] = other["task"].clone();
        approve_choices(&mut work, "move-standing", &[moved], None);
        give_writer(&mut work, has_role, "last-writer", second);
        for turn in 2..=10 {
            finish_report(&mut work, turn);
        }
        check_default(&mut work, !has_role, "files-only");
        check_reader_limit(&work, &held, other["task"].as_str().unwrap());
    }
}
