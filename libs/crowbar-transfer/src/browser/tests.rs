// SPDX-License-Identifier: MIT

use super::*;
use crowbar_protocol::transfer::MAX_TEXT;
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use std::collections::BTreeSet;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::os::unix::fs::symlink;
use std::os::unix::net::UnixListener;
use std::sync::mpsc::{self, Receiver};
use tempfile::TempDir;

const WAIT: Duration = Duration::from_secs(3);

struct Response {
    status: u16,
    head: String,
    body: Vec<u8>,
}

impl Response {
    fn read(mut stream: TcpStream) -> Self {
        let mut bytes = Vec::new();
        stream.read_to_end(&mut bytes).unwrap();
        let mut fields = [httparse::EMPTY_HEADER; 32];
        let mut reply = httparse::Response::new(&mut fields);
        let httparse::Status::Complete(length) = reply.parse(&bytes).unwrap() else {
            panic!("Incomplete HTTP response")
        };
        let status = reply.code.unwrap();
        let field = reply
            .headers
            .iter()
            .find(|h| h.name.eq_ignore_ascii_case("Content-Length"))
            .unwrap();
        let size: usize = std::str::from_utf8(field.value).unwrap().parse().unwrap();
        let body = bytes.split_off(length);
        assert_eq!(body.len(), size);
        let head = String::from_utf8(bytes).unwrap();
        assert!(head.contains("Cache-Control: no-store"));
        assert!(head.contains("Referrer-Policy: no-referrer"));
        Self { status, head, body }
    }
}

struct Endpoint {
    address: SocketAddr,
    token: String,
}

impl Endpoint {
    fn new(server: &BrowserDropServer) -> Self {
        let (host, token) = server.url().strip_prefix("http://").unwrap().split_once('/').unwrap();
        let address: SocketAddr = host.parse().unwrap();
        assert!(address.ip().is_loopback() && address.port() != 0);
        assert!(token.len() == 64 && token.bytes().all(|byte| byte.is_ascii_hexdigit()));
        Self {
            address,
            token: token.to_owned(),
        }
    }

    fn connect(&self) -> TcpStream {
        let stream = TcpStream::connect_timeout(&self.address, WAIT).unwrap();
        stream.set_read_timeout(Some(WAIT)).unwrap();
        stream.set_write_timeout(Some(WAIT)).unwrap();
        stream
    }

    fn send(&self, method: &str, target: &str, headers: &str, body: &[u8]) -> TcpStream {
        let mut request = format!("{method} {target} HTTP/1.1\r\nHost: localhost\r\n{headers}\r\n").into_bytes();
        request.extend_from_slice(body);
        let mut stream = self.connect();
        stream.write_all(&request).unwrap();
        stream
    }

    fn request(&self, method: &str, target: &str, headers: &str, body: &[u8]) -> Response {
        Response::read(self.send(method, target, headers, body))
    }

    fn target(&self, suffix: &str) -> String {
        format!("/{}{suffix}", self.token)
    }

    fn get(&self, suffix: &str) -> Response {
        self.request("GET", &self.target(suffix), "", &[])
    }

    fn post(&self, suffix: &str, headers: &str, body: &[u8]) -> Response {
        self.request("POST", &self.target(suffix), headers, body)
    }

    fn file(&self, name: &str, data: &[u8]) -> Response {
        self.post("/upload", &file_headers(name, data.len()), data)
    }

    fn text(&self, data: &[u8]) -> Response {
        self.post("/text", &format!("Content-Length: {}\r\n", data.len()), data)
    }
}

fn file_headers(name: &str, length: usize) -> String {
    let name = utf8_percent_encode(name, NON_ALPHANUMERIC);
    format!("Content-Length: {length}\r\nX-Crowbar-Filename: {name}\r\n")
}

fn loopback(destination: impl Into<PathBuf>) -> BrowserDropConfig {
    BrowserDropConfig::new(std::net::Ipv4Addr::LOCALHOST.into(), destination)
}

