use super::http::{CancelHandle, HttpPostRequest, HttpTimeouts, post_bytes};
use super::validate::{VerifiedReferenceImage, scrub_secret};
use super::{DirectProviderSpec, ImageGenError, ValidatedImageRequest};
use crate::sys;
use base64::Engine as _;
use crowbar_protocol::lever::{MAX_OUTPUT_IMAGE_BYTES, SecretValue};
use serde::{Deserialize, Serialize};

const MAX_B64_IMAGE_LEN: usize = (MAX_OUTPUT_IMAGE_BYTES / 3 + 2) * 4;

#[derive(Serialize)]
struct GenerationsBody<'a> {
    model: &'a str,
    prompt: &'a str,
    n: u8,
    #[serde(skip_serializing_if = "Option::is_none")]
    size: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    response_format: Option<&'static str>,
}

#[derive(Deserialize)]
struct ImagesResponse {
    #[serde(default)]
    data: Vec<ImageDataItem>,
}

#[derive(Deserialize)]
struct ImageDataItem {
    #[serde(default)]
    b64_json: Option<String>,
    #[serde(default)]
    url: Option<String>,
}

#[derive(Deserialize)]
struct OpenAiErrorEnvelope {
    error: Option<OpenAiErrorDetail>,
}

#[derive(Deserialize)]
struct OpenAiErrorDetail {
    message: Option<String>,
    #[serde(rename = "type")]
    error_type: Option<String>,
    code: Option<serde_json::Value>,
}

fn endpoint_url(base_url: &str, is_edit: bool) -> String {
    let base = base_url.trim_end_matches('/');
    let suffix = if is_edit { "images/edits" } else { "images/generations" };
    if base.ends_with("/v1") {
        format!("{base}/{suffix}")
    } else {
        format!("{base}/v1/{suffix}")
    }
}

fn uses_implicit_b64_json(model: &str) -> bool {
    model.starts_with("gpt-image-")
}

fn build_edits_multipart(
    boundary: &str,
    model: &str,
    prompt: &str,
    size: Option<&str>,
    references: &[VerifiedReferenceImage],
) -> Vec<u8> {
    let mut body = Vec::new();
    let push_field = |buf: &mut Vec<u8>, name: &str, value: &str| {
        buf.extend_from_slice(b"--");
        buf.extend_from_slice(boundary.as_bytes());
        buf.extend_from_slice(b"\r\nContent-Disposition: form-data; name=\"");
        buf.extend_from_slice(name.as_bytes());
        buf.extend_from_slice(b"\"\r\n\r\n");
        buf.extend_from_slice(value.as_bytes());
        buf.extend_from_slice(b"\r\n");
    };

    push_field(&mut body, "model", model);
    push_field(&mut body, "prompt", prompt);
    push_field(&mut body, "n", "1");
    if let Some(size) = size {
        push_field(&mut body, "size", size);
    }
    if !uses_implicit_b64_json(model) {
        push_field(&mut body, "response_format", "b64_json");
    }

    let field_name = if references.len() > 1 { "image[]" } else { "image" };
    for (idx, image) in references.iter().enumerate() {
        let filename = format!("reference-{}.{}", idx + 1, image.format.extension());
        body.extend_from_slice(b"--");
        body.extend_from_slice(boundary.as_bytes());
        body.extend_from_slice(b"\r\nContent-Disposition: form-data; name=\"");
        body.extend_from_slice(field_name.as_bytes());
        body.extend_from_slice(b"\"; filename=\"");
        body.extend_from_slice(filename.as_bytes());
        body.extend_from_slice(b"\"\r\nContent-Type: ");
        body.extend_from_slice(image.format.mime_type().as_bytes());
        body.extend_from_slice(b"\r\n\r\n");
        body.extend_from_slice(&image.bytes);
        body.extend_from_slice(b"\r\n");
    }

    body.extend_from_slice(b"--");
    body.extend_from_slice(boundary.as_bytes());
    body.extend_from_slice(b"--\r\n");
    body
}

