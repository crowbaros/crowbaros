use super::*;

fn narrowed_retry(has_role: bool, displace: bool) -> (Working, Value) {
    let mut work = parent_in_folder(HarnessKind::OpenCode, FULL, true);
    install_copy_tools(&mut work.pair);
    std::fs::write(work.pair.project.join("text"), "original").unwrap();
    copies::repository(&work.pair.project);
    let access = if displace {
        ["commands-with-scratch", "commands", "files-only"]
    } else {
        ["files-only", "commands-with-scratch", "files-only"]
    };
    let choices = access.map(|grant| as_reviewer(asking::asks("opencode", grant), has_role));
    let given = by_person(
        &mut work.pair,
        &json!({"op":"delegate","thread":work.parent,"turn":1,"key":"first","report":"group","assignments":choices}),
    );
    for (index, grant) in access.iter().enumerate() {
        let task = &given["tasks"][index];
        if *grant == "files-only" {
            fail(&mut work, task, choices[index]["model"].as_str().unwrap());
        } else {
            assert!(task["refusal"].is_string(), "{given}");
        }
    }
    finish_report(&mut work, 1);
    let retry = replacing(&work, 0, 1, as_reviewer(asking::assign("opencode"), has_role));
    let retried = asking::receipt(&asking::reply(
        &mut work.pair,
        asking::request("retry", std::slice::from_ref(&retry)),
    ));
    let tip = &retried["tasks"][0];
    assert_eq!(tip["access"], "files-only", "{retried}");
    fail(&mut work, tip, retry["model"].as_str().unwrap());
    replace_with_writer(&mut work, has_role, if displace { 2 } else { 0 });
    let copy = replacing(&work, 1, 0, invalid_copy(has_role));
    let first = approve_pair(&mut work, "first-copy", [asking::assign("fake"), copy.clone()], 1);
    check_reader_limit(&work, &first, tip["task"].as_str().unwrap());
    (work, copy)
}

fn approve_writer(work: &mut Working, has_role: bool, group: usize, position: usize) {
    let writer = as_reviewer(asking::asks("opencode", "parent"), has_role);
    let mut choices = vec![replacing(work, group, position, writer)];
    if !has_role {
        choices.push(asking::assign("fake"));
    }
    let card = group_card(work, "last-writer", &choices);
    approve_writers(work, &card, &choices);
}

#[test]
fn a_second_late_refusal_on_a_narrowed_retry_keeps_the_displaced_limit() {
    for has_role in [true, false] {
        let (mut work, copy) = narrowed_retry(has_role, true);
        let other = replacing(&work, 0, 0, named(asking::asks("opencode", "files-only"), "researcher"));
        let displaced = other["replaces_task"].as_str().unwrap().to_owned();
        let second = approve_pair(&mut work, "second-copy", [other, copy], 1);
        approve_writer(&mut work, has_role, 1, 0);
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
        approve_writer(&mut work, has_role, 0, 2);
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
            let bad = as_reviewer(with("opencode", &json!({"files":["text"]})), has_role);
            let bad = replacing(&work, 0, 1, bad);
            let held = approve_pair(&mut work, "missing", [teammate.clone(), bad], 1);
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
