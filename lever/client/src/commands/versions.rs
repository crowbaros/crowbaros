use super::{ClientRequest, Connection, Ended, Reply, Result, plain, refused};
use crowbar_protocol::lever::{ProjectVersion, VersionReview, VersionsRequest};

fn show(review: &VersionReview, row: &ProjectVersion, current: bool) {
    println!(
        "\n{} · {} · assignment {}",
        plain(&row.name),
        plain(&row.task),
        plain(row.assigned.as_str())
    );
    if let Some(choice) = &row.alternative.chosen {
        let status = if !review.can_choose() {
            "Recorded choice"
        } else if current {
            "Chosen"
        } else if review.current(row) {
            "Earlier choice · review the whole set"
        } else {
            "Earlier choice · changed or unavailable"
        };
        println!("  {status} · turn {} · {}", choice.turn, plain(&choice.revision));
        if let Some(revision) = choice.goal_revision {
            println!("  Chosen for goal revision {revision}");
        }
    }
    println!("  Copy {} · {}", plain(&row.copy.copy_id), plain(&row.copy.copy_path));
    if let Some(start) = &row.alternative.start_revision {
        println!("  Starting commit  {}", plain(start));
    }
    if let Some(reason) = &row.error {
        println!("  {}", plain(reason));
    }
    if let Some(answer) = &row.excerpt {
        println!("  {}", plain(answer));
    }
    if let Some(changes) = row.earlier_changes() {
        for line in changes.changed().into_iter().chain(changes.doubted()) {
            println!("  {}", plain(&line));
        }
    }
    if let (Some(child), Some(turn)) = (&row.child, &row.latest) {
        println!(
            "  Latest turn {} · {} · file comparison {}",
            turn.turn,
            plain(turn.outcome.as_str()),
            plain(&turn.comparison)
        );
        if !row.same_turn()
            && let Some(answer) = &turn.excerpt
        {
            println!("  {}", plain(answer));
        }
        for (label, path) in row.latest_files() {
            println!("  {label}  {}", plain(path));
        }
        if turn.omitted > 0 {
            println!("  {} more files", turn.omitted);
        }
        println!(
            "  Inspect or revise with crowbar-agent --resume {}",
            plain(&child.thread)
        );
        println!(
            "  Review removal with crowbar-agent remove-copy {} {}",
            plain(&row.alternative.project),
            plain(&row.copy.copy_id)
        );
    }
    if let Some(reason) = &row.blocked {
        println!("  {}", plain(reason));
    } else if review.can_choose()
        && let Some(revision) = &row.revision
    {
        println!("  Ready to choose · {}", plain(revision));
    }
}

fn compare(review: &VersionReview) {
    if let Some(goal) = &review.goal {
        println!(
            "Goal {} · Revision {} · {}  {}",
            plain(&goal.goal),
            goal.current_revision,
            goal.state.label(),
            plain(&goal.text)
        );
        if goal.revision != goal.current_revision && review.can_choose() {
            println!(
                "Assigned at revision {}. Review the current instructions before choosing.",
                goal.revision
            );
        }
        if let Some(done) = &goal.done_when {
            println!("Done when  {}", plain(done));
        }
        if let Some(stop) = &goal.stop_when {
            println!("Stop when  {}", plain(stop));
        }
    }
    if let Some(first) = review.versions.first() {
        println!(
            "From {} · common starting files {}",
            plain(&first.copy.copy_source),
            plain(&first.alternative.basis)
        );
    }
    let chosen = review.chosen_copies();
    for row in &review.versions {
        show(review, row, chosen.is_some());
    }
    if review.can_choose() {
        println!("Visiting a workspace needs a display. You can inspect, revise and choose here.");
    } else {
        println!("Visiting a workspace needs a display.");
    }
    if let Some(first) = review.versions.first() {
        let project = plain(&first.alternative.project);
        if let Some(goal) = &review.goal {
            println!("Back to the goal  crowbar-agent project {project} --status");
            if let Some(copies) = chosen {
                println!(
                    "Compare chosen changes  crowbar-agent integrate {project} {} --for-goal {} --expect {}",
                    plain(&copies.join(" ")),
                    plain(&goal.goal),
                    goal.current_revision
                );
            }
        }
    }
    if !review.can_choose() {
        println!("Only an open goal can take a new choice. Every copy was kept.");
        return;
    }
    println!("\nChoosing keeps every copy and leaves the project unchanged.");
    println!("Review  {}", plain(&review.review));
    println!(
        "crowbar-agent versions {} {} --review {} --choose TASK [--choose TASK]…",
        plain(&review.thread),
        plain(&review.group),
        plain(&review.review)
    );
    println!("List every version to keep in the choice, or use --clear to choose none.");
}

pub(crate) fn versions(lever: &mut Connection, request: &VersionsRequest) -> Result<Ended> {
    let reply = lever.request(&ClientRequest::Versions(request.clone()))?;
    let Reply::Versions(review) = reply else {
        refused(&reply);
        return Ok(Ended::Failed);
    };
    if !review.answers(request) {
        eprintln!("Lever didn’t confirm the result. Compare the versions again.");
        return Ok(Ended::Failed);
    }
    if let Some(chosen) = &request.selected {
        if chosen.is_empty() {
            println!("Choice cleared.");
        } else {
            println!("Choice saved for integration. No files were applied.");
        }
    }
    compare(&review);
    Ok(Ended::Done)
}
