use super::{ImageGenError, ImageGenErrorKind};
use crowbar_fs::{ReadError, open_regular_beneath_nofollow};
use crowbar_protocol::lever::{
    GenerateImageRequest, MAX_IMAGE_DIMENSION, MAX_IMAGE_PIXELS, MAX_IMAGE_PROMPT_BYTES, MAX_OUTPUT_IMAGE_BYTES,
    MAX_REFERENCE_IMAGE_BYTES, MAX_REFERENCE_IMAGES, MAX_TOTAL_REFERENCE_IMAGE_BYTES, UrlScheme, check_base_url,
    is_valid_model_id,
};
use image::{ImageDecoder as _, ImageFormat, ImageReader, Limits, metadata::Orientation};
use sha2::{Digest, Sha256};
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};

const MAX_DECODE_ALLOC_BYTES: u64 = 128 * 1024 * 1024;
const MAX_REQUEST_ID_LEN: usize = 64;
const MAX_PATH_BYTES: usize = 4096;
const MIN_EXPLICIT_DIMENSION: u32 = 64;
const MAX_EXPLICIT_DIMENSION: u32 = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum VerifiedImageFormat {
    Png,
    Jpeg,
    Webp,
}

impl VerifiedImageFormat {
    pub(crate) const fn mime_type(self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
            Self::Webp => "image/webp",
        }
    }

    pub(crate) const fn extension(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpg",
            Self::Webp => "webp",
        }
    }

    fn image_format(self) -> ImageFormat {
        match self {
            Self::Png => ImageFormat::Png,
            Self::Jpeg => ImageFormat::Jpeg,
            Self::Webp => ImageFormat::WebP,
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct VerifiedReferenceImage {
    pub(crate) format: VerifiedImageFormat,
    pub(crate) bytes: Vec<u8>,
}

#[derive(Clone, Debug)]
pub(crate) struct VerifiedOutputImage {
    pub(crate) format: VerifiedImageFormat,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) sha256: String,
    pub(crate) thumbnail: Vec<u8>,
    pub(crate) bytes: Vec<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AspectRatio {
    R1x1,
    R16x9,
    R9x16,
    R4x3,
    R3x4,
    R3x2,
    R2x3,
    R21x9,
    R4x5,
    R5x4,
}

impl AspectRatio {
    pub(crate) fn parse(raw: &str) -> Result<Self, ImageGenError> {
        match raw.trim() {
            "1:1" => Ok(Self::R1x1),
            "16:9" => Ok(Self::R16x9),
            "9:16" => Ok(Self::R9x16),
            "4:3" => Ok(Self::R4x3),
            "3:4" => Ok(Self::R3x4),
            "3:2" => Ok(Self::R3x2),
            "2:3" => Ok(Self::R2x3),
            "21:9" => Ok(Self::R21x9),
            "4:5" => Ok(Self::R4x5),
            "5:4" => Ok(Self::R5x4),
            other => Err(ImageGenError::invalid(format!(
                "Unsupported aspect_ratio {other:?}. Use one of 1:1, 16:9, 9:16, 4:3, 3:4, 3:2, 2:3, 21:9, 4:5, 5:4."
            ))),
        }
    }

    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::R1x1 => "1:1",
            Self::R16x9 => "16:9",
            Self::R9x16 => "9:16",
            Self::R4x3 => "4:3",
            Self::R3x4 => "3:4",
            Self::R3x2 => "3:2",
            Self::R2x3 => "2:3",
            Self::R21x9 => "21:9",
            Self::R4x5 => "4:5",
            Self::R5x4 => "5:4",
        }
    }

    fn openai_size(self) -> &'static str {
        match self {
            Self::R1x1 => "1024x1024",
            Self::R16x9 | Self::R4x3 | Self::R3x2 | Self::R21x9 | Self::R5x4 => "1536x1024",
            Self::R9x16 | Self::R3x4 | Self::R2x3 | Self::R4x5 => "1024x1536",
        }
    }

    fn from_dimensions(width: u32, height: u32) -> Self {
        let ratio = f64::from(width) / f64::from(height);
        let candidates = [
            (Self::R1x1, 1.0_f64),
            (Self::R16x9, 16.0 / 9.0),
            (Self::R9x16, 9.0 / 16.0),
            (Self::R4x3, 4.0 / 3.0),
            (Self::R3x4, 3.0 / 4.0),
            (Self::R3x2, 3.0 / 2.0),
            (Self::R2x3, 2.0 / 3.0),
            (Self::R21x9, 21.0 / 9.0),
            (Self::R4x5, 4.0 / 5.0),
            (Self::R5x4, 5.0 / 4.0),
        ];
        candidates
            .into_iter()
            .min_by(|a, b| {
                let da = (ratio - a.1).abs();
                let db = (ratio - b.1).abs();
                da.total_cmp(&db)
            })
            .map_or(Self::R1x1, |(ar, _)| ar)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SizeSpec {
    Auto,
    Tier1K,
    Tier2K,
    Tier4K,
    Square,
    Landscape,
    Portrait,
    Dimensions { width: u32, height: u32 },
}

impl std::fmt::Display for SizeSpec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Auto => "auto",
            Self::Tier1K => "1K",
            Self::Tier2K => "2K",
            Self::Tier4K => "4K",
            Self::Square => "square",
            Self::Landscape => "landscape",
            Self::Portrait => "portrait",
            Self::Dimensions { width, height } => return write!(f, "{width}x{height}"),
        })
    }
}

