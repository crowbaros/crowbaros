use super::*;
use crate::keyring::{LockedKeyring, MemoryKeyring, ProviderKey};
use base64::Engine as _;
use crowbar_protocol::lever::{GenerateImageRequest, ProviderConfig, ProviderKind, SecretValue};
use image::{ImageBuffer, ImageFormat, Rgb};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs;
use std::io::{Cursor, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "crowbar-img-test-{label}-{}-{}",
        std::process::id(),
        crate::sys::random_hex(4)
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn encode_sample_image(width: u32, height: u32, format: ImageFormat) -> Vec<u8> {
    let img: ImageBuffer<Rgb<u8>, Vec<u8>> = ImageBuffer::from_fn(width, height, |x, y| {
        Rgb([(x % 256) as u8, (y % 256) as u8, ((x + y) % 256) as u8])
    });
    let mut out = Cursor::new(Vec::new());
    img.write_to(&mut out, format).unwrap();
    out.into_inner()
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

struct RecordedRequest {
    method: String,
    path: String,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

struct FixtureResponse {
    status: u16,
    content_type: String,
    body: Vec<u8>,
}

impl FixtureResponse {
    fn json(status: u16, value: &Value) -> Self {
        Self {
            status,
            content_type: "application/json".to_string(),
            body: serde_json::to_vec(value).unwrap(),
        }
    }
}

fn read_http_request(stream: &mut TcpStream) -> Option<RecordedRequest> {
    let mut raw = Vec::new();
    let mut buf = [0u8; 4096];
    let header_end = loop {
        let n = stream.read(&mut buf).ok()?;
        if n == 0 {
            return None;
        }
        raw.extend_from_slice(&buf[..n]);
        if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
    };
    let head = String::from_utf8_lossy(&raw[..header_end]).into_owned();
    let mut lines = head.split("\r\n");
    let first = lines.next()?;
    let mut parts = first.split_whitespace();
    let method = parts.next()?.to_string();
    let path = parts.next()?.to_string();
    let mut headers = HashMap::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }
    let content_len = headers
        .get("content-length")
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(0);
    let mut body = raw[header_end..].to_vec();
    while body.len() < content_len {
        let n = stream.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&buf[..n]);
    }
    body.truncate(content_len);
    Some(RecordedRequest {
        method,
        path,
        headers,
        body,
    })
}

fn write_http_response(stream: &mut TcpStream, resp: &FixtureResponse) {
    let reason = match resp.status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        _ => "Response",
    };
    let head = format!(
        "HTTP/1.1 {} {reason}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        resp.status,
        resp.content_type,
        resp.body.len()
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(&resp.body);
    let _ = stream.flush();
}

fn spawn_single_fixture(
    handler: impl FnOnce(RecordedRequest) -> FixtureResponse + Send + 'static,
) -> (String, std::thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let handle = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        if let Some(req) = read_http_request(&mut stream) {
            let resp = handler(req);
            write_http_response(&mut stream, &resp);
        }
    });
    (format!("http://127.0.0.1:{port}"), handle)
}

fn make_spec(
    provider_id: &str,
    provider_name: &str,
    kind: ProviderKind,
    base_url: String,
    model: &str,
    api_key: Option<&str>,
) -> DirectProviderSpec {
    let keyring = MemoryKeyring::unlocked();
    let provider_key = api_key.map(|secret| {
        let cfg = ProviderConfig {
            id: provider_id.to_string(),
            kind,
            name: provider_name.to_string(),
            base_url: Some(base_url.clone()),
            api_key_secret: Some("API_KEY".to_string()),
            default_model: Some(model.to_string()),
            models: Vec::new(),
            enabled: true,
            allow_insecure_http: false,
        };
        let key = ProviderKey::for_provider(&cfg).unwrap();
        keyring.set_provider_secret(&key, &SecretValue::new(secret)).unwrap();
        key
    });
    DirectProviderSpec {
        provider_id: provider_id.to_string(),
        provider_name: provider_name.to_string(),
        kind,
        base_url,
        model: model.to_string(),
        keyring,
        provider_key,
        settings_current: Arc::new(|| true),
        allow_insecure_http: false,
    }
}

fn openai_spec(base_url: String, model: &str, api_key: Option<&str>) -> DirectProviderSpec {
    make_spec(
        "openai-local",
        "OpenAI Local",
        ProviderKind::OpenaiImages,
        base_url,
        model,
        api_key,
    )
}

fn gemini_spec(base_url: String, model: &str, api_key: Option<&str>) -> DirectProviderSpec {
    make_spec(
        "gemini-local",
        "Gemini Local",
        ProviderKind::GoogleGemini,
        base_url,
        model,
        api_key,
    )
}

fn make_request(prompt: &str) -> GenerateImageRequest {
    GenerateImageRequest {
        request_id: Some("req-1".to_string()),
        prompt: prompt.to_string(),
        reference_images: Vec::new(),
        aspect_ratio: None,
        size: None,
        output_path: None,
        backend: None,
        provider: None,
        expected_provider: None,
        model: None,
    }
}

