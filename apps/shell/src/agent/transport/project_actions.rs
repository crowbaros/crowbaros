// SPDX-License-Identifier: MIT

mod paired;

use super::{
    AgentEvent, ClientRequest, FramedStream, INIT_DEADLINE, MAX_FRAME, Reply, SURFACE_VERSION, Sender,
    read_message_before, read_reply,
};
use crate::agent::types::{
    CopyResponse, FileRequest, FileResult, LaunchOutcome, PairedAnswer, PairedJob, RunFailure, SavedAction,
};
use crowbar_protocol::lever::{
    CancelProjectCopy, CancelProjectScript, CheckWorkFolder, CreateProjectCopy, ErrorCode, LaunchThread, ListProjects,
    MAX_PROJECT_ACTION_COMMAND_BYTES, MAX_PROJECT_ACTIONS, ProjectCopies, ProjectCopy, ProjectScriptRun, RemoveCopies,
    ReviewCopies, RunProjectScript, ThreadState, UpdateProject, WorkFolder, thread_link,
};
use std::{
    collections::HashSet,
    net::Shutdown,
    os::{fd::AsFd, unix::net::UnixStream},
    path::Path,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

const LAUNCH_DEADLINE: Duration = Duration::from_secs(210);
const CANCEL_AGAIN: Duration = Duration::from_millis(100);
const COPY_DEADLINE: Duration = Duration::from_secs(150);
const LOOK_DEADLINE: Duration = Duration::from_secs(15);
const OFFLINE: &str = "Lever is offline. Try again when it reconnects.";

#[derive(Default)]
pub(super) struct LaunchControl(Mutex<Submission>);

#[derive(Default)]
enum Submission {
    #[default]
    Ready,
    Writing(UnixStream),
    Stopped,
}

impl LaunchControl {
    pub(super) fn stop(&self) {
        if let Ok(mut state) = self.0.lock() {
            if let Submission::Writing(peer) = &*state {
                let _ = peer.shutdown(Shutdown::Write);
            }
            *state = Submission::Stopped;
        }
    }

    fn begin_write(&self, stream: &FramedStream) -> Result<(), LaunchOutcome> {
        let mut state = self.0.lock().map_err(|_| LaunchOutcome::Unconfirmed)?;
        if matches!(*state, Submission::Stopped) {
            return Err(LaunchOutcome::Refused("Launch stopped.".into()));
        }
        let peer = stream
            .as_fd()
            .try_clone_to_owned()
            .map_err(|_| LaunchOutcome::Unconfirmed)?;
        *state = Submission::Writing(peer.into());
        Ok(())
    }

    fn submit(
        &self,
        stream: &mut FramedStream,
        request: &ClientRequest,
        deadline: Instant,
    ) -> Result<(), LaunchOutcome> {
        self.begin_write(stream)?;
        let sent = stream.write_frame_before(request, deadline);
        let mut state = self.0.lock().map_err(|_| LaunchOutcome::Unconfirmed)?;
        if matches!(*state, Submission::Writing(_)) {
            *state = Submission::Ready;
        } else if sent.is_err() {
            return Err(LaunchOutcome::Refused("Launch stopped.".into()));
        }
        sent.map_err(|_| LaunchOutcome::Unconfirmed)
    }

    fn stopped(&self) -> bool {
        self.0.lock().is_ok_and(|state| matches!(*state, Submission::Stopped))
    }
}

#[derive(Default)]
pub(super) struct IntegrationControl(Mutex<Submission>);

impl IntegrationControl {
    pub(super) fn stop(&self) {
        let mut state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Submission::Writing(peer) = &*state {
            let _ = peer.shutdown(Shutdown::Both);
        }
        *state = Submission::Stopped;
    }
}

#[derive(Default)]
pub(super) struct CopyControl(Mutex<CopyRequest>);

#[derive(Default, PartialEq, Eq)]
enum CopyRequest {
    #[default]
    Unsent,
    Sent,
    Ended,
}

impl CopyControl {
    fn state(&self) -> MutexGuard<'_, CopyRequest> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn submit(&self, stream: &mut FramedStream, request: &ClientRequest, deadline: Instant) -> bool {
        let mut state = self.state();
        if *state != CopyRequest::Unsent || stream.write_frame_before(request, deadline).is_err() {
            return false;
        }
        *state = CopyRequest::Sent;
        true
    }

    fn running_when_cancelled(&self) -> bool {
        let mut state = self.state();
        if *state == CopyRequest::Unsent {
            *state = CopyRequest::Ended;
        }
        *state == CopyRequest::Sent
    }

    fn end(&self) {
        *self.state() = CopyRequest::Ended;
    }
}

