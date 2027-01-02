use super::*;

mod refusals;

fn approve_pair(work: &mut Working, key: &str, choices: [Value; 2], refused: usize) -> String {
    let card = group_card(work, key, &choices);
    let given = allow_group(work, &card);
    let task = &given["tasks"][refused];
    assert!(task["refusal"].is_string(), "{given}");
    if choices[refused]["workspace"]["compare_with"].is_string() {
        assert!(task["refusal"].as_str().unwrap().contains("Commit 0000000"), "{given}");
    }
    let started = 1 - refused;
    let child = given["tasks"][started]["child"].as_str().unwrap();
    work.opens(child, 1, choices[started]["model"].as_str().unwrap());
    work.finishes(child, 1);
    task["task"].as_str().unwrap().to_owned()
}

fn check_default(work: &mut Working, has_role: bool, access: &str) {
    let default = as_reviewer(asking::assign("opencode"), has_role);
    let reply = asking::reply(&mut work.pair, asking::request("default", &[default]));
    assert_eq!(asking::receipt(&reply)["tasks"][0]["access"], access, "{reply}");
}

#[test]
fn a_fresh_refusal_keeps_the_displaced_readers_limit_after_another_reader_was_replaced_in_place() {
    for has_role in [true, false] {
        for twin in [false, true] {
            let reader = as_reviewer(asking::asks("opencode", "files-only"), has_role);
            let mut group = vec![reader; if twin { 2 } else { 1 }];
            group.push(asking::assign("fake"));
            let mut work = failed_group(&group);
            let missing = with("fake", &json!({"access":"parent","workspace":{"type":"copy"}}));
            if twin {
                let writer = as_reviewer(asking::asks("opencode", "parent"), has_role);
                let writer = replacing(&work, 0, 0, writer);
                if has_role {
                    approve_pair(&mut work, "replace", [writer, missing.clone()], 1);
                } else {
                    approve_with_refusals(&mut work, "replace", [writer, missing.clone(), missing.clone()]);
                }
            }
            assert_eq!(standing_limits(&work), 1);
            let displaced = standing_reader(&work);
            let other = named(asking::asks("opencode", "parent"), "researcher");
            let other = replacing(&work, 0, usize::from(twin), other);
            approve_pair(&mut work, "displace", [other, missing], 1);
            assert_eq!(standing_limits(&work), 0);
            let teammate = replacing(&work, 0, group.len() - 1, named(asking::assign("fake"), "researcher"));
            let refused = approve_pair(&mut work, "teammate", [teammate, missing_reviewer(has_role)], 1);
            finish_report(&mut work, 2);
            check_default(&mut work, has_role, "files-only");
            check_reader_limit(&work, &refused, &displaced);
        }
    }
}

#[test]
fn a_refusal_cannot_move_to_the_reader_replaced_on_the_same_card() {
    for has_role in [true, false] {
        let reader = as_reviewer(asking::asks("opencode", "files-only"), has_role);
        let mut work = failed_group(&[reader.clone(), reader]);
        let other = named(asking::asks("opencode", "files-only"), "researcher");
        let missing = missing_reviewer(has_role);
        let other = replacing(&work, 0, 0, other);
        let held = replacing(&work, 0, 1, missing.clone());
        let first = approve_pair(&mut work, "displace", [other, held], 1);
        assert_eq!(standing_limits(&work), 1);
        check_standing_reader(&work, &first);
        let displaced = work.text(
            "SELECT id FROM tasks WHERE instance=?1 AND state='failed' AND replaced_turn=2",
            "opencode",
        );
        let writer = as_reviewer(asking::asks("opencode", "parent"), has_role);
        let writer = replacing(&work, 0, 1, writer);
        let second = approve_pair(&mut work, "replace", [writer, missing], 1);
        assert_eq!(standing_limits(&work), 0);
        check_reader_limit(&work, &second, &displaced);
        finish_report(&mut work, 2);
        check_default(&mut work, has_role, "files-only");
    }
}

enum Partner {
    BadCopy,
    OtherRole,
    Reader,
    Writer,
}

