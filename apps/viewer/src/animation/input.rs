// SPDX-License-Identifier: MIT

use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    os::unix::fs::FileExt,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant, SystemTime},
};

const TIME_LIMIT: Duration = Duration::from_secs(20);

#[derive(Clone)]
pub(super) struct Input {
    file: Arc<File>,
    size: u64,
    modified: Option<SystemTime>,
    position: u64,
    operation: Arc<Mutex<Operation>>,
}

struct Operation {
    cancelled: Arc<AtomicBool>,
    start: Instant,
}

impl Input {
    pub(super) fn new(file: &File, cancelled: Arc<AtomicBool>) -> io::Result<Self> {
        let metadata = file.metadata()?;
        if !metadata.is_file() {
            return Err(io::Error::other("Viewer opens regular files only."));
        }
        Ok(Self {
            file: Arc::new(file.try_clone()?),
            size: metadata.len(),
            modified: metadata.modified().ok(),
            position: 0,
            operation: Arc::new(Mutex::new(Operation {
                cancelled,
                start: Instant::now(),
            })),
        })
    }

    pub(super) fn start(&self, cancelled: Arc<AtomicBool>) -> io::Result<()> {
        *self
            .operation
            .lock()
            .map_err(|_| io::Error::other("Animation reader failed."))? = Operation {
            cancelled,
            start: Instant::now(),
        };
        self.verify()
    }

    pub(super) fn verify(&self) -> io::Result<()> {
        self.check()?;
        let metadata = self.file.metadata()?;
        if metadata.len() != self.size || metadata.modified().ok() != self.modified {
            return Err(io::Error::other("The animation changed while reading it."));
        }
        Ok(())
    }

    pub(super) fn check(&self) -> io::Result<()> {
        let operation = self
            .operation
            .lock()
            .map_err(|_| io::Error::other("Animation reader failed."))?;
        if operation.cancelled.load(Ordering::Acquire) {
            return Err(io::Error::other("Animation reading was cancelled."));
        }
        if operation.start.elapsed() >= TIME_LIMIT {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "Reading this animation took too long.",
            ));
        }
        Ok(())
    }

    pub(super) fn cancellation(&self) -> io::Result<Arc<AtomicBool>> {
        self.operation
            .lock()
            .map(|op| op.cancelled.clone())
            .map_err(|_| io::Error::other("Animation reader failed."))
    }

    pub(super) fn size(&self) -> u64 {
        self.size
    }
}

impl Read for Input {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.check()?;
        let left = usize::try_from(self.size.saturating_sub(self.position)).unwrap_or(usize::MAX);
        let len = buf.len().min(left);
        let read = self.file.read_at(&mut buf[..len], self.position)?;
        self.position += read as u64;
        Ok(read)
    }
}

impl Seek for Input {
    fn seek(&mut self, offset: SeekFrom) -> io::Result<u64> {
        self.check()?;
        self.position = match offset {
            SeekFrom::Start(position) => Some(position),
            SeekFrom::Current(delta) => self.position.checked_add_signed(delta),
            SeekFrom::End(delta) => self.size.checked_add_signed(delta),
        }
        .ok_or_else(|| io::Error::other("Invalid animation offset."))?;
        Ok(self.position)
    }
}