#[derive(Clone)]
pub(crate) struct ProjectActions(Arc<Path>);

impl ProjectActions {
    pub(super) fn new(path: &Path) -> Self {
        Self(path.into())
    }

    fn connect(&self, deadline: Instant) -> Option<FramedStream> {
        let mut stream = FramedStream::connect_before(&self.0, MAX_FRAME, deadline).ok()?;
        stream.handshake_before(SURFACE_VERSION, deadline).ok()?;
        Some(stream)
    }

    pub(super) fn launch(
        &self,
        launch: LaunchThread,
        control: &LaunchControl,
        events: &Sender<AgentEvent>,
    ) -> LaunchOutcome {
        let start = Instant::now();
        let Some(mut stream) = self.connect(start + INIT_DEADLINE) else {
            return LaunchOutcome::Unconfirmed;
        };
        let project = launch.project.clone();
        let turn = launch.message.as_ref().map(|_| 1);
        let request = ClientRequest::LaunchThread(launch);
        if let Err(outcome) = control.submit(&mut stream, &request, start + INIT_DEADLINE) {
            return outcome;
        }
        match reply_before(&mut stream, start + LAUNCH_DEADLINE) {
            Some(Reply::ThreadLaunched(receipt))
                if receipt.project_id == project
                    && receipt.turn == turn
                    && thread_link(&receipt.thread_id, &receipt.title).as_deref() == Some(&receipt.link) =>
            {
                if let Some(turn) = receipt.turn
                    && receipt.state == ThreadState::Working
                    && control.stopped()
                    && !self.stop_launched_turn(&mut stream, &receipt.thread_id, turn)
                {
                    let _ = events.send(AgentEvent::RowRefused {
                        thread: receipt.thread_id.clone(),
                        message: "Could not confirm Stop. Open the new thread to check it.".into(),
                    });
                }
                LaunchOutcome::Started {
                    thread: receipt.thread_id,
                    title: receipt.title,
                }
            }
            Some(Reply::Error { message, .. }) => LaunchOutcome::Refused(message),
            _ => LaunchOutcome::Unconfirmed,
        }
    }

    pub(super) fn prepare_copy(
        &self,
        copy: CreateProjectCopy,
        control: &CopyControl,
    ) -> Result<Box<ProjectCopy>, String> {
        let start = Instant::now();
        let mut stream = self.connect(start + INIT_DEADLINE).ok_or(OFFLINE)?;
        let key = copy.key.clone();
        let request = ClientRequest::CreateProjectCopy(copy);
        let reply = control
            .submit(&mut stream, &request, start + INIT_DEADLINE)
            .then(|| reply_before(&mut stream, start + COPY_DEADLINE))
            .flatten();
        control.end();
        match reply {
            Some(Reply::ProjectCopy { copy }) if copy.key == key => Ok(copy),
            Some(Reply::Error { message, .. }) => Err(message),
            _ => Err("The connection to Lever was lost. Nothing was sent. Try again.".into()),
        }
    }

    pub(super) fn cancel_copy(&self, copy: CancelProjectCopy, control: &CopyControl) {
        let start = Instant::now();
        let request = ClientRequest::CancelProjectCopy(copy);
        while control.running_when_cancelled() && start.elapsed() < COPY_DEADLINE {
            let deadline = Instant::now() + INIT_DEADLINE;
            let reply = self
                .connect(deadline)
                .and_then(|mut stream| exchange(&mut stream, &request, deadline));
            if matches!(reply, Some(Reply::Ok)) {
                return;
            }
            std::thread::sleep(CANCEL_AGAIN);
        }
    }

