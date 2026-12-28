use super::super::instances::{ImageScope, ResolvedImageTarget};
use super::super::own_act::{ImageAct, ImageRecord};
use super::super::wire::{PeerReply, error_reply, mcp_result};
use super::super::{HarnessKey, HarnessPollFd, Service};
use crate::attachments::GeneratedImage;
use crate::factory;
use crate::harness::{
    EphemeralImagePrompt, EphemeralImageSession, Harness, HarnessEvent, HarnessLaunchOptions, PromptAttachments,
    TurnOutcome,
};
use crate::image_gen::deferral::{ImageToolPolicy, evaluate_in_thread_policy, should_defer_in_thread_call};
use crate::image_gen::staging::{PrivateStagingDir, is_expected_native_image_act};
use crate::image_gen::storage::{OutputDestination, publish_verified_image};
use crate::image_gen::validate::{ValidatedImageRequest, load_reference_images};
use crate::image_gen::{CancelHandle, ImageCompletion, ImageGenError, ImageGenErrorKind, image_preview};
use crate::log::{Event, Log};
use crowbar_protocol::lever::{
    CapabilityBackend, GeneratedImageResult, HarnessInstanceConfig, ProjectCapabilityRule, Reply as WireReply,
};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::net::UnixStream;
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

pub(crate) const DEFAULT_IMAGE_GEN_TIMEOUT: Duration = Duration::from_secs(180);
const DELETE_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_IMAGE_GEN_RUNS: usize = 2;
const MAX_ANSWER_BYTES: usize = 64 * 1024;

enum Phase {
    Preparing,
    Starting,
    Session,
    Model,
    Checking,
    Generating,
    Deleting,
    Finalizing,
}

struct PreparedStaging {
    destination: OutputDestination,
    staging: PrivateStagingDir,
    prompt: String,
}

enum ImageWorkerEvent {
    Prepared {
        run_id: u64,
        result: Result<PreparedStaging, ImageGenError>,
    },
    Finalized {
        run_id: u64,
        result: Result<ImageCompletion, ImageGenError>,
    },
}

struct HarnessImageRun {
    peer_id: u64,
    revision: u64,
    scope: Option<ImageScope>,
    act: Option<ImageAct>,
    request_id: String,
    instance: HarnessInstanceConfig,
    requested_backend: Option<CapabilityBackend>,
    requested_provider: Option<String>,
    native_tool: &'static str,
    target_model: String,
    free_hosted_models: bool,
    prompt: String,
    destination: Option<OutputDestination>,
    staging: Option<PrivateStagingDir>,
    cancel: Arc<CancelHandle>,
    harness: Option<Box<dyn Harness>>,
    name: String,
    phase: Phase,
    session: Option<String>,
    brain_session: Option<String>,
    allowed_act_call_id: Option<String>,
    generator_completed: bool,
    answer_text: String,
    deadline: Instant,
    ready_to_finalize: bool,
    outcome: Option<Result<ImageCompletion, ImageGenError>>,
    reply_sent: bool,
    record_emitted: bool,
    opening: bool,
}

impl HarnessImageRun {
    fn disconnected(&mut self) {
        self.session = None;
        self.opening = false;
        if !self.ready_to_finalize && self.outcome.is_none() {
            self.outcome = Some(Err(ImageGenError::provider(
                "The Harness ended before image generation finished.",
            )));
        }
    }

    fn expire(&mut self, now: Instant) {
        if self.outcome.is_some() || self.ready_to_finalize || now < self.deadline || !self.cancel.cancel() {
            return;
        }
        if let (Some(harness), Some(session)) = (self.harness.as_mut(), self.session.as_deref()) {
            harness.cancel_session(session);
        }
        self.outcome = Some(Err(ImageGenError::provider("Image generation timed out.")));
        self.deadline = now + DELETE_TIMEOUT;
    }

    fn matches_thread(&self, thread_id: &str, turn: Option<u64>) -> bool {
        self.act
            .as_ref()
            .is_some_and(|act| act.thread == thread_id && turn.is_none_or(|t| act.turn == t))
    }

    fn record_for_outcome(
        &mut self,
        status: &'static str,
        completion: Option<&mut ImageCompletion>,
    ) -> Option<ImageRecord> {
        if self.record_emitted {
            return None;
        }
        let act = self.act.clone()?;
        self.record_emitted = true;
        let output = completion.map(|image| GeneratedImage {
            metadata: image.metadata.clone(),
            source: act.source.clone(),
            thumbnail: std::mem::take(&mut image.thumbnail),
        });
        Some(ImageRecord { act, status, output })
    }
}

pub(in crate::service) struct HarnessImageCoordinator {
    runs: BTreeMap<u64, HarnessImageRun>,
    records: Vec<ImageRecord>,
    workers: BTreeMap<u64, std::thread::JoinHandle<()>>,
    cleanup: Vec<std::thread::JoinHandle<()>>,
    wake_rx: Option<UnixStream>,
    wake_tx: Option<UnixStream>,
    worker_tx: mpsc::Sender<ImageWorkerEvent>,
    worker_rx: mpsc::Receiver<ImageWorkerEvent>,
    next_id: u64,
    timeout: Duration,
}

impl Default for HarnessImageCoordinator {
    fn default() -> Self {
        let (wake_rx, wake_tx) = match UnixStream::pair() {
            Ok((rx, tx)) => {
                let _ = rx.set_nonblocking(true);
                let _ = tx.set_nonblocking(true);
                (Some(rx), Some(tx))
            }
            Err(_) => (None, None),
        };
        let (worker_tx, worker_rx) = mpsc::channel();
        Self {
            runs: BTreeMap::new(),
            records: Vec::new(),
            workers: BTreeMap::new(),
            cleanup: Vec::new(),
            wake_rx,
            wake_tx,
            worker_tx,
            worker_rx,
            next_id: 1,
            timeout: DEFAULT_IMAGE_GEN_TIMEOUT,
        }
    }
}

