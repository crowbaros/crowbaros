// SPDX-License-Identifier: MIT

use super::*;
use smol::io::Cursor;

const HOST: &str = "Host: example.org\r\nX-Forwarded-Host: example.org\r\nX-Forwarded-Proto: https\r\n";
const HANDSHAKE: &str = "Connection: keep-alive, Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n";

fn parse(wire: &str) -> Result<request::Incoming, Error> {
    smol::block_on(request::read(&mut Cursor::new(wire.as_bytes())))
}

#[test]
fn only_ipv4_localhost_listens() {
    let listener = bind(0).unwrap();
    assert_eq!(listener.local_addr().unwrap().ip(), Ipv4Addr::LOCALHOST);
}

#[test]
fn a_request_can_split_at_every_header_or_body_byte() {
    let wire = format!("POST /api/v1/lever/request HTTP/1.1\r\n{HOST}DPoP: proof\r\nContent-Length: 2\r\n\r\n{{}}");
    for index in 0..=wire.len() {
        let (first, last) = wire.as_bytes().split_at(index);
        let mut stream = Cursor::new(first).chain(Cursor::new(last));
        assert!(smol::block_on(request::read(&mut stream)).is_ok());
    }
}

#[test]
fn ambiguous_headers_and_lengths_never_reach_authorization() {
    for extra in [
        "aUtHoRiZaTiOn: another",
        "DpOp: second",
        "hOSt: example.org",
        "x-forwarded-proto: https",
        "Content-Length: 2",
        "Transfer-Encoding: chunked",
        "Content-Encoding: gzip",
        "First: one\nSecond: two",
    ] {
        assert!(parse(&format!(
            "POST /api/v1/lever/request HTTP/1.1\r\n{HOST}DPoP: proof\r\nAuthorization: DPoP token\r\nContent-Length: 2\r\n{extra}\r\n\r\n{{}}"
        )).is_err());
    }
    for length in ["+2", "2, 2", "-1", "1", "3", "1048577", "18446744073709551616"] {
        assert!(
            parse(&format!(
                "POST /api/v1/auth/exchange HTTP/1.1\r\n{HOST}DPoP: proof\r\nContent-Length: {length}\r\n\r\n{{}}"
            ))
            .is_err()
        );
    }
}

#[test]
fn proxy_metadata_must_be_complete_and_consistent() {
    let wire = format!("POST /api/v1/auth/renew HTTP/1.1\r\n{HOST}DPoP: proof\r\n\r\n");
    assert!(parse(&wire).is_ok());
    for invalid in [
        wire.replace("X-Forwarded-Host: example.org\r\n", ""),
        wire.replace("X-Forwarded-Host: example.org", "X-Forwarded-Host: other.example.org"),
        wire.replace("Proto: https", "Proto: http"),
        wire.replace("Proto: https", "Proto: https\r\nTailscale-Funnel-Request: ?1"),
        wire.replace("Proto: https", "Proto: https, http"),
        wire.replace("DPoP: proof\r\n", ""),
    ] {
        assert!(matches!(parse(&invalid), Err(Error::Unauthorized)));
    }
}

#[test]
fn only_a_valid_websocket_upgrade_can_spend_a_ticket() {
    let wire = format!("GET /ws/v1 HTTP/1.1\r\n{HOST}{HANDSHAKE}DPoP: proof\r\n\r\n");
    assert!(parse(&wire).is_ok());
    for invalid in [
        wire.replace("keep-alive, Upgrade", "keep-alive"),
        wire.replace("websocket", "another"),
        wire.replace("Version: 13", "Version: 12"),
        wire.replace("dGhlIHNhbXBsZSBub25jZQ==", "YQ=="),
        wire.replace("GET /ws/v1", "GET /ws/v1?token=example"),
    ] {
        assert!(matches!(parse(&invalid), Err(Error::BadRequest)));
    }
}

#[test]
fn revocation_cuts_off_a_quiet_socket_and_the_socket_accepts_no_mutations() {
    use crate::{bridge, stream::Stream, tests::live_connection};
    use async_tungstenite::{
        WebSocketStream,
        tungstenite::{Message, protocol::Role},
    };
    use crowbar_protocol::remote::{Frame, decode, lever::Snapshot};
    use smol::net::TcpListener;

    let directory = tempfile::tempdir().unwrap();
    let mut auth = Auth::open(&directory.path().join("auth"), "https://example.org", "Desktop".into()).unwrap();
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
    let revoked = live_connection(&mut auth, now);
    let malformed = live_connection(&mut auth, now);
    let mut stream = Stream::new().unwrap();
    stream
        .reset(Snapshot {
            projects: vec![],
            threads: vec![],
            turns: vec![],
        })
        .unwrap();
    let bridge = bridge::start(directory.path().join("absent"), Stream::new().unwrap()).unwrap();

    thread::scope(|scope| {
        let (checks, work) = mpsc::sync_channel(MAX_CLIENTS);
        scope.spawn(move || authorize(Arc::new(Mutex::new(auth)), work));
        let host = Host {
            checks,
            bridge,
            feed: stream.feed(),
            streams: Semaphore::new(MAX_STREAMS),
        };
        for ((connection, id), body) in [(revoked, "{}"), (malformed, r#"{"type":"send"}"#)] {
            let listener = TcpListener::try_from(bind(0).unwrap()).unwrap();
            let address = listener.local_addr().unwrap();
            let server = async {
                let (tcp, _) = listener.accept().await.unwrap();
                socket::serve(&host, tcp, connection, "accept".into()).await;
            };
            let client = async {
                let mut tcp = TcpStream::connect(address).await.unwrap();
                let mut response = Vec::new();
                while !response.ends_with(b"\r\n\r\n") {
                    let mut byte = [0];
                    tcp.read_exact(&mut byte).await.unwrap();
                    response.push(byte[0]);
                }
                assert!(response.starts_with(b"HTTP/1.1 101 "));
                let mut client = WebSocketStream::from_raw_socket(tcp, Role::Client, None).await;
                client.send(Message::text(body)).await.unwrap();
                if body == "{}" {
                    let frame = client.next().await.unwrap().unwrap();
                    assert!(matches!(
                        decode::<Frame>(&frame.into_data()).unwrap(),
                        Frame::Resync { .. }
                    ));
                    assert!(host.check(move |auth, _| auth.revoke(&id)).await.unwrap());
                }
                assert_eq!(client.get_mut().read(&mut [0]).await.unwrap(), 0);
            };
            smol::block_on(within(future::zip(server, client))).expect("WebSocket failed to close");
        }
    });
}
