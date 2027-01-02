mod resuming;
mod teammates;
mod transfers;

use super::*;

fn failed_readers(has_role: bool, access: [&str; 3]) -> Working {
    let mut work = parent_in_folder(HarnessKind::OpenCode, FULL, true);
    install_copy_tools(&mut work.pair);
    std::fs::write(work.pair.project.join("text"), "original").unwrap();
    copies::repository(&work.pair.project);
    let choices = access.map(|grant| as_reviewer(asking::asks("opencode", grant), has_role));
    let given = by_person(
        &mut work.pair,
        &json!({"op":"delegate","thread":work.parent,"turn":1,"key":"first","report":"group","assignments":choices}),
    );
    for (index, grant) in access.iter().enumerate() {
        let task = &given["tasks"][index];
        if matches!(*grant, "files-only" | "parent") {
            fail(&mut work, task, choices[index]["model"].as_str().unwrap());
        } else {
            assert!(task["refusal"].is_string(), "{given}");
        }
    }
    finish_report(&mut work, 1);
    work
}

fn narrowed_retry(has_role: bool, displace: bool) -> (Working, Value) {
    let access = if displace {
        ["commands-with-scratch", "commands", "files-only"]
    } else {
        ["files-only", "commands-with-scratch", "files-only"]
    };
    let mut work = failed_readers(has_role, access);
    let retry = replacing(&work, 0, 1, as_reviewer(asking::assign("opencode"), has_role));
    let retried = asking::receipt(&asking::reply(
        &mut work.pair,
        asking::request("retry", std::slice::from_ref(&retry)),
    ));
    let tip = &retried["tasks"][0];
    assert_eq!(tip["access"], "files-only", "{retried}");
    fail(&mut work, tip, retry["model"].as_str().unwrap());
    replace_with_writer(&mut work, has_role, 0, if displace { 2 } else { 0 });
    let copy = replacing(&work, 1, 0, invalid_copy(has_role));
    let first = approve_pair(&mut work, "first-copy", [asking::assign("fake"), copy.clone()], 1);
    check_reader_limit(&work, &first, tip["task"].as_str().unwrap());
    (work, copy)
}

#[test]
fn a_second_late_refusal_on_a_narrowed_retry_keeps_the_displaced_limit() {
    for has_role in [true, false] {
        let (mut work, copy) = narrowed_retry(has_role, true);
        let other = replacing(&work, 0, 0, named(asking::asks("opencode", "files-only"), "researcher"));
        let displaced = other["replaces_task"].as_str().unwrap().to_owned();
        let second = approve_pair(&mut work, "second-copy", [other, copy], 1);
        replace_with_writer(&mut work, has_role, 1, 0);
        finish_report(&mut work, 2);
        let default = as_reviewer(asking::assign("opencode"), has_role);
        let reply = asking::reply(&mut work.pair, asking::request("default", &[default]));
        refused(&reply, "cannot run commands with private scratch space");
        assert_eq!(
            work.text(
                "SELECT value->>'$.kept' FROM meta WHERE key='message_member:'||?1 AND value->>'$.access'='commands-with-scratch'",
                &second
            ),
            displaced
        );
    }
}

#[test]
fn a_second_late_refusal_on_a_narrowed_retry_cannot_revive_a_wider_predecessor() {
    for has_role in [true, false] {
        let (mut work, copy) = narrowed_retry(has_role, false);
        let second = approve_pair(&mut work, "second-copy", [asking::assign("fake"), copy], 1);
        let other = replacing(&work, 1, 0, named(asking::asks("opencode", "files-only"), "researcher"));
        approve_choices(&mut work, "displace", &[other], None);
        replace_with_writer(&mut work, has_role, 0, 2);
        finish_report(&mut work, 2);
        assert_eq!(
            work.text("SELECT CAST(person_chose AS TEXT) FROM tasks WHERE id=?1", &second),
            "0"
        );
        check_default(&mut work, has_role, "parent");
    }
}

