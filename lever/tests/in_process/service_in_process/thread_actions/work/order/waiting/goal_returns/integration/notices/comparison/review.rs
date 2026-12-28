use super::*;
use std::os::unix::fs::MetadataExt;

enum ResultAfterTurn {
    Unchanged,
    Replaced,
    CheckExpired,
}

fn visible_check(visible: Value) -> Value {
    assert_eq!(visible["verified"], true, "{visible}");
    if visible["type"] == "review" {
        assert!(visible["recovery"]["digest"].is_string(), "{visible}");
    }
    visible["receipt"]["check"].clone()
}

fn recorded_check(pair: &mut Pair, saved: &Value) -> Value {
    let history = by_person(
        pair,
        &json!({"op":"integrate-copies","project":saved["project"],"action":{"type":"history"}}),
    );
    let receipt = &history["receipts"][0];
    assert_eq!(receipt["point"], saved["point"], "{history}");
    assert_eq!(receipt["check"]["status"], "succeeded", "{history}");
    assert!(receipt["check"]["files"].is_string(), "{history}");
    receipt["check"].clone()
}

fn finish_and_review(pair: &mut Pair, sibling: &str, saved: &Value, check: &Value, expected: ResultAfterTurn) {
    let (summary, events) = finish_sibling(pair, sibling);
    assert_eq!(summary["files"], 0, "{summary}");
    assert_eq!(summary["incomplete"], false, "{summary}");
    let notices: Vec<_> = events
        .iter()
        .filter(|event| event.thread_id == "@projects")
        .map(|event| &event.message)
        .filter(|notice| {
            notice["event"] == "files-edited"
                || notice["event"] == "goals-changed"
                    && notice["thread"] == saved["goal"]["thread"]
                    && notice["project"] == saved["project"]
        })
        .collect();
    let untagged = notices.iter().any(|notice| {
        notice["event"] == "files-edited"
            && notice["thread"] == sibling
            && notice["run_id"].is_null()
            && notice["review_id"].is_null()
    });
    let inspected = inspect(pair, saved);
    let reviewed = review(pair, saved);
    for result in [&inspected, &reviewed] {
        assert_eq!(result["receipt"]["check"], *check, "{result}");
        assert_eq!(result["receipt"]["state"], "applied", "{result}");
    }
    let current = !matches!(expected, ResultAfterTurn::Replaced);
    let verified = matches!(expected, ResultAfterTurn::Unchanged);
    let status = |value: &Value| {
        json!({"current":value["current"],
        "check_current":value["check_current"], "verified":value["verified"]})
    };
    let wanted = json!({"current":current, "check_current":verified, "verified":verified});
    assert_eq!(
        json!({"inspection":status(&inspected), "review":status(&reviewed),
            "can_recover":reviewed["recovery"]["digest"].is_string(),
            "untagged_edit":untagged, "quiet":notices.is_empty()}),
        json!({"inspection":wanted, "review":wanted,
            "can_recover":current, "untagged_edit":!verified, "quiet":verified}),
        "Notices {notices:?}"
    );
}

fn ready_with_map() -> (Working, String, Value, Value) {
    let (mut work, thread) = linked(&MemoryKeyring::unlocked());
    let goal = work.text("SELECT goal FROM goal_turns WHERE thread=?1 AND turn=2", &thread);
    fs::create_dir(work.pair.project.join("figures")).unwrap();
    let mut assignment = proposed();
    assignment["files"] = json!(["figures/map.ppm"]);
    let (child, _) = work.child_of(&thread, "map", &assignment);
    let (_, folder) = work.copy_of(&child);
    let figures = Path::new(&folder).join("figures");
    fs::create_dir_all(&figures).unwrap();
    draw_map(&mut work, &child, figures.to_str().unwrap());
    work.done(&child, 1);
    compared_turn(&mut work, &child, 1);
    ready_with_file(
        (work, thread, goal, child),
        "figures/map.ppm",
        json!([{"id":"proof","name":"Proof","command":"test -s figures/map.ppm"}]),
    )
}

enum Replacement {
    File,
    Folder,
    None,
}

