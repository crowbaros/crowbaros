use crate::connection::{Connection, plain};
use crate::ended::Ended;
use crate::render::refused;
use crowbar_protocol::lever::{
    CheckWorkFolder, ClientRequest, CreateProjectCopy, EarlierLaunch, ErrorCode, LaunchCopy, LaunchThread,
    LaunchWorkspace, ProjectCopies, ProjectCopy, ProjectCopyStatus, Reply, WorkFolder,
};
use std::io::Result;

type Visited = std::result::Result<Box<WorkFolder>, Option<ErrorCode>>;

fn visit(lever: &mut Connection, request: &CheckWorkFolder) -> Result<Visited> {
    match lever.request(&ClientRequest::CheckWorkFolder(request.clone()))? {
        Reply::WorkFolder(folder) => Ok(Ok(folder)),
        reply => {
            let code = refused(&reply);
            if code == Some(&ErrorCode::InvalidRequest) {
                eprintln!("Use crowbar-agent projects to check project IDs and folders.");
            }
            Ok(Err(code.cloned()))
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
        compare_with: options.compare_with.clone(),
    }))?;
    let Reply::ProjectCopy { copy } = reply else {
        refused(&reply);
        eprintln!("Nothing was sent. The project's folder is as it was.");
        eprintln!("To leave part of a large folder out of a copy, use --exclude PATH.");
        return Ok(None);
    };
    show_copy(&copy);
    Ok(Some(LaunchWorkspace::ExistingCopy {
        id: Some(copy.id),
        path: None,
    }))
}

pub(crate) fn settle(lever: &mut Connection, launch: &mut LaunchThread) -> Result<bool> {
    let Some(project) = launch.project.clone() else {
        return Ok(true);
    };
    if let Some(LaunchWorkspace::ExistingCopy { id, .. }) = &launch.workspace {
        let reply = lever.request(&ClientRequest::ProjectCopies(ProjectCopies {
            project,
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
    let folder = launch.cwd.clone();
    let look = CheckWorkFolder {
        project,
        folder,
        request_id: launch.request_id.clone(),
    };
    let Ok(folder) = visit(lever, &look)? else {
        return Ok(false);
    };
    if folder.earlier == Some(EarlierLaunch::Sent) {
        eprintln!("Lever already has a launch with this key.");
        return Ok(true);
    }
    let copied = folder.earlier == Some(EarlierLaunch::Copy);
    let wanted = match &launch.workspace {
        Some(LaunchWorkspace::Copy(options)) => options.as_ref().clone(),
        None if copied || folder.copy_by_default => LaunchCopy::default(),
        _ => {
            eprintln!("Folder  {}", plain(&folder.folder));
            if let Some(others) = folder.others() {
                eprintln!("{}", plain(&others));
                eprintln!("For a separate copy, use --copy current.");
            }
            return Ok(true);
        }
    };
    if !copied && !folder.setup.is_empty() {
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

fn show_folder(folder: &WorkFolder) {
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
}

pub(crate) fn copies(lever: &mut Connection, request: &CheckWorkFolder) -> Result<Ended> {
    let visited = visit(lever, request)?;
    if !matches!(visited, Ok(_) | Err(Some(ErrorCode::ProjectError))) {
        return Ok(Ended::Failed);
    }
    let Some(copies) = list(lever, &request.project)? else {
        return Ok(Ended::Failed);
    };
    let (source, ended) = match visited {
        Ok(folder) => {
            show_folder(&folder);
            (Some(folder.folder), Ended::Done)
        }
        Err(_) => (request.folder.clone(), Ended::Failed),
    };
    let from = |row: &&ProjectCopyStatus| source.as_ref().is_none_or(|source| row.copy.source.path == *source);
    for row in copies.iter().filter(from) {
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
    Ok(ended)
}
