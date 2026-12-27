use super::{ClientRequest, Connection, Ended, Reply, Result, plain, refused};
use crowbar_protocol::lever::{ProjectVersion, VersionReview, VersionsRequest};

fn show(row: &ProjectVersion) {
    println!(
        "\n{} · {} · assignment {}",
        plain(&row.name),
        plain(&row.task),
        plain(row.assigned.as_str())
    );
    if let Some(choice) = &row.alternative.chosen {
        let status = if row.chosen_and_current() {
            "Chosen"
        } else {
            "Earlier choice · changed or unavailable"
        };
        println!("  {status} · turn {} · {}", choice.turn, plain(&choice.revision));
    }
    println!("  Copy {} · {}", plain(&row.copy.copy_id), plain(&row.copy.copy_path));
    if let Some(start) = &row.alternative.start_revision {
        println!("  Starting commit  {}", plain(start));
    }
    if let Some(answer) = &row.excerpt {
        println!("  {}", plain(answer));
    }
    if let Some(changes) = &row.changes {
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
        if child.turn != turn.turn
            && let Some(answer) = &turn.excerpt
        {
            println!("  {}", plain(answer));
        }
        for path in &turn.reported {
            println!("  Reported  {}", plain(path));
        }
        for path in &turn.unattributed {
            println!("  Also changed  {}", plain(path));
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
    } else if let Some(revision) = &row.revision {
        println!("  Ready to choose · {}", plain(revision));
    }
}

fn compare(review: &VersionReview) {
    if let Some(first) = review.versions.first() {
        println!(
            "From {} · common starting files {}",
            plain(&first.copy.copy_source),
            plain(&first.alternative.basis)
        );
    }
    for row in &review.versions {
        show(row);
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
    if review.thread != request.thread || review.group != request.group {
        eprintln!("This comparison belongs to different work. Compare the versions again.");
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
