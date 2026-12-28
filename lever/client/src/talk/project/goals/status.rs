use super::{ForkMessage, ForkPoint, message_link, plain};
use crowbar_protocol::lever::GoalStatus;

fn location(thread: &str, turn: u64, reply: bool) -> String {
    let message = if reply {
        ForkMessage::Reply
    } else {
        ForkMessage::Message
    };
    message_link(thread, ForkPoint { turn, message }).unwrap_or_else(|| format!("{} · Turn {turn}", plain(thread)))
}

pub(super) fn show(status: &GoalStatus) {
    println!("{}  {}", status.kind.label(), plain(&status.next));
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
    } else if status.integration.is_none() {
        println!("No result saved.");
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
    for task in &status.tasks {
        println!(
            "Task  {}  ·  {}  ·  Group {}  {}",
            plain(&task.id),
            plain(task.state.as_str()),
            plain(&task.group),
            location(&task.thread, task.turn, false)
        );
        if let Some(purpose) = &task.purpose {
            println!("  {}", plain(purpose));
        }
        if let Some(child) = &task.child {
            println!("  Assignment  {}", location(&child.thread, child.turn, false));
        }
        if let Some(copy) = &task.copy {
            println!("  Copy  {}", plain(copy));
            if status.integration.is_none() {
                println!("  Proposed in a copy. Review its changes before applying them.");
            }
        }
        if let Some(reason) = &task.waiting {
            println!("  {}", plain(reason));
        }
    }
    if status.more_tasks {
        println!("More tasks in the project conversation.");
    }
}