impl SizeSpec {
    pub(crate) fn parse(raw: &str) -> Result<Self, ImageGenError> {
        let trimmed = raw.trim();
        match trimmed.to_ascii_lowercase().as_str() {
            "auto" => return Ok(Self::Auto),
            "1k" => return Ok(Self::Tier1K),
            "2k" => return Ok(Self::Tier2K),
            "4k" => return Ok(Self::Tier4K),
            "square" => return Ok(Self::Square),
            "landscape" => return Ok(Self::Landscape),
            "portrait" => return Ok(Self::Portrait),
            _ => {}
        }
        let Some((w_raw, h_raw)) = trimmed.split_once(['x', 'X']) else {
            return Err(ImageGenError::invalid(format!(
                "Unsupported size {trimmed:?}. Use auto, 1K, 2K, 4K, square, landscape, portrait, or WxH."
            )));
        };
        let (Ok(width), Ok(height)) = (w_raw.parse::<u32>(), h_raw.parse::<u32>()) else {
            return Err(ImageGenError::invalid(format!(
                "Invalid image size dimensions {trimmed:?}."
            )));
        };
        if !(MIN_EXPLICIT_DIMENSION..=MAX_EXPLICIT_DIMENSION).contains(&width)
            || !(MIN_EXPLICIT_DIMENSION..=MAX_EXPLICIT_DIMENSION).contains(&height)
        {
            return Err(ImageGenError::invalid(format!(
                "Image size dimensions must be between {MIN_EXPLICIT_DIMENSION} and {MAX_EXPLICIT_DIMENSION} pixels."
            )));
        }
        Ok(Self::Dimensions { width, height })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct ImageSizing {
    pub(crate) aspect_ratio: Option<AspectRatio>,
    pub(crate) size: Option<SizeSpec>,
}

impl ImageSizing {
    pub(crate) fn parse(aspect_ratio: Option<&str>, size: Option<&str>) -> Result<Self, ImageGenError> {
        let aspect_ratio = aspect_ratio.map(AspectRatio::parse).transpose()?;
        let size = size.map(SizeSpec::parse).transpose()?;
        if aspect_ratio.is_some()
            && matches!(
                size,
                Some(SizeSpec::Dimensions { .. } | SizeSpec::Square | SizeSpec::Landscape | SizeSpec::Portrait)
            )
        {
            return Err(ImageGenError::invalid(
                "Specify either aspect_ratio or explicit orientation/WxH size, not both (1K/2K/4K tiers may be combined with aspect_ratio).",
            ));
        }
        Ok(Self { aspect_ratio, size })
    }

    pub(crate) fn openai_size(self) -> Option<String> {
        if let Some(size) = self.size {
            return match size {
                SizeSpec::Auto => Some(self.aspect_ratio.map_or("auto", AspectRatio::openai_size).to_string()),
                SizeSpec::Dimensions { width, height } => Some(format!("{width}x{height}")),
                SizeSpec::Square => Some("1024x1024".to_string()),
                SizeSpec::Landscape => Some("1536x1024".to_string()),
                SizeSpec::Portrait => Some("1024x1536".to_string()),
                SizeSpec::Tier1K | SizeSpec::Tier2K | SizeSpec::Tier4K => {
                    Some(self.aspect_ratio.unwrap_or(AspectRatio::R1x1).openai_size().to_string())
                }
            };
        }
        self.aspect_ratio.map(|ar| ar.openai_size().to_string())
    }

    pub(crate) fn gemini_image_config(self) -> Option<(Option<&'static str>, Option<&'static str>)> {
        let ratio = match (self.aspect_ratio, self.size) {
            (Some(ar), _) => Some(ar.as_str()),
            (None, Some(SizeSpec::Square)) => Some("1:1"),
            (None, Some(SizeSpec::Landscape)) => Some("3:2"),
            (None, Some(SizeSpec::Portrait)) => Some("2:3"),
            (None, Some(SizeSpec::Dimensions { width, height })) => {
                Some(AspectRatio::from_dimensions(width, height).as_str())
            }
            (None, _) => None,
        };
        let tier = match self.size {
            Some(SizeSpec::Tier1K) => Some("1K"),
            Some(SizeSpec::Tier2K) => Some("2K"),
            Some(SizeSpec::Tier4K) => Some("4K"),
            Some(SizeSpec::Dimensions { width, height }) => {
                let longest = width.max(height);
                if longest >= 3840 {
                    Some("4K")
                } else if longest >= 2048 {
                    Some("2K")
                } else {
                    None
                }
            }
            _ => None,
        };
        if ratio.is_none() && tier.is_none() {
            None
        } else {
            Some((ratio, tier))
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct ValidatedImageRequest {
    pub(crate) request_id: Option<String>,
    pub(crate) prompt: String,
    pub(crate) reference_images: Vec<PathBuf>,
    pub(crate) sizing: ImageSizing,
    pub(crate) output_path: Option<PathBuf>,
    pub(crate) backend: Option<crowbar_protocol::lever::CapabilityBackend>,
    pub(crate) provider: Option<String>,
    pub(crate) model: Option<String>,
}

pub(crate) fn is_valid_request_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_REQUEST_ID_LEN
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        && !id.starts_with('.')
}

pub(crate) fn validate_model_id(model: &str) -> Result<String, ImageGenError> {
    if !is_valid_model_id(model) {
        return Err(ImageGenError::invalid(
            "Use a nonempty Model ID without control characters or surrounding whitespace.",
        ));
    }
    Ok(model.to_string())
}

fn validate_prompt(raw: &str) -> Result<String, ImageGenError> {
    if raw.len() > MAX_IMAGE_PROMPT_BYTES {
        return Err(ImageGenError::invalid(format!(
            "Prompt exceeds the {MAX_IMAGE_PROMPT_BYTES}-byte limit."
        )));
    }
    if raw.chars().any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t')) {
        return Err(ImageGenError::invalid("Prompt contains disallowed control characters."));
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ImageGenError::invalid("Prompt must not be empty."));
    }
    Ok(trimmed.to_string())
}

fn validate_local_path(raw: &str, label: &str) -> Result<PathBuf, ImageGenError> {
    if raw.is_empty() || raw.len() > MAX_PATH_BYTES || raw.chars().any(char::is_control) {
        return Err(ImageGenError::invalid(format!("Invalid {label} path.")));
    }
    let path = Path::new(raw);
    if !path.is_absolute() {
        return Err(ImageGenError::invalid(format!("{label} path must be absolute.")));
    }
    if raw.ends_with('/') || raw.split('/').any(|part| matches!(part, "." | "..")) {
        return Err(ImageGenError::invalid(format!(
            "{label} path must name a file without '.' or '..' segments."
        )));
    }
    Ok(path.to_path_buf())
}

pub(crate) fn validate_request(req: &GenerateImageRequest) -> Result<ValidatedImageRequest, ImageGenError> {
    let request_id = match req.request_id.as_deref() {
        Some(raw) => {
            if !is_valid_request_id(raw) {
                return Err(ImageGenError::invalid(
                    "Invalid request_id: use 1-64 ASCII letters, digits, '-', '_', or '.'.",
                ));
            }
            Some(raw.to_string())
        }
        None => None,
    };

    let prompt = validate_prompt(&req.prompt)?;

    if req.reference_images.len() > MAX_REFERENCE_IMAGES {
        return Err(ImageGenError::invalid(format!(
            "At most {MAX_REFERENCE_IMAGES} reference images may be supplied."
        )));
    }
    let mut reference_images = Vec::with_capacity(req.reference_images.len());
    for raw in &req.reference_images {
        reference_images.push(validate_local_path(raw, "Reference image")?);
    }

    let sizing = ImageSizing::parse(req.aspect_ratio.as_deref(), req.size.as_deref())?;

    let output_path = req
        .output_path
        .as_deref()
        .map(|raw| validate_local_path(raw, "Output"))
        .transpose()?;

    let provider = match req.provider.as_deref() {
        Some(id) => {
            if !crowbar_protocol::lever::is_valid_instance_id(id) {
                return Err(ImageGenError::invalid(format!("Invalid Provider ID {id:?}.")));
            }
            Some(id.to_string())
        }
        None => None,
    };

    if req.backend.is_some() && provider.is_none() {
        return Err(ImageGenError::invalid(
            "Specify provider when selecting an explicit backend kind.",
        ));
    }

    let model = req.model.as_deref().map(validate_model_id).transpose()?;

    Ok(ValidatedImageRequest {
        request_id,
        prompt,
        reference_images,
        sizing,
        output_path,
        backend: req.backend,
        provider,
        model,
    })
}

pub(crate) fn sniff_image_format(bytes: &[u8]) -> Option<VerifiedImageFormat> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some(VerifiedImageFormat::Png)
    } else if bytes.starts_with(b"\xFF\xD8\xFF") {
        Some(VerifiedImageFormat::Jpeg)
    } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some(VerifiedImageFormat::Webp)
    } else {
        None
    }
}

