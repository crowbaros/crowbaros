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
fn a_saved_refusal_keeps_the_narrowed_retry_of_its_reader() {
    for has_role in [true, false] {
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
        replace_with_writer(&mut work, has_role, 0, 0);
        check_reader_limit(&work, &held, task["task"].as_str().unwrap());
    }
}

#[test]
fn recalculating_a_saved_limit_prefers_the_reader_still_in_place_after_approval() {
    for has_role in [true, false] {
        for moved in [1, 2] {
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
            approve_choices(&mut work, "move-one", &[writer, other], None);
            let last = 3 - moved;
            let expected = replacing(&work, 0, last, asking::assign("opencode"));
            let source = work.text(
                "SELECT value->>'$.kept' FROM meta WHERE key='message_member:'||?1",
                &held,
            );
            replace_with_writer(&mut work, has_role, 0, last);
            finish_report(&mut work, 2);
            check_default(&mut work, has_role, "parent");
            assert_eq!(source, expected["replaces_task"]);
            assert_eq!(
                work.text("SELECT CAST(replaced_turn AS TEXT) FROM tasks WHERE id=?1", &held),
                "2"
            );
        }
    }
}
