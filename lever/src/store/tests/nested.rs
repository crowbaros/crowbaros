use super::branches::{Tree, brought_back_after_the_answer, check_every_wait_is_shown, check_nothing_is_lost, folder};
use super::*;
use crate::observation::Observation;
use crate::store::threads::ANY_WAITING;
use crowbar_protocol::lever::{RecoveryAction, RecoveryState, TaskReport};
use std::collections::{BTreeSet, VecDeque};

fn close_group(tree: &Tree, giver: &str, task: &str) -> Result<(), String> {
    recover(tree, giver, task, &RecoveryAction::ReturnResults {})
}

fn recover(tree: &Tree, giver: &str, task: &str, action: &RecoveryAction) -> Result<(), String> {
    let request = tree.offered(giver, task, action).ok_or("Nothing is offered.")?;
    let plan = tree
        .store
        .recovery_plan(&request, &folder())?
        .ok_or("There is no plan.")?;
    tree.store
        .recover_assignments(
            &request,
            &folder(),
            &plan,
            Admission {
                limits: tree.limits.get(),
                ..admission(true, 31)
            },
        )
        .map(drop)
}

fn answer(tree: &Tree, thread: &str, answer: &str) {
    let turn = tree.last_turn(thread) as i64;
    tree.store
        .conn
        .execute(
            "UPDATE turns SET answer=?3 WHERE thread_id=?1 AND turn_number=?2",
            params![thread, turn, answer],
        )
        .unwrap();
    tree.end(thread, &TurnState::Done);
}

fn waiting_child(name: &str) -> (Tree, String, [String; 2]) {
    let tree = Tree::new(name);
    let task = tree.give("top", &["m"]).remove(0);
    let given = tree.give("m", &["one", "two"]).try_into().unwrap();
    answer(&tree, "m", "I gave this to two threads.");
    (tree, task, given)
}

#[test]
fn a_task_stays_open_until_its_delegates_reported_and_returns_the_last_answer() {
    let (tree, task, [one, two]) = waiting_child("nested-open");
    assert_eq!(tree.state(&task), "working");
    assert!(matches!(
        tree.store.finish_task("m", 1, 21).unwrap(),
        crate::store::TaskEnding::Awaits
    ));
    let below = tree.summary(&task).delegates.unwrap();
    assert_eq!((below.working, below.awaited), (2, true));
    tree.end("one", &TurnState::Done);
    assert_eq!(tree.deliver("m"), Some((2, vec![one])));
    let row = tree.summary(&task);
    assert_eq!(row.child.as_ref().unwrap().turn, 2);
    assert_eq!(
        row.delegates.map(|below| (below.working, below.awaited)),
        Some((1, false))
    );
    answer(&tree, "m", "One is done.");
    assert_eq!(tree.state(&task), "working");
    tree.end("two", &TurnState::Failed);
    let ended = tree.summary(&task).delegates.unwrap();
    assert_eq!((ended.working, ended.awaited), (0, true));
    assert_eq!(tree.deliver("m"), Some((3, vec![two])));
    assert!(tree.deliver("top").is_none());
    answer(&tree, "m", "Both are done.");
    assert_eq!(tree.state(&task), "done");
    assert!(tree.summary(&task).delegates.is_none());
    tree.end("top", &TurnState::Done);
    assert_eq!(tree.deliver("top"), Some((2, vec![task.clone()])));
    let page = crate::store::TaskResultPage { task, offset: 0 };
    let result = tree.store.task_result("top", &page, &[]).unwrap().unwrap();
    assert_eq!(result.answer.as_deref(), Some("Both are done."));
    tree.close();
}

