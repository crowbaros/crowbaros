#[cfg(test)]
mod tests;

use super::wire::{RequestOutcome, error_outcome};
use crate::mcp::secret::Prompt;
use crate::store::StreamingPngRedactor;
use crate::{runtime_dir, sys};
use crowbar_ipc::secret::Secret;
use crowbar_protocol::lever::{
    ErrorCode, MAX_SECRET_FIELD_BYTES, SECRET_FILE_TTL_SECONDS, SecretValue, valid_secret_field,
};
use rustix::fs::{AtFlags, Dir, FileType, Mode, OFlags, fstat, fstatfs, openat, statat};
use serde_json::json;
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs::File;
use std::io::Write;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

const MIN_REDACT_BYTES: usize = 6;
const TTL: Duration = Duration::from_secs(SECRET_FILE_TTL_SECONDS);

pub(super) fn can_record_scope(text: &str) -> bool {
    !crate::store::contains_base64_png_payload(text) && crate::fulcrum::strip_share_fences(text) == text
}

pub(super) fn boottime() -> Duration {
    rustix::time::clock_gettime(rustix::time::ClockId::Boottime)
        .try_into()
        .unwrap_or(Duration::MAX)
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Origin {
    pub thread: String,
    pub turn: u64,
    pub subagent: Option<String>,
}

struct PrivateFile {
    directory: Arc<OwnedFd>,
    name: String,
    file: File,
}

fn erase(directory: BorrowedFd<'_>, name: &str, file: &File) {
    let Ok(stat) = fstat(file) else { return };
    if stat.st_size > 0 {
        let count = (stat.st_size as usize).min(MAX_SECRET_FIELD_BYTES);
        let _ = file.write_all_at(&[0; MAX_SECRET_FIELD_BYTES][..count], 0);
    }
    if statat(directory, name, AtFlags::SYMLINK_NOFOLLOW)
        .is_ok_and(|entry| entry.st_ino == stat.st_ino && entry.st_dev == stat.st_dev)
    {
        runtime_dir::unlink_at(directory, name);
    }
}

impl Drop for PrivateFile {
    fn drop(&mut self) {
        erase(self.directory.as_fd(), &self.name, &self.file);
    }
}

fn names(dir: BorrowedFd<'_>) -> Vec<String> {
    let Ok(entries) = Dir::read_from(dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_str().ok()?;
            crate::attachments::is_plain_thread_id(name).then(|| name.to_owned())
        })
        .collect()
}

fn in_memory(fd: BorrowedFd<'_>) -> bool {
    fstatfs(fd).is_ok_and(|stat| stat.f_type == libc::TMPFS_MAGIC)
}

fn sweep(runtime: &Path) {
    let uid = sys::current_uid();
    let Some(root) = runtime_dir::open_verified_lever_subdir(runtime, uid, "secrets", false) else {
        return;
    };
    for thread in names(root.as_fd()) {
        let Some(directory) = runtime_dir::open_verified_subdir(root.as_fd(), &thread, uid, None) else {
            continue;
        };
        for name in names(directory.as_fd()) {
            if !name
                .strip_prefix("secret-")
                .is_some_and(|suffix| suffix.len() == 32 && suffix.bytes().all(|digit| digit.is_ascii_hexdigit()))
            {
                continue;
            }
            let flags = OFlags::WRONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK;
            if let Ok(fd) = openat(&directory, &name, flags, Mode::empty())
                && let Ok(stat) = fstat(&fd)
                && stat.st_uid == uid
                && stat.st_nlink == 1
                && FileType::from_raw_mode(stat.st_mode as _) == FileType::RegularFile
            {
                erase(directory.as_fd(), &name, &File::from(fd));
            }
        }
    }
}

pub(crate) fn sweep_stale_secrets() {
    if let Some(root) = runtime_dir::volatile_runtime_root(std::env::var_os("XDG_RUNTIME_DIR").as_deref()) {
        sweep(&root);
    }
}

#[derive(Debug)]
pub(super) enum DeliveryError {
    Invalid,
    Unavailable,
}

pub(super) struct PrivateMessage<'a> {
    pub(super) text: Cow<'a, str>,
    delivery: Option<Delivery>,
}

impl<'a> PrivateMessage<'a> {
    pub(super) fn plain(text: &'a str) -> Self {
        Self {
            text: Cow::Borrowed(text),
            delivery: None,
        }
    }
}

