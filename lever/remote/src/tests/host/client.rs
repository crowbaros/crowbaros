// SPDX-License-Identifier: MIT

use super::*;
use async_tungstenite::tungstenite::{
    Error, Message,
    protocol::{Role, WebSocket},
};
use crowbar_protocol::remote::{Frame, Resume};
use std::{
    io::{Read, Write},
    net::{SocketAddr, TcpStream},
    time::{SystemTime, UNIX_EPOCH},
};

pub(crate) fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs()
}

pub(crate) struct Phone {
    address: SocketAddr,
    key: Key,
    token: Secret,
}

impl Phone {
    pub(crate) fn pair(address: SocketAddr, grant: PairingGrant) -> Self {
        let mut phone = Self {
            address,
            key: Key::new(),
            token: String::new().into(),
        };
        let request = ExchangeRequest {
            device_name: "Phone".into(),
            grant: grant.grant,
            scopes: grant.scopes,
        };
        let response = phone.call(routes::EXCHANGE, &serde_json::to_vec(&request).unwrap(), 200);
        phone.token = decode::<Session>(&response).unwrap().access_token;
        phone
    }

    fn send(&self, route: &str, token: Option<&str>, body: &[u8], expect: u16) -> TcpStream {
        let mut socket = TcpStream::connect_timeout(&self.address, TIMEOUT).unwrap();
        socket.set_read_timeout(Some(TIMEOUT)).unwrap();
        socket.set_write_timeout(Some(TIMEOUT)).unwrap();
        let upgrade = route == routes::STREAM;
        let method = if upgrade { "GET" } else { "POST" };
        let proof = self
            .key
            .sign(method, &format!("{ORIGIN}{route}"), token, now(), &random().unwrap());
        let mut head = format!(
            "{method} {route} HTTP/1.1\r\nHost: example.org\r\nX-Forwarded-Host: example.org\r\nX-Forwarded-Proto: https\r\nDPoP: {proof}\r\n"
        );
        if let Some(token) = token {
            use std::fmt::Write;
            write!(head, "Authorization: DPoP {token}\r\n").unwrap();
        }
        if upgrade {
            head.push_str("Upgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n");
        }
        write!(socket, "{head}Content-Length: {}\r\n\r\n", body.len()).unwrap();
        socket.write_all(body).unwrap();
        let mut header = Vec::new();
        while !header.ends_with(b"\r\n\r\n") {
            let mut byte = [0];
            socket.read_exact(&mut byte).unwrap();
            header.push(byte[0]);
        }
        let header = String::from_utf8(header).unwrap();
        assert!(
            header.starts_with(&format!("HTTP/1.1 {expect} ")),
            "{route} expected {expect}, received {header}"
        );
        if upgrade {
            assert!(header.contains("Sec-WebSocket-Accept: s3pPLMBiTxaQ9kYGzzhZRbK+xOo="));
        }
        socket
    }

    fn call(&self, route: &str, body: &[u8], status: u16) -> Vec<u8> {
        let token = (route != routes::EXCHANGE).then_some(self.token.as_str());
        let mut response = Vec::new();
        self.send(route, token, body, status)
            .read_to_end(&mut response)
            .unwrap();
        response
    }

    pub(crate) fn lever(&self, request: Value) -> Value {
        let bytes = self.call(routes::LEVER, &serde_json::to_vec(&request).unwrap(), 200);
        serde_json::to_value(decode::<crowbar_protocol::remote::lever::Reply>(&bytes).unwrap()).unwrap()
    }

    pub(crate) fn unauthenticated(&self, request: Value) {
        let mut socket = self.send(routes::LEVER, None, &serde_json::to_vec(&request).unwrap(), 401);
        let mut body = Vec::new();
        socket.read_to_end(&mut body).unwrap();
        assert!(body.is_empty());
    }

    pub(crate) fn negotiate(&self, request: Value) -> Value {
        serde_json::from_slice(&self.call(routes::NEGOTIATE, request.to_string().as_bytes(), 200)).unwrap()
    }

    pub(crate) fn refused(&self, request: Value, status: u16) {
        assert!(
            self.call(routes::LEVER, &serde_json::to_vec(&request).unwrap(), status)
                .is_empty()
        );
    }

    pub(crate) fn subscribe(&self, after: Option<Cursor>) -> Socket {
        let ticket: Ticket = decode(&self.call(routes::TICKET, &[], 200)).unwrap();
        let stream = self.send(routes::STREAM, Some(ticket.ticket.as_str()), &[], 101);
        let mut ws = WebSocket::from_raw_socket(stream, Role::Client, None);
        ws.send(Message::text(serde_json::to_string(&Resume { after }).unwrap()))
            .unwrap();
        Socket(ws)
    }
}

pub(crate) struct Socket(WebSocket<TcpStream>);

impl Socket {
    pub(crate) fn read(&mut self) -> Frame {
        self.try_read().unwrap()
    }

    pub(crate) fn try_read(&mut self) -> Result<Frame, Error> {
        let text = self.0.read()?.into_text()?;
        Ok(decode(text.as_bytes()).unwrap())
    }

    pub(crate) fn snapshot(&mut self) -> (Cursor, Value) {
        let Frame::Resync { cursor, snapshot } = self.read() else {
            panic!("expected resync")
        };
        (cursor, serde_json::to_value(snapshot).unwrap())
    }
}

impl Socket {
    pub(crate) fn assert_closed(&mut self) {
        match self.0.get_mut().read(&mut [0]) {
            Ok(0) => {}
            Err(error) if error.kind() == std::io::ErrorKind::ConnectionReset => {}
            other => panic!("expected the server to disconnect, got {other:?}"),
        }
    }
}