#[test]
fn a_result_turn_keeps_the_conditions_and_the_folder_the_work_began_with() {
    let tree = Tree::new("nested-carried");
    let mut request = tree.request("top", 1, &TaskReport::Each);
    request.assignments[0].done_when = Some("The tests pass.".into());
    request.assignments[0].stop_when = Some("Stop before pushing.".into());
    let plan = super::limits::ordinary("m", "full-access");
    let (_, tasks) = tree
        .store
        .begin_group(&request, &folder(), &[plan], admission(false, 12))
        .unwrap();
    let source = Observation::take(std::path::Path::new("/"), None, 12);
    tree.store.record_delegate_source("m", 1, &source, &[]).unwrap();
    tree.give("m", &["one"]);
    tree.give("m", &["two"]);
    answer(&tree, "m", "Waiting.");
    type Carried = (
        Option<i64>,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
    );
    let carried = |turn: i64| -> Carried {
        tree.store
            .conn
            .query_row(
                "SELECT continues,done_when,stop_when,started_from,assignment_start FROM turns
                 WHERE thread_id='m' AND turn_number=?1",
                [turn],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .unwrap()
    };
    let first = carried(1);
    assert!(first.3.is_some());
    tree.end("one", &TurnState::Done);
    assert_eq!(tree.deliver("m").unwrap().0, 2);
    answer(&tree, "m", "One.");
    tree.follow_up("m");
    answer(&tree, "m", "To the person.");
    tree.end("two", &TurnState::Done);
    assert_eq!(tree.deliver("m").unwrap().0, 4);
    for turn in [2, 4] {
        let again = carried(turn);
        assert_eq!(again.0, Some(1), "{turn}");
        assert_eq!(
            (again.1, again.2, again.3),
            (first.1.clone(), first.2.clone(), first.3.clone())
        );
        assert_eq!(again.4, None, "a report is no start of the assignment");
    }
    assert_eq!(carried(3), (None, None, None, None, None));
    assert_eq!(tree.child(&tasks[0].id).turn, 4);
    tree.close();
}

#[test]
fn a_restricted_child_checks_its_folder_again_for_a_result_turn() {
    let mut tree = Tree::new("nested-restricted");
    tree.limited = true;
    tree.give("top", &["m"]);
    let source = Observation::take(std::path::Path::new("/"), None, 12);
    tree.store.record_delegate_source("m", 1, &source, &[]).unwrap();
    tree.give("m", &["one"]);
    answer(&tree, "m", "Waiting.");
    tree.end("one", &TurnState::Done);
    assert_eq!(tree.deliver("m").unwrap().0, 2);
    let saved = |tree: &Tree| {
        let query = "SELECT started_from IS NOT NULL FROM turns WHERE thread_id='m' AND turn_number=2";
        tree.store
            .conn
            .query_row(query, [], |row| row.get::<_, bool>(0))
            .unwrap()
    };
    assert!(!saved(&tree));
    tree.store.record_delegate_source("m", 2, &source, &[]).unwrap();
    assert!(saved(&tree));
    tree.close();
}

#[test]
fn work_the_person_asked_for_returns_to_the_child_without_its_assignment() {
    let (tree, task, _) = waiting_child("nested-follow-up");
    tree.follow_up("m");
    let asked = tree.give("m", &["asked"]).remove(0);
    answer(&tree, "m", "Asked.");
    tree.end("asked", &TurnState::Done);
    assert_eq!(tree.deliver("m"), Some((3, vec![asked])));
    assert_eq!(tree.child(&task).turn, 1);
    answer(&tree, "m", "To the person.");
    assert_eq!(tree.state(&task), "working");
    tree.close();
}

#[test]
fn only_the_assigned_turn_takes_a_result_for_the_assignment() {
    for harness in [false, true] {
        let (tree, task, given) = waiting_child("nested-reading");
        for child in ["one", "two"] {
            tree.end(child, &TurnState::Done);
        }
        let turn = if harness {
            tree.store.begin_harness_turn("m", "", 22).unwrap()
        } else {
            tree.follow_up("m")
        };
        for result in &given {
            assert!(tree.store.result_read("m", result, turn, true, 30).unwrap().is_none());
        }
        answer(&tree, "m", "I saw both.");
        assert_eq!(tree.state(&task), "working");
        assert_eq!(tree.deliver("m"), Some((3, given.to_vec())));
        answer(&tree, "m", "Both are done.");
        assert_eq!((tree.state(&task).as_str(), tree.child(&task).turn), ("done", 3));
        tree.close();
    }
    let tree = Tree::new("nested-read-itself");
    let task = tree.give("top", &["m"]).remove(0);
    let given = tree.give("m", &["one"]).remove(0);
    tree.end("one", &TurnState::Done);
    assert!(tree.store.result_read("m", &given, 1, true, 30).unwrap().is_some());
    answer(&tree, "m", "One is done.");
    assert_eq!((tree.state(&task).as_str(), tree.child(&task).turn), ("done", 1));
    tree.close();
}

#[test]
fn a_child_whose_last_awaited_work_was_stopped_has_not_done_its_task() {
    for (second, working) in [(false, false), (true, false), (false, true)] {
        let tree = Tree::new("nested-stopped");
        let task = tree.give("top", &["m"]).remove(0);
        let first = tree.give("m", &["one"]).remove(0);
        if second {
            tree.give("m", &["two"]);
        }
        if !working {
            answer(&tree, "m", "Waiting.");
        }
        let stop = tree
            .store
            .group_to_stop("m", &tree.group_of(&first), true)
            .unwrap()
            .unwrap();
        tree.store.stop_group(&stop, 24).unwrap();
        tree.settle();
        if second {
            assert_eq!(tree.state(&task), "working");
            tree.end("two", &TurnState::Done);
            assert_eq!(tree.deliver("m").unwrap().0, 2);
        }
        if second || working {
            answer(&tree, "m", "Done without it.");
            assert_eq!(tree.state(&task), "done");
        } else {
            assert_eq!(tree.state(&task), "stopped");
        }
        tree.close();
    }
}

#[test]
fn a_named_stop_of_the_turn_that_gave_the_work_ends_the_task_that_waited() {
    let (tree, task, _) = waiting_child("nested-named-stop");
    tree.follow_up("m");
    tree.store.stop_tasks(Some("m"), Some(2), Some(2)).unwrap();
    tree.settle();
    assert_eq!(tree.state(&task), "stopped");
    tree.close();

    let tree = Tree::new("nested-earlier-stop");
    let task = tree.give("top", &["m"]).remove(0);
    tree.give("m", &["one"]);
    tree.give("m", &["two"]);
    answer(&tree, "m", "Waiting.");
    tree.end("one", &TurnState::Done);
    assert_eq!(tree.deliver("m").unwrap().0, 2);
    tree.store.stop_tasks(Some("m"), Some(1), Some(1)).unwrap();
    tree.settle();
    assert_eq!(tree.state(&task), "working", "its next turn can still answer");
    answer(&tree, "m", "One is done.");
    assert_eq!(tree.state(&task), "done");
    tree.close();
}

#[test]
fn a_child_that_broke_off_its_task_starts_no_turn_when_its_delegates_end() {
    let endings = [(TurnState::Interrupted, "interrupted"), (TurnState::Stopped, "stopped")];
    let reports = [TaskReport::Each, TaskReport::Group];
    for (report, (ending, outcome)) in reports
        .iter()
        .flat_map(|report| endings.iter().map(move |e| (report, e)))
    {
        let tree = Tree::new("nested-crashed");
        let task = tree.give("top", &["m"]).remove(0);
        let given = tree.try_give("m", &["one", "two"], report).unwrap();
        tree.end("one", &TurnState::Done);
        tree.end_turn("m", ending);
        let ended = tree.store.finish_task("m", 1, 21).unwrap().finished().unwrap();
        assert_eq!(ended.held, [tree.group_of(&given[0])]);
        assert_eq!(tree.state(&task), *outcome);
        assert_eq!(tree.delivery(&given[0]), "held");
        assert!(
            tree.offered("m", &given[0], &RecoveryAction::ReturnResults {})
                .is_none()
        );
        tree.end("two", &TurnState::Done);
        assert!(tree.deliver("m").is_none(), "{report:?} {outcome}");
        assert!(close_group(&tree, "m", &given[0]).is_ok());
        assert_eq!(tree.deliver("m"), Some((2, given)));
        answer(&tree, "m", "To the person.");
        assert_eq!((tree.state(&task).as_str(), tree.child(&task).turn), (*outcome, 1));
        tree.close();
    }
}

#[test]
fn a_program_that_fails_after_the_assigned_turn_interrupts_the_task_that_waits() {
    let (tree, task, given) = waiting_child("nested-later-crash");
    tree.store.begin_harness_turn("m", "", 22).unwrap();
    assert!(!tree.summary(&task).delegates.unwrap().awaited);
    tree.end("m", &TurnState::Interrupted);
    assert_eq!(tree.state(&task), "interrupted");
    assert_eq!(tree.delivery(&given[0]), "held");
    tree.close();
}

#[test]
fn a_restart_keeps_a_waiting_child_open_and_each_level_waits_for_the_person() {
    for report in [TaskReport::Each, TaskReport::Group] {
        let mut tree = Tree::new("nested-restart");
        let task = tree.try_give("top", &["m"], &report).unwrap().remove(0);
        let given = tree.try_give("m", &["one", "two"], &report).unwrap();
        answer(&tree, "m", "Waiting.");
        tree.end("top", &TurnState::Done);
        tree.end("one", &TurnState::Done);
        tree.reopen();
        assert_eq!(tree.state(&task), "working");
        assert_eq!([tree.state(&given[0]), tree.state(&given[1])], ["done", "interrupted"]);
        let row = tree.summary(&task);
        assert!(row.waiting && row.delegates.unwrap().awaited);
        tree.settle();
        assert!(tree.deliver("m").is_none() && tree.deliver("top").is_none());
        assert!(close_group(&tree, "top", &task).is_err(), "a task below is open");
        close_group(&tree, "m", &given[0]).unwrap();
        assert!(!tree.summary(&task).waiting);
        assert_eq!(tree.deliver("m"), Some((2, given)));
        answer(&tree, "m", "One is done.");
        assert_eq!(tree.state(&task), "done");
        assert_eq!(tree.delivery(&task), "held", "{report:?}");
        assert!(tree.deliver("top").is_none(), "{report:?}");
        close_group(&tree, "top", &task).unwrap();
        assert_eq!(tree.deliver("top"), Some((2, vec![task.clone()])));
        tree.close();
    }
}

#[test]
fn a_restart_ends_a_child_whose_own_work_was_not_over() {
    let mut tree = Tree::new("nested-restart-working");
    let tasks = tree.give("top", &["working", "helper", "failed"]);
    for child in ["working", "helper", "failed"] {
        tree.give(child, &[&format!("below-{child}")]);
    }
    tree.end_turn("helper", &TurnState::Done);
    tree.end_turn("failed", &TurnState::Failed);
    tree.store
        .conn
        .execute_batch(
            "INSERT INTO subagents (id,harness_instance,thread_id,turn_number,harness_session_id,title,state,created_at,seq)
             VALUES ('native','opencode','helper',1,'session','Check','working',12,1);",
        )
        .unwrap();
    tree.reopen();
    let states: Vec<_> = tasks.iter().map(|task| tree.state(task)).collect();
    assert_eq!(states, ["interrupted", "interrupted", "working"]);
    tree.close();
}

#[test]
fn a_group_released_by_reading_waits_for_every_member_and_reports_no_refusal() {
    let tree = Tree::new("nested-released");
    let task = tree.give("top", &["m"]).remove(0);
    let given = tree
        .try_give("m", &["one", "two", "three"], &TaskReport::Group)
        .unwrap();
    for (child, state) in [("one", TurnState::Done), ("two", TurnState::Interrupted)] {
        tree.end(child, &state);
    }
    let arrivals = || [0, 1, 2].map(|n| tree.arrival(&given[n]));
    assert_eq!(arrivals(), ["on-hold"; 3]);
    assert_eq!(tree.store.results_to_read("m").unwrap(), given[1..2]);
    let read = tree.store.result_read("m", &given[1], 1, true, 30).unwrap().unwrap();
    assert_eq!(read.report, None);
    assert_eq!(arrivals(), ["later", "on-hold", "later"]);
    answer(&tree, "m", "Waiting.");
    assert!(tree.deliver("m").is_none());
    tree.end("three", &TurnState::Failed);
    assert_eq!(tree.deliver("m"), Some((2, vec![given[0].clone(), given[2].clone()])));
    answer(&tree, "m", "All but one.");
    assert_eq!(tree.state(&task), "done");
    close_group(&tree, "m", &given[1]).unwrap();
    assert_eq!(tree.deliver("m"), Some((3, vec![given[1].clone()])));
    tree.close();

    let tree = Tree::new("nested-released-refusal");
    let task = tree.give("top", &["m"]).remove(0);
    let given = tree.try_give("m", &["one", "two"], &TaskReport::Group).unwrap();
    tree.end("one", &TurnState::Interrupted);
    tree.end_turn("two", &TurnState::Failed);
    tree.store
        .conn
        .execute(
            "UPDATE tasks SET state='refused',ended_at=21,child_thread=NULL,child_turn=NULL WHERE id=?1",
            [&given[1]],
        )
        .unwrap();
    let read = tree.store.result_read("m", &given[0], 1, true, 30).unwrap().unwrap();
    assert_eq!((read.report, tree.arrival(&given[1]).as_str()), (None, "never"));
    answer(&tree, "m", "Neither ran.");
    assert_eq!(tree.state(&task), "done");
    assert!(tree.deliver("m").is_none());
    tree.close();
}

#[test]
fn a_group_the_person_gave_its_reader_still_waits_for_their_decision() {
    let tree = Tree::new("nested-released-top");
    let given = tree.try_give("top", &["one", "two"], &TaskReport::Group).unwrap();
    tree.end("one", &TurnState::Done);
    tree.end("two", &TurnState::Interrupted);
    let read = tree.store.result_read("top", &given[1], 1, true, 30).unwrap().unwrap();
    tree.end("top", &TurnState::Done);
    assert_eq!((read.report, tree.deliver("top")), (None, None));
    assert_eq!(tree.arrival(&given[0]), "on-hold");
    tree.close();
}

#[test]
fn after_a_restart_every_result_that_holds_an_answer_is_named_until_resumed_work_brings_it() {
    let mut tree = Tree::new("nested-released-restart");
    tree.limited = true;
    let task = tree.give("top", &["m"]).remove(0);
    let other = tree.give("m", &["other"]).remove(0);
    tree.limits.set(BranchLimits { levels: 3, active: 8 });
    tree.end("other", &TurnState::Done);
    let given = tree
        .try_give("m", &["one", "two", "three"], &TaskReport::Group)
        .unwrap();
    answer(&tree, "m", "Waiting.");
    tree.keep_sessions();
    tree.end("one", &TurnState::Done);
    tree.reopen();
    close_group(&tree, "m", &other).unwrap();
    assert_eq!(tree.deliver("m"), Some((2, vec![other])));
    assert_eq!(tree.store.results_to_read("m").unwrap(), given);
    let resumed = RecoveryAction::for_task(&tree.summary(&given[1])).unwrap();
    recover(&tree, "m", &given[1], &resumed).unwrap();
    assert_eq!(
        tree.store.results_to_read("m").unwrap(),
        [given[0].clone(), given[2].clone()]
    );
    tree.store.result_read("m", &given[2], 2, true, 30).unwrap();
    answer(&tree, "m", "Waiting for the resumed one.");
    assert!(tree.deliver("m").is_none());
    tree.end("two", &TurnState::Done);
    assert_eq!(tree.deliver("m"), Some((3, given[..2].to_vec())));
    answer(&tree, "m", "All.");
    assert_eq!(tree.state(&task), "done");
    tree.close();
}

#[test]
fn an_interrupted_result_turn_is_not_sent_again_as_the_brief() {
    let mut tree = Tree::new("nested-result-interrupted");
    tree.limited = true;
    let task = tree.give("top", &["m"]).remove(0);
    tree.give("m", &["one"]);
    answer(&tree, "m", "Waiting.");
    tree.end("one", &TurnState::Done);
    assert_eq!(tree.deliver("m").unwrap().0, 2);
    tree.end("m", &TurnState::Interrupted);
    let row = tree.summary(&task);
    assert_eq!(row.state.as_str(), "interrupted");
    assert_eq!(RecoveryAction::for_task(&row), None);
    assert_eq!(row.recovery.unwrap().state, RecoveryState::Held);
    assert!(tree.offered("top", &task, &RecoveryAction::ReturnResults {}).is_some());
    tree.close();
}

#[test]
fn an_answer_that_follows_a_resumed_assignment_goes_on_by_itself() {
    let mut tree = Tree::new("nested-resumed");
    tree.limited = true;
    let tasks = tree.give("top", &["m", "beside"]);
    tree.end("top", &TurnState::Done);
    tree.end("beside", &TurnState::Done);
    tree.store
        .conn
        .execute(
            "UPDATE threads SET session_instance=harness_instance,harness_session_id=id",
            [],
        )
        .unwrap();
    tree.reopen();
    recover(
        &tree,
        "top",
        &tasks[0],
        &RecoveryAction::Resume { task: tasks[0].clone() },
    )
    .unwrap();
    tree.store
        .conn
        .execute("UPDATE task_groups SET delivery='held',on_hold=1", [])
        .unwrap();
    let started = tree.summary(&tasks[0]).started;
    tree.give("m", &["one"]);
    answer(&tree, "m", "Waiting.");
    tree.end("one", &TurnState::Done);
    let (turn, _) = tree.deliver("m").unwrap();
    assert_eq!(tree.summary(&tasks[0]).started, started);
    answer(&tree, "m", "One is done.");
    assert_eq!((tree.child(&tasks[0]).turn, turn), (3, 3));
    assert_eq!(tree.deliver("top"), Some((2, tasks)));
    tree.close();
}

fn an_interrupted_delegate_two_levels_down(name: &str) -> (Tree, String) {
    let mut tree = Tree::new(name);
    tree.limited = true;
    tree.give("top", &["a"]);
    let task = tree.give("a", &["c"]).remove(0);
    tree.keep_sessions();
    tree.end("c", &TurnState::Interrupted);
    (tree, task)
}

fn again(tree: &Tree, task: &str) -> Result<(), String> {
    let action = RecoveryAction::for_task(&tree.summary(task)).unwrap();
    recover(tree, "a", task, &action)
}

#[test]
fn an_assignment_goes_on_only_with_a_place_in_the_whole_branch() {
    let (tree, task) = an_interrupted_delegate_two_levels_down("nested-resume-full");
    tree.limits.set(BranchLimits { levels: 3, active: 3 });
    tree.give("top", &["b", "d"]);
    assert!(again(&tree, &task).is_err());
    assert_eq!((tree.state(&task).as_str(), tree.child(&task).turn), ("interrupted", 1));
    tree.end("b", &TurnState::Done);
    again(&tree, &task).unwrap();
    assert_eq!((tree.state(&task).as_str(), tree.child(&task).turn), ("working", 2));
    assert_eq!(tree.store.active_in_branch("top").unwrap().len(), 3);
    tree.close();
}

#[test]
fn an_assignment_goes_on_below_the_last_level_after_the_setting_was_lowered() {
    let (tree, task) = an_interrupted_delegate_two_levels_down("nested-resume-level");
    tree.limits.set(BranchLimits { levels: 1, active: 8 });
    assert!(tree.try_give("a", &["d"], &TaskReport::Each).is_err());
    again(&tree, &task).unwrap();
    assert_eq!(tree.state(&task), "working");
    tree.close();
}

#[test]
fn a_child_made_independent_while_it_waits_still_returns_once() {
    let (tree, task, given) = waiting_child("nested-independent");
    assert!(!tree.store.promote("m", &task).unwrap().is_empty());
    for child in ["one", "two"] {
        tree.end(child, &TurnState::Done);
    }
    assert_eq!(tree.deliver("m"), Some((2, given.to_vec())));
    answer(&tree, "m", "Both are done.");
    tree.end("top", &TurnState::Done);
    assert_eq!(tree.deliver("top"), Some((2, vec![task.clone()])));
    assert!(tree.deliver("top").is_none());
    assert_eq!(tree.child(&task).turn, 2);
    tree.close();
}

#[test]
fn a_wait_for_the_person_in_an_independent_thread_shows_there_and_on_no_task_above_it() {
    for chosen in 0..3 {
        let tree = Tree::new("nested-independent-waits");
        tree.limits.set(BranchLimits { levels: 4, active: 8 });
        let chain = ["top", "a", "b", "c", "d"];
        let tasks: Vec<_> = chain
            .windows(2)
            .map(|pair| tree.give(pair[0], &[pair[1]]).remove(0))
            .collect();
        for waits in &chain[1..4] {
            answer(&tree, waits, "Waiting.");
        }
        assert!(
            !tree
                .store
                .promote(chain[chosen + 1], &tasks[chosen])
                .unwrap()
                .is_empty()
        );
        tree.end("d", &TurnState::Interrupted);
        assert_eq!(tree.store.answers_on_hold().unwrap(), ["c".to_owned()].into());
        let shown: Vec<_> = tasks[..3].iter().map(|task| tree.summary(task).waiting).collect();
        assert_eq!(shown, [0, 1, 2].map(|level| level >= chosen), "{chosen}");
        check_every_wait_is_shown(&tree);
        tree.close();
    }
}

#[test]
fn a_question_or_a_hold_at_any_level_shows_on_every_task_above_it() {
    let tree = Tree::new("nested-question");
    let top = tree.give("top", &["m"]).remove(0);
    let middle = tree.give("m", &["n"]).remove(0);
    let last = tree.give("n", &["o"]).remove(0);
    let beside = tree.give("top", &["beside"]).remove(0);
    let waiting = || [&top, &middle, &last, &beside].map(|task| tree.summary(task).waiting);
    assert_eq!(waiting(), [false; 4]);
    let working = [&top, &middle, &last].map(|task| tree.summary(task).delegates.map_or(0, |below| below.working));
    assert_eq!(working, [2, 1, 0]);
    tree.store
        .conn
        .execute_batch(
            "INSERT INTO requests (id,thread_id,turn_number,kind,title,answers,state,seq)
             VALUES ('ask','o',1,'command','Check','[]','waiting',1);",
        )
        .unwrap();
    assert_eq!(waiting(), [true, true, true, false]);
    tree.store
        .conn
        .execute("UPDATE requests SET state='answered'", [])
        .unwrap();
    assert_eq!(waiting(), [false; 4]);
    tree.end("o", &TurnState::Interrupted);
    assert_eq!(
        waiting(),
        [true, true, false, false],
        "the group of the last level is on hold"
    );
    assert!(!tree.store.promote("n", &middle).unwrap().is_empty());
    assert!(!waiting()[0], "an independent thread's work is its own");
    tree.close();
}

#[test]
fn a_member_that_goes_on_after_its_delegates_keeps_its_seat_in_the_discussion() {
    let tree = Tree::new("nested-discussion");
    let mut request = tree.request("top", 1, &TaskReport::Each);
    request.messages = true;
    let plan = super::limits::ordinary("m", "full-access");
    let (_, tasks) = tree
        .store
        .begin_group(&request, &folder(), &[plan], admission(false, 12))
        .unwrap();
    tree.give("m", &["one"]);
    answer(&tree, "m", "Waiting.");
    tree.end("one", &TurnState::Done);
    assert_eq!(tree.deliver("m").unwrap().0, 2);
    let member = tree.child(&tasks[0].id);
    assert_eq!(member.turn, 2);
    let seat = tree.store.discussion_seat(&member).unwrap().unwrap();
    assert_eq!(seat.parent, "top");
    let scope = crate::store::DiscussionScope {
        sender: member.clone(),
        parent: "top".into(),
        group: seat.group,
    };
    let page = tree.store.discussion(&scope, &folder()).unwrap().unwrap();
    assert_eq!(page.members, [member]);
    tree.close();
}

#[test]
fn a_task_keeps_the_files_of_every_turn_that_worked_on_it() {
    let tree = Tree::new("nested-files");
    let task = tree.give("top", &["m", "beside"]).remove(0);
    let edits = |thread: &str, turn: u64, path: &str| {
        tree.store.files_edited(thread, turn, &[path.into()], 13).unwrap();
        tree.store.note_overlaps(thread, turn).unwrap()
    };
    edits("m", 1, "/tmp/first.rs");
    tree.give("m", &["one"]);
    answer(&tree, "m", "Waiting.");
    tree.follow_up("m");
    edits("m", 2, "/tmp/asked.rs");
    answer(&tree, "m", "To the person.");
    tree.end("one", &TurnState::Done);
    assert_eq!(tree.deliver("m").unwrap().0, 3);
    edits("m", 3, "/tmp/last.rs");
    let changed = |tree: &Tree| tree.summary(&task).changes.unwrap().reported;
    assert_eq!(changed(&tree), ["first.rs", "last.rs"]);
    for turn in [1, 3] {
        let files = serde_json::json!(tree.store.task_files("m", turn).unwrap());
        assert_eq!(files["reported"], serde_json::json!(["first.rs", "last.rs"]), "{turn}");
    }
    assert_eq!(
        edits("beside", 1, "/tmp/first.rs"),
        [("beside".to_owned(), 1), ("m".to_owned(), 3)]
    );
    let row = tree.summary(&task);
    assert_eq!(row.overlaps[0].files, ["first.rs"]);
    assert_eq!(row.changes.unwrap().reported, ["last.rs"]);
    tree.close();

    let (tree, task, _) = waiting_child("nested-recheck");
    tree.store.files_edited("m", 1, &["/tmp/first.rs".into()], 13).unwrap();
    tree.end("one", &TurnState::Done);
    assert_eq!(tree.deliver("m").unwrap().0, 2);
    assert!(tree.store.edited_its_folder_since("m", tree.child(&task).turn).unwrap());
    tree.close();
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    End,
    Crash,
    Halt,
    Ends(usize),
    Breaks(usize),
    Closes(usize),
    Start,
    Read(usize),
    FollowUp,
    Harness,
    Deliver,
    Stop(usize),
}

struct Order {
    tree: Tree,
    task: String,
    given: Vec<String>,
    reported: Vec<String>,
    closed: BTreeSet<String>,
    ended: Option<(String, u64)>,
    expected: Option<&'static str>,
    returned: usize,
}

const NAMES: [&str; 2] = ["one", "two"];

impl Order {
    fn begin(tree: Tree, together: Together, report: &TaskReport) -> Self {
        tree.store.conn.execute("DELETE FROM task_groups", []).unwrap();
        tree.store.conn.execute("DELETE FROM threads", []).unwrap();
        begin_thread(&tree.store, "top", "Top");
        let task = tree.give("top", &["m"]).remove(0);
        tree.end_turn("top", &TurnState::Done);
        let given = match together {
            Together::InOrder => tree.try_give_in_order("m", &NAMES, &[&[], &[1]], report).unwrap(),
            Together::AtOnce => tree.try_give("m", &NAMES, report).unwrap(),
            Together::Apart => NAMES
                .iter()
                .flat_map(|name| tree.try_give("m", &[name], report).unwrap())
                .collect(),
        };
        tree.keep_sessions();
        Self {
            tree,
            task,
            given,
            reported: Vec::new(),
            closed: BTreeSet::new(),
            ended: None,
            expected: None,
            returned: 0,
        }
    }

    fn may(&self, step: Step) -> bool {
        let tree = &self.tree;
        let works = tree.works("m");
        let working = |n: usize| tree.state(&self.given[n]) == "working";
        let ended = |n: usize| !working(n) && tree.state(&self.given[n]) != "starting";
        match step {
            Step::End | Step::Crash => works,
            Step::Halt => works && self.ended.is_none() && self.answers_task(),
            Step::Ends(1) | Step::Breaks(1) => working(1) && ended(0),
            Step::Ends(n) | Step::Breaks(n) => working(n),
            Step::Start => !tree.store.due_tasks().unwrap().is_empty(),
            Step::Closes(n) => {
                !works
                    && tree
                        .offered("m", &self.given[n], &RecoveryAction::ReturnResults {})
                        .is_some()
            }
            Step::Read(n) => works && ended(n),
            Step::FollowUp | Step::Harness => !works,
            Step::Deliver => !works,
            Step::Stop(n) => matches!(tree.delivery(&self.given[n]).as_str(), "collecting" | "ready" | "held"),
        }
    }

    fn take(&mut self, step: Step) {
        let tree = &self.tree;
        match step {
            Step::End => tree.end_turn("m", &TurnState::Done),
            Step::Crash => {
                if self.ended.is_none() && self.expected.is_none() && self.answers_task() {
                    self.expected = Some("interrupted");
                }
                tree.end_turn("m", &TurnState::Interrupted);
            }
            Step::Halt => {
                let assigned = tree.last_turn("m") == tree.child(&self.task).turn;
                if self.ended.is_none() && self.expected.is_none() && assigned {
                    self.expected = Some("stopped");
                }
                tree.end_turn("m", &TurnState::Stopped);
            }
            Step::Ends(n) => tree.end_turn(NAMES[n], &TurnState::Done),
            Step::Breaks(n) => tree.end_turn(NAMES[n], &TurnState::Interrupted),
            Step::Closes(n) => {
                close_group(tree, "m", &self.given[n]).unwrap();
                self.closed.insert(tree.group_of(&self.given[n]));
            }
            Step::Start => assert_eq!(tree.start(), self.given[1..]),
            Step::Read(n) => {
                let answers = tree.last_turn("m") == tree.child(&self.task).turn;
                let ends = answers
                    && self.ended.is_none()
                    && tree.state(&self.given[n]) == "interrupted"
                    && tree.state(&self.given[1]) == "starting";
                tree.store
                    .result_read("m", &self.given[n], tree.last_turn("m"), true, 30)
                    .unwrap();
                if ends {
                    let row = tree.summary(&self.given[1]);
                    assert!(row.never_started() && row.error.unwrap().ends_with("which was interrupted."));
                }
            }
            Step::FollowUp => {
                tree.follow_up("m");
            }
            Step::Harness => {
                tree.store.begin_harness_turn("m", "", 22).unwrap();
            }
            Step::Deliver => {
                if let Some((_, tasks)) = tree.deliver("m") {
                    let late = self.ended.is_some() && !self.closed.contains(&tree.group_of(&tasks[0]));
                    assert!(!late, "{tasks:?} came after the task ended");
                    self.reported.extend(tasks);
                }
            }
            Step::Stop(n) => {
                let group = tree.group_of(&self.given[n]);
                let others = self
                    .given
                    .iter()
                    .any(|other| tree.group_of(other) != group && self.due(other));
                let assigned = tree.child(&self.task).turn;
                let answering = tree.works("m") && tree.last_turn("m") == assigned;
                if self.ended.is_none() && self.expected.is_none() && !others && !answering {
                    self.expected = Some("stopped");
                }
                let stop = tree.store.group_to_stop("m", &group, true).unwrap().unwrap();
                tree.store.stop_group(&stop, 24).unwrap();
            }
        }
        self.settle();
    }

    fn due(&self, given: &str) -> bool {
        let read = "SELECT CAST(read_turn IS NOT NULL OR return_turn IS NOT NULL AS TEXT) FROM tasks WHERE id=?1";
        match self.tree.delivery(given).as_str() {
            "collecting" | "ready" => true,
            "held" => self.tree.text(read, given) == "0",
            _ => false,
        }
    }

    fn answers_task(&self) -> bool {
        self.tree
            .store
            .conn
            .query_row(
                "SELECT (SELECT max(turn_number) FROM turns WHERE thread_id='m' AND origin IS NOT 'harness')=child_turn
                 FROM tasks WHERE id=?1",
                [&self.task],
                |row| row.get(0),
            )
            .unwrap()
    }

    fn settle(&mut self) {
        let harness_goes_on = self.tree.works("m") && self.answers_task();
        if harness_goes_on {
            for (thread, turn) in self.tree.store.tasks_to_finish().unwrap() {
                if thread != "m" {
                    self.tree.store.finish_task(&thread, turn, 21).unwrap();
                }
            }
            self.tree.store.end_held_out(21).unwrap();
        } else {
            self.tree.settle();
        }
        let state = self.tree.state(&self.task);
        let turn = self.tree.child(&self.task).turn;
        if let Some(ended) = &self.ended {
            assert_eq!(&(state, turn), ended);
        } else if state != "working" {
            self.check_ending(&state);
            self.ended = Some((state, turn));
        } else if !self.tree.works("m") {
            let unread = self.unread_interruptions();
            assert_eq!(self.tree.summary(&self.task).waiting, !unread.is_empty());
            assert_eq!(
                self.tree.store.answers_on_hold().unwrap().contains("m"),
                !unread.is_empty()
            );
            assert_eq!(self.tree.store.results_to_read("m").unwrap(), unread);
        }
    }

    fn unread_interruptions(&self) -> Vec<String> {
        let unread = |given: &&String| {
            self.tree.state(given) == "interrupted" && self.tree.delivery(given) == "held" && self.due(given)
        };
        self.given.iter().filter(unread).cloned().collect()
    }

    fn check_ending(&self, state: &str) {
        if let Some(expected) = self.expected {
            assert_eq!(state, expected);
        }
        if state != "done" {
            assert!(self.expected.is_some(), "{state}");
            return;
        }
        let tree = &self.tree;
        let last = tree.child(&self.task).turn as i64;
        for given in &self.given {
            let (arrived, stopped): (Option<i64>, bool) = tree
                .store
                .conn
                .query_row(
                    "SELECT COALESCE(t.return_turn,t.read_turn),g.stopped FROM tasks t
                     JOIN task_groups g ON g.id=t.group_id WHERE t.id=?1",
                    [given],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .unwrap();
            if stopped {
                continue;
            }
            let arrived = arrived.unwrap_or_else(|| panic!("{given} never came back"));
            let carried: bool = tree
                .store
                .conn
                .query_row(
                    "SELECT COALESCE(continues,turn_number)=1 FROM turns WHERE thread_id='m' AND turn_number=?1",
                    [arrived],
                    |row| row.get(0),
                )
                .unwrap();
            assert!(
                carried && arrived <= last,
                "{given} came to turn {arrived}, the answer is {last}"
            );
        }
    }

    fn shape(&self) -> String {
        let saved = |query: &str| -> String { self.tree.store.conn.query_row(query, [], |row| row.get(0)).unwrap() };
        let turns = saved(
            "SELECT group_concat(concat_ws(':',thread_id,state,origin,continues)) FROM
                 (SELECT * FROM turns ORDER BY thread_id,turn_number)",
        );
        let tasks = saved(
            "SELECT group_concat(concat_ws(':',t.child_thread,t.child_turn,t.state,t.stop_scope,t.return_turn IS NULL,
                 t.return_turn,t.read_turn IS NULL,t.read_turn,g.delivery,g.stopped,g.on_hold)) FROM
                 (SELECT rowid,* FROM tasks ORDER BY rowid) t JOIN task_groups g ON g.id=t.group_id",
        );
        format!(
            "{turns} {tasks} {:?} {:?} {}",
            self.ended,
            self.expected,
            self.reported.len()
        )
    }

    fn finish(&mut self) {
        for _ in 0..12 {
            for step in [Step::Ends(0), Step::Start, Step::Ends(1)] {
                if self.may(step) {
                    self.take(step);
                }
            }
            if self.may(Step::End) {
                self.take(Step::End);
            }
            self.take(Step::Deliver);
            if let Some((_, tasks)) = self.tree.deliver("top") {
                assert_eq!(tasks, std::slice::from_ref(&self.task));
                self.returned += 1;
                self.tree.end_turn("top", &TurnState::Done);
            }
            if self.tree.works("m") {
                continue;
            }
            match (0..2).find(|n| self.may(Step::Closes(*n))) {
                Some(n) => {
                    assert!(
                        self.ended.is_some() || !self.unread_interruptions().is_empty(),
                        "the answer waits for the person with nothing left to read"
                    );
                    self.take(Step::Closes(n));
                }
                None => break,
            }
        }
        let ended = self.ended.as_ref().map(|(state, _)| state.as_str());
        assert!(ended.is_some(), "the task never ended");
        assert_eq!(self.returned, usize::from(ended != Some("interrupted")));
        let once: BTreeSet<_> = self.reported.iter().collect();
        assert_eq!(once.len(), self.reported.len(), "{:?}", self.reported);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Together {
    AtOnce,
    Apart,
    InOrder,
}

fn every_order(together: Together, report: &TaskReport, limited: bool) {
    const STEPS: [Step; 17] = [
        Step::Start,
        Step::End,
        Step::Crash,
        Step::Halt,
        Step::Ends(0),
        Step::Ends(1),
        Step::Breaks(0),
        Step::Breaks(1),
        Step::Closes(0),
        Step::Closes(1),
        Step::Read(0),
        Step::Read(1),
        Step::FollowUp,
        Step::Harness,
        Step::Deliver,
        Step::Stop(0),
        Step::Stop(1),
    ];
    let mut tree = Tree::new("nested-orders");
    tree.limited = limited;
    let mut tree = Some(tree);
    let mut pending = VecDeque::from([Vec::new()]);
    let mut shapes = BTreeSet::new();
    while let Some(order) = pending.pop_front() {
        let mut run = Order::begin(tree.take().unwrap(), together, report);
        let checked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            for step in &order {
                run.take(*step);
            }
            if !shapes.insert(run.shape()) {
                return;
            }
            let broken = |step: &Step| matches!(step, Step::Breaks(_) | Step::Closes(_));
            let aside = |step: &Step| matches!(step, Step::Crash | Step::Halt | Step::Harness);
            if order.len() < 5 {
                for step in STEPS.into_iter().filter(|step| run.may(*step)) {
                    let far = order.len() == 4 || order.iter().chain([&step]).any(aside);
                    if far && order.iter().chain([&step]).any(broken) {
                        continue;
                    }
                    let mut next: Vec<Step> = order.clone();
                    next.push(step);
                    pending.push_back(next);
                }
            }
            run.finish();
        }));
        assert!(checked.is_ok(), "{order:?}");
        tree = Some(run.tree);
    }
    assert!(shapes.len() > 200, "{}", shapes.len());
    tree.unwrap().close();
}

