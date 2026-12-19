use super::{
    ActionError, AppearancePaths, ArtworkOffer, CHECK_TIMEOUT, Draft, DraftInfo, query, stopped, storage,
    thread_id_from_env,
};
use crowbar_ipc::frames::{FrameError, FramedStream};
use crowbar_protocol::lever::{
    CancelCapabilityRequest, ClientRequest, ErrorCode, GenerateImageRequest, GeneratedImageResult, MAX_IMAGE_DIMENSION,
    MAX_IMAGE_PIXELS, MAX_IMAGE_PROMPT_BYTES, MAX_OUTPUT_IMAGE_BYTES, Reply, read_reply,
};
use image::{ImageDecoder as _, metadata::Orientation};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::BufReader,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
    time::{Duration, Instant},
};

const GENERATION_TIMEOUT: Duration = Duration::from_secs(190);
const CANCEL_INTERVAL: Duration = Duration::from_millis(40);

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArtworkGeneration {
    offer: String,
    prompt: String,
    #[serde(
        default,
        deserialize_with = "crate::settings_store::deserialize_some",
        skip_serializing_if = "Option::is_none"
    )]
    reference: Option<PathBuf>,
    #[serde(skip)]
    finished: Arc<OnceLock<()>>,
}

impl ArtworkGeneration {
    pub fn new(offer: &ArtworkOffer, prompt: String, reference: Option<PathBuf>) -> Self {
        Self {
            offer: offer.offer.clone(),
            prompt,
            reference,
            finished: Arc::default(),
        }
    }

    pub fn cancel(&self) -> bool {
        self.finished.set(()).is_ok()
    }

    fn validate(&self) -> Result<Vec<String>, ActionError> {
        if !super::super::hex(&self.offer, 64) {
            return Err(ActionError::invalid_input("Use the offer from theme artwork."));
        }
        if self.prompt.trim().is_empty()
            || self.prompt.len() > MAX_IMAGE_PROMPT_BYTES
            || self
                .prompt
                .chars()
                .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
        {
            return Err(ActionError::invalid_input(format!(
                "Enter a wallpaper prompt of up to {MAX_IMAGE_PROMPT_BYTES} bytes."
            )));
        }
        let Some(path) = &self.reference else {
            return Ok(Vec::new());
        };
        let Some(text) = path
            .to_str()
            .filter(|s| path.is_absolute() && !s.contains(crowbar_protocol::lever::UpdateProject::unsafe_character))
        else {
            return Err(ActionError::invalid_input(
                "Choose an absolute path to a reference image.",
            ));
        };
        Ok(vec![text.to_owned()])
    }
}

pub fn generate_artwork(
    paths: &AppearancePaths,
    generation: &ArtworkGeneration,
    interrupted: &dyn Fn() -> bool,
) -> Result<DraftInfo, ActionError> {
    if thread_id_from_env().is_some() {
        return Err(ActionError::permission_denied(
            "Use generate_image in the Agent thread and return the picture for review.",
        ));
    }
    let cancelled = || interrupted() || generation.finished.get().is_some();
    if cancelled() {
        return Err(stopped());
    }
    let reference_images = generation.validate()?;
    let (status, mut stream) = query(paths, Instant::now() + CHECK_TIMEOUT).map_err(|_| unavailable())?;
    let offer = super::ArtworkResult::confirm(&status, &generation.offer)?;
    let (backend, id, model) = offer.route().ok_or_else(unavailable)?;
    let staging = tempfile::Builder::new()
        .prefix("artwork-")
        .rand_bytes(24)
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir()
        .map_err(|_| ActionError::io("Could not prepare a private folder for the picture."))?;
    let output = staging.path().join("picture");
    let request_id = staging
        .path()
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(unavailable)?;
    let request = ClientRequest::GenerateImage(GenerateImageRequest {
        request_id: Some(request_id.to_owned()),
        prompt: generation.prompt.clone(),
        reference_images,
        aspect_ratio: Some("16:9".into()),
        size: None,
        output_path: Some(output.to_str().ok_or_else(unavailable)?.to_owned()),
        backend: Some(backend),
        provider: Some(id.to_owned()),
        expected_provider: super::resolved_provider(&status).cloned().map(Box::new),
        model: Some(model.to_owned()),
    });
    if cancelled() {
        return Err(stopped());
    }
    stream
        .write_frame_before(&request, Instant::now() + CHECK_TIMEOUT)
        .map_err(|_| unavailable())?;
    let image = receive(&mut stream, request_id, &cancelled)?;
    if cancelled() {
        return Err(stopped());
    }
    let draft = verified(&output, &image, request_id, &offer)?;
    storage::stage_artwork(paths, &draft, || {
        if interrupted() || generation.finished.set(()).is_err() {
            return Err(stopped());
        }
        Ok(())
    })
}

