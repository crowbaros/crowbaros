// SPDX-License-Identifier: MIT
//! Lever person-socket client, live `watch` event stream, the requests Lever
//! Settings makes of Base's launcher service (a harness's sign-in, and saving
//! where the Agent's surface shows), and `LeverBackend` seam for displayless
//! tests.

pub(crate) mod home;

use crate::drawer_place::{DrawerPlace, default_drawer_path, file_fingerprint, read_drawer_place_at};
use crowbar_actions::vendor_apps::VendorAppDetails;
use crowbar_ipc::frames::{FrameError, FramedStream, LARGE_MAX_FRAME, VERSION_1};
use crowbar_ipc::line::line_exchange_with_timeouts;
use crowbar_protocol::launcher::{self, AGENT_SIGN_IN_DESKTOP, Done, PersonRequest};
use crowbar_protocol::lever::{
    AccessChange, AgentHomeReply, AgentHomeRequest, CapabilitySettings, CapabilityStatus, ClientRequest, CopyStorage,
    DelegationSettings, EffortInfo, Event, Guidance, GuidanceTarget, HarnessInstanceConfig, HarnessInstanceStatus,
    InstanceAccess, InstancesSnapshot, ListProjects, NewThreadStart, Offer, ProjectCapabilityPolicy,
    ProjectCapabilityQuery, ProjectCapabilityStatus, ProjectDelegation, ProjectInfo, ProjectSummary, ProviderConfig,
    Reply, SecretValue, ServerMessage, SetCopyRetention, SetProjectStart, StatusInfo, TitleModel, UpdateProject,
    read_reply,
};
use crowbar_vendor_apps::RecipeRevision;
use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

const EDITOR: &str = "com.crowbaros.Editor.desktop";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
const WATCH_POLL_TIMEOUT: Duration = Duration::from_millis(400);
pub(crate) const RECONNECT_HINT: &str =
    "Open Monitor → Services & Storage.\nChoose Start beside crowbar-lever if it’s stopped.";
const RECONNECT_DELAY: Duration = Duration::from_secs(1);
const LAUNCHER_READ_TIMEOUT: Duration = Duration::from_secs(launcher::LAUNCH_TIMEOUT.as_secs() + 1);
const LAUNCHER_WRITE_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum BackendError {
    Disconnected(String),
    Refused { code: String, message: String },
    Transport(String),
}

impl BackendError {
    pub(crate) fn message(&self) -> &str {
        match self {
            Self::Disconnected(msg) | Self::Transport(msg) | Self::Refused { message: msg, .. } => msg,
        }
    }
}

impl fmt::Display for BackendError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Disconnected(msg) => write!(f, "{msg}"),
            Self::Refused { message, .. } => write!(f, "{message}"),
            Self::Transport(msg) => write!(f, "{msg}"),
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) enum LiveEvent {
    Connected {
        status: Box<StatusInfo>,
        snapshot: Box<InstancesSnapshot>,
    },
    Disconnected(String),
    Instances(Box<InstancesSnapshot>),
    Models(Box<Offer>),
    Projects(Result<Vec<ProjectSummary>, String>),
    DrawerPlace(DrawerPlace),
    Providers(Box<CapabilityStatus>),
    ProviderError(String),
}

pub(crate) trait LeverBackend: Send + Sync {
    #[cfg(any(test, feature = "gallery"))]
    fn status(&self) -> Result<StatusInfo, BackendError>;
    #[cfg(any(test, feature = "gallery"))]
    fn instances(&self) -> Result<InstancesSnapshot, BackendError>;
    fn check_instances(&self, id: Option<&str>) -> Result<InstancesSnapshot, BackendError>;
    fn add_instance(
        &self,
        instance: HarnessInstanceConfig,
        secrets: BTreeMap<String, SecretValue>,
    ) -> Result<HarnessInstanceStatus, BackendError>;
    fn update_instance(&self, instance: HarnessInstanceConfig) -> Result<HarnessInstanceStatus, BackendError> {
        self.save_instance(instance, None)
    }
    fn instance_access(&self, id: &str, change: Option<AccessChange>) -> Result<InstanceAccess, BackendError>;
    fn instance_revision(&self, instance: &HarnessInstanceConfig) -> Result<String, BackendError>;
    fn save_instance(
        &self,
        instance: HarnessInstanceConfig,
        revision: Option<String>,
    ) -> Result<HarnessInstanceStatus, BackendError>;
    fn remove_instance(&self, id: &str) -> Result<(), BackendError>;
    fn reset_instance(&self, id: &str) -> Result<HarnessInstanceStatus, BackendError>;
    fn set_instance_secret(
        &self,
        instance: &str,
        name: &str,
        value: SecretValue,
    ) -> Result<HarnessInstanceStatus, BackendError>;
    fn remove_instance_secret(&self, instance: &str, name: &str) -> Result<HarnessInstanceStatus, BackendError>;
    fn set_free_models(&self, instance: &str, enabled: bool) -> Result<(), BackendError>;
    fn models(&self, instance: &str, refresh: bool, include_hidden: bool) -> Result<Offer, BackendError> {
        self.models_in(None, instance, refresh, include_hidden)
    }
    fn models_in(
        &self,
        cwd: Option<&str>,
        instance: &str,
        refresh: bool,
        include_hidden: bool,
    ) -> Result<Offer, BackendError>;
    fn efforts(&self, instance: &str, model: &str) -> Result<Vec<EffortInfo>, BackendError> {
        self.efforts_in(None, instance, model)
    }
    fn efforts_in(&self, cwd: Option<&str>, instance: &str, model: &str) -> Result<Vec<EffortInfo>, BackendError>;
    fn set_project_start(&self, change: SetProjectStart) -> Result<(), BackendError>;
    fn project_info(&self, project: &str) -> Result<ProjectInfo, BackendError>;
    fn update_project(&self, change: UpdateProject) -> Result<String, BackendError>;
    fn set_new_thread(&self, new_thread: NewThreadStart) -> Result<NewThreadStart, BackendError>;
    fn copy_storage(&self) -> Result<CopyStorage, BackendError>;
    fn set_copy_retention(&self, change: SetCopyRetention) -> Result<(), BackendError>;
    fn set_delegation(&self, expected: DelegationSettings, delegation: DelegationSettings) -> Result<(), BackendError>;
    fn set_project_delegation(
        &self,
        expected: Vec<ProjectDelegation>,
        projects: Vec<ProjectDelegation>,
    ) -> Result<(), BackendError>;
    fn set_title_model(&self, titles: TitleModel) -> Result<TitleModel, BackendError>;
    fn launch_sign_in(&self, instance_id: &str) -> Result<(), BackendError>;
    /// A vendor app's recipe and where it downloads from: the `vendor-apps
    /// show` action.
    fn vendor_app(&self, recipe: &str) -> Result<VendorAppDetails, BackendError>;
    /// Carries out a vendor app's recipe: the `vendor-apps install` action,
    /// with its output as it comes. Blocks until the install ends.
    fn install_vendor_app(
        &self,
        recipe: &str,
        revision: RecipeRevision,
        on_output: &mut (dyn FnMut(&str) + Send),
    ) -> Result<(), BackendError>;
    fn read_drawer_place(&self) -> DrawerPlace;
    fn write_drawer_place(&self, place: DrawerPlace) -> Result<(), BackendError>;
    fn agent_home(&self, request: AgentHomeRequest) -> Result<AgentHomeReply, BackendError>;
    fn paired_home(&self, query: home::Query) -> Result<home::Answer, BackendError>;
    fn project_guidance(&self, project: &str) -> Result<Guidance, BackendError>;
    fn open_file(&self, path: &str) -> Result<(), BackendError>;
    fn capability_request(&self, request: ClientRequest) -> Result<CapabilityStatus, BackendError>;
    fn project_capability_status(&self, folder: &str) -> Result<ProjectCapabilityStatus, BackendError>;
    fn set_project_capabilities(
        &self,
        expected: Vec<ProjectCapabilityPolicy>,
        projects: Vec<ProjectCapabilityPolicy>,
    ) -> Result<CapabilityStatus, BackendError> {
        self.capability_request(ClientRequest::SetProjectCapabilities { expected, projects })
    }
    fn add_provider(
        &self,
        provider: ProviderConfig,
        api_key: Option<SecretValue>,
    ) -> Result<CapabilityStatus, BackendError> {
        self.capability_request(ClientRequest::AddProvider { provider, api_key })
    }
    fn update_provider(
        &self,
        provider: ProviderConfig,
        expected: &ProviderConfig,
    ) -> Result<CapabilityStatus, BackendError> {
        self.capability_request(ClientRequest::UpdateProvider {
            provider,
            expected: Some(Box::new(expected.clone())),
        })
    }
    fn remove_provider(&self, expected: &ProviderConfig) -> Result<CapabilityStatus, BackendError> {
        self.capability_request(ClientRequest::RemoveProvider {
            id: expected.id.clone(),
            expected: Some(Box::new(expected.clone())),
        })
    }
    fn set_provider_secret(
        &self,
        expected: &ProviderConfig,
        value: SecretValue,
    ) -> Result<CapabilityStatus, BackendError> {
        self.capability_request(ClientRequest::SetProviderSecret {
            provider: expected.id.clone(),
            expected: Some(Box::new(expected.clone())),
            value,
        })
    }
    fn remove_provider_secret(&self, expected: &ProviderConfig) -> Result<CapabilityStatus, BackendError> {
        self.capability_request(ClientRequest::RemoveProviderSecret {
            provider: expected.id.clone(),
            expected: Some(Box::new(expected.clone())),
        })
    }
    fn set_capabilities(&self, capabilities: CapabilitySettings) -> Result<CapabilityStatus, BackendError> {
        self.capability_request(ClientRequest::SetCapabilities { capabilities })
    }
}

