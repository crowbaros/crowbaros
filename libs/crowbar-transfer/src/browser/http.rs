// SPDX-License-Identifier: MIT

use super::{Session, upload};
use crate::sanitize_relative_path;
use crowbar_protocol::transfer::MAX_TEXT;
use percent_encoding::{NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};
use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::os::unix::fs::FileExt;
use std::path::Path;
use std::time::{Duration, Instant};

const PAGE: &[u8] = include_bytes!("page.html");
const MAX_HEAD: usize = 16 * 1024;
const IO_TIMEOUT: Duration = Duration::from_secs(20);
const HEADER_TIMEOUT: Duration = Duration::from_secs(10);
const PLAIN: &str = "text/plain; charset=utf-8";
const MISSING: &str = "404 Not Found";
const BAD: &str = "400 Bad Request";
const OK: &str = "200 OK";
const POLICY: &str = "Cache-Control: no-store\r\n\
    Referrer-Policy: no-referrer\r\n\
    X-Content-Type-Options: nosniff\r\n\
    Content-Security-Policy: default-src 'none'; base-uri 'none'; frame-ancestors 'none'; form-action 'none'; \
    img-src data:; connect-src 'self'; script-src 'unsafe-inline'; style-src 'unsafe-inline'\r\n";

pub(super) fn serve(stream: TcpStream, session: &Session, busy: bool) {
    if let Ok(_watch) = session.connections.watch(&stream) {
        let _ = respond(&stream, session, busy);
        let _ = stream.shutdown(Shutdown::Write);
    }
}

fn reply(mut stream: &TcpStream, status: &str, kind: &str, body: &[u8]) -> io::Result<()> {
    let size = body.len();
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {size}\r\n{POLICY}Connection: close\r\n\r\n"
    );
    stream.write_all(head.as_bytes())?;
    stream.write_all(body)
}

fn read_head<'a>(mut stream: &TcpStream, buffer: &'a mut [u8], timeout: Duration) -> io::Result<(&'a [u8], &'a [u8])> {
    let start = Instant::now();
    let mut used = 0usize;
    while used < buffer.len() {
        let remaining = timeout.saturating_sub(start.elapsed());
        if remaining.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        stream.set_read_timeout(Some(remaining))?;
        let count = stream.read(&mut buffer[used..])?;
        if count == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        let from = used.saturating_sub(3);
        used += count;
        if let Some(end) = buffer[from..used].windows(4).position(|bytes| bytes == b"\r\n\r\n") {
            return Ok(buffer[..used].split_at(from + end + 4));
        }
    }
    Err(io::ErrorKind::InvalidData.into())
}

#[derive(Default)]
struct Headers<'a> {
    length: Option<u64>,
    filename: Option<&'a str>,
    expect_continue: bool,
}