fn displace_after_refusals(has_role: bool, partner: Partner, researcher_first: bool) {
    let project = matches!(partner, Partner::BadCopy);
    let count = if matches!(partner, Partner::Writer) { 3 } else { 2 };
    let reader = as_reviewer(asking::asks("opencode", "files-only"), has_role);
    let mut work = failed_group_in(&vec![reader.clone(); count], project);
    let missing = if project {
        std::fs::write(work.pair.project.join("text"), "original").unwrap();
        copies::repository(&work.pair.project);
        let mut missing = as_reviewer(asking::assign("opencode"), has_role);
        missing["files"] = json!(["text"]);
        missing
    } else {
        missing_reviewer(has_role)
    };
    let held = [0, 1].map(|position| replacing(&work, 0, position, missing.clone()));
    let [first, second] = held.clone();
    let refusals = approve_with_refusals(&mut work, "two", [asking::assign("fake"), first, second]);
    let sources = refusals.each_ref().map(|task| limit_source(&work, task));
    assert_ne!(sources[0], sources[1]);
    for (source, choice) in sources.iter().zip(held) {
        assert_eq!(choice["replaces_task"], *source);
    }
    let writer = as_reviewer(asking::asks("opencode", "parent"), has_role);
    let other = named(asking::asks("opencode", "files-only"), "researcher");
    let member = match partner {
        Partner::BadCopy => {
            let mut copy = writer.clone();
            copy["workspace"] = json!({"type":"copy","compare_with":"0".repeat(40)});
            copy
        }
        Partner::OtherRole => named(missing_reviewer(false), "researcher"),
        Partner::Reader => reader,
        Partner::Writer => writer.clone(),
    };
    let other = replacing(&work, 0, 0, other);
    let member = replacing(&work, 0, 1, member);
    let pair = if researcher_first {
        [other, member]
    } else {
        [member, other]
    };
    if matches!(partner, Partner::Reader | Partner::Writer) {
        approve_choices(&mut work, "pair", &pair, None);
    } else {
        approve_pair(&mut work, "pair", pair, usize::from(researcher_first));
    }
    finish_report(&mut work, 2);
    assert_eq!(standing_limits(&work), 1);
    let standing = standing_reader(&work);
    for (task, source) in refusals.iter().zip(sources) {
        let retired = work
            .pair
            .db
            .query_row(
                "SELECT EXISTS (SELECT 1 FROM meta WHERE key='task_replaced_by:'||?1)",
                [&source],
                |row| row.get::<_, bool>(0),
            )
            .unwrap();
        let replaced = work.text(
            "SELECT CAST(coalesce(replaced_turn,0) AS TEXT) FROM tasks WHERE id=?1",
            task,
        );
        assert_eq!(replaced, if retired { "2" } else { "0" });
        if !retired {
            check_reader_limit(&work, task, &standing);
        }
    }
    if matches!(partner, Partner::Reader) {
        let retry = work.text("SELECT value FROM meta WHERE key='task_retry:'||?1", &standing);
        let index = usize::from(researcher_first);
        assert_eq!(
            work.text("SELECT CAST(position AS TEXT) FROM tasks WHERE id=?1", &retry),
            index.to_string()
        );
        let stale = replacing(&work, 0, 1, writer);
        let before = asking::tasks(&work.pair);
        let reply = asking::reply(&mut work.pair, asking::request("grant", &[stale]));
        assert_eq!(reply["ok"], false, "{reply}");
        assert_eq!(asking::tasks(&work.pair), before);
        assert_eq!(standing_limits(&work), 1);
        return;
    }
    let mut choices = vec![replacing(&work, 0, count - 1, writer)];
    if !has_role {
        choices.push(asking::assign("fake"));
    }
    let card = group_card(&mut work, "grant", &choices);
    approve_writers(&mut work, &card, &choices);
    finish_report(&mut work, 3);
    assert_eq!(standing_limits(&work), 0);
    for task in &refusals {
        let replaced = work.text("SELECT CAST(replaced_turn AS TEXT) FROM tasks WHERE id=?1", task);
        assert!(matches!(replaced.as_str(), "2" | "3"));
    }
    check_default(&mut work, has_role, "parent");
}

#[test]
fn saved_refusals_follow_the_standing_reader_when_a_copy_fails_late() {
    for has_role in [true, false] {
        for first in [false, true] {
            displace_after_refusals(has_role, Partner::BadCopy, first);
        }
    }
}

#[test]
fn saved_refusals_follow_the_standing_reader_when_another_role_is_refused() {
    for has_role in [true, false] {
        for first in [true, false] {
            displace_after_refusals(has_role, Partner::OtherRole, first);
        }
    }
}

#[test]
fn saved_refusals_follow_the_standing_reader_when_both_teammates_start() {
    for has_role in [true, false] {
        for first in [false, true] {
            for partner in [Partner::Writer, Partner::Reader] {
                displace_after_refusals(has_role, partner, first);
            }
        }
    }
}

fn different_limits(has_role: bool) -> Working {
    let mut work = parent_in_folder(HarnessKind::OpenCode, FULL, true);
    install_copy_tools(&mut work.pair);
    std::fs::write(work.pair.project.join("text"), "original").unwrap();
    copies::repository(&work.pair.project);
    let choices =
        ["files-only", "commands-with-scratch"].map(|access| as_reviewer(asking::asks("opencode", access), has_role));
    let given = by_person(
        &mut work.pair,
        &json!({"op":"delegate","thread":work.parent,"turn":1,"key":"first","report":"group","assignments":choices}),
    );
    assert!(given["tasks"][1]["refusal"].is_string(), "{given}");
    fail(&mut work, &given["tasks"][0], choices[0]["model"].as_str().unwrap());
    finish_report(&mut work, 1);
    work
}

fn replace_with_writer(work: &mut Working, has_role: bool, group: usize, position: usize) {
    let writer = as_reviewer(asking::asks("opencode", "parent"), has_role);
    let mut choices = vec![replacing(work, group, position, writer)];
    if !has_role {
        choices.push(asking::assign("fake"));
    }
    let card = group_card(work, &format!("writer-{group}-{position}"), &choices);
    approve_writers(work, &card, &choices);
}

