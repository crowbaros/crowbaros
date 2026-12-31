//! Background worker pool and cancellation tracking for the `crowbar` OS actions
//! that Lever runs itself, and for working out an act as root that is not the
//! tool's arguments.

mod capabilities;
mod definitions;
mod images;
mod scripts;
mod videos;
mod viewed;

pub(super) use capabilities::CapabilityJob;
pub(super) use definitions::{SessionRead, SkillLookup, SkillRead};
pub(super) use images::viewed_reply;
pub(super) use videos::{VideoJob, VideoNews, VideoPlace};
pub(super) use viewed::{CapturePlace, Sight, ViewedCall, ViewedJob, is_own_tool, runs_code, share_out};

use super::slots::HarnessSlots;
use super::wire::{PeerReply, mcp_result};
use crate::actions::ActionCatalog;
use std::collections::HashMap;
use std::os::fd::RawFd;
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// Reads the OS action catalog again, and marks every running harness stale
/// when it changed. Says whether it changed.
pub(super) fn refresh_actions_catalog(actions: &mut ActionCatalog, harnesses: &mut HarnessSlots) -> bool {
    let had_tools = !actions.tools().is_empty();
    let changed = actions.refresh().unwrap_or(had_tools);
    if changed {
        harnesses.mark_all_env_stale();
    }
    changed
}

pub(super) struct ViewerOffer {
    pub(super) thread: String,
    pub(super) turn: u64,
    pub(super) peer: u64,
    pub(super) presentation: crowbar_protocol::viewer::Presentation,
}

/// An act as root that `crowbar` worked out for a tool call that still waits.
pub(super) struct PreparedAct {
    pub(super) peer: u64,
    pub(super) thread: String,
    pub(super) turn: u64,
    pub(super) act: crowbar_ipc::root_helper::RootAct,
    /// When the tool was called.
    pub(super) since: std::time::Instant,
}

pub(super) const COPY_UNAVAILABLE: &str =
    "System copy isolation is unavailable. No brief was sent. The real system was left alone.";

pub(super) enum CopyStep {
    Create(Option<Instant>),
    CheckOwner(Option<String>),
    Probe,
    Call {
        peer: u64,
        since: std::time::Instant,
    },
    InspectAfterError {
        peer: u64,
        error: String,
    },
    Recheck {
        expected: crowbar_ipc::root_helper::RootAct,
        answer: std::sync::mpsc::Sender<bool>,
    },
}

impl CopyStep {
    pub(super) fn peer(&self) -> Option<u64> {
        match self {
            Self::Call { peer, .. } | Self::InspectAfterError { peer, .. } => Some(*peer),
            _ => None,
        }
    }
}

pub(super) enum CopyProgress {
    Start { tool: String, arguments: serde_json::Value },
    Finished { ok: bool, text: String },
}

pub(super) struct CopyWork {
    pub(super) thread: String,
    pub(super) turn: u64,
    pub(super) step: CopyStep,
    pub(super) progress: CopyProgress,
}

impl CopyWork {
    pub(super) fn retry_deadline(&self) -> Option<Instant> {
        match (&self.step, &self.progress) {
            (CopyStep::Create(deadline), CopyProgress::Start { .. }) => *deadline,
            _ => None,
        }
    }
}

/// What finished actions leave for the service to do.
pub(super) struct FinishedActions {
    pub(super) replies: Vec<PeerReply>,
    pub(super) offers: Vec<ViewerOffer>,
    pub(super) prepared: Vec<PreparedAct>,
    pub(super) copies: Vec<CopyWork>,
    pub(super) sessions: Vec<SessionRead>,
    pub(super) skills: Vec<SkillRead>,
}

/// The act as root `text` holds, if it is the action that was called.
fn prepared_act(text: &str, thing: &str, name: &str) -> Option<crowbar_ipc::root_helper::RootAct> {
    use crowbar_ipc::root_helper::RootAct;
    serde_json::from_str(text)
        .ok()
        .filter(|act| matches!(act, RootAct::Action { thing: found, act, .. } if found == thing && act == name))
}

struct PendingActionEntry {
    viewer: bool,
    /// The action whose act as root this works out, and when it was called.
    prepares: Option<(String, String, std::time::Instant)>,
    target: ActionTarget,
    thread_id: String,
    turn: Option<u64>,
    cancel: std::sync::Arc<crate::actions::StartGate>,
}