#[test]
fn two_approved_writers_can_release_their_own_limits_in_either_order() {
    for has_role in [true, false] {
        for strict_first in [true, false] {
            let mut work = different_limits(has_role);
            let teammate = named(asking::assign("fake"), "researcher");
            let held = refuse_reader(&mut work, has_role, Some(1), false);
            let writer = as_reviewer(asking::asks("opencode", "parent"), has_role);
            let [one, two] = [0, 1].map(|position| [replacing(&work, 0, position, writer.clone()), teammate.clone()]);
            let first = group_card(&mut work, "first-writer", &one);
            let second = teammate_card(&mut work.pair, &two);
            let mut cards = [(TOOL, first), (TOOL + 1, second)];
            if !strict_first {
                cards.reverse();
            }
            for (peer, card) in cards {
                assert_eq!(work.pair.answer(&card, "once")["reply"], "ok");
                let reply = project_reply(&mut work.pair.service, &mut work.pair.log, peer);
                assert_eq!(
                    reply["ok"], true,
                    "role={has_role} strict_first={strict_first}: {reply}"
                );
                let given = asking::receipt(&reply);
                assert_eq!(given["tasks"][0]["access"], "parent", "{given}");
                for (index, model) in [writer["model"].as_str().unwrap(), MODEL].into_iter().enumerate() {
                    let child = given["tasks"][index]["child"].as_str().unwrap();
                    work.opens(child, 1, model);
                    work.finishes(child, 1);
                }
            }
            finish_report(&mut work, 2);
            assert_eq!(
                work.text("SELECT CAST(replaced_turn AS TEXT) FROM tasks WHERE id=?1", &held),
                "2"
            );
            check_default(&mut work, has_role, "parent");
        }
    }
}

fn refuse_reader(work: &mut Working, has_role: bool, position: Option<usize>, late: bool) -> String {
    let bad = if late {
        invalid_copy(has_role)
    } else {
        as_reviewer(with("opencode", &json!({"files":["text"]})), has_role)
    };
    let choice = match position {
        Some(at) => replacing(work, 0, at, bad),
        None => bad,
    };
    approve_pair(work, "refuse", [named(asking::assign("fake"), "researcher"), choice], 1)
}

fn check_next_limit(work: &mut Working, has_role: bool, held: &str, expected: &str) {
    let other = replacing(work, 0, 1, named(asking::asks("opencode", "files-only"), "researcher"));
    let source = other["replaces_task"].as_str().unwrap().to_owned();
    approve_choices(work, "displace", &[other], None);
    finish_report(work, 2);
    assert_eq!(
        work.text(
            "SELECT value->>'$.kept' FROM meta WHERE key='message_member:'||?1",
            held
        ),
        source
    );
    assert_eq!(
        work.text(
            "SELECT value->>'$.access' FROM meta WHERE key='message_member:'||?1",
            held
        ),
        expected
    );
    let default = as_reviewer(asking::assign("opencode"), has_role);
    let reply = asking::reply(&mut work.pair, asking::request("default", &[default]));
    if expected == "files-only" {
        assert_eq!(asking::receipt(&reply)["tasks"][0]["access"], expected);
    } else {
        refused(&reply, "cannot run commands");
    }
}

#[test]
fn a_fresh_refusal_keeps_the_next_limit_when_the_strictest_reader_is_replaced() {
    for has_role in [true, false] {
        for late in [false, true] {
            let mut work = different_limits(has_role);
            let held = refuse_reader(&mut work, has_role, None, late);
            replace_with_writer(&mut work, has_role, 0, 0);
            check_next_limit(&mut work, has_role, &held, "commands-with-scratch");
        }
    }
}

#[test]
fn a_refused_writer_keeps_the_next_limit_when_the_strictest_reader_is_replaced() {
    for has_role in [true, false] {
        for late in [false, true] {
            let mut work = failed_readers(has_role, ["files-only", "commands-with-scratch", "parent"]);
            let held = refuse_reader(&mut work, has_role, Some(2), late);
            replace_with_writer(&mut work, has_role, 0, 0);
            replace_with_writer(&mut work, has_role, 0, 2);
            check_next_limit(&mut work, has_role, &held, "commands-with-scratch");
        }
    }
}