    pub(super) fn paired(&self, job: PairedJob) -> Result<Box<PairedAnswer>, String> {
        use crowbar_protocol::lever::{PairedThreadsRequest, ThreadListing};
        let request = |action: PairedThreadsRequest| {
            let moving = matches!(action, PairedThreadsRequest::Move { .. });
            let deadline = Instant::now() + if moving { COPY_DEADLINE } else { LOOK_DEADLINE };
            let mut stream = self.connect(Instant::now() + INIT_DEADLINE).ok_or(OFFLINE)?;
            match exchange(&mut stream, &ClientRequest::PairedThreads(Box::new(action)), deadline) {
                Some(Reply::PairedThreads(answer)) => Ok(*answer),
                Some(Reply::Error { message, .. }) => Err(message),
                _ if moving => Err("Move not confirmed. Refresh Paired threads to check the original owner.".into()),
                _ => Err("Lever did not confirm the request. Check the owner and try again.".into()),
            }
        };
        let answer = match job {
            PairedJob::List(owner) => PairedAnswer::List(ThreadListing::load(owner, request)?),
            PairedJob::Connect(destination) => PairedAnswer::List(ThreadListing::refresh(destination, request)?),
            PairedJob::Call(action) => PairedAnswer::Reply(request(action)?),
        };
        Ok(Box::new(answer))
    }

    pub(super) fn linked(
        &self,
        request: Box<crowbar_protocol::lever::LinkedProjectRequest>,
    ) -> Result<Box<crowbar_protocol::lever::LinkedProjectReply>, String> {
        use crowbar_protocol::lever::LinkedProjectRequest;
        let keyed =
            matches!(request.as_ref(), LinkedProjectRequest::Visit { operation, .. } if operation.key().is_some());
        let deadline = Instant::now() + LOOK_DEADLINE;
        let mut stream = self.connect(Instant::now() + INIT_DEADLINE).ok_or(OFFLINE)?;
        match exchange(&mut stream, &ClientRequest::LinkedProject(request), deadline) {
            Some(Reply::LinkedProject(answer)) => Ok(answer),
            Some(Reply::Error { message, .. }) => Err(message),
            _ if keyed => Err(
                "Lever did not confirm the result. The owner may still be processing the message. Wait, then choose Check receipt before sending again.".into(),
            ),
            _ => Err("Lever did not confirm the request. Check the destination and try again.".into()),
        }
    }

    pub(super) fn work_folder(&self, folder: CheckWorkFolder) -> Result<Box<WorkFolder>, String> {
        let deadline = Instant::now() + LOOK_DEADLINE;
        let mut stream = self.connect(deadline).ok_or(OFFLINE)?;
        match exchange(&mut stream, &ClientRequest::CheckWorkFolder(folder), deadline) {
            Some(Reply::WorkFolder(folder)) => Ok(folder),
            Some(Reply::Error { message, .. }) => Err(message),
            _ => Err("Lever did not answer.".into()),
        }
    }

    pub(super) fn review_files(&self, request: FileRequest) -> Result<FileResult, String> {
        let start = Instant::now();
        let mut stream = self.connect(start + INIT_DEADLINE).ok_or(OFFLINE)?;
        exchange_files(&mut stream, request, start)
    }

    pub(super) fn versions(&self, query: crowbar_protocol::lever::VersionsRequest) -> Result<CopyResponse, String> {
        let deadline = Instant::now() + COPY_DEADLINE;
        let mut stream = self.connect(deadline).ok_or(OFFLINE)?;
        match exchange(&mut stream, &ClientRequest::Versions(query.clone()), deadline) {
            Some(Reply::Versions(review)) if review.answers(&query) => Ok(CopyResponse::Versions(review)),
            Some(Reply::Error { message, .. }) => Err(message),
            _ => Err("Lever didn’t confirm the result. Compare the versions again.".into()),
        }
    }

    pub(super) fn integrate(
        &self,
        mut request: crowbar_protocol::lever::IntegrateCopies,
        control: &IntegrationControl,
    ) -> Result<CopyResponse, String> {
        use crowbar_protocol::lever::IntegrationAction;
        let start = Instant::now() + INIT_DEADLINE;
        let mut stream = self.connect(start).ok_or(OFFLINE)?;
        {
            let mut state = control.0.lock().map_err(|_| OFFLINE)?;
            if matches!(*state, Submission::Stopped) {
                return Err("Cancelled.".into());
            }
            let peer = stream.as_fd().try_clone_to_owned().map_err(|_| OFFLINE)?;
            *state = Submission::Writing(peer.into());
        }
        let deadline = start + Duration::from_secs(210);
        let mut check = None;
        let unknown = "Lever didn’t confirm the result. Review saved results before trying again.";
        if let IntegrationAction::Check { point, script, .. } = &request.action {
            let command = ClientRequest::IntegrateCopies(request.clone());
            match exchange(&mut stream, &command, deadline) {
                Some(Reply::ProjectScript(run))
                    if run.project == request.project
                        && run.script_id == *script
                        && !run.setup
                        && run.status.finished() =>
                {
                    check = Some(run);
                }
                Some(Reply::Error { message, .. }) => return Err(message),
                _ => return Err(unknown.into()),
            }
            request.action = IntegrationAction::Review { point: point.clone() };
        }
        let message = match exchange(&mut stream, &ClientRequest::IntegrateCopies(request), deadline) {
            Some(Reply::CopyIntegration(view)) => return Ok(CopyResponse::Integration { view, check }),
            Some(Reply::Error { message, .. }) => message,
            _ if check.is_some() => "Lever didn’t confirm the review. Review the saved result again.".into(),
            _ => unknown.into(),
        };
        match check {
            Some(run) => Ok(CopyResponse::CheckWithoutReview { run, message }),
            None => Err(message),
        }
    }

