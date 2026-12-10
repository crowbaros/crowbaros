// SPDX-License-Identifier: MIT
//! The `crowbar quote` subcommand and Chromium native messaging bridge.

use crate::cli_flags::split_flag;
use base64::Engine as _;
use crowbar_actions::error::ActionError;
use crowbar_protocol::quote::{
    DEFAULT_TIMEOUT, MAX_FRAME, MAX_IMAGE_BYTES, MAX_IMAGES, MAX_TEXT_BYTES, QuoteImage, QuoteMetadata, QuoteRequest,
    QuoteSubmitError, socket_path, submit_to, validate_request,
};
use serde_json::{Value, json};
use std::fs::File;
use std::io::{self, IsTerminal, Read, Write};
use std::path::{Path, PathBuf};

pub(crate) fn help() -> &'static str {
    "Usage:\n\
     \x20 crowbar quote [text] [options]\n\
     \x20 crowbar quote --input <json|-> [--socket <path>] [--json]\n\
     \x20 crowbar quote --native-messaging [--socket <path>]\n\n\
     Submit text, images, and source metadata to the shell's floating Quote popover.\n\n\
     Options:\n\
     \x20 --text <text|->          Quoted text ('-' reads UTF-8 text from stdin)\n\
     \x20 --image <path>           Attach a PNG, JPEG, or WebP image (repeatable, up to 6)\n\
     \x20 --app <app>              Source application ID or name\n\
     \x20 --title <title>          Source document, page, or window title\n\
     \x20 --url <url>              Source URL\n\
     \x20 --file <path>            Source file path\n\
     \x20 --lines <start[-end]>    1-based line or inclusive line range within --file\n\
     \x20 --page <n>               1-based page number\n\
     \x20 --window <id>            Source Fulcrum window ID\n\
     \x20 --workspace <n>          Source workspace number\n\
     \x20 --socket <path>          Override the quote intake socket path\n\
     \x20 --input <json|->         Read a quote JSON payload directly\n\
     \x20 --json                   Print JSON output\n\
     \x20 --native-messaging       Speak Chromium native messaging framing on stdin/stdout\n\
     \x20 -h, --help               Show this help"
}

pub(crate) enum QuoteInvocation {
    Help,
    Submit {
        socket: PathBuf,
        request: Box<QuoteRequest>,
        json_requested: bool,
    },
    NativeMessaging {
        socket: PathBuf,
    },
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct SubmitBody {
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    images: Vec<QuoteImage>,
    #[serde(default)]
    metadata: QuoteMetadata,
}

fn read_bounded_utf8<R: Read>(reader: R, limit: usize, label: &str) -> Result<String, ActionError> {
    let mut buf = Vec::new();
    reader
        .take((limit as u64) + 1)
        .read_to_end(&mut buf)
        .map_err(|e| ActionError::io(format!("Failed to read {label}: {e}")))?;
    if buf.len() > limit {
        return Err(ActionError::invalid_input(format!(
            "{label} exceeds the {} KiB limit.",
            limit / 1024
        )));
    }
    String::from_utf8(buf).map_err(|_| ActionError::invalid_input(format!("{label} must be valid UTF-8.")))
}

fn sniff_image_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        return Some("image/png");
    }
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some("image/jpeg");
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some("image/webp");
    }
    None
}

fn load_image_file(path: &Path) -> Result<QuoteImage, ActionError> {
    let file =
        File::open(path).map_err(|e| ActionError::io(format!("Failed to open image '{}': {e}", path.display())))?;
    let mut buf = Vec::new();
    file.take((MAX_IMAGE_BYTES as u64) + 1)
        .read_to_end(&mut buf)
        .map_err(|e| ActionError::io(format!("Failed to read image '{}': {e}", path.display())))?;
    if buf.is_empty() {
        return Err(ActionError::invalid_input(format!(
            "Image '{}' is empty.",
            path.display()
        )));
    }
    if buf.len() > MAX_IMAGE_BYTES {
        return Err(ActionError::invalid_input(format!(
            "Image '{}' exceeds the {} MiB limit.",
            path.display(),
            MAX_IMAGE_BYTES / (1024 * 1024)
        )));
    }
    let Some(mime) = sniff_image_mime(&buf) else {
        return Err(ActionError::invalid_input(format!(
            "Image '{}' must be a PNG, JPEG, or WebP file.",
            path.display()
        )));
    };
    let label = path
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    Ok(QuoteImage {
        mime_type: mime.to_string(),
        data_base64: base64::engine::general_purpose::STANDARD.encode(buf),
        label,
    })
}