#[test]
fn every_order_brings_each_result_once_when_each_is_reported() {
    every_order(Together::AtOnce, &TaskReport::Each, false);
}

#[test]
fn every_order_brings_each_result_once_when_a_group_is_reported() {
    every_order(Together::AtOnce, &TaskReport::Group, false);
}

#[test]
fn every_order_brings_each_result_once_from_two_groups() {
    every_order(Together::Apart, &TaskReport::Each, false);
}

#[test]
fn every_order_brings_each_result_once_when_one_task_comes_after_another() {
    std::thread::scope(|scope| {
        for report in [TaskReport::Each, TaskReport::Group] {
            scope.spawn(move || every_order(Together::InOrder, &report, true));
        }
    });
}

fn in_order(tree: &Tree, giver: &str, names: &[&str], orders: &[&[u32]], report: &TaskReport) -> Vec<String> {
    let given = tree.try_give_in_order(giver, names, orders, report).unwrap();
    tree.keep_sessions();
    given
}

#[test]
fn reading_an_interrupted_result_ends_all_that_waits_for_it_and_the_rest_comes_back() {
    for report in [TaskReport::Each, TaskReport::Group] {
        let mut tree = Tree::new("nested-order-read");
        tree.limited = true;
        let task = tree.give("top", &["m"]).remove(0);
        let given = in_order(&tree, "m", &["one", "two", "three"], &[&[], &[1], &[2]], &report);
        tree.end("one", &TurnState::Interrupted);
        assert!(
            tree.store.end_held_out(22).unwrap().is_empty(),
            "the person can resume it"
        );
        assert!(tree.store.reading_ends_tasks("m").unwrap());
        let elsewhere = tree.store.result_read("top", &given[0], 1, true, 23).unwrap();
        assert!(elsewhere.is_none());
        let read = tree.store.result_read("m", &given[0], 1, true, 23).unwrap().unwrap();
        let ended: Vec<_> = read.ended.iter().map(|one| one.assignment.1.id.clone()).collect();
        assert_eq!(ended, given[1..]);
        assert_eq!(
            [1, 2].map(|n| tree.summary(&given[n]).error.unwrap()),
            [
                "This task waited for “one”, which was interrupted.",
                "This task waited for “two”, which didn’t start."
            ]
        );
        assert!(
            read.report.is_some() || report == TaskReport::Each && read.ended.iter().any(|one| one.ready.is_some())
        );
        assert!(!tree.store.reading_ends_tasks("m").unwrap());
        answer(&tree, "m", "One broke off.");
        assert_eq!(tree.state(&task), "working");
        assert_eq!(tree.deliver("m"), Some((2, given[1..].to_vec())));
        answer(&tree, "m", "Nothing ran after it.");
        assert_eq!(tree.state(&task), "done");
        let action = RecoveryAction::for_task(&tree.summary(&given[0])).unwrap();
        recover(&tree, "m", &given[0], &action).unwrap();
        tree.end("one", &TurnState::Done);
        assert_eq!(tree.deliver("m"), Some((3, vec![given[0].clone()])));
        assert_eq!([1, 2].map(|n| tree.state(&given[n])), ["failed", "failed"]);
        assert_eq!((tree.state(&task).as_str(), tree.child(&task).turn), ("done", 2));
        tree.close();
    }
}

