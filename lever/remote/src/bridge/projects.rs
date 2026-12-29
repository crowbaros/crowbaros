// SPDX-License-Identifier: MIT

mod folders;
mod jobs;

use super::{
    Call, ClientRequest as Local, Pools, Reply as Received, project, quotes,
    requests::{GONE, send},
    side::{Side, ask, error},
    wire::{self, Place, Reply, Request, Target},
};
use crowbar_ipc::frames::FramedStream;
use crowbar_protocol::{
    lever::{
        CancelProjectCopy, CancelProjectScript, CheckWorkFolder, FindNotes, LaunchThread, LaunchWorkspace,
        ListProjects, ProjectCopies, ProjectIcon, ProjectInfo, ProjectScriptRun, ProjectSummary, RunProjectScript,
        UpdateProject,
    },
    remote::Cursor,
};
use std::{
    io,
    path::{Path, PathBuf},
};

pub(super) use jobs::Jobs;
pub(super) use project::copy;

const NOTES: usize = 100;
const RUNS: usize = 64;
const RUNNING: &str = "This action is already running.";
const KEY: &str = "Expected a key of 32 hexadecimal digits.";
const HIDDEN: &str = "Lever could not complete this request. Check the project on the desktop.";

struct Lookup {
    home: PathBuf,
    cursor: Cursor,
    runs: Vec<wire::Run>,
}

/// Lever's message with folders named from the home, or a plain one when it
/// names a folder elsewhere on the machine.
fn redact(message: &str, home: &Path) -> String {
    let real = home.canonicalize().unwrap_or_default();
    let mut text = message.to_owned();
    for home in [real.to_str(), home.to_str()]
        .into_iter()
        .flatten()
        .filter(|home| home.len() > 1)
    {
        text = text.replace(&format!("{home}/"), "~/");
    }
    let mut before = ' ';
    let absolute = text.char_indices().any(|(at, c)| {
        let rest = &text[at..];
        let web = rest.starts_with("//") && ["http:", "https:"].iter().any(|kind| text[..at].ends_with(kind));
        let starts = c == '/' && !web && !(before.is_alphanumeric() || "~._-/".contains(before));
        before = c;
        starts && rest[1..].starts_with(|next: char| !next.is_whitespace())
    });
    if absolute { HIDDEN.to_owned() } else { text }
}

pub(super) fn refused(reply: Received, home: &Path) -> Reply {
    match reply {
        Received::Error { message, .. } | Received::ThreadRefused { message, .. } => Reply::Error {
            message: redact(&message, home),
        },
        Received::Closing { .. } => error("Waiting on desktop"),
        _ => error("Lever could not complete this request."),
    }
}

fn valid_key(key: &str) -> bool {
    key.len() == 32 && key.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn launch(target: Target, text: String, quotes: &[wire::Quote]) -> Result<LaunchThread, &'static str> {
    let Target::New {
        project,
        instance,
        model,
        effort,
        mode,
        place: Some(Place::Copy { id, key }),
        switches,
    } = target
    else {
        return Err(KEY);
    };
    if !valid_key(&key) {
        return Err(KEY);
    }
    Ok(LaunchThread {
        project,
        workspace: Some(LaunchWorkspace::ExistingCopy {
            id: Some(id),
            path: None,
        }),
        message: Some(quotes::message(text, quotes)?),
        has_quotes: !quotes.is_empty(),
        instance: Some(instance),
        model: Some(model),
        effort,
        mode: Some(mode),
        no_default_switches: switches.is_some(),
        switches,
        request_id: Some(key),
        ..Default::default()
    })
}

fn start_info(side: &Side, view: Lookup, project: String) -> io::Result<Reply> {
    let request = Local::CheckWorkFolder(CheckWorkFolder {
        project,
        folder: None,
        request_id: None,
    });
    Ok(match ask(&mut side.connect(side.deadline)?, request, side.deadline)? {
        Received::WorkFolder(folder) => Reply::ProjectStart {
            cursor: view.cursor,
            copy_by_default: folder.copy_by_default,
            notice: folder.others(),
            branches: folder.git.map(|git| wire::Branches {
                current: git.branch,
                committed: git.committed,
                names: git.branches,
                remote_default: git.remote_default,
            }),
            setup: folder.setup,
        },
        other => refused(other, &view.home),
    })
}

fn copies(side: &Side, view: Lookup, project: String, before: Option<String>) -> io::Result<Reply> {
    let request = Local::ProjectCopies(ProjectCopies {
        project,
        before,
        id: None,
    });
    Ok(match ask(&mut side.connect(side.deadline)?, request, side.deadline)? {
        Received::ProjectCopies { copies, before } => Reply::ProjectCopies {
            cursor: view.cursor,
            copies: copies
                .iter()
                .map(|status| copy(&status.copy, status.unavailable()))
                .collect(),
            before,
        },
        other => refused(other, &view.home),
    })
}