fn parse_positive_u32(flag: &str, value: &str) -> Result<u32, ActionError> {
    let n = value.parse::<u32>().map_err(|_| {
        ActionError::invalid_input(format!(
            "Invalid integer for {flag}: '{value}'. Expected a number >= 1."
        ))
    })?;
    if n == 0 {
        return Err(ActionError::invalid_input(format!(
            "Invalid value for {flag}: '0'. Expected a number >= 1."
        )));
    }
    Ok(n)
}

fn parse_lines(value: &str) -> Result<(u32, Option<u32>), ActionError> {
    if let Some((start_raw, end_raw)) = value.split_once('-') {
        let start = parse_positive_u32("--lines", start_raw)?;
        let end = parse_positive_u32("--lines", end_raw)?;
        if end < start {
            return Err(ActionError::invalid_input(format!(
                "Invalid line range '{value}': end line must be >= start line."
            )));
        }
        Ok((start, Some(end)))
    } else {
        Ok((parse_positive_u32("--lines", value)?, None))
    }
}

fn decode_input_value(value: Value) -> Result<QuoteRequest, ActionError> {
    if value.as_object().is_some_and(|obj| obj.contains_key("op")) {
        serde_json::from_value::<QuoteRequest>(value)
            .map_err(|e| ActionError::invalid_input(format!("Invalid quote JSON input: {e}")))
    } else {
        let body: SubmitBody = serde_json::from_value(value)
            .map_err(|e| ActionError::invalid_input(format!("Invalid quote JSON input: {e}")))?;
        Ok(QuoteRequest::Submit {
            text: body.text,
            images: body.images,
            metadata: body.metadata,
        })
    }
}

fn take_value(args: &[String], i: &mut usize, flag: &str, inline: Option<&str>) -> Result<String, ActionError> {
    if let Some(v) = inline {
        Ok(v.to_string())
    } else {
        *i += 1;
        args.get(*i)
            .cloned()
            .ok_or_else(|| ActionError::invalid_input(format!("Missing value for {flag}.")))
    }
}

