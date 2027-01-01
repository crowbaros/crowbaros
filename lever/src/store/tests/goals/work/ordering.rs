use super::*;
use crowbar_protocol::lever::{MachineId, OwnedThread, ProjectPlace, ThreadState};

fn overlap(name: &str) -> Tree {
    let (tree, _, [_, second]) = setup(name);
    assert_eq!(start(&tree, &message(&second, 1, "question")).unwrap(), 2);
    assert_eq!(report(&tree, Some(2)), 3);
    tree
}

fn report(tree: &Tree, waiting: Option<u64>) -> u64 {
    let turn = tree
        .store
        .begin_harness_turn_from(
            "book",
            "",
            crate::store::HarnessTurnContext {
                source: Some(crate::store::TurnContextSource::Report(1)),
                waiting,
                ..Default::default()
            },
            6,
        )
        .unwrap();
    tree.store.append_answer("book", turn, "Private report.", 6).unwrap();
    turn
}

fn finish(tree: &Tree, turn: u64, state: &TurnState) {
    tree.store.finish_turn("book", turn, state, None, 6).unwrap();
}

#[test]
fn goal_ordering_store_linked_stop_and_wait_follow_the_prompt_without_sharing_reports() {
    let tree = overlap("goal-order-links");
    tree.store
        .conn
        .execute(
            "INSERT INTO project_folders(project,path,identity,main) VALUES('p-book','/tmp','folder',1)",
            [],
        )
        .unwrap();
    let target = OwnedThread {
        thread: "book".into(),
        place: ProjectPlace {
            owner: MachineId("local".into()),
            project: "p-book".into(),
            folder: "/tmp".into(),
            identity: "folder".into(),
        },
    };
    finish(&tree, 3, &TurnState::Done);
    let shared = || {
        tree.store
            .linked_turns(&target, None)
            .unwrap()
            .0
            .into_iter()
            .map(|turn| turn.turn)
            .collect::<Vec<_>>()
    };
    assert_eq!(shared(), [1]);
    let linked = tree.store.linked_thread(&target).unwrap().unwrap();
    assert_eq!((linked.turn, linked.state), (Some(2), ThreadState::Working));
    let waited = tree.store.waited_turn("book", None).unwrap();
    assert_eq!((waited.turn, waited.state), (Some(2), ThreadState::Working));
    assert_eq!(tree.store.waited_turn("book", Some(3)).unwrap().turn, Some(3));
    finish(&tree, 2, &TurnState::Done);
    assert_eq!(shared(), [1, 2]);
    tree.close();
}

#[test]
fn goal_ordering_store_reused_call_updates_and_images_follow_the_later_step() {
    let tree = overlap("goal-order-steps");
    let step = |turn_number, is_new| {
        let patch = ActPatch {
            thread_id: "book",
            turn_number,
            harness_call_id: "read",
            is_new,
            kind: Some("read"),
            title: Some("Read a page"),
            state: Some(if is_new { &ActState::Working } else { &ActState::Done }),
            detail: None,
            replace_detail: false,
        };
        tree.store.upsert_act(&patch, 6).unwrap()
    };
    step(3, true);
    finish(&tree, 3, &TurnState::Done);
    let (_, later) = step(2, true);
    let place = tree.store.act_of_call("book", None, "read").unwrap().unwrap();
    let (turn, updated) = step(2, false);
    assert_eq!((place.turn, turn), (2, 2));
    assert_eq!(place.id, later.id);
    assert_eq!(updated.id, later.id);
    tree.close();
}

