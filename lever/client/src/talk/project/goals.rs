mod status;

use super::{ClientRequest, Connection, Ended, Reply, Result, plain, refused, resolve, retry_key};
use crate::commands::pending_stop_notice;
use crate::sys::local_date;
use crowbar_protocol::lever::{
    ChangeGoal, ForkMessage, ForkPoint, GOAL_VERSION, GoalChange, GoalContinuationState, GoalRevision, GoalState,
    GoalStatus, GoalWork, LaunchThread, ProjectAssignment, ProjectGoals, ProjectQueue, goal_link, message_link,
    order_goals, unmatched_helper_notice,
};

#[derive(Debug, PartialEq)]
pub(crate) struct GoalCommand {
    project: String,
    action: Action,
}

#[derive(Debug, PartialEq)]
enum Action {
    Read(Option<String>),
    Work {
        work: GoalWork,
        delegate: Option<String>,
        message: String,
        key: Option<String>,
    },
    Change {
        thread: Option<String>,
        change: GoalChange,
        key: Option<String>,
    },
}

const USAGE: &str = "Use project PROJECT --status for goal IDs, revisions and the latest turn you started. To add a goal use --add-goal TEXT --from THREAD TURN.";

fn number(value: &str) -> Option<u64> {
    value.parse().ok().filter(|n| (1..=i64::MAX as u64).contains(n))
}

fn named(value: &str) -> bool {
    !value.is_empty() && !value.starts_with('-') && value.trim() == value && !value.contains(char::is_control)
}

#[derive(Default)]
struct Options {
    key: Option<String>,
    done_when: Option<String>,
    stop_when: Option<String>,
}

fn options(mut args: &[String], wording: bool) -> Option<Options> {
    let mut options = Options::default();
    while let [flag, value, rest @ ..] = args {
        match flag.as_str() {
            "--key" if options.key.is_none() && value.len() == 32 && value.bytes().all(|b| b.is_ascii_hexdigit()) => {
                options.key = Some(value.clone());
            }
            "--done-when" if wording && options.done_when.is_none() => options.done_when = Some(value.clone()),
            "--stop-when" if wording && options.stop_when.is_none() => options.stop_when = Some(value.clone()),
            _ => return None,
        }
        args = rest;
    }
    args.is_empty().then_some(options)
}

fn action(args: &[String]) -> Option<Action> {
    match args {
        [flag] if flag == "--status" => Some(Action::Read(None)),
        [flag, goal] if flag == "--goal-history" && named(goal) => Some(Action::Read(Some(goal.clone()))),
        [flag, text, from, thread, turn, rest @ ..]
            if flag == "--add-goal" && !text.trim().is_empty() && from == "--from" && named(thread) =>
        {
            let opts = options(rest, true)?;
            Some(Action::Change {
                thread: Some(thread.clone()),
                change: GoalChange::Add {
                    turn: number(turn)?,
                    text: text.clone(),
                    done_when: opts.done_when,
                    stop_when: opts.stop_when,
                },
                key: opts.key,
            })
        }
        [flag, goal, expect, revision, rest @ ..] if named(goal) && expect == "--expect" => {
            let expected_revision = number(revision)?;
            let goal = goal.clone();
            let (change, key) = match flag.as_str() {
                "--for-goal" => {
                    let (message, tail) = rest.split_last()?;
                    if message.trim().is_empty() || message.starts_with("--") {
                        return None;
                    }
                    let mut key = None;
                    let mut delegate = None;
                    let mut tail = tail;
                    while let [option, value, rest @ ..] = tail {
                        match option.as_str() {
                            "--key" if key.is_none() && named(value) && value.len() <= 128 => key = Some(value.clone()),
                            "--delegate" if delegate.is_none() && named(value) => delegate = Some(value.clone()),
                            _ => return None,
                        }
                        tail = rest;
                    }
                    if !tail.is_empty() {
                        return None;
                    }
                    return Some(Action::Work {
                        work: GoalWork {
                            goal,
                            expected_revision,
                        },
                        message: message.clone(),
                        delegate,
                        key,
                    });
                }
                "--stop-goal" => (
                    GoalChange::Stop {
                        goal,
                        expected_revision,
                    },
                    options(rest, false)?.key,
                ),
                "--resume-goal" => (
                    GoalChange::Resume {
                        goal,
                        expected_revision,
                    },
                    options(rest, false)?.key,
                ),
                "--edit-goal" | "--correct-goal" => {
                    let (text, tail) = rest.split_first()?;
                    if text.trim().is_empty() {
                        return None;
                    }
                    let opts = options(tail, true)?;
                    let change = if flag == "--correct-goal" {
                        GoalChange::Correct {
                            goal,
                            expected_revision,
                            text: text.clone(),
                            done_when: opts.done_when,
                            stop_when: opts.stop_when,
                        }
                    } else {
                        GoalChange::Edit {
                            goal,
                            expected_revision,
                            text: text.clone(),
                            done_when: opts.done_when,
                            stop_when: opts.stop_when,
                        }
                    };
                    (change, opts.key)
                }
                "--finish-goal" => (
                    GoalChange::Finish {
                        goal,
                        expected_revision,
                    },
                    options(rest, false)?.key,
                ),
                "--reopen-goal" => (
                    GoalChange::Reopen {
                        goal,
                        expected_revision,
                    },
                    options(rest, false)?.key,
                ),
                _ => return None,
            };
            Some(Action::Change {
                thread: None,
                change,
                key,
            })
        }
        _ => None,
    }
}