fn check_complete(bytes: &[u8], format: VerifiedImageFormat, label: &str) -> Result<(), ImageGenError> {
    let complete = match format {
        VerifiedImageFormat::Png => bytes.ends_with(b"\x00\x00\x00\x00IEND\xae\x42\x60\x82"),
        VerifiedImageFormat::Jpeg => bytes.ends_with(b"\xff\xd9"),
        VerifiedImageFormat::Webp => {
            bytes.get(4..8) == Some((bytes.len().saturating_sub(8) as u32).to_le_bytes().as_slice())
        }
    };
    if !complete {
        return Err(ImageGenError::provider(format!(
            "{label} is incomplete or has an invalid length."
        )));
    }
    Ok(())
}

/// A picture's pixels as stored, with the turn its file says to show it at
/// and the size it has once turned.
pub(crate) struct DecodedPicture {
    pub(crate) image: image::DynamicImage,
    pub(crate) orientation: Orientation,
    pub(crate) width: u32,
    pub(crate) height: u32,
}

/// Decodes a picture within Lever's limits on size and memory.
pub(crate) fn decode_picture(
    bytes: &[u8],
    format: VerifiedImageFormat,
    label: &str,
) -> Result<DecodedPicture, ImageGenError> {
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_DIMENSION);
    limits.max_image_height = Some(MAX_IMAGE_DIMENSION);
    limits.max_alloc = Some(MAX_DECODE_ALLOC_BYTES);

    let mut reader = ImageReader::with_format(Cursor::new(bytes), format.image_format());
    reader.limits(limits);

    let mut header = reader
        .into_decoder()
        .map_err(|_| ImageGenError::new(ImageGenErrorKind::ProviderError, format!("{label} header is invalid.")))?;
    let (width, height) = header.dimensions();
    if width == 0 || height == 0 {
        return Err(ImageGenError::new(
            ImageGenErrorKind::ProviderError,
            format!("{label} has zero dimensions."),
        ));
    }
    if width > MAX_IMAGE_DIMENSION || height > MAX_IMAGE_DIMENSION {
        return Err(ImageGenError::new(
            ImageGenErrorKind::ProviderError,
            format!("{label} exceeds maximum dimension of {MAX_IMAGE_DIMENSION} pixels."),
        ));
    }
    let pixels = u64::from(width).saturating_mul(u64::from(height));
    if pixels > MAX_IMAGE_PIXELS {
        return Err(ImageGenError::new(
            ImageGenErrorKind::ProviderError,
            format!("{label} exceeds maximum pixel count of {MAX_IMAGE_PIXELS}."),
        ));
    }

    let orientation = header.orientation().unwrap_or(Orientation::NoTransforms);
    drop(header);
    let mut full_reader = ImageReader::with_format(Cursor::new(bytes), format.image_format());
    let mut full_limits = Limits::default();
    full_limits.max_image_width = Some(MAX_IMAGE_DIMENSION);
    full_limits.max_image_height = Some(MAX_IMAGE_DIMENSION);
    full_limits.max_alloc = Some(MAX_DECODE_ALLOC_BYTES);
    full_reader.limits(full_limits);

    let decoded = full_reader.decode().map_err(|_| {
        ImageGenError::new(
            ImageGenErrorKind::ProviderError,
            format!("{label} could not be decoded."),
        )
    })?;
    if decoded.width() != width || decoded.height() != height {
        return Err(ImageGenError::new(
            ImageGenErrorKind::ProviderError,
            format!("{label} decoded dimensions did not match header."),
        ));
    }
    let (width, height) = match orientation {
        Orientation::Rotate90 | Orientation::Rotate270 | Orientation::Rotate90FlipH | Orientation::Rotate270FlipH => {
            (height, width)
        }
        _ => (width, height),
    };
    Ok(DecodedPicture {
        image: decoded,
        orientation,
        width,
        height,
    })
}

