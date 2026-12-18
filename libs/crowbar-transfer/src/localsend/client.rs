// SPDX-License-Identifier: MIT

use super::{
    Accepted, CANCEL, Cancellation, FileInfo, IO_TIMEOUT, MAX_METADATA, Offer, PREPARE, UPLOAD, http, invalid,
    random_id,
};
use crate::{Announcement, Identity};
use crowbar_protocol::transfer::{MAX_ITEMS, MAX_TEXT, Peer, TransferItem};
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use rustix::fs::{CWD, Dir, Mode, OFlags, ResolveFlags, openat2};
use rustls::{ClientConfig, ClientConnection, StreamOwned};
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs::{File, Metadata};
use std::io::{self, BufReader, Cursor, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::os::fd::AsFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

#[derive(PartialEq, Eq)]
struct FileVersion {
    device: u64,
    inode: u64,
    length: u64,
    change_time: (i64, i64),
}

impl From<&Metadata> for FileVersion {
    fn from(metadata: &Metadata) -> Self {
        Self {
            device: metadata.dev(),
            inode: metadata.ino(),
            length: metadata.len(),
            change_time: (metadata.ctime(), metadata.ctime_nsec()),
        }
    }
}

enum Source {
    File { path: PathBuf, version: FileVersion },
    Message(Vec<u8>),
}

impl Source {
    fn open(self) -> io::Result<Box<dyn Read>> {
        match self {
            Self::Message(bytes) => Ok(Box::new(Cursor::new(bytes))),
            Self::File { path, version } => {
                let file = open_source(CWD, &path)?;
                let metadata = file.metadata()?;
                if !metadata.is_file() || FileVersion::from(&metadata) != version {
                    return Err(invalid("The selected file changed before sending"));
                }
                Ok(Box::new(file))
            }
        }
    }
}

struct Batch {
    offer: Offer,
    sources: BTreeMap<String, Source>,
}

impl Batch {
    fn collect(info: Announcement, items: &[TransferItem], cancel: &Cancellation) -> io::Result<Self> {
        let mut batch = Self {
            offer: Offer {
                info,
                files: BTreeMap::new(),
            },
            sources: BTreeMap::new(),
        };
        for item in items {
            match item {
                TransferItem::File { path } | TransferItem::Folder { path } => {
                    let path = Path::new(path);
                    let name = path
                        .file_name()
                        .ok_or_else(|| invalid("Select a named file or folder"))?;
                    let source = open_source(CWD, path)?;
                    if source.metadata()?.is_dir() != matches!(item, TransferItem::Folder { .. }) {
                        return Err(invalid("File or folder changed before sending"));
                    }
                    batch.visit(source, path, Path::new(name), cancel, 0)?;
                }
                TransferItem::Text { text } | TransferItem::Url { url: text } => {
                    if text.is_empty() || text.len() > MAX_TEXT {
                        return Err(invalid("Text is empty or too long"));
                    }
                    batch.add(
                        "message.txt".into(),
                        text.len() as u64,
                        "text/plain",
                        (items.len() == 1).then(|| text.clone()),
                        Source::Message(text.as_bytes().to_vec()),
                    )?;
                }
            }
        }
        if batch.sources.is_empty() {
            return Err(invalid("The selection contains no files to send."));
        }
        Ok(batch)
    }

    fn visit(&mut self, file: File, path: &Path, name: &Path, cancel: &Cancellation, depth: usize) -> io::Result<()> {
        cancel.check()?;
        if depth >= 128 {
            return Err(invalid("Folder nesting exceeds 128 levels"));
        }
        let meta = file.metadata()?;
        if meta.is_file() {
            let name = name.to_str().ok_or_else(|| invalid("The file name must be UTF-8"))?;
            return self.add(
                name.into(),
                meta.len(),
                "application/octet-stream",
                None,
                Source::File {
                    path: path.to_owned(),
                    version: FileVersion::from(&meta),
                },
            );
        }
        if !meta.is_dir() {
            return Err(invalid("Only regular files and folders can be transferred"));
        }
        for child in Dir::read_from(&file)? {
            let entry = child?;
            let child = OsStr::from_bytes(entry.file_name().to_bytes());
            if child != "." && child != ".." {
                self.visit(
                    open_source(&file, Path::new(child))?,
                    &path.join(child),
                    &name.join(child),
                    cancel,
                    depth + 1,
                )?;
            }
        }
        Ok(())
    }

    fn add(
        &mut self,
        file_name: String,
        size: u64,
        mime: &str,
        preview: Option<String>,
        source: Source,
    ) -> io::Result<()> {
        if self.sources.len() == MAX_ITEMS {
            return Err(invalid(format!("A transfer can contain at most {MAX_ITEMS} files")));
        }
        let id = random_id()?;
        self.offer.files.insert(
            id.clone(),
            FileInfo {
                id: id.clone(),
                file_name,
                size,
                file_type: mime.into(),
                sha256: None,
                preview,
            },
        );
        self.sources.insert(id, source);
        Ok(())
    }
}

fn open_source(dir: impl AsFd, path: &Path) -> io::Result<File> {
    let flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NONBLOCK | OFlags::NOCTTY;
    Ok(File::from(openat2(
        dir,
        path,
        flags,
        Mode::empty(),
        ResolveFlags::NO_SYMLINKS,
    )?))
}

struct Client {
    address: SocketAddr,
    config: Arc<ClientConfig>,
}

impl Client {
    fn new(identity: &Identity, peer: &Peer) -> io::Result<Self> {
        let address = crate::discovery::peer_address(peer).map_err(invalid)?;
        let config = Arc::new(identity.pinned_client_config(&peer.fingerprint).map_err(invalid)?);
        Ok(Self { address, config })
    }

    fn post(
        &self,
        path: &str,
        source: &mut dyn Read,
        size: u64,
        cancel: &Cancellation,
        mut progress: impl FnMut(u64),
    ) -> io::Result<(u16, Vec<u8>)> {
        cancel.check()?;
        let stream = TcpStream::connect_timeout(&self.address, Duration::from_secs(5))?;
        let _connection = cancel.watch(&stream)?;
        stream.set_write_timeout(Some(IO_TIMEOUT))?;
        stream.set_read_timeout(Some(IO_TIMEOUT))?;
        let connection = ClientConnection::new(Arc::clone(&self.config), self.address.ip().into()).map_err(invalid)?;
        let mut tls = StreamOwned::new(connection, stream);
        let preparing = path == PREPARE;
        let content_type = if preparing {
            "application/json"
        } else {
            "application/octet-stream"
        };
        write!(
            tls,
            "POST {path} HTTP/1.1\r\nHost: {}\r\nContent-Type: {content_type}\r\nContent-Length: {size}\r\nConnection: close\r\n\r\n",
            self.address
        )?;
        let mut remaining = size;
        let mut buffer = [0; 64 * 1024];
        while remaining > 0 {
            cancel.check()?;
            let n = match source.take(remaining).read(&mut buffer) {
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                result => result?,
            };
            if n == 0 {
                return Err(invalid("Source file was truncated during transfer"));
            }
            tls.write_all(&buffer[..n])?;
            remaining -= n as u64;
            progress(n as u64);
        }
        tls.flush()?;
        if preparing {
            tls.sock.set_read_timeout(Some(Duration::from_secs(135)))?;
        }
        let response = http::response(&mut BufReader::new(&mut tls), preparing)?;
        tls.conn.send_close_notify();
        let _ = tls.flush();
        Ok(response)
    }

    fn cancel(&self, session: &str) {
        let path = format!("{CANCEL}?sessionId={}", encoded(session));
        let _ = self.post(&path, &mut io::empty(), 0, &Cancellation::default(), |_| {});
    }
}

fn encoded(value: &str) -> String {
    utf8_percent_encode(value, NON_ALPHANUMERIC).to_string()
}

fn refusal(code: u16) -> io::Error {
    let reason = match code {
        401 => "The device requires a PIN",
        403 => "The device declined the transfer",
        409 => "The device is busy",
        422 => "The file checksum did not match",
        429 => "Too many requests",
        _ => "The device could not receive the transfer",
    };
    io::Error::other(format!("{reason} (HTTP {code})"))
}

pub fn send(
    identity: &Identity,
    local: Announcement,
    peer: &Peer,
    items: &[TransferItem],
    cancel: &Cancellation,
    mut progress: impl FnMut(u64, u64),
) -> io::Result<()> {
    let client = Client::new(identity, peer)?;
    let mut batch = Batch::collect(local, items, cancel)?;
    let total = batch.offer.validate()?;
    let data = serde_json::to_vec(&batch.offer)?;
    if data.len() > MAX_METADATA {
        return Err(invalid("Transfer metadata too large"));
    }
    progress(0, total);
    let (code, response) = client.post(PREPARE, &mut data.as_slice(), data.len() as u64, cancel, |_| {})?;
    match code {
        204 => {
            progress(total, total);
            return Ok(());
        }
        200 => {}
        _ => return Err(refusal(code)),
    }
    let accepted: Accepted = serde_json::from_slice(&response)?;
    let session = &accepted.session_id;
    if session.is_empty() || session.len() > 256 || accepted.files.is_empty() {
        return Err(invalid("Invalid LocalSend approval"));
    }
    let mut selected = 0;
    for (id, token) in &accepted.files {
        if token.is_empty() || token.len() > 512 {
            return Err(invalid("Invalid LocalSend approval token"));
        }
        let file = batch
            .offer
            .files
            .get(id)
            .ok_or_else(|| invalid("Unknown file in approval"))?;
        selected += file.size;
    }
    let mut sent = 0;
    for (id, token) in accepted.files {
        let source = batch
            .sources
            .remove(&id)
            .ok_or_else(|| invalid("Missing source file"))?;
        let size = batch.offer.files[&id].size;
        let path = format!(
            "{UPLOAD}?sessionId={}&fileId={}&token={}",
            encoded(session),
            encoded(&id),
            encoded(&token)
        );
        let result = source.open().and_then(|mut reader| {
            client.post(&path, reader.as_mut(), size, cancel, |n| {
                sent += n;
                progress(sent, selected);
            })
        });
        match result {
            Ok((200..=299, _)) => {}
            other => {
                client.cancel(session);
                return Err(other.map_or_else(|error| error, |(code, _)| refusal(code)));
            }
        }
    }
    Ok(())
}
