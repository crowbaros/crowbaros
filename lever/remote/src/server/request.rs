// SPDX-License-Identifier: MIT

use crate::{Auth, Error, Error::BadRequest, Outcome, Request};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use crowbar_protocol::remote::routes;
use smol::prelude::*;
use std::{collections::BTreeMap, net::IpAddr};

const MAX_HEAD: usize = 16 * 1024;
const MAX_BODY: usize = 1024 * 1024;
const MAX_HEADERS: usize = 64;

pub(super) struct Incoming {
    method: String,
    target: String,
    authority: String,
    authorization: Option<String>,
    dpop: String,
    accept: Option<String>,
    body: Vec<u8>,
}

impl Incoming {
    pub(super) fn authorize(self, peer: IpAddr, auth: &mut Auth, now: u64) -> Result<(Outcome, Option<String>), Error> {
        let request = Request {
            peer,
            scheme: "https",
            authority: &self.authority,
            method: &self.method,
            target: &self.target,
            authorization: self.authorization.as_deref(),
            dpop: &self.dpop,
            body: &self.body,
        };
        Ok((auth.handle(request, now)?, self.accept))
    }
}

pub(super) async fn read(stream: &mut (impl AsyncRead + Unpin)) -> Result<Incoming, Error> {
    let mut bytes = vec![0u8; MAX_HEAD];
    let mut used = 0;
    let end = loop {
        if used == MAX_HEAD {
            return Err(BadRequest);
        }
        let n = stream.read(&mut bytes[used..]).await.map_err(|_| BadRequest)?;
        if n == 0 {
            return Err(BadRequest);
        }
        let start = used.saturating_sub(3);
        used += n;
        if let Some(offset) = bytes[start..used].windows(4).position(|part| part == b"\r\n\r\n") {
            break start + offset + 4;
        }
    };
    let mut request = head(&bytes[..end])?;
    let received = used - end;
    if received > request.body.len() {
        return Err(BadRequest);
    }
    request.body[..received].copy_from_slice(&bytes[end..used]);
    stream
        .read_exact(&mut request.body[received..])
        .await
        .map_err(|_| BadRequest)?;
    Ok(request)
}

type Headers<'a> = BTreeMap<String, &'a str>;

fn head(bytes: &[u8]) -> Result<Incoming, Error> {
    if bytes
        .split_inclusive(|byte| *byte == b'\n')
        .any(|line| !line.ends_with(b"\r\n"))
    {
        return Err(BadRequest);
    }
    let mut fields = [httparse::EMPTY_HEADER; MAX_HEADERS];
    let mut request = httparse::Request::new(&mut fields);
    if request.parse(bytes) != Ok(httparse::Status::Complete(bytes.len())) || request.version != Some(1) {
        return Err(BadRequest);
    }
    let method = request.method.ok_or(BadRequest)?;
    let target = request.path.ok_or(BadRequest)?;
    let mut headers = Headers::new();
    for field in &*request.headers {
        let value = str::from_utf8(field.value).map_err(|_| BadRequest)?;
        if headers.insert(field.name.to_ascii_lowercase(), value).is_some() {
            return Err(BadRequest);
        }
    }
    if headers.contains_key("transfer-encoding") || headers.contains_key("content-encoding") {
        return Err(BadRequest);
    }
    let authority = headers.get("host").ok_or(Error::Unauthorized)?;
    if headers.get("x-forwarded-host") != Some(authority)
        || headers.get("x-forwarded-proto") != Some(&"https")
        || headers.contains_key("tailscale-funnel-request")
    {
        return Err(Error::Unauthorized);
    }
    let length = headers.get("content-length").copied().unwrap_or("0");
    if !length.bytes().all(|b| b.is_ascii_digit()) {
        return Err(BadRequest);
    }
    let length = length.parse::<usize>().map_err(|_| BadRequest)?;
    if length > MAX_BODY {
        return Err(BadRequest);
    }
    let accept = if target == routes::STREAM {
        Some(upgrade(&headers)?)
    } else {
        if headers.contains_key("upgrade") {
            return Err(BadRequest);
        }
        None
    };
    Ok(Incoming {
        method: method.to_owned(),
        target: target.to_owned(),
        authority: (*authority).to_owned(),
        authorization: headers.get("authorization").map(|value| (*value).to_owned()),
        dpop: (*headers.get("dpop").ok_or(Error::Unauthorized)?).to_owned(),
        accept,
        body: vec![0; length],
    })
}

fn upgrade(headers: &Headers<'_>) -> Result<String, Error> {
    let connection = headers.get("connection").ok_or(BadRequest)?;
    let key = headers.get("sec-websocket-key").ok_or(BadRequest)?;
    if !connection
        .split(',')
        .any(|part| part.trim().eq_ignore_ascii_case("upgrade"))
        || !headers
            .get("upgrade")
            .is_some_and(|value| value.eq_ignore_ascii_case("websocket"))
        || headers.get("sec-websocket-version") != Some(&"13")
        || !STANDARD.decode(key).is_ok_and(|nonce| nonce.len() == 16)
    {
        return Err(BadRequest);
    }
    let mut hash = sha1_smol::Sha1::new();
    hash.update(key.as_bytes());
    hash.update(b"258EAFA5-E914-47DA-95CA-C5AB0DC85B11");
    Ok(STANDARD.encode(hash.digest().bytes()))
}