pub(crate) struct LiveLeverBackend {
    socket: PathBuf,
    drawer_path: Option<PathBuf>,
    launcher_socket: PathBuf,
}

impl LiveLeverBackend {
    #[cfg(test)]
    pub(crate) fn new(socket: PathBuf, drawer_path: Option<PathBuf>, launcher_socket: PathBuf) -> Self {
        Self {
            socket,
            drawer_path,
            launcher_socket,
        }
    }

    pub(crate) fn system(socket_override: Option<PathBuf>) -> Self {
        Self {
            socket: socket_override.unwrap_or_else(crowbar_protocol::lever::default_person_socket_path),
            drawer_path: default_drawer_path(),
            launcher_socket: crowbar_actions::apps::default_launcher_socket_path(),
        }
    }

    fn connect(&self, deadline: Instant) -> Result<FramedStream, BackendError> {
        let mut stream = FramedStream::connect_before(&self.socket, LARGE_MAX_FRAME, deadline).map_err(|e| {
            BackendError::Disconnected(format!(
                "Lever is not running ({e}). Start Lever to view or change harness settings."
            ))
        })?;
        stream
            .handshake_before(VERSION_1, deadline)
            .map_err(|e| BackendError::Disconnected(format!("Could not speak to Lever: {e}")))?;
        Ok(stream)
    }

    fn request(&self, req: &ClientRequest) -> Result<Reply, BackendError> {
        self.request_before(req, Instant::now() + REQUEST_TIMEOUT)
    }

    fn request_before(&self, req: &ClientRequest, deadline: Instant) -> Result<Reply, BackendError> {
        exchange_before(&mut self.connect(deadline)?, req, deadline)
    }

    /// Spawns a background watcher thread that subscribes to Lever's `watch`
    /// stream and tracks changes to `drawer.json`, reconnecting if Lever
    /// restarts. Stops automatically once the receiver is dropped.
    pub(crate) fn spawn_watcher(self: &Arc<Self>, tx: async_channel::Sender<LiveEvent>) {
        let backend = Arc::clone(self);
        let err_tx = tx.clone();
        if let Err(err) = std::thread::Builder::new()
            .name("lever-settings-watch".into())
            .spawn(move || {
                let mut last_drawer_fp = backend.drawer_path.as_deref().and_then(file_fingerprint);
                let mut sent_initial_disconnect = false;

                loop {
                    if tx.is_closed() {
                        break;
                    }
                    let deadline = Instant::now() + REQUEST_TIMEOUT;
                    let Ok(mut stream) = backend.connect(deadline) else {
                        if !sent_initial_disconnect {
                            sent_initial_disconnect = true;
                            if tx
                                .send_blocking(LiveEvent::Disconnected(RECONNECT_HINT.into()))
                                .is_err()
                            {
                                break;
                            }
                        }
                        if check_drawer_change(&backend, &mut last_drawer_fp, &tx).is_err() {
                            break;
                        }
                        std::thread::sleep(RECONNECT_DELAY);
                        continue;
                    };

                    let mut initial_events = Vec::new();
                    let init = (|| -> Result<(StatusInfo, InstancesSnapshot), BackendError> {
                        stream
                            .write_frame_before(&ClientRequest::Status, deadline)
                            .map_err(|e| BackendError::Disconnected(e.to_string()))?;
                        let status = match read_next_reply(&mut stream, deadline)? {
                            Reply::Status(s) => s,
                            other => {
                                return Err(BackendError::Transport(format!(
                                    "Unexpected reply to status: {other:?}"
                                )));
                            }
                        };
                        // Subscribe to watch before fetching instances so concurrent edits are not missed.
                        stream
                            .write_frame_before(&ClientRequest::Watch, deadline)
                            .map_err(|e| BackendError::Disconnected(e.to_string()))?;
                        let _ = read_next_reply(&mut stream, deadline)?;
                        stream
                            .write_frame_before(&ClientRequest::Instances, deadline)
                            .map_err(|e| BackendError::Disconnected(e.to_string()))?;
                        let snapshot = match read_next_reply(&mut stream, deadline)? {
                            Reply::Instances(s) => s,
                            other => {
                                return Err(BackendError::Transport(format!(
                                    "Unexpected reply to instances: {other:?}"
                                )));
                            }
                        };
                        for request in [ClientRequest::CapabilityStatus, ClientRequest::Projects { watch: true }] {
                            stream
                                .write_frame_before(&request, deadline)
                                .map_err(|e| BackendError::Disconnected(e.to_string()))?;
                            let reply = read_reply(
                                &mut stream,
                                |stream| {
                                    stream
                                        .read_frame_before(deadline)
                                        .map_err(|e| BackendError::Disconnected(e.to_string()))
                                },
                                |_, event| {
                                    initial_events.extend(live_event(event));
                                    Ok(())
                                },
                            )?;
                            initial_events.push(match (request, reply) {
                                (ClientRequest::CapabilityStatus, Reply::CapabilityStatus(status)) => {
                                    LiveEvent::Providers(Box::new(status))
                                }
                                (ClientRequest::CapabilityStatus, Reply::Error { message, .. }) => {
                                    LiveEvent::ProviderError(message)
                                }
                                (ClientRequest::CapabilityStatus, _) => {
                                    LiveEvent::ProviderError("Lever could not read the capability settings.".into())
                                }
                                (_, Reply::Projects { projects, .. }) => LiveEvent::Projects(Ok(projects)),
                                (_, Reply::Error { message, .. }) => LiveEvent::Projects(Err(message)),
                                _ => LiveEvent::Projects(Err(
                                    "Lever could not list projects. Reopen Lever Settings to try again.".into(),
                                )),
                            });
                        }
                        Ok((status, snapshot))
                    })();

                    let (status, snapshot) = match init {
                        Ok(pair) => pair,
                        Err(err) => {
                            if !sent_initial_disconnect {
                                sent_initial_disconnect = true;
                                if tx.send_blocking(LiveEvent::Disconnected(err.to_string())).is_err() {
                                    break;
                                }
                            }
                            std::thread::sleep(RECONNECT_DELAY);
                            continue;
                        }
                    };

                    if tx
                        .send_blocking(LiveEvent::Connected {
                            status: Box::new(status),
                            snapshot: Box::new(snapshot),
                        })
                        .is_err()
                    {
                        break;
                    }
                    for event in initial_events {
                        if tx.send_blocking(event).is_err() {
                            return;
                        }
                    }
                    let _ = stream.set_read_timeout(Some(WATCH_POLL_TIMEOUT));

                    loop {
                        if tx.is_closed() {
                            return;
                        }
                        if check_drawer_change(&backend, &mut last_drawer_fp, &tx).is_err() {
                            return;
                        }
                        match stream.read_frame::<ServerMessage>() {
                            Ok(ServerMessage::Event(event)) => {
                                if let Some(event) = live_event(event)
                                    && tx.send_blocking(event).is_err()
                                {
                                    return;
                                }
                            }
                            Ok(_) => {}
                            Err(FrameError::TimedOut) => {
                                if stream.is_peer_closed() {
                                    break;
                                }
                            }
                            Err(FrameError::Io(ref err))
                                if err.kind() == std::io::ErrorKind::WouldBlock
                                    || err.kind() == std::io::ErrorKind::TimedOut =>
                            {
                                if stream.is_peer_closed() {
                                    break;
                                }
                            }
                            Err(_) => break,
                        }
                    }

                    sent_initial_disconnect = true;
                    if tx
                        .send_blocking(LiveEvent::Disconnected(RECONNECT_HINT.into()))
                        .is_err()
                    {
                        break;
                    }
                    std::thread::sleep(RECONNECT_DELAY);
                }
            })
        {
            eprintln!("Lever Settings: failed to start watcher thread: {err}");
            let _ = err_tx.send_blocking(LiveEvent::Disconnected(format!("Could not start Lever watcher: {err}")));
        }
    }
}

fn live_event(event: Event) -> Option<LiveEvent> {
    match event {
        Event::Instances(snapshot) => Some(LiveEvent::Instances(Box::new(snapshot))),
        Event::Models(offer) => Some(LiveEvent::Models(Box::new(offer))),
        Event::Projects { projects, .. } => Some(LiveEvent::Projects(Ok(projects))),
        Event::CapabilityStatus(status) => Some(LiveEvent::Providers(Box::new(status))),
        _ => None,
    }
}

fn check_drawer_change(
    backend: &LiveLeverBackend,
    last_fp: &mut Option<(Option<std::time::SystemTime>, u64, u64)>,
    tx: &async_channel::Sender<LiveEvent>,
) -> Result<(), ()> {
    let Some(path) = backend.drawer_path.as_deref() else {
        return Ok(());
    };
    let fp = file_fingerprint(path);
    if fp != *last_fp {
        *last_fp = fp;
        let place = read_drawer_place_at(path);
        tx.send_blocking(LiveEvent::DrawerPlace(place)).map_err(|_| ())?;
    }
    Ok(())
}

