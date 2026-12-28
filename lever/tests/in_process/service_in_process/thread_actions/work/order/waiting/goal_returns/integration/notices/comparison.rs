mod review;

use super::*;
use std::os::unix::fs::PermissionsExt;

enum Comparison {
    Empty,
    Changed,
    Incomplete,
    Executable,
    EmptyFolder,
    FolderMode,
    LostCoverage,
}

fn open_sibling(work: &mut Working, owner: &str, saved: &Value) -> String {
    let request = json!({"op":"send","text":"Check the dependency","project":saved["project"],
        "cwd":work.pair.project,"mode":FULL,"instance":"fake"});
    let sent = by_person(&mut work.pair, &request);
    assert_eq!(sent["reply"], "sent", "{sent}");
    let sibling = sent["thread"].as_str().unwrap();
    assert_ne!(sibling, owner);
    work.opens(sibling, 1, MODEL);
    assert_eq!(
        work.text("SELECT count(*)||'' FROM goal_turns WHERE thread=?1", sibling),
        "0"
    );
    sibling.into()
}

fn finish_sibling(pair: &mut Pair, sibling: &str) -> (Value, Vec<Broadcast>) {
    pair.harness.push_event(HarnessEvent::PromptFinished {
        thread_id: sibling.into(),
        turn: 1,
        outcome: TurnOutcome::Done,
    });
    let deadline = Instant::now() + LIMIT;
    let mut events = pair.service.on_harness_readable(&mut pair.log).broadcasts;
    let summary = loop {
        if let Some(event) = events.iter().find(|event| {
            event.thread_id == sibling && event.message["event"] == "turn-changes" && event.message["turn"] == 1
        }) {
            break event.message["changes"].clone();
        }
        assert!(Instant::now() < deadline, "The sibling’s comparison never finished");
        events.extend(pair.service.on_wake(&mut pair.log).broadcasts);
        std::thread::yield_now();
    };
    (summary, events)
}

fn compare_sibling_turn(comparison: Comparison) {
    let edit = !matches!(comparison, Comparison::Empty);
    let incomplete = matches!(comparison, Comparison::Incomplete);
    let command = if matches!(comparison, Comparison::Executable) {
        "grep -qx 'from task' text && test -x dependency"
    } else {
        "grep -qx 'from task' text && grep -qx original dependency"
    };
    let (mut work, owner, saved, check) = ready_to_check(command);
    let dependency = work.pair.project.join("dependency");
    fs::write(&dependency, "original\n").unwrap();
    let folder = work.pair.project.join("figures");
    if matches!(comparison, Comparison::Executable) {
        fs::set_permissions(&dependency, fs::Permissions::from_mode(0o700)).unwrap();
    }
    if matches!(comparison, Comparison::FolderMode) {
        fs::create_dir(&folder).unwrap();
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o700)).unwrap();
    }
    verify(&mut work.pair, &saved, &check);
    let review = json!({"op":"integrate-copies","project":saved["project"],
        "action":{"type":"review","point":saved["point"]}});
    let visible = person(&mut work.pair, &review);
    assert_eq!(visible["verified"], true, "{visible}");
    let sibling = open_sibling(&mut work, &owner, &saved);
    let pair = &mut work.pair;
    match comparison {
        Comparison::Empty => {}
        Comparison::Changed | Comparison::Incomplete => fs::write(&dependency, "different\n").unwrap(),
        Comparison::Executable => fs::set_permissions(&dependency, fs::Permissions::from_mode(0o600)).unwrap(),
        Comparison::EmptyFolder => fs::create_dir(&folder).unwrap(),
        Comparison::FolderMode => fs::set_permissions(&folder, fs::Permissions::from_mode(0o750)).unwrap(),
        Comparison::LostCoverage => fs::create_dir(pair.project.join("target")).unwrap(),
    }
    if incomplete {
        let nested = pair.project.join("Edition");
        fs::create_dir(&nested).unwrap();
        let opened = by_person(pair, &json!({"op":"open-project","path":nested}));
        assert_eq!(opened["reply"], "project-saved", "{opened}");
    }
    let (summary, events) = finish_sibling(pair, &sibling);
    if matches!(
        comparison,
        Comparison::Empty | Comparison::Changed | Comparison::Incomplete
    ) {
        assert_eq!(summary["incomplete"], incomplete, "{summary}");
        assert_eq!(summary["files"], usize::from(edit && !incomplete), "{summary}");
        let observed = by_person(pair, &json!({"op":"read-changes","thread":sibling,"turn":1}));
        if incomplete {
            assert!(observed.get("files").is_none(), "{observed}");
        } else if edit {
            assert_eq!(observed["files"][0]["path"], "dependency", "{observed}");
            assert_eq!(observed["files"][0]["kind"], "modified", "{observed}");
        }
    } else {
        assert_eq!(fs::read(&dependency).unwrap(), b"original\n");
        assert_eq!(summary["files"], 0, "{summary}");
        assert_eq!(summary["incomplete"], false, "{summary}");
    }
    let current = inspect(pair, &saved);
    assert_eq!(current["receipt"]["check"], visible["receipt"]["check"], "{current}");
    assert_eq!(current["current"], true, "{current}");
    assert_eq!(current["check_current"], !edit, "{current}");
    assert_eq!(current["verified"], !edit, "{current}");
    let invalidated = events.iter().any(|event| {
        event.thread_id == "@projects"
            && (event.message["event"] == "files-edited"
                || event.message["event"] == "goals-changed"
                    && event.message["project"] == saved["project"]
                    && event.message["thread"] == owner)
    });
    assert_eq!(
        invalidated, edit,
        "A visible check and the recorded comparison disagree: {summary}"
    );
    if edit {
        assert!(
            events.iter().any(|event| {
                event.thread_id == "@projects"
                    && event.message["event"] == "files-edited"
                    && event.message["thread"] == sibling
                    && event.message["run_id"].is_null()
                    && event.message["review_id"].is_null()
            }),
            "Missing untagged notice for the sibling’s comparison: {summary}"
        );
    }
}

#[test]
fn goal_integration_a_siblings_comparison_invalidates_a_checked_dependency_without_a_harness_edit_event() {
    compare_sibling_turn(Comparison::Changed);
}

#[test]
fn goal_integration_an_incomplete_sibling_comparison_also_invalidates_the_review() {
    compare_sibling_turn(Comparison::Incomplete);
}

#[test]
fn goal_integration_a_siblings_complete_empty_comparison_leaves_the_verified_result_alone() {
    compare_sibling_turn(Comparison::Empty);
}

#[test]
fn goal_integration_a_sibling_removing_execute_permission_invalidates_the_verified_result() {
    compare_sibling_turn(Comparison::Executable);
}

#[test]
fn goal_integration_a_sibling_creating_an_empty_folder_invalidates_the_verified_result() {
    compare_sibling_turn(Comparison::EmptyFolder);
}

#[test]
fn goal_integration_a_sibling_changing_folder_permissions_invalidates_the_verified_result() {
    compare_sibling_turn(Comparison::FolderMode);
}

#[test]
fn goal_integration_a_sibling_losing_check_coverage_invalidates_the_verified_result() {
    compare_sibling_turn(Comparison::LostCoverage);
}
