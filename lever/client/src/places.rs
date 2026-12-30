use crate::connection::{Connection, plain};
use crate::ended::Ended;
use crate::render::refused;
use crowbar_protocol::lever::{
    CheckWorkFolder, ClientRequest, CreateProjectCopy, EarlierLaunch, ErrorCode, LaunchCopy, LaunchThread,
    LaunchWorkspace, ProjectCopies, ProjectCopy, ProjectSummary, Reply, ReviewCopies, ReviewedCopy, TaskSummary,
    ThreadSummary, WorkFolder,
};
use std::io::Result;
use std::path::Path;

type Visited = std::result::Result<Box<WorkFolder>, Option<ErrorCode>>;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Works<'a> {
    InProject(&'a str),
    InCopy(&'a str),
}

impl<'a> Works<'a> {
    pub(crate) fn root(self) -> &'a str {
        match self {
            Self::InProject(root) | Self::InCopy(root) => root,
        }
    }
}

pub(crate) struct Folders {
    threads: Vec<ThreadSummary>,
    projects: Vec<ProjectSummary>,
}

impl Folders {
    pub(crate) fn read(lever: &mut Connection) -> Result<Self> {
        let list = ClientRequest::List {
            watch: false,
            archived: false,
        };
        let threads = match lever.request(&list)? {
            Reply::List { threads } => threads,
            _ => Vec::new(),
        };
        let projects = match lever.request(&ClientRequest::Projects { watch: false })? {
            Reply::Projects { projects, hidden, .. } => [projects, hidden].concat(),
            _ => Vec::new(),
        };
        Ok(Self { threads, projects })
    }

    pub(crate) fn of(&self, thread: &str) -> Option<Works<'_>> {
        let row = self.threads.iter().find(|row| row.thread == thread)?;
        let holds = |folder: &&str| !folder.is_empty() && Path::new(&row.cwd).starts_with(folder);
        let mut copies = self.threads.iter().filter_map(|row| row.copy.as_ref());
        if let Some(copy) = copies.find(|copy| holds(&copy.copy_path.as_str())) {
            return Some(Works::InCopy(&copy.copy_path));
        }
        let owner = row.project.as_deref()?;
        let project = self.projects.iter().find(|project| project.id == owner)?;
        std::iter::once(&project.primary)
            .chain(&project.folders)
            .map(String::as_str)
            .filter(holds)
            .max_by_key(|folder| folder.len())
            .map(Works::InProject)
    }

    pub(crate) fn of_task(&self, task: &TaskSummary, parent: &str) -> Option<&'static str> {
        let works = task.child.as_ref().map_or(parent, |child| &child.thread);
        self.of(works).map(|works| match works {
            Works::InProject(_) => "project folder",
            Works::InCopy(_) => "parent’s copy",
        })
    }
}

pub(crate) fn visit(lever: &mut Connection, request: &CheckWorkFolder) -> Result<Visited> {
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

pub(crate) fn show_copy(copy: &ProjectCopy) {
    eprintln!("Separate copy  {}", plain(&copy.working.path));
    for line in copy_facts(copy) {
        eprintln!("{line}");
    }
}

pub(crate) fn prepare(
    lever: &mut Connection,
    folder: &WorkFolder,
    options: &LaunchCopy,
    key: String,
) -> Result<Option<ProjectCopy>> {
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
        return Ok(None);
    };
    show_copy(&copy);
    Ok(Some(*copy))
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
    let copy = prepare(lever, &folder, &wanted, key)?;
    let ready = copy.is_some();
    if let Some(copy) = copy {
        launch.workspace = Some(LaunchWorkspace::ExistingCopy {
            id: Some(copy.id),
            path: None,
        });
    } else {
        let options = if launch.workspace.is_some() {
            ""
        } else {
            "--copy current "
        };
        eprintln!("To leave part of a large folder out of a copy, use {options}--exclude PATH.");
    }
    Ok(ready)
}