fn start(config: BrowserDropConfig, callbacks: BrowserDropCallbacks) -> (BrowserDropServer, Endpoint) {
    let server = BrowserDropServer::start(config, callbacks).unwrap();
    let endpoint = Endpoint::new(&server);
    (server, endpoint)
}

fn fixture() -> (BrowserDropServer, Endpoint, TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let (server, endpoint) = start(loopback(dir.path()), BrowserDropCallbacks::default());
    (server, endpoint, dir)
}

enum Event {
    Progress(TransferProgress),
    Completed(TransferCompletion),
    Failed(TransferFailure),
}

fn events() -> (BrowserDropCallbacks, Receiver<Event>) {
    let (failed, reader) = mpsc::channel();
    let progress = failed.clone();
    let done = failed.clone();
    let callbacks = BrowserDropCallbacks::new(
        move |item| progress.send(Event::Progress(item)).unwrap(),
        move |item| done.send(Event::Completed(item)).unwrap(),
    )
    .with_failed(move |item| failed.send(Event::Failed(item)).unwrap());
    (callbacks, reader)
}

#[test]
fn the_literal_token_is_required_before_routing_or_examining_upload_metadata() {
    let (server, endpoint, dir) = fixture();
    let (_other, other, _dir) = fixture();
    assert!(endpoint.token != other.token);
    let token = &endpoint.token;
    for invalid in [
        String::new(),
        "invalid".to_owned(),
        other.token,
        token[1..].to_owned(),
        format!("{token}0"),
        format!("/{token}"),
        format!("%{:02x}{}", token.as_bytes()[0], &token[1..]),
    ] {
        for (method, path) in [
            ("GET", ""),
            ("GET", "/state"),
            ("GET", "/download/file"),
            ("POST", "/upload"),
            ("POST", "/text"),
        ] {
            let response = endpoint.request(method, &format!("/{invalid}{path}"), "Content-Length: 0\r\n", &[]);
            assert_eq!(response.status, 404);
            assert!(response.body == b"Not found.");
        }
    }
    for path in [
        "/",
        "?name=value",
        "/upload?name=test",
        "/state/extra",
        "//state",
        "/../state",
    ] {
        assert_eq!(endpoint.get(path).status, 404);
    }
    assert_eq!(
        endpoint
            .request("POST", &format!("/{token}bad/upload"), "Content-Length: +1\r\n", &[])
            .status,
        404
    );
    assert_eq!(server.staged_count(), 0);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[test]
fn a_header_must_end_within_sixteen_kib_even_if_the_guest_keeps_the_connection_open() {
    let (_server, endpoint, _dir) = fixture();
    let start = format!(
        "GET {} HTTP/1.1\r\nHost: localhost\r\nX-Padding: ",
        endpoint.target("/state")
    );
    let padding = "x".repeat(16 * 1024 - start.len() - 4);
    for (ending, status) in [("\r\n\r\n", 200), ("x\r\n\r", 400)] {
        let mut stream = endpoint.connect();
        write!(stream, "{start}{padding}{ending}").unwrap();
        assert_eq!(Response::read(stream).status, status);
    }
}

#[test]
fn the_static_page_fetches_the_staged_list_without_embedding_session_data() {
    let (server, endpoint, dir) = fixture();
    let response = endpoint.get("");
    assert_eq!(response.status, 200);
    assert!(response.head.contains("Content-Security-Policy: default-src 'none'"));
    assert!(response.head.contains("frame-ancestors 'none'"));
    let source = dir.path().join("quoted \"<script> & 雪.txt");
    fs::write(&source, b"ready").unwrap();
    let item = server.stage_file(&source).unwrap();
    assert!(endpoint.get("").body == response.body);
    let html = String::from_utf8(response.body).unwrap();
    assert!(!html.contains(&endpoint.token));
    assert!(html.contains("xhr.upload.onprogress") && html.contains("multiple"));
    assert!(html.contains("response.status === 413") && html.contains("Text too long."));
    assert!(!html.contains("innerHTML") && !html.contains("DELETE"));
    let response = endpoint.get("/state");
    assert_eq!(response.status, 200);
    let listing: serde_json::Value = serde_json::from_slice(&response.body).unwrap();
    assert!(listing["files"] == serde_json::json!([item]));
    assert!(
        !String::from_utf8(response.body)
            .unwrap()
            .contains(dir.path().to_str().unwrap())
    );
}

#[test]
fn guest_downloads_keep_the_owners_selection_order_when_a_file_is_removed() {
    let (server, endpoint, dir) = fixture();
    let mut expected = Vec::new();
    for number in (0..12).rev() {
        let path = dir.path().join(format!("item-{number}"));
        fs::write(&path, b"data").unwrap();
        expected.push(server.stage_file(path).unwrap());
    }
    assert!(server.unstage_file(&expected.remove(5).id));
    let listing: serde_json::Value = serde_json::from_slice(&endpoint.get("/state").body).unwrap();
    assert!(listing["files"] == serde_json::json!(expected));
}

#[test]
fn staging_pins_the_file_and_each_download_starts_at_offset_zero() {
    let (server, endpoint, dir) = fixture();
    let source = dir.path().join("quoted \"<video> 雪.bin");
    let hidden = dir.path().join("unshared.bin");
    let data = (0..200_000).map(|i| (i % 251) as u8).collect::<Vec<_>>();
    fs::write(&source, &data).unwrap();
    fs::write(&hidden, b"unshared").unwrap();
    let item = server.stage_file(&source).unwrap();
    assert!(item.id.len() == 48 && item.id.bytes().all(|b| b.is_ascii_hexdigit()));
    assert!(item.id != endpoint.token);
    fs::rename(&source, dir.path().join("moved")).unwrap();
    symlink(&hidden, &source).unwrap();
    let download = format!("/download/{}", item.id);
    for name in [
        "unshared.bin",
        "../unshared.bin",
        "%2Funshared.bin",
        &item.name.replace(' ', "%20"),
        "unknown",
    ] {
        let encoded = utf8_percent_encode(name, NON_ALPHANUMERIC);
        assert_eq!(endpoint.get(&format!("/download/{encoded}")).status, 404);
    }
    for command in ["DELETE", "POST"] {
        assert_eq!(
            endpoint
                .request(command, &endpoint.target(&format!("/staged/{}", item.id)), "", &[])
                .status,
            404
        );
    }
    thread::scope(|scope| {
        for _ in 0..3 {
            scope.spawn(|| {
                let response = endpoint.get(&download);
                assert_eq!(response.status, 200);
                assert!(response.head.contains("Content-Disposition: attachment;"));
                assert!(
                    response
                        .head
                        .contains("filename*=UTF-8''quoted%20%22%3Cvideo%3E%20%E9%9B%AA%2Ebin")
                );
                assert!(response.body == data);
            });
        }
    });
    assert!(server.unstage_file(&item.id));
    assert!(!server.unstage_file(&item.id));
    assert_eq!(endpoint.get(&download).status, 404);
    assert_eq!(server.staged_count(), 0);
}

#[test]
fn only_explicit_regular_files_within_the_stage_limit_are_shared() {
    let dir = tempfile::tempdir().unwrap();
    let mut config = loopback(dir.path());
    config.max_staged_files = 1;
    let (server, endpoint) = start(config, BrowserDropCallbacks::default());
    let folder = dir.path().join("folder");
    fs::create_dir(&folder).unwrap();
    let file = folder.join("file");
    fs::write(&file, b"").unwrap();
    let link = dir.path().join("link");
    let parent = dir.path().join("parent");
    symlink(&file, &link).unwrap();
    symlink(&folder, &parent).unwrap();
    let socket = dir.path().join("socket");
    let _listener = UnixListener::bind(&socket).unwrap();
    for path in [folder, socket, PathBuf::from("relative")] {
        assert!(server.stage_file(path).is_err());
    }
    for path in [link, parent.join("file")] {
        let error = server.stage_file(path).err().unwrap();
        assert!(error.to_string().contains("symbolic link"));
    }
    let first = server.stage_file(&file).unwrap();
    assert!(server.stage_file(&file).is_err());
    assert_eq!(endpoint.get(&format!("/download/{}", first.id)).status, 200);
    assert!(server.unstage_file(&first.id));
    let second = server.stage_file(&file).unwrap();
    assert!(first.id != second.id);
    assert_eq!(endpoint.get(&format!("/download/{}", first.id)).status, 404);
}

#[test]
fn files_are_streamed_and_text_is_returned_in_memory_with_matching_progress_ids() {
    let dir = tempfile::tempdir().unwrap();
    let (callbacks, reader) = events();
    let (_server, endpoint) = start(loopback(dir.path()), callbacks);
    let data = vec![0xf1; 200_000];
    let text = "Hi, 雪.\nhttps://example.org";
    let name = "A + 100% 雪.txt";
    fs::write(dir.path().join(name), b"keep").unwrap();
    let mut ids = BTreeSet::new();
    for (input, saved) in [
        (data.as_slice(), Some("A + 100% 雪 (2).txt")),
        (b"".as_slice(), Some("A + 100% 雪 (3).txt")),
        (text.as_bytes(), None),
    ] {
        let response = if saved.is_some() {
            endpoint.file(name, input)
        } else {
            endpoint.text(input)
        };
        assert_eq!(response.status, 201);
        let mut progress = Vec::new();
        let complete = loop {
            match reader.recv_timeout(WAIT).unwrap() {
                Event::Progress(item) => progress.push(item),
                Event::Completed(item) => break item,
                Event::Failed(_) => panic!("Unexpected transfer failure"),
            }
        };
        assert!(ids.insert(complete.id.clone()));
        assert!(complete.id != endpoint.token);
        assert_eq!(complete.bytes, input.len() as u64);
        let label = if saved.is_some() { name } else { "Text" };
        assert!(
            progress
                .iter()
                .all(|p| p.id == complete.id && p.total == complete.bytes && p.name == label)
        );
        assert_eq!(progress.first().unwrap().received, 0);
        assert_eq!(progress.last().unwrap().received, complete.bytes);
        assert!(progress.windows(2).all(|pair| pair[0].received < pair[1].received));
        if let Some(saved) = saved {
            assert!(complete.text.is_none());
            assert_eq!(complete.path, Some(dir.path().join(saved)));
            assert!(fs::read(complete.path.unwrap()).unwrap() == input);
            if !input.is_empty() {
                assert!(progress.len() > 2);
            }
        } else {
            assert_eq!(complete.text.as_deref(), Some(text));
            assert!(complete.path.is_none());
        }
    }
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 3);
    assert_eq!(fs::read(dir.path().join(name)).unwrap(), b"keep");
    assert!(reader.try_recv().is_err());
}