pub(crate) fn parse_args<R: Read>(
    args: &[String],
    stdin: R,
    stdin_is_tty: bool,
) -> Result<QuoteInvocation, ActionError> {
    let mut json_requested = false;
    let mut want_help = false;
    let mut native_messaging = false;
    let mut socket_override: Option<PathBuf> = None;
    let mut input_arg: Option<String> = None;
    let mut text_flag: Option<String> = None;
    let mut positional_text: Option<String> = None;
    let mut positional_literal = false;
    let mut image_paths: Vec<PathBuf> = Vec::new();
    let mut metadata = QuoteMetadata::default();
    let mut saw_content_flag = false;
    let mut after_double_dash = false;

    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        if after_double_dash {
            if positional_text.is_some() {
                return Err(ActionError::invalid_input(
                    "Expected at most one positional text argument.",
                ));
            }
            positional_text = Some(arg.clone());
            positional_literal = true;
            i += 1;
            continue;
        }
        if arg == "--" {
            after_double_dash = true;
            i += 1;
            continue;
        }
        let (flag, inline) = split_flag(arg);
        match flag {
            "--help" | "-h" if inline.is_none() => {
                want_help = true;
            }
            "--json" if inline.is_none() => {
                json_requested = true;
            }
            "--native-messaging" if inline.is_none() => {
                native_messaging = true;
            }
            "--socket" => {
                socket_override = Some(PathBuf::from(take_value(args, &mut i, flag, inline)?));
            }
            "--input" => {
                if input_arg.is_some() {
                    return Err(ActionError::invalid_input("--input may only be specified once."));
                }
                input_arg = Some(take_value(args, &mut i, flag, inline)?);
            }
            "--text" => {
                saw_content_flag = true;
                if text_flag.is_some() {
                    return Err(ActionError::invalid_input("--text may only be specified once."));
                }
                text_flag = Some(take_value(args, &mut i, flag, inline)?);
            }
            "--image" => {
                saw_content_flag = true;
                if image_paths.len() >= MAX_IMAGES {
                    return Err(ActionError::invalid_input(format!(
                        "Quote cannot attach more than {MAX_IMAGES} images."
                    )));
                }
                image_paths.push(PathBuf::from(take_value(args, &mut i, flag, inline)?));
            }
            "--app" => {
                saw_content_flag = true;
                metadata.app = Some(take_value(args, &mut i, flag, inline)?);
            }
            "--title" => {
                saw_content_flag = true;
                metadata.title = Some(take_value(args, &mut i, flag, inline)?);
            }
            "--url" => {
                saw_content_flag = true;
                metadata.url = Some(take_value(args, &mut i, flag, inline)?);
            }
            "--file" | "--file-path" => {
                saw_content_flag = true;
                let raw = take_value(args, &mut i, flag, inline)?;
                let resolved = std::path::absolute(Path::new(&raw))
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or(raw);
                metadata.file_path = Some(resolved);
            }
            "--lines" => {
                saw_content_flag = true;
                let (start, end) = parse_lines(&take_value(args, &mut i, flag, inline)?)?;
                metadata.line_start = Some(start);
                metadata.line_end = end;
            }
            "--page" => {
                saw_content_flag = true;
                metadata.page = Some(parse_positive_u32(flag, &take_value(args, &mut i, flag, inline)?)?);
            }
            "--window" => {
                saw_content_flag = true;
                metadata.window_id = Some(take_value(args, &mut i, flag, inline)?);
            }
            "--workspace" => {
                saw_content_flag = true;
                metadata.workspace = Some(parse_positive_u32(flag, &take_value(args, &mut i, flag, inline)?)?);
            }
            _ if arg.starts_with('-') && arg != "-" => {
                if native_messaging {
                    i += 1;
                    continue;
                }
                return Err(ActionError::invalid_input(format!(
                    "Unknown flag '{arg}' for crowbar quote."
                )));
            }
            _ => {
                if native_messaging {
                    i += 1;
                    continue;
                }
                if positional_text.is_some() {
                    return Err(ActionError::invalid_input(
                        "Expected at most one positional text argument.",
                    ));
                }
                positional_text = Some(arg.clone());
            }
        }
        i += 1;
    }

    if want_help {
        return Ok(QuoteInvocation::Help);
    }

    let socket = socket_override.unwrap_or_else(socket_path);
    if native_messaging {
        if saw_content_flag || input_arg.is_some() {
            return Err(ActionError::invalid_input(
                "Do not mix --native-messaging with quote content flags.",
            ));
        }
        return Ok(QuoteInvocation::NativeMessaging { socket });
    }

    if let Some(raw_input) = input_arg {
        if saw_content_flag || positional_text.is_some() {
            return Err(ActionError::invalid_input(
                "Do not mix --input with quote flags or positional text.",
            ));
        }
        let value: Value = if raw_input == "-" {
            let text = read_bounded_utf8(stdin, MAX_FRAME, "JSON input")?;
            serde_json::from_str(&text).map_err(|e| ActionError::invalid_input(format!("Invalid JSON input: {e}")))?
        } else {
            serde_json::from_str(&raw_input)
                .map_err(|e| ActionError::invalid_input(format!("Invalid JSON input: {e}")))?
        };
        let request = decode_input_value(value)?;
        validate_request(&request).map_err(ActionError::invalid_input)?;
        return Ok(QuoteInvocation::Submit {
            socket,
            request: Box::new(request),
            json_requested,
        });
    }

    if text_flag.is_some() && positional_text.is_some() {
        return Err(ActionError::invalid_input(
            "Do not specify both --text and positional text.",
        ));
    }

    let text = match text_flag.or(positional_text) {
        Some(t) if t == "-" && !positional_literal => Some(read_bounded_utf8(stdin, MAX_TEXT_BYTES, "Quoted text")?),
        Some(t) => Some(t),
        None if image_paths.is_empty() && !stdin_is_tty => {
            Some(read_bounded_utf8(stdin, MAX_TEXT_BYTES, "Quoted text")?)
        }
        None => None,
    };

    let mut images = Vec::with_capacity(image_paths.len());
    for path in &image_paths {
        images.push(load_image_file(path)?);
    }

    let request = QuoteRequest::Submit { text, images, metadata };
    validate_request(&request).map_err(ActionError::invalid_input)?;
    Ok(QuoteInvocation::Submit {
        socket,
        request: Box::new(request),
        json_requested,
    })
}