fn info(socket: &mut FramedStream, side: &Side, home: &Path, project: &str) -> io::Result<Result<ProjectInfo, Reply>> {
    let mut cursor = None;
    loop {
        let request = Local::ListProjects(ListProjects {
            search: Some(project.to_owned()),
            limit: Some(16),
            cursor,
            ..Default::default()
        });
        let page = match ask(socket, request, side.deadline)? {
            Received::ProjectList(page) => page,
            other => return Ok(Err(refused(other, home))),
        };
        if let Some(info) = page.projects.into_iter().find(|info| info.id == project) {
            return Ok(Ok(info));
        }
        cursor = page.cursor;
        if cursor.is_none() {
            return Ok(Err(error(GONE)));
        }
    }
}

fn actions(side: &Side, view: Lookup, project: &str) -> io::Result<Reply> {
    let info = match info(&mut side.connect(side.deadline)?, side, &view.home, project)? {
        Ok(info) => info,
        Err(refusal) => return Ok(refusal),
    };
    let saved = |run: &wire::Run| info.scripts.iter().any(|script| script.id == run.action);
    let runs = view
        .runs
        .into_iter()
        .filter(|run| !run.status.finished() || saved(run))
        .collect();
    Ok(Reply::ProjectActions {
        cursor: view.cursor,
        revision: info.revision,
        actions: info
            .scripts
            .into_iter()
            .map(|script| project::action(script, &info.path))
            .collect(),
        runs,
    })
}

fn notes(
    side: &Side,
    view: Lookup,
    project: String,
    search: Option<String>,
    before: Option<&str>,
) -> io::Result<Reply> {
    let request = Local::ProjectNotes(FindNotes {
        project,
        search,
        kind: None,
    });
    let found = match ask(&mut side.connect(side.deadline)?, request, side.deadline)? {
        Received::ProjectNotes(found) => found,
        other => return Ok(refused(other, &view.home)),
    };
    let from = match before {
        None => 0,
        Some(id) => match found.notes.iter().position(|note| note.id == id) {
            Some(place) => place + 1,
            None => return Ok(error("These notes changed. Read them again.")),
        },
    };
    let rest = &found.notes[from..];
    let page = &rest[..rest.len().min(NOTES)];
    Ok(Reply::ProjectNotes {
        cursor: view.cursor,
        before: (rest.len() > page.len())
            .then(|| page.last().map(|note| note.id.clone()))
            .flatten(),
        notes: page.iter().map(project::note).collect(),
        total: project::count(found.total),
    })
}

fn change(side: &Side, view: &Lookup, request: Local) -> io::Result<Reply> {
    Ok(match ask(&mut side.connect(side.deadline)?, request, side.deadline)? {
        Received::ProjectSaved { project: Some(project) } | Received::ProjectUpdated { project, .. } => {
            Reply::ProjectSaved { project }
        }
        Received::Sent { thread, .. } => Reply::Sent { thread },
        Received::ProjectMade { .. } | Received::ProjectSaved { .. } | Received::Ok => Reply::Ok {},
        other => refused(other, &view.home),
    })
}

fn lookup(side: &Side, view: Lookup, request: Request) -> io::Result<Reply> {
    let opening = match request {
        Request::ProjectStart { project } => return start_info(side, view, project),
        Request::ProjectCopies { project, before } => return copies(side, view, project, before),
        Request::ProjectActions { project } => return actions(side, view, &project),
        Request::ProjectNotes {
            project,
            search,
            before,
        } => return notes(side, view, project, search, before.as_deref()),
        Request::ListFolders { path } => return folders::list(side, &view, &path),
        Request::OpenProject { path, project } => folders::opening(&view.home, &path, project.as_deref()),
        Request::CreateProject { parent, name } => folders::creating(&view.home, &parent, &name),
        Request::MakeProject { thread, name } => folders::making(&view.home, thread, name),
        Request::UpdateProject {
            project,
            name,
            pinned,
            icon,
        } => Ok(Local::UpdateProject(UpdateProject {
            project,
            name,
            pinned,
            icon: icon.map(ProjectIcon::from),
            ..Default::default()
        })),
        _ => Err("Lever could not complete this request."),
    };
    match opening {
        Ok(local) => change(side, &view, local),
        Err(refusal) => Ok(error(refusal)),
    }
}