struct Delivery {
    origin: Origin,
    queued: Option<String>,
    expires: Duration,
    files: Vec<PrivateFile>,
    patterns: Vec<Secret>,
    retry: Option<(Prompt, Result<String, &'static str>)>,
}

#[derive(Default)]
pub(super) struct Secrets {
    active: Vec<Delivery>,
    #[cfg(any(test, feature = "test-support"))]
    runtime: Option<PathBuf>,
}

impl Secrets {
    #[cfg(any(test, feature = "test-support"))]
    pub(super) fn set_runtime(&mut self, root: PathBuf) {
        self.runtime = Some(root);
    }

    fn runtime(&self) -> Option<PathBuf> {
        #[cfg(any(test, feature = "test-support"))]
        if let Some(path) = &self.runtime {
            return runtime_dir::normalize_abs_dir(path);
        }
        runtime_dir::volatile_runtime_root(std::env::var_os("XDG_RUNTIME_DIR").as_deref())
    }

    pub(super) fn clear(&mut self, thread: Option<&str>) {
        self.active
            .retain(|entry| thread.is_some_and(|thread| entry.origin.thread != thread));
    }

    pub(super) fn stop(&mut self, thread: Option<&str>) {
        self.stop_turn(thread, None);
    }

    pub(super) fn stop_turn(&mut self, thread: Option<&str>, turn: Option<u64>) {
        for entry in &mut self.active {
            if thread.is_none_or(|thread| entry.origin.thread == thread)
                && turn.is_none_or(|turn| entry.origin.turn == turn)
            {
                entry.files.clear();
                entry.retry = None;
            }
        }
    }

    pub(super) fn forget_stopped(&mut self, running: impl Fn(&str) -> bool) {
        self.active.retain(|entry| {
            !entry.files.is_empty()
                || entry.retry.is_some()
                || (!entry.patterns.is_empty() && running(&entry.origin.thread))
        });
    }

    pub(super) fn end_turn(&mut self, thread: &str, turn: u64) {
        self.active.retain_mut(|entry| {
            if entry.origin.thread == thread && entry.origin.turn == turn {
                entry.retry = None;
                return !entry.files.is_empty() || !entry.patterns.is_empty();
            }
            true
        });
    }

    pub(super) fn expire(&mut self, now: Duration) {
        self.active.retain(|entry| entry.expires > now);
    }

    pub(super) fn next_expiry(&self) -> Option<Duration> {
        self.active
            .iter()
            .map(|entry| entry.expires)
            .min()
            .map(|at| at.saturating_sub(boottime()).min(Duration::from_secs(60)))
    }

    pub(super) fn retry(&self, origin: &Origin, prompt: &Prompt) -> Option<Result<String, &'static str>> {
        prompt.key.as_ref()?;
        let (prior, result) = self
            .active
            .iter()
            .filter(|entry| entry.origin == *origin)
            .filter_map(|entry| entry.retry.as_ref())
            .find(|(previous, _)| previous.key == prompt.key)?;
        Some(if prior == prompt {
            result.clone()
        } else {
            Err("This request ID belongs to a different prompt.")
        })
    }

    pub(super) fn refuse(&mut self, origin: Origin, prompt: Prompt, message: &'static str) {
        if prompt.key.is_some() {
            self.active.push(Delivery {
                origin,
                queued: None,
                expires: boottime().saturating_add(TTL),
                files: Vec::new(),
                patterns: Vec::new(),
                retry: Some((prompt, Err(message))),
            });
        }
    }

    pub(super) fn provide(
        &mut self,
        origin: &Origin,
        prompt: &Prompt,
        values: BTreeMap<String, SecretValue>,
    ) -> Result<String, DeliveryError> {
        if values.keys().any(|name| !prompt.fields.iter().any(|f| &f.name == name))
            || prompt.fields.iter().any(|field| {
                let value = values.get(&field.name).map_or("", SecretValue::as_str);
                (!field.optional && value.is_empty()) || !valid_secret_field(value)
            })
        {
            return Err(DeliveryError::Invalid);
        }
        let (paths, mut delivery) = self.write_files(origin, &values, |name| {
            prompt.fields.iter().any(|field| field.name == name && field.secret)
        })?;
        let result = if prompt.fields.len() == 1 {
            paths
                .into_values()
                .next()
                .map_or_else(|| json!({}), |path| json!({"file": path}))
        } else {
            json!({"files": paths})
        }
        .to_string();
        delivery.retry = prompt.key.as_ref().map(|_| (prompt.clone(), Ok(result.clone())));
        self.active.push(delivery);
        Ok(result)
    }

