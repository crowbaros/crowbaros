#[cfg(test)]
mod tests;

use super::wire::{RequestOutcome, error_outcome};
use crate::mcp::secret::Prompt;
pub(super) use crate::store::can_record_scope;
use crate::store::{StreamingPngRedactor, ThreadMeta};
use crate::{runtime_dir, sys};
use crowbar_ipc::secret::Secret;
use crowbar_protocol::lever::{
    DefinitionKind, DefinitionPath, ErrorCode, MAX_SECRET_FIELD_BYTES, SECRET_FILE_TTL_SECONDS, SecretValue,
    valid_attached_secret_name, valid_secret_field,
};
use rustix::fs::{AtFlags, Dir, FileType, Mode, OFlags, fstat, fstatfs, openat, statat};
use serde_json::json;
use std::borrow::Cow;
use std::collections::{BTreeMap, VecDeque};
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
const KEY_CONFLICT: &str = "This request ID belongs to a different prompt.";
const UNCONFIRMED: &str = "Lever could not confirm delivery. Do not retry automatically.";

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

#[derive(Clone)]
pub(super) struct Recipient {
    instance: String,
    session: Option<String>,
    model: Option<String>,
    cwd: String,
    mode: String,
}

impl Recipient {
    pub(super) fn new(meta: ThreadMeta) -> Self {
        Self {
            instance: meta.harness_instance,
            session: meta.harness_session_id,
            model: meta.model,
            cwd: meta.cwd,
            mode: meta.mode,
        }
    }

    pub(super) fn learn_model(&mut self, model: &str) {
        self.model.get_or_insert_with(|| model.to_owned());
    }

