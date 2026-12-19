use super::Service;
use super::action_worker::CapabilityJob;
use super::wire::{RequestOutcome, error_outcome, ok_reply};
use crate::image_gen::{
    self, DirectProviderSpec, HttpTimeouts, ImageGenError, ImageGenErrorKind, ValidatedImageRequest,
};
use crowbar_protocol::lever::{CancelCapabilityRequest, ErrorCode, GenerateImageRequest};
use std::path::PathBuf;

pub(super) struct PreparedImageGeneration {
    pub(super) store_dir: PathBuf,
    pub(super) spec: DirectProviderSpec,
    pub(super) request: ValidatedImageRequest,
}

impl Service {
    pub(super) fn prepare_direct_image_generation(
        &mut self,
        request: &GenerateImageRequest,
    ) -> Result<PreparedImageGeneration, ImageGenError> {
        let validated = image_gen::validate_request(request)?;
        let store_dir = self.store_dir().ok_or_else(|| {
            ImageGenError::new(
                ImageGenErrorKind::StorageError,
                "Lever's state directory is unavailable for generated images.",
            )
        })?;
        let capabilities = self.capabilities();
        let spec =
            capabilities.resolve_direct_image_target(validated.provider.as_deref(), validated.model.as_deref())?;
        if let Some(expected) = request.expected_provider.as_deref()
            && (expected.id != spec.provider_id || !capabilities.matches_provider(expected))
        {
            return Err(ImageGenError::new(
                ImageGenErrorKind::Refused,
                "The image Provider changed. Check the new destination before trying again.",
            ));
        }
        Ok(PreparedImageGeneration {
            store_dir,
            spec,
            request: validated,
        })
    }

    pub(super) fn submit_direct_image_generation(
        &mut self,
        peer_id: u64,
        thread: Option<(String, u64)>,
        prepared: PreparedImageGeneration,
    ) -> Result<String, ImageGenError> {
        let (thread_id, turn) = match thread {
            Some((tid, turn)) => (Some(tid), Some(turn)),
            None => (None, None),
        };
        self.start_image_generation_worker(CapabilityJob {
            peer_id,
            thread_id,
            turn,
            store_dir: prepared.store_dir,
            spec: prepared.spec,
            request: prepared.request,
            timeouts: HttpTimeouts::default(),
        })
    }

    pub(super) fn handle_generate_image(&mut self, peer_id: u64, request: GenerateImageRequest) -> RequestOutcome {
        if self.capabilities().provider_keys_busy() {
            if let Err(err) = image_gen::validate_request(&request) {
                return error_outcome(err.kind.to_wire_code(), &err.message);
            }
            return match self.defer_capability_request(peer_id, request) {
                Ok(()) => RequestOutcome::default(),
                Err(err) => error_outcome(err.kind.to_wire_code(), &err.message),
            };
        }
        let prepared = match self.prepare_direct_image_generation(&request) {
            Ok(p) => p,
            Err(err) => return error_outcome(err.kind.to_wire_code(), &err.message),
        };
        match self.submit_direct_image_generation(peer_id, None, prepared) {
            Ok(_) => RequestOutcome {
                reply: None,
                subscribe: None,
                broadcasts: Vec::new(),
            },
            Err(err) => error_outcome(err.kind.to_wire_code(), &err.message),
        }
    }

    pub(super) fn handle_cancel_capability(&mut self, request: CancelCapabilityRequest) -> RequestOutcome {
        if !image_gen::validate::is_valid_request_id(&request.request_id) {
            return error_outcome(ErrorCode::InvalidRequest, "Expected a valid request_id to cancel.");
        }
        if self.cancel_capability_worker(&request.request_id) {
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