impl<'a> Headers<'a> {
    fn parse(headers: &[httparse::Header<'a>]) -> Option<Self> {
        let mut result = Self::default();
        for header in headers {
            if header.name.eq_ignore_ascii_case("Content-Length") {
                if result.length.is_some() || !header.value.iter().all(u8::is_ascii_digit) {
                    return None;
                }
                result.length = Some(std::str::from_utf8(header.value).ok()?.parse().ok()?);
            } else if header.name.eq_ignore_ascii_case("X-Crowbar-Filename") {
                if result.filename.is_some() {
                    return None;
                }
                result.filename = Some(std::str::from_utf8(header.value).ok()?);
            } else if header.name.eq_ignore_ascii_case("Expect") {
                if result.expect_continue || !header.value.eq_ignore_ascii_case(b"100-continue") {
                    return None;
                }
                result.expect_continue = true;
            } else if header.name.eq_ignore_ascii_case("Transfer-Encoding") {
                return None;
            }
        }
        Some(result)
    }
}

fn filename(encoded: &str) -> Option<String> {
    let name = percent_decode_str(encoded).decode_utf8().ok()?;
    if name.contains('/') || sanitize_relative_path(Path::new(name.as_ref())).is_err() {
        return None;
    }
    Some(name.into_owned())
}

fn respond(mut stream: &TcpStream, session: &Session, busy: bool) -> io::Result<()> {
    let timeout = if busy {
        session
            .remaining()
            .ok_or_else(super::stopped)?
            .min(Duration::from_millis(250))
    } else {
        HEADER_TIMEOUT
    };
    stream.set_write_timeout(Some(if busy { timeout } else { IO_TIMEOUT }))?;
    let mut buffer = [0; MAX_HEAD];
    let Ok((head, prefix)) = read_head(stream, &mut buffer, timeout) else {
        return reply(stream, BAD, PLAIN, b"Invalid request.");
    };
    let mut headers = [httparse::EMPTY_HEADER; 64];
    let mut request = httparse::Request::new(&mut headers);
    if !matches!(request.parse(head), Ok(httparse::Status::Complete(length)) if length == head.len()) {
        return reply(stream, BAD, PLAIN, b"Invalid request.");
    }
    let Some(route) = request
        .path
        .and_then(|path| path.strip_prefix('/'))
        .and_then(|path| path.strip_prefix(&session.token))
        .filter(|path| path.is_empty() || path.starts_with('/'))
    else {
        return reply(stream, MISSING, PLAIN, b"Not found.");
    };
    if busy {
        return reply(stream, "503 Service Unavailable", PLAIN, b"Try again in a moment.");
    }
    let Some(fields) = Headers::parse(request.headers) else {
        return reply(stream, BAD, PLAIN, b"Invalid request.");
    };
    match (request.method, route) {
        (Some("GET"), "") => {
            session.touch()?;
            reply(stream, OK, "text/html; charset=utf-8", PAGE)
        }
        (Some("GET"), "/state") => {
            session.touch()?;
            let listing = serde_json::json!({
                "files": session.files(),
                "max_text_bytes": MAX_TEXT,
                "max_upload_bytes": session.config.max_upload_bytes,
            });
            reply(stream, OK, "application/json", &serde_json::to_vec(&listing)?)
        }
        (Some("GET"), path) if path.starts_with("/download/") => download(stream, session, &path["/download/".len()..]),
        (Some("POST"), "/upload" | "/text") => {
            let Some(length) = fields.length else {
                return reply(stream, "411 Length Required", PLAIN, b"Missing content length.");
            };
            if length > session.config.max_upload_bytes || (route == "/text" && length > MAX_TEXT as u64) {
                return reply(stream, "413 Payload Too Large", PLAIN, b"Item is too large.");
            }
            let file = if route == "/upload" {
                let Some(name) = fields.filename.and_then(filename) else {
                    return reply(stream, BAD, PLAIN, b"Choose a valid file name.");
                };
                Some(name)
            } else if length == 0 {
                return reply(stream, BAD, PLAIN, b"Enter some text.");
            } else {
                None
            };
            if fields.expect_continue {
                stream.write_all(b"HTTP/1.1 100 Continue\r\n\r\n")?;
            }
            stream.set_read_timeout(Some(IO_TIMEOUT))?;
            match upload::receive(session, file.as_deref(), length, prefix.chain(stream)) {
                Ok(()) => reply(stream, "201 Created", PLAIN, b""),
                Err(_) => reply(stream, BAD, PLAIN, b"Could not receive this item."),
            }
        }
        _ => reply(stream, MISSING, PLAIN, b"Not found."),
    }
}

fn disposition(name: &str) -> String {
    let fallback: String = name
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.' | ' ') {
                ch
            } else {
                '_'
            }
        })
        .collect();
    let encoded = utf8_percent_encode(name, NON_ALPHANUMERIC);
    format!("attachment; filename=\"{fallback}\"; filename*=UTF-8''{encoded}")
}

fn download(mut stream: &TcpStream, session: &Session, id: &str) -> io::Result<()> {
    let Some(file) = session.file(id) else {
        return reply(stream, MISSING, PLAIN, b"Not found.");
    };
    let _watch = file.downloads.watch(stream)?;
    session.touch()?;
    let length = file.info.length;
    let disposition = disposition(&file.info.name);
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {length}\r\n\
        Content-Disposition: {disposition}\r\n{POLICY}Connection: close\r\n\r\n"
    );
    stream.write_all(head.as_bytes())?;
    let mut offset = 0;
    let mut buffer = [0; 64 * 1024];
    while offset < length {
        let limit = (length - offset).min(buffer.len() as u64) as usize;
        let read = file.file.read_at(&mut buffer[..limit], offset)?;
        if read == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        stream.write_all(&buffer[..read])?;
        offset += read as u64;
        session.touch()?;
    }
    Ok(())
}