#[test]
fn a_saved_refusal_keeps_the_narrowest_surviving_reader() {
    for has_role in [true, false] {
        for middle in ["commands", "files-only"] {
            let mut work = failed_readers(has_role, ["files-only", middle, "commands-with-scratch"]);
            let held = refuse_reader(&mut work, has_role, Some(2), false);
            replace_with_writer(&mut work, has_role, 0, 0);
            replace_with_writer(&mut work, has_role, 0, 2);
            check_next_limit(&mut work, has_role, &held, middle);
        }
    }
}

#[test]
fn recalculating_a_saved_limit_prefers_the_reader_still_in_place_after_approval() {
    for has_role in [true, false] {
        for moved in [1, 2] {
            for overlap in [false, true] {
                check_remaining_reader(has_role, moved, overlap);
            }
        }
    }
}

fn check_remaining_reader(has_role: bool, moved: usize, overlap: bool) {
    let mut work = failed_readers(
        has_role,
        ["files-only", "commands-with-scratch", "commands-with-scratch"],
    );
    let held = refuse_reader(&mut work, has_role, None, false);
    let writer = replacing(&work, 0, 0, as_reviewer(asking::asks("opencode", "parent"), has_role));
    let other = replacing(
        &work,
        0,
        moved,
        named(asking::asks("opencode", "files-only"), "researcher"),
    );
    let last = 3 - moved;
    let expected = replacing(
        &work,
        0,
        last,
        as_reviewer(asking::asks("opencode", "parent"), has_role),
    );
    let changes = [writer, other];
    let first = group_card(&mut work, "move-one", &changes);
    let pending = overlap.then(|| {
        teammate_card(
            &mut work.pair,
            &[expected.clone(), named(asking::assign("fake"), "researcher")],
        )
    });
    approve_writers(&mut work, &first, &changes);
    let source = work.text(
        "SELECT value->>'$.kept' FROM meta WHERE key='message_member:'||?1",
        &held,
    );
    if let Some(card) = pending {
        assert_eq!(work.pair.answer(&card, "once")["reply"], "ok");
        let given = asking::receipt(&project_reply(&mut work.pair.service, &mut work.pair.log, TOOL + 1));
        assert_eq!(given["tasks"][0]["access"], "parent");
        for (index, model) in [expected["model"].as_str().unwrap(), MODEL].into_iter().enumerate() {
            let child = given["tasks"][index]["child"].as_str().unwrap();
            work.opens(child, 1, model);
            work.finishes(child, 1);
        }
    } else {
        replace_with_writer(&mut work, has_role, 0, last);
    }
    finish_report(&mut work, 2);
    check_default(&mut work, has_role, "parent");
    assert_eq!(source, expected["replaces_task"]);
    assert_eq!(
        work.text("SELECT CAST(replaced_turn AS TEXT) FROM tasks WHERE id=?1", &held),
        "2"
    );
}

#[test]
fn a_saved_refusal_keeps_the_narrowed_retry_of_its_reader() {
    for has_role in [true, false] {
        for displace_before in [None, Some(2), Some(5)] {
            let mut work = different_limits(has_role);
            let held = refuse_reader(&mut work, has_role, Some(1), false);
            let retry = replacing(&work, 0, 1, as_reviewer(asking::assign("opencode"), has_role));
            let given = asking::receipt(&asking::reply(
                &mut work.pair,
                asking::request("retry", std::slice::from_ref(&retry)),
            ));
            let task = &given["tasks"][0];
            assert_eq!(task["access"], "files-only", "{given}");
            fail(&mut work, task, retry["model"].as_str().unwrap());
            if displace_before.is_some() {
                let mut other = named(asking::asks("opencode", "files-only"), "researcher");
                other["replaces_task"] = task["task"].clone();
                approve_choices(&mut work, "displace-retry", &[other], None);
            }
            let turn = displace_before.unwrap_or(2);
            for report in 2..turn {
                finish_report(&mut work, report);
            }
            replace_with_writer(&mut work, has_role, 0, 0);
            check_reader_limit(&work, &held, task["task"].as_str().unwrap());
            if displace_before.is_some() {
                for report in turn..=5 {
                    finish_report(&mut work, report);
                }
                check_default(&mut work, has_role, "files-only");
            }
        }
    }
}

