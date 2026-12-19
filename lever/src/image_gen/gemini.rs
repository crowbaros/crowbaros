use super::http::{CancelHandle, HttpPostRequest, HttpTimeouts, post_bytes};
use super::validate::VerifiedReferenceImage;
use super::{DirectProviderSpec, ImageGenError, ValidatedImageRequest};
use base64::Engine as _;
use crowbar_protocol::lever::{MAX_OUTPUT_IMAGE_BYTES, SecretValue};
use serde::{Deserialize, Serialize};

const MAX_B64_IMAGE_LEN: usize = (MAX_OUTPUT_IMAGE_BYTES / 3 + 2) * 4;

#[derive(Serialize)]
struct GenerateContentBody<'a> {
    contents: [ContentTurn<'a>; 1],
    #[serde(rename = "generationConfig")]
    generation_config: GenerationConfig,
}

#[derive(Serialize)]
struct ContentTurn<'a> {
    role: &'static str,
    parts: Vec<RequestPart<'a>>,
}

#[derive(Serialize)]
#[serde(untagged)]
enum RequestPart<'a> {
    Text {
        text: &'a str,
    },
    InlineData {
        #[serde(rename = "inlineData")]
        inline_data: RequestInlineData,
    },
}

#[derive(Serialize)]
struct RequestInlineData {
    #[serde(rename = "mimeType")]
    mime_type: &'static str,
    data: String,
}

#[derive(Serialize)]
struct GenerationConfig {
    #[serde(rename = "responseModalities")]
    response_modalities: [&'static str; 1],
    #[serde(rename = "imageConfig", skip_serializing_if = "Option::is_none")]
    image_config: Option<ImageConfig>,
}

#[derive(Serialize)]
struct ImageConfig {
    #[serde(rename = "aspectRatio", skip_serializing_if = "Option::is_none")]
    aspect_ratio: Option<&'static str>,
    #[serde(rename = "imageSize", skip_serializing_if = "Option::is_none")]
    image_size: Option<&'static str>,
}

#[derive(Deserialize)]
struct GenerateContentResponse {
    #[serde(default)]
    candidates: Vec<Candidate>,
    #[serde(default, rename = "promptFeedback", alias = "prompt_feedback")]
    prompt_feedback: Option<PromptFeedback>,
}

#[derive(Deserialize)]
struct PromptFeedback {
    #[serde(default, rename = "blockReason", alias = "block_reason")]
    block_reason: Option<String>,
}

#[derive(Deserialize)]
struct Candidate {
    #[serde(default, rename = "finishReason", alias = "finish_reason")]
    finish_reason: Option<String>,
    #[serde(default)]
    content: Option<CandidateContent>,
}

#[derive(Deserialize)]
struct CandidateContent {
    #[serde(default)]
    parts: Vec<ResponsePart>,
}

#[derive(Deserialize)]
struct ResponsePart {
    #[serde(default)]
    thought: bool,
    #[serde(default, rename = "inlineData", alias = "inline_data")]
    inline_data: Option<ResponseInlineData>,
}

#[derive(Deserialize)]
struct ResponseInlineData {
    #[serde(default)]
    data: Option<String>,
}

pub(crate) fn model_id(model: &str) -> Result<&str, ImageGenError> {
    let model = model.strip_prefix("models/").unwrap_or(model);
    if matches!(model, "" | "." | "..")
        || !model
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    {
        return Err(ImageGenError::invalid(
            "Use a Gemini Model ID such as gemini-2.5-flash-image, optionally prefixed with models/.",
        ));
    }
    Ok(model)
}

fn endpoint_url(base_url: &str, model: &str) -> Result<String, ImageGenError> {
    let model = model_id(model)?;
    let base = base_url.trim_end_matches('/');
    Ok(if base.ends_with("/v1beta") || base.ends_with("/v1") {
        format!("{base}/models/{model}:generateContent")
    } else {
        format!("{base}/v1beta/models/{model}:generateContent")
    })
}

pub(crate) fn generate(
    spec: &DirectProviderSpec,
    api_key: Option<&SecretValue>,
    request: &ValidatedImageRequest,
    references: &[VerifiedReferenceImage],
    timeouts: HttpTimeouts,
    cancel: &CancelHandle,
) -> Result<Vec<u8>, ImageGenError> {
    let url = endpoint_url(&spec.base_url, &spec.model)?;

    let mut parts = Vec::with_capacity(1 + references.len());
    parts.push(RequestPart::Text { text: &request.prompt });
    for image in references {
        parts.push(RequestPart::InlineData {
            inline_data: RequestInlineData {
                mime_type: image.format.mime_type(),
                data: base64::engine::general_purpose::STANDARD.encode(&image.bytes),
            },
        });
    }

    let image_config = request
        .sizing
        .gemini_image_config()
        .map(|(aspect_ratio, image_size)| ImageConfig {
            aspect_ratio,
            image_size,
        });

    let body_struct = GenerateContentBody {
        contents: [ContentTurn { role: "user", parts }],
        generation_config: GenerationConfig {
            response_modalities: ["IMAGE"],
            image_config,
        },
    };
    let body = serde_json::to_vec(&body_struct)
        .map_err(|err| ImageGenError::provider(format!("Could not serialize Google Gemini request: {err}")))?;

    let secret_str = api_key.map(SecretValue::as_str);
    let auth_header = secret_str.map(|key| ("x-goog-api-key", key));

    let response = post_bytes(
        &HttpPostRequest {
            url: &url,
            allow_insecure_http: spec.allow_insecure_http,
            content_type: "application/json",
            auth_header,
            body: &body,
        },
        timeouts,
        cancel,
    )?;

    let parsed: GenerateContentResponse = serde_json::from_slice(&response)
        .map_err(|_| ImageGenError::provider("Google Gemini returned an invalid image response."))?;

    if parsed.prompt_feedback.and_then(|f| f.block_reason).is_some() {
        return Err(ImageGenError::provider("Google Gemini blocked the image request."));
    }
    for candidate in &parsed.candidates {
        if candidate
            .finish_reason
            .as_deref()
            .is_some_and(|reason| reason != "STOP")
        {
            continue;
        }
        if let Some(content) = candidate.content.as_ref() {
            for part in content.parts.iter().filter(|part| !part.thought) {
                if let Some(inline) = part.inline_data.as_ref()
                    && let Some(data) = inline.data.as_deref()
                {
                    let compact: String = data.chars().filter(|c| !c.is_ascii_whitespace()).collect();
                    if compact.is_empty() {
                        return Err(ImageGenError::provider(
                            "Google Gemini response contained an empty inlineData image payload.",
                        ));
                    }
                    if compact.len() > MAX_B64_IMAGE_LEN {
                        return Err(ImageGenError::provider(format!(
                            "Google Gemini response image exceeds the {MAX_OUTPUT_IMAGE_BYTES}-byte limit."
                        )));
                    }
                    return base64::engine::general_purpose::STANDARD
                        .decode(compact.as_bytes())
                        .map_err(|_| {
                            ImageGenError::provider("Google Gemini response contained invalid base64 image data.")
                        });
                }
            }
        }
    }

    Err(ImageGenError::provider(
        "Google Gemini did not return a completed image.",
    ))
}