#[test]
fn a_reading_that_cannot_end_what_waits_is_not_recorded() {
    let mut tree = Tree::new("nested-order-unsaved");
    tree.limited = true;
    tree.give("top", &["m"]);
    let given = in_order(&tree, "m", &["one", "two"], &[&[], &[1]], &TaskReport::Each);
    tree.end("one", &TurnState::Interrupted);
    let refuse = "CREATE TEMP TRIGGER refuse BEFORE UPDATE OF state ON main.tasks WHEN OLD.state='starting'
        BEGIN SELECT RAISE(ABORT,'full'); END;";
    tree.store.conn.execute_batch(refuse).unwrap();
    assert!(tree.store.result_read("m", &given[0], 1, true, 23).is_err());
    assert_eq!(tree.store.results_to_read("m").unwrap(), given[..1]);
    assert_eq!(tree.state(&given[1]), "starting");
    tree.close();
}

#[test]
fn a_thread_that_answers_no_task_can_read_an_interrupted_result_and_the_order_still_waits() {
    let mut tree = Tree::new("nested-order-top");
    tree.limited = true;
    let given = in_order(&tree, "top", &["one", "two"], &[&[], &[1]], &TaskReport::Group);
    tree.end("one", &TurnState::Interrupted);
    let read = tree.store.result_read("top", &given[0], 1, true, 23).unwrap().unwrap();
    assert!(read.ended.is_empty() && read.report.is_none());
    tree.settle();
    assert!(tree.summary(&given[1]).waits_to_start());
    let action = RecoveryAction::for_task(&tree.summary(&given[0])).unwrap();
    recover(&tree, "top", &given[0], &action).unwrap();
    tree.end("one", &TurnState::Done);
    assert_eq!(tree.start(), given[1..]);
    tree.close();
}