fn replace_map(replacement: Replacement) {
    let (mut work, owner, saved, check) = ready_with_map();
    assert_eq!(fs::read(work.pair.project.join("figures/map.ppm")).unwrap(), IMAGE);
    verify(&mut work.pair, &saved, &check);
    let visible = visible_check(review(&mut work.pair, &saved));
    let sibling = open_sibling(&mut work, &owner, &saved);
    let pair = &mut work.pair;
    let folder = pair.project.join("figures");
    let map = folder.join("map.ppm");
    let original = fs::metadata(&map).unwrap();
    let parent = fs::metadata(&folder).unwrap();
    let aside = pair._dir.0.join("aside");
    match replacement {
        Replacement::File => {
            fs::copy(&map, &aside).unwrap();
            fs::rename(&aside, &map).unwrap();
        }
        Replacement::Folder => {
            fs::rename(&folder, &aside).unwrap();
            fs::create_dir(&folder).unwrap();
            fs::set_permissions(&folder, parent.permissions()).unwrap();
            fs::rename(aside.join("map.ppm"), &map).unwrap();
        }
        Replacement::None => assert_eq!(recorded_check(pair, &saved), visible),
    }
    for (path, before, replaced) in [
        (&map, original, matches!(replacement, Replacement::File)),
        (&folder, parent, matches!(replacement, Replacement::Folder)),
    ] {
        let after = fs::metadata(path).unwrap();
        assert_eq!((before.mode(), before.gid()), (after.mode(), after.gid()));
        assert_eq!(before.ino() != after.ino(), replaced);
    }
    assert_eq!(fs::read(&map).unwrap(), IMAGE);
    let expected = if matches!(replacement, Replacement::None) {
        ResultAfterTurn::Unchanged
    } else {
        ResultAfterTurn::Replaced
    };
    finish_and_review(pair, &sibling, &saved, &visible, expected);
}

#[test]
fn goal_integration_replacing_an_added_image_with_identical_bytes_invalidates_the_drawer() {
    replace_map(Replacement::File);
}

#[test]
fn goal_integration_replacing_only_the_containing_folder_invalidates_the_drawer() {
    replace_map(Replacement::Folder);
}

#[test]
fn goal_integration_an_unchanged_sibling_turn_keeps_an_applied_image_verified() {
    replace_map(Replacement::None);
}

#[test]
fn goal_integration_removing_only_a_folders_sticky_bit_expires_the_saved_check_and_drawer() {
    let (mut work, owner, saved, check) = ready_to_check("grep -qx 'from task' text && test -k figures");
    let folder = work.pair.project.join("figures");
    fs::create_dir(&folder).unwrap();
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o1700)).unwrap();
    assert_eq!(fs::metadata(&folder).unwrap().mode() & 0o7777, 0o1700);
    verify(&mut work.pair, &saved, &check);
    let visible = visible_check(review(&mut work.pair, &saved));
    let sibling = open_sibling(&mut work, &owner, &saved);
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(fs::metadata(&folder).unwrap().mode() & 0o7777, 0o700);
    finish_and_review(
        &mut work.pair,
        &sibling,
        &saved,
        &visible,
        ResultAfterTurn::CheckExpired,
    );
}

enum Publication {
    Check,
    CheckAndReview,
    Review,
    Inspection,
}

fn temporary_permission(published: Publication) {
    let (mut work, owner, saved, check) = ready_to_check("grep -qx 'from task' text && test -x dependency");
    let dependency = work.pair.project.join("dependency");
    fs::write(&dependency, "original\n").unwrap();
    let mode = |bits| fs::set_permissions(&dependency, fs::Permissions::from_mode(bits)).unwrap();
    if matches!(published, Publication::Review | Publication::Inspection) {
        mode(0o700);
        verify(&mut work.pair, &saved, &check);
    }
    mode(0o600);
    let sibling = open_sibling(&mut work, &owner, &saved);
    mode(0o700);
    let visible = match published {
        Publication::Check => {
            let answer = work.pair.response(&check);
            assert_eq!(answer["ok"], true, "{answer}");
            recorded_check(&mut work.pair, &saved)
        }
        Publication::CheckAndReview => {
            verify(&mut work.pair, &saved, &check);
            visible_check(review(&mut work.pair, &saved))
        }
        Publication::Review => visible_check(review(&mut work.pair, &saved)),
        Publication::Inspection => visible_check(inspect(&mut work.pair, &saved)),
    };
    mode(0o600);
    assert_eq!(fs::metadata(&dependency).unwrap().mode() & 0o7777, 0o600);
    finish_and_review(
        &mut work.pair,
        &sibling,
        &saved,
        &visible,
        ResultAfterTurn::CheckExpired,
    );
}

#[test]
fn goal_integration_a_pass_during_a_temporary_change_expires_when_the_sibling_restores_the_file() {
    temporary_permission(Publication::CheckAndReview);
}

#[test]
fn goal_integration_a_check_alone_during_a_temporary_change_notifies_when_the_sibling_restores_the_file() {
    temporary_permission(Publication::Check);
}

#[test]
fn goal_integration_a_review_during_a_temporary_change_expires_when_the_sibling_restores_the_file() {
    temporary_permission(Publication::Review);
}

#[test]
fn goal_integration_an_inspection_during_a_temporary_change_expires_when_the_sibling_restores_the_file() {
    temporary_permission(Publication::Inspection);
}