pub(crate) fn load_reference_images(paths: &[PathBuf]) -> Result<Vec<VerifiedReferenceImage>, ImageGenError> {
    if paths.len() > MAX_REFERENCE_IMAGES {
        return Err(ImageGenError::invalid(format!(
            "At most {MAX_REFERENCE_IMAGES} reference images may be supplied."
        )));
    }
    let mut out = Vec::with_capacity(paths.len());
    let mut total_bytes: u64 = 0;

    for path in paths {
        let rel = path.strip_prefix(Path::new("/")).map_err(|_| {
            ImageGenError::invalid(format!(
                "Reference image '{}' must be an absolute path.",
                path.display()
            ))
        })?;
        let (file, meta) = open_regular_beneath_nofollow(Path::new("/"), rel, Some(MAX_REFERENCE_IMAGE_BYTES))
            .map_err(|err| match err {
                ReadError::NotFound(_) => {
                    ImageGenError::invalid(format!("Reference image '{}' was not found.", path.display()))
                }
                ReadError::PermissionDenied(_) => ImageGenError::invalid(format!(
                    "Permission denied reading reference image '{}'.",
                    path.display()
                )),
                ReadError::NotRegularFile => ImageGenError::invalid(format!(
                    "Reference image '{}' must be a regular file with no symbolic links.",
                    path.display()
                )),
                ReadError::TooLarge { max_bytes } => ImageGenError::invalid(format!(
                    "Reference image '{}' exceeds the {max_bytes}-byte limit.",
                    path.display()
                )),
                ReadError::Io(io_err) => ImageGenError::invalid(format!(
                    "Reference image '{}' could not be opened without following symlinks: {io_err}",
                    path.display()
                )),
            })?;
        let cap = meta.len().min(MAX_REFERENCE_IMAGE_BYTES) as usize;
        let mut bytes = Vec::with_capacity(cap);
        file.take(MAX_REFERENCE_IMAGE_BYTES.saturating_add(1))
            .read_to_end(&mut bytes)
            .map_err(|err| {
                ImageGenError::invalid(format!("Could not read reference image '{}': {err}", path.display()))
            })?;
        if bytes.is_empty() {
            return Err(ImageGenError::invalid(format!(
                "Reference image '{}' is empty.",
                path.display()
            )));
        }
        if bytes.len() as u64 > MAX_REFERENCE_IMAGE_BYTES {
            return Err(ImageGenError::invalid(format!(
                "Reference image '{}' exceeds the {MAX_REFERENCE_IMAGE_BYTES}-byte limit.",
                path.display()
            )));
        }
        total_bytes = total_bytes.saturating_add(bytes.len() as u64);
        if total_bytes > MAX_TOTAL_REFERENCE_IMAGE_BYTES {
            return Err(ImageGenError::invalid(format!(
                "Combined reference images exceed the {MAX_TOTAL_REFERENCE_IMAGE_BYTES}-byte limit."
            )));
        }

        let Some(format) = sniff_image_format(&bytes) else {
            return Err(ImageGenError::invalid(format!(
                "Reference image '{}' is not a valid PNG, JPEG, or WebP image.",
                path.display()
            )));
        };
        check_complete(&bytes, format, "Reference image")
            .and_then(|()| decode_picture(&bytes, format, "Reference image"))
            .map_err(|err| {
                ImageGenError::invalid(format!(
                    "Reference image '{}' is invalid: {}",
                    path.display(),
                    err.message
                ))
            })?;
        out.push(VerifiedReferenceImage { format, bytes });
    }
    Ok(out)
}