pub(crate) fn parse(project: &str, args: &[String]) -> std::result::Result<Option<GoalCommand>, String> {
    if !matches!(
        args.first().map(String::as_str),
        Some(
            "--status"
                | "--goal-history"
                | "--add-goal"
                | "--edit-goal"
                | "--correct-goal"
                | "--finish-goal"
                | "--reopen-goal"
                | "--for-goal"
                | "--stop-goal"
                | "--resume-goal"
        )
    ) {
        return Ok(None);
    }
    let action = action(args).ok_or_else(|| USAGE.to_owned())?;
    Ok(Some(GoalCommand {
        project: project.to_owned(),
        action,
    }))
}

fn link(thread: &str, turn: u64) -> String {
    message_link(
        thread,
        ForkPoint {
            turn,
            message: ForkMessage::Message,
        },
    )
    .unwrap_or_default()
}

fn assignment(task: &ProjectAssignment) {
    if task.purpose.is_some() {
        print!("{}  ", plain(&task.task));
    }
    println!("{}", plain(&task.label()));
}

fn show(thread: &str, goal: &GoalRevision, current: bool, status: Option<&GoalStatus>, queue: Option<&ProjectQueue>) {
    println!(
        "\n{}  {}  Revision {}",
        goal.state.label(),
        plain(&goal.goal),
        goal.revision
    );
    println!("{}", plain(&goal.text));
    if let Some(status) = status {
        status::show(thread, status, queue, &goal.goal);
    }
    if current {
        if let Some(queue) = queue {
            for task in queue.for_goal(Some(&goal.goal)) {
                if !status.is_some_and(|s| s.tasks.iter().any(|detail| detail.id == task.task)) {
                    assignment(task);
                }
            }
        }
        println!(
            "History  --goal-history {}  {}",
            plain(&goal.goal),
            goal_link(thread, &goal.goal).unwrap_or_default()
        );
        for source in &goal.pending_stops {
            println!("{}", pending_stop_notice(source));
        }
        match goal.state {
            GoalState::Open => {
                println!(
                    "Message  --for-goal {} --expect {} MESSAGE",
                    plain(&goal.goal),
                    goal.revision
                );
                println!(
                    "Correct  --correct-goal {} --expect {} TEXT",
                    plain(&goal.goal),
                    goal.revision
                );
                println!("Stop scope  {}", goal.stop_scope());
                println!(
                    "Stop this goal  --stop-goal {} --expect {}",
                    plain(&goal.goal),
                    goal.revision
                );
            }
            GoalState::Stopped => {
                println!(
                    "Resume for new work  --resume-goal {} --expect {}",
                    plain(&goal.goal),
                    goal.revision
                );
                println!("Resume starts nothing. Earlier waits and reports stay held.");
            }
            _ => {}
        }
    }
    if let Some(done) = &goal.done_when {
        println!("Done when  {}", plain(done));
    }
    if let Some(stop) = &goal.stop_when {
        println!("Stop when  {}", plain(stop));
    }
    if current
        && goal.routes.is_empty()
        && goal.continuations.is_empty()
        && status.is_none_or(|row| row.integration.is_none())
        && goal.scope.is_none()
        && goal.state == GoalState::Open
    {
        println!("No message or assignment sent for this goal.");
    }
    for work in &goal.continuations {
        let id = work.wait.as_ref().or(work.task.as_ref()).map_or("Work", String::as_str);
        println!("{}  {}", plain(id), plain(&work.label()));
        let link = work.link().unwrap_or_default();
        if let Some(turn) = work.return_turn {
            println!("Return  Turn {turn}  {link}");
        } else {
            println!("Request  Turn {}  {link}", work.source_turn);
            if work.state == GoalContinuationState::Held
                && let Some(wait) = &work.wait
            {
                println!("End this wait  crowbar-agent end-wait {}", plain(wait));
            }
        }
    }
    if goal.earlier_continuations {
        println!("Check Waiting and Tasks for more work on this goal.");
    }
    for route in &goal.routes {
        let target = route.link().unwrap_or_default();
        let task = route.task.as_deref().unwrap_or("Message");
        println!(
            "{}  Revision {}  {}  {target}",
            plain(task),
            route.revision,
            plain(&route.label())
        );
    }
    if goal.earlier_routes {
        println!("Showing the latest destinations. Check assignments in the conversation for earlier work.");
    }
    if let Some(turn) = goal.changed_turn.filter(|n| *n != goal.turn) {
        println!("Requested in turn {turn}  {}", link(thread, turn));
    }
    println!("Source  Turn {}  {}", goal.turn, link(thread, goal.turn));
    println!("{}", plain(&goal.source));
    println!(
        "{}  ·  {}  ·  {}",
        goal.change.label(),
        goal.actor.label(),
        local_date(goal.changed)
    );
}