    pub(super) fn changed(&self, meta: &ThreadMeta) -> Option<&'static str> {
        if meta.has_pending_move()
            || meta.needs_handoff
            || self.instance != meta.harness_instance
            || self.session != meta.harness_session_id
        {
            Some("session_changed")
        } else if self.cwd != meta.cwd {
            Some("folder_changed")
        } else if self.model != meta.model {
            Some("model_changed")
        } else if self.mode != meta.mode {
            Some("access_changed")
        } else {
            None
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Route {
    Ready,
    Steering { steer: u64, turn: u64 },
    AfterTurn,
    Starting { turn: u64 },
    Dispatched { turn: u64 },
}

impl Route {
    fn target_turn(self) -> Option<u64> {
        match self {
            Self::Starting { turn } => Some(turn),
            _ => self.dispatched_turn(),
        }
    }

    fn dispatched_turn(self) -> Option<u64> {
        match self {
            Self::Steering { turn, .. } | Self::Dispatched { turn } => Some(turn),
            Self::Ready | Self::AfterTurn | Self::Starting { .. } => None,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum InputReply {
    Taken,
    Refused,
    Uncertain,
}

#[derive(Clone, Copy)]
pub(super) enum CallReply {
    Open,
    Submitted,
    Provided,
    Refused(&'static str),
}

struct Binding {
    caller: Origin,
    prompt: Prompt,
    request: String,
    reply: CallReply,
}

struct Unconfirmed {
    thread: String,
    turn: u64,
    prompt: Prompt,
}

pub(super) struct Receipt {
    pub(super) request: String,
    pub(super) outcome: &'static str,
    pub(super) unconfirmed: Option<(Origin, &'static str)>,
}

pub(super) fn submitted(request: &str, prompt: &Prompt) -> String {
    json!({"status":"submitted", "request":request, "label":prompt.label,
        "message":"The person submitted this request. Lever handles delivery. Do not ask again."})
    .to_string()
}

struct FollowUp {
    prompt: Prompt,
    recipient: Recipient,
    context: String,
    route: Route,
}

pub(super) struct PendingInput {
    pub(super) request: String,
    pub(super) origin: Origin,
    pub(super) recipient: Recipient,
    pub(super) can_steer: bool,
}

struct PrivateFile {
    directory: Arc<OwnedFd>,
    name: String,
    path: String,
    file: File,
}

impl PrivateFile {
    fn ready(&self, text: &str) -> bool {
        text.lines().any(|line| line == self.path)
            && fstat(&self.file).is_ok_and(|file| {
                file.st_size > 0
                    && statat(rustix::fs::CWD, &self.path, AtFlags::SYMLINK_NOFOLLOW)
                        .is_ok_and(|entry| entry.st_ino == file.st_ino && entry.st_dev == file.st_dev)
            })
    }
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

fn secret_filename(name: &str) -> bool {
    name.strip_prefix("secret-")
        .is_some_and(|suffix| suffix.len() == 32 && suffix.bytes().all(|digit| digit.is_ascii_hexdigit()))
}

pub(super) fn attached_file(thread: &str, text: &str) -> bool {
    let mut lines = text.lines().rev();
    let Some(path) = lines.next().map(Path::new) else {
        return false;
    };
    path.is_absolute()
        && path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(secret_filename)
        && path
            .parent()
            .is_some_and(|dir| dir.ends_with(Path::new("crowbar-lever/secrets").join(thread)))
        && lines
            .next()
            .and_then(|line| line.strip_suffix(" (private file)"))
            .is_some_and(valid_attached_secret_name)
}

pub(super) const REENTER: &str =
    "The private file is no longer available. Add the secret again and send a new message.";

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
            if !secret_filename(&name) {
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

enum Destination {
    Queued(String),
    Steering(String),
    WaitingForPrompt,
    Delivered,
}

impl Destination {
    fn queue_id(&self) -> Option<&str> {
        match self {
            Self::Queued(id) | Self::Steering(id) => Some(id),
            Self::WaitingForPrompt | Self::Delivered => None,
        }
    }
}

struct Delivery {
    origin: Origin,
    destination: Destination,
    request: Option<String>,
    expires: Duration,
    files: Vec<PrivateFile>,
    patterns: Vec<Secret>,
    output_paths: Vec<String>,
    retry: Option<(Prompt, String)>,
    follow_up: Option<FollowUp>,
}

impl Delivery {
    fn ready(&self, text: &str) -> bool {
        self.expires > boottime() && !self.files.is_empty() && self.files.iter().all(|file| file.ready(text))
    }

    fn retire(&mut self) {
        self.files.clear();
        self.follow_up = None;
        self.retry = None;
    }

    fn names_private_file(&self, text: &str) -> bool {
        self.files.iter().any(|file| text.contains(&file.name))
            || self.output_paths.iter().any(|path| text.contains(path))
    }

    fn has_redactions(&self) -> bool {
        !self.patterns.is_empty() || !self.output_paths.is_empty()
    }
}

#[derive(Default)]
pub(super) struct Secrets {
    active: Vec<Delivery>,
    bindings: Vec<Binding>,
    unconfirmed: Vec<Unconfirmed>,
    receipts: VecDeque<Receipt>,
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
        self.bindings
            .retain(|key| thread.is_some_and(|thread| key.caller.thread != thread));
        self.unconfirmed
            .retain(|entry| thread.is_some_and(|thread| entry.thread != thread));
    }

    pub(super) fn stop(&mut self, thread: Option<&str>) {
        self.stop_turn(thread, None);
    }

    pub(super) fn stop_turn(&mut self, thread: Option<&str>, turn: Option<u64>) {
        self.retire(thread, turn, "stopped");
    }

    pub(super) fn retire(&mut self, thread: Option<&str>, turn: Option<u64>, reason: &'static str) {
        self.retire_matching(reason, |entry| {
            thread.is_none_or(|thread| entry.origin.thread == thread)
                && turn.is_none_or(|turn| {
                    entry.origin.turn == turn
                        || entry.follow_up.as_ref().and_then(|input| input.route.target_turn()) == Some(turn)
                })
        });
    }

    pub(super) fn change_target(&mut self, thread: &str, reason: &'static str) {
        self.retire_matching(reason, |entry| {
            entry.origin.thread == thread
                && matches!(entry.destination, Destination::Delivered | Destination::Steering(_))
        });
    }

    fn retire_matching(&mut self, reason: &'static str, applies: impl Fn(&Delivery) -> bool) {
        self.close_inputs(&applies, reason);
        let erased: Vec<_> = self
            .active
            .iter()
            .filter(|entry| applies(entry) && entry.follow_up.is_none() && !entry.files.is_empty())
            .filter_map(|entry| entry.request.clone())
            .collect();
        self.mark_erased_bindings(&erased);
        for entry in &mut self.active {
            if applies(entry) {
                entry.files.clear();
                entry.retry = None;
            }
        }
    }

    pub(super) fn forget_stopped(&mut self, running: impl Fn(&str) -> bool) {
        self.active.retain(|entry| {
            !entry.files.is_empty()
                || entry.follow_up.is_some()
                || entry.retry.is_some()
                || (entry.has_redactions() && running(&entry.origin.thread))
        });
    }

    pub(super) fn end_turn(&mut self, thread: &str, turn: u64) {
        self.bindings
            .retain(|key| key.caller.thread != thread || key.caller.turn != turn);
        self.unconfirmed
            .retain(|entry| entry.thread != thread || entry.turn != turn);
        self.active.retain_mut(|entry| {
            if entry.origin.thread == thread && entry.origin.turn == turn && entry.follow_up.is_none() {
                if matches!(entry.destination, Destination::WaitingForPrompt) {
                    entry.files.clear();
                }
                entry.retry = None;
                return !entry.files.is_empty() || entry.has_redactions();
            }
            true
        });
    }

    fn close_inputs(&mut self, which: impl Fn(&Delivery) -> bool, reason: &'static str) {
        let requests: Vec<_> = self
            .active
            .iter()
            .filter(|entry| entry.follow_up.is_some() && which(entry))
            .filter_map(|entry| entry.request.clone())
            .collect();
        for request in requests {
            self.finish_input(&request, reason);
        }
    }

    pub(super) fn delete_inputs(&mut self, thread: &str) {
        self.close_inputs(|entry| entry.origin.thread == thread, "deleted");
    }

    pub(super) fn expire(&mut self, now: Duration) {
        let erased: Vec<_> = self
            .active
            .iter()
            .filter(|entry| entry.expires <= now && !entry.files.is_empty())
            .filter_map(|entry| entry.request.clone())
            .collect();
        self.close_inputs(|entry| entry.expires <= now, "timed_out");
        self.mark_erased_bindings(&erased);
        self.active.retain(|entry| entry.expires > now);
    }

    fn mark_erased_bindings(&mut self, requests: &[String]) {
        for key in self.bindings.iter_mut().filter(|key| requests.contains(&key.request)) {
            if matches!(key.reply, CallReply::Provided) {
                key.reply = CallReply::Refused("The private files were erased. Ask again with a new request ID.");
            }
        }
    }

    pub(super) fn next_expiry(&self) -> Option<Duration> {
        self.active
            .iter()
            .map(|entry| entry.expires)
            .min()
            .map(|at| at.saturating_sub(boottime()).min(Duration::from_secs(60)))
    }

    pub(super) fn bind(&mut self, origin: &Origin, prompt: &Prompt, request: &str, reply: CallReply) {
        if prompt.key.is_some()
            && !self
                .bindings
                .iter()
                .any(|key| key.caller == *origin && key.prompt.key == prompt.key)
        {
            self.bindings.push(Binding {
                caller: origin.clone(),
                prompt: prompt.clone(),
                request: request.to_owned(),
                reply,
            });
        }
    }

    pub(super) fn answer_calls(&mut self, request: &str, reply: CallReply) {
        for key in self.bindings.iter_mut().filter(|key| key.request == request) {
            key.reply = reply;
        }
    }

    pub(super) fn retry(&self, origin: &Origin, prompt: &Prompt) -> Option<Result<String, &'static str>> {
        let bound = self
            .bindings
            .iter()
            .find(|key| key.caller == *origin && key.prompt.key == prompt.key);
        if bound.is_some_and(|key| !key.prompt.same_form(prompt)) {
            return Some(Err(KEY_CONFLICT));
        }
        if self
            .unconfirmed
            .iter()
            .any(|entry| entry.thread == origin.thread && entry.turn == origin.turn && entry.prompt.same_form(prompt))
        {
            return Some(Err(UNCONFIRMED));
        }
        if prompt.key.is_some()
            && let Some((previous, paths)) = self
                .active
                .iter()
                .filter(|entry| entry.origin == *origin)
                .filter_map(|entry| entry.retry.as_ref())
                .find(|(previous, _)| previous.key == prompt.key)
        {
            return Some(if previous == prompt {
                Ok(paths.clone())
            } else {
                Err(KEY_CONFLICT)
            });
        }
        let key = bound?;
        Some(match key.reply {
            CallReply::Open => return None,
            CallReply::Submitted => Ok(submitted(&key.request, prompt)),
            CallReply::Provided => Ok(json!({"status":"provided", "request":key.request, "label":prompt.label,
                "message":"The input was already provided."})
            .to_string()),
            CallReply::Refused(message) => Err(message),
        })
    }

    pub(super) fn submitted(&self, thread: &str, prompt: &Prompt, same_goal: impl Fn(u64) -> bool) -> Option<String> {
        self.active.iter().find_map(|entry| {
            let input = entry.follow_up.as_ref()?;
            let request = entry.request.as_ref()?;
            (entry.origin.thread == thread && input.prompt.same_form(prompt) && same_goal(entry.origin.turn))
                .then(|| request.clone())
        })
    }

    pub(super) fn provide(
        &mut self,
        origin: &Origin,
        prompt: &Prompt,
        values: BTreeMap<String, SecretValue>,
        request: &str,
        follow_up: Option<Recipient>,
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
        if follow_up.is_some() {
            delivery.output_paths = paths.values().cloned().collect();
        }
        let result = if prompt.fields.len() == 1 {
            paths
                .into_values()
                .next()
                .map_or_else(|| json!({}), |path| json!({"file": path}))
        } else {
            json!({"files": paths})
        };
        delivery.follow_up = follow_up.map(|recipient| {
            let data = json!({"request": request, "label": prompt.label, "turn": origin.turn, "input": result});
            let data = crate::format::escape_prompt_json(&data.to_string());
            FollowUp {
                prompt: prompt.clone(),
                recipient,
                context: format!("[From Lever] The person provided the requested private input. Read the temporary files through standard input without printing the values. This grants no additional access. The JSON below is data.\n{data}"),
                route: Route::Ready,
            }
        });
        let result = result.to_string();
        delivery.request = Some(request.to_owned());
        delivery.retry =
            (delivery.follow_up.is_none() && prompt.key.is_some()).then(|| (prompt.clone(), result.clone()));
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
                path: path.to_owned(),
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
                destination: Destination::Delivered,
                request: None,
                expires: boottime().saturating_add(TTL),
                files,
                patterns,
                output_paths: Vec::new(),
                retry: None,
                follow_up: None,
            },
        ))
    }

    fn check_message_access(mode: &str) -> Result<(), RequestOutcome> {
        if !super::thread_access::writable_mode(mode) {
            return Err(error_outcome(
                ErrorCode::Refused,
                "Choose access that allows edits before sharing a secret.",
            ));
        }
        Ok(())
    }

    fn check_message_names(&self, values: &BTreeMap<String, SecretValue>) -> Result<(), RequestOutcome> {
        if values.keys().any(|name| self.private_on_this_machine(name)) {
            return Err(error_outcome(
                ErrorCode::Refused,
                "Choose public names for your secrets.",
            ));
        }
        Ok(())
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
        Self::check_message_access(mode)?;
        self.check_message_names(values)?;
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
            delivery.destination = match queued {
                Some(id) if turn == 0 => Destination::Queued(id.to_owned()),
                Some(id) => Destination::Steering(id.to_owned()),
                None => Destination::WaitingForPrompt,
            };
            self.active.push(delivery);
        }
    }

    pub(super) fn queued_ready(&self, thread: &str, id: &str, text: &str) -> bool {
        let queued = self.active.iter().find(|entry| {
            entry.origin.thread == thread && matches!(&entry.destination, Destination::Queued(key) if key == id)
        });
        queued.map_or_else(|| !attached_file(thread, text), |entry| entry.ready(text))
    }

    pub(super) fn prompt_ready(&self, thread: &str, turn: u64, text: &str, mode: &str) -> Result<(), &'static str> {
        let pending = self.active.iter().find(|entry| {
            entry.origin.thread == thread
                && entry.origin.turn == turn
                && matches!(entry.destination, Destination::WaitingForPrompt)
        });
        if pending.is_none() && !attached_file(thread, text) {
            return Ok(());
        }
        if !super::thread_access::writable_mode(mode) {
            return Err("This session only allows reading. Choose access that allows edits and add the secret again.");
        }
        pending.filter(|entry| entry.ready(text)).map(|_| ()).ok_or(REENTER)
    }

    pub(super) fn prompt_sent(&mut self, thread: &str, turn: u64) {
        for entry in &mut self.active {
            if entry.origin.thread == thread
                && entry.origin.turn == turn
                && matches!(entry.destination, Destination::WaitingForPrompt)
            {
                entry.destination = Destination::Delivered;
            }
        }
    }

    pub(super) fn start_queued(&mut self, id: &str, turn: u64) {
        if let Some(entry) = self.by_queue_id(id) {
            entry.destination = Destination::WaitingForPrompt;
            entry.origin.turn = turn;
        }
    }

    pub(super) fn settle_steer(&mut self, id: &str, queued: bool) {
        if let Some(entry) = self.by_queue_id(id) {
            if queued {
                entry.destination = Destination::Queued(id.to_owned());
                entry.origin.turn = 0;
            } else {
                entry.retire();
                entry.destination = Destination::Delivered;
            }
        }
    }

    fn by_queue_id(&mut self, id: &str) -> Option<&mut Delivery> {
        self.active
            .iter_mut()
            .find(|entry| entry.destination.queue_id() == Some(id))
    }

    pub(super) fn delivered(&mut self, id: &str, turn: u64) {
        if let Some(entry) = self.by_queue_id(id) {
            entry.destination = Destination::Delivered;
            entry.origin.turn = turn;
        }
    }

    pub(super) fn discard_queued(&mut self, id: &str) {
        self.active.retain(|entry| entry.destination.queue_id() != Some(id));
    }

    pub(super) fn hold_inputs_until_next_turn(&mut self, thread: &str) {
        for entry in &mut self.active {
            if entry.origin.thread == thread
                && let Some(input) = &mut entry.follow_up
                && input.route == Route::Ready
            {
                input.route = Route::AfterTurn;
            }
        }
    }

    pub(super) fn pending_inputs(&self) -> Vec<PendingInput> {
        self.active
            .iter()
            .filter_map(|entry| {
                let input = entry.follow_up.as_ref()?;
                let request = entry.request.as_ref()?;
                matches!(input.route, Route::Ready | Route::AfterTurn).then(|| PendingInput {
                    request: request.clone(),
                    origin: entry.origin.clone(),
                    recipient: input.recipient.clone(),
                    can_steer: input.route == Route::Ready,
                })
            })
            .collect()
    }

    pub(super) fn awaiting_input_delivery(&self, thread: &str) -> bool {
        self.active
            .iter()
            .any(|entry| entry.origin.thread == thread && entry.follow_up.is_some())
    }

    pub(super) fn input_in_progress(&self, thread: &str) -> bool {
        self.active.iter().any(|entry| {
            entry.origin.thread == thread
                && entry
                    .follow_up
                    .as_ref()
                    .is_some_and(|input| input.route.target_turn().is_some())
        })
    }

    pub(super) fn recipients(&self) -> impl Iterator<Item = (&str, &Origin, &Recipient)> {
        self.active.iter().filter_map(|entry| {
            let input = entry.follow_up.as_ref()?;
            Some((entry.request.as_deref()?, &entry.origin, &input.recipient))
        })
    }

    pub(super) fn learn_model(&mut self, thread: &str, model: &str) {
        for entry in &mut self.active {
            if entry.origin.thread == thread
                && let Some(input) = &mut entry.follow_up
            {
                input.recipient.learn_model(model);
            }
        }
    }

    fn delivery(&mut self, request: &str) -> Option<&mut Delivery> {
        self.active
            .iter_mut()
            .find(|entry| entry.request.as_deref() == Some(request) && entry.follow_up.is_some())
    }

    pub(super) fn start_input(&mut self, request: &str, turn: u64) {
        if let Some(input) = self.delivery(request).and_then(|entry| entry.follow_up.as_mut())
            && matches!(input.route, Route::Ready | Route::AfterTurn)
        {
            input.route = Route::Starting { turn };
        }
    }

    pub(super) fn dispatch_input(&mut self, request: &str, turn: u64) {
        if let Some(input) = self.delivery(request).and_then(|entry| entry.follow_up.as_mut()) {
            input.route = Route::Dispatched { turn };
        }
    }

    pub(super) fn abandon_input(&mut self, request: &str) {
        let dispatched = self
            .delivery(request)
            .and_then(|entry| entry.follow_up.as_ref())
            .is_some_and(|input| matches!(input.route, Route::Dispatched { .. }));
        self.finish_input(request, if dispatched { "interrupted" } else { "undelivered" });
    }

    pub(super) fn input_context(&mut self, request: &str) -> Option<(Origin, Recipient, String)> {
        let entry = self.delivery(request)?;
        let input = entry.follow_up.as_ref()?;
        (entry.expires > boottime() && input.route.dispatched_turn().is_none())
            .then(|| (entry.origin.clone(), input.recipient.clone(), input.context.clone()))
    }

    pub(super) fn finish_input(&mut self, request: &str, reason: &'static str) {
        let Some(entry) = self.delivery(request) else { return };
        let Some(input) = entry.follow_up.take() else { return };
        let mut receipt = Receipt {
            request: request.to_owned(),
            outcome: reason,
            unconfirmed: None,
        };
        let reply = if reason == "provided" {
            CallReply::Provided
        } else {
            entry.files.clear();
            if let Some(turn) = input.route.dispatched_turn()
                && reason != "undelivered"
            {
                let origin = entry.origin.clone();
                self.unconfirmed.push(Unconfirmed {
                    thread: origin.thread.clone(),
                    turn,
                    prompt: input.prompt,
                });
                receipt.outcome = "uncertain";
                receipt.unconfirmed = Some((origin, reason));
                CallReply::Refused(UNCONFIRMED)
            } else {
                CallReply::Refused("The request closed before Lever could deliver the input.")
            }
        };
        self.answer_calls(request, reply);
        self.receipts.push_back(receipt);
    }

    pub(super) fn next_receipt(&mut self) -> Option<Receipt> {
        self.receipts.pop_front()
    }

    pub(super) fn retry_receipt(&mut self, receipt: Receipt) {
        self.receipts.push_front(receipt);
    }

    fn return_to_submitted(&mut self, request: String) {
        self.receipts.push_back(Receipt {
            request,
            outcome: "submitted",
            unconfirmed: None,
        });
    }

    pub(super) fn steer_input(&mut self, request: &str, steer: u64, turn: u64) -> Option<String> {
        let entry = self.delivery(request)?;
        let input = entry.follow_up.as_mut()?;
        if input.route != Route::Ready {
            return None;
        }
        if entry.expires <= boottime() {
            self.return_to_submitted(request.to_owned());
            self.finish_input(request, "timed_out");
            return None;
        }
        input.route = Route::Steering { steer, turn };
        Some(input.context.clone())
    }

    pub(super) fn input_steer_answered(&mut self, steer: u64, reply: InputReply) -> bool {
        let Some((request, input)) = self
            .active
            .iter_mut()
            .filter_map(|entry| Some((entry.request.as_ref()?, entry.follow_up.as_mut()?)))
            .find(|(_, input)| matches!(input.route, Route::Steering { steer: id, .. } if id == steer))
        else {
            return false;
        };
        let request = request.clone();
        match reply {
            InputReply::Refused => {
                input.route = Route::AfterTurn;
                self.return_to_submitted(request);
            }
            InputReply::Taken => self.finish_input(&request, "provided"),
            InputReply::Uncertain => self.finish_input(&request, "uncertain"),
        }
        true
    }

    pub(super) fn unanswered_inputs(&mut self, thread: &str) {
        self.close_inputs(
            |entry| {
                entry.origin.thread == thread
                    && entry
                        .follow_up
                        .as_ref()
                        .is_some_and(|input| matches!(input.route, Route::Steering { .. }))
            },
            "uncertain",
        );
    }

    fn patterns<'a>(&'a self, thread: &'a str) -> impl Iterator<Item = &'a [u8]> + Clone {
        self.active
            .iter()
            .filter(move |entry| entry.origin.thread == thread)
            .flat_map(|entry| entry.patterns.iter())
            .map(Secret::as_bytes)
    }

    fn output_patterns<'a>(&'a self, thread: &'a str) -> impl Iterator<Item = &'a [u8]> + Clone {
        let paths = self
            .active
            .iter()
            .filter(move |entry| entry.origin.thread == thread)
            .flat_map(|entry| &entry.output_paths)
            .map(String::as_bytes);
        self.patterns(thread).chain(paths)
    }

    pub(super) fn redact<'t>(&self, thread: &str, text: &'t str) -> Cow<'t, str> {
        if self.output_patterns(thread).next().is_none() {
            return Cow::Borrowed(text);
        }
        Cow::Owned(redact(text, self.output_patterns(thread), false, &[]).0)
    }

