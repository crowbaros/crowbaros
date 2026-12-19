use super::super::capabilities::PreparedImageGeneration;
use super::super::instances::{ImageScope, ProjectCheck, ResolvedImageTarget};
use super::super::own_act::{ImageAct, ImageRecord};
use super::super::{requests, thread_access, turns::RequestTarget};
use super::{
    Broadcast, Confirmation, HarnessKey, Log, McpCall, McpTools, PeerReply, RequestOutcome, Service, error_outcome,
    mcp, mcp_result,
};
use crate::image_gen::{ValidatedImageRequest, validate_request};
use crate::store::NewRequest;
use crowbar_protocol::lever::{
    AccessMode, ErrorCode, GENERATED_IMAGES_DIR_NAME, GenerateImageRequest, GeneratedImageSource,
    MAX_IMAGE_PROMPT_BYTES, ProjectCapabilityQuery, ProjectCapabilityScope, WriteScope,
};
use serde::Deserialize;
use serde_json::Value;
use std::path::PathBuf;
use std::sync::Arc;

const RESTRICTED: &str = "Image generation requires a live, writable turn outside plan, review and Side threads.";
const CHANGED: &str = "The session, access, project, Provider or Model changed. Request image generation again.";
const UNVERIFIED: &str =
    "Lever could not verify the image generation limits for this project. Check Projects in Lever Settings.";

pub(super) struct ImageCall {
    thread: String,
    turn: u64,
    subagent: Option<String>,
    revision: u64,
    auth: String,
    token: String,
    session: String,
    mode: String,
    store_dir: PathBuf,
    request: ValidatedImageRequest,
}

pub(super) struct PendingImage {
    call: Box<ImageCall>,
    target: ResolvedImageTarget,
}

pub(super) enum ImageCheck {
    List {
        thread: String,
        auth: String,
    },
    Generate {
        call: Box<ImageCall>,
        approved: Option<ResolvedImageTarget>,
    },
}

impl McpTools {
    pub(in crate::service) fn checking_images(&self) -> impl Iterator<Item = (u64, &str, u64)> + '_ {
        self.image_checks.iter().filter_map(|(&peer, check)| match check {
            ImageCheck::Generate { call, .. } => Some((peer, call.thread.as_str(), call.turn)),
            ImageCheck::List { .. } => None,
        })
    }
}

fn refused(message: &str) -> RequestOutcome {
    RequestOutcome {
        reply: Some(mcp_result(false, message.into(), None)),
        subscribe: None,
        broadcasts: Vec::new(),
    }
}

fn needs_approval(mode: &str) -> Option<bool> {
    match mode {
        "ask-first" | "accept-edits" | "auto" => Some(true),
        "full-access" | "unrestricted" => Some(false),
        _ => (AccessMode::parse(mode)?.writes != WriteScope::ReadOnly).then_some(true),
    }
}

fn safe_field(value: &str) -> bool {
    !value.is_empty()
        && value.trim() == value
        && !value.contains(mcp::unsafe_launch_character)
        && requests::can_record_scope(value)
}

fn parse_image(arguments: &Value) -> Option<ValidatedImageRequest> {
    let object = arguments.as_object()?;
    if object.contains_key("request_id")
        || object.contains_key("expected_provider")
        || object.values().any(Value::is_null)
    {
        return None;
    }
    let mut input = GenerateImageRequest::deserialize(arguments).ok()?;
    if input.prompt.len() > MAX_IMAGE_PROMPT_BYTES
        || input
            .reference_images
            .iter()
            .chain(&input.output_path)
            .chain(&input.provider)
            .chain(&input.model)
            .chain(&input.size)
            .chain(&input.aspect_ratio)
            .any(|s| !safe_field(s))
    {
        return None;
    }
    input.prompt = crate::fulcrum::strip_share_fences(&input.prompt);
    input
        .prompt
        .retain(|c| matches!(c, '\n' | '\t') || !mcp::unsafe_launch_character(c));
    if !requests::can_record_scope(&input.prompt) {
        return None;
    }
    validate_request(&input).ok()
}

