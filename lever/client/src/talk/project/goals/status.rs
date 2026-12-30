use super::{ForkMessage, ForkPoint, message_link, plain};
use crowbar_protocol::lever::{FleetTaskState, GoalRevision, GoalStatus};

fn location(thread: &str, turn: u64, reply: bool) -> String {
    let message = if reply {
        ForkMessage::Reply
    } else {
        ForkMessage::Message
    };
    message_link(thread, ForkPoint { turn, message }).unwrap_or_else(|| format!("{} · Turn {turn}", plain(thread)))
}

pub(super) fn show(thread: &str, status: &GoalStatus, queue: Option<&super::ProjectQueue>, goal: &GoalRevision) {
    println!("{}  {}", status.kind.label(), plain(&status.next));
    if let Some(turn) = status.instruction_turn {
        println!("Your latest message  {}", location(thread, turn, false));
    }
    for request in &status.requests {
        let label = if request.share { "Share request" } else { "Request" };
        println!(
            "{label}  {}  {}",
            plain(&request.request),
            location(&request.thread, request.turn, false)
        );
    }
    for ask in &status.desktop_asks {
        println!(
            "Desktop ask  {}  {}",
            plain(&ask.id),
            location(&ask.thread, ask.turn, false)
        );
    }
    for decision in &status.decisions {
        println!(
            "Answered request  {}  {}",
            plain(&decision.request),
            location(&decision.thread, decision.turn, false)
        );
    }
    if let Some(result) = &status.result {
        println!(
            "Result  {}  ·  Revision {}  ·  {}  {}",
            plain(result.summary()),
            result.revision,
            plain(result.state.as_str()),
            location(&result.thread, result.turn, result.has_answer()),
        );
        if let Some(task) = &result.task {
            println!("From task  {}", plain(task));
        }
    } else if status.integration.is_none()
        && !status
            .tasks
            .iter()
            .any(|t| t.paired.as_ref().is_some_and(|p| p.excerpt.is_some()))
    {
        println!("No result saved.");
    }
    for entry in &status.evidence {
        println!(
            "Evidence  {}  ·  Goal revision {}  {}",
            plain(&entry.label()),
            entry.revision,
            location(&entry.thread, entry.turn, false)
        );
    }
    if status.earlier_evidence {
        println!("Earlier evidence in the project conversation.");
    }
    if let Some(change) = &status.changes {
        println!(
            "Changes  {}  {}",
            change.label(),
            location(&change.thread, change.turn, false)
        );
    }
    if let Some(check) = &status.check {
        println!(
            "Check  {}  {}  {}",
            plain(&check.id),
            check.label(),
            location(&check.thread, check.turn, false)
        );
    }
    if let Some(wait) = &status.wait {
        println!(
            "Wait  {}  {}  {}  {}",
            plain(&wait.id),
            if wait.held { "On hold" } else { "Active" },
            plain(&wait.what),
            location(&wait.thread, wait.turn, false)
        );
    }
    for group in &status.version_groups {
        println!(
            "Compare versions  crowbar-agent versions {} {}",
            plain(&group.thread),
            plain(&group.group)
        );
    }
    if status.more_version_groups {
        println!("{}", GoalStatus::MORE_VERSION_GROUPS);
    }
    for task in &status.tasks {
        let assigned = queue.and_then(|q| q.for_goal(Some(&goal.goal)).find(|a| a.task == task.id));
        let source = location(&task.thread, task.turn, false);
        if let Some(paired) = &task.paired {
            let state = paired.view.status();
            println!(
                "Task  {}  ·  {}  ·  Group {}  {source}",
                plain(&task.id),
                state.map_or("Status unavailable", |s| s.label()),
                plain(&task.group)
            );
            if let Some(reason) = &task.waiting {
                println!("  {}", plain(reason));
            }
            for line in paired.details(goal.revision) {
                println!("  {}", plain(&line));
            }
            if let Some(state) = state
                && !state.ended()
            {
                if paired.offer_group_stop(goal.revision) {
                    println!(
                        "  crowbar-agent stop-group {} {}",
                        plain(&task.thread),
                        plain(&task.group)
                    );
                    if state == FleetTaskState::Unsent {
                        continue;
                    }
                }
                if let Some(advice) = crate::render::handoff_advice(&paired.view) {
                    println!("  {advice}");
                }
                let linked = paired.can_contact(goal.revision);
                if linked && state == FleetTaskState::Unconfirmed && !paired.check_only(goal.revision) {
                    println!("{}", crate::render::goal_delivery_advice(&task.thread, &task.id));
                    continue;
                }
                let operation = if !paired.independent()
                    && !paired.start_blocked(goal.revision)
                    && state == FleetTaskState::Question
                {
                    "decide"
                } else if linked && paired.check_only(goal.revision) {
                    "receipt"
                } else {
                    "sync"
                };
                println!(
                    "  crowbar-agent fleet {operation} {} {} IP:PORT",
                    plain(&task.thread),
                    plain(&task.id)
                );
            }
            continue;
        }
        if let Some(assignment) = assigned {
            super::assignment(assignment);
            println!("  Group {}  {source}", plain(&task.group));
        } else {
            println!(
                "Task  {}  ·  {}  ·  Group {}  {source}",
                plain(&task.id),
                plain(task.state.as_str()),
                plain(&task.group)
            );
            if let Some(purpose) = &task.purpose {
                println!("  {}", plain(purpose));
            }
        }
        if let Some(child) = &task.child {
            println!("  Assignment  {}", location(&child.thread, child.turn, false));
        }
        if let Some(copy) = &task.copy {
            println!("  Copy  {}", plain(copy));
        }
        if let Some(version) = &task.version {
            println!("  {}", version.label(goal));
        }
        if assigned.is_none()
            && let Some(reason) = &task.waiting
        {
            println!("  {}", plain(reason));
        }
    }
    if status.integration.is_none() {
        for copy in status.proposed_copies() {
            println!("  Proposed in copy  {}", plain(copy));
        }
    }
    if status.more_tasks {
        println!("{}", GoalStatus::MORE_TASKS);
    }
}
