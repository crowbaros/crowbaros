use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Writer {
    Idle,
    BusyBeforeApproval,
    BusyDuringChecks,
}

#[test]
fn a_writer_keeps_its_own_replacement_when_a_sibling_limits_access() {
    for from in [0, 1] {
        for at in [0, 1] {
            check_limited_writer(from, at, Writer::Idle, false);
        }
    }
}

#[test]
fn a_busy_writer_never_becomes_the_source_of_a_readers_limit() {
    for from in [0, 1] {
        for at in [0, 1] {
            for state in [Writer::BusyBeforeApproval, Writer::BusyDuringChecks] {
                for explicit in [false, true] {
                    check_limited_writer(from, at, state, explicit);
                }
            }
        }
    }
}

fn check_limited_writer(from: usize, at: usize, state: Writer, explicit: bool) {
    let writer = asking::asks("opencode", "parent");
    let mut original = vec![asking::asks("opencode", "files-only")];
    original.insert(from, writer.clone());
    let mut work = failed_group(&original);
    let child = work.text("SELECT child_thread FROM tasks WHERE limited_to=?1", "parent");
    let source = work.text("SELECT id FROM tasks WHERE child_thread=?1", &child);
    let reader = work.text("SELECT id FROM tasks WHERE limited_to=?1", "files-only");
    if state == Writer::BusyBeforeApproval {
        message_child(&mut work, &child);
    }
    let mut returning = with("opencode", &json!({"continue_child":child}));
    if explicit {
        returning["access"] = json!("parent");
    }
    let mut choices = vec![writer.clone()];
    choices.insert(at, returning.clone());
    let card = group_card(&mut work, "replace", &choices);
    let given = if state == Writer::BusyDuringChecks {
        let release = overlaps::hold_approval(&mut work.pair, TOOL, &card);
        message_child(&mut work, &child);
        release(&mut work.pair.service);
        asking::receipt(&work.pair.next())
    } else {
        allow_group(&mut work, &card)
    };
    let fresh = &given["tasks"][1 - at];
    let continued = &given["tasks"][at];
    assert_eq!(fresh["access"], "parent", "{given}");
    let successor = "SELECT coalesce((SELECT value FROM meta WHERE key='task_replaced_by:'||?1),'missing')";
    assert_eq!(work.text(successor, &reader), fresh["task"], "{given}");
    if state == Writer::Idle {
        assert_eq!(continued["child"], child, "{given}");
        assert_eq!(work.text(successor, &source), continued["task"]);
        return;
    }
    assert!(continued["refusal"].as_str().unwrap().contains("busy"), "{given}");
    assert_eq!(
        work.pair.count("tasks WHERE state='failed' AND replaced_turn IS NULL"),
        1
    );
    assert_eq!(work.pair.count("tasks WHERE state='refused' AND person_chose"), 0);
    assert_eq!(
        work.pair
            .count("meta WHERE key GLOB 'message_member:*' AND value->>'$.claim'='limit'"),
        0
    );
    work.prompt_in(&child, 2).unwrap();
    work.finishes(&child, 2);
    let same_turn = group_card(&mut work, "same-turn", std::slice::from_ref(&returning));
    assert!(
        same_turn["detail"]
            .as_str()
            .unwrap()
            .contains("This is more than you chose for it: Files only"),
        "{same_turn}"
    );
    assert_eq!(work.pair.answer(&same_turn, "no")["reply"], "ok");
    refused(&work.pair.next(), "declined");
    let sibling = fresh["child"].as_str().unwrap();
    work.opens(sibling, 1, writer["model"].as_str().unwrap());
    work.finishes(sibling, 1);
    finish_report(&mut work, 2);
    let retry = asking::receipt(&asking::reply(&mut work.pair, asking::request("later", &[returning])));
    assert_eq!(retry["tasks"][0]["child"], child, "{retry}");
    assert_eq!(retry["tasks"][0]["access"], "parent", "{retry}");
    assert_eq!(
        work.text("SELECT value FROM meta WHERE key='task_retry:'||?1", &source),
        retry["tasks"][0]["task"]
    );
}

fn kept_source(work: &Working) -> String {
    work.text(
        "SELECT value->>'$.kept' FROM meta WHERE key GLOB 'message_member:*' AND value->>'$.claim'=?1",
        "limit",
    )
}

#[test]
fn a_displaced_reader_keeps_its_limit_separate_from_a_writer() {
    for has_role in [false, true] {
        let mut sources =
            ["files-only", "parent"].map(|access| as_reviewer(asking::asks("opencode", access), has_role));
        for _ in 0..2 {
            let mut work = failed_group(&sources);
            let reader = work.text("SELECT id FROM tasks WHERE limited_to=?1", "files-only");
            let other = named(asking::asks("opencode", "files-only"), "researcher");
            approve_choices(
                &mut work,
                "partial",
                &[other, missing_reviewer_for_test(has_role)],
                Some(1),
            );
            assert_eq!(kept_source(&work), reader, "{sources:?}");
            sources.reverse();
        }
    }
}

#[test]
fn a_refused_assignment_keeps_the_narrowest_original_grant() {
    for order in [0, 1] {
        let mut originals = [
            asking::asks("opencode", "parent"),
            asking::asks("opencode", "files-only"),
        ];
        originals.swap(0, order);
        let mut work = failed_group(&originals);
        assert_eq!(
            work.pair
                .db
                .execute("UPDATE tasks SET limited_to='commands' WHERE limited_to='parent'", [])
                .unwrap(),
            1
        );
        let card = group_card(
            &mut work,
            "other",
            &[asking::assign("fake"), missing_reviewer_for_test(false)],
        );
        let given = allow_group(&mut work, &card);
        assert!(given["tasks"][1]["refusal"].is_string());
        let reader = work.text(
            "SELECT id FROM tasks WHERE state='failed' AND limited_to=?1",
            "files-only",
        );
        assert_eq!(kept_source(&work), reader, "{order}");
    }
}
