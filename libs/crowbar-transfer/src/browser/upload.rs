// SPDX-License-Identifier: MIT

use super::{Session, stopped};
use crate::random_id;
use std::io::{self, Read, Take};
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Clone)]
pub struct TransferProgress {
    pub id: String,
    pub name: String,
    pub received: u64,
    pub total: u64,
    pub text: bool,
}

pub struct TransferCompletion {
    pub id: String,
    pub name: String,
    pub path: Option<PathBuf>,
    pub bytes: u64,
    pub text: Option<String>,
}

pub struct TransferFailure {
    pub id: String,
    pub name: String,
    pub message: String,
}

#[derive(Clone, Default)]
pub struct BrowserDropCallbacks {
    progress: Option<Arc<dyn Fn(TransferProgress) + Send + Sync>>,
    completed: Option<Arc<dyn Fn(TransferCompletion) + Send + Sync>>,
    failed: Option<Arc<dyn Fn(TransferFailure) + Send + Sync>>,
}

impl BrowserDropCallbacks {
    pub fn new(
        progress: impl Fn(TransferProgress) + Send + Sync + 'static,
        completed: impl Fn(TransferCompletion) + Send + Sync + 'static,
    ) -> Self {
        Self {
            progress: Some(Arc::new(progress)),
            completed: Some(Arc::new(completed)),
            failed: None,
        }
    }

    pub fn with_failed(mut self, failed: impl Fn(TransferFailure) + Send + Sync + 'static) -> Self {
        self.failed = Some(Arc::new(failed));
        self
    }
}

struct Upload<'a, R> {
    session: &'a Session,
    progress: TransferProgress,
    input: Take<R>,
}

impl<R: Read> Upload<'_, R> {
    fn report(&self) {
        if let Some(progress) = &self.session.callbacks.progress {
            progress(self.progress.clone());
        }
    }

    fn receive(&mut self, file: Option<&str>) -> io::Result<TransferCompletion> {
        let mut item = TransferCompletion {
            id: self.progress.id.clone(),
            name: self.progress.name.clone(),
            path: None,
            text: None,
            bytes: self.progress.total,
        };
        if let Some(name) = file {
            let writer = &self.session.writer;
            item.path = Some(
                writer
                    .write_exact(Path::new(name), self, item.bytes)
                    .map_err(io::Error::other)?,
            );
        } else {
            let mut text = String::new();
            self.read_to_string(&mut text)?;
            item.text = Some(text);
        }
        Ok(item)
    }
}

impl<R: Read> Read for Upload<'_, R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.session.connections.is_cancelled() {
            return Err(stopped());
        }
        let count = self.input.read(buffer)?;
        if count == 0 {
            if self.input.limit() != 0 && !buffer.is_empty() {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            return Ok(0);
        }
        self.session.touch()?;
        self.progress.received += count as u64;
        self.report();
        Ok(count)
    }
}

pub(super) fn receive(session: &Session, file: Option<&str>, length: u64, input: impl Read) -> io::Result<()> {
    let mut upload = Upload {
        session,
        input: input.take(length),
        progress: TransferProgress {
            id: random_id()?,
            name: file.unwrap_or("Text").to_owned(),
            received: 0,
            total: length,
            text: file.is_none(),
        },
    };
    session.touch()?;
    upload.report();
    match upload.receive(file) {
        Ok(item) => {
            if let Some(completed) = &session.callbacks.completed {
                completed(item);
            }
            Ok(())
        }
        Err(error) => {
            if let Some(failed) = &session.callbacks.failed {
                failed(TransferFailure {
                    id: upload.progress.id,
                    name: upload.progress.name,
                    message: "Browser Drop could not receive this item.".into(),
                });
            }
            Err(error)
        }
    }
}
