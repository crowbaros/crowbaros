pub(crate) mod deferral;
mod gemini;
pub(crate) mod http;
mod openai;
pub(crate) mod staging;
pub(crate) mod storage;
pub(crate) mod validate;

#[cfg(test)]
mod tests;

pub(crate) use gemini::model_id as gemini_model_id;
pub(crate) use http::{CancelHandle, HttpTimeouts};
pub(crate) use validate::{ValidatedImageRequest, validate_request};

use crate::keyring::{Keyring, KeyringError, ProviderKey};
use base64::Engine as _;
use crowbar_protocol::lever::{ErrorCode, GeneratedImageResult, McpImageBlock, ProviderKind};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Clone)]
pub(crate) struct DirectProviderSpec {
    pub(crate) provider_id: String,
    pub(crate) provider_name: String,
    pub(crate) kind: ProviderKind,
    pub(crate) base_url: String,
    pub(crate) model: String,
    pub(crate) keyring: Arc<dyn Keyring>,
    pub(crate) provider_key: Option<ProviderKey>,
    pub(crate) settings_current: Arc<dyn Fn() -> bool + Send + Sync>,
    pub(crate) allow_insecure_http: bool,
}

impl fmt::Debug for DirectProviderSpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DirectProviderSpec")
            .field("provider_id", &self.provider_id)
            .field("provider_name", &self.provider_name)
            .field("kind", &self.kind)
            .field("base_url", &self.base_url)
            .field("model", &self.model)
            .field("has_provider_key", &self.provider_key.is_some())
            .field("allow_insecure_http", &self.allow_insecure_http)
            .finish()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ImageGenErrorKind {
    InvalidRequest,
    AlreadyExists,
    NoInstance,
    Locked,
    KeyringError,
    Refused,
    Unsupported,
    Cancelled,
    ProviderError,
    StorageError,
}