    fn write_files(
        &self,
        origin: &Origin,
        values: &BTreeMap<String, SecretValue>,
        masked: impl Fn(&str) -> bool,
    ) -> Result<(BTreeMap<String, String>, Delivery), DeliveryError> {
        use DeliveryError::Unavailable;
        let runtime = self.runtime().ok_or(Unavailable)?;
        let (directory, base) = private_directory(&runtime, &origin.thread).ok_or(Unavailable)?;
        let directory = Arc::new(directory);
        let mut paths = BTreeMap::new();
        let mut files = Vec::new();
        let mut patterns = Vec::new();
        for (key, value) in values {
            let bytes = value.as_str().as_bytes();
            if bytes.is_empty() {
                continue;
            }
            let name = format!("secret-{}", sys::random_hex(16));
            let path = base.join(&name);
            let path = path.to_str().ok_or(Unavailable)?;
            let file = runtime_dir::open_private_file_at(directory.as_fd(), &name).map_err(|_| Unavailable)?;
            let mut private = PrivateFile {
                directory: directory.clone(),
                name,
                file,
            };
            private.file.write_all(bytes).map_err(|_| Unavailable)?;
            if bytes.len() >= MIN_REDACT_BYTES && masked(key) {
                let mut pattern = Secret::zeroed(bytes.len());
                pattern.as_mut_slice().copy_from_slice(bytes);
                patterns.push(pattern);
            }
            paths.insert(key.clone(), path.to_owned());
            files.push(private);
        }
        Ok((
            paths,
            Delivery {
                origin: origin.clone(),
                queued: None,
                expires: boottime().saturating_add(TTL),
                files,
                patterns,
                retry: None,
            },
        ))
    }

    pub(super) fn prepare_message<'a>(
        &self,
        thread: &str,
        mode: &str,
        text: &'a str,
        values: &BTreeMap<String, SecretValue>,
    ) -> Result<PrivateMessage<'a>, RequestOutcome> {
        if values.is_empty() {
            return Ok(PrivateMessage::plain(text));
        }
        if !super::thread_access::writable_mode(mode) {
            return Err(error_outcome(
                ErrorCode::Refused,
                "Choose access that allows edits before sharing a secret.",
            ));
        }
        if values.keys().any(|name| self.redact(thread, name) != *name) {
            return Err(error_outcome(
                ErrorCode::Refused,
                "Choose public names for your secrets.",
            ));
        }
        let origin = Origin {
            thread: thread.to_owned(),
            turn: 0,
            subagent: None,
        };
        let (paths, delivery) = self.write_files(&origin, values, |_| true).map_err(|_| {
            error_outcome(
                ErrorCode::StorageError,
                "Lever could not create private temporary files in the runtime directory.",
            )
        })?;
        let mut message = text.to_owned();
        for (name, path) in paths {
            if !message.is_empty() {
                message.push_str("\n\n");
            }
            let _ = write!(message, "{name} (private file)\n{path}");
        }
        Ok(PrivateMessage {
            text: Cow::Owned(message),
            delivery: Some(delivery),
        })
    }

    pub(super) fn accept_message(&mut self, message: &mut PrivateMessage<'_>, turn: u64, queued: Option<&str>) {
        if let Some(mut delivery) = message.delivery.take() {
            delivery.origin.turn = turn;
            delivery.queued = queued.map(str::to_owned);
            self.active.push(delivery);
        }
    }

    pub(super) fn delivered(&mut self, id: &str, turn: u64) {
        if let Some(entry) = self.active.iter_mut().find(|entry| entry.queued.as_deref() == Some(id)) {
            entry.queued = None;
            entry.origin.turn = turn;
        }
    }

    pub(super) fn discard_queued(&mut self, id: &str) {
        self.active.retain(|entry| entry.queued.as_deref() != Some(id));
    }

    fn patterns<'a>(&'a self, thread: &'a str) -> impl Iterator<Item = &'a [u8]> + Clone {
        self.active
            .iter()
            .filter(move |entry| entry.origin.thread == thread)
            .flat_map(|entry| entry.patterns.iter())
            .map(Secret::as_bytes)
    }

    pub(super) fn redact<'t>(&self, thread: &str, text: &'t str) -> Cow<'t, str> {
        if self.patterns(thread).next().is_none() {
            return Cow::Borrowed(text);
        }
        Cow::Owned(redact(text, self.patterns(thread), false, &[]).0)
    }

    pub(super) fn names_private_file(&self, thread: &str, text: &str) -> bool {
        self.active
            .iter()
            .filter(|entry| entry.origin.thread == thread)
            .flat_map(|entry| &entry.files)
            .any(|file| text.contains(&file.name))
    }

    pub(super) fn private_on_this_machine(&self, text: &str) -> bool {
        self.active.iter().any(|entry| {
            entry.files.iter().any(|file| text.contains(&file.name))
                || entry.patterns.iter().any(|pattern| {
                    std::str::from_utf8(pattern.as_bytes())
                        .ok()
                        .is_none_or(|value| text.contains(value))
                })
        })
    }
}