impl HarnessImageCoordinator {
    pub(super) fn wake_fd(&self) -> Option<RawFd> {
        self.wake_rx.as_ref().map(AsRawFd::as_raw_fd)
    }

    fn has_capacity(&mut self) -> bool {
        self.cleanup.retain(|worker| !worker.is_finished());
        let abandoned = self.workers.keys().filter(|id| !self.runs.contains_key(id)).count();
        self.runs.len() + abandoned + self.cleanup.len() < MAX_IMAGE_GEN_RUNS
    }

    fn take_worker_event(&mut self) -> Option<ImageWorkerEvent> {
        let event = self.worker_rx.try_recv().ok()?;
        let (ImageWorkerEvent::Prepared { run_id, .. } | ImageWorkerEvent::Finalized { run_id, .. }) = &event;
        self.workers.remove(run_id);
        Some(event)
    }

    fn discard_staging(&mut self, staging: Option<PrivateStagingDir>) {
        if let Some(staging) = staging
            && let Ok(worker) = std::thread::Builder::new()
                .name("image-gen-cleanup".into())
                .spawn(move || drop(staging))
        {
            self.cleanup.push(worker);
        }
    }

    fn wake_sender(&self) -> Option<UnixStream> {
        self.wake_tx.as_ref().and_then(|s| s.try_clone().ok())
    }

    fn drain_wake(&mut self) {
        if let Some(rx) = self.wake_rx.as_mut() {
            let mut buf = [0u8; 64];
            while rx.read(&mut buf).is_ok_and(|n| n > 0) {}
        }
    }
    pub(super) fn next_timeout(&self) -> Option<Duration> {
        let now = Instant::now();
        self.runs
            .values()
            .filter(|run| !run.cancel.is_publishing())
            .map(|run| run.deadline.saturating_duration_since(now))
            .min()
    }

    pub(super) fn has_pending_events(&self) -> bool {
        self.runs
            .values()
            .any(|run| run.harness.as_ref().is_some_and(|h| h.has_pending_events()))
    }

    pub(super) fn run_pids(&self) -> Vec<u32> {
        self.runs
            .values()
            .filter_map(|run| run.harness.as_ref().and_then(|h| h.pid()))
            .collect()
    }

    pub(super) fn has_request(&self, id: &str) -> bool {
        self.runs.values().any(|run| run.request_id == id)
    }

    fn cancel_matching(
        &mut self,
        predicate: impl Fn(&HarnessImageRun) -> bool,
        reason: &str,
        suppress_reply: bool,
    ) -> (Vec<u64>, Vec<PeerReply>) {
        let mut ids = Vec::new();
        let mut replies = Vec::new();
        for (&id, run) in &mut self.runs {
            if !predicate(run) {
                continue;
            }
            if run.outcome.is_some() || !run.cancel.cancel() {
                run.reply_sent |= suppress_reply;
                continue;
            }
            run.ready_to_finalize = false;
            if let (Some(harness), Some(session)) = (run.harness.as_mut(), run.session.as_deref()) {
                harness.cancel_session(session);
            }
            run.outcome = Some(Err(ImageGenError::new(ImageGenErrorKind::Cancelled, reason)));
            if let Some(record) = run.record_for_outcome("cancelled", None) {
                self.records.push(record);
            }
            if !suppress_reply && !run.reply_sent {
                replies.push(reply_for_caller(
                    run.peer_id,
                    run.act.is_some(),
                    Err(ImageGenError::new(ImageGenErrorKind::Cancelled, reason)),
                ));
            }
            run.reply_sent = true;
            run.deadline = run.deadline.min(Instant::now() + DELETE_TIMEOUT);
            ids.push(id);
        }
        (ids, replies)
    }

    pub(super) fn cancel_for_turn(&mut self, thread_id: &str, turn: u64, reason: &str) -> Vec<PeerReply> {
        let (ids, replies) = self.cancel_matching(|run| run.matches_thread(thread_id, Some(turn)), reason, false);
        if !ids.is_empty() {
            wake_loop(&mut self.wake_tx);
        }
        replies
    }

    pub(in crate::service) fn has_work_for_thread(&self, thread_id: &str) -> bool {
        self.runs.values().any(|run| run.matches_thread(thread_id, None))
    }

    pub(in crate::service) fn has_work_for_turn(&self, thread_id: &str, turn: u64) -> bool {
        self.runs.values().any(|run| run.matches_thread(thread_id, Some(turn)))
    }

    pub(super) fn active_thread_ids(&self) -> Vec<String> {
        self.runs
            .values()
            .filter_map(|run| run.act.as_ref().map(|act| act.thread.clone()))
            .collect()
    }

    pub(in crate::service) fn take_image_records(&mut self) -> Vec<ImageRecord> {
        std::mem::take(&mut self.records)
    }
}

fn wake_loop(wake: &mut Option<UnixStream>) {
    if let Some(stream) = wake.as_mut() {
        let _ = stream.write_all(&[1]);
    }
}

fn reply_for_caller(peer_id: u64, is_mcp: bool, outcome: Result<ImageCompletion, ImageGenError>) -> PeerReply {
    let message = if is_mcp {
        match outcome {
            Ok(completion) => {
                let text = serde_json::to_string(&completion.metadata)
                    .unwrap_or_else(|_| format!("Generated image saved to {}", completion.metadata.path));
                mcp_result(true, text, completion.preview)
            }
            Err(err) => {
                let reason = match err.kind {
                    ImageGenErrorKind::ProviderError => {
                        "The Harness did not return a usable image. Check the model and image tool."
                    }
                    kind => kind.image_tool_message(),
                };
                mcp_result(false, reason.into(), None)
            }
        }
    } else {
        match outcome {
            Ok(completion) => WireReply::GeneratedImage(completion.metadata).into(),
            Err(err) => error_reply(err.kind.to_wire_code(), &err.message),
        }
    };
    PeerReply {
        peer_id,
        message,
        subscribe: None,
    }
}