    pub(super) fn manage_copies(
        &self,
        target: ReviewCopies,
        confirmation: Option<String>,
    ) -> Result<CopyResponse, String> {
        let deadline = Instant::now() + COPY_DEADLINE;
        let mut stream = self.connect(deadline).ok_or(OFFLINE)?;
        let request = match confirmation {
            Some(confirmation) => ClientRequest::RemoveCopies(RemoveCopies { confirmation }),
            None => ClientRequest::ReviewCopies(target.clone()),
        };
        match exchange(&mut stream, &request, deadline) {
            Some(Reply::CopyReview(review)) if review.target == target => Ok(CopyResponse::Review(review)),
            Some(Reply::CopiesRemoved { copies }) if matches!(request, ClientRequest::RemoveCopies(_)) => {
                Ok(CopyResponse::Removed(copies))
            }
            Some(Reply::Error { message, .. }) => Err(message),
            _ => Err("Lever didn’t confirm the result. Check the copies again.".into()),
        }
    }

    pub(super) fn find_copy(&self, project: String, id: String) -> Option<Box<ProjectCopy>> {
        let deadline = Instant::now() + LOOK_DEADLINE;
        let request = ClientRequest::ProjectCopies(ProjectCopies {
            project,
            before: None,
            id: Some(id.clone()),
        });
        let Reply::ProjectCopies { copies, .. } = exchange(&mut self.connect(deadline)?, &request, deadline)? else {
            return None;
        };
        let mut copies = copies.into_iter().map(|row| row.copy);
        copies.find(|copy| copy.id == id).map(Box::new)
    }