fn unavailable() -> ActionError {
    ActionError::unavailable("Could not reach Lever. Check Lever Settings or use Generate for local wallpapers.")
}

fn receive(
    stream: &mut FramedStream,
    request_id: &str,
    cancelled: &dyn Fn() -> bool,
) -> Result<GeneratedImageResult, ActionError> {
    let until = Instant::now() + GENERATION_TIMEOUT;
    let reply = read_reply(
        stream,
        |s| loop {
            if cancelled() || Instant::now() >= until {
                let cancel = ClientRequest::CancelCapability(CancelCapabilityRequest {
                    request_id: request_id.to_owned(),
                });
                let _ = s.write_frame_before(&cancel, Instant::now() + CHECK_TIMEOUT);
                return Err(if cancelled() {
                    stopped()
                } else {
                    ActionError::unavailable("Image generation timed out. No draft created.")
                });
            }
            match s.read_frame_before(until.min(Instant::now() + CANCEL_INTERVAL)) {
                Err(FrameError::TimedOut) => continue,
                result => return result.map_err(|_| unavailable()),
            }
        },
        |_, _| Ok(()),
    )?;
    match reply {
        Reply::GeneratedImage(image) => Ok(image),
        Reply::Error {
            code: ErrorCode::Cancelled,
            ..
        } => Err(stopped()),
        Reply::Error {
            code: ErrorCode::InvalidRequest,
            ..
        } => Err(ActionError::invalid_input(
            "Lever rejected the request. Check the prompt and any reference image.",
        )),
        Reply::Error {
            code: ErrorCode::Locked,
            ..
        } => Err(ActionError::unavailable("Unlock the keyring to generate artwork.")),
        Reply::Error {
            code: ErrorCode::Refused | ErrorCode::Unsupported | ErrorCode::NoInstance,
            ..
        } => Err(ActionError::unavailable(
            "This image generator is unavailable. Check Lever Settings.",
        )),
        Reply::Error { .. } => Err(ActionError::unavailable("Image generation failed. No draft created.")),
        _ => Err(unavailable()),
    }
}

fn verified(
    output: &Path,
    image: &GeneratedImageResult,
    request_id: &str,
    offer: &ArtworkOffer,
) -> Result<Draft, ActionError> {
    let invalid = || ActionError::corrupt_state("Could not verify the generated picture. No draft created.");
    let (_, id, model) = offer.route().ok_or_else(invalid)?;
    if image.request_id.as_deref() != Some(request_id)
        || image.path != output.to_str().ok_or_else(invalid)?
        || image.provider != id
        || image.model != model
        || !(1..=MAX_IMAGE_DIMENSION).contains(&image.width)
        || !(1..=MAX_IMAGE_DIMENSION).contains(&image.height)
        || u64::from(image.width) * u64::from(image.height) > MAX_IMAGE_PIXELS
        || !(1..=MAX_OUTPUT_IMAGE_BYTES as u64).contains(&image.bytes)
    {
        return Err(invalid());
    }
    let (file, metadata) = crowbar_fs::open_regular_beneath_nofollow(
        output.parent().ok_or_else(invalid)?,
        Path::new(output.file_name().ok_or_else(invalid)?),
        Some(MAX_OUTPUT_IMAGE_BYTES as u64),
    )
    .map_err(|_| invalid())?;
    let reader = image::ImageReader::new(BufReader::new(file))
        .with_guessed_format()
        .map_err(|_| invalid())?;
    let Some(format @ (image::ImageFormat::Png | image::ImageFormat::Jpeg | image::ImageFormat::WebP)) =
        reader.format()
    else {
        return Err(invalid());
    };
    if metadata.len() != image.bytes || format.to_mime_type() != image.mime_type {
        return Err(invalid());
    }
    let mut decoder = reader.into_decoder().map_err(|_| invalid())?;
    let (width, height) = decoder.dimensions();
    let displayed = match decoder.orientation().map_err(|_| invalid())? {
        Orientation::Rotate90 | Orientation::Rotate270 | Orientation::Rotate90FlipH | Orientation::Rotate270FlipH => {
            (height, width)
        }
        _ => (width, height),
    };
    if displayed != (image.width, image.height) {
        return Err(invalid());
    }
    let draft = Draft::returned_artwork(output).map_err(|_| invalid())?;
    let [picture] = draft.pictures() else {
        return Err(invalid());
    };
    let digest = sha2::digest::Output::<sha2::Sha256>::from(picture.preview().digest);
    if image.sha256 != format!("{digest:x}") {
        return Err(invalid());
    }
    Ok(draft)
}