impl Service {
    #[cfg(any(test, feature = "test-support"))]
    pub fn expire_image_generation_for_test(&mut self) {
        for run in self.titles.image_gen.runs.values_mut() {
            run.deadline = Instant::now();
        }
    }

    fn thread_image_backend(&self, thread_id: &str) -> (String, Option<&'static str>) {
        let instance_id = self
            .slot_instance_id(&HarnessKey::Thread(thread_id.to_owned()))
            .or_else(|| {
                self.recorded()
                    .meta(thread_id)
                    .ok()
                    .flatten()
                    .map(|meta| meta.harness_instance)
            })
            .unwrap_or_default();
        let tool = self
            .instance_config(&instance_id)
            .and_then(|inst| factory::native_image_generator(inst.kind))
            .map(|spec| spec.native_tool);
        (instance_id, tool)
    }

    pub(in crate::service) fn image_tool_policy_for_thread(
        &mut self,
        thread_id: &str,
        limit: Option<&ProjectCapabilityRule>,
    ) -> ImageToolPolicy {
        let (instance, tool) = self.thread_image_backend(thread_id);
        let status = self.capabilities().image_status(limit);
        evaluate_in_thread_policy(&instance, tool, &status)
    }

    pub(in crate::service) fn native_image_refusal(&self, thread_id: &str, target: &str) -> Option<String> {
        let (instance, tool) = self.thread_image_backend(thread_id);
        if !should_defer_in_thread_call(instance.as_str(), tool.is_some(), (CapabilityBackend::Harness, target)) {
            return None;
        }
        Some(format!(
            "This thread is already running on '{instance}'. Use its native '{}' tool to generate the image.",
            tool?
        ))
    }

    pub(in crate::service) fn start_harness_image_generation(
        &mut self,
        peer_id: u64,
        act: Option<ImageAct>,
        inst: HarnessInstanceConfig,
        validated: ValidatedImageRequest,
        scope: Option<ImageScope>,
        log: &mut Log,
    ) -> Result<String, ImageGenError> {
        if !self.titles.image_gen.has_capacity() {
            return Err(ImageGenError::new(
                ImageGenErrorKind::Refused,
                "Too many image-generation runs are already in flight.",
            ));
        }

        let target_id = inst.id.clone();
        let version = self.instances.probe_of(&target_id).and_then(|p| p.version.as_deref());
        let Some(spec) = factory::native_image_generator(inst.kind) else {
            return Err(ImageGenError::new(
                ImageGenErrorKind::Unsupported,
                format!("Harness '{}' does not support native image generation.", inst.name),
            ));
        };
        if !factory::supports_ephemeral_image_generation(&inst, version) {
            return Err(ImageGenError::new(
                ImageGenErrorKind::Unsupported,
                format!(
                    "Harness '{}' cannot run an isolated ephemeral image-generation session with its current version or configuration.",
                    inst.name
                ),
            ));
        }
        if let Some(requested_model) = validated.model.as_deref()
            && requested_model != spec.model
        {
            return Err(ImageGenError::new(
                ImageGenErrorKind::Unsupported,
                format!(
                    "Harness '{}' supports only verified image-generation model '{}'.",
                    inst.name, spec.model
                ),
            ));
        }

        let request_id = self.image_request_id(validated.request_id.as_deref())?;
        let store_dir = self
            .store_dir()
            .ok_or_else(|| ImageGenError::storage("Lever store directory is unavailable."))?;
        let free_hosted_models = self.free_hosted_models_for(&target_id);
        let run_id = self.titles.image_gen.next_id;
        self.titles.image_gen.next_id += 1;
        let name = format!("image-gen-{run_id}");
        let cancel = Arc::new(CancelHandle::new());
        let worker_cancel = Arc::clone(&cancel);
        let tx = self.titles.image_gen.worker_tx.clone();
        let mut wake = self.titles.image_gen.wake_sender();
        let build_prompt = spec.build_prompt;
        let requested_backend = validated.backend;
        let requested_provider = validated.provider.clone();

        let worker = std::thread::Builder::new()
            .name("image-gen-prep".into())
            .spawn(move || {
                let result = (|| -> Result<PreparedStaging, ImageGenError> {
                    if worker_cancel.is_cancelled() {
                        return Err(ImageGenError::cancelled());
                    }
                    let destination = OutputDestination::prepare(&store_dir, validated.output_path.as_deref())?;
                    let references = load_reference_images(&validated.reference_images)?;
                    if worker_cancel.is_cancelled() {
                        return Err(ImageGenError::cancelled());
                    }
                    let staging = PrivateStagingDir::create(&store_dir, run_id, &references)?;
                    if worker_cancel.is_cancelled() {
                        drop(staging);
                        return Err(ImageGenError::cancelled());
                    }
                    let size_text = validated.sizing.size.map(|size| size.to_string());
                    let prompt = (build_prompt)(&EphemeralImagePrompt {
                        prompt: &validated.prompt,
                        reference_paths: staging.reference_paths(),
                        aspect_ratio: validated
                            .sizing
                            .aspect_ratio
                            .map(crate::image_gen::validate::AspectRatio::as_str),
                        size: size_text.as_deref(),
                    });
                    Ok(PreparedStaging {
                        destination,
                        staging,
                        prompt,
                    })
                })();
                let _ = tx.send(ImageWorkerEvent::Prepared { run_id, result });
                wake_loop(&mut wake);
            })
            .map_err(|_| ImageGenError::storage("Could not spawn image staging worker."))?;

        self.titles.image_gen.workers.insert(run_id, worker);
        let _ = log.write(
            Event::Harness,
            &format!("queued ephemeral {} image-generation run {request_id}", inst.name),
        );

        let run = HarnessImageRun {
            peer_id,
            revision: self.project_revision(),
            scope,
            act,
            request_id: request_id.clone(),
            instance: inst,
            requested_backend,
            requested_provider,
            native_tool: spec.native_tool,
            target_model: spec.model.to_string(),
            free_hosted_models,
            prompt: String::new(),
            destination: None,
            staging: None,
            cancel,
            harness: None,
            name,
            phase: Phase::Preparing,
            session: None,
            brain_session: None,
            allowed_act_call_id: None,
            generator_completed: false,
            answer_text: String::new(),
            deadline: Instant::now() + self.titles.image_gen.timeout,
            ready_to_finalize: false,
            outcome: None,
            reply_sent: false,
            record_emitted: false,
            opening: false,
        };
        self.titles.image_gen.runs.insert(run_id, run);
        Ok(request_id)
    }

