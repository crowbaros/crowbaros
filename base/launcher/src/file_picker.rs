// SPDX-License-Identifier: MIT
//! Opens the person's desktop file chooser (`org.freedesktop.portal.FileChooser`)
//! over their session D-Bus, from a process of its own that the portal can
//! identify, and inspects attachment paths as the person's account
//! so the shell (running as `crowbar-shell`) can stage private images and validate
//! documents without reading the person's home directly.

use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::{self, Read};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use base64::Engine as _;
use crowbar_fs::{ReadError, parse_file_uri, read_regular_bounded};
use crowbar_protocol::launcher::{AttachmentInspected, AttachmentKind, MAX_REPLY_BYTES};
use crowbar_protocol::lever::MAX_DOCUMENT_BYTES;
use zbus::MatchRule;
use zbus::blocking::{Connection, MessageIterator, Proxy, connection::Builder};
use zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value};

const PORTAL_DEST: &str = "org.freedesktop.portal.Desktop";
const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
const FILE_CHOOSER_IFACE: &str = "org.freedesktop.portal.FileChooser";
const REQUEST_IFACE: &str = "org.freedesktop.portal.Request";
const DBUS_DEST: &str = "org.freedesktop.DBus";
const DBUS_PATH: &str = "/org/freedesktop/DBus";
const DBUS_IFACE: &str = "org.freedesktop.DBus";

const PICKER_TIMEOUT: Duration = Duration::from_secs(295);
const PORTAL_METHOD_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_IMAGE_FILE_BYTES: u64 = 32 * 1024 * 1024;
const PICKER_PROCESS_DEADLINE: Duration = Duration::from_secs(297);
const MAX_ERROR_BYTES: u64 = 4096;

/// The launcher's first argument that has it ask the portal for files and
/// print the chosen paths as a JSON array.
pub(super) const PICK_FILES: &str = "pick-files";
const ONE_FILE: &str = "single";
const MANY_FILES: &str = "multiple";
const REFERENCE: &str = "--reference";

static NEXT_TOKEN: AtomicU64 = AtomicU64::new(1);

fn next_handle_token() -> String {
    let seq = NEXT_TOKEN.fetch_add(1, Ordering::Relaxed);
    format!("crowbar_attach_{}_{}", std::process::id(), seq)
}

fn predicted_request_path(unique_name: &str, token: &str) -> String {
    let sender = unique_name.trim_start_matches(':').replace('.', "_");
    format!("/org/freedesktop/portal/desktop/request/{sender}/{token}")
}

pub(super) fn decode_portal_uris(uris: &[String]) -> Vec<String> {
    let mut paths = Vec::new();
    for uri in uris {
        if let Ok(Some(path)) = parse_file_uri(uri.as_ref())
            && path.is_absolute()
            && let Some(text) = path.to_str()
        {
            paths.push(text.to_string());
        }
    }
    paths
}

fn is_image_extension(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "png" | "jpg" | "jpeg" | "webp" | "gif"
    )
}

