use crate::connection::{Connection, plain};
use crate::ended::Ended;
use crate::render::refused;
use crowbar_protocol::lever::{
    ClientRequest, CopyChange, GOAL_INTEGRATION_LIMITS, GoalRevision, GoalStatus, GoalTask, GoalWork,
    INTEGRATION_LIMITS, IntegrateCopies, IntegrationAction as Action, IntegrationGoal, IntegrationPreview,
    IntegrationReceipt, IntegrationResult, IntegrationSource, IntegrationState, ProjectScriptStatus, Reply,
};
use std::io::Result;

fn named(text: &str) -> bool {
    !text.trim().is_empty() && !text.starts_with('-') && !text.contains(char::is_control)
}

fn selection(copies: &[String], mut rest: &[String]) -> Option<Action> {
    if !(1..=3).contains(&copies.len()) {
        return None;
    }
    let copies = copies.to_vec();
    let mut selected = Vec::new();
    while let [flag, id, tail @ ..] = rest {
        if flag != "--keep" || !named(id) {
            break;
        }
        selected.push(id.clone());
        rest = tail;
    }
    match rest {
        [] if selected.is_empty() => Some(Action::Compare { copies }),
        [] => Some(Action::Preview { copies, selected }),
        [flag, preview] if flag == "--apply" && !selected.is_empty() && named(preview) => Some(Action::Apply {
            copies,
            selected,
            preview: preview.clone(),
        }),
        _ => None,
    }
}

pub(crate) fn parse(name: &str, args: &[String]) -> Option<IntegrateCopies> {
    let (project, rest) = args.split_first()?;
    if !named(project) {
        return None;
    }
    let (items, flags) = rest.split_at(rest.iter().take_while(|arg| named(arg)).count());
    let (goal, flags) = match flags {
        [flag, id, expect, revision, tail @ ..] if flag == "--for-goal" && named(id) && expect == "--expect" => {
            let expected_revision = revision.parse().ok().filter(|n| (1..=i64::MAX as u64).contains(n))?;
            (
                Some(GoalWork {
                    goal: id.clone(),
                    expected_revision,
                }),
                tail,
            )
        }
        _ => (None, flags),
    };
    let action = match (name, items, flags) {
        ("integrate", copies, flags) => selection(copies, flags)?,
        ("integrations", [], []) if goal.is_none() => Action::History { before: None },
        ("integrations", [], [flag, point]) if goal.is_none() && flag == "--before" && named(point) => {
            Action::History {
                before: Some(point.clone()),
            }
        }
        ("integration", [point], []) => Action::Review { point: point.clone() },
        ("integration", [point], [flag, preview]) if flag == "--recover" && named(preview) => Action::Recover {
            point: point.clone(),
            preview: preview.clone(),
        },
        ("integration", [point], [flag, script, option, revision])
            if flag == "--check" && option == "--revision" && named(script) && named(revision) =>
        {
            Action::Check {
                point: point.clone(),
                script: script.clone(),
                revision: revision.clone(),
            }
        }
        _ => return None,
    };
    Some(IntegrateCopies {
        project: project.clone(),
        goal,
        action,
    })
}

fn instructions(goal: &IntegrationGoal) {
    println!("{}  {}", plain(&goal.label()), plain(&goal.text));
    if let Some(done) = &goal.done_when {
        println!("Done when  {}", plain(done));
    }
    if let Some(stop) = &goal.stop_when {
        println!("Stop when  {}", plain(stop));
    }
    println!("{GOAL_INTEGRATION_LIMITS}");
}

fn proposed(goal: Option<&IntegrationGoal>) {
    if let Some(goal) = goal {
        println!("Proposed in copies · the project is unchanged.");
        instructions(goal);
    }
}

fn source(row: &IntegrationSource) {
    println!("Copy {}  {}", plain(&row.copy), plain(&row.folder.path));
    if let Some(version) = &row.version {
        println!("  {}", plain(&version.label()));
        println!("  Chosen files  {}", plain(&version.chosen.revision));
        println!("  Common starting files  {}", plain(&version.basis));
        println!("  Comparison source  {}", plain(&row.revision));
    } else {
        println!("  Version {}", plain(&row.revision));
    }
    if let Some(basis) = &row.basis {
        println!("  {}", plain(basis));
    }
    if let Some(thread) = &row.thread {
        println!("  Thread {}", plain(thread));
    }
    if let Some(task) = &row.task {
        println!("  Task {}", plain(task));
    }
}

fn change(row: &CopyChange) {
    println!("\n{}  {}  {}", plain(&row.id), plain(&row.copy), plain(&row.heading()));
    if let Some(reason) = row.blocked.as_ref().or(row.needs_person.as_ref()) {
        println!("  {}", plain(reason));
    }
    println!("{}", plain(&row.detail));
}