fn named(request: &Request) -> Option<&str> {
    match request {
        Request::ProjectStart { project }
        | Request::ProjectCopies { project, .. }
        | Request::ProjectActions { project }
        | Request::ProjectNotes { project, .. }
        | Request::UpdateProject { project, .. }
        | Request::PrepareCopy { project, .. }
        | Request::RunAction { project, .. } => Some(project),
        Request::Send {
            target: Target::New { project, .. },
            ..
        } => Some(project.as_deref().unwrap_or_default()),
        Request::OpenProject { project, .. } => project.as_deref(),
        _ => None,
    }
}

fn slow(request: &Request) -> bool {
    matches!(
        request,
        Request::ProjectStart { .. }
            | Request::ProjectCopies { .. }
            | Request::ProjectActions { .. }
            | Request::ProjectNotes { .. }
            | Request::ListFolders { .. }
            | Request::OpenProject { .. }
            | Request::CreateProject { .. }
            | Request::MakeProject { .. }
            | Request::UpdateProject { .. }
            | Request::PrepareCopy { .. }
            | Request::RunAction { .. }
            | Request::Send {
                target: Target::New { place: Some(_), .. },
                ..
            }
    )
}

/// The projects as Lever last listed them, and the runs seen since the bridge
/// connected.
#[derive(Default)]
pub(super) struct Projects {
    home: PathBuf,
    open: Vec<ProjectSummary>,
    archived: Vec<ProjectSummary>,
    runs: Vec<wire::Run>,
    waits: Vec<Wait>,
    asked: u64,
}

/// A project that waits for windows to close before it is archived. Lever
/// answers the request once more when that ends.
struct Wait {
    request: String,
    project: String,
    /// The project was archived another way.
    over: bool,
}

impl Projects {
    pub(super) fn at(home: Option<String>) -> Self {
        Self {
            home: home.unwrap_or_default().into(),
            ..Default::default()
        }
    }

    pub(super) fn home(&self) -> &Path {
        &self.home
    }

    pub(super) fn listed(&mut self, open: Vec<ProjectSummary>, mut hidden: Vec<ProjectSummary>) -> Vec<wire::Project> {
        hidden.retain(|project| project.archive.is_some());
        self.open = open;
        self.archived = hidden;
        for wait in &mut self.waits {
            wait.over |= self.archived.iter().any(|project| project.id == wait.project);
        }
        let listed = |id: &str| self.open.iter().chain(&self.archived).any(|project| project.id == id);
        self.runs.retain(|run| !run.status.finished() || listed(&run.project));
        project::projects(&self.open, &self.archived)
    }

    /// Whether the reply is a late one about a project that waits for windows,
    /// or none when it is about something else.
    pub(super) fn archive_update(&mut self, reply: &Received) -> Option<bool> {
        let request = match reply {
            Received::Closing { request, .. }
            | Received::Kept { request, .. }
            | Received::ProjectArchived { request, .. }
            | Received::Error { request, .. } => request.as_ref()?,
            _ => return None,
        };
        let known = self.waits.iter().position(|wait| wait.request == *request);
        match (reply, known) {
            (Received::Closing { closing, .. }, None) => {
                self.waits.push(Wait {
                    request: request.clone(),
                    project: closing.project.clone()?,
                    over: false,
                });
                Some(false)
            }
            (Received::Closing { .. }, Some(_)) => Some(true),
            (_, Some(at)) => {
                self.waits.remove(at);
                Some(true)
            }
            (_, None) => None,
        }
    }

    pub(super) fn find(&self, id: &str) -> Option<&ProjectSummary> {
        self.open.iter().find(|project| project.id == id)
    }

    pub(super) fn primary(&self, id: &str) -> Option<String> {
        self.find(id).map(|project| project.primary.clone())
    }