fn has_valid_image_magic(bytes: &[u8]) -> bool {
    bytes.starts_with(b"\x89PNG\r\n\x1a\n")
        || bytes.starts_with(b"\xFF\xD8\xFF")
        || (bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP")
        || bytes.starts_with(b"GIF87a")
        || bytes.starts_with(b"GIF89a")
}

pub(super) fn inspect_attachment(path_str: &str) -> Result<AttachmentInspected, String> {
    if path_str.is_empty() || path_str.contains('\0') {
        return Err("Invalid attachment path".into());
    }
    let path = Path::new(path_str);
    if !path.is_absolute() {
        return Err("Attachment path must be absolute".into());
    }
    let canonical_path = fs::canonicalize(path).ok().and_then(|p| p.to_str().map(str::to_string));

    if is_image_extension(path) {
        return match read_regular_bounded(path, MAX_IMAGE_FILE_BYTES) {
            Ok(bytes) => {
                if !has_valid_image_magic(&bytes) {
                    return Ok(AttachmentInspected {
                        kind: AttachmentKind::UnsupportedImage,
                        canonical_path,
                        size: Some(bytes.len() as u64),
                        data_base64: None,
                    });
                }
                let size = bytes.len() as u64;
                let data_base64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
                Ok(AttachmentInspected {
                    kind: AttachmentKind::Image,
                    canonical_path,
                    size: Some(size),
                    data_base64: Some(data_base64),
                })
            }
            Err(ReadError::NotFound(_)) => Ok(AttachmentInspected {
                kind: AttachmentKind::NotFound,
                ..Default::default()
            }),
            Err(ReadError::NotRegularFile) => Ok(AttachmentInspected {
                kind: AttachmentKind::NotRegular,
                canonical_path,
                ..Default::default()
            }),
            Err(ReadError::TooLarge { .. }) => Ok(AttachmentInspected {
                kind: AttachmentKind::TooLarge,
                canonical_path,
                ..Default::default()
            }),
            Err(ReadError::PermissionDenied(_)) => Err("Permission denied reading attachment".into()),
            Err(ReadError::Io(e)) => Err(format!("Could not read attachment: {e}")),
        };
    }

    match fs::metadata(path) {
        Ok(meta) if !meta.is_file() => {
            return Ok(AttachmentInspected {
                kind: AttachmentKind::NotRegular,
                canonical_path,
                ..Default::default()
            });
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            return Ok(AttachmentInspected {
                kind: AttachmentKind::NotFound,
                ..Default::default()
            });
        }
        Err(err) => return Err(format!("Could not inspect attachment: {err}")),
        Ok(_) => {}
    }

    let file = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open(path)
    {
        Ok(file) => file,
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            return Ok(AttachmentInspected {
                kind: AttachmentKind::NotFound,
                ..Default::default()
            });
        }
        Err(err) => return Err(format!("Could not open attachment: {err}")),
    };
    let meta = file
        .metadata()
        .map_err(|err| format!("Could not stat attachment: {err}"))?;
    if !meta.is_file() {
        return Ok(AttachmentInspected {
            kind: AttachmentKind::NotRegular,
            canonical_path,
            ..Default::default()
        });
    }
    let size = meta.len();
    if size > MAX_DOCUMENT_BYTES {
        return Ok(AttachmentInspected {
            kind: AttachmentKind::TooLarge,
            canonical_path,
            size: Some(size),
            data_base64: None,
        });
    }
    Ok(AttachmentInspected {
        kind: AttachmentKind::Document,
        canonical_path,
        size: Some(size),
        data_base64: None,
    })
}

fn close_portal_request(conn: &Connection, request_path: &str) {
    if let Ok(proxy) = Proxy::new(conn, PORTAL_DEST, request_path, REQUEST_IFACE) {
        let _: Result<(), _> = proxy.call("Close", &());
    }
}