#[test]
fn exactly_the_declared_bytes_are_delivered_including_at_the_utf8_text_limit() {
    let dir = tempfile::tempdir().unwrap();
    let (finished, results) = mpsc::channel();
    let callbacks = BrowserDropCallbacks::new(|_| {}, move |item| finished.send(item).unwrap());
    let (server, endpoint) = start(loopback(dir.path()), callbacks);
    let text = "🦀".repeat(MAX_TEXT / 4);
    assert_eq!(text.len(), MAX_TEXT);
    assert_eq!(endpoint.text(text.as_bytes()).status, 201);
    let completed = results.recv_timeout(WAIT).unwrap();
    assert!(completed.text.as_ref() == Some(&text) && completed.path.is_none());
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);

    for file in [None, Some("item")] {
        let mut body = &b"bodyextra"[..];
        upload::receive(&server.session, file, 4, &mut body).unwrap();
        assert_eq!(body, b"extra");
        let completed = results.recv_timeout(WAIT).unwrap();
        if let Some(path) = completed.path {
            assert_eq!(fs::read(path).unwrap(), b"body");
        } else {
            assert_eq!(completed.text.as_deref(), Some("body"));
        }
    }
}

#[test]
fn invalid_names_and_ambiguous_or_oversized_bodies_never_enter_the_inbox() {
    let dir = tempfile::tempdir().unwrap();
    let (callbacks, reader) = events();
    let mut config = loopback(dir.path().join("downloads"));
    config.max_upload_bytes = MAX_TEXT as u64 + 20;
    let (_server, endpoint) = start(config, callbacks);
    for name in [
        "",
        ".",
        "..",
        "../escape",
        "/escape",
        "dir/name",
        "C:drive",
        "a\\b",
        "a\nb",
        "a\0b",
    ] {
        let headers = file_headers(name, 1);
        for body in [b"x".as_slice(), b""] {
            assert_eq!(endpoint.post("/upload", &headers, body).status, 400);
        }
    }
    for (headers, status) in [
        ("", 411),
        ("Content-Length: -1\r\n", 400),
        ("Content-Length: +1\r\n", 400),
        ("Content-Length: 0\r\nContent-Length: 0\r\n", 400),
        ("Content-Length: 0\r\nTransfer-Encoding: chunked\r\n", 400),
        ("Transfer-Encoding: chunked\r\n", 400),
        ("Content-Length: 0\r\nX-Crowbar-Filename: other\r\n", 400),
        ("Content-Length: 18446744073709551616\r\n", 400),
        ("Content-Length: 18446744073709551615\r\n", 413),
    ] {
        let fields = format!("X-Crowbar-Filename: file\r\n{headers}");
        assert_eq!(endpoint.post("/upload", &fields, &[]).status, status);
    }
    assert_eq!(endpoint.post("/upload", "Content-Length: 0\r\n", &[]).status, 400);
    assert_eq!(
        endpoint
            .post("/upload", "Content-Length: 0\r\nX-Crowbar-Filename: %ff\r\n", &[])
            .status,
        400
    );
    assert_eq!(endpoint.text(&[]).status, 400);
    assert_eq!(
        endpoint
            .post("/text", &format!("Content-Length: {}\r\n", MAX_TEXT + 1), &[])
            .status,
        413
    );
    assert_eq!(fs::read_dir(dir.path().join("downloads")).unwrap().count(), 0);
    assert!(!dir.path().join("escape").exists());
    assert!(reader.try_recv().is_err());
}