pub(crate) fn verify_output_image(bytes: &[u8]) -> Result<VerifiedOutputImage, ImageGenError> {
    if bytes.is_empty() {
        return Err(ImageGenError::provider("Provider returned an empty image payload."));
    }
    if bytes.len() > MAX_OUTPUT_IMAGE_BYTES {
        return Err(ImageGenError::provider(format!(
            "Provider returned an image exceeding the {MAX_OUTPUT_IMAGE_BYTES}-byte limit."
        )));
    }
    let Some(format) = sniff_image_format(bytes) else {
        return Err(ImageGenError::provider(
            "Provider returned non-image bytes (expected PNG, JPEG, or WebP).",
        ));
    };
    check_complete(bytes, format, "Returned image")?;
    let picture = decode_picture(bytes, format, "Returned image")?;
    let thumbnail = crate::attachments::generated_thumbnail_png(picture.image, picture.orientation)
        .map_err(ImageGenError::storage)?;
    Ok(VerifiedOutputImage {
        format,
        width: picture.width,
        height: picture.height,
        sha256: format!("{:x}", Sha256::digest(bytes)),
        thumbnail,
        bytes: bytes.to_vec(),
    })
}

pub(crate) fn is_loopback_http(url: &str) -> bool {
    check_base_url(url).is_ok_and(|parsed| parsed.scheme == UrlScheme::Http && parsed.is_loopback())
}

pub(crate) fn validate_base_url(url: &str, allow_insecure_http: bool) -> Result<String, ImageGenError> {
    let trimmed = url.trim();
    let parsed = check_base_url(trimmed).map_err(ImageGenError::invalid)?;
    if parsed.is_insecure() && !allow_insecure_http {
        return Err(ImageGenError::invalid(
            "Provider base_url must use https:// for non-loopback hosts unless plain HTTP is explicitly allowed.",
        ));
    }
    Ok(trimmed.trim_end_matches('/').to_string())
}