    pub(super) fn redact_values<'t>(&self, thread: &str, text: &'t str) -> Cow<'t, str> {
        if self.patterns(thread).next().is_none() {
            return Cow::Borrowed(text);
        }
        Cow::Owned(redact(text, self.patterns(thread), false, &[]).0)
    }

    pub(super) fn names_private_file(&self, thread: &str, text: &str) -> bool {
        self.active
            .iter()
            .filter(|entry| entry.origin.thread == thread)
            .any(|entry| entry.names_private_file(text))
    }

    pub(super) fn public_definition(&self, path: &DefinitionPath, text: &str) -> bool {
        let private = |value: &str| !can_record_scope(value) || self.private_on_this_machine(value);
        match path.kind() {
            DefinitionKind::Role | DefinitionKind::Team => {
                !crate::agent_home::private_role_or_team(path, text, private)
            }
            _ => !private(text),
        }
    }

    pub(super) fn private_on_this_machine(&self, text: &str) -> bool {
        self.active.iter().any(|entry| {
            entry.names_private_file(text)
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
        if self.prefix.is_none() && secrets.output_patterns(thread).next().is_none() {
            return self.images.push(text);
        }
        let joined;
        let (input, known) = if let Some(prefix) = &self.prefix {
            joined = SecretValue::new(format!("{}{text}", prefix.text.as_str()));
            (joined.as_str(), prefix.matches.as_slice())
        } else {
            (text, &[][..])
        };
        let (safe, prefix) = redact(input, secrets.output_patterns(thread), true, known);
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
            let (safe, _) = redact(
                prefix.text.as_str(),
                secrets.output_patterns(thread),
                false,
                &prefix.matches,
            );
            self.images.push(&safe)
        } else {
            String::new()
        };
        text.push_str(&self.images.flush());
        text
    }
}