#[test]
fn work_that_waits_under_an_interrupted_delegate_starts_once_the_person_resumes_it() {
    let mut tree = Tree::new("nested-order-broken");
    tree.limited = true;
    let task = tree.give("top", &["m"]).remove(0);
    let given = in_order(&tree, "m", &["one", "two"], &[&[], &[1]], &TaskReport::Each);
    tree.end("one", &TurnState::Done);
    tree.reopen();
    assert_eq!(tree.state(&task), "interrupted");
    let held = || tree.store.tasks_ready_under_broken_off_work().unwrap();
    assert_eq!(
        held().iter().map(|one| one.task.id.as_str()).collect::<Vec<_>>(),
        [&given[1]]
    );
    assert!(tree.store.due_tasks().unwrap().is_empty());
    let plan = super::limits::limited("two", crowbar_protocol::lever::DelegateAccess::Commands);
    assert!(
        tree.store
            .begin_waiting(&given[1], &plan, 31, PROJECT_LIMIT)
            .unwrap()
            .is_none()
    );
    let action = RecoveryAction::for_task(&tree.summary(&task)).unwrap();
    recover(&tree, "top", &task, &action).unwrap();
    assert!(held().is_empty());
    assert_eq!(tree.start(), given[1..]);
    tree.end("two", &TurnState::Done);
    answer(&tree, "m", "Waiting.");
    assert!(tree.deliver("m").is_none(), "nobody decided about these results");
    close_group(&tree, "m", &given[0]).unwrap();
    assert_eq!(tree.deliver("m"), Some((3, given)));
    answer(&tree, "m", "Both.");
    assert_eq!(tree.state(&task), "done");
    tree.close();
}

