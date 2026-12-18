// SPDX-License-Identifier: MIT

mod client;
mod http;
mod server;

#[cfg(test)]
mod tests;

use crate::discovery::REGISTER;
use crate::{Announcement, sanitize_relative_path};
use crowbar_protocol::transfer::{MAX_ITEMS, MAX_PATH, MAX_TEXT};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io;
use std::net::{Shutdown, TcpStream};
use std::path::Path;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

pub use client::send;
pub use server::{Inbox, Receiver};

const PREPARE: &str = "/api/localsend/v2/prepare-upload";
const UPLOAD: &str = "/api/localsend/v2/upload";
const CANCEL: &str = "/api/localsend/v2/cancel";
const INFO: &str = "/api/localsend/v2/info";
const MAX_METADATA: usize = 512 * 1024;
const IO_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Clone, Default)]
pub struct Cancellation(Arc<Mutex<Connections>>);

#[derive(Default)]
struct Connections {
    cancelled: bool,
    sockets: Vec<Weak<TcpStream>>,
}

impl Cancellation {
    pub fn cancel(&self) {
        let mut state = self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        state.cancelled = true;
        for socket in state.sockets.drain(..).filter_map(|socket| socket.upgrade()) {
            let _ = socket.shutdown(Shutdown::Both);
        }
    }

    pub fn is_cancelled(&self) -> bool {
        !self.0.lock().is_ok_and(|state| !state.cancelled)
    }

    fn check(&self) -> io::Result<()> {
        if self.is_cancelled() {
            Err(io::Error::other("Transfer cancelled"))
        } else {
            Ok(())
        }
    }

    pub fn watch(&self, stream: &TcpStream) -> io::Result<Arc<TcpStream>> {
        let mut state = self.0.lock().map_err(|_| io::Error::other("Transfer interrupted"))?;
        if state.cancelled {
            return Err(io::Error::other("Transfer cancelled"));
        }
        let socket = Arc::new(stream.try_clone()?);
        state.sockets.retain(|socket| socket.strong_count() > 0);
        state.sockets.push(Arc::downgrade(&socket));
        Ok(socket)
    }
}

pub fn random_id() -> io::Result<String> {
    let mut bytes = [0_u8; 24];
    getrandom::fill(&mut bytes).map_err(|_| io::Error::other("Could not generate a transfer identifier"))?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

#[derive(Deserialize, Serialize)]
struct Offer {
    info: Announcement,
    files: BTreeMap<String, FileInfo>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct FileInfo {
    id: String,
    file_name: String,
    size: u64,
    file_type: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    sha256: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    preview: Option<String>,
}

impl Offer {
    fn validate(&self) -> io::Result<u64> {
        self.info.validate().map_err(invalid)?;
        if self.files.is_empty() || self.files.len() > MAX_ITEMS {
            return Err(invalid("Invalid number of files"));
        }
        let mut total: u64 = 0;
        for (id, file) in &self.files {
            if id.is_empty()
                || id.len() > 256
                || id != &file.id
                || file.file_name.len() > MAX_PATH
                || file.file_type.len() > 256
                || file
                    .sha256
                    .as_ref()
                    .is_some_and(|hash| hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()))
            {
                return Err(invalid("Invalid file metadata"));
            }
            sanitize_relative_path(Path::new(&file.file_name)).map_err(invalid)?;
            total = total
                .checked_add(file.size)
                .ok_or_else(|| invalid("Transfer size overflow"))?;
        }
        Ok(total)
    }

    fn message(&self) -> Option<&str> {
        let file = self.files.values().next()?;
        let preview = file.preview.as_deref()?;
        (self.files.len() == 1
            && (file.file_type.starts_with("text/") || file.file_type == "text")
            && preview.len() <= MAX_TEXT
            && preview.len() as u64 == file.size)
            .then_some(preview)
    }
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Accepted {
    session_id: String,
    files: BTreeMap<String, String>,
}

fn invalid(error: impl std::fmt::Display) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, error.to_string())
}
