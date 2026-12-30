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

fn several_files() -> (Kit, Act) {
    let mut kit = compare(["drafts", "drafts"]);
    for path in ["map", "tickets", "travel"] {
        kit.edit(0, path, "New page.\n");
    }
    kit.edit(1, "notes/extra", "Private text.\n");
    for source in &mut kit.plan.sources {
        let input = source.version.as_mut().unwrap();
        input.selection.chosen.revision =
            version::revision(&source.copy, Instant::now() + version::CHECK_TIME, &input.paths).unwrap();
    }
    let changes = kit
        .compare()
        .changes
        .into_iter()
        .filter(|edit| edit.copy == kit.plan.sources[0].copy.id)
        .map(|edit| edit.id)
        .collect();
    let apply = kit.apply(changes);
    (kit, apply)
}

#[test]
fn goal_alternatives_withdrawal_between_recovery_reads_keeps_applied_files() {
    let (kit, apply) = several_files();
    let View::Receipt(receipt) = kit.run(apply) else {
        panic!()
    };
    assert_eq!(receipt.state, IntegrationState::Applied);
    let preview = kit.review(&receipt.point).1.digest.unwrap();
    let job = kit.job(Act::Recover {
        point: receipt.point,
        preview,
    });
    let cancelled = job.cancelled.clone();
    crate::project::recovery::tests::staging::cancel_at_swap(cancelled.clone());
    let result = job.run(|| true);
    assert!(cancelled.load(std::sync::atomic::Ordering::Acquire));
    assert_eq!(fs::read(kit.root.join("chapter")).unwrap(), b"Opening\n");
    for path in ["map", "tickets", "travel"] {
        assert_eq!(fs::read(kit.root.join(path)).unwrap(), b"New page.\n");
    }
    assert_eq!(fs::read_dir(&kit.root).unwrap().count(), 4);
    assert!(result.is_err());
}

#[test]
fn goal_alternatives_withdrawal_between_the_last_file_reads_prevents_the_swap() {
    let (kit, apply) = several_files();
    let job = kit.job(apply);
    let cancelled = job.cancelled.clone();
    crate::project::recovery::tests::staging::cancel_at_swap(cancelled.clone());
    let View::Receipt(receipt) = job.run(|| true).unwrap() else {
        panic!()
    };
    assert!(cancelled.load(std::sync::atomic::Ordering::Acquire));
    assert_eq!(
        receipt.state,
        IntegrationState::Unchanged,
        "wrote {:?}",
        receipt.written
    );
    assert!(receipt.written.is_empty());
    assert_eq!(receipt.left, ["chapter", "map", "tickets", "travel"]);
    assert_eq!(fs::read(kit.root.join("chapter")).unwrap(), b"Start\n");
    assert_eq!(fs::read_dir(&kit.root).unwrap().count(), 1);
}

#[test]
fn goal_alternatives_read_unchanged_unselected_contents_once_across_the_project_writes() {
    use crowbar_fs::inotify::Inotify;

    let (kit, apply) = several_files();
    let accesses = Inotify::new().unwrap();
    let done = kit
        .job(apply)
        .perform(|point| {
            if point.is_some() {
                accesses
                    .add_watch(
                        &kit.copy(1).join("notes/extra"),
                        libc::IN_ACCESS | libc::IN_CLOSE_NOWRITE,
                    )
                    .unwrap();
            }
            true
        })
        .unwrap();
    let View::Receipt(receipt) = done.result else { panic!() };
    assert_eq!(receipt.state, IntegrationState::Applied);
    assert_eq!(receipt.written, ["chapter", "map", "tickets", "travel"]);
    let reads = accesses.read(4096);
    assert!(!reads.overflowed && !reads.more);
    assert_eq!(
        reads
            .events
            .iter()
            .filter(|event| event.mask & libc::IN_ACCESS != 0)
            .count(),
        1
    );
}

#[test]
fn goal_alternatives_recheck_unselected_files_between_project_writes() {
    for change in ["edit", "replace", "add", "remove", "mode"] {
        let (kit, apply) = several_files();
        let note = kit.copy(1).join("notes/extra");
        let mut changed = false;
        let done = kit
            .job(apply)
            .perform(|_| {
                if !changed && fs::read(kit.root.join("chapter")).unwrap() == b"Opening\n" {
                    changed = true;
                    match change {
                        "edit" => kit.edit(1, "notes/extra", "Another text.\n"),
                        "replace" => {
                            kit.edit(1, "next", "Another text.\n");
                            fs::rename(kit.copy(1).join("next"), &note).unwrap();
                        }
                        "add" => kit.edit(1, "notes/late", "Late text.\n"),
                        "remove" => fs::remove_file(&note).unwrap(),
                        "mode" => fs::set_permissions(&note, fs::Permissions::from_mode(0o700)).unwrap(),
                        _ => unreachable!(),
                    }
                }
                true
            })
            .unwrap();
        let View::Receipt(receipt) = done.result else { panic!() };
        assert!(changed);
        assert_eq!(receipt.state, IntegrationState::Interrupted, "{change}");
        assert_eq!(receipt.written, ["chapter"]);
        assert_eq!(receipt.left, ["map", "tickets", "travel"]);
        assert!(receipt.left.iter().all(|path| !kit.root.join(path).exists()));
        assert_eq!(kit.recover(&receipt.point).restored, ["chapter"]);
        assert_eq!(fs::read(kit.root.join("chapter")).unwrap(), b"Start\n");
    }
}

fn edit_before_first_write(edit_at: usize) {
    for changed in [1, 0] {
        let kit = compare(["drafts", "drafts"]);
        let apply = kit.apply(vec![kit.compare().changes[0].id.clone()]);
        let mut permits = 0;
        let done = kit
            .job(apply)
            .perform(|point| {
                if point.is_none() {
                    permits += 1;
                    if permits == edit_at {
                        kit.edit(changed, "note", "A late edit.");
                    }
                }
                true
            })
            .unwrap();
        let View::Receipt(receipt) = done.result else { panic!() };
        assert_eq!(permits, edit_at);
        assert_eq!(
            receipt.state,
            IntegrationState::Unchanged,
            "edit in copy {changed} at permit {edit_at} left writes to {:?}",
            receipt.written
        );
        assert!(receipt.written.is_empty());
        assert_eq!(receipt.left, ["chapter"]);
        assert_eq!(fs::read(kit.root.join("chapter")).unwrap(), b"Start\n");
        assert_eq!(fs::read(kit.copy(changed).join("note")).unwrap(), b"A late edit.");
    }
}

#[test]
fn goal_alternatives_recheck_every_chosen_copy_before_the_first_write() {
    edit_before_first_write(2);
}

#[test]
fn goal_alternatives_recheck_every_chosen_copy_after_the_final_permit() {
    edit_before_first_write(3);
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
