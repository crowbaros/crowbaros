// SPDX-License-Identifier: MIT

use crate::{
    random,
    store::{Store, private},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use crowbar_protocol::{
    lever::{
        MAX_ATTACHMENT_PNG_BYTES, MAX_DOCUMENT_BYTES, MAX_SEND_DOCUMENTS, MAX_SEND_IMAGES, SendDocument, SendImage,
    },
    remote::lever::UploadKind,
};
use rustix::{
    fs::{AtFlags, Dir, FileType, Mode, OFlags, mkdirat, openat, statat, unlinkat},
    io::Errno,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::{self, Read},
    os::unix::fs::FileExt,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError, TryLockError,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

const FOLDER: &str = "uploads";
const PREFIX: &str = "upload-";
const IDLE: Duration = Duration::from_mins(10);
const DEVICE_FILES: usize = MAX_SEND_IMAGES + MAX_SEND_DOCUMENTS;
const DEVICE_BYTES: u64 = 64 * 1024 * 1024;
const HOST_BYTES: u64 = 256 * 1024 * 1024;

const UNAVAILABLE: &str = "This attachment is unavailable. Attach it again.";
const STORAGE: &str = "The computer could not store this attachment. Check its free space.";

pub(crate) type Refusal = &'static str;

struct Upload {
    device: Option<String>,
    kind: UploadKind,
    name: String,
    bytes: u32,
    received: u32,
    claimed: bool,
    until: Instant,
}

/// Files devices send ahead of a message, in a folder that holds nothing else.
pub(crate) struct Uploads {
    path: PathBuf,
    parent: File,
    adopted: AtomicBool,
    held: Mutex<BTreeMap<String, Upload>>,
}

fn generated(name: &str) -> bool {
    name.strip_prefix(PREFIX).is_some_and(|key| {
        key.len() == 43
            && key
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    })
}

fn is_png(file: &File) -> io::Result<bool> {
    let mut start = [0; 16];
    match file.read_exact_at(&mut start, 0) {
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => Ok(false),
        read => read.map(|()| start.starts_with(b"\x89PNG\r\n\x1a\n") && start.ends_with(b"IHDR")),
    }
}

impl Uploads {
    /// Files left by an earlier run can still belong to a message on its way, so they expire like any other.
    pub(crate) fn open(directory: &Path, store: &Store, now: Instant) -> io::Result<Self> {
        let uploads = Self {
            path: directory.join(FOLDER),
            parent: store.folder()?,
            adopted: AtomicBool::new(false),
            held: Mutex::default(),
        };
        uploads.adopt(&mut uploads.held(), now);
        Ok(uploads)
    }

    fn adopt(&self, held: &mut BTreeMap<String, Upload>, now: Instant) {
        if !self.adopted.load(Ordering::Relaxed) {
            let found = self.left(held, now);
            let done = found.is_ok() || found.is_err_and(|error| error.kind() == io::ErrorKind::NotFound);
            self.adopted.store(done, Ordering::Relaxed);
        }
    }

    fn left(&self, held: &mut BTreeMap<String, Upload>, now: Instant) -> io::Result<()> {
        let folder = self.folder()?;
        for entry in Dir::read_from(&folder)? {
            let entry = entry?;
            let Some(name) = entry.file_name().to_str().ok().filter(|name| generated(name)) else {
                continue;
            };
            let stat = statat(&folder, name, AtFlags::SYMLINK_NOFOLLOW)?;
            if FileType::from_raw_mode(stat.st_mode) == FileType::RegularFile {
                let bytes = u32::try_from(stat.st_size).unwrap_or(u32::MAX);
                held.entry(name.to_owned()).or_insert(Upload {
                    device: None,
                    kind: UploadKind::Document,
                    name: String::new(),
                    bytes,
                    received: bytes,
                    claimed: true,
                    until: now + IDLE,
                });
            }
        }
        Ok(())
    }

    fn held(&self) -> MutexGuard<'_, BTreeMap<String, Upload>> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn folder(&self) -> io::Result<File> {
        let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        let folder = File::from(openat(&self.parent, FOLDER, flags, Mode::empty())?);
        private(&folder, 0o700).map_err(|_| io::ErrorKind::PermissionDenied)?;
        Ok(folder)
    }

    fn file(&self, id: &str, flags: OFlags) -> io::Result<File> {
        let flags = flags | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
        Ok(openat(self.folder()?, id, flags, Mode::RUSR | Mode::WUSR)?.into())
    }

    fn create(&self, id: &str) -> io::Result<()> {
        match mkdirat(&self.parent, FOLDER, Mode::RWXU) {
            Ok(()) | Err(Errno::EXIST) => {}
            Err(error) => return Err(error.into()),
        }
        self.file(id, OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL).map(drop)
    }

    fn remove(&self, held: &mut BTreeMap<String, Upload>, id: &str, now: Instant) {
        let removed = match self.folder() {
            Ok(folder) => matches!(
                unlinkat(folder, id, AtFlags::empty()),
                Ok(()) | Err(Errno::NOENT | Errno::ISDIR)
            ),
            Err(error) => error.kind() == io::ErrorKind::NotFound,
        };
        if removed {
            held.remove(id);
        } else if let Some(upload) = held.get_mut(id) {
            upload.claimed = true;
            upload.until = now;
        }
    }

    pub(crate) fn begin(
        &self,
        device: &str,
        kind: UploadKind,
        name: &str,
        bytes: u32,
        now: Instant,
    ) -> Result<String, Refusal> {
        let name = name.trim();
        if name.is_empty() || name.chars().count() > 128 || name.chars().any(char::is_control) {
            return Err("Name the file in up to 128 characters on one line.");
        }
        let size = u64::from(bytes);
        match kind {
            _ if size == 0 => return Err("This file is empty."),
            UploadKind::Image if size > MAX_ATTACHMENT_PNG_BYTES as u64 => return Err("An image can be up to 2 MiB."),
            UploadKind::Document if size > MAX_DOCUMENT_BYTES => return Err("A document can be up to 25 MiB."),
            _ => {}
        }
        let mut held = self.held();
        self.adopt(&mut held, now);
        if !self.adopted.load(Ordering::Relaxed) {
            return Err(STORAGE);
        }
        let total = |own: bool| -> u64 {
            held.values()
                .filter(|upload| !own || upload.device.as_deref() == Some(device))
                .map(|upload| u64::from(upload.bytes))
                .sum()
        };
        let files = held
            .values()
            .filter(|upload| upload.device.as_deref() == Some(device))
            .count();
        if files >= DEVICE_FILES || total(true) + size > DEVICE_BYTES || total(false) + size > HOST_BYTES {
            return Err("Too many attachments are waiting. Send or cancel some, or try again in ten minutes.");
        }
        let id = format!("{PREFIX}{}", random().map_err(|_| STORAGE)?);
        self.create(&id).map_err(|_| STORAGE)?;
        held.insert(
            id.clone(),
            Upload {
                device: Some(device.to_owned()),
                kind,
                name: name.to_owned(),
                bytes,
                received: 0,
                claimed: false,
                until: now + IDLE,
            },
        );
        Ok(id)
    }

    /// Write the next part and return how much is here. A part from any other place changes nothing.
    pub(crate) fn append(
        &self,
        device: &str,
        id: &str,
        offset: u32,
        data: &[u8],
        now: Instant,
    ) -> Result<u32, Refusal> {
        let mut held = self.held();
        let upload = own(&mut held, device, id, now)?;
        if offset != upload.received || data.is_empty() {
            return Ok(upload.received);
        }
        let end = u32::try_from(data.len())
            .ok()
            .and_then(|length| offset.checked_add(length))
            .filter(|end| *end <= upload.bytes)
            .ok_or("This is more than the file's size.")?;
        let file = self.file(id, OFlags::RDWR).map_err(|_| STORAGE)?;
        file.write_all_at(data, u64::from(offset)).map_err(|_| STORAGE)?;
        if end == upload.bytes && upload.kind == UploadKind::Image && !is_png(&file).map_err(|_| STORAGE)? {
            self.remove(&mut held, id, now);
            return Err("This image is not a PNG. Convert it or attach it as a document.");
        }
        upload.received = end;
        upload.until = now + IDLE;
        Ok(end)
    }

    pub(crate) fn cancel(&self, device: &str, id: &str, now: Instant) -> Result<(), Refusal> {
        let mut held = self.held();
        own(&mut held, device, id, now)?;
        self.remove(&mut held, id, now);
        Ok(())
    }

    /// Set complete uploads aside for one message.
    pub(crate) fn claim(self: &Arc<Self>, device: &str, ids: &[String], now: Instant) -> Result<Claim, Refusal> {
        let mut held = self.held();
        let mut kinds = Vec::new();
        for id in ids {
            let upload = own(&mut held, device, id, now)?;
            if upload.received != upload.bytes {
                return Err("An attachment has not arrived in full. Finish it, then send the message.");
            }
            kinds.push(upload.kind);
        }
        let images = kinds.iter().filter(|kind| **kind == UploadKind::Image).count();
        if images > MAX_SEND_IMAGES || kinds.len() - images > MAX_SEND_DOCUMENTS {
            return Err("A message can carry up to six images and six documents.");
        }
        if ids.iter().collect::<BTreeSet<_>>().len() != ids.len() {
            return Err("The message names an attachment twice.");
        }
        for id in ids {
            let upload = own(&mut held, device, id, now)?;
            upload.claimed = true;
            upload.until = now + IDLE;
        }
        Ok(Claim {
            uploads: Arc::clone(self),
            ids: ids.to_vec(),
            sent: false,
        })
    }

    /// Remove what nobody finished or sent in time, and what a removed device left.
    /// While the files are in use it leaves the work to its next call, so its caller never waits.
    pub(crate) fn expire(&self, devices: &BTreeSet<&str>, now: Instant) {
        let mut held = match self.held.try_lock() {
            Ok(held) => held,
            Err(TryLockError::Poisoned(held)) => held.into_inner(),
            Err(TryLockError::WouldBlock) => return,
        };
        self.adopt(&mut held, now);
        let gone: Vec<_> = held
            .iter()
            .filter(|(_, upload)| {
                let paired = upload.device.as_deref().is_some_and(|id| devices.contains(id));
                upload.until <= now || !upload.claimed && !paired
            })
            .map(|(id, _)| id.clone())
            .collect();
        for id in gone {
            self.remove(&mut held, &id, now);
        }
    }
}

fn own<'a>(
    held: &'a mut BTreeMap<String, Upload>,
    device: &str,
    id: &str,
    now: Instant,
) -> Result<&'a mut Upload, Refusal> {
    held.get_mut(id)
        .filter(|upload| upload.device.as_deref() == Some(device) && !upload.claimed && now < upload.until)
        .ok_or(UNAVAILABLE)
}

