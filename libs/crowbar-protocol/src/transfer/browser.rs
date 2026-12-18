// SPDX-License-Identifier: MIT

use super::{MAX_FRAME, Reply, Request, connect, encode, invalid, read_frame};
use serde::{Deserialize, Serialize};
use std::io::{self, BufReader, Write};
use std::net::{IpAddr, Shutdown};
use std::os::unix::net::UnixStream;
use std::sync::Mutex;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowserDropStatus {
    pub active: bool,
    pub staged_count: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowserInterface {
    pub name: String,
    pub address: IpAddr,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StagedFile {
    pub id: String,
    pub name: String,
    pub length: u64,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct BrowserUrl(pub String);

impl std::fmt::Debug for BrowserUrl {
    fn fmt(&self, output: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        output.write_str("BrowserUrl(<private>)")
    }
}

/// The start connection owns the session. Closing it revokes the URL and every staged file.
pub struct BrowserSession {
    reader: Mutex<BufReader<UnixStream>>,
    connection: UnixStream,
    url: BrowserUrl,
}

impl BrowserSession {
    pub fn start(address: IpAddr) -> io::Result<Self> {
        Self::open(connect(&Request::BrowserStart { address })?)
    }

    #[cfg(feature = "test-support")]
    pub fn open_for_test(stream: UnixStream) -> io::Result<Self> {
        Self::open(BufReader::new(stream))
    }

    fn open(mut reader: BufReader<UnixStream>) -> io::Result<Self> {
        match read_frame(&mut reader, MAX_FRAME)? {
            Reply::BrowserStarted { url } => Ok(Self {
                connection: reader.get_ref().try_clone()?,
                reader: Mutex::new(reader),
                url,
            }),
            Reply::Error { message } => Err(io::Error::other(message)),
            _ => Err(invalid("Expected a Browser Drop session.")),
        }
    }

    pub fn url(&self) -> &BrowserUrl {
        &self.url
    }

    pub fn disconnect(&self) {
        let _ = self.connection.shutdown(Shutdown::Both);
    }

    fn command(&self, request: &Request) -> io::Result<Reply> {
        request.validate().map_err(invalid)?;
        let mut reader = self
            .reader
            .lock()
            .map_err(|_| io::Error::other("Browser Drop interrupted."))?;
        reader.get_mut().write_all(&encode(request, MAX_FRAME)?)?;
        match read_frame(&mut *reader, MAX_FRAME)? {
            Reply::Error { message } => Err(io::Error::other(message)),
            reply => Ok(reply),
        }
    }

    pub fn stage(&self, path: String) -> io::Result<StagedFile> {
        match self.command(&Request::BrowserStage { path })? {
            Reply::BrowserStaged { file } => Ok(file),
            _ => Err(invalid("Expected a staged file.")),
        }
    }

    pub fn unstage(&self, id: String) -> io::Result<()> {
        match self.command(&Request::BrowserUnstage { id: id.clone() })? {
            Reply::BrowserUnstaged { id: removed } if id == removed => Ok(()),
            _ => Err(invalid("Expected a file removal.")),
        }
    }

    pub fn stop(&self) -> io::Result<()> {
        match self.command(&Request::BrowserStop)? {
            Reply::BrowserStopped => Ok(()),
            _ => Err(invalid("Expected Browser Drop to stop.")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transfer::{read_request, write_reply};
    use std::io::Read;

    #[test]
    fn only_the_owner_receives_the_link_and_dropping_it_disconnects() {
        let (client, mut server) = UnixStream::pair().unwrap();
        let url = BrowserUrl("http://192.0.2.1:8888/private-test-value".into());
        let reply = Reply::BrowserStarted { url: url.clone() };
        assert!(!format!("{reply:?}").contains(&url.0));
        write_reply(&mut server, &reply).unwrap();
        let session = BrowserSession::open(BufReader::new(client)).unwrap();
        assert_eq!(session.url(), &url);
        assert!(session.stage("../elsewhere".into()).is_err());
        let file = StagedFile {
            id: "opaque".into(),
            name: "note".into(),
            length: 4,
        };
        let mut server = BufReader::new(server);
        write_reply(server.get_mut(), &Reply::BrowserStaged { file: file.clone() }).unwrap();
        let path = "/example/note".to_owned();
        assert_eq!(session.stage(path.clone()).unwrap(), file);
        assert_eq!(read_request(&mut server).unwrap(), Request::BrowserStage { path });
        let id = file.id;
        write_reply(server.get_mut(), &Reply::BrowserUnstaged { id: id.clone() }).unwrap();
        session.unstage(id.clone()).unwrap();
        assert_eq!(read_request(&mut server).unwrap(), Request::BrowserUnstage { id });
        drop(session);
        assert_eq!(server.read(&mut [0]).unwrap(), 0);
    }
}