fn limits(acts: u32) {
    println!("\n{INTEGRATION_LIMITS}");
    if acts > 0 {
        println!("The source threads also used {acts} commands or other tools. Effects outside these files stay.");
    }
}

fn preview(view: &IntegrationPreview, flag: &str) -> bool {
    println!("\nDestination  {}", plain(&view.destination.path));
    let mut blocked = false;
    for file in &view.files {
        println!("\n{}", plain(&file.path));
        if let Some(why) = &file.conflict {
            println!("Conflict  {}", plain(why));
            blocked = true;
        } else if file.unchanged {
            println!("Already in place.");
        } else {
            println!("{}", plain(&file.detail));
        }
    }
    if blocked {
        println!("Nothing will change. Resolve the conflicts and review again.");
    } else if let Some(digest) = &view.digest {
        println!("To confirm, repeat this command with {flag} {}", plain(digest));
    } else {
        println!("No files to change.");
    }
    !blocked
}

fn receipt(row: &IntegrationReceipt, full: bool, inspected: Option<(bool, bool)>) {
    let outcome = inspected.map_or_else(
        || row.outcome(),
        |(current, check)| row.destination_outcome(current, check),
    );
    let recorded = if !full && inspected.is_none() && row.goal.is_some() {
        "Recorded · "
    } else {
        ""
    };
    println!("\n{}  {recorded}{outcome}", plain(&row.point));
    if let Some(goal) = &row.goal {
        if full {
            instructions(goal);
        } else {
            println!("{}", plain(&goal.label()));
        }
    }
    println!("Project {}  {}", plain(&row.project), plain(&row.destination.path));
    println!("Selected version  {}", plain(&row.destination_revision));
    for from in &row.sources {
        source(from);
    }
    if let Some(parent) = &row.parent {
        println!("Parent thread {}", plain(parent));
    }
    if let Some(check) = &row.check {
        println!(
            "Check {}  {}  {}  {}",
            plain(&check.script),
            plain(&check.run),
            check.status.label(),
            plain(&check.revision)
        );
        if let Some(revision) = check.goal_revision {
            println!("Checked for goal revision {revision}");
        }
    }
    if full {
        for earlier in &row.earlier_checks {
            println!(
                "Earlier check  {}  {}  {}",
                plain(&earlier.script),
                plain(&earlier.run),
                earlier.status.label()
            );
        }
        for edit in &row.selected {
            change(edit);
        }
        for path in &row.written {
            println!("Applied  {}", plain(path));
        }
        for path in &row.restored {
            println!("Restored  {}", plain(path));
        }
    }
    if full || row.kept_notice().is_some() {
        for path in &row.left {
            println!("Left for review  {}", plain(path));
        }
    }
    if let Some(notice) = row.kept_notice() {
        println!("{notice}");
    }
    if full {
        limits(row.other_acts);
    }
}

fn show(result: &IntegrationResult) -> Ended {
    match result {
        IntegrationResult::Compared(view) => {
            proposed(view.goal.as_deref());
            println!("Destination  {}", plain(&view.destination.path));
            for row in &view.sources {
                source(row);
            }
            for row in &view.changes {
                change(row);
            }
            if view.incomplete {
                println!("Some files could not be compared. They stay in the copies.");
            }
            limits(view.other_acts);
            if view.changes.is_empty() {
                println!("No changes to choose.");
            } else {
                println!("To preview, repeat this command with --keep CHANGE for each change to bring back.");
            }
        }
        IntegrationResult::Preview(view) => {
            proposed(view.goal.as_deref());
            for from in &view.sources {
                source(from);
            }
            limits(view.other_acts);
            if !preview(view, "--apply") {
                return Ended::Refused;
            }
        }
        IntegrationResult::Receipt(row) => {
            receipt(row, true, None);
            println!(
                "Review with crowbar-agent integration {} {}",
                plain(&row.project),
                plain(&row.point)
            );
            if matches!(row.state, IntegrationState::Interrupted | IntegrationState::Unchanged) {
                return Ended::Failed;
            }
        }
        IntegrationResult::History { receipts, before } => {
            if receipts.is_empty() {
                println!("No saved results for this project.");
            }
            for row in receipts {
                receipt(row, false, None);
            }
            if let Some(point) = before {
                println!("For earlier results, repeat with --before {}", plain(point));
            }
        }
        IntegrationResult::Inspection {
            receipt: row,
            current,
            check_current,
            ..
        } => {
            receipt(row, false, Some((*current, *check_current)));
        }
        IntegrationResult::Review {
            receipt: row,
            recovery,
            current,
            check_current,
            revision,
            checks,
            ..
        } => {
            receipt(row, true, Some((*current, *check_current)));
            if !current && row.state == IntegrationState::Applied {
                println!("The destination changed. Earlier checks describe only the saved result.");
            } else if *current && row.check.is_some() && !check_current {
                println!("The last check cannot confirm the current project files and action.");
            }
            let scope = row.goal.as_ref().map_or_else(String::new, |goal| {
                format!("--for-goal {} --expect {} ", plain(&goal.goal), goal.current_revision)
            });
            for script in checks {
                println!(
                    "\n{}  {}\n  {scope}--check {} --revision {}",
                    plain(&script.name),
                    plain(&script.command),
                    plain(&script.id),
                    plain(revision)
                );
            }
            if !checks.is_empty() {
                println!("A check runs a shell command. Its effects can reach outside the project.");
            }
            if !row.state.resolved() {
                println!("\nRecovery preview");
                preview(recovery, "--recover");
            }
        }
    }
    Ended::Done
}