/// Coordinates background worker threads running non-root `crowbar` OS actions.
pub(super) struct PendingActions {
    wake_rx: Option<std::os::unix::net::UnixStream>,
    wake_tx: Option<std::os::unix::net::UnixStream>,
    next_req_id: u64,
    tx: std::sync::mpsc::Sender<(u64, bool, String)>,
    rx: std::sync::mpsc::Receiver<(u64, bool, String)>,
    active: HashMap<u64, PendingActionEntry>,
    waiting_copies: Vec<CopyWork>,
    creating_copy: Option<u64>,
    create_after: Option<Instant>,
    scripts: HashMap<u64, scripts::Running>,
    capabilities: capabilities::CapabilityWorkers,
    image_launches: images::Launches,
    definitions: definitions::Definitions,
    viewed: viewed::Viewed,
    videos: videos::Videos,
}

impl Default for PendingActions {
    fn default() -> Self {
        let (wake_rx, wake_tx) = match std::os::unix::net::UnixStream::pair() {
            Ok((rx, tx)) => {
                let _ = rx.set_nonblocking(true);
                let _ = tx.set_nonblocking(true);
                (Some(rx), Some(tx))
            }
            Err(_) => (None, None),
        };
        let (tx, rx) = std::sync::mpsc::channel();
        Self {
            viewed: viewed::Viewed::waking(wake_tx.as_ref().and_then(|wake| wake.try_clone().ok())),
            videos: videos::Videos::waking(wake_tx.as_ref().and_then(|wake| wake.try_clone().ok())),
            wake_rx,
            wake_tx,
            next_req_id: 0,
            tx,
            rx,
            active: HashMap::new(),
            waiting_copies: Vec::new(),
            creating_copy: None,
            create_after: None,
            scripts: HashMap::new(),
            capabilities: capabilities::CapabilityWorkers::default(),
            image_launches: images::Launches::default(),
            definitions: definitions::Definitions::default(),
        }
    }
}

impl Drop for PendingActions {
    fn drop(&mut self) {
        for entry in self.active.values() {
            entry.cancel.close();
        }
    }
}

pub(super) enum ActionTarget {
    Bridge(u64),
    Copy(CopyStep),
}

impl ActionTarget {
    fn peer(&self) -> Option<u64> {
        match self {
            Self::Bridge(peer) => Some(*peer),
            Self::Copy(step) => step.peer(),
        }
    }
}

pub(super) struct ActionInvocationRequest {
    pub(super) target: ActionTarget,
    pub(super) thread_id: String,
    pub(super) turn: Option<u64>,
    pub(super) bin: PathBuf,
    pub(super) action: crate::actions::ActionTool,
    pub(super) arguments: serde_json::Value,
    pub(super) cgroup_dir: Option<PathBuf>,
    pub(super) wayland_display: Option<PathBuf>,
}

impl PendingActions {
    pub(super) fn set_person_home(&mut self, home: PathBuf) {
        self.definitions.set_person_home(home);
    }

    pub(super) fn agent_home(
        &mut self,
        peer: u64,
        request: crowbar_protocol::lever::AgentHomeRequest,
    ) -> super::wire::RequestOutcome {
        self.definitions.start(peer, request, self.wake_tx.as_ref())
    }

    pub(super) fn definition_home(&self) -> Option<std::path::PathBuf> {
        self.definitions.home().cloned()
    }

    pub(super) fn person_home(&self) -> Option<PathBuf> {
        self.definitions.person_home()
    }

    pub(super) fn has_agent_home(&self) -> bool {
        self.definitions.home().is_some()
    }

    pub(super) fn read_instructions(
        &mut self,
        thread: &str,
        turn: u64,
        context: crowbar_protocol::lever::DefinitionContext,
        prefix: Option<crate::harness::InstructionPrefix>,
    ) -> std::task::Poll<crate::guidance::InstructionsRead> {
        self.definitions
            .read_for_session(thread, turn, context, prefix, self.wake_tx.as_ref())
    }

    pub(super) fn inspect_guidance(
        &mut self,
        peer: u64,
        inspection: crate::guidance::Inspection,
    ) -> super::wire::RequestOutcome {
        self.definitions.inspect(peer, inspection, self.wake_tx.as_ref())
    }