fn action_refusal(err: crowbar_actions::ActionError) -> BackendError {
    BackendError::Refused {
        code: err.kind.as_str().to_string(),
        message: err.message,
    }
}

fn read_next_reply(stream: &mut FramedStream, deadline: Instant) -> Result<Reply, BackendError> {
    reply_before(stream, deadline, |e| e.to_string())
}

fn exchange_before(stream: &mut FramedStream, req: &ClientRequest, deadline: Instant) -> Result<Reply, BackendError> {
    stream
        .write_frame_before(req, deadline)
        .map_err(|e| BackendError::Disconnected(format!("Could not send request to Lever: {e}")))?;
    reply_before(stream, deadline, |e| format!("Lost connection to Lever: {e}"))
}

fn reply_before(
    stream: &mut FramedStream,
    deadline: Instant,
    lost: impl Fn(FrameError) -> String,
) -> Result<Reply, BackendError> {
    let reply = read_reply(
        stream,
        |stream| {
            stream
                .read_frame_before(deadline)
                .map_err(|e| BackendError::Disconnected(lost(e)))
        },
        |_, _| Ok(()),
    )?;
    match reply {
        Reply::Error { code, message, .. } => Err(BackendError::Refused {
            code: code.into(),
            message,
        }),
        reply => Ok(reply),
    }
}

impl LeverBackend for LiveLeverBackend {
    #[cfg(any(test, feature = "gallery"))]
    fn status(&self) -> Result<StatusInfo, BackendError> {
        match self.request(&ClientRequest::Status)? {
            Reply::Status(s) => Ok(s),
            other => Err(BackendError::Transport(format!(
                "Unexpected reply to status: {other:?}"
            ))),
        }
    }

    #[cfg(any(test, feature = "gallery"))]
    fn instances(&self) -> Result<InstancesSnapshot, BackendError> {
        match self.request(&ClientRequest::Instances)? {
            Reply::Instances(s) => Ok(s),
            other => Err(BackendError::Transport(format!(
                "Unexpected reply to instances: {other:?}"
            ))),
        }
    }

    fn check_instances(&self, id: Option<&str>) -> Result<InstancesSnapshot, BackendError> {
        match self.request(&ClientRequest::CheckInstances {
            id: id.map(str::to_string),
        })? {
            Reply::Instances(s) => Ok(s),
            other => Err(BackendError::Transport(format!(
                "Unexpected reply to check-instances: {other:?}"
            ))),
        }
    }

    fn add_instance(
        &self,
        instance: HarnessInstanceConfig,
        secrets: BTreeMap<String, SecretValue>,
    ) -> Result<HarnessInstanceStatus, BackendError> {
        match self.request(&ClientRequest::AddInstance { instance, secrets })? {
            Reply::Instance { instance } => Ok(instance),
            other => Err(BackendError::Transport(format!(
                "Unexpected reply to add-instance: {other:?}"
            ))),
        }
    }

    fn instance_access(&self, id: &str, change: Option<AccessChange>) -> Result<InstanceAccess, BackendError> {
        let checking = change.is_none();
        let request = ClientRequest::InstanceAccess {
            id: id.to_owned(),
            change,
        };
        let deadline = Instant::now() + REQUEST_TIMEOUT;
        loop {
            match self.request_before(&request, deadline) {
                Err(BackendError::Refused { code, .. })
                    if checking && code == "working" && Instant::now() < deadline =>
                {
                    std::thread::sleep(Duration::from_millis(100));
                }
                Ok(Reply::InstanceAccess(access)) => return Ok(access),
                Err(error) => return Err(error),
                _ => return Err(BackendError::Transport("Couldn’t check access. Try again.".into())),
            }
        }
    }

    fn instance_revision(&self, instance: &HarnessInstanceConfig) -> Result<String, BackendError> {
        match self.request(&ClientRequest::InstanceRevision {
            instance: instance.clone(),
        })? {
            Reply::InstanceRevision { revision } => Ok(revision),
            _ => Err(BackendError::Transport(
                "Could not confirm the harness settings.".into(),
            )),
        }
    }

    fn save_instance(
        &self,
        instance: HarnessInstanceConfig,
        revision: Option<String>,
    ) -> Result<HarnessInstanceStatus, BackendError> {
        let request = match revision {
            Some(revision) => ClientRequest::UpdateInstanceIfUnchanged { instance, revision },
            None => ClientRequest::UpdateInstance { instance },
        };
        match self.request(&request)? {
            Reply::Instance { instance } => Ok(instance),
            other => Err(BackendError::Transport(format!(
                "Unexpected reply while saving a harness instance: {other:?}"
            ))),
        }
    }

    fn remove_instance(&self, id: &str) -> Result<(), BackendError> {
        match self.request(&ClientRequest::RemoveInstance { id: id.to_string() })? {
            Reply::Ok => Ok(()),
            other => Err(BackendError::Transport(format!(
                "Unexpected reply to remove-instance: {other:?}"
            ))),
        }
    }

    fn reset_instance(&self, id: &str) -> Result<HarnessInstanceStatus, BackendError> {
        match self.request(&ClientRequest::ResetInstance { id: id.to_string() })? {
            Reply::Instance { instance } => Ok(instance),
            other => Err(BackendError::Transport(format!(
                "Unexpected reply to reset-instance: {other:?}"
            ))),
        }
    }

    fn set_instance_secret(
        &self,
        instance: &str,
        name: &str,
        value: SecretValue,
    ) -> Result<HarnessInstanceStatus, BackendError> {
        match self.request(&ClientRequest::SetInstanceSecret {
            instance: instance.to_string(),
            name: name.to_string(),
            value,
        })? {
            Reply::Instance { instance } => Ok(instance),
            other => Err(BackendError::Transport(format!(
                "Unexpected reply to set-instance-secret: {other:?}"
            ))),
        }
    }

    fn remove_instance_secret(&self, instance: &str, name: &str) -> Result<HarnessInstanceStatus, BackendError> {
        match self.request(&ClientRequest::RemoveInstanceSecret {
            instance: instance.to_string(),
            name: name.to_string(),
        })? {
            Reply::Instance { instance } => Ok(instance),
            other => Err(BackendError::Transport(format!(
                "Unexpected reply to remove-instance-secret: {other:?}"
            ))),
        }
    }

    fn set_free_models(&self, instance: &str, enabled: bool) -> Result<(), BackendError> {
        match self.request(&ClientRequest::SetFreeModels {
            instance: Some(instance.to_string()),
            enabled,
        })? {
            Reply::FreeModels { .. } | Reply::Ok => Ok(()),
            other => Err(BackendError::Transport(format!(
                "Unexpected reply to set-free-models: {other:?}"
            ))),
        }
    }

    fn models_in(
        &self,
        cwd: Option<&str>,
        instance: &str,
        refresh: bool,
        include_hidden: bool,
    ) -> Result<Offer, BackendError> {
        match self.request(&ClientRequest::Models {
            instance: Some(instance.to_string()),
            cwd: cwd.map(str::to_owned),
            refresh,
            include_hidden,
        })? {
            Reply::Models { offer, .. } if offer.instance.as_deref() == Some(instance) => Ok(offer),
            other => Err(BackendError::Transport(format!(
                "Unexpected reply to models: {other:?}"
            ))),
        }
    }

    fn efforts_in(&self, cwd: Option<&str>, instance: &str, model: &str) -> Result<Vec<EffortInfo>, BackendError> {
        match self.request(&ClientRequest::Efforts {
            cwd: cwd.map(str::to_owned),
            instance: Some(instance.to_string()),
            model: model.to_string(),
        })? {
            Reply::Efforts {
                instance: found,
                model: target,
                efforts,
            } if found.as_deref() == Some(instance) && target == model => Ok(efforts),
            other => Err(BackendError::Transport(format!(
                "Unexpected reply to efforts: {other:?}"
            ))),
        }
    }

    fn set_project_start(&self, change: SetProjectStart) -> Result<(), BackendError> {
        let project = change.project.clone();
        match self.request(&ClientRequest::SetProjectStart(change))? {
            Reply::ProjectSaved { project: Some(id) } if id == project => Ok(()),
            _ => Err(BackendError::Transport(
                "Lever did not confirm these project preferences. Check the project and try again.".into(),
            )),
        }
    }

    fn project_info(&self, project: &str) -> Result<ProjectInfo, BackendError> {
        let mut cursor = None;
        loop {
            let query = ListProjects {
                search: Some(project.to_owned()),
                limit: Some(16),
                cursor,
                ..Default::default()
            };
            let Reply::ProjectList(page) = self.request(&ClientRequest::ListProjects(query))? else {
                return Err(BackendError::Transport(
                    "Lever did not list this project’s actions.".into(),
                ));
            };
            if let Some(info) = page.projects.into_iter().find(|info| info.id == project) {
                return Ok(info);
            }
            if page.cursor.is_none() || page.cursor <= cursor {
                return Err(BackendError::Transport("This project is no longer available.".into()));
            }
            cursor = page.cursor;
        }
    }

    fn update_project(&self, change: UpdateProject) -> Result<String, BackendError> {
        let project = change.project.clone();
        match self.request(&ClientRequest::UpdateProject(change))? {
            Reply::ProjectUpdated { project: id, revision } if id == project => Ok(revision),
            _ => Err(BackendError::Transport(
                "Lever did not confirm these actions. Check the project and try again.".into(),
            )),
        }
    }