pub(crate) fn run_cli(args: &[String]) -> Result<Option<(String, bool)>, (ActionError, bool)> {
    let json_requested = args.iter().take_while(|a| a.as_str() != "--").any(|a| a == "--json");
    let stdin = io::stdin();
    let is_tty = stdin.is_terminal();
    let invocation = parse_args(args, stdin.lock(), is_tty).map_err(|e| (e, json_requested))?;
    match invocation {
        QuoteInvocation::Help => Ok(Some((help().to_string(), false))),
        QuoteInvocation::Submit {
            socket,
            request,
            json_requested,
        } => {
            submit_to(&socket, &request, DEFAULT_TIMEOUT).map_err(|err| {
                let action_err = match err {
                    QuoteSubmitError::Validation(msg) => ActionError::invalid_input(msg),
                    QuoteSubmitError::Transport(msg) => ActionError::unavailable(msg),
                    QuoteSubmitError::Rejected(msg) => {
                        if msg.contains("locked")
                            || msg.contains("Too many")
                            || msg.contains("Timed out")
                            || msg.contains("no longer")
                        {
                            ActionError::unavailable(msg)
                        } else {
                            ActionError::invalid_input(msg)
                        }
                    }
                };
                (action_err, json_requested)
            })?;
            if json_requested {
                let encoded = serde_json::to_string_pretty(&json!({ "ok": true }))
                    .map_err(|e| (ActionError::internal(e.to_string()), true))?;
                Ok(Some((encoded, true)))
            } else {
                Ok(Some(("Quoted.".to_string(), false)))
            }
        }
        QuoteInvocation::NativeMessaging { socket } => {
            let stdin = io::stdin();
            let stdout = io::stdout();
            run_native_messaging_io(stdin.lock(), stdout.lock(), &socket).map_err(|e| (ActionError::io(e), false))?;
            Ok(None)
        }
    }
}

fn read_native_message<R: Read>(reader: &mut R) -> Result<Option<Vec<u8>>, String> {
    let mut len_buf = [0u8; 4];
    match reader.read_exact(&mut len_buf) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(format!("Failed to read native message header: {e}")),
    }
    let len = u32::from_ne_bytes(len_buf) as usize;
    if len == 0 || len > MAX_FRAME {
        return Err(format!("Native message length {len} is out of bounds"));
    }
    let mut payload = vec![0u8; len];
    reader
        .read_exact(&mut payload)
        .map_err(|e| format!("Failed to read native message body: {e}"))?;
    Ok(Some(payload))
}

fn write_native_message<W: Write>(writer: &mut W, value: &Value) -> Result<(), String> {
    let bytes = serde_json::to_vec(value).map_err(|e| format!("Failed to encode native reply: {e}"))?;
    let len = u32::try_from(bytes.len()).map_err(|_| "Native reply exceeds u32 length".to_string())?;
    writer
        .write_all(&len.to_ne_bytes())
        .and_then(|()| writer.write_all(&bytes))
        .and_then(|()| writer.flush())
        .map_err(|e| format!("Failed to write native reply: {e}"))
}