impl PendingImage {
    fn detail(&self) -> Option<String> {
        let managed = self.call.store_dir.join(GENERATED_IMAGES_DIR_NAME);
        let output = self.call.request.output_path.as_deref().unwrap_or(&managed).to_str()?;
        let mut lines = match &self.target {
            ResolvedImageTarget::Provider(spec) => {
                if !safe_field(&spec.provider_name)
                    || !safe_field(&spec.base_url)
                    || !safe_field(&spec.model)
                    || !safe_field(output)
                {
                    return None;
                }
                vec![
                    format!("Provider    {} ({})", spec.provider_name, spec.provider_id),
                    format!("Endpoint    {} ({})", spec.base_url, spec.kind.label()),
                    format!("Model    {}", spec.model),
                ]
            }
            ResolvedImageTarget::Harness {
                instance,
                model,
                capability_label,
            } => {
                if !safe_field(&instance.name)
                    || !safe_field(capability_label)
                    || !safe_field(model)
                    || !safe_field(output)
                {
                    return None;
                }
                vec![
                    format!("Harness    {} ({})", instance.name, instance.id),
                    format!("Capability    {capability_label}"),
                    format!("Model    {model}"),
                ]
            }
        };
        lines.push(format!("Prompt\n    {}", self.call.request.prompt.replace('\n', "\n    ")));
        if let Some(ratio) = self.call.request.sizing.aspect_ratio {
            lines.push(format!("Aspect ratio    {}", ratio.as_str()));
        }
        if let Some(size) = self.call.request.sizing.size {
            lines.push(format!("Size    {size}"));
        }
        for path in &self.call.request.reference_images {
            lines.push(format!("Reference image    {}", path.display()));
        }
        lines.push(if self.call.request.output_path.is_some() {
            format!("Output path    {output}")
        } else {
            format!("Output folder    {output}/")
        });
        let detail = lines.join("\n");
        requests::can_record_scope(&detail).then_some(detail)
    }
}

impl Service {
    pub(in crate::service) fn stop_thread_images(&mut self, thread: &str, reason: &str) -> Vec<Broadcast> {
        self.cancel_image_checks(Some(thread), None, None, reason);
        self.cancel_native_images(thread, None, None, reason);
        let cancelled = self.pending_actions.cancel_thread_images(thread, reason);
        self.reply_later_all(cancelled);
        self.take_image_broadcasts()
    }

    pub(in crate::service) fn stop_subagent_images(&mut self, thread: &str, subagent: &str) -> Vec<Broadcast> {
        self.cancel_image_checks(Some(thread), None, Some(subagent), "The subagent stopped.");
        self.cancel_native_images(thread, None, Some(subagent), "The subagent stopped.");
        let cancelled = self.pending_actions.cancel_subagent_images(thread, subagent);
        self.reply_later_all(cancelled);
        self.take_image_broadcasts()
    }

    pub(in crate::service) fn stop_images_on_mode_change(
        &mut self,
        thread: &str,
        mode: &str,
        log: &mut Log,
    ) -> Vec<Broadcast> {
        let recorded = self.recorded();
        let Some(turn) = recorded.working_turn_number(thread) else {
            return Vec::new();
        };
        if recorded.working_mode(thread, turn) == Some(mode) {
            return Vec::new();
        }
        let mut broadcasts = self.withdraw_requests(
            |w| w.thread_id == thread && w.record.kind == mcp::TOOL_GENERATE_IMAGE,
            log,
        );
        broadcasts.extend(self.stop_thread_images(thread, CHANGED));
        broadcasts
    }