fn list(lever: &mut Connection, project: &str) -> Result<Option<Vec<ReviewedCopy>>> {
    let mut found = Vec::new();
    let mut before = None;
    loop {
        let reply = lever.request(&ClientRequest::ReviewCopies(ReviewCopies::Project {
            project: project.to_owned(),
            before,
        }))?;
        let Reply::CopyReview(page) = reply else {
            refused(&reply);
            return Ok(None);
        };
        found.extend(page.copies);
        let Some(next) = page.before else {
            return Ok(Some(found));
        };
        before = Some(next);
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
    for choice in &folder.recovery_points {
        let point = &choice.point;
        println!(
            "Copy from  --copy before={}:{}  {}",
            plain(&point.thread),
            point.turn,
            plain(&choice.title)
        );
    }
    if !folder.recovery_points.is_empty() {
        println!("Recovery points leave out sensitive and generated files, links and Git history.");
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
    if let Ok(folder) = &visited {
        show_folder(folder);
    }
    let from = |row: &&ReviewedCopy| {
        request
            .folder
            .as_ref()
            .is_none_or(|source| row.copy.source.path == *source)
    };
    let mut found = false;
    for row in copies.iter().filter(from) {
        found = true;
        println!("{}", review_lines(row));
        for line in copy_facts(&row.copy) {
            println!("{line}");
        }
    }
    if !found {
        println!("No copies here.");
    }
    Ok(if visited.is_ok() { Ended::Done } else { Ended::Failed })
}

pub(crate) fn review_lines(row: &ReviewedCopy) -> String {
    let mut lines = vec![format!("\n{}  {}", plain(&row.copy.id), plain(&row.copy.working.path))];
    if let Some(user) = &row.used_by {
        if row.chosen.is_some() {
            lines.push("Chosen version".into());
        }
        lines.push(format!("“{}” works here.", plain(&user.title)));
        lines.push(format!("Thread  {} · {}", plain(&user.thread), row.size()));
    } else {
        lines.push(row.heading());
    }
    if let Some(group) = &row.group {
        lines.push(format!("Group  {}", plain(group)));
    }
    lines.extend(row.work.describe().lines().map(|line| plain(line).into_owned()));
    if let Some(reason) = &row.blocked {
        lines.push(plain(reason).into_owned());
    } else if row.used_by.is_none() && !matches!(row.work, crowbar_protocol::lever::CopyWork::Missing) {
        lines.push("Available".into());
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::{Folders, Works};
    use serde_json::json;

    #[test]
    fn a_thread_works_in_the_nearest_folder_of_its_own_project_or_in_the_copy_that_holds_it() {
        let folders = Folders {
            threads: serde_json::from_value(json!([
                {"thread":"root","project":"book","cwd":"/work/Book"},
                {"thread":"below","project":"book","cwd":"/work/Book/art/covers"},
                {"thread":"beside","project":"book","cwd":"/work/Book-2"},
                {"thread":"none","cwd":"/work/Book"},
                {"thread":"gone","project":"other","cwd":"/work/Book"},
                {"thread":"owner","project":"book","cwd":"/copies/c-one","copy_id":"c-one","copy_path":"/copies/c-one",
                 "copy_source":"/work/Book"},
                {"thread":"shares","project":"book","cwd":"/copies/c-one"},
                {"thread":"another","project":"book","cwd":"/copies/c-two"}
            ]))
            .unwrap(),
            projects: serde_json::from_value(json!([
                {"id":"book","name":"Book","primary":"/work/Book","folders":["/work/Book/art"]}
            ]))
            .unwrap(),
        };
        for (thread, works) in [
            ("root", Some(Works::InProject("/work/Book"))),
            ("below", Some(Works::InProject("/work/Book/art"))),
            ("beside", None),
            ("none", None),
            ("gone", None),
            ("owner", Some(Works::InCopy("/copies/c-one"))),
            ("shares", Some(Works::InCopy("/copies/c-one"))),
            ("another", None),
            ("absent", None),
        ] {
            assert_eq!(folders.of(thread), works, "{thread}");
        }
        for (parent, child, place) in [
            ("owner", Some("root"), Some("project folder")),
            ("root", Some("shares"), Some("parent’s copy")),
            ("root", Some("absent"), None),
            ("root", None, Some("project folder")),
            ("shares", None, Some("parent’s copy")),
        ] {
            let child = child.map(|thread| json!({"thread":thread,"turn":1}));
            let task = serde_json::from_value(json!({
                "id":"task","group":"group","turn":1,"position":0,"state":"working","access":"parent",
                "instance":"work","model":"example","started":1,"child":child
            }));
            assert_eq!(folders.of_task(&task.unwrap(), parent), place, "{parent} {child:?}");
        }
    }
}