fn pick_files_on_bus(bus_address: &str, multiple: bool, reference: bool) -> Result<Vec<String>, String> {
    let conn: Connection = Builder::address(bus_address)
        .map_err(|e| format!("Invalid session bus address: {e}"))?
        .method_timeout(PORTAL_METHOD_TIMEOUT)
        .build()
        .map_err(|e| format!("Could not connect to the session bus: {e}"))?;

    let unique_name = conn
        .unique_name()
        .ok_or_else(|| "Session bus connection has no unique name".to_string())?
        .to_string();
    let token = next_handle_token();
    let expected_path = predicted_request_path(&unique_name, &token);

    let response_rule = MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .sender(PORTAL_DEST)
        .map_err(|e| format!("Invalid portal sender: {e}"))?
        .interface(REQUEST_IFACE)
        .map_err(|e| format!("Invalid portal request interface: {e}"))?
        .member("Response")
        .map_err(|e| format!("Invalid portal Response member: {e}"))?
        .build();
    let owner_rule = MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .sender(DBUS_DEST)
        .map_err(|e| format!("Invalid bus sender: {e}"))?
        .interface(DBUS_IFACE)
        .map_err(|e| format!("Invalid bus interface: {e}"))?
        .member("NameOwnerChanged")
        .map_err(|e| format!("Invalid NameOwnerChanged member: {e}"))?
        .arg(0, PORTAL_DEST)
        .map_err(|e| format!("Invalid NameOwnerChanged arg0: {e}"))?
        .build();

    let dbus_proxy = Proxy::new(&conn, DBUS_DEST, DBUS_PATH, DBUS_IFACE)
        .map_err(|e| format!("Could not open session D-Bus proxy: {e}"))?;
    let _: () = dbus_proxy
        .call("AddMatch", &(response_rule.to_string(),))
        .map_err(|e| format!("Could not subscribe to file picker response: {e}"))?;
    let _: () = dbus_proxy
        .call("AddMatch", &(owner_rule.to_string(),))
        .map_err(|e| format!("Could not watch file picker portal lifetime: {e}"))?;
    let signals = MessageIterator::from(&conn);

    let proxy = Proxy::new(&conn, PORTAL_DEST, PORTAL_PATH, FILE_CHOOSER_IFACE)
        .map_err(|e| format!("Could not open file chooser portal proxy: {e}"))?;

    let mut options: HashMap<&str, Value<'_>> = HashMap::new();
    options.insert("handle_token", Value::from(token.as_str()));
    options.insert("multiple", Value::from(multiple));
    options.insert("directory", Value::from(false));
    options.insert("modal", Value::from(true));
    let (title, label) = if reference {
        ("Insert file paths", "Insert path")
    } else {
        ("Attach files", "Attach")
    };
    options.insert("accept_label", Value::from(label));

    let handle: OwnedObjectPath = proxy
        .call("OpenFile", &("", title, options))
        .map_err(|e| format!("Could not open file picker: {e}"))?;
    let target_path = ObjectPath::try_from(handle.as_str()).map_or(expected_path, |p| p.to_string());

    let (tx, rx) = mpsc::channel();
    let target_for_wait = target_path.clone();
    let waiter = std::thread::spawn(move || {
        let mut signals = signals;
        for item in &mut signals {
            let msg = match item {
                Ok(msg) => msg,
                Err(e) => {
                    let _ = tx.send(Err(format!("File picker signal failed: {e}")));
                    return;
                }
            };
            let header = msg.header();
            if header.interface().map(zbus::names::InterfaceName::as_str) == Some(DBUS_IFACE)
                && header.member().map(zbus::names::MemberName::as_str) == Some("NameOwnerChanged")
            {
                if let Ok((name, _old_owner, new_owner)) = msg.body().deserialize::<(String, String, String)>()
                    && name == PORTAL_DEST
                    && new_owner.is_empty()
                {
                    let _ = tx.send(Err("Desktop file picker portal exited".into()));
                    return;
                }
                continue;
            }
            if header.interface().map(zbus::names::InterfaceName::as_str) != Some(REQUEST_IFACE)
                || header.member().map(zbus::names::MemberName::as_str) != Some("Response")
                || header.path().map(ObjectPath::as_str) != Some(target_for_wait.as_str())
            {
                continue;
            }
            let decoded: Result<(u32, HashMap<String, OwnedValue>), _> = msg.body().deserialize();
            match decoded {
                Ok((0, results)) => {
                    let uris = results
                        .get("uris")
                        .and_then(|value| Vec::<String>::try_from(value.try_clone().ok()?).ok())
                        .unwrap_or_default();
                    let _ = tx.send(Ok(decode_portal_uris(&uris)));
                    return;
                }
                Ok(_) => {
                    let _ = tx.send(Ok(Vec::new()));
                    return;
                }
                Err(e) => {
                    let _ = tx.send(Err(format!("Could not decode file picker response: {e}")));
                    return;
                }
            }
        }
        let _ = tx.send(Err("File picker closed without answering".into()));
    });

    let result = match rx.recv_timeout(PICKER_TIMEOUT) {
        Ok(res) => res,
        Err(mpsc::RecvTimeoutError::Timeout) => {
            close_portal_request(&conn, &target_path);
            Err("File picker timed out".into())
        }
        Err(mpsc::RecvTimeoutError::Disconnected) => Err("File picker closed without answering".into()),
    };
    let _ = conn.close();
    let _ = waiter.join();
    result
}

