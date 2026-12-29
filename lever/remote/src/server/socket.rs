// SPDX-License-Identifier: MIT

use super::{Host, IO_TIMEOUT, output::Output};
use crate::Connection;
use async_tungstenite::{
    WebSocketStream,
    tungstenite::{
        Message,
        protocol::{Role, WebSocketConfig},
    },
};
use crowbar_protocol::remote::Cursor;
use smol::{future, net::TcpStream, prelude::*};
use std::sync::Arc;

const MAX_RESUME: usize = 4096;

pub(super) async fn serve(host: &Host, stream: TcpStream, connection: Connection, accept: String) {
    let connection = Arc::new(connection);
    future::or(connection.closed(), async {
        let _ = session(host, stream, &connection, accept).await;
    })
    .await;
}

enum Step {
    Client(Message),
    Deliver(Cursor, Arc<str>),
    Wake,
}

async fn session(host: &Host, stream: TcpStream, connection: &Arc<Connection>, accept: String) -> Option<()> {
    let head = format!(
        "HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Accept: {accept}\r\n\r\n"
    );
    let mut stream = Output::new(stream, IO_TIMEOUT);
    stream.write_all(head.as_bytes()).await.ok()?;
    let config = WebSocketConfig::default()
        .read_buffer_size(MAX_RESUME)
        .max_frame_size(Some(MAX_RESUME))
        .max_message_size(Some(MAX_RESUME));
    let mut socket = WebSocketStream::from_raw_socket(stream, Role::Server, Some(config)).await;
    let wakeups = host.feed.subscribe();
    let mut after = None;
    let mut subscribed = false;
    let mut deadline = smol::Timer::after(IO_TIMEOUT);
    loop {
        let input = async { Some(Step::Client(socket.next().await?.ok()?)) };
        let output = async {
            if !subscribed {
                (&mut deadline).await;
                return None;
            }
            if let Some((cursor, json)) = host.feed.next(after.as_ref(), connection.features) {
                return Some(Step::Deliver(cursor, json));
            }
            wakeups.recv().await.ok()?;
            Some(Step::Wake)
        };
        match future::race(input, output).await? {
            Step::Client(Message::Text(body)) => {
                let live = Arc::clone(connection);
                let resume = host
                    .check(move |auth, now| auth.subscribe(&live, body.as_bytes(), now))
                    .await
                    .ok()?;
                after = resume.after;
                subscribed = true;
            }
            Step::Client(Message::Ping(_) | Message::Pong(_)) | Step::Wake => {}
            Step::Client(_) => {
                let _ = socket.close(None).await;
                return None;
            }
            Step::Deliver(cursor, json) => {
                if connection.is_closed() {
                    return None;
                }
                socket.send(Message::text(json.as_ref())).await.ok()?;
                after = Some(cursor);
            }
        }
        future::yield_now().await;
    }
}