    fn pending_image_refusal(&mut self, id: u64) -> Option<ImageGenError> {
        let run = self.titles.image_gen.runs.get(&id)?;
        if run.outcome.is_some()
            || !matches!(
                run.phase,
                Phase::Preparing | Phase::Starting | Phase::Session | Phase::Model | Phase::Checking
            )
        {
            return None;
        }
        if let Some(act) = &run.act
            && (!self.project_settings_current(run.revision) || self.image_mode(&act.thread, act.turn).is_none())
        {
            return Some(ImageGenError::new(
                ImageGenErrorKind::Refused,
                "The turn or image generation settings changed. Try again.",
            ));
        }
        if !run.cancel.is_cancelled() && self.settings_file_unchanged() {
            let backend = run.requested_backend;
            let provider = run.requested_provider.clone();
            let limit = run.scope.as_ref().and_then(|scope| scope.limit.clone());
            let target = self
                .capabilities()
                .resolve_image_target(backend, provider.as_deref(), None, limit.as_ref());
            if let Ok(ResolvedImageTarget::Harness { instance, model, .. }) = target
                && self
                    .titles
                    .image_gen
                    .runs
                    .get(&id)
                    .is_some_and(|run| *instance == run.instance && model == run.target_model)
            {
                return None;
            }
        }
        Some(ImageGenError::new(
            ImageGenErrorKind::Refused,
            "The image destination changed. Request image generation again.",
        ))
    }

    fn spawn_prepared_image_run(&mut self, id: u64, prepared: PreparedStaging, log: &mut Log) -> Option<PeerReply> {
        let refusal = self.pending_image_refusal(id);
        let Some(run) = self.titles.image_gen.runs.get_mut(&id) else {
            self.titles.image_gen.discard_staging(Some(prepared.staging));
            return None;
        };
        run.expire(Instant::now());
        if run.outcome.is_none()
            && let Some(err) = refusal
        {
            run.outcome = Some(Err(err));
        }
        if !matches!(run.phase, Phase::Preparing) || run.cancel.is_cancelled() || run.outcome.is_some() {
            self.titles.image_gen.discard_staging(Some(prepared.staging));
            return self.settle_image_gen_run(id, Some(log));
        }

        let options = HarnessLaunchOptions {
            free_hosted_models: run.free_hosted_models,
            background_compaction: None,
            prompt_suggestions: false,
            mcp_server: None,
            thread_id: Some(run.name.clone()),
            cgroup_dir: None,
            wayland_display: None,
            unsaved: true,
            image_generation: Some(EphemeralImageSession {
                staging_dir: prepared.staging.root().to_path_buf(),
                output_dir: prepared.staging.output_dir().to_path_buf(),
                reference_paths: prepared.staging.reference_paths().to_vec(),
            }),
            ..HarnessLaunchOptions::default()
        };

        let config = crate::settings::to_harness_config(&run.instance);
        let request_id = run.request_id.clone();
        match self.harness_factory.spawn(&config, options) {
            Ok(harness) => {
                let _ = log.write(
                    Event::Harness,
                    &format!("started ephemeral {} image-generation run {request_id}", config.name),
                );
                let Some(run) = self.titles.image_gen.runs.get_mut(&id) else {
                    self.titles.image_gen.discard_staging(Some(prepared.staging));
                    let keep = self.active_harness_pids(None);
                    harness.kill_tree(&keep);
                    return None;
                };
                run.destination = Some(prepared.destination);
                run.staging = Some(prepared.staging);
                run.prompt = prepared.prompt;
                run.phase = Phase::Starting;
                let ready = harness.is_initialized();
                run.harness = Some(harness);
                if ready {
                    Self::open_image_gen_session(run);
                }
                None
            }
            Err(_) => {
                self.titles.image_gen.discard_staging(Some(prepared.staging));
                if let Some(run) = self.titles.image_gen.runs.get_mut(&id) {
                    run.outcome = Some(Err(ImageGenError::provider(
                        "Could not start isolated image-generation harness.",
                    )));
                }
                self.settle_image_gen_run(id, Some(log))
            }
        }
    }

    fn open_image_gen_session(run: &mut HarnessImageRun) {
        let Some(staging) = run.staging.as_ref() else {
            run.outcome = Some(Err(ImageGenError::storage("Image staging folder is missing.")));
            return;
        };
        let Some(harness) = run.harness.as_mut() else {
            run.outcome = Some(Err(ImageGenError::provider("The harness did not start.")));
            return;
        };
        run.phase = Phase::Session;
        run.opening = true;
        let cwd = staging.root().to_string_lossy().into_owned();
        harness.ensure_session(&run.name, 1, &cwd, None, &[]);
    }