fn format_error_response(status: u16, body: &[u8], secret: Option<&str>) -> String {
    if let Ok(parsed) = serde_json::from_slice::<OpenAiErrorEnvelope>(body)
        && let Some(err) = parsed.error
        && let Some(msg) = err.message.as_deref().map(str::trim).filter(|m| !m.is_empty())
    {
        let clean_msg = scrub_secret(msg, secret);
        let detail = match (err.error_type.as_deref(), err.code.as_ref()) {
            (Some(t), Some(c)) if !t.is_empty() => format!(" ({t}, code {c})"),
            (Some(t), None) if !t.is_empty() => format!(" ({t})"),
            _ => String::new(),
        };
        return format!("OpenAI Images request failed with HTTP {status}{detail}: {clean_msg}");
    }
    format!("OpenAI Images request failed with HTTP {status}.")
}

pub(crate) fn generate(
    spec: &DirectProviderSpec,
    api_key: Option<&SecretValue>,
    request: &ValidatedImageRequest,
    references: &[VerifiedReferenceImage],
    timeouts: HttpTimeouts,
    cancel: &CancelHandle,
) -> Result<Vec<u8>, ImageGenError> {
    let is_edit = !references.is_empty();
    let url = endpoint_url(&spec.base_url, is_edit);
    let size = request.sizing.openai_size();

    let (content_type, body) = if is_edit {
        let boundary = format!("----crowbar-img-{}", sys::random_hex(16));
        let payload = build_edits_multipart(&boundary, &spec.model, &request.prompt, size.as_deref(), references);
        (format!("multipart/form-data; boundary={boundary}"), payload)
    } else {
        let req_body = GenerationsBody {
            model: &spec.model,
            prompt: &request.prompt,
            n: 1,
            size,
            response_format: (!uses_implicit_b64_json(&spec.model)).then_some("b64_json"),
        };
        let payload = serde_json::to_vec(&req_body)
            .map_err(|err| ImageGenError::provider(format!("Could not serialize OpenAI Images request: {err}")))?;
        ("application/json".to_string(), payload)
    };

    let secret_str = api_key.map(SecretValue::as_str);
    let auth_value = secret_str.map(|key| format!("Bearer {key}"));
    let auth_header = auth_value.as_deref().map(|val| ("Authorization", val));

    let response = post_bytes(
        &HttpPostRequest {
            url: &url,
            allow_insecure_http: spec.allow_insecure_http,
            content_type: &content_type,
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

    let parsed: ImagesResponse = serde_json::from_slice(&response.body).map_err(|err| {
        ImageGenError::provider(format!(
            "OpenAI Images response was not valid JSON: {}",
            scrub_secret(&err.to_string(), secret_str)
        ))
    })?;

    let Some(first) = parsed.data.into_iter().next() else {
        return Err(ImageGenError::provider(
            "OpenAI Images response contained no image data.",
        ));
    };

    let Some(b64) = first.b64_json else {
        if first.url.is_some() {
            return Err(ImageGenError::provider(
                "OpenAI Images endpoint returned a remote URL instead of inline b64_json image bytes.",
            ));
        }
        return Err(ImageGenError::provider(
            "OpenAI Images response did not include b64_json image bytes.",
        ));
    };

    let compact: String = b64.chars().filter(|c| !c.is_ascii_whitespace()).collect();
    if compact.is_empty() {
        return Err(ImageGenError::provider(
            "OpenAI Images response contained an empty b64_json field.",
        ));
    }
    if compact.len() > MAX_B64_IMAGE_LEN {
        return Err(ImageGenError::provider(format!(
            "OpenAI Images response image exceeds the {MAX_OUTPUT_IMAGE_BYTES}-byte limit."
        )));
    }

    base64::engine::general_purpose::STANDARD
        .decode(compact.as_bytes())
        .map_err(|_| ImageGenError::provider("OpenAI Images response contained invalid base64 image data."))
}