    fn set_new_thread(&self, new_thread: NewThreadStart) -> Result<NewThreadStart, BackendError> {
        match self.request(&ClientRequest::SetNewThread { new_thread })? {
            Reply::NewThread { new_thread } => Ok(new_thread),
            other => Err(BackendError::Transport(format!(
                "Unexpected reply to set-new-thread: {other:?}"
            ))),
        }
    }

    fn copy_storage(&self) -> Result<CopyStorage, BackendError> {
        let deadline = Instant::now() + Duration::from_secs(130);
        match self.request_before(&ClientRequest::CopyStorage, deadline)? {
            Reply::CopyStorage(total) => Ok(total),
            _ => Err(BackendError::Transport(
                "Lever didn’t return the size of the copies. Try Refresh again.".into(),
            )),
        }
    }

    fn set_copy_retention(&self, change: SetCopyRetention) -> Result<(), BackendError> {
        match self.request(&ClientRequest::SetCopyRetention(change))? {
            Reply::Ok => Ok(()),
            _ => Err(BackendError::Transport(
                "Refresh to check when Lever will remove copies.".into(),
            )),
        }
    }

    fn set_delegation(&self, expected: DelegationSettings, delegation: DelegationSettings) -> Result<(), BackendError> {
        match self.request(&ClientRequest::SetDelegation { expected, delegation })? {
            Reply::Ok => Ok(()),
            _ => Err(BackendError::Transport("Unexpected reply to set-delegation.".into())),
        }
    }

    fn set_project_delegation(
        &self,
        expected: Vec<ProjectDelegation>,
        projects: Vec<ProjectDelegation>,
    ) -> Result<(), BackendError> {
        match self.request(&ClientRequest::SetProjectDelegation { expected, projects })? {
            Reply::Ok => Ok(()),
            _ => Err(BackendError::Transport(
                "Unexpected reply to set-project-delegation.".into(),
            )),
        }
    }

    fn set_title_model(&self, titles: TitleModel) -> Result<TitleModel, BackendError> {
        match self.request(&ClientRequest::SetTitleModel { titles })? {
            Reply::TitleModel { titles } => Ok(titles),
            other => Err(BackendError::Transport(format!(
                "Unexpected reply to set-title-model: {other:?}"
            ))),
        }
    }

    fn project_capability_status(&self, folder: &str) -> Result<ProjectCapabilityStatus, BackendError> {
        let query = ProjectCapabilityQuery::folder(folder.into());
        match self.request(&ClientRequest::ProjectCapabilityStatus(query))? {
            Reply::ProjectCapabilityStatus(status) if status.folder == folder => Ok(status),
            _ => Err(BackendError::Transport(
                "Lever did not confirm the folder’s image generation limits.".into(),
            )),
        }
    }

    fn paired_home(&self, query: home::Query) -> Result<home::Answer, BackendError> {
        let deadline = Instant::now() + REQUEST_TIMEOUT;
        query.run(self.connect(deadline)?, deadline)
    }

    fn agent_home(&self, request: AgentHomeRequest) -> Result<AgentHomeReply, BackendError> {
        match self.request(&ClientRequest::AgentHome(request))? {
            Reply::AgentHome(reply) => Ok(reply),
            _ => Err(BackendError::Transport(
                "Lever did not confirm the instructions.".into(),
            )),
        }
    }

    fn project_guidance(&self, project: &str) -> Result<Guidance, BackendError> {
        let target = GuidanceTarget::Project(project.into());
        match self.request(&ClientRequest::Guidance(target.clone()))? {
            Reply::Guidance(guidance) if guidance.target == target => Ok(guidance),
            Reply::GuidanceRefused { message, .. } => Err(BackendError::Transport(message)),
            _ => Err(BackendError::Transport(
                "Lever did not say what applies to this project.".into(),
            )),
        }
    }

    fn open_file(&self, path: &str) -> Result<(), BackendError> {
        crowbar_actions::apps::start(&crowbar_actions::apps::AppsStartArgs {
            id: EDITOR.into(),
            files: vec![path.into()],
            link: None,
            start_for: None,
        })
        .map(|_| ())
        .map_err(action_refusal)
    }

    fn capability_request(&self, request: ClientRequest) -> Result<CapabilityStatus, BackendError> {
        match self.request(&request)? {
            Reply::CapabilityStatus(status) => Ok(status),
            _ => Err(BackendError::Transport(
                "Lever did not confirm the capability settings.".into(),
            )),
        }
    }

    fn launch_sign_in(&self, instance_id: &str) -> Result<(), BackendError> {
        let arg = format!("crowbar-agent-signin://{instance_id}");
        let desktop = Path::new(AGENT_SIGN_IN_DESKTOP);
        if self.launcher_socket.exists() {
            crowbar_actions::apps::launch_desktop_at(&self.launcher_socket, desktop, &[arg], None)
                .map_err(|e| BackendError::Transport(format!("Could not open sign-in terminal: {e}")))
        } else {
            std::process::Command::new("gio")
                .args(["launch", AGENT_SIGN_IN_DESKTOP, &arg])
                .spawn()
                .map(|_| ())
                .map_err(|e| BackendError::Transport(format!("Could not open sign-in terminal: {e}")))
        }
    }

    fn vendor_app(&self, recipe: &str) -> Result<VendorAppDetails, BackendError> {
        crowbar_vendor_apps::show(recipe).map_err(action_refusal)
    }

    fn install_vendor_app(
        &self,
        recipe: &str,
        revision: RecipeRevision,
        on_output: &mut (dyn FnMut(&str) + Send),
    ) -> Result<(), BackendError> {
        crowbar_vendor_apps::install_confirmed(recipe, revision, |_, chunk| on_output(chunk))
            .map(|_| ())
            .map_err(action_refusal)
    }

    fn read_drawer_place(&self) -> DrawerPlace {
        self.drawer_path.as_deref().map_or_default(read_drawer_place_at)
    }