fn private_directory(runtime: &Path, thread: &str) -> Option<(OwnedFd, PathBuf)> {
    if !crate::attachments::is_plain_thread_id(thread) {
        return None;
    }
    let uid = sys::current_uid();
    let root = runtime_dir::open_verified_lever_subdir(runtime, uid, "secrets", true)?;
    let directory = runtime_dir::open_verified_subdir(root.as_fd(), thread, uid, Some(0o700))?;
    in_memory(directory.as_fd()).then(|| (directory, runtime.join("crowbar-lever/secrets").join(thread)))
}

struct PendingPrefix {
    text: SecretValue,
    matches: Vec<usize>,
}

impl PendingPrefix {
    fn new<'a>(text: &str, patterns: impl Iterator<Item = &'a [u8]>, known: &[usize]) -> Self {
        let mut matches = known.to_vec();
        for pattern in patterns {
            for (index, bytes) in text.as_bytes().windows(pattern.len()).enumerate() {
                if bytes == pattern {
                    if matches.len() <= index {
                        matches.resize(index + 1, 0);
                    }
                    matches[index] = matches[index].max(pattern.len());
                }
            }
        }
        Self {
            text: SecretValue::new(text),
            matches,
        }
    }
}

fn redact<'a>(
    mut text: &str,
    patterns: impl Iterator<Item = &'a [u8]> + Clone,
    streaming: bool,
    mut known: &[usize],
) -> (String, Option<PendingPrefix>) {
    if known.is_empty() && patterns.clone().next().is_none() {
        return (text.to_owned(), None);
    }
    let mut result = String::with_capacity(text.len());
    while !text.is_empty() {
        let mut matched = known.first().copied().unwrap_or_default();
        for pattern in patterns.clone() {
            if text.as_bytes().starts_with(pattern) {
                matched = matched.max(pattern.len());
            } else if streaming && pattern.starts_with(text.as_bytes()) {
                return (result, Some(PendingPrefix::new(text, patterns, known)));
            }
        }
        let consumed = if matched > 0 {
            result.push_str("[redacted]");
            matched
        } else if let Some(ch) = text.chars().next() {
            result.push(ch);
            ch.len_utf8()
        } else {
            break;
        };
        text = &text[consumed..];
        known = known.get(consumed..).unwrap_or_default();
    }
    (result, None)
}

#[derive(Default)]
pub(super) struct OutputRedactor {
    images: StreamingPngRedactor,
    prefix: Option<PendingPrefix>,
}

impl OutputRedactor {
    pub(super) fn push(&mut self, secrets: &Secrets, thread: &str, text: &str) -> String {
        if self.prefix.is_none() && secrets.patterns(thread).next().is_none() {
            return self.images.push(text);
        }
        let joined;
        let (input, known) = if let Some(prefix) = &self.prefix {
            joined = SecretValue::new(format!("{}{text}", prefix.text.as_str()));
            (joined.as_str(), prefix.matches.as_slice())
        } else {
            (text, &[][..])
        };
        let (safe, prefix) = redact(input, secrets.patterns(thread), true, known);
        self.prefix = prefix;
        self.images.push(&safe)
    }

    pub(super) fn has_pending_secret(&self) -> bool {
        self.prefix.is_some()
    }

    pub(super) fn flush_images(&mut self) -> String {
        self.images.flush()
    }

    pub(super) fn flush(&mut self, secrets: &Secrets, thread: &str) -> String {
        let mut text = if let Some(prefix) = self.prefix.take() {
            let (safe, _) = redact(prefix.text.as_str(), secrets.patterns(thread), false, &prefix.matches);
            self.images.push(&safe)
        } else {
            String::new()
        };
        text.push_str(&self.images.flush());
        text
    }
}