    pub(super) fn aside(&self, call: Call, pools: &Pools, cursor: Cursor) -> Option<Call> {
        let request = &call.request;
        if !slow(request) {
            return Some(call);
        }
        if named(request).is_some_and(|id| self.primary(id).is_none()) {
            let _ = call.result.send(error(GONE));
            return None;
        }
        let project = named(request).unwrap_or_default();
        let view = Lookup {
            home: self.home.clone(),
            cursor,
            runs: self.runs.iter().filter(|run| run.project == project).cloned().collect(),
        };
        match request.clone() {
            Request::PrepareCopy { project, key, start } => {
                if valid_key(&key) {
                    pools.jobs.prepare(call, view, &project, &key, start);
                } else {
                    let _ = call.result.send(error(KEY));
                }
            }
            Request::Send {
                target:
                    target @ Target::New {
                        place: Some(Place::Folder {}),
                        ..
                    },
                text,
                quotes,
                ..
            } => match send(target, text, &quotes, |id| self.primary(id)) {
                Ok(request) => pools.projects.start(call, move |side| change(&side, &view, request)),
                Err(refused) => {
                    let _ = call.result.send(error(refused));
                }
            },
            Request::Send {
                target, text, quotes, ..
            } => match launch(target, text, &quotes) {
                Ok(request) => pools.jobs.launch(call, view, request),
                Err(refused) => {
                    let _ = call.result.send(error(refused));
                }
            },
            Request::RunAction {
                project,
                action,
                revision,
                copy,
            } => {
                if view
                    .runs
                    .iter()
                    .any(|run| run.action == action && run.copy == copy && !run.status.finished())
                {
                    let _ = call.result.send(error(RUNNING));
                } else {
                    let run = RunProjectScript {
                        project,
                        script_id: action,
                        expected_revision: Some(revision),
                        thread_id: None,
                        copy_path: copy,
                        setup: false,
                    };
                    pools.jobs.run(call, view, run);
                }
            }
            request => {
                let pool = match request {
                    Request::ListFolders { .. }
                    | Request::OpenProject { .. }
                    | Request::CreateProject { .. }
                    | Request::MakeProject { .. } => &pools.folders,
                    _ => &pools.projects,
                };
                pool.start(call, move |side| lookup(&side, view, request));
            }
        }
        None
    }

    /// What to ask Lever on the main connection.
    pub(super) fn request(&mut self, request: Request) -> Result<Local, &'static str> {
        Ok(match request {
            Request::PreviewProjectArchive { project } => Local::PreviewProjectArchive { project, request: None },
            Request::ArchiveProject { project, .. }
                if self.waits.iter().any(|wait| wait.project == project && !wait.over) =>
            {
                return Err("Waiting on desktop");
            }
            Request::ArchiveProject { project, revision } => {
                self.asked += 1;
                Local::ArchiveProject {
                    request: Some(format!("remote-archive-{}", self.asked)),
                    project,
                    revision,
                }
            }
            Request::RestoreProject { project } => {
                let archived = self.archived.iter().find(|archived| archived.id == project);
                Local::RestoreProject {
                    archive: archived
                        .and_then(|archived| archived.archive.clone())
                        .ok_or("This project is not archived.")?,
                    project,
                    request: None,
                }
            }
            Request::RemoveProject { project } => Local::RemoveProject { project },
            Request::CancelCopy { project, key } if valid_key(&key) => {
                Local::CancelProjectCopy(CancelProjectCopy { project, key })
            }
            Request::StopAction { run } => Local::CancelProjectScript(CancelProjectScript { run_id: run }),
            _ => return Err("Lever could not complete this request."),
        })
    }

    pub(super) fn reply(&self, reply: Received, cursor: Cursor) -> Reply {
        match reply {
            Received::Ok | Received::ProjectArchived { .. } => Reply::Ok {},
            Received::ProjectArchivePreview(preview) => Reply::ArchivePreview {
                cursor,
                revision: preview.revision.clone(),
                scope: project::archive_scope(*preview),
            },
            other => refused(other, &self.home),
        }
    }

    /// Lever names a copy's folder by the copy's ID.
    fn copy_of(&self, run: &ProjectScriptRun) -> Option<String> {
        if let Some(known) = self.runs.iter().find(|known| known.id == run.run_id) {
            return known.copy.clone();
        }
        let own = |project: &ProjectSummary| project.primary == run.cwd || project.folders.contains(&run.cwd);
        let mut listed = self.open.iter().chain(&self.archived);
        if listed.any(|project| project.id == run.project && own(project)) {
            return None;
        }
        let folder = Path::new(&run.cwd);
        if folder.parent()?.file_name()? != "copies" {
            return None;
        }
        folder.file_name()?.to_str().map(str::to_owned)
    }

    /// Whether the run says something new. Output arrives with its end alone.
    pub(super) fn run(&mut self, run: &ProjectScriptRun) -> Option<wire::Run> {
        let diagnostic = run.diagnostic.as_deref().map(|text| redact(text, &self.home));
        let run = project::run(run, self.copy_of(run), diagnostic);
        if self
            .runs
            .iter()
            .any(|known| known.id == run.id && known.status == run.status)
        {
            return None;
        }
        let place = |run: &wire::Run| (run.project.clone(), run.action.clone(), run.copy.clone());
        self.runs.retain(|known| {
            let replaced = run.status.finished() && known.status.finished() && place(known) == place(&run);
            known.id != run.id && !replaced
        });
        let finished = self.runs.iter().filter(|known| known.status.finished()).count();
        if run.status.finished()
            && finished >= RUNS
            && let Some(oldest) = self.runs.iter().position(|known| known.status.finished())
        {
            self.runs.remove(oldest);
        }
        self.runs.push(run.clone());
        Some(run)
    }
}

#[cfg(test)]
mod tests;