#[test]
fn work_that_waits_under_a_delegate_that_cannot_go_on_ends_with_its_group() {
    let tree = Tree::new("nested-order-broken-for-good");
    let task = tree.give("top", &["m"]).remove(0);
    let given = in_order(&tree, "m", &["one", "two"], &[&[], &[1]], &TaskReport::Group);
    tree.end("m", &TurnState::Interrupted);
    tree.end("one", &TurnState::Done);
    assert_eq!(RecoveryAction::for_task(&tree.summary(&task)), None);
    assert!(tree.start().is_empty());
    close_group(&tree, "m", &given[0]).unwrap();
    assert!(tree.summary(&given[1]).never_started());
    assert_eq!(tree.deliver("m"), Some((2, given)));
    tree.close();
}

#[test]
fn an_order_the_person_resumed_goes_on_under_a_delegate_that_cannot() {
    for report in [TaskReport::Each, TaskReport::Group] {
        for restarted in [false, true] {
            for after in [1, 2] {
                let what = format!("{report:?} {restarted} {after}");
                let mut tree = Tree::new("nested-order-resumed");
                let task = tree.give("top", &["m"]).remove(0);
                tree.limited = true;
                let names = ["one", "beside", "last"];
                let given = in_order(&tree, "m", &names, &[&[], &[], &[after]], &report);
                tree.end("beside", &TurnState::Done);
                if restarted {
                    tree.reopen();
                } else {
                    tree.end("m", &TurnState::Interrupted);
                    tree.end("one", &TurnState::Interrupted);
                }
                assert_eq!([&task, &given[0]].map(|id| tree.state(id)), ["interrupted"; 2]);
                assert_eq!(RecoveryAction::for_task(&tree.summary(&task)), None);
                assert!(tree.start().is_empty(), "nobody has decided: {what}");
                let action = RecoveryAction::for_task(&tree.summary(&given[0])).unwrap();
                recover(&tree, "m", &given[0], &action).unwrap();
                assert!(tree.store.tasks_ready_under_broken_off_work().unwrap().is_empty());
                assert_eq!(tree.start().is_empty(), after == 1, "{what}");
                tree.end("one", &TurnState::Done);
                assert_eq!(tree.start().is_empty(), after == 2, "{what}");
                tree.end("last", &TurnState::Done);
                let mut reported = BTreeSet::new();
                while let Some((_, tasks)) = tree.deliver("m") {
                    assert!(tasks.into_iter().all(|id| reported.insert(id)), "{what}");
                    tree.end("m", &TurnState::Done);
                }
                assert_eq!(reported, given.into_iter().collect(), "{what}");
                tree.close();
            }
        }
    }
}

#[test]
fn a_stop_that_names_a_turn_reaches_what_works_and_waits_under_a_delegate_that_broke_off() {
    for scoped in [false, true] {
        for between in [false, true] {
            let tree = Tree::new("nested-order-named-stop");
            let middle = tree.give("top", &["m"]).remove(0);
            let giver = if between {
                tree.give("m", &["low"]);
                "low"
            } else {
                "m"
            };
            let given = in_order(&tree, giver, &["one", "two"], &[&[], &[1]], &TaskReport::Each);
            tree.end("m", &TurnState::Interrupted);
            assert_eq!(tree.state(&middle), "interrupted");
            tree.end_turn("top", &TurnState::Done);
            let from = scoped.then(|| {
                tree.follow_up("top");
                1
            });
            tree.give("top", &["beside"]);
            let mut reached = tree.store.attached_children("top", Some(1)).unwrap();
            reached.sort();
            let mut expected = vec!["m", "one"];
            expected.extend(between.then_some("low"));
            expected.extend((!scoped).then_some("beside"));
            expected.sort_unstable();
            assert_eq!(reached, expected, "{scoped} {between}");
            tree.store.stop_tasks(Some("top"), Some(1), from).unwrap();
            assert_eq!(tree.state(&given[1]), "stopped", "{scoped} {between}");
            tree.end("one", &TurnState::Done);
            assert_eq!(tree.state(&given[0]), "stopped");
            assert!(tree.start().is_empty() && tree.deliver(giver).is_none());
            tree.close();
        }
    }
}