    pub(in crate::service) fn image_mode(&self, thread: &str, turn: u64) -> Option<String> {
        let recorded = self.recorded();
        let meta = recorded.meta(thread).ok()??;
        if recorded.read_only_thread(thread).ok()?.is_some()
            || recorded.being_deleted(thread)
            || self.session_change_pending(thread)
            || meta.working_turn != Some(turn)
            || recorded.working_mode(thread, turn)? != meta.mode
            || !thread_access::live_mode(self, thread, &meta)
        {
            return None;
        }
        if !needs_approval(&meta.mode)? {
            let confirmation = self.thread_harness(thread)?.bridge_requires_confirmation();
            if confirmation == Some(true) || (meta.mode == "unrestricted" && confirmation != Some(false)) {
                return None;
            }
        }
        Some(meta.mode)
    }

    pub(super) fn agent_generate_image(
        &mut self,
        peer: u64,
        thread: String,
        session: Option<&str>,
        is_subagent: bool,
        call: &McpCall<'_>,
        log: &mut Log,
    ) -> RequestOutcome {
        let Some(session) = session else {
            return refused(RESTRICTED);
        };
        let Some((turn, subagent)) = self.history_caller(&thread, call.auth, call.session, session, is_subagent) else {
            return refused(RESTRICTED);
        };
        let Some(mode) = self.image_mode(&thread, turn) else {
            return refused(RESTRICTED);
        };
        let Some(request) = parse_image(call.arguments) else {
            return refused(
                "Give a prompt and up to four absolute reference paths. Omit unused arguments and unsafe text.",
            );
        };
        if self.capabilities().provider_keys_busy() {
            return refused("Provider key status is updating. Try again in a moment.");
        }
        if !self.settings_file_unchanged() {
            return refused(CHANGED);
        }
        let Some(store_dir) = self.store_dir() else {
            return refused("Lever's image folder is unavailable.");
        };
        let call = Box::new(ImageCall {
            thread,
            turn,
            subagent,
            revision: self.project_revision(),
            auth: call.auth.into(),
            token: call.session.into(),
            session: session.into(),
            mode,
            store_dir,
            request,
        });
        self.check_image(peer, call, None, log)
    }

    fn check_image(
        &mut self,
        peer: u64,
        call: Box<ImageCall>,
        approved: Option<ResolvedImageTarget>,
        log: &mut Log,
    ) -> RequestOutcome {
        if call.revision != self.project_revision() {
            return refused(CHANGED);
        }
        if self.has_project_capabilities() {
            return if self.start_image_check(peer, ImageCheck::Generate { call, approved }) {
                RequestOutcome::default()
            } else {
                refused(UNVERIFIED)
            };
        }
        self.route_image(peer, call, approved, None, log)
    }

    pub(super) fn start_image_check(&mut self, peer: u64, check: ImageCheck) -> bool {
        let thread = match &check {
            ImageCheck::List { thread, .. } => thread,
            ImageCheck::Generate { call, .. } => &call.thread,
        };
        let query = ProjectCapabilityQuery::new(ProjectCapabilityScope::Thread(thread.clone()));
        let Ok(folders) = self.project_capability_folders(query) else {
            return false;
        };
        if self.mcp.image_checks.contains_key(&peer)
            || self
                .check_project_folders(peer, ProjectCheck::Image(Box::new(folders)))
                .reply
                .is_some()
        {
            return false;
        }
        self.mcp.image_checks.insert(peer, check);
        true
    }

    pub(in crate::service) fn cancel_image_checks(
        &mut self,
        thread: Option<&str>,
        turn: Option<u64>,
        subagent: Option<&str>,
        reason: &str,
    ) {
        let peers = self
            .mcp
            .image_checks
            .iter()
            .filter_map(|(&peer, check)| {
                let ImageCheck::Generate { call, .. } = check else {
                    return None;
                };
                (thread.is_none_or(|id| id == call.thread)
                    && turn.is_none_or(|n| n == call.turn)
                    && subagent.is_none_or(|id| Some(id) == call.subagent.as_deref()))
                .then_some(peer)
            })
            .collect::<Vec<_>>();
        for peer_id in peers {
            self.mcp.image_checks.remove(&peer_id);
            self.forget_project_check(peer_id);
            self.reply_later(PeerReply {
                peer_id,
                message: mcp_result(false, reason.into(), None),
                subscribe: None,
            });
        }
    }

