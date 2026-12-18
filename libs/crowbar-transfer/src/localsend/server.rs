// SPDX-License-Identifier: MIT

use super::{
    Accepted, CANCEL, Cancellation, FileInfo, INFO, IO_TIMEOUT, Offer, PREPARE, REGISTER, UPLOAD, http, invalid,
    random_id,
};
use crate::{Announcement, Identity, SafeWriter, WriterError, fingerprint, now_seconds};
use crowbar_protocol::transfer::{Event, MAX_EVENT, TransferRecord};
use percent_encoding::percent_decode_str;
use rustls::{ServerConfig, ServerConnection, StreamOwned};
use std::collections::HashMap;
use std::io::{self, BufReader, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const MAX_SESSIONS: usize = 16;
const SESSION_IDLE: Duration = Duration::from_secs(120);

pub trait Inbox {
    fn local(&self) -> Announcement;
    fn register(&self, source: SocketAddr, peer: Announcement, verified: bool);
    fn approve(&self, offer: &TransferRecord, cancel: &Cancellation, connection: &TcpStream) -> Option<PathBuf>;
    fn report(&self, event: Event);
}

pub struct Receiver {
    tls: Arc<ServerConfig>,
    sessions: Mutex<HashMap<String, Session>>,
    waiting: Arc<()>,
}

#[derive(PartialEq, Eq)]
struct Sender {
    ip: IpAddr,
    fingerprint: Option<String>,
}

struct Session {
    sender: Sender,
    cancel: Cancellation,
    record: TransferRecord,
    destination: PathBuf,
    remaining: HashMap<String, (String, FileInfo)>,
    count: usize,
    received: u64,
    last_activity: Instant,
}

type Connection = StreamOwned<ServerConnection, http::Incoming>;
type Answer = Result<Option<Vec<u8>>, u16>;

fn json(value: &impl serde::Serialize) -> Answer {
    serde_json::to_vec(value).map(Some).map_err(|_| 500)
}

impl Receiver {
    pub fn new(identity: &Identity) -> io::Result<Self> {
        Ok(Self {
            tls: Arc::new(identity.server_config().map_err(invalid)?),
            sessions: Mutex::default(),
            waiting: Arc::new(()),
        })
    }

    pub fn serve(&self, socket: TcpStream, inbox: &impl Inbox) -> io::Result<()> {
        let address = socket.peer_addr()?;
        socket.set_write_timeout(Some(IO_TIMEOUT))?;
        let connection = ServerConnection::new(Arc::clone(&self.tls)).map_err(invalid)?;
        let mut stream = BufReader::new(Connection::new(connection, http::Incoming::new(socket)));
        let answer = match http::request(&mut stream) {
            Ok(request) => {
                let certificate = stream
                    .get_ref()
                    .conn
                    .peer_certificates()
                    .and_then(|chain| chain.first())
                    .map(|der| fingerprint(der.as_ref()));
                let sender = Sender {
                    ip: address.ip(),
                    fingerprint: certificate,
                };
                self.route(inbox, &mut stream, address, sender, request)
            }
            Err(_) => Err(400),
        };
        let tls = stream.get_mut();
        match answer {
            Ok(Some(data)) => http::reply(tls, 200, &data)?,
            Ok(None) => http::reply(tls, 204, &[])?,
            Err(code) => http::reply(tls, code, &[])?,
        }
        tls.conn.send_close_notify();
        tls.flush()
    }

    fn route(
        &self,
        inbox: &impl Inbox,
        stream: &mut BufReader<Connection>,
        address: SocketAddr,
        sender: Sender,
        request: http::Request,
    ) -> Answer {
        let (path, query) = request.target.split_once('?').unwrap_or((&request.target, ""));
        if request.expect_continue {
            stream
                .get_mut()
                .write_all(b"HTTP/1.1 100 Continue\r\n\r\n")
                .map_err(|_| 400u16)?;
            stream.get_mut().flush().map_err(|_| 400u16)?;
        }
        match (request.method.as_str(), path) {
            ("GET", INFO) => json(&inbox.local()),
            ("POST", REGISTER) => {
                let data = request.body.collect(stream).map_err(|_| 400u16)?;
                let peer: Announcement = serde_json::from_slice(&data).map_err(|_| 400u16)?;
                peer.validate().map_err(|_| 400u16)?;
                if sender
                    .fingerprint
                    .as_ref()
                    .is_some_and(|pin| !peer.fingerprint.eq_ignore_ascii_case(pin))
                {
                    return Err(403);
                }
                inbox.register(address, peer, sender.fingerprint.is_some());
                json(&inbox.local())
            }
            ("POST", PREPARE) => {
                let data = request.body.collect(stream).map_err(|_| 400u16)?;
                let offer = serde_json::from_slice(&data).map_err(|_| 400u16)?;
                self.prepare(inbox, sender, offer, &stream.get_ref().sock.socket)
            }
            ("POST", UPLOAD) => self.upload(inbox, sender, query, request.body, stream),
            ("POST", CANCEL) => self.cancel(inbox, sender, &parameter(query, "sessionId")?),
            _ => Err(404),
        }
    }

    fn prepare(&self, inbox: &impl Inbox, sender: Sender, offer: Offer, socket: &TcpStream) -> Answer {
        let total_bytes = offer.validate().map_err(|_| 400u16)?;
        if sender
            .fingerprint
            .as_ref()
            .is_some_and(|pin| !pin.eq_ignore_ascii_case(&offer.info.fingerprint))
        {
            return Err(403);
        }
        let text = offer.message().map(str::to_owned);
        if let Some(message) = &text
            && let Some(hash) = offer.files.values().next().and_then(|file| file.sha256.as_deref())
            && !hash.eq_ignore_ascii_case(&fingerprint(message.as_bytes()))
        {
            return Err(422);
        }
        let id = random_id().map_err(|_| 500u16)?;
        let mut record = TransferRecord {
            id: id.clone(),
            sender: offer.info.alias,
            model: offer.info.device_model,
            device_type: offer.info.device_type,
            fingerprint: offer.info.fingerprint.to_ascii_uppercase(),
            verified: sender.fingerprint.is_some(),
            paths: if text.is_none() {
                offer.files.values().map(|file| file.file_name.clone()).collect()
            } else {
                Vec::new()
            },
            text,
            total_bytes,
            timestamp: now_seconds(),
            accepted: false,
        };
        let cancel = Cancellation::default();
        let mut accepted = Accepted {
            session_id: id.clone(),
            files: Default::default(),
        };
        let mut remaining = HashMap::new();
        for (key, file) in offer.files {
            let token = random_id().map_err(|_| 500u16)?;
            accepted.files.insert(key.clone(), token.clone());
            remaining.insert(key, (token, file));
        }
        self.expire(inbox);
        let reservation = {
            let sessions = self.sessions.lock().map_err(|_| 500u16)?;
            if sessions.len() + Arc::strong_count(&self.waiting) > MAX_SESSIONS {
                return Err(429);
            }
            Arc::clone(&self.waiting)
        };
        let Some(destination) = inbox.approve(&record, &cancel, socket) else {
            return Err(403);
        };
        if cancel.is_cancelled() {
            return Err(403);
        }
        record.accepted = true;
        if record.text.is_some() {
            inbox.report(Event::TransferCompleted { transfer: record });
            return Ok(None);
        }
        let expanded = record
            .paths
            .iter()
            .map(|name| destination.join(name).to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        if serde_json::to_vec(&expanded).map_err(|_| 500u16)?.len() > MAX_EVENT / 2 {
            inbox.report(Event::TransferFailed {
                id,
                message: "The destination paths are too long".into(),
            });
            return Err(400);
        }
        record.paths.clear();
        let mut sessions = self.sessions.lock().map_err(|_| 500u16)?;
        drop(reservation);
        sessions.insert(
            id,
            Session {
                sender,
                cancel,
                record,
                destination,
                count: remaining.len(),
                remaining,
                received: 0,
                last_activity: Instant::now(),
            },
        );
        json(&accepted)
    }

    fn upload(
        &self,
        inbox: &impl Inbox,
        sender: Sender,
        query: &str,
        body: http::Body,
        stream: &mut BufReader<Connection>,
    ) -> Answer {
        let id = parameter(query, "sessionId")?;
        let file_id = parameter(query, "fileId")?;
        let token = parameter(query, "token")?;
        let (file, destination, cancel) = {
            let mut sessions = self.sessions.lock().map_err(|_| 500u16)?;
            let session = sessions.get_mut(&id).ok_or(403u16)?;
            let (expected, file) = session.remaining.get(&file_id).ok_or(403u16)?;
            if session.sender != sender || expected != &token || session.cancel.is_cancelled() {
                return Err(403);
            }
            if matches!(body, http::Body::Length(size) if size != file.size) || matches!(body, http::Body::Unspecified)
            {
                return Err(400);
            }
            let (_, file) = session.remaining.remove(&file_id).ok_or(403u16)?;
            session.last_activity = Instant::now();
            (file, session.destination.clone(), session.cancel.clone())
        };
        let _connection = cancel.watch(&stream.get_ref().sock.socket).map_err(|_| 403u16)?;
        stream.get_mut().sock.begin_upload().map_err(|_| 500u16)?;
        let input = body.reader(stream).map_err(|_| 400u16)?;
        let reader = ProgressReader {
            input,
            cancel: &cancel,
            report: |delta| self.progress(inbox, &id, delta),
        };
        let result = SafeWriter::new(destination).and_then(|writer| {
            writer.write_verified(Path::new(&file.file_name), reader, file.size, file.sha256.as_deref())
        });
        let mut sessions = self.sessions.lock().map_err(|_| 500u16)?;
        let session = sessions.get_mut(&id).ok_or(403u16)?;
        match result {
            Ok(path) => {
                session.record.paths.push(path.to_string_lossy().into_owned());
                if session.record.paths.len() == session.count {
                    let mut record = sessions.remove(&id).ok_or(403u16)?.record;
                    drop(sessions);
                    record.timestamp = now_seconds();
                    inbox.report(Event::TransferCompleted { transfer: record });
                }
                Ok(Some(Vec::new()))
            }
            Err(error) => {
                sessions.remove(&id);
                drop(sessions);
                drop(_connection);
                cancel.cancel();
                let code = match error {
                    WriterError::ChecksumMismatch => 422,
                    WriterError::LengthMismatch | WriterError::InvalidPath => 400,
                    WriterError::Io(_) => 500,
                };
                inbox.report(Event::TransferFailed {
                    id,
                    message: error.to_string(),
                });
                Err(code)
            }
        }
    }

    fn progress(&self, inbox: &impl Inbox, id: &str, delta: u64) {
        let Ok(mut sessions) = self.sessions.lock() else { return };
        if let Some(session) = sessions.get_mut(id) {
            session.received = session.received.saturating_add(delta);
            session.last_activity = Instant::now();
            let event = Event::TransferProgress {
                id: id.into(),
                received: session.received,
                total: Some(session.record.total_bytes),
            };
            drop(sessions);
            inbox.report(event);
        }
    }

    fn cancel(&self, inbox: &impl Inbox, sender: Sender, id: &str) -> Answer {
        let mut sessions = self.sessions.lock().map_err(|_| 500u16)?;
        if sessions.get(id).is_none_or(|s| s.sender != sender) {
            return Err(403);
        }
        let session = sessions.remove(id).ok_or(403u16)?;
        drop(sessions);
        session.cancel.cancel();
        inbox.report(Event::TransferCancelled { id: id.into() });
        Ok(Some(Vec::new()))
    }

    pub fn expire(&self, inbox: &impl Inbox) {
        let Ok(mut sessions) = self.sessions.lock() else { return };
        let expired: Vec<_> = sessions
            .extract_if(|_, session| session.cancel.is_cancelled() || session.last_activity.elapsed() >= SESSION_IDLE)
            .collect();
        drop(sessions);
        for (id, session) in expired {
            session.cancel.cancel();
            inbox.report(Event::TransferCancelled { id });
        }
    }
}

fn parameter(query: &str, key: &str) -> Result<String, u16> {
    let mut matches = query
        .split('&')
        .filter_map(|pair| pair.split_once('='))
        .filter(|(name, _)| *name == key);
    let (_, value) = matches.next().ok_or(400u16)?;
    if value.is_empty() || matches.next().is_some() {
        return Err(400);
    }
    Ok(percent_decode_str(value)
        .decode_utf8()
        .map_err(|_| 400u16)?
        .into_owned())
}

struct ProgressReader<'a, R, F> {
    input: R,
    cancel: &'a Cancellation,
    report: F,
}

impl<R: Read, F: FnMut(u64)> Read for ProgressReader<'_, R, F> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.cancel.check()?;
        let n = self.input.read(buffer)?;
        self.cancel.check()?;
        if n > 0 {
            (self.report)(n as u64);
        }
        Ok(n)
    }
}