#[test]
fn a_named_stop_follows_unfinished_work_through_interrupted_delegates_until_a_personal_turn() {
    for personal in [false, true] {
        let tree = Tree::new("nested-named-stop-chain");
        tree.give("top", &["m"]);
        tree.give("m", &["low"]);
        let task = tree.give("low", &["one"]).remove(0);
        tree.end("low", &TurnState::Interrupted);
        tree.end("m", &TurnState::Interrupted);
        let later = personal.then(|| {
            tree.follow_up("m");
            tree.give("m", &["personal"]).remove(0)
        });
        let mut reached = tree.store.attached_children("top", Some(1)).unwrap();
        reached.sort();
        let mut expected = vec!["low", "one"];
        if !personal {
            expected.insert(1, "m");
        }
        assert_eq!(reached, expected, "{personal}");
        tree.store.stop_tasks(Some("top"), Some(1), None).unwrap();
        tree.end("one", &TurnState::Done);
        assert_eq!(tree.state(&task), "stopped");
        if let Some(later) = later {
            tree.end("personal", &TurnState::Done);
            assert_eq!(tree.state(&later), "done");
        }
        tree.close();
    }
}

#[test]
fn a_stop_that_names_a_turn_spares_a_delegate_whose_task_is_over() {
    let tree = Tree::new("nested-named-stop-over");
    tree.give("top", &["m", "n"]);
    let given = tree.give("m", &["one"]);
    tree.end("m", &TurnState::Interrupted);
    tree.end("n", &TurnState::Done);
    tree.end("one", &TurnState::Done);
    for thread in ["m", "n"] {
        tree.follow_up(thread);
        tree.give(thread, &[&format!("more-{thread}")]);
    }
    assert!(tree.store.attached_children("top", Some(1)).unwrap().is_empty());
    assert_eq!(tree.store.attached_children("top", None).unwrap().len(), 5);
    assert_eq!(tree.state(&given[0]), "done");
    tree.close();
}

#[test]
fn after_a_restart_an_order_runs_by_itself_and_each_level_still_waits_for_the_person() {
    for report in [TaskReport::Each, TaskReport::Group] {
        let mut tree = Tree::new("nested-order-restart");
        let task = tree.try_give("top", &["m"], &report).unwrap().remove(0);
        let given = in_order(&tree, "m", &["one", "two"], &[&[], &[1]], &report);
        answer(&tree, "m", "Waiting.");
        tree.end("top", &TurnState::Done);
        tree.end("one", &TurnState::Done);
        assert!(tree.store.result_read("m", &given[0], 1, true, 23).unwrap().is_some() || report == TaskReport::Group);
        tree.reopen();
        assert_eq!(tree.start(), given[1..]);
        tree.end("two", &TurnState::Done);
        assert!(tree.deliver("m").is_none(), "{report:?}");
        assert!(tree.summary(&task).waiting);
        close_group(&tree, "m", &given[1]).unwrap();
        assert_eq!(tree.deliver("m").unwrap().0, 2);
        answer(&tree, "m", "Both.");
        assert_eq!(tree.state(&task), "done");
        assert!(tree.deliver("top").is_none(), "{report:?}");
        close_group(&tree, "top", &task).unwrap();
        assert_eq!(tree.deliver("top"), Some((2, vec![task])));
        tree.close();
    }
}

#[test]
fn a_decision_from_before_a_restart_lifts_no_hold_after_it() {
    let mut tree = Tree::new("nested-decided-before");
    tree.limited = true;
    let task = tree.give("top", &["m"]).remove(0);
    tree.end("top", &TurnState::Done);
    tree.keep_sessions();
    tree.reopen();
    let action = RecoveryAction::for_task(&tree.summary(&task)).unwrap();
    recover(&tree, "top", &task, &action).unwrap();
    let given = tree.give("m", &["one"]);
    answer(&tree, "m", "Waiting.");
    tree.end("one", &TurnState::Done);
    tree.reopen();
    assert_eq!(tree.summary(&task).recovery.unwrap().state, RecoveryState::Held);
    close_group(&tree, "m", &given[0]).unwrap();
    assert_eq!(tree.deliver("m"), Some((3, given)));
    answer(&tree, "m", "One is done.");
    assert_eq!(tree.state(&task), "done");
    assert!(tree.deliver("top").is_none());
    close_group(&tree, "top", &task).unwrap();
    assert_eq!(tree.deliver("top"), Some((2, vec![task])));
    tree.close();
}

#[derive(Clone, Copy, Debug)]
struct BroughtBack<'a> {
    orders: &'a [&'a [u32]],
    levels: usize,
    independent: bool,
    ended: bool,
    sent_again: bool,
}

fn work_brought_back_after_its_reader_answered(case: BroughtBack, report: &TaskReport) {
    let said = format!("{case:?} {report:?}");
    let mut tree = Tree::new("nested-brought-back");
    let mut task = tree.give("top", &["m"]).remove(0);
    let mut reader = "m";
    if case.levels == 2 {
        task = tree.give("m", &["reader"]).remove(0);
        answer(&tree, "m", "Waiting.");
        reader = "reader";
    }
    tree.limited = true;
    let names = &["one", "two"][..case.orders.len()];
    let given = in_order(&tree, reader, names, case.orders, report);
    tree.keep_sessions();
    if case.orders.len() == 2 && case.orders[1].is_empty() {
        tree.end("two", &TurnState::Done);
    }
    tree.end("one", &TurnState::Interrupted);
    for result in &given {
        assert!(tree.store.result_read(reader, result, 1, true, 23).unwrap().is_some());
    }
    answer(&tree, reader, "Without it.");
    assert_eq!(tree.state(&task), "done", "{said}");
    let again = |tree: &Tree| {
        let action = RecoveryAction::for_task(&tree.summary(&given[0])).unwrap();
        recover(tree, reader, &given[0], &action).unwrap();
    };
    let before = tree.rows();
    again(&tree);
    let brought_back = brought_back_after_the_answer(&tree, &before);
    assert_eq!(brought_back, BTreeSet::from([given[0].clone()]), "{said}");
    if case.independent {
        assert!(!tree.store.promote(reader, &task).unwrap().is_empty());
    }
    if case.ended {
        answer(&tree, "one", "Found.");
    }
    tree.reopen();
    tree.settle();
    assert_eq!(tree.arrival(&given[0]), "on-hold", "{said}");
    assert!(tree.deliver(reader).is_none(), "{said}");
    check_nothing_is_lost(&tree, &brought_back);
    if case.sent_again {
        again(&tree);
        answer(&tree, "one", "Found.");
    } else {
        close_group(&tree, reader, &given[0]).unwrap();
    }
    assert_eq!(tree.deliver(reader), Some((2, given[..1].to_vec())), "{said}");
    answer(&tree, reader, "With it.");
    assert_eq!(
        (tree.state(&task).as_str(), tree.child(&task).turn),
        ("done", 1),
        "{said}"
    );
    check_nothing_is_lost(&tree, &BTreeSet::new());
    tree.close();
}

#[test]
fn work_brought_back_after_its_reader_answered_waits_there_for_the_person_after_a_restart() {
    let alone: &[&[u32]] = &[&[]];
    for (orders, levels, independent) in [
        (alone, 1, false),
        (&[&[], &[]], 1, false),
        (&[&[], &[1]], 1, false),
        (alone, 1, true),
        (alone, 2, false),
        (alone, 2, true),
    ] {
        for (ended, sent_again) in [(false, false), (false, true), (true, false)] {
            let case = BroughtBack {
                orders,
                levels,
                independent,
                ended,
                sent_again,
            };
            for report in [TaskReport::Each, TaskReport::Group] {
                work_brought_back_after_its_reader_answered(case, &report);
            }
        }
    }
}

fn work_brought_back_before_its_giver(levels: usize, independent: bool, ended: bool, report: &TaskReport) {
    let said = format!("{levels} {independent} {ended} {report:?}");
    let mut tree = Tree::new("nested-brought-back-first");
    tree.limited = true;
    let mut task = tree.give("top", &["m"]).remove(0);
    let (mut above, mut giver) = ("top", "m");
    if levels == 2 {
        task = tree.give("m", &["giver"]).remove(0);
        answer(&tree, "m", "Waiting.");
        (above, giver) = ("m", "giver");
    }
    let given = tree.try_give(giver, &["one"], report).unwrap();
    tree.keep_sessions();
    tree.end("one", &TurnState::Interrupted);
    tree.end(giver, &TurnState::Interrupted);
    assert_eq!(tree.state(&task), "interrupted", "{said}");
    let mut brought_back = BTreeSet::new();
    for (parent, task) in [(giver, &given[0]), (above, &task)] {
        let before = tree.rows();
        let action = RecoveryAction::for_task(&tree.summary(task)).unwrap();
        recover(&tree, parent, task, &action).unwrap();
        brought_back.extend(brought_back_after_the_answer(&tree, &before));
    }
    assert_eq!(brought_back, BTreeSet::new(), "{said}");
    if independent {
        assert!(!tree.store.promote(giver, &task).unwrap().is_empty());
    }
    answer(&tree, giver, "Waiting.");
    if ended {
        answer(&tree, "one", "Found.");
    }
    assert_eq!(tree.state(&task), "working", "{said}");
    tree.reopen();
    tree.settle();
    assert_eq!(tree.state(&task), "working", "{said}");
    assert_eq!(tree.arrival(&given[0]), "on-hold", "{said}");
    assert!(tree.deliver(giver).is_none(), "{said}");
    check_nothing_is_lost(&tree, &brought_back);
    close_group(&tree, giver, &given[0]).unwrap();
    assert_eq!(tree.deliver(giver), Some((3, given)), "{said}");
    answer(&tree, giver, "With it.");
    assert_eq!(
        (tree.state(&task).as_str(), tree.child(&task).turn),
        ("done", 3),
        "{said}"
    );
    tree.close();
}