/// Runs the Chromium Native Messaging stdio framing loop against `socket`.
pub(crate) fn run_native_messaging_io<R: Read, W: Write>(
    mut reader: R,
    mut writer: W,
    socket: &Path,
) -> Result<(), String> {
    while let Some(payload) = read_native_message(&mut reader)? {
        let reply = match serde_json::from_slice::<Value>(&payload)
            .map_err(|e| format!("Invalid JSON message: {e}"))
            .and_then(|v| decode_input_value(v).map_err(|e| e.message))
            .and_then(|req| submit_to(socket, &req, DEFAULT_TIMEOUT).map_err(|e| e.to_string()))
        {
            Ok(()) => json!({ "ok": true }),
            Err(error) => json!({ "ok": false, "error": error }),
        };
        write_native_message(&mut writer, &reply)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crowbar_ipc::frames::{VERSION_1, read_frame, read_frame_bytes, states_version, version_frame, write_frame};
    use crowbar_protocol::quote::QuoteReply;
    use std::io::Cursor;
    use std::os::unix::net::UnixListener;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn temp_path(label: &str) -> PathBuf {
        static SEQ: AtomicUsize = AtomicUsize::new(0);
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!("crowbar-cli-quote-{}-{label}-{id}", std::process::id()))
    }

    fn s(items: &[&str]) -> Vec<String> {
        items.iter().map(|i| (*i).to_string()).collect()
    }

    #[test]
    fn parses_text_metadata_lines_page_and_images() {
        let img_path = temp_path("sample.png");
        let png_bytes = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 0];
        std::fs::write(&img_path, png_bytes).unwrap();

        let inv = parse_args(
            &s(&[
                "excerpt text",
                "--app",
                "com.crowbaros.Editor",
                "--title",
                "main.rs",
                "--url",
                "https://example.org",
                "--file",
                "/tmp/main.rs",
                "--lines",
                "12-34",
                "--page",
                "2",
                "--window",
                "0x5",
                "--workspace",
                "3",
                "--image",
                img_path.to_str().unwrap(),
            ]),
            Cursor::new(Vec::<u8>::new()),
            true,
        )
        .unwrap();

        let QuoteInvocation::Submit { request, .. } = inv else {
            panic!("expected submit");
        };
        let QuoteRequest::Submit { text, images, metadata } = *request;
        assert_eq!(text.as_deref(), Some("excerpt text"));
        assert_eq!(images.len(), 1);
        assert_eq!(images[0].mime_type, "image/png");
        assert_eq!(
            images[0].label.as_deref(),
            img_path.file_name().and_then(|n| n.to_str())
        );
        assert_eq!(metadata.app.as_deref(), Some("com.crowbaros.Editor"));
        assert_eq!(metadata.title.as_deref(), Some("main.rs"));
        assert_eq!(metadata.url.as_deref(), Some("https://example.org"));
        assert_eq!(metadata.file_path.as_deref(), Some("/tmp/main.rs"));
        assert_eq!(metadata.line_start, Some(12));
        assert_eq!(metadata.line_end, Some(34));
        assert_eq!(metadata.page, Some(2));
        assert_eq!(metadata.window_id.as_deref(), Some("0x5"));
        assert_eq!(metadata.workspace, Some(3));

        let _ = std::fs::remove_file(&img_path);
    }

    #[test]
    fn reads_piped_stdin_when_no_text_or_images_passed() {
        let inv = parse_args(&s(&["--app", "foot"]), Cursor::new(b"from pipe\n".to_vec()), false).unwrap();
        let QuoteInvocation::Submit { request, .. } = inv else {
            panic!("expected submit");
        };
        let QuoteRequest::Submit { text, metadata, .. } = *request;
        assert_eq!(text.as_deref(), Some("from pipe\n"));
        assert_eq!(metadata.app.as_deref(), Some("foot"));
    }

    #[test]
    fn rejects_invalid_line_ranges_and_non_image_files() {
        assert!(
            parse_args(
                &s(&["hi", "--file", "/tmp/a.rs", "--lines", "10-5"]),
                Cursor::new(Vec::<u8>::new()),
                true,
            )
            .is_err()
        );
        assert!(parse_args(&s(&["hi", "--lines", "10-20"]), Cursor::new(Vec::<u8>::new()), true).is_err());
        assert!(parse_args(&s(&["hi", "--lines", "0"]), Cursor::new(Vec::<u8>::new()), true).is_err());
        assert!(parse_args(&s(&["hi", "--page", "0"]), Cursor::new(Vec::<u8>::new()), true).is_err());

        let literal_dash = parse_args(&s(&["--", "-"]), Cursor::new(b"not stdin".to_vec()), false).unwrap();
        let QuoteInvocation::Submit { request, .. } = literal_dash else {
            panic!("expected submit");
        };
        let QuoteRequest::Submit { text, .. } = *request;
        assert_eq!(text.as_deref(), Some("-"));

        let rel_file = parse_args(
            &s(&["hi", "--file", "relative/notes.md"]),
            Cursor::new(Vec::<u8>::new()),
            true,
        )
        .unwrap();
        let QuoteInvocation::Submit { request, .. } = rel_file else {
            panic!("expected submit");
        };
        let QuoteRequest::Submit { metadata, .. } = *request;
        assert!(Path::new(metadata.file_path.as_deref().unwrap()).is_absolute());

        let bad_img = temp_path("bad.bin");
        std::fs::write(&bad_img, b"not an image").unwrap();
        assert!(
            parse_args(
                &s(&["--image", bad_img.to_str().unwrap()]),
                Cursor::new(Vec::<u8>::new()),
                true,
            )
            .is_err()
        );
        let _ = std::fs::remove_file(&bad_img);
    }

    #[test]
    fn native_messaging_forwards_framed_request_and_writes_length_prefixed_reply() {
        let sock = temp_path("nm.sock");
        let _ = std::fs::remove_file(&sock);
        let listener = UnixListener::bind(&sock).unwrap();

        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let hello = read_frame_bytes(&mut stream, 64).unwrap();
            assert!(states_version(&hello, VERSION_1));
            stream.write_all(&version_frame(VERSION_1)).unwrap();
            let req: QuoteRequest = read_frame(&mut stream, MAX_FRAME).unwrap();
            write_frame(&mut stream, &QuoteReply::Ok).unwrap();
            req
        });

        let msg = serde_json::to_vec(&json!({
            "op": "submit",
            "text": "selected from chromium",
            "metadata": {
                "app": "chromium",
                "title": "Example",
                "url": "https://example.org"
            }
        }))
        .unwrap();
        let mut stdin_bytes = (msg.len() as u32).to_ne_bytes().to_vec();
        stdin_bytes.extend_from_slice(&msg);
        let mut stdout_bytes = Vec::new();

        run_native_messaging_io(Cursor::new(stdin_bytes), &mut stdout_bytes, &sock).unwrap();

        let reply_len = u32::from_ne_bytes(stdout_bytes[0..4].try_into().unwrap()) as usize;
        assert_eq!(stdout_bytes.len(), 4 + reply_len);
        let reply: Value = serde_json::from_slice(&stdout_bytes[4..]).unwrap();
        assert_eq!(reply, json!({ "ok": true }));

        let received = server.join().unwrap();
        let QuoteRequest::Submit { text, metadata, .. } = received;
        assert_eq!(text.as_deref(), Some("selected from chromium"));
        assert_eq!(metadata.app.as_deref(), Some("chromium"));
        assert_eq!(metadata.url.as_deref(), Some("https://example.org"));

        let _ = std::fs::remove_file(&sock);
    }

    #[test]
    fn native_messaging_ignores_chromium_extension_origin_arg() {
        let inv = parse_args(
            &s(&[
                "--native-messaging",
                "chrome-extension://abcdefghijklmnopabcdefghijklmnop/",
            ]),
            Cursor::new(Vec::<u8>::new()),
            true,
        )
        .unwrap();
        assert!(matches!(inv, QuoteInvocation::NativeMessaging { .. }));
    }
}