    pub(in crate::service) fn finish_image_check(
        &mut self,
        peer: u64,
        scope: Result<ImageScope, RequestOutcome>,
        log: &mut Log,
    ) -> RequestOutcome {
        match self.mcp.image_checks.remove(&peer) {
            None => RequestOutcome::default(),
            Some(ImageCheck::List { thread, auth }) => {
                let owner = HarnessKey::Thread(thread);
                if self.mcp.authenticate(&auth).as_ref() != Some(&owner) {
                    return error_outcome(ErrorCode::Unauthorized, "MCP bridge authentication failed.");
                }
                self.mcp_tool_list(owner, scope.map(|scope| scope.limit).map_err(|_| ()))
            }
            Some(ImageCheck::Generate { call, approved }) => match scope {
                Ok(scope) => self.route_image(peer, call, approved, Some(scope), log),
                Err(_) => refused(if approved.is_some() { CHANGED } else { UNVERIFIED }),
            },
        }
    }

    fn route_image(
        &mut self,
        peer: u64,
        call: Box<ImageCall>,
        approved: Option<ResolvedImageTarget>,
        scope: Option<ImageScope>,
        log: &mut Log,
    ) -> RequestOutcome {
        if self.history_caller(
            &call.thread,
            &call.auth,
            &call.token,
            &call.session,
            call.subagent.is_some(),
        ) != Some((call.turn, call.subagent.clone()))
            || self.image_mode(&call.thread, call.turn).as_ref() != Some(&call.mode)
            || !self.review_settings_current(call.revision)
            || self.store_dir().as_ref() != Some(&call.store_dir)
        {
            return refused(CHANGED);
        }
        let limit = scope.as_ref().and_then(|scope| scope.limit.as_ref());
        let target = match self.capabilities().resolve_image_target(
            call.request.backend,
            call.request.provider.as_deref(),
            call.request.model.as_deref(),
            limit,
        ) {
            Ok(target) => target,
            Err(_) if approved.is_some() => return refused(CHANGED),
            Err(err) => return refused(err.kind.image_tool_message()),
        };
        if approved
            .as_ref()
            .is_some_and(|previous| !target.same_approved(previous))
        {
            return refused(CHANGED);
        }
        if let ResolvedImageTarget::Harness { instance, .. } = &target
            && let Some(message) = self.native_image_refusal(&call.thread, &instance.id)
        {
            return refused(&message);
        }
        let image = PendingImage { call, target };
        let Some(detail) = image.detail() else {
            return refused("Unsafe image generation detail.");
        };
        if approved.is_some() || needs_approval(&image.call.mode) == Some(false) {
            return self.run_image(peer, image, scope, log);
        }
        if detail.len() > 16 * 1024 {
            return refused("The complete image request must fit in 16 KiB for confirmation.");
        }
        if self.mcp.confirmations.contains_key(&peer) || self.pending_thread_calls().any(|other| other == peer) {
            return refused("Another request is pending on this connection.");
        }
        let answers = [("once".into(), "Allow once".into()), ("no".into(), "Decline".into())];
        let request = NewRequest {
            thread_id: &image.call.thread,
            turn_number: image.call.turn,
            act: None,
            subagent: image.call.subagent.as_deref(),
            kind: mcp::TOOL_GENERATE_IMAGE,
            title: mcp::TOOL_GENERATE_IMAGE,
            detail: Some(&detail),
            path: None,
            answers: &answers,
            questions: &[],
        };
        let Some(event) = self.record().request_waits(&request, RequestTarget::Bridge(peer), log) else {
            return refused("Could not record the image generation request.");
        };
        self.mcp
            .confirmations
            .insert(peer, Confirmation::Image(Box::new(image)));
        RequestOutcome {
            reply: None,
            subscribe: None,
            broadcasts: vec![event],
        }
    }