fn invalid_copy(has_role: bool) -> Value {
    as_reviewer(
        with(
            "opencode",
            &json!({"access":"parent","workspace":{"type":"copy","compare_with":"0".repeat(40)}}),
        ),
        has_role,
    )
}

#[test]
fn a_late_refusal_keeps_the_displaced_readers_narrower_limit() {
    for has_role in [true, false] {
        let mut work = different_limits(has_role);
        let other = replacing(&work, 0, 0, named(asking::asks("opencode", "files-only"), "researcher"));
        let reader = other["replaces_task"].as_str().unwrap().to_owned();
        let copy = replacing(&work, 0, 1, invalid_copy(has_role));
        let refused = approve_pair(&mut work, "mixed", [other, copy], 1);
        replace_with_writer(&mut work, has_role, 0, 1);
        finish_report(&mut work, 2);
        check_default(&mut work, has_role, "files-only");
        check_reader_limit(&work, &refused, &reader);
    }
}

#[test]
fn a_late_refusal_keeps_a_narrowed_retry_over_its_wider_predecessor() {
    for has_role in [true, false] {
        let mut work = different_limits(has_role);
        let retry = replacing(&work, 0, 1, as_reviewer(asking::assign("opencode"), has_role));
        let given = asking::receipt(&asking::reply(
            &mut work.pair,
            asking::request("retry", std::slice::from_ref(&retry)),
        ));
        let task = &given["tasks"][0];
        assert_eq!(task["access"], "files-only", "{given}");
        fail(&mut work, task, retry["model"].as_str().unwrap());
        replace_with_writer(&mut work, has_role, 0, 0);
        let copy = replacing(&work, 1, 0, invalid_copy(has_role));
        let refused = approve_pair(&mut work, "mixed", [asking::assign("fake"), copy], 1);
        let other = replacing(&work, 1, 0, named(asking::asks("opencode", "files-only"), "researcher"));
        approve_choices(&mut work, "displace", &[other], None);
        finish_report(&mut work, 2);
        check_default(&mut work, has_role, "files-only");
        check_reader_limit(&work, &refused, task["task"].as_str().unwrap());
    }
}

#[test]
fn replacing_one_reader_cannot_drop_a_refused_teammates_limit() {
    for has_role in [true, false] {
        for early in [true, false] {
            for order in [RetireAt::BeforeRefusal, RetireAt::AfterRefusal, RetireAt::AfterReport] {
                check_sibling_limit(has_role, early, order);
            }
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum RetireAt {
    BeforeRefusal,
    AfterRefusal,
    AfterReport,
}

fn check_sibling_limit(has_role: bool, early: bool, order: RetireAt) {
    let mut work = different_limits(has_role);
    let writer = as_reviewer(asking::asks("opencode", "parent"), has_role);
    let mut writers = vec![replacing(&work, 0, 0, writer)];
    if !has_role {
        writers.push(asking::assign("fake"));
    }
    let bad = if early {
        as_reviewer(with("opencode", &json!({"files":["text"]})), has_role)
    } else {
        invalid_copy(has_role)
    };
    let bad = replacing(&work, 0, 1, bad);
    let source = bad["replaces_task"].as_str().unwrap().to_owned();
    let first = matches!(order, RetireAt::BeforeRefusal).then(|| group_card(&mut work, "writer", &writers));
    let second = teammate_card(&mut work.pair, &[named(asking::assign("fake"), "researcher"), bad]);
    if let Some(card) = first {
        approve_writers(&mut work, &card, &writers);
    }
    assert_eq!(work.pair.answer(&second, "once")["reply"], "ok");
    let given = asking::receipt(&project_reply(&mut work.pair.service, &mut work.pair.log, TOOL + 1));
    let rejected = &given["tasks"][1];
    assert!(rejected["refusal"].is_string(), "{given}");
    let child = given["tasks"][0]["child"].as_str().unwrap();
    work.opens(child, 1, MODEL);
    work.finishes(child, 1);
    if matches!(order, RetireAt::AfterRefusal) {
        replace_with_writer(&mut work, has_role, 0, 0);
    }
    let other = replacing(&work, 0, 1, named(asking::asks("opencode", "files-only"), "researcher"));
    approve_choices(&mut work, "displace", &[other], None);
    finish_report(&mut work, 2);
    if matches!(order, RetireAt::AfterReport) {
        replace_with_writer(&mut work, has_role, 0, 0);
        finish_report(&mut work, 3);
    }
    let default = as_reviewer(asking::assign("opencode"), has_role);
    let reply = asking::reply(&mut work.pair, asking::request("default", &[default]));
    assert_eq!(
        reply["ok"], false,
        "role={has_role} early={early} order={order:?}: {reply}"
    );
    refused(&reply, "cannot run commands with private scratch space");
    assert_eq!(
        work.text(
            "SELECT value->>'$.kept' FROM meta
             WHERE key='message_member:'||?1 AND value->>'$.access'='commands-with-scratch'",
            rejected["task"].as_str().unwrap()
        ),
        source
    );
}