#[test]
fn goal_ordering_store_multiple_reports_keep_the_continuation_even_at_equal_times() {
    let mut tree = overlap("goal-order-multiple");
    finish(&tree, 3, &TurnState::Done);
    assert_eq!(report(&tree, Some(2)), 4);
    finish(&tree, 4, &TurnState::Done);
    assert!(!tree.store.reopen_harness_turn("book", 4, 6).unwrap());
    tree.store.append_answer("book", 2, "Both endings.", 6).unwrap();
    finish(&tree, 2, &TurnState::Done);
    tree.reopen();
    let latest = tree.store.latest_turn("book").unwrap().unwrap();
    assert_eq!(latest, (2, TurnState::Done, None));
    let summary = tree
        .store
        .list_threads()
        .unwrap()
        .into_iter()
        .find(|row| row.id == "book")
        .unwrap();
    assert_eq!((summary.turns, summary.last_reply), (4, Some(2)));
    assert_eq!(report(&tree, None), 5);
    finish(&tree, 5, &TurnState::Done);
    assert!(tree.store.reopen_harness_turn("book", 5, 6).unwrap());
    tree.close();
}

#[test]
fn goal_ordering_store_a_stale_waiting_message_cannot_displace_a_running_one() {
    let tree = overlap("goal-order-stale");
    finish(&tree, 3, &TurnState::Done);
    for stale in [1, 3, 9] {
        assert!(
            tree.store
                .begin_harness_turn_from(
                    "book",
                    "",
                    crate::store::HarnessTurnContext {
                        source: Some(crate::store::TurnContextSource::Report(1)),
                        waiting: Some(stale),
                        ..Default::default()
                    },
                    6
                )
                .is_err()
        );
        assert_eq!(
            tree.store.latest_turn("book").unwrap(),
            Some((2, TurnState::Working, None))
        );
        assert_eq!(tree.store.turn_before("book", u64::MAX).unwrap(), Some(3));
    }
    tree.close();
}

#[test]
fn goal_ordering_store_restart_while_both_work_keeps_the_persons_turn_for_recovery() {
    let mut tree = overlap("goal-order-both");
    tree.reopen();
    assert_eq!(
        tree.store.latest_turn("book").unwrap(),
        Some((2, TurnState::Interrupted, None))
    );
    assert_eq!(tree.store.turn_state("book", 3).unwrap(), Some(TurnState::Interrupted));
    tree.close();
}

#[test]
fn a_turn_stop_and_the_interrupted_work_it_leaves_have_the_same_order_on_every_exit() {
    for path in ["shutdown", "restart", "harness"] {
        for (prompt, report) in [(true, false), (false, true), (true, true), (false, false)] {
            let mut tree = overlap("goal-order-stop");
            let stopped = [prompt, report];
            for (turn, requested) in [(2, prompt), (3, report)] {
                if requested {
                    tree.store.mark_turn_stopping("book", turn).unwrap();
                }
            }
            match path {
                "harness" => {
                    tree.store.interrupt_thread_working("book", 10).unwrap();
                }
                "shutdown" => {
                    tree.store.interrupt_all_working(10).unwrap();
                }
                _ => tree.reopen(),
            }
            for _ in 0..2 {
                let expected = |asked| {
                    if asked {
                        TurnState::Stopped
                    } else {
                        TurnState::Interrupted
                    }
                };
                let latest = if prompt && !report { 3 } else { 2 };
                assert_eq!(
                    tree.store.latest_turn("book").unwrap().unwrap().0,
                    latest,
                    "{path} {stopped:?}"
                );
                for (turn, requested) in [(2, prompt), (3, report)] {
                    assert_eq!(
                        tree.store.turn_state("book", turn).unwrap(),
                        Some(expected(requested)),
                        "{path} {stopped:?}"
                    );
                }
                tree.reopen();
            }
            tree.close();
        }
    }
}

#[test]
fn goal_ordering_store_withdrawing_the_prompt_first_leaves_the_report_current() {
    let mut tree = overlap("goal-order-withdrawn");
    finish(&tree, 2, &TurnState::Stopped);
    assert_eq!(tree.store.latest_turn("book").unwrap().unwrap().0, 3);
    finish(&tree, 3, &TurnState::Done);
    tree.reopen();
    assert_eq!(
        tree.store.latest_turn("book").unwrap(),
        Some((3, TurnState::Done, Some(TurnOrigin::Harness)))
    );
    tree.close();
}
