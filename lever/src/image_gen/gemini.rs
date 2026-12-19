use super::http::{CancelHandle, HttpPostRequest, HttpTimeouts, post_bytes};
use super::validate::{VerifiedReferenceImage, scrub_secret};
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
    #[serde(default)]
    content: Option<CandidateContent>,
    #[serde(default, rename = "finishReason", alias = "finish_reason")]
    finish_reason: Option<String>,
}

#[derive(Deserialize)]
struct CandidateContent {
    #[serde(default)]
    parts: Vec<ResponsePart>,
}

#[derive(Deserialize)]
struct ResponsePart {
    #[serde(default, rename = "inlineData", alias = "inline_data")]
    inline_data: Option<ResponseInlineData>,
}

#[derive(Deserialize)]
struct ResponseInlineData {
    #[serde(default)]
    data: Option<String>,
}

#[derive(Deserialize)]
struct GeminiErrorEnvelope {
    error: Option<GeminiErrorDetail>,
}

#[derive(Deserialize)]
struct GeminiErrorDetail {
    message: Option<String>,
    status: Option<String>,
}

fn endpoint_url(base_url: &str, model: &str) -> String {
    let base = base_url.trim_end_matches('/');
    if base.ends_with("/v1beta") || base.ends_with("/v1") {
        format!("{base}/models/{model}:generateContent")
    } else {
        format!("{base}/v1beta/models/{model}:generateContent")
    }
}

fn format_error_response(status: u16, body: &[u8], secret: Option<&str>) -> String {
    if let Ok(parsed) = serde_json::from_slice::<GeminiErrorEnvelope>(body)
        && let Some(err) = parsed.error
        && let Some(msg) = err.message.as_deref().map(str::trim).filter(|m| !m.is_empty())
    {
        let clean_msg = scrub_secret(msg, secret);
        let status_label = err
            .status
            .as_deref()
            .filter(|s| !s.is_empty())
            .map_or_else(String::new, |s| format!(" ({s})"));
        return format!("Google Gemini request failed with HTTP {status}{status_label}: {clean_msg}");
    }
    format!("Google Gemini request failed with HTTP {status}.")
}

pub(crate) fn generate(
    spec: &DirectProviderSpec,
    api_key: Option<&SecretValue>,
    request: &ValidatedImageRequest,
    references: &[VerifiedReferenceImage],
    timeouts: HttpTimeouts,
    cancel: &CancelHandle,
) -> Result<Vec<u8>, ImageGenError> {
    let url = endpoint_url(&spec.base_url, &spec.model);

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
            secret_to_scrub: secret_str,
            body: &body,
        },
        timeouts,
        cancel,
    )?;

    if !(200..300).contains(&response.status) {
        return Err(ImageGenError::provider(format_error_response(
            response.status,
            &response.body,
            secret_str,
        )));
    }

    let parsed: GenerateContentResponse = serde_json::from_slice(&response.body).map_err(|err| {
        ImageGenError::provider(format!(
            "Google Gemini response was not valid JSON: {}",
            scrub_secret(&err.to_string(), secret_str)
        ))
    })?;

    for candidate in &parsed.candidates {
        if let Some(content) = candidate.content.as_ref() {
            for part in &content.parts {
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

    if let Some(reason) = parsed
        .prompt_feedback
        .and_then(|f| f.block_reason)
        .filter(|r| !r.trim().is_empty())
    {
        return Err(ImageGenError::provider(format!(
            "Google Gemini blocked the image request ({reason})."
        )));
    }
    if let Some(reason) = parsed
        .candidates
        .first()
        .and_then(|c| c.finish_reason.as_deref())
        .filter(|r| !r.trim().is_empty())
    {
        return Err(ImageGenError::provider(format!(
            "Google Gemini returned no image (finishReason: {reason})."
        )));
    }
    Err(ImageGenError::provider(
        "Google Gemini response did not contain any inline image data.",
    ))
}
