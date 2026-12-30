use super::*;
use crate::project::copies::version;
use crowbar_protocol::lever::{ChosenVersion, GoalState, SelectedVersion, TurnState};

fn compare(groups: [&str; 2]) -> Kit {
    let mut kit = Kit::new(&[("chapter", b"Start\n")], 2);
    kit.plan.goal = Some(Box::new(IntegrationGoal {
        thread: "book".into(),
        goal: "chapter".into(),
        revision: 1,
        current_revision: 1,
        state: GoalState::Open,
        text: "Keep an opening and an ending.".into(),
        done_when: None,
        stop_when: None,
    }));
    for (i, group) in groups.into_iter().enumerate() {
        let until = Instant::now() + version::CHECK_TIME;
        let basis = version::start(&kit.plan.sources[i].copy, until).unwrap();
        kit.edit(i, "chapter", ["Opening\n", "Ending\n"][i]);
        let source = &mut kit.plan.sources[i];
        let revision = version::revision(&source.copy, until, &basis.paths).unwrap();
        source.version = Some(Box::new(VersionInput {
            paths: basis.paths,
            selection: SelectedVersion {
                group: group.into(),
                task: format!("task-{i}"),
                basis: basis.revision,
                decision: 1,
                chosen: ChosenVersion {
                    goal_revision: Some(1),
                    turn: 1,
                    outcome: TurnState::Done,
                    revision,
                    at: 4,
                },
            },
        }));
    }
    kit
}

#[test]
fn goal_alternatives_recheck_every_chosen_copy_before_the_first_write() {
    for changed in [1, 0] {
        let kit = compare(["drafts", "drafts"]);
        let apply = kit.apply(vec![kit.compare().changes[0].id.clone()]);
        let mut permits = 0;
        let done = kit
            .job(apply)
            .perform(|point| {
                if point.is_none() {
                    permits += 1;
                    if permits == 2 {
                        kit.edit(changed, "note", "A late edit.");
                    }
                }
                true
            })
            .unwrap();
        let View::Receipt(receipt) = done.result else { panic!() };
        assert_eq!(permits, 2);
        assert_eq!(receipt.state, IntegrationState::Unchanged);
        assert!(receipt.written.is_empty());
        assert_eq!(receipt.left, ["chapter"]);
        assert_eq!(fs::read(kit.root.join("chapter")).unwrap(), b"Start\n");
        assert_eq!(fs::read(kit.copy(changed).join("note")).unwrap(), b"A late edit.");
    }
}

#[test]
fn goal_alternatives_a_decision_in_another_compared_group_invalidates_the_preview() {
    let mut kit = compare(["opening", "ending"]);
    let selected = [kit.compare().changes[0].id.clone()];
    let first = kit.preview(&selected);
    assert_eq!(first.sources.len(), 1);
    let apply = kit.apply(selected.to_vec());
    kit.plan.sources[1].version.as_mut().unwrap().selection.decision += 2;
    assert!(kit.job(apply).run(|| true).is_err());
    assert_eq!(fs::read(kit.root.join("chapter")).unwrap(), b"Start\n");
    let next = [kit.compare().changes[0].id.clone()];
    assert_ne!(selected, next);
    assert!(
        kit.job(Act::Preview {
            copies: kit.copies(),
            selected: selected.to_vec()
        })
        .run(|| true)
        .is_err()
    );
    let preview = kit.preview(&next);
    assert_ne!(first.digest, preview.digest);
    assert_eq!(first.sources, preview.sources);
    let View::Receipt(receipt) = kit.run(kit.apply(next.to_vec())) else {
        panic!()
    };
    assert_eq!(receipt.state, IntegrationState::Applied);
    assert_eq!(receipt.sources, preview.sources);
    assert_eq!(fs::read(kit.root.join("chapter")).unwrap(), b"Opening\n");
}
