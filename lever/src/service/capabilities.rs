use super::Service;
use super::action_worker::CapabilityJob;
use super::instances::ResolvedImageTarget;
use super::own_act::ImageAct;
use super::wire::{RequestOutcome, error_outcome, ok_reply};
use crate::image_gen::{self, DirectProviderSpec, HttpTimeouts, ImageGenError, ValidatedImageRequest};
use crate::log::Log;
use crowbar_protocol::lever::{CancelCapabilityRequest, ErrorCode, GenerateImageRequest};
use std::path::PathBuf;

pub(super) struct PreparedImageGeneration {
    pub(super) store_dir: PathBuf,
    pub(super) spec: DirectProviderSpec,
    pub(super) request: ValidatedImageRequest,
}

impl Service {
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
                self.start_harness_image_generation(peer_id, None, *instance, validated, log)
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