    fn send_image_gen_prompt(run: &mut HarnessImageRun) {
        let Some(session) = run.session.clone() else {
            run.outcome = Some(Err(ImageGenError::provider("The harness opened no session.")));
            return;
        };
        let Some(harness) = run.harness.as_mut() else {
            run.outcome = Some(Err(ImageGenError::provider("The harness ended before prompting.")));
            return;
        };
        run.phase = Phase::Generating;
        harness.send_prompt(&run.name, 1, &session, None, PromptAttachments::default(), &run.prompt);
    }

    pub(in crate::service) fn finish_image_prompt_check(
        &mut self,
        id: u64,
        current: bool,
        log: &mut Log,
    ) -> Option<PeerReply> {
        let refusal = self.pending_image_refusal(id);
        let run = self.titles.image_gen.runs.get_mut(&id)?;
        if !matches!(run.phase, Phase::Checking) || run.outcome.is_some() || run.cancel.is_cancelled() {
            return None;
        }
        run.expire(Instant::now());
        if run.outcome.is_some() {
            return self.settle_image_gen_run(id, Some(log));
        }
        if let Some(err) = refusal {
            run.outcome = Some(Err(err));
        } else if !current {
            run.outcome = Some(Err(ImageGenError::new(
                ImageGenErrorKind::Refused,
                "The project folder or its image generation limits changed. Try again.",
            )));
        } else {
            Self::send_image_gen_prompt(run);
        }
        self.settle_image_gen_run(id, Some(log))
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(in crate::service) fn image_gen_run_ids(&self) -> Vec<u64> {
        self.titles.image_gen.runs.keys().copied().collect()
    }

    pub(in crate::service) fn image_gen_poll_fds(&self) -> Vec<HarnessPollFd> {
        self.titles
            .image_gen
            .runs
            .iter()
            .filter_map(|(&id, run)| {
                let harness = run.harness.as_ref()?;
                let stdout_fd = harness.stdout_fd()?;
                let stdin_fd = harness.wants_write().then(|| harness.stdin_fd()).flatten();
                Some(HarnessPollFd {
                    key: HarnessKey::ImageGen(id),
                    stdout_fd: Some(stdout_fd),
                    stdin_fd,
                })
            })
            .collect()
    }

    pub(in crate::service) fn on_image_gen_writable(&mut self, id: u64, log: &mut Log) -> Option<PeerReply> {
        let run = self.titles.image_gen.runs.get_mut(&id)?;
        if run.harness.as_mut()?.on_writable() {
            return None;
        }
        run.disconnected();
        self.settle_image_gen_run(id, Some(log))
    }

    pub(in crate::service) fn on_image_gen_readable(&mut self, id: u64, log: &mut Log) -> Vec<PeerReply> {
        let refusal = self.pending_image_refusal(id);
        let Some(run) = self.titles.image_gen.runs.get_mut(&id) else {
            return Vec::new();
        };
        let Some((events, own_sessions)) = run
            .harness
            .as_mut()
            .map(|harness| (harness.on_readable(), harness.own_session_ids()))
        else {
            return Vec::new();
        };
        if let Some(err) = refusal {
            run.outcome = Some(Err(err));
        }
        let mut sessions_to_ignore = Vec::new();
        let mut check = None;
        for event in events {
            run.expire(Instant::now());
            match event {
                HarnessEvent::Initialized => {
                    if matches!(run.phase, Phase::Starting) && run.outcome.is_none() {
                        Self::open_image_gen_session(run);
                    }
                }
                HarnessEvent::InitializeFailed { .. } => {
                    if run.outcome.is_none() {
                        run.outcome = Some(Err(ImageGenError::provider(
                            "The image-generation harness failed to initialize.",
                        )));
                    }
                }
                HarnessEvent::SessionReady {
                    thread_id, session_id, ..
                } if matches!(run.phase, Phase::Session) => {
                    run.opening = false;
                    if thread_id != run.name || session_id.is_empty() {
                        run.disconnected();
                        continue;
                    }
                    run.session = Some(session_id.clone());
                    run.brain_session = Some(session_id.clone());
                    sessions_to_ignore.push(session_id.clone());
                    if run.outcome.is_some() {
                        continue;
                    }
                    run.phase = Phase::Model;
                    if let Some(harness) = run.harness.as_mut() {
                        harness.set_session_model(&run.name, None, &session_id, &run.target_model);
                    }
                }
                HarnessEvent::SessionFailed { .. } => {
                    run.opening = false;
                    if run.outcome.is_none() {
                        run.outcome = Some(Err(ImageGenError::provider(
                            "The image-generation harness could not open an isolated session.",
                        )));
                    }
                }
                HarnessEvent::ModelSetFailed { .. } => {
                    if run.outcome.is_none() {
                        run.outcome = Some(Err(ImageGenError::provider(
                            "The image-generation harness could not select the verified model.",
                        )));
                    }
                }
                HarnessEvent::ModelSet {
                    thread_id,
                    turn,
                    model,
                    catalog,
                } if matches!(run.phase, Phase::Model) && run.outcome.is_none() => {
                    if thread_id != run.name
                        || turn.is_some()
                        || model != run.target_model
                        || catalog.and_then(|c| c.default_model).as_ref() != Some(&model)
                    {
                        run.outcome = Some(Err(ImageGenError::provider(
                            "The Harness did not confirm the requested Model.",
                        )));
                    } else if let Some(scope) = run.scope.as_ref() {
                        run.phase = Phase::Checking;
                        check = Some((run.peer_id, scope.prompt_check(id)));
                    } else {
                        Self::send_image_gen_prompt(run);
                    }
                }
                HarnessEvent::TextChunk { thread_id, text }
                    if thread_id == run.name && matches!(run.phase, Phase::Generating) =>
                {
                    let remaining = MAX_ANSWER_BYTES.saturating_sub(run.answer_text.len());
                    if remaining > 0 {
                        let mut take = text.len().min(remaining);
                        while take > 0 && !text.is_char_boundary(take) {
                            take -= 1;
                        }
                        run.answer_text.push_str(&text[..take]);
                    }
                }
                HarnessEvent::PermissionRequested { handle, .. } => {
                    if let Some(harness) = run.harness.as_mut() {
                        harness.answer_permission(handle, None);
                    }
                    if run.outcome.is_none() {
                        run.cancel.cancel();
                        if let (Some(harness), Some(session)) = (run.harness.as_mut(), run.session.as_deref()) {
                            harness.cancel_session(session);
                        }
                        run.outcome = Some(Err(ImageGenError::new(
                            ImageGenErrorKind::Refused,
                            "Denied an unexpected permission request during ephemeral image generation.",
                        )));
                    }
                }
                HarnessEvent::Act {
                    thread_id,
                    harness_call_id,
                    kind,
                    title,
                    state,
                    is_new,
                    ..
                } => {
                    let allowed = matches!(run.phase, Phase::Generating)
                        && thread_id == run.name
                        && !harness_call_id.is_empty()
                        && match run.allowed_act_call_id.as_deref() {
                            None => {
                                if is_expected_native_image_act(
                                    run.native_tool,
                                    kind.as_deref(),
                                    title.as_deref(),
                                    true,
                                ) {
                                    run.allowed_act_call_id = Some(harness_call_id);
                                    true
                                } else {
                                    false
                                }
                            }
                            Some(existing) if !is_new && existing == harness_call_id => {
                                is_expected_native_image_act(run.native_tool, kind.as_deref(), title.as_deref(), false)
                            }
                            Some(_) => false,
                        };
                    if allowed && state.as_deref() == Some("done") {
                        run.generator_completed = true;
                    }
                    if allowed && state.as_deref() == Some("failed") && run.outcome.is_none() {
                        run.outcome = Some(Err(ImageGenError::provider("The Harness image tool failed.")));
                    }
                    if !allowed && run.outcome.is_none() {
                        run.cancel.cancel();
                        if let (Some(harness), Some(session)) = (run.harness.as_mut(), run.session.as_deref()) {
                            harness.cancel_session(session);
                        }
                        run.outcome = Some(Err(ImageGenError::new(
                            ImageGenErrorKind::Refused,
                            "Aborted ephemeral image generation after an unexpected tool activity.",
                        )));
                    }
                }
                HarnessEvent::SubagentUpdated { .. }
                | HarnessEvent::Launch { .. }
                | HarnessEvent::SubagentOwner { .. }
                | HarnessEvent::LaunchedPrompt { .. }
                | HarnessEvent::LauncherRefused { .. }
                | HarnessEvent::SubagentAct { .. }
                | HarnessEvent::SubagentMessage { .. } => {
                    if run.outcome.is_none() {
                        run.cancel.cancel();
                        if let (Some(harness), Some(session)) = (run.harness.as_mut(), run.session.as_deref()) {
                            harness.cancel_session(session);
                        }
                        run.outcome = Some(Err(ImageGenError::new(
                            ImageGenErrorKind::Refused,
                            "Aborted ephemeral image generation after an unexpected subagent activity.",
                        )));
                    }
                }
                HarnessEvent::PromptFinished {
                    thread_id,
                    turn,
                    outcome,
                } if matches!(run.phase, Phase::Generating) => {
                    if run.outcome.is_some() {
                        continue;
                    }
                    if run.cancel.is_cancelled() {
                        run.outcome = Some(Err(ImageGenError::cancelled()));
                    } else if thread_id != run.name || turn != 1 {
                        run.outcome = Some(Err(ImageGenError::provider("The Harness finished a different turn.")));
                    } else {
                        match outcome {
                            TurnOutcome::Done if run.generator_completed => run.ready_to_finalize = true,
                            TurnOutcome::Done => {
                                run.outcome = Some(Err(ImageGenError::provider(
                                    "The Harness did not complete its image tool.",
                                )));
                            }
                            TurnOutcome::Stopped => run.outcome = Some(Err(ImageGenError::cancelled())),
                            TurnOutcome::Failed(_) => {
                                run.outcome = Some(Err(ImageGenError::provider(
                                    "The image-generation harness failed to generate an image.",
                                )));
                            }
                        }
                    }
                }
                HarnessEvent::SessionDeleted { .. } if matches!(run.phase, Phase::Deleting) => {
                    run.session = None;
                }
                HarnessEvent::Exited => run.disconnected(),
                _ => {}
            }
        }
        let instance_id = run.instance.id.clone();
        let check = check.filter(|_| run.outcome.is_none());
        for session in sessions_to_ignore {
            self.ignore_session(&instance_id, &session, "image-generation", log);
        }
        for session in own_sessions {
            self.ignore_session(&instance_id, &session, "image-generation", log);
        }
        if let Some((peer, check)) = check
            && self.check_project_folders(peer, check).reply.is_some()
        {
            return self.finish_image_prompt_check(id, false, log).into_iter().collect();
        }
        self.settle_image_gen_run(id, Some(log)).into_iter().collect()
    }

    fn spawn_finalize_worker(&mut self, id: u64, log: Option<&mut Log>) -> Option<PeerReply> {
        if let Some(mut harness) = self.titles.image_gen.runs.get_mut(&id)?.harness.take() {
            let keep = self.active_harness_pids(None);
            if harness.wants_write() {
                let _ = harness.on_writable();
            }
            harness.prepare_stop();
            harness.kill_tree(&keep);
        }
        let tx = self.titles.image_gen.worker_tx.clone();
        let mut wake = self.titles.image_gen.wake_sender();
        let run = self.titles.image_gen.runs.get_mut(&id)?;
        let (Some(staging), Some(destination)) = (run.staging.take(), run.destination.take()) else {
            run.ready_to_finalize = false;
            run.outcome = Some(Err(ImageGenError::storage(
                "Image staging state was unavailable for verification.",
            )));
            return self.settle_image_gen_run(id, log);
        };
        run.phase = Phase::Finalizing;
        run.deadline = Instant::now() + self.titles.image_gen.timeout;
        run.ready_to_finalize = false;
        let cancel = Arc::clone(&run.cancel);
        let answer_text = std::mem::take(&mut run.answer_text);
        let brain_session = run.brain_session.clone();
        let request_id = run.request_id.clone();
        let instance_id = run.instance.id.clone();
        let model = run.target_model.clone();

        let spawned = std::thread::Builder::new()
            .name("image-gen-finalize".into())
            .spawn(move || {
                let result = (|| -> Result<ImageCompletion, ImageGenError> {
                    if cancel.is_cancelled() {
                        return Err(ImageGenError::cancelled());
                    }
                    let verified = staging.extract_generated_image(&answer_text, brain_session.as_deref(), &cancel)?;
                    let written_path = publish_verified_image(&destination, &verified, &cancel)?;
                    let preview = image_preview(&verified);
                    Ok(ImageCompletion {
                        metadata: GeneratedImageResult {
                            request_id: Some(request_id),
                            path: written_path.to_string_lossy().into_owned(),
                            mime_type: verified.format.mime_type().to_string(),
                            width: verified.width,
                            height: verified.height,
                            sha256: verified.sha256,
                            bytes: verified.bytes.len() as u64,
                            provider: instance_id,
                            model,
                        },
                        preview,
                        thumbnail: verified.thumbnail,
                    })
                })();
                drop(staging);
                let _ = tx.send(ImageWorkerEvent::Finalized { run_id: id, result });
                wake_loop(&mut wake);
            });
        if let Ok(worker) = spawned {
            self.titles.image_gen.workers.insert(id, worker);
        } else {
            if let Some(run) = self.titles.image_gen.runs.get_mut(&id) {
                run.outcome = Some(Err(ImageGenError::storage(
                    "Could not spawn image finalization worker.",
                )));
            }
            return self.settle_image_gen_run(id, log);
        }
        None
    }

    fn settle_image_gen_run(&mut self, id: u64, log: Option<&mut Log>) -> Option<PeerReply> {
        let should_finalize = {
            let run = self.titles.image_gen.runs.get_mut(&id)?;
            if matches!(run.phase, Phase::Finalizing) && run.outcome.is_none() {
                return None;
            }
            if run.outcome.is_none() && !run.ready_to_finalize {
                return None;
            }
            if run.opening && Instant::now() < run.deadline {
                return None;
            }
            if !matches!(run.phase, Phase::Deleting | Phase::Finalizing)
                && let Some(session) = run.session.clone()
                && let Some(harness) = run.harness.as_mut()
                && harness.capabilities().supports_delete_session
                && harness.delete_session(&run.name, &session)
            {
                run.phase = Phase::Deleting;
                run.deadline = Instant::now() + DELETE_TIMEOUT;
                return None;
            }
            if matches!(run.phase, Phase::Deleting) && run.session.is_some() && Instant::now() < run.deadline {
                return None;
            }
            run.ready_to_finalize && run.outcome.is_none() && !run.cancel.is_cancelled()
        };

        if should_finalize {
            return self.spawn_finalize_worker(id, log);
        }

        let mut run = self.titles.image_gen.runs.remove(&id)?;
        let keep = self.active_harness_pids(None);
        if let Some(mut harness) = run.harness.take() {
            if harness.wants_write() {
                let _ = harness.on_writable();
            }
            harness.prepare_stop();
            harness.kill_tree(&keep);
        }
        self.titles.image_gen.discard_staging(run.staging.take());
        let mut outcome = run
            .outcome
            .take()
            .unwrap_or_else(|| Err(ImageGenError::provider("Image generation ended without a result.")));
        let record = match &mut outcome {
            Ok(completion) => run.record_for_outcome("done", Some(completion)),
            Err(err) if err.kind == ImageGenErrorKind::Cancelled => run.record_for_outcome("cancelled", None),
            Err(_) => run.record_for_outcome("failed", None),
        };
        let is_mcp = run.act.is_some();
        let peer_id = run.peer_id;
        let reply_sent = run.reply_sent;
        let instance_id = run.instance.id.clone();
        let request_id = run.request_id.clone();
        if let Some(log) = log {
            match &outcome {
                Ok(completion) => {
                    let _ = log.write(
                        Event::Harness,
                        &format!(
                            "finished ephemeral {} image-generation run {} ({}x{}, {})",
                            instance_id,
                            request_id,
                            completion.metadata.width,
                            completion.metadata.height,
                            completion.metadata.mime_type
                        ),
                    );
                }
                Err(err) => {
                    let _ = log.write(
                        Event::Harness,
                        &format!(
                            "ephemeral {} image-generation run {} failed: {}",
                            instance_id, request_id, err.message
                        ),
                    );
                }
            }
        }
        if let Some(record) = record {
            self.titles.image_gen.records.push(record);
        }
        (!reply_sent).then(|| reply_for_caller(peer_id, is_mcp, outcome))
    }

    fn abort_image_gen_runs(
        &mut self,
        predicate: impl Fn(&HarnessImageRun) -> bool,
        reason: &str,
        suppress_reply: bool,
        mut log: Option<&mut Log>,
    ) -> Vec<PeerReply> {
        let (ids, mut replies) = self.titles.image_gen.cancel_matching(predicate, reason, suppress_reply);
        for id in ids {
            if let Some(reply) = self.settle_image_gen_run(id, log.as_deref_mut()) {
                replies.push(reply);
            }
        }
        replies
    }

    pub(in crate::service) fn cancel_image_gen_by_request_id(
        &mut self,
        request_id: &str,
        reason: &str,
        log: &mut Log,
    ) -> bool {
        let replies = self.abort_image_gen_runs(|run| run.request_id == request_id, reason, false, Some(log));
        let accepted = !replies.is_empty();
        self.reply_later_all(replies);
        accepted
    }

    pub(in crate::service) fn cancel_native_images(
        &mut self,
        thread: &str,
        turn: Option<u64>,
        subagent: Option<&str>,
        reason: &str,
    ) {
        let replies = self.abort_image_gen_runs(
            |run| {
                run.matches_thread(thread, turn)
                    && subagent.is_none_or(|id| run.act.as_ref().and_then(|act| act.subagent.as_deref()) == Some(id))
            },
            reason,
            false,
            None,
        );
        self.reply_later_all(replies);
    }

    pub(in crate::service) fn cancel_image_gen_for_peer(&mut self, peer_id: u64) {
        let _ = self.abort_image_gen_runs(
            |run| run.peer_id == peer_id,
            "Image generation caller disconnected.",
            true,
            None,
        );
    }

    pub(in crate::service) fn cancel_image_gen_for_thread_with_reason(
        &mut self,
        thread_id: &str,
        turn: Option<u64>,
        reason: &str,
        log: &mut Log,
    ) {
        let replies = self.abort_image_gen_runs(|run| run.matches_thread(thread_id, turn), reason, false, Some(log));
        self.reply_later_all(replies);
    }

    pub(in crate::service) fn cancel_all_image_gen(&mut self, log: &mut Log) {
        let replies = self.abort_image_gen_runs(|_| true, "Image generation was stopped.", false, Some(log));
        self.reply_later_all(replies);
    }

    pub(in crate::service) fn process_image_gen_runs(&mut self, log: &mut Log) -> Vec<PeerReply> {
        self.titles.image_gen.drain_wake();
        let mut replies = Vec::new();
        while let Some(event) = self.titles.image_gen.take_worker_event() {
            match event {
                ImageWorkerEvent::Prepared { run_id, result } => match result {
                    Ok(prepared) => {
                        if let Some(reply) = self.spawn_prepared_image_run(run_id, prepared, log) {
                            replies.push(reply);
                        }
                    }
                    Err(err) => {
                        if let Some(run) = self.titles.image_gen.runs.get_mut(&run_id)
                            && run.outcome.is_none()
                        {
                            run.outcome = Some(Err(err));
                        }
                        if let Some(reply) = self.settle_image_gen_run(run_id, Some(log)) {
                            replies.push(reply);
                        }
                    }
                },
                ImageWorkerEvent::Finalized { run_id, result } => {
                    if let Some(run) = self.titles.image_gen.runs.get_mut(&run_id)
                        && run.outcome.is_none()
                    {
                        run.outcome = Some(result);
                    }
                    if let Some(reply) = self.settle_image_gen_run(run_id, Some(log)) {
                        replies.push(reply);
                    }
                }
            }
        }

        let ids: Vec<u64> = self.titles.image_gen.runs.keys().copied().collect();
        for id in ids {
            let Some(run) = self.titles.image_gen.runs.get_mut(&id) else {
                continue;
            };
            let (gone, pending) = run.harness.as_mut().map_or((false, false), |h| {
                (h.has_exited() || h.fault().is_some(), h.has_pending_events())
            });
            if gone || pending {
                replies.extend(self.on_image_gen_readable(id, log));
            }
            let Some(run) = self.titles.image_gen.runs.get_mut(&id) else {
                continue;
            };
            let now = Instant::now();
            if gone && run.harness.is_some() {
                run.disconnected();
            } else if matches!(run.phase, Phase::Deleting) && now >= run.deadline {
                run.session = None;
            } else {
                run.expire(now);
            }
            if let Some(reply) = self.settle_image_gen_run(id, Some(log)) {
                replies.push(reply);
            }
        }
        replies
    }

    pub(in crate::service) fn stop_image_gen_runs(&mut self) {
        while let Some((_, mut run)) = self.titles.image_gen.runs.pop_first() {
            run.cancel.cancel();
            let keep = self.active_harness_pids(None);
            if let Some(harness) = run.harness.take() {
                harness.kill_tree(&keep);
            }
            drop(run.staging.take());
        }
        let images = &mut self.titles.image_gen;
        for worker in std::mem::take(&mut images.workers)
            .into_values()
            .chain(images.cleanup.drain(..))
        {
            let _ = worker.join();
        }
        while images.worker_rx.try_recv().is_ok() {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancelled_preparations_still_count_until_the_loop_collects_their_results() {
        let mut images = HarnessImageCoordinator::default();
        for run_id in 1..=MAX_IMAGE_GEN_RUNS as u64 {
            let tx = images.worker_tx.clone();
            let worker = std::thread::spawn(move || {
                tx.send(ImageWorkerEvent::Prepared {
                    run_id,
                    result: Err(ImageGenError::cancelled()),
                })
                .unwrap();
            });
            let deadline = Instant::now() + Duration::from_secs(20);
            while !worker.is_finished() {
                assert!(Instant::now() < deadline);
                std::thread::yield_now();
            }
            images.workers.insert(run_id, worker);
        }
        assert!(!images.has_capacity());
        assert!(images.take_worker_event().is_some());
        assert!(images.has_capacity());
    }
}