#[test]
fn truncated_files_and_text_and_invalid_utf8_report_failure_with_the_original_id() {
    let dir = tempfile::tempdir().unwrap();
    let (callbacks, reader) = events();
    let (_server, endpoint) = start(loopback(dir.path()), callbacks);
    let length = 4;
    let headers = file_headers("file", length);
    for (route, data) in [("/upload", b"cut".as_slice()), ("/text", b"cut"), ("/text", b"bad\xff")] {
        let stream = endpoint.send("POST", &endpoint.target(route), &headers, data);
        if data.len() < length {
            stream.shutdown(Shutdown::Write).unwrap();
        }
        assert_eq!(Response::read(stream).status, 400);
        let Event::Progress(started) = reader.recv_timeout(WAIT).unwrap() else {
            panic!("Expected progress")
        };
        loop {
            match reader.recv_timeout(WAIT).unwrap() {
                Event::Progress(item) => assert!(item.id == started.id),
                Event::Completed(_) => panic!("Incomplete item was delivered"),
                Event::Failed(failure) => {
                    assert_eq!(failure.id, started.id);
                    assert!(failure.message.contains(&started.name));
                    assert!(!failure.message.contains(&endpoint.token));
                    break;
                }
            }
        }
    }
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[test]
fn an_idle_preconnection_does_not_block_another_upload_or_download() {
    let (server, endpoint, dir) = fixture();
    let _preconnect = endpoint.connect();
    assert_eq!(endpoint.file("normal", b"body").status, 201);
    let shared = server.stage_file(dir.path().join("normal")).unwrap();
    assert_eq!(endpoint.get(&format!("/download/{}", shared.id)).body, b"body");
    assert_eq!(endpoint.text(b"done").status, 201);
}

#[test]
fn the_connection_limit_refuses_excess_guests_then_reclaims_the_slot() {
    let dir = tempfile::tempdir().unwrap();
    let mut config = loopback(dir.path());
    config.max_connections = 1;
    let (_server, endpoint) = start(config, BrowserDropCallbacks::default());
    let held = endpoint.connect();
    assert_eq!(in_time(|| endpoint.request("GET", "/wrong", "", &[]).status), 404);
    let split = || {
        let mut split = endpoint.connect();
        let _ = write!(split, "GET {} HTTP/1.1\r\n", endpoint.target("/state"));
        thread::sleep(Duration::from_millis(20));
        let _ = split.write_all(b"Host: localhost\r\n\r\n");
        Response::read(split).status
    };
    assert_eq!(in_time(split), 503);
    assert_eq!(in_time(|| endpoint.get("").status), 503);
    drop(held);
    assert_eq!(wait_for_slot(&endpoint, "/state"), 200);
}

fn in_time(ask: impl Fn() -> u16) -> u16 {
    (0..20).map(|_| ask()).find(|status| *status != 400).unwrap_or(400)
}

fn wait_for_slot(endpoint: &Endpoint, route: &str) -> u16 {
    let start = Instant::now();
    loop {
        let status = endpoint.get(route).status;
        if !matches!(status, 400 | 503) {
            return status;
        }
        assert!(start.elapsed() < WAIT, "Worker did not exit");
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn preconnections_and_refused_requests_leave_the_session_clock_untouched() {
    let (server, endpoint, _dir) = fixture();
    let activity = || server.session.live().as_ref().unwrap().last_activity;
    let before = activity();
    let _preconnect = endpoint.connect();
    assert_eq!(endpoint.request("GET", "/wrong", "", &[]).status, 404);
    assert_eq!(endpoint.get("/download/missing").status, 404);
    assert_eq!(endpoint.file("../outside", b"no").status, 400);
    assert_eq!(activity(), before);
    assert_eq!(endpoint.get("").status, 200);
    assert!(activity() > before);
}

#[test]
fn idle_expiry_closes_a_stalled_connection_and_releases_the_listener_without_a_status_query() {
    let dir = tempfile::tempdir().unwrap();
    for idle in [250, 2_000, 8_000].map(Duration::from_millis) {
        let mut config = loopback(dir.path());
        config.idle_timeout = idle;
        let (server, endpoint) = start(config, BrowserDropCallbacks::default());
        let Ok(mut held) = TcpStream::connect(endpoint.address) else {
            continue;
        };
        held.set_read_timeout(Some(idle + WAIT)).unwrap();
        if held.write_all(b"GET /").is_err() {
            continue;
        }
        match held.read(&mut [0]) {
            Ok(0) => {}
            Err(error) if error.kind() == io::ErrorKind::ConnectionReset => continue,
            other => panic!("{other:?}"),
        }
        assert!(TcpStream::connect(endpoint.address).is_err());
        assert!(!server.is_active());
        return;
    }
    panic!("every session expired before a guest could connect");
}

#[test]
fn stopping_or_dropping_the_server_closes_the_port_and_forgets_every_file() {
    let (mut server, endpoint, dir) = fixture();
    let source = dir.path().join("file");
    fs::write(&source, b"ready").unwrap();
    server.stage_file(&source).unwrap();
    server.stop();
    assert!(TcpStream::connect(endpoint.address).is_err());
    assert_eq!(server.staged_count(), 0);
    assert!(server.stage_file(source).is_err());
    assert!(!server.is_active());
    let (server, endpoint, _dir) = fixture();
    drop(server);
    assert!(TcpStream::connect(endpoint.address).is_err());
}

#[test]
fn stop_interrupts_an_upload_before_publication_and_delivers_one_failure() {
    let dir = tempfile::tempdir().unwrap();
    let (callbacks, reader) = events();
    let (mut server, endpoint) = start(loopback(dir.path()), callbacks);
    let mut held = endpoint.connect();
    write!(
        held,
        "POST {} HTTP/1.1\r\nHost: localhost\r\nX-Crowbar-Filename: photo\r\nContent-Length: 1000\r\n\r\nstart",
        endpoint.target("/upload")
    )
    .unwrap();
    let progress = loop {
        let Event::Progress(item) = reader.recv_timeout(WAIT).unwrap() else {
            panic!("Expected progress")
        };
        if item.received > 0 {
            break item;
        }
    };
    let names: Vec<_> = fs::read_dir(dir.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(names.len(), 1);
    assert!(names[0].to_str().unwrap().ends_with(".partial"));
    let before = Instant::now();
    server.stop();
    server.stop();
    assert!(before.elapsed() < Duration::from_secs(10));
    assert!(TcpStream::connect(endpoint.address).is_err());
    let Event::Failed(failure) = reader.recv_timeout(WAIT).unwrap() else {
        panic!("Expected interruption")
    };
    assert!(failure.id == progress.id);
    assert!(reader.try_recv().is_err());
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[test]
fn unstage_interrupts_a_blocked_write_without_waiting_for_the_guest_to_read() {
    let dir = tempfile::tempdir().unwrap();
    let mut config = loopback(dir.path());
    config.max_connections = 1;
    let (server, endpoint) = start(config, BrowserDropCallbacks::default());
    let large = dir.path().join("large");
    File::create(&large).unwrap().set_len(128 * 1024 * 1024).unwrap();
    let item = server.stage_file(&large).unwrap();
    let mut held = BufReader::new(endpoint.connect());
    let route = format!("/download/{}", item.id);
    write!(
        held.get_mut(),
        "GET {} HTTP/1.1\r\nHost: localhost\r\n\r\n",
        endpoint.target(&route)
    )
    .unwrap();
    let mut line = String::new();
    held.read_line(&mut line).unwrap();
    assert!(line.starts_with("HTTP/1.1 200"));
    while line != "\r\n" {
        line.clear();
        assert_ne!(held.read_line(&mut line).unwrap(), 0);
    }
    assert!(server.unstage_file(&item.id));
    assert_eq!(wait_for_slot(&endpoint, &route), 404);
    assert!(io::copy(&mut held, &mut io::sink()).unwrap() < item.length);
}

#[test]
fn ipv6_urls_use_socket_address_brackets_and_wildcard_listeners_are_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let mut config = loopback(dir.path());
    config.address = IpAddr::from([0; 4]);
    assert!(config.validate().is_err());
    let config = BrowserDropConfig::new(std::net::Ipv6Addr::LOCALHOST.into(), dir.path());
    let server = match BrowserDropServer::start(config, BrowserDropCallbacks::default()) {
        Ok(server) => server,
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::AddrNotAvailable | io::ErrorKind::Unsupported
            ) =>
        {
            return;
        }
        Err(error) => panic!("Could not start IPv6 loopback session: {error}"),
    };
    assert!(server.url().starts_with("http://[::1]:"));
    assert_eq!(Endpoint::new(&server).get("").status, 200);
}

#[test]
fn continue_is_only_sent_after_the_token_name_and_length_are_accepted() {
    let (_server, endpoint, dir) = fixture();
    let headers = format!("Expect: 100-continue\r\n{}", file_headers("data", 4));
    let mut stream = endpoint.send("POST", &endpoint.target("/upload"), &headers, &[]);
    let mut interim = [0u8; 25];
    stream.read_exact(&mut interim).unwrap();
    assert_eq!(&interim, b"HTTP/1.1 100 Continue\r\n\r\n");
    stream.write_all(b"four").unwrap();
    assert_eq!(Response::read(stream).status, 201);
    assert_eq!(fs::read(dir.path().join("data")).unwrap(), b"four");
    let expect = "Expect: 100-continue\r\nContent-Length: 4\r\nX-Crowbar-Filename: ../file\r\n";
    assert_eq!(endpoint.post("/upload", expect, &[]).status, 400);
    assert_eq!(endpoint.request("POST", "/wrong/upload", expect, &[]).status, 404);
}