#[test]
fn a_fresh_refusal_after_a_reader_moves_keeps_its_limit_when_the_twin_is_replaced() {
    for has_role in [true, false] {
        for turn in [2, 3] {
            let reader = as_reviewer(asking::asks("opencode", "files-only"), has_role);
            let mut work = failed_group_in(&[reader.clone(), reader], true);
            std::fs::write(work.pair.project.join("text"), "original").unwrap();
            copies::repository(&work.pair.project);
            let other = replacing(&work, 0, 1, named(asking::asks("opencode", "files-only"), "researcher"));
            let moved = other["replaces_task"].as_str().unwrap().to_owned();
            approve_choices(&mut work, "displace-twin", &[other], None);
            let held = refuse_reader(&mut work, has_role, None, false);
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
fn a_second_copy_refusal_keeps_a_new_reader_with_narrower_access() {
    for has_role in [true, false] {
        let mut work = parent_in_folder(HarnessKind::OpenCode, FULL, true);
        install_copy_tools(&mut work.pair);
        std::fs::write(work.pair.project.join("text"), "original").unwrap();
        copies::repository(&work.pair.project);
        let choices = [
            as_reviewer(asking::asks("opencode", "commands"), has_role),
            asking::assign("fake"),
        ];
        let given = by_person(
            &mut work.pair,
            &json!({"op":"delegate","thread":work.parent,"turn":1,"key":"first","report":"group","assignments":choices}),
        );
        assert!(given["tasks"][0]["refusal"].is_string(), "{given}");
        let child = given["tasks"][1]["child"].as_str().unwrap();
        work.opens(child, 1, MODEL);
        work.finishes(child, 1);
        finish_report(&mut work, 1);
        refuse_reader(&mut work, has_role, Some(0), false);
        let reader = as_reviewer(asking::asks("opencode", "files-only"), has_role);
        let card = group_card(&mut work, "narrower", std::slice::from_ref(&reader));
        let given = allow_group(&mut work, &card);
        let narrow = &given["tasks"][0];
        fail(&mut work, narrow, reader["model"].as_str().unwrap());
        let copy = replacing(&work, 0, 0, invalid_copy(has_role));
        let second = approve_pair(
            &mut work,
            "second-copy",
            [named(asking::assign("fake"), "researcher"), copy],
            1,
        );
        let mut other = named(asking::asks("opencode", "files-only"), "researcher");
        other["replaces_task"] = narrow["task"].clone();
        approve_choices(&mut work, "displace-narrower", &[other], None);
        replace_with_writer(&mut work, has_role, 0, 0);
        for turn in 2..=6 {
            finish_report(&mut work, turn);
        }
        check_default(&mut work, has_role, "files-only");
        check_reader_limit(&work, &second, narrow["task"].as_str().unwrap());
    }
}

#[test]
fn an_early_refusal_preserves_the_approved_move_of_an_identical_reader() {
    check_overlapping_moves(false);
}

#[test]
fn a_failed_copy_preserves_the_approved_move_of_an_identical_reader() {
    check_overlapping_moves(true);
}

fn check_overlapping_moves(late: bool) {
    for has_role in [true, false] {
        for moved in [0, 1] {
            let reader = as_reviewer(asking::asks("opencode", "files-only"), has_role);
            let mut work = failed_group_in(&vec![reader; if late { 3 } else { 2 }], true);
            std::fs::write(work.pair.project.join("text"), "original").unwrap();
            copies::repository(&work.pair.project);
            install_copy_tools(&mut work.pair);
            let held = late.then(|| refuse_reader(&mut work, has_role, Some(2), false));
            let last = if late {
                replacing(&work, 0, 2, invalid_copy(has_role))
            } else {
                as_reviewer(with("opencode", &json!({"files":["text"]})), has_role)
            };
            let [one, two] = [moved, 1 - moved].map(|at| {
                replacing(
                    &work,
                    0,
                    at,
                    named(asking::asks("opencode", "files-only"), "researcher"),
                )
            });
            let first = group_card(&mut work, "move-with-refusal", &[one.clone(), last.clone()]);
            let second = teammate_card(&mut work.pair, &[two]);
            let mut receipts = Vec::new();
            for (peer, card) in [(TOOL + 1, second), (TOOL, first)] {
                assert_eq!(work.pair.answer(&card, "once")["reply"], "ok");
                let reply = project_reply(&mut work.pair.service, &mut work.pair.log, peer);
                let given = asking::receipt(&reply);
                let child = given["tasks"][0]["child"].as_str().unwrap();
                work.opens(child, 1, one["model"].as_str().unwrap());
                work.finishes(child, 1);
                receipts.push(given);
            }
            let failed = &receipts[1]["tasks"][1];
            assert!(failed["refusal"].is_string(), "{failed}");
            let task = failed["task"].as_str().unwrap();
            if let Some(held) = held {
                let source = last["replaces_task"].as_str().unwrap();
                check_reader_limit(&work, &held, source);
                check_reader_limit(&work, task, source);
                replace_with_writer(&mut work, has_role, 0, 2);
            } else {
                check_reader_limit(&work, task, one["replaces_task"].as_str().unwrap());
            }
            finish_report(&mut work, 2);
            check_default(&mut work, has_role, if late { "parent" } else { "files-only" });
        }
    }
}

#[test]
fn an_unchanged_retry_does_not_revive_a_limit_transferred_to_an_identical_reader() {
    for has_role in [true, false] {
        for timing in [(2, false), (5, false), (2, true), (6, true)] {
            let reader = as_reviewer(asking::asks("opencode", "files-only"), has_role);
            let mut work = failed_group_in(&[reader.clone(), reader], true);
            std::fs::write(work.pair.project.join("text"), "original").unwrap();
            copies::repository(&work.pair.project);
            let held = refuse_reader(&mut work, has_role, Some(0), false);
            check_transferred_limit(work, Some(held), has_role, (0, 0), (0, 1), 2, timing);
        }
    }
}

#[test]
fn an_unchanged_retry_of_one_team_member_releases_the_transferred_limit() {
    for (turn, fresh, together) in [
        (3, false, false),
        (6, false, false),
        (3, true, false),
        (7, true, false),
        (3, true, true),
        (6, true, true),
    ] {
        let mut work = parent_in_folder(HarnessKind::OpenCode, FULL, true);
        std::fs::write(work.pair.project.join("text"), "original").unwrap();
        copies::repository(&work.pair.project);
        let reader = named(asking::asks("opencode", "files-only"), "reviewer");
        let team = [named(asking::assign("fake"), "researcher"), reader.clone()];
        for key in ["team-1", "team-2"] {
            let given = by_person(
                &mut work.pair,
                &json!({"op":"delegate","thread":work.parent,"turn":1,"key":key,"team":"second-look","report":"group","assignments":team}),
            );
            let child = given["tasks"][0]["child"].as_str().unwrap();
            work.opens(child, 1, MODEL);
            work.finishes(child, 1);
            fail(&mut work, &given["tasks"][1], reader["model"].as_str().unwrap());
        }
        finish_report(&mut work, 1);
        finish_report(&mut work, 2);
        let held = (!together).then(|| refuse_reader(&mut work, true, Some(1), false));
        check_transferred_limit(work, held, true, (0, 1), (1, 1), 3, (turn, fresh));
    }
}

fn check_transferred_limit(
    mut work: Working,
    held: Option<String>,
    has_role: bool,
    first: (usize, usize),
    last_reader: (usize, usize),
    start: u64,
    (turn, fresh): (u64, bool),
) {
    let reader = as_reviewer(asking::asks("opencode", "files-only"), has_role);
    let retry = replacing(&work, first.0, first.1, reader.clone());
    if let Some(held) = &held {
        check_reader_limit(&work, held, retry["replaces_task"].as_str().unwrap());
    }
    let given = asking::receipt(&asking::reply(
        &mut work.pair,
        asking::request("retry", std::slice::from_ref(&retry)),
    ));
    let task = &given["tasks"][0];
    assert_eq!(task["access"], "files-only", "{given}");
    fail(&mut work, task, retry["model"].as_str().unwrap());
    let mut other = named(asking::asks("opencode", "files-only"), "researcher");
    other["replaces_task"] = task["task"].clone();
    let last_report = start + 2 + u64::from(fresh) + u64::from(held.is_some());
    let held = if let Some(held) = held {
        approve_choices(&mut work, "displace-retry", &[other], None);
        held
    } else {
        let bad = as_reviewer(with("opencode", &json!({"files":["text"]})), has_role);
        approve_pair(&mut work, "displace-retry", [other, bad], 1)
    };
    let last = replacing(&work, last_reader.0, last_reader.1, reader);
    check_reader_limit(&work, &held, last["replaces_task"].as_str().unwrap());
    if fresh {
        let bad = as_reviewer(with("opencode", &json!({"files":["text"]})), has_role);
        let refusal = approve_pair(
            &mut work,
            "fresh",
            [named(asking::assign("fake"), "researcher"), bad],
            1,
        );
        check_reader_limit(&work, &refusal, last["replaces_task"].as_str().unwrap());
    }
    for report in start..turn {
        finish_report(&mut work, report);
    }
    replace_with_writer(&mut work, has_role, last_reader.0, last_reader.1);
    for report in turn..=last_report {
        finish_report(&mut work, report);
    }
    check_default(&mut work, has_role, "parent");
}

#[test]
fn replacing_a_wider_reader_cannot_restore_a_transferred_limit() {
    for has_role in [true, false] {
        for again in [false, true] {
            for between in [false, true] {
                let mut work = failed_readers(has_role, ["files-only", "files-only", "commands-with-scratch"]);
                let held = refuse_reader(&mut work, has_role, Some(0), false);
                let mut other = replacing(&work, 0, 0, named(asking::asks("opencode", "files-only"), "researcher"));
                if again {
                    let retry = replacing(&work, 0, 0, as_reviewer(asking::assign("opencode"), has_role));
                    let given = asking::receipt(&asking::reply(
                        &mut work.pair,
                        asking::request("retry", std::slice::from_ref(&retry)),
                    ));
                    let task = &given["tasks"][0];
                    assert_eq!(task["access"], "files-only", "{given}");
                    fail(&mut work, task, retry["model"].as_str().unwrap());
                    other["replaces_task"] = task["task"].clone();
                }
                approve_choices(&mut work, "displace", &[other], None);
                let twin = replacing(&work, 0, 1, json!({}));
                check_reader_limit(&work, &held, twin["replaces_task"].as_str().unwrap());
                replace_with_writer(&mut work, has_role, 0, 1);
                let wider = replacing(&work, 0, 2, as_reviewer(asking::asks("opencode", "parent"), has_role));
                assert_eq!(
                    work.text(
                        "SELECT value->>'$.kept' FROM meta WHERE key='message_member:'||?1 AND value->>'$.access'='commands-with-scratch'",
                        &held
                    ),
                    wider["replaces_task"]
                );
                if between {
                    finish_report(&mut work, 2);
                }
                let mut choices = vec![wider];
                if !has_role {
                    choices.push(asking::assign("fake"));
                }
                approve_choices(&mut work, "last-writer", &choices, None);
                for report in 2 + u64::from(between)..=5 + u64::from(again) {
                    finish_report(&mut work, report);
                }
                check_default(&mut work, has_role, "parent");
            }
        }
    }
}