#[test]
fn a_task_brought_back_after_the_work_under_it_still_waits_for_that_work_after_a_restart() {
    for (levels, independent) in [(1, false), (1, true), (2, false), (2, true)] {
        for ended in [false, true] {
            for report in [TaskReport::Each, TaskReport::Group] {
                work_brought_back_before_its_giver(levels, independent, ended, &report);
            }
        }
    }
}

#[test]
fn a_decision_from_before_a_delegate_broke_off_lifts_no_hold_after_it() {
    for report in [TaskReport::Each, TaskReport::Group] {
        let mut tree = Tree::new("nested-decided-before-break");
        let task = tree.give("top", &["m"]).remove(0);
        tree.limited = true;
        let given = tree.try_give("m", &["one", "two"], &report).unwrap();
        tree.keep_sessions();
        tree.end("one", &TurnState::Interrupted);
        let action = RecoveryAction::for_task(&tree.summary(&given[0])).unwrap();
        recover(&tree, "m", &given[0], &action).unwrap();
        tree.end("m", &TurnState::Interrupted);
        assert_eq!(tree.state(&task), "interrupted");
        for child in ["two", "one"] {
            assert_eq!(
                [&given[0], &given[1]].map(|id| tree.arrival(id)),
                ["on-hold"; 2],
                "{report:?}"
            );
            tree.end(child, &TurnState::Done);
            assert!(tree.deliver("m").is_none(), "{report:?} {child}");
        }
        close_group(&tree, "m", &given[0]).unwrap();
        assert_eq!(tree.deliver("m"), Some((2, given)));
        tree.close();
    }
}

#[test]
fn a_row_above_counts_tasks_that_wait_apart_and_shows_when_one_needs_the_person() {
    use crowbar_protocol::lever::{StartNeed, TaskDelegates};
    let tree = Tree::new("nested-order-rows");
    let top = tree.give("top", &["a"]).remove(0);
    let middle = tree.give("a", &["b"]).remove(0);
    let given = in_order(&tree, "b", &["one", "two"], &[&[], &[1]], &TaskReport::Each);
    let below = |task: &str| tree.summary(task).delegates;
    let count = |working, starting, awaited| {
        Some(TaskDelegates {
            working,
            starting,
            awaited,
            ..Default::default()
        })
    };
    assert_eq!([below(&top), below(&middle)], [count(2, 1, false), count(1, 1, false)]);
    tree.end("one", &TurnState::Done);
    let read = tree.store.result_read("b", &given[0], 1, true, 23).unwrap();
    assert!(read.is_some());
    answer(&tree, "b", "Waiting.");
    assert_eq!([below(&top), below(&middle)], [count(1, 1, false), count(0, 1, true)]);
    assert_eq!(
        below(&middle)
            .map(|_| tree.summary(&middle).delegates_status())
            .unwrap()
            .unwrap(),
        "Waiting for 1 task to start"
    );
    let waiting = || [&top, &middle].map(|task| tree.summary(task).waiting);
    assert_eq!(waiting(), [false, false]);
    let needs = [(given[1].clone(), StartNeed::Unlock)].into();
    tree.store.set_start_needs(&needs).unwrap();
    assert_eq!(waiting(), [true, true]);
    assert_eq!(
        tree.store.parents_of_starts_that_need_the_person().unwrap(),
        ["b".to_owned()].into()
    );
    tree.store.set_start_needs(&std::collections::BTreeMap::new()).unwrap();
    assert_eq!(waiting(), [false, false]);
    assert_eq!(tree.start(), given[1..]);
    assert_eq!([below(&top), below(&middle)], [count(2, 0, false), count(1, 0, true)]);
    tree.close();
}

#[test]
fn a_child_made_independent_takes_its_waiting_tasks_with_it_and_a_deleted_one_too() {
    let tree = Tree::new("nested-order-independent");
    let task = tree.give("top", &["m"]).remove(0);
    let given = in_order(&tree, "m", &["one", "two"], &[&[], &[1]], &TaskReport::Each);
    let counts = || ["top", "m"].map(|top| tree.store.active_in_branch(top).unwrap().len());
    assert_eq!(counts(), [3, 2]);
    assert!(!tree.store.promote("m", &task).unwrap().is_empty());
    assert_eq!(counts(), [0, 2]);
    tree.store.stop_tasks(Some("top"), None, None).unwrap();
    tree.settle();
    assert!(tree.summary(&given[1]).waits_to_start());
    tree.end("one", &TurnState::Done);
    assert_eq!(tree.start(), given[1..]);
    assert_eq!(counts(), [0, 1]);
    let more = in_order(&tree, "m", &["four", "five"], &[&[], &[1]], &TaskReport::Each);
    for child in ["m", "two", "four"] {
        tree.end(child, &TurnState::Failed);
    }
    let last = in_order(&tree, "m", &["six", "seven"], &[&[], &[1]], &TaskReport::Each);
    assert_eq!(tree.state(&more[1]), "failed");
    tree.store.delete_thread("m", 40).unwrap();
    let left = format!(
        "SELECT CAST(count(*) AS TEXT) FROM waiting_tasks WHERE task IN (?1,'{}')",
        last[1]
    );
    assert_eq!(tree.text(&left, &more[1]), "0");
    assert!(tree.store.due_tasks().unwrap().is_empty() && tree.store.end_held_out(41).unwrap().is_empty());
    tree.close();
}

#[test]
fn the_files_of_a_whole_task_are_those_of_every_level_and_work_that_waits_has_no_overlap() {
    let tree = Tree::new("nested-order-files");
    let [first, last] =
        <[String; 2]>::try_from(in_order(&tree, "top", &["m", "last"], &[&[], &[1]], &TaskReport::Each)).unwrap();
    let edits = |thread: &str, path: &str| {
        let turn = tree.last_turn(thread);
        tree.store.files_edited(thread, turn, &[path.into()], 13).unwrap();
        tree.store.note_overlaps(thread, turn).unwrap()
    };
    let one = tree.give("m", &["one"]).remove(0);
    tree.give("one", &["deep"]);
    tree.store
        .conn
        .execute("UPDATE tasks SET files='[\"/tmp/m.rs\"]' WHERE id=?1", [&last])
        .unwrap();
    for (thread, path) in [("m", "/tmp/m.rs"), ("one", "/tmp/one.rs"), ("deep", "/tmp/deep.rs")] {
        assert!(edits(thread, path).is_empty(), "{thread}");
    }
    let files = |task: &str| {
        let child = tree.child(task);
        let files = tree.store.files_of_whole_task(task, &child.thread, child.turn).unwrap();
        (files.reported, files.unattributed)
    };
    assert_eq!(files(&first).0, ["deep.rs", "m.rs", "one.rs"]);
    assert_eq!(files(&one).0, ["deep.rs", "one.rs"]);
    assert!(tree.summary(&last).overlaps.is_empty() && tree.summary(&first).overlaps.is_empty());
    tree.close();
}

#[test]
fn an_edit_leaves_the_queries_for_work_that_waits_ready_to_run_again() {
    use rusqlite::StatementStatus;
    let tree = Tree::new("nested-order-statements");
    in_order(&tree, "top", &["m", "last"], &[&[], &[1]], &TaskReport::Each);
    in_order(&tree, "m", &["one", "two"], &[&[], &[1]], &TaskReport::Group);
    let runs = || {
        let query = tree.store.conn.prepare_cached(ANY_WAITING).unwrap();
        query.get_status(StatementStatus::Run)
    };
    let before = runs();
    for pass in 1..=3 {
        assert!(tree.store.any_waiting().unwrap());
        assert!(tree.store.end_held_out(12).unwrap().is_empty() && tree.store.due_tasks().unwrap().is_empty());
        for thread in ["m", "one"] {
            let turn = tree.last_turn(thread);
            let file = format!("/tmp/{thread}.rs").into();
            tree.store.files_edited(thread, turn, &[file], 12 + pass).unwrap();
            tree.store.note_overlaps(thread, turn).unwrap();
            for (child, turn) in tree.store.tasks_beside(thread, turn).unwrap() {
                tree.store.child_assignment(&child, Some(turn)).unwrap();
            }
        }
        assert!(tree.store.tasks_to_finish().unwrap().is_empty());
    }
    assert_eq!(runs() - before, 3);
    tree.close();
}
