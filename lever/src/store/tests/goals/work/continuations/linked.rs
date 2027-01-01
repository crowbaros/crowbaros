use super::*;
use crate::store::tests::fleet;
use crowbar_protocol::lever::{FleetAssignment, FleetDestination, FleetGoal, LinkedProject, ProjectPlace};

fn assignment(tree: &Tree, goal: &str) -> DelegateGroup {
    tree.store
        .conn
        .execute(
            "INSERT INTO project_folders(project,path,identity,main) VALUES('p-book','/tmp','folder',1)",
            [],
        )
        .unwrap();
    let pair = fleet::pair("B");
    let link = LinkedProject {
        local: "p-book".into(),
        name: "Book".into(),
        place: ProjectPlace {
            owner: pair.peer.id.clone(),
            project: "p-other".into(),
            folder: "/work".into(),
            identity: "other".into(),
        },
        destination: FleetDestination {
            pair: pair.clone(),
            address: "127.0.0.1:1234".parse().unwrap(),
        },
    };
    tree.store.link_project(&link).unwrap();
    let member = FleetAssignment {
        pair,
        thread: "owner".into(),
        work: fleet::work(),
        goal: Some(Box::new(FleetGoal {
            project: link.local,
            goal: goal.into(),
            revision: 1,
            place: link.place,
            copy: None,
        })),
    };
    DelegateGroup::for_fleet(
        "book".into(),
        1,
        "references".into(),
        None,
        FleetGroup::Outgoing(vec![member]),
    )
}

fn save(tree: &Tree, goal: &str) -> (DelegateGroup, String) {
    let request = assignment(tree, goal);
    let plan = DelegatePlan::Paired {
        access: DelegateAccess::Commands,
    };
    let (saved, _) = tree
        .store
        .begin_group(&request, &folder(), &[plan], admission(true, 10))
        .unwrap();
    let wake = GoalWake::Group(&saved.group);
    assert_eq!(tree.store.goal_wake_hold("book", wake).unwrap(), None);
    (request, saved.group)
}

fn overtaken(state: &TurnState, expected: &str) {
    let (mut tree, _, [goal, other]) = setup("linked-report");
    let earlier = start(&tree, &message(&other, 1, "earlier")).unwrap();
    tree.end("book", &TurnState::Done);
    let prompt = start(&tree, &message(&goal, 1, "check")).unwrap();
    tree.store.prompt_sent("book", prompt).unwrap();
    let report = tree
        .store
        .begin_harness_turn_from(
            "book",
            "",
            crate::store::HarnessTurnContext {
                source: Some(crate::store::TurnContextSource::Report(earlier)),
                waiting: Some(prompt),
                ..Default::default()
            },
            8,
        )
        .unwrap();
    tree.store
        .finish_turn("book", report, &TurnState::Done, None, 9)
        .unwrap();
    assert_eq!((prompt, report), (3, 4));
    assert_eq!(tree.store.turn_state("book", prompt).unwrap(), Some(TurnState::Working));
    let (request, group) = save(&tree, &goal);
    if *state == TurnState::Done {
        decline(&tree, "book", prompt, "command", "no");
    }
    tree.store.finish_turn("book", prompt, state, None, 11).unwrap();
    tree.reopen();
    let (retry, matches) = tree.store.prior_group(&request).unwrap().unwrap();
    assert!(matches);
    assert_eq!(retry.group, group);
    assert_eq!(
        tree.store.goal_wake_hold("book", GoalWake::Group(&group)).unwrap(),
        Some(expected),
        "{state:?}"
    );
    tree.close();
}

#[test]
fn a_later_decline_on_a_prompt_overtaken_by_another_goals_report_holds_the_linked_result() {
    overtaken(&TurnState::Done, "goal-denied");
}

#[test]
fn a_later_interruption_on_a_prompt_overtaken_by_another_goals_report_holds_the_linked_result() {
    for state in [TurnState::Failed, TurnState::Interrupted, TurnState::Stopped] {
        overtaken(&state, "goal-interrupted");
    }
}

fn reopened(declined: bool) {
    let (tree, _, [goal, _]) = setup("linked-callback");
    let source = start(&tree, &message(&goal, 1, "check")).unwrap();
    tree.end("book", &TurnState::Done);
    let turn = tree
        .store
        .begin_harness_turn_from(
            "book",
            "",
            crate::store::HarnessTurnContext {
                source: Some(crate::store::TurnContextSource::Session(source)),
                ..Default::default()
            },
            7,
        )
        .unwrap();
    decline(&tree, "book", turn, "command", "no");
    tree.end("book", &TurnState::Done);
    let (_, group) = save(&tree, &goal);
    assert!(tree.store.reopen_harness_turn("book", turn, 21).unwrap());
    let held = || tree.store.goal_wake_hold("book", GoalWake::Group(&group)).unwrap();
    assert_eq!(held(), None);
    let expected = if declined {
        decline(&tree, "book", turn, "command", "no");
        assert_eq!(held(), Some("goal-denied"));
        tree.end("book", &TurnState::Done);
        "goal-denied"
    } else {
        tree.end("book", &TurnState::Stopped);
        "goal-interrupted"
    };
    assert_eq!(held(), Some(expected));
    tree.close();
}

#[test]
fn reopening_a_callback_counts_only_its_new_decline_against_the_linked_result() {
    reopened(true);
}

#[test]
fn stopping_a_reopened_callback_holds_the_linked_result() {
    reopened(false);
}