fn project_summary(page: &crowbar_protocol::lever::GoalPage, empty: bool) {
    println!(
        "Conversation  {}  {}",
        plain(&page.thread),
        if page.idle { "Idle" } else { "Busy" }
    );
    if let Some(queue) = &page.capacity {
        println!("{}", queue.summary());
        for task in queue.for_goal(None) {
            assignment(task);
        }
        if queue.omitted() > 0 {
            println!(
                "{} more in the project. Check tasks in their parent threads.",
                queue.omitted()
            );
        }
    }
    if let Some(source) = &page.latest {
        println!(
            "Latest turn you started  Turn {}  {}{}",
            source.turn,
            plain(&source.message),
            if source.shortened { "…" } else { "" }
        );
    }
    if empty {
        println!("No goals yet.");
    } else {
        println!("Stop covers work sent for that goal and the tasks still attached to it. Other work continues.");
        println!("Actions may already have taken effect. Check the results before starting again.");
        println!("Correct replaces instructions and stops earlier work on that goal. It sends no message.");
    }
    if let Some(notice) = unmatched_helper_notice(page.unmatched_helpers) {
        println!("{notice}");
    }
    if page.session_jobs {
        println!("Scheduled jobs continue. Stop thread ends them.");
    }
}

fn read(lever: &mut Connection, mut query: ProjectGoals) -> Result<Ended> {
    let mut goals = Vec::new();
    let mut retried = false;
    let mut capacity = None;
    let mut status = std::collections::BTreeMap::new();
    loop {
        let reply = lever.request(&ClientRequest::ProjectGoals(query.clone()))?;
        let Reply::ProjectGoals(mut page) = reply else {
            refused(&reply);
            return Ok(Ended::Failed);
        };
        if page.version != GOAL_VERSION
            || page.project != query.project
            || page.thread != query.thread
            || page.goal != query.goal
            || page.next.is_some_and(|next| next <= query.after.unwrap_or_default())
        {
            eprintln!("The project conversation changed. Check its status again.");
            return Ok(Ended::Failed);
        }
        if query.goal.is_none() {
            if query.after.is_some() && page.capacity != capacity {
                if retried {
                    eprintln!("Project work changed while reading its status. Check the project again.");
                    return Ok(Ended::Failed);
                }
                retried = true;
                query.after = None;
                goals.clear();
                status.clear();
                continue;
            }
            goals.append(&mut page.goals);
            status.append(&mut page.status);
            if page.next.is_none() {
                project_summary(&page, goals.is_empty());
                order_goals(&mut goals, &status);
                for goal in &goals {
                    show(
                        &page.thread,
                        goal,
                        true,
                        status.get(&goal.goal),
                        page.capacity.as_deref(),
                    );
                    if let Some(row) = status.get(&goal.goal) {
                        crate::integration::status(lever, &page.project, &page.thread, goal, row)?;
                    }
                }
            }
            capacity = page.capacity;
        } else {
            for goal in &page.goals {
                show(&page.thread, goal, false, None, None);
            }
        }
        if page.next.is_none() {
            return Ok(Ended::Done);
        }
        query.after = page.next;
    }
}