#[test]
fn openai_text_to_image_writes_private_managed_file_and_metadata() {
    let dir = temp_dir("openai-gen");
    let png = encode_sample_image(48, 32, ImageFormat::Png);
    let expected_sha = sha256_hex(&png);
    let b64 = base64::engine::general_purpose::STANDARD.encode(&png);

    let seen = Arc::new(Mutex::new(None));
    let seen_clone = Arc::clone(&seen);
    let (base_url, server) = spawn_single_fixture(move |req| {
        let json_body: Value = serde_json::from_slice(&req.body).unwrap();
        *seen_clone.lock().unwrap() = Some((req.method, req.path, req.headers, json_body));
        FixtureResponse::json(200, &json!({ "data": [{ "b64_json": b64 }] }))
    });

    let mut wire_req = make_request("A crisp geometric sunrise");
    wire_req.aspect_ratio = Some("16:9".to_string());
    let validated = validate_request(&wire_req).unwrap();
    let spec = openai_spec(base_url, "gpt-image-1", Some("sk-test-secret-123"));
    let cancel = CancelHandle::new();

    let ImageCompletion { metadata: result, .. } = execute_direct_image_generation(
        Some("req-1".to_string()),
        &dir,
        &spec,
        &validated,
        HttpTimeouts::default(),
        &cancel,
    )
    .unwrap();
    server.join().unwrap();

    let (method, path, headers, body) = seen.lock().unwrap().take().unwrap();
    assert_eq!(method, "POST");
    assert_eq!(path, "/v1/images/generations");
    assert_eq!(
        headers.get("authorization").map(String::as_str),
        Some("Bearer sk-test-secret-123")
    );
    assert_eq!(body["model"], "gpt-image-1");
    assert_eq!(body["prompt"], "A crisp geometric sunrise");
    assert_eq!(body["size"], "1536x1024");
    assert!(body.get("response_format").is_none());

    let out_path = PathBuf::from(&result.path);
    assert!(out_path.starts_with(dir.join("generated-images")));
    assert_eq!(result.mime_type, "image/png");
    assert_eq!((result.width, result.height), (48, 32));
    assert_eq!(result.sha256, expected_sha);
    assert_eq!(result.bytes, png.len() as u64);
    assert_eq!(result.provider, "openai-local");
    assert_eq!(result.model, "gpt-image-1");
    assert_eq!(fs::read(&out_path).unwrap(), png);
    assert_eq!(
        fs::metadata(dir.join("generated-images")).unwrap().permissions().mode() & 0o777,
        0o700
    );
    assert_eq!(fs::metadata(&out_path).unwrap().permissions().mode() & 0o777, 0o600);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn openai_edits_with_reference_images_uses_multipart_and_sanitized_filenames() {
    let dir = temp_dir("openai-edits");
    let ref_png_path = dir.join("secret-local-name-1.png");
    let ref_jpg_path = dir.join("secret-local-name-2.jpg");
    let ref_png = encode_sample_image(20, 20, ImageFormat::Png);
    let ref_jpg = encode_sample_image(24, 16, ImageFormat::Jpeg);
    fs::write(&ref_png_path, &ref_png).unwrap();
    fs::write(&ref_jpg_path, &ref_jpg).unwrap();

    let out_webp = encode_sample_image(32, 32, ImageFormat::WebP);
    let expected_sha = sha256_hex(&out_webp);
    let b64 = base64::engine::general_purpose::STANDARD.encode(&out_webp);

    let seen = Arc::new(Mutex::new(None));
    let seen_clone = Arc::clone(&seen);
    let (base_url, server) = spawn_single_fixture(move |req| {
        *seen_clone.lock().unwrap() = Some((req.path, req.headers, req.body));
        FixtureResponse::json(200, &json!({ "data": [{ "b64_json": b64 }] }))
    });

    let explicit_out = dir.join("edited-result.webp");
    let mut wire_req = make_request("Blend both references");
    wire_req.reference_images = vec![
        ref_png_path.to_string_lossy().into_owned(),
        ref_jpg_path.to_string_lossy().into_owned(),
    ];
    wire_req.size = Some("512x512".to_string());
    wire_req.output_path = Some(explicit_out.to_string_lossy().into_owned());
    let validated = validate_request(&wire_req).unwrap();
    let spec = openai_spec(format!("{base_url}/v1"), "custom-edit-model", None);
    let cancel = CancelHandle::new();

    let ImageCompletion { metadata: result, .. } = execute_direct_image_generation(
        Some("req-edit".to_string()),
        &dir,
        &spec,
        &validated,
        HttpTimeouts::default(),
        &cancel,
    )
    .unwrap();
    server.join().unwrap();

    let (path, headers, body) = seen.lock().unwrap().take().unwrap();
    assert_eq!(path, "/v1/images/edits");
    assert!(!headers.contains_key("authorization"));
    let content_type = headers.get("content-type").unwrap();
    assert!(content_type.starts_with("multipart/form-data; boundary="));
    let body_text = String::from_utf8_lossy(&body);
    assert!(body_text.contains("name=\"image[]\"; filename=\"reference-1.png\""));
    assert!(body_text.contains("name=\"image[]\"; filename=\"reference-2.jpg\""));
    assert!(body_text.contains("Content-Type: image/png"));
    assert!(body_text.contains("Content-Type: image/jpeg"));
    assert!(body_text.contains("name=\"response_format\"\r\n\r\nb64_json"));
    assert!(body_text.contains("name=\"size\"\r\n\r\n512x512"));
    assert!(!body_text.contains("secret-local-name"));

    assert_eq!(PathBuf::from(&result.path), explicit_out);
    assert_eq!(result.mime_type, "image/webp");
    assert_eq!((result.width, result.height), (32, 32));
    assert_eq!(result.sha256, expected_sha);
    assert_eq!(fs::read(&explicit_out).unwrap(), out_webp);
    assert_eq!(fs::metadata(&explicit_out).unwrap().permissions().mode() & 0o777, 0o600);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn custom_base_url_without_api_key_sends_no_authorization_header() {
    let dir = temp_dir("local-no-key");
    let png = encode_sample_image(16, 16, ImageFormat::Png);
    let b64 = base64::engine::general_purpose::STANDARD.encode(&png);
    let seen_auth = Arc::new(Mutex::new(None));
    let seen_auth_clone = Arc::clone(&seen_auth);
    let (base_url, server) = spawn_single_fixture(move |req| {
        *seen_auth_clone.lock().unwrap() = req.headers.get("authorization").cloned();
        FixtureResponse::json(200, &json!({ "data": [{ "b64_json": b64 }] }))
    });

    let spec = openai_spec(base_url, "flux-local", None);
    let validated = validate_request(&make_request("A cabin in snow")).unwrap();
    let ImageCompletion { metadata: result, .. } = execute_direct_image_generation(
        None,
        &dir,
        &spec,
        &validated,
        HttpTimeouts::default(),
        &CancelHandle::new(),
    )
    .unwrap();
    server.join().unwrap();

    assert!(seen_auth.lock().unwrap().is_none());
    assert!(PathBuf::from(&result.path).is_file());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn gemini_text_to_image_and_multi_image_edit_send_expected_payloads_and_header_auth() {
    let dir = temp_dir("gemini-gen");
    let out_jpg = encode_sample_image(40, 24, ImageFormat::Jpeg);
    let expected_sha = sha256_hex(&out_jpg);
    let out_b64 = base64::engine::general_purpose::STANDARD.encode(&out_jpg);

    let seen_t2i = Arc::new(Mutex::new(None));
    let seen_t2i_clone = Arc::clone(&seen_t2i);
    let out_b64_clone = out_b64.clone();
    let preview = base64::engine::general_purpose::STANDARD.encode(encode_sample_image(8, 8, ImageFormat::Png));
    let (base_url, server) = spawn_single_fixture(move |req| {
        let json_body: Value = serde_json::from_slice(&req.body).unwrap();
        *seen_t2i_clone.lock().unwrap() = Some((req.path, req.headers, json_body));
        FixtureResponse::json(
            200,
            &json!({
                "candidates": [{
                    "content": {
                        "parts": [
                            { "thought": true, "inlineData": { "mimeType": "image/png", "data": preview } },
                            { "text": "Here is your image." },
                            { "inlineData": { "mimeType": "image/jpeg", "data": out_b64_clone } }
                        ]
                    }
                }]
            }),
        )
    });

    let mut req = make_request("A misty fjord at dawn");
    req.aspect_ratio = Some("16:9".to_string());
    req.size = Some("2K".to_string());
    let validated = validate_request(&req).unwrap();
    let spec = gemini_spec(base_url, "models/gemini-2.5-flash-image", Some("AIza-test-key"));
    let ImageCompletion { metadata: result, .. } = execute_direct_image_generation(
        Some("gem-1".to_string()),
        &dir,
        &spec,
        &validated,
        HttpTimeouts::default(),
        &CancelHandle::new(),
    )
    .unwrap();
    server.join().unwrap();

    let (path, headers, body) = seen_t2i.lock().unwrap().take().unwrap();
    assert_eq!(path, "/v1beta/models/gemini-2.5-flash-image:generateContent");
    assert!(!path.contains("AIza"));
    assert_eq!(headers.get("x-goog-api-key").map(String::as_str), Some("AIza-test-key"));
    assert_eq!(body["generationConfig"]["responseModalities"], json!(["IMAGE"]));
    assert_eq!(body["generationConfig"]["imageConfig"]["aspectRatio"], "16:9");
    assert_eq!(body["generationConfig"]["imageConfig"]["imageSize"], "2K");
    assert_eq!(result.mime_type, "image/jpeg");
    assert_eq!((result.width, result.height), (40, 24));
    assert_eq!(result.sha256, expected_sha);

    let ref1 = dir.join("style.png");
    let ref2 = dir.join("subject.webp");
    fs::write(&ref1, encode_sample_image(12, 12, ImageFormat::Png)).unwrap();
    fs::write(&ref2, encode_sample_image(14, 10, ImageFormat::WebP)).unwrap();

    let seen_edit = Arc::new(Mutex::new(None));
    let seen_edit_clone = Arc::clone(&seen_edit);
    let (edit_url, edit_server) = spawn_single_fixture(move |req| {
        let json_body: Value = serde_json::from_slice(&req.body).unwrap();
        *seen_edit_clone.lock().unwrap() = Some(json_body);
        FixtureResponse::json(
            200,
            &json!({
                "candidates": [{
                    "content": {
                        "parts": [{ "inline_data": { "mime_type": "image/jpeg", "data": out_b64 } }]
                    }
                }]
            }),
        )
    });

    let mut edit_req = make_request("Apply style to subject");
    edit_req.reference_images = vec![ref1.to_string_lossy().into_owned(), ref2.to_string_lossy().into_owned()];
    let validated_edit = validate_request(&edit_req).unwrap();
    let edit_spec = gemini_spec(edit_url, "gemini-2.5-flash-image", Some("AIza-edit-key"));
    let ImageCompletion {
        metadata: edit_result, ..
    } = execute_direct_image_generation(
        Some("gem-2".to_string()),
        &dir,
        &edit_spec,
        &validated_edit,
        HttpTimeouts::default(),
        &CancelHandle::new(),
    )
    .unwrap();
    edit_server.join().unwrap();

    let edit_body = seen_edit.lock().unwrap().take().unwrap();
    let parts = edit_body["contents"][0]["parts"].as_array().unwrap();
    assert_eq!(parts.len(), 3);
    assert_eq!(parts[0]["text"], "Apply style to subject");
    assert_eq!(parts[1]["inlineData"]["mimeType"], "image/png");
    assert_eq!(parts[2]["inlineData"]["mimeType"], "image/webp");
    assert!(PathBuf::from(&edit_result.path).is_file());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn gemini_never_publishes_a_thought_or_an_unsuccessful_generation() {
    let dir = temp_dir("gemini-final");
    let data = base64::engine::general_purpose::STANDARD.encode(encode_sample_image(8, 8, ImageFormat::Png));
    for (finish, thought, blocked) in [
        ("STOP", true, false),
        ("SAFETY", false, false),
        ("MAX_TOKENS", false, false),
        ("STOP", false, true),
    ] {
        let mut body = json!({"candidates": [{
            "finishReason": finish,
            "content": {"parts": [{"thought": thought, "inlineData": {"data": data}}]}
        }]});
        if blocked {
            body["promptFeedback"] = json!({"blockReason": "SAFETY"});
        }
        let (base_url, server) = spawn_single_fixture(move |_| FixtureResponse::json(200, &body));
        let request = validate_request(&make_request("A lake")).unwrap();
        let result = execute_direct_image_generation(
            None,
            &dir,
            &gemini_spec(base_url, "gemini-2.5-flash-image", Some("test")),
            &request,
            HttpTimeouts::default(),
            &CancelHandle::new(),
        );
        server.join().unwrap();
        assert!(result.is_err(), "{finish} {thought} {blocked}");
        assert!(dir.read_dir().unwrap().next().is_none());
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn rejects_malformed_truncated_non_image_oversized_and_http_errors_without_writing_or_leaking_secrets() {
    let dir = temp_dir("bad-responses");
    let secret = "sk-top-secret-value-never-leak";
    let valid_png = encode_sample_image(16, 16, ImageFormat::Png);
    let truncated_png = valid_png[..valid_png.len() / 2].to_vec();
    let wide = encode_sample_image(crowbar_protocol::lever::MAX_IMAGE_DIMENSION + 1, 1, ImageFormat::Png);
    let cases: Vec<(&str, FixtureResponse)> = vec![
        (
            "excessive-width",
            FixtureResponse::json(
                200,
                &json!({
                    "data": [{"b64_json": base64::engine::general_purpose::STANDARD.encode(wide)}]
                }),
            ),
        ),
        (
            "partial-response",
            FixtureResponse::json(
                206,
                &json!({
                    "data": [{"b64_json": base64::engine::general_purpose::STANDARD.encode(&valid_png)}]
                }),
            ),
        ),
        (
            "malformed-json",
            FixtureResponse {
                status: 200,
                content_type: "application/json".to_string(),
                body: b"{not valid json".to_vec(),
            },
        ),
        (
            "non-image-html",
            FixtureResponse::json(
                200,
                &json!({
                    "data": [{ "b64_json": base64::engine::general_purpose::STANDARD.encode(b"<html>nope</html>") }]
                }),
            ),
        ),
        (
            "truncated-png",
            FixtureResponse::json(
                200,
                &json!({
                    "data": [{ "b64_json": base64::engine::general_purpose::STANDARD.encode(&truncated_png) }]
                }),
            ),
        ),
        (
            "invalid-base64",
            FixtureResponse::json(200, &json!({ "data": [{ "b64_json": "%%%not-base64%%%" }] })),
        ),
        (
            "url-only",
            FixtureResponse::json(200, &json!({ "data": [{ "url": "https://example.org/image.png" }] })),
        ),
        (
            "http-401-echoing-secret",
            FixtureResponse::json(
                401,
                &json!({
                    "error": {
                        "message": format!("Invalid API key provided: {secret}"),
                        "type": "invalid_request_error"
                    }
                }),
            ),
        ),
    ];

    for (label, response) in cases {
        let out_file = dir.join(format!("{label}.png"));
        let (base_url, server) = spawn_single_fixture(move |_| response);
        let mut req = make_request("test");
        req.output_path = Some(out_file.to_string_lossy().into_owned());
        let validated = validate_request(&req).unwrap();
        let spec = openai_spec(base_url, "gpt-image-1", Some(secret));
        let err = execute_direct_image_generation(
            None,
            &dir,
            &spec,
            &validated,
            HttpTimeouts::default(),
            &CancelHandle::new(),
        )
        .unwrap_err();
        server.join().unwrap();

        assert!(!out_file.exists(), "{label} must not write output file");
        assert!(
            !dir.join("generated-images").exists(),
            "{label} must not create managed dir"
        );
        assert!(
            !err.message.contains(secret),
            "{label} leaked secret in: {}",
            err.message
        );
    }

    let oversized = vec![b'A'; crowbar_protocol::lever::MAX_OUTPUT_IMAGE_BYTES + 1024];
    let err = validate::verify_output_image(&oversized).unwrap_err();
    assert!(err.message.contains("limit"), "{}", err.message);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_complete_image_is_rejected_when_the_http_body_is_short_or_declared_oversized() {
    let dir = temp_dir("body-limits");
    let valid = encode_sample_image(8, 8, ImageFormat::Png);
    let body = serde_json::to_vec(&json!({
        "data": [{"b64_json": base64::engine::general_purpose::STANDARD.encode(valid)}]
    }))
    .unwrap();
    for declared in [body.len() + 1, http::MAX_HTTP_RESPONSE_BYTES + 1] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let data = body.clone();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            read_http_request(&mut stream).unwrap();
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {declared}\r\nConnection: close\r\n\r\n"
            )
            .unwrap();
            let _ = stream.write_all(&data);
        });
        let request = validate_request(&make_request("Clouds")).unwrap();
        let result = execute_direct_image_generation(
            None,
            &dir,
            &openai_spec(url, "gpt-image-1", None),
            &request,
            HttpTimeouts::default(),
            &CancelHandle::new(),
        );
        server.join().unwrap();
        assert_eq!(result.unwrap_err().kind, ImageGenErrorKind::ProviderError);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn strict_input_reference_and_output_validation_rejects_symlinks_and_unexpected_targets() {
    let dir = temp_dir("input-validation");
    let real_png = dir.join("real.png");
    fs::write(&real_png, encode_sample_image(16, 16, ImageFormat::Png)).unwrap();

    let symlink_leaf = dir.join("link.png");
    symlink(&real_png, &symlink_leaf).unwrap();

    let real_sub = dir.join("sub");
    fs::create_dir_all(&real_sub).unwrap();
    let nested_png = real_sub.join("inside.png");
    fs::write(&nested_png, encode_sample_image(16, 16, ImageFormat::Png)).unwrap();
    let symlink_dir = dir.join("link-sub");
    symlink(&real_sub, &symlink_dir).unwrap();

    let fake_png = dir.join("fake.png");
    fs::write(&fake_png, b"not actually a png").unwrap();

    assert!(validate_request(&make_request("   ")).is_err());
    assert!(
        validate_request(&make_request(
            &"a".repeat(crowbar_protocol::lever::MAX_IMAGE_PROMPT_BYTES + 1)
        ))
        .is_err()
    );

    let mut too_many = make_request("ok");
    too_many.reference_images = vec![real_png.to_string_lossy().into_owned(); 5];
    assert!(validate_request(&too_many).is_err());

    let mut bad_ratio = make_request("ok");
    bad_ratio.aspect_ratio = Some("7:5".to_string());
    assert!(validate_request(&bad_ratio).is_err());

    let mut conflict = make_request("ok");
    conflict.aspect_ratio = Some("16:9".to_string());
    conflict.size = Some("512x512".to_string());
    assert!(validate_request(&conflict).is_err());

    assert!(validate::load_reference_images(&[symlink_leaf]).is_err());
    assert!(validate::load_reference_images(&[symlink_dir.join("inside.png")]).is_err());
    assert!(validate::load_reference_images(std::slice::from_ref(&real_sub)).is_err());
    assert!(validate::load_reference_images(&[fake_png]).is_err());

    let existing = dir.join("existing.png");
    fs::write(&existing, b"keep me").unwrap();
    let err = storage::OutputDestination::prepare(&dir, Some(&existing)).unwrap_err();
    assert_eq!(err.kind, ImageGenErrorKind::AlreadyExists);

    let invalid_parent = real_png.join("new.png");
    let err = storage::OutputDestination::prepare(&dir, Some(&invalid_parent)).unwrap_err();
    assert!(err.message.starts_with("Could not open the output folder:"));

    let out_via_symlink_dir = symlink_dir.join("new.png");
    assert!(storage::OutputDestination::prepare(&dir, Some(&out_via_symlink_dir)).is_err());

    let race_target = dir.join("raced.png");
    let prepared = storage::OutputDestination::prepare(&dir, Some(&race_target)).unwrap();
    fs::write(&race_target, b"appeared concurrently").unwrap();
    let verified = validate::verify_output_image(&encode_sample_image(8, 8, ImageFormat::Png)).unwrap();
    let pub_err = storage::publish_verified_image(&prepared, &verified, &CancelHandle::new()).unwrap_err();
    assert_eq!(pub_err.kind, ImageGenErrorKind::AlreadyExists);
    assert_eq!(fs::read(&race_target).unwrap(), b"appeared concurrently");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn cancellation_aborts_slow_http_worker_and_never_writes_late_response() {
    let dir = temp_dir("cancel-http");
    let png = encode_sample_image(24, 24, ImageFormat::Png);
    let b64 = base64::engine::general_purpose::STANDARD.encode(&png);

    let gate = Arc::new((Mutex::new((false, false)), Condvar::new()));
    let gate_server = Arc::clone(&gate);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let _ = read_http_request(&mut stream);
        let (lock, cvar) = &*gate_server;
        let mut state = lock.lock().unwrap();
        state.0 = true;
        cvar.notify_all();
        while !state.1 {
            state = cvar.wait(state).unwrap();
        }
        drop(state);
        write_http_response(
            &mut stream,
            &FixtureResponse::json(200, &json!({ "data": [{ "b64_json": b64 }] })),
        );
    });

    let out_file = dir.join("must-not-exist.png");
    let mut req = make_request("Slow landscape");
    req.output_path = Some(out_file.to_string_lossy().into_owned());
    let validated = validate_request(&req).unwrap();
    let spec = openai_spec(format!("http://127.0.0.1:{port}"), "gpt-image-1", None);
    let cancel = Arc::new(CancelHandle::new());
    let worker_cancel = Arc::clone(&cancel);
    let dir_worker = dir.clone();

    let worker = std::thread::spawn(move || {
        execute_direct_image_generation(
            Some("cancel-1".to_string()),
            &dir_worker,
            &spec,
            &validated,
            HttpTimeouts::default(),
            &worker_cancel,
        )
    });

    let (lock, cvar) = &*gate;
    let mut state = lock.lock().unwrap();
    while !state.0 {
        state = cvar.wait(state).unwrap();
    }
    drop(state);

    let started_cancel = Instant::now();
    cancel.cancel();

    let worker_res = worker.join().unwrap();
    assert!(started_cancel.elapsed() < Duration::from_secs(2));
    assert_eq!(worker_res.unwrap_err().kind, ImageGenErrorKind::Cancelled);

    let mut state = lock.lock().unwrap();
    state.1 = true;
    cvar.notify_all();
    drop(state);
    server.join().unwrap();

    assert!(!out_file.exists());
    assert!(!dir.join("generated-images").exists());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn stalled_provider_respects_bounded_timeout_without_writing_file() {
    let dir = temp_dir("timeout-http");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (done_tx, done_rx) = std::sync::mpsc::channel();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let _ = read_http_request(&mut stream);
        let _ = done_rx.recv_timeout(Duration::from_secs(5));
    });

    let out_file = dir.join("timed-out.png");
    let mut req = make_request("Timeout test");
    req.output_path = Some(out_file.to_string_lossy().into_owned());
    let validated = validate_request(&req).unwrap();
    let spec = openai_spec(format!("http://127.0.0.1:{port}"), "gpt-image-1", None);
    let short_timeouts = HttpTimeouts {
        connect: Duration::from_millis(200),
        recv_response: Duration::from_millis(150),
        recv_body: Duration::from_millis(150),
        total: Duration::from_millis(250),
    };

    let err = execute_direct_image_generation(None, &dir, &spec, &validated, short_timeouts, &CancelHandle::new())
        .unwrap_err();
    let _ = done_tx.send(());
    server.join().unwrap();

    assert_eq!(err.kind, ImageGenErrorKind::ProviderError);
    assert!(!out_file.exists());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn worker_reads_destination_bound_secret_lazily_and_fails_closed_when_locked_or_mismatched() {
    let dir = temp_dir("destination-bound-key");
    let secret = "sk-destination-bound-secret-98765";
    let keyring = MemoryKeyring::unlocked();

    let saved_cfg = ProviderConfig {
        id: "openai-local".to_string(),
        kind: ProviderKind::OpenaiImages,
        name: "OpenAI Local".to_string(),
        base_url: Some("http://127.0.0.1:41001".to_string()),
        api_key_secret: Some("API_KEY".to_string()),
        default_model: Some("gpt-image-1".to_string()),
        models: Vec::new(),
        enabled: true,
        allow_insecure_http: false,
    };
    let saved_key = ProviderKey::for_provider(&saved_cfg).unwrap();
    keyring
        .set_provider_secret(&saved_key, &SecretValue::new(secret))
        .unwrap();

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port();
    let actual_url = format!("http://127.0.0.1:{port}");

    let mismatched_cfg = ProviderConfig {
        base_url: Some(actual_url.clone()),
        ..saved_cfg.clone()
    };
    let mismatched_spec = DirectProviderSpec {
        provider_id: mismatched_cfg.id.clone(),
        provider_name: mismatched_cfg.name.clone(),
        kind: mismatched_cfg.kind,
        base_url: actual_url.clone(),
        model: "gpt-image-1".to_string(),
        keyring: Arc::clone(&keyring) as Arc<dyn Keyring>,
        provider_key: ProviderKey::for_provider(&mismatched_cfg),
        settings_current: Arc::new(|| true),
        allow_insecure_http: false,
    };
    assert!(!format!("{mismatched_spec:?}").contains(secret));

    let validated = validate_request(&make_request("A lighthouse")).unwrap();
    let err = execute_direct_image_generation(
        None,
        &dir,
        &mismatched_spec,
        &validated,
        HttpTimeouts::default(),
        &CancelHandle::new(),
    )
    .unwrap_err();
    assert_eq!(err.kind, ImageGenErrorKind::Refused);
    assert!(
        listener.accept().is_err(),
        "no HTTP request when destination key mismatches"
    );

    let locked_spec = DirectProviderSpec {
        keyring: Arc::new(LockedKeyring),
        provider_key: Some(saved_key),
        ..mismatched_spec
    };
    let locked_err = execute_direct_image_generation(
        None,
        &dir,
        &locked_spec,
        &validated,
        HttpTimeouts::default(),
        &CancelHandle::new(),
    )
    .unwrap_err();
    assert_eq!(locked_err.kind, ImageGenErrorKind::Locked);
    assert!(listener.accept().is_err(), "no HTTP request when keyring is locked");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn provider_responses_cannot_forward_keys_or_briefs_through_error_fields() {
    let dir = temp_dir("provider-error");
    let secret = "synthetic-echo-check";
    let brief = "private test prompt";
    let request = validate_request(&make_request(brief)).unwrap();
    for (kind, status, payload) in [
        (
            ProviderKind::OpenaiImages,
            401,
            json!({"error": {"message": brief, "type": secret, "code": secret}}),
        ),
        (
            ProviderKind::GoogleGemini,
            429,
            json!({"error": {"message": brief, "status": secret}}),
        ),
        (ProviderKind::OpenaiImages, 200, json!({"data": brief})),
        (
            ProviderKind::GoogleGemini,
            200,
            json!({"promptFeedback": {"blockReason": secret}}),
        ),
        (
            ProviderKind::GoogleGemini,
            200,
            json!({"candidates": [{"finishReason": brief}]}),
        ),
    ] {
        let (base_url, server) = spawn_single_fixture(move |_| FixtureResponse::json(status, &payload));
        let spec = make_spec("local", "Local", kind, base_url, "model", Some(secret));
        let error = execute_direct_image_generation(
            None,
            &dir,
            &spec,
            &request,
            HttpTimeouts::default(),
            &CancelHandle::new(),
        )
        .unwrap_err();
        server.join().unwrap();
        assert_eq!(error.kind, ImageGenErrorKind::ProviderError);
        assert!(
            !error.message.contains(secret) && !error.message.contains(brief),
            "{kind:?} {status}"
        );
        if status != 200 {
            assert!(error.message.contains(&format!("HTTP {status}")));
        }
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn references_and_output_require_complete_png_jpeg_and_webp_containers() {
    let dir = temp_dir("container");
    let path = dir.join("reference");
    for format in [ImageFormat::Png, ImageFormat::Jpeg, ImageFormat::WebP] {
        let image = encode_sample_image(17, 29, format);
        assert!(validate::verify_output_image(&image).is_ok());
        for missing in 1..=12 {
            let truncated = &image[..image.len() - missing];
            assert!(
                validate::verify_output_image(truncated).is_err(),
                "{format:?} -{missing}"
            );
            fs::write(&path, truncated).unwrap();
            assert!(validate::load_reference_images(std::slice::from_ref(&path)).is_err());
        }
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn empty_or_unsafe_explicit_inputs_never_select_defaults() {
    for value in ["", " ", "\t", "\n"] {
        let request = make_request("test");
        for specified in [
            GenerateImageRequest {
                provider: Some(value.into()),
                ..request.clone()
            },
            GenerateImageRequest {
                model: Some(value.into()),
                ..request.clone()
            },
            GenerateImageRequest {
                output_path: Some(value.into()),
                ..request.clone()
            },
            GenerateImageRequest {
                size: Some(value.into()),
                ..request.clone()
            },
            GenerateImageRequest {
                aspect_ratio: Some(value.into()),
                ..request.clone()
            },
        ] {
            assert!(validate_request(&specified).is_err());
        }
    }
    let mut req = make_request("test");
    for value in ["/tmp/a/./out", "/tmp/a/../out", "/tmp/out/", "/tmp/out/.", "/tmp/out\n"] {
        req.output_path = Some(value.into());
        assert!(validate_request(&req).is_err(), "{value:?}");
    }
    req.output_path = Some("/tmp/space ".into());
    assert_eq!(
        validate_request(&req).unwrap().output_path.unwrap(),
        Path::new("/tmp/space ")
    );
}

#[test]
fn provider_model_names_and_automatic_size_preserve_the_requested_choice() {
    for model in ["org/model", "models/gemini-2.5-flash-image", "a b", "ü"] {
        let mut req = make_request("test");
        req.model = Some(model.into());
        assert_eq!(validate_request(&req).unwrap().model.as_deref(), Some(model));
    }
    for ratio in ["1:1", "3:4", "16:9"] {
        let size = |size| validate::ImageSizing::parse(Some(ratio), size).unwrap().openai_size();
        assert_eq!(size(Some("auto")), size(None));
    }
}

#[test]
fn moving_a_prepared_image_folder_never_redirects_publication_into_a_replacement() {
    let dir = temp_dir("moved");
    let original = dir.join("album");
    let moved = dir.join("old-album");
    fs::create_dir(&original).unwrap();
    let output = original.join("art.png");
    let prepared = storage::OutputDestination::prepare(&dir, Some(&output)).unwrap();
    fs::rename(&original, &moved).unwrap();
    fs::create_dir(&original).unwrap();
    let verified = validate::verify_output_image(&encode_sample_image(8, 8, ImageFormat::Png)).unwrap();
    assert!(storage::publish_verified_image(&prepared, &verified, &CancelHandle::new()).is_err());
    for path in [&original, &moved] {
        assert_eq!(fs::read_dir(path).unwrap().count(), 0);
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn explicit_nested_folders_are_private_and_created_only_for_ready_images() {
    let dir = temp_dir("nested");
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
    let target = dir.join("new/album/drawing.png");
    let prepared = storage::OutputDestination::prepare(&dir, Some(&target)).unwrap();
    let verified = validate::verify_output_image(&encode_sample_image(8, 8, ImageFormat::Png)).unwrap();
    let cancelled = CancelHandle::new();
    cancelled.cancel();
    assert_eq!(
        storage::publish_verified_image(&prepared, &verified, &cancelled)
            .unwrap_err()
            .kind,
        ImageGenErrorKind::Cancelled
    );
    assert!(!dir.join("new").exists());
    assert_eq!(
        storage::publish_verified_image(&prepared, &verified, &CancelHandle::new()).unwrap(),
        target
    );
    assert_eq!(fs::read(&target).unwrap(), verified.bytes);
    for (path, mode) in [
        (dir.clone(), 0o755),
        (dir.join("new"), 0o700),
        (dir.join("new/album"), 0o700),
        (target, 0o600),
    ] {
        assert_eq!(fs::metadata(path).unwrap().permissions().mode() & 0o777, mode);
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn preview_is_optional_above_the_byte_or_dimension_budget() {
    let mut image = validate::VerifiedOutputImage {
        format: validate::VerifiedImageFormat::Png,
        width: 1,
        height: 1,
        sha256: String::new(),
        bytes: vec![0; MAX_PREVIEW_BYTES],
        thumbnail: Vec::new(),
    };
    for (width, height, preview) in [(1920, 1920, true), (1921, 1, false), (1, 1921, false)] {
        image.width = width;
        image.height = height;
        assert_eq!(image_preview(&image).is_some(), preview);
    }
    image.width = 1;
    image.height = 1;
    image.bytes.push(0);
    assert!(image_preview(&image).is_none());
}

#[test]
fn generated_image_thumbnails_are_png_from_each_verified_format() {
    use crowbar_protocol::lever::{MAX_THUMBNAIL_PNG_BYTES, THUMBNAIL_MAX_EDGE};
    for format in [ImageFormat::Png, ImageFormat::Jpeg, ImageFormat::WebP] {
        for (width, height, expected) in [
            (720, 360, (THUMBNAIL_MAX_EDGE, THUMBNAIL_MAX_EDGE / 2)),
            (18, 50, (18, 50)),
            (1, 512, (1, THUMBNAIL_MAX_EDGE)),
        ] {
            let bytes = encode_sample_image(width, height, format);
            let image = validate::verify_output_image(&bytes).unwrap();
            assert_eq!((image.width, image.height), (width, height));
            assert!(image.thumbnail.len() <= MAX_THUMBNAIL_PNG_BYTES);
            let preview = image::load_from_memory_with_format(&image.thumbnail, ImageFormat::Png).unwrap();
            assert_eq!((preview.width(), preview.height()), expected);
            if expected == (width, height) {
                let original = image::load_from_memory_with_format(&bytes, format).unwrap();
                assert_eq!(preview.into_rgba8(), original.into_rgba8());
            }
        }
    }
}

#[test]
fn generated_image_thumbnails_and_dimensions_match_viewer_for_every_exif_orientation() {
    use image::ImageEncoder as _;
    let source = encode_sample_image(32, 48, ImageFormat::Png);
    let rgb = image::load_from_memory(&source).unwrap().into_rgb8();
    for tag in 1..=8 {
        let mut bytes = Vec::new();
        let mut encoder = image::codecs::jpeg::JpegEncoder::new(&mut bytes);
        let mut exif = b"II\x2a\x00\x08\x00\x00\x00\x01\x00\x12\x01\x03\x00\x01\x00\x00\x00".to_vec();
        exif.extend_from_slice(&[tag, 0, 0, 0, 0, 0, 0, 0]);
        encoder.set_exif_metadata(exif).unwrap();
        encoder.encode_image(&rgb).unwrap();
        let image = validate::verify_output_image(&bytes).unwrap();
        let mut expected = image::load_from_memory(&bytes).unwrap();
        expected.apply_orientation(image::metadata::Orientation::from_exif(tag).unwrap());
        assert_eq!(
            (image.width, image.height),
            (expected.width(), expected.height()),
            "tag {tag}"
        );
        let preview = image::load_from_memory(&image.thumbnail).unwrap();
        assert!(preview.into_rgba8() == expected.into_rgba8(), "tag {tag}");
        assert_eq!(image.bytes, bytes);
    }
}