/// Asks the portal for files from a new process of `program`, the launcher,
/// whose `/proc` entries are the person's, as the portal needs to identify it.
pub(super) fn pick_files_in_new_process(
    program: &Path,
    bus_address: &str,
    multiple: bool,
    reference: bool,
) -> Result<Vec<String>, String> {
    pick_files_in_new_process_within(program, bus_address, multiple, reference, PICKER_PROCESS_DEADLINE)
}

fn pick_files_in_new_process_within(
    program: &Path,
    bus_address: &str,
    multiple: bool,
    reference: bool,
    deadline: Duration,
) -> Result<Vec<String>, String> {
    let mut command = Command::new(program);
    command
        .args([PICK_FILES, bus_address, if multiple { MANY_FILES } else { ONE_FILE }])
        .args(reference.then_some(REFERENCE))
        .env_clear()
        .current_dir("/")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    crate::sys::end_with_parent(&mut command);
    let mut child = command
        .spawn()
        .map_err(|e| format!("Could not start the file picker: {e}"))?;
    let answer = child.stdout.take().map(|out| read_bounded(out, MAX_REPLY_BYTES as u64));
    let error = child.stderr.take().map(|err| read_prefix(err, MAX_ERROR_BYTES));
    let ends_at = Instant::now() + deadline;
    let mut read_answer = None;
    let status = loop {
        if read_answer.is_none()
            && let Some(Ok(read)) = answer.as_ref().map(mpsc::Receiver::try_recv)
        {
            if read.is_none() {
                end(&mut child);
                return Err(TOO_LONG.into());
            }
            read_answer = read;
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < ends_at => std::thread::sleep(Duration::from_millis(50)),
            Ok(None) => {
                end(&mut child);
                return Err(TIMED_OUT.into());
            }
            Err(e) => {
                end(&mut child);
                return Err(format!("Could not wait for the file picker: {e}"));
            }
        }
    };
    let left = || ends_at.saturating_duration_since(Instant::now());
    let answer = match (read_answer, answer) {
        (Some(bytes), _) => bytes,
        (None, Some(answer)) => answer
            .recv_timeout(left())
            .map_err(|_| TIMED_OUT.to_string())?
            .ok_or(TOO_LONG)?,
        (None, None) => Vec::new(),
    };
    if !status.success() {
        let error = error
            .and_then(|error| error.recv_timeout(left()).ok())
            .unwrap_or_default();
        let error = String::from_utf8_lossy(&error);
        let error = error.trim();
        let error = error.strip_prefix("crowbar-launcher: ").unwrap_or(error);
        return Err(if error.is_empty() {
            "The file picker ended without an answer".into()
        } else {
            error.to_string()
        });
    }
    serde_json::from_slice(&answer).map_err(|e| format!("Could not read the file picker's answer: {e}"))
}

const TIMED_OUT: &str = "File picker timed out";
const TOO_LONG: &str = "The file picker's answer was too long";

fn end(child: &mut std::process::Child) {
    let _ = child.kill();
    let _ = child.wait();
}

/// Reads at most `limit` bytes from `from` on a thread of its own, and sends
/// them, or None when there are more, and then stops reading.
fn read_bounded(from: impl Read + Send + 'static, limit: u64) -> mpsc::Receiver<Option<Vec<u8>>> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let read = from.take(limit + 1).read_to_end(&mut bytes).ok();
        let _ = tx.send(read.and_then(|_| (bytes.len() as u64 <= limit).then_some(bytes)));
    });
    rx
}

/// Reads all of `from` on a thread of its own, and sends its first `limit`
/// bytes.
fn read_prefix(mut from: impl Read + Send + 'static, limit: u64) -> mpsc::Receiver<Vec<u8>> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = (&mut from).take(limit).read_to_end(&mut bytes);
        let _ = io::copy(&mut from, &mut io::sink());
        let _ = tx.send(bytes);
    });
    rx
}

