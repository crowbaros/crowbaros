use super::*;
use proptest::prelude::*;
use serde_json::{Value, json};

fn review() -> VersionReview {
    let versions = ["opening", "middle", "ending"].map(|name| {
        json!({
            "task":name, "name":name, "assigned":"done", "child":{"thread":name,"turn":1},
            "copy":{"copy_id":name,"copy_path":format!("/copies/{name}"),"copy_source":"/book"},
            "alternative":{"project":"book","source_identity":"original","working_identity":name,
                "basis":"common","observed":1,"decision":2,"chosen":{"turn":2,"outcome":"done","revision":"edited","at":4}},
            "revision":"edited","latest":{"turn":2,"outcome":"done","reported":["text"],
                "unattributed":[],"comparison":"complete","omitted":0}
        })
    });
    serde_json::from_value(json!({
        "thread":"origin", "group":"chapter", "review":"shown", "versions":versions,
        "goal":{"thread":"origin","goal":"book","revision":1,"current_revision":2,"state":"open","text":"Revise"}
    }))
    .unwrap()
}

#[test]
fn goal_alternatives_a_choice_without_a_goal_revision_never_transfers_to_a_goal() {
    let mut review = review();
    let old = serde_json::to_value(&review).unwrap();
    assert!(
        old["versions"][0]["alternative"]["chosen"]
            .get("goal_revision")
            .is_none()
    );
    assert_eq!(review.chosen_copies(), None);
    review.goal = None;
    let mut unscoped = old;
    unscoped.as_object_mut().unwrap().remove("goal");
    assert_eq!(
        serde_json::from_value::<VersionReview>(unscoped.clone()).unwrap(),
        review
    );
    assert_eq!(serde_json::to_value(&review).unwrap(), unscoped);
    assert_eq!(review.chosen_copies().unwrap(), ["opening", "middle", "ending"]);
    let task = json!({"id":"older","thread":"origin","group":"chapter","turn":1,"state":"done","copy":"opening"});
    let ordinary: crate::lever::GoalTask = serde_json::from_value(task.clone()).unwrap();
    assert!(ordinary.version.is_none());
    assert_eq!(serde_json::to_value(ordinary).unwrap(), task);
    let source = json!({"copy":"opening","folder":{"path":"/copies/opening","identity":"opening"},
        "thread":Value::Null,"task":Value::Null,"start":"start","revision":"edited"});
    let archived: crate::lever::IntegrationSource = serde_json::from_value(source.clone()).unwrap();
    assert!(archived.version.is_none());
    assert_eq!(serde_json::to_value(archived).unwrap(), source);
}

proptest! {
    #[test]
    fn goal_alternatives_never_drop_a_stale_member_or_choose_an_unselected_one(
        current in 1..=i64::MAX as u64, saved in 1..=i64::MAX as u64, open in any::<bool>(),
        selected in 0u8..8, corrected in 0u8..8, edited in 0u8..8, revised in 0u8..8, blocked in 0u8..8
    ) {
        let mut review = review();
        let goal = review.goal.as_mut().unwrap();
        goal.current_revision = current;
        if !open {
            goal.state = GoalState::Stopped;
        }
        let mut expected = Vec::new();
        for (index,row) in review.versions.iter_mut().enumerate() {
            let bit = 1 << index;
            if selected & bit == 0 {
                row.alternative.chosen = None;
            } else {
                expected.push(row.copy.copy_id.clone());
                row.alternative.chosen.as_mut().unwrap().goal_revision = Some(if corrected & bit != 0 {saved} else {current});
            }
            if edited & bit != 0 {
                row.revision = Some("changed".into());
            }
            if revised & bit != 0 {
                row.latest.as_mut().unwrap().turn += 1;
            }
            if blocked & bit != 0 {
                row.blocked = Some("Unavailable".into());
            }
        }
        let different = if saved == current {0} else {corrected};
        let valid = open && selected != 0 && selected & (edited | revised | blocked | different) == 0;
        prop_assert_eq!(review.chosen_copies(), valid.then_some(expected));
    }
}