pub(crate) fn execute(lever: &mut Connection, command: &GoalCommand) -> Result<Ended> {
    if let Action::Work {
        work,
        message,
        key,
        delegate,
    } = &command.action
    {
        let options = LaunchThread {
            project: Some(command.project.clone()),
            message: Some(message.clone()),
            request_id: key.clone(),
            ..LaunchThread::default()
        };
        return super::open_for(lever, options, Some(work.clone()), delegate.clone());
    }
    let Some((project, row)) = resolve(lever, &command.project)? else {
        return Ok(Ended::Failed);
    };
    let Some(row) = row else {
        if command.action == Action::Read(None) {
            println!(
                "Project  {}  {}\nNo project conversation or goals yet.",
                plain(&project.name),
                plain(&project.id)
            );
            return Ok(Ended::Done);
        }
        eprintln!("This project has no conversation. Open it and send a message first.");
        return Ok(Ended::Failed);
    };
    if row.archived {
        eprintln!("Restore the project conversation in the drawer to check its goals.");
        return Ok(Ended::Failed);
    }
    match &command.action {
        Action::Work { .. } => unreachable!(),
        Action::Read(goal) => {
            println!("Project  {}  {}", plain(&project.name), plain(&project.id));
            read(
                lever,
                ProjectGoals {
                    version: GOAL_VERSION,
                    project: project.id,
                    thread: row.thread,
                    goal: goal.clone(),
                    source_turn: None,
                    after: None,
                    request: None,
                },
            )
        }
        Action::Change { thread, change, key } => {
            if thread.as_ref().is_some_and(|source| source != &row.thread) {
                eprintln!("That message is outside the project conversation. Check --status for the thread and turn.");
                return Ok(Ended::Failed);
            }
            let key = match key {
                Some(key) => key.clone(),
                None => retry_key()?,
            };
            eprintln!("To retry this change, use the same command with --key {key}");
            let reply = lever.request(&ClientRequest::ChangeGoal(Box::new(ChangeGoal {
                version: GOAL_VERSION,
                project: project.id.clone(),
                thread: row.thread.clone(),
                key: key.clone(),
                change: change.clone(),
            })))?;
            let Reply::GoalChanged(saved) = reply else {
                refused(&reply);
                return Ok(Ended::Failed);
            };
            if saved.version != GOAL_VERSION
                || saved.project != project.id
                || saved.thread != row.thread
                || saved.key != key
            {
                eprintln!("Could not confirm the change. Check the project’s goals with --status.");
                return Ok(Ended::Failed);
            }
            if saved.replayed {
                eprintln!("Already saved. This is the original receipt. Use --status for current goals.");
            }
            show(&row.thread, &saved.goal, false, None, None);
            for source in &saved.pending_stops {
                println!("{}", pending_stop_notice(source));
            }
            if matches!(change, GoalChange::Stop { .. } | GoalChange::Correct { .. })
                && let Some(notice) = unmatched_helper_notice(saved.unmatched_helpers)
            {
                println!("{notice}");
            }
            if !saved.replayed {
                match change {
                    GoalChange::Correct { .. } => println!(
                        "Lever asked earlier work on this goal to stop. Nothing restarted. Check what already took effect before sending another message."
                    ),
                    GoalChange::Stop { .. } => println!(
                        "Stopped this goal. Other work continues. Actions may already have taken effect. Check the results before starting again."
                    ),
                    GoalChange::Resume { .. } => {
                        println!("Open for new work. Nothing restarted. Earlier waits and reports stay held.");
                    }
                    _ => {}
                }
            }
            Ok(Ended::Done)
        }
    }
}