    fn stop_launched_turn(&self, stream: &mut FramedStream, thread: &str, turn: u64) -> bool {
        let stop = ClientRequest::Stop {
            thread: thread.into(),
            turn: Some(turn),
        };
        let deadline = Instant::now() + INIT_DEADLINE;
        let reply = exchange(stream, &stop, deadline).or_else(|| {
            self.connect(deadline)
                .and_then(|mut peer| exchange(&mut peer, &stop, deadline))
        });
        matches!(reply, Some(Reply::Ok))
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
                if !seen.insert(project.id.clone()) || project.scripts.len() > MAX_PROJECT_ACTIONS {
                    return None;
                }
                for script in project.scripts {
                    let folder = script.folder.unwrap_or_else(|| project.path.clone());
                    if (folder != project.path && !project.folders.contains(&folder))
                        || !UpdateProject::valid_name(&script.name)
                        || [&folder, &script.command].iter().any(|s| {
                            s.is_empty()
                                || s.len() > MAX_PROJECT_ACTION_COMMAND_BYTES
                                || s.chars().any(UpdateProject::unsafe_character)
                        })
                    {
                        continue;
                    }
                    let copies = project
                        .copies
                        .iter()
                        .filter(|copy| copy.folder == folder && !copy.path.chars().any(UpdateProject::unsafe_character))
                        .cloned()
                        .collect();
                    actions.push(Arc::new(SavedAction {
                        project: project.id.clone(),
                        project_name: project.name.clone(),
                        script_id: script.id,
                        name: script.name,
                        folder,
                        command: script.command,
                        copies,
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

    pub(crate) fn run(
        &self,
        action: &SavedAction,
        copy: Option<&str>,
        request_id: String,
    ) -> Result<ProjectScriptRun, RunFailure> {
        let start = Instant::now() + INIT_DEADLINE;
        let Some(mut stream) = self.connect(start) else {
            return Err(RunFailure::Refused(
                "Lever is offline. Try again when it reconnects.".into(),
            ));
        };
        let request = ClientRequest::RunProjectScript(RunProjectScript {
            project: action.project.clone(),
            script_id: action.script_id.clone(),
            expected_revision: Some(action.revision.clone()),
            thread_id: None,
            copy_path: copy.map(str::to_owned),
            setup: false,
            request_id: Some(request_id),
        });
        match exchange(&mut stream, &request, start + Duration::from_secs(180)) {
            Some(Reply::ProjectScript(run))
                if run.project == action.project
                    && run.script_id == action.script_id
                    && run.cwd == action.destination(copy)
                    && run.command == action.command
                    && run.status.finished() =>
            {
                Ok(*run)
            }
            Some(Reply::Error {
                code: ErrorCode::ProjectChanged,
                message,
                ..
            }) => Err(RunFailure::Changed(message)),
            Some(Reply::Error { message, .. }) => Err(RunFailure::Refused(message)),
            _ => Err(RunFailure::Lost(
                "Lost the result. Check the project before running the action again.".into(),
            )),
        }
    }

    pub(crate) fn stop(&self, run_id: &str) -> Result<(), String> {
        let deadline = Instant::now() + INIT_DEADLINE;
        let request = ClientRequest::CancelProjectScript(CancelProjectScript { run_id: run_id.into() });
        let reply = self
            .connect(deadline)
            .and_then(|mut stream| exchange(&mut stream, &request, deadline));
        match reply {
            Some(Reply::Ok) => Ok(()),
            Some(Reply::Error { message, .. }) => Err(message),
            _ => Err("Could not confirm Stop. Try again.".into()),
        }
    }
}

fn exchange_files(stream: &mut FramedStream, request: FileRequest, start: Instant) -> Result<FileResult, String> {
    let (request, timeout) = match request {
        FileRequest::Preview(request) => (ClientRequest::PreviewRecoveryPoint(request), LOOK_DEADLINE),
        FileRequest::Restore(request) => (ClientRequest::RestoreRecoveryPoint(request), COPY_DEADLINE),
    };
    match exchange(stream, &request, start + timeout) {
        Some(Reply::RecoveryPreview(view)) => Ok(FileResult::Preview(view)),
        Some(Reply::RecoveredFiles(done)) => Ok(FileResult::Restored(Box::new(done))),
        Some(Reply::Error { message, .. }) => Err(message),
        _ => Err("Lever couldn’t confirm the result. Review the files before trying again.".into()),
    }
}

fn exchange(stream: &mut FramedStream, request: &ClientRequest, deadline: Instant) -> Option<Reply> {
    stream.write_frame_before(request, deadline).ok()?;
    reply_before(stream, deadline)
}

fn reply_before(stream: &mut FramedStream, deadline: Instant) -> Option<Reply> {
    read_reply(stream, |stream| read_message_before(stream, deadline), |_, _| Ok(())).ok()
}

#[cfg(test)]
pub(crate) mod tests {
    mod paired;

    use super::*;
    use crowbar_ipc::frames::{encode_frame, state_version};
    use crowbar_protocol::lever::{CopyStart, ProjectInfo, ProjectPage, ProjectScript, ProjectScriptStatus};
    use std::{
        io::{Read, Write},
        os::unix::net::UnixListener,
    };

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

    pub(crate) fn check_then_lose_review(
        check: crowbar_protocol::lever::IntegrateCopies,
        run: ProjectScriptRun,
        refusal: Option<&str>,
    ) -> Result<CopyResponse, String> {
        use crowbar_protocol::lever::IntegrationAction;
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("lever");
        let listener = UnixListener::bind(&path).unwrap();
        let projects = ProjectActions::new(&path);
        let waiting = std::thread::spawn({
            let check = check.clone();
            move || projects.integrate(check, &IntegrationControl::default())
        });
        let mut peer = connect(&listener);
        assert_eq!(request(&mut peer), ClientRequest::IntegrateCopies(check.clone()));
        peer.write_all(&encode_frame(&Reply::ProjectScript(Box::new(run))))
            .unwrap();
        let IntegrationAction::Check { point, .. } = check.action else {
            panic!()
        };
        let ClientRequest::IntegrateCopies(review) = request(&mut peer) else {
            panic!()
        };
        assert_eq!(review.project, check.project);
        assert_eq!(review.action, IntegrationAction::Review { point });
        if let Some(message) = refusal {
            peer.write_all(&encode_frame(&Reply::Error {
                code: ErrorCode::Refused,
                message: message.into(),
                request: None,
                thread: None,
            }))
            .unwrap();
        }
        drop(peer);
        drop(listener);
        waiting.join().unwrap()
    }

    #[test]
    fn selective_undo_waits_for_the_write_receipt_beyond_the_preview_deadline() {
        let (client, mut peer) = UnixStream::pair().unwrap();
        let mut stream = FramedStream::from_stream(client, MAX_FRAME);
        let restore = serde_json::from_value(serde_json::json!({
            "thread":"story", "turn":1, "digest":"confirmed"
        }))
        .unwrap();
        let done = serde_json::from_value(serde_json::json!({
            "thread":"story", "turn":1, "restored":["draft"], "restore":"saved"
        }))
        .unwrap();
        peer.write_all(&encode_frame(&Reply::RecoveredFiles(done))).unwrap();
        let started = Instant::now().checked_sub(LOOK_DEADLINE).unwrap();
        let result = exchange_files(&mut stream, FileRequest::Restore(restore), started);
        assert!(
            matches!(&result, Ok(FileResult::Restored(done)) if done.restore.as_deref() == Some("saved")),
            "{result:?}"
        );
        assert!(matches!(request(&mut peer), ClientRequest::RestoreRecoveryPoint(_)));
        let preview = serde_json::from_value(serde_json::json!({"thread":"story", "turn":1})).unwrap();
        let page = serde_json::from_value(serde_json::json!({
            "thread":"story", "turn":1, "at":1, "folders":["/Book"], "base":"/Book", "digest":"first", "files":[]
        }))
        .unwrap();
        peer.write_all(&encode_frame(&Reply::RecoveryPreview(page))).unwrap();
        assert!(exchange_files(&mut stream, FileRequest::Preview(preview), started).is_err());
    }

    #[test]
    fn a_linked_message_with_no_answer_keeps_the_receipt_check_as_the_next_step() {
        use crowbar_protocol::lever::{
            FleetDestination, FleetMachine, FleetPair, LinkedProject, LinkedProjectRequest, MachineId, ProjectPlace,
            ProjectVisit,
        };
        let machine = |name: &str| FleetMachine {
            name: name.into(),
            id: MachineId(name.into()),
        };
        let link = LinkedProject {
            local: "here".into(),
            name: "Book".into(),
            destination: FleetDestination {
                address: "127.0.0.1:1234".parse().unwrap(),
                pair: FleetPair {
                    local: machine("Reader"),
                    peer: machine("Writer"),
                    pairing: "agreed".into(),
                },
            },
            place: ProjectPlace {
                owner: machine("Writer").id,
                project: "there".into(),
                folder: "/work/Book".into(),
                identity: "checked".into(),
            },
        };
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("lever");
        let listener = UnixListener::bind(&path).unwrap();
        let projects = ProjectActions::new(&path);
        for operation in [
            ProjectVisit::Launch {
                key: "first".into(),
                text: "Read the chapter".into(),
                require_images: false,
                expected: Default::default(),
            },
            ProjectVisit::Resolve { key: "first".into() },
        ] {
            let action = Box::new(LinkedProjectRequest::Visit {
                link: link.clone(),
                operation: Box::new(operation),
            });
            std::thread::scope(|scope| {
                let peer = scope.spawn(|| request(&mut connect(&listener)));
                let reason = projects.linked(action.clone()).unwrap_err();
                assert!(matches!(peer.join().unwrap(), ClientRequest::LinkedProject(seen) if seen == action));
                assert!(
                    reason.contains("may still") && reason.contains("Check receipt"),
                    "{reason}"
                );
            });
        }
    }

    #[test]
    fn stopping_a_pending_apply_disconnects_that_request_and_leaves_the_outcome_for_review() {
        use crowbar_protocol::lever::{IntegrateCopies, IntegrationAction};
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("lever");
        let listener = UnixListener::bind(&path).unwrap();
        let projects = ProjectActions::new(&path);
        let control = Arc::new(IntegrationControl::default());
        let apply = IntegrateCopies {
            project: "book".into(),
            goal: None,
            action: IntegrationAction::Apply {
                copies: vec!["c-first".into()],
                selected: vec!["a".repeat(24)],
                preview: "b".repeat(64),
            },
        };
        let waiting = std::thread::spawn({
            let (control, apply) = (control.clone(), apply.clone());
            move || projects.integrate(apply, &control)
        });
        let mut peer = connect(&listener);
        let ClientRequest::IntegrateCopies(seen) = request(&mut peer) else {
            panic!()
        };
        assert_eq!(seen, apply);
        control.stop();
        assert_eq!(peer.read(&mut [0]).unwrap(), 0);
        assert!(
            waiting
                .join()
                .unwrap()
                .is_err_and(|reason| reason.contains("Review saved results"))
        );
    }

    #[test]
    fn global_stop_prevents_a_launch_write_even_after_the_worker_clears_the_handshake() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("lever");
        let listener = UnixListener::bind(&path).unwrap();
        let server = std::thread::spawn(move || connect(&listener));
        let mut stream = ProjectActions::new(&path)
            .connect(Instant::now() + INIT_DEADLINE)
            .unwrap();
        let mut peer = server.join().unwrap();
        let control = LaunchControl::default();
        control.begin_write(&stream).unwrap();
        control.stop();
        let request = ClientRequest::LaunchThread(LaunchThread {
            plain_talk: true,
            message: Some("Check dates".into()),
            request_id: Some("first".into()),
            ..Default::default()
        });
        assert!(
            stream
                .write_frame_before(&request, Instant::now() + INIT_DEADLINE)
                .is_err()
        );
        assert_eq!(peer.read(&mut [0]).unwrap(), 0);
        assert!(control.stopped());
    }

    #[test]
    fn a_copy_cancelled_before_it_is_sent_never_reaches_lever() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("lever");
        let listener = UnixListener::bind(&path).unwrap();
        let projects = ProjectActions::new(&path);
        let control = Arc::new(CopyControl::default());
        let copy = CreateProjectCopy {
            project: "one".into(),
            key: "draft".into(),
            folder: None,
            start: CopyStart::Current,
            branch: None,
            exclude: Vec::new(),
            compare_with: None,
        };
        let making = std::thread::spawn({
            let (projects, control) = (projects.clone(), control.clone());
            move || projects.prepare_copy(copy, &control)
        });
        let (mut opening, _) = listener.accept().unwrap();
        opening.set_read_timeout(Some(INIT_DEADLINE)).unwrap();
        let version = crate::agent::wire::read_frame(&mut opening).unwrap();
        let cancel = CancelProjectCopy {
            project: "one".into(),
            key: "draft".into(),
        };
        projects.cancel_copy(cancel, &control);
        listener.set_nonblocking(true).unwrap();
        assert_eq!(listener.accept().unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
        opening.write_all(&encode_frame(&version)).unwrap();
        assert_eq!(opening.read(&mut [0]).unwrap(), 0);
        assert!(making.join().unwrap().is_err());
    }

    pub(crate) fn serve_actions(
        path: &Path,
        answers: Vec<Reply>,
    ) -> (crate::agent::CommandSender, std::thread::JoinHandle<Vec<ClientRequest>>) {
        let listener = UnixListener::bind(path).unwrap();
        let service = std::thread::spawn(move || {
            let ask = |answer: Reply| {
                let mut peer = connect(&listener);
                let asked = request(&mut peer);
                peer.write_all(&encode_frame(&answer)).unwrap();
                asked
            };
            answers.into_iter().map(ask).collect()
        });
        let sender = crate::agent::CommandSender {
            projects: ProjectActions::new(path),
            tx: std::sync::mpsc::channel().0,
            drafts: None,
        };
        (sender, service)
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
            let ClientRequest::RunProjectScript(asked) = request(&mut peer) else {
                panic!()
            };
            assert!(asked.request_id.is_some());
            assert_eq!(
                asked,
                RunProjectScript {
                    project: "two".into(),
                    script_id: "make".into(),
                    expected_revision: Some("current".into()),
                    thread_id: None,
                    copy_path: None,
                    setup: false,
                    request_id: asked.request_id.clone(),
                }
            );
            let run = ProjectScriptRun {
                request_id: asked.request_id,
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
                stdout_omitted_bytes: 0,
                stderr_omitted_bytes: 0,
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
        assert_eq!(
            projects.run(action, None, "first".into()).unwrap().status,
            ProjectScriptStatus::Succeeded
        );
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
            client.run(&actions[0], None, "first".into()).unwrap_err(),
            RunFailure::Refused("Project changed. Review the saved command.".into())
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
