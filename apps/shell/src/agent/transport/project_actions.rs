// SPDX-License-Identifier: MIT

use super::{
    ClientRequest, FramedStream, INIT_DEADLINE, MAX_FRAME, Reply, SURFACE_VERSION, read_message_before, read_reply,
};
use crate::agent::types::LaunchOutcome;
use crowbar_protocol::lever::{
    LaunchThread, ListProjects, ProjectScriptStatus, RunProjectScript, UpdateProject, thread_link,
};
use std::{
    collections::HashSet,
    path::Path,
    sync::Arc,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

#[derive(Clone)]
pub(crate) struct ProjectActions(Arc<Path>);

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct SavedAction {
    pub(crate) project: String,
    pub(crate) project_name: String,
    pub(crate) script_id: String,
    pub(crate) name: String,
    pub(crate) folder: String,
    pub(crate) command: String,
    revision: String,
}

impl ProjectActions {
    pub(super) fn new(path: &Path) -> Self {
        Self(path.into())
    }

    fn connect(&self, deadline: Instant) -> Option<FramedStream> {
        let mut stream = FramedStream::connect_before(&self.0, MAX_FRAME, deadline).ok()?;
        stream.handshake_before(SURFACE_VERSION, deadline).ok()?;
        Some(stream)
    }

    pub(super) fn launch(&self, launch: LaunchThread, stopped: &AtomicBool) -> LaunchOutcome {
        let start = Instant::now() + INIT_DEADLINE;
        let Some(mut stream) = self.connect(start) else {
            return LaunchOutcome::Unconfirmed;
        };
        if stopped.load(Ordering::Acquire) {
            return LaunchOutcome::Refused("Launch stopped.".into());
        }
        let project = launch.project.clone();
        let request = ClientRequest::LaunchThread(launch);
        match exchange(&mut stream, &request, start + Duration::from_secs(180)) {
            Some(Reply::ThreadLaunched(receipt))
                if receipt.project_id == project
                    && thread_link(&receipt.thread_id, &receipt.title).as_deref() == Some(&receipt.link) =>
            {
                LaunchOutcome::Started {
                    thread: receipt.thread_id,
                    title: receipt.title,
                }
            }
            Some(Reply::Error { message, .. }) => LaunchOutcome::Refused(message),
            _ => LaunchOutcome::Unconfirmed,
        }
    }

    pub(crate) fn list(&self, count: usize) -> Option<Vec<Arc<SavedAction>>> {
        let deadline = Instant::now() + INIT_DEADLINE;
        let mut stream = self.connect(deadline)?;
        let mut actions = Vec::new();
        let mut seen = HashSet::new();
        let mut cursor = None;
        loop {
            let request = ClientRequest::ListProjects(ListProjects {
                limit: Some(16),
                cursor,
                ..Default::default()
            });
            let Reply::ProjectList(page) = exchange(&mut stream, &request, deadline)? else {
                return None;
            };
            if page.projects.len() > 16 || seen.len() + page.projects.len() > count {
                return None;
            }
            for project in page.projects {
                if !seen.insert(project.id.clone()) || project.scripts.len() > 16 {
                    return None;
                }
                for script in project.scripts {
                    let folder = script.folder.unwrap_or_else(|| project.path.clone());
                    if (folder != project.path && !project.folders.contains(&folder))
                        || !UpdateProject::valid_name(&script.name)
                        || [&folder, &script.command]
                            .iter()
                            .any(|s| s.is_empty() || s.len() > 4096 || s.chars().any(UpdateProject::unsafe_character))
                    {
                        continue;
                    }
                    actions.push(Arc::new(SavedAction {
                        project: project.id.clone(),
                        project_name: project.name.clone(),
                        script_id: script.id,
                        name: script.name,
                        folder,
                        command: script.command,
                        revision: project.revision.clone(),
                    }));
                }
            }
            let Some(next) = page.cursor else { return Some(actions) };
            if next <= cursor.unwrap_or_default() || next as usize != seen.len() || seen.len() >= count {
                return None;
            }
            cursor = Some(next);
        }
    }

    pub(crate) fn run(&self, action: &SavedAction) -> Result<ProjectScriptStatus, String> {
        let start = Instant::now() + INIT_DEADLINE;
        let Some(mut stream) = self.connect(start) else {
            return Err("Lever is offline. Try again when it reconnects.".into());
        };
        let request = ClientRequest::RunProjectScript(RunProjectScript {
            project: action.project.clone(),
            script_id: action.script_id.clone(),
            expected_revision: Some(action.revision.clone()),
            thread_id: None,
            copy_path: None,
            setup: false,
        });
        match exchange(&mut stream, &request, start + Duration::from_secs(180)) {
            Some(Reply::ProjectScript(run))
                if run.project == action.project
                    && run.script_id == action.script_id
                    && run.cwd == action.folder
                    && run.command == action.command
                    && run.status.finished() =>
            {
                Ok(run.status)
            }
            Some(Reply::Error { message, .. }) => Err(message),
            _ => Err("Lost the result. Check the project before running the action again.".into()),
        }
    }
}

fn exchange(stream: &mut FramedStream, request: &ClientRequest, deadline: Instant) -> Option<Reply> {
    stream.write_frame_before(request, deadline).ok()?;
    read_reply(stream, |stream| read_message_before(stream, deadline), |_, _| Ok(())).ok()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crowbar_ipc::frames::{encode_frame, state_version};
    use crowbar_protocol::lever::{ProjectInfo, ProjectPage, ProjectScript, ProjectScriptRun};
    use std::{io::Write, os::unix::net::UnixListener};

    fn page(id: &str, cursor: Option<u32>) -> Reply {
        Reply::ProjectList(ProjectPage {
            cursor,
            projects: vec![ProjectInfo {
                id: id.into(),
                name: "Book".into(),
                path: "/work/book".into(),
                revision: "current".into(),
                folders: vec!["/work/art".into()],
                scripts: vec![ProjectScript {
                    id: "make".into(),
                    name: "Build PDF".into(),
                    command: "make book".into(),
                    folder: Some("/work/art".into()),
                    icon: None,
                    run_on_copy_create: true,
                }],
                defaults: Default::default(),
                default_workspace: String::new(),
                pinned: false,
                trusted_setup: None,
                thread_count: 2,
                exists_on_disk: true,
                is_git_repo: false,
                copies: Vec::new(),
                copies_before: None,
            }],
        })
    }

    fn connect(listener: &UnixListener) -> std::os::unix::net::UnixStream {
        let (mut peer, _) = listener.accept().unwrap();
        peer.set_read_timeout(Some(INIT_DEADLINE)).unwrap();
        state_version(&mut peer, SURFACE_VERSION, MAX_FRAME).unwrap();
        peer
    }

    fn request(peer: &mut std::os::unix::net::UnixStream) -> ClientRequest {
        serde_json::from_value(crate::agent::wire::read_frame(peer).unwrap()).unwrap()
    }

    pub(crate) fn project_service(path: &Path) -> (crate::agent::CommandSender, std::thread::JoinHandle<()>) {
        let listener = UnixListener::bind(path).unwrap();
        let service = std::thread::spawn(move || {
            let mut peer = connect(&listener);
            for (cursor, reply) in [(None, page("one", Some(1))), (Some(1), page("two", None))] {
                assert!(matches!(request(&mut peer), ClientRequest::ListProjects(query) if query.cursor == cursor));
                peer.write_all(&encode_frame(&reply)).unwrap();
            }
            let mut peer = connect(&listener);
            assert_eq!(
                request(&mut peer),
                ClientRequest::RunProjectScript(RunProjectScript {
                    project: "two".into(),
                    script_id: "make".into(),
                    expected_revision: Some("current".into()),
                    thread_id: None,
                    copy_path: None,
                    setup: false,
                })
            );
            let run = ProjectScriptRun {
                status: ProjectScriptStatus::Succeeded,
                run_id: "run".into(),
                project: "two".into(),
                script_id: "make".into(),
                name: "Build PDF".into(),
                command: "make book".into(),
                cwd: "/work/art".into(),
                setup: false,
                thread_id: None,
                elapsed_ms: 1,
                stdout: String::new(),
                stderr: String::new(),
                stdout_truncated: false,
                stderr_truncated: false,
                exit_code: Some(0),
                signal: None,
                diagnostic: None,
            };
            peer.write_all(&encode_frame(&Reply::ProjectScript(Box::new(run))))
                .unwrap();
        });
        let sender = crate::agent::CommandSender {
            projects: ProjectActions::new(path),
            tx: std::sync::mpsc::channel().0,
            drafts: None,
        };
        (sender, service)
    }

    #[test]
    fn a_named_action_uses_the_listed_revision_and_folder_with_no_setup_or_thread_grants() {
        let tmp = tempfile::tempdir().unwrap();
        let (sender, service) = project_service(&tmp.path().join("lever"));
        let projects = sender.projects;
        let actions = projects.list(2).unwrap();
        let action = &actions[1];
        assert_eq!(action.name, "Build PDF");
        assert_eq!(action.folder, "/work/art");
        assert_eq!(projects.run(action).unwrap(), ProjectScriptStatus::Succeeded);
        service.join().unwrap();
    }

    #[test]
    fn a_refused_project_revision_is_reported_without_retrying_the_action() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("lever");
        let listener = UnixListener::bind(&path).unwrap();
        let service = std::thread::spawn(move || {
            let mut peer = connect(&listener);
            assert!(matches!(request(&mut peer), ClientRequest::ListProjects(_)));
            peer.write_all(&encode_frame(&page("one", None))).unwrap();
            let mut peer = connect(&listener);
            let ClientRequest::RunProjectScript(run) = request(&mut peer) else {
                panic!()
            };
            assert_eq!(run.project, "one");
            assert_eq!(run.script_id, "make");
            assert_eq!(run.expected_revision.as_deref(), Some("current"));
            peer.write_all(&encode_frame(&Reply::Error {
                code: crowbar_protocol::lever::ErrorCode::ProjectError,
                message: "Project changed. Review the saved command.".into(),
                request: None,
                thread: None,
            }))
            .unwrap();
            listener
        });
        let client = ProjectActions::new(&path);
        let actions = client.list(1).unwrap();
        assert_eq!(
            client.run(&actions[0]).unwrap_err(),
            "Project changed. Review the saved command."
        );
        let listener = service.join().unwrap();
        listener.set_nonblocking(true).unwrap();
        assert_eq!(listener.accept().unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
    }

    #[test]
    fn an_invalid_cursor_never_exposes_part_of_a_changed_catalog() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("lever");
        let listener = UnixListener::bind(&path).unwrap();
        let service = std::thread::spawn(move || {
            let mut peer = connect(&listener);
            assert!(matches!(request(&mut peer), ClientRequest::ListProjects(_)));
            peer.write_all(&encode_frame(&page("one", Some(0)))).unwrap();
        });
        assert!(ProjectActions::new(&path).list(2).is_none());
        service.join().unwrap();
    }
}
