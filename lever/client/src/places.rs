//! Where a launch works, shown before anything is sent.

use crate::connection::{Connection, plain};
use crate::ended::Ended;
use crate::render::refused;
use crowbar_protocol::lever::{
    CheckWorkFolder, ClientRequest, CreateProjectCopy, ErrorCode, LaunchCopy, LaunchThread, LaunchWorkspace,
    ProjectCopies, ProjectCopy, ProjectCopyStatus, Reply, WorkFolder,
};
use std::io::Result;

fn visit(lever: &mut Connection, request: &CheckWorkFolder) -> Result<Option<Box<WorkFolder>>> {
    match lever.request(&ClientRequest::CheckWorkFolder(request.clone()))? {
        Reply::WorkFolder(folder) => Ok(Some(folder)),
        reply => {
            if refused(&reply) == Some(&ErrorCode::InvalidRequest) {
                eprintln!("Use crowbar-agent projects to check project IDs and folders.");
            }
            Ok(None)
        }
    }
}

fn copy_facts(copy: &ProjectCopy) -> Vec<String> {
    let mut lines = vec![
        format!("Copied from  {}", plain(&copy.source.path)),
        format!("Starts from  {}", plain(&copy.start.describe())),
    ];
    if let Some(git) = &copy.git {
        lines.push(format!("Branch  {}", plain(&git.branch)));
    }
    lines.extend(copy.left_out().map(|line| format!("Left out  {}", plain(&line))));
    lines
}

fn show_copy(copy: &ProjectCopy) {
    eprintln!("Separate copy  {}", plain(&copy.working.path));
    for line in copy_facts(copy) {
        eprintln!("{line}");
    }
}

fn prepare(
    lever: &mut Connection,
    folder: &WorkFolder,
    options: &LaunchCopy,
    key: String,
) -> Result<Option<LaunchWorkspace>> {
    eprintln!("Copying {}. Ctrl-C cancels and nothing is sent.", plain(&folder.folder));
    let reply = lever.request(&ClientRequest::CreateProjectCopy(CreateProjectCopy {
        project: folder.project.clone(),
        key,
        folder: Some(folder.folder.clone()),
        start: options.start.clone().unwrap_or_default(),
        branch: options.branch.clone(),
        exclude: options.exclude.clone(),
    }))?;
    let Reply::ProjectCopy { copy } = reply else {
        refused(&reply);
        eprintln!("Nothing was sent. The project's folder is as it was.");
        return Ok(None);
    };
    show_copy(&copy);
    Ok(Some(LaunchWorkspace::ExistingCopy {
        id: Some(copy.id),
        path: None,
    }))
}

/// Shows the folder a launch would work in, who else works there and what a
/// copy leaves out. A copy it asks for is made now, so that is known before
/// the message goes. Says whether the launch can go on.
pub(crate) fn settle(lever: &mut Connection, launch: &mut LaunchThread) -> Result<bool> {
    let Some(project) = launch.project.clone() else {
        return Ok(true);
    };
    let folder = match &launch.workspace {
        Some(LaunchWorkspace::Root { folder }) => folder.clone(),
        Some(LaunchWorkspace::Copy(options)) => options.folder.clone(),
        Some(LaunchWorkspace::ExistingCopy { .. }) | None => None,
    };
    let Some(folder) = visit(lever, &CheckWorkFolder { project, folder })? else {
        return Ok(false);
    };
    let wanted = match &launch.workspace {
        Some(LaunchWorkspace::Copy(options)) => options.as_ref().clone(),
        None if folder.copy_by_default => LaunchCopy::default(),
        Some(LaunchWorkspace::ExistingCopy { id, .. }) => {
            let reply = lever.request(&ClientRequest::ProjectCopies(ProjectCopies {
                project: folder.project,
                before: None,
                id: id.clone(),
            }))?;
            let Reply::ProjectCopies { copies, .. } = reply else {
                refused(&reply);
                return Ok(false);
            };
            for row in &copies {
                show_copy(&row.copy);
            }
            return Ok(true);
        }
        _ => {
            eprintln!("Folder  {}", plain(&folder.folder));
            if let Some(others) = folder.others() {
                eprintln!("{}", plain(&others));
                eprintln!("For a separate copy, use --copy current.");
            }
            return Ok(true);
        }
    };
    if !folder.setup.is_empty() {
        eprintln!(
            "Lever copies {} and reviews its setup before the message goes.",
            plain(&folder.folder)
        );
        return Ok(true);
    }
    let key = launch.request_id.clone().unwrap_or_default();
    let place = prepare(lever, &folder, &wanted, key)?;
    let ready = place.is_some();
    if ready {
        launch.workspace = place;
    }
    Ok(ready)
}

fn list(lever: &mut Connection, project: &str) -> Result<Option<Vec<ProjectCopyStatus>>> {
    let mut found = Vec::new();
    let mut before = None;
    loop {
        let reply = lever.request(&ClientRequest::ProjectCopies(ProjectCopies {
            project: project.to_owned(),
            before,
            id: None,
        }))?;
        let Reply::ProjectCopies { copies, before: more } = reply else {
            refused(&reply);
            return Ok(None);
        };
        found.extend(copies);
        if more.is_none() {
            return Ok(Some(found));
        }
        before = more;
    }
}

pub(crate) fn copies(lever: &mut Connection, request: &CheckWorkFolder) -> Result<Ended> {
    let Some(folder) = visit(lever, request)? else {
        return Ok(Ended::Failed);
    };
    let Some(copies) = list(lever, &folder.project)? else {
        return Ok(Ended::Failed);
    };
    println!("Folder  {}", plain(&folder.folder));
    if let Some(others) = folder.others() {
        println!("{}", plain(&others));
    }
    if let Some(git) = &folder.git {
        let mut starts = vec!["current".to_owned()];
        starts.extend(git.committed.then(|| "last-commit".into()));
        starts.extend(git.remote_default.is_some().then(|| "remote-default".into()));
        starts.extend(git.branches.iter().map(|name| format!("branch={name}")));
        println!("Copy from  {}", plain(&starts.join("  ")));
    }
    for row in copies.iter().filter(|row| row.copy.source.path == folder.folder) {
        let state = row.unavailable().unwrap_or_else(|| "Available".into());
        println!(
            "\n{}  {}\n{}",
            plain(&row.copy.id),
            plain(&row.copy.working.path),
            plain(&state)
        );
        for line in copy_facts(&row.copy) {
            println!("{line}");
        }
    }
    Ok(Ended::Done)
}
