use crate::connection::{Connection, plain};
use crate::ended::Ended;
use crate::render::refused;
use crowbar_protocol::lever::{
    ClientRequest, CopyChange, INTEGRATION_LIMITS, IntegrateCopies, IntegrationAction as Action, IntegrationPreview,
    IntegrationReceipt, IntegrationResult, IntegrationSource, IntegrationState, ProjectScriptStatus, Reply,
};
use std::io::Result;

fn named(text: &str) -> bool {
    !text.trim().is_empty() && !text.starts_with('-') && !text.contains(char::is_control)
}

fn selection(args: &[String]) -> Option<Action> {
    let copies: Vec<_> = args.iter().take_while(|arg| named(arg)).cloned().collect();
    if !(1..=3).contains(&copies.len()) {
        return None;
    }
    let mut rest = &args[copies.len()..];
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
    let action = match (name, rest) {
        ("integrate", args) => selection(args)?,
        ("integrations", []) => Action::History { before: None },
        ("integrations", [flag, point]) if flag == "--before" && named(point) => Action::History {
            before: Some(point.clone()),
        },
        ("integration", [point]) if named(point) => Action::Review { point: point.clone() },
        ("integration", [point, flag, preview]) if flag == "--recover" && named(point) && named(preview) => {
            Action::Recover {
                point: point.clone(),
                preview: preview.clone(),
            }
        }
        ("integration", [point, flag, script, option, revision])
            if flag == "--check" && option == "--revision" && named(point) && named(script) && named(revision) =>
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
        action,
    })
}

fn source(row: &IntegrationSource) {
    println!("Copy {}  {}", plain(&row.copy), plain(&row.folder.path));
    println!("  Version {}", plain(&row.revision));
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

fn receipt(row: &IntegrationReceipt, full: bool) {
    println!("\n{}  {}", plain(&row.point), row.outcome());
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
            for from in &view.sources {
                source(from);
            }
            limits(view.other_acts);
            if !preview(view, "--apply") {
                return Ended::Refused;
            }
        }
        IntegrationResult::Receipt(row) => {
            receipt(row, true);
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
                receipt(row, false);
            }
            if let Some(point) = before {
                println!("For earlier results, repeat with --before {}", plain(point));
            }
        }
        IntegrationResult::Review {
            receipt: row,
            recovery,
            current,
            check_current,
            revision,
            checks,
        } => {
            receipt(row, true);
            if !current && row.state == IntegrationState::Applied {
                println!("The destination changed. Earlier checks describe only the saved result.");
            } else if *current && row.check.is_some() && !check_current {
                println!("The last check cannot confirm the current project files and action.");
            }
            for script in checks {
                println!(
                    "\n{}  {}\n  --check {} --revision {}",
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

pub(crate) fn run(lever: &mut Connection, request: &IntegrateCopies) -> Result<Ended> {
    let reply = lever.request(&ClientRequest::IntegrateCopies(request.clone()))?;
    match reply {
        Reply::CopyIntegration(result) => Ok(show(&result)),
        Reply::ProjectScript(run) if matches!(request.action, Action::Check { .. }) => {
            println!("{}  {}  {}", plain(&run.name), run.status.label(), plain(&run.cwd));
            print!("{}", plain(&run.stdout));
            eprint!("{}", plain(&run.stderr));
            if let Some(reason) = &run.diagnostic {
                eprintln!("{}", plain(reason));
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