    pub(super) fn read_skill(&mut self, lookup: SkillLookup) -> Result<(), &'static str> {
        self.definitions.read_skill(lookup, self.wake_tx.as_ref())
    }

    pub(super) fn wake_fd(&self) -> Option<RawFd> {
        use std::os::fd::AsRawFd;
        self.wake_rx.as_ref().map(AsRawFd::as_raw_fd)
    }

    pub(super) fn drain_wake(&mut self) {
        use std::io::Read;
        if let Some(rx) = self.wake_rx.as_mut() {
            let mut buf = [0u8; 64];
            while rx.read(&mut buf).is_ok_and(|n| n > 0) {}
        }
    }

    pub(super) fn has_work_for_thread(&self, thread_id: &str) -> bool {
        self.active.values().any(|e| e.thread_id == thread_id)
            || self.waiting_copies.iter().any(|copy| copy.thread == thread_id)
            || self.scripts.values().any(|entry| entry.matches(thread_id, None))
            || self.capabilities.has_work_for_thread(thread_id)
    }

    pub(super) fn has_work_for_turn(&self, thread_id: &str, turn: u64) -> bool {
        self.active
            .values()
            .any(|e| e.thread_id == thread_id && e.turn == Some(turn))
            || self
                .waiting_copies
                .iter()
                .any(|copy| copy.thread == thread_id && copy.turn == turn)
            || self.scripts.values().any(|entry| entry.matches(thread_id, Some(turn)))
            || self.capabilities.has_work_for_turn(thread_id, turn)
    }

    pub(super) fn active_thread_ids(&self) -> Vec<String> {
        self.active
            .values()
            .map(|e| e.thread_id.clone())
            .chain(self.waiting_copies.iter().map(|copy| copy.thread.clone()))
            .chain(
                self.scripts
                    .values()
                    .filter_map(|entry| entry.current.thread_id.clone()),
            )
            .chain(self.capabilities.active_thread_ids())
            .collect()
    }

    pub(super) fn defer_copy(&mut self, work: CopyWork) {
        self.waiting_copies.push(work);
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(super) fn wait_for_copy_result_for_test(&self, child: &str, ok: bool) -> bool {
        let Ok(result) = self.rx.recv_timeout(Duration::from_secs(5)) else {
            return false;
        };
        let found = result.1 == ok
            && self
                .active
                .get(&result.0)
                .is_some_and(|entry| entry.thread_id == child && matches!(entry.target, ActionTarget::Copy(_)));
        self.tx.send(result).is_ok() && found
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(super) fn expire_active_creation_for_test(&mut self, child: &str) -> bool {
        for entry in self.active.values_mut() {
            if entry.thread_id == child
                && let ActionTarget::Copy(CopyStep::Create(Some(deadline))) = &mut entry.target
            {
                *deadline = Instant::now();
                return true;
            }
        }
        false
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(super) fn expire_copy_retry_for_test(&mut self, child: &str) -> bool {
        let Some(work) = self
            .waiting_copies
            .iter_mut()
            .find(|work| work.thread == child && work.retry_deadline().is_some())
        else {
            return false;
        };
        work.step = CopyStep::Create(Some(Instant::now()));
        self.create_after = None;
        true
    }

    pub(super) fn set_copy_creation_paused(&mut self, child: &str, turn: u64, paused: bool) {
        let retry = (!paused).then(|| Instant::now() + crowbar_protocol::describe::ACTION_WAIT);
        for work in &mut self.waiting_copies {
            if work.thread == child
                && work.turn == turn
                && let CopyStep::Create(deadline) = &mut work.step
                && (paused || matches!(work.progress, CopyProgress::Finished { .. }))
            {
                *deadline = retry;
            }
        }
        for entry in self.active.values_mut() {
            if entry.thread_id == child
                && entry.turn == Some(turn)
                && let ActionTarget::Copy(CopyStep::Create(deadline)) = &mut entry.target
            {
                *deadline = retry;
            }
        }
    }

    pub(super) fn delay_copy_creation(&mut self, until: Instant) {
        self.create_after = Some(until);
    }

    pub(super) fn next_copy_retry(&self) -> Option<Duration> {
        self.waiting_copies
            .iter()
            .filter_map(CopyWork::retry_deadline)
            .chain(self.create_after)
            .min()
            .map(|at| at.saturating_duration_since(Instant::now()))
    }

    pub(super) fn copy_store_busy(&self) -> bool {
        self.creating_copy.is_some() || self.create_after.is_some()
    }

    pub(super) fn cancel_stale_copies(&self, current: impl Fn(&str, u64) -> bool) {
        for entry in self.active.values() {
            if matches!(entry.target, ActionTarget::Copy(_))
                && let Some(turn) = entry.turn
                && !current(&entry.thread_id, turn)
            {
                entry.cancel.close();
            }
        }
    }

    pub(super) fn spawn(&mut self, req: ActionInvocationRequest) {
        let ActionInvocationRequest {
            mut target,
            thread_id,
            turn,
            bin,
            action,
            arguments,
            cgroup_dir,
            wayland_display,
        } = req;
        if let Some(peer) = target.peer() {
            self.forget_action(peer);
        }
        self.next_req_id = self.next_req_id.wrapping_add(1);
        let req_id = self.next_req_id;
        let copy_create_deadline = if let ActionTarget::Copy(CopyStep::Create(deadline)) = &mut target {
            self.creating_copy = Some(req_id);
            Some(*deadline.get_or_insert_with(|| Instant::now() + crowbar_protocol::describe::ACTION_WAIT))
        } else {
            None
        };
        let cancel = std::sync::Arc::<crate::actions::StartGate>::default();
        self.active.insert(
            req_id,
            PendingActionEntry {
                viewer: action.thing == "viewer" && matches!(action.act.as_str(), "open" | "compare" | "jump"),
                prepares: action
                    .prepared
                    .then(|| (action.thing.clone(), action.act.clone(), std::time::Instant::now())),
                target,
                thread_id: thread_id.clone(),
                turn,
                cancel: cancel.clone(),
            },
        );
        let tx = self.tx.clone();
        let wake = self.wake_tx.as_ref().and_then(|s| s.try_clone().ok());
        std::thread::spawn(move || {
            let (ok, text) = crate::actions::invoke_binary(
                &bin,
                &action,
                &arguments,
                crate::actions::ActionRunContext {
                    thread_id: Some(&thread_id),
                    cgroup_dir: cgroup_dir.as_deref(),
                    wayland_display: wayland_display.as_deref(),
                    cancel: Some(&cancel),
                    copy_create_deadline,
                },
                None,
            );
            let _ = tx.send((req_id, ok, text));
            if let Some(mut w) = wake {
                use std::io::Write;
                let _ = w.write_all(&[1]);
            }
        });
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(super) fn set_image_launcher(&mut self, socket: PathBuf) {
        self.image_launches.set_socket(socket);
    }

    pub(super) fn launch_generated_image(
        &mut self,
        peer: u64,
        request: &crowbar_protocol::lever::OpenGeneratedImage,
        file: crate::attachments::PictureFile,
    ) -> bool {
        self.wake_tx
            .as_ref()
            .is_some_and(|wake| self.image_launches.open_generated(peer, request, file, wake))
    }

    /// The pictures the Agent looked at, on their way to the record.
    pub(super) fn viewed(&mut self) -> &mut viewed::Viewed {
        &mut self.viewed
    }

    /// The videos replies embed, on their way to the record.
    pub(super) fn videos(&mut self) -> &mut videos::Videos {
        &mut self.videos
    }

    pub(super) fn open_video(
        &mut self,
        peer: u64,
        request: &crowbar_protocol::lever::VideoRequest,
        source: crate::store::VideoSource,
        sight: Sight,
    ) -> bool {
        self.wake_tx
            .as_ref()
            .is_some_and(|wake| self.image_launches.open_video(peer, request, source, sight, wake))
    }

    pub(super) fn open_viewed_image(
        &mut self,
        peer: u64,
        request: &crowbar_protocol::lever::ViewedImageRequest,
        files: Vec<crate::attachments::PictureFile>,
        sight: Sight,
    ) -> bool {
        self.wake_tx
            .as_ref()
            .is_some_and(|wake| self.image_launches.open_viewed(peer, request, files, sight, wake))
    }

    pub(super) fn read_viewed_image(
        &mut self,
        peer: u64,
        request: &crowbar_protocol::lever::ViewedImageRequest,
        state: PathBuf,
        files: crate::store::ViewedFiles,
        sight: Sight,
    ) -> bool {
        self.wake_tx.as_ref().is_some_and(|wake| {
            self.image_launches
                .read_viewed(peer, request, state, files, sight, wake)
        })
    }

    pub(super) fn finished(&mut self) -> FinishedActions {
        let (mut offers, mut prepared) = (Vec::new(), Vec::new());
        self.drain_wake();
        let mut replies = self.image_launches.drain_replies();
        let mut sessions = Vec::new();
        let mut skills = Vec::new();
        replies.extend(self.definitions.completed(&mut sessions, &mut skills));
        if self.create_after.is_some_and(|at| at <= Instant::now()) {
            self.create_after = None;
        }
        let mut copies = std::mem::take(&mut self.waiting_copies);
        while let Ok((req_id, mut ok, mut text)) = self.rx.try_recv() {
            if self.creating_copy == Some(req_id) {
                self.creating_copy = None;
            }
            if let Some(entry) = self.active.remove(&req_id) {
                let peer_id = match entry.target {
                    ActionTarget::Bridge(peer) => peer,
                    ActionTarget::Copy(step) => {
                        copies.push(CopyWork {
                            thread: entry.thread_id,
                            turn: entry.turn.unwrap_or_default(),
                            step,
                            progress: CopyProgress::Finished { ok, text },
                        });
                        continue;
                    }
                };
                if ok && let Some((thing, name, since)) = entry.prepares {
                    match prepared_act(&text, &thing, &name) {
                        Some(act) => {
                            prepared.push(PreparedAct {
                                peer: peer_id,
                                thread: entry.thread_id,
                                turn: entry.turn.unwrap_or_default(),
                                act,
                                since,
                            });
                            continue;
                        }
                        None => {
                            (ok, text) = (
                                false,
                                format!(
                                    "crowbar did not say which act as root {thing} {name} is. Nothing was asked for."
                                ),
                            );
                        }
                    }
                }
                if ok
                    && entry.viewer
                    && let Some(turn) = entry.turn
                    && let Ok(crowbar_protocol::viewer::Presented::Offered { inspect }) = serde_json::from_str(&text)
                {
                    offers.push(ViewerOffer {
                        thread: entry.thread_id,
                        turn,
                        peer: peer_id,
                        presentation: inspect,
                    });
                }
                replies.push(PeerReply {
                    peer_id,
                    message: mcp_result(ok, text, None),
                    subscribe: None,
                });
            }
        }
        FinishedActions {
            replies,
            copies,
            offers,
            prepared,
            sessions,
            skills,
        }
    }

    pub(super) fn cancel_peer(&mut self, peer_id: u64) {
        self.capabilities.cancel_peer(peer_id);
        self.image_launches.cancel_peer(peer_id);
        self.definitions.forget(peer_id);
        if let Some(entry) = self.scripts.get(&peer_id) {
            entry.cancel();
        }
        self.forget_action(peer_id);
    }

    fn forget_action(&mut self, peer_id: u64) {
        self.waiting_copies.retain(|work| work.step.peer() != Some(peer_id));
        self.active.retain(|_, entry| {
            if entry.target.peer() == Some(peer_id) {
                entry.cancel.close();
                false
            } else {
                true
            }
        });
    }

    pub(super) fn cancel_thread(&mut self, thread_id: &str, why: &str) -> Vec<PeerReply> {
        self.videos.cancel(thread_id, None);
        self.cancel_for_turn(thread_id, None, why)
    }

    pub(super) fn cancel_for_turn(&mut self, thread_id: &str, turn: Option<u64>, why: &str) -> Vec<PeerReply> {
        for entry in self.scripts.values().filter(|entry| entry.matches(thread_id, turn)) {
            entry.cancel();
        }
        let matching: Vec<u64> = self
            .active
            .iter()
            .filter(|(_, entry)| entry.thread_id == thread_id && turn.is_none_or(|t| entry.turn == Some(t)))
            .map(|(id, _)| *id)
            .collect();
        let mut replies = self.capabilities.cancel_for_turn(thread_id, turn, why);
        self.waiting_copies.retain(|work| {
            if work.thread != thread_id || turn.is_some_and(|turn| turn != work.turn) {
                return true;
            }
            if let Some(peer_id) = work.step.peer() {
                replies.push(PeerReply {
                    peer_id,
                    message: mcp_result(false, why.to_string(), None),
                    subscribe: None,
                });
            }
            false
        });
        for id in matching {
            if let Some(entry) = self.active.remove(&id) {
                entry.cancel.close();
                let Some(peer_id) = entry.target.peer() else { continue };
                replies.push(PeerReply {
                    peer_id,
                    message: mcp_result(false, why.to_string(), None),
                    subscribe: None,
                });
            }
        }
        replies
    }
}