/// Uploads that belong to one message. Dropped before it is sent, they can be sent again.
/// Once it is sent only a reply may remove them, since Lever can still read them.
pub(crate) struct Claim {
    uploads: Arc<Uploads>,
    ids: Vec<String>,
    sent: bool,
}

impl Claim {
    pub(crate) fn files(&self) -> io::Result<(Vec<SendImage>, Vec<SendDocument>)> {
        let claimed: Vec<_> = {
            let held = self.uploads.held();
            let each = self.ids.iter().filter_map(|id| Some((id, held.get(id)?)));
            each.map(|(id, upload)| (id, upload.kind, upload.name.clone(), upload.bytes))
                .collect()
        };
        if claimed.len() != self.ids.len() {
            return Err(io::ErrorKind::NotFound.into());
        }
        let (mut images, mut documents) = (Vec::new(), Vec::new());
        for (id, kind, name, bytes) in claimed {
            let name = Some(name);
            let mut file = self.uploads.file(id, OFlags::RDONLY)?;
            let found = file.metadata()?;
            if !found.is_file() || found.len() != u64::from(bytes) {
                return Err(io::ErrorKind::InvalidData.into());
            }
            match kind {
                UploadKind::Image => {
                    let mut data = Vec::new();
                    file.read_to_end(&mut data)?;
                    images.push(SendImage {
                        mime_type: "image/png".into(),
                        data_base64: STANDARD.encode(data),
                        label: name,
                    });
                }
                UploadKind::Document => {
                    let path = self.uploads.path.join(id);
                    documents.push(SendDocument {
                        path: path.to_str().ok_or(io::ErrorKind::InvalidData)?.to_owned(),
                        name,
                    });
                }
            }
        }
        Ok((images, documents))
    }

    pub(crate) fn sending(&mut self) {
        self.sent = true;
    }

    pub(crate) fn answered(self) {
        let mut held = self.uploads.held();
        for id in &self.ids {
            self.uploads.remove(&mut held, id, Instant::now());
        }
    }

    pub(crate) fn names_folder(&self, message: &str) -> bool {
        self.uploads.path.to_str().is_none_or(|path| message.contains(path))
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        if !self.sent {
            let mut held = self.uploads.held();
            for id in &self.ids {
                if let Some(upload) = held.get_mut(id) {
                    upload.claimed = false;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