    fn write_drawer_place(&self, place: DrawerPlace) -> Result<(), BackendError> {
        place.validate().map_err(BackendError::Transport)?;
        let request = PersonRequest::SaveDrawerPlace {
            fraction: place.fraction,
            popped: place.popped,
        };
        let reply: launcher::Reply<Done> = line_exchange_with_timeouts(
            &self.launcher_socket,
            &request,
            launcher::MAX_REPLY_BYTES,
            LAUNCHER_READ_TIMEOUT,
            LAUNCHER_WRITE_TIMEOUT,
        )
        .map_err(|e| {
            BackendError::Transport(format!(
                "Could not save drawer settings: Base's launcher service at {} is unavailable ({e}).",
                self.launcher_socket.display()
            ))
        })?;
        match reply {
            launcher::Reply::Accepted(Done {}) => Ok(()),
            launcher::Reply::Refused(error) => Err(BackendError::Transport(format!(
                "Could not save drawer settings: {}",
                error
                    .as_str()
                    .filter(|reason| !reason.is_empty())
                    .unwrap_or("Base's launcher service refused the request.")
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crowbar_ipc::frames::{encode_frame, read_frame_bytes};
    use crowbar_protocol::lever::{HarnessKind, InstanceModelsConfig, InstanceState, LastPick};
    use std::collections::BTreeMap;
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixListener;

    fn scripted_launcher(sock: &Path, replies: Vec<Option<&'static str>>) -> std::thread::JoinHandle<Vec<String>> {
        let listener = UnixListener::bind(sock).unwrap();
        std::thread::spawn(move || {
            let mut seen = Vec::new();
            for reply in replies {
                let (mut stream, _) = listener.accept().unwrap();
                let mut line = String::new();
                BufReader::new(&stream).read_line(&mut line).unwrap();
                seen.push(line);
                if let Some(reply) = reply {
                    stream.write_all(format!("{reply}\n").as_bytes()).unwrap();
                }
            }
            seen
        })
    }

    fn launcher_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("crowbar-ls-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn the_drawers_place_is_saved_by_asking_the_launcher_and_lever_settings_writes_no_file() {
        let dir = launcher_dir("drawer-saved");
        let sock = dir.join("launcher.sock");
        let file = dir.join(DrawerPlace::FILE_NAME);
        let launcher = scripted_launcher(&sock, vec![Some(r#"{"ok":true}"#); 3]);
        let backend = LiveLeverBackend::new(dir.join("missing.sock"), Some(file.clone()), sock);

        for (fraction, popped) in [(Some(0.38), true), (None, false), (None, true)] {
            assert_eq!(backend.write_drawer_place(DrawerPlace { fraction, popped }), Ok(()));
        }

        let seen = launcher.join().unwrap();
        assert_eq!(
            seen,
            [
                "{\"op\":\"save_drawer_place\",\"fraction\":0.38,\"popped\":true}\n",
                "{\"op\":\"save_drawer_place\",\"fraction\":null,\"popped\":false}\n",
                "{\"op\":\"save_drawer_place\",\"fraction\":null,\"popped\":true}\n",
            ]
        );
        assert_eq!(
            serde_json::from_str::<PersonRequest>(&seen[0]).unwrap(),
            PersonRequest::SaveDrawerPlace {
                fraction: Some(0.38),
                popped: true,
            }
        );
        assert!(!file.exists());
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        assert_eq!(backend.read_drawer_place(), DrawerPlace::default());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_drawer_place_the_launcher_refuses_or_cannot_be_asked_for_is_reported_and_nothing_is_written() {
        let dir = launcher_dir("drawer-refused");
        let sock = dir.join("launcher.sock");
        let file = dir.join(DrawerPlace::FILE_NAME);
        let backend = LiveLeverBackend::new(dir.join("missing.sock"), Some(file.clone()), sock.clone());
        let place = DrawerPlace {
            fraction: Some(0.48),
            popped: false,
        };

        let unreachable = backend.write_drawer_place(place).unwrap_err();
        let BackendError::Transport(message) = &unreachable else {
            panic!("expected a transport error, got {unreachable:?}");
        };
        assert!(
            message.starts_with(&format!(
                "Could not save drawer settings: Base's launcher service at {} is unavailable (",
                sock.display()
            )),
            "{message}"
        );

        let launcher = scripted_launcher(
            &sock,
            vec![
                Some(r#"{"ok":false,"error":"The width must be a part of the display's from 0.05 to 1"}"#),
                Some(r#"{"ok":false,"error":"Only the person's account may make a request"}"#),
                Some(r#"{"ok":false}"#),
                None,
            ],
        );
        for refused in [
            "Could not save drawer settings: The width must be a part of the display's from 0.05 to 1",
            "Could not save drawer settings: Only the person's account may make a request",
            "Could not save drawer settings: Base's launcher service refused the request.",
        ] {
            assert_eq!(
                backend.write_drawer_place(place),
                Err(BackendError::Transport(refused.into()))
            );
        }
        let closed = backend.write_drawer_place(place).unwrap_err();
        assert_eq!(
            closed,
            BackendError::Transport(format!(
                "Could not save drawer settings: Base's launcher service at {} is unavailable (peer returned an \
                 incomplete reply).",
                sock.display()
            ))
        );
        assert_eq!(launcher.join().unwrap().len(), 4);

        assert_eq!(
            backend.write_drawer_place(DrawerPlace {
                fraction: Some(0.0),
                popped: true,
            }),
            Err(BackendError::Transport(
                "drawer width fraction must be between 0.05 and 1".into()
            ))
        );
        assert_eq!(
            backend.write_drawer_place(DrawerPlace {
                fraction: Some(f64::NAN),
                popped: true,
            }),
            Err(BackendError::Transport(
                "drawer width fraction must be between 0.05 and 1".into()
            ))
        );
        assert!(!file.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn sample_snapshot() -> InstancesSnapshot {
        InstancesSnapshot {
            project_delegation: vec![],
            instances: vec![HarnessInstanceStatus {
                config: HarnessInstanceConfig {
                    id: "opencode".into(),
                    kind: HarnessKind::OpenCode,
                    name: "OpenCode".into(),
                    accent: "#49D7E8".into(),
                    enabled: true,
                    program: "/usr/local/bin/opencode".into(),
                    config_dir: None,
                    args: vec!["acp".into()],
                    env: BTreeMap::new(),
                    sensitive_env: vec![],
                    free_hosted_models: false,
                    background_compaction: None,
                    prompt_suggestions: true,
                    models: InstanceModelsConfig::default(),
                    watch_paths: vec![],
                },
                builtin: true,
                installed: true,
                state: InstanceState::SignedIn,
                version: Some("2.1.0".into()),
                signed_in_as: Some("person@example.org".into()),
                state_detail: None,
                sensitive_env_set: vec![],
                keyring_locked: false,
            }],
            new_thread: NewThreadStart::default(),
            last_pick: LastPick::default(),
            titles: TitleModel::default(),
            delegation: DelegationSettings::default(),
            settings_path: Some("/home/person/.config/crowbaros/lever.json".into()),
            settings_error: None,
        }
    }

    #[test]
    fn live_backend_installs_through_the_vendor_apps_action_and_reports_its_refusal() {
        // Action validation rejects "../claude-code" before touching $HOME or sockets.
        let dir = std::env::temp_dir().join(format!("crowbar-ls-install-{}", std::process::id()));
        let backend = LiveLeverBackend::new(dir.join("missing.sock"), None, dir.join("launcher.sock"));
        let mut output = Vec::new();
        let err = backend
            .install_vendor_app("../claude-code", RecipeRevision::of(""), &mut |chunk| {
                output.push(chunk.to_string());
            })
            .unwrap_err();
        assert!(
            matches!(&err, BackendError::Refused { code, .. } if code == "invalid-input"),
            "expected the action's invalid-input refusal, got {err:?}"
        );
        let err = backend.vendor_app("../claude-code").unwrap_err();
        assert!(
            matches!(&err, BackendError::Refused { code, .. } if code == "invalid-input"),
            "expected the action's invalid-input refusal, got {err:?}"
        );
    }

    #[test]
    fn live_backend_handles_missing_socket_as_disconnected() {
        let dir = std::env::temp_dir().join(format!("crowbar-ls-missing-{}", std::process::id()));
        let backend = LiveLeverBackend::new(dir.join("missing.sock"), None, dir.join("launcher.sock"));
        let err = backend.instances().unwrap_err();
        assert!(
            matches!(err, BackendError::Disconnected(_)),
            "expected disconnected, got {err:?}"
        );
    }

    #[test]
    fn copy_storage_and_retention_use_the_person_socket_and_protect_a_newer_choice() {
        use crowbar_protocol::lever::CopyRetention;
        use serde_json::json;
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("person.sock");
        let listener = UnixListener::bind(&sock).unwrap();
        let server = std::thread::spawn(move || {
            let change = json!({"op":"set-copy-retention","expected":"forever","retention":"thirty-days"});
            for (expected, reply) in [
                (
                    json!({"op":"copy-storage"}),
                    json!({"reply":"copy-storage","retention":"forever",
                    "bytes":65536,"copies":2,"prepared":1,"review_updates":1,"removing":0,"incomplete":true}),
                ),
                (change.clone(), json!({"reply":"ok"})),
                (
                    change,
                    json!({"reply":"error","code":"refused","message":"Refresh and choose again."}),
                ),
            ] {
                let (mut stream, _) = listener.accept().unwrap();
                read_frame_bytes(&mut stream, LARGE_MAX_FRAME).unwrap();
                stream.write_all(&encode_frame(&json!({"version":VERSION_1}))).unwrap();
                let raw = read_frame_bytes(&mut stream, LARGE_MAX_FRAME).unwrap();
                assert_eq!(serde_json::from_slice::<serde_json::Value>(&raw).unwrap(), expected);
                stream.write_all(&encode_frame(&reply)).unwrap();
            }
        });
        let backend = LiveLeverBackend::new(sock, None, dir.path().join("launcher.sock"));
        let total = backend.copy_storage().unwrap();
        assert_eq!(total.retention, CopyRetention::Forever);
        assert_eq!(total.size(), "64.0 KiB");
        assert_eq!((total.copies, total.prepared, total.review_updates), (2, 1, 1));
        assert!(total.incomplete);
        let change = SetCopyRetention {
            expected: total.retention,
            retention: CopyRetention::ThirtyDays,
        };
        backend.set_copy_retention(change).unwrap();
        assert_eq!(
            backend.set_copy_retention(change).unwrap_err().message(),
            "Refresh and choose again."
        );
        server.join().unwrap();
    }

    #[test]
    fn live_backend_sends_set_title_model_and_reads_the_saved_reply_or_refusal() {
        let dir = std::env::temp_dir().join(format!("crowbar-ls-titles-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let sock = dir.join("person.sock");
        let listener = UnixListener::bind(&sock).unwrap();

        let server = std::thread::spawn(move || {
            let mut seen = Vec::new();
            for _ in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                let _ = read_frame_bytes(&mut stream, LARGE_MAX_FRAME).unwrap();
                stream
                    .write_all(&encode_frame(&serde_json::json!({"version": VERSION_1})))
                    .unwrap();
                let raw: serde_json::Value =
                    serde_json::from_slice(&read_frame_bytes(&mut stream, LARGE_MAX_FRAME).unwrap()).unwrap();
                let reply = match serde_json::from_value::<ClientRequest>(raw.clone()).unwrap() {
                    ClientRequest::SetTitleModel { titles } if titles.instance.is_some() => {
                        Reply::TitleModel { titles }
                    }
                    ClientRequest::SetTitleModel { .. } => Reply::Error {
                        code: "invalid-request".into(),
                        message: "A Model for titles needs a harness instance.".into(),
                        request: None,
                        thread: None,
                    },
                    other => panic!("expected set-title-model, got {other:?}"),
                };
                seen.push(raw);
                stream.write_all(&encode_frame(&ServerMessage::Reply(reply))).unwrap();
            }
            seen
        });

        let backend = LiveLeverBackend::new(sock, None, dir.join("launcher.sock"));
        let picked = TitleModel {
            instance: Some("claude-code".into()),
            model: Some("haiku".into()),
        };
        assert_eq!(backend.set_title_model(picked.clone()), Ok(picked));
        let refused = backend
            .set_title_model(TitleModel {
                instance: None,
                model: Some("haiku".into()),
            })
            .unwrap_err();
        assert_eq!(
            refused,
            BackendError::Refused {
                code: "invalid-request".into(),
                message: "A Model for titles needs a harness instance.".into(),
            }
        );

        let seen = server.join().unwrap();
        assert_eq!(
            seen[0],
            serde_json::json!({
                "op": "set-title-model",
                "titles": { "instance": "claude-code", "model": "haiku" },
            })
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn project_actions_are_read_by_id_across_pages_and_saved_against_the_revision_shown() {
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("person.sock");
        let listener = UnixListener::bind(&sock).unwrap();
        let info = |id: &str| {
            serde_json::json!({
                "id": id, "revision": "one", "name": "Book", "path": "/work/book", "folders": [], "pinned": false,
                "defaults": {}, "default_workspace": "", "scripts": [], "thread_count": 0, "exists_on_disk": true,
                "is_git_repo": false, "copies": []
            })
        };
        let change = UpdateProject {
            project: "p-1".into(),
            expected_revision: Some("one".into()),
            scripts: Some(vec![]),
            ..Default::default()
        };
        let list = |cursor| {
            ClientRequest::ListProjects(ListProjects {
                search: Some("p-1".into()),
                limit: Some(16),
                cursor,
                ..Default::default()
            })
        };
        let exchanges = [
            (
                list(None),
                serde_json::json!({"reply":"project-list","projects":[info("p-10")],"cursor":16}),
            ),
            (
                list(Some(16)),
                serde_json::json!({"reply":"project-list","projects":[info("p-1")]}),
            ),
            (
                ClientRequest::UpdateProject(change.clone()),
                serde_json::json!({"reply":"project-updated","project":"p-10","revision":"two"}),
            ),
            (
                ClientRequest::UpdateProject(change.clone()),
                serde_json::json!({"reply":"project-updated","project":"p-1","revision":"two"}),
            ),
        ];
        let server = std::thread::spawn(move || {
            for (expected, reply) in exchanges {
                let (mut stream, _) = listener.accept().unwrap();
                let _ = read_frame_bytes(&mut stream, LARGE_MAX_FRAME).unwrap();
                stream
                    .write_all(&encode_frame(&serde_json::json!({"version": VERSION_1})))
                    .unwrap();
                let request: ClientRequest =
                    serde_json::from_slice(&read_frame_bytes(&mut stream, LARGE_MAX_FRAME).unwrap()).unwrap();
                assert_eq!(request, expected);
                stream.write_all(&encode_frame(&reply)).unwrap();
            }
        });
        let backend = LiveLeverBackend::new(sock, None, dir.path().join("launcher.sock"));
        assert_eq!(backend.project_info("p-1").unwrap().id, "p-1");
        assert!(backend.update_project(change.clone()).is_err());
        assert_eq!(backend.update_project(change).unwrap(), "two");
        server.join().unwrap();
    }

    #[test]
    fn the_project_picker_checks_both_choices_in_the_selected_folder_and_saves_by_id() {
        let dir = std::env::temp_dir().join(format!("crowbar-ls-project-start-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let sock = dir.join("person.sock");
        let listener = UnixListener::bind(&sock).unwrap();
        let change = SetProjectStart {
            project: "p-book".into(),
            expected: Default::default(),
            start: crowbar_protocol::lever::ProjectStart {
                model: Some("writer".into()),
                ..Default::default()
            },
        };
        let sent = change.clone();
        let server = std::thread::spawn(move || {
            for (expected, reply) in [
                (
                    ClientRequest::Models {
                        instance: Some("work".into()),
                        cwd: Some("/published/Book".into()),
                        refresh: false,
                        include_hidden: true,
                    },
                    Reply::Models {
                        offer: Offer {
                            instance: Some("work".into()),
                            ..Default::default()
                        },
                        project_start: Default::default(),
                    },
                ),
                (
                    ClientRequest::Efforts {
                        instance: Some("work".into()),
                        cwd: Some("/published/Book".into()),
                        model: "writer".into(),
                    },
                    Reply::Efforts {
                        instance: Some("work".into()),
                        model: "writer".into(),
                        efforts: vec![],
                    },
                ),
                (
                    ClientRequest::SetProjectStart(sent.clone()),
                    Reply::ProjectSaved {
                        project: Some("p-other".into()),
                    },
                ),
                (
                    ClientRequest::SetProjectStart(sent),
                    Reply::ProjectSaved {
                        project: Some("p-book".into()),
                    },
                ),
            ] {
                let (mut stream, _) = listener.accept().unwrap();
                let _ = read_frame_bytes(&mut stream, LARGE_MAX_FRAME).unwrap();
                stream
                    .write_all(&encode_frame(&serde_json::json!({"version": VERSION_1})))
                    .unwrap();
                let request: ClientRequest =
                    serde_json::from_slice(&read_frame_bytes(&mut stream, LARGE_MAX_FRAME).unwrap()).unwrap();
                assert_eq!(request, expected);
                stream.write_all(&encode_frame(&ServerMessage::Reply(reply))).unwrap();
            }
        });
        let backend = LiveLeverBackend::new(sock, None, dir.join("launcher.sock"));
        let folder = Some("/published/Book");
        backend.models_in(folder, "work", false, true).unwrap();
        backend.efforts_in(folder, "work", "writer").unwrap();
        assert!(backend.set_project_start(change.clone()).is_err());
        backend.set_project_start(change).unwrap();
        server.join().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn live_backend_roundtrips_protocol_and_live_watch_events() {
        let dir = std::env::temp_dir().join(format!("crowbar-ls-watch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let sock = dir.join("person.sock");
        let listener = UnixListener::bind(&sock).unwrap();

        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let _ = read_frame_bytes(&mut stream, LARGE_MAX_FRAME).unwrap();
            stream
                .write_all(&encode_frame(&serde_json::json!({"version": VERSION_1})))
                .unwrap();

            let req: ClientRequest =
                serde_json::from_slice(&read_frame_bytes(&mut stream, LARGE_MAX_FRAME).unwrap()).unwrap();
            assert!(matches!(req, ClientRequest::Status));
            let status = StatusInfo {
                lever_version: "0.4.2".into(),
                harness_started: false,
                harnesses: vec![],
                free_hosted_models: false,
                models_chosen: true,
                default_mode: Some("ask-first".into()),
                new_thread: NewThreadStart::default(),
                last_pick: LastPick::default(),
                settings_path: None,
                settings_error: None,
            };
            stream
                .write_all(&encode_frame(&ServerMessage::Reply(Reply::Status(status))))
                .unwrap();

            let req: ClientRequest =
                serde_json::from_slice(&read_frame_bytes(&mut stream, LARGE_MAX_FRAME).unwrap()).unwrap();
            assert!(
                matches!(req, ClientRequest::Watch),
                "watch must be subscribed before instances"
            );
            stream
                .write_all(&encode_frame(&ServerMessage::Reply(Reply::Ok)))
                .unwrap();

            let req: ClientRequest =
                serde_json::from_slice(&read_frame_bytes(&mut stream, LARGE_MAX_FRAME).unwrap()).unwrap();
            assert!(matches!(req, ClientRequest::Instances));
            stream
                .write_all(&encode_frame(&ServerMessage::Reply(
                    Reply::Instances(sample_snapshot()),
                )))
                .unwrap();

            let req: ClientRequest =
                serde_json::from_slice(&read_frame_bytes(&mut stream, LARGE_MAX_FRAME).unwrap()).unwrap();
            assert_eq!(req, ClientRequest::CapabilityStatus);
            stream
                .write_all(&encode_frame(&ServerMessage::Reply(Reply::CapabilityStatus(
                    test_capability_status(),
                ))))
                .unwrap();

            let req: ClientRequest =
                serde_json::from_slice(&read_frame_bytes(&mut stream, LARGE_MAX_FRAME).unwrap()).unwrap();
            assert_eq!(req, ClientRequest::Projects { watch: true });
            let mut updated = sample_snapshot();
            updated.instances[0].config.name = "OpenCode Edited".into();
            stream
                .write_all(&encode_frame(&ServerMessage::Event(Event::Instances(updated))))
                .unwrap();
            stream
                .write_all(&encode_frame(&ServerMessage::Reply(Reply::Projects {
                    hidden: vec![],
                    home: None,
                    projects: vec![],
                })))
                .unwrap();
            let book = ProjectSummary {
                archive: None,
                id: "p-book".into(),
                name: "Book".into(),
                primary: "/projects/book".into(),
                folders: vec![],
                folder_identities: Default::default(),
                start: Default::default(),
                pinned: false,
                icon: Default::default(),
            };
            stream
                .write_all(&encode_frame(&ServerMessage::Event(Event::Projects {
                    hidden: vec![],
                    projects: vec![book.clone()],
                })))
                .unwrap();
            stream
                .write_all(&encode_frame(&ServerMessage::Event(Event::Projects {
                    hidden: vec![book],
                    projects: vec![],
                })))
                .unwrap();
            stream
                .write_all(&encode_frame(&ServerMessage::Event(Event::CapabilityStatus(
                    test_capability_status(),
                ))))
                .unwrap();

            drop(stream);
        });

        let backend = Arc::new(LiveLeverBackend::new(
            sock,
            Some(dir.join("drawer.json")),
            dir.join("launcher.sock"),
        ));
        let (tx, rx) = async_channel::unbounded();
        backend.spawn_watcher(tx);

        match rx.recv_blocking().unwrap() {
            LiveEvent::Connected { status, snapshot } => {
                assert_eq!(status.lever_version, "0.4.2");
                assert_eq!(snapshot.instances[0].config.name, "OpenCode");
            }
            other => panic!("expected Connected, got {other:?}"),
        }
        assert!(
            matches!(rx.recv_blocking().unwrap(), LiveEvent::Providers(status) if *status == test_capability_status())
        );
        match rx.recv_blocking().unwrap() {
            LiveEvent::Instances(snapshot) => {
                assert_eq!(snapshot.instances[0].config.name, "OpenCode Edited");
            }
            other => panic!("expected Instances event, got {other:?}"),
        }
        assert!(matches!(rx.recv_blocking().unwrap(), LiveEvent::Projects(Ok(rows)) if rows.is_empty()));
        assert!(matches!(rx.recv_blocking().unwrap(), LiveEvent::Projects(Ok(rows)) if rows[0].id == "p-book"));
        assert!(matches!(rx.recv_blocking().unwrap(), LiveEvent::Projects(Ok(rows)) if rows.is_empty()));
        assert!(matches!(rx.recv_blocking().unwrap(), LiveEvent::Providers(status) if status.settings_error.is_none()));
        match rx.recv_blocking().unwrap() {
            LiveEvent::Disconnected(_) => {}
            other => panic!("expected Disconnected after server drop, got {other:?}"),
        }

        drop(rx);
        server.join().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn test_capability_status() -> CapabilityStatus {
        CapabilityStatus {
            project_capabilities: vec![],
            image_generation: crowbar_protocol::lever::ImageGenerationStatusWire {
                state: crowbar_protocol::lever::CapabilityAvailability::Unavailable,
                configured: crowbar_protocol::lever::CapabilityTarget::Auto,
                resolved: None,
                reason: Some("No Provider".into()),
                reason_code: Some(crowbar_protocol::lever::CapabilityReason::NoBackend),
                providers: vec![],
                harnesses: vec![],
            },
            settings_error: None,
        }
    }

    #[test]
    fn opening_another_instance_retries_a_busy_read_but_never_a_write() {
        let dir = std::env::temp_dir().join(format!("crowbar-ls-access-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let sock = dir.join("person.sock");
        let listener = UnixListener::bind(&sock).unwrap();
        let server = std::thread::spawn(move || {
            for index in 0..3 {
                let (mut stream, _) = listener.accept().unwrap();
                let _ = read_frame_bytes(&mut stream, LARGE_MAX_FRAME).unwrap();
                stream
                    .write_all(&encode_frame(&serde_json::json!({"version":VERSION_1})))
                    .unwrap();
                let request: ClientRequest =
                    serde_json::from_slice(&read_frame_bytes(&mut stream, LARGE_MAX_FRAME).unwrap()).unwrap();
                assert!(
                    matches!(request, ClientRequest::InstanceAccess {id,change} if id=="other" && change.is_some()==(index==2))
                );
                let reply = if index == 1 {
                    serde_json::json!({"reply":"instance-access","mode":"read-only","version":"one","source":"user","conflict":false,"complete":false})
                } else {
                    serde_json::json!({"reply":"error","code":"working","message":"Please wait."})
                };
                stream.write_all(&encode_frame(&reply)).unwrap();
            }
        });
        let backend = LiveLeverBackend::new(sock, None, dir.join("launcher.sock"));
        let access = backend.instance_access("other", None).unwrap();
        assert_eq!(access.mode, "read-only");
        let change = AccessChange {
            choice: crowbar_protocol::lever::AccessChoice::Auto,
            version: access.version.unwrap(),
        };
        assert!(
            matches!(backend.instance_access("other",Some(change)),Err(BackendError::Refused{code,..}) if code=="working")
        );
        server.join().unwrap();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn live_backend_roundtrips_typed_provider_capability_requests() {
        let dir = std::env::temp_dir().join(format!("crowbar-ls-providers-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let sock = dir.join("person.sock");
        let listener = UnixListener::bind(&sock).unwrap();
        let provider = ProviderConfig {
            id: "openai-images".into(),
            kind: crowbar_protocol::lever::ProviderKind::OpenaiImages,
            name: "OpenAI Images".into(),
            base_url: None,
            api_key_secret: Some("API_KEY".into()),
            default_model: Some("gpt-image-1".into()),
            models: vec!["gpt-image-1".into()],
            enabled: true,
            allow_insecure_http: false,
        };
        let settings = CapabilitySettings {
            image_generation: crowbar_protocol::lever::CapabilityTarget::Off,
        };
        let policy = ProjectCapabilityPolicy {
            folder: "/work".into(),
            image_generation: crowbar_protocol::lever::ProjectCapabilityRule::Off {},
        };
        let expected_policy = policy.clone();
        let expected_settings = settings.clone();
        let expected_provider = provider.clone();
        let server = std::thread::spawn(move || {
            let expected = 9;
            for index in 0..expected {
                let (mut stream, _) = listener.accept().unwrap();
                let _ = read_frame_bytes(&mut stream, LARGE_MAX_FRAME).unwrap();
                stream
                    .write_all(&encode_frame(&serde_json::json!({"version": VERSION_1})))
                    .unwrap();
                let request: ClientRequest =
                    serde_json::from_slice(&read_frame_bytes(&mut stream, LARGE_MAX_FRAME).unwrap()).unwrap();
                match index {
                    0 => assert_eq!(request, ClientRequest::CapabilityStatus),
                    1 => assert!(
                        matches!(request, ClientRequest::AddProvider {provider, api_key:Some(value)} if provider == expected_provider && value.as_str() == "placeholder")
                    ),
                    2 => assert!(
                        matches!(request, ClientRequest::UpdateProvider {provider, expected} if provider == expected_provider && expected.as_deref() == Some(&expected_provider))
                    ),
                    3 => assert_eq!(
                        request,
                        ClientRequest::RemoveProvider {
                            id: "openai-images".into(),
                            expected: Some(Box::new(expected_provider.clone()))
                        }
                    ),
                    4 => assert!(
                        matches!(request, ClientRequest::SetProviderSecret { provider, value, expected } if provider == "openai-images" && expected.as_deref() == Some(&expected_provider) && value.as_str() == "replacement")
                    ),
                    5 => assert_eq!(
                        request,
                        ClientRequest::RemoveProviderSecret {
                            provider: "openai-images".into(),
                            expected: Some(Box::new(expected_provider.clone()))
                        }
                    ),
                    6 => assert!(
                        matches!(request, ClientRequest::SetCapabilities { capabilities } if capabilities == expected_settings)
                    ),
                    7 => assert_eq!(
                        request,
                        ClientRequest::SetProjectCapabilities {
                            expected: vec![],
                            projects: vec![expected_policy.clone()]
                        }
                    ),
                    8 => {
                        assert_eq!(
                            request,
                            ClientRequest::ProjectCapabilityStatus(ProjectCapabilityQuery::folder("/work".into()))
                        );
                        let status = ProjectCapabilityStatus {
                            folder: "/work".into(),
                            inherited: vec![],
                            effective: Some(expected_policy.image_generation.clone()),
                            state: crowbar_protocol::lever::CapabilityAvailability::Off,
                            resolved: None,
                            reason: None,
                            reason_code: Some(crowbar_protocol::lever::CapabilityReason::Off),
                        };
                        stream
                            .write_all(&encode_frame(&ServerMessage::Reply(Reply::ProjectCapabilityStatus(
                                status,
                            ))))
                            .unwrap();
                        continue;
                    }
                    _ => unreachable!(),
                }
                stream
                    .write_all(&encode_frame(&ServerMessage::Reply(Reply::CapabilityStatus(
                        test_capability_status(),
                    ))))
                    .unwrap();
            }
        });
        let backend = LiveLeverBackend::new(sock, None, dir.join("launcher.sock"));
        backend.capability_request(ClientRequest::CapabilityStatus).unwrap();
        backend
            .add_provider(provider.clone(), Some(SecretValue::new("placeholder")))
            .unwrap();
        backend.update_provider(provider.clone(), &provider).unwrap();
        backend.remove_provider(&provider).unwrap();
        backend
            .set_provider_secret(&provider, SecretValue::new("replacement"))
            .unwrap();
        backend.remove_provider_secret(&provider).unwrap();
        backend.set_capabilities(settings).unwrap();
        backend.set_project_capabilities(vec![], vec![policy.clone()]).unwrap();
        assert_eq!(
            backend.project_capability_status("/work").unwrap().effective,
            Some(policy.image_generation)
        );
        server.join().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn live_backend_sends_set_and_remove_instance_secret() {
        let dir = std::env::temp_dir().join(format!("crowbar-ls-secret-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let sock = dir.join("person.sock");
        let listener = UnixListener::bind(&sock).unwrap();

        let server = std::thread::spawn(move || {
            let mut seen = Vec::new();
            for _ in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                let _ = read_frame_bytes(&mut stream, LARGE_MAX_FRAME).unwrap();
                stream
                    .write_all(&encode_frame(&serde_json::json!({"version": VERSION_1})))
                    .unwrap();
                let raw: serde_json::Value =
                    serde_json::from_slice(&read_frame_bytes(&mut stream, LARGE_MAX_FRAME).unwrap()).unwrap();
                let mut status = sample_snapshot().instances.remove(0);
                let reply = match serde_json::from_value::<ClientRequest>(raw.clone()).unwrap() {
                    ClientRequest::SetInstanceSecret { name, .. } => {
                        status.config.sensitive_env.push(name.clone());
                        status.sensitive_env_set.push(name);
                        Reply::Instance { instance: status }
                    }
                    ClientRequest::RemoveInstanceSecret { .. } => Reply::Instance { instance: status },
                    other => panic!("unexpected request: {other:?}"),
                };
                seen.push(raw);
                stream.write_all(&encode_frame(&ServerMessage::Reply(reply))).unwrap();
            }
            seen
        });

        let backend = LiveLeverBackend::new(sock, None, dir.join("launcher.sock"));
        let saved = backend
            .set_instance_secret("opencode", "API_KEY", SecretValue::new("sk-test"))
            .unwrap();
        assert_eq!(saved.sensitive_env_set, vec!["API_KEY".to_string()]);
        let removed = backend.remove_instance_secret("opencode", "API_KEY").unwrap();
        assert!(removed.config.sensitive_env.is_empty());

        let seen = server.join().unwrap();
        assert_eq!(seen[0]["op"], "set-instance-secret");
        assert_eq!(seen[1]["op"], "remove-instance-secret");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn framed(body: &str) -> Vec<u8> {
        [&u32::try_from(body.len()).unwrap().to_be_bytes()[..], body.as_bytes()].concat()
    }

    fn lever_sending(
        name: &str,
        frames: Vec<Vec<u8>>,
        closes: bool,
    ) -> (LiveLeverBackend, std::thread::JoinHandle<()>, PathBuf) {
        let dir = std::env::temp_dir().join(format!("crowbar-ls-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let sock = dir.join("person.sock");
        let listener = UnixListener::bind(&sock).unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let _ = read_frame_bytes(&mut stream, LARGE_MAX_FRAME).unwrap();
            stream
                .write_all(&encode_frame(&serde_json::json!({"version": VERSION_1})))
                .unwrap();
            let _ = read_frame_bytes(&mut stream, LARGE_MAX_FRAME).unwrap();
            if !write_until_hung_up(&mut stream, frames) {
                return;
            }
            if !closes {
                stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
                let _ = std::io::Read::read(&mut stream, &mut [0u8; 1]);
            }
        });
        let backend = LiveLeverBackend::new(sock, None, dir.join("launcher.sock"));
        (backend, server, dir)
    }

    fn write_until_hung_up(stream: &mut impl Write, frames: Vec<Vec<u8>>) -> bool {
        frames.iter().all(|frame| stream.write_all(frame).is_ok())
    }

    #[test]
    fn the_stand_in_lever_stops_writing_once_lever_settings_has_hung_up() {
        let (mut lever, settings) = std::os::unix::net::UnixStream::pair().unwrap();
        drop(settings);
        assert!(!write_until_hung_up(&mut lever, vec![framed(r#"{"reply":"ok"}"#)]));
    }

    fn asked(name: &str, frames: &[&str], closes: bool) -> Result<Reply, BackendError> {
        let (backend, server, dir) = lever_sending(name, frames.iter().map(|frame| framed(frame)).collect(), closes);
        let answer = backend.request(&ClientRequest::Instances);
        drop(backend);
        server.join().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        answer
    }

    fn read_from(frames: Vec<Vec<u8>>, closes: bool, wait: Duration) -> Result<Reply, BackendError> {
        let (ours, mut theirs) = std::os::unix::net::UnixStream::pair().unwrap();
        for frame in frames {
            theirs.write_all(&frame).unwrap();
        }
        if closes {
            drop(theirs);
            let mut stream = FramedStream::from_stream(ours, LARGE_MAX_FRAME);
            return read_next_reply(&mut stream, Instant::now() + wait);
        }
        let mut stream = FramedStream::from_stream(ours, LARGE_MAX_FRAME);
        let answer = read_next_reply(&mut stream, Instant::now() + wait);
        drop(theirs);
        answer
    }

    const AN_EVENT: &str = r#"{"event":"activity","working":["t-1"],"waiting":[]}"#;
    const A_LATER_EVENT: &str = r#"{"event":"some-later-event","extra":true}"#;
    const A_REFUSAL: &str =
        r#"{"reply":"error","code":"invalid-request","message":"No.","request":"r-1","thread":"t-1"}"#;

    #[test]
    fn a_request_drops_the_events_before_its_reply_and_gives_the_first_reply() {
        assert_eq!(
            asked(
                "events-first",
                &[
                    AN_EVENT,
                    A_LATER_EVENT,
                    r#"{"reply":"ok"}"#,
                    r#"{"reply":"last-pick","last_pick":{}}"#
                ],
                true
            ),
            Ok(Reply::Ok)
        );
        assert_eq!(
            asked("later-reply", &[r#"{"reply":"some-later-reply","extra":true}"#], true),
            Ok(Reply::Unknown)
        );
    }

    #[test]
    fn a_request_lever_refuses_is_a_refusal_with_its_code_and_words() {
        assert_eq!(
            asked("refused", &[AN_EVENT, A_REFUSAL, r#"{"reply":"ok"}"#], true),
            Err(BackendError::Refused {
                code: "invalid-request".into(),
                message: "No.".into(),
            })
        );
    }

    #[test]
    fn a_request_whose_reply_does_not_come_says_the_connection_was_lost_and_why() {
        assert_eq!(
            asked("closed", &[], true),
            Err(BackendError::Disconnected(
                "Lost connection to Lever: peer closed the connection".into()
            ))
        );
        assert_eq!(
            asked("closed-after-events", &[AN_EVENT, AN_EVENT], true),
            Err(BackendError::Disconnected(
                "Lost connection to Lever: peer closed the connection".into()
            ))
        );
        assert_eq!(
            asked("not-json", &[AN_EVENT, "not json", r#"{"reply":"ok"}"#], false),
            Err(BackendError::Disconnected(
                "Lost connection to Lever: invalid JSON frame: expected ident at line 1 column 2".into()
            ))
        );
        assert_eq!(
            asked("no-message", &[r#"{"neither":1}"#, r#"{"reply":"ok"}"#], false),
            Err(BackendError::Disconnected(
                "Lost connection to Lever: invalid JSON frame: expected a Lever message with a \"reply\" or \"event\" field"
                    .into()
            ))
        );
        assert_eq!(
            asked(
                "bad-reply",
                &[r#"{"reply":"sent","thread":7}"#, r#"{"reply":"ok"}"#],
                false
            ),
            Err(BackendError::Disconnected(
                "Lost connection to Lever: invalid JSON frame: invalid type: integer `7`, expected a string".into()
            ))
        );

        let too_long = u32::try_from(LARGE_MAX_FRAME + 1).unwrap();
        let (backend, server, dir) = lever_sending("too-long", vec![too_long.to_be_bytes().to_vec()], false);
        assert_eq!(
            backend.request(&ClientRequest::Instances),
            Err(BackendError::Disconnected(format!(
                "Lost connection to Lever: frame too long ({} bytes, limit {LARGE_MAX_FRAME})",
                LARGE_MAX_FRAME + 1
            )))
        );
        drop(backend);
        server.join().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_request_lever_never_answers_ends_when_its_time_is_up() {
        let (backend, server, dir) = lever_sending("silent", vec![framed(AN_EVENT)], false);
        let deadline = Instant::now() + Duration::from_millis(500);
        assert_eq!(
            backend.request_before(&ClientRequest::Instances, deadline),
            Err(BackendError::Disconnected(
                "Lost connection to Lever: timed out waiting for peer".into()
            ))
        );
        assert!(Instant::now() >= deadline);
        server.join().unwrap();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_watchers_next_reply_drops_events_and_names_a_refusal() {
        let long = Duration::from_secs(5);
        assert_eq!(
            read_from(
                vec![framed(AN_EVENT), framed(A_LATER_EVENT), framed(r#"{"reply":"ok"}"#)],
                true,
                long
            ),
            Ok(Reply::Ok)
        );
        assert_eq!(
            read_from(vec![framed(r#"{"reply":"some-later-reply"}"#)], true, long),
            Ok(Reply::Unknown)
        );
        assert_eq!(
            read_from(vec![framed(AN_EVENT), framed(A_REFUSAL)], true, long),
            Err(BackendError::Refused {
                code: "invalid-request".into(),
                message: "No.".into(),
            })
        );
    }

    #[test]
    fn the_watchers_next_reply_that_does_not_come_says_only_why() {
        let long = Duration::from_secs(5);
        assert_eq!(
            read_from(vec![framed(AN_EVENT)], true, long),
            Err(BackendError::Disconnected("peer closed the connection".into()))
        );
        assert_eq!(
            read_from(vec![framed(AN_EVENT), framed("not json")], false, long),
            Err(BackendError::Disconnected(
                "invalid JSON frame: expected ident at line 1 column 2".into()
            ))
        );
        assert_eq!(
            read_from(vec![framed(r#"{"neither":1}"#)], false, long),
            Err(BackendError::Disconnected(
                "invalid JSON frame: expected a Lever message with a \"reply\" or \"event\" field".into()
            ))
        );
        let too_long = u32::try_from(LARGE_MAX_FRAME + 1).unwrap();
        assert_eq!(
            read_from(vec![too_long.to_be_bytes().to_vec()], false, long),
            Err(BackendError::Disconnected(format!(
                "frame too long ({} bytes, limit {LARGE_MAX_FRAME})",
                LARGE_MAX_FRAME + 1
            )))
        );
        let began = Instant::now();
        let short = Duration::from_millis(150);
        assert_eq!(
            read_from(vec![framed(AN_EVENT), framed(AN_EVENT)], false, short),
            Err(BackendError::Disconnected("timed out waiting for peer".into()))
        );
        assert!(began.elapsed() >= short);
        assert_eq!(
            read_from(vec![framed(r#"{"reply":"ok"}"#)], false, Duration::ZERO),
            Err(BackendError::Disconnected("timed out waiting for peer".into()))
        );
    }
}