impl ImageGenErrorKind {
    pub(crate) fn image_tool_message(self) -> &'static str {
        match self {
            Self::InvalidRequest => "Check the image options, reference images and destination folder.",
            Self::AlreadyExists => "The output path already exists. Choose a new file.",
            Self::NoInstance => "Choose a configured image generator in Lever Settings.",
            Self::Locked => "Unlock the desktop keyring to use this image generator.",
            Self::KeyringError => "Check the API key in Lever Settings.",
            Self::Refused => {
                "Image generation was refused. Check whether the project, generator or key availability changed."
            }
            Self::Unsupported => "This generator does not support the requested image options.",
            Self::Cancelled => "Image generation was stopped.",
            Self::ProviderError => "The Provider did not return a usable image. Check the service and Model.",
            Self::StorageError => "Could not save the image. Check the destination folder.",
        }
    }

    pub(crate) fn to_wire_code(self) -> ErrorCode {
        match self {
            Self::InvalidRequest => ErrorCode::InvalidRequest,
            Self::AlreadyExists => ErrorCode::AlreadyExists,
            Self::NoInstance => ErrorCode::NoInstance,
            Self::Locked => ErrorCode::Locked,
            Self::KeyringError => ErrorCode::KeyringError,
            Self::Refused => ErrorCode::Refused,
            Self::Unsupported => ErrorCode::Unsupported,
            Self::Cancelled => ErrorCode::Cancelled,
            Self::ProviderError => ErrorCode::Error,
            Self::StorageError => ErrorCode::StorageError,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ImageGenError {
    pub(crate) kind: ImageGenErrorKind,
    pub(crate) message: String,
}

impl ImageGenError {
    pub(crate) fn new(kind: ImageGenErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }

    pub(crate) fn invalid(message: impl Into<String>) -> Self {
        Self::new(ImageGenErrorKind::InvalidRequest, message)
    }

    pub(crate) fn already_exists(message: impl Into<String>) -> Self {
        Self::new(ImageGenErrorKind::AlreadyExists, message)
    }

    pub(crate) fn cancelled() -> Self {
        Self::new(ImageGenErrorKind::Cancelled, "Image generation was cancelled.")
    }

    pub(crate) fn provider(message: impl Into<String>) -> Self {
        Self::new(ImageGenErrorKind::ProviderError, message)
    }

    pub(crate) fn storage(message: impl Into<String>) -> Self {
        Self::new(ImageGenErrorKind::StorageError, message)
    }
}

#[cfg_attr(test, derive(Debug))]
pub(crate) struct ImageCompletion {
    pub(crate) metadata: GeneratedImageResult,
    pub(crate) thumbnail: Vec<u8>,
    pub(crate) preview: Option<McpImageBlock>,
}

const MAX_PREVIEW_BYTES: usize = 1024 * 1024;
const MAX_PREVIEW_EDGE: u32 = 1920;

pub(crate) fn image_preview(image: &validate::VerifiedOutputImage) -> Option<McpImageBlock> {
    (image.bytes.len() <= MAX_PREVIEW_BYTES && image.width.max(image.height) <= MAX_PREVIEW_EDGE).then(|| {
        McpImageBlock {
            data: base64::engine::general_purpose::STANDARD.encode(&image.bytes),
            mime_type: image.format.mime_type().into(),
        }
    })
}

pub(crate) fn execute_direct_image_generation(
    request_id: Option<String>,
    store_dir: &Path,
    spec: &DirectProviderSpec,
    request: &ValidatedImageRequest,
    timeouts: HttpTimeouts,
    cancel: &CancelHandle,
) -> Result<ImageCompletion, ImageGenError> {
    if cancel.is_cancelled() {
        return Err(ImageGenError::cancelled());
    }

    let check_settings = || {
        if !(spec.settings_current)() {
            return Err(ImageGenError::new(
                ImageGenErrorKind::Refused,
                "Lever settings or project folders changed. Check the current Provider before trying again.",
            ));
        }
        if cancel.is_cancelled() {
            return Err(ImageGenError::cancelled());
        }
        Ok(())
    };
    check_settings()?;
    let destination = storage::OutputDestination::prepare(store_dir, request.output_path.as_deref())?;
    let references = validate::load_reference_images(&request.reference_images)?;

    if cancel.is_cancelled() {
        return Err(ImageGenError::cancelled());
    }

    let api_key = match spec.provider_key.as_ref() {
        None => None,
        Some(key) => match spec.keyring.read_provider_secret(key) {
            Ok(Some(secret)) if !secret.as_str().trim().is_empty() => Some(secret),
            Ok(_) => {
                return Err(ImageGenError::new(
                    ImageGenErrorKind::Refused,
                    format!("API key for Provider '{}' is not set in the keyring.", spec.provider_id),
                ));
            }
            Err(KeyringError::Locked(msg)) => {
                return Err(ImageGenError::new(ImageGenErrorKind::Locked, msg));
            }
            Err(KeyringError::Failed(msg)) => {
                return Err(ImageGenError::new(ImageGenErrorKind::KeyringError, msg));
            }
        },
    };

    if cancel.is_cancelled() {
        return Err(ImageGenError::cancelled());
    }

    check_settings()?;
    let raw_image_bytes = match spec.kind {
        ProviderKind::OpenaiImages => openai::generate(spec, api_key.as_ref(), request, &references, timeouts, cancel)?,
        ProviderKind::GoogleGemini => gemini::generate(spec, api_key.as_ref(), request, &references, timeouts, cancel)?,
    };

    if cancel.is_cancelled() {
        return Err(ImageGenError::cancelled());
    }

    let verified = validate::verify_output_image(&raw_image_bytes)?;
    let preview = image_preview(&verified);
    let written_path: PathBuf = storage::publish_verified_image(&destination, &verified, cancel)?;
    Ok(ImageCompletion {
        metadata: GeneratedImageResult {
            request_id,
            path: written_path.to_string_lossy().into_owned(),
            mime_type: verified.format.mime_type().to_string(),
            width: verified.width,
            height: verified.height,
            sha256: verified.sha256,
            bytes: verified.bytes.len() as u64,
            provider: spec.provider_id.clone(),
            model: spec.model.clone(),
        },
        thumbnail: verified.thumbnail,
        preview,
    })
}