fn inspect(
    lever: &mut Connection,
    project: &str,
    point: &str,
    goal: &GoalWork,
    tasks: &[GoalTask],
    matches: impl FnOnce(&IntegrationReceipt, &IntegrationGoal) -> bool,
) -> Result<()> {
    let reply = lever.request(&ClientRequest::IntegrateCopies(IntegrateCopies {
        project: project.to_owned(),
        goal: Some(goal.clone()),
        action: Action::Inspect {
            point: point.to_owned(),
        },
    }))?;
    if let Reply::CopyIntegration(view) = reply
        && let IntegrationResult::Inspection {
            receipt,
            current,
            check_current,
            verified,
        } = *view
        && receipt.project == project
        && receipt.point == point
        && let Some(link) = &receipt.goal
        && link.work() == *goal
        && matches(&receipt, link)
        && verified == receipt.verified(current, check_current)
    {
        println!(
            "Destination  {}  {}",
            plain(&receipt.destination.path),
            receipt.destination_outcome(current, check_current)
        );
        for source in &receipt.sources {
            println!("  From copy  {}", plain(&source.copy));
            if let Some(version) = &source.version {
                println!("  {}", plain(&version.label()));
            }
        }
        for label in receipt.other_copy_labels(tasks) {
            println!("  {}", plain(&label));
        }
        for copy in receipt.proposed_copies(tasks) {
            println!("  Proposed in copy  {}", plain(copy));
        }
        if let Some(check) = &receipt.check {
            println!(
                "  Project check  {}  {}  {}  {}",
                plain(&check.name),
                plain(&check.script),
                plain(&check.run),
                check.status.label()
            );
            if let Some(revision) = check.goal_revision {
                println!("  Checked for goal revision {revision}");
            }
        }
        if !receipt.left.is_empty() {
            println!("  Left for review  {}", receipt.left.len());
        }
    } else {
        println!("Couldn’t verify this destination. Check the goal and saved result again.");
    }
    println!("Review  crowbar-agent integration {} {}", plain(project), plain(point));
    println!("{GOAL_INTEGRATION_LIMITS}");
    Ok(())
}

pub(crate) fn status(
    lever: &mut Connection,
    project: &str,
    thread: &str,
    goal: &GoalRevision,
    status: &GoalStatus,
) -> Result<()> {
    let Some(saved) = &status.integration else {
        return Ok(());
    };
    println!(
        "Recovery point  {}  ·  Selected for revision {}",
        plain(&saved.point),
        saved.revision
    );
    let work = GoalWork {
        goal: goal.goal.clone(),
        expected_revision: goal.revision,
    };
    inspect(lever, project, &saved.point, &work, &status.tasks, |_, link| {
        link.thread == thread && link.revision == saved.revision && link.state == goal.state
    })
}

pub(crate) fn run(lever: &mut Connection, request: &IntegrateCopies) -> Result<Ended> {
    let reply = lever.request(&ClientRequest::IntegrateCopies(request.clone()))?;
    match reply {
        Reply::CopyIntegration(result) => Ok(show(&result)),
        Reply::ProjectScript(run)
            if matches!(&request.action, Action::Check { script, .. }
            if *script == run.script_id && !run.setup && run.status.finished()) =>
        {
            println!("{}  {}  {}", plain(&run.name), run.status.label(), plain(&run.cwd));
            print!("{}", plain(&run.stdout));
            eprint!("{}", plain(&run.stderr));
            if let Some(reason) = &run.diagnostic {
                eprintln!("{}", plain(reason));
            }
            if let (Some(goal), Action::Check { point, revision, .. }) = (&request.goal, &request.action) {
                inspect(lever, &run.project, point, goal, &[], |receipt, _| {
                    receipt.checked_run(&run, revision)
                })?;
            }
            Ok(if run.status == ProjectScriptStatus::Succeeded {
                Ended::Done
            } else {
                Ended::Failed
            })
        }
        _ => {
            refused(&reply);
            Ok(Ended::Failed)
        }
    }
}