    pub(super) fn approve_image(
        &mut self,
        peer: u64,
        request_id: &str,
        image: PendingImage,
        log: &mut Log,
    ) -> RequestOutcome {
        let Some(detail) = image.detail() else {
            return refused(CHANGED);
        };
        if self
            .recorded()
            .waiting_request(request_id)
            .and_then(|w| w.record.detail.as_deref())
            != Some(&detail)
        {
            return refused(CHANGED);
        }
        self.check_image(peer, image.call, Some(image.target), log)
    }

    fn run_image(
        &mut self,
        peer: u64,
        image: PendingImage,
        scope: Option<ImageScope>,
        log: &mut Log,
    ) -> RequestOutcome {
        let (provider, source, model) = match &image.target {
            ResolvedImageTarget::Provider(spec) => (
                spec.provider_id.clone(),
                GeneratedImageSource::Provider(spec.provider_name.clone()),
                spec.model.clone(),
            ),
            ResolvedImageTarget::Harness { instance, model, .. } => (
                instance.id.clone(),
                GeneratedImageSource::Harness(instance.name.clone()),
                model.clone(),
            ),
        };
        let act = ImageAct {
            thread: image.call.thread,
            turn: image.call.turn,
            subagent: image.call.subagent,
            provider,
            source,
            model,
        };
        let result = match image.target {
            ResolvedImageTarget::Provider(mut spec) => {
                if let Some(scope) = scope {
                    let settings_current = spec.settings_current;
                    spec.settings_current = Arc::new(move || scope.current_on_worker() && settings_current());
                }
                self.submit_direct_image_generation(
                    peer,
                    Some(act.clone()),
                    PreparedImageGeneration {
                        store_dir: image.call.store_dir,
                        spec: *spec,
                        request: image.call.request,
                    },
                )
            }
            ResolvedImageTarget::Harness { instance, .. } => {
                self.start_harness_image_generation(peer, Some(act.clone()), *instance, image.call.request, scope, log)
            }
        };
        if result.is_err() {
            let mut outcome = refused("Could not start image generation. Check the Provider, Harness and keyring.");
            outcome.broadcasts = self.record().image_act(ImageRecord {
                act,
                status: "failed",
                output: None,
            });
            return outcome;
        }
        RequestOutcome {
            reply: None,
            subscribe: None,
            broadcasts: Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_full_access_bypasses_image_approval() {
        for mode in ["plan", "read-only", "read-only+never", "unknown", ""] {
            assert_eq!(needs_approval(mode), None);
        }
        for mode in [
            "ask-first",
            "accept-edits",
            "auto",
            "workspace-write",
            "workspace-write+never",
            "unrestricted+on-request",
        ] {
            assert_eq!(needs_approval(mode), Some(true));
        }
        for mode in ["full-access", "unrestricted"] {
            assert_eq!(needs_approval(mode), Some(false));
        }
    }

    #[test]
    fn reject_ambiguous_paths_instead_of_rewriting_them() {
        for path in [
            "",
            "relative",
            "/tmp/a\u{202e}.png",
            "/tmp/t\n",
            "/tmp/<shared-tree>hidden</shared-tree>.png",
        ] {
            assert!(parse_image(&json!({"prompt":"draw","output_path":path})).is_none());
            assert!(parse_image(&json!({"prompt":"draw","reference_images":[path]})).is_none());
        }
        for input in [
            json!({"prompt":"ok","secret":"no"}),
            json!({"prompt":"ok","request_id":"no"}),
            json!({"prompt":"ok","expected_provider":{
                "id":"other","kind":"openai-images","name":"Other","enabled":true,"key_status":"not-required",
                "base_url":"http://127.0.0.1:8080","default_model":"paint"
            }}),
            json!({"prompt":"ok","reference_images":["/a","/b","/c","/d","/e"]}),
            json!({"prompt":"\u{202e}"}),
            json!({"prompt":"ok","backend":"harness"}),
        ] {
            assert!(parse_image(&input).is_none());
        }
    }
}