/// `crowbar-launcher pick-files ADDRESS single|multiple [--reference]`: asks the portal on
/// the bus at `ADDRESS` and prints the chosen paths as a JSON array.
pub(super) fn run_pick_files(args: &[String]) -> Result<(), String> {
    let usage = || format!("usage: crowbar-launcher {PICK_FILES} BUS-ADDRESS {ONE_FILE}|{MANY_FILES} [{REFERENCE}]");
    let (address, count, reference) = match args {
        [address, count] => (address, count, false),
        [address, count, flag] if flag == REFERENCE => (address, count, true),
        _ => return Err(usage()),
    };
    let multiple = match count.as_str() {
        ONE_FILE => false,
        MANY_FILES => true,
        _ => return Err(usage()),
    };
    let paths = pick_files_on_bus(address, multiple, reference)?;
    println!("{}", serde_json::Value::from(paths));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_local_file_uris_and_skips_remote_or_invalid_entries() {
        let uris = vec![
            "file:///home/alex/My%20Spec.pdf".to_string(),
            "https://example.org/doc.pdf".to_string(),
            "file://localhost/tmp/photo.png".to_string(),
            "file://other-host/share/doc.txt".to_string(),
        ];
        assert_eq!(
            decode_portal_uris(&uris),
            vec!["/home/alex/My Spec.pdf".to_string(), "/tmp/photo.png".to_string()]
        );
    }

    fn stub_picker(dir: &Path, body: &str) -> std::path::PathBuf {
        use std::os::unix::fs::PermissionsExt as _;
        let path = dir.join("picker");
        fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    #[test]
    fn a_new_process_is_asked_for_files_and_its_answer_is_read() {
        let dir = tempfile::tempdir().unwrap();
        let args = dir.path().join("args");
        let picker = stub_picker(
            dir.path(),
            &format!(
                r#"echo "$@" > {}; echo '["/home/alex/a.png","/home/alex/b.pdf"]'"#,
                args.display()
            ),
        );
        let paths = pick_files_in_new_process(&picker, "unix:path=/run/user/1000/bus", true, false).unwrap();
        assert_eq!(paths, ["/home/alex/a.png", "/home/alex/b.pdf"]);
        assert_eq!(
            fs::read_to_string(&args).unwrap().trim(),
            "pick-files unix:path=/run/user/1000/bus multiple"
        );
    }

    #[test]
    fn a_picker_that_fails_gives_its_own_error() {
        let dir = tempfile::tempdir().unwrap();
        let picker = stub_picker(
            dir.path(),
            "echo 'crowbar-launcher: Could not open file picker: denied' >&2; exit 1",
        );
        assert_eq!(
            pick_files_in_new_process(&picker, "unix:path=/x", false, false).unwrap_err(),
            "Could not open file picker: denied"
        );
        let silent = stub_picker(dir.path(), "exit 1");
        assert_eq!(
            pick_files_in_new_process(&silent, "unix:path=/x", false, false).unwrap_err(),
            "The file picker ended without an answer"
        );
    }

    #[test]
    fn one_file_is_asked_for_when_the_shell_wants_one() {
        let dir = tempfile::tempdir().unwrap();
        let picker = stub_picker(dir.path(), r#"[ "$3" = single ] && echo '["/home/alex/a.png"]'"#);
        assert_eq!(
            pick_files_in_new_process(&picker, "unix:path=/x", false, false).unwrap(),
            ["/home/alex/a.png"]
        );
    }

    #[test]
    fn a_picker_that_outlives_its_deadline_is_ended() {
        let dir = tempfile::tempdir().unwrap();
        let picker = stub_picker(dir.path(), "exec sleep 30");
        let started = Instant::now();
        assert_eq!(
            pick_files_in_new_process_within(&picker, "unix:path=/x", true, false, Duration::from_millis(200))
                .unwrap_err(),
            "File picker timed out"
        );
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn a_picker_that_says_too_much_is_not_read_to_the_end() {
        let dir = tempfile::tempdir().unwrap();
        let picker = stub_picker(dir.path(), "exec yes");
        assert_eq!(
            pick_files_in_new_process_within(&picker, "unix:path=/x", true, false, Duration::from_secs(10))
                .unwrap_err(),
            "The file picker's answer was too long"
        );
    }

    #[test]
    fn a_picker_whose_output_outlives_it_is_not_waited_for_past_its_deadline() {
        let dir = tempfile::tempdir().unwrap();
        let picker = stub_picker(dir.path(), "sleep 30 &");
        let started = Instant::now();
        assert_eq!(
            pick_files_in_new_process_within(&picker, "unix:path=/x", true, false, Duration::from_millis(300))
                .unwrap_err(),
            "File picker timed out"
        );
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn a_picker_that_says_too_much_and_waits_is_ended_at_once() {
        let dir = tempfile::tempdir().unwrap();
        let picker = stub_picker(dir.path(), "trap '' PIPE; head -c 70000 /dev/zero; exec sleep 30");
        let started = Instant::now();
        assert_eq!(
            pick_files_in_new_process_within(&picker, "unix:path=/x", true, false, Duration::from_secs(20))
                .unwrap_err(),
            "The file picker's answer was too long"
        );
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn a_long_error_keeps_its_beginning() {
        let dir = tempfile::tempdir().unwrap();
        let picker = stub_picker(
            dir.path(),
            "echo 'crowbar-launcher: Could not open file picker' >&2; head -c 10000 /dev/zero | tr '\\0' x >&2; exit 1",
        );
        let error = pick_files_in_new_process(&picker, "unix:path=/x", true, false).unwrap_err();
        assert!(error.starts_with("Could not open file picker\nxxx"), "{error}");
        assert!(error.len() < 4200, "{}", error.len());
    }

    #[test]
    fn pick_files_refuses_arguments_it_does_not_know() {
        for args in [
            vec![],
            vec!["unix:path=/x".to_string()],
            vec!["unix:path=/x".into(), "all".into()],
            vec!["unix:path=/x".into(), "multiple".into(), "--other".into()],
        ] {
            assert!(run_pick_files(&args).unwrap_err().starts_with("usage:"), "{args:?}");
        }
    }

    #[test]
    fn builds_expected_portal_request_path() {
        assert_eq!(
            predicted_request_path(":1.42", "crowbar_attach_1_1"),
            "/org/freedesktop/portal/desktop/request/1_42/crowbar_attach_1_1"
        );
    }

    #[test]
    fn inspect_attachment_verifies_image_magic_and_returns_metadata_only_for_documents() {
        let dir = tempfile::tempdir().unwrap();
        let real_png = dir.path().join("shot.png");
        fs::write(&real_png, b"\x89PNG\r\n\x1a\nrest").unwrap();
        let fake_png = dir.path().join("secret.png");
        fs::write(&fake_png, b"-----BEGIN OPENSSH PRIVATE KEY-----\n").unwrap();
        let doc = dir.path().join("notes.md");
        fs::write(&doc, b"# Secret notes").unwrap();
        let subdir = dir.path().join("folder");
        fs::create_dir(&subdir).unwrap();

        let img = inspect_attachment(real_png.to_str().unwrap()).unwrap();
        assert_eq!(img.kind, AttachmentKind::Image);
        assert_eq!(img.size, Some(12));
        assert!(img.data_base64.is_some());
        assert_eq!(
            img.canonical_path.as_deref(),
            fs::canonicalize(&real_png).unwrap().to_str()
        );

        let fake = inspect_attachment(fake_png.to_str().unwrap()).unwrap();
        assert_eq!(fake.kind, AttachmentKind::UnsupportedImage);
        assert!(fake.data_base64.is_none());

        let doc_res = inspect_attachment(doc.to_str().unwrap()).unwrap();
        assert_eq!(doc_res.kind, AttachmentKind::Document);
        assert_eq!(doc_res.size, Some(14));
        assert!(doc_res.data_base64.is_none());

        let dir_res = inspect_attachment(subdir.to_str().unwrap()).unwrap();
        assert_eq!(dir_res.kind, AttachmentKind::NotRegular);
        assert!(dir_res.data_base64.is_none());

        let missing = inspect_attachment(dir.path().join("missing.pdf").to_str().unwrap()).unwrap();
        assert_eq!(missing.kind, AttachmentKind::NotFound);
    }
}
