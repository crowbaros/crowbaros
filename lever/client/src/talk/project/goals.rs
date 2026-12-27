use super::{ClientRequest, Connection, Ended, Reply, Result, plain, refused, resolve, retry_key};
use crate::sys::local_date;
use crowbar_protocol::lever::{
    ChangeGoal, ForkMessage, ForkPoint, GOAL_VERSION, GoalChange, GoalRevision, ProjectGoals, message_link,
};

#[derive(Debug, PartialEq)]
pub(crate) struct GoalCommand {
    project: String,
    action: Action,
}

#[derive(Debug, PartialEq)]
enum Action {
    Read(Option<String>),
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
                "--edit-goal" => {
                    let (text, tail) = rest.split_first()?;
                    if text.trim().is_empty() {
                        return None;
                    }
                    let opts = options(tail, true)?;
                    (
                        GoalChange::Edit {
                            goal,
                            expected_revision,
                            text: text.clone(),
                            done_when: opts.done_when,
                            stop_when: opts.stop_when,
                        },
                        opts.key,
                    )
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
        Some("--status" | "--goal-history" | "--add-goal" | "--edit-goal" | "--finish-goal" | "--reopen-goal")
    ) {
        return Ok(None);
    }
    let action = action(args).ok_or_else(|| USAGE.to_owned())?;
    Ok(Some(GoalCommand {
        project: project.to_owned(),
        action,
    }))
}

fn show(thread: &str, goal: &GoalRevision) {
    println!(
        "\n{}  {}  Revision {}",
        goal.state.label(),
        plain(&goal.goal),
        goal.revision
    );
    println!("{}", plain(&goal.text));
    if let Some(done) = &goal.done_when {
        println!("Done when  {}", plain(done));
    }
    if let Some(stop) = &goal.stop_when {
        println!("Stop when  {}", plain(stop));
    }
    let point = ForkPoint {
        turn: goal.turn,
        message: ForkMessage::Message,
    };
    let link = message_link(thread, point).unwrap_or_default();
    println!("Source  Turn {}  {link}", goal.turn);
    println!("{}", plain(&goal.source));
    println!(
        "{}  ·  {}  ·  {}",
        goal.change.label(),
        goal.actor.label(),
        local_date(goal.changed)
    );
}

fn read(lever: &mut Connection, mut query: ProjectGoals) -> Result<Ended> {
    loop {
        let reply = lever.request(&ClientRequest::ProjectGoals(query.clone()))?;
        let Reply::ProjectGoals(page) = reply else {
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
        if query.after.is_none() && query.goal.is_none() {
            println!(
                "Conversation  {}  {}",
                plain(&page.thread),
                if page.idle { "Idle" } else { "Busy" }
            );
            if let Some(source) = page.latest {
                println!(
                    "Latest turn you started  Turn {}  {}{}",
                    source.turn,
                    plain(&source.message),
                    if source.shortened { "…" } else { "" }
                );
            }
            if page.goals.is_empty() {
                println!("No goals yet.");
            }
        }
        for goal in &page.goals {
            show(&page.thread, goal);
        }
        if page.next.is_none() {
            return Ok(Ended::Done);
        }
        query.after = page.next;
    }
}

pub(crate) fn execute(lever: &mut Connection, command: &GoalCommand) -> Result<Ended> {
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
            show(&row.thread, &saved.goal);
            Ok(Ended::Done)
        }
    }
}
