use super::Service;
use super::action_worker::CapabilityJob;
use super::instances::{ProjectCheck, ResolvedImageTarget};
use super::own_act::ImageAct;
use super::wire::{RequestOutcome, error_outcome, ok_reply};
use crate::image_gen::{self, DirectProviderSpec, HttpTimeouts, ImageGenError, ValidatedImageRequest};
use crate::log::Log;
use crowbar_protocol::lever::{
    CancelCapabilityRequest, CapabilityAvailability, CapabilityResolvedTarget, ErrorCode, GenerateImageRequest,
    ImageGenerationStatusWire, ProjectCapabilityQuery, ProjectCapabilityRule, ProjectCapabilityScope, Reply,
    ThreadImageStatus,
};
use sha2::{Digest, Sha256};
use std::path::PathBuf;

pub(super) struct PreparedImageGeneration {
    pub(super) store_dir: PathBuf,
    pub(super) spec: DirectProviderSpec,
    pub(super) request: ValidatedImageRequest,
}

fn thread_destination(image: ImageGenerationStatusWire, turn: u64, revision: u64) -> ThreadImageStatus {
    match image.state {
        CapabilityAvailability::Off => return ThreadImageStatus::Off,
        CapabilityAvailability::Ambiguous => return ThreadImageStatus::Ambiguous,
        CapabilityAvailability::Unavailable => return ThreadImageStatus::Unavailable,
        CapabilityAvailability::Ready => (),
    }
    let Some(target) = image.resolved else {
        return ThreadImageStatus::Unavailable;
    };
    let provider = match &target {
        CapabilityResolvedTarget::Provider { provider, .. } => {
            let Some(selected) = image.providers.iter().find(|p| &p.id == provider) else {
                return ThreadImageStatus::Unavailable;
            };
            Some(selected)
        }
        CapabilityResolvedTarget::Harness { .. } => None,
    };
    let Ok(identity) = serde_json::to_vec(&(turn, revision, &target, provider)) else {
        return ThreadImageStatus::Unavailable;
    };
    ThreadImageStatus::Ready {
        target,
        endpoint: provider.map(|p| p.base_url.clone()),
        revision: format!("{:x}", Sha256::digest(identity)),
    }
}

impl Service {
    pub(super) fn handle_thread_image_status(&mut self, peer: u64, thread: &str) -> RequestOutcome {
        let Some(turn) = self
            .recorded()
            .working_turn_number(thread)
            .filter(|&turn| self.image_mode(thread, turn).is_some())
        else {
            return error_outcome(
                ErrorCode::Unauthorized,
                "Check image generation in a writable Agent turn.",
            );
        };
        if self.has_project_capabilities() {
            let query = ProjectCapabilityQuery::new(ProjectCapabilityScope::Thread(thread.to_owned()));
            return match self.project_capability_folders(query) {
                Ok(folders) => self.check_project_folders(
                    peer,
                    ProjectCheck::ThreadImage {
                        folders: Box::new(folders),
                        turn,
                    },
                ),
                Err(_) => Self::thread_image_reply(ThreadImageStatus::Unavailable),
            };
        }
        self.thread_image_offer(turn, None)
    }

    pub(super) fn thread_image_offer(&mut self, turn: u64, limit: Option<&ProjectCapabilityRule>) -> RequestOutcome {
        let status = if self.capabilities().provider_keys_busy() || !self.settings_file_unchanged() {
            ThreadImageStatus::Unavailable
        } else {
            self.capabilities()
                .thread_image_snapshot(limit)
                .map_or(ThreadImageStatus::Unavailable, |image| {
                    thread_destination(image, turn, self.project_revision())
                })
        };
        Self::thread_image_reply(status)
    }

    pub(super) fn thread_image_reply(status: ThreadImageStatus) -> RequestOutcome {
        RequestOutcome {
            reply: Some(Reply::ThreadImageStatus(status).into()),
            ..RequestOutcome::default()
        }
    }

    pub(super) fn submit_direct_image_generation(
        &mut self,
        peer_id: u64,
        act: Option<ImageAct>,
        prepared: PreparedImageGeneration,
    ) -> Result<String, ImageGenError> {
        self.start_image_generation_worker(CapabilityJob {
            peer_id,
            act,
            store_dir: prepared.store_dir,
            spec: prepared.spec,
            request: prepared.request,
            timeouts: HttpTimeouts::default(),
        })
    }

    pub(super) fn handle_generate_image(
        &mut self,
        peer_id: u64,
        request: GenerateImageRequest,
        log: &mut Log,
    ) -> RequestOutcome {
        if self.capabilities().provider_keys_busy() {
            if let Err(err) = image_gen::validate_request(&request) {
                return error_outcome(err.kind.to_wire_code(), &err.message);
            }
            return match self.defer_capability_request(peer_id, request) {
                Ok(()) => RequestOutcome::default(),
                Err(err) => error_outcome(err.kind.to_wire_code(), &err.message),
            };
        }
        let validated = match image_gen::validate_request(&request) {
            Ok(v) => v,
            Err(err) => return error_outcome(err.kind.to_wire_code(), &err.message),
        };
        let target = match self.capabilities().resolve_image_target(
            validated.backend,
            validated.provider.as_deref(),
            validated.model.as_deref(),
            None,
        ) {
            Ok(target) => target,
            Err(err) => return error_outcome(err.kind.to_wire_code(), &err.message),
        };
        if let Some(expected) = request.expected_provider.as_deref()
            && (!matches!(&target, ResolvedImageTarget::Provider(spec) if expected.id == spec.provider_id)
                || !self.capabilities().matches_provider(expected))
        {
            return error_outcome(
                ErrorCode::Refused,
                "The image Provider changed. Check the new destination before trying again.",
            );
        }
        let result = match target {
            ResolvedImageTarget::Provider(spec) => {
                let Some(store_dir) = self.store_dir() else {
                    return error_outcome(
                        ErrorCode::StorageError,
                        "Lever's state directory is unavailable for generated images.",
                    );
                };
                self.submit_direct_image_generation(
                    peer_id,
                    None,
                    PreparedImageGeneration {
                        store_dir,
                        spec: *spec,
                        request: validated,
                    },
                )
            }
            ResolvedImageTarget::Harness { instance, .. } => {
                self.start_harness_image_generation(peer_id, None, *instance, validated, None, log)
            }
        };
        match result {
            Ok(_) => RequestOutcome {
                reply: None,
                subscribe: None,
                broadcasts: Vec::new(),
            },
            Err(err) => error_outcome(err.kind.to_wire_code(), &err.message),
        }
    }

    pub(super) fn handle_cancel_capability(
        &mut self,
        request: CancelCapabilityRequest,
        log: &mut Log,
    ) -> RequestOutcome {
        if !image_gen::validate::is_valid_request_id(&request.request_id) {
            return error_outcome(ErrorCode::InvalidRequest, "Expected a valid request_id to cancel.");
        }
        if self.cancel_capability_worker(&request.request_id)
            || self.cancel_image_gen_by_request_id(&request.request_id, "Image generation was cancelled.", log)
        {
            RequestOutcome {
                reply: Some(ok_reply()),
                subscribe: None,
                broadcasts: Vec::new(),
            }
        } else {
            error_outcome(
                ErrorCode::NoRequest,
                "No matching capability request is currently running.",
            )
        }
    }
}
